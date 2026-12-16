//! Shared preview preference store and pane helpers.
//!
//! Every host that mounts the media pane reads the same state file. Nothing
//! stored means off, pane mode and a 260 px side slot.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use tinshell_paths::Paths;

/// State store app id.
pub const STATE_APP: &str = "media-preview";
/// State store file name.
pub const STATE_FILE: &str = "state.json";
/// State format version.
pub const VERSION: u32 = 1;
/// Minimum pane width in px.
pub const PREVIEW_MIN_WIDTH: i64 = 200;
/// Width a drag must fall below before the pane folds shut.
pub const PREVIEW_SNAP_SHUT_WIDTH: f64 = PREVIEW_MIN_WIDTH as f64 / 2.0;
/// Default side-slot width in px.
pub const DEFAULT_WIDTH: i64 = 260;

/// Pane shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewMode {
    Pane,
    Full,
}

impl PreviewMode {
    pub fn as_str(self) -> &'static str {
        match self {
            PreviewMode::Pane => "pane",
            PreviewMode::Full => "full",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "pane" => Some(PreviewMode::Pane),
            "full" => Some(PreviewMode::Full),
            _ => None,
        }
    }
}

/// Effective preference read by every host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviewSettings {
    pub enabled: bool,
    pub mode: PreviewMode,
    pub width: i64,
}

impl Default for PreviewSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: PreviewMode::Pane,
            width: DEFAULT_WIDTH,
        }
    }
}

impl PreviewSettings {
    pub fn to_json(self) -> Value {
        json!({
            "enabled": self.enabled,
            "mode": self.mode.as_str(),
            "width": self.width,
        })
    }
}

/// Stored preview preference. Invalid values in the file are dropped on load.
#[derive(Debug, Clone)]
pub struct PreviewStore {
    path: PathBuf,
    enabled: Option<bool>,
    mode: Option<PreviewMode>,
    width: Option<i64>,
}

impl PreviewStore {
    pub fn for_paths(paths: &Paths) -> Self {
        Self::new(paths.state_file(STATE_APP, STATE_FILE))
    }

    pub fn new(path: impl Into<PathBuf>) -> Self {
        let mut store = Self {
            path: path.into(),
            enabled: None,
            mode: None,
            width: None,
        };
        store.load();
        store
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn settings(&self) -> PreviewSettings {
        PreviewSettings {
            enabled: self.enabled.unwrap_or(false),
            mode: self.mode.unwrap_or(PreviewMode::Pane),
            width: self.width.unwrap_or(DEFAULT_WIDTH),
        }
    }

    pub fn reload(&mut self) {
        self.enabled = None;
        self.mode = None;
        self.width = None;
        self.load();
    }

    fn load(&mut self) {
        let Ok(raw) = fs::read_to_string(&self.path) else {
            return;
        };
        let Ok(Value::Object(parsed)) = serde_json::from_str::<Value>(&raw) else {
            return;
        };
        self.enabled = parsed.get("enabled").and_then(Value::as_bool);
        self.mode = parsed
            .get("mode")
            .and_then(Value::as_str)
            .and_then(PreviewMode::parse);
        self.width = parsed
            .get("width")
            .and_then(Value::as_i64)
            .filter(|width| *width >= PREVIEW_MIN_WIDTH);
    }

    fn write(&self) -> bool {
        let mut object = Map::new();
        object.insert("version".to_string(), Value::from(VERSION));
        if let Some(enabled) = self.enabled {
            object.insert("enabled".to_string(), Value::Bool(enabled));
        }
        if let Some(mode) = self.mode {
            object.insert("mode".to_string(), Value::String(mode.as_str().to_string()));
        }
        if let Some(width) = self.width {
            object.insert("width".to_string(), Value::from(width));
        }
        let Ok(mut text) = serde_json::to_string_pretty(&Value::Object(object)) else {
            return false;
        };
        text.push('\n');
        if let Some(parent) = self.path.parent()
            && fs::create_dir_all(parent).is_err()
        {
            return false;
        }
        let temp = self.path.with_extension("json.tmp");
        if fs::write(&temp, text.as_bytes()).is_err() {
            return false;
        }
        fs::rename(&temp, &self.path).is_ok()
    }

    pub fn set_enabled(&mut self, enabled: bool) -> PreviewSettings {
        self.enabled = Some(enabled);
        let _ = self.write();
        self.settings()
    }

    pub fn toggle(&mut self) -> PreviewSettings {
        self.set_enabled(!self.settings().enabled)
    }

    pub fn set_mode(&mut self, mode: PreviewMode) -> PreviewSettings {
        self.mode = Some(mode);
        let _ = self.write();
        self.settings()
    }

    pub fn set_width(&mut self, width: i64) -> PreviewSettings {
        if width >= PREVIEW_MIN_WIDTH {
            self.width = Some(width);
            let _ = self.write();
        }
        self.settings()
    }
}

/// One window's show/hide switch, seeded from the stored value.
///
/// A flip writes the stored value as the default for the next window; it does
/// not change another open window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviewSession {
    pub enabled: bool,
}

impl PreviewSession {
    pub fn new() -> Self {
        Self { enabled: false }
    }

    pub fn seeded(settings: PreviewSettings) -> Self {
        Self {
            enabled: settings.enabled,
        }
    }

    pub fn toggle(&mut self, store: &mut PreviewStore) {
        self.enabled = !self.enabled;
        store.set_enabled(self.enabled);
    }

    pub fn set_enabled(&mut self, enabled: bool, store: &mut PreviewStore, remember: bool) {
        if self.enabled == enabled {
            return;
        }
        self.enabled = enabled;
        if remember {
            store.set_enabled(enabled);
        }
    }
}

impl Default for PreviewSession {
    fn default() -> Self {
        Self::new()
    }
}

/// Result of one divider drag step.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DividerOutcome {
    pub width: f64,
    pub folded: bool,
}

/// Hold a drag at the pane floor; fold only below half the floor.
pub fn divider_drag(
    asked_width: f64,
    session: &mut PreviewSession,
    store: &mut PreviewStore,
) -> DividerOutcome {
    if asked_width < PREVIEW_SNAP_SHUT_WIDTH {
        session.set_enabled(false, store, false);
        return DividerOutcome {
            width: PREVIEW_MIN_WIDTH as f64,
            folded: true,
        };
    }
    if asked_width < PREVIEW_MIN_WIDTH as f64 {
        return DividerOutcome {
            width: PREVIEW_MIN_WIDTH as f64,
            folded: false,
        };
    }
    let width = asked_width.round();
    store.set_width(width as i64);
    DividerOutcome {
        width,
        folded: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-services-media-preview-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn defaults_are_off_pane_260_and_file_round_trips() {
        let path = scratch("defaults").join("state.json");
        let mut store = PreviewStore::new(&path);
        assert_eq!(store.settings(), PreviewSettings::default());
        assert!(!path.exists());

        let settings = store.set_enabled(true);
        assert!(settings.enabled);
        assert_eq!(settings.to_json()["mode"], "pane");
        assert_eq!(settings.to_json()["width"], 260);
        let loaded = PreviewStore::new(&path);
        assert!(loaded.settings().enabled);

        assert_eq!(store.set_width(199).width, 260);
        assert_eq!(store.set_width(320).width, 320);
        assert_eq!(store.set_mode(PreviewMode::Full).mode, PreviewMode::Full);
        let toggled = store.toggle();
        assert!(!toggled.enabled);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn invalid_stored_values_are_dropped() {
        let path = scratch("invalid").join("state.json");
        fs::write(
            &path,
            r#"{"version":1,"enabled":"yes","mode":"side","width":100}"#,
        )
        .unwrap();
        let store = PreviewStore::new(&path);
        assert_eq!(store.settings(), PreviewSettings::default());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn store_path_is_the_shared_media_preview_state_file() {
        let dir = scratch("paths");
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
        let paths = Paths::resolve(&env).unwrap();
        let mut store = PreviewStore::for_paths(&paths);
        assert_eq!(
            store.path(),
            paths.state_file(STATE_APP, STATE_FILE).as_path()
        );
        store.set_enabled(true);
        let raw = fs::read_to_string(store.path()).unwrap();
        assert!(raw.contains("\"version\": 1"));
        assert!(raw.contains("\"enabled\": true"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_toggle_persists_and_divider_folds_without_storing_width() {
        let path = scratch("session").join("state.json");
        let mut store = PreviewStore::new(&path);
        let mut session = PreviewSession::seeded(store.settings());
        session.toggle(&mut store);
        assert!(session.enabled);
        assert!(store.settings().enabled);

        let mut other = PreviewSession::seeded(store.settings());
        other.set_enabled(false, &mut store, false);
        assert!(!other.enabled);
        assert!(store.settings().enabled);
        assert_eq!(divider_drag(150.0, &mut other, &mut store).width, 200.0);
        assert_eq!(divider_drag(90.0, &mut other, &mut store).width, 200.0);
        assert!(!other.enabled);
        assert_eq!(store.settings().width, 260);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
