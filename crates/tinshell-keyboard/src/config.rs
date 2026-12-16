//! Keyboard config schema, defaults and live value helpers.

use serde_json::Value;
use tinshell_config::{ConfigError, ConfigStore, Schema};
use tinshell_paths::Paths;

pub const APP: &str = "keyboard";
pub const SCHEMA_JSON: &str = include_str!("../config.schema.json");
pub const DEFAULTS_JSON: &str = include_str!("../config.defaults.json");

/// Default key scale.
pub const DEFAULT_KEY_SCALE: f64 = 0.375;
/// Default repeat delay in milliseconds.
pub const DEFAULT_REPEAT_DELAY_MS: u64 = 400;
/// Default repeat rate in hertz.
pub const DEFAULT_REPEAT_RATE_HZ: f64 = 30.0;

/// Approved tinshell v2 default for the startup gate.
pub fn enabled_default() -> bool {
    false
}

pub fn schema() -> Schema {
    Schema::from_json(SCHEMA_JSON).expect("keyboard config schema parses")
}

pub fn defaults() -> Value {
    serde_json::from_str(DEFAULTS_JSON).expect("keyboard config defaults parse")
}

pub fn open(paths: &Paths) -> ConfigStore {
    ConfigStore::for_app(paths, APP, schema(), defaults())
}

/// Show policy for the keyboard window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShowMode {
    #[default]
    Auto,
    Show,
    Hide,
}

impl ShowMode {
    pub fn as_str(self) -> &'static str {
        match self {
            ShowMode::Auto => "auto",
            ShowMode::Show => "show",
            ShowMode::Hide => "hide",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "auto" => Some(ShowMode::Auto),
            "show" => Some(ShowMode::Show),
            "hide" => Some(ShowMode::Hide),
            _ => None,
        }
    }
}

/// Startup gate value read from config.
pub fn enabled(config: &ConfigStore) -> bool {
    config
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(enabled_default())
}

/// Effective show policy. Unknown or missing values read as auto.
pub fn show_mode(config: &ConfigStore) -> ShowMode {
    match config.get("showMode").and_then(Value::as_str) {
        Some("show") => ShowMode::Show,
        Some("hide") => ShowMode::Hide,
        _ => ShowMode::Auto,
    }
}

/// Persist the show policy.
pub fn set_show_mode(config: &mut ConfigStore, mode: ShowMode) -> Result<(), ConfigError> {
    config.set("showMode", Value::from(mode.as_str()))
}

/// Key scale multiplier.
pub fn key_scale(config: &ConfigStore) -> f64 {
    config
        .get("keyScale")
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
        .unwrap_or(DEFAULT_KEY_SCALE)
}

/// Repeat delay in milliseconds.
pub fn repeat_delay_ms(config: &ConfigStore) -> u64 {
    config
        .get("repeat.delayMs")
        .and_then(Value::as_i64)
        .map(|value| value.max(0) as u64)
        .unwrap_or(DEFAULT_REPEAT_DELAY_MS)
}

/// Repeat rate in hertz.
pub fn repeat_rate_hz(config: &ConfigStore) -> f64 {
    config
        .get("repeat.rateHz")
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
        .unwrap_or(DEFAULT_REPEAT_RATE_HZ)
}

/// Auto-show application classes as configured.
pub fn auto_text_apps(config: &ConfigStore) -> Vec<String> {
    config
        .get("autoTextApps")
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_defaults_keep_shipped_values_and_disable_the_gate() {
        let defaults = defaults();
        assert_eq!(defaults["enabled"], Value::Bool(false));
        assert!(!enabled_default());
        assert_eq!(defaults["keyScale"], Value::from(0.375));
        assert_eq!(defaults["repeat"]["delayMs"], Value::from(400));
        assert_eq!(defaults["repeat"]["rateHz"], Value::from(30));
        assert_eq!(defaults["showMode"], Value::from("hide"));
        assert_eq!(defaults["appearance"]["panel"]["rgb"][0], Value::from(0.09));
        assert_eq!(defaults["appearance"]["panel"]["alpha"], Value::from(0.72));
        let apps = defaults["autoTextApps"].as_array().unwrap();
        assert_eq!(apps.len(), 14);
        assert_eq!(apps[0], Value::from("code"));
        assert_eq!(apps[13], Value::from("geany"));
    }

    #[test]
    fn schema_is_closed_at_the_root_and_has_no_layout_key() {
        let _ = schema();
        let schema_json: Value = serde_json::from_str(SCHEMA_JSON).unwrap();
        assert_eq!(schema_json["additionalProperties"], Value::Bool(false));
        assert!(schema_json["properties"].get("layout").is_none());
        assert!(schema_json["properties"].get("enabled").is_some());
        assert!(schema_json["properties"].get("showMode").is_some());
        let repeat = &schema_json["properties"]["repeat"];
        assert_eq!(repeat["additionalProperties"], Value::Bool(false));
    }

    #[test]
    fn value_helpers_use_shipped_fallbacks() {
        let store = ConfigStore::new(
            std::env::temp_dir().join(format!(
                "tinshell-keyboard-config-{}.json",
                std::process::id()
            )),
            schema(),
            defaults(),
        );
        assert!(!enabled(&store));
        assert_eq!(show_mode(&store), ShowMode::Hide);
        assert_eq!(key_scale(&store), 0.375);
        assert_eq!(repeat_delay_ms(&store), 400);
        assert_eq!(repeat_rate_hz(&store), 30.0);
        assert_eq!(auto_text_apps(&store).len(), 14);
        assert_eq!(ShowMode::parse("auto"), Some(ShowMode::Auto));
        assert_eq!(ShowMode::parse("bogus"), None);
        assert_eq!(ShowMode::default(), ShowMode::Auto);
    }
}
