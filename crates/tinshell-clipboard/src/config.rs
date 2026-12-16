//! Clipboard config schema and defaults.

use serde_json::Value;
use tinshell_config::{ConfigStore, Schema};
use tinshell_paths::Paths;

pub const APP: &str = "clipboard";
pub const SCHEMA_JSON: &str = include_str!("../config.schema.json");
pub const DEFAULTS_JSON: &str = include_str!("../config.defaults.json");

pub fn schema() -> Schema {
    Schema::from_json(SCHEMA_JSON).expect("clipboard config schema parses")
}

pub fn defaults() -> Value {
    serde_json::from_str(DEFAULTS_JSON).expect("clipboard config defaults parse")
}

pub fn open(paths: &Paths) -> ConfigStore {
    ConfigStore::for_app(paths, APP, schema(), defaults())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn defaults_match_shipped_clipboard_values() {
        assert_eq!(
            defaults(),
            json!({
                "capture": true,
                "maxEntries": 100,
                "persistImages": true,
                "window": {"width": 0.5, "maxWidth": 800, "maxHeight": 600},
                "appearance": {
                    "cardRgb": [10, 12, 17],
                    "cardAlpha": 0.5,
                    "radius": 14,
                    "ink": "#e6e6e6",
                    "muted": "#a6a6a6",
                    "accent": "#8ab5f7",
                    "hoverBg": "rgba(255, 255, 255, 0.10)",
                    "focusBg": "rgba(10, 12, 17, 0.72)"
                }
            })
        );
    }

    #[test]
    fn schema_is_closed_and_enforces_bounds() {
        let dir =
            std::env::temp_dir().join(format!("tinshell-clipboard-config-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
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
        let mut store = open(&paths);
        assert!(store.set("maxEntries", json!(0)).is_err());
        assert!(store.set("maxEntries", json!(501)).is_err());
        assert!(store.set("maxEntries", json!(25)).is_ok());
        assert!(store.set("unknown", json!(true)).is_err());
        assert!(store.set("window.width", json!(0.01)).is_err());
        assert!(store.set("appearance.radius", json!(65)).is_err());
        assert!(store.set("appearance.cardRgb", json!([1, 2])).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
