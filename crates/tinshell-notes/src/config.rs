//! Notes config schema and defaults.

use serde_json::Value;
use tinshell_config::{ConfigStore, Schema};
use tinshell_paths::Paths;

pub const APP: &str = "notes";
pub const SCHEMA_JSON: &str = include_str!("../config.schema.json");
pub const DEFAULTS_JSON: &str = include_str!("../config.defaults.json");

pub fn schema() -> Schema {
    Schema::from_json(SCHEMA_JSON).expect("notes config schema parses")
}

pub fn defaults() -> Value {
    serde_json::from_str(DEFAULTS_JSON).expect("notes config defaults parse")
}

pub fn open(paths: &Paths) -> ConfigStore {
    ConfigStore::for_app(paths, APP, schema(), defaults())
}

/// Configured default window size.
pub fn window_size(store: &ConfigStore) -> (f64, f64) {
    let width = store
        .get("window.width")
        .and_then(Value::as_f64)
        .unwrap_or(250.0);
    let height = store
        .get("window.height")
        .and_then(Value::as_f64)
        .unwrap_or(250.0);
    (width, height)
}

/// Configured content inset in logical pixels.
pub fn window_padding(store: &ConfigStore) -> f64 {
    store
        .get("window.padding")
        .and_then(Value::as_f64)
        .unwrap_or(8.0)
        .max(0.0)
}

/// Auto-save throttle interval in milliseconds.
pub fn save_debounce_ms(store: &ConfigStore) -> u64 {
    store
        .get("timing.saveDebounceMs")
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && *value > 0.0)
        .map(|value| value.floor() as u64)
        .unwrap_or(400)
}

/// Whether session restore is enabled.
pub fn session_enabled(store: &ConfigStore) -> bool {
    store
        .get("session.enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

/// Session poll cadence in milliseconds, floored at 250.
pub fn session_poll_ms(store: &ConfigStore) -> u64 {
    store
        .get("session.pollMs")
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
        .map(|value| value.floor().max(250.0) as u64)
        .unwrap_or(2000)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tinshell_config::Tier;

    #[test]
    fn defaults_match_shipped_notes_values() {
        assert_eq!(
            defaults(),
            json!({
                "appearance": {
                    "cardColour": "#0a0c11",
                    "cardAlpha": 0.5,
                    "textColour": "#e6e6e6",
                    "caretColour": "#8ab5f7",
                    "selectionColour": "rgba(138, 181, 247, 0.45)",
                    "fontSize": 16
                },
                "window": {"width": 250, "height": 250, "padding": 8},
                "storage": {"dir": "~/.local/share/notes", "maxFiles": 200},
                "export": {"defaultDir": "~/notes"},
                "timing": {"saveDebounceMs": 400},
                "session": {"enabled": true, "pollMs": 2000}
            })
        );
    }

    #[test]
    fn schema_is_open_at_root_and_enforces_bounds() {
        let schema = schema();
        let defaults = defaults();
        let store = ConfigStore::new("/nonexistent/notes.json", schema.clone(), defaults.clone());
        assert_eq!(store.tier_of("appearance.fontSize"), Tier::Restart);
        assert_eq!(store.tier_of("session.pollMs"), Tier::Restart);
        assert_eq!(store.tier_of("storage.maxFiles"), Tier::Live);
        assert!(store.check_type("session.pollMs", &json!(100)).is_some());
        assert!(store.check_type("storage.maxFiles", &json!(0)).is_some());
        assert!(
            store
                .check_type("session.unknownKey", &json!(true))
                .is_some()
        );
        assert!(store.check_type("window.width", &json!("wide")).is_some());
        let tmp =
            std::env::temp_dir().join(format!("tinshell-notes-open-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        std::fs::write(&tmp, r#"{"unknownTopLevel":true}"#).unwrap();
        let mut live = ConfigStore::new(&tmp, schema, defaults);
        assert!(live.reload().is_ok());
        assert_eq!(live.get("unknownTopLevel"), Some(&json!(true)));
        let _ = std::fs::remove_file(&tmp);
    }
}
