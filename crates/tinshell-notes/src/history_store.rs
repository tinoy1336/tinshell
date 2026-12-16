//! History file paths and retention constants.

use std::path::PathBuf;

use tinshell_paths::Paths;

use crate::history::{HistoryStatus, NoteHistory, history_file_name};

/// History files kept on disk; the oldest by mtime beyond this are deleted.
pub const HISTORY_FILE_MAX: usize = 300;

/// Path of a note's history file under the notes state directory.
pub fn history_path_for(paths: &Paths, note_path: &str) -> PathBuf {
    paths.state_file("notes", &history_file_name(note_path))
}

/// Loaded chain with its reconciliation outcome and ownership state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedHistory {
    pub history: Option<NoteHistory>,
    pub status: HistoryStatus,
    pub read_only: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_path_lives_beside_the_notes_state_file() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-notes-history-{}-path",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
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
        let paths = tinshell_paths::Paths::resolve(&env).unwrap();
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
}
