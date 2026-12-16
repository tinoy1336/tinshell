//! Per-note edit history model and path key hashing.

use serde::{Deserialize, Serialize};

/// Undo depth per note.
pub const MAX_STEPS: usize = 400;
/// Total step payload in characters per note.
pub const MAX_LOG_BYTES: usize = 256 * 1024;
/// One coalesced step stops here.
pub const MAX_STEP_CHARS: usize = 3000;
/// Above this note size the chain becomes a single snapshot.
pub const MAX_TEXT_CHARS: usize = 256 * 1024;
/// Consecutive edits within this gap merge into one undo step.
pub const COALESCE_MS: u64 = 800;
/// Steps retired per fold.
pub const FOLD_CHUNK: usize = 64;
pub const HISTORY_VERSION: u32 = 1;

/// One splice applied to the baseline text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryStep {
    pub o: usize,
    pub d: String,
    pub i: String,
    pub cb: usize,
    pub ca: usize,
    pub t: u64,
}

/// Instance and process id that wrote a history file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryOwner {
    pub instance: String,
    pub pid: i32,
}

/// A note's serialized edit chain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteHistory {
    #[serde(default = "default_version")]
    pub v: u32,
    pub path: String,
    pub base: String,
    pub steps: Vec<HistoryStep>,
    pub at: usize,
    pub folded: usize,
    pub cursor: usize,
    pub owner: HistoryOwner,
    pub updated: u64,
}

fn default_version() -> u32 {
    HISTORY_VERSION
}

/// FNV-1a over UTF-16 code units, matching the stored history path keys.
pub fn hash_text(text: &str) -> String {
    let mut hash: u32 = 0x811c_9dc5;
    for unit in text.encode_utf16() {
        hash ^= u32::from(unit);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    format!("{hash:08x}")
}

/// Twelve-hex path key used in history file names.
pub fn path_key(path: &str) -> String {
    let combined = format!(
        "{}{}",
        hash_text(path),
        hash_text(&format!("k{}:{}", path.chars().count(), path))
    );
    combined.chars().take(12).collect()
}

/// Outcome of reconciling a stored chain with the note on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryStatus {
    Loaded,
    Reanchored,
    None,
}

/// History file path helper input.
pub fn history_file_name(note_path: &str) -> String {
    format!("history-{}.json", path_key(note_path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_key_is_twelve_hex_digits() {
        let key = path_key("/home/tester/notes/ideas.md");
        assert_eq!(key.len(), 12);
        assert!(key.chars().all(|ch| ch.is_ascii_hexdigit()));
        assert_eq!(key, path_key("/home/tester/notes/ideas.md"));
        assert_ne!(key, path_key("/home/tester/notes/other.md"));
    }

    #[test]
    fn history_file_name_uses_the_path_key() {
        let name = history_file_name("/tmp/note.md");
        assert!(name.starts_with("history-"));
        assert!(name.ends_with(".json"));
        assert_eq!(name.len(), "history-".len() + 12 + ".json".len());
    }

    #[test]
    fn history_model_round_trips_json_field_names() {
        let history = NoteHistory {
            v: HISTORY_VERSION,
            path: "/tmp/note.md".into(),
            base: "base".into(),
            steps: vec![HistoryStep {
                o: 1,
                d: "x".into(),
                i: "y".into(),
                cb: 1,
                ca: 2,
                t: 5,
            }],
            at: 1,
            folded: 0,
            cursor: 2,
            owner: HistoryOwner {
                instance: "shell".into(),
                pid: 7,
            },
            updated: 9,
        };
        let value = serde_json::to_value(&history).unwrap();
        assert_eq!(value["v"], 1);
        assert_eq!(value["steps"][0]["o"], 1);
        assert_eq!(value["steps"][0]["d"], "x");
        assert_eq!(value["steps"][0]["i"], "y");
        assert_eq!(value["owner"]["instance"], "shell");
        let decoded: NoteHistory = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, history);
    }
}
