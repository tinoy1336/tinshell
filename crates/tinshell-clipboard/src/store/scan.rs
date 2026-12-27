//! Incremental history JSONL metadata scanning.
use super::*;

/// File identity used to detect history or pinned changes without parsing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FileSignature {
    pub(super) len: u64,
    pub(super) modified: Option<SystemTime>,
}

pub(super) fn file_signature(path: &Path) -> Option<FileSignature> {
    let meta = fs::metadata(path).ok()?;
    Some(FileSignature {
        len: meta.len(),
        modified: meta.modified().ok(),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MetaField {
    Id,
    Ts,
    Mime,
    Text,
    ImagePath,
    ImageExt,
    Hash,
    Unknown,
}

impl MetaField {
    fn from_key(key: &[u8]) -> Self {
        match key {
            b"id" => Self::Id,
            b"ts" => Self::Ts,
            b"mime" => Self::Mime,
            b"text" => Self::Text,
            b"imagePath" => Self::ImagePath,
            b"imageExt" => Self::ImageExt,
            b"hash" => Self::Hash,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MetaParseState {
    Start,
    KeyOrEnd,
    Key,
    KeyEscape,
    Colon,
    Value,
    StringValue,
    StringValueEscape,
    SkipString,
    SkipStringEscape,
    TextUnicode { remaining: u8, value: u32 },
    Number,
    SkipToken,
    AfterValue,
    Done,
    Invalid,
}

pub(super) struct MetaRowParser {
    state: MetaParseState,
    field: MetaField,
    key: Vec<u8>,
    value: Vec<u8>,
    number: Vec<u8>,
    id: Option<String>,
    ts: Option<i64>,
    mime: Option<String>,
    image_path: Option<String>,
    image_ext: Option<String>,
    hash: Option<String>,
    text_string: bool,
    text_preview: Vec<u8>,
    text_bytes: u64,
}

impl MetaRowParser {
    fn new() -> Self {
        Self {
            state: MetaParseState::Start,
            field: MetaField::Unknown,
            key: Vec::new(),
            value: Vec::new(),
            number: Vec::new(),
            id: None,
            ts: None,
            mime: None,
            image_path: None,
            image_ext: None,
            hash: None,
            text_string: false,
            text_preview: Vec::new(),
            text_bytes: 0,
        }
    }

    fn push_text_decoded(&mut self, bytes: &[u8]) {
        self.text_bytes = self.text_bytes.saturating_add(bytes.len() as u64);
        let room = TEXT_PREVIEW_MAX_BYTES.saturating_sub(self.text_preview.len());
        if room > 0 {
            let take = room.min(bytes.len());
            self.text_preview.extend_from_slice(&bytes[..take]);
        }
    }

    fn feed(&mut self, bytes: &[u8]) {
        let mut pos = 0;
        while pos < bytes.len() {
            let byte = bytes[pos];
            match self.state {
                MetaParseState::Invalid => break,
                MetaParseState::Done => {
                    if byte.is_ascii_whitespace() {
                        pos += 1;
                    } else {
                        self.state = MetaParseState::Invalid;
                        break;
                    }
                }
                MetaParseState::Start => {
                    if byte.is_ascii_whitespace() {
                        pos += 1;
                    } else if byte == b'{' {
                        pos += 1;
                        self.state = MetaParseState::KeyOrEnd;
                    } else {
                        self.state = MetaParseState::Invalid;
                        break;
                    }
                }
                MetaParseState::KeyOrEnd => {
                    if byte.is_ascii_whitespace() {
                        pos += 1;
                    } else if byte == b'}' {
                        pos += 1;
                        self.state = MetaParseState::Done;
                    } else if byte == b'"' {
                        pos += 1;
                        self.key.clear();
                        self.state = MetaParseState::Key;
                    } else {
                        self.state = MetaParseState::Invalid;
                        break;
                    }
                }
                MetaParseState::Key => {
                    if byte == b'\\' {
                        pos += 1;
                        self.state = MetaParseState::KeyEscape;
                    } else if byte == b'"' {
                        pos += 1;
                        self.field = MetaField::from_key(&self.key);
                        self.state = MetaParseState::Colon;
                    } else if self.key.len() < 64 {
                        self.key.push(byte);
                        pos += 1;
                    } else {
                        self.state = MetaParseState::Invalid;
                        break;
                    }
                }
                MetaParseState::KeyEscape => {
                    if self.key.len() < 64 {
                        self.key.push(byte);
                    }
                    self.state = MetaParseState::Key;
                    pos += 1;
                }
                MetaParseState::Colon => {
                    if byte.is_ascii_whitespace() {
                        pos += 1;
                    } else if byte == b':' {
                        pos += 1;
                        self.state = MetaParseState::Value;
                    } else {
                        self.state = MetaParseState::Invalid;
                        break;
                    }
                }
                MetaParseState::Value => {
                    if byte.is_ascii_whitespace() {
                        pos += 1;
                    } else if byte == b'"' {
                        pos += 1;
                        if self.field == MetaField::Text {
                            self.text_string = true;
                            self.text_preview.clear();
                            self.text_bytes = 0;
                            self.state = MetaParseState::SkipString;
                        } else {
                            self.value.clear();
                            self.state = MetaParseState::StringValue;
                        }
                    } else if self.field == MetaField::Ts && (byte.is_ascii_digit() || byte == b'-')
                    {
                        self.number.clear();
                        self.number.push(byte);
                        pos += 1;
                        self.state = MetaParseState::Number;
                    } else if byte == b'{' || byte == b'[' || byte == b',' || byte == b'}' {
                        self.state = MetaParseState::Invalid;
                        break;
                    } else {
                        pos += 1;
                        self.state = MetaParseState::SkipToken;
                    }
                }
                MetaParseState::StringValue => {
                    if byte == b'\\' {
                        pos += 1;
                        self.state = MetaParseState::StringValueEscape;
                    } else if byte == b'"' {
                        pos += 1;
                        let text = String::from_utf8_lossy(&self.value).into_owned();
                        match self.field {
                            MetaField::Id => self.id = Some(text),
                            MetaField::Mime => self.mime = Some(text),
                            MetaField::ImagePath => self.image_path = Some(text),
                            MetaField::ImageExt => self.image_ext = Some(text),
                            MetaField::Hash => self.hash = Some(text),
                            _ => {}
                        }
                        self.state = MetaParseState::AfterValue;
                    } else if self.value.len() < 4096 {
                        self.value.push(byte);
                        pos += 1;
                    } else {
                        pos += 1;
                    }
                }
                MetaParseState::StringValueEscape => {
                    let decoded = match byte {
                        b'"' => Some(b'"'),
                        b'\\' => Some(b'\\'),
                        b'/' => Some(b'/'),
                        b'b' => Some(8),
                        b'f' => Some(12),
                        b'n' => Some(b'\n'),
                        b'r' => Some(b'\r'),
                        b't' => Some(b'\t'),
                        _ => None,
                    };
                    if let Some(decoded) = decoded
                        && self.value.len() < 4096
                    {
                        self.value.push(decoded);
                    }
                    self.state = MetaParseState::StringValue;
                    pos += 1;
                }
                MetaParseState::SkipString => {
                    let rest = &bytes[pos..];
                    if let Some(offset) = rest.iter().position(|&b| b == b'"' || b == b'\\') {
                        if offset > 0 {
                            let text = &rest[..offset];
                            self.push_text_decoded(text);
                        }
                        pos += offset;
                        let marker = bytes[pos];
                        pos += 1;
                        if marker == b'\\' {
                            self.state = MetaParseState::SkipStringEscape;
                        } else {
                            self.state = MetaParseState::AfterValue;
                        }
                    } else {
                        self.push_text_decoded(rest);
                        return;
                    }
                }
                MetaParseState::SkipStringEscape => {
                    pos += 1;
                    match byte {
                        b'u' => {
                            self.state = MetaParseState::TextUnicode {
                                remaining: 4,
                                value: 0,
                            };
                        }
                        b'"' => {
                            self.push_text_decoded(b"\"");
                            self.state = MetaParseState::SkipString;
                        }
                        b'\\' => {
                            self.push_text_decoded(b"\\");
                            self.state = MetaParseState::SkipString;
                        }
                        b'/' => {
                            self.push_text_decoded(b"/");
                            self.state = MetaParseState::SkipString;
                        }
                        b'b' => {
                            self.push_text_decoded(&[8]);
                            self.state = MetaParseState::SkipString;
                        }
                        b'f' => {
                            self.push_text_decoded(&[12]);
                            self.state = MetaParseState::SkipString;
                        }
                        b'n' => {
                            self.push_text_decoded(b"\n");
                            self.state = MetaParseState::SkipString;
                        }
                        b'r' => {
                            self.push_text_decoded(b"\r");
                            self.state = MetaParseState::SkipString;
                        }
                        b't' => {
                            self.push_text_decoded(b"\t");
                            self.state = MetaParseState::SkipString;
                        }
                        _ => self.state = MetaParseState::SkipString,
                    }
                }
                MetaParseState::TextUnicode { remaining, value } => {
                    let Some(digit) = (byte as char).to_digit(16) else {
                        self.state = MetaParseState::Invalid;
                        break;
                    };
                    pos += 1;
                    let next = (value << 4) | digit;
                    if remaining <= 1 {
                        let ch = char::from_u32(next).unwrap_or('\u{FFFD}');
                        let mut buffer = [0u8; 4];
                        let encoded = ch.encode_utf8(&mut buffer);
                        self.push_text_decoded(encoded.as_bytes());
                        self.state = MetaParseState::SkipString;
                    } else {
                        self.state = MetaParseState::TextUnicode {
                            remaining: remaining - 1,
                            value: next,
                        };
                    }
                }
                MetaParseState::Number => {
                    if byte == b',' || byte == b'}' || byte.is_ascii_whitespace() {
                        if self.field == MetaField::Ts {
                            let text = String::from_utf8_lossy(&self.number);
                            self.ts = Some(text.parse::<i64>().unwrap_or(0));
                        }
                        pos += 1;
                        self.state = match byte {
                            b',' => MetaParseState::KeyOrEnd,
                            b'}' => MetaParseState::Done,
                            _ => MetaParseState::AfterValue,
                        };
                    } else if self.number.len() < 32 {
                        self.number.push(byte);
                        pos += 1;
                    } else {
                        self.state = MetaParseState::Invalid;
                        break;
                    }
                }
                MetaParseState::SkipToken => {
                    if byte == b',' || byte == b'}' || byte.is_ascii_whitespace() {
                        pos += 1;
                        self.state = match byte {
                            b',' => MetaParseState::KeyOrEnd,
                            b'}' => MetaParseState::Done,
                            _ => MetaParseState::AfterValue,
                        };
                    } else {
                        pos += 1;
                    }
                }
                MetaParseState::AfterValue => {
                    if byte.is_ascii_whitespace() {
                        pos += 1;
                    } else if byte == b',' {
                        pos += 1;
                        self.state = MetaParseState::KeyOrEnd;
                    } else if byte == b'}' {
                        pos += 1;
                        self.state = MetaParseState::Done;
                    } else {
                        self.state = MetaParseState::Invalid;
                        break;
                    }
                }
            }
        }
    }

    fn finish(self, line_offset: u64, line_len: u64) -> Option<HistoryMeta> {
        if self.state != MetaParseState::Done {
            return None;
        }
        let id = self.id?;
        let mime = match self.mime.as_deref() {
            Some("text") => EntryMime::Text,
            Some("files") => EntryMime::Files,
            Some("image") => EntryMime::Image,
            _ => return None,
        };
        let hash_unknown = mime.is_text_like() && self.text_string && self.hash.is_none();
        let (text_preview, text_bytes, text_truncated) = if mime.is_text_like() && self.text_string
        {
            let collected = String::from_utf8_lossy(&self.text_preview);
            let (preview, mut truncated) = preview_text(&collected);
            if self.text_bytes > self.text_preview.len() as u64 {
                truncated = true;
            }
            (Some(preview), Some(self.text_bytes), truncated)
        } else {
            (None, None, false)
        };
        Some(HistoryMeta {
            id,
            ts: self.ts.unwrap_or(0),
            mime,
            image_path: self.image_path,
            image_ext: self.image_ext.as_deref().and_then(ImageExt::parse),
            hash: self.hash,
            hash_unknown,
            text_preview,
            text_bytes,
            text_truncated,
            line_offset,
            line_len,
        })
    }
}

pub(super) fn scan_history_meta(path: &Path) -> Vec<HistoryMeta> {
    let Ok(file) = File::open(path) else {
        return Vec::new();
    };
    let mut reader = BufReader::new(file);
    let mut rows = Vec::new();
    let mut offset = 0u64;
    loop {
        let line_start = offset;
        let mut small = Vec::new();
        let mut parser: Option<MetaRowParser> = None;
        let mut line_len = 0u64;
        let mut any = false;
        let mut ended_newline = false;
        while let Ok(buf) = reader.fill_buf() {
            if buf.is_empty() {
                break;
            }
            let newline = buf.iter().position(|&b| b == b'\n');
            let end = newline.unwrap_or(buf.len());
            if end > 0 {
                any = true;
                let segment = &buf[..end];
                if parser.is_none()
                    && small.len().saturating_add(segment.len()) <= SMALL_HISTORY_LINE_MAX
                {
                    small.extend_from_slice(segment);
                } else {
                    if parser.is_none() {
                        let mut started = MetaRowParser::new();
                        started.feed(&small);
                        small.clear();
                        parser = Some(started);
                    }
                    if let Some(started) = parser.as_mut() {
                        started.feed(segment);
                    }
                }
                line_len += end as u64;
            }
            let consume = newline.map_or(end, |index| index + 1);
            reader.consume(consume);
            offset += consume as u64;
            if newline.is_some() {
                any = true;
                ended_newline = true;
                break;
            }
        }
        if !any {
            break;
        }
        if let Some(started) = parser {
            if let Some(row) = started.finish(line_start, line_len) {
                rows.push(row);
            }
        } else if !small.is_empty() {
            let line = String::from_utf8_lossy(&small);
            if let Some(entry) = parse_history_line(&line) {
                rows.push(HistoryMeta::from_entry(&entry, line_start, line_len));
            }
        }
        if !ended_newline {
            break;
        }
    }
    rows
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct HistoryMeta {
    pub(super) id: String,
    pub(super) ts: i64,
    pub(super) mime: EntryMime,
    pub(super) image_path: Option<String>,
    pub(super) image_ext: Option<ImageExt>,
    pub(super) hash: Option<String>,
    pub(super) hash_unknown: bool,
    pub(super) text_preview: Option<String>,
    pub(super) text_bytes: Option<u64>,
    pub(super) text_truncated: bool,
    pub(super) line_offset: u64,
    pub(super) line_len: u64,
}

impl HistoryMeta {
    pub(super) fn from_entry(entry: &ClipboardEntry, line_offset: u64, line_len: u64) -> Self {
        let (text_preview, text_bytes, text_truncated) = if entry.mime.is_text_like() {
            match entry.text.as_deref() {
                Some(text) => {
                    let (preview, truncated) = preview_text(text);
                    (Some(preview), Some(text.len() as u64), truncated)
                }
                None => (None, Some(0), false),
            }
        } else {
            (None, None, false)
        };
        Self {
            id: entry.id.clone(),
            ts: entry.ts,
            mime: entry.mime,
            image_path: entry.image_path.clone(),
            image_ext: entry.image_ext,
            hash: entry_hash(entry),
            hash_unknown: false,
            text_preview,
            text_bytes,
            text_truncated,
            line_offset,
            line_len,
        }
    }

    pub(super) fn to_preview_entry(&self) -> ClipboardEntry {
        ClipboardEntry {
            id: self.id.clone(),
            ts: self.ts,
            mime: self.mime,
            text: self.text_preview.clone(),
            image_path: self.image_path.clone(),
            image_ext: self.image_ext,
            hash: self.hash.clone(),
            text_bytes: self.text_bytes,
            text_truncated: self.text_truncated,
        }
    }
}
