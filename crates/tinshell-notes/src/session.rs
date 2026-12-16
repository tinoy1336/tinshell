//! Session tracking helpers for open notes.

use std::collections::BTreeMap;
use std::path::Path;

use crate::state::OpenNoteEntry;

/// Title a note window carries at map time: the basename without `.md`.
pub fn map_title(path: &str) -> String {
    let base = Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string());
    base.strip_suffix(".md").unwrap_or(&base).to_string()
}

/// Live open-note session entries keyed by path.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionTracker {
    entries: BTreeMap<String, OpenNoteEntry>,
}

impl SessionTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn track(&mut self, entry: OpenNoteEntry) {
        self.entries.insert(entry.path.clone(), entry);
    }

    pub fn untrack(&mut self, path: &str) -> Option<OpenNoteEntry> {
        self.entries.remove(path)
    }

    pub fn get(&self, path: &str) -> Option<&OpenNoteEntry> {
        self.entries.get(path)
    }

    pub fn entries(&self) -> Vec<OpenNoteEntry> {
        self.entries.values().cloned().collect()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Clear tracked entries on lazy unmount or teardown.
    pub fn reset(&mut self) {
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_title_uses_basename_without_markdown_suffix() {
        assert_eq!(map_title("/home/tester/notes/ideas.md"), "ideas");
        assert_eq!(map_title("/home/tester/notes/plain"), "plain");
    }

    #[test]
    fn tracker_keeps_entries_keyed_by_path() {
        let mut tracker = SessionTracker::new();
        let entry = OpenNoteEntry {
            path: "/tmp/note.md".into(),
            ws: 1.0,
            x: 0.0,
            y: 0.0,
            w: 250.0,
            h: 250.0,
        };
        tracker.track(entry.clone());
        assert_eq!(tracker.get("/tmp/note.md"), Some(&entry));
        assert_eq!(tracker.entries().len(), 1);
        assert_eq!(tracker.untrack("/tmp/note.md"), Some(entry));
        assert!(tracker.is_empty());
    }
}
