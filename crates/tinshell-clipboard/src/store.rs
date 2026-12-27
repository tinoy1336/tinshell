//! Clipboard storage layout, history JSONL, pinned ids and payload hashing.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::md5::md5_hex;
use crate::time::now_ms;

static ID_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Lines above this size use the streaming metadata parser.
const SMALL_HISTORY_LINE_MAX: usize = 64 * 1024;
/// Longest text history row restored into the active selection at startup.
pub const RESTORE_TEXT_MAX_BYTES: u64 = 8 * 1024 * 1024;
/// Bounded text preview limits used by picker rows and reveal output.
pub const TEXT_PREVIEW_MAX_CHARS: usize = 240;
pub const TEXT_PREVIEW_MAX_LINES: usize = 4;
pub const TEXT_PREVIEW_MAX_BYTES: usize = 1024;

/// Entry payload kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EntryMime {
    Text,
    Files,
    Image,
}

impl EntryMime {
    pub fn as_str(self) -> &'static str {
        match self {
            EntryMime::Text => "text",
            EntryMime::Files => "files",
            EntryMime::Image => "image",
        }
    }

    /// Text-backed rows whose payload lives in the `text` field.
    pub fn is_text_like(self) -> bool {
        matches!(self, EntryMime::Text | EntryMime::Files)
    }
}

/// Image blob format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImageExt {
    Png,
    Gif,
}

impl ImageExt {
    pub fn as_str(self) -> &'static str {
        match self {
            ImageExt::Png => "png",
            ImageExt::Gif => "gif",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "png" => Some(ImageExt::Png),
            "gif" => Some(ImageExt::Gif),
            _ => None,
        }
    }
}

/// One clipboard history row. Payload fields are only serialized when present.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardEntry {
    pub id: String,
    pub ts: i64,
    pub mime: EntryMime,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(rename = "imagePath", skip_serializing_if = "Option::is_none")]
    pub image_path: Option<String>,
    #[serde(rename = "imageExt", skip_serializing_if = "Option::is_none")]
    pub image_ext: Option<ImageExt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
    #[serde(skip)]
    pub text_bytes: Option<u64>,
    #[serde(skip)]
    pub text_truncated: bool,
}

impl ClipboardEntry {
    pub fn text(id: impl Into<String>, ts: i64, text: impl Into<String>) -> Self {
        let text = text.into();
        let hash = Some(content_hash(text.as_bytes()));
        Self {
            id: id.into(),
            ts,
            mime: EntryMime::Text,
            text: Some(text),
            image_path: None,
            image_ext: None,
            hash,
            text_bytes: None,
            text_truncated: false,
        }
    }

    /// File-list row storing its canonical `text/uri-list` payload.
    pub fn files(id: impl Into<String>, ts: i64, uri_list: impl Into<String>) -> Self {
        let uri_list = uri_list.into();
        let hash = Some(content_hash(uri_list.as_bytes()));
        Self {
            id: id.into(),
            ts,
            mime: EntryMime::Files,
            text: Some(uri_list),
            image_path: None,
            image_ext: None,
            hash,
            text_bytes: None,
            text_truncated: false,
        }
    }

    pub fn image(id: impl Into<String>, ts: i64, ext: ImageExt, hash: Option<String>) -> Self {
        let id = id.into();
        Self {
            id: id.clone(),
            ts,
            mime: EntryMime::Image,
            text: None,
            image_path: Some(format!("img/{id}.{}", ext.as_str())),
            image_ext: Some(ext),
            hash,
            text_bytes: None,
            text_truncated: false,
        }
    }

    /// Full stored text byte length, using metadata when available.
    pub fn text_byte_len(&self) -> u64 {
        self.text_bytes
            .unwrap_or_else(|| self.text.as_deref().unwrap_or("").len() as u64)
    }
}

/// Collapse a text payload before storing it in UI metadata. Bounded by
/// characters, lines and bytes; `truncated` reports whether content was cut.
pub fn preview_text(text: &str) -> (String, bool) {
    let mut out = String::new();
    let mut lines = 1usize;
    let mut truncated = false;
    for (chars, ch) in text.chars().enumerate() {
        if chars >= TEXT_PREVIEW_MAX_CHARS
            || out.len().saturating_add(ch.len_utf8()) > TEXT_PREVIEW_MAX_BYTES
            || (ch == '\n' && lines >= TEXT_PREVIEW_MAX_LINES)
        {
            truncated = true;
            break;
        }
        if ch == '\n' {
            lines += 1;
        }
        out.push(ch);
    }
    if truncated {
        if out.chars().count() >= TEXT_PREVIEW_MAX_CHARS {
            out.pop();
        }
        out.push('…');
    }
    (out, truncated)
}

/// File identity used to detect history or pinned changes without parsing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileSignature {
    len: u64,
    modified: Option<SystemTime>,
}

fn file_signature(path: &Path) -> Option<FileSignature> {
    let meta = fs::metadata(path).ok()?;
    Some(FileSignature {
        len: meta.len(),
        modified: meta.modified().ok(),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MetaField {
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
enum MetaParseState {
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

struct MetaRowParser {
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

fn scan_history_meta(path: &Path) -> Vec<HistoryMeta> {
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
struct HistoryMeta {
    id: String,
    ts: i64,
    mime: EntryMime,
    image_path: Option<String>,
    image_ext: Option<ImageExt>,
    hash: Option<String>,
    hash_unknown: bool,
    text_preview: Option<String>,
    text_bytes: Option<u64>,
    text_truncated: bool,
    line_offset: u64,
    line_len: u64,
}

impl HistoryMeta {
    fn from_entry(entry: &ClipboardEntry, line_offset: u64, line_len: u64) -> Self {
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

    fn to_preview_entry(&self) -> ClipboardEntry {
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

/// Entry metadata needed to restore the newest selection without loading payloads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RestoreEntry {
    pub id: String,
    pub mime: EntryMime,
    pub image_path: Option<String>,
    pub image_ext: Option<ImageExt>,
    line_offset: u64,
    line_len: u64,
}

/// Result of reading a restore candidate's text payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RestoreTextRead {
    Text(String),
    Missing,
    Oversize,
}

#[derive(Debug, Default)]
struct StoreCache {
    entries: Vec<ClipboardEntry>,
    pinned: BTreeSet<String>,
    history_loaded: bool,
    pinned_loaded: bool,
    history_sig: Option<FileSignature>,
    pinned_sig: Option<FileSignature>,
    history_revision: u64,
    meta: Vec<HistoryMeta>,
    meta_loaded: bool,
    meta_sig: Option<FileSignature>,
    meta_revision: u64,
    #[cfg(test)]
    history_reads: u64,
    #[cfg(test)]
    history_loads: u64,
    #[cfg(test)]
    history_stats: u64,
    #[cfg(test)]
    meta_reads: u64,
}

/// Storage paths under `~/.local/share/clipboard`.
#[derive(Clone)]
pub struct ClipboardStore {
    dir: PathBuf,
    cache: Rc<RefCell<StoreCache>>,
}

impl std::fmt::Debug for ClipboardStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClipboardStore")
            .field("dir", &self.dir)
            .finish()
    }
}

impl PartialEq for ClipboardStore {
    fn eq(&self, other: &Self) -> bool {
        self.dir == other.dir
    }
}

impl Eq for ClipboardStore {}

impl ClipboardStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            cache: Rc::new(RefCell::new(StoreCache::default())),
        }
    }

    fn load_history_disk(&self) -> (Vec<ClipboardEntry>, Option<FileSignature>) {
        #[cfg(test)]
        {
            let mut cache = self.cache.borrow_mut();
            cache.history_reads += 1;
            cache.history_loads += 1;
        }
        let path = self.history_path();
        let entries = match fs::read(&path) {
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&bytes);
                Self::parse_history(&text)
            }
            Err(_) => Vec::new(),
        };
        (entries, file_signature(&path))
    }

    fn load_meta_disk(&self) -> (Vec<HistoryMeta>, Option<FileSignature>) {
        #[cfg(test)]
        {
            self.cache.borrow_mut().meta_reads += 1;
        }
        let path = self.history_path();
        let rows = scan_history_meta(&path);
        (rows, file_signature(&path))
    }

    fn ensure_meta_loaded(&self) {
        let sig = file_signature(&self.history_path());
        let needed = {
            let cache = self.cache.borrow();
            !cache.meta_loaded || cache.meta_sig != sig
        };
        if !needed {
            return;
        }
        let (rows, sig) = self.load_meta_disk();
        let mut cache = self.cache.borrow_mut();
        if !cache.meta_loaded || cache.meta != rows {
            cache.meta_revision = cache.meta_revision.wrapping_add(1);
        }
        cache.meta = rows;
        cache.meta_sig = sig;
        cache.meta_loaded = true;
    }

    fn load_pinned_disk(&self) -> (BTreeSet<String>, Option<FileSignature>) {
        #[cfg(test)]
        {
            self.cache.borrow_mut().history_reads += 1;
        }
        let path = self.pinned_path();
        let pinned = match fs::read(&path) {
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&bytes);
                parse_pinned_text(&text)
            }
            Err(_) => BTreeSet::new(),
        };
        (pinned, file_signature(&path))
    }

    fn ensure_history_loaded(&self) {
        if self.cache.borrow().history_loaded {
            return;
        }
        let (entries, sig) = self.load_history_disk();
        let mut cache = self.cache.borrow_mut();
        if !cache.history_loaded {
            cache.entries = entries;
            cache.history_sig = sig;
            cache.history_loaded = true;
            cache.history_revision = cache.history_revision.wrapping_add(1);
            cache.meta.clear();
            cache.meta_loaded = false;
            cache.meta_sig = None;
        }
    }

    fn ensure_pinned_loaded(&self) {
        if self.cache.borrow().pinned_loaded {
            return;
        }
        let (pinned, sig) = self.load_pinned_disk();
        let mut cache = self.cache.borrow_mut();
        if !cache.pinned_loaded {
            cache.pinned = pinned;
            cache.pinned_sig = sig;
            cache.pinned_loaded = true;
        }
    }

    /// Re-read history and pins when either file's metadata changed.
    pub fn refresh_if_changed(&self) -> bool {
        #[cfg(test)]
        {
            self.cache.borrow_mut().history_stats += 2;
        }
        let history_sig = file_signature(&self.history_path());
        let pinned_sig = file_signature(&self.pinned_path());
        let (reload_history, reload_pinned, stale_meta) = {
            let cache = self.cache.borrow();
            (
                cache.history_loaded && cache.history_sig != history_sig,
                !cache.pinned_loaded || cache.pinned_sig != pinned_sig,
                cache.meta_loaded && cache.meta_sig != history_sig,
            )
        };
        if stale_meta {
            let mut cache = self.cache.borrow_mut();
            cache.meta.clear();
            cache.meta_loaded = false;
            cache.meta_sig = None;
        }
        let mut changed = false;
        if reload_history {
            let (entries, sig) = self.load_history_disk();
            let mut cache = self.cache.borrow_mut();
            if cache.entries != entries {
                cache.history_revision = cache.history_revision.wrapping_add(1);
                changed = true;
            }
            cache.entries = entries;
            cache.history_sig = sig;
            cache.history_loaded = true;
            cache.meta.clear();
            cache.meta_loaded = false;
            cache.meta_sig = None;
        }
        if reload_pinned {
            let (pinned, sig) = self.load_pinned_disk();
            let mut cache = self.cache.borrow_mut();
            if !cache.pinned_loaded || cache.pinned != pinned {
                changed = true;
            }
            cache.pinned = pinned;
            cache.pinned_sig = sig;
            cache.pinned_loaded = true;
        }
        changed
    }

    /// Force a history and pin re-read from disk.
    pub fn reload(&self) -> bool {
        let (entries, history_sig) = self.load_history_disk();
        let (pinned, pinned_sig) = self.load_pinned_disk();
        let mut cache = self.cache.borrow_mut();
        let changed = !cache.history_loaded
            || cache.entries != entries
            || !cache.pinned_loaded
            || cache.pinned != pinned;
        if !cache.history_loaded || cache.entries != entries {
            cache.history_revision = cache.history_revision.wrapping_add(1);
        }
        cache.entries = entries;
        cache.history_sig = history_sig;
        cache.history_loaded = true;
        cache.meta.clear();
        cache.meta_loaded = false;
        cache.meta_sig = None;
        cache.pinned = pinned;
        cache.pinned_sig = pinned_sig;
        cache.pinned_loaded = true;
        changed
    }

    /// Bumped when the cached history rows change.
    pub fn history_revision(&self) -> u64 {
        self.ensure_history_loaded();
        self.cache.borrow().history_revision
    }

    /// Bumped when lightweight history metadata changes without loading payloads.
    pub fn history_meta_revision(&self) -> u64 {
        let loaded = self.cache.borrow().history_loaded;
        if loaded {
            return self.cache.borrow().history_revision;
        }
        self.ensure_meta_loaded();
        self.cache.borrow().meta_revision
    }

    /// Image rows as `(id, ext)` metadata without loading text payloads.
    pub fn image_rows(&self) -> Vec<(String, ImageExt)> {
        let loaded = self.cache.borrow().history_loaded;
        if loaded {
            let cache = self.cache.borrow();
            return cache
                .entries
                .iter()
                .filter(|entry| entry.mime == EntryMime::Image)
                .map(|entry| (entry.id.clone(), entry.image_ext.unwrap_or(ImageExt::Png)))
                .collect();
        }
        self.ensure_meta_loaded();
        let cache = self.cache.borrow();
        cache
            .meta
            .iter()
            .filter(|row| row.mime == EntryMime::Image)
            .map(|row| (row.id.clone(), row.image_ext.unwrap_or(ImageExt::Png)))
            .collect()
    }

    /// Newest history row metadata for startup selection restore.
    pub(crate) fn newest_restore_entry(&self) -> Option<RestoreEntry> {
        self.ensure_meta_loaded();
        let cache = self.cache.borrow();
        let row = cache
            .meta
            .iter()
            .reduce(|newest, row| if row.ts > newest.ts { row } else { newest })?;
        Some(RestoreEntry {
            id: row.id.clone(),
            mime: row.mime,
            image_path: row.image_path.clone(),
            image_ext: row.image_ext,
            line_offset: row.line_offset,
            line_len: row.line_len,
        })
    }

    /// Read one restore candidate's text line, bounded and without loading the history.
    pub(crate) fn read_restore_text(&self, entry: &RestoreEntry) -> RestoreTextRead {
        if entry.line_len > RESTORE_TEXT_MAX_BYTES {
            return RestoreTextRead::Oversize;
        }
        let Ok(mut file) = File::open(self.history_path()) else {
            return RestoreTextRead::Missing;
        };
        if file.seek(SeekFrom::Start(entry.line_offset)).is_err() {
            return RestoreTextRead::Missing;
        }
        let mut line = vec![0u8; entry.line_len as usize];
        if file.read_exact(&mut line).is_err() {
            return RestoreTextRead::Missing;
        }
        let text = String::from_utf8_lossy(&line);
        match parse_history_line(&text).and_then(|parsed| parsed.text) {
            Some(text) if !text.is_empty() => RestoreTextRead::Text(text),
            _ => RestoreTextRead::Missing,
        }
    }

    fn history_ids(&self) -> BTreeSet<String> {
        let loaded = self.cache.borrow().history_loaded;
        if loaded {
            let cache = self.cache.borrow();
            return cache.entries.iter().map(|entry| entry.id.clone()).collect();
        }
        self.ensure_meta_loaded();
        let cache = self.cache.borrow();
        cache.meta.iter().map(|row| row.id.clone()).collect()
    }

    #[cfg(test)]
    pub(crate) fn history_read_count(&self) -> u64 {
        self.cache.borrow().history_reads
    }

    #[cfg(test)]
    pub(crate) fn history_stat_count(&self) -> u64 {
        self.cache.borrow().history_stats
    }

    #[cfg(test)]
    pub(crate) fn history_load_count(&self) -> u64 {
        self.cache.borrow().history_loads
    }

    #[cfg(test)]
    pub(crate) fn meta_read_count(&self) -> u64 {
        self.cache.borrow().meta_reads
    }

    #[cfg(test)]
    pub(crate) fn history_loaded(&self) -> bool {
        self.cache.borrow().history_loaded
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn history_path(&self) -> PathBuf {
        self.dir.join("history.jsonl")
    }

    pub fn pinned_path(&self) -> PathBuf {
        self.dir.join("pinned.json")
    }

    pub fn image_path(&self, id: &str) -> PathBuf {
        self.image_path_for(id, ImageExt::Png)
    }

    pub fn image_path_for(&self, id: &str, ext: ImageExt) -> PathBuf {
        self.dir.join("img").join(format!("{id}.{}", ext.as_str()))
    }

    pub fn thumbs_dir(&self) -> PathBuf {
        self.dir.join("thumbs")
    }

    pub fn thumbnail_path(&self, id: &str) -> PathBuf {
        self.thumbs_dir().join(format!("{id}.png"))
    }

    /// Parse JSONL history text. Rows with a string id and a valid mime load;
    /// blank or malformed lines are skipped.
    pub fn parse_history(text: &str) -> Vec<ClipboardEntry> {
        text.split('\n').filter_map(parse_history_line).collect()
    }

    /// Serialize history to JSONL text, one row per line and a trailing newline.
    pub fn serialize_history(entries: &[ClipboardEntry]) -> String {
        let lines: Vec<String> = entries
            .iter()
            .filter_map(|entry| serde_json::to_string(entry).ok())
            .collect();
        format!("{}\n", lines.join("\n"))
    }

    pub fn read_history(&self) -> Vec<ClipboardEntry> {
        self.ensure_history_loaded();
        self.cache.borrow().entries.clone()
    }

    pub fn write_history(&self, entries: &[ClipboardEntry]) -> bool {
        if !Self::write_history_atomic(&self.history_path(), entries) {
            return false;
        }
        self.store_history_cache(entries.to_vec());
        true
    }

    fn commit_history_owned(&self, entries: Vec<ClipboardEntry>) -> bool {
        if !Self::write_history_atomic(&self.history_path(), &entries) {
            return false;
        }
        self.store_history_cache(entries);
        true
    }

    fn store_history_cache(&self, entries: Vec<ClipboardEntry>) {
        let sig = file_signature(&self.history_path());
        let mut cache = self.cache.borrow_mut();
        if !cache.history_loaded || cache.entries != entries {
            cache.history_revision = cache.history_revision.wrapping_add(1);
        }
        cache.entries = entries;
        cache.history_sig = sig;
        cache.history_loaded = true;
        cache.meta.clear();
        cache.meta_loaded = false;
        cache.meta_sig = None;
    }

    fn write_history_atomic(path: &Path, entries: &[ClipboardEntry]) -> bool {
        if let Some(parent) = path.parent()
            && fs::create_dir_all(parent).is_err()
        {
            return false;
        }
        let counter = ID_COUNTER.fetch_add(1, Ordering::Relaxed);
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("store");
        let temp =
            path.with_file_name(format!(".{file_name}.tmp-{}-{counter}", std::process::id()));
        let Ok(file) = File::create(&temp) else {
            return false;
        };
        let mut writer = BufWriter::new(file);
        let mut ok = true;
        if entries.is_empty() {
            ok = writer.write_all(b"\n").is_ok();
        } else {
            for entry in entries {
                if serde_json::to_writer(&mut writer, entry).is_err()
                    || writer.write_all(b"\n").is_err()
                {
                    ok = false;
                    break;
                }
            }
        }
        if ok && writer.flush().is_err() {
            ok = false;
        }
        drop(writer);
        if !ok {
            let _ = fs::remove_file(&temp);
            return false;
        }
        if fs::rename(&temp, path).is_err() {
            let _ = fs::remove_file(&temp);
            return false;
        }
        true
    }

    pub fn read_pinned(&self) -> BTreeSet<String> {
        self.ensure_pinned_loaded();
        self.cache.borrow().pinned.clone()
    }

    pub fn write_pinned(&self, pinned: &BTreeSet<String>) -> bool {
        let items: Vec<&str> = pinned.iter().map(String::as_str).collect();
        let Ok(text) = serde_json::to_string(&items) else {
            return false;
        };
        let ok = write_file(&self.pinned_path(), text.as_bytes());
        if ok {
            let sig = file_signature(&self.pinned_path());
            let mut cache = self.cache.borrow_mut();
            cache.pinned = pinned.clone();
            cache.pinned_sig = sig;
            cache.pinned_loaded = true;
        }
        ok
    }

    /// Payload byte size: UTF-8 length for text, image file size for images,
    /// zero when an image blob is missing.
    pub fn payload_size(&self, entry: &ClipboardEntry) -> u64 {
        match entry.mime {
            EntryMime::Text | EntryMime::Files => entry.text_byte_len(),
            EntryMime::Image => {
                let ext = entry.image_ext.unwrap_or(ImageExt::Png);
                fs::metadata(self.image_path_for(&entry.id, ext))
                    .map(|meta| meta.len())
                    .unwrap_or(0)
            }
        }
    }

    /// Save image bytes under the extension for their format.
    pub fn save_image(&self, id: &str, bytes: &[u8], ext: ImageExt) -> bool {
        write_file(&self.image_path_for(id, ext), bytes)
    }

    /// Remove both possible blob extensions and the cached thumbnail.
    pub fn delete_image(&self, id: &str) {
        let _ = fs::remove_file(self.image_path_for(id, ImageExt::Png));
        let _ = fs::remove_file(self.image_path_for(id, ImageExt::Gif));
        let _ = fs::remove_file(self.thumbnail_path(id));
    }

    /// Accept one captured entry. An exact content hash duplicate moves the
    /// existing row to the front and drops the incoming image blob. Pinned
    /// rows survive max-entry trimming and come first in the stored order.
    pub fn append(&self, entry: ClipboardEntry, max_entries: usize) -> AppendResult {
        let max = max_entries.max(1);
        let hash = entry_hash(&entry);
        let loaded_small = {
            let cache = self.cache.borrow();
            cache.history_loaded
                && !cache.entries.iter().any(|row| {
                    row.mime.is_text_like() && row.text_byte_len() > SMALL_HISTORY_LINE_MAX as u64
                })
        };
        if !loaded_small {
            self.ensure_meta_loaded();
            let rows = self.cache.borrow().meta.clone();
            let meta_dup = match hash.as_deref() {
                Some(hash) if !hash.is_empty() => meta_duplicate(&rows, hash),
                _ => Ok(None),
            };
            if let Ok(Some(index)) = &meta_dup {
                let pinned = self.read_pinned();
                if let Some(front_id) = meta_append_noop(&rows, *index, &pinned, max) {
                    if entry.mime == EntryMime::Image && entry.id != front_id {
                        self.delete_image(&entry.id);
                    }
                    return AppendResult {
                        ok: true,
                        deduped: true,
                        id: front_id,
                    };
                }
            }
            if rows_need_streaming(&rows)
                && let Ok(dup_index) = meta_dup
            {
                return self.append_streaming(entry, dup_index, max, &rows);
            }
        }
        let mut history = if self.cache.borrow().history_loaded {
            self.read_history()
        } else {
            self.load_history_disk().0
        };
        let dup_index = hash
            .as_deref()
            .and_then(|hash| find_duplicate(&history, hash));
        let deduped = dup_index.is_some();
        let front_id;
        if let Some(index) = dup_index {
            let promoted = history.remove(index);
            front_id = promoted.id.clone();
            if entry.mime == EntryMime::Image && entry.id != front_id {
                self.delete_image(&entry.id);
            }
            history.insert(0, promoted);
        } else {
            front_id = entry.id.clone();
            history.insert(0, entry);
        }
        let pinned = self.read_pinned();
        let mut kept = Vec::with_capacity(history.len());
        let mut unpinned = Vec::new();
        for row in history {
            if pinned.contains(&row.id) {
                kept.push(row);
            } else {
                unpinned.push(row);
            }
        }
        for row in unpinned {
            if kept.len() < max {
                kept.push(row);
            } else if row.mime == EntryMime::Image && !row.id.is_empty() {
                self.delete_image(&row.id);
            }
        }
        let unchanged = {
            let cache = self.cache.borrow();
            cache.history_loaded && cache.entries == kept
        };
        let ok = unchanged || self.commit_history_owned(kept);
        AppendResult {
            ok,
            deduped,
            id: front_id,
        }
    }

    fn append_streaming(
        &self,
        entry: ClipboardEntry,
        duplicate: Option<usize>,
        max: usize,
        rows: &[HistoryMeta],
    ) -> AppendResult {
        let deduped = duplicate.is_some();
        let front_id = match duplicate {
            Some(index) => rows[index].id.clone(),
            None => entry.id.clone(),
        };
        if deduped && entry.mime == EntryMime::Image && entry.id != front_id {
            self.delete_image(&entry.id);
        }
        let mut order = Vec::with_capacity(rows.len() + 1);
        match duplicate {
            Some(index) => {
                order.push(HistoryPlanItem::Existing(index));
                for candidate in 0..rows.len() {
                    if candidate != index {
                        order.push(HistoryPlanItem::Existing(candidate));
                    }
                }
            }
            None => {
                order.push(HistoryPlanItem::New);
                for candidate in 0..rows.len() {
                    order.push(HistoryPlanItem::Existing(candidate));
                }
            }
        }
        let pinned = self.read_pinned();
        let mut kept = Vec::with_capacity(order.len());
        let mut unpinned = Vec::new();
        for item in order {
            let id = match item {
                HistoryPlanItem::Existing(index) => rows[index].id.as_str(),
                HistoryPlanItem::New => entry.id.as_str(),
            };
            if pinned.contains(id) {
                kept.push(item);
            } else {
                unpinned.push(item);
            }
        }
        for item in unpinned {
            if kept.len() < max {
                kept.push(item);
            } else {
                match item {
                    HistoryPlanItem::Existing(index)
                        if rows[index].mime == EntryMime::Image && !rows[index].id.is_empty() =>
                    {
                        self.delete_image(&rows[index].id);
                    }
                    HistoryPlanItem::New
                        if entry.mime == EntryMime::Image && !entry.id.is_empty() =>
                    {
                        self.delete_image(&entry.id);
                    }
                    _ => {}
                }
            }
        }
        let ok = self.write_history_plan(&kept, Some(&entry), rows);
        AppendResult {
            ok,
            deduped,
            id: front_id,
        }
    }

    fn write_history_plan(
        &self,
        plan: &[HistoryPlanItem],
        new_entry: Option<&ClipboardEntry>,
        rows: &[HistoryMeta],
    ) -> bool {
        if plan.is_empty() {
            if !Self::write_history_atomic(&self.history_path(), &[]) {
                return false;
            }
            self.store_history_meta_cache(Vec::new());
            return true;
        }
        if let Some(parent) = self.history_path().parent()
            && fs::create_dir_all(parent).is_err()
        {
            return false;
        }
        let mut source = if plan
            .iter()
            .any(|item| matches!(item, HistoryPlanItem::Existing(_)))
        {
            match File::open(self.history_path()) {
                Ok(file) => Some(file),
                Err(_) => return false,
            }
        } else {
            None
        };
        let counter = ID_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = self.history_path();
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("store");
        let temp =
            path.with_file_name(format!(".{file_name}.tmp-{}-{counter}", std::process::id()));
        let Ok(file) = File::create(&temp) else {
            return false;
        };
        let mut writer = BufWriter::new(file);
        let mut offset = 0u64;
        let mut next_rows = Vec::with_capacity(plan.len());
        let mut ok = true;
        for item in plan {
            let line_start = offset;
            match item {
                HistoryPlanItem::Existing(index) => {
                    let Some(row) = rows.get(*index) else {
                        ok = false;
                        break;
                    };
                    let Some(source) = source.as_mut() else {
                        ok = false;
                        break;
                    };
                    if copy_line_range(source, &mut writer, row.line_offset, row.line_len).is_err()
                        || writer.write_all(b"\n").is_err()
                    {
                        ok = false;
                        break;
                    }
                    let mut next = row.clone();
                    next.line_offset = line_start;
                    next_rows.push(next);
                    offset += row.line_len + 1;
                }
                HistoryPlanItem::New => {
                    let Some(entry) = new_entry else {
                        ok = false;
                        break;
                    };
                    let mut counter_writer = CountingWriter::new(&mut writer);
                    let serialized = serde_json::to_writer(&mut counter_writer, entry);
                    let bytes = counter_writer.bytes();
                    if serialized.is_err() || writer.write_all(b"\n").is_err() {
                        ok = false;
                        break;
                    }
                    next_rows.push(HistoryMeta::from_entry(entry, line_start, bytes));
                    offset += bytes + 1;
                }
            }
        }
        if ok && writer.flush().is_err() {
            ok = false;
        }
        drop(writer);
        if !ok {
            let _ = fs::remove_file(&temp);
            return false;
        }
        if fs::rename(&temp, &path).is_err() {
            let _ = fs::remove_file(&temp);
            return false;
        }
        self.store_history_meta_cache(next_rows);
        true
    }

    fn store_history_meta_cache(&self, rows: Vec<HistoryMeta>) {
        let sig = file_signature(&self.history_path());
        let mut cache = self.cache.borrow_mut();
        cache.history_revision = cache.history_revision.wrapping_add(1);
        cache.entries.clear();
        cache.history_loaded = false;
        cache.history_sig = None;
        cache.meta = rows;
        cache.meta_sig = sig;
        cache.meta_loaded = true;
        cache.meta_revision = cache.meta_revision.wrapping_add(1);
    }

    /// All entries, newest first.
    pub fn all(&self) -> Vec<ClipboardEntry> {
        self.read_history()
    }

    /// Bounded picker/UI rows without loading giant text payloads.
    pub fn preview_rows(&self) -> Vec<ClipboardEntry> {
        let loaded = self.cache.borrow().history_loaded;
        if loaded {
            let cache = self.cache.borrow();
            return cache.entries.iter().map(preview_entry_from_full).collect();
        }
        self.ensure_meta_loaded();
        let cache = self.cache.borrow();
        cache
            .meta
            .iter()
            .map(HistoryMeta::to_preview_entry)
            .collect()
    }

    /// Number of history rows without loading text payloads.
    pub fn entry_count(&self) -> usize {
        if self.cache.borrow().history_loaded {
            return self.cache.borrow().entries.len();
        }
        self.ensure_meta_loaded();
        self.cache.borrow().meta.len()
    }

    /// Full text for a single entry when it fits the copy bound.
    pub fn bounded_entry_text(&self, id: &str, max_bytes: u64) -> Option<String> {
        if self.cache.borrow().history_loaded {
            let cache = self.cache.borrow();
            let entry = cache.entries.iter().find(|entry| entry.id == id)?;
            if !entry.mime.is_text_like() {
                return None;
            }
            let bytes = entry.text_byte_len();
            if bytes > max_bytes {
                return None;
            }
            return entry.text.clone();
        }
        self.ensure_meta_loaded();
        let row = self
            .cache
            .borrow()
            .meta
            .iter()
            .find(|row| row.id == id)
            .cloned()?;
        if !row.mime.is_text_like() {
            return None;
        }
        let bytes = row.text_bytes.unwrap_or(0);
        if bytes > max_bytes || row.line_len > max_bytes.saturating_mul(6) {
            return None;
        }
        let mut file = File::open(self.history_path()).ok()?;
        file.seek(SeekFrom::Start(row.line_offset)).ok()?;
        let mut line = vec![0u8; row.line_len as usize];
        file.read_exact(&mut line).ok()?;
        let text = String::from_utf8_lossy(&line);
        parse_history_line(&text).and_then(|parsed| parsed.text)
    }

    pub fn pinned(&self) -> BTreeSet<String> {
        self.read_pinned()
    }

    /// Remove one entry, its blob, thumbnail and pin. Unknown ids do nothing.
    pub fn remove(&self, id: &str) -> bool {
        let loaded_small = {
            let cache = self.cache.borrow();
            cache.history_loaded
                && !cache.entries.iter().any(|row| {
                    row.mime.is_text_like() && row.text_byte_len() > SMALL_HISTORY_LINE_MAX as u64
                })
        };
        if !loaded_small {
            self.ensure_meta_loaded();
            let rows = self.cache.borrow().meta.clone();
            if rows_need_streaming(&rows) {
                if !rows.iter().any(|row| row.id == id) {
                    return false;
                }
                let plan: Vec<HistoryPlanItem> = rows
                    .iter()
                    .enumerate()
                    .filter(|(_, row)| row.id != id)
                    .map(|(index, _)| HistoryPlanItem::Existing(index))
                    .collect();
                let _ = self.write_history_plan(&plan, None, &rows);
                self.delete_image(id);
                let current = self.read_pinned();
                if let Some(remaining) = without_pin(&current, id) {
                    self.write_pinned(&remaining);
                }
                return true;
            }
        }
        let Some(next) = without_entry(&self.read_history(), id) else {
            return false;
        };
        self.write_history(&next);
        self.delete_image(id);
        let current = self.read_pinned();
        if let Some(remaining) = without_pin(&current, id) {
            self.write_pinned(&remaining);
        }
        true
    }

    /// Delete every entry and image; pinned ids stay in pinned.json.
    pub fn clear(&self) {
        for id in self.history_ids() {
            self.delete_image(&id);
        }
        if Self::write_history_atomic(&self.history_path(), &[]) {
            self.store_history_cache(Vec::new());
        }
    }

    /// Toggle one pin and return the new state.
    pub fn toggle_pin(&self, id: &str) -> bool {
        let mut set = self.read_pinned();
        let now = if set.contains(id) {
            set.remove(id);
            false
        } else {
            set.insert(id.to_string());
            true
        };
        self.write_pinned(&set);
        now
    }

    /// Drop image and thumbnail files whose id is not in history.
    pub fn gc_images(&self) -> usize {
        let ids = self.history_ids();
        self.sweep_orphans(&self.dir.join("img"), &ids)
            + self.sweep_orphans(&self.thumbs_dir(), &ids)
    }

    fn sweep_orphans(&self, dir: &Path, ids: &BTreeSet<String>) -> usize {
        let Ok(read_dir) = fs::read_dir(dir) else {
            return 0;
        };
        let mut removed = 0;
        for item in read_dir.flatten() {
            let file_name = item.file_name();
            let Some(name) = file_name.to_str() else {
                continue;
            };
            let stem = name
                .strip_suffix(".png")
                .or_else(|| name.strip_suffix(".gif"));
            let Some(stem) = stem else {
                continue;
            };
            if stem.is_empty() || ids.contains(stem) {
                continue;
            }
            if fs::remove_file(item.path()).is_ok() {
                removed += 1;
            }
        }
        removed
    }
}

/// Result of accepting a capture entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppendResult {
    pub ok: bool,
    pub deduped: bool,
    pub id: String,
}

/// Metadata line data for one clipboard entry. Payload content is never part
/// of this record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardEntryMeta {
    pub timestamp: String,
    pub id: String,
    pub mime: String,
    pub payload_bytes: u64,
    pub pinned: bool,
}

impl ClipboardEntryMeta {
    /// Metadata line: ISO timestamp, id, mime, bytes, pinned.
    pub fn metadata_line(&self) -> String {
        format!(
            "{} {} {} {} {}",
            self.timestamp, self.id, self.mime, self.payload_bytes, self.pinned
        )
    }
}

/// MD5 hex digest of a capture payload.
pub fn content_hash(data: &[u8]) -> String {
    md5_hex(data)
}

/// Entry content hash. Stored hashes win; text rows without one hash their
/// text, and image rows without one resolve to None.
pub fn entry_hash(entry: &ClipboardEntry) -> Option<String> {
    if let Some(hash) = &entry.hash {
        return Some(hash.clone());
    }
    match entry.mime {
        EntryMime::Text | EntryMime::Files => entry
            .text
            .as_deref()
            .map(|text| content_hash(text.as_bytes())),
        EntryMime::Image => None,
    }
}

/// Index of the row carrying an exact content hash.
pub fn find_duplicate(entries: &[ClipboardEntry], hash: &str) -> Option<usize> {
    if hash.is_empty() {
        return None;
    }
    entries
        .iter()
        .position(|entry| entry_hash(entry).as_deref() == Some(hash))
}

/// Order after accepting `entry`: an exact-hash duplicate's existing row moves
/// to the front, anything else is prepended.
pub fn promoted_order(entries: &[ClipboardEntry], entry: ClipboardEntry) -> Vec<ClipboardEntry> {
    let hash = entry_hash(&entry);
    let dup = hash
        .as_deref()
        .and_then(|hash| find_duplicate(entries, hash));
    match dup {
        None => {
            let mut next = Vec::with_capacity(entries.len() + 1);
            next.push(entry);
            next.extend_from_slice(entries);
            next
        }
        Some(index) => {
            let mut next = Vec::with_capacity(entries.len());
            next.push(entries[index].clone());
            next.extend_from_slice(&entries[..index]);
            next.extend_from_slice(&entries[index + 1..]);
            next
        }
    }
}

/// History without `id`, or None when the id was not present.
pub fn without_entry(entries: &[ClipboardEntry], id: &str) -> Option<Vec<ClipboardEntry>> {
    let next: Vec<ClipboardEntry> = entries
        .iter()
        .filter(|entry| entry.id != id)
        .cloned()
        .collect();
    (next.len() != entries.len()).then_some(next)
}

/// Pinned ids without `id`, or None when the id was not pinned.
pub fn without_pin(ids: &BTreeSet<String>, id: &str) -> Option<BTreeSet<String>> {
    if !ids.contains(id) {
        return None;
    }
    let mut next = ids.clone();
    next.remove(id);
    Some(next)
}

/// Base-36 spelling used by entry ids.
pub fn base36(mut value: u64) -> String {
    if value == 0 {
        return "0".to_string();
    }
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut chars = Vec::new();
    while value > 0 {
        chars.push(DIGITS[(value % 36) as usize] as char);
        value /= 36;
    }
    chars.iter().rev().collect()
}

/// Deterministic id builder for tests and capture.
pub fn new_id_with(ts_ms: i64, suffix: u16) -> String {
    format!(
        "{}-{}",
        base36(ts_ms.max(0) as u64),
        base36(u64::from(suffix))
    )
}

fn random_suffix() -> u16 {
    use std::io::Read;

    let mut bytes = [0u8; 2];
    if let Ok(mut file) = fs::File::open("/dev/urandom")
        && file.read_exact(&mut bytes).is_ok()
    {
        return u16::from_le_bytes(bytes);
    }
    let counter = ID_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.subsec_nanos() as u64)
        .unwrap_or(0);
    ((nanos ^ (u64::from(std::process::id()) << 16) ^ counter.wrapping_mul(2654435761)) & 0xffff)
        as u16
}

/// Timestamp-based entry id: base-36 milliseconds plus a base-36 suffix.
pub fn new_id(ts_ms: i64) -> String {
    new_id_with(ts_ms, random_suffix())
}

/// Current-time entry id.
pub fn fresh_id() -> String {
    new_id(now_ms())
}

fn parse_history_line(line: &str) -> Option<ClipboardEntry> {
    if line.trim().is_empty() {
        return None;
    }
    let value = serde_json::from_str::<serde_json::Value>(line).ok()?;
    let id = value.get("id").and_then(serde_json::Value::as_str)?;
    let mime = match value.get("mime").and_then(serde_json::Value::as_str) {
        Some("text") => EntryMime::Text,
        Some("files") => EntryMime::Files,
        Some("image") => EntryMime::Image,
        _ => return None,
    };
    let ts = value
        .get("ts")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(0);
    let text = value
        .get("text")
        .and_then(serde_json::Value::as_str)
        .map(ToString::to_string);
    let image_path = value
        .get("imagePath")
        .and_then(serde_json::Value::as_str)
        .map(ToString::to_string);
    let image_ext = value
        .get("imageExt")
        .and_then(serde_json::Value::as_str)
        .and_then(ImageExt::parse);
    let hash = value
        .get("hash")
        .and_then(serde_json::Value::as_str)
        .map(ToString::to_string);
    Some(ClipboardEntry {
        id: id.to_string(),
        ts,
        mime,
        text,
        image_path,
        image_ext,
        hash,
        text_bytes: None,
        text_truncated: false,
    })
}

fn preview_entry_from_full(entry: &ClipboardEntry) -> ClipboardEntry {
    let (text, text_bytes, text_truncated) = if entry.mime.is_text_like() {
        match entry.text.as_deref() {
            Some(full) => {
                let (preview, truncated) = preview_text(full);
                (Some(preview), Some(full.len() as u64), truncated)
            }
            None => (None, Some(0), false),
        }
    } else {
        (None, None, false)
    };
    ClipboardEntry {
        id: entry.id.clone(),
        ts: entry.ts,
        mime: entry.mime,
        text,
        image_path: entry.image_path.clone(),
        image_ext: entry.image_ext,
        hash: entry.hash.clone(),
        text_bytes,
        text_truncated,
    }
}

fn meta_duplicate(rows: &[HistoryMeta], hash: &str) -> Result<Option<usize>, ()> {
    if hash.is_empty() {
        return Ok(None);
    }
    for (index, row) in rows.iter().enumerate() {
        if row.mime.is_text_like() && row.hash_unknown {
            return Err(());
        }
        if row.hash.as_deref() == Some(hash) {
            return Ok(Some(index));
        }
    }
    Ok(None)
}

fn meta_append_noop(
    rows: &[HistoryMeta],
    duplicate: usize,
    pinned: &BTreeSet<String>,
    max: usize,
) -> Option<String> {
    let mut order = Vec::with_capacity(rows.len());
    order.push(duplicate);
    for index in 0..rows.len() {
        if index != duplicate {
            order.push(index);
        }
    }
    let mut kept = Vec::with_capacity(rows.len());
    let mut unpinned = Vec::new();
    for index in order {
        if pinned.contains(&rows[index].id) {
            kept.push(index);
        } else {
            unpinned.push(index);
        }
    }
    for index in unpinned {
        if kept.len() < max {
            kept.push(index);
        }
    }
    let unchanged = kept.len() == rows.len()
        && kept
            .iter()
            .enumerate()
            .all(|(position, &index)| position == index);
    unchanged.then(|| rows[duplicate].id.clone())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HistoryPlanItem {
    Existing(usize),
    New,
}

fn rows_need_streaming(rows: &[HistoryMeta]) -> bool {
    rows.iter()
        .any(|row| row.line_len > SMALL_HISTORY_LINE_MAX as u64)
}

struct CountingWriter<'a, W: Write> {
    inner: &'a mut W,
    bytes: u64,
}

impl<'a, W: Write> CountingWriter<'a, W> {
    fn new(inner: &'a mut W) -> Self {
        Self { inner, bytes: 0 }
    }

    fn bytes(&self) -> u64 {
        self.bytes
    }
}

impl<W: Write> Write for CountingWriter<'_, W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let written = self.inner.write(buf)?;
        self.bytes = self.bytes.saturating_add(written as u64);
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

fn copy_line_range(
    source: &mut File,
    writer: &mut impl Write,
    offset: u64,
    len: u64,
) -> std::io::Result<()> {
    source.seek(SeekFrom::Start(offset))?;
    let mut remaining = len;
    let mut buffer = [0u8; 64 * 1024];
    while remaining > 0 {
        let want = remaining.min(buffer.len() as u64) as usize;
        let read = source.read(&mut buffer[..want])?;
        if read == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "short history line",
            ));
        }
        writer.write_all(&buffer[..read])?;
        remaining -= read as u64;
    }
    Ok(())
}

fn parse_pinned_text(text: &str) -> BTreeSet<String> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return BTreeSet::new();
    };
    let Some(items) = value.as_array() else {
        return BTreeSet::new();
    };
    items
        .iter()
        .filter_map(|item| item.as_str().map(ToString::to_string))
        .collect()
}

fn write_file(path: &Path, bytes: &[u8]) -> bool {
    if let Some(parent) = path.parent()
        && fs::create_dir_all(parent).is_err()
    {
        return false;
    }
    let counter = ID_COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("store");
    let temp = path.with_file_name(format!(".{file_name}.tmp-{}-{counter}", std::process::id()));
    if fs::write(&temp, bytes).is_err() {
        let _ = fs::remove_file(&temp);
        return false;
    }
    if fs::rename(&temp, path).is_err() {
        let _ = fs::remove_file(&temp);
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-clipboard-store-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn storage_paths_match_switchover_layout() {
        let store = ClipboardStore::new("/data/clipboard");
        assert_eq!(
            store.history_path(),
            PathBuf::from("/data/clipboard/history.jsonl")
        );
        assert_eq!(
            store.pinned_path(),
            PathBuf::from("/data/clipboard/pinned.json")
        );
        assert_eq!(
            store.image_path("abc"),
            PathBuf::from("/data/clipboard/img/abc.png")
        );
        assert_eq!(
            store.image_path_for("abc", ImageExt::Gif),
            PathBuf::from("/data/clipboard/img/abc.gif")
        );
        assert_eq!(
            store.thumbnail_path("abc"),
            PathBuf::from("/data/clipboard/thumbs/abc.png")
        );
    }

    #[test]
    fn metadata_line_carries_no_payload() {
        let meta = ClipboardEntryMeta {
            timestamp: "2026-01-01T00:00:00.000Z".into(),
            id: "42".into(),
            mime: "text".into(),
            payload_bytes: 7,
            pinned: true,
        };
        assert_eq!(
            meta.metadata_line(),
            "2026-01-01T00:00:00.000Z 42 text 7 true"
        );
    }

    #[test]
    fn parse_history_loads_legacy_rows_and_skips_malformed() {
        let legacy_text = r#"{"id":"old1","ts":1700000000000,"mime":"text","text":"hello world"}"#;
        let legacy_image =
            r#"{"id":"imgOld","ts":1700000002000,"mime":"image","imagePath":"img/imgOld.png"}"#;
        let text = format!("{legacy_text}\n\nnot-json\n{{\"id\":\"bad\"}}\n{legacy_image}\n");
        let entries = ClipboardStore::parse_history(&text);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].id, "old1");
        assert_eq!(entries[0].text.as_deref(), Some("hello world"));
        assert_eq!(entries[0].hash, None);
        assert_eq!(entries[1].id, "imgOld");
        assert_eq!(entries[1].mime, EntryMime::Image);
        assert_eq!(entries[1].image_path.as_deref(), Some("img/imgOld.png"));
        assert_eq!(entries[1].image_ext, None);
    }

    #[test]
    fn serialize_history_round_trips_newest_first_without_payload_loss() {
        let entries = vec![
            ClipboardEntry::text("a", 1000, "first"),
            ClipboardEntry::image("b", 900, ImageExt::Gif, Some(content_hash(b"gifbytes"))),
        ];
        let text = ClipboardStore::serialize_history(&entries);
        assert_eq!(text.lines().count(), 2);
        assert!(text.ends_with('\n'));
        let parsed = ClipboardStore::parse_history(&text);
        assert_eq!(parsed, entries);
        let row: serde_json::Value = serde_json::from_str(text.lines().nth(1).unwrap()).unwrap();
        assert_eq!(row["id"], "b");
        assert_eq!(row["mime"], "image");
        assert_eq!(row["imagePath"], "img/b.gif");
        assert_eq!(row["imageExt"], "gif");
        assert!(row.get("text").is_none());
    }

    #[test]
    fn duplicate_rule_matches_exact_hash_and_promotes_existing_row() {
        let legacy = ClipboardStore::parse_history(
            r#"{"id":"old1","ts":1700000000000,"mime":"text","text":"hello world"}"#,
        );
        assert_eq!(entry_hash(&legacy[0]), Some(content_hash(b"hello world")));
        let history = vec![
            ClipboardEntry::text("new1", 1700000001000, "second"),
            legacy[0].clone(),
        ];
        assert_eq!(
            find_duplicate(&history, &content_hash(b"hello world")),
            Some(1)
        );
        assert_eq!(find_duplicate(&history, "nope"), None);
        let recopied = ClipboardEntry::text("fresh-id", 1700000009000, "hello world");
        let popped = promoted_order(&history, recopied);
        assert_eq!(popped.len(), history.len());
        assert_eq!(popped[0].id, "old1");
        assert_eq!(popped[0].ts, 1_700_000_000_000);
        assert_eq!(popped[1].id, "new1");
        let again = promoted_order(
            &popped,
            ClipboardEntry::text("fresh-id-2", 1, "hello world"),
        );
        assert_eq!(again[0].id, "old1");
        let padded = promoted_order(&history, ClipboardEntry::text("padded", 1, "hello world "));
        assert_eq!(padded[0].id, "padded");
    }

    #[test]
    fn hashless_image_row_is_not_a_duplicate_candidate() {
        let rows = ClipboardStore::parse_history(
            r#"{"id":"imgOld","ts":1700000002000,"mime":"image","imagePath":"img/imgOld.png"}"#,
        );
        assert_eq!(entry_hash(&rows[0]), None);
        assert_eq!(find_duplicate(&rows, &content_hash(b"image bytes")), None);
    }

    #[test]
    fn without_entry_and_without_pin_are_noops_on_misses() {
        let history = vec![ClipboardEntry::text("a", 1, "one")];
        let remaining = without_entry(&history, "a").unwrap();
        assert!(remaining.is_empty());
        assert!(without_entry(&history, "missing").is_none());
        let ids: BTreeSet<String> = ["a", "b"].into_iter().map(ToString::to_string).collect();
        let next = without_pin(&ids, "a").unwrap();
        assert!(!next.contains("a"));
        assert!(next.contains("b"));
        assert!(without_pin(&ids, "missing").is_none());
        assert!(ids.contains("a"));
    }

    #[test]
    fn append_promotes_duplicates_and_trims_unpinned_images() {
        let dir = scratch("append");
        let store = ClipboardStore::new(&dir);
        let first = ClipboardEntry::text("one", 100, "alpha");
        assert!(store.append(first.clone(), 2).ok);
        let old_image = ClipboardEntry::image("img1", 90, ImageExt::Png, Some("h1".into()));
        assert!(store.save_image("img1", b"pngbytes", ImageExt::Png));
        assert!(store.append(old_image, 2).ok);
        let dup = store.append(ClipboardEntry::text("fresh", 110, "alpha"), 2);
        assert!(dup.ok);
        assert!(dup.deduped);
        assert_eq!(dup.id, "one");
        let rows = store.all();
        assert_eq!(
            rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
            vec!["one", "img1"]
        );
        // New third row trims the oldest unpinned image and removes its blob.
        assert!(
            store
                .append(ClipboardEntry::text("three", 120, "gamma"), 2)
                .ok
        );
        let ids: Vec<String> = store.all().into_iter().map(|row| row.id).collect();
        assert_eq!(ids, vec!["three", "one"]);
        assert!(!store.image_path("img1").exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn append_keeps_pins_and_drops_duplicate_image_blob() {
        let dir = scratch("pins");
        let store = ClipboardStore::new(&dir);
        assert!(
            store
                .append(ClipboardEntry::text("pin", 100, "pinned"), 2)
                .ok
        );
        store.toggle_pin("pin");
        assert!(store.append(ClipboardEntry::text("a", 90, "a"), 2).ok);
        assert!(store.append(ClipboardEntry::text("b", 80, "b"), 2).ok);
        let rows = store.all();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].id, "pin");
        assert_eq!(rows[1].id, "b");

        assert!(store.save_image("imgA", b"samebytes", ImageExt::Png));
        assert!(
            store
                .append(
                    ClipboardEntry::image("imgA", 70, ImageExt::Png, Some("hash-img".into())),
                    10
                )
                .ok
        );
        assert!(store.save_image("imgB", b"samebytes", ImageExt::Png));
        let dup = store.append(
            ClipboardEntry::image("imgB", 60, ImageExt::Png, Some("hash-img".into())),
            10,
        );
        assert!(dup.deduped);
        assert_eq!(dup.id, "imgA");
        assert!(!store.image_path("imgB").exists());
        assert!(store.image_path("imgA").exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn remove_clear_pin_and_gc_follow_store_rules() {
        let dir = scratch("lifecycle");
        let store = ClipboardStore::new(&dir);
        assert!(store.append(ClipboardEntry::text("a", 1, "one"), 10).ok);
        assert!(store.append(ClipboardEntry::text("b", 2, "two"), 10).ok);
        assert!(store.save_image("a", b"blob", ImageExt::Png));
        assert!(store.toggle_pin("a"));
        assert!(store.remove("a"));
        assert!(!store.pinned().contains("a"));
        assert!(!store.image_path("a").exists());
        assert!(!store.remove("missing"));
        assert!(store.pinned().is_empty());

        fs::create_dir_all(dir.join("img")).unwrap();
        fs::write(dir.join("img/orphan.png"), b"x").unwrap();
        fs::write(dir.join("img/b.gif"), b"x").unwrap();
        fs::write(dir.join("img/note.txt"), b"x").unwrap();
        assert_eq!(store.gc_images(), 1);
        assert!(dir.join("img/note.txt").exists());
        assert!(dir.join("img/b.gif").exists());

        store.clear();
        assert!(store.all().is_empty());
        assert_eq!(fs::read_to_string(store.history_path()).unwrap(), "\n");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn ids_are_base36_timestamp_with_suffix() {
        assert_eq!(base36(0), "0");
        assert_eq!(base36(35), "z");
        assert_eq!(new_id_with(1_700_000_000_000, 255), "loyw3v28-73");
        let generated = new_id(1_700_000_000_000);
        assert!(generated.starts_with("loyw3v28-"));
        assert!(generated.len() <= 13 + 1 + 4);
    }

    fn write_generated_history(dir: &Path, entries: &[ClipboardEntry]) -> PathBuf {
        let store = ClipboardStore::new(dir);
        fs::create_dir_all(dir).unwrap();
        let path = store.history_path();
        fs::write(&path, ClipboardStore::serialize_history(entries)).unwrap();
        path
    }

    fn file_inode(path: &Path) -> u64 {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(path).unwrap().ino()
    }

    #[test]
    fn large_history_row_metadata_restore_and_noop_append_avoid_full_load() {
        let dir = scratch("large-meta");
        let giant = format!(
            "{}tail-\"quoted\"-\\slash\nline",
            "A".repeat(10 * 1024 * 1024)
        );
        let old = ClipboardEntry::text("old", 100, "older");
        let newest = ClipboardEntry::text("new", 300, "newest small");
        let giant_entry = ClipboardEntry::text("giant", 200, &giant);
        let path = write_generated_history(&dir, &[old, newest, giant_entry]);
        let store = ClipboardStore::new(&dir);
        fs::write(store.pinned_path(), "[\"old\"]").unwrap();
        let before = fs::read(&path).unwrap();
        let before_inode = file_inode(&path);

        let restored = store.newest_restore_entry().unwrap();
        assert_eq!(restored.id, "new");
        assert_eq!(
            store.read_restore_text(&restored),
            RestoreTextRead::Text("newest small".to_string())
        );
        assert_eq!(store.history_load_count(), 0);
        assert_eq!(store.meta_read_count(), 1);
        assert!(!store.history_loaded());

        let duplicate = store.append(ClipboardEntry::text("incoming", 400, "newest small"), 100);
        assert!(duplicate.ok);
        assert!(duplicate.deduped);
        assert_eq!(duplicate.id, "new");
        assert_eq!(store.history_load_count(), 0);
        assert_eq!(store.meta_read_count(), 1);
        assert_eq!(file_inode(&path), before_inode);
        assert_eq!(fs::read(&path).unwrap(), before);

        let rows = scan_history_meta(&path);
        assert_eq!(rows.len(), 3);
        assert_eq!(
            meta_duplicate(&rows, &content_hash(giant.as_bytes())).unwrap(),
            Some(2)
        );

        let added = store.append(ClipboardEntry::text("added", 500, "added text"), 100);
        assert!(added.ok);
        assert!(!added.deduped);
        assert_eq!(store.history_load_count(), 0);
        assert!(!store.history_loaded());
        assert_ne!(file_inode(&path), before_inode);
        let rows = store.all();
        assert_eq!(store.history_load_count(), 1);
        assert_eq!(
            rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
            vec!["old", "added", "new", "giant"]
        );
        assert_eq!(rows[3].text.as_deref(), Some(giant.as_str()));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            ClipboardStore::serialize_history(&rows)
        );
        let temps = fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|item| {
                item.file_name()
                    .to_string_lossy()
                    .starts_with(".history.jsonl.tmp-")
            })
            .count();
        assert_eq!(temps, 0);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn restore_text_refuses_generated_oversize_row_without_loading_history() {
        let dir = scratch("restore-oversize");
        let giant = "B".repeat(10 * 1024 * 1024 + 17);
        let entries = [
            ClipboardEntry::text("small", 100, "small text"),
            ClipboardEntry::text("huge", 200, &giant),
        ];
        let path = write_generated_history(&dir, &entries);
        let store = ClipboardStore::new(&dir);
        let before_inode = file_inode(&path);
        let newest = store.newest_restore_entry().unwrap();
        assert_eq!(newest.id, "huge");
        assert_eq!(store.read_restore_text(&newest), RestoreTextRead::Oversize);
        assert_eq!(store.history_load_count(), 0);
        assert_eq!(store.meta_read_count(), 1);
        assert!(!store.history_loaded());
        assert_eq!(file_inode(&path), before_inode);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn preview_text_bounds_chars_lines_and_bytes() {
        let giant = "x".repeat(10 * 1024 * 1024);
        let (preview, truncated) = preview_text(&giant);
        assert!(truncated);
        assert!(preview.chars().count() <= TEXT_PREVIEW_MAX_CHARS);
        assert!(preview.len() <= TEXT_PREVIEW_MAX_BYTES);
        assert!(preview.ends_with('…'));

        let (multi, truncated) = preview_text("a\nb\nc\nd\ne\nf");
        assert!(truncated);
        assert!(multi.lines().count() <= TEXT_PREVIEW_MAX_LINES);
        assert!(multi.ends_with('…'));

        assert_eq!(preview_text("short"), ("short".to_string(), false));
    }

    #[test]
    fn giant_history_preview_rows_and_remove_stream_without_full_load() {
        let dir = scratch("giant-preview-stream");
        let giant = format!(
            "first line\nsecond line\nthird line\nfourth line\nfifth line\n{}",
            "C".repeat(12 * 1024 * 1024)
        );
        let entries = [
            ClipboardEntry::text("giant", 200, &giant),
            ClipboardEntry::text("small", 100, "small visible"),
        ];
        let path = write_generated_history(&dir, &entries);
        let store = ClipboardStore::new(&dir);
        fs::write(store.pinned_path(), "[\"giant\"]").unwrap();

        let rows = store.preview_rows();
        assert_eq!(store.history_load_count(), 0);
        assert_eq!(store.meta_read_count(), 1);
        assert_eq!(
            rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
            vec!["giant", "small"]
        );
        let giant_row = &rows[0];
        assert!(giant_row.text_truncated);
        let preview = giant_row.text.as_deref().unwrap();
        assert!(preview.starts_with("first line"));
        assert!(preview.chars().count() <= TEXT_PREVIEW_MAX_CHARS);
        assert!(preview.lines().count() <= TEXT_PREVIEW_MAX_LINES);
        assert_eq!(store.payload_size(giant_row), giant.len() as u64);
        assert_eq!(giant_row.text_byte_len(), giant.len() as u64);
        assert_eq!(rows[1].text.as_deref(), Some("small visible"));
        assert!(!rows[1].text_truncated);

        assert_eq!(
            store.bounded_entry_text("giant", RESTORE_TEXT_MAX_BYTES),
            None
        );
        assert_eq!(
            store.bounded_entry_text("small", 1024),
            Some("small visible".to_string())
        );
        assert_eq!(store.entry_count(), 2);
        assert_eq!(store.history_load_count(), 0);

        let before_inode = file_inode(&path);
        assert!(store.remove("giant"));
        assert_eq!(store.history_load_count(), 0);
        assert_eq!(store.meta_read_count(), 1);
        assert_ne!(file_inode(&path), before_inode);
        assert!(!store.pinned().contains("giant"));
        let rows = store.preview_rows();
        assert_eq!(
            rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
            vec!["small"]
        );
        let on_disk = ClipboardStore::parse_history(&fs::read_to_string(&path).unwrap());
        assert_eq!(
            on_disk
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            vec!["small"]
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn streaming_append_preserves_pins_dedup_and_blob_cleanup() {
        let dir = scratch("stream-append");
        let giant = format!("{}tail", "D".repeat(128 * 1024));
        let entries = [
            ClipboardEntry::text("old", 300, "old pinned"),
            ClipboardEntry::text("giant", 200, &giant),
            ClipboardEntry::image("img1", 100, ImageExt::Png, Some(content_hash(b"pngbytes"))),
        ];
        let path = write_generated_history(&dir, &entries);
        let store = ClipboardStore::new(&dir);
        assert!(store.save_image("img1", b"pngbytes", ImageExt::Png));
        fs::write(store.pinned_path(), "[\"old\"]").unwrap();

        let duplicate = store.append(ClipboardEntry::text("incoming", 400, &giant), 2);
        assert!(duplicate.ok);
        assert!(duplicate.deduped);
        assert_eq!(duplicate.id, "giant");
        assert_eq!(store.history_load_count(), 0);
        let rows = store.preview_rows();
        assert_eq!(
            rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
            vec!["old", "giant"]
        );
        assert!(!store.image_path("img1").exists());
        assert!(store.pinned().contains("old"));

        let loaded = store.all();
        assert_eq!(loaded[1].text.as_deref(), Some(giant.as_str()));
        let on_disk = ClipboardStore::parse_history(&fs::read_to_string(&path).unwrap());
        assert_eq!(on_disk[1].text.as_deref(), Some(giant.as_str()));
        let _ = fs::remove_dir_all(dir);
    }
}
