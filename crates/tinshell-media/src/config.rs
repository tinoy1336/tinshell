//! Media config schema and defaults.

use serde_json::Value;
use tinshell_config::{ConfigStore, Schema};
use tinshell_paths::Paths;

pub const APP: &str = "media";
pub const SCHEMA_JSON: &str = include_str!("../config.schema.json");
pub const DEFAULTS_JSON: &str = include_str!("../config.defaults.json");

pub fn schema() -> Schema {
    Schema::from_json(SCHEMA_JSON).expect("media config schema parses")
}

pub fn defaults() -> Value {
    serde_json::from_str(DEFAULTS_JSON).expect("media config defaults parse")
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
    fn defaults_match_shipped_media_values() {
        assert_eq!(
            defaults(),
            json!({
                "appearance": {
                    "cardColour": "#0a0c11",
                    "cardAlpha": 0.5,
                    "selectionColour": "rgba(138, 181, 247, 0.35)",
                    "textColour": "#e6e6e6",
                    "accentColour": "#8ab5f7",
                    "hoverColour": "rgba(255, 255, 255, 0.08)"
                },
                "window": {"width": 670, "height": 380},
                "timing": {"autoHideMs": 3000, "pollIntervalMs": 1000}
            })
        );
    }

    #[test]
    fn schema_is_closed_and_enforces_bounds() {
        let store = ConfigStore::new("/nonexistent/media.json", schema(), defaults());
        assert_eq!(store.tier_of("appearance.cardColour"), Tier::Restart);
        assert_eq!(store.tier_of("timing.pollIntervalMs"), Tier::Restart);
        assert!(store.check_type("window.width", &json!(399)).is_some());
        assert!(store.check_type("window.height", &json!(239)).is_some());
        assert!(
            store
                .check_type("timing.pollIntervalMs", &json!(200))
                .is_some()
        );
        assert!(store.check_type("timing.autoHideMs", &json!(-1)).is_some());
        assert!(store.check_type("unknownTopLevel", &json!(true)).is_some());
    }
}
