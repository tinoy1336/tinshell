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
#[path = "session_tests.rs"]
mod tests;
