//! Open-note registry, basename helpers and cold-start default timer.

use std::collections::BTreeMap;

use crate::state::NoteGeometry;

/// Grace before a cold start opens its default blank note.
pub const COLD_START_GRACE_MS: u64 = 1500;

/// One open note window's file and last known geometry.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenNote {
    pub path: String,
    pub geometry: Option<NoteGeometry>,
}

/// Open notes keyed by absolute path. Reopening an open path focuses it
/// rather than adding a second entry.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct NoteRegistry {
    open: BTreeMap<String, OpenNote>,
}

impl NoteRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_open(&self, path: &str) -> bool {
        self.open.contains_key(path)
    }

    pub fn len(&self) -> usize {
        self.open.len()
    }

    pub fn is_empty(&self) -> bool {
        self.open.is_empty()
    }

    pub fn open_paths(&self) -> Vec<String> {
        self.open.keys().cloned().collect()
    }

    pub fn insert(&mut self, note: OpenNote) -> bool {
        let is_new = !self.open.contains_key(&note.path);
        self.open.insert(note.path.clone(), note);
        is_new
    }

    pub fn remove(&mut self, path: &str) -> Option<OpenNote> {
        self.open.remove(path)
    }

    pub fn clear(&mut self) {
        self.open.clear();
    }
}

/// Basename of a note path.
pub fn file_basename(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

/// Deferred cold-start default window.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ColdStart {
    resolved: bool,
    deadline: Option<u64>,
}

impl ColdStart {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_resolved(&self) -> bool {
        self.resolved
    }

    pub fn deadline(&self) -> Option<u64> {
        self.deadline
    }

    /// Arm the deferred default once.
    pub fn arm(&mut self, now_ms: u64) {
        if self.resolved || self.deadline.is_some() {
            return;
        }
        self.deadline = Some(now_ms.saturating_add(COLD_START_GRACE_MS));
    }

    /// Every window-opening action resolves the default and cancels a timer.
    pub fn resolve(&mut self) {
        self.resolved = true;
        self.deadline = None;
    }

    /// True when the deferred default fired on this tick.
    pub fn tick(&mut self, now_ms: u64) -> bool {
        let Some(deadline) = self.deadline else {
            return false;
        };
        if now_ms < deadline {
            return false;
        }
        self.deadline = None;
        true
    }

    /// Cancel any pending timer and re-arm for the next mount.
    pub fn reset(&mut self) {
        self.resolved = false;
        self.deadline = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_keeps_one_entry_per_path() {
        let mut registry = NoteRegistry::new();
        assert!(registry.insert(OpenNote {
            path: "/tmp/a.md".into(),
            geometry: None,
        }));
        assert!(!registry.insert(OpenNote {
            path: "/tmp/a.md".into(),
            geometry: None,
        }));
        assert_eq!(registry.len(), 1);
        assert!(registry.is_open("/tmp/a.md"));
        assert!(registry.remove("/tmp/a.md").is_some());
        assert!(registry.is_empty());
    }

    #[test]
    fn basename_and_cold_start_timer_follow_old_rules() {
        assert_eq!(file_basename("/tmp/notes/ideas.md"), "ideas.md");
        let mut cold = ColdStart::new();
        cold.arm(100);
        assert_eq!(cold.deadline(), Some(1600));
        assert!(!cold.tick(1599));
        assert!(cold.tick(1600));
        assert!(!cold.tick(2000));
        assert!(!cold.is_resolved());

        let mut cancelled = ColdStart::new();
        cancelled.arm(0);
        cancelled.resolve();
        assert!(cancelled.is_resolved());
        assert_eq!(cancelled.deadline(), None);
        assert!(!cancelled.tick(5000));
        cancelled.arm(5000);
        assert_eq!(cancelled.deadline(), None);
        cancelled.reset();
        cancelled.arm(5000);
        assert_eq!(cancelled.deadline(), Some(6500));
    }
}
