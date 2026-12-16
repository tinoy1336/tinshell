//! Keyboard layout state and migration from the legacy config key.

use serde_json::Value;
use tinshell_config::ConfigStore;
use tinshell_paths::Paths;
use tinshell_state::{StateKey, StateStore};

/// Active keyboard layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Standard,
    Thumbs,
}

impl Layout {
    pub fn as_str(self) -> &'static str {
        match self {
            Layout::Standard => "standard",
            Layout::Thumbs => "thumbs",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "standard" => Some(Layout::Standard),
            "thumbs" => Some(Layout::Thumbs),
            _ => None,
        }
    }

    pub fn next(self) -> Self {
        match self {
            Layout::Standard => Layout::Thumbs,
            Layout::Thumbs => Layout::Standard,
        }
    }
}

fn is_layout(value: &Value) -> bool {
    value.as_str().and_then(Layout::parse).is_some()
}

/// Persisted keyboard layout.
pub struct KeyboardState {
    pub store: StateStore,
}

impl KeyboardState {
    pub fn open(paths: &Paths) -> Self {
        Self::at_path(paths.state_file("keyboard", "state.json"))
    }

    pub fn at_path(path: impl Into<std::path::PathBuf>) -> Self {
        Self {
            store: StateStore::new(path, 1, vec![StateKey::new("layout", is_layout)]),
        }
    }

    /// Stored layout when the state file holds a valid value.
    pub fn stored_layout(&self) -> Option<Layout> {
        self.store
            .get("layout")
            .and_then(Value::as_str)
            .and_then(Layout::parse)
    }

    pub fn layout(&self) -> Layout {
        self.stored_layout().unwrap_or(Layout::Standard)
    }

    pub fn set_layout(&mut self, layout: Layout) -> bool {
        self.store
            .set("layout", Value::from(layout.as_str().to_string()))
    }

    pub fn next_layout(&mut self) -> Layout {
        let next = self.layout().next();
        let _ = self.set_layout(next);
        next
    }
}

/// Adopt the layout from state, the legacy config `layout` key, or the
/// default, then remove the legacy key from the live config.
pub fn adopt_layout(config: &mut ConfigStore, state: &mut KeyboardState) -> Layout {
    let layout = if let Some(stored) = state.stored_layout() {
        stored
    } else {
        let legacy = config
            .get("layout")
            .and_then(Value::as_str)
            .and_then(Layout::parse)
            .unwrap_or(Layout::Standard);
        let _ = state.set_layout(legacy);
        legacy
    };
    if config.get("layout").is_some() {
        config.delete_live("layout");
        let source = config.all().clone();
        let _ = config.queue_write(&source, &[]);
    }
    layout
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-keyboard-state-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn config_at(dir: &Path, contents: Option<&str>) -> ConfigStore {
        let path = dir.join("keyboard.json");
        if let Some(contents) = contents {
            fs::write(&path, contents).unwrap();
        }
        ConfigStore::new(path, crate::config::schema(), crate::config::defaults())
    }

    #[test]
    fn missing_state_and_config_adopt_standard_and_create_state_only() {
        let dir = scratch("standard");
        let mut config = config_at(&dir, None);
        let mut state = KeyboardState::at_path(dir.join("state.json"));
        assert_eq!(adopt_layout(&mut config, &mut state), Layout::Standard);
        assert_eq!(state.layout(), Layout::Standard);
        let raw = fs::read_to_string(dir.join("state.json")).unwrap();
        assert_eq!(raw, "{\n  \"version\": 1,\n  \"layout\": \"standard\"\n}\n");
        assert!(!dir.join("keyboard.json").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_layout_key_migrates_and_is_pruned_from_config() {
        let dir = scratch("migrate");
        let mut config = config_at(&dir, Some(r#"{"layout":"thumbs","showMode":"auto"}"#));
        let mut state = KeyboardState::at_path(dir.join("state.json"));
        assert_eq!(adopt_layout(&mut config, &mut state), Layout::Thumbs);
        assert_eq!(state.layout(), Layout::Thumbs);
        assert!(config.get("layout").is_none());
        assert_eq!(config.get("showMode"), Some(&Value::from("auto")));
        let saved: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("keyboard.json")).unwrap()).unwrap();
        assert!(saved.get("layout").is_none());
        assert_eq!(saved["showMode"], Value::from("auto"));
        config.reload().unwrap();
        assert_eq!(config.get("showMode"), Some(&Value::from("auto")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stored_state_wins_over_legacy_config() {
        let dir = scratch("stored");
        let mut state = KeyboardState::at_path(dir.join("state.json"));
        assert!(state.set_layout(Layout::Thumbs));
        let mut config = config_at(&dir, Some(r#"{"layout":"standard"}"#));
        assert_eq!(adopt_layout(&mut config, &mut state), Layout::Thumbs);
        assert_eq!(state.layout(), Layout::Thumbs);
        assert!(config.get("layout").is_none());
        let saved: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("keyboard.json")).unwrap()).unwrap();
        assert!(saved.get("layout").is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_legacy_and_invalid_state_fall_back_to_standard_and_prune() {
        let dir = scratch("invalid");
        fs::write(
            dir.join("state.json"),
            r#"{"version":1,"layout":"colemak"}"#,
        )
        .unwrap();
        let mut state = KeyboardState::at_path(dir.join("state.json"));
        assert_eq!(state.stored_layout(), None);
        let mut config = config_at(&dir, Some(r#"{"layout":"colemak"}"#));
        assert_eq!(adopt_layout(&mut config, &mut state), Layout::Standard);
        assert_eq!(state.layout(), Layout::Standard);
        assert!(config.get("layout").is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn next_layout_cycles_and_persists() {
        let dir = scratch("next");
        let mut state = KeyboardState::at_path(dir.join("state.json"));
        assert_eq!(state.next_layout(), Layout::Thumbs);
        assert_eq!(state.layout(), Layout::Thumbs);
        assert_eq!(state.next_layout(), Layout::Standard);
        assert_eq!(Layout::parse("bogus"), None);
        let _ = fs::remove_dir_all(&dir);
    }
}
