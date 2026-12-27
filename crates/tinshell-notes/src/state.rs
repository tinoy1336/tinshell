//! Notes session state: open notes, closed-note history and save targets.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tinshell_app::session::{WindowGeometry, window_session_state_key};
use tinshell_paths::Paths;
use tinshell_state::{StateKey, StateStore};

pub const STATE_APP: &str = "notes";

/// Saved window geometry in logical screen pixels.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NoteGeometry {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ws: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_description: Option<String>,
}

fn numeric_workspace_name(ws: f64) -> Option<String> {
    if !ws.is_finite() {
        return None;
    }
    Some(if ws.fract() == 0.0 {
        format!("{}", ws as i64)
    } else {
        format!("{ws}")
    })
}

impl NoteGeometry {
    pub fn from_window_geometry(geometry: &WindowGeometry) -> Self {
        Self {
            x: geometry.x,
            y: geometry.y,
            w: geometry.w,
            h: geometry.h,
            ws: geometry.workspace_id,
            workspace_name: geometry.workspace_name.clone(),
            output_name: geometry.output_name.clone(),
            output_description: geometry.output_description.clone(),
        }
    }

    pub fn to_window_geometry(&self) -> WindowGeometry {
        WindowGeometry {
            x: self.x,
            y: self.y,
            w: self.w,
            h: self.h,
            workspace_id: self.ws,
            workspace_name: self
                .workspace_name
                .clone()
                .or_else(|| self.ws.and_then(numeric_workspace_name)),
            output_name: self.output_name.clone(),
            output_description: self.output_description.clone(),
        }
    }
}

/// One open note recorded for session restore.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OpenNoteEntry {
    pub path: String,
    pub ws: f64,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<(usize, usize)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scroll_offset: Option<f64>,
}

impl OpenNoteEntry {
    pub fn new(path: impl Into<String>, ws: f64, x: f64, y: f64, w: f64, h: f64) -> Self {
        Self {
            path: path.into(),
            ws,
            x,
            y,
            w,
            h,
            ..Self::default()
        }
    }

    pub fn to_geometry(&self) -> WindowGeometry {
        WindowGeometry {
            x: self.x,
            y: self.y,
            w: self.w,
            h: self.h,
            workspace_id: Some(self.ws),
            workspace_name: self
                .workspace_name
                .clone()
                .or_else(|| numeric_workspace_name(self.ws)),
            output_name: self.output_name.clone(),
            output_description: self.output_description.clone(),
        }
    }

    pub fn apply_geometry(&mut self, geometry: &WindowGeometry) {
        self.x = geometry.x;
        self.y = geometry.y;
        self.w = geometry.w;
        self.h = geometry.h;
        if let Some(ws) = geometry.workspace_id {
            self.ws = ws;
        }
        if geometry.workspace_name.is_some() {
            self.workspace_name = geometry.workspace_name.clone();
        }
        if geometry.output_name.is_some() {
            self.output_name = geometry.output_name.clone();
        }
        if geometry.output_description.is_some() {
            self.output_description = geometry.output_description.clone();
        }
    }

    pub fn is_valid_entry(value: &Value) -> bool {
        let Some(object) = value.as_object() else {
            return false;
        };
        if !object.get("path").is_some_and(Value::is_string) {
            return false;
        }
        let Ok(entry) = serde_json::from_value::<OpenNoteEntry>(value.clone()) else {
            return false;
        };
        entry.to_geometry().is_valid()
    }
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
            ClosedNote::Entry { geometry, .. } => geometry.clone(),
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
            let rect_valid = ["x", "y", "w", "h"].iter().all(|key| {
                map.get(*key)
                    .and_then(Value::as_f64)
                    .is_some_and(f64::is_finite)
            });
            let ws_valid = match map.get("ws") {
                None => true,
                Some(value) => value.as_f64().is_some_and(f64::is_finite),
            };
            let names_valid = ["workspace_name", "output_name", "output_description"]
                .iter()
                .all(|key| map.get(*key).is_none_or(Value::is_string));
            rect_valid && ws_valid && names_valid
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
            window_session_state_key(),
            StateKey::new("notes", |value| {
                value
                    .as_array()
                    .is_some_and(|items| items.iter().all(OpenNoteEntry::is_valid_entry))
            }),
            StateKey::new("active", Value::is_string),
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
        self.named_pairs().into_iter().collect()
    }

    /// Save targets in file order, oldest first.
    pub fn named_pairs(&self) -> Vec<(String, String)> {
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

    pub fn active(&self) -> Option<String> {
        self.store
            .get("active")
            .and_then(Value::as_str)
            .filter(|key| !key.is_empty())
            .map(str::to_string)
    }

    pub fn set_active(&mut self, active: Option<&str>) -> bool {
        match active {
            Some(key) => {
                if self.store.get("active").and_then(Value::as_str) == Some(key) {
                    return true;
                }
                self.store.set("active", Value::String(key.to_string()))
            }
            None => {
                let current = self.store.get("active").and_then(Value::as_str);
                if current.is_none() || current == Some("") {
                    return true;
                }
                self.store.set("active", Value::String(String::new()))
            }
        }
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
        let pairs: Vec<(String, String)> = named
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        self.set_named_pairs(&pairs)
    }

    /// Persist save targets in the given map order.
    pub fn set_named_pairs(&mut self, pairs: &[(String, String)]) -> bool {
        let mut map = serde_json::Map::new();
        for (key, value) in pairs {
            map.insert(key.clone(), Value::String(value.clone()));
        }
        self.store.set("named", Value::Object(map))
    }

    /// True when the state file on disk records an open note whose file still
    /// exists. Reads the canonical file directly so the lazy restore predicate
    /// sees durable state even before the app loads it.
    pub fn restore_signal(&self) -> bool {
        let Ok(raw) = std::fs::read_to_string(self.store.path()) else {
            return false;
        };
        let Ok(parsed) = serde_json::from_str::<Value>(&raw) else {
            return false;
        };
        parsed
            .get("notes")
            .and_then(Value::as_array)
            .is_some_and(|items| {
                items.iter().any(|item| {
                    item.get("path")
                        .and_then(Value::as_str)
                        .is_some_and(|path| !path.is_empty() && Path::new(path).exists())
                })
            })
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
        let note_file = dir.join("a.md");
        std::fs::write(&note_file, "x").unwrap();
        let entry = OpenNoteEntry {
            path: note_file.to_string_lossy().into_owned(),
            ws: 1.0,
            x: 10.0,
            y: 20.0,
            w: 250.0,
            h: 250.0,
            ..OpenNoteEntry::default()
        };
        assert!(state.set_notes(std::slice::from_ref(&entry)));
        assert!(state.set_closed(&[
            ClosedNote::Path("/tmp/old.md".into()),
            ClosedNote::Entry {
                path: "/tmp/new.md".into(),
                geometry: Some(NoteGeometry::from_window_geometry(&WindowGeometry::new(
                    1.0, 2.0, 3.0, 4.0,
                ))),
            },
        ]));
        let note_path = note_file.to_string_lossy().into_owned();
        assert!(state.set_named(&BTreeMap::from([(
            note_path.clone(),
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
            reloaded
                .named()
                .get(&note_file.to_string_lossy().into_owned())
                .map(String::as_str),
            Some("/tmp/export.md")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn legacy_closed_paths_validate_and_invalid_geometry_drops_closed_key() {
        let dir = scratch("legacy-closed");
        let mut state = state_at(&dir);
        let path = state.path().to_path_buf();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"version":1,"closed":["/tmp/legacy.md",{"path":"/tmp/new.md","geometry":{"x":1,"y":2,"w":3,"h":4}}]}"#,
        )
        .unwrap();
        state.reload();
        let closed = state.closed();
        assert_eq!(closed.len(), 2);
        assert_eq!(closed[0], ClosedNote::Path("/tmp/legacy.md".into()));
        assert_eq!(
            closed[1].geometry(),
            Some(NoteGeometry {
                x: 1.0,
                y: 2.0,
                w: 3.0,
                h: 4.0,
                ..NoteGeometry::default()
            })
        );
        std::fs::write(
            &path,
            r#"{"version":1,"closed":[{"path":"/tmp/bad.md","geometry":{"x":1}}]}"#,
        )
        .unwrap();
        state.reload();
        assert!(state.closed().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn closed_geometry_round_trips_workspace_and_output_and_rejects_bad_shapes() {
        let dir = scratch("closed-workspace");
        let mut state = state_at(&dir);
        let geometry = NoteGeometry {
            x: 40.0,
            y: 60.0,
            w: 300.0,
            h: 200.0,
            ws: Some(4.0),
            workspace_name: Some("4".into()),
            output_name: Some("eDP-1".into()),
            output_description: Some("panel".into()),
        };
        assert!(state.set_closed(&[ClosedNote::Entry {
            path: "/tmp/saved.md".into(),
            geometry: Some(geometry.clone()),
        }]));
        let mut reloaded = state_at(&dir);
        reloaded.reload();
        assert_eq!(reloaded.closed().len(), 1);
        assert_eq!(reloaded.closed()[0].geometry(), Some(geometry));
        let path = reloaded.path().to_path_buf();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"version":1,"closed":[{"path":"/tmp/bad.md","geometry":{"x":1,"y":2,"w":3,"h":4,"ws":"four"}}]}"#,
        )
        .unwrap();
        reloaded.reload();
        assert!(reloaded.closed().is_empty());
        std::fs::write(
            &path,
            r#"{"version":1,"closed":[{"path":"/tmp/bad.md","geometry":{"x":1,"y":2,"w":3,"h":4,"output_name":7}}]}"#,
        )
        .unwrap();
        reloaded.reload();
        assert!(reloaded.closed().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn restore_signal_requires_an_existing_note_and_order_is_preserved() {
        let dir = scratch("restore-signal-order");
        let mut state = state_at(&dir);
        let existing = dir.join("exists.md");
        std::fs::write(&existing, "x").unwrap();
        let missing = dir.join("missing.md");
        state.set_notes(&[OpenNoteEntry {
            path: missing.to_string_lossy().into_owned(),
            ws: 1.0,
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
            ..OpenNoteEntry::default()
        }]);
        assert!(!state.restore_signal());
        state.set_notes(&[OpenNoteEntry {
            path: existing.to_string_lossy().into_owned(),
            ws: 1.0,
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
            ..OpenNoteEntry::default()
        }]);
        assert!(state.restore_signal());
        state.set_named_pairs(&[
            ("/z.md".into(), "/out/z.md".into()),
            ("/a.md".into(), "/out/a.md".into()),
        ]);
        let mut reloaded = state_at(&dir);
        reloaded.reload();
        assert_eq!(
            reloaded.named_pairs(),
            vec![
                ("/z.md".to_string(), "/out/z.md".to_string()),
                ("/a.md".to_string(), "/out/a.md".to_string())
            ]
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
