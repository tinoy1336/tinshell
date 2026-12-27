//! Session tracking, geometry restore, closed-note stack and save targets.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Serialize;
use tinshell_app::session::{
    self as shared, PlacementConfig, PlacementContext, PlacementTracker, PlacementWindow,
};

use crate::state::{ClosedNote, NoteGeometry, NotesState, OpenNoteEntry};

pub(crate) use shared::run_bounded;
pub use shared::{CommandOutput, HyprClient, HyprWorkspace, HyprlandBridge, SystemHyprland};
pub use tinshell_app::session::{
    HYPR_COMMAND_TIMEOUT, POLL_MIN_MS, RESTORE_FAILSAFE_MS, STATE_WRITE_DEBOUNCE_MS, TRACK_POLL_MS,
};

/// Closed-note stack cap.
pub const CLOSED_STACK_MAX: usize = 20;
/// Remembered save-target cap.
pub const NAMED_TARGET_MAX: usize = 100;
/// Title a note window carries at map time: the basename without `.md`.
pub fn map_title(path: &str) -> String {
    let base = Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string());
    base.strip_suffix(".md").unwrap_or(&base).to_string()
}

/// Parse `hyprctl -j clients` output. Malformed input returns `None`.
pub fn parse_clients_json(raw: &str) -> Option<Vec<HyprClient>> {
    shared::parse_clients_json(raw)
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

/// Escape a title for the Lua window-rule string.
pub fn lua_escape(text: &str) -> String {
    shared::lua_escape(text)
}

fn shared_config() -> PlacementConfig {
    PlacementConfig::new("io.Astal.notes", "notes-restore")
}

/// Build one map-time window rule statement.
pub fn map_rule_code(seq: u64, placement: &MapPlacement) -> String {
    let mut geometry =
        shared::WindowGeometry::new(placement.x, placement.y, placement.w, placement.h);
    geometry.workspace_id = placement.ws;
    let window = PlacementWindow::new(placement.path.clone(), map_title(&placement.path), geometry);
    shared::map_rule_code(seq, &window, &shared_config())
}

/// Build the three geometry dispatch statements for one window address.
pub fn geometry_dispatches(entry: &OpenNoteEntry, address: &str) -> [String; 3] {
    shared::geometry_dispatches(&entry.to_geometry(), address)
}

/// Focus the workspace a reopened note was placed on.
pub fn workspace_focus_dispatch(workspace: f64) -> String {
    let number = if workspace.is_finite() && workspace.fract() == 0.0 {
        format!("{}", workspace as i64)
    } else {
        format!("{workspace}")
    };
    format!("hl.dsp.focus({{ workspace = {number} }})")
}

/// Live open-note session entries keyed by path.
#[derive(Debug, Clone, Default)]
pub struct SessionTracker {
    placement: PlacementTracker,
    entries: BTreeMap<String, OpenNoteEntry>,
    /// Resolved placement for a reopened note, consumed when its window tracks.
    pending_placements: BTreeMap<String, shared::WindowGeometry>,
    entry_order: Vec<String>,
    active: Option<String>,
    context: PlacementContext,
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
        Self {
            placement: PlacementTracker::new(shared_config()),
            ..Self::default()
        }
    }

    pub fn set_app_id(&mut self, app_id: &str) {
        self.placement
            .set_config(PlacementConfig::new(app_id, "notes-restore"));
    }

    pub fn set_context(&mut self, context: PlacementContext) {
        self.context = context;
    }

    pub fn set_active(&mut self, path: Option<&str>) {
        self.active = path.map(str::to_string);
    }

    pub fn active(&self) -> Option<&str> {
        self.active.as_deref()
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
        self.placement.is_empty() && self.entries.is_empty()
    }

    pub fn is_tracked(&self, path: &str) -> bool {
        self.placement.is_tracked(path)
    }

    pub fn tracked_paths(&self) -> Vec<String> {
        self.placement.tracked_keys()
    }

    pub fn address_for(&self, path: &str) -> Option<&str> {
        self.placement.address_for(path)
    }

    pub fn is_applied(&self, path: &str) -> bool {
        self.placement.is_applied(path)
    }

    /// True when the note window at `path` is the sole tiled window in its
    /// workspace and paints square card corners.
    pub fn is_sole_tiled(&self, path: &str) -> bool {
        self.placement.is_sole_tiled(path)
    }

    pub fn entry_for(&self, path: &str) -> Option<&OpenNoteEntry> {
        self.entries.get(path)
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

    pub fn is_restored(&self) -> bool {
        self.placement.is_restored()
    }

    pub fn rule_seq(&self) -> u64 {
        self.placement.rule_seq()
    }

    /// Track one metadata entry without filesystem or compositor side effects.
    pub fn track(&mut self, entry: OpenNoteEntry) {
        if !self.entries.contains_key(&entry.path) {
            self.entry_order.push(entry.path.clone());
        }
        self.placement
            .set_geometry(entry.path.clone(), entry.to_geometry());
        self.entries.insert(entry.path.clone(), entry);
    }

    /// Drop one metadata entry without filesystem side effects.
    pub fn untrack(&mut self, path: &str) -> Option<OpenNoteEntry> {
        self.entry_order.retain(|candidate| candidate != path);
        self.placement.untrack_entry(path);
        self.entries.remove(path)
    }

    /// Clear all session state without persisting or sampling geometry.
    pub fn reset(&mut self) {
        self.placement.reset();
        self.entries.clear();
        self.pending_placements.clear();
        self.entry_order.clear();
        self.active = None;
    }

    /// Snapshot per-window view state into the session entry.
    pub fn set_view(
        &mut self,
        path: &str,
        cursor: usize,
        selection: Option<(usize, usize)>,
        scroll_offset: f64,
    ) {
        if let Some(entry) = self.entries.get_mut(path) {
            entry.cursor = Some(cursor);
            entry.selection = selection;
            entry.scroll_offset = Some(scroll_offset.max(0.0));
        }
    }

    fn sync_entries_from_placement(&mut self) {
        let placement_entries = self.placement.entries();
        let mut entries = BTreeMap::new();
        let mut order = Vec::new();
        for (key, geometry) in placement_entries {
            let mut entry = self.entries.remove(&key).unwrap_or_else(|| {
                OpenNoteEntry::new(
                    key.clone(),
                    geometry.workspace_id.unwrap_or(1.0),
                    geometry.x,
                    geometry.y,
                    geometry.w,
                    geometry.h,
                )
            });
            entry.apply_geometry(&geometry);
            fill_output_identity(&mut entry, &self.context);
            order.push(key.clone());
            entries.insert(key, entry);
        }
        self.entries = entries;
        self.entry_order = order;
    }

    /// Track a live note window and adopt any persisted entry for its path.
    pub fn track_window(&mut self, path: &str, title: String, state: &mut NotesState, now_ms: u64) {
        let saved = state.notes().into_iter().find(|entry| entry.path == path);
        if let Some(pending) = self.pending_placements.remove(path) {
            self.placement.set_geometry(path.to_string(), pending);
        } else if let Some(saved) = saved.as_ref() {
            if !self.entries.contains_key(path) {
                self.entry_order.push(path.to_string());
                self.entries.insert(path.to_string(), saved.clone());
            }
            self.placement
                .set_geometry(path.to_string(), saved.to_geometry());
        }
        self.placement.track_window(
            path,
            title,
            saved.as_ref().map(|entry| entry.to_geometry()),
            now_ms,
        );
        if self.active.is_none() {
            self.active = Some(path.to_string());
        }
    }

    /// Update the tracked title used for address matching.
    pub fn update_title(&mut self, path: &str, title: &str) {
        self.placement.update_title(path, title);
    }

    /// Drop a tracked note after sampling its final geometry synchronously.
    pub fn untrack_window(
        &mut self,
        path: &str,
        state: &mut NotesState,
        hypr: &mut dyn HyprlandBridge,
        _now_ms: u64,
    ) -> Option<OpenNoteEntry> {
        let geometry = self.placement.untrack_window(path, hypr);
        let mut removed = self.entries.remove(path);
        if let Some(entry) = removed.as_mut() {
            if let Some(geometry) = geometry.as_ref() {
                entry.apply_geometry(geometry);
            }
            fill_output_identity(entry, &self.context);
        }
        self.pending_placements.remove(path);
        self.entry_order.retain(|candidate| candidate != path);
        if self.active.as_deref() == Some(path) {
            self.active = None;
        }
        self.write_state_now(state);
        removed
    }

    /// Flush final geometry and the state file synchronously.
    pub fn flush(&mut self, state: &mut NotesState, hypr: &mut dyn HyprlandBridge) {
        self.placement.flush(hypr);
        self.sync_entries_from_placement();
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
            geometry: entry.map(|entry| NoteGeometry::from_window_geometry(&entry.to_geometry())),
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
                let geometry = geometry.to_window_geometry();
                let mut context = self.context.clone();
                context.populate_from_hypr(hypr);
                let context = Self::with_saved_workspaces(context, std::slice::from_ref(&geometry));
                let resolved = shared::resolve_placement(&geometry, &context);
                let seq = self.placement.next_rule_seq();
                let config = self.placement.config().clone();
                let workspace = resolved.geometry.workspace_id;
                let window =
                    PlacementWindow::new(path.clone(), map_title(&path), resolved.geometry.clone());
                let name = shared::unique_restore_rule_name(&config.rule_prefix, seq);
                let code = shared::map_rule_code_named(&name, &window, &config);
                let _ = hypr.eval(&code);
                if let Some(workspace) = workspace {
                    let _ = hypr.dispatch(&workspace_focus_dispatch(workspace));
                }
                self.pending_placements
                    .insert(path.clone(), resolved.geometry);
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
        if self.placement.is_restored() {
            return RestorePlan::default();
        }
        state.reload();
        if !session_enabled {
            let plan = self
                .placement
                .restore_begin(Vec::new(), false, hypr, &self.context);
            let _ = plan;
            return RestorePlan::default();
        }
        let notes = state.notes();
        let existing: Vec<OpenNoteEntry> = notes
            .iter()
            .filter(|entry| shared::path_exists(&entry.path))
            .cloned()
            .collect();
        if existing.is_empty() {
            if !notes.is_empty() {
                self.entries.clear();
                self.entry_order.clear();
                self.placement.reset();
                state.set_notes(&[]);
            }
            let _ = self
                .placement
                .restore_begin(Vec::new(), true, hypr, &self.context);
            return RestorePlan::default();
        }
        self.entries.clear();
        self.pending_placements.clear();
        self.entry_order.clear();
        for entry in &existing {
            self.entries.insert(entry.path.clone(), entry.clone());
            self.entry_order.push(entry.path.clone());
        }
        self.active = state.active().filter(|key| self.entries.contains_key(key));
        let geometries: Vec<shared::WindowGeometry> =
            existing.iter().map(|entry| entry.to_geometry()).collect();
        let saved: Vec<PlacementWindow> = existing
            .iter()
            .map(|entry| {
                PlacementWindow::new(
                    entry.path.clone(),
                    map_title(&entry.path),
                    entry.to_geometry(),
                )
            })
            .collect();
        let mut context = self.context.clone();
        context.populate_from_hypr(hypr);
        let context = Self::with_saved_workspaces(context, &geometries);
        let _ = self.placement.restore_begin(saved, true, hypr, &context);
        RestorePlan { entries: existing }
    }

    /// Declare saved workspaces missing from the compositor so each note keeps
    /// its own workspace instead of clamping to the active one.
    fn with_saved_workspaces(
        mut context: PlacementContext,
        geometries: &[shared::WindowGeometry],
    ) -> PlacementContext {
        for geometry in geometries {
            let Some(id) = geometry.workspace_id.filter(|id| id.is_finite()) else {
                continue;
            };
            let Some(name) = geometry
                .workspace_name
                .as_deref()
                .filter(|name| !name.is_empty())
            else {
                continue;
            };
            let known = context.workspaces.iter().any(|workspace| {
                (workspace.id - id).abs() < f64::EPSILON || workspace.name.as_deref() == Some(name)
            });
            if !known {
                context.workspaces.push(shared::PlacementWorkspace {
                    id,
                    name: Some(name.to_string()),
                });
            }
        }
        context
    }

    /// Arm the post-restore poll cadence and failsafe reveal deadline.
    pub fn restore_started(&mut self, now_ms: u64, poll_ms: u64) {
        self.placement.restore_started(now_ms, poll_ms);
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
        self.set_app_id(app_id);
        let tick = self.placement.tick(now_ms, hypr, poll_ms, &self.context);
        self.sync_entries_from_placement();
        if tick.dirty {
            self.write_state_now(state);
        }
        SessionTick {
            revealed: tick.revealed,
        }
    }

    fn write_state_now(&mut self, state: &mut NotesState) {
        self.sync_entries_from_placement();
        let notes = self.entries();
        state.set_notes(&notes);
        let active = self.active.clone();
        state.set_active(active.as_deref());
    }

    /// Sample addresses and geometry, then apply saved placement once per note.
    pub fn poll_once(
        &mut self,
        _state: &mut NotesState,
        hypr: &mut dyn HyprlandBridge,
        now_ms: u64,
        app_id: &str,
    ) -> Vec<String> {
        self.set_app_id(app_id);
        let revealed = self.placement.poll_once(hypr, now_ms, &self.context);
        self.sync_entries_from_placement();
        revealed
    }

    /// Debug JSON for the `notes session` command.
    pub fn debug_state(&self) -> String {
        #[derive(Serialize)]
        struct DebugEntry<'a> {
            path: String,
            addr: Option<&'a str>,
            applied: bool,
            entry: Option<&'a OpenNoteEntry>,
        }
        let paths = self.tracked_paths();
        let items: Vec<DebugEntry<'_>> = paths
            .iter()
            .map(|path| DebugEntry {
                path: path.clone(),
                addr: self.address_for(path),
                applied: self.is_applied(path),
                entry: self.entries.get(path),
            })
            .collect();
        serde_json::to_string(&items).unwrap_or_else(|_| "[]".to_string())
    }
}

fn fill_output_identity(entry: &mut OpenNoteEntry, context: &PlacementContext) {
    let geometry = entry.to_geometry();
    let output = context
        .outputs
        .iter()
        .find(|output| output.center_inside(&geometry))
        .or_else(|| {
            context
                .outputs
                .iter()
                .find(|output| output.contains(&geometry))
        });
    let Some(output) = output else {
        return;
    };
    if output.name.is_some() {
        entry.output_name = output.name.clone();
    }
    if output.description.is_some() {
        entry.output_description = output.description.clone();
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
        workspaces: Vec<shared::PlacementWorkspace>,
        active_workspace: Option<f64>,
        monitors: Vec<shared::PlacementOutput>,
    }

    impl FakeHypr {
        fn new(clients: Vec<HyprClient>) -> Self {
            Self {
                clients,
                eval: Vec::new(),
                dispatches: Vec::new(),
                fail_clients: false,
                workspaces: Vec::new(),
                active_workspace: None,
                monitors: Vec::new(),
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

        fn workspaces(&mut self) -> Result<Vec<shared::PlacementWorkspace>, String> {
            Ok(self.workspaces.clone())
        }

        fn active_workspace(&mut self) -> Result<Option<f64>, String> {
            Ok(self.active_workspace)
        }

        fn monitors(&mut self) -> Result<Vec<shared::PlacementOutput>, String> {
            Ok(self.monitors.clone())
        }
    }

    fn output(
        name: &str,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        primary: bool,
    ) -> shared::PlacementOutput {
        shared::PlacementOutput {
            name: Some(name.to_string()),
            description: Some(name.to_string()),
            x,
            y,
            w,
            h,
            primary,
        }
    }

    fn workspace(id: f64, name: &str) -> shared::PlacementWorkspace {
        shared::PlacementWorkspace {
            id,
            name: Some(name.to_string()),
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
            workspace: Some(HyprWorkspace {
                id: Some(2.0),
                name: None,
            }),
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
            ..OpenNoteEntry::default()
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
            "hl.window_rule({ name = \"notes-restore-0\", match = { class = \"^io\\\\.Astal\\\\.notes$\", title = \"^a\\\\.b \\\\(note\\\\)$\" }, float = true, move = { 10, 20 }, size = { 250, 250 } })"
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
            ..OpenNoteEntry::default()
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
            ..OpenNoteEntry::default()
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
                h: 4.0,
                ws: Some(1.0),
                workspace_name: Some("1".into()),
                ..NoteGeometry::default()
            })
        );
        let mut hypr = FakeHypr::new(Vec::new());
        let reopened = tracker.reopen_last_closed(&mut state, &mut hypr);
        assert_eq!(reopened.as_deref(), Some(b_path.as_str()));
        assert!(hypr.eval.is_empty());
        assert!(hypr.dispatches.is_empty());
        assert_eq!(SessionTracker::closed_stack(&state).len(), 1);
        let reopened = tracker.reopen_last_closed(&mut state, &mut hypr);
        assert_eq!(reopened.as_deref(), Some(a_path.as_str()));
        assert_eq!(hypr.eval.len(), 1);
        assert!(
            hypr.eval[0].contains("workspace = \"1 silent\", move = { 1, 2 }, size = { 3, 4 }")
        );
        assert_eq!(hypr.dispatches, vec!["hl.dsp.focus({ workspace = 1 })"]);
        std::fs::remove_file(&a).unwrap();
        std::fs::remove_file(&b).unwrap();
        assert!(tracker.record_closed(&a_path, None, &mut state));
        assert!(tracker.record_closed(&b_path, None, &mut state));
        assert_eq!(tracker.reopen_last_closed(&mut state, &mut hypr), None);
        assert!(SessionTracker::closed_stack(&state).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reopen_closed_note_places_on_saved_workspace_and_focuses_it() {
        let dir = scratch("reopen-workspace");
        let mut state = state_at(&dir);
        let note = dir.join("saved.md");
        std::fs::write(&note, "x").unwrap();
        let path = note.to_string_lossy().into_owned();
        let mut tracker = SessionTracker::new();
        let entry = OpenNoteEntry {
            path: path.clone(),
            ws: 4.0,
            x: 200.0,
            y: 100.0,
            w: 300.0,
            h: 200.0,
            workspace_name: Some("4".into()),
            output_name: Some("eDP-1".into()),
            ..OpenNoteEntry::default()
        };
        assert!(tracker.record_closed(&path, Some(&entry), &mut state));
        let mut hypr = FakeHypr::new(Vec::new());
        hypr.workspaces = vec![workspace(1.0, "1"), workspace(4.0, "4")];
        hypr.active_workspace = Some(1.0);
        hypr.monitors = vec![output("eDP-1", 0.0, 0.0, 1000.0, 800.0, true)];
        assert_eq!(
            tracker.reopen_last_closed(&mut state, &mut hypr).as_deref(),
            Some(path.as_str())
        );
        assert_eq!(hypr.eval.len(), 1);
        assert!(
            hypr.eval[0]
                .contains("workspace = \"4 silent\", move = { 200, 100 }, size = { 300, 200 }")
        );
        assert_eq!(hypr.dispatches, vec!["hl.dsp.focus({ workspace = 4 })"]);
        let mut client = client("0xc", "saved", true);
        client.workspace = Some(HyprWorkspace {
            id: Some(4.0),
            name: Some("4".into()),
        });
        hypr.clients.push(client);
        hypr.dispatches.clear();
        tracker.track_window(&path, "saved".into(), &mut state, 0);
        assert_eq!(
            tracker.poll_once(&mut state, &mut hypr, 250, "notes"),
            vec![path.clone()]
        );
        assert!(
            hypr.dispatches.contains(
                &"hl.dsp.window.move({ workspace = 4, follow = false, window = 'address:0xc' })"
                    .to_string()
            )
        );
        assert!(
            !hypr
                .dispatches
                .iter()
                .any(|statement| statement.contains("workspace = 1"))
        );
        assert_eq!(tracker.get(&path).unwrap().ws, 4.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reopen_closed_note_keeps_missing_named_workspace_and_clamps_output() {
        let dir = scratch("reopen-missing-named");
        let mut state = state_at(&dir);
        let note = dir.join("clamped.md");
        std::fs::write(&note, "x").unwrap();
        let path = note.to_string_lossy().into_owned();
        let mut tracker = SessionTracker::new();
        let entry = OpenNoteEntry {
            path: path.clone(),
            ws: 9.0,
            x: 3000.0,
            y: 100.0,
            w: 300.0,
            h: 200.0,
            workspace_name: Some("gone".into()),
            output_name: Some("HDMI-A-9".into()),
            ..OpenNoteEntry::default()
        };
        assert!(tracker.record_closed(&path, Some(&entry), &mut state));
        let mut hypr = FakeHypr::new(Vec::new());
        hypr.workspaces = vec![workspace(1.0, "1")];
        hypr.active_workspace = Some(1.0);
        hypr.monitors = vec![output("eDP-1", 0.0, 0.0, 1000.0, 800.0, true)];
        assert_eq!(
            tracker.reopen_last_closed(&mut state, &mut hypr).as_deref(),
            Some(path.as_str())
        );
        assert_eq!(hypr.eval.len(), 1);
        assert!(
            hypr.eval[0]
                .contains("workspace = \"9 silent\", move = { 700, 100 }, size = { 300, 200 }")
        );
        assert!(
            !hypr.eval[0].contains("workspace = \"1 silent\""),
            "a missing named workspace must not move the note to the active workspace"
        );
        assert_eq!(hypr.dispatches, vec!["hl.dsp.focus({ workspace = 9 })"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reopen_keeps_existing_notes_on_their_own_workspaces() {
        let dir = scratch("reopen-existing");
        let mut state = state_at(&dir);
        let a = dir.join("a.md");
        let b = dir.join("b.md");
        let c = dir.join("c.md");
        for note in [&a, &b, &c] {
            std::fs::write(note, "x").unwrap();
        }
        let a_path = a.to_string_lossy().into_owned();
        let b_path = b.to_string_lossy().into_owned();
        let c_path = c.to_string_lossy().into_owned();
        let mut a_entry = OpenNoteEntry::new(a_path.clone(), 2.0, 40.0, 60.0, 300.0, 200.0);
        a_entry.workspace_name = Some("2".into());
        a_entry.output_name = Some("eDP-1".into());
        let mut b_entry = OpenNoteEntry::new(b_path.clone(), 5.0, 400.0, 300.0, 300.0, 200.0);
        b_entry.workspace_name = Some("5".into());
        b_entry.output_name = Some("eDP-1".into());
        state.set_notes(&[a_entry, b_entry]);
        let mut tracker = SessionTracker::new();
        let mut client_a = client("0xa", "a", true);
        client_a.workspace = Some(HyprWorkspace {
            id: Some(2.0),
            name: Some("2".into()),
        });
        let mut client_b = client("0xb", "b", true);
        client_b.workspace = Some(HyprWorkspace {
            id: Some(5.0),
            name: Some("5".into()),
        });
        let mut hypr = FakeHypr::new(vec![client_a, client_b]);
        hypr.workspaces = vec![workspace(2.0, "2"), workspace(5.0, "5")];
        hypr.active_workspace = Some(1.0);
        hypr.monitors = vec![output("eDP-1", 0.0, 0.0, 1000.0, 800.0, true)];
        tracker.track_window(&a_path, "a".into(), &mut state, 0);
        tracker.track_window(&b_path, "b".into(), &mut state, 0);
        assert_eq!(
            tracker.poll_once(&mut state, &mut hypr, 250, "notes"),
            vec![a_path.clone(), b_path.clone()]
        );
        hypr.dispatches.clear();
        hypr.eval.clear();
        let mut c_entry = OpenNoteEntry::new(c_path.clone(), 4.0, 40.0, 420.0, 300.0, 200.0);
        c_entry.workspace_name = Some("4".into());
        c_entry.output_name = Some("eDP-1".into());
        assert!(tracker.record_closed(&c_path, Some(&c_entry), &mut state));
        let mut client_c = client("0xc", "c", true);
        client_c.workspace = Some(HyprWorkspace {
            id: Some(4.0),
            name: Some("4".into()),
        });
        hypr.clients.push(client_c);
        assert_eq!(
            tracker.reopen_last_closed(&mut state, &mut hypr).as_deref(),
            Some(c_path.as_str())
        );
        assert_eq!(hypr.eval.len(), 1);
        assert!(hypr.eval[0].contains("workspace = \"4 silent\""));
        assert_eq!(hypr.dispatches, vec!["hl.dsp.focus({ workspace = 4 })"]);
        hypr.dispatches.clear();
        tracker.track_window(&c_path, "c".into(), &mut state, 0);
        assert_eq!(
            tracker.poll_once(&mut state, &mut hypr, 500, "notes"),
            vec![c_path.clone()]
        );
        assert!(
            hypr.dispatches.contains(
                &"hl.dsp.window.move({ workspace = 4, follow = false, window = 'address:0xc' })"
                    .to_string()
            )
        );
        assert!(
            !hypr.dispatches.iter().any(|statement| {
                statement.contains("workspace = 1")
                    || statement.contains("address:0xa")
                    || statement.contains("address:0xb")
            }),
            "reopening must not move existing notes or clamp the reopened note to the active workspace"
        );
        assert_eq!(tracker.get(&a_path).unwrap().ws, 2.0);
        assert_eq!(tracker.get(&b_path).unwrap().ws, 5.0);
        assert_eq!(tracker.get(&c_path).unwrap().ws, 4.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn closed_note_records_sampled_output_identity() {
        let dir = scratch("closed-output");
        let mut state = state_at(&dir);
        let note = dir.join("output.md");
        std::fs::write(&note, "x").unwrap();
        let path = note.to_string_lossy().into_owned();
        let mut tracker = SessionTracker::new();
        tracker.set_context(PlacementContext {
            outputs: vec![output("eDP-1", 0.0, 0.0, 1000.0, 800.0, true)],
            ..PlacementContext::default()
        });
        tracker.track_window(&path, "output".into(), &mut state, 0);
        let mut hypr = FakeHypr::new(vec![client("0xd", "output", true)]);
        assert_eq!(
            tracker.poll_once(&mut state, &mut hypr, 250, "notes"),
            vec![path.clone()]
        );
        let removed = tracker
            .untrack_window(&path, &mut state, &mut hypr, 500)
            .unwrap();
        assert_eq!(removed.output_name.as_deref(), Some("eDP-1"));
        assert_eq!(removed.output_description.as_deref(), Some("eDP-1"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reopen_closed_note_keeps_empty_numeric_workspace_and_focuses_it() {
        let dir = scratch("reopen-empty-numeric");
        let mut state = state_at(&dir);
        let note = dir.join("numeric.md");
        std::fs::write(&note, "x").unwrap();
        let path = note.to_string_lossy().into_owned();
        let mut tracker = SessionTracker::new();
        let entry = OpenNoteEntry {
            path: path.clone(),
            ws: 4.0,
            x: 40.0,
            y: 60.0,
            w: 300.0,
            h: 200.0,
            workspace_name: Some("4".into()),
            ..OpenNoteEntry::default()
        };
        assert!(tracker.record_closed(&path, Some(&entry), &mut state));
        let mut hypr = FakeHypr::new(Vec::new());
        hypr.workspaces = vec![workspace(1.0, "1")];
        hypr.active_workspace = Some(1.0);
        hypr.monitors = vec![output("eDP-1", 0.0, 0.0, 1000.0, 800.0, true)];
        assert_eq!(
            tracker.reopen_last_closed(&mut state, &mut hypr).as_deref(),
            Some(path.as_str())
        );
        assert!(
            hypr.eval[0]
                .contains("workspace = \"4 silent\", move = { 40, 60 }, size = { 300, 200 }")
        );
        assert_eq!(hypr.dispatches, vec!["hl.dsp.focus({ workspace = 4 })"]);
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
            ..OpenNoteEntry::default()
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
            ..OpenNoteEntry::default()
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
            workspace: Some(HyprWorkspace {
                id: Some(1.0),
                name: None,
            }),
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
            workspace: Some(HyprWorkspace {
                id: Some(2.0),
                name: None,
            }),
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
            ..OpenNoteEntry::default()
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

    #[test]
    fn restore_places_two_notes_on_different_workspaces_with_unique_rules() {
        let dir = scratch("restore-two-workspaces");
        let mut state = state_at(&dir);
        let first = dir.join("first.md");
        let second = dir.join("second.md");
        std::fs::write(&first, "a").unwrap();
        std::fs::write(&second, "b").unwrap();
        let first_path = first.to_string_lossy().into_owned();
        let second_path = second.to_string_lossy().into_owned();
        let mut entry_a = OpenNoteEntry::new(first_path.clone(), 2.0, 40.0, 60.0, 300.0, 200.0);
        entry_a.cursor = Some(3);
        let mut entry_b = OpenNoteEntry::new(second_path.clone(), 5.0, 700.0, 420.0, 400.0, 250.0);
        entry_b.scroll_offset = Some(24.0);
        state.set_notes(&[entry_a, entry_b]);
        let mut tracker = SessionTracker::new();
        let mut hypr = FakeHypr::new(Vec::new());
        let plan = tracker.restore_begin(&mut state, &mut hypr, true);
        assert_eq!(plan.entries.len(), 2);
        assert_eq!(hypr.eval.len(), 2);
        assert_ne!(hypr.eval[0], hypr.eval[1]);
        assert!(hypr.eval[0].contains("name = \"notes-restore-0-"));
        assert!(hypr.eval[1].contains("name = \"notes-restore-1-"));
        assert!(
            hypr.eval[0]
                .contains("match = { class = \"^io\\\\.Astal\\\\.notes$\", title = \"^first$\" }")
        );
        assert!(
            hypr.eval[0]
                .contains("workspace = \"2 silent\", move = { 40, 60 }, size = { 300, 200 }")
        );
        assert!(hypr.eval[1].contains("title = \"^second$\""));
        assert!(
            hypr.eval[1]
                .contains("workspace = \"5 silent\", move = { 700, 420 }, size = { 400, 250 }")
        );

        tracker.track_window(&first_path, "first".into(), &mut state, 0);
        tracker.track_window(&second_path, "second".into(), &mut state, 0);
        let mut clients = vec![client("0x1", "first", true), client("0x2", "second", true)];
        clients[0].workspace = Some(HyprWorkspace {
            id: Some(2.0),
            name: Some("2".into()),
        });
        clients[1].workspace = Some(HyprWorkspace {
            id: Some(5.0),
            name: Some("5".into()),
        });
        let mut live = FakeHypr::new(clients);
        let revealed = tracker.poll_once(&mut state, &mut live, 250, "notes");
        assert_eq!(revealed, vec![first_path.clone(), second_path.clone()]);
        assert_eq!(tracker.address_for(&first_path), Some("0x1"));
        assert_eq!(tracker.address_for(&second_path), Some("0x2"));
        assert_eq!(live.dispatches.len(), 6);
        assert!(
            !live
                .dispatches
                .iter()
                .any(|statement| statement.contains("focus"))
        );
        assert!(
            live.dispatches.contains(
                &"hl.dsp.window.move({ workspace = 2, follow = false, window = 'address:0x1' })"
                    .to_string()
            )
        );
        assert!(live.dispatches.contains(
            &"hl.dsp.window.resize({ x = 300, y = 200, window = 'address:0x1' })".to_string()
        ));
        assert!(live.dispatches.contains(
            &"hl.dsp.window.move({ x = 40, y = 60, window = 'address:0x1' })".to_string()
        ));
        assert!(
            live.dispatches.contains(
                &"hl.dsp.window.move({ workspace = 5, follow = false, window = 'address:0x2' })"
                    .to_string()
            )
        );
        assert!(live.dispatches.contains(
            &"hl.dsp.window.resize({ x = 400, y = 250, window = 'address:0x2' })".to_string()
        ));
        assert!(live.dispatches.contains(
            &"hl.dsp.window.move({ x = 700, y = 420, window = 'address:0x2' })".to_string()
        ));
        assert_eq!(tracker.get(&first_path).unwrap().cursor, Some(3));
        assert_eq!(tracker.get(&second_path).unwrap().scroll_offset, Some(24.0));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn restore_keeps_missing_named_workspaces_on_their_own_workspaces_without_focus() {
        let dir = scratch("restore-missing-named");
        let mut state = state_at(&dir);
        let alpha = dir.join("alpha.md");
        let beta = dir.join("beta.md");
        std::fs::write(&alpha, "a").unwrap();
        std::fs::write(&beta, "b").unwrap();
        let alpha_path = alpha.to_string_lossy().into_owned();
        let beta_path = beta.to_string_lossy().into_owned();
        let mut entry_a = OpenNoteEntry::new(alpha_path.clone(), 7.0, 40.0, 60.0, 300.0, 200.0);
        entry_a.workspace_name = Some("alpha".into());
        let mut entry_b = OpenNoteEntry::new(beta_path.clone(), 8.0, 400.0, 300.0, 300.0, 200.0);
        entry_b.workspace_name = Some("beta".into());
        state.set_notes(&[entry_a, entry_b]);
        let mut tracker = SessionTracker::new();
        let mut hypr = FakeHypr::new(Vec::new());
        hypr.workspaces = vec![workspace(1.0, "1")];
        hypr.active_workspace = Some(1.0);
        hypr.monitors = vec![output("eDP-1", 0.0, 0.0, 1000.0, 800.0, true)];
        let plan = tracker.restore_begin(&mut state, &mut hypr, true);
        assert_eq!(plan.entries.len(), 2);
        assert_eq!(hypr.eval.len(), 2);
        assert!(hypr.eval[0].contains("workspace = \"7 silent\""));
        assert!(hypr.eval[1].contains("workspace = \"8 silent\""));
        assert!(
            !hypr
                .eval
                .iter()
                .any(|code| code.contains("workspace = \"1 silent\"")),
            "restored notes with missing named workspaces must not all clamp to the active workspace"
        );
        assert!(
            hypr.dispatches.is_empty(),
            "session restore must not switch workspace focus"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
