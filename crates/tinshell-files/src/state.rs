//! Files view state: the hidden-entries filter and legacy config key
//! migration.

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

    /// Value held by the state store itself, ignoring the legacy config key.
    pub fn stored_show_hidden(&self) -> Option<bool> {
        self.store.get("showHidden").and_then(Value::as_bool)
    }

    /// Stored hidden filter, or the legacy `view.showHidden` config value.
    pub fn show_hidden(&self, config: &ConfigStore) -> bool {
        if let Some(stored) = self.stored_show_hidden() {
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

/// Adopt a legacy `view.showHidden` value into the state store when the store
/// holds none, then prune the removed view keys from the live config file so
/// the closed schema accepts the next reload.
pub fn migrate_legacy_view_keys(config: &mut ConfigStore, state: &mut FilesState) {
    if state.stored_show_hidden().is_none()
        && let Some(legacy) = config.get("view.showHidden").and_then(Value::as_bool)
    {
        state.set_show_hidden(legacy);
    }
    let has_removed = config
        .get("view")
        .and_then(Value::as_object)
        .is_some_and(|view| view.contains_key("showHidden") || view.contains_key("iconStyle"));
    if !has_removed {
        return;
    }
    let removed_hidden = config.delete_live("view.showHidden");
    let removed_style = config.delete_live("view.iconStyle");
    if removed_hidden || removed_style {
        let live = config.all().clone();
        let _ = config.queue_write(&live, &[]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;
    use serde_json::json;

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

    #[test]
    fn migration_adopts_legacy_filter_prunes_keys_and_reload_succeeds() {
        let dir = scratch("migrate");
        let paths = paths_at(&dir);
        let config_path = paths.config_file("files");
        std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        std::fs::write(
            &config_path,
            serde_json::to_string_pretty(&json!({
                "window": {"width": 700},
                "view": {
                    "sortDirsFirst": false,
                    "showHidden": true,
                    "iconStyle": "glyphs"
                }
            }))
            .unwrap(),
        )
        .unwrap();
        let mut config =
            ConfigStore::for_app(&paths, "files", config::schema(), config::defaults());
        let mut state = FilesState::for_paths(&paths);
        assert!(state.stored_show_hidden().is_none());
        migrate_legacy_view_keys(&mut config, &mut state);
        assert_eq!(state.stored_show_hidden(), Some(true));
        assert!(config.get("view.showHidden").is_none());
        assert!(config.get("view.iconStyle").is_none());
        let on_disk: Value =
            serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
        assert!(on_disk["view"].get("showHidden").is_none());
        assert!(on_disk["view"].get("iconStyle").is_none());
        assert_eq!(on_disk["view"]["sortDirsFirst"], json!(false));
        assert_eq!(on_disk["window"]["width"], json!(700));
        config
            .reload()
            .expect("pruned file passes the closed schema");

        let mut second = FilesState::for_paths(&paths);
        second.set_show_hidden(false);
        migrate_legacy_view_keys(&mut config, &mut second);
        assert_eq!(second.stored_show_hidden(), Some(false));
        let _ = std::fs::remove_dir_all(dir);
    }
}
