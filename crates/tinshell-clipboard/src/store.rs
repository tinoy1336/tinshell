//! Clipboard storage layout and metadata types.

use std::path::{Path, PathBuf};

/// Storage paths under `~/.local/share/clipboard`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardStore {
    dir: PathBuf,
}

impl ClipboardStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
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
        self.dir.join("img").join(format!("{id}.png"))
    }

    pub fn thumbnail_path(&self, id: &str) -> PathBuf {
        self.dir.join("thumbs").join(format!("{id}.png"))
    }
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
    /// Legacy metadata line shape: ISO timestamp, id, mime, bytes, pinned.
    pub fn metadata_line(&self) -> String {
        format!(
            "{} {} {} {} {}",
            self.timestamp, self.id, self.mime, self.payload_bytes, self.pinned
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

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
}
