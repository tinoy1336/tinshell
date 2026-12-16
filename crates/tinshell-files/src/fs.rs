//! Directory listing entry model and sort policy.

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
    pub path: String,
    pub kind: EntryKind,
    pub hidden: bool,
    pub size: Option<u64>,
    pub modified: Option<u64>,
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
        entries.sort_by(|left, right| {
            if self.dirs_first {
                let left_dir = left.kind == EntryKind::Directory;
                let right_dir = right.kind == EntryKind::Directory;
                if left_dir != right_dir {
                    return right_dir.cmp(&left_dir);
                }
            }
            left.name.cmp(&right.name)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, kind: EntryKind) -> DirEntry {
        DirEntry {
            name: name.into(),
            path: format!("/tmp/{name}"),
            kind,
            hidden: name.starts_with('.'),
            size: None,
            modified: None,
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
}
