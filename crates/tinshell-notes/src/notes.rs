//! Open-note registry.

use std::collections::BTreeMap;

use crate::state::NoteGeometry;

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
}
