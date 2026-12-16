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
