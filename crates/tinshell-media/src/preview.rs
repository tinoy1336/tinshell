//! Shared media preview preference stored at the `media-preview` state file.
//!
//! Hosts that mount the media pane read the same file. Nothing stored means
//! off, pane mode and a 260 px side slot.

use std::fs;
use std::path::PathBuf;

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

    pub fn path(&self) -> &std::path::Path {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-media-preview-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.join("state.json")
    }

    #[test]
    fn defaults_are_off_pane_260_and_file_round_trips() {
        let path = scratch("defaults");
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
    }

    #[test]
    fn invalid_stored_values_are_dropped() {
        let path = scratch("invalid");
        fs::write(
            &path,
            r#"{"version":1,"enabled":"yes","mode":"side","width":100}"#,
        )
        .unwrap();
        let store = PreviewStore::new(&path);
        assert_eq!(store.settings(), PreviewSettings::default());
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
        let paths = tinshell_paths::Paths::resolve(&env).unwrap();
        let mut store = PreviewStore::for_paths(&paths);
        assert_eq!(
            store.path(),
            paths.state_file(STATE_APP, STATE_FILE).as_path()
        );
        store.set_enabled(true);
        let raw = fs::read_to_string(store.path()).unwrap();
        assert!(raw.contains("\"version\": 1"));
        assert!(raw.contains("\"enabled\": true"));
        let _ = fs::remove_dir_all(dir);
    }
}
