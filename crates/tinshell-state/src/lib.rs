//! Versioned per-app state stores for tinshell v2.
//!
//! State lives at `~/.local/state/tinshell/apps/<app>/state.json` in
//! production. Each store carries a format version and a fixed key table with
//! validators. Invalid values are dropped on load and rejected on set. Writes
//! are synchronous and atomic. A missing or unparseable file loads as empty.

use std::fs;
use std::path::{Path, PathBuf};

use serde::ser::SerializeMap;
use serde::{Serialize, Serializer};
use serde_json::{Map, Value};

use tinshell_fs::write_atomic;
use tinshell_paths::Paths;

/// One state key and its validator.
pub struct StateKey {
    name: String,
    validate: Box<dyn Fn(&Value) -> bool>,
}

impl StateKey {
    pub fn new(name: impl Into<String>, validate: impl Fn(&Value) -> bool + 'static) -> Self {
        Self {
            name: name.into(),
            validate: Box::new(validate),
        }
    }
}

/// State store bound to one file.
pub struct StateStore {
    path: PathBuf,
    version: u32,
    keys: Vec<StateKey>,
    mirror: Map<String, Value>,
}

impl StateStore {
    /// Create a store for one file and load it.
    pub fn new(path: impl Into<PathBuf>, version: u32, keys: Vec<StateKey>) -> Self {
        let mut store = Self {
            path: path.into(),
            version,
            keys,
            mirror: Map::new(),
        };
        store.load();
        store
    }

    /// Create a store under the resolved app state directory.
    pub fn for_app(
        paths: &Paths,
        app: &str,
        file: &str,
        version: u32,
        keys: Vec<StateKey>,
    ) -> Self {
        Self::new(paths.state_file(app, file), version, keys)
    }

    /// Absolute state file path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Mirror value for a key.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.mirror.get(key)
    }

    /// Validate, update and persist one key.
    pub fn set(&mut self, key: &str, value: Value) -> bool {
        let Some(spec) = self.keys.iter().find(|spec| spec.name == key) else {
            return false;
        };
        if !(spec.validate)(&value) {
            return false;
        }
        self.mirror.insert(key.to_string(), value);
        self.write()
    }

    /// Re-read the state file into the mirror.
    pub fn reload(&mut self) {
        self.load();
    }

    /// Human-readable payload for debug output.
    pub fn dump(&self) -> String {
        let payload = StatePayload {
            version: self.version,
            keys: &self.keys,
            mirror: &self.mirror,
        };
        let mut text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string());
        text.push('\n');
        text
    }

    fn write(&self) -> bool {
        let payload = StatePayload {
            version: self.version,
            keys: &self.keys,
            mirror: &self.mirror,
        };
        let mut text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".into());
        text.push('\n');
        write_atomic(&self.path, text.as_bytes()).is_ok()
    }

    fn load(&mut self) {
        self.mirror.clear();
        let Ok(raw) = fs::read_to_string(&self.path) else {
            return;
        };
        let Ok(Value::Object(mut parsed)) = serde_json::from_str::<Value>(&raw) else {
            return;
        };
        for spec in &self.keys {
            if let Some(value) = parsed.remove(&spec.name)
                && (spec.validate)(&value)
            {
                self.mirror.insert(spec.name.clone(), value);
            }
        }
    }
}

struct StatePayload<'a> {
    version: u32,
    keys: &'a [StateKey],
    mirror: &'a Map<String, Value>,
}

impl Serialize for StatePayload<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("version", &self.version)?;
        for spec in self.keys {
            if let Some(value) = self.mirror.get(&spec.name) {
                map.serialize_entry(&spec.name, value)?;
            }
        }
        map.end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn temp_path(name: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir()
            .join(format!("tinshell-state-test-{}-{n}", std::process::id()))
            .join(name)
    }

    fn files_keys() -> Vec<StateKey> {
        vec![
            StateKey::new("showHidden", Value::is_boolean),
            StateKey::new("count", Value::is_u64),
        ]
    }

    #[test]
    fn missing_and_unparseable_files_load_empty() {
        let path = temp_path("missing/state.json");
        let store = StateStore::new(&path, 1, files_keys());
        assert_eq!(store.get("showHidden"), None);

        write_atomic(&path, b"{broken").unwrap();
        let store = StateStore::new(&path, 1, files_keys());
        assert_eq!(store.get("showHidden"), None);
        let _ = fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn invalid_values_are_dropped_on_load_and_unknown_keys_ignored() {
        let path = temp_path("drop/state.json");
        write_atomic(
            &path,
            br#"{"version":1,"showHidden":"yes","count":3,"extra":true}"#,
        )
        .unwrap();
        let store = StateStore::new(&path, 1, files_keys());
        assert_eq!(store.get("showHidden"), None);
        assert_eq!(store.get("count"), Some(&json!(3)));
        assert_eq!(store.get("extra"), None);
        let _ = fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn set_rejects_unknown_key_and_invalid_value() {
        let path = temp_path("reject/state.json");
        let mut store = StateStore::new(&path, 1, files_keys());
        assert!(!store.set("missing", json!(true)));
        assert!(!store.set("showHidden", json!("yes")));
        assert_eq!(store.get("showHidden"), None);
        assert!(!path.exists());
    }

    #[test]
    fn set_writes_version_and_only_mirrored_keys() {
        let path = temp_path("write/state.json");
        let mut store = StateStore::new(&path, 1, files_keys());
        assert!(store.set("showHidden", json!(true)));
        assert!(store.set("count", json!(2)));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\n  \"version\": 1,\n  \"showHidden\": true,\n  \"count\": 2\n}\n"
        );
        let _ = fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn reload_adopts_external_changes_and_drops_invalid() {
        let path = temp_path("reload/state.json");
        let mut store = StateStore::new(&path, 1, files_keys());
        assert!(store.set("showHidden", json!(false)));
        write_atomic(&path, br#"{"version":1,"showHidden":true,"count":"bad"}"#).unwrap();
        store.reload();
        assert_eq!(store.get("showHidden"), Some(&json!(true)));
        assert_eq!(store.get("count"), None);
        assert_eq!(
            store.dump(),
            "{\n  \"version\": 1,\n  \"showHidden\": true\n}\n"
        );
        let _ = fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn store_loads_through_resolved_app_state_path() {
        let paths = Paths::resolve(
            &tinshell_paths::MapEnv::new()
                .with("HOME", "/tmp/tester")
                .with("XDG_CONFIG_HOME", "/tmp/tester/.config")
                .with("XDG_STATE_HOME", "/tmp/state-test")
                .with("XDG_DATA_HOME", "/tmp/data-test")
                .with("XDG_CACHE_HOME", "/tmp/cache-test")
                .with("XDG_RUNTIME_DIR", "/tmp/run-test"),
        )
        .unwrap();
        let store = StateStore::for_app(&paths, "files", "state.json", 1, files_keys());
        assert_eq!(
            store.path(),
            Path::new("/tmp/state-test/tinshell/apps/files/state.json")
        );
    }
}
