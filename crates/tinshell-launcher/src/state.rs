//! Launcher emoji recents state.

use serde_json::Value;
use tinshell_paths::Paths;
use tinshell_state::{StateKey, StateStore};

/// Emoji usage state stored under the `emoji` app directory.
pub struct LauncherState {
    pub store: StateStore,
}

impl LauncherState {
    pub fn open(paths: &Paths) -> Self {
        Self::at_path(paths.state_file("emoji", "state.json"))
    }

    pub fn at_path(path: impl Into<std::path::PathBuf>) -> Self {
        Self {
            store: StateStore::new(path, 1, vec![StateKey::new("recents", Value::is_array)]),
        }
    }

    pub fn recents(&self) -> Vec<String> {
        self.store
            .get("recents")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn set_recents(&mut self, recents: Vec<String>) -> bool {
        let values: Vec<Value> = recents.into_iter().map(Value::String).collect();
        self.store.set("recents", Value::Array(values))
    }
}
