//! Shared window session records, close semantics and compositor placement.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tinshell_state::StateKey;

use crate::event::OutputInfo;

/// Delay between the first placement poll after tracking a window.
pub const TRACK_POLL_MS: u64 = 250;
/// Minimum placement poll cadence.
pub const POLL_MIN_MS: u64 = 250;
/// Debounce before a polled geometry write reaches disk.
pub const STATE_WRITE_DEBOUNCE_MS: u64 = 200;
/// Failsafe reveal delay after restore opens windows.
pub const RESTORE_FAILSAFE_MS: u64 = 3000;
/// Bound for one Hyprland command execution.
pub const HYPR_COMMAND_TIMEOUT: Duration = Duration::from_secs(5);

/// Persisted logical placement of one card window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowGeometry {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_description: Option<String>,
}

impl WindowGeometry {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self {
            x,
            y,
            w,
            h,
            workspace_id: None,
            workspace_name: None,
            output_name: None,
            output_description: None,
        }
    }

    /// True when the rect is finite and positive and optional fields are usable.
    pub fn is_valid(&self) -> bool {
        self.validate().is_ok()
    }

    pub fn validate(&self) -> Result<(), String> {
        for (name, value) in [("x", self.x), ("y", self.y), ("w", self.w), ("h", self.h)] {
            if !value.is_finite() {
                return Err(format!("geometry {name} is not finite"));
            }
        }
        if self.w <= 0.0 || self.h <= 0.0 {
            return Err("geometry size must be positive".to_string());
        }
        if let Some(id) = self.workspace_id
            && !id.is_finite()
        {
            return Err("workspace id is not finite".to_string());
        }
        for (name, value) in [
            ("workspace name", &self.workspace_name),
            ("output name", &self.output_name),
            ("output description", &self.output_description),
        ] {
            if let Some(text) = value
                && (text.len() > 512 || text.chars().any(char::is_control))
            {
                return Err(format!("{name} is invalid"));
            }
        }
        Ok(())
    }
}

/// One window record in an app-owned session list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowRecord {
    pub key: String,
    pub title: String,
    pub geometry: WindowGeometry,
    #[serde(default)]
    pub state: Value,
}

impl WindowRecord {
    pub fn new(key: impl Into<String>, title: impl Into<String>, geometry: WindowGeometry) -> Self {
        Self {
            key: key.into(),
            title: title.into(),
            geometry,
            state: Value::Null,
        }
    }

    pub fn with_state(mut self, state: Value) -> Self {
        self.state = state;
        self
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.key.is_empty() || self.key.len() > 512 || self.key.chars().any(char::is_control) {
            return Err("window key is invalid".to_string());
        }
        if self.title.len() > 512 || self.title.chars().any(char::is_control) {
            return Err("window title is invalid".to_string());
        }
        self.geometry.validate()
    }
}

/// One app's restorable window list and active key.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowSession {
    #[serde(default)]
    pub windows: Vec<WindowRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<String>,
}

impl WindowSession {
    pub fn validate(&self) -> Result<(), String> {
        let mut seen = BTreeSet::new();
        for window in &self.windows {
            window.validate()?;
            if !seen.insert(window.key.as_str()) {
                return Err(format!("duplicate window key '{}'", window.key));
            }
        }
        if let Some(active) = &self.active
            && (!seen.contains(active.as_str())
                || active.len() > 512
                || active.chars().any(char::is_control))
        {
            return Err("active window key does not reference a record".to_string());
        }
        Ok(())
    }

    pub fn is_valid(&self) -> bool {
        self.validate().is_ok()
    }

    pub fn record(&self, key: &str) -> Option<&WindowRecord> {
        self.windows.iter().find(|window| window.key == key)
    }

    /// Insert or replace one record while keeping existing order.
    pub fn upsert(&mut self, record: WindowRecord) {
        if let Some(existing) = self
            .windows
            .iter_mut()
            .find(|window| window.key == record.key)
        {
            *existing = record;
        } else {
            self.windows.push(record);
        }
    }

    /// Remove one record. Returns the removed record.
    pub fn remove(&mut self, key: &str) -> Option<WindowRecord> {
        let index = self.windows.iter().position(|window| window.key == key)?;
        let removed = self.windows.remove(index);
        if self.active.as_deref() == Some(key) {
            self.active = None;
        }
        Some(removed)
    }

    /// Apply one close to the session records.
    pub fn close_window(&mut self, key: &str, mode: CloseMode) -> Option<WindowRecord> {
        apply_close(self, key, mode)
    }

    /// Parse a StateStore value that is either a session object or a record array.
    pub fn from_value(value: &Value) -> Option<Self> {
        let session = if value.is_array() {
            WindowSession {
                windows: serde_json::from_value::<Vec<WindowRecord>>(value.clone()).ok()?,
                active: None,
            }
        } else {
            let object = value.as_object()?;
            if !object.get("windows").is_some_and(Value::is_array) {
                return None;
            }
            serde_json::from_value::<WindowSession>(value.clone()).ok()?
        };
        session.is_valid().then_some(session)
    }

    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

/// StateStore key helper for an app-owned `windows` session record.
pub fn window_session_state_key() -> StateKey {
    StateKey::new("windows", |value| {
        WindowSession::from_value(value).is_some()
    })
}

/// Validate a raw JSON value as a window session.
pub fn valid_window_session_value(value: &Value) -> bool {
    WindowSession::from_value(value).is_some()
}

/// How a window is being closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseMode {
    /// Explicit user close: removes the record.
    User,
    /// Lazy unmount or teardown: preserves the record.
    Unmount,
    /// Host or app restart teardown: preserves the record.
    Restart,
}

impl CloseMode {
    /// True when this close removes the persisted window record.
    pub fn removes_record(self) -> bool {
        matches!(self, CloseMode::User)
    }

    /// True when this close preserves the persisted window record.
    pub fn preserves_record(self) -> bool {
        !self.removes_record()
    }
}

/// Remove a window record on user close and leave it in place on unmount/restart.
pub fn apply_close(
    session: &mut WindowSession,
    key: &str,
    mode: CloseMode,
) -> Option<WindowRecord> {
    if mode.removes_record() {
        session.remove(key)
    } else {
        None
    }
}

/// Workspace reference inside a compositor client sample.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct HyprWorkspace {
    #[serde(default)]
    pub id: Option<f64>,
    #[serde(default)]
    pub name: Option<String>,
}

/// One geometry sample from the compositor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HyprClient {
    #[serde(default)]
    pub address: String,
    #[serde(default)]
    pub class: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub at: Vec<f64>,
    #[serde(default)]
    pub size: Vec<f64>,
    #[serde(default)]
    pub workspace: Option<HyprWorkspace>,
    #[serde(default)]
    pub floating: bool,
}

/// Parse `hyprctl -j clients` output. Malformed input returns `None`.
pub fn parse_clients_json(raw: &str) -> Option<Vec<HyprClient>> {
    serde_json::from_str::<Vec<HyprClient>>(raw).ok()
}

fn same_workspace(a: &HyprClient, b: &HyprClient) -> bool {
    let (Some(wa), Some(wb)) = (a.workspace.as_ref(), b.workspace.as_ref()) else {
        return false;
    };
    match (wa.id, wb.id) {
        (Some(x), Some(y)) => (x - y).abs() < f64::EPSILON,
        _ => wa.name.is_some() && wa.name == wb.name,
    }
}

/// True when `client` is tiled and no other tiled client shares its workspace.
/// Floating windows never square their corners; a missing workspace keeps the
/// rounded default.
pub fn client_is_sole_tiled(client: &HyprClient, clients: &[HyprClient]) -> bool {
    if client.floating || client.workspace.is_none() {
        return false;
    }
    let mut tiled = 0usize;
    for other in clients {
        if other.floating || !same_workspace(client, other) {
            continue;
        }
        tiled += 1;
        if tiled > 1 {
            return false;
        }
    }
    tiled == 1
}

/// Compositor operations the placement tracker needs.
pub trait HyprlandBridge {
    /// Run one `hyprctl eval` window rule statement.
    fn eval(&mut self, code: &str) -> Result<(), String>;
    /// Read current clients.
    fn clients(&mut self) -> Result<Vec<HyprClient>, String>;
    /// Fire one geometry dispatch statement.
    fn dispatch(&mut self, lua: &str) -> Result<(), String>;
    /// Available workspaces for placement clamping. Default empty for non-Hyprland bridges.
    fn workspaces(&mut self) -> Result<Vec<PlacementWorkspace>, String> {
        Ok(Vec::new())
    }
    /// Current active workspace id, when known.
    fn active_workspace(&mut self) -> Result<Option<f64>, String> {
        Ok(None)
    }
    /// Monitor outputs for placement names, bounds and primary selection.
    fn monitors(&mut self) -> Result<Vec<PlacementOutput>, String> {
        Ok(Vec::new())
    }
}

/// Output of a bounded subprocess run.
pub struct CommandOutput {
    pub status: Option<i32>,
    pub stdout: Vec<u8>,
    #[allow(dead_code)]
    pub stderr: Vec<u8>,
}

/// Run a subprocess with a hard timeout and drained pipes.
pub fn run_bounded(
    program: impl AsRef<std::ffi::OsStr>,
    args: &[&str],
    timeout: Duration,
) -> Result<CommandOutput, String> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| error.to_string())?;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_thread = stdout_pipe.map(|mut pipe| {
        thread::spawn(move || {
            let mut buffer = Vec::new();
            let _ = pipe.read_to_end(&mut buffer);
            buffer
        })
    });
    let stderr_thread = stderr_pipe.map(|mut pipe| {
        thread::spawn(move || {
            let mut buffer = Vec::new();
            let _ = pipe.read_to_end(&mut buffer);
            buffer
        })
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status.code()),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err("command timed out".to_string());
                }
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(error.to_string());
            }
        }
    };
    let stdout = stdout_thread
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    let stderr = stderr_thread
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    let status = status?;
    Ok(CommandOutput {
        status,
        stdout,
        stderr,
    })
}

/// Hyprland bridge that runs bounded `hyprctl` subprocesses.
#[derive(Debug, Clone)]
pub struct SystemHyprland {
    timeout: Duration,
}

impl Default for SystemHyprland {
    fn default() -> Self {
        Self::new(HYPR_COMMAND_TIMEOUT)
    }
}

impl SystemHyprland {
    pub fn new(timeout: Duration) -> Self {
        Self { timeout }
    }
}

impl HyprlandBridge for SystemHyprland {
    fn eval(&mut self, code: &str) -> Result<(), String> {
        let output = run_bounded("hyprctl", &["eval", code], self.timeout)?;
        if output.status == Some(0) {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
        }
    }

    fn clients(&mut self) -> Result<Vec<HyprClient>, String> {
        let output = run_bounded("hyprctl", &["-j", "clients"], self.timeout)?;
        if output.status != Some(0) {
            return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
        }
        parse_clients_json(&String::from_utf8_lossy(&output.stdout))
            .ok_or_else(|| "hyprctl clients JSON did not parse".to_string())
    }

    fn dispatch(&mut self, lua: &str) -> Result<(), String> {
        let output = run_bounded("hyprctl", &["dispatch", lua], self.timeout)?;
        if output.status == Some(0) {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
        }
    }

    fn workspaces(&mut self) -> Result<Vec<PlacementWorkspace>, String> {
        let raw = self.json(["-j", "workspaces"])?;
        Ok(parse_placement_workspaces_json(&raw))
    }

    fn active_workspace(&mut self) -> Result<Option<f64>, String> {
        let raw = self.json(["-j", "activeworkspace"])?;
        Ok(parse_active_workspace_json(&raw))
    }

    fn monitors(&mut self) -> Result<Vec<PlacementOutput>, String> {
        let raw = self.json(["-j", "monitors"])?;
        Ok(parse_placement_monitors_json(&raw))
    }
}

impl SystemHyprland {
    fn json<const N: usize>(&mut self, args: [&str; N]) -> Result<String, String> {
        let output = run_bounded("hyprctl", &args, self.timeout)?;
        if output.status == Some(0) {
            Ok(String::from_utf8_lossy(&output.stdout).into_owned())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
        }
    }
}

/// Parse `hyprctl -j workspaces` output into placement workspaces.
pub fn parse_placement_workspaces_json(raw: &str) -> Vec<PlacementWorkspace> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let id = item.get("id").and_then(Value::as_f64)?;
            if !id.is_finite() {
                return None;
            }
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty())
                .map(str::to_string);
            Some(PlacementWorkspace { id, name })
        })
        .collect()
}

/// Parse `hyprctl -j activeworkspace` output into a workspace id.
pub fn parse_active_workspace_json(raw: &str) -> Option<f64> {
    serde_json::from_str::<Value>(raw)
        .ok()?
        .get("id")?
        .as_f64()
        .filter(|id| id.is_finite())
}

/// Parse `hyprctl -j monitors` output into placement outputs.
pub fn parse_placement_monitors_json(raw: &str) -> Vec<PlacementOutput> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let mut outputs: Vec<PlacementOutput> = items
        .iter()
        .filter_map(|monitor| {
            let width = monitor.get("width").and_then(Value::as_f64)?;
            let height = monitor.get("height").and_then(Value::as_f64)?;
            let scale = monitor
                .get("scale")
                .and_then(Value::as_f64)
                .filter(|value| value.is_finite() && *value > 0.0)
                .unwrap_or(1.0);
            let transform = monitor
                .get("transform")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let quarter_turn = transform.rem_euclid(2) == 1;
            let w = (if quarter_turn { height } else { width }) / scale;
            let h = (if quarter_turn { width } else { height }) / scale;
            if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
                return None;
            }
            let name = monitor
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty())
                .map(str::to_string);
            let description = monitor
                .get("description")
                .and_then(Value::as_str)
                .filter(|description| !description.is_empty())
                .map(str::to_string);
            Some(PlacementOutput {
                name,
                description,
                x: monitor.get("x").and_then(Value::as_f64).unwrap_or(0.0),
                y: monitor.get("y").and_then(Value::as_f64).unwrap_or(0.0),
                w,
                h,
                primary: monitor.get("focused").and_then(Value::as_bool) == Some(true),
            })
        })
        .collect();
    if !outputs.is_empty() && !outputs.iter().any(|output| output.primary) {
        outputs[0].primary = true;
    }
    outputs
}

fn regex_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(
            ch,
            '.' | '*' | '+' | '?' | '^' | '$' | '{' | '}' | '(' | ')' | '|' | '[' | ']' | '\\'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Escape a title for a Lua window-rule string.
pub fn lua_escape(text: &str) -> String {
    regex_escape(text)
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
}

fn js_number(value: f64) -> String {
    if value == 0.0 {
        return "0".to_string();
    }
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 1e15 {
        return format!("{}", value as i64);
    }
    format!("{value}")
}

/// App identity and rule name prefix for one placement tracker.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PlacementConfig {
    pub app_id: String,
    pub rule_prefix: String,
}

impl PlacementConfig {
    pub fn new(app_id: impl Into<String>, rule_prefix: impl Into<String>) -> Self {
        Self {
            app_id: app_id.into(),
            rule_prefix: rule_prefix.into(),
        }
    }
}

/// One window to track or place.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacementWindow {
    pub key: String,
    pub title: String,
    pub geometry: WindowGeometry,
}

impl PlacementWindow {
    pub fn new(key: impl Into<String>, title: impl Into<String>, geometry: WindowGeometry) -> Self {
        Self {
            key: key.into(),
            title: title.into(),
            geometry,
        }
    }
}

fn unique_rule_token() -> String {
    static BASE: OnceLock<u128> = OnceLock::new();
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let base = *BASE.get_or_init(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_micros())
            .unwrap_or(0)
    });
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("{:x}-{:x}-{}", base, next, std::process::id())
}

/// A unique restore rule name for a registration stamp and sequence.
pub fn unique_restore_rule_name(prefix: &str, seq: u64) -> String {
    format!("{prefix}-{seq}-{}", unique_rule_token())
}

/// Build one map-time window rule matching app id and title with an explicit name.
/// Hyprland keeps named rules for the compositor session and updates an existing
/// rule in place when the same name is reused, so each restore registration uses
/// a unique name.
pub fn map_rule_code_named(
    name: &str,
    window: &PlacementWindow,
    config: &PlacementConfig,
) -> String {
    let title = lua_escape(&window.title);
    let class = lua_escape(&config.app_id);
    let workspace = window
        .geometry
        .workspace_id
        .map(|ws| format!("workspace = \"{} silent\", ", js_number(ws)))
        .unwrap_or_default();
    format!(
        "hl.window_rule({{ name = \"{name}\", match = {{ class = \"^{class}$\", title = \"^{title}$\" }}, float = true, {workspace}move = {{ {}, {} }}, size = {{ {}, {} }} }})",
        js_number(window.geometry.x),
        js_number(window.geometry.y),
        js_number(window.geometry.w),
        js_number(window.geometry.h)
    )
}

/// Build one map-time window rule matching app id and title.
pub fn map_rule_code(seq: u64, window: &PlacementWindow, config: &PlacementConfig) -> String {
    map_rule_code_named(&format!("{}-{seq}", config.rule_prefix), window, config)
}

/// Build the three geometry dispatch statements for one window address.
pub fn geometry_dispatches(geometry: &WindowGeometry, address: &str) -> [String; 3] {
    let workspace = geometry.workspace_id.unwrap_or(1.0);
    [
        format!(
            "hl.dsp.window.move({{ workspace = {}, follow = false, window = 'address:{address}' }})",
            js_number(workspace)
        ),
        format!(
            "hl.dsp.window.resize({{ x = {}, y = {}, window = 'address:{address}' }})",
            js_number(geometry.w),
            js_number(geometry.h)
        ),
        format!(
            "hl.dsp.window.move({{ x = {}, y = {}, window = 'address:{address}' }})",
            js_number(geometry.x),
            js_number(geometry.y)
        ),
    ]
}

/// One compositor output usable for placement clamping.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacementOutput {
    pub name: Option<String>,
    pub description: Option<String>,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub primary: bool,
}

impl PlacementOutput {
    pub fn contains(&self, geometry: &WindowGeometry) -> bool {
        geometry.x >= self.x
            && geometry.y >= self.y
            && geometry.x + geometry.w <= self.x + self.w
            && geometry.y + geometry.h <= self.y + self.h
    }

    pub fn center_inside(&self, geometry: &WindowGeometry) -> bool {
        let cx = geometry.x + geometry.w / 2.0;
        let cy = geometry.y + geometry.h / 2.0;
        cx >= self.x && cx <= self.x + self.w && cy >= self.y && cy <= self.y + self.h
    }
}

/// One available workspace.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacementWorkspace {
    pub id: f64,
    pub name: Option<String>,
}

/// Output and workspace state used to validate a restored rectangle.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlacementContext {
    pub outputs: Vec<PlacementOutput>,
    pub workspaces: Vec<PlacementWorkspace>,
    pub current_workspace: Option<f64>,
}

impl PlacementContext {
    /// Build a context from runtime outputs. Runtime outputs carry no wl_output
    /// name, so make and model identify the output.
    pub fn from_outputs(outputs: &[OutputInfo]) -> Self {
        let list: Vec<PlacementOutput> = outputs
            .iter()
            .map(|output| {
                let scale = if output.scale > 0 {
                    f64::from(output.scale)
                } else {
                    1.0
                };
                let mode_w = if output.mode_width == 0 {
                    f64::from(output.physical_width)
                } else {
                    f64::from(output.mode_width) / scale
                };
                let mode_h = if output.mode_height == 0 {
                    f64::from(output.physical_height)
                } else {
                    f64::from(output.mode_height) / scale
                };
                let (w, h) = match output.transform {
                    crate::OutputTransform::Rotate90
                    | crate::OutputTransform::Rotate270
                    | crate::OutputTransform::Flipped90
                    | crate::OutputTransform::Flipped270 => (mode_h, mode_w),
                    _ => (mode_w, mode_h),
                };
                PlacementOutput {
                    name: output.name.clone(),
                    description: match (&output.make, &output.model) {
                        (Some(make), Some(model)) if !make.is_empty() || !model.is_empty() => {
                            Some(format!("{make} {model}").trim().to_string())
                        }
                        (None, Some(model)) if !model.is_empty() => Some(model.clone()),
                        (Some(make), None) if !make.is_empty() => Some(make.clone()),
                        _ => None,
                    },
                    x: f64::from(output.x),
                    y: f64::from(output.y),
                    w,
                    h,
                    primary: outputs[0].id == output.id,
                }
            })
            .collect();
        Self {
            outputs: list,
            workspaces: Vec::new(),
            current_workspace: None,
        }
    }

    /// Build a context from runtime outputs plus Hyprland workspace and monitor data.
    pub fn from_outputs_and_hypr(outputs: &[OutputInfo], hypr: &mut dyn HyprlandBridge) -> Self {
        let mut context = Self::from_outputs(outputs);
        context.populate_from_hypr(hypr);
        context
    }

    /// Fill missing workspace, current-workspace and monitor identity data from
    /// Hyprland. Non-Hyprland bridges return empty answers and leave the context
    /// unchanged.
    pub fn populate_from_hypr(&mut self, hypr: &mut dyn HyprlandBridge) {
        if self.workspaces.is_empty()
            && let Ok(workspaces) = hypr.workspaces()
        {
            self.workspaces = workspaces;
        }
        if self.current_workspace.is_none()
            && let Ok(current) = hypr.active_workspace()
        {
            self.current_workspace = current;
        }
        let monitors = hypr.monitors().unwrap_or_default();
        merge_hypr_outputs(&mut self.outputs, monitors);
    }
}

fn merge_hypr_outputs(outputs: &mut Vec<PlacementOutput>, monitors: Vec<PlacementOutput>) {
    if monitors.is_empty() {
        return;
    }
    if outputs.is_empty() {
        *outputs = monitors;
        return;
    }
    for output in outputs.iter_mut() {
        let matched = monitors
            .iter()
            .find(|monitor| {
                (monitor.x - output.x).abs() < 1.0
                    && (monitor.y - output.y).abs() < 1.0
                    && (monitor.w - output.w).abs() <= 1.0
                    && (monitor.h - output.h).abs() <= 1.0
            })
            .or_else(|| {
                output.description.as_ref().and_then(|description| {
                    monitors.iter().find(|monitor| {
                        monitor.description.as_deref() == Some(description.as_str())
                    })
                })
            });
        if let Some(monitor) = matched {
            if output.name.is_none() {
                output.name = monitor.name.clone();
            }
            if output.description.is_none() {
                output.description = monitor.description.clone();
            }
            if monitor.primary {
                output.primary = true;
            }
        }
    }
}

fn effective_context(
    context: &PlacementContext,
    hypr_context: &PlacementContext,
) -> PlacementContext {
    let mut effective = context.clone();
    if effective.workspaces.is_empty() {
        effective.workspaces = hypr_context.workspaces.clone();
    }
    if effective.current_workspace.is_none() {
        effective.current_workspace = hypr_context.current_workspace;
    }
    let mut outputs = std::mem::take(&mut effective.outputs);
    merge_hypr_outputs(&mut outputs, hypr_context.outputs.clone());
    effective.outputs = outputs;
    effective
}

/// Result of validating geometry against a placement context.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedPlacement {
    pub geometry: WindowGeometry,
    pub clamped_output: bool,
    pub clamped_workspace: bool,
}

fn containing_output<'a>(
    geometry: &WindowGeometry,
    context: &'a PlacementContext,
) -> Option<&'a PlacementOutput> {
    context
        .outputs
        .iter()
        .find(|output| output.center_inside(geometry))
        .or_else(|| {
            context
                .outputs
                .iter()
                .find(|output| output.contains(geometry))
        })
}

fn resolve_output<'a>(
    geometry: &WindowGeometry,
    context: &'a PlacementContext,
) -> Option<(&'a PlacementOutput, bool)> {
    if context.outputs.is_empty() {
        return None;
    }
    if geometry.output_name.is_some() || geometry.output_description.is_some() {
        if let Some(name) = &geometry.output_name
            && let Some(found) = context
                .outputs
                .iter()
                .find(|output| output.name.as_deref() == Some(name.as_str()))
        {
            return Some((found, false));
        }
        if let Some(desc) = &geometry.output_description
            && let Some(found) = context
                .outputs
                .iter()
                .find(|output| output.description.as_deref() == Some(desc.as_str()))
        {
            return Some((found, false));
        }
        // App-side contexts may carry runtime outputs without monitor names.
        // If no output name is available, keep the saved rectangle when it
        // still fits an output instead of clamping to primary on identity gap.
        if context.outputs.iter().all(|output| output.name.is_none())
            && let Some(found) = containing_output(geometry, context)
        {
            return Some((found, false));
        }
        let primary = context
            .outputs
            .iter()
            .find(|output| output.primary)
            .unwrap_or(&context.outputs[0]);
        return Some((primary, true));
    }
    if let Some(found) = containing_output(geometry, context) {
        return Some((found, false));
    }
    let primary = context
        .outputs
        .iter()
        .find(|output| output.primary)
        .unwrap_or(&context.outputs[0]);
    Some((primary, true))
}

/// Resolve saved geometry against available outputs and workspaces.
///
/// A missing output clamps to the primary output and a missing workspace clamps
/// to the current workspace. With neither output nor workspace information the
/// geometry passes through unchanged.
pub fn resolve_placement(
    geometry: &WindowGeometry,
    context: &PlacementContext,
) -> ResolvedPlacement {
    let mut resolved = geometry.clone();
    let mut clamped_output = false;
    let mut clamped_workspace = false;

    if let Some((output, clamped)) = resolve_output(geometry, context) {
        let saved_output_name = geometry.output_name.clone();
        let saved_output_description = geometry.output_description.clone();
        let identity_known = output.name.is_some() || output.description.is_some();
        resolved.output_name = output.name.clone().or(saved_output_name.clone());
        resolved.output_description = output.description.clone().or(saved_output_description);
        clamped_output = clamped
            || (identity_known
                && output.name.is_some()
                && saved_output_name.is_some()
                && resolved.output_name != saved_output_name);
        if output.w > 0.0 && output.h > 0.0 {
            resolved.w = resolved.w.min(output.w);
            resolved.h = resolved.h.min(output.h);
            if resolved.x < output.x || resolved.x + resolved.w > output.x + output.w {
                resolved.x = resolved.x.clamp(output.x, output.x + output.w - resolved.w);
                clamped_output = true;
            }
            if resolved.y < output.y || resolved.y + resolved.h > output.y + output.h {
                resolved.y = resolved.y.clamp(output.y, output.y + output.h - resolved.h);
                clamped_output = true;
            }
        }
    }

    if !context.workspaces.is_empty() || context.current_workspace.is_some() {
        let saved_id = geometry.workspace_id;
        let saved_name = geometry.workspace_name.as_deref();
        let matched = saved_id.and_then(|id| {
            context
                .workspaces
                .iter()
                .find(|workspace| (workspace.id - id).abs() < f64::EPSILON)
        });
        let matched = matched.or_else(|| {
            saved_name.and_then(|name| {
                context
                    .workspaces
                    .iter()
                    .find(|workspace| workspace.name.as_deref() == Some(name))
            })
        });
        if let Some(workspace) = matched {
            resolved.workspace_id = Some(workspace.id);
            resolved.workspace_name = workspace.name.clone();
        } else {
            // Regular numeric workspaces are dynamic: an empty workspace
            // disappears from hyprctl until a window reopens there. Preserve a
            // saved numeric workspace name/id so restart restores that
            // workspace; missing custom named workspaces clamp to current.
            let numeric_name = saved_name.filter(|name| !name.is_empty()).and_then(|name| {
                name.parse::<f64>()
                    .ok()
                    .filter(|id| id.is_finite())
                    .map(|id| (name.to_string(), id))
            });
            if let Some((name, id)) = numeric_name {
                resolved.workspace_id = Some(id);
                resolved.workspace_name = Some(name);
            } else {
                let fallback = context.current_workspace.or_else(|| {
                    context
                        .workspaces
                        .iter()
                        .find(|workspace| workspace.id > 0.0)
                        .map(|workspace| workspace.id)
                });
                if let Some(current) = fallback {
                    let changed =
                        resolved.workspace_id != Some(current) || resolved.workspace_name.is_some();
                    resolved.workspace_id = Some(current);
                    resolved.workspace_name = context
                        .workspaces
                        .iter()
                        .find(|workspace| (workspace.id - current).abs() < f64::EPSILON)
                        .and_then(|workspace| workspace.name.clone());
                    clamped_workspace = changed || clamped_workspace;
                }
            }
        }
    }

    ResolvedPlacement {
        geometry: resolved,
        clamped_output,
        clamped_workspace,
    }
}

fn saved_geometry_is_placement(geometry: &WindowGeometry) -> bool {
    geometry.x != 0.0
        || geometry.y != 0.0
        || geometry.workspace_id.is_some()
        || geometry.output_name.is_some()
        || geometry.output_description.is_some()
}

#[derive(Debug, Clone)]
struct TrackedWindow {
    key: String,
    title: String,
}

/// Events produced by one placement tracker tick.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlacementTick {
    pub revealed: Vec<String>,
    pub dirty: bool,
}

/// Shared compositor placement and geometry sampling tracker.
#[derive(Debug, Clone, Default)]
pub struct PlacementTracker {
    config: PlacementConfig,
    tracked: Vec<TrackedWindow>,
    addr: BTreeMap<String, String>,
    applied: BTreeSet<String>,
    apply_tries: BTreeMap<String, u32>,
    entries: BTreeMap<String, WindowGeometry>,
    order: Vec<String>,
    poll_deadline: Option<u64>,
    poll_initial_ms: Option<u64>,
    write_deadline: Option<u64>,
    failsafe_deadline: Option<u64>,
    restored: bool,
    rule_seq: u64,
    poll_in_flight: bool,
    resolved: BTreeMap<String, ResolvedPlacement>,
    new_windows: BTreeSet<String>,
    sole_tiled: BTreeMap<String, bool>,
    hypr_context: PlacementContext,
    hypr_context_loaded: bool,
    rule_token: String,
}

impl PlacementTracker {
    pub fn new(config: PlacementConfig) -> Self {
        Self {
            config,
            ..Self::default()
        }
    }

    pub fn config(&self) -> &PlacementConfig {
        &self.config
    }

    pub fn set_config(&mut self, config: PlacementConfig) {
        self.config = config;
    }

    pub fn geometry(&self, key: &str) -> Option<&WindowGeometry> {
        self.entries.get(key)
    }

    /// Clamped placement resolved when the window was restored.
    pub fn resolved_placement(&self, key: &str) -> Option<&ResolvedPlacement> {
        self.resolved.get(key)
    }

    /// Clamped geometry resolved when the window was restored.
    pub fn resolved_geometry(&self, key: &str) -> Option<&WindowGeometry> {
        self.resolved.get(key).map(|resolved| &resolved.geometry)
    }

    fn effective_context(
        &mut self,
        context: &PlacementContext,
        hypr: &mut dyn HyprlandBridge,
    ) -> PlacementContext {
        if !self.hypr_context_loaded {
            let mut populated = PlacementContext::default();
            populated.populate_from_hypr(hypr);
            self.hypr_context = populated;
            self.hypr_context_loaded = true;
        }
        effective_context(context, &self.hypr_context)
    }

    /// Known entries in restore order.
    pub fn entries(&self) -> Vec<(String, WindowGeometry)> {
        self.order
            .iter()
            .filter_map(|key| {
                self.entries
                    .get(key)
                    .map(|geometry| (key.clone(), geometry.clone()))
            })
            .collect()
    }

    /// Record or replace one entry's geometry without side effects.
    pub fn set_geometry(&mut self, key: impl Into<String>, geometry: WindowGeometry) {
        let key = key.into();
        if !self.entries.contains_key(&key) {
            self.order.push(key.clone());
        }
        self.new_windows.remove(&key);
        self.entries.insert(key, geometry);
    }

    pub fn untrack_entry(&mut self, key: &str) -> Option<WindowGeometry> {
        self.order.retain(|candidate| candidate != key);
        self.resolved.remove(key);
        self.new_windows.remove(key);
        self.entries.remove(key)
    }

    pub fn is_tracked(&self, key: &str) -> bool {
        self.tracked.iter().any(|window| window.key == key)
    }

    pub fn tracked_keys(&self) -> Vec<String> {
        self.tracked
            .iter()
            .map(|window| window.key.clone())
            .collect()
    }

    pub fn address_for(&self, key: &str) -> Option<&str> {
        self.addr.get(key).map(String::as_str)
    }

    pub fn is_applied(&self, key: &str) -> bool {
        self.applied.contains(key)
    }

    /// True when the tracked window matched to `key` is tiled and is the only
    /// tiled window in its workspace, so its card corners square off.
    pub fn is_sole_tiled(&self, key: &str) -> bool {
        self.sole_tiled.get(key).copied().unwrap_or(false)
    }

    fn refresh_sole_tiled(&mut self, clients: &[HyprClient]) {
        self.sole_tiled.clear();
        for (key, address) in &self.addr {
            let sole = clients
                .iter()
                .find(|client| &client.address == address)
                .is_some_and(|client| client_is_sole_tiled(client, clients));
            self.sole_tiled.insert(key.clone(), sole);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.tracked.is_empty() && self.entries.is_empty()
    }

    pub fn poll_deadline(&self) -> Option<u64> {
        self.poll_deadline
    }

    pub fn write_deadline(&self) -> Option<u64> {
        self.write_deadline
    }

    pub fn failsafe_deadline(&self) -> Option<u64> {
        self.failsafe_deadline
    }

    pub fn is_restored(&self) -> bool {
        self.restored
    }

    pub fn rule_seq(&self) -> u64 {
        self.rule_seq
    }

    /// Consume the next rule sequence number for an ad-hoc rule.
    pub fn next_rule_seq(&mut self) -> u64 {
        let seq = self.rule_seq;
        self.rule_seq += 1;
        seq
    }

    /// Track one live window, adopting a saved geometry when present.
    pub fn track_window(
        &mut self,
        key: &str,
        title: String,
        saved: Option<WindowGeometry>,
        now_ms: u64,
    ) {
        if let Some(existing) = self.tracked.iter_mut().find(|window| window.key == key) {
            existing.title = title;
        } else {
            self.tracked.push(TrackedWindow {
                key: key.to_string(),
                title,
            });
        }
        if let Some(geometry) = saved
            && !self.entries.contains_key(key)
            && saved_geometry_is_placement(&geometry)
        {
            self.order.push(key.to_string());
            self.entries.insert(key.to_string(), geometry);
        }
        if self.entries.contains_key(key) {
            self.new_windows.remove(key);
        } else {
            self.new_windows.insert(key.to_string());
        }
        self.ensure_poll(Some(TRACK_POLL_MS), now_ms, 2000);
    }

    /// Update the tracked compositor title for one key.
    pub fn update_title(&mut self, key: &str, title: &str) {
        if let Some(existing) = self.tracked.iter_mut().find(|window| window.key == key) {
            existing.title = title.to_string();
        }
    }

    fn forget_key(&mut self, key: &str) {
        self.tracked.retain(|window| window.key != key);
        self.addr.remove(key);
        self.applied.remove(key);
        self.apply_tries.remove(key);
        self.order.retain(|candidate| candidate != key);
        self.entries.remove(key);
        self.resolved.remove(key);
        self.new_windows.remove(key);
        self.sole_tiled.remove(key);
        if self.tracked.is_empty() {
            self.stop_poll();
        }
    }

    /// Sample final geometry and drop one tracked key.
    pub fn untrack_window(
        &mut self,
        key: &str,
        hypr: &mut dyn HyprlandBridge,
    ) -> Option<WindowGeometry> {
        let sampled = if self.addr.contains_key(key) {
            self.sample_geometry_sync(hypr);
            self.entries.get(key).cloned()
        } else {
            self.entries.get(key).cloned()
        };
        self.forget_key(key);
        sampled
    }

    /// Drop one tracked key without asking the compositor for a geometry sample.
    pub fn untrack_window_without_sampling(&mut self, key: &str) -> Option<WindowGeometry> {
        let existing = self.entries.get(key).cloned();
        self.forget_key(key);
        existing
    }

    /// Stop polling, sample final geometry and clear the pending write deadline.
    pub fn flush(&mut self, hypr: &mut dyn HyprlandBridge) {
        self.stop_poll();
        self.write_deadline = None;
        self.sample_geometry_sync(hypr);
    }

    /// Clear all in-memory tracking state.
    pub fn reset(&mut self) {
        self.tracked.clear();
        self.addr.clear();
        self.applied.clear();
        self.apply_tries.clear();
        self.entries.clear();
        self.order.clear();
        self.resolved.clear();
        self.new_windows.clear();
        self.sole_tiled.clear();
        self.rule_token.clear();
        self.hypr_context = PlacementContext::default();
        self.hypr_context_loaded = false;
        self.poll_deadline = None;
        self.poll_initial_ms = None;
        self.write_deadline = None;
        self.failsafe_deadline = None;
        self.restored = false;
    }

    /// Register map-time rules for saved windows and return the clamped plan.
    pub fn restore_begin(
        &mut self,
        saved: Vec<PlacementWindow>,
        enabled: bool,
        hypr: &mut dyn HyprlandBridge,
        context: &PlacementContext,
    ) -> Vec<PlacementWindow> {
        if self.restored {
            return Vec::new();
        }
        self.restored = true;
        if !enabled {
            return Vec::new();
        }
        if saved.is_empty() {
            return Vec::new();
        }
        let effective = self.effective_context(context, hypr);
        if self.rule_token.is_empty() {
            self.rule_token = unique_rule_token();
        }
        let rule_token = self.rule_token.clone();
        let mut plan = Vec::new();
        for window in saved {
            let resolved = resolve_placement(&window.geometry, &effective);
            let placement = PlacementWindow {
                key: window.key.clone(),
                title: window.title.clone(),
                geometry: window.geometry.clone(),
            };
            if !self.entries.contains_key(&window.key) {
                self.order.push(window.key.clone());
            }
            self.new_windows.remove(&window.key);
            self.entries.insert(window.key.clone(), window.geometry);
            self.resolved.insert(window.key.clone(), resolved.clone());
            let seq = self.rule_seq;
            self.rule_seq += 1;
            let resolved_window = PlacementWindow {
                key: window.key,
                title: window.title,
                geometry: resolved.geometry,
            };
            let rule_name = format!("{}-{seq}-{}", self.config.rule_prefix, rule_token);
            let code = map_rule_code_named(&rule_name, &resolved_window, &self.config);
            let _ = hypr.eval(&code);
            plan.push(placement);
        }
        plan
    }

    /// Arm the post-restore poll cadence and failsafe reveal deadline.
    pub fn restore_started(&mut self, now_ms: u64, poll_ms: u64) {
        self.ensure_poll(Some(150), now_ms, poll_ms);
        self.failsafe_deadline = Some(now_ms.saturating_add(RESTORE_FAILSAFE_MS));
    }

    /// Drive due polls and the failsafe reveal. Returns revealed keys.
    pub fn tick(
        &mut self,
        now_ms: u64,
        hypr: &mut dyn HyprlandBridge,
        poll_ms: u64,
        context: &PlacementContext,
    ) -> PlacementTick {
        let mut out = PlacementTick::default();
        if self
            .write_deadline
            .is_some_and(|deadline| deadline <= now_ms)
        {
            self.write_deadline = None;
            out.dirty = true;
        }
        if self
            .failsafe_deadline
            .is_some_and(|deadline| deadline <= now_ms)
        {
            self.failsafe_deadline = None;
            for window in &self.tracked {
                if !self.applied.contains(&window.key) {
                    out.revealed.push(window.key.clone());
                }
            }
        }
        if self
            .poll_deadline
            .is_some_and(|deadline| deadline <= now_ms)
        {
            self.poll_deadline = None;
            if !self.tracked.is_empty() && !self.poll_in_flight {
                let pending = self.tracked.iter().any(|window| {
                    !self.applied.contains(&window.key)
                        && self.addr.contains_key(&window.key)
                        && self.entries.contains_key(&window.key)
                });
                self.poll_in_flight = true;
                let revealed = self.poll_once(hypr, now_ms, context);
                self.poll_in_flight = false;
                out.revealed.extend(revealed);
                let accel = self.poll_initial_ms.unwrap_or(150);
                let interval = if pending { accel } else { poll_ms };
                self.poll_deadline = Some(now_ms.saturating_add(interval.max(POLL_MIN_MS)));
            }
        }
        out
    }

    fn ensure_poll(&mut self, initial_ms: Option<u64>, now_ms: u64, poll_ms: u64) {
        if self.poll_deadline.is_some() {
            return;
        }
        self.poll_initial_ms = initial_ms;
        let interval = initial_ms.unwrap_or(poll_ms).max(POLL_MIN_MS);
        self.poll_deadline = Some(now_ms.saturating_add(interval));
    }

    fn stop_poll(&mut self) {
        self.poll_deadline = None;
        self.poll_initial_ms = None;
    }

    fn write_state_debounced(&mut self, now_ms: u64) {
        self.write_deadline = Some(now_ms.saturating_add(STATE_WRITE_DEBOUNCE_MS));
    }

    /// Sample current geometry for every assigned address synchronously.
    pub fn sample_geometry_sync(&mut self, hypr: &mut dyn HyprlandBridge) {
        let Ok(clients) = hypr.clients() else {
            return;
        };
        self.refresh_sole_tiled(&clients);
        for (key, address) in &self.addr {
            let Some(client) = clients.iter().find(|client| &client.address == address) else {
                continue;
            };
            if client.at.len() < 2 || client.size.len() < 2 {
                continue;
            }
            let Some(entry) = self.entries.get_mut(key) else {
                continue;
            };
            if let Some(workspace) = client.workspace.as_ref() {
                if let Some(id) = workspace.id {
                    entry.workspace_id = Some(id);
                }
                if let Some(name) = &workspace.name {
                    entry.workspace_name = Some(name.clone());
                }
            }
            entry.x = client.at[0];
            entry.y = client.at[1];
            entry.w = client.size[0];
            entry.h = client.size[1];
        }
    }

    /// Sample addresses and geometry, then apply saved placement once per window.
    pub fn poll_once(
        &mut self,
        hypr: &mut dyn HyprlandBridge,
        now_ms: u64,
        context: &PlacementContext,
    ) -> Vec<String> {
        let effective = self.effective_context(context, hypr);
        let Ok(clients) = hypr.clients() else {
            return Vec::new();
        };
        let mine: Vec<HyprClient> = clients
            .iter()
            .filter(|client| client.class == self.config.app_id)
            .cloned()
            .collect();
        let claimed: BTreeSet<String> = mine
            .iter()
            .filter(|client| self.addr.values().any(|address| address == &client.address))
            .map(|client| client.address.clone())
            .collect();

        let tracked_set: BTreeSet<String> = self
            .tracked
            .iter()
            .map(|window| window.key.clone())
            .collect();
        self.entries.retain(|key, _| tracked_set.contains(key));
        self.resolved
            .retain(|key, _| self.entries.contains_key(key));
        self.order.retain(|key| self.entries.contains_key(key));

        let mut free: Vec<HyprClient> = mine
            .iter()
            .filter(|client| !claimed.contains(&client.address) && !client.address.is_empty())
            .cloned()
            .collect();
        let unassigned: Vec<(String, String)> = self
            .tracked
            .iter()
            .filter(|window| !self.addr.contains_key(&window.key))
            .map(|window| (window.key.clone(), window.title.clone()))
            .collect();
        for (key, want) in unassigned {
            let hit_index = free
                .iter()
                .position(|client| client.title == want)
                .or_else(|| {
                    let want_units: Vec<u16> = want.encode_utf16().collect();
                    if want_units.len() < 8 {
                        return None;
                    }
                    let prefix_units = &want_units[..want_units.len().min(16)];
                    let prefix = String::from_utf16_lossy(prefix_units);
                    free.iter()
                        .position(|client| client.title.starts_with(&prefix))
                });
            if let Some(index) = hit_index {
                let hit = free.remove(index);
                self.addr.insert(key, hit.address);
            }
        }

        let live: BTreeSet<String> = mine.iter().map(|client| client.address.clone()).collect();
        self.addr.retain(|_, address| live.contains(address));
        self.refresh_sole_tiled(&clients);

        let mut dirty = false;
        let addresses: Vec<(String, String)> = self
            .tracked
            .iter()
            .filter_map(|window| {
                self.addr
                    .get(&window.key)
                    .map(|address| (window.key.clone(), address.clone()))
            })
            .collect();
        for (key, address) in &addresses {
            if !self.applied.contains(key) && self.entries.contains_key(key) {
                continue;
            }
            let Some(client) = mine.iter().find(|client| &client.address == address) else {
                continue;
            };
            if client.at.len() < 2 || client.size.len() < 2 {
                continue;
            }
            let ws_id = client.workspace.as_ref().and_then(|workspace| workspace.id);
            let ws_name = client
                .workspace
                .as_ref()
                .and_then(|workspace| workspace.name.clone());
            if !self.entries.contains_key(key) {
                self.order.push(key.clone());
                self.entries.insert(
                    key.clone(),
                    WindowGeometry {
                        x: client.at[0],
                        y: client.at[1],
                        w: client.size[0],
                        h: client.size[1],
                        workspace_id: Some(ws_id.unwrap_or(1.0)),
                        workspace_name: ws_name.clone(),
                        ..WindowGeometry::new(0.0, 0.0, 1.0, 1.0)
                    },
                );
            }
            if let Some(entry) = self.entries.get_mut(key) {
                if let Some(ws) = ws_id {
                    entry.workspace_id = Some(ws);
                }
                if ws_name.is_some() {
                    entry.workspace_name = ws_name;
                }
                entry.x = client.at[0];
                entry.y = client.at[1];
                entry.w = client.size[0];
                entry.h = client.size[1];
            }
            dirty = true;
        }
        if dirty {
            self.write_state_debounced(now_ms);
        }

        let mut revealed = Vec::new();
        let mut active_for_new: Option<Option<f64>> = None;
        for (key, address) in &addresses {
            if self.applied.contains(key) {
                continue;
            }
            let Some(mut entry) = self.entries.get(key).cloned() else {
                continue;
            };
            let client = mine.iter().find(|client| &client.address == address);
            let tries = self.apply_tries.get(key).copied().unwrap_or(0);
            if let Some(client) = client
                && !client.floating
                && tries < 10
            {
                self.apply_tries.insert(key.clone(), tries + 1);
                continue;
            }
            let is_new = self.new_windows.contains(key);
            let resolved = if is_new {
                let active =
                    *active_for_new.get_or_insert_with(|| hypr.active_workspace().ok().flatten());
                if let Some(active) = active {
                    let name = effective
                        .workspaces
                        .iter()
                        .find(|workspace| (workspace.id - active).abs() < f64::EPSILON)
                        .and_then(|workspace| workspace.name.clone())
                        .or_else(|| {
                            (entry.workspace_id == Some(active))
                                .then(|| entry.workspace_name.clone())
                                .flatten()
                        })
                        .or_else(|| {
                            (active.is_finite() && active.fract() == 0.0 && active >= 0.0)
                                .then(|| format!("{}", active as i64))
                        });
                    entry.workspace_id = Some(active);
                    entry.workspace_name = name.clone();
                    if let Some(stored) = self.entries.get_mut(key) {
                        stored.workspace_id = Some(active);
                        if name.is_some() {
                            stored.workspace_name = name.clone();
                        }
                    }
                    let mut resolved = resolve_placement(&entry, &effective);
                    resolved.geometry.workspace_id = Some(active);
                    resolved.geometry.workspace_name = name;
                    resolved.clamped_workspace = false;
                    resolved
                } else {
                    resolve_placement(&entry, &effective)
                }
            } else {
                resolve_placement(&entry, &effective)
            };
            self.new_windows.remove(key);
            for statement in geometry_dispatches(&resolved.geometry, address) {
                let _ = hypr.dispatch(&statement);
            }
            self.resolved.insert(key.clone(), resolved);
            self.applied.insert(key.clone());
            self.apply_tries.remove(key);
            revealed.push(key.clone());
        }
        revealed
    }
}

/// Debug snapshot of tracker state as JSON.
pub fn placement_debug_json(tracker: &PlacementTracker) -> String {
    #[derive(Serialize)]
    struct DebugEntry<'a> {
        key: &'a str,
        addr: Option<&'a str>,
        applied: bool,
        geometry: Option<&'a WindowGeometry>,
    }
    let items: Vec<DebugEntry<'_>> = tracker
        .tracked
        .iter()
        .map(|window| DebugEntry {
            key: &window.key,
            addr: tracker.addr.get(&window.key).map(String::as_str),
            applied: tracker.applied.contains(&window.key),
            geometry: tracker.entries.get(&window.key),
        })
        .collect();
    serde_json::to_string(&items).unwrap_or_else(|_| "[]".to_string())
}

/// True when a path exists and is non-empty. Shared restore predicate helper.
pub fn path_exists(path: &str) -> bool {
    !path.is_empty() && Path::new(path).exists()
}

/// Read a JSON file and extract a window session, returning none on errors.
pub fn read_window_session(path: &Path) -> Option<WindowSession> {
    let raw = std::fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(&raw).ok()?;
    WindowSession::from_value(&value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geometry(x: f64, y: f64, w: f64, h: f64) -> WindowGeometry {
        WindowGeometry::new(x, y, w, h)
    }

    fn session_with_two() -> WindowSession {
        WindowSession {
            windows: vec![
                WindowRecord::new("a", "first", geometry(10.0, 20.0, 300.0, 200.0)),
                WindowRecord::new("b", "second", geometry(40.0, 50.0, 320.0, 220.0)),
            ],
            active: Some("b".into()),
        }
    }

    #[test]
    fn session_records_serialize_and_validate() {
        let session = session_with_two();
        let value = serde_json::to_value(&session).unwrap();
        assert_eq!(WindowSession::from_value(&value), Some(session.clone()));
        assert!(valid_window_session_value(&value));
        let path = std::env::temp_dir().join(format!(
            "tinshell-app-session-state-{}.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let mut store = tinshell_state::StateStore::new(&path, 1, vec![window_session_state_key()]);
        assert!(store.set("windows", value.clone()));
        assert!(store.get("windows").is_some());
        let mut bad = session.clone();
        bad.windows[0].geometry.w = 0.0;
        assert!(!store.set("windows", bad.to_value()));
        let _ = std::fs::remove_file(&path);

        let mut duplicate = session.clone();
        duplicate.windows[1].key = "a".into();
        duplicate.active = None;
        assert!(duplicate.validate().is_err());
        assert!(!valid_window_session_value(&duplicate.to_value()));

        let mut dangling_active = session.clone();
        dangling_active.active = Some("missing".into());
        assert!(dangling_active.validate().is_err());

        let value = serde_json::to_value(&session.windows[0]).unwrap();
        let invalid = value.as_object().unwrap().clone();
        let mut object = invalid;
        object.insert(
            "geometry".into(),
            serde_json::json!({"x": 0, "y": 0, "w": 0, "h": 10}),
        );
        assert!(!valid_window_session_value(&Value::Object(object)));
    }

    #[test]
    fn close_mode_removes_on_user_and_preserves_on_unmount_or_restart() {
        for mode in [CloseMode::Unmount, CloseMode::Restart] {
            let mut session = session_with_two();
            assert_eq!(session.close_window("b", mode), None);
            assert_eq!(session.windows.len(), 2);
            assert_eq!(session.active.as_deref(), Some("b"));
        }
        let mut session = session_with_two();
        assert_eq!(session.close_window("b", CloseMode::User).unwrap().key, "b");
        assert_eq!(session.windows.len(), 1);
        assert_eq!(session.active, None);
        assert!(session.is_valid());
    }

    #[test]
    fn placement_clamps_missing_output_and_workspace_to_fallback() {
        let mut saved = geometry(3000.0, 100.0, 400.0, 300.0);
        saved.workspace_name = Some("gone-workspace".into());
        saved.output_name = Some("HDMI-A-9".into());
        let context = PlacementContext {
            outputs: vec![
                PlacementOutput {
                    name: Some("eDP-1".into()),
                    description: Some("BOE panel".into()),
                    x: 0.0,
                    y: 0.0,
                    w: 1000.0,
                    h: 800.0,
                    primary: true,
                },
                PlacementOutput {
                    name: Some("DP-2".into()),
                    description: Some("external".into()),
                    x: 1000.0,
                    y: 0.0,
                    w: 1200.0,
                    h: 900.0,
                    primary: false,
                },
            ],
            workspaces: vec![
                PlacementWorkspace {
                    id: 1.0,
                    name: Some("one".into()),
                },
                PlacementWorkspace {
                    id: 2.0,
                    name: Some("two".into()),
                },
            ],
            current_workspace: Some(2.0),
        };
        let resolved = resolve_placement(&saved, &context);
        assert!(resolved.clamped_output);
        assert!(resolved.clamped_workspace);
        assert_eq!(resolved.geometry.output_name.as_deref(), Some("eDP-1"));
        assert_eq!(resolved.geometry.x, 600.0);
        assert_eq!(resolved.geometry.w, 400.0);
        assert_eq!(resolved.geometry.workspace_id, Some(2.0));

        let mut matched = geometry(1100.0, 20.0, 400.0, 300.0);
        matched.output_name = Some("DP-2".into());
        matched.workspace_name = Some("two".into());
        let resolved = resolve_placement(&matched, &context);
        assert!(!resolved.clamped_output);
        assert!(!resolved.clamped_workspace);
        assert_eq!(resolved.geometry.workspace_id, Some(2.0));

        let unchanged = geometry(10.0, 20.0, 300.0, 200.0);
        assert_eq!(
            resolve_placement(&unchanged, &PlacementContext::default()).geometry,
            unchanged
        );
    }

    #[test]
    fn map_rule_matches_class_and_title_and_dispatches_geometry() {
        let mut saved = geometry(10.0, 20.0, 300.0, 200.0);
        saved.workspace_id = Some(4.0);
        let window = PlacementWindow::new("note-key", "ideas (draft)", saved.clone());
        let rule = map_rule_code(
            3,
            &window,
            &PlacementConfig::new("io.Astal.notes", "notes-restore"),
        );
        assert!(rule.contains("name = \"notes-restore-3\""));
        assert!(rule.contains("class = \"^io\\\\.Astal\\\\.notes$\""));
        assert!(rule.contains("title = \"^ideas \\\\(draft\\\\)$\""));
        assert!(rule.contains("workspace = \"4 silent\", move = { 10, 20 }, size = { 300, 200 }"));
        assert_eq!(
            geometry_dispatches(&saved, "0x2"),
            [
                "hl.dsp.window.move({ workspace = 4, follow = false, window = 'address:0x2' })",
                "hl.dsp.window.resize({ x = 300, y = 200, window = 'address:0x2' })",
                "hl.dsp.window.move({ x = 10, y = 20, window = 'address:0x2' })",
            ]
        );
    }

    struct FakeHypr {
        clients: Result<Vec<HyprClient>, String>,
        eval: Vec<String>,
        dispatches: Vec<String>,
        active: Option<f64>,
    }

    impl HyprlandBridge for FakeHypr {
        fn eval(&mut self, code: &str) -> Result<(), String> {
            self.eval.push(code.to_string());
            Ok(())
        }

        fn clients(&mut self) -> Result<Vec<HyprClient>, String> {
            self.clients.clone()
        }

        fn dispatch(&mut self, lua: &str) -> Result<(), String> {
            self.dispatches.push(lua.to_string());
            Ok(())
        }

        fn active_workspace(&mut self) -> Result<Option<f64>, String> {
            Ok(self.active)
        }
    }

    fn corner_client(
        address: &str,
        class: &str,
        title: &str,
        workspace: Option<(f64, &str)>,
        floating: bool,
    ) -> HyprClient {
        HyprClient {
            address: address.into(),
            class: class.into(),
            title: title.into(),
            at: vec![0.0, 0.0],
            size: vec![400.0, 300.0],
            workspace: workspace.map(|(id, name)| HyprWorkspace {
                id: Some(id),
                name: Some(name.into()),
            }),
            floating,
        }
    }

    #[test]
    fn sole_tiled_client_decision_counts_tiled_workspace_peers_only() {
        let own = corner_client("0x1", "io.Astal.files", "files-1", Some((1.0, "1")), false);
        let other_workspace = corner_client("0x2", "app", "other", Some((2.0, "2")), false);
        assert!(client_is_sole_tiled(
            &own,
            &[own.clone(), other_workspace.clone()]
        ));
        let same_workspace = corner_client("0x3", "app", "peer", Some((1.0, "1")), false);
        assert!(!client_is_sole_tiled(
            &own,
            &[own.clone(), same_workspace.clone()]
        ));
        let floating_peer = corner_client("0x4", "app", "float", Some((1.0, "1")), true);
        assert!(client_is_sole_tiled(
            &own,
            &[own.clone(), floating_peer.clone()]
        ));
        let floating_own =
            corner_client("0x1", "io.Astal.files", "files-1", Some((1.0, "1")), true);
        assert!(!client_is_sole_tiled(
            &floating_own,
            &[floating_own.clone(), floating_peer]
        ));
        let no_workspace = corner_client("0x5", "io.Astal.files", "files-1", None, false);
        assert!(!client_is_sole_tiled(
            &no_workspace,
            std::slice::from_ref(&no_workspace)
        ));
    }

    #[test]
    fn placement_tracker_updates_sole_tiled_state_with_client_changes() {
        let config = PlacementConfig::new("io.Astal.files", "files-restore");
        let mut tracker = PlacementTracker::new(config);
        tracker.track_window("files-1", "files-1".into(), None, 0);
        let own = corner_client("0x1", "io.Astal.files", "files-1", Some((1.0, "1")), false);
        let mut hypr = FakeHypr {
            clients: Ok(vec![own.clone()]),
            eval: Vec::new(),
            dispatches: Vec::new(),
            active: None,
        };
        tracker.poll_once(&mut hypr, 100, &PlacementContext::default());
        assert!(tracker.is_sole_tiled("files-1"));

        hypr.clients = Ok(vec![
            own.clone(),
            corner_client("0x2", "app", "peer", Some((1.0, "1")), false),
        ]);
        tracker.poll_once(&mut hypr, 200, &PlacementContext::default());
        assert!(!tracker.is_sole_tiled("files-1"));

        hypr.clients = Ok(vec![
            own.clone(),
            corner_client("0x2", "app", "float", Some((1.0, "1")), true),
            corner_client("0x3", "app", "other", Some((2.0, "2")), false),
        ]);
        tracker.poll_once(&mut hypr, 300, &PlacementContext::default());
        assert!(tracker.is_sole_tiled("files-1"));

        hypr.clients = Ok(vec![corner_client(
            "0x1",
            "io.Astal.files",
            "files-1",
            Some((1.0, "1")),
            true,
        )]);
        tracker.poll_once(&mut hypr, 400, &PlacementContext::default());
        assert!(!tracker.is_sole_tiled("files-1"));

        tracker.untrack_window_without_sampling("files-1");
        assert!(!tracker.is_sole_tiled("files-1"));
    }

    #[test]
    fn placement_tracker_matches_app_id_and_degrades_without_hyprland() {
        let config = PlacementConfig::new("io.Astal.files", "files-restore");
        let mut tracker = PlacementTracker::new(config);
        tracker.track_window("files-1", "files-1".into(), None, 0);
        assert_eq!(tracker.poll_deadline(), Some(TRACK_POLL_MS));
        let mut failing = FakeHypr {
            clients: Err("no hyprland".into()),
            eval: Vec::new(),
            dispatches: Vec::new(),
            active: None,
        };
        assert!(
            tracker
                .poll_once(&mut failing, 250, &PlacementContext::default())
                .is_empty()
        );
        assert!(
            tracker
                .tick(3000, &mut failing, 2000, &PlacementContext::default())
                .revealed
                .is_empty()
        );

        let mut client = HyprClient {
            address: "0x9".into(),
            class: "io.Astal.notes".into(),
            title: "files-1".into(),
            at: vec![10.0, 20.0],
            size: vec![400.0, 300.0],
            workspace: Some(HyprWorkspace {
                id: Some(2.0),
                name: Some("two".into()),
            }),
            floating: true,
        };
        let mut hypr = FakeHypr {
            clients: Ok(vec![client.clone()]),
            eval: Vec::new(),
            dispatches: Vec::new(),
            active: None,
        };
        assert!(
            tracker
                .poll_once(&mut hypr, 500, &PlacementContext::default())
                .is_empty()
        );
        assert_eq!(tracker.address_for("files-1"), None);
        client.class = "io.Astal.files".into();
        hypr.clients = Ok(vec![client]);
        assert_eq!(
            tracker.poll_once(&mut hypr, 750, &PlacementContext::default()),
            vec!["files-1".to_string()]
        );
        assert_eq!(tracker.address_for("files-1"), Some("0x9"));
        assert_eq!(hypr.dispatches.len(), 3);
        assert_eq!(
            tracker.write_deadline(),
            Some(750 + STATE_WRITE_DEBOUNCE_MS)
        );
        assert_eq!(
            tracker
                .geometry("files-1")
                .unwrap()
                .workspace_name
                .as_deref(),
            Some("two")
        );
    }

    struct ContextHypr {
        workspaces: Vec<PlacementWorkspace>,
        active: Option<f64>,
        monitors: Vec<PlacementOutput>,
        clients_calls: usize,
        eval: Vec<String>,
    }

    impl HyprlandBridge for ContextHypr {
        fn eval(&mut self, code: &str) -> Result<(), String> {
            self.eval.push(code.to_string());
            Ok(())
        }

        fn clients(&mut self) -> Result<Vec<HyprClient>, String> {
            self.clients_calls += 1;
            Err("unexpected client query".into())
        }

        fn dispatch(&mut self, _lua: &str) -> Result<(), String> {
            Ok(())
        }

        fn workspaces(&mut self) -> Result<Vec<PlacementWorkspace>, String> {
            Ok(self.workspaces.clone())
        }

        fn active_workspace(&mut self) -> Result<Option<f64>, String> {
            Ok(self.active)
        }

        fn monitors(&mut self) -> Result<Vec<PlacementOutput>, String> {
            Ok(self.monitors.clone())
        }
    }

    #[test]
    fn placement_context_populates_hyprland_workspaces_monitors_and_current() {
        let workspaces =
            parse_placement_workspaces_json(r#"[{"id":1,"name":"one"},{"id":2,"name":"two"}]"#);
        assert_eq!(workspaces.len(), 2);
        assert_eq!(workspaces[1].name.as_deref(), Some("two"));
        assert_eq!(
            parse_active_workspace_json(r#"{"id":2,"name":"two"}"#),
            Some(2.0)
        );
        let monitors = parse_placement_monitors_json(
            r#"[{"name":"eDP-1","description":"BOE panel","x":0,"y":0,"width":1000,"height":800,"scale":1,"transform":0,"focused":true}]"#,
        );
        assert_eq!(monitors.len(), 1);
        assert_eq!(monitors[0].name.as_deref(), Some("eDP-1"));
        assert!(monitors[0].primary);

        let outputs = vec![OutputInfo {
            id: crate::OutputId(1),
            name: Some("runtime-eDP-1".into()),
            x: 0,
            y: 0,
            mode_width: 1000,
            mode_height: 800,
            scale: 1,
            ..OutputInfo::default()
        }];
        let from_outputs = PlacementContext::from_outputs(&outputs);
        assert_eq!(
            from_outputs.outputs[0].name.as_deref(),
            Some("runtime-eDP-1")
        );
        let mut hypr = ContextHypr {
            workspaces: workspaces.clone(),
            active: Some(2.0),
            monitors: monitors.clone(),
            clients_calls: 0,
            eval: Vec::new(),
        };
        let context = PlacementContext::from_outputs_and_hypr(&outputs, &mut hypr);
        assert_eq!(context.outputs[0].name.as_deref(), Some("runtime-eDP-1"));
        assert_eq!(context.workspaces.len(), 2);
        assert_eq!(context.current_workspace, Some(2.0));
    }

    #[test]
    fn tracker_exposes_resolved_placement_and_untracks_without_sampling() {
        let mut hypr = ContextHypr {
            workspaces: vec![
                PlacementWorkspace {
                    id: 2.0,
                    name: Some("two".into()),
                },
                PlacementWorkspace {
                    id: 5.0,
                    name: Some("five".into()),
                },
            ],
            active: Some(2.0),
            monitors: vec![PlacementOutput {
                name: Some("eDP-1".into()),
                description: Some("BOE panel".into()),
                x: 0.0,
                y: 0.0,
                w: 1000.0,
                h: 800.0,
                primary: true,
            }],
            clients_calls: 0,
            eval: Vec::new(),
        };
        let mut saved = geometry(3000.0, 100.0, 400.0, 300.0);
        saved.output_name = Some("HDMI-A-9".into());
        saved.workspace_id = Some(9.0);
        saved.workspace_name = Some("9".into());
        let mut tracker =
            PlacementTracker::new(PlacementConfig::new("io.Astal.files", "files-restore"));
        let plan = tracker.restore_begin(
            vec![PlacementWindow::new("files-1", "files-1", saved.clone())],
            true,
            &mut hypr,
            &PlacementContext::default(),
        );
        assert_eq!(plan[0].geometry, saved);
        let resolved = tracker.resolved_placement("files-1").unwrap();
        assert!(resolved.clamped_output);
        assert!(
            !resolved.clamped_workspace,
            "numeric workspaces remain restorable after becoming empty"
        );
        assert_eq!(resolved.geometry.x, 600.0);
        assert_eq!(resolved.geometry.workspace_id, Some(9.0));
        assert_eq!(
            tracker
                .resolved_geometry("files-1")
                .unwrap()
                .output_name
                .as_deref(),
            Some("eDP-1")
        );
        assert!(hypr.eval[0].contains("class = \"^io\\\\.Astal\\\\.files$\""));
        assert!(hypr.eval[0].contains("title = \"^files-1$\""));
        assert!(hypr.eval[0].contains("workspace = \"9 silent\""));
        assert!(hypr.eval[0].contains("move = { 600, 100 }, size = { 400, 300 }"));
        assert_eq!(hypr.clients_calls, 0);
        tracker.set_geometry("files-1", geometry(3000.0, 100.0, 400.0, 300.0));
        assert_eq!(
            tracker.resolved_geometry("files-1").unwrap().x,
            600.0,
            "app geometry refreshes keep the resolved restore clamp"
        );

        tracker.track_window("files-1", "files-1".into(), Some(saved), 0);
        let removed = tracker.untrack_window_without_sampling("files-1");
        assert!(removed.is_some());
        assert!(tracker.resolved_placement("files-1").is_none());
        assert_eq!(hypr.clients_calls, 0);

        tracker.track_window("files-2", "files-2".into(), None, 0);
        let removed = tracker.untrack_window("files-2", &mut hypr);
        assert!(removed.is_none());
        assert_eq!(
            hypr.clients_calls, 0,
            "unassigned windows sample without clients"
        );
    }

    #[test]
    fn zero_origin_fallback_geometry_is_sampled_instead_of_forced() {
        let config = PlacementConfig::new("io.Astal.media", "media-restore");
        let mut tracker = PlacementTracker::new(config);
        tracker.track_window(
            "media-1",
            "media".into(),
            Some(geometry(0.0, 0.0, 400.0, 300.0)),
            0,
        );
        let mut hypr = FakeHypr {
            clients: Ok(vec![HyprClient {
                address: "0x7".into(),
                class: "io.Astal.media".into(),
                title: "media".into(),
                at: vec![120.0, 80.0],
                size: vec![400.0, 300.0],
                workspace: Some(HyprWorkspace {
                    id: Some(2.0),
                    name: Some("2".into()),
                }),
                floating: true,
            }]),
            eval: Vec::new(),
            dispatches: Vec::new(),
            active: None,
        };
        assert_eq!(
            tracker.poll_once(&mut hypr, 250, &PlacementContext::default()),
            vec!["media-1".to_string()]
        );
        let sampled = tracker.geometry("media-1").unwrap();
        assert_eq!(sampled.x, 120.0);
        assert_eq!(sampled.y, 80.0);
        assert_eq!(sampled.workspace_id, Some(2.0));
        assert!(hypr.dispatches.contains(
            &"hl.dsp.window.move({ x = 120, y = 80, window = 'address:0x7' })".to_string()
        ));
    }

    #[test]
    fn fresh_window_targets_live_active_workspace_while_restore_keeps_saved_workspace() {
        let client = |title: &str| HyprClient {
            address: "0x9".into(),
            class: "io.Astal.files".into(),
            title: title.into(),
            at: vec![10.0, 20.0],
            size: vec![400.0, 300.0],
            workspace: Some(HyprWorkspace {
                id: Some(2.0),
                name: Some("2".into()),
            }),
            floating: true,
        };
        let mut fresh_hypr = FakeHypr {
            clients: Ok(vec![client("files-1")]),
            eval: Vec::new(),
            dispatches: Vec::new(),
            active: Some(4.0),
        };
        let mut fresh =
            PlacementTracker::new(PlacementConfig::new("io.Astal.files", "files-restore"));
        fresh.track_window("files-1", "files-1".into(), None, 0);
        assert_eq!(
            fresh.poll_once(&mut fresh_hypr, 250, &PlacementContext::default()),
            vec!["files-1".to_string()]
        );
        assert!(
            fresh_hypr.dispatches.contains(
                &"hl.dsp.window.move({ workspace = 4, follow = false, window = 'address:0x9' })"
                    .to_string()
            )
        );
        assert_eq!(fresh.geometry("files-1").unwrap().workspace_id, Some(4.0));

        let mut saved = geometry(10.0, 20.0, 400.0, 300.0);
        saved.workspace_id = Some(2.0);
        saved.workspace_name = Some("2".into());
        let mut restored_hypr = FakeHypr {
            clients: Ok(vec![client("files-1")]),
            eval: Vec::new(),
            dispatches: Vec::new(),
            active: Some(4.0),
        };
        let mut restored =
            PlacementTracker::new(PlacementConfig::new("io.Astal.files", "files-restore"));
        restored.restore_begin(
            vec![PlacementWindow::new("files-1", "files-1", saved.clone())],
            true,
            &mut restored_hypr,
            &PlacementContext::default(),
        );
        restored.track_window("files-1", "files-1".into(), Some(saved), 0);
        assert_eq!(
            restored.poll_once(&mut restored_hypr, 250, &PlacementContext::default()),
            vec!["files-1".to_string()]
        );
        assert!(
            restored_hypr.dispatches.contains(
                &"hl.dsp.window.move({ workspace = 2, follow = false, window = 'address:0x9' })"
                    .to_string()
            )
        );
        assert!(
            !restored_hypr
                .dispatches
                .iter()
                .any(|statement| statement.contains("workspace = 4"))
        );
    }

    #[test]
    fn restore_registers_unique_rules_for_two_windows_on_different_workspaces() {
        let mut hypr = ContextHypr {
            workspaces: vec![PlacementWorkspace {
                id: 3.0,
                name: Some("3".into()),
            }],
            active: Some(3.0),
            monitors: vec![PlacementOutput {
                name: Some("eDP-1".into()),
                description: Some("BOE panel".into()),
                x: 0.0,
                y: 0.0,
                w: 1440.0,
                h: 900.0,
                primary: true,
            }],
            clients_calls: 0,
            eval: Vec::new(),
        };
        let mut first = geometry(40.0, 60.0, 500.0, 300.0);
        first.workspace_id = Some(2.0);
        first.workspace_name = Some("2".into());
        let mut second = geometry(700.0, 420.0, 420.0, 260.0);
        second.workspace_id = Some(5.0);
        second.workspace_name = Some("5".into());
        let saved = vec![
            PlacementWindow::new("files-1", "files-1", first),
            PlacementWindow::new("files-2", "files-2", second),
        ];
        let config = PlacementConfig::new("io.Astal.files", "files-restore");
        let mut tracker = PlacementTracker::new(config.clone());
        let context = PlacementContext::from_outputs_and_hypr(&[], &mut hypr);
        let plan = tracker.restore_begin(saved.clone(), true, &mut hypr, &context);
        assert_eq!(plan, saved);
        assert_eq!(hypr.eval.len(), 2);
        assert_ne!(hypr.eval[0], hypr.eval[1]);
        let first_rule = hypr.eval[0].clone();
        assert!(
            first_rule.contains(
                "match = { class = \"^io\\\\.Astal\\\\.files$\", title = \"^files-1$\" }"
            )
        );
        assert!(
            first_rule.contains("workspace = \"2 silent\", move = { 40, 60 }, size = { 500, 300 }")
        );
        assert!(!first_rule.contains("name = \"files-restore-0\""));
        let second_rule = hypr.eval[1].clone();
        assert!(second_rule.contains("title = \"^files-2$\""));
        assert!(
            second_rule
                .contains("workspace = \"5 silent\", move = { 700, 420 }, size = { 420, 260 }")
        );
        assert_eq!(
            tracker
                .resolved_placement("files-1")
                .unwrap()
                .geometry
                .workspace_id,
            Some(2.0)
        );
        assert_eq!(
            tracker
                .resolved_placement("files-2")
                .unwrap()
                .geometry
                .workspace_id,
            Some(5.0)
        );
        assert!(
            !tracker
                .resolved_placement("files-1")
                .unwrap()
                .clamped_workspace
        );
        assert!(
            !tracker
                .resolved_placement("files-2")
                .unwrap()
                .clamped_workspace
        );

        let mut second_tracker = PlacementTracker::new(config);
        let _ = second_tracker.restore_begin(saved, true, &mut hypr, &context);
        assert_eq!(hypr.eval.len(), 4);
        assert_ne!(
            hypr.eval[2], first_rule,
            "a later restore registers fresh unique rule names"
        );
        assert_ne!(hypr.eval[2], hypr.eval[0]);
    }

    #[test]
    fn unnamed_runtime_outputs_keep_a_fitting_saved_output_rect() {
        let mut saved = geometry(100.0, 120.0, 300.0, 200.0);
        saved.output_name = Some("eDP-1".into());
        let context = PlacementContext {
            outputs: vec![PlacementOutput {
                name: None,
                description: None,
                x: 0.0,
                y: 0.0,
                w: 1440.0,
                h: 900.0,
                primary: true,
            }],
            workspaces: Vec::new(),
            current_workspace: None,
        };
        let resolved = resolve_placement(&saved, &context);
        assert!(!resolved.clamped_output);
        assert_eq!(resolved.geometry.x, 100.0);
        assert_eq!(resolved.geometry.y, 120.0);
    }
}
