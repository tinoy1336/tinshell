//! Notifications config schema and defaults.

use serde_json::Value;
use tinshell_config::{ConfigStore, Schema};
use tinshell_paths::Paths;

pub const APP: &str = "notifications";
pub const SCHEMA_JSON: &str = include_str!("../config.schema.json");
pub const DEFAULTS_JSON: &str = include_str!("../config.defaults.json");

pub fn schema() -> Schema {
    Schema::from_json(SCHEMA_JSON).expect("notifications config schema parses")
}

pub fn defaults() -> Value {
    serde_json::from_str(DEFAULTS_JSON).expect("notifications config defaults parse")
}

pub fn open(paths: &Paths) -> ConfigStore {
    ConfigStore::for_app(paths, APP, schema(), defaults())
}

/// Keys this build no longer declares. The schema is closed, so a leftover
/// key would make a later reload reject the whole file.
const REMOVED_KEYS: [(&str, &str); 3] = [
    ("centre", "height"),
    ("appearance", "bodyImageWidth"),
    ("appearance", "bodyImageHeight"),
];

/// Drop removed keys from the live tree and persist the pruned document.
/// Returns true only when a key was present.
pub fn prune_removed_keys(store: &mut ConfigStore) -> bool {
    let live = store.all().clone();
    let present: Vec<(&str, &str)> = REMOVED_KEYS
        .iter()
        .copied()
        .filter(|(group, key)| {
            live.get(*group)
                .and_then(Value::as_object)
                .is_some_and(|map| map.contains_key(*key))
        })
        .collect();
    if present.is_empty() {
        return false;
    }
    let mut pruned = live;
    for (group, key) in present {
        if let Some(map) = pruned.get_mut(group).and_then(Value::as_object_mut) {
            map.remove(key);
        }
    }
    store.apply_to_live(pruned.clone());
    let _ = store.queue_write(&pruned, &[]);
    true
}

/// Legacy DND value a pre-store build wrote to the config file.
pub fn legacy_dnd(store: &ConfigStore) -> Option<bool> {
    store.get("dnd.enabled").and_then(Value::as_bool)
}

/// Remove the legacy `dnd` config group from the live tree and file.
pub fn prune_legacy_dnd(store: &mut ConfigStore) -> bool {
    let live = store.all().clone();
    if !live.as_object().is_some_and(|map| map.contains_key("dnd")) {
        return false;
    }
    let mut pruned = live;
    if let Some(map) = pruned.as_object_mut() {
        map.remove("dnd");
    }
    store.apply_to_live(pruned.clone());
    let _ = store.queue_write(&pruned, &[]);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tinshell_paths::{MapEnv, Paths};

    fn isolated(name: &str) -> (Paths, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-notifications-config-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let env = MapEnv::new()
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
        (Paths::resolve(&env).unwrap(), dir)
    }

    #[test]
    fn shipped_defaults_match_approved_config() {
        let defaults = defaults();
        assert_eq!(defaults["popup"]["width"], json!(360));
        assert_eq!(defaults["popup"]["timeout"], json!(15));
        assert_eq!(defaults["popup"]["timeoutLow"], json!(8));
        assert_eq!(defaults["popup"]["timeoutCritical"], json!(0));
        assert_eq!(defaults["popup"]["maxVisible"], json!(5));
        assert_eq!(defaults["popup"]["spacing"], json!(8));
        assert_eq!(defaults["centre"]["width"], json!(500));
        assert_eq!(defaults["centre"]["minHeight"], json!(220));
        assert_eq!(defaults["centre"]["maxHeight"], json!(600));
        assert_eq!(defaults["behaviour"]["hideOnAction"], json!(true));
        assert_eq!(defaults["timing"]["transitionMs"], json!(200));
        assert_eq!(defaults["timing"]["collapseMs"], json!(400));
    }

    #[test]
    fn closed_schema_rejects_dnd_config_key() {
        let (paths, dir) = isolated("closed");
        let live_path = paths.config_file(APP);
        std::fs::create_dir_all(live_path.parent().unwrap()).unwrap();
        std::fs::write(
            &live_path,
            "{\n  \"dnd\": {\n    \"enabled\": true\n  }\n}\n",
        )
        .unwrap();
        let mut store = open(&paths);
        assert!(store.reload().is_err());
        assert!(store.set("dnd.enabled", json!(true)).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn prune_removed_keys_recovers_closed_reload_and_is_idempotent() {
        let (paths, dir) = isolated("prune");
        let live_path = paths.config_file(APP);
        std::fs::create_dir_all(live_path.parent().unwrap()).unwrap();
        std::fs::write(
            &live_path,
            serde_json::to_string_pretty(&json!({
                "centre": {"width": 480, "minHeight": 200, "maxHeight": 640, "height": 600},
                "appearance": {"bodyImageWidth": 200, "bodyImageHeight": 100},
                "popup": {"timeout": 12}
            }))
            .unwrap(),
        )
        .unwrap();
        let mut store = open(&paths);
        assert!(store.reload().is_err());
        assert!(prune_removed_keys(&mut store));
        assert!(store.reload().is_ok());
        let text_after = std::fs::read_to_string(&live_path).unwrap();
        let document: Value = serde_json::from_str(&text_after).unwrap();
        assert!(document["centre"].get("height").is_none());
        assert!(document["appearance"].get("bodyImageWidth").is_none());
        assert!(document["appearance"].get("bodyImageHeight").is_none());
        assert_eq!(document["centre"]["minHeight"], json!(200));
        assert_eq!(document["popup"]["timeout"], json!(12));
        assert!(!prune_removed_keys(&mut store));
        assert_eq!(std::fs::read_to_string(&live_path).unwrap(), text_after);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn legacy_dnd_migrates_then_prunes_the_config_group() {
        let (paths, dir) = isolated("dnd");
        let live_path = paths.config_file(APP);
        std::fs::create_dir_all(live_path.parent().unwrap()).unwrap();
        std::fs::write(&live_path, "{\n  \"dnd\": {\n    \"enabled\": true\n  },\n  \"popup\": {\n    \"timeout\": 10\n  }\n}\n").unwrap();
        let mut store = open(&paths);
        assert_eq!(legacy_dnd(&store), Some(true));
        assert!(prune_legacy_dnd(&mut store));
        assert_eq!(legacy_dnd(&store), None);
        let document: Value =
            serde_json::from_str(&std::fs::read_to_string(&live_path).unwrap()).unwrap();
        assert!(document.get("dnd").is_none());
        assert_eq!(document["popup"]["timeout"], json!(10));
        assert!(!prune_legacy_dnd(&mut store));
        let _ = std::fs::remove_dir_all(dir);
    }
}
