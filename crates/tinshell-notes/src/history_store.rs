//! File side of per-note edit history: load, save, reconciliation and retention.

use std::collections::BTreeSet;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use tinshell_paths::Paths;

use crate::history::{
    HistoryOwner, HistoryStatus, NoteHistory, agrees, deferred_snapshot, empty_history,
    history_file_name, hydrate, owner_read_only, parse_history, parse_history_tail, serialize,
};

/// History files kept on disk; the oldest by mtime beyond this are deleted.
pub const HISTORY_FILE_MAX: usize = 300;

const FILE_PREFIX: &str = "history-";
/// Histories larger than this are read as metadata tail only; oversized
/// snapshots must not make a note window wait on JSON parsing.
const MAX_HISTORY_LOAD_BYTES: u64 = 8 * 1024 * 1024;
const HISTORY_TAIL_BYTES: usize = 64 * 1024;

static PRUNED_DIRS: Mutex<Option<BTreeSet<PathBuf>>> = Mutex::new(None);

/// Path of a note's history file under the notes state directory.
pub fn history_path_for(paths: &Paths, note_path: &str) -> PathBuf {
    paths.state_file("notes", &history_file_name(note_path))
}

/// This process's pid.
pub fn self_pid() -> i32 {
    i32::try_from(std::process::id()).unwrap_or(-1)
}

/// The instance and pid that own a history file written by this process.
pub fn current_owner(instance: &str) -> HistoryOwner {
    let instance = if instance.is_empty() {
        "notes-island"
    } else {
        instance
    };
    HistoryOwner {
        instance: instance.to_string(),
        pid: self_pid(),
    }
}

/// True while `/proc/<pid>` exists.
pub fn pid_alive(pid: i32) -> bool {
    pid > 0 && Path::new(&format!("/proc/{pid}")).exists()
}

/// Loaded chain with its reconciliation outcome and ownership state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedHistory {
    pub history: NoteHistory,
    pub status: HistoryStatus,
    pub read_only: bool,
}

fn read_file(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok()
}

fn read_history_tail(path: &Path) -> Option<Vec<u8>> {
    let mut file = fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let start = len.saturating_sub(HISTORY_TAIL_BYTES as u64);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut buffer = Vec::with_capacity((len - start) as usize);
    file.read_to_end(&mut buffer).ok()?;
    Some(buffer)
}

fn prune_once_for_dir(dir: &Path) {
    let inserted = {
        let mut guard = PRUNED_DIRS
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let set = guard.get_or_insert_with(BTreeSet::new);
        set.insert(dir.to_path_buf())
    };
    if inserted {
        prune_history_dir(dir);
    }
}

/// Load the chain for `note_path` and reconcile it with `disk_text`.
pub fn load_for_note(
    paths: &Paths,
    instance: &str,
    note_path: &str,
    disk_text: &str,
    now_ms: u64,
) -> LoadedHistory {
    let path = history_path_for(paths, note_path);
    if let Some(dir) = path.parent() {
        prune_once_for_dir(dir);
    }
    let owner = current_owner(instance);
    let text_large = crate::history::exceeds_text_cap(disk_text);
    let deferred = LoadedHistory {
        history: deferred_snapshot(note_path, owner.clone(), now_ms),
        status: HistoryStatus::Reanchored,
        read_only: false,
    };
    let file_len = fs::metadata(&path).ok().map(|meta| meta.len());
    if text_large && file_len.is_some_and(|len| len > MAX_HISTORY_LOAD_BYTES) {
        if let Some(tail) = read_history_tail(&path)
            && let Some(history) = parse_history_tail(&tail, note_path)
        {
            let read_only = owner_read_only(Some(&history.owner), &owner, pid_alive);
            return LoadedHistory {
                history,
                status: HistoryStatus::Reanchored,
                read_only,
            };
        }
        return deferred;
    }
    let none = if text_large {
        deferred
    } else {
        LoadedHistory {
            history: empty_history(note_path, disk_text, 0, owner.clone(), now_ms),
            status: HistoryStatus::None,
            read_only: false,
        }
    };
    let Some(raw) = read_file(&path) else {
        return none;
    };
    let Some(parsed) = parse_history(&raw) else {
        return none;
    };
    let read_only = owner_read_only(Some(&parsed.owner), &owner, pid_alive);
    let cursor = parsed.cursor;
    let hydrated = hydrate(Some(parsed), note_path, disk_text, cursor, owner, now_ms);
    LoadedHistory {
        history: hydrated.history,
        status: hydrated.status,
        read_only,
    }
}

/// Persist a chain. False when the write failed.
pub fn save_for_note(paths: &Paths, history: &NoteHistory) -> bool {
    tinshell_fs::write_atomic(
        &history_path_for(paths, &history.path),
        serialize(history).as_bytes(),
    )
    .is_ok()
}

/// Re-anchor when the note file no longer matches the chain.
pub fn reconcile(history: &NoteHistory, _note_path: &str, disk_text: &str) -> NoteHistory {
    if agrees(history, disk_text) {
        history.clone()
    } else {
        crate::history::reanchor(history, disk_text)
    }
}

/// Delete the oldest history files beyond [`HISTORY_FILE_MAX`].
pub fn prune_history_files(paths: &Paths) -> usize {
    let dir = history_path_for(paths, "/x");
    match dir.parent() {
        Some(parent) => prune_history_dir(parent),
        None => 0,
    }
}

fn prune_history_dir(dir: &Path) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut files: Vec<(PathBuf, u64)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with(FILE_PREFIX) || !name.ends_with(".json") {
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
        files.push((path, mtime));
    }
    if files.len() <= HISTORY_FILE_MAX {
        return 0;
    }
    files.sort_by_key(|left| left.1);
    let victims = files.len() - HISTORY_FILE_MAX;
    for (path, _) in files.iter().take(victims) {
        let _ = fs::remove_file(path);
    }
    victims
}

/// Current wall-clock time in milliseconds since the Unix epoch.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_for(dir: &Path) -> tinshell_paths::MapEnv {
        tinshell_paths::MapEnv::new()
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
            )
    }

    fn paths_at(dir: &Path) -> Paths {
        Paths::resolve(&env_for(dir)).unwrap()
    }

    #[test]
    fn history_path_lives_beside_the_notes_state_file() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-notes-history-{}-path",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let paths = paths_at(&dir);
        let path = history_path_for(&paths, "/tmp/note.md");
        assert_eq!(
            path.parent(),
            paths.state_file("notes", "state.json").parent()
        );
        assert!(
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("history-")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn save_load_reanchor_and_owner_guard_work_against_disk() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-notes-history-{}-roundtrip",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let paths = paths_at(&dir);
        let note = dir.join("note.md");
        let note_text = "hello";
        fs::write(&note, note_text).unwrap();
        let fixed_time = UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        fs::File::options()
            .write(true)
            .open(&note)
            .unwrap()
            .set_times(
                fs::FileTimes::new()
                    .set_accessed(fixed_time)
                    .set_modified(fixed_time),
            )
            .unwrap();
        let note_path = note.to_string_lossy().into_owned();
        let owner = current_owner("probe");
        let mut chain = empty_history(note_path.clone(), note_text, 5, owner.clone(), 1000);
        chain = crate::history::record(
            &chain,
            note_text,
            "hello world",
            5,
            11,
            1000,
            crate::history::HistoryOrigin::User,
        );
        assert!(save_for_note(&paths, &chain));
        let loaded = load_for_note(&paths, "probe", &note_path, "hello world", 2000);
        assert_eq!(loaded.status, HistoryStatus::Loaded);
        assert_eq!(loaded.history.at, 1);
        assert!(!loaded.read_only);
        let changed = load_for_note(&paths, "probe", &note_path, "edited", 3000);
        assert_eq!(changed.status, HistoryStatus::Reanchored);
        assert_eq!(changed.history.base, "edited");
        assert!(changed.history.steps.is_empty());
        let history_file = history_path_for(&paths, &note_path);
        fs::write(&history_file, "{ broken").unwrap();
        let corrupt = load_for_note(&paths, "probe", &note_path, "edited", 4000);
        assert_eq!(corrupt.status, HistoryStatus::None);
        fs::remove_file(&history_file).unwrap();
        assert_eq!(
            load_for_note(&paths, "probe", &note_path, "edited", 5000).status,
            HistoryStatus::None
        );
        let foreign = NoteHistory {
            owner: HistoryOwner {
                instance: "other".into(),
                pid: 1,
            },
            ..chain
        };
        fs::create_dir_all(history_file.parent().unwrap()).unwrap();
        fs::write(&history_file, serialize(&foreign)).unwrap();
        let foreign_load = load_for_note(&paths, "probe", &note_path, "hello world", 6000);
        assert!(foreign_load.read_only);
        assert_eq!(foreign_load.status, HistoryStatus::Loaded);
        let dead = NoteHistory {
            owner: HistoryOwner {
                instance: "other".into(),
                pid: 999_999,
            },
            ..foreign
        };
        fs::write(&history_file, serialize(&dead)).unwrap();
        assert!(!load_for_note(&paths, "probe", &note_path, "hello world", 7000).read_only);
        assert_eq!(fs::read_to_string(&note).unwrap(), note_text);
        let modified = fs::metadata(&note).unwrap().modified().unwrap();
        assert_eq!(
            modified, fixed_time,
            "history operations never write the note file"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn prune_trims_oldest_history_files_and_keeps_note_files() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-notes-history-{}-prune",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let paths = paths_at(&dir);
        let state_dir = paths.state_file("notes", "state.json");
        let state_parent = state_dir.parent().unwrap();
        fs::create_dir_all(state_parent).unwrap();
        for index in 0..(HISTORY_FILE_MAX + 5) {
            let path = state_parent.join(format!("history-{index:012x}.json"));
            fs::write(&path, "{}").unwrap();
            let time = UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000 + index as u64);
            let file = fs::File::options().write(true).open(&path).unwrap();
            file.set_times(fs::FileTimes::new().set_accessed(time).set_modified(time))
                .unwrap();
        }
        let note_file = state_parent.join("keep.md");
        fs::write(&note_file, "x").unwrap();
        let removed = prune_history_files(&paths);
        assert_eq!(removed, 5);
        let remaining = fs::read_dir(state_parent)
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(FILE_PREFIX))
            .count();
        assert_eq!(remaining, HISTORY_FILE_MAX);
        assert!(note_file.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn oversized_history_reads_metadata_tail_without_loading_baseline() {
        use std::io::Write as _;
        let dir = std::env::temp_dir().join(format!(
            "tinshell-notes-history-{}-oversized",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = paths_at(&dir);
        let note_path = "/tmp/tinshell-large-single-line.md";
        let history_path = history_path_for(&paths, note_path);
        fs::create_dir_all(history_path.parent().unwrap()).unwrap();
        let size = MAX_HISTORY_LOAD_BYTES as usize + 4096;
        let mut file = fs::File::create(&history_path).unwrap();
        write!(file, "{{\"v\":1,\"path\":\"{note_path}\",\"base\":\"").unwrap();
        let chunk = vec![b'a'; 1 << 20];
        let mut left = size;
        while left > 0 {
            let count = left.min(chunk.len());
            file.write_all(&chunk[..count]).unwrap();
            left -= count;
        }
        write!(
            file,
            "\",\"steps\":[],\"at\":0,\"folded\":20,\"cursor\":3854,\"owner\":{{\"instance\":\"other\",\"pid\":0}},\"updated\":77}}"
        )
        .unwrap();
        drop(file);
        let disk_text = "a".repeat(size);
        let loaded = load_for_note(&paths, "mine", note_path, &disk_text, 1234);
        assert_eq!(loaded.status, HistoryStatus::Reanchored);
        assert!(loaded.history.base.is_empty());
        assert!(loaded.history.steps.is_empty());
        assert_eq!(loaded.history.folded, 20);
        assert_eq!(loaded.history.cursor, 3854);
        assert_eq!(loaded.history.updated, 77);
        assert_eq!(loaded.history.owner.instance, "other");
        assert!(!loaded.read_only);
        let _ = std::fs::remove_dir_all(dir);
    }
}
