//! Note file storage: path resolution, reads, serialized writes and pruning.

use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use tinshell_config::ConfigStore;
use tinshell_paths::Paths;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn config_string(store: &ConfigStore, path: &str, fallback: &str) -> String {
    store
        .get(path)
        .and_then(serde_json::Value::as_str)
        .unwrap_or(fallback)
        .to_string()
}

fn config_f64(store: &ConfigStore, path: &str, fallback: f64) -> f64 {
    store
        .get(path)
        .and_then(serde_json::Value::as_f64)
        .unwrap_or(fallback)
}

/// Expand a leading `~` to the resolved home directory.
pub fn expand_tilde(path: &str, home: &Path) -> String {
    if let Some(rest) = path.strip_prefix('~') {
        return format!("{}{}", home.to_string_lossy(), rest);
    }
    path.to_string()
}

/// Absolute storage directory from `storage.dir`.
pub fn storage_dir(paths: &Paths, store: &ConfigStore) -> PathBuf {
    let configured = config_string(store, "storage.dir", "~/.local/share/notes");
    PathBuf::from(expand_tilde(&configured, &paths.home))
}

/// Default export directory from `export.defaultDir`.
pub fn export_dir(paths: &Paths, store: &ConfigStore) -> PathBuf {
    let configured = config_string(store, "export.defaultDir", "~/notes");
    PathBuf::from(expand_tilde(&configured, &paths.home))
}

/// Resolve a name-or-path to an absolute note path. Bare names live in the
/// storage directory with `.md` appended.
pub fn resolve_note_path(
    paths: &Paths,
    store: &ConfigStore,
    name_or_path: &str,
) -> Option<PathBuf> {
    let trimmed = name_or_path.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut path = trimmed.to_string();
    if !path.contains('/') {
        if !path.ends_with(".md") {
            path.push_str(".md");
        }
        path = storage_dir(paths, store)
            .join(path)
            .to_string_lossy()
            .into_owned();
    }
    Some(PathBuf::from(expand_tilde(&path, &paths.home)))
}

/// Current wall-clock time in milliseconds since the Unix epoch.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

/// Ensure a directory exists, returning whether it is present afterwards.
pub fn ensure_dir(dir: &Path) -> bool {
    if dir.as_os_str().is_empty() {
        return true;
    }
    if dir.exists() {
        return true;
    }
    fs::create_dir_all(dir).is_ok() && dir.exists()
}

/// Replace a file at `path` with `contents` atomically, creating parents.
pub(crate) fn write_atomic_text(path: &Path, contents: &str) -> Result<(), std::io::Error> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "note".to_string());
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
    let temp_name = format!(".{name}.tmp-{}-{counter}", std::process::id());
    let temp = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(temp_name),
        _ => PathBuf::from(temp_name),
    };
    let result = (|| -> Result<(), std::io::Error> {
        let mut file = fs::File::create(&temp)?;
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// Synchronous note write used by window close and shutdown.
pub fn write_note_sync(path: &Path, contents: &str) -> bool {
    write_atomic_text(path, contents).is_ok()
}

/// Write initial contents unless the note file already holds the same text.
pub fn write_note_if_changed(path: &Path, contents: &str) -> bool {
    if let Ok(meta) = fs::metadata(path)
        && meta.is_file()
        && meta.len() == contents.len() as u64
    {
        if contents.len() > (1 << 20) {
            return true;
        }
        if fs::read(path).ok().as_deref() == Some(contents.as_bytes()) {
            return true;
        }
    }
    write_note_sync(path, contents)
}

/// Auto-save write: persists contents, prunes the storage cap, and bypasses
/// the async chain for empty text.
pub fn write_note_async(paths: &Paths, store: &ConfigStore, path: &Path, contents: &str) -> bool {
    if contents.is_empty() {
        let ok = write_note_sync(path, "");
        prune_storage_dir(paths, store);
        return ok;
    }
    let ok = write_note_sync(path, contents);
    if ok {
        prune_storage_dir(paths, store);
    }
    ok
}

/// Read a note file; missing or unreadable text reads as empty.
pub fn read_note(path: &Path) -> String {
    match fs::read(path) {
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(error) => String::from_utf8_lossy(error.as_bytes()).into_owned(),
        },
        Err(_) => String::new(),
    }
}

fn cmp_utf16(left: &str, right: &str) -> std::cmp::Ordering {
    left.encode_utf16().cmp(right.encode_utf16())
}

/// Note file names (basenames ending `.md`) in `dir`, sorted.
pub fn list_notes(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".md"))
        .collect();
    names.sort_by(|left, right| cmp_utf16(left, right));
    names
}

/// Enforce `storage.maxFiles` by deleting the oldest notes by real mtime.
pub fn prune_storage_dir(paths: &Paths, store: &ConfigStore) -> usize {
    let max = config_f64(store, "storage.maxFiles", 200.0);
    if !max.is_finite() || max < 1.0 {
        return 0;
    }
    let max = max.floor() as usize;
    let dir = storage_dir(paths, store);
    let Ok(entries) = fs::read_dir(&dir) else {
        return 0;
    };
    let mut files: Vec<(PathBuf, String, u64)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".md") {
            continue;
        }
        let path = entry.path();
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !metadata.file_type().is_file() {
            continue;
        }
        let Ok(modified) = metadata.modified() else {
            continue;
        };
        let Ok(duration) = modified.duration_since(UNIX_EPOCH) else {
            continue;
        };
        let mtime = duration.as_secs();
        if mtime == 0 {
            continue;
        }
        files.push((path, name, mtime));
    }
    if files.len() <= max {
        return 0;
    }
    files.sort_by_key(|left| left.2);
    let victims = files.len() - max;
    for (path, _, _) in files.iter().take(victims) {
        if fs::remove_file(path).is_ok() {
            crate::images::remove_assets_for_note(path);
        }
    }
    victims
}

/// Build the default save-as path for a note's first line.
pub fn save_as_default_path(
    paths: &Paths,
    store: &ConfigStore,
    first_line: &str,
    base_name: &str,
) -> PathBuf {
    let base = if first_line.is_empty() {
        base_name
    } else {
        first_line
    };
    let slug = file_slug(base);
    export_dir(paths, store).join(format!("{slug}.md"))
}

/// File-name slug used by save-as.
pub fn file_slug(text: &str) -> String {
    let filtered: String = text
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == ' ' || *ch == '_' || *ch == '-')
        .collect();
    let trimmed = filtered.trim();
    let mut collapsed = String::new();
    let mut in_space = false;
    for ch in trimmed.chars() {
        if ch.is_whitespace() {
            if !in_space {
                collapsed.push('-');
                in_space = true;
            }
        } else {
            collapsed.push(ch);
            in_space = false;
        }
    }
    let slug: String = collapsed.chars().take(60).collect();
    if slug.is_empty() {
        "note".to_string()
    } else {
        slug
    }
}

/// Timestamped name for a new note from an explicit local offset.
pub fn new_note_name_at(now_ms: i64, offset_seconds: i32) -> String {
    let (year, month, day, hour, minute, second) =
        civil_from_epoch_ms(now_ms + i64::from(offset_seconds) * 1000);
    format!("note-{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}.md")
}

/// Timestamped name for a new note in local time.
pub fn new_note_name(now_ms: i64) -> String {
    let offset = local_offset_seconds(now_ms.div_euclid(1000));
    new_note_name_at(now_ms, offset)
}

fn civil_from_epoch_ms(ts_ms: i64) -> (i64, u32, u32, u32, u32, u32) {
    let secs = ts_ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let time = secs.rem_euclid(86_400) as u32;
    let hour = time / 3600;
    let minute = (time % 3600) / 60;
    let second = time % 60;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = i64::from(yoe) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    (year, month, day, hour, minute, second)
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
        let value = if wide {
            read_be_i64(bytes, cursor)?
        } else {
            i64::from(read_be_i32(bytes, cursor)?)
        };
        transitions.push(value);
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

/// Local timezone offset in seconds at `epoch_secs`.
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

#[cfg(test)]
mod tests {
    use super::*;

    fn paths_at(dir: &Path) -> Paths {
        let env = tinshell_paths::MapEnv::new()
            .with("HOME", dir.join("home").to_string_lossy())
            .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
            .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
            .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
            .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
            .with("XDG_RUNTIME_DIR", dir.join("runtime").to_string_lossy())
            .with("TINSHELL_DEV", "1")
            .with("TINSHELL_VAR_DIR", dir.join("var").to_string_lossy())
            .with("TINSHELL_RUN_DIR", dir.join("run").to_string_lossy())
            .with(
                "TINSHELL_GREETER_DIR",
                dir.join("greeter").to_string_lossy(),
            )
            .with("TINSHELL_SPLASH_DIR", dir.join("splash").to_string_lossy())
            .with(
                "TINSHELL_CRASH_LOG",
                dir.join("crash.log").to_string_lossy(),
            );
        Paths::resolve(&env).unwrap()
    }

    #[test]
    fn resolves_bare_names_into_storage_and_keeps_explicit_paths() {
        let dir =
            std::env::temp_dir().join(format!("tinshell-notes-store-{}-paths", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = paths_at(&dir);
        let store = crate::config::open(&paths);
        let storage = storage_dir(&paths, &store);
        assert_eq!(storage, dir.join("home/.local/share/notes"));
        assert_eq!(
            resolve_note_path(&paths, &store, "  ideas ").unwrap(),
            storage.join("ideas.md")
        );
        assert_eq!(
            resolve_note_path(&paths, &store, "ideas.md").unwrap(),
            storage.join("ideas.md")
        );
        assert_eq!(
            resolve_note_path(&paths, &store, "/tmp/other.md").unwrap(),
            PathBuf::from("/tmp/other.md")
        );
        assert_eq!(
            resolve_note_path(&paths, &store, "~/x/note.md").unwrap(),
            dir.join("home/x/note.md")
        );
        assert_eq!(resolve_note_path(&paths, &store, "   "), None);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn new_note_name_formats_local_timestamp() {
        assert_eq!(
            new_note_name_at(1_700_000_000_123, 0),
            "note-20231114-221320.md"
        );
        assert_eq!(
            new_note_name_at(1_700_000_000_123, 7200),
            "note-20231115-001320.md"
        );
    }

    #[test]
    fn slug_and_export_default_follow_old_rules() {
        assert_eq!(file_slug("Hello, World! 2026"), "Hello-World-2026");
        assert_eq!(file_slug("!!!"), "note");
        assert_eq!(file_slug(&"a".repeat(80)).len(), 60);
        let dir = std::env::temp_dir().join(format!(
            "tinshell-notes-store-{}-export",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = paths_at(&dir);
        let store = crate::config::open(&paths);
        assert_eq!(
            save_as_default_path(&paths, &store, "My Note", "fallback"),
            dir.join("home/notes/My-Note.md")
        );
        assert_eq!(
            save_as_default_path(&paths, &store, "", "fallback"),
            dir.join("home/notes/fallback.md")
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn export_default_dir_override_writes_reloads_and_resolves() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-notes-store-{}-export-override",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = paths_at(&dir);
        let mut store = crate::config::open(&paths);
        assert_eq!(export_dir(&paths, &store), dir.join("home/notes"));
        store
            .set("export.defaultDir", serde_json::json!("~/custom-notes"))
            .unwrap();
        assert_eq!(export_dir(&paths, &store), dir.join("home/custom-notes"));
        let reloaded = crate::config::open(&paths);
        assert_eq!(
            reloaded.get("export.defaultDir"),
            Some(&serde_json::json!("~/custom-notes"))
        );
        assert_eq!(export_dir(&paths, &reloaded), dir.join("home/custom-notes"));
        assert_eq!(
            save_as_default_path(&paths, &reloaded, "My Note", "fallback"),
            dir.join("home/custom-notes/My-Note.md")
        );
        let mut absolute = reloaded;
        absolute
            .set("export.defaultDir", serde_json::json!("/tmp/custom-notes"))
            .unwrap();
        assert_eq!(
            export_dir(&paths, &absolute),
            PathBuf::from("/tmp/custom-notes")
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn storage_prune_keeps_newest_and_skips_unreadable_mtime() {
        let dir =
            std::env::temp_dir().join(format!("tinshell-notes-store-{}-prune", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = paths_at(&dir);
        let mut store = crate::config::open(&paths);
        store.set("storage.maxFiles", serde_json::json!(2)).unwrap();
        let storage = storage_dir(&paths, &store);
        fs::create_dir_all(&storage).unwrap();
        for index in 1..=4 {
            let path = storage.join(format!("note-{index}.md"));
            fs::write(&path, format!("note {index}")).unwrap();
            let time = UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000 + index);
            let file = fs::File::options().write(true).open(&path).unwrap();
            file.set_times(fs::FileTimes::new().set_accessed(time).set_modified(time))
                .unwrap();
        }
        fs::write(storage.join("other.txt"), "keep").unwrap();
        let unknown_time = storage.join("unknown-time.md");
        fs::write(&unknown_time, "never prune").unwrap();
        fs::File::options()
            .write(true)
            .open(&unknown_time)
            .unwrap()
            .set_times(
                fs::FileTimes::new()
                    .set_accessed(UNIX_EPOCH)
                    .set_modified(UNIX_EPOCH),
            )
            .unwrap();
        let removed = prune_storage_dir(&paths, &store);
        assert_eq!(removed, 2);
        assert!(!storage.join("note-1.md").exists());
        assert!(!storage.join("note-2.md").exists());
        assert!(storage.join("note-3.md").exists());
        assert!(storage.join("note-4.md").exists());
        assert!(storage.join("other.txt").exists());
        assert!(unknown_time.exists(), "zero mtime is not a prune victim");
        assert_eq!(
            list_notes(&storage),
            vec!["note-3.md", "note-4.md", "unknown-time.md"]
        );
        assert_eq!(read_note(&storage.join("missing.md")), "");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn prune_deletes_sidecar_assets_for_pruned_notes() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-notes-store-{}-prune-assets",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = paths_at(&dir);
        let mut store = crate::config::open(&paths);
        store.set("storage.maxFiles", serde_json::json!(1)).unwrap();
        let storage = storage_dir(&paths, &store);
        fs::create_dir_all(&storage).unwrap();
        let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 2, 2).unwrap();
        let mut png = Vec::new();
        surface.write_to_png(&mut png).unwrap();

        let old = storage.join("old.md");
        fs::write(&old, "old").unwrap();
        let old_asset = crate::images::save_image_asset(&old, &png).unwrap();
        let old_assets_dir = crate::images::assets_dir_for_note(&old);
        let new = storage.join("new.md");
        fs::write(&new, "new").unwrap();
        let new_asset = crate::images::save_image_asset(&new, &png).unwrap();
        let old_time = UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        let new_time = UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_100);
        for (path, time) in [(&old, old_time), (&new, new_time)] {
            let file = fs::File::options().write(true).open(path).unwrap();
            file.set_times(fs::FileTimes::new().set_accessed(time).set_modified(time))
                .unwrap();
        }
        assert_eq!(prune_storage_dir(&paths, &store), 1);
        assert!(!old.exists());
        assert!(!old_asset.path.exists());
        assert!(!old_assets_dir.exists());
        assert!(new_assets_dir_exists(&new));
        assert!(new_asset.path.exists());
        let _ = fs::remove_dir_all(dir);
    }

    fn new_assets_dir_exists(note: &Path) -> bool {
        crate::images::assets_dir_for_note(note).is_dir()
    }
}
