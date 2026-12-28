//! Media config schema and defaults.

use serde_json::Value;
use tinshell_config::ConfigStore;

tinshell_config::app_config!("media", "../config.schema.json", "../config.defaults.json");

/// Drop legacy appearance keys the closed schema does not declare so a config
/// carrying them still reloads. Writes nothing when none are present.
pub fn prune_removed_keys(store: &mut ConfigStore) -> bool {
    let Some(appearance) = store.get("appearance").and_then(Value::as_object) else {
        return false;
    };
    let removed: Vec<&str> = ["rounding", "fontSize", "iconSize"]
        .into_iter()
        .filter(|key| appearance.contains_key(*key))
        .collect();
    if removed.is_empty() {
        return false;
    }
    let mut clone = store.all().clone();
    if let Some(map) = clone.get_mut("appearance").and_then(Value::as_object_mut) {
        for key in removed {
            map.remove(key);
        }
    }
    store.apply_to_live(clone.clone());
    store.queue_write(&clone, &[]).is_ok()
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
    fn prunes_legacy_appearance_keys_and_leaves_clean_files_alone() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-media-config-{}-prune",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("media.json");
        let legacy = json!({
            "appearance": {
                "cardColour": "#0a0c11",
                "cardAlpha": 0.5,
                "rounding": 12,
                "fontSize": 15,
                "iconSize": 18
            }
        });
        std::fs::write(&path, serde_json::to_string(&legacy).unwrap()).unwrap();
        let mut store = ConfigStore::new(&path, schema(), defaults());
        assert!(prune_removed_keys(&mut store));
        assert!(store.get("appearance.rounding").is_none());
        assert!(store.get("appearance.fontSize").is_none());
        assert!(store.get("appearance.iconSize").is_none());
        assert!(store.reload().is_ok());
        assert!(!prune_removed_keys(&mut store));
        let _ = std::fs::remove_dir_all(dir);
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
