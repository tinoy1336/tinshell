//! Session tracking, geometry restore, closed-note stack and save targets.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::state::{ClosedNote, NoteGeometry, NotesState, OpenNoteEntry};

/// Delay between the first geometry poll after tracking a note.
pub const TRACK_POLL_MS: u64 = 250;
/// Minimum poll cadence.
pub const POLL_MIN_MS: u64 = 250;
/// Debounce before a polled geometry write reaches disk.
pub const STATE_WRITE_DEBOUNCE_MS: u64 = 200;
/// Failsafe reveal delay after restore opens notes.
pub const RESTORE_FAILSAFE_MS: u64 = 3000;
/// Closed-note stack cap.
pub const CLOSED_STACK_MAX: usize = 20;
/// Remembered save-target cap.
pub const NAMED_TARGET_MAX: usize = 100;
/// Bound for one Hyprland command execution.
pub const HYPR_COMMAND_TIMEOUT: Duration = Duration::from_secs(5);

/// Title a note window carries at map time: the basename without `.md`.
pub fn map_title(path: &str) -> String {
    let base = Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string());
    base.strip_suffix(".md").unwrap_or(&base).to_string()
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

/// Workspace reference inside a client sample.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HyprWorkspace {
    #[serde(default)]
    pub id: Option<f64>,
}

/// Parse `hyprctl -j clients` output. Malformed input returns `None`.
pub fn parse_clients_json(raw: &str) -> Option<Vec<HyprClient>> {
    serde_json::from_str::<Vec<HyprClient>>(raw).ok()
}

/// Geometry action sent to the compositor for one map-time placement.
#[derive(Debug, Clone, PartialEq)]
pub struct MapPlacement {
    pub path: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub ws: Option<f64>,
}

/// Compositor operations the session tracker needs.
pub trait HyprlandBridge {
    /// Run one `hyprctl eval` window rule statement.
    fn eval(&mut self, code: &str) -> Result<(), String>;
    /// Read current clients.
    fn clients(&mut self) -> Result<Vec<HyprClient>, String>;
    /// Fire one geometry dispatch statement.
    fn dispatch(&mut self, lua: &str) -> Result<(), String>;
}

/// Output of a bounded subprocess run.
pub(crate) struct CommandOutput {
    pub(crate) status: Option<i32>,
    pub(crate) stdout: Vec<u8>,
    #[allow(dead_code)]
    pub(crate) stderr: Vec<u8>,
}

pub(crate) fn run_bounded(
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

/// Escape a title for the Lua window-rule string.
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

/// Build one map-time window rule statement.
pub fn map_rule_code(seq: u64, placement: &MapPlacement) -> String {
    let title = lua_escape(&map_title(&placement.path));
    let workspace = placement
        .ws
        .map(|ws| format!("workspace = \"{} silent\", ", js_number(ws)))
        .unwrap_or_default();
    format!(
        "hl.window_rule({{ name = \"notes-restore-{seq}\", match = {{ title = \"^{title}$\" }}, float = true, {workspace}move = {{ {}, {} }}, size = {{ {}, {} }} }})",
        js_number(placement.x),
        js_number(placement.y),
        js_number(placement.w),
        js_number(placement.h)
    )
}

/// Build the three geometry dispatch statements for one window address.
pub fn geometry_dispatches(entry: &OpenNoteEntry, address: &str) -> [String; 3] {
    [
        format!(
            "hl.dsp.window.move({{ workspace = {}, follow = false, window = 'address:{address}' }})",
            js_number(entry.ws)
        ),
        format!(
            "hl.dsp.window.resize({{ x = {}, y = {}, window = 'address:{address}' }})",
            js_number(entry.w),
            js_number(entry.h)
        ),
        format!(
            "hl.dsp.window.move({{ x = {}, y = {}, window = 'address:{address}' }})",
            js_number(entry.x),
            js_number(entry.y)
        ),
    ]
}

fn register_map_rule(hypr: &mut dyn HyprlandBridge, seq: u64, placement: &MapPlacement) {
    let code = map_rule_code(seq, placement);
    let _ = hypr.eval(&code);
}

fn apply_geometry(hypr: &mut dyn HyprlandBridge, entry: &OpenNoteEntry, address: &str) {
    for statement in geometry_dispatches(entry, address) {
        let _ = hypr.dispatch(&statement);
    }
}

#[derive(Debug, Clone)]
struct TrackedNote {
    path: String,
    title: String,
}

/// Live open-note session entries keyed by path.
#[derive(Debug, Clone, Default)]
pub struct SessionTracker {
    tracked: Vec<TrackedNote>,
    addr: BTreeMap<String, String>,
    applied: BTreeSet<String>,
    apply_tries: BTreeMap<String, u32>,
    entries: BTreeMap<String, OpenNoteEntry>,
    entry_order: Vec<String>,
    poll_deadline: Option<u64>,
    poll_initial_ms: Option<u64>,
    write_deadline: Option<u64>,
    failsafe_deadline: Option<u64>,
    restored: bool,
    rule_seq: u64,
    poll_in_flight: bool,
}

/// Outcome of one scheduler tick.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionTick {
    pub revealed: Vec<String>,
}

/// Restore candidates with map rules already registered.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RestorePlan {
    pub entries: Vec<OpenNoteEntry>,
}

impl SessionTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, path: &str) -> Option<&OpenNoteEntry> {
        self.entries.get(path)
    }

    pub fn entries(&self) -> Vec<OpenNoteEntry> {
        self.entry_order
            .iter()
            .filter_map(|path| self.entries.get(path).cloned())
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        self.tracked.is_empty() && self.entries.is_empty()
    }

    pub fn is_tracked(&self, path: &str) -> bool {
        self.tracked.iter().any(|note| note.path == path)
    }

    pub fn tracked_paths(&self) -> Vec<String> {
        self.tracked.iter().map(|note| note.path.clone()).collect()
    }

    pub fn address_for(&self, path: &str) -> Option<&str> {
        self.addr.get(path).map(String::as_str)
    }

    pub fn is_applied(&self, path: &str) -> bool {
        self.applied.contains(path)
    }

    pub fn entry_for(&self, path: &str) -> Option<&OpenNoteEntry> {
        self.entries.get(path)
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

    /// Track one metadata entry without filesystem or compositor side effects.
    pub fn track(&mut self, entry: OpenNoteEntry) {
        if !self.entries.contains_key(&entry.path) {
            self.entry_order.push(entry.path.clone());
        }
        self.entries.insert(entry.path.clone(), entry);
    }

    /// Drop one metadata entry without filesystem side effects.
    pub fn untrack(&mut self, path: &str) -> Option<OpenNoteEntry> {
        self.entry_order.retain(|candidate| candidate != path);
        self.entries.remove(path)
    }

    /// Clear all session state without persisting or sampling geometry.
    pub fn reset(&mut self) {
        self.tracked.clear();
        self.addr.clear();
        self.applied.clear();
        self.apply_tries.clear();
        self.entries.clear();
        self.entry_order.clear();
        self.poll_deadline = None;
        self.poll_initial_ms = None;
        self.write_deadline = None;
        self.failsafe_deadline = None;
        self.restored = false;
    }

    /// Track a live note window and adopt any persisted entry for its path.
    pub fn track_window(&mut self, path: &str, title: String, state: &mut NotesState, now_ms: u64) {
        if let Some(existing) = self.tracked.iter_mut().find(|note| note.path == path) {
            existing.title = title;
        } else {
            self.tracked.push(TrackedNote {
                path: path.to_string(),
                title,
            });
        }
        if !self.entries.contains_key(path)
            && let Some(saved) = state.notes().into_iter().find(|entry| entry.path == path)
        {
            self.entry_order.push(saved.path.clone());
            self.entries.insert(saved.path.clone(), saved);
        }
        self.ensure_poll(Some(TRACK_POLL_MS), now_ms, 2000);
    }

    /// Update the tracked title used for address matching.
    pub fn update_title(&mut self, path: &str, title: &str) {
        if let Some(existing) = self.tracked.iter_mut().find(|note| note.path == path) {
            existing.title = title.to_string();
        }
    }

    /// Drop a tracked note after sampling its final geometry synchronously.
    pub fn untrack_window(
        &mut self,
        path: &str,
        state: &mut NotesState,
        hypr: &mut dyn HyprlandBridge,
        _now_ms: u64,
    ) -> Option<OpenNoteEntry> {
        self.sample_geometry_sync(hypr);
        let sampled = self.entries.get(path).cloned();
        self.tracked.retain(|note| note.path != path);
        self.addr.remove(path);
        self.applied.remove(path);
        self.apply_tries.remove(path);
        self.entry_order.retain(|candidate| candidate != path);
        self.entries.remove(path);
        if self.tracked.is_empty() {
            self.stop_poll();
        }
        self.write_state_now(state);
        sampled
    }

    /// Flush final geometry and the state file synchronously.
    pub fn flush(&mut self, state: &mut NotesState, hypr: &mut dyn HyprlandBridge) {
        self.stop_poll();
        self.write_deadline = None;
        self.sample_geometry_sync(hypr);
        self.write_state_now(state);
    }

    /// Reset all session state, flushing first.
    pub fn reset_session(&mut self, state: &mut NotesState, hypr: &mut dyn HyprlandBridge) {
        self.flush(state, hypr);
        self.reset();
    }

    /// Closed-note stack with legacy bare paths normalized to entries.
    pub fn closed_stack(state: &NotesState) -> Vec<ClosedNote> {
        state
            .closed()
            .into_iter()
            .map(|entry| match entry {
                ClosedNote::Path(path) => ClosedNote::Entry {
                    path,
                    geometry: None,
                },
                other => other,
            })
            .collect()
    }

    /// Record a user close at the top of the reopen stack.
    pub fn record_closed(
        &mut self,
        path: &str,
        entry: Option<&OpenNoteEntry>,
        state: &mut NotesState,
    ) -> bool {
        let closed = ClosedNote::Entry {
            path: path.to_string(),
            geometry: entry.map(|entry| NoteGeometry {
                x: entry.x,
                y: entry.y,
                w: entry.w,
                h: entry.h,
            }),
        };
        let mut stack: Vec<ClosedNote> = Self::closed_stack(state)
            .into_iter()
            .filter(|item| item.path() != path)
            .collect();
        stack.insert(0, closed);
        stack.truncate(CLOSED_STACK_MAX);
        state.set_closed(&stack)
    }

    /// Pop the newest restorable closed note after registering its map rule.
    pub fn reopen_last_closed(
        &mut self,
        state: &mut NotesState,
        hypr: &mut dyn HyprlandBridge,
    ) -> Option<String> {
        let mut stack = Self::closed_stack(state);
        let mut dropped = false;
        let mut reopened = None;
        while !stack.is_empty() {
            let entry = stack.remove(0);
            let path = entry.path().to_string();
            if !Path::new(&path).exists() {
                dropped = true;
                continue;
            }
            let _ = state.set_closed(&stack);
            if let Some(geometry) = entry.geometry()
                && !self.is_tracked(&path)
            {
                let placement = MapPlacement {
                    path: path.clone(),
                    x: geometry.x,
                    y: geometry.y,
                    w: geometry.w,
                    h: geometry.h,
                    ws: None,
                };
                let seq = self.rule_seq;
                self.rule_seq += 1;
                register_map_rule(hypr, seq, &placement);
            }
            reopened = Some(path);
            break;
        }
        if reopened.is_none() && dropped {
            let _ = state.set_closed(&stack);
        }
        reopened
    }

    /// Remembered Ctrl+S target for a note path.
    pub fn named_target_for(state: &NotesState, path: &str) -> Option<String> {
        state
            .named_pairs()
            .into_iter()
            .find(|(key, _)| key == path)
            .map(|(_, target)| target)
    }

    /// Remember `target` as `path`'s Ctrl+S file, trimming oldest entries.
    pub fn set_named_target(state: &mut NotesState, path: &str, target: &str) -> bool {
        let mut pairs = state.named_pairs();
        pairs.retain(|(key, _)| key != path);
        pairs.push((path.to_string(), target.to_string()));
        if pairs.len() > NAMED_TARGET_MAX {
            let excess = pairs.len() - NAMED_TARGET_MAX;
            pairs.drain(0..excess);
        }
        state.set_named_pairs(&pairs)
    }

    /// Begin restore: reload state, filter existing notes, register map rules.
    pub fn restore_begin(
        &mut self,
        state: &mut NotesState,
        hypr: &mut dyn HyprlandBridge,
        session_enabled: bool,
    ) -> RestorePlan {
        if self.restored {
            return RestorePlan::default();
        }
        self.restored = true;
        if !session_enabled {
            return RestorePlan::default();
        }
        state.reload();
        let notes = state.notes();
        let existing: Vec<OpenNoteEntry> = notes
            .iter()
            .filter(|entry| !entry.path.is_empty() && Path::new(&entry.path).exists())
            .cloned()
            .collect();
        if existing.is_empty() {
            if !notes.is_empty() {
                self.entries.clear();
                self.entry_order.clear();
                self.write_state_now(state);
            }
            return RestorePlan::default();
        }
        for entry in &existing {
            let placement = MapPlacement {
                path: entry.path.clone(),
                x: entry.x,
                y: entry.y,
                w: entry.w,
                h: entry.h,
                ws: Some(entry.ws),
            };
            let seq = self.rule_seq;
            self.rule_seq += 1;
            register_map_rule(hypr, seq, &placement);
        }
        RestorePlan { entries: existing }
    }

    /// Arm the post-restore poll cadence and failsafe reveal deadline.
    pub fn restore_started(&mut self, now_ms: u64, poll_ms: u64) {
        self.ensure_poll(Some(150), now_ms, poll_ms);
        self.failsafe_deadline = Some(now_ms.saturating_add(RESTORE_FAILSAFE_MS));
    }

    /// Drive due state writes, polls and the failsafe reveal.
    pub fn tick(
        &mut self,
        now_ms: u64,
        state: &mut NotesState,
        hypr: &mut dyn HyprlandBridge,
        app_id: &str,
        poll_ms: u64,
    ) -> SessionTick {
        let mut out = SessionTick::default();
        if self
            .write_deadline
            .is_some_and(|deadline| deadline <= now_ms)
        {
            self.write_deadline = None;
            self.write_state_now(state);
        }
        if self
            .failsafe_deadline
            .is_some_and(|deadline| deadline <= now_ms)
        {
            self.failsafe_deadline = None;
            for note in &self.tracked {
                if !self.applied.contains(&note.path) {
                    out.revealed.push(note.path.clone());
                }
            }
        }
        if self
            .poll_deadline
            .is_some_and(|deadline| deadline <= now_ms)
        {
            self.poll_deadline = None;
            if !self.tracked.is_empty() && !self.poll_in_flight {
                let pending = self.tracked.iter().any(|note| {
                    !self.applied.contains(&note.path)
                        && self.addr.contains_key(&note.path)
                        && self.entries.contains_key(&note.path)
                });
                self.poll_in_flight = true;
                let revealed = self.poll_once(state, hypr, now_ms, app_id);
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

    fn write_state_now(&mut self, state: &mut NotesState) {
        self.write_deadline = None;
        let notes = self.entries();
        state.set_notes(&notes);
    }

    fn sample_geometry_sync(&mut self, hypr: &mut dyn HyprlandBridge) {
        let Ok(clients) = hypr.clients() else {
            return;
        };
        for (path, address) in &self.addr {
            let Some(client) = clients.iter().find(|client| &client.address == address) else {
                continue;
            };
            if client.at.len() < 2 || client.size.len() < 2 {
                continue;
            }
            let Some(entry) = self.entries.get_mut(path) else {
                continue;
            };
            if let Some(ws) = client.workspace.as_ref().and_then(|workspace| workspace.id) {
                entry.ws = ws;
            }
            entry.x = client.at[0];
            entry.y = client.at[1];
            entry.w = client.size[0];
            entry.h = client.size[1];
        }
    }

    /// Sample addresses and geometry, then apply saved placement once per note.
    pub fn poll_once(
        &mut self,
        _state: &mut NotesState,
        hypr: &mut dyn HyprlandBridge,
        now_ms: u64,
        app_id: &str,
    ) -> Vec<String> {
        let Ok(clients) = hypr.clients() else {
            return Vec::new();
        };
        let mine: Vec<HyprClient> = clients
            .into_iter()
            .filter(|client| client.class == app_id)
            .collect();
        let claimed: BTreeSet<String> = mine
            .iter()
            .filter(|client| self.addr.values().any(|address| address == &client.address))
            .map(|client| client.address.clone())
            .collect();

        let stale: Vec<String> = self
            .entry_order
            .iter()
            .filter(|path| !self.is_tracked(path))
            .cloned()
            .collect();
        for path in stale {
            self.entry_order.retain(|candidate| candidate != &path);
            self.entries.remove(&path);
        }
        let tracked_set: BTreeSet<String> =
            self.tracked.iter().map(|note| note.path.clone()).collect();
        self.entries.retain(|path, _| tracked_set.contains(path));
        self.entry_order
            .retain(|path| self.entries.contains_key(path));

        let mut free: Vec<HyprClient> = mine
            .iter()
            .filter(|client| !claimed.contains(&client.address) && !client.address.is_empty())
            .cloned()
            .collect();
        let unassigned: Vec<(String, String)> = self
            .tracked
            .iter()
            .filter(|note| !self.addr.contains_key(&note.path))
            .map(|note| (note.path.clone(), note.title.clone()))
            .collect();
        for (path, want) in unassigned {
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
                self.addr.insert(path, hit.address);
            }
        }

        let live: BTreeSet<String> = mine.iter().map(|client| client.address.clone()).collect();
        self.addr.retain(|_, address| live.contains(address));

        let mut dirty = false;
        let addresses: Vec<(String, String)> = self
            .tracked
            .iter()
            .filter_map(|note| {
                self.addr
                    .get(&note.path)
                    .map(|address| (note.path.clone(), address.clone()))
            })
            .collect();
        for (path, address) in &addresses {
            if !self.applied.contains(path) && self.entries.contains_key(path) {
                continue;
            }
            let Some(client) = mine.iter().find(|client| &client.address == address) else {
                continue;
            };
            if client.at.len() < 2 || client.size.len() < 2 {
                continue;
            }
            let ws = client.workspace.as_ref().and_then(|workspace| workspace.id);
            if !self.entries.contains_key(path) {
                self.entry_order.push(path.clone());
                self.entries.insert(
                    path.clone(),
                    OpenNoteEntry {
                        path: path.clone(),
                        ws: ws.unwrap_or(1.0),
                        x: client.at[0],
                        y: client.at[1],
                        w: client.size[0],
                        h: client.size[1],
                    },
                );
            }
            if let Some(entry) = self.entries.get_mut(path) {
                if let Some(ws) = ws {
                    entry.ws = ws;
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
        for (path, address) in &addresses {
            if self.applied.contains(path) {
                continue;
            }
            let Some(entry) = self.entries.get(path).cloned() else {
                continue;
            };
            let client = mine.iter().find(|client| &client.address == address);
            let tries = self.apply_tries.get(path).copied().unwrap_or(0);
            if let Some(client) = client
                && !client.floating
                && tries < 10
            {
                self.apply_tries.insert(path.clone(), tries + 1);
                continue;
            }
            apply_geometry(hypr, &entry, address);
            self.applied.insert(path.clone());
            self.apply_tries.remove(path);
            revealed.push(path.clone());
        }
        revealed
    }

    /// Debug JSON for the `notes session` command.
    pub fn debug_state(&self) -> String {
        #[derive(Serialize)]
        struct DebugEntry<'a> {
            path: &'a str,
            addr: Option<&'a str>,
            applied: bool,
            entry: Option<&'a OpenNoteEntry>,
        }
        let items: Vec<DebugEntry<'_>> = self
            .tracked
            .iter()
            .map(|note| DebugEntry {
                path: &note.path,
                addr: self.addr.get(&note.path).map(String::as_str),
                applied: self.applied.contains(&note.path),
                entry: self.entries.get(&note.path),
            })
            .collect();
        serde_json::to_string(&items).unwrap_or_else(|_| "[]".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{NoteGeometry, STATE_APP};
    use tinshell_paths::{MapEnv, Paths};

    struct FakeHypr {
        clients: Vec<HyprClient>,
        eval: Vec<String>,
        dispatches: Vec<String>,
        fail_clients: bool,
    }

    impl FakeHypr {
        fn new(clients: Vec<HyprClient>) -> Self {
            Self {
                clients,
                eval: Vec::new(),
                dispatches: Vec::new(),
                fail_clients: false,
            }
        }
    }

    impl HyprlandBridge for FakeHypr {
        fn eval(&mut self, code: &str) -> Result<(), String> {
            self.eval.push(code.to_string());
            Ok(())
        }

        fn clients(&mut self) -> Result<Vec<HyprClient>, String> {
            if self.fail_clients {
                Err("unavailable".to_string())
            } else {
                Ok(self.clients.clone())
            }
        }

        fn dispatch(&mut self, lua: &str) -> Result<(), String> {
            self.dispatches.push(lua.to_string());
            Ok(())
        }
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-notes-session-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn state_at(dir: &Path) -> NotesState {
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
        let paths: Paths = Paths::resolve(&env).unwrap();
        NotesState::for_paths(&paths)
    }

    fn client(address: &str, title: &str, floating: bool) -> HyprClient {
        HyprClient {
            address: address.to_string(),
            class: STATE_APP.to_string(),
            title: title.to_string(),
            at: vec![10.0, 20.0],
            size: vec![250.0, 250.0],
            workspace: Some(HyprWorkspace { id: Some(2.0) }),
            floating,
        }
    }

    #[test]
    fn map_title_uses_basename_without_markdown_suffix() {
        assert_eq!(map_title("/tmp/tester/notes/ideas.md"), "ideas");
        assert_eq!(map_title("/tmp/tester/notes/plain"), "plain");
    }

    #[test]
    fn tracker_keeps_entries_keyed_by_path() {
        let mut tracker = SessionTracker::new();
        let entry = OpenNoteEntry {
            path: "/tmp/note.md".into(),
            ws: 1.0,
            x: 0.0,
            y: 0.0,
            w: 250.0,
            h: 250.0,
        };
        tracker.track(entry.clone());
        assert_eq!(tracker.get("/tmp/note.md"), Some(&entry));
        assert_eq!(tracker.entries().len(), 1);
        assert_eq!(tracker.untrack("/tmp/note.md"), Some(entry));
        assert!(tracker.is_empty());
    }

    #[test]
    fn map_rule_escapes_title_and_places_workspace_only_when_given() {
        let placement = MapPlacement {
            path: "/tmp/a.b (note).md".into(),
            x: 10.0,
            y: 20.0,
            w: 250.0,
            h: 250.0,
            ws: None,
        };
        let code = map_rule_code(0, &placement);
        assert_eq!(
            code,
            "hl.window_rule({ name = \"notes-restore-0\", match = { title = \"^a\\\\.b \\\\(note\\\\)$\" }, float = true, move = { 10, 20 }, size = { 250, 250 } })"
        );
        let with_ws = map_rule_code(
            7,
            &MapPlacement {
                ws: Some(3.0),
                ..placement
            },
        );
        assert!(with_ws.contains("workspace = \"3 silent\", move = { 10, 20 }"));
        assert!(with_ws.contains("notes-restore-7"));
    }

    #[test]
    fn track_untrack_and_poll_assign_geometry_and_debounce_state_write() {
        let dir = scratch("poll");
        let mut state = state_at(&dir);
        let mut tracker = SessionTracker::new();
        let note = dir.join("ideas.md");
        std::fs::write(&note, "hi").unwrap();
        let path = note.to_string_lossy().into_owned();
        tracker.track_window(&path, "ideas".into(), &mut state, 0);
        assert_eq!(tracker.poll_deadline(), Some(250));
        assert!(tracker.get(&path).is_none());
        let mut hypr = FakeHypr::new(vec![client("0x1", "ideas", true)]);
        let revealed = tracker.poll_once(&mut state, &mut hypr, 250, "notes");
        assert_eq!(revealed, vec![path.clone()]);
        assert_eq!(tracker.address_for(&path), Some("0x1"));
        assert_eq!(tracker.write_deadline(), Some(450));
        assert!(state.notes().is_empty(), "state write is debounced");
        let tick = tracker.tick(450, &mut state, &mut hypr, "notes", 2000);
        assert!(tick.revealed.is_empty());
        let notes = state.notes();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].path, path);
        assert_eq!(notes[0].ws, 2.0);
        assert_eq!(hypr.dispatches, geometry_dispatches(&notes[0], "0x1"));
        assert_eq!(hypr.dispatches.len(), 3);
        assert!(tracker.is_applied(&path));
        let removed = tracker
            .untrack_window(&path, &mut state, &mut hypr, 500)
            .unwrap();
        assert_eq!(removed.path, path);
        assert!(state.notes().is_empty());
        assert!(tracker.poll_deadline().is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn just_restored_note_is_not_sampled_before_geometry_applies() {
        let dir = scratch("restore-guard");
        let mut state = state_at(&dir);
        let note = dir.join("saved.md");
        std::fs::write(&note, "x").unwrap();
        let path = note.to_string_lossy().into_owned();
        state.set_notes(&[OpenNoteEntry {
            path: path.clone(),
            ws: 4.0,
            x: 100.0,
            y: 110.0,
            w: 300.0,
            h: 280.0,
        }]);
        let mut tracker = SessionTracker::new();
        tracker.track_window(&path, "saved".into(), &mut state, 0);
        assert_eq!(tracker.poll_deadline(), Some(250));
        let mut hypr = FakeHypr::new(vec![client("0x9", "saved", true)]);
        let revealed = tracker.poll_once(&mut state, &mut hypr, 250, "notes");
        assert_eq!(revealed, vec![path.clone()]);
        assert_eq!(tracker.get(&path).unwrap().x, 100.0);
        assert_eq!(
            hypr.dispatches[0],
            "hl.dsp.window.move({ workspace = 4, follow = false, window = 'address:0x9' })"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn closed_stack_round_trips_geometry_dedupes_and_skips_missing_files() {
        let dir = scratch("closed");
        let mut state = state_at(&dir);
        let mut tracker = SessionTracker::new();
        let a = dir.join("a.md");
        let b = dir.join("b.md");
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "b").unwrap();
        let a_path = a.to_string_lossy().into_owned();
        let b_path = b.to_string_lossy().into_owned();
        let entry = OpenNoteEntry {
            path: a_path.clone(),
            ws: 1.0,
            x: 1.0,
            y: 2.0,
            w: 3.0,
            h: 4.0,
        };
        assert!(tracker.record_closed(&a_path, Some(&entry), &mut state));
        assert!(tracker.record_closed(&b_path, None, &mut state));
        let stack = SessionTracker::closed_stack(&state);
        assert_eq!(stack.len(), 2);
        assert_eq!(stack[0].path(), b_path);
        assert_eq!(
            stack[1].geometry(),
            Some(NoteGeometry {
                x: 1.0,
                y: 2.0,
                w: 3.0,
                h: 4.0
            })
        );
        let mut hypr = FakeHypr::new(Vec::new());
        let reopened = tracker.reopen_last_closed(&mut state, &mut hypr);
        assert_eq!(reopened.as_deref(), Some(b_path.as_str()));
        assert!(hypr.eval.is_empty());
        assert_eq!(SessionTracker::closed_stack(&state).len(), 1);
        let reopened = tracker.reopen_last_closed(&mut state, &mut hypr);
        assert_eq!(reopened.as_deref(), Some(a_path.as_str()));
        assert_eq!(hypr.eval.len(), 1);
        assert!(hypr.eval[0].contains("move = { 1, 2 }, size = { 3, 4 }"));
        assert!(!hypr.eval[0].contains("workspace ="));
        std::fs::remove_file(&a).unwrap();
        std::fs::remove_file(&b).unwrap();
        assert!(tracker.record_closed(&a_path, None, &mut state));
        assert!(tracker.record_closed(&b_path, None, &mut state));
        assert_eq!(tracker.reopen_last_closed(&mut state, &mut hypr), None);
        assert!(SessionTracker::closed_stack(&state).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn named_targets_keep_file_order_and_cap_oldest() {
        let dir = scratch("named");
        let mut state = state_at(&dir);
        let tracker = SessionTracker::new();
        for index in 0..(NAMED_TARGET_MAX + 2) {
            assert!(SessionTracker::set_named_target(
                &mut state,
                &format!("/note/{index}.md"),
                &format!("/out/{index}.md")
            ));
        }
        let pairs = state.named_pairs();
        assert_eq!(pairs.len(), NAMED_TARGET_MAX);
        assert_eq!(pairs[0].0, "/note/2.md");
        assert_eq!(
            SessionTracker::named_target_for(&state, "/note/2.md").as_deref(),
            Some("/out/2.md")
        );
        assert_eq!(SessionTracker::named_target_for(&state, "/note/1.md"), None);
        assert!(SessionTracker::set_named_target(
            &mut state,
            "/note/2.md",
            "/new.md"
        ));
        let pairs = state.named_pairs();
        assert_eq!(
            pairs.last().unwrap(),
            &("/note/2.md".to_string(), "/new.md".to_string())
        );
        assert!(tracker.debug_state() == "[]");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn clients_json_parses_hyprctl_shape_and_rejects_garbage() {
        let raw = r#"[{"address":"0xabc","class":"io.Astal.notes","title":"ideas","at":[10,20],"size":[250,250],"workspace":{"id":3},"floating":true}]"#;
        let clients = parse_clients_json(raw).unwrap();
        assert_eq!(clients.len(), 1);
        assert_eq!(clients[0].address, "0xabc");
        assert_eq!(clients[0].workspace.as_ref().unwrap().id, Some(3.0));
        assert!(clients[0].floating);
        assert!(parse_clients_json("not json").is_none());
        let minimal = parse_clients_json(r#"[{"address":"0x1"}]"#).unwrap();
        assert_eq!(minimal[0].title, "");
        assert!(minimal[0].workspace.is_none());
    }

    #[test]
    fn geometry_dispatch_strings_and_retry_after_float_rule() {
        let entry = OpenNoteEntry {
            path: "/tmp/a.md".into(),
            ws: 4.0,
            x: 1.0,
            y: 2.0,
            w: 250.0,
            h: 250.0,
        };
        assert_eq!(
            geometry_dispatches(&entry, "0x9"),
            [
                "hl.dsp.window.move({ workspace = 4, follow = false, window = 'address:0x9' })",
                "hl.dsp.window.resize({ x = 250, y = 250, window = 'address:0x9' })",
                "hl.dsp.window.move({ x = 1, y = 2, window = 'address:0x9' })",
            ]
        );
        let dir = scratch("retry");
        let mut state = state_at(&dir);
        let note = dir.join("retry.md");
        std::fs::write(&note, "x").unwrap();
        let path = note.to_string_lossy().into_owned();
        state.set_notes(&[OpenNoteEntry {
            path: path.clone(),
            ws: 1.0,
            x: 5.0,
            y: 6.0,
            w: 250.0,
            h: 250.0,
        }]);
        let mut tracker = SessionTracker::new();
        tracker.track_window(&path, "retry".into(), &mut state, 0);
        let mut hypr = FakeHypr::new(vec![client("0x1", "retry", false)]);
        for _ in 0..10 {
            assert!(
                tracker
                    .poll_once(&mut state, &mut hypr, 250, "notes")
                    .is_empty()
            );
        }
        assert!(hypr.dispatches.is_empty());
        let revealed = tracker.poll_once(&mut state, &mut hypr, 250, "notes");
        assert_eq!(revealed, vec![path.clone()]);
        assert_eq!(hypr.dispatches.len(), 3);
        assert!(tracker.is_applied(&path));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn address_matching_uses_exact_title_then_truncated_prefix_and_drops_vanished() {
        let dir = scratch("match");
        let mut state = state_at(&dir);
        let note = dir.join("match.md");
        std::fs::write(&note, "x").unwrap();
        let path = note.to_string_lossy().into_owned();
        let mut tracker = SessionTracker::new();
        tracker.track_window(&path, "short".into(), &mut state, 0);
        let mut hypr = FakeHypr::new(vec![HyprClient {
            address: "0x2".into(),
            class: "notes".into(),
            title: "other".into(),
            at: vec![1.0, 2.0],
            size: vec![250.0, 250.0],
            workspace: Some(HyprWorkspace { id: Some(1.0) }),
            floating: true,
        }]);
        tracker.poll_once(&mut state, &mut hypr, 250, "notes");
        assert_eq!(
            tracker.address_for(&path),
            None,
            "short titles skip prefix matching"
        );

        let other = dir.join("other.md");
        std::fs::write(&other, "x").unwrap();
        let other_path = other.to_string_lossy().into_owned();
        tracker.track_window(&other_path, "exact".into(), &mut state, 0);
        hypr.clients[0].title = "exact".into();
        tracker.poll_once(&mut state, &mut hypr, 500, "notes");
        assert_eq!(tracker.address_for(&other_path), Some("0x2"));
        let debug = tracker.debug_state();
        assert!(debug.contains("\"path\":\""));
        assert!(debug.contains("\"addr\":\"0x2\""));
        assert!(debug.contains("\"applied\":true"));

        let long = dir.join("long.md");
        std::fs::write(&long, "x").unwrap();
        let long_path = long.to_string_lossy().into_owned();
        tracker.track_window(
            &long_path,
            "long title truncated over sixteen".into(),
            &mut state,
            0,
        );
        hypr.clients.push(HyprClient {
            address: "0x3".into(),
            class: "notes".into(),
            title: "long title trunc".into(),
            at: vec![1.0, 2.0],
            size: vec![250.0, 250.0],
            workspace: Some(HyprWorkspace { id: Some(2.0) }),
            floating: true,
        });
        tracker.poll_once(&mut state, &mut hypr, 750, "notes");
        assert_eq!(tracker.address_for(&long_path), Some("0x3"));
        hypr.clients.clear();
        tracker.poll_once(&mut state, &mut hypr, 1000, "notes");
        assert_eq!(tracker.address_for(&long_path), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn legacy_closed_entries_load_as_objects_and_skip_missing_files() {
        let dir = scratch("legacy");
        let mut state = state_at(&dir);
        let path = state.path().to_path_buf();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"version":1,"closed":["/tmp/gone.md",{"path":"/tmp/also-gone.md","geometry":{"x":1,"y":2,"w":3,"h":4}}]}"#,
        )
        .unwrap();
        state.reload();
        let stack = SessionTracker::closed_stack(&state);
        assert_eq!(stack.len(), 2);
        assert_eq!(stack[0].path(), "/tmp/gone.md");
        assert!(stack[0].geometry().is_none());
        let mut tracker = SessionTracker::new();
        let mut hypr = FakeHypr::new(Vec::new());
        assert_eq!(tracker.reopen_last_closed(&mut state, &mut hypr), None);
        assert!(state.closed().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn restore_filters_missing_notes_registers_rules_and_drops_stale_entries() {
        let dir = scratch("restore");
        let mut state = state_at(&dir);
        let note = dir.join("note.md");
        std::fs::write(&note, "x").unwrap();
        let path = note.to_string_lossy().into_owned();
        state.set_notes(&[OpenNoteEntry {
            path: path.clone(),
            ws: 3.0,
            x: 1.0,
            y: 2.0,
            w: 3.0,
            h: 4.0,
        }]);
        let mut tracker = SessionTracker::new();
        let mut hypr = FakeHypr::new(Vec::new());
        let plan = tracker.restore_begin(&mut state, &mut hypr, true);
        assert_eq!(plan.entries.len(), 1);
        assert_eq!(hypr.eval.len(), 1);
        assert!(hypr.eval[0].contains("workspace = \"3 silent\""));
        assert!(tracker.is_restored());
        let again = tracker.restore_begin(&mut state, &mut hypr, true);
        assert!(again.entries.is_empty());
        let mut disabled = SessionTracker::new();
        assert!(
            disabled
                .restore_begin(&mut state, &mut hypr, false)
                .entries
                .is_empty()
        );
        assert!(disabled.is_restored());
        let _ = std::fs::remove_dir_all(dir);
    }
}
