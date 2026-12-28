//! Annotation colour history and window-session state.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tinshell_app::session::{WindowGeometry, WindowRecord, WindowSession, path_exists};
use tinshell_config::ConfigStore;
use tinshell_paths::Paths;
use tinshell_state::{StateKey, StateStore};

use crate::tools::{Stroke, ToolMode};

pub const STATE_APP: &str = "annotate";
/// Number of one-click colour chips in the picker row.
pub const RECENT_COLOURS_MAX: usize = 6;
/// Default colour when a payload omits one.
pub const DEFAULT_COLOUR: &str = "#8ab5f7";
/// Default line width when a payload omits one.
pub const DEFAULT_LINE_WIDTH: f64 = 9.0;
/// Upper bound for a persisted stroke width in image pixels.
const MAX_STROKE_WIDTH: f64 = 1_000_000.0;

fn default_mode() -> String {
    "freehand".to_string()
}

fn default_colour() -> String {
    DEFAULT_COLOUR.to_string()
}

fn default_line_width() -> f64 {
    DEFAULT_LINE_WIDTH
}

/// One document snapshot inside a persisted image-replacement history step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AnnotateDocumentSnapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_path: Option<String>,
    #[serde(default)]
    pub in_memory: bool,
    #[serde(default)]
    pub dirty: bool,
    #[serde(default)]
    pub title_base: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub strokes: Vec<Stroke>,
}

/// One undo/redo history step persisted alongside the current document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AnnotateHistoryEntry {
    Stroke {
        stroke: Stroke,
    },
    Image {
        before: AnnotateDocumentSnapshot,
        after: AnnotateDocumentSnapshot,
    },
}

/// Per-editor payload stored in one `windows` session record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnnotateWindowPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_path: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub strokes: Vec<Stroke>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redo_stack: Vec<Stroke>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub undo_steps: Vec<AnnotateHistoryEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redo_steps: Vec<AnnotateHistoryEntry>,
    #[serde(default = "default_mode")]
    pub mode: String,
    #[serde(default = "default_colour")]
    pub colour: String,
    #[serde(default = "default_line_width")]
    pub line_width: f64,
    #[serde(default)]
    pub dirty: bool,
    #[serde(default)]
    pub tools_scroll: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_base: Option<String>,
}

impl Default for AnnotateWindowPayload {
    fn default() -> Self {
        Self {
            source_path: None,
            image_path: None,
            working_path: None,
            strokes: Vec::new(),
            redo_stack: Vec::new(),
            undo_steps: Vec::new(),
            redo_steps: Vec::new(),
            mode: default_mode(),
            colour: default_colour(),
            line_width: default_line_width(),
            dirty: false,
            tools_scroll: 0.0,
            width: None,
            height: None,
            title_base: None,
        }
    }
}

fn valid_string(text: &str, max_len: usize) -> bool {
    !text.is_empty() && text.len() <= max_len && !text.chars().any(char::is_control)
}

fn valid_path_string(path: &str) -> bool {
    valid_string(path, 4096)
}

fn valid_optional_path(path: &Option<String>) -> bool {
    path.as_deref().is_none_or(valid_path_string)
}

fn valid_optional_dimension(value: Option<f64>) -> bool {
    value.is_none_or(|value| value.is_finite() && value > 0.0 && value <= 1_000_000.0)
}

fn valid_colour(colour: &str) -> bool {
    valid_string(colour, 64)
}

fn valid_document_snapshot(snapshot: &AnnotateDocumentSnapshot) -> bool {
    valid_optional_path(&snapshot.image_path)
        && valid_optional_path(&snapshot.source_path)
        && valid_optional_path(&snapshot.working_path)
        && snapshot.title_base.len() <= 512
        && !snapshot.title_base.chars().any(char::is_control)
        && snapshot.strokes.iter().all(valid_stroke)
}

fn valid_history_entry(entry: &AnnotateHistoryEntry) -> bool {
    match entry {
        AnnotateHistoryEntry::Stroke { stroke } => valid_stroke(stroke),
        AnnotateHistoryEntry::Image { before, after } => {
            valid_document_snapshot(before) && valid_document_snapshot(after)
        }
    }
}

fn valid_stroke(stroke: &Stroke) -> bool {
    let valid_point = |point: &[f64; 2]| point.iter().all(|value| value.is_finite());
    match stroke {
        Stroke::Freehand {
            colour,
            width,
            points,
            ..
        } => {
            valid_colour(colour)
                && width.is_finite()
                && *width > 0.0
                && *width <= MAX_STROKE_WIDTH
                && points.iter().all(valid_point)
        }
        Stroke::Arrow {
            colour,
            width,
            from,
            to,
        }
        | Stroke::Rect {
            colour,
            width,
            from,
            to,
            ..
        } => {
            valid_colour(colour)
                && width.is_finite()
                && *width > 0.0
                && *width <= MAX_STROKE_WIDTH
                && valid_point(from)
                && valid_point(to)
        }
        Stroke::Text {
            colour,
            width,
            pos,
            text,
            font_size,
        } => {
            valid_colour(colour)
                && width.is_finite()
                && *width > 0.0
                && *width <= MAX_STROKE_WIDTH
                && valid_point(pos)
                && text.len() <= 1_000_000
                && font_size.is_finite()
                && *font_size > 0.0
                && *font_size <= 1024.0
        }
    }
}

impl AnnotateWindowPayload {
    pub fn validate(&self) -> Result<(), String> {
        for (name, path) in [
            ("source path", &self.source_path),
            ("image path", &self.image_path),
            ("working path", &self.working_path),
        ] {
            if !valid_optional_path(path) {
                return Err(format!("annotate {name} is invalid"));
            }
        }
        if ToolMode::parse(&self.mode).is_none() {
            return Err("annotate tool mode is invalid".to_string());
        }
        if !valid_colour(&self.colour) {
            return Err("annotate colour is invalid".to_string());
        }
        if !self.line_width.is_finite() || self.line_width <= 0.0 || self.line_width > 1024.0 {
            return Err("annotate line width is invalid".to_string());
        }
        if !self.tools_scroll.is_finite()
            || self.tools_scroll < 0.0
            || self.tools_scroll > 1_000_000.0
        {
            return Err("annotate tool scroll is invalid".to_string());
        }
        if !valid_optional_dimension(self.width) || !valid_optional_dimension(self.height) {
            return Err("annotate window size is invalid".to_string());
        }
        if let Some(title) = &self.title_base
            && (title.len() > 512 || title.chars().any(char::is_control))
        {
            return Err("annotate title base is invalid".to_string());
        }
        if !self.strokes.iter().all(valid_stroke) {
            return Err("annotate strokes are invalid".to_string());
        }
        if !self.redo_stack.iter().all(valid_stroke) {
            return Err("annotate redo stack is invalid".to_string());
        }
        for (name, steps) in [
            ("undo steps", &self.undo_steps),
            ("redo steps", &self.redo_steps),
        ] {
            if !steps.iter().all(valid_history_entry) {
                return Err(format!("annotate {name} are invalid"));
            }
        }
        Ok(())
    }

    pub fn is_valid(&self) -> bool {
        self.validate().is_ok()
    }

    pub fn from_record(record: &WindowRecord) -> Option<Self> {
        let payload: Self = serde_json::from_value(record.state.clone()).ok()?;
        payload.is_valid().then_some(payload)
    }

    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    /// True when the source, loaded image or working target still exists.
    pub fn has_existing_image(&self) -> bool {
        self.source_path.as_deref().is_some_and(path_exists)
            || self.image_path.as_deref().is_some_and(path_exists)
            || self.working_path.as_deref().is_some_and(path_exists)
    }
}

/// One explicitly closed annotate window kept at the top of the reopen stack.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnnotateClosedWindow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    pub state: AnnotateWindowPayload,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geometry: Option<WindowGeometry>,
}

impl AnnotateClosedWindow {
    pub fn validate(&self) -> Result<(), String> {
        if let Some(key) = &self.key
            && !valid_string(key, 512)
        {
            return Err("annotate closed window key is invalid".to_string());
        }
        self.state.validate()?;
        if let Some(geometry) = &self.geometry {
            geometry.validate()?;
        }
        Ok(())
    }

    pub fn is_valid_value(value: &Value) -> bool {
        serde_json::from_value::<Self>(value.clone()).is_ok_and(|entry| entry.validate().is_ok())
    }
}

/// Validate a `closed` state value.
pub fn valid_annotate_closed_value(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|items| items.iter().all(AnnotateClosedWindow::is_valid_value))
}

/// Validate a `windows` state value including each editor payload.
pub fn valid_annotate_windows_value(value: &Value) -> bool {
    let Some(session) = WindowSession::from_value(value) else {
        return false;
    };
    session.windows.iter().all(|record| {
        serde_json::from_value::<AnnotateWindowPayload>(record.state.clone())
            .is_ok_and(|payload| payload.is_valid())
    })
}

/// StateStore key for the annotate window session.
pub fn windows_state_key() -> StateKey {
    StateKey::new("windows", valid_annotate_windows_value)
}

/// Versioned state store wrapper for colour history and open windows.
pub struct AnnotateState {
    store: StateStore,
}

impl AnnotateState {
    pub fn for_paths(paths: &Paths) -> Self {
        let keys = vec![
            StateKey::new("colours", |value| {
                value
                    .as_array()
                    .is_some_and(|items| items.iter().all(Value::is_string))
            }),
            windows_state_key(),
            StateKey::new("closed", valid_annotate_closed_value),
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

    pub fn stored_colours(&self) -> Vec<String> {
        self.store
            .get("colours")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Configured default colours deduplicated case-insensitively and capped.
    pub fn default_colours(config: &ConfigStore) -> Vec<String> {
        let configured = config
            .get("tools.colours")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        dedupe(configured)
    }

    /// Picker list: used colours most recent first, or the configured seed
    /// when nothing has been used yet.
    pub fn recent_colours(&mut self, config: &ConfigStore) -> Vec<String> {
        self.reload();
        let stored = dedupe(self.stored_colours());
        if stored.is_empty() {
            Self::default_colours(config)
        } else {
            stored
        }
    }

    pub fn windows(&self) -> WindowSession {
        self.store
            .get("windows")
            .and_then(WindowSession::from_value)
            .unwrap_or_default()
    }

    /// Persist the window session when its value changed.
    pub fn set_windows(&mut self, session: &WindowSession) -> bool {
        let value = session.to_value();
        if self.store.get("windows") == Some(&value) {
            return true;
        }
        self.store.set("windows", value)
    }

    pub fn closed(&self) -> Vec<AnnotateClosedWindow> {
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

    pub fn set_closed(&mut self, closed: &[AnnotateClosedWindow]) -> bool {
        let value = serde_json::to_value(closed).unwrap_or_else(|_| json!([]));
        if self.store.get("closed") == Some(&value) {
            return true;
        }
        self.store.set("closed", value)
    }

    /// True when durable state records an editor whose image still exists.
    /// Reads the state file directly so the lazy restore predicate sees it
    /// before the app mounts.
    pub fn restore_signal(&self) -> bool {
        let Ok(raw) = std::fs::read_to_string(self.store.path()) else {
            return false;
        };
        let Ok(parsed) = serde_json::from_str::<Value>(&raw) else {
            return false;
        };
        parsed
            .get("windows")
            .and_then(WindowSession::from_value)
            .is_some_and(|session| {
                session.windows.iter().any(|record| {
                    AnnotateWindowPayload::from_record(record)
                        .is_some_and(|payload| payload.has_existing_image())
                })
            })
    }

    /// Record a used colour. Reusing the current first colour writes nothing.
    pub fn remember_colour(&mut self, config: &ConfigStore, colour: &str) {
        let list = self.recent_colours(config);
        if list.first().map(String::as_str) == Some(colour) {
            return;
        }
        let mut next = vec![colour.to_string()];
        next.extend(list);
        let value = json!(dedupe(next));
        self.store.set("colours", value);
    }
}

/// Deduplicate case-insensitively keeping the first spelling, then cap.
pub fn dedupe(colours: Vec<String>) -> Vec<String> {
    let mut seen = Vec::new();
    let mut out = Vec::new();
    for colour in colours {
        let key = colour.to_lowercase();
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        out.push(colour);
        if out.len() == RECENT_COLOURS_MAX {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;
    use crate::test_support::scratch;
    use tinshell_app::session::WindowGeometry;

    fn paths_at(dir: &std::path::Path) -> Paths {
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
        Paths::resolve(&env).unwrap()
    }

    #[test]
    fn history_seeds_from_config_and_records_reused_colours() {
        let dir = scratch("state", "history");
        let paths = paths_at(&dir);
        let config = ConfigStore::new(
            paths.config_file("annotate"),
            config::schema(),
            config::defaults(),
        );
        let mut state = AnnotateState::for_paths(&paths);
        assert_eq!(state.path(), paths.state_file("annotate", "state.json"));
        let seed = state.recent_colours(&config);
        assert_eq!(seed.len(), 6);
        assert_eq!(seed[0], "#8ab5f7");
        assert!(!state.path().exists());
        state.remember_colour(&config, "#8ab5f7");
        assert!(!state.path().exists());
        state.remember_colour(&config, "#EF5350");
        assert_eq!(state.stored_colours().len(), 6);
        assert_eq!(
            state.stored_colours().first().map(String::as_str),
            Some("#EF5350")
        );
        assert!(!state.stored_colours().contains(&"#ef5350".to_string()));
        state.remember_colour(&config, "#ef5350");
        assert_eq!(
            state.stored_colours().first().map(String::as_str),
            Some("#ef5350")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    fn sample_payload(source: &str) -> AnnotateWindowPayload {
        AnnotateWindowPayload {
            source_path: Some(source.to_string()),
            image_path: Some(source.to_string()),
            working_path: None,
            strokes: vec![Stroke::Arrow {
                colour: "#ffffff".into(),
                width: 4.0,
                from: [1.0, 2.0],
                to: [3.0, 4.0],
            }],
            redo_stack: vec![Stroke::Freehand {
                colour: "#ffffff".into(),
                width: 4.0,
                points: vec![[1.0, 1.0], [2.0, 2.0]],
                highlighter: false,
            }],
            undo_steps: Vec::new(),
            redo_steps: Vec::new(),
            mode: "arrow".into(),
            colour: "#abcdef".into(),
            line_width: 12.0,
            dirty: true,
            tools_scroll: 15.0,
            width: Some(820.0),
            height: Some(560.0),
            title_base: Some("shot.png".into()),
        }
    }

    #[test]
    fn windows_key_validates_records_and_payloads() {
        let dir = scratch("state", "windows-valid");
        let paths = paths_at(&dir);
        let mut state = AnnotateState::for_paths(&paths);
        let image = dir.join("shot.png");
        std::fs::write(&image, b"fixture").unwrap();
        let payload = sample_payload(&image.to_string_lossy());
        let record = WindowRecord::new(
            "annotate-1",
            "shot.png",
            WindowGeometry::new(10.0, 20.0, 630.0, 450.0),
        )
        .with_state(payload.to_value());
        let session = WindowSession {
            windows: vec![record.clone()],
            active: Some("annotate-1".into()),
        };
        assert!(state.set_windows(&session));
        assert!(state.path().exists());
        assert_eq!(state.windows(), session);

        let mut bad_payload = payload.clone();
        bad_payload.mode = "laser".into();
        let bad = WindowSession {
            windows: vec![record.clone().with_state(bad_payload.to_value())],
            active: None,
        };
        assert!(!state.set_windows(&bad));
        assert_eq!(state.windows(), session);

        let missing_payload = WindowSession {
            windows: vec![WindowRecord::new(
                "annotate-1",
                "shot.png",
                WindowGeometry::new(10.0, 20.0, 630.0, 450.0),
            )],
            active: None,
        };
        assert!(!state.set_windows(&missing_payload));

        let duplicate = WindowSession {
            windows: vec![record.clone(), record.clone()],
            active: None,
        };
        assert!(!state.set_windows(&duplicate));

        let invalid_geometry = WindowSession {
            windows: vec![
                WindowRecord::new(
                    "annotate-1",
                    "shot.png",
                    WindowGeometry::new(0.0, 0.0, 0.0, 450.0),
                )
                .with_state(payload.to_value()),
            ],
            active: None,
        };
        assert!(!state.set_windows(&invalid_geometry));

        let mut bad_stroke = payload;
        bad_stroke.strokes[0] = Stroke::Arrow {
            colour: "#ffffff".into(),
            width: -1.0,
            from: [0.0, 0.0],
            to: [1.0, 1.0],
        };
        let bad_stroke_session = WindowSession {
            windows: vec![record.with_state(bad_stroke.to_value())],
            active: None,
        };
        assert!(!state.set_windows(&bad_stroke_session));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn restore_signal_requires_existing_source_or_working_image() {
        let dir = scratch("state", "windows-signal");
        let paths = paths_at(&dir);
        let mut state = AnnotateState::for_paths(&paths);
        let image = dir.join("shot.png");
        let payload = sample_payload(&image.to_string_lossy());
        let record = WindowRecord::new(
            "annotate-1",
            "shot.png",
            WindowGeometry::new(10.0, 20.0, 630.0, 450.0),
        )
        .with_state(payload.to_value());
        let session = WindowSession {
            windows: vec![record],
            active: None,
        };
        assert!(state.set_windows(&session));
        assert!(!state.restore_signal());
        std::fs::write(&image, b"fixture").unwrap();
        assert!(state.restore_signal());
        let _ = std::fs::remove_file(&image);
        assert!(!state.restore_signal());

        let work = dir.join("shot-annotated.png");
        std::fs::write(&work, b"fixture").unwrap();
        let mut working = sample_payload("");
        working.source_path = None;
        working.image_path = None;
        working.working_path = Some(work.to_string_lossy().into_owned());
        let working_record = WindowRecord::new(
            "annotate-1",
            "shot.png",
            WindowGeometry::new(10.0, 20.0, 630.0, 450.0),
        )
        .with_state(working.to_value());
        assert!(state.set_windows(&WindowSession {
            windows: vec![working_record],
            active: None,
        }));
        assert!(state.restore_signal());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn closed_stack_validates_entries_geometry_and_payloads() {
        let dir = scratch("state", "closed-stack");
        let paths = paths_at(&dir);
        let image = dir.join("shot.png");
        std::fs::write(&image, b"fixture").unwrap();
        let payload = sample_payload(&image.to_string_lossy());
        let entry = AnnotateClosedWindow {
            key: Some("annotate-3".into()),
            state: payload.clone(),
            geometry: Some(WindowGeometry {
                x: 10.0,
                y: 20.0,
                w: 630.0,
                h: 450.0,
                workspace_id: Some(4.0),
                workspace_name: Some("4".into()),
                output_name: Some("eDP-1".into()),
                output_description: None,
            }),
        };
        let mut state = AnnotateState::for_paths(&paths);
        assert!(state.set_closed(std::slice::from_ref(&entry)));
        assert_eq!(state.closed(), vec![entry.clone()]);

        let mut bad_geometry = AnnotateClosedWindow {
            key: Some("annotate-4".into()),
            state: payload,
            geometry: Some(WindowGeometry::new(0.0, 0.0, 0.0, 450.0)),
        };
        assert!(!state.set_closed(&[bad_geometry.clone()]));
        bad_geometry.geometry = Some(WindowGeometry::new(0.0, 0.0, 630.0, 450.0));
        bad_geometry.state.mode = "bogus".into();
        assert!(!state.set_closed(&[bad_geometry]));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stroke_width_validation_accepts_large_image_pixel_widths() {
        let mut payload = sample_payload("/tmp/shot.png");
        payload.strokes[0] = Stroke::Freehand {
            colour: "#ffffff".into(),
            width: 12_000.0,
            points: vec![[1.0, 1.0], [2.0, 2.0]],
            highlighter: false,
        };
        assert!(
            payload.validate().is_ok(),
            "large image width should persist"
        );
        payload.strokes[0] = Stroke::Freehand {
            colour: "#ffffff".into(),
            width: 1_000_001.0,
            points: vec![[1.0, 1.0], [2.0, 2.0]],
            highlighter: false,
        };
        assert!(payload.validate().is_err(), "out-of-range width is refused");
    }

    #[test]
    fn dedupe_is_case_insensitive_and_capped() {
        let colours = vec![
            "#aaa".to_string(),
            "#AAA".to_string(),
            "#1".into(),
            "#2".into(),
            "#3".into(),
            "#4".into(),
            "#5".into(),
            "#6".into(),
        ];
        let unique = dedupe(colours);
        assert_eq!(unique.len(), 6);
        assert_eq!(unique[0], "#aaa");
        assert_eq!(unique[1], "#1");
    }
}
