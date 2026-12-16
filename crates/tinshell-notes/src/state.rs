//! Notes session state: open notes, closed-note history and save targets.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tinshell_paths::Paths;
use tinshell_state::{StateKey, StateStore};

pub const STATE_APP: &str = "notes";

/// Saved window geometry in logical screen pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NoteGeometry {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// One open note recorded for session restore.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenNoteEntry {
    pub path: String,
    pub ws: f64,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// A closed note: a bare path string or an entry carrying geometry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ClosedNote {
    Path(String),
    Entry {
        path: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        geometry: Option<NoteGeometry>,
    },
}

impl ClosedNote {
    pub fn path(&self) -> &str {
        match self {
            ClosedNote::Path(path) => path,
            ClosedNote::Entry { path, .. } => path,
        }
    }

    pub fn geometry(&self) -> Option<NoteGeometry> {
        match self {
            ClosedNote::Path(_) => None,
            ClosedNote::Entry { geometry, .. } => *geometry,
        }
    }
}

fn is_closed_entry(value: &Value) -> bool {
    if value.is_string() {
        return true;
    }
    let Some(object) = value.as_object() else {
        return false;
    };
    if !object.get("path").is_some_and(Value::is_string) {
        return false;
    }
    match object.get("geometry") {
        None => true,
        Some(geometry) => {
            let Some(map) = geometry.as_object() else {
                return false;
            };
            ["x", "y", "w", "h"].iter().all(|key| {
                map.get(*key)
                    .and_then(Value::as_f64)
                    .is_some_and(f64::is_finite)
            })
        }
    }
}

/// Versioned state store wrapper for the notes app.
pub struct NotesState {
    store: StateStore,
}

impl NotesState {
    pub fn for_paths(paths: &Paths) -> Self {
        let keys = vec![
            StateKey::new("notes", Value::is_array),
            StateKey::new("closed", |value| {
                value
                    .as_array()
                    .is_some_and(|items| items.iter().all(is_closed_entry))
            }),
            StateKey::new("named", |value| {
                value
                    .as_object()
                    .is_some_and(|map| map.values().all(Value::is_string))
            }),
        ];
        Self {
            store: StateStore::for_app(paths, STATE_APP, "state.json", 1, keys),
        }
    }

    pub fn path(&self) -> &Path {
        self.store.path()
    }

    pub fn reload(&mut self) {
        self.store.reload();
    }

    pub fn notes(&self) -> Vec<OpenNoteEntry> {
        self.store
            .get("notes")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| serde_json::from_value(item.clone()).ok())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn closed(&self) -> Vec<ClosedNote> {
        self.store
            .get("closed")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| serde_json::from_value(item.clone()).ok())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn named(&self) -> BTreeMap<String, String> {
        self.store
            .get("named")
            .and_then(Value::as_object)
            .map(|map| {
                map.iter()
                    .filter_map(|(key, value)| {
                        value.as_str().map(|text| (key.clone(), text.to_string()))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn set_notes(&mut self, notes: &[OpenNoteEntry]) -> bool {
        let value = serde_json::to_value(notes).unwrap_or_else(|_| json!([]));
        self.store.set("notes", value)
    }

    pub fn set_closed(&mut self, closed: &[ClosedNote]) -> bool {
        let value = serde_json::to_value(closed).unwrap_or_else(|_| json!([]));
        self.store.set("closed", value)
    }

    pub fn set_named(&mut self, named: &BTreeMap<String, String>) -> bool {
        let value = serde_json::to_value(named).unwrap_or_else(|_| json!({}));
        self.store.set("named", value)
    }

    /// True when the state file records open notes for restore.
    pub fn restore_signal(&self) -> bool {
        !self.notes().is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-notes-state-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn state_at(dir: &std::path::Path) -> NotesState {
        let env = tinshell_paths::MapEnv::new()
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
        NotesState::for_paths(&Paths::resolve(&env).unwrap())
    }

    #[test]
    fn notes_closed_and_named_round_trip() {
        let dir = scratch("roundtrip");
        let mut state = state_at(&dir);
        assert!(!state.restore_signal());
        let entry = OpenNoteEntry {
            path: "/tmp/a.md".into(),
            ws: 1.0,
            x: 10.0,
            y: 20.0,
            w: 250.0,
            h: 250.0,
        };
        assert!(state.set_notes(std::slice::from_ref(&entry)));
        assert!(state.set_closed(&[
            ClosedNote::Path("/tmp/old.md".into()),
            ClosedNote::Entry {
                path: "/tmp/new.md".into(),
                geometry: Some(NoteGeometry {
                    x: 1.0,
                    y: 2.0,
                    w: 3.0,
                    h: 4.0,
                }),
            },
        ]));
        assert!(state.set_named(&BTreeMap::from([(
            "/tmp/a.md".into(),
            "/tmp/export.md".into(),
        )])));
        let mut reloaded = state_at(&dir);
        reloaded.reload();
        assert!(reloaded.restore_signal());
        assert_eq!(reloaded.notes(), vec![entry]);
        assert_eq!(reloaded.closed().len(), 2);
        assert_eq!(reloaded.closed()[0].geometry(), None);
        assert_eq!(reloaded.closed()[1].path(), "/tmp/new.md");
        assert_eq!(
            reloaded.named().get("/tmp/a.md").map(String::as_str),
            Some("/tmp/export.md")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn invalid_persisted_values_are_dropped_on_reload() {
        let dir = scratch("invalid");
        let mut state = state_at(&dir);
        let path = state.path().to_path_buf();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"version":1,"notes":"bad","closed":[{"path":"/tmp/a.md","geometry":{"x":1}}],"named":{"a":1}}"#,
        )
        .unwrap();
        state.reload();
        assert!(state.notes().is_empty());
        assert!(state.closed().is_empty());
        assert!(state.named().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
