//! Notifications persisted runtime state (do-not-disturb).

use serde_json::Value;
use tinshell_paths::Paths;
use tinshell_state::{StateKey, StateStore};

/// Persisted notification state.
pub struct NotificationsState {
    pub store: StateStore,
}

impl NotificationsState {
    pub fn open(paths: &Paths) -> Self {
        Self::at_path(paths.state_file("notifications", "state.json"))
    }

    pub fn at_path(path: impl Into<std::path::PathBuf>) -> Self {
        Self {
            store: StateStore::new(
                path,
                1,
                vec![StateKey::new("dndEnabled", Value::is_boolean)],
            ),
        }
    }

    pub fn dnd_enabled(&self) -> bool {
        self.store
            .get("dndEnabled")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    pub fn set_dnd_enabled(&mut self, enabled: bool) -> bool {
        self.store.set("dndEnabled", Value::Bool(enabled))
    }
}
