//! Files window session payloads and compositor placement tracking.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tinshell_app::session::{
    HyprlandBridge, PlacementConfig, PlacementContext, PlacementTick, PlacementTracker,
    PlacementWindow, WindowGeometry, resolve_placement,
};

use crate::browser::{BrowserWindow, ColumnWidths};
use crate::preview::{PreviewMode, PreviewSession, PreviewSettings};
use tinshell_ui::file_browser::{SortKey, SortOrder};

/// Rule-name prefix used for restored files windows.
pub const FILES_RESTORE_RULE_PREFIX: &str = "files-restore";
/// Cadence for sampling live files window geometry.
pub const FILES_PLACEMENT_POLL_MS: u64 = 2000;

fn default_sort_key() -> String {
    "name".to_string()
}

fn default_true() -> bool {
    true
}

fn default_preview_mode() -> String {
    "pane".to_string()
}

fn default_preview_width() -> f64 {
    260.0
}

/// Persisted column widths for one files window.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilesColumnWidths {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<f64>,
}

impl FilesColumnWidths {
    pub fn from_widths(widths: ColumnWidths) -> Self {
        Self {
            size: clean_width(widths.size),
            modified: clean_width(widths.modified),
        }
    }

    pub fn to_widths(self) -> ColumnWidths {
        ColumnWidths {
            size: clean_width(self.size),
            modified: clean_width(self.modified),
        }
    }

    fn is_valid(&self) -> bool {
        self.size
            .is_none_or(|width| width.is_finite() && width > 0.0)
            && self
                .modified
                .is_none_or(|width| width.is_finite() && width > 0.0)
    }
}

fn clean_width(width: Option<f64>) -> Option<f64> {
    width.filter(|width| width.is_finite() && *width > 0.0)
}

/// Persisted preview pane state for one files window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilesPreviewWindowState {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_preview_mode")]
    pub mode: String,
    #[serde(default = "default_preview_width")]
    pub width: f64,
    #[serde(default)]
    pub full: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
}

impl Default for FilesPreviewWindowState {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: default_preview_mode(),
            width: default_preview_width(),
            full: false,
            item: None,
        }
    }
}

impl FilesPreviewWindowState {
    fn is_valid(&self) -> bool {
        matches!(self.mode.as_str(), "pane" | "full")
            && self.width.is_finite()
            && self.width > 0.0
            && self.item.as_deref().is_none_or(|item| item.len() <= 4096)
    }

    pub fn mode(&self) -> PreviewMode {
        if self.full {
            PreviewMode::Full
        } else {
            PreviewMode::parse(&self.mode).unwrap_or(PreviewMode::Pane)
        }
    }

    pub fn session(&self) -> PreviewSession {
        PreviewSession {
            enabled: self.enabled,
        }
    }

    pub fn settings(&self, fallback: PreviewSettings) -> PreviewSettings {
        let width = if self.width.is_finite() && self.width > 0.0 {
            self.width.round().max(crate::preview::PREVIEW_MIN_WIDTH) as i64
        } else {
            fallback.width
        };
        PreviewSettings {
            enabled: self.enabled,
            mode: self.mode(),
            width,
        }
    }
}

/// App payload stored in one `WindowRecord::state` for a files window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilesWindowPayload {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub back_stack: Vec<String>,
    #[serde(default)]
    pub forward_stack: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_row: Option<usize>,
    #[serde(default)]
    pub scroll_offset: f64,
    #[serde(default = "default_sort_key")]
    pub sort_key: String,
    #[serde(default = "default_true")]
    pub sort_ascending: bool,
    #[serde(default)]
    pub column_widths: FilesColumnWidths,
    #[serde(default)]
    pub preview: FilesPreviewWindowState,
    #[serde(default)]
    pub width: f64,
    #[serde(default)]
    pub height: f64,
}

impl Default for FilesWindowPayload {
    fn default() -> Self {
        Self {
            path: String::new(),
            back_stack: Vec::new(),
            forward_stack: Vec::new(),
            selected_path: None,
            selected_row: None,
            scroll_offset: 0.0,
            sort_key: default_sort_key(),
            sort_ascending: true,
            column_widths: FilesColumnWidths::default(),
            preview: FilesPreviewWindowState::default(),
            width: 0.0,
            height: 0.0,
        }
    }
}

impl FilesWindowPayload {
    /// Parse and validate a persisted payload. Invalid payloads return none.
    pub fn parse(value: &Value) -> Option<Self> {
        let payload: Self = serde_json::from_value(value.clone()).ok()?;
        payload.is_valid().then_some(payload)
    }

    pub fn from_value(value: &Value) -> Option<Self> {
        Self::parse(value)
    }

    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    fn is_valid(&self) -> bool {
        if self.path.is_empty() || self.path.len() > 4096 || self.path.contains('\0') {
            return false;
        }
        if !self.scroll_offset.is_finite() || self.scroll_offset < 0.0 {
            return false;
        }
        if !matches!(self.sort_key.as_str(), "name" | "size" | "modified") {
            return false;
        }
        if !self.column_widths.is_valid() || !self.preview.is_valid() {
            return false;
        }
        if !self.width.is_finite() || self.width < 0.0 {
            return false;
        }
        if !self.height.is_finite() || self.height < 0.0 {
            return false;
        }
        self.back_stack.iter().all(|path| path.len() <= 4096)
            && self.forward_stack.iter().all(|path| path.len() <= 4096)
            && self
                .selected_path
                .as_deref()
                .is_none_or(|path| path.len() <= 4096)
    }

    /// Capture the per-window view state from a live browser window.
    pub fn capture(window: &BrowserWindow) -> Self {
        Self {
            path: window.path.clone(),
            back_stack: window.back_stack.clone(),
            forward_stack: window.forward_stack.clone(),
            selected_path: window.selected_path().map(str::to_string),
            selected_row: window.selection,
            scroll_offset: window.scroll.offset.max(0.0),
            sort_key: sort_key_name(window.order.key).to_string(),
            sort_ascending: window.order.ascending,
            column_widths: FilesColumnWidths::from_widths(window.column_widths),
            preview: FilesPreviewWindowState {
                enabled: window.preview_session.enabled,
                mode: window.preview.mode.as_str().to_string(),
                width: window.preview.width,
                full: window.preview.full,
                item: window
                    .preview
                    .current
                    .as_ref()
                    .map(|entry| entry.path.clone()),
            },
            width: window.width,
            height: window.height,
        }
    }

    pub fn sort_order(&self) -> SortOrder {
        SortOrder {
            key: parse_sort_key(&self.sort_key),
            ascending: self.sort_ascending,
        }
    }

    pub fn widths(&self) -> ColumnWidths {
        self.column_widths.to_widths()
    }
}

fn parse_sort_key(text: &str) -> SortKey {
    match text {
        "size" => SortKey::Size,
        "modified" => SortKey::Modified,
        _ => SortKey::Name,
    }
}

fn sort_key_name(key: SortKey) -> &'static str {
    match key {
        SortKey::Name => "name",
        SortKey::Size => "size",
        SortKey::Modified => "modified",
    }
}

/// Files window placement tracker and output context.
#[derive(Debug, Clone)]
pub struct FilesSession {
    placement: PlacementTracker,
    context: PlacementContext,
}

impl FilesSession {
    pub fn new(app_id: impl Into<String>) -> Self {
        Self {
            placement: PlacementTracker::new(PlacementConfig::new(
                app_id,
                FILES_RESTORE_RULE_PREFIX,
            )),
            context: PlacementContext::default(),
        }
    }

    pub fn set_app_id(&mut self, app_id: &str) {
        self.placement
            .set_config(PlacementConfig::new(app_id, FILES_RESTORE_RULE_PREFIX));
    }

    pub fn set_context(&mut self, context: PlacementContext) {
        self.context = context;
    }

    pub fn context(&self) -> PlacementContext {
        self.context.clone()
    }

    pub fn is_restored(&self) -> bool {
        self.placement.is_restored()
    }

    pub fn restore_begin(
        &mut self,
        saved: Vec<PlacementWindow>,
        hypr: &mut dyn HyprlandBridge,
    ) -> Vec<PlacementWindow> {
        self.placement
            .restore_begin(saved, true, hypr, &self.context)
    }

    pub fn restore_started(&mut self, now_ms: u64, poll_ms: u64) {
        self.placement.restore_started(now_ms, poll_ms);
    }

    pub fn track_window(
        &mut self,
        key: &str,
        title: String,
        saved: Option<WindowGeometry>,
        now_ms: u64,
    ) {
        self.placement.track_window(key, title, saved, now_ms);
    }

    pub fn untrack_window(
        &mut self,
        key: &str,
        hypr: &mut dyn HyprlandBridge,
    ) -> Option<WindowGeometry> {
        self.placement.untrack_window(key, hypr)
    }

    pub fn flush(&mut self, hypr: &mut dyn HyprlandBridge) {
        self.placement.flush(hypr);
    }

    pub fn reset(&mut self) {
        self.placement.reset();
    }

    pub fn tick(
        &mut self,
        now_ms: u64,
        hypr: &mut dyn HyprlandBridge,
        poll_ms: u64,
    ) -> PlacementTick {
        self.placement.tick(now_ms, hypr, poll_ms, &self.context)
    }

    pub fn geometry(&self, key: &str) -> Option<&WindowGeometry> {
        self.placement.geometry(key)
    }

    pub fn set_geometry(&mut self, key: impl Into<String>, geometry: WindowGeometry) {
        self.placement.set_geometry(key, geometry);
    }

    pub fn resolved_geometry(&self, geometry: &WindowGeometry) -> WindowGeometry {
        resolve_placement(geometry, &self.context).geometry
    }

    pub fn poll_deadline(&self) -> Option<u64> {
        self.placement.poll_deadline()
    }

    pub fn write_deadline(&self) -> Option<u64> {
        self.placement.write_deadline()
    }

    pub fn failsafe_deadline(&self) -> Option<u64> {
        self.placement.failsafe_deadline()
    }

    /// True when the tracked window `key` is the sole tiled window in its
    /// workspace and paints square card corners.
    pub fn is_sole_tiled(&self, key: &str) -> bool {
        self.placement.is_sole_tiled(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn payload_round_trips_and_rejects_invalid_values() {
        let payload = FilesWindowPayload {
            path: "/tmp/demo".into(),
            back_stack: vec!["/tmp".into()],
            forward_stack: vec!["/tmp/next".into()],
            selected_path: Some("/tmp/demo/b.txt".into()),
            selected_row: Some(1),
            scroll_offset: 46.0,
            sort_key: "size".into(),
            sort_ascending: false,
            column_widths: FilesColumnWidths {
                size: Some(120.0),
                modified: Some(140.0),
            },
            preview: FilesPreviewWindowState {
                enabled: true,
                mode: "full".into(),
                width: 320.0,
                full: true,
                item: Some("/tmp/demo/b.txt".into()),
            },
            width: 760.0,
            height: 430.0,
        };
        assert_eq!(
            FilesWindowPayload::parse(&payload.to_value()),
            Some(payload)
        );
        assert!(FilesWindowPayload::parse(&json!({"path": ""})).is_none());
        assert!(
            FilesWindowPayload::parse(&json!({"path": "/tmp/demo", "sortKey": "bad"})).is_none()
        );
        assert!(
            FilesWindowPayload::parse(&json!({"path": "/tmp/demo", "scrollOffset": -1.0}))
                .is_none()
        );
        assert!(
            FilesWindowPayload::parse(
                &json!({"path": "/tmp/demo", "preview": {"mode": "side", "width": 260.0}})
            )
            .is_none()
        );
    }

    #[test]
    fn session_tracker_delegates_restore_and_dispatches() {
        struct FakeHypr {
            eval: Vec<String>,
            clients: Result<Vec<tinshell_app::HyprClient>, String>,
            dispatches: Vec<String>,
        }
        impl HyprlandBridge for FakeHypr {
            fn eval(&mut self, code: &str) -> Result<(), String> {
                self.eval.push(code.to_string());
                Ok(())
            }
            fn clients(&mut self) -> Result<Vec<tinshell_app::HyprClient>, String> {
                self.clients.clone()
            }
            fn dispatch(&mut self, lua: &str) -> Result<(), String> {
                self.dispatches.push(lua.to_string());
                Ok(())
            }
        }
        let mut session = FilesSession::new("io.Astal.files");
        let mut saved = WindowGeometry::new(10.0, 20.0, 400.0, 300.0);
        saved.workspace_id = Some(2.0);
        let mut hypr = FakeHypr {
            eval: Vec::new(),
            clients: Err("none".into()),
            dispatches: Vec::new(),
        };
        session.restore_begin(
            vec![PlacementWindow::new("files-1", "files-1", saved.clone())],
            &mut hypr,
        );
        assert!(session.is_restored());
        assert_eq!(hypr.eval.len(), 1);
        assert!(hypr.eval[0].contains("files-restore-0"));
        assert!(hypr.eval[0].contains("title = \"^files-1$\""));
        assert_eq!(session.geometry("files-1"), Some(&saved));
    }
}
