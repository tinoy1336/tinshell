//! Files view state: the hidden-entries filter.

use std::path::Path;

use serde_json::Value;
use tinshell_config::ConfigStore;
use tinshell_paths::Paths;
use tinshell_state::{StateKey, StateStore};

pub const STATE_APP: &str = "files";

/// Versioned state store wrapper for the files app.
pub struct FilesState {
    store: StateStore,
}

impl FilesState {
    pub fn for_paths(paths: &Paths) -> Self {
        let keys = vec![StateKey::new("showHidden", Value::is_boolean)];
        Self {
            store: StateStore::for_app(paths, STATE_APP, "state.json", 1, keys),
        }
    }

    pub fn path(&self) -> &Path {
        self.store.path()
    }

    pub fn reload(&mut self) {
        self.store.reload();
    }

    /// Stored hidden filter, or the legacy `view.showHidden` config value.
    pub fn show_hidden(&self, config: &ConfigStore) -> bool {
        if let Some(stored) = self.store.get("showHidden").and_then(Value::as_bool) {
            return stored;
        }
        config
            .get("view.showHidden")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    pub fn set_show_hidden(&mut self, value: bool) -> bool {
        self.store.set("showHidden", Value::Bool(value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-files-state-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn paths_at(dir: &std::path::Path) -> Paths {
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
        Paths::resolve(&env).unwrap()
    }

    #[test]
    fn hidden_filter_persists_and_legacy_config_value_is_read() {
        let dir = scratch("hidden");
        let paths = paths_at(&dir);
        let mut state = FilesState::for_paths(&paths);
        let config = ConfigStore::new(
            paths.config_file("files"),
            config::schema(),
            config::defaults(),
        );
        assert!(!state.show_hidden(&config));
        assert!(state.set_show_hidden(true));
        let mut reloaded = FilesState::for_paths(&paths);
        reloaded.reload();
        assert!(reloaded.show_hidden(&config));
        assert_eq!(reloaded.path(), paths.state_file("files", "state.json"));

        let legacy = ConfigStore::new(
            paths.config_file("files"),
            config::schema(),
            serde_json::json!({
                "view": {"showHidden": true}
            }),
        );
        let fresh_dir = scratch("legacy");
        let fresh = FilesState::for_paths(&paths_at(&fresh_dir));
        assert!(fresh.show_hidden(&legacy));
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(fresh_dir);
    }
}
