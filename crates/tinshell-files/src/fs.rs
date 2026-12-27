//! Directory entries, sorting, formatting, path helpers and filesystem
//! operations for the file browser.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::env;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;
use tinshell_config::ConfigStore;

/// Kind of one directory entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Directory,
    Symlink,
    Other,
}

/// One directory entry with the metadata the listing columns display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String,
    pub display_name: String,
    pub path: String,
    pub kind: EntryKind,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub is_executable: bool,
    pub hidden: bool,
    pub size: u64,
    pub modified_ms: u64,
}

impl DirEntry {
    pub fn is_dir(&self) -> bool {
        self.kind == EntryKind::Directory
    }
}

/// Column a listing sorts by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Size,
    Modified,
}

/// Listing sort order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SortOrder {
    pub key: SortKey,
    pub ascending: bool,
}

impl Default for SortOrder {
    fn default() -> Self {
        Self {
            key: SortKey::Name,
            ascending: true,
        }
    }
}

/// Sort and column preferences read from the live files config.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SortPolicy {
    pub dirs_first: bool,
    pub show_size: bool,
    pub show_modified: bool,
}

impl SortPolicy {
    pub fn from_store(store: &ConfigStore) -> Self {
        Self {
            dirs_first: store
                .get("view.sortDirsFirst")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            show_size: store
                .get("view.showSize")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            show_modified: store
                .get("view.showModified")
                .and_then(Value::as_bool)
                .unwrap_or(true),
        }
    }

    /// Sort entries by name, directories before files when configured.
    pub fn sort(&self, entries: &mut [DirEntry]) {
        self.sort_with(entries, SortOrder::default());
    }

    /// Sort entries by the chosen column and direction.
    pub fn sort_with(&self, entries: &mut [DirEntry], order: SortOrder) {
        entries.sort_by(|left, right| self.compare(left, right, order));
    }

    pub fn compare(&self, left: &DirEntry, right: &DirEntry, order: SortOrder) -> Ordering {
        if self.dirs_first && left.is_dir != right.is_dir {
            return if left.is_dir {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }
        if order.key != SortKey::Name {
            let by_key = match order.key {
                SortKey::Size => left.size.cmp(&right.size),
                SortKey::Modified => left.modified_ms.cmp(&right.modified_ms),
                SortKey::Name => Ordering::Equal,
            };
            let signed = if order.ascending {
                by_key
            } else {
                by_key.reverse()
            };
            if signed != Ordering::Equal {
                return signed;
            }
        }
        let by_name = compare_names(&left.display_name, &right.display_name);
        if order.key == SortKey::Name && !order.ascending {
            by_name.reverse()
        } else {
            by_name
        }
    }

    /// Column keys currently on screen; the name column is always present.
    pub fn visible_columns(&self) -> Vec<SortKey> {
        let mut keys = vec![SortKey::Name];
        if self.show_size {
            keys.push(SortKey::Size);
        }
        if self.show_modified {
            keys.push(SortKey::Modified);
        }
        keys
    }
}

fn compare_names(left: &str, right: &str) -> Ordering {
    left.to_lowercase()
        .cmp(&right.to_lowercase())
        .then_with(|| left.cmp(right))
}

/// Free and total bytes for a filesystem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FreeSpace {
    pub free: u64,
    pub total: u64,
}

/// One directory listing failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListError {
    Cancelled,
    Failed(String),
}

/// List a directory. Symlinks stay symlinks and dot entries are dropped.
pub fn list_dir(dir: &str) -> Result<Vec<DirEntry>, String> {
    match list_dir_cancellable(dir, &AtomicBool::new(false)) {
        Ok(entries) => Ok(entries),
        Err(ListError::Cancelled) => Err("cancelled".to_string()),
        Err(ListError::Failed(message)) => Err(message),
    }
}

/// List a directory and stop early when `cancel` is set.
pub fn list_dir_cancellable(dir: &str, cancel: &AtomicBool) -> Result<Vec<DirEntry>, ListError> {
    let read = fs::read_dir(dir).map_err(|error| {
        ListError::Failed(friendly_error(&format!(
            "error opening directory '{dir}': {}",
            io_error_message(&error)
        )))
    })?;
    let mut items = Vec::new();
    for entry in read {
        if cancel.load(AtomicOrdering::Relaxed) {
            return Err(ListError::Cancelled);
        }
        let entry = entry.map_err(|error| ListError::Failed(friendly_error_for(&error)))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == "." || name == ".." {
            continue;
        }
        let path = join(dir, &name);
        let meta = match fs::symlink_metadata(entry.path()) {
            Ok(meta) => meta,
            Err(error) => {
                if error.kind() == std::io::ErrorKind::NotFound {
                    continue;
                }
                return Err(ListError::Failed(friendly_error_for(&error)));
            }
        };
        let file_type = meta.file_type();
        let is_dir = file_type.is_dir();
        let is_symlink = file_type.is_symlink();
        let kind = if is_dir {
            EntryKind::Directory
        } else if is_symlink {
            EntryKind::Symlink
        } else if file_type.is_file() {
            EntryKind::File
        } else {
            EntryKind::Other
        };
        let mode = meta.permissions().mode();
        let modified_ms = meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_secs().saturating_mul(1000))
            .unwrap_or(0);
        items.push(DirEntry {
            display_name: name.clone(),
            hidden: name.starts_with('.'),
            name,
            path,
            kind,
            is_dir,
            is_symlink,
            is_executable: mode & 0o111 != 0,
            size: meta.len(),
            modified_ms,
        });
    }
    if cancel.load(AtomicOrdering::Relaxed) {
        return Err(ListError::Cancelled);
    }
    Ok(items)
}

/// Size label for a listing row; directories show no size.
pub fn listing_size_text(entry: &DirEntry) -> String {
    if entry.is_dir {
        String::new()
    } else {
        format_bytes(entry.size)
    }
}

/// Modified label for a listing row.
pub fn listing_modified_text(entry: &DirEntry) -> String {
    if entry.modified_ms == 0 {
        String::new()
    } else {
        format_date(entry.modified_ms)
    }
}

/// Format a byte count for the status bar and size column.
pub fn format_bytes(n: u64) -> String {
    if n < 1024 {
        return format!("{n} B");
    }
    let units = ["KiB", "MiB", "GiB", "TiB"];
    let mut value = n as f64;
    let mut index = 0usize;
    loop {
        value /= 1024.0;
        if value < 1024.0 || index == units.len() - 1 {
            break;
        }
        index += 1;
    }
    if value >= 100.0 {
        format!("{value:.0} {}", units[index])
    } else {
        format!("{value:.1} {}", units[index])
    }
}

/// Format a byte count for the preview details pane.
pub fn format_details_bytes(n: u64) -> String {
    if n == 0 {
        return "0 B".to_string();
    }
    if n < 1024 {
        return format!("{n} B");
    }
    let units = ["KiB", "MiB", "GiB", "TiB"];
    let mut value = n as f64 / 1024.0;
    let mut index = 0usize;
    while value >= 1024.0 && index < units.len() - 1 {
        value /= 1024.0;
        index += 1;
    }
    if value < 10.0 {
        format!("{value:.1} {}", units[index])
    } else {
        format!("{value:.0} {}", units[index])
    }
}

/// Format an epoch-millisecond timestamp for a listing column in local time.
pub fn format_date(ms: u64) -> String {
    if ms == 0 {
        return String::new();
    }
    let now = now_ms();
    let now_offset = local_offset_seconds((now / 1000) as i64);
    let year = parts_with_offset(now, now_offset).0;
    let offset = local_offset_seconds((ms / 1000) as i64);
    format_date_with_offset(ms, year, offset)
}

/// Format an epoch-millisecond timestamp against a fixed current year.
pub fn format_date_in_year(ms: u64, current_year: i64) -> String {
    let offset = local_offset_seconds((ms / 1000) as i64);
    format_date_with_offset(ms, current_year, offset)
}

/// Format an epoch-millisecond timestamp with an explicit local offset.
pub fn format_date_with_offset(ms: u64, current_year: i64, offset_seconds: i32) -> String {
    if ms == 0 {
        return String::new();
    }
    let (year, month, day, _, _, _) = parts_with_offset(ms, offset_seconds);
    if year == current_year {
        format!("{day:02} {}", month_name(month))
    } else {
        format!("{day:02} {} {year}", month_name(month))
    }
}

/// Format a modification time for the preview details pane in local time.
pub fn format_modified(ms: u64) -> Option<String> {
    let offset = local_offset_seconds((ms / 1000) as i64);
    format_modified_with_offset(ms, offset)
}

/// Format a modification time with an explicit local offset.
pub fn format_modified_with_offset(ms: u64, offset_seconds: i32) -> Option<String> {
    if ms == 0 {
        return None;
    }
    let (year, month, day, hour, minute, _) = parts_with_offset(ms, offset_seconds);
    Some(format!(
        "{day} {} {year} {hour:02}:{minute:02}",
        month_name(month)
    ))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn read_be_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_be_bytes(slice.try_into().ok()?))
}

fn read_be_i32(bytes: &[u8], offset: usize) -> Option<i32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(i32::from_be_bytes(slice.try_into().ok()?))
}

fn read_be_i64(bytes: &[u8], offset: usize) -> Option<i64> {
    let slice = bytes.get(offset..offset + 8)?;
    Some(i64::from_be_bytes(slice.try_into().ok()?))
}

struct TzifBlock {
    transitions: Vec<i64>,
    indices: Vec<u8>,
    offsets: Vec<i32>,
    is_dst: Vec<u8>,
}

fn parse_tzif_block(bytes: &[u8], start: usize, wide: bool) -> Option<(TzifBlock, usize)> {
    let header = bytes.get(start..start + 44)?;
    if &header[0..4] != b"TZif" {
        return None;
    }
    let isutcnt = read_be_u32(header, 20)? as usize;
    let isstdcnt = read_be_u32(header, 24)? as usize;
    let leapcnt = read_be_u32(header, 28)? as usize;
    let timecnt = read_be_u32(header, 32)? as usize;
    let typecnt = read_be_u32(header, 36)? as usize;
    let charcnt = read_be_u32(header, 40)? as usize;
    let mut cursor = start + 44;
    let mut transitions = Vec::with_capacity(timecnt);
    for _ in 0..timecnt {
        transitions.push(if wide {
            read_be_i64(bytes, cursor)?
        } else {
            i64::from(read_be_i32(bytes, cursor)?)
        });
        cursor += if wide { 8 } else { 4 };
    }
    let indices = bytes.get(cursor..cursor + timecnt)?.to_vec();
    cursor += timecnt;
    let mut offsets = Vec::with_capacity(typecnt);
    let mut is_dst = Vec::with_capacity(typecnt);
    for _ in 0..typecnt {
        offsets.push(read_be_i32(bytes, cursor)?);
        is_dst.push(*bytes.get(cursor + 4)?);
        cursor += 6;
    }
    cursor += charcnt;
    cursor += leapcnt * if wide { 12 } else { 8 };
    cursor += isstdcnt + isutcnt;
    Some((
        TzifBlock {
            transitions,
            indices,
            offsets,
            is_dst,
        },
        cursor,
    ))
}

fn parse_tzif(bytes: &[u8]) -> Option<TzifBlock> {
    if bytes.len() < 44 || &bytes[0..4] != b"TZif" {
        return None;
    }
    if matches!(bytes[4], b'2' | b'3') {
        let (_, after_v1) = parse_tzif_block(bytes, 0, false)?;
        Some(parse_tzif_block(bytes, after_v1, true)?.0)
    } else {
        Some(parse_tzif_block(bytes, 0, false)?.0)
    }
}

fn block_offset(block: &TzifBlock, epoch_secs: i64) -> Option<i32> {
    if block.offsets.is_empty() {
        return None;
    }
    let mut chosen = block.is_dst.iter().position(|flag| *flag == 0).unwrap_or(0);
    for (index, transition) in block.transitions.iter().enumerate() {
        if *transition <= epoch_secs {
            if let Some(kind) = block.indices.get(index) {
                chosen = usize::from(*kind);
            }
        } else {
            break;
        }
    }
    block.offsets.get(chosen).copied()
}

#[derive(Clone, PartialEq, Eq)]
struct TzFileStamp {
    modified_s: i64,
    modified_ns: i64,
    len: u64,
}

struct CachedTzif {
    stamp: TzFileStamp,
    block: Arc<TzifBlock>,
}

fn cached_tzif(path: &str) -> Option<Arc<TzifBlock>> {
    static CACHE: OnceLock<Mutex<HashMap<String, CachedTzif>>> = OnceLock::new();
    let meta = fs::metadata(path).ok()?;
    let stamp = TzFileStamp {
        modified_s: meta.mtime(),
        modified_ns: meta.mtime_nsec(),
        len: meta.len(),
    };
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = cache.lock().ok()?;
    if let Some(hit) = guard.get(path)
        && hit.stamp == stamp
    {
        return Some(Arc::clone(&hit.block));
    }
    let bytes = fs::read(path).ok()?;
    let block = Arc::new(parse_tzif(&bytes)?);
    guard.insert(
        path.to_string(),
        CachedTzif {
            stamp,
            block: Arc::clone(&block),
        },
    );
    Some(block)
}

/// Local timezone offset in seconds at `epoch_secs`, read from the TZif file.
pub fn local_offset_seconds(epoch_secs: i64) -> i32 {
    let path = match env::var("TZ") {
        Ok(value) if value.starts_with(':') => value[1..].to_string(),
        Ok(value) if value.starts_with('/') => value,
        Ok(value) if !value.is_empty() => {
            if value == "UTC" || value == "GMT" {
                return 0;
            }
            format!("/usr/share/zoneinfo/{value}")
        }
        _ => "/etc/localtime".to_string(),
    };
    cached_tzif(&path)
        .and_then(|block| block_offset(&block, epoch_secs))
        .unwrap_or_default()
}

/// Civil date and time in a fixed offset from epoch milliseconds.
fn parts_with_offset(ms: u64, offset_seconds: i32) -> (i64, u32, u32, u32, u32, u32) {
    let seconds = (ms / 1000) as i64 + i64::from(offset_seconds);
    let days = seconds.div_euclid(86_400);
    let day_seconds = seconds.rem_euclid(86_400);
    let hour = (day_seconds / 3600) as u32;
    let minute = ((day_seconds % 3600) / 60) as u32;
    let second = (day_seconds % 60) as u32;
    let (year, month, day) = civil_from_days(days);
    (year, month, day, hour, minute, second)
}

fn month_name(month: u32) -> &'static str {
    match month {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        12 => "Dec",
        _ => "Jan",
    }
}

/// Civil UTC date and time from epoch milliseconds.
fn utc_parts(ms: u64) -> (i64, u32, u32, u32, u32, u32) {
    parts_with_offset(ms, 0)
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (year + i64::from(month <= 2), month, day)
}

/// Glyph shown beside an entry name.
pub fn glyph_for(entry: &DirEntry) -> &'static str {
    if entry.is_dir {
        return GLYPH_FOLDER;
    }
    if entry.is_symlink {
        return GLYPH_LINK;
    }
    if entry.is_executable {
        return GLYPH_EXEC;
    }
    let Some(dot) = entry.name.rfind('.') else {
        return GLYPH_FILE;
    };
    if dot == 0 {
        return GLYPH_FILE;
    }
    let ext = entry.name[dot + 1..].to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" => GLYPH_JPG,
        "png" => GLYPH_PNG,
        "gif" => GLYPH_GIF,
        "bmp" | "webp" | "svg" | "tiff" | "tif" | "ico" | "heic" | "avif" => GLYPH_IMAGE,
        "mp3" | "flac" | "wav" | "ogg" | "m4a" | "aac" | "opus" => GLYPH_AUDIO,
        "mp4" | "mkv" | "webm" | "avi" | "mov" | "m4v" | "wmv" | "flv" => GLYPH_VIDEO,
        "zip" | "7z" | "rar" => GLYPH_ZIP,
        "tar" | "gz" | "xz" | "bz2" | "zst" | "tgz" => GLYPH_ARCHIVE,
        "pdf" => GLYPH_PDF,
        "md" | "txt" | "log" | "rtf" => GLYPH_TEXT,
        "doc" | "docx" | "odt" => GLYPH_WORD,
        "xls" | "xlsx" | "ods" | "csv" => GLYPH_XLS,
        "ppt" | "pptx" | "odp" => GLYPH_PPT,
        "html" | "htm" => GLYPH_HTML,
        "css" | "scss" => GLYPH_CSS,
        "js" | "mjs" | "cjs" | "ts" | "tsx" | "jsx" => GLYPH_JS,
        "py" | "pyw" => GLYPH_PY,
        "c" | "h" => GLYPH_C,
        "cpp" | "hpp" | "cc" | "cxx" => GLYPH_CPP,
        "go" => GLYPH_GO,
        "rs" | "zig" | "json" | "yaml" | "yml" | "toml" | "xml" | "sh" | "bash" | "zsh"
        | "fish" | "lua" | "pl" | "rb" | "php" | "java" | "kt" | "swift" => GLYPH_CODE,
        "db" | "sqlite" | "sqlite3" | "sql" => GLYPH_DB,
        _ => GLYPH_FILE,
    }
}

/// Single emoji representing one entry's file type for drag ghosts.
pub fn file_emoji(entry: &DirEntry) -> &'static str {
    if entry.is_dir {
        return "📁";
    }
    if entry.is_symlink {
        return "🔗";
    }
    if entry.is_executable {
        return "⚙";
    }
    let Some(dot) = entry.name.rfind('.') else {
        return "❔";
    };
    if dot == 0 {
        return "❔";
    }
    match entry.name[dot + 1..].to_ascii_lowercase().as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "svg" | "tif" | "tiff" | "ico"
        | "heic" | "avif" => "🖼",
        "mp3" | "flac" | "wav" | "ogg" | "m4a" | "aac" | "opus" => "🎵",
        "mp4" | "mkv" | "webm" | "avi" | "mov" | "m4v" | "wmv" | "flv" => "🎬",
        "zip" | "7z" | "rar" | "tar" | "gz" | "xz" | "bz2" | "zst" | "tgz" => "📦",
        "pdf" => "📕",
        "md" | "txt" | "log" | "rtf" | "doc" | "docx" | "odt" | "xls" | "xlsx" | "ods" | "csv"
        | "ppt" | "pptx" | "odp" => "📄",
        "html" | "htm" | "css" | "scss" | "js" | "mjs" | "cjs" | "ts" | "tsx" | "jsx" | "py"
        | "pyw" | "c" | "h" | "cpp" | "hpp" | "cc" | "cxx" | "go" | "rs" | "zig" | "json"
        | "yaml" | "yml" | "toml" | "xml" | "sh" | "bash" | "zsh" | "fish" | "lua" | "pl"
        | "rb" | "php" | "java" | "kt" | "swift" => "💻",
        _ => "❔",
    }
}

/// Media kind a path names, from its extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    AnimatedImage,
    Audio,
    Video,
    Other,
}

pub fn media_kind(path: &str) -> MediaKind {
    let name = basename(path);
    let Some(dot) = name.rfind('.') else {
        return MediaKind::Other;
    };
    if dot == 0 {
        return MediaKind::Other;
    }
    match name[dot + 1..].to_ascii_lowercase().as_str() {
        "png" | "jpg" | "jpeg" | "bmp" | "svg" | "tif" | "tiff" | "ico" | "heic" | "avif"
        | "jxl" => MediaKind::Image,
        "gif" | "webp" => MediaKind::AnimatedImage,
        "mp3" | "flac" | "wav" | "ogg" | "m4a" | "aac" | "opus" => MediaKind::Audio,
        "mp4" | "mkv" | "webm" | "avi" | "mov" | "m4v" | "wmv" | "flv" => MediaKind::Video,
        _ => MediaKind::Other,
    }
}

/// True for an image a still consumer renders, including animated formats.
pub fn is_still_image(path: &str) -> bool {
    matches!(
        media_kind(path),
        MediaKind::Image | MediaKind::AnimatedImage
    )
}

/// Content type matching Gio's `standard::content-type` for a path.
pub fn guess_mime(path: &str) -> String {
    let name = basename(path);
    if let Ok(meta) = fs::metadata(path) {
        if meta.is_dir() {
            return "inode/directory".to_string();
        }
        if meta.len() == 0 {
            return "application/x-zerosize".to_string();
        }
        let mut head = [0u8; 4096];
        let read = fs::File::open(path)
            .and_then(|mut file| std::io::Read::read(&mut file, &mut head))
            .unwrap_or(0);
        if let Some(content_type) = gio_content_type(&name, Some(&head[..read])) {
            return content_type;
        }
    }
    gio_content_type(&name, None).unwrap_or_else(|| "application/octet-stream".to_string())
}

/// Ask the shared-mime database through Gio; sniffing uses the supplied head.
#[allow(unsafe_code)]
fn gio_content_type(name: &str, data: Option<&[u8]>) -> Option<String> {
    use std::ffi::{CStr, CString, c_char, c_int, c_void};
    #[link(name = "gio-2.0")]
    unsafe extern "C" {
        fn g_content_type_guess(
            filename: *const c_char,
            data: *const u8,
            data_size: usize,
            result_uncertain: *mut c_int,
        ) -> *mut c_char;
    }
    #[link(name = "glib-2.0")]
    unsafe extern "C" {
        fn g_free(memory: *mut c_void);
    }
    let filename = CString::new(name).ok()?;
    let (pointer, length) =
        data.map_or((std::ptr::null(), 0), |bytes| (bytes.as_ptr(), bytes.len()));
    let mut uncertain = 0;
    let result =
        unsafe { g_content_type_guess(filename.as_ptr(), pointer, length, &mut uncertain) };
    if result.is_null() {
        return None;
    }
    let content_type = unsafe { CStr::from_ptr(result) }
        .to_string_lossy()
        .into_owned();
    unsafe {
        g_free(result.cast());
    }
    Some(content_type)
}

pub const GLYPH_FOLDER: &str = "\u{f024b}";
pub const GLYPH_FILE: &str = "\u{f0214}";
pub const GLYPH_TEXT: &str = "\u{f0219}";
pub const GLYPH_IMAGE: &str = "\u{f021f}";
pub const GLYPH_AUDIO: &str = "\u{f0223}";
pub const GLYPH_VIDEO: &str = "\u{f022b}";
pub const GLYPH_ARCHIVE: &str = "\u{f003c}";
pub const GLYPH_PDF: &str = "\u{f0226}";
pub const GLYPH_CODE: &str = "\u{f022e}";
pub const GLYPH_EXEC: &str = "\u{f08c6}";
pub const GLYPH_LINK: &str = "\u{f0337}";
pub const GLYPH_DB: &str = "\u{f01bc}";
pub const GLYPH_HTML: &str = "\u{f031d}";
pub const GLYPH_CSS: &str = "\u{f031c}";
pub const GLYPH_JS: &str = "\u{f031e}";
pub const GLYPH_PY: &str = "\u{f0320}";
pub const GLYPH_C: &str = "\u{f0671}";
pub const GLYPH_CPP: &str = "\u{f0672}";
pub const GLYPH_GO: &str = "\u{f07d3}";
pub const GLYPH_JPG: &str = "\u{f0225}";
pub const GLYPH_PNG: &str = "\u{f0e2d}";
pub const GLYPH_GIF: &str = "\u{f0d78}";
pub const GLYPH_ZIP: &str = "\u{f05c4}";
pub const GLYPH_WORD: &str = "\u{f022c}";
pub const GLYPH_XLS: &str = "\u{f021b}";
pub const GLYPH_PPT: &str = "\u{f0227}";

/// Every glyph `glyph_for` can return, used to size the fixed row icon cell.
pub const ROW_GLYPHS: &[&str] = &[
    GLYPH_FOLDER,
    GLYPH_FILE,
    GLYPH_TEXT,
    GLYPH_IMAGE,
    GLYPH_AUDIO,
    GLYPH_VIDEO,
    GLYPH_ARCHIVE,
    GLYPH_PDF,
    GLYPH_CODE,
    GLYPH_EXEC,
    GLYPH_LINK,
    GLYPH_DB,
    GLYPH_HTML,
    GLYPH_CSS,
    GLYPH_JS,
    GLYPH_PY,
    GLYPH_C,
    GLYPH_CPP,
    GLYPH_GO,
    GLYPH_JPG,
    GLYPH_PNG,
    GLYPH_GIF,
    GLYPH_ZIP,
    GLYPH_WORD,
    GLYPH_XLS,
    GLYPH_PPT,
];

/// Clean a directory or file name: strip slashes and NULs, then trim.
pub fn clean_name(name: &str) -> String {
    name.replace(['/', '\0'], "").trim().to_string()
}

/// A valid single path component for a rename.
pub fn valid_rename_target(name: &str) -> bool {
    let clean = name.trim();
    !clean.is_empty()
        && clean != "."
        && clean != ".."
        && !clean.contains('/')
        && !clean.contains('\0')
}

/// Reduce an error message to one status-bar line.
pub fn friendly_error(message: &str) -> String {
    let mut clean = message.trim().to_string();
    if let Some(pos) = find_ci(&clean, "ErrorEnum:") {
        clean = clean[pos + "ErrorEnum:".len()..].trim().to_string();
    }
    if let Some(pos) = find_ci(&clean, "Error calling method") {
        let rest = &clean[pos + "Error calling method".len()..];
        if let Some(colon) = rest.find(':') {
            clean = rest[colon + 1..].trim().to_string();
        }
    }
    if let Some(pos) = find_ci(&clean, "g-file-error-quark:") {
        clean = clean[pos + "g-file-error-quark:".len()..]
            .trim()
            .to_string();
    }
    let short: String = clean.chars().take(140).collect();
    if short.is_empty() {
        "operation failed".to_string()
    } else {
        tinshell_ui::footer_flash::house_message(short)
    }
}

fn io_error_message(error: &std::io::Error) -> String {
    match error.kind() {
        std::io::ErrorKind::NotFound => "no such file or directory".to_string(),
        std::io::ErrorKind::PermissionDenied => "permission denied".to_string(),
        std::io::ErrorKind::AlreadyExists => "file exists".to_string(),
        _ => error.to_string(),
    }
}

pub fn friendly_error_for(error: &std::io::Error) -> String {
    friendly_error(&io_error_message(error))
}

fn find_ci(haystack: &str, needle: &str) -> Option<usize> {
    let lower = haystack.to_lowercase();
    lower.find(&needle.to_lowercase())
}

/// Expand a leading tilde to the home directory; other text is unchanged.
pub fn expand_tilde(input: &str, home: &str) -> String {
    if let Some(rest) = input.strip_prefix('~') {
        format!("{home}{rest}")
    } else {
        input.to_string()
    }
}

/// Resolve a typed path to an absolute canonical form.
pub fn absolute_path(raw: &str, home: &str) -> String {
    let trimmed = raw.trim();
    let mut text = if trimmed.is_empty() {
        "~".to_string()
    } else {
        trimmed.to_string()
    };
    if let Some(rest) = text.strip_prefix("file://") {
        let rest = rest.strip_prefix("localhost").unwrap_or(rest);
        text = percent_decode(rest);
    }
    let expanded = expand_tilde(&text, home);
    let cwd = std::env::current_dir()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| home.to_string());
    canonicalize_filename(&expanded, &cwd)
}

fn canonicalize_filename(input: &str, cwd: &str) -> String {
    let absolute = if input.starts_with('/') {
        input.to_string()
    } else if cwd.is_empty() {
        format!("/{input}")
    } else {
        format!("{cwd}/{input}")
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in absolute.split('/') {
        match part {
            "" | "." => continue,
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", parts.join("/"))
    }
}

pub fn join(dir: &str, name: &str) -> String {
    if dir == "/" {
        format!("/{name}")
    } else if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// True for root-equivalent paths: empty or made only of slashes.
pub fn is_filesystem_root(path: &str) -> bool {
    path.is_empty() || path.bytes().all(|byte| byte == b'/')
}

/// Parent directory path; the root is its own parent.
pub fn dirname(path: &str) -> String {
    if is_filesystem_root(path) {
        return "/".to_string();
    }
    let trimmed = path.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(0) => "/".to_string(),
        Some(index) => trimmed[..index].to_string(),
        None => ".".to_string(),
    }
}

pub fn basename(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return "/".to_string();
    }
    match trimmed.rfind('/') {
        Some(index) => trimmed[index + 1..].to_string(),
        None => trimmed.to_string(),
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) =
                (hex_value(bytes[index + 1]), hex_value(bytes[index + 2]))
        {
            out.push((high << 4) | low);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn percent_encode_path(path: &str) -> String {
    let mut out = String::new();
    for &byte in path.as_bytes() {
        let keep = byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/');
        if keep {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Gate a path before navigating: only a readable directory passes.
pub fn check_dir(path: &str) -> Result<(), String> {
    fs::read_dir(path)
        .map(|_| ())
        .map_err(|error| friendly_error_for(&error))
}

/// Query free and total bytes for the filesystem holding `path`.
pub fn free_space(path: &str) -> Option<FreeSpace> {
    let output = Command::new("df")
        .args(["-B1", "--output=avail,size", "--", path])
        .env("LC_ALL", "C")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let line = text.lines().rev().find(|line| !line.trim().is_empty())?;
    let mut parts = line.split_whitespace();
    if line.trim_start().starts_with("Avail") {
        return None;
    }
    let free = parts.next()?.parse::<u64>().ok()?;
    let total = parts.next()?.parse::<u64>().ok()?;
    if total == 0 {
        return None;
    }
    Some(FreeSpace { free, total })
}

/// Create one directory at `path`.
pub fn mkdir_path(path: &str) -> Result<(), String> {
    fs::create_dir(path).map_err(|error| friendly_error_for(&error))
}

/// Resolve the collision target for renaming `from` to `new_name`.
pub fn rename_target_conflict(from: &str, new_name: &str) -> Result<Option<String>, String> {
    if !valid_rename_target(new_name) {
        return Err("invalid name".to_string());
    }
    let clean = new_name.trim();
    let target = join(&dirname(from), clean);
    if target == from {
        return Ok(None);
    }
    if fs::symlink_metadata(&target).is_ok() {
        Ok(Some(target))
    } else {
        Ok(None)
    }
}

/// Rename one entry inside its parent directory; existing targets are refused.
pub fn rename_path(from: &str, new_name: &str) -> Result<(), String> {
    if rename_target_conflict(from, new_name)?.is_some() {
        return Err("file exists".to_string());
    }
    let clean = new_name.trim();
    let target = join(&dirname(from), clean);
    if target == from {
        return Ok(());
    }
    fs::rename(from, &target).map_err(|error| friendly_error_for(&error))
}

/// Rename one entry, explicitly replacing an existing non-directory target.
pub fn rename_path_overwrite(from: &str, new_name: &str) -> Result<(), String> {
    if !valid_rename_target(new_name) {
        return Err("invalid name".to_string());
    }
    let clean = new_name.trim();
    let target = join(&dirname(from), clean);
    if target == from {
        return Ok(());
    }
    match fs::rename(from, &target) {
        Ok(()) => Ok(()),
        Err(_) => {
            if let Ok(meta) = fs::symlink_metadata(&target) {
                if meta.is_dir() {
                    return Err("file exists".to_string());
                }
                fs::remove_file(&target).map_err(|error| friendly_error_for(&error))?;
            }
            fs::rename(from, &target).map_err(|error| friendly_error_for(&error))
        }
    }
}

const INTERNAL_MOUNT_TYPES: &[&str] = &[
    "tmpfs",
    "devtmpfs",
    "proc",
    "sysfs",
    "rootfs",
    "devpts",
    "cgroup",
    "cgroup2",
    "mqueue",
    "securityfs",
    "debugfs",
    "tracefs",
    "pstore",
    "bpf",
    "configfs",
    "fusectl",
    "efivarfs",
    "autofs",
    "ramfs",
];

fn mount_type_for(path: &str) -> Option<String> {
    let text = fs::read_to_string("/proc/self/mountinfo").ok()?;
    let mut best: Option<(usize, String)> = None;
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let mount_point = fields.nth(4)?;
        let rest: Vec<&str> = fields.collect();
        let sep = rest.iter().position(|field| *field == "-")?;
        let fstype = *rest.get(sep + 1)?;
        let decoded = percent_decode(mount_point);
        let matches = if decoded == "/" {
            path.starts_with('/')
        } else {
            path == decoded || path.starts_with(&format!("{decoded}/"))
        };
        if matches && best.as_ref().is_none_or(|(len, _)| decoded.len() > *len) {
            best = Some((decoded.len(), fstype.to_string()));
        }
    }
    best.map(|(_, fstype)| fstype)
}

/// Move one entry into the freedesktop trash directory under `data_home`.
pub fn trash_path(path: &str, data_home: &str) -> Result<(), String> {
    if let Some(mount_type) = mount_type_for(path)
        && INTERNAL_MOUNT_TYPES.contains(&mount_type.as_str())
    {
        return Err("trashing on system internal mounts is not supported".to_string());
    }
    trash_into(path, &join(data_home, "Trash"))
}

/// Move one entry into an explicit trash root holding `files` and `info`.
pub fn trash_into(path: &str, trash_root: &str) -> Result<(), String> {
    let files_dir = join(trash_root, "files");
    let info_dir = join(trash_root, "info");
    fs::create_dir_all(&files_dir).map_err(|error| friendly_error_for(&error))?;
    fs::create_dir_all(&info_dir).map_err(|error| friendly_error_for(&error))?;
    let original_name = basename(path);
    let mut candidate = original_name.clone();
    if Path::new(&join(&files_dir, &candidate)).exists()
        || Path::new(&join(&info_dir, &format!("{candidate}.trashinfo"))).exists()
    {
        let mut counter = 2u32;
        loop {
            candidate = format!("{original_name}.{counter}");
            if !Path::new(&join(&files_dir, &candidate)).exists()
                && !Path::new(&join(&info_dir, &format!("{candidate}.trashinfo"))).exists()
            {
                break;
            }
            counter += 1;
        }
    }
    let target = join(&files_dir, &candidate);
    let info_path = join(&info_dir, &format!("{candidate}.trashinfo"));
    let now = now_ms();
    let (year, month, day, hour, minute, second) = utc_parts(now);
    let info = format!(
        "[Trash Info]\nPath={}\nDeletionDate={year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}\n",
        percent_encode_path(path)
    );
    fs::write(&info_path, info).map_err(|error| friendly_error_for(&error))?;
    if let Err(error) = fs::rename(path, &target) {
        let _ = fs::remove_file(&info_path);
        return Err(friendly_error_for(&error));
    }
    Ok(())
}

/// Copy one entry to `target`. Existing targets are refused unless
/// `overwrite` is set; existing directories merge when both sides are
/// directories and symlinks are copied as links.
pub fn copy_path(from: &str, target: &str, overwrite: bool) -> Result<(), String> {
    let meta = fs::symlink_metadata(from).map_err(|error| friendly_error_for(&error))?;
    let file_type = meta.file_type();
    let existing = fs::symlink_metadata(target).ok();
    if let Some(existing) = &existing {
        if !overwrite {
            return Err("file exists".to_string());
        }
        if existing.is_dir() && !file_type.is_dir() {
            return Err("file exists".to_string());
        }
        if !existing.is_dir() && file_type.is_dir() {
            return Err("file exists".to_string());
        }
        if !existing.is_dir() {
            fs::remove_file(target).map_err(|error| friendly_error_for(&error))?;
        }
    }
    if file_type.is_symlink() {
        let link = fs::read_link(from).map_err(|error| friendly_error_for(&error))?;
        std::os::unix::fs::symlink(link, target).map_err(|error| friendly_error_for(&error))?;
        return Ok(());
    }
    if file_type.is_dir() {
        if existing.is_none() {
            fs::create_dir(target).map_err(|error| friendly_error_for(&error))?;
        }
        let read = fs::read_dir(from).map_err(|error| friendly_error_for(&error))?;
        for entry in read {
            let entry = entry.map_err(|error| friendly_error_for(&error))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            copy_path(&join(from, &name), &join(target, &name), overwrite)?;
        }
        fs::set_permissions(target, meta.permissions())
            .map_err(|error| friendly_error_for(&error))?;
        return Ok(());
    }
    if file_type.is_file() {
        fs::copy(from, target).map_err(|error| friendly_error_for(&error))?;
        return Ok(());
    }
    Err("unsupported file type".to_string())
}

/// Move one entry to `target`, falling back to copy and delete on a
/// cross-device rename. Existing targets are replaced when `overwrite` is set.
pub fn move_path(from: &str, target: &str, overwrite: bool) -> Result<(), String> {
    move_path_with(from, target, overwrite, |source, destination| {
        fs::rename(source, destination)
    })
}

fn move_path_with(
    from: &str,
    target: &str,
    overwrite: bool,
    rename: impl Fn(&str, &str) -> std::io::Result<()>,
) -> Result<(), String> {
    if from == target {
        return Ok(());
    }
    if overwrite && fs::symlink_metadata(target).is_ok() {
        delete_path(target)?;
    }
    match rename(from, target) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => {
            copy_path(from, target, overwrite)?;
            delete_path(from)?;
            Ok(())
        }
        Err(error) => Err(friendly_error_for(&error)),
    }
}

/// Delete one entry permanently without following symlinks.
pub fn delete_path(path: &str) -> Result<(), String> {
    let meta = fs::symlink_metadata(path).map_err(|error| friendly_error_for(&error))?;
    let result = if meta.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    };
    result.map_err(|error| friendly_error_for(&error))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tinshell-files-fs-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn entry(name: &str, kind: EntryKind) -> DirEntry {
        DirEntry {
            name: name.into(),
            display_name: name.into(),
            path: format!("/tmp/{name}"),
            kind,
            is_dir: kind == EntryKind::Directory,
            is_symlink: kind == EntryKind::Symlink,
            is_executable: false,
            hidden: name.starts_with('.'),
            size: 0,
            modified_ms: 0,
        }
    }

    #[test]
    fn sort_policy_reads_config_and_orders_directories_first() {
        let store = ConfigStore::new(
            "/nonexistent/files.json",
            crate::config::schema(),
            crate::config::defaults(),
        );
        let policy = SortPolicy::from_store(&store);
        assert!(policy.dirs_first);
        assert!(policy.show_size);
        assert!(policy.show_modified);
        let mut entries = vec![
            entry("z.txt", EntryKind::File),
            entry("a", EntryKind::Directory),
            entry("b.txt", EntryKind::File),
        ];
        policy.sort(&mut entries);
        let names: Vec<&str> = entries.iter().map(|item| item.name.as_str()).collect();
        assert_eq!(names, vec!["a", "b.txt", "z.txt"]);
    }

    #[test]
    fn sort_orders_by_size_and_modified_with_name_tiebreak() {
        let mut first = entry("a.txt", EntryKind::File);
        first.size = 10;
        first.modified_ms = 1000;
        let mut second = entry("b.txt", EntryKind::File);
        second.size = 20;
        second.modified_ms = 1000;
        let mut third = entry("c.txt", EntryKind::File);
        third.size = 20;
        third.modified_ms = 2000;
        let dir = entry("folder", EntryKind::Directory);
        let policy = SortPolicy {
            dirs_first: true,
            show_size: true,
            show_modified: true,
        };
        let mut entries = vec![first.clone(), second.clone(), third.clone(), dir.clone()];
        policy.sort_with(
            &mut entries,
            SortOrder {
                key: SortKey::Size,
                ascending: false,
            },
        );
        let names: Vec<&str> = entries.iter().map(|item| item.name.as_str()).collect();
        assert_eq!(names, vec!["folder", "b.txt", "c.txt", "a.txt"]);
        let mut entries = vec![first, second, third, dir];
        policy.sort_with(
            &mut entries,
            SortOrder {
                key: SortKey::Modified,
                ascending: true,
            },
        );
        let names: Vec<&str> = entries.iter().map(|item| item.name.as_str()).collect();
        assert_eq!(names, vec!["folder", "a.txt", "b.txt", "c.txt"]);
        let mut entries = vec![
            entry("zeta", EntryKind::File),
            entry("Alpha", EntryKind::File),
            entry("beta", EntryKind::File),
        ];
        policy.sort_with(
            &mut entries,
            SortOrder {
                key: SortKey::Name,
                ascending: false,
            },
        );
        let names: Vec<&str> = entries.iter().map(|item| item.name.as_str()).collect();
        assert_eq!(names, vec!["zeta", "beta", "Alpha"]);
    }

    #[test]
    fn listing_keeps_symlinks_hidden_entries_and_reports_errors() {
        let dir = scratch("listing");
        fs::create_dir(dir.join("sub")).unwrap();
        fs::write(dir.join("note.txt"), b"hello").unwrap();
        fs::write(dir.join(".secret"), b"x").unwrap();
        let mut executable = fs::File::create(dir.join("run.sh")).unwrap();
        use std::io::Write;
        executable.write_all(b"#!/bin/sh\n").unwrap();
        fs::set_permissions(dir.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
        symlink(dir.join("note.txt"), dir.join("link")).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let entries = list_dir(&path).unwrap();
        let names: Vec<&str> = entries.iter().map(|item| item.name.as_str()).collect();
        assert!(names.contains(&"sub"));
        assert!(names.contains(&"note.txt"));
        assert!(names.contains(&".secret"));
        assert!(names.contains(&"link"));
        let link = entries.iter().find(|item| item.name == "link").unwrap();
        assert!(link.is_symlink);
        assert!(!link.is_dir);
        assert_eq!(glyph_for(link), GLYPH_LINK);
        let hidden = entries.iter().find(|item| item.name == ".secret").unwrap();
        assert!(hidden.hidden);
        let script = entries.iter().find(|item| item.name == "run.sh").unwrap();
        assert!(script.is_executable);
        assert_eq!(glyph_for(script), GLYPH_EXEC);
        let folder = entries.iter().find(|item| item.name == "sub").unwrap();
        assert!(folder.is_dir);
        assert_eq!(glyph_for(folder), GLYPH_FOLDER);
        assert_eq!(listing_size_text(folder), "");
        let note = entries.iter().find(|item| item.name == "note.txt").unwrap();
        assert_eq!(note.size, 5);
        assert_eq!(listing_size_text(note), "5 B");
        assert_eq!(glyph_for(note), GLYPH_TEXT);
        assert_eq!(
            dir.join("missing").to_string_lossy(),
            format!("{path}/missing")
        );
        let missing = list_dir(&format!("{path}/missing")).unwrap_err();
        let expected: String =
            format!("error opening directory '{path}/missing': no such file or directory")
                .chars()
                .take(140)
                .collect();
        assert_eq!(missing, expected);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn cancellable_listing_stops_when_cancelled() {
        let dir = scratch("cancel");
        for index in 0..10 {
            fs::write(dir.join(format!("f{index}")), b"x").unwrap();
        }
        let cancel = AtomicBool::new(true);
        let result = list_dir_cancellable(&dir.to_string_lossy(), &cancel);
        assert_eq!(result, Err(ListError::Cancelled));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn formats_bytes_dates_and_glyphs() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1024), "1.0 KiB");
        assert_eq!(format_bytes(1536), "1.5 KiB");
        assert_eq!(format_bytes(1024 * 1024), "1.0 MiB");
        assert_eq!(format_bytes(1024 * 1024 * 1024), "1.0 GiB");
        assert_eq!(format_bytes(150 * 1024), "150 KiB");
        assert_eq!(format_details_bytes(1536), "1.5 KiB");
        assert_eq!(format_details_bytes(12 * 1024 * 1024), "12 MiB");
        assert_eq!(format_date_with_offset(0, 2026, 0), "");
        assert_eq!(
            format_date_with_offset(1_735_689_600_000, 2026, 0),
            "01 Jan 2025"
        );
        assert_eq!(
            format_date_with_offset(1_735_689_600_000, 2025, 0),
            "01 Jan"
        );
        assert_eq!(
            format_modified_with_offset(1_735_689_600_000, 0),
            Some("1 Jan 2025 00:00".to_string())
        );
        assert_eq!(
            format_date_with_offset(1_735_689_600_000, 2026, -25_200),
            "31 Dec 2024"
        );
        assert_eq!(
            format_modified_with_offset(1_735_689_600_000, -25_200),
            Some("31 Dec 2024 17:00".to_string())
        );
        assert_eq!(
            format_modified_with_offset(1_735_689_600_000, 19_800),
            Some("1 Jan 2025 05:30".to_string())
        );
        let mut item = entry("photo.PNG", EntryKind::File);
        item.size = 15;
        assert_eq!(glyph_for(&item), GLYPH_PNG);
        item.name = "clip.gif".into();
        item.display_name = "clip.gif".into();
        assert_eq!(glyph_for(&item), GLYPH_GIF);
        item.name = "movie.mkv".into();
        assert_eq!(glyph_for(&item), GLYPH_VIDEO);
        item.name = "archive.rs".into();
        assert_eq!(glyph_for(&item), GLYPH_CODE);
        item.name = "unknown.zzz".into();
        assert_eq!(glyph_for(&item), GLYPH_FILE);
        item.name = ".bashrc".into();
        assert_eq!(glyph_for(&item), GLYPH_FILE);
        assert_eq!(guess_mime("/tmp/photo.PNG"), "image/png");
        assert_eq!(guess_mime("/tmp/readme.md"), "text/markdown");
        assert_eq!(guess_mime("/tmp/.bashrc"), "application/octet-stream");
        let dir = scratch("mime");
        let root = dir.to_string_lossy().into_owned();
        fs::write(join(&root, "empty.txt"), b"").unwrap();
        fs::write(join(&root, "note.md"), b"# title\n").unwrap();
        fs::write(join(&root, "app.js"), b"console.log(1)\n").unwrap();
        fs::write(join(&root, "run.sh"), b"#!/bin/sh\necho x\n").unwrap();
        fs::write(join(&root, "sniffed.dat"), b"hello world\n").unwrap();
        fs::write(join(&root, "unknown"), b"plain text\n").unwrap();
        fs::create_dir(join(&root, "folder")).unwrap();
        assert_eq!(
            guess_mime(&join(&root, "empty.txt")),
            "application/x-zerosize"
        );
        assert_eq!(guess_mime(&join(&root, "note.md")), "text/markdown");
        assert_eq!(guess_mime(&join(&root, "app.js")), "text/javascript");
        assert_eq!(guess_mime(&join(&root, "run.sh")), "text/x-shellscript");
        assert_eq!(guess_mime(&join(&root, "sniffed.dat")), "text/plain");
        assert_eq!(guess_mime(&join(&root, "unknown")), "text/plain");
        assert_eq!(guess_mime(&join(&root, "folder")), "inode/directory");
        fs::remove_dir_all(dir).unwrap();
        assert!(is_still_image("/tmp/a.gif"));
        assert!(!is_still_image("/tmp/a.mp4"));
    }

    #[test]
    fn path_helpers_expand_tilde_uris_and_parents() {
        let fake_cwd = "/work";
        assert_eq!(absolute_path("~/a/../b", "/tmp/t"), "/tmp/t/b");
        assert_eq!(
            canonicalize_filename("/tmp/t/./a//b/..", fake_cwd),
            "/tmp/t/a"
        );
        assert_eq!(canonicalize_filename("/../..", fake_cwd), "/");
        assert_eq!(expand_tilde("~/x", "/tmp/t"), "/tmp/t/x");
        assert_eq!(expand_tilde("~", "/tmp/t"), "/tmp/t");
        assert_eq!(
            absolute_path("file:///tmp/t/My%20File.txt", "/tmp/t"),
            "/tmp/t/My File.txt"
        );
        assert_eq!(dirname("/"), "/");
        assert_eq!(dirname("//"), "/");
        assert_eq!(dirname(""), "/");
        assert_eq!(dirname("/tmp/t"), "/tmp");
        assert!(is_filesystem_root("/"));
        assert!(is_filesystem_root("//"));
        assert!(is_filesystem_root(""));
        assert!(!is_filesystem_root("/tmp"));
        assert_eq!(dirname("/tmp/t/"), "/tmp");
        assert_eq!(basename("/tmp/t/notes.txt"), "notes.txt");
        assert_eq!(basename("/"), "/");
        assert_eq!(join("/", "x"), "/x");
        assert_eq!(join("/tmp", "x"), "/tmp/x");
        assert_eq!(percent_encode_path("/a b/c"), "/a%20b/c");
        assert_eq!(percent_decode("/a%20b/c"), "/a b/c");
    }

    #[test]
    fn mutations_create_rename_and_delete_generated_entries() {
        let dir = scratch("mutations");
        let root = dir.to_string_lossy().into_owned();
        mkdir_path(&join(&root, "made")).unwrap();
        assert!(Path::new(&join(&root, "made")).is_dir());
        assert!(mkdir_path(&join(&root, "made")).is_err());
        assert_eq!(
            mkdir_path(&join(&root, "missing/x")).unwrap_err(),
            "no such file or directory"
        );
        fs::write(join(&root, "a.txt"), b"one").unwrap();
        fs::write(join(&root, "b.txt"), b"two").unwrap();
        rename_path(&join(&root, "a.txt"), "renamed.txt").unwrap();
        assert!(!Path::new(&join(&root, "a.txt")).exists());
        assert!(Path::new(&join(&root, "renamed.txt")).exists());
        assert_eq!(
            rename_path(&join(&root, "renamed.txt"), "bad/name").unwrap_err(),
            "invalid name"
        );
        assert_eq!(
            rename_path(&join(&root, "renamed.txt"), "").unwrap_err(),
            "invalid name"
        );
        assert_eq!(
            rename_path(&join(&root, "renamed.txt"), "..").unwrap_err(),
            "invalid name"
        );
        assert_eq!(
            rename_path(&join(&root, "renamed.txt"), "b.txt").unwrap_err(),
            "file exists"
        );
        assert_eq!(fs::read(join(&root, "b.txt")).unwrap(), b"two");
        rename_path_overwrite(&join(&root, "renamed.txt"), "b.txt").unwrap();
        assert_eq!(fs::read(join(&root, "b.txt")).unwrap(), b"one");
        delete_path(&join(&root, "b.txt")).unwrap();
        assert!(!Path::new(&join(&root, "b.txt")).exists());
        delete_path(&join(&root, "made")).unwrap();
        assert!(!Path::new(&join(&root, "made")).exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn copy_path_copies_files_directories_and_symlinks_without_silent_overwrite() {
        let dir = scratch("copy");
        let root = dir.to_string_lossy().into_owned();
        let source = join(&root, "a.txt");
        let target = join(&root, "b.txt");
        fs::write(&source, b"one").unwrap();
        fs::write(&target, b"keep").unwrap();
        copy_path(&source, &target, false).unwrap_err();
        assert_eq!(fs::read(&target).unwrap(), b"keep");
        fs::write(&source, b"two").unwrap();
        copy_path(&source, &target, true).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"two");

        let source_dir = join(&root, "tree");
        fs::create_dir(&source_dir).unwrap();
        fs::write(join(&source_dir, "nested.txt"), b"nested").unwrap();
        let copied_dir = join(&root, "tree-copy");
        copy_path(&source_dir, &copied_dir, false).unwrap();
        assert_eq!(
            fs::read(join(&copied_dir, "nested.txt")).unwrap(),
            b"nested"
        );
        copy_path(&source_dir, &copied_dir, false).unwrap_err();
        copy_path(&source, &copied_dir, true).unwrap_err();
        copy_path(&source_dir, &target, true).unwrap_err();

        let link = join(&root, "link.txt");
        symlink("a.txt", &link).unwrap();
        let copied_link = join(&root, "link-copy.txt");
        copy_path(&link, &copied_link, false).unwrap();
        assert!(
            fs::symlink_metadata(&copied_link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            fs::read_link(&copied_link).unwrap(),
            std::path::PathBuf::from("a.txt")
        );
        assert_eq!(
            copy_path(&join(&root, "missing"), &join(&root, "x"), false).unwrap_err(),
            "no such file or directory"
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn trash_into_writes_trashinfo_and_avoids_name_collisions() {
        let dir = scratch("trash");
        let trash_root = dir.join("Trash");
        let trash_root_str = trash_root.to_string_lossy().into_owned();
        let one = dir.join("draft.txt");
        fs::write(&one, b"one").unwrap();
        trash_into(&one.to_string_lossy(), &trash_root_str).unwrap();
        assert!(!one.exists());
        assert_eq!(
            fs::read(trash_root.join("files").join("draft.txt")).unwrap(),
            b"one"
        );
        let info = fs::read_to_string(trash_root.join("info").join("draft.txt.trashinfo")).unwrap();
        assert!(info.starts_with("[Trash Info]\nPath="));
        assert!(info.contains(&percent_encode_path(&one.to_string_lossy())));
        assert!(info.contains("DeletionDate="));

        let two = dir.join("draft.txt");
        fs::write(&two, b"two").unwrap();
        trash_into(&two.to_string_lossy(), &trash_root_str).unwrap();
        assert_eq!(
            fs::read(trash_root.join("files").join("draft.txt.2")).unwrap(),
            b"two"
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn system_internal_mount_refuses_trash() {
        let dir = scratch("trash-mount");
        let file = dir.join("item.txt");
        fs::write(&file, b"x").unwrap();
        let result = trash_path(&file.to_string_lossy(), &dir.to_string_lossy());
        if mount_type_for(&file.to_string_lossy()).as_deref() == Some("tmpfs") {
            assert_eq!(
                result.unwrap_err(),
                "trashing on system internal mounts is not supported"
            );
            assert!(file.exists());
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn file_emoji_maps_categories_for_drag_ghosts() {
        let item = |name: &str| entry(name, EntryKind::File);
        assert_eq!(file_emoji(&entry("folder", EntryKind::Directory)), "📁");
        assert_eq!(file_emoji(&entry("link", EntryKind::Symlink)), "🔗");
        let mut executable = item("run");
        executable.is_executable = true;
        assert_eq!(file_emoji(&executable), "⚙");
        for (name, expected) in [
            ("shot.png", "🖼"),
            ("clip.mp4", "🎬"),
            ("song.flac", "🎵"),
            ("bundle.zip", "📦"),
            ("paper.pdf", "📕"),
            ("notes.md", "📄"),
            ("main.rs", "💻"),
            ("mystery.bin", "❔"),
            ("README", "❔"),
        ] {
            assert_eq!(file_emoji(&item(name)), expected, "{name}");
        }
    }

    #[test]
    fn move_path_renames_copies_overwrites_and_falls_back_across_devices() {
        let dir = scratch("move");
        let source = dir.join("draft.txt");
        fs::write(&source, b"new").unwrap();
        let target = dir.join("moved.txt");
        move_path(&source.to_string_lossy(), &target.to_string_lossy(), false).unwrap();
        assert!(!source.exists());
        assert_eq!(fs::read(&target).unwrap(), b"new");

        let replace = dir.join("replace.txt");
        fs::write(&replace, b"second").unwrap();
        let existing = dir.join("existing.txt");
        fs::write(&existing, b"old").unwrap();
        move_path(
            &replace.to_string_lossy(),
            &existing.to_string_lossy(),
            true,
        )
        .unwrap();
        assert!(!replace.exists());
        assert_eq!(fs::read(&existing).unwrap(), b"second");

        let cross = dir.join("cross.txt");
        fs::write(&cross, b"cross-device").unwrap();
        let fallback = dir.join("fallback.txt");
        move_path_with(
            &cross.to_string_lossy(),
            &fallback.to_string_lossy(),
            false,
            |_, _| {
                Err(std::io::Error::new(
                    std::io::ErrorKind::CrossesDevices,
                    "exdev",
                ))
            },
        )
        .unwrap();
        assert!(!cross.exists(), "cross-device fallback removes the source");
        assert_eq!(fs::read(&fallback).unwrap(), b"cross-device");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn free_space_reports_positive_totals_for_generated_dir() {
        let dir = scratch("free-space");
        let space = free_space(&dir.to_string_lossy());
        if let Some(space) = space {
            assert!(space.total > 0);
            assert!(space.free <= space.total);
        }
        let _ = fs::remove_dir_all(dir);
    }
}
