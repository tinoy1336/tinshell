//! Files config schema and defaults.

use serde_json::Value;
use tinshell_config::{ConfigStore, Schema};
use tinshell_paths::Paths;

pub const APP: &str = "files";
pub const SCHEMA_JSON: &str = include_str!("../config.schema.json");
pub const DEFAULTS_JSON: &str = include_str!("../config.defaults.json");

pub fn schema() -> Schema {
    Schema::from_json(SCHEMA_JSON).expect("files config schema parses")
}

pub fn defaults() -> Value {
    serde_json::from_str(DEFAULTS_JSON).expect("files config defaults parse")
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
    fn defaults_match_shipped_files_values() {
        assert_eq!(
            defaults(),
            json!({
                "appearance": {
                    "cardColour": "#0a0c11",
                    "cardAlpha": 0.5,
                    "textColour": "#e6e6e6",
                    "accentColour": "#8ab5f7",
                    "selectionColour": "rgba(138, 181, 247, 0.35)",
                    "hoverColour": "rgba(255, 255, 255, 0.08)",
                    "fontSize": 16,
                    "iconSize": 22
                },
                "window": {"width": 620, "height": 390},
                "startup": {"dir": "~"},
                "view": {"sortDirsFirst": true, "showSize": true, "showModified": true},
                "timing": {"reloadDebounceMs": 300},
                "trash": {"useTrash": true, "confirm": true}
            })
        );
    }

    #[test]
    fn schema_is_closed_and_enforces_bounds() {
        let schema = schema();
        let defaults = defaults();
        let store = ConfigStore::new("/nonexistent/files.json", schema, defaults);
        assert_eq!(store.tier_of("startup.dir"), Tier::Baked);
        assert_eq!(store.tier_of("view.showSize"), Tier::Live);
        assert_eq!(store.tier_of("appearance.fontSize"), Tier::Restart);
        assert!(store.check_type("view.showHidden", &json!(true)).is_some());
        assert!(store.check_type("window.width", &json!(400)).is_some());
        assert!(
            store
                .check_type("timing.reloadDebounceMs", &json!(10))
                .is_some()
        );
        assert!(store.check_type("unknownTopLevel", &json!(true)).is_some());
        assert!(
            store
                .check_type("appearance.unknownKey", &json!(true))
                .is_some()
        );
    }
}
