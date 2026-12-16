//! Annotate config schema and defaults.

use serde_json::Value;
use tinshell_config::{ConfigStore, Schema};
use tinshell_paths::Paths;

pub const APP: &str = "annotate";
pub const SCHEMA_JSON: &str = include_str!("../config.schema.json");
pub const DEFAULTS_JSON: &str = include_str!("../config.defaults.json");

pub fn schema() -> Schema {
    Schema::from_json(SCHEMA_JSON).expect("annotate config schema parses")
}

pub fn defaults() -> Value {
    serde_json::from_str(DEFAULTS_JSON).expect("annotate config defaults parse")
}

pub fn open(paths: &Paths) -> ConfigStore {
    ConfigStore::for_app(paths, APP, schema(), defaults())
}

/// Live config values read at use time.
#[derive(Debug, Clone, PartialEq)]
pub struct AnnotateConfig {
    pub line_width: f64,
    pub font_size: f64,
    pub colours: Vec<String>,
    pub suffix: String,
    pub copy_to_clipboard: bool,
    pub default_width: f64,
    pub default_height: f64,
}

impl AnnotateConfig {
    pub fn from_store(store: &ConfigStore) -> Self {
        let defaults = defaults();
        let get_str = |path: &str, fallback: &str| {
            store
                .get(path)
                .and_then(Value::as_str)
                .unwrap_or(fallback)
                .to_string()
        };
        let get_f64 =
            |path: &str, fallback: f64| store.get(path).and_then(Value::as_f64).unwrap_or(fallback);
        let colours = store
            .get("tools.colours")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        Self {
            line_width: get_f64("tools.lineWidth", 9.0),
            font_size: get_f64("tools.fontSize", 24.0),
            colours,
            suffix: get_str("export.suffix", "-annotated"),
            copy_to_clipboard: store
                .get("export.copyToClipboard")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            default_width: get_f64(
                "window.defaultWidth",
                defaults["window"]["defaultWidth"].as_f64().unwrap_or(630.0),
            ),
            default_height: get_f64(
                "window.defaultHeight",
                defaults["window"]["defaultHeight"]
                    .as_f64()
                    .unwrap_or(450.0),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tinshell_config::Tier;

    #[test]
    fn defaults_match_shipped_annotate_values() {
        assert_eq!(
            defaults(),
            json!({
                "appearance": {
                    "cardColour": "#0a0c11",
                    "cardAlpha": 0.5,
                    "textColour": "#e6e6e6",
                    "accentColour": "#8ab5f7",
                    "selectionColour": "rgba(138, 181, 247, 0.35)",
                    "hoverColour": "rgba(255, 255, 255, 0.08)"
                },
                "window": {"defaultWidth": 630, "defaultHeight": 450},
                "tools": {
                    "lineWidth": 9,
                    "fontSize": 24,
                    "colours": ["#8ab5f7", "#ef5350", "#fbc02d", "#66bb6a", "#42a5f5", "#262626"]
                },
                "export": {"suffix": "-annotated", "copyToClipboard": false}
            })
        );
    }

    #[test]
    fn schema_is_open_at_root_and_keeps_tiers() {
        let schema = schema();
        let defaults = defaults();
        let store = ConfigStore::new(
            "/nonexistent/annotate.json",
            schema.clone(),
            defaults.clone(),
        );
        assert_eq!(store.tier_of("appearance.cardColour"), Tier::Restart);
        assert_eq!(store.tier_of("window.defaultWidth"), Tier::Restart);
        assert_eq!(store.tier_of("tools.lineWidth"), Tier::Live);
        assert_eq!(store.tier_of("export.suffix"), Tier::Live);
        let tmp = std::env::temp_dir().join(format!(
            "tinshell-annotate-open-{}.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&tmp);
        std::fs::write(&tmp, r#"{"extraRootKey":true}"#).unwrap();
        let mut live = ConfigStore::new(&tmp, schema, defaults);
        assert!(live.reload().is_ok());
        assert_eq!(live.get("extraRootKey"), Some(&json!(true)));
        let _ = std::fs::remove_file(&tmp);
        assert!(
            live.check_type("tools.colours", &json!(["#112233"]))
                .is_none()
        );
        assert!(live.check_type("tools.colours", &json!([1])).is_some());
        assert!(
            live.check_type("window.defaultWidth", &json!("wide"))
                .is_some()
        );
    }
}
