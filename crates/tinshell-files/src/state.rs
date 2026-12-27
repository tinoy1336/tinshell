//! Files view state: the hidden-entries filter and legacy config key
//! migration.

use std::path::Path;

use serde_json::Value;
use tinshell_app::session::{WindowRecord, WindowSession, valid_window_session_value};
use tinshell_config::ConfigStore;
use tinshell_paths::Paths;
use tinshell_state::{StateKey, StateStore};

use crate::session::FilesWindowPayload;

pub const STATE_APP: &str = "files";
const NEXT_WINDOW_ID_KEY: &str = "nextWindowId";

/// Versioned state store wrapper for the files app.
pub struct FilesState {
    store: StateStore,
}

impl FilesState {
    pub fn for_paths(paths: &Paths) -> Self {
        let keys = vec![
            StateKey::new("showHidden", Value::is_boolean),
            StateKey::new(NEXT_WINDOW_ID_KEY, |value| {
                value.as_u64().is_some_and(|id| id >= 1)
            }),
            StateKey::new("windows", |value| {
                valid_window_session_value(value)
                    && WindowSession::from_value(value).is_some_and(|session| {
                        session
                            .windows
                            .iter()
                            .all(|record| FilesWindowPayload::parse(&record.state).is_some())
                    })
            }),
        ];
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

    /// Persisted window session; invalid state loads as an empty session.
    pub fn session(&self) -> WindowSession {
        self.store
            .get("windows")
            .and_then(WindowSession::from_value)
            .unwrap_or_default()
    }

    pub fn set_session(&mut self, session: &WindowSession) -> bool {
        if session.validate().is_err() {
            return false;
        }
        self.store.set("windows", session.to_value())
    }

    /// Next window id high-water mark. Persisted ids and retained session keys
    /// both contribute so a fresh window never reuses an old stable title and
    /// its matching compositor restore rule.
    pub fn next_window_id(&self) -> u64 {
        let persisted = self
            .store
            .get(NEXT_WINDOW_ID_KEY)
            .and_then(Value::as_u64)
            .unwrap_or(1);
        let retained = self
            .session()
            .windows
            .iter()
            .filter_map(|record| {
                record
                    .key
                    .strip_prefix("files-")
                    .and_then(|id| id.parse::<u64>().ok())
            })
            .max()
            .map_or(1, |id| id.saturating_add(1));
        persisted.max(retained).max(1)
    }

    pub fn set_next_window_id(&mut self, next: u64) -> bool {
        let next = next.max(1);
        if next
            <= self
                .store
                .get(NEXT_WINDOW_ID_KEY)
                .and_then(Value::as_u64)
                .unwrap_or(0)
        {
            return false;
        }
        self.store.set(NEXT_WINDOW_ID_KEY, Value::from(next))
    }

    pub fn set_windows(&mut self, windows: &[WindowRecord], active: Option<&str>) -> bool {
        let session = WindowSession {
            windows: windows.to_vec(),
            active: active.map(str::to_string),
        };
        self.set_session(&session)
    }

    /// True when the state file on disk records an existing restorable folder.
    pub fn restore_wanted(&self) -> bool {
        self.restore_signal()
    }

    /// True when the state file on disk records an existing restorable folder.
    pub fn restore_signal(&self) -> bool {
        let Ok(raw) = std::fs::read_to_string(self.store.path()) else {
            return false;
        };
        let Ok(parsed) = serde_json::from_str::<Value>(&raw) else {
            return false;
        };
        let Some(session) = parsed.get("windows").and_then(WindowSession::from_value) else {
            return false;
        };
        session.windows.iter().any(|record| {
            FilesWindowPayload::parse(&record.state)
                .is_some_and(|payload| Path::new(&payload.path).is_dir())
        })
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
    use tinshell_app::session::WindowGeometry;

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

    fn payload_for(path: &str) -> Value {
        FilesWindowPayload {
            path: path.to_string(),
            ..Default::default()
        }
        .to_value()
    }

    fn record(key: &str, path: &str, x: f64) -> WindowRecord {
        WindowRecord::new(key, key, WindowGeometry::new(x, 0.0, 620.0, 390.0))
            .with_state(payload_for(path))
    }

    #[test]
    fn window_session_round_trips_and_validates_records() {
        let dir = scratch("windows");
        let paths = paths_at(&dir);
        let folder_a = dir.join("a");
        let folder_b = dir.join("b");
        std::fs::create_dir_all(&folder_a).unwrap();
        std::fs::create_dir_all(&folder_b).unwrap();
        let mut state = FilesState::for_paths(&paths);
        assert!(!state.restore_signal());
        assert!(state.set_show_hidden(true));
        let a = record("files-2", &folder_a.to_string_lossy(), 20.0);
        let b = record("files-1", &folder_b.to_string_lossy(), 10.0);
        assert!(state.set_windows(&[a.clone(), b.clone()], Some("files-1")));
        let mut reloaded = FilesState::for_paths(&paths);
        reloaded.reload();
        assert_eq!(reloaded.stored_show_hidden(), Some(true));
        assert_eq!(reloaded.next_window_id(), 3);
        assert!(reloaded.set_next_window_id(7));
        assert_eq!(reloaded.next_window_id(), 7);
        let mut reloaded_ids = FilesState::for_paths(&paths);
        reloaded_ids.reload();
        assert_eq!(reloaded_ids.next_window_id(), 7);
        let session = reloaded.session();
        assert_eq!(session.windows, vec![a.clone(), b.clone()]);
        assert_eq!(session.active.as_deref(), Some("files-1"));
        assert!(reloaded.restore_signal());

        let mut bad_geometry = a.clone();
        bad_geometry.geometry.w = 0.0;
        assert!(!reloaded.set_windows(&[bad_geometry], None));
        let mut duplicate = a.clone();
        duplicate.geometry = b.geometry.clone();
        assert!(!reloaded.set_windows(&[a.clone(), duplicate], None));
        let mut bad_payload = a.clone();
        bad_payload.state = serde_json::json!({"path": "/tmp", "sortKey": "bogus"});
        assert!(!reloaded.set_windows(&[bad_payload], None));
        let mut dangling_active = WindowSession {
            windows: vec![a.clone()],
            active: Some("missing".into()),
        };
        assert!(!reloaded.set_session(&dangling_active));
        dangling_active.active = None;
        assert!(reloaded.set_session(&dangling_active));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn restore_signal_ignores_missing_paths_and_pruned_state_round_trips() {
        let dir = scratch("restore-signal");
        let paths = paths_at(&dir);
        let present = dir.join("present");
        std::fs::create_dir_all(&present).unwrap();
        let mut state = FilesState::for_paths(&paths);
        assert!(state.set_windows(
            &[record(
                "files-1",
                &dir.join("missing").to_string_lossy(),
                0.0
            )],
            None
        ));
        assert!(!state.restore_signal());
        assert!(state.set_windows(&[record("files-1", &present.to_string_lossy(), 0.0)], None));
        assert!(state.restore_signal());
        let _ = std::fs::remove_dir_all(dir);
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
