//! Portal config schema, defaults and typed read access.

use serde_json::Value;
use tinshell_config::{ConfigStore, Schema};
use tinshell_paths::Paths;

pub const APP: &str = "portal";
pub const SCHEMA_JSON: &str = include_str!("../config.schema.json");
pub const DEFAULTS_JSON: &str = include_str!("../config.defaults.json");

pub fn schema() -> Schema {
    Schema::from_json(SCHEMA_JSON).expect("portal config schema parses")
}

pub fn defaults() -> Value {
    serde_json::from_str(DEFAULTS_JSON).expect("portal config defaults parse")
}

pub fn open(paths: &Paths) -> ConfigStore {
    ConfigStore::for_app(paths, APP, schema(), defaults())
}

/// Appearance values read from the live config.
#[derive(Debug, Clone, PartialEq)]
pub struct PortalAppearance {
    pub card_colour: String,
    pub card_alpha: f64,
    pub text_colour: String,
    pub accent_colour: String,
    pub selection_colour: String,
    pub hover_colour: String,
    pub font_size: f64,
}

/// Window size values read from the live config.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PortalWindowConfig {
    pub default_width: f64,
    pub default_height: f64,
}

/// Typed config snapshot used by chooser windows and rendering.
#[derive(Debug, Clone, PartialEq)]
pub struct PortalSettings {
    pub appearance: PortalAppearance,
    pub window: PortalWindowConfig,
}

impl PortalSettings {
    /// Read the live tree with shipped defaults as fallback.
    pub fn from_store(store: &ConfigStore) -> Self {
        let defaults = defaults();
        let fallback = &defaults;
        let get = |path: &str| store.get(path).or_else(|| dotted(fallback, path));
        Self {
            appearance: PortalAppearance {
                card_colour: get("appearance.cardColour")
                    .and_then(Value::as_str)
                    .unwrap_or("#0a0c11")
                    .to_string(),
                card_alpha: get("appearance.cardAlpha")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.5),
                text_colour: get("appearance.textColour")
                    .and_then(Value::as_str)
                    .unwrap_or("#e6e6e6")
                    .to_string(),
                accent_colour: get("appearance.accentColour")
                    .and_then(Value::as_str)
                    .unwrap_or("#8ab5f7")
                    .to_string(),
                selection_colour: get("appearance.selectionColour")
                    .and_then(Value::as_str)
                    .unwrap_or("rgba(138, 181, 247, 0.35)")
                    .to_string(),
                hover_colour: get("appearance.hoverColour")
                    .and_then(Value::as_str)
                    .unwrap_or("rgba(255, 255, 255, 0.08)")
                    .to_string(),
                font_size: get("appearance.fontSize")
                    .and_then(Value::as_f64)
                    .unwrap_or(16.0),
            },
            window: PortalWindowConfig {
                default_width: get("window.defaultWidth")
                    .and_then(Value::as_f64)
                    .unwrap_or(630.0),
                default_height: get("window.defaultHeight")
                    .and_then(Value::as_f64)
                    .unwrap_or(420.0),
            },
        }
    }

    /// Shipped settings.
    pub fn defaults() -> Self {
        let store = ConfigStore::new(
            std::path::PathBuf::from("/nonexistent/tinshell-portal-config.json"),
            schema(),
            defaults(),
        );
        Self::from_store(&store)
    }

    /// Derived icon size for listing glyphs.
    pub fn list_icon_size(&self) -> f64 {
        (self.appearance.font_size + 6.0).round()
    }

    /// Derived meta text size.
    pub fn list_meta_size(&self) -> f64 {
        (self.appearance.font_size - 3.0).max(10.0)
    }
}

fn dotted<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    let mut node = value;
    for segment in path.split('.') {
        node = node.get(segment)?;
    }
    Some(node)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tinshell_paths::{MapEnv, Paths};

    fn test_paths(dir: &std::path::Path) -> Paths {
        Paths::resolve(
            &MapEnv::new()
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
                ),
        )
        .unwrap()
    }

    #[test]
    fn shipped_defaults_and_settings_match_the_config_contract() {
        let value = defaults();
        assert_eq!(value["appearance"]["cardColour"], json!("#0a0c11"));
        assert_eq!(value["appearance"]["cardAlpha"], json!(0.5));
        assert_eq!(value["appearance"]["fontSize"], json!(16));
        assert_eq!(value["window"]["defaultWidth"], json!(630));
        assert_eq!(value["window"]["defaultHeight"], json!(420));
        let settings = PortalSettings::defaults();
        assert_eq!(settings.window.default_width, 630.0);
        assert_eq!(settings.window.default_height, 420.0);
        assert_eq!(settings.list_icon_size(), 22.0);
        assert_eq!(settings.list_meta_size(), 13.0);
        assert_eq!(settings.appearance.text_colour, "#e6e6e6");
    }

    #[test]
    fn schema_bounds_are_enforced_and_unknown_keys_rejected() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-portal-config-{}-bounds",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let paths = test_paths(&dir);
        let mut store = open(&paths);
        assert_eq!(store.get("window.defaultWidth"), Some(&json!(630)));
        assert!(store.set("window.defaultWidth", json!(500)).is_err());
        assert!(store.set("window.defaultHeight", json!(359)).is_err());
        assert!(store.set("window.extra", json!(1)).is_err());
        assert!(store.set("appearance.cardColour", json!(42)).is_err());
        assert!(store.set("window.defaultWidth", json!(520)).is_ok());
        let settings = PortalSettings::from_store(&store);
        assert_eq!(settings.window.default_width, 520.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn live_config_overrides_defaults_and_reloads() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-portal-config-{}-live",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let paths = test_paths(&dir);
        let file = paths.config_file(APP);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(
            &file,
            r##"{"appearance":{"fontSize":18,"accentColour":"#ff0000"},"window":{"defaultWidth":700}}"##,
        )
        .unwrap();
        let mut store = open(&paths);
        let settings = PortalSettings::from_store(&store);
        assert_eq!(settings.appearance.font_size, 18.0);
        assert_eq!(settings.appearance.accent_colour, "#ff0000");
        assert_eq!(settings.window.default_width, 700.0);
        assert_eq!(settings.window.default_height, 420.0);
        std::fs::write(&file, r#"{"window":{"defaultHeight":500}}"#).unwrap();
        store.reload().unwrap();
        let settings = PortalSettings::from_store(&store);
        assert_eq!(settings.window.default_height, 500.0);
        assert_eq!(settings.appearance.font_size, 16.0);
        let _ = std::fs::remove_dir_all(dir);
    }
}
