use super::*;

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
/// Timeout for one bounded hyprctl subprocess call.
pub const HYPRCTL_TIMEOUT_MS: u64 = 3_000;
/// Explicitly closed windows kept in a card app reopen stack.
pub const CLOSED_STACK_MAX: usize = 20;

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

pub(super) fn same_workspace(a: &HyprClient, b: &HyprClient) -> bool {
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
