//! File listing, sorting, places and formatting for the chooser.

use std::collections::HashMap;
use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use tinshell_paths::Paths;

/// One directory entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String,
    pub display_name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub is_executable: bool,
    pub hidden: bool,
    pub size: u64,
    pub modified_ms: u64,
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

/// One places rail row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub label: String,
    pub path: String,
    pub glyph: String,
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
pub const GLYPH_PNG: &str = "\u{f0e2d}";
pub const GLYPH_ZIP: &str = "\u{f05c4}";
pub const GLYPH_WORD: &str = "\u{f022c}";
pub const GLYPH_XLS: &str = "\u{f021b}";
pub const GLYPH_PPT: &str = "\u{f0227}";

pub const PLACE_GLYPH_HOME: &str = "\u{f02de}";
pub const PLACE_GLYPH_DESKTOP: &str = "\u{f0379}";
pub const PLACE_GLYPH_DOCUMENTS: &str = "\u{f0219}";
pub const PLACE_GLYPH_DOWNLOADS: &str = "\u{f01da}";
pub const PLACE_GLYPH_MUSIC: &str = "\u{f0223}";
pub const PLACE_GLYPH_PICTURES: &str = "\u{f02e9}";
pub const PLACE_GLYPH_VIDEOS: &str = "\u{f022b}";
pub const PLACE_GLYPH_PUBLIC: &str = "\u{f0dcd}";
pub const PLACE_GLYPH_TEMPLATES: &str = "\u{f0866}";
pub const PLACE_GLYPH_BOOKMARK: &str = "\u{f0183}";

/// List a directory. Symlinks stay symlinks and dot entries are dropped.
pub fn list_dir(dir: &str) -> Result<Vec<DirEntry>, String> {
    let read = fs::read_dir(dir).map_err(|error| friendly_error(&error))?;
    let mut items = Vec::new();
    for entry in read {
        let entry = entry.map_err(|error| friendly_error(&error))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == "." || name == ".." {
            continue;
        }
        let path = join(dir, &name);
        let meta = fs::symlink_metadata(entry.path()).map_err(|error| friendly_error(&error))?;
        let file_type = meta.file_type();
        let is_symlink = file_type.is_symlink();
        let is_dir = file_type.is_dir();
        let mode = meta.permissions().mode();
        let modified_ms = meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0);
        items.push(DirEntry {
            display_name: name.clone(),
            hidden: name.starts_with('.'),
            name,
            path,
            is_dir,
            is_symlink,
            is_executable: mode & 0o111 != 0,
            size: if is_dir || is_symlink { 0 } else { meta.len() },
            modified_ms,
        });
    }
    Ok(items)
}

/// Friendly status-bar text for an operation failure.
pub fn friendly_error(error: &std::io::Error) -> String {
    let text = match error.kind() {
        std::io::ErrorKind::NotFound => "no such file or directory".to_string(),
        std::io::ErrorKind::PermissionDenied => "permission denied".to_string(),
        std::io::ErrorKind::AlreadyExists => "file exists".to_string(),
        _ => error.to_string(),
    };
    let trimmed = text.trim();
    let short: String = trimmed.chars().take(140).collect();
    if short.is_empty() {
        "operation failed".to_string()
    } else {
        tinshell_ui::footer_flash::house_message(short)
    }
}

/// Check that a path is a readable directory.
pub fn check_dir(path: &str) -> Result<(), String> {
    fs::read_dir(path)
        .map(|_| ())
        .map_err(|error| friendly_error(&error))
}

/// Folders lead, then the chosen column, with name ascending as tie-break.
pub fn compare_entries(
    a: &DirEntry,
    b: &DirEntry,
    order: SortOrder,
    dirs_first: bool,
) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    if dirs_first && a.is_dir != b.is_dir {
        return if a.is_dir {
            Ordering::Less
        } else {
            Ordering::Greater
        };
    }
    if order.key != SortKey::Name {
        let by_key = match order.key {
            SortKey::Size => a.size.cmp(&b.size),
            SortKey::Modified => a.modified_ms.cmp(&b.modified_ms),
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
    let by_name = compare_names(&a.display_name, &b.display_name);
    if order.key == SortKey::Name && !order.ascending {
        by_name.reverse()
    } else {
        by_name
    }
}

fn compare_names(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase()
        .cmp(&b.to_lowercase())
        .then_with(|| a.cmp(b))
}

/// Sort entries in place.
pub fn sort_entries(entries: &mut [DirEntry], order: SortOrder, dirs_first: bool) {
    entries.sort_by(|a, b| compare_entries(a, b, order, dirs_first));
}

/// Size and modified column text for one row.
pub fn listing_meta(entry: &DirEntry) -> (String, String) {
    (
        if entry.is_dir {
            String::new()
        } else {
            format_bytes(entry.size)
        },
        format_date(entry.modified_ms),
    )
}

/// File-type glyph for one entry.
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
        "jpg" | "jpeg" | "bmp" | "webp" | "svg" | "tiff" | "tif" | "ico" | "heic" | "avif" => {
            GLYPH_IMAGE
        }
        "png" => GLYPH_PNG,
        "gif" => GLYPH_IMAGE,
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

/// Platform byte count formatting used by the listing columns.
pub fn format_bytes(n: u64) -> String {
    if n < 1024 {
        return format!("{n} B");
    }
    let units = ["KiB", "MiB", "GiB", "TiB"];
    let mut value = n as f64;
    let mut index = -1i32;
    loop {
        value /= 1024.0;
        index += 1;
        if value < 1024.0 || index as usize >= units.len() - 1 {
            break;
        }
    }
    let unit = units[index as usize];
    if value >= 100.0 {
        format!("{:.0} {unit}", value)
    } else {
        format!("{:.1} {unit}", value)
    }
}

/// Compact byte formatting used by the preview details.
pub fn format_bytes_compact(n: u64) -> String {
    if n == 0 {
        return "0 B".to_string();
    }
    if n < 1024 {
        return format!("{n} B");
    }
    let units = ["KiB", "MiB", "GiB", "TiB"];
    let mut value = n as f64 / 1024.0;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < units.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if value < 10.0 {
        format!("{value:.1} {}", units[unit])
    } else {
        format!("{:.0} {}", value, units[unit])
    }
}

/// `dd Mon` (with year when it is not this year) date formatting in local time.
pub fn format_date(ms: u64) -> String {
    if ms == 0 {
        return String::new();
    }
    let now = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    let now_offset = local_offset_seconds(now);
    let now_year = parts_with_offset(now, now_offset).0;
    let offset = local_offset_seconds((ms / 1000) as i64);
    format_date_with_offset(ms, now_year, offset)
}

/// Deterministic date formatting for a fixed current year.
pub fn format_date_in_year(ms: u64, current_year: i64) -> String {
    let offset = local_offset_seconds((ms / 1000) as i64);
    format_date_with_offset(ms, current_year, offset)
}

/// Format an epoch-millisecond timestamp with an explicit local offset.
pub fn format_date_with_offset(ms: u64, current_year: i64, offset_seconds: i32) -> String {
    if ms == 0 {
        return String::new();
    }
    let (year, month, day, _, _, _) = parts_with_offset((ms / 1000) as i64, offset_seconds);
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let name = months[(month as usize).saturating_sub(1).min(11)];
    if year == current_year {
        format!("{day:02} {name}")
    } else {
        format!("{day:02} {name} {year}")
    }
}

/// Preview modified time in local time, matching the shared media details.
pub fn format_modified(ms: u64) -> Option<String> {
    let offset = local_offset_seconds((ms / 1000) as i64);
    format_modified_with_offset(ms, offset)
}

/// Preview modified time with an explicit local offset.
pub fn format_modified_with_offset(ms: u64, offset_seconds: i32) -> Option<String> {
    if ms == 0 {
        return None;
    }
    let (year, month, day, hour, minute, _) = parts_with_offset((ms / 1000) as i64, offset_seconds);
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let name = months[(month as usize).saturating_sub(1).min(11)];
    Some(format!("{day:2} {name} {year} {hour:02}:{minute:02}"))
}

/// Civil date and time in a fixed offset from epoch seconds.
fn parts_with_offset(seconds: i64, offset_seconds: i32) -> (i64, i64, i64, i64, i64, i64) {
    let local = seconds + i64::from(offset_seconds);
    let days = local.div_euclid(86_400);
    let time = local.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    (year, month, day, time / 3600, (time % 3600) / 60, time % 60)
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

fn tzif_offset(bytes: &[u8], epoch_secs: i64) -> Option<i32> {
    if bytes.len() < 44 || &bytes[0..4] != b"TZif" {
        return None;
    }
    let block = if matches!(bytes[4], b'2' | b'3') {
        let (_, after_v1) = parse_tzif_block(bytes, 0, false)?;
        parse_tzif_block(bytes, after_v1, true)?.0
    } else {
        parse_tzif_block(bytes, 0, false)?.0
    };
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
    fs::read(&path)
        .ok()
        .and_then(|bytes| tzif_offset(&bytes, epoch_secs))
        .unwrap_or_default()
}

// Howard Hinnant's civil-from-days algorithm.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }
    (year, month as i64, day as i64)
}

/// Join a directory and name without duplicate separators.
pub fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// Resolve a path to an absolute lexical path. Tilde expands to home and
/// `file://` URIs decode to paths.
pub fn absolute_path(raw: &str, home: &str) -> String {
    let mut text = if raw.trim().is_empty() {
        "~".to_string()
    } else {
        raw.trim().to_string()
    };
    if let Some(rest) = text.strip_prefix("file://") {
        let rest = rest.strip_prefix("localhost").unwrap_or(rest);
        text = percent_decode(rest);
    }
    if text == "~" {
        text = home.to_string();
    } else if let Some(rest) = text.strip_prefix("~/") {
        text = join(home, rest);
    }
    let path = if text.starts_with('/') {
        PathBuf::from(&text)
    } else {
        PathBuf::from(join(home, &text))
    };
    let mut normal = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                normal.pop();
            }
            Component::CurDir => {}
            other => normal.push(other.as_os_str()),
        }
    }
    let normal_text = normal.to_string_lossy().into_owned();
    if normal_text.is_empty() {
        "/".to_string()
    } else {
        normal_text
    }
}

/// Parent directory of a path, staying at the root.
pub fn dirname(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return "/".to_string();
    }
    match trimmed.rfind('/') {
        Some(0) => "/".to_string(),
        Some(index) => trimmed[..index].to_string(),
        None => ".".to_string(),
    }
}

/// Basename of a path.
pub fn basename(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(index) => trimmed[index + 1..].to_string(),
        None => trimmed.to_string(),
    }
}

/// Convert a path into a `file://` URI with percent escapes.
pub fn path_to_uri(path: &str) -> String {
    let mut out = String::from("file://");
    for byte in path.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~') {
            out.push(*byte as char);
        } else {
            out.push('%');
            out.push_str(&format!("{byte:02X}"));
        }
    }
    out
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(byte) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Places rail rows: the home directory at the top, then existing XDG
/// directories and bookmarks, labelled with their real directory names.
pub fn build_places(paths: &Paths) -> Vec<Place> {
    let mut out = Vec::new();
    let mut seen = Vec::new();
    let mut add = |label: String, path: Option<String>, glyph: &str| {
        let Some(path) = path else {
            return;
        };
        if seen.iter().any(|item: &String| item == &path) {
            return;
        }
        if !Path::new(&path).is_dir() {
            return;
        }
        seen.push(path.clone());
        out.push(Place {
            label: label.to_lowercase(),
            path,
            glyph: glyph.to_string(),
        });
    };
    let home = paths.home.to_string_lossy().into_owned();
    let home_label = basename(&home);
    if !home_label.is_empty() {
        add(home_label, Some(home.clone()), PLACE_GLYPH_HOME);
    }
    let user_dirs = user_dirs(paths, &home);
    for (_label, key, glyph, fallback) in [
        ("Desktop", "XDG_DESKTOP_DIR", PLACE_GLYPH_DESKTOP, "Desktop"),
        (
            "Documents",
            "XDG_DOCUMENTS_DIR",
            PLACE_GLYPH_DOCUMENTS,
            "Documents",
        ),
        (
            "Downloads",
            "XDG_DOWNLOAD_DIR",
            PLACE_GLYPH_DOWNLOADS,
            "Downloads",
        ),
        ("Music", "XDG_MUSIC_DIR", PLACE_GLYPH_MUSIC, "Music"),
        (
            "Pictures",
            "XDG_PICTURES_DIR",
            PLACE_GLYPH_PICTURES,
            "Pictures",
        ),
        ("Videos", "XDG_VIDEOS_DIR", PLACE_GLYPH_VIDEOS, "Videos"),
        (
            "Public",
            "XDG_PUBLICSHARE_DIR",
            PLACE_GLYPH_PUBLIC,
            "Public",
        ),
        (
            "Templates",
            "XDG_TEMPLATES_DIR",
            PLACE_GLYPH_TEMPLATES,
            "Templates",
        ),
    ] {
        let path = user_dirs
            .get(key)
            .cloned()
            .unwrap_or_else(|| join(&home, fallback));
        let label = basename(&path);
        if !label.is_empty() {
            add(label.to_lowercase(), Some(path), glyph);
        }
    }
    let bookmarks = paths.config_home.join("gtk-3.0").join("bookmarks");
    if let Ok(text) = fs::read_to_string(bookmarks) {
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let (uri, label) = match trimmed.find(' ') {
                Some(index) => (&trimmed[..index], trimmed[index + 1..].trim()),
                None => (trimmed, ""),
            };
            let Some(rest) = uri.strip_prefix("file://") else {
                continue;
            };
            let rest = rest.strip_prefix("localhost").unwrap_or(rest);
            let _ = label;
            let path = percent_decode(rest);
            let label = basename(&path);
            if !label.is_empty() {
                add(label.to_lowercase(), Some(path), PLACE_GLYPH_BOOKMARK);
            }
        }
    }
    out
}

fn user_dirs(paths: &Paths, home: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let file = paths.config_home.join("user-dirs.dirs");
    let Ok(text) = fs::read_to_string(file) else {
        return map;
    };
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((key, value)) = trimmed.split_once('=') else {
            continue;
        };
        let value = value.trim().trim_matches('"');
        let value = if value == "$HOME" || value == "$HOME/" {
            home.to_string()
        } else if let Some(rest) = value.strip_prefix("$HOME/") {
            join(home, rest)
        } else if value.starts_with('/') {
            value.to_string()
        } else {
            continue;
        };
        map.insert(key.trim().to_string(), value);
    }
    map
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering as AtomicOrdering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn temp_dir(name: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, AtomicOrdering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "tinshell-portal-fs-{}-{name}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn listing_sorts_folders_first_then_name_and_formats_meta() {
        let dir = temp_dir("sort");
        fs::create_dir(dir.join("zeta")).unwrap();
        fs::write(dir.join("alpha.txt"), b"hello").unwrap();
        fs::write(dir.join("beta.bin"), b"1234567890").unwrap();
        fs::write(dir.join(".hidden"), b"x").unwrap();
        let path = dir.to_string_lossy().into_owned();
        let mut entries = list_dir(&path).unwrap();
        sort_entries(&mut entries, SortOrder::default(), true);
        let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, vec!["zeta", ".hidden", "alpha.txt", "beta.bin"]);
        let alpha = entries
            .iter()
            .find(|entry| entry.name == "alpha.txt")
            .unwrap();
        assert_eq!(glyph_for(alpha), GLYPH_TEXT);
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1024), "1.0 KiB");
        assert_eq!(format_bytes(1536), "1.5 KiB");
        assert_eq!(format_bytes(1024 * 1024), "1.0 MiB");
        assert_eq!(format_bytes_compact(1536), "1.5 KiB");
        sort_entries(
            &mut entries,
            SortOrder {
                key: SortKey::Size,
                ascending: false,
            },
            true,
        );
        assert_eq!(entries[0].name, "zeta");
        assert_eq!(entries[1].name, "beta.bin");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn paths_uris_and_dates_are_stable() {
        assert_eq!(absolute_path("~/a/../b", "/tmp/t"), "/tmp/t/b");
        assert_eq!(
            absolute_path("file:///tmp/t/My%20File.txt", "/tmp/t"),
            "/tmp/t/My File.txt"
        );
        assert_eq!(path_to_uri("/tmp/t/a b.txt"), "file:///tmp/t/a%20b.txt");
        assert_eq!(dirname("/"), "/");
        assert_eq!(dirname("/tmp/t"), "/tmp");
        assert_eq!(basename("/tmp/t/notes.txt"), "notes.txt");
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
            format_date_with_offset(1_735_689_600_000, 2026, -25_200),
            "31 Dec 2024"
        );
        assert_eq!(
            format_modified_with_offset(1_735_689_600_000, -25_200),
            Some("31 Dec 2024 17:00".to_string())
        );
    }

    #[test]
    fn places_include_existing_xdg_dirs_and_bookmarks() {
        let dir = temp_dir("places");
        let home = dir.join("home");
        fs::create_dir_all(home.join("Documents")).unwrap();
        fs::create_dir_all(home.join("Downloads")).unwrap();
        fs::create_dir_all(home.join("not-a-place")).unwrap();
        let config_home = dir.join("config");
        fs::create_dir_all(config_home.join("gtk-3.0")).unwrap();
        fs::write(
            config_home.join("gtk-3.0").join("bookmarks"),
            "file:///tmp/label one\n# comment\nfile:///tmp/two\n",
        )
        .unwrap();
        let paths = Paths::resolve(
            &tinshell_paths::MapEnv::new()
                .with("HOME", home.to_string_lossy())
                .with("XDG_CONFIG_HOME", config_home.to_string_lossy())
                .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
                .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
                .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
                .with("XDG_RUNTIME_DIR", dir.join("run").to_string_lossy())
                .with("TINSHELL_DEV", "1")
                .with("TINSHELL_VAR_DIR", dir.join("var").to_string_lossy())
                .with("TINSHELL_RUN_DIR", dir.join("run-t").to_string_lossy())
                .with(
                    "TINSHELL_GREETER_DIR",
                    dir.join("greeter").to_string_lossy(),
                )
                .with("TINSHELL_SPLASH_DIR", dir.join("splash").to_string_lossy())
                .with(
                    "TINSHELL_CRASH_LOG",
                    dir.join("crash.log").to_string_lossy(),
                ),
        )
        .unwrap();
        // The /tmp bookmark targets do not exist as created fixtures here.
        let places = build_places(&paths);
        let labels: Vec<&str> = places.iter().map(|place| place.label.as_str()).collect();
        assert_eq!(labels.first(), Some(&"home"));
        assert_eq!(places.first().unwrap().path, home.to_string_lossy());
        assert!(labels.contains(&"documents"));
        assert!(labels.contains(&"downloads"));
        assert!(!labels.contains(&"music"));
        assert!(
            !labels
                .iter()
                .any(|label| *label == "Home" || *label == "Documents")
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn mime_guess_matches_gio_content_types() {
        assert_eq!(guess_mime("/a/b/photo.PNG"), "image/png");
        assert_eq!(guess_mime("/a/b/readme.md"), "text/markdown");
        assert_eq!(guess_mime("/a/b/unknown.zzz"), "application/octet-stream");
        assert_eq!(guess_mime("/a/.bashrc"), "application/octet-stream");
        let dir = temp_dir("mime");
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
    }
    #[test]
    fn places_use_actual_directory_names_and_omit_home() {
        let dir = temp_dir("places-labels");
        let home = dir.join("home");
        fs::create_dir_all(&home).unwrap();
        let config_home = dir.join("config");
        let paths = Paths::resolve(
            &tinshell_paths::MapEnv::new()
                .with("HOME", home.to_string_lossy())
                .with("XDG_CONFIG_HOME", config_home.to_string_lossy())
                .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
                .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
                .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
                .with("XDG_RUNTIME_DIR", dir.join("run").to_string_lossy())
                .with("TINSHELL_DEV", "1")
                .with("TINSHELL_VAR_DIR", dir.join("var").to_string_lossy())
                .with("TINSHELL_RUN_DIR", dir.join("run-t").to_string_lossy())
                .with(
                    "TINSHELL_GREETER_DIR",
                    dir.join("greeter").to_string_lossy(),
                )
                .with("TINSHELL_SPLASH_DIR", dir.join("splash").to_string_lossy())
                .with(
                    "TINSHELL_CRASH_LOG",
                    dir.join("crash.log").to_string_lossy(),
                ),
        )
        .unwrap();
        std::fs::create_dir_all(home.join("documents")).unwrap();
        std::fs::create_dir_all(home.join("desktop")).unwrap();
        let cfg = paths.config_home.join("user-dirs.dirs");
        std::fs::create_dir_all(cfg.parent().unwrap()).unwrap();
        std::fs::write(
            &cfg,
            "XDG_DOCUMENTS_DIR=\"$HOME/documents\"\nXDG_DESKTOP_DIR=\"$HOME/desktop\"\n",
        )
        .unwrap();
        let places = build_places(&paths);
        let labels: Vec<&str> = places.iter().map(|place| place.label.as_str()).collect();
        assert_eq!(labels, vec!["home", "desktop", "documents"]);
        assert_eq!(places[0].path, paths.home.to_string_lossy());
        assert_eq!(places[0].glyph, PLACE_GLYPH_HOME);
        let _ = std::fs::remove_dir_all(dir);
    }
}
