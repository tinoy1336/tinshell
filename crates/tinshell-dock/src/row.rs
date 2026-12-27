//! Dock row coordinator: visibility, offset slots, overflow reveal and move mode.

use std::collections::{BTreeMap, BTreeSet};

use crate::config::DockConfig;
use crate::layout::{
    Axis, DockGeometry, POSITIONS, RowAlign, disc_origin, dock_geometry, overflow_caret_angles,
    row_offsets, window_dims,
};
use crate::state::OverflowMode;

/// Applets the overflow dial reads in auto and hide modes.
pub const DIAL_APPLETS: [&str; 3] = ["battery", "volume", "brightness"];

const EASE_OUT_CUBIC: u8 = 1;
const EASE_CUBIC_IN: u8 = 2;

fn ease_by(kind: u8, t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    match kind {
        EASE_OUT_CUBIC => 1.0 - (1.0 - t).powi(3),
        EASE_CUBIC_IN => t * t * t,
        _ => {
            if t < 0.5 {
                2.0 * t * t
            } else {
                1.0 - (-2.0 * t + 2.0).powi(2) / 2.0
            }
        }
    }
}

/// One displayed row entry including the dock-local overflow control.
#[derive(Debug, Clone, PartialEq)]
pub struct RowEntry {
    pub name: String,
    pub slot: f64,
    pub hidden: bool,
    pub suppressed: bool,
    pub panel_open: bool,
    pub panel_oh: f64,
    pub region_oh: f64,
    pub appear: f64,
}

/// Result requested by a row timer expiry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowAction {
    None,
    Collapse,
    SettleBand,
    RebuildDock,
    ExitMoveMode,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct EntryAnim {
    from_slot: f64,
    to_slot: f64,
    from_appear: f64,
    to_appear: f64,
    start_ms: f64,
    slot_dur_ms: f64,
    appear_dur_ms: f64,
    slot_ease: u8,
    appear_ease: u8,
    unhide_at_start: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct PendingAppear {
    slot: f64,
    start_ms: f64,
    dur_ms: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct CaretAnim {
    from: f64,
    to: f64,
    start_ms: f64,
    dur_ms: f64,
    reverse: bool,
}

/// Per-monitor dock row state.
pub struct DockRow {
    config: DockConfig,
    geometry: DockGeometry,
    screen_w: f64,
    screen_h: f64,
    applets: Vec<String>,
    entries: Vec<RowEntry>,
    auto_hidden: BTreeMap<String, bool>,
    deactivated: BTreeSet<String>,
    panel_open: BTreeSet<String>,
    cursor_inside: BTreeSet<String>,
    pending_hide: BTreeSet<String>,
    pending_visible: BTreeSet<String>,
    pending_appear: BTreeMap<String, PendingAppear>,
    revealed_entries: BTreeSet<String>,
    mode: OverflowMode,
    revealed: bool,
    revealing: bool,
    overflow_panel_open: bool,
    collapse_deadline_ms: Option<f64>,
    settle_after_anim: bool,
    last_now_ms: f64,
    laid_out: bool,
    move_mode: bool,
    move_dragging: bool,
    move_drag_from_touch: bool,
    move_drag_last_x: f64,
    move_drag_last_y: f64,
    move_drag_base_x: f64,
    move_drag_base_y: f64,
    move_x: f64,
    move_y: f64,
    fly_from: Option<(f64, f64)>,
    fly_to: Option<(f64, f64)>,
    fly_start_ms: f64,
    fly_dur_ms: f64,
    move_snap_pos: Option<String>,
    move_exit_deadline_ms: Option<f64>,
    dock_visible: bool,
    ghosted: bool,
    caret_angles: (f64, f64),
    overflow_rot: f64,
    attention: BTreeMap<String, bool>,
    entry_anims: BTreeMap<String, EntryAnim>,
    caret_anim: Option<CaretAnim>,
}

impl DockRow {
    pub fn new(
        config: DockConfig,
        position: &str,
        mode: OverflowMode,
        screen_w: f64,
        screen_h: f64,
    ) -> Self {
        let applets: Vec<String> = config
            .applets
            .iter()
            .filter(|name| tinshell_applets::from_key(name).is_some())
            .cloned()
            .collect();
        Self::with_applets(config, applets, position, mode, screen_w, screen_h)
    }

    pub fn with_applets(
        config: DockConfig,
        applets: Vec<String>,
        position: &str,
        mode: OverflowMode,
        screen_w: f64,
        screen_h: f64,
    ) -> Self {
        let geometry = dock_geometry(position, &config.layout);
        let caret_angles = overflow_caret_angles(&geometry);
        let icon_size = config.layout.icon_size;
        let mut entries: Vec<RowEntry> = applets
            .iter()
            .map(|name| RowEntry {
                name: name.clone(),
                slot: 0.0,
                hidden: false,
                suppressed: false,
                panel_open: false,
                panel_oh: icon_size,
                region_oh: icon_size,
                appear: 1.0,
            })
            .collect();
        entries.push(RowEntry {
            name: "overflow".to_string(),
            slot: 0.0,
            hidden: false,
            suppressed: false,
            panel_open: false,
            panel_oh: icon_size,
            region_oh: icon_size,
            appear: 1.0,
        });
        Self {
            config,
            geometry,
            screen_w,
            screen_h,
            applets,
            entries,
            auto_hidden: BTreeMap::new(),
            deactivated: BTreeSet::new(),
            panel_open: BTreeSet::new(),
            cursor_inside: BTreeSet::new(),
            pending_hide: BTreeSet::new(),
            pending_visible: BTreeSet::new(),
            pending_appear: BTreeMap::new(),
            revealed_entries: BTreeSet::new(),
            mode,
            revealed: false,
            revealing: false,
            overflow_panel_open: false,
            collapse_deadline_ms: None,
            settle_after_anim: false,
            last_now_ms: 0.0,
            laid_out: false,
            move_mode: false,
            move_dragging: false,
            move_drag_from_touch: false,
            move_drag_last_x: 0.0,
            move_drag_last_y: 0.0,
            move_drag_base_x: 0.0,
            move_drag_base_y: 0.0,
            move_x: 0.0,
            move_y: 0.0,
            fly_from: None,
            fly_to: None,
            fly_start_ms: 0.0,
            fly_dur_ms: 0.0,
            move_snap_pos: None,
            move_exit_deadline_ms: None,
            dock_visible: true,
            ghosted: false,
            caret_angles,
            overflow_rot: caret_angles.0,
            attention: BTreeMap::new(),
            entry_anims: BTreeMap::new(),
            caret_anim: None,
        }
    }

    pub fn config(&self) -> &DockConfig {
        &self.config
    }

    pub fn geometry(&self) -> &DockGeometry {
        &self.geometry
    }

    pub fn screen_size(&self) -> (f64, f64) {
        (self.screen_w, self.screen_h)
    }

    pub fn applets(&self) -> &[String] {
        &self.applets
    }

    pub fn entries(&self) -> &[RowEntry] {
        &self.entries
    }

    pub fn entry(&self, name: &str) -> Option<&RowEntry> {
        self.entries.iter().find(|entry| entry.name == name)
    }

    pub fn entry_mut(&mut self, name: &str) -> Option<&mut RowEntry> {
        self.entries.iter_mut().find(|entry| entry.name == name)
    }

    pub fn mode(&self) -> OverflowMode {
        self.mode
    }

    pub fn is_revealed(&self) -> bool {
        self.revealed
    }

    pub fn is_revealing(&self) -> bool {
        self.revealing
    }

    pub fn is_animating(&self) -> bool {
        self.revealing
            || !self.entry_anims.is_empty()
            || !self.pending_appear.is_empty()
            || self.caret_anim.is_some()
            || self.fly_to.is_some()
    }

    /// Row span of the final layout for the current mode.
    pub fn target_band(&self, icon_size: f64) -> Option<(f64, f64)> {
        let offsets = self.compute_offsets_for(&self.geometry, self.revealed);
        let mut start = f64::INFINITY;
        let mut end = f64::NEG_INFINITY;
        for entry in &self.entries {
            if entry.name != "overflow" && self.effective_hidden(&entry.name) {
                continue;
            }
            let slot = offsets.get(&entry.name).copied().unwrap_or(entry.slot);
            start = start.min(slot);
            end = end.max(slot + icon_size);
        }
        (end > start).then_some((start, end))
    }

    /// Row span the visible entries will occupy once the active reveal settles.
    pub fn revealed_band(&self, icon_size: f64) -> Option<(f64, f64)> {
        let offsets = self.compute_offsets_for(&self.geometry, true);
        let mut start = f64::INFINITY;
        let mut end = f64::NEG_INFINITY;
        for entry in &self.entries {
            if entry.hidden {
                continue;
            }
            let slot = offsets.get(&entry.name).copied().unwrap_or(entry.slot);
            start = start.min(slot);
            end = end.max(slot + icon_size);
        }
        (end > start).then_some((start, end))
    }

    /// Row span for the allocated pill layer: the union of every mode's full
    /// reveal envelope over all configured entries, including entries that are
    /// hidden, deactivated or shown only in tablet mode right now. The layer
    /// keeps this extent so a reveal or mode switch never resizes or moves it.
    pub fn allocation_band(&self, icon_size: f64) -> Option<(f64, f64)> {
        let mut start = f64::INFINITY;
        let mut end = f64::NEG_INFINITY;
        for mode in [OverflowMode::Auto, OverflowMode::Show, OverflowMode::Hide] {
            let offsets = self.compute_offsets_for_with(&self.geometry, true, mode, true);
            for entry in &self.entries {
                let slot = offsets.get(&entry.name).copied().unwrap_or(entry.slot);
                start = start.min(slot);
                end = end.max(slot + icon_size);
            }
        }
        if end <= start {
            return None;
        }
        let screen_len = match self.geometry.row_axis {
            Axis::X => self.screen_w,
            Axis::Y => self.screen_h,
        };
        let width = (end - start).min(screen_len);
        let start = start.min(screen_len - width).max(0.0);
        Some((start, start + width))
    }

    pub fn is_overflow_panel_open(&self) -> bool {
        self.overflow_panel_open
    }

    pub fn is_move_mode(&self) -> bool {
        self.move_mode
    }

    pub fn is_moving_drag(&self) -> bool {
        self.move_dragging
    }

    pub fn is_dock_visible(&self) -> bool {
        self.dock_visible
    }

    pub fn is_ghosted(&self) -> bool {
        self.ghosted
    }

    pub fn overflow_caret_rot(&self) -> f64 {
        self.overflow_rot
    }

    pub fn caret_angles(&self) -> (f64, f64) {
        self.caret_angles
    }

    pub fn panel_open_set(&self) -> &BTreeSet<String> {
        &self.panel_open
    }

    pub fn cursor_inside(&self) -> &BTreeSet<String> {
        &self.cursor_inside
    }

    pub fn deactivated(&self) -> &BTreeSet<String> {
        &self.deactivated
    }

    pub fn attention(&self, name: &str) -> f64 {
        if self.attention.get(name).copied().unwrap_or(false) {
            1.0
        } else {
            0.0
        }
    }

    /// Replace the live config and recompute the placed row when layout changed.
    pub fn sync_config(&mut self, config: DockConfig) {
        let layout_changed = config.layout != self.config.layout;
        self.config = config;
        if layout_changed {
            let position = self.geometry.position.clone();
            self.geometry = dock_geometry(&position, &self.config.layout);
            self.caret_angles = overflow_caret_angles(&self.geometry);
            if self.laid_out {
                self.initial_layout();
            }
        }
    }

    pub fn set_screen_size(&mut self, screen_w: f64, screen_h: f64) {
        self.screen_w = screen_w;
        self.screen_h = screen_h;
        if self.laid_out {
            if self.move_mode {
                self.reset_move_for_screen();
            } else {
                if self.is_animating() || self.revealing {
                    self.finish_animations();
                    self.entry_anims.clear();
                    self.pending_appear.clear();
                    self.caret_anim = None;
                    self.settle_after_anim = false;
                    self.revealing = false;
                }
                self.apply_offsets(self.revealed);
            }
        }
    }

    /// Re-anchor the move-mode disc to the current placement after the output
    /// size or orientation changes, dropping any stale drag and snap offsets.
    fn reset_move_for_screen(&mut self) {
        self.move_dragging = false;
        self.move_snap_pos = None;
        self.fly_from = None;
        self.fly_to = None;
        self.move_drag_last_x = 0.0;
        self.move_drag_last_y = 0.0;
        let geometry = self.geometry.clone();
        let centre = self.overflow_disc_centre_for(&geometry);
        let (x, y) = self.free_margins_for_disc_centre(centre.0, centre.1);
        self.move_x = x;
        self.move_y = y;
    }

    /// Visibility policy for one applet.
    pub fn effective_hidden(&self, name: &str) -> bool {
        if self.deactivated.contains(name) {
            return true;
        }
        match self.mode {
            OverflowMode::Show => false,
            OverflowMode::Hide => true,
            OverflowMode::Auto => {
                DIAL_APPLETS.contains(&name) || self.auto_hidden.get(name).copied().unwrap_or(false)
            }
        }
    }

    fn effective_hidden_for(
        &self,
        name: &str,
        mode: OverflowMode,
        ignore_deactivated: bool,
    ) -> bool {
        if !ignore_deactivated && self.deactivated.contains(name) {
            return true;
        }
        match mode {
            OverflowMode::Show => false,
            OverflowMode::Hide => true,
            OverflowMode::Auto => {
                DIAL_APPLETS.contains(&name) || self.auto_hidden.get(name).copied().unwrap_or(false)
            }
        }
    }

    fn hidden_names_for(&self, mode: OverflowMode, ignore_deactivated: bool) -> Vec<String> {
        self.applets
            .iter()
            .filter(|name| self.effective_hidden_for(name, mode, ignore_deactivated))
            .cloned()
            .collect()
    }

    fn visible_names_for(&self, mode: OverflowMode, ignore_deactivated: bool) -> Vec<String> {
        self.applets
            .iter()
            .filter(|name| !self.effective_hidden_for(name, mode, ignore_deactivated))
            .cloned()
            .collect()
    }

    pub fn hidden_names(&self) -> Vec<String> {
        self.hidden_names_for(self.mode, false)
    }

    pub fn visible_names(&self) -> Vec<String> {
        self.visible_names_for(self.mode, false)
    }

    /// Map every row key to its row-axis offset for one placement.
    pub fn compute_offsets_for(
        &self,
        geometry: &DockGeometry,
        revealed: bool,
    ) -> BTreeMap<String, f64> {
        self.compute_offsets_for_with(geometry, revealed, self.mode, false)
    }

    fn compute_offsets_for_with(
        &self,
        geometry: &DockGeometry,
        revealed: bool,
        mode: OverflowMode,
        ignore_deactivated: bool,
    ) -> BTreeMap<String, f64> {
        let mut offsets = BTreeMap::new();
        let size = self.config.layout.icon_size;
        let spacing = self.config.layout.spacing;
        let hidden = self.hidden_names_for(mode, ignore_deactivated);
        let visible = self.visible_names_for(mode, ignore_deactivated);
        // Show mode has no hidden fan to anchor around, so the overflow clock
        // stays after the applet list on end-aligned docks like other modes on
        // start and centre docks. Auto and hide keep the inboard overflow slot
        // so revealed entries fan away from the dock edge.
        let overflow_first = geometry.row_align == RowAlign::End && mode != OverflowMode::Show;
        if overflow_first {
            let total = visible.len() + 1;
            let offs = row_offsets(
                geometry,
                total,
                self.screen_w,
                self.screen_h,
                &self.config.layout,
            );
            let overflow = offs.first().copied().unwrap_or(0.0);
            offsets.insert("overflow".to_string(), overflow);
            for (index, name) in visible.iter().enumerate() {
                offsets.insert(name.clone(), offs[1 + index]);
            }
            if revealed {
                let mut next = overflow - (size + spacing);
                for name in hidden
                    .iter()
                    .filter(|name| ignore_deactivated || !self.deactivated.contains(*name))
                {
                    offsets.insert(name.clone(), next);
                    next -= size + spacing;
                }
                for name in hidden
                    .iter()
                    .filter(|name| !ignore_deactivated && self.deactivated.contains(*name))
                {
                    offsets.insert(name.clone(), overflow);
                }
            } else {
                for name in &hidden {
                    offsets.insert(name.clone(), overflow);
                }
            }
            return offsets;
        }
        let vis_count = visible.len() + 1;
        let vis_offs = row_offsets(
            geometry,
            vis_count,
            self.screen_w,
            self.screen_h,
            &self.config.layout,
        );
        for (index, name) in visible.iter().enumerate() {
            offsets.insert(name.clone(), vis_offs[index]);
        }
        let overflow = vis_offs[vis_count - 1];
        offsets.insert("overflow".to_string(), overflow);
        if revealed {
            let mut next = overflow + (size + spacing);
            for name in hidden
                .iter()
                .filter(|name| ignore_deactivated || !self.deactivated.contains(*name))
            {
                offsets.insert(name.clone(), next);
                next += size + spacing;
            }
            for name in hidden
                .iter()
                .filter(|name| !ignore_deactivated && self.deactivated.contains(*name))
            {
                offsets.insert(name.clone(), overflow);
            }
        } else {
            for name in &hidden {
                offsets.insert(name.clone(), overflow);
            }
        }
        offsets
    }

    pub fn compute_offsets(&self) -> BTreeMap<String, f64> {
        self.compute_offsets_for(&self.geometry, self.revealed)
    }

    fn apply_offsets(&mut self, revealed: bool) {
        let offsets = self.compute_offsets_for(&self.geometry, revealed);
        for entry in &mut self.entries {
            if let Some(slot) = offsets.get(&entry.name) {
                entry.slot = *slot;
            }
        }
    }

    /// Compute initial slots and park hidden applets.
    pub fn initial_layout(&mut self) {
        self.laid_out = true;
        self.apply_offsets(self.revealed);
        let hidden = self.hidden_names();
        for entry in &mut self.entries {
            if entry.name == "overflow" {
                entry.hidden = false;
                entry.appear = 1.0;
            } else if hidden.contains(&entry.name) {
                entry.hidden = true;
                entry.suppressed = false;
                entry.appear = 0.0;
            } else {
                entry.hidden = false;
                entry.appear = 1.0;
            }
        }
        self.overflow_rot = self.caret_angles.0;
    }

    /// Directly set a slot (used by animation frames and tests).
    pub fn set_slot(&mut self, name: &str, slot: f64) {
        if let Some(entry) = self.entry_mut(name) {
            entry.slot = slot;
        }
    }

    pub fn set_applet_hidden(&mut self, name: &str, hidden: bool) {
        if !self.applets.iter().any(|candidate| candidate == name) {
            return;
        }
        let previous = self.auto_hidden.get(name).copied().unwrap_or(false);
        if previous == hidden {
            return;
        }
        let prev_effective = self.effective_hidden(name);
        self.auto_hidden.insert(name.to_string(), hidden);
        let new_effective = self.effective_hidden(name);
        if prev_effective == new_effective || !self.laid_out {
            return;
        }
        self.apply_visibility_change(name, new_effective);
    }

    pub fn set_applet_deactivated(&mut self, name: &str, deactivated: bool) {
        if !self.applets.iter().any(|candidate| candidate == name) {
            return;
        }
        let previous = self.deactivated.contains(name);
        if previous == deactivated {
            return;
        }
        let prev_effective = self.effective_hidden(name);
        if deactivated {
            self.deactivated.insert(name.to_string());
        } else {
            self.deactivated.remove(name);
        }
        let new_effective = self.effective_hidden(name);
        if !self.laid_out {
            return;
        }
        if prev_effective == new_effective {
            if self.revealed && !deactivated {
                self.reconcile_visibility();
                return;
            }
            if new_effective
                && !self.move_mode
                && self.entry(name).is_some_and(|entry| !entry.hidden)
            {
                if self.panel_open.contains(name) {
                    self.pending_hide.insert(name.to_string());
                    return;
                }
                self.do_hide(name);
            }
            return;
        }
        self.apply_visibility_change(name, new_effective);
    }

    fn apply_visibility_change(&mut self, name: &str, now_hidden: bool) {
        if self.move_mode {
            return;
        }
        if now_hidden {
            if self.panel_open.contains(name) {
                self.pending_hide.insert(name.to_string());
                return;
            }
            self.reconcile_visibility();
        } else {
            if self.revealed {
                self.pending_visible.insert(name.to_string());
            }
            self.reconcile_visibility();
        }
    }

    fn do_hide(&mut self, _name: &str) {
        self.reconcile_visibility();
    }

    fn do_unhide(&mut self, _name: &str) {
        self.reconcile_visibility();
    }

    /// Stage status-driven visibility changes like the v1 row: fade departing
    /// applets in place, glide staying entries, then fade added entries in at
    /// their final slots. Phases keep painted boxes disjoint.
    fn reconcile_visibility(&mut self) {
        if !self.laid_out || self.move_mode {
            return;
        }
        if !self.dock_visible {
            self.apply_offsets(self.revealed);
            return;
        }
        if self.revealed {
            let before_slots: BTreeMap<String, f64> = self
                .entries
                .iter()
                .map(|entry| (entry.name.clone(), entry.slot))
                .collect();
            self.apply_offsets(true);
            let deactivated_visible: Vec<String> = self
                .entries
                .iter()
                .filter(|entry| {
                    entry.name != "overflow"
                        && !entry.hidden
                        && self.deactivated.contains(&entry.name)
                })
                .map(|entry| entry.name.clone())
                .collect();
            for name in deactivated_visible {
                self.park_in_place(&name);
            }
            let restore: Vec<String> = self
                .entries
                .iter()
                .filter(|entry| {
                    entry.name != "overflow"
                        && entry.hidden
                        && !self.deactivated.contains(&entry.name)
                })
                .map(|entry| entry.name.clone())
                .collect();
            self.pending_visible.clear();
            if !restore.is_empty() {
                let offsets = self.compute_offsets_for(&self.geometry, true);
                let now_ms = self.last_now_ms;
                let slot_dur = self.config.timing.pill_anim.max(0.0);
                let appear_dur = self.config.timing.appear_anim.max(0.0);
                for name in restore {
                    let Some(current) = self.entry(&name).cloned() else {
                        continue;
                    };
                    let target = offsets.get(&name).copied().unwrap_or(current.slot);
                    let from_slot = before_slots.get(&name).copied().unwrap_or(target);
                    if now_ms <= 0.0 {
                        if let Some(entry) = self.entry_mut(&name) {
                            entry.hidden = false;
                            entry.suppressed = false;
                            entry.appear = 1.0;
                            entry.slot = target;
                        }
                    } else {
                        if let Some(entry) = self.entry_mut(&name) {
                            entry.hidden = false;
                            entry.suppressed = false;
                            entry.appear = 0.0;
                            entry.slot = from_slot;
                        }
                        self.entry_anims.insert(
                            name.clone(),
                            EntryAnim {
                                from_slot,
                                to_slot: target,
                                from_appear: 0.0,
                                to_appear: 1.0,
                                start_ms: now_ms,
                                slot_dur_ms: slot_dur,
                                appear_dur_ms: appear_dur,
                                slot_ease: EASE_OUT_CUBIC,
                                appear_ease: EASE_CUBIC_IN,
                                unhide_at_start: false,
                            },
                        );
                    }
                    self.revealed_entries.insert(name);
                }
                if !self.entry_anims.is_empty() {
                    self.settle_after_anim = true;
                }
            }
            return;
        }
        let now_ms = self.last_now_ms;
        if now_ms <= 0.0 {
            self.finish_animations();
            self.apply_offsets(false);
            let hidden_names = self.hidden_names();
            for entry in &mut self.entries {
                let hidden = entry.name != "overflow" && hidden_names.contains(&entry.name);
                entry.hidden = hidden;
                entry.suppressed = false;
                entry.appear = if hidden { 0.0 } else { 1.0 };
            }
            return;
        }
        let offsets = self.compute_offsets_for(&self.geometry, false);
        let slot_dur = self.config.timing.pill_anim.max(0.0);
        let appear_dur = self.config.timing.appear_anim.max(0.0);
        let out_dur = self.config.timing.appear_out_anim.max(0.0);
        let snapshot: Vec<(String, f64, f64, bool, bool)> = self
            .entries
            .iter()
            .map(|entry| {
                (
                    entry.name.clone(),
                    entry.slot,
                    entry.appear,
                    entry.hidden,
                    entry.suppressed,
                )
            })
            .collect();
        let hide_targets: BTreeSet<String> = snapshot
            .iter()
            .filter(|(name, _, _, hidden, _)| {
                name != "overflow" && !*hidden && self.effective_hidden(name)
            })
            .map(|(name, _, _, _, _)| name.clone())
            .collect();
        let unhide_targets: BTreeSet<String> = snapshot
            .iter()
            .filter(|(name, _, appear, hidden, suppressed)| {
                name != "overflow"
                    && !self.effective_hidden(name)
                    && (*hidden || (*suppressed && *appear < 0.999))
            })
            .map(|(name, _, _, _, _)| name.clone())
            .collect();
        let fade_any = out_dur > 0.0
            && snapshot.iter().any(|(name, _, appear, hidden, _)| {
                !*hidden && *appear > 0.001 && hide_targets.contains(name)
            });
        let fade_ms = if fade_any { out_dur } else { 0.0 };
        let stay_glides = snapshot.iter().any(|(name, slot, _, hidden, suppressed)| {
            if *hidden || *suppressed || name == "overflow" {
                return false;
            }
            if hide_targets.contains(name) || unhide_targets.contains(name) {
                return false;
            }
            let target = offsets.get(name).copied().unwrap_or(*slot);
            (target - *slot).abs() >= 0.5
        });
        let glide_ms = if stay_glides { slot_dur } else { 0.0 };
        let glide_start = now_ms + fade_ms;
        let appear_start = glide_start + glide_ms;
        self.entry_anims.clear();
        self.pending_appear.clear();
        let mut scheduled = false;
        for (name, slot, appear, hidden, suppressed) in snapshot {
            let target = offsets.get(&name).copied().unwrap_or(slot);
            if hide_targets.contains(&name) {
                if appear <= 0.001 || out_dur <= 0.0 {
                    if let Some(entry) = self.entry_mut(&name) {
                        entry.hidden = true;
                        entry.suppressed = false;
                        entry.appear = 0.0;
                        entry.slot = target;
                    }
                    continue;
                }
                if let Some(entry) = self.entry_mut(&name) {
                    entry.hidden = false;
                    entry.suppressed = true;
                    entry.slot = slot;
                    entry.appear = appear;
                }
                self.entry_anims.insert(
                    name,
                    EntryAnim {
                        from_slot: slot,
                        to_slot: slot,
                        from_appear: appear,
                        to_appear: 0.0,
                        start_ms: now_ms,
                        slot_dur_ms: 0.0,
                        appear_dur_ms: out_dur,
                        slot_ease: 0,
                        appear_ease: EASE_CUBIC_IN,
                        unhide_at_start: false,
                    },
                );
                scheduled = true;
                continue;
            }
            if unhide_targets.contains(&name) {
                if appear_dur <= 0.0 {
                    if let Some(entry) = self.entry_mut(&name) {
                        entry.hidden = false;
                        entry.suppressed = false;
                        entry.appear = 1.0;
                        entry.slot = target;
                    }
                    continue;
                }
                if let Some(entry) = self.entry_mut(&name) {
                    entry.hidden = false;
                    entry.suppressed = true;
                    entry.appear = 0.0;
                    entry.slot = target;
                }
                self.entry_anims.insert(
                    name,
                    EntryAnim {
                        from_slot: target,
                        to_slot: target,
                        from_appear: 0.0,
                        to_appear: 1.0,
                        start_ms: appear_start,
                        slot_dur_ms: 0.0,
                        appear_dur_ms: appear_dur,
                        slot_ease: 0,
                        appear_ease: EASE_OUT_CUBIC,
                        unhide_at_start: true,
                    },
                );
                scheduled = true;
                continue;
            }
            if name != "overflow" && self.effective_hidden(&name) {
                if let Some(entry) = self.entry_mut(&name) {
                    entry.hidden = true;
                    entry.suppressed = false;
                    entry.appear = 0.0;
                    entry.slot = target;
                }
                continue;
            }
            if hidden && let Some(entry) = self.entry_mut(&name) {
                entry.hidden = false;
                entry.suppressed = false;
                entry.appear = if name == "overflow" { 1.0 } else { appear };
                entry.slot = slot;
            }
            if suppressed && name != "overflow" {
                continue;
            }
            if (target - slot).abs() >= 0.5 && !hidden {
                self.entry_anims.insert(
                    name,
                    EntryAnim {
                        from_slot: slot,
                        to_slot: target,
                        from_appear: appear,
                        to_appear: appear,
                        start_ms: glide_start,
                        slot_dur_ms: slot_dur,
                        appear_dur_ms: 0.0,
                        slot_ease: 0,
                        appear_ease: 0,
                        unhide_at_start: false,
                    },
                );
                scheduled = true;
            } else if let Some(entry) = self.entry_mut(&name) {
                entry.slot = target;
            }
        }
        if scheduled {
            self.settle_after_anim = true;
        }
    }

    fn park_in_place(&mut self, name: &str) {
        if let Some(entry) = self.entry_mut(name)
            && !entry.hidden
        {
            entry.suppressed = true;
            entry.appear = 0.0;
            entry.hidden = true;
        }
    }

    fn apply_pending_visible(&mut self) {
        if self.move_mode || self.pending_visible.is_empty() {
            return;
        }
        let names: Vec<String> = self.pending_visible.iter().cloned().collect();
        self.pending_visible.clear();
        for name in names {
            if !self.effective_hidden(&name) {
                self.do_unhide(&name);
            }
        }
    }

    pub fn set_panel_open(&mut self, name: &str, open: bool) {
        if open {
            self.panel_open.insert(name.to_string());
            let min = self.config.layout.icon_size;
            if let Some(entry) = self.entry_mut(name) {
                entry.panel_open = true;
                if entry.panel_oh < min {
                    entry.panel_oh = min;
                }
            }
        } else {
            self.panel_open.remove(name);
            if let Some(entry) = self.entry_mut(name) {
                entry.panel_open = false;
            }
            if self.pending_hide.remove(name) && self.effective_hidden(name) && !self.move_mode {
                self.reconcile_visibility();
            }
        }
    }

    pub fn set_panel_oh(&mut self, name: &str, oh: f64) {
        let icon_size = self.config.layout.icon_size;
        let max = self.config.layout.pill_height;
        if let Some(entry) = self.entry_mut(name) {
            entry.panel_oh = oh.clamp(icon_size, max);
            if entry.panel_oh > entry.region_oh {
                entry.region_oh = entry.panel_oh;
            }
        }
    }

    pub fn detach_panel(&mut self, name: &str) {
        let icon_size = self.config.layout.icon_size;
        if let Some(entry) = self.entry_mut(name) {
            entry.panel_open = false;
            entry.panel_oh = icon_size;
            entry.region_oh = icon_size;
        }
    }

    pub fn cursor_enter(&mut self, name: &str, now_ms: f64) {
        self.cursor_inside.insert(name.to_string());
        self.refresh_session(now_ms);
    }

    pub fn cursor_leave(&mut self, name: &str, now_ms: f64) {
        self.cursor_inside.remove(name);
        self.refresh_session(now_ms);
    }

    pub fn note_interaction(&mut self, name: &str, now_ms: f64) {
        if !self.revealed || self.move_mode || !self.effective_hidden(name) {
            return;
        }
        self.refresh_session(now_ms);
    }

    pub fn set_overflow_panel_open(&mut self, open: bool, now_ms: f64) {
        self.overflow_panel_open = open;
        self.refresh_session(now_ms);
    }

    fn has_keeper(&self) -> bool {
        if self.overflow_panel_open {
            return true;
        }
        self.hidden_names()
            .iter()
            .any(|name| self.panel_open.contains(name) || self.cursor_inside.contains(name))
    }

    pub fn has_collapse_deadline(&self) -> bool {
        self.collapse_deadline_ms.is_some()
    }

    pub fn refresh_session(&mut self, now_ms: f64) {
        if self.move_mode {
            return;
        }
        self.collapse_deadline_ms = None;
        if !self.revealed || self.revealing || self.has_keeper() {
            return;
        }
        self.collapse_deadline_ms = Some(now_ms + self.config.timing.overflow_idle.max(0.0));
    }

    pub fn begin_reveal(&mut self, now_ms: f64) -> bool {
        if self.revealed || !self.dock_visible {
            return false;
        }
        if self.is_animating() || self.revealing {
            self.settle_animations();
        }
        let hidden: Vec<String> = self
            .hidden_names()
            .into_iter()
            .filter(|name| !self.deactivated.contains(name))
            .collect();
        if hidden.is_empty() {
            return false;
        }
        self.revealed = true;
        self.revealing = true;
        self.collapse_deadline_ms = None;
        self.revealed_entries.extend(hidden.iter().cloned());
        let offsets = self.compute_offsets_for(&self.geometry, true);
        let slot_dur = self.config.timing.pill_anim.max(0.0);
        let appear_dur = self.config.timing.appear_anim.max(0.0);
        for name in &hidden {
            let Some(current) = self.entry(name).cloned() else {
                continue;
            };
            let target = offsets.get(name).copied().unwrap_or(current.slot);
            if let Some(entry) = self.entry_mut(name) {
                entry.hidden = false;
                entry.suppressed = false;
                entry.appear = 0.0;
                entry.slot = current.slot;
            }
            self.entry_anims.insert(
                name.clone(),
                EntryAnim {
                    from_slot: current.slot,
                    to_slot: target,
                    from_appear: 0.0,
                    to_appear: 1.0,
                    start_ms: now_ms,
                    slot_dur_ms: slot_dur,
                    appear_dur_ms: appear_dur,
                    slot_ease: EASE_OUT_CUBIC,
                    appear_ease: EASE_CUBIC_IN,
                    unhide_at_start: false,
                },
            );
        }
        self.start_caret_anim(self.caret_angles.1, now_ms, false);
        if self.entry_anims.is_empty() && self.caret_anim.is_none() {
            self.revealing = false;
            self.refresh_session(now_ms);
        }
        true
    }

    /// Finish any running layout animation immediately and park entries hidden
    /// by the current mode at their final offsets.
    pub fn settle_animations(&mut self) {
        self.finish_animations();
        self.entry_anims.clear();
        self.pending_appear.clear();
        self.caret_anim = None;
        self.settle_after_anim = false;
        self.revealing = false;
        if !self.revealed {
            self.revealed_entries.clear();
        }
        let hidden = self.hidden_names();
        let offsets = self.compute_offsets_for(&self.geometry, self.revealed);
        for entry in &mut self.entries {
            if let Some(slot) = offsets.get(&entry.name) {
                entry.slot = *slot;
            }
            if entry.name != "overflow" && hidden.contains(&entry.name) {
                entry.hidden = true;
                entry.suppressed = false;
                entry.appear = 0.0;
            } else if entry.name != "overflow" && !entry.hidden {
                entry.suppressed = false;
                entry.appear = 1.0;
            }
        }
        self.overflow_rot = if self.revealed {
            self.caret_angles.1
        } else {
            self.caret_angles.0
        };
    }

    fn finish_animations(&mut self) {
        let anims: Vec<(String, EntryAnim)> =
            std::mem::take(&mut self.entry_anims).into_iter().collect();
        for (name, anim) in anims {
            if let Some(entry) = self.entry_mut(&name) {
                entry.slot = anim.to_slot;
                entry.appear = anim.to_appear;
                if anim.to_appear <= 0.001 {
                    entry.hidden = true;
                    entry.suppressed = false;
                    entry.appear = 0.0;
                } else if anim.unhide_at_start {
                    entry.hidden = false;
                    entry.suppressed = false;
                }
            }
        }
        let pending: Vec<(String, PendingAppear)> = std::mem::take(&mut self.pending_appear)
            .into_iter()
            .collect();
        for (name, appear) in pending {
            if let Some(entry) = self.entry_mut(&name) {
                entry.slot = appear.slot;
                entry.hidden = false;
                entry.suppressed = false;
                entry.appear = 1.0;
            }
        }
        if let Some(anim) = self.caret_anim.take() {
            self.overflow_rot = anim.to;
        }
    }

    /// Complete a running reveal or collapse animation and arm the idle timer.
    pub fn complete_session(&mut self, now_ms: f64) {
        self.finish_animations();
        if !self.revealing {
            if !self.revealed {
                self.revealed_entries.clear();
                let hidden = self.hidden_names();
                for name in hidden {
                    if let Some(entry) = self.entry_mut(&name) {
                        entry.hidden = true;
                        entry.suppressed = false;
                        entry.appear = 0.0;
                    }
                }
                self.overflow_rot = self.caret_angles.0;
                self.apply_pending_visible();
            }
            return;
        }
        self.revealing = false;
        if !self.revealed {
            self.revealed_entries.clear();
            let hidden = self.hidden_names();
            for name in hidden {
                if let Some(entry) = self.entry_mut(&name) {
                    entry.hidden = true;
                    entry.suppressed = false;
                    entry.appear = 0.0;
                }
            }
            self.overflow_rot = self.caret_angles.0;
            self.apply_pending_visible();
        }
        self.refresh_session(now_ms);
    }

    pub fn end_reveal(&mut self, now_ms: f64) {
        self.refresh_session(now_ms);
    }

    pub fn collapse(&mut self, now_ms: f64) -> bool {
        if !self.revealed || self.revealing {
            return false;
        }
        self.revealed = false;
        self.revealing = true;
        self.collapse_deadline_ms = None;
        let offsets = self.compute_offsets_for(&self.geometry, false);
        let hidden = self.hidden_names();
        let slide_dur = self
            .config
            .timing
            .appear_out_anim
            .max(self.config.timing.pill_anim)
            .max(0.0);
        let fade_dur = self.config.timing.appear_out_anim.max(0.0);
        for name in hidden {
            let Some(current) = self.entry(&name).cloned() else {
                continue;
            };
            if current.hidden {
                continue;
            }
            let target = offsets.get(&name).copied().unwrap_or(current.slot);
            if let Some(entry) = self.entry_mut(&name) {
                entry.suppressed = true;
                entry.slot = current.slot;
                entry.appear = current.appear;
            }
            self.entry_anims.insert(
                name,
                EntryAnim {
                    from_slot: current.slot,
                    to_slot: target,
                    from_appear: current.appear,
                    to_appear: 0.0,
                    start_ms: now_ms,
                    slot_dur_ms: slide_dur,
                    appear_dur_ms: fade_dur,
                    slot_ease: EASE_OUT_CUBIC,
                    appear_ease: EASE_OUT_CUBIC,
                    unhide_at_start: false,
                },
            );
        }
        self.start_caret_anim(self.caret_angles.0, now_ms, true);
        if self.entry_anims.is_empty() && self.caret_anim.is_none() {
            self.revealing = false;
            return false;
        }
        true
    }

    fn start_caret_anim(&mut self, to: f64, now_ms: f64, reverse: bool) {
        let dur = self.config.timing.appear_anim.max(0.0);
        if (to - self.overflow_rot).abs() < 0.001 || dur <= 0.0 {
            self.overflow_rot = to;
            self.caret_anim = None;
            return;
        }
        self.caret_anim = Some(CaretAnim {
            from: self.overflow_rot,
            to,
            start_ms: now_ms,
            dur_ms: dur,
            reverse,
        });
    }

    fn advance_animations(&mut self, now_ms: f64) {
        let ready: Vec<(String, PendingAppear)> = self
            .pending_appear
            .iter()
            .filter(|(_, appear)| now_ms >= appear.start_ms)
            .map(|(name, appear)| (name.clone(), *appear))
            .collect();
        for (name, appear) in ready {
            self.pending_appear.remove(&name);
            if appear.dur_ms <= 0.0 {
                if let Some(entry) = self.entry_mut(&name) {
                    entry.slot = appear.slot;
                    entry.hidden = false;
                    entry.suppressed = false;
                    entry.appear = 1.0;
                }
                continue;
            }
            if let Some(entry) = self.entry_mut(&name) {
                entry.slot = appear.slot;
                entry.hidden = false;
                entry.suppressed = true;
                entry.appear = 0.0;
            }
            self.entry_anims.insert(
                name,
                EntryAnim {
                    from_slot: appear.slot,
                    to_slot: appear.slot,
                    from_appear: 0.0,
                    to_appear: 1.0,
                    start_ms: appear.start_ms,
                    slot_dur_ms: 0.0,
                    appear_dur_ms: appear.dur_ms,
                    slot_ease: 0,
                    appear_ease: EASE_OUT_CUBIC,
                    unhide_at_start: true,
                },
            );
        }
        let mut done = Vec::new();
        let anims: Vec<(String, EntryAnim)> = self
            .entry_anims
            .iter()
            .map(|(name, anim)| (name.clone(), *anim))
            .collect();
        for (name, anim) in &anims {
            let slot_t = if anim.slot_dur_ms <= 0.0 {
                1.0
            } else {
                ((now_ms - anim.start_ms) / anim.slot_dur_ms).clamp(0.0, 1.0)
            };
            let appear_t = if anim.appear_dur_ms <= 0.0 {
                1.0
            } else {
                ((now_ms - anim.start_ms) / anim.appear_dur_ms).clamp(0.0, 1.0)
            };
            let slot =
                anim.from_slot + (anim.to_slot - anim.from_slot) * ease_by(anim.slot_ease, slot_t);
            let appear = anim.from_appear
                + (anim.to_appear - anim.from_appear) * ease_by(anim.appear_ease, appear_t);
            if let Some(entry) = self.entry_mut(name) {
                if anim.unhide_at_start && now_ms >= anim.start_ms {
                    entry.hidden = false;
                    entry.suppressed = false;
                }
                entry.slot = slot;
                entry.appear = appear.clamp(0.0, 1.0);
            }
            if slot_t >= 1.0 && appear_t >= 1.0 {
                done.push(name.clone());
            }
        }
        let hidden_now = self.hidden_names();
        let mut parked = false;
        for name in done {
            if let Some(anim) = self.entry_anims.remove(&name) {
                let reappears = self.pending_appear.contains_key(&name);
                let hides = anim.to_appear <= 0.001 && (hidden_now.contains(&name) || reappears);
                if let Some(entry) = self.entry_mut(&name) {
                    entry.slot = anim.to_slot;
                    entry.appear = anim.to_appear;
                    if hides {
                        entry.hidden = true;
                        entry.suppressed = false;
                        entry.appear = 0.0;
                        parked = true;
                    }
                }
            }
        }
        if parked {
            let offsets = self.compute_offsets_for(&self.geometry, self.revealed);
            for entry in &mut self.entries {
                if entry.hidden
                    && let Some(slot) = offsets.get(&entry.name)
                {
                    entry.slot = *slot;
                }
            }
        }
        if let Some(anim) = self.caret_anim {
            let t = if anim.dur_ms <= 0.0 {
                1.0
            } else {
                ((now_ms - anim.start_ms) / anim.dur_ms).clamp(0.0, 1.0)
            };
            self.overflow_rot = anim.from
                + (anim.to - anim.from)
                    * ease_by(
                        if anim.reverse {
                            EASE_CUBIC_IN
                        } else {
                            EASE_OUT_CUBIC
                        },
                        t,
                    );
            if t >= 1.0 {
                self.overflow_rot = anim.to;
                self.caret_anim = None;
            }
        }
    }

    pub fn set_mode(&mut self, mode: OverflowMode, now_ms: f64) {
        if self.mode == mode {
            return;
        }
        let previous_mode = self.mode;
        let previous: BTreeMap<String, bool> = self
            .applets
            .iter()
            .map(|name| (name.clone(), self.effective_hidden(name)))
            .collect();
        self.mode = mode;
        if !self.laid_out {
            return;
        }
        self.finish_animations();
        let mut to_hide = Vec::new();
        let mut to_unhide = Vec::new();
        for name in &self.applets {
            let now = self.effective_hidden(name);
            if previous.get(name).copied() != Some(now) {
                if now {
                    to_hide.push(name.clone());
                } else {
                    to_unhide.push(name.clone());
                }
            }
        }
        let mut hide_now = Vec::new();
        for name in &to_hide {
            if self.panel_open.contains(name) {
                self.pending_hide.insert(name.clone());
            } else {
                hide_now.push(name.clone());
            }
        }
        let already_hidden: BTreeSet<String> = self
            .applets
            .iter()
            .filter(|name| {
                previous.get(*name).copied() == Some(true) && self.effective_hidden(name)
            })
            .cloned()
            .collect();
        let to_unhide_set: BTreeSet<String> = to_unhide.iter().cloned().collect();
        let was_revealed = self.revealed;
        if was_revealed {
            self.revealed = false;
            self.revealing = false;
            self.collapse_deadline_ms = None;
            self.pending_visible.clear();
            self.overflow_rot = self.caret_angles.0;
            self.caret_anim = None;
        }
        let fanned: BTreeSet<String> = if was_revealed {
            std::mem::take(&mut self.revealed_entries)
        } else {
            BTreeSet::new()
        };
        let offsets = self.compute_offsets_for(&self.geometry, self.revealed);
        let slot_dur = self.config.timing.pill_anim.max(0.0);
        let appear_dur = self.config.timing.appear_anim.max(0.0);
        let out_dur = self.config.timing.appear_out_anim.max(0.0);
        // End-aligned docks put overflow before visible applets outside Show
        // mode; crossing Show therefore rehomes visible applets behind a
        // fade/glide/appear sequence so painted boxes never cross the clock.
        let show_crosses = self.geometry.row_align == RowAlign::End
            && (previous_mode == OverflowMode::Show || self.mode == OverflowMode::Show);
        self.entry_anims.clear();
        self.pending_appear.clear();
        let snapshot: Vec<(String, f64, f64, bool)> = self
            .entries
            .iter()
            .map(|entry| (entry.name.clone(), entry.slot, entry.appear, entry.hidden))
            .collect();
        // Mode changes fade out, glide the row, then fade in; ordered phases
        // keep painted applet boxes disjoint on the shared surface. A reveal
        // session ends with the mode switch: its fan-out sits at slots that
        // belong to other applets in the new layout, so those entries fade out
        // first and fade back in at their new slots after the row glides.
        let hide_targets: BTreeSet<String> = snapshot
            .iter()
            .filter(|(name, _, _, hidden)| {
                !*hidden
                    && (hide_now.contains(name)
                        || (self.deactivated.contains(name) && self.effective_hidden(name))
                        || (was_revealed
                            && (fanned.contains(name)
                                || previous.get(name).copied().unwrap_or(false)))
                        || (show_crosses && name != "overflow"))
            })
            .map(|(name, _, _, _)| name.clone())
            .collect();
        let hide_fade_any = out_dur > 0.0
            && snapshot.iter().any(|(name, _, appear, hidden)| {
                !*hidden && hide_targets.contains(name) && *appear > 0.001
            });
        let fade_ms = if hide_fade_any { out_dur } else { 0.0 };
        let stay_glides = snapshot.iter().any(|(name, slot, _, hidden)| {
            if *hidden {
                return false;
            }
            let target = offsets.get(name).copied().unwrap_or(*slot);
            if name == "overflow" {
                return (target - *slot).abs() >= 0.5;
            }
            if hide_targets.contains(name)
                || to_unhide_set.contains(name)
                || already_hidden.contains(name)
            {
                return false;
            }
            (target - *slot).abs() >= 0.5
        });
        let glide_ms = if stay_glides { slot_dur } else { 0.0 };
        let glide_start = now_ms + fade_ms;
        let appear_start = glide_start + glide_ms;
        for (name, slot, appear, hidden) in snapshot {
            let target = offsets.get(&name).copied().unwrap_or(slot);
            if name == "overflow" {
                if !hidden && (target - slot).abs() >= 0.5 {
                    self.entry_anims.insert(
                        name.clone(),
                        EntryAnim {
                            from_slot: slot,
                            to_slot: target,
                            from_appear: appear,
                            to_appear: appear,
                            start_ms: glide_start,
                            slot_dur_ms: slot_dur,
                            appear_dur_ms: 0.0,
                            slot_ease: 0,
                            appear_ease: 0,
                            unhide_at_start: false,
                        },
                    );
                } else if let Some(entry) = self.entry_mut(&name) {
                    entry.slot = target;
                }
                continue;
            }
            if hide_targets.contains(&name) && !hidden {
                let reappears = self.dock_visible
                    && !self.effective_hidden(&name)
                    && (show_crosses
                        || (was_revealed
                            && (fanned.contains(&name)
                                || previous.get(&name).copied().unwrap_or(false))));
                if appear <= 0.001 || out_dur <= 0.0 {
                    if let Some(entry) = self.entry_mut(&name) {
                        entry.hidden = !reappears;
                        entry.suppressed = reappears;
                        entry.appear = 0.0;
                        entry.slot = target;
                    }
                    if reappears {
                        self.pending_appear.insert(
                            name.clone(),
                            PendingAppear {
                                slot: target,
                                start_ms: appear_start,
                                dur_ms: appear_dur,
                            },
                        );
                    }
                } else {
                    if let Some(entry) = self.entry_mut(&name) {
                        entry.suppressed = true;
                        entry.slot = slot;
                        entry.appear = appear;
                    }
                    self.entry_anims.insert(
                        name.clone(),
                        EntryAnim {
                            from_slot: slot,
                            to_slot: slot,
                            from_appear: appear,
                            to_appear: 0.0,
                            start_ms: now_ms,
                            slot_dur_ms: 0.0,
                            appear_dur_ms: out_dur,
                            slot_ease: 0,
                            appear_ease: EASE_CUBIC_IN,
                            unhide_at_start: false,
                        },
                    );
                    if reappears {
                        self.pending_appear.insert(
                            name.clone(),
                            PendingAppear {
                                slot: target,
                                start_ms: appear_start,
                                dur_ms: appear_dur,
                            },
                        );
                    }
                }
                continue;
            }
            if to_unhide_set.contains(&name) {
                if !self.dock_visible {
                    continue;
                }
                if appear_dur <= 0.0 {
                    if let Some(entry) = self.entry_mut(&name) {
                        entry.hidden = false;
                        entry.suppressed = false;
                        entry.slot = target;
                        entry.appear = 1.0;
                    }
                    continue;
                }
                if let Some(entry) = self.entry_mut(&name) {
                    entry.hidden = false;
                    entry.suppressed = true;
                    entry.slot = target;
                    entry.appear = 0.0;
                }
                self.entry_anims.insert(
                    name,
                    EntryAnim {
                        from_slot: target,
                        to_slot: target,
                        from_appear: 0.0,
                        to_appear: 1.0,
                        start_ms: appear_start,
                        slot_dur_ms: 0.0,
                        appear_dur_ms: appear_dur,
                        slot_ease: 0,
                        appear_ease: EASE_OUT_CUBIC,
                        unhide_at_start: true,
                    },
                );
                continue;
            }
            if already_hidden.contains(&name) {
                if self.revealed && !hidden {
                    continue;
                }
                if let Some(entry) = self.entry_mut(&name) {
                    entry.hidden = true;
                    entry.suppressed = false;
                    entry.appear = 0.0;
                    entry.slot = target;
                }
                continue;
            }
            if !hidden && (target - slot).abs() >= 0.5 {
                if let Some(entry) = self.entry_mut(&name) {
                    entry.slot = slot;
                    entry.appear = appear;
                }
                self.entry_anims.insert(
                    name,
                    EntryAnim {
                        from_slot: slot,
                        to_slot: target,
                        from_appear: appear,
                        to_appear: appear,
                        start_ms: glide_start,
                        slot_dur_ms: slot_dur,
                        appear_dur_ms: 0.0,
                        slot_ease: 0,
                        appear_ease: 0,
                        unhide_at_start: false,
                    },
                );
            } else if !hidden && let Some(entry) = self.entry_mut(&name) {
                entry.slot = target;
            }
        }
        if was_revealed {
            self.apply_pending_visible();
        }
        if !self.entry_anims.is_empty() || !self.pending_appear.is_empty() {
            self.settle_after_anim = true;
        }
    }

    pub fn enter_move_mode(&mut self, now_ms: f64) {
        if self.move_mode {
            return;
        }
        self.move_mode = true;
        self.move_dragging = false;
        self.move_snap_pos = None;
        self.collapse_deadline_ms = None;
        self.revealed = false;
        self.revealing = false;
        self.pending_visible.clear();
        self.pending_hide.clear();
        self.entry_anims.clear();
        self.pending_appear.clear();
        self.revealed_entries.clear();
        self.caret_anim = None;
        self.overflow_rot = self.caret_angles.0;
        let _ = now_ms;
        for entry in &mut self.entries {
            if entry.name != "overflow" {
                entry.hidden = true;
                entry.suppressed = true;
                entry.appear = 0.0;
            } else {
                entry.hidden = false;
                entry.suppressed = false;
                entry.appear = 1.0;
            }
        }
        let centre = self.overflow_disc_centre_for(&self.geometry);
        let (x, y) = self.free_margins_for_disc_centre(centre.0, centre.1);
        self.move_x = x;
        self.move_y = y;
        self.fly_from = None;
        self.fly_to = None;
        self.move_exit_deadline_ms = Some(now_ms + self.config.timing.move_mode_timeout.max(0.0));
    }

    pub fn exit_move_mode(&mut self) {
        if !self.move_mode {
            return;
        }
        self.move_mode = false;
        self.move_dragging = false;
        self.move_snap_pos = None;
        self.move_exit_deadline_ms = None;
        self.fly_from = None;
        self.fly_to = None;
        self.entry_anims.clear();
        self.pending_appear.clear();
        self.revealed_entries.clear();
        self.caret_anim = None;
        let revealed = self.revealed;
        self.apply_offsets(revealed);
        let hidden_names = self.hidden_names();
        let dock_visible = self.dock_visible;
        for entry in &mut self.entries {
            let hidden =
                entry.name != "overflow" && (hidden_names.contains(&entry.name) || !dock_visible);
            entry.hidden = hidden;
            entry.suppressed = false;
            entry.appear = if entry.hidden { 0.0 } else { 1.0 };
        }
        self.overflow_rot = if self.revealed {
            self.caret_angles.1
        } else {
            self.caret_angles.0
        };
    }

    pub fn free_margin_keys(&self) -> (&'static str, &'static str) {
        let row_key = match self.geometry.row_axis {
            Axis::X => "left",
            Axis::Y => "top",
        };
        let grow_key = match (self.geometry.grow_axis, self.geometry.grow_dir < 0) {
            (Axis::Y, true) => "bottom",
            (Axis::Y, false) => "top",
            (Axis::X, true) => "right",
            (Axis::X, false) => "left",
        };
        if self.geometry.row_axis == Axis::X {
            (row_key, grow_key)
        } else {
            (grow_key, row_key)
        }
    }

    fn free_margins_for_disc_centre(&self, cx: f64, cy: f64) -> (f64, f64) {
        let size = self.config.layout.icon_size;
        let (w, h) = window_dims(&self.geometry, &self.config);
        let (dx, dy) = disc_origin(&self.geometry, &self.config, w, h);
        if self.geometry.row_axis == Axis::X {
            (
                cx - dx - size / 2.0,
                if self.geometry.grow_dir < 0 {
                    self.screen_h - h + dy + size / 2.0 - cy
                } else {
                    cy - dy - size / 2.0
                },
            )
        } else {
            (
                if self.geometry.grow_dir < 0 {
                    self.screen_w - w + dx + size / 2.0 - cx
                } else {
                    cx - dx - size / 2.0
                },
                cy - dy - size / 2.0,
            )
        }
    }

    pub fn overflow_disc_centre_live(&self) -> (f64, f64) {
        let size = self.config.layout.icon_size;
        let (w, h) = window_dims(&self.geometry, &self.config);
        let (wx, wy) = match self.geometry.row_axis {
            Axis::X => (
                self.move_x,
                if self.geometry.grow_dir < 0 {
                    self.screen_h - self.move_y - h
                } else {
                    self.move_y
                },
            ),
            Axis::Y => (
                if self.geometry.grow_dir < 0 {
                    self.screen_w - self.move_x - w
                } else {
                    self.move_x
                },
                self.move_y,
            ),
        };
        let (dx, dy) = disc_origin(&self.geometry, &self.config, w, h);
        (wx + dx + size / 2.0, wy + dy + size / 2.0)
    }

    pub fn overflow_disc_centre_for(&self, geometry: &DockGeometry) -> (f64, f64) {
        let size = self.config.layout.icon_size;
        let offsets = self.compute_offsets_for(geometry, false);
        let slot = offsets.get("overflow").copied().unwrap_or(0.0);
        let (w, h) = window_dims(geometry, &self.config);
        let margin = geometry.margin;
        let (wx, wy) = match geometry.grow_axis {
            Axis::Y => (
                slot,
                if geometry.grow_dir < 0 {
                    self.screen_h - margin.bottom - h
                } else {
                    margin.top
                },
            ),
            Axis::X => (
                if geometry.grow_dir < 0 {
                    self.screen_w - margin.right - w
                } else {
                    margin.left
                },
                slot,
            ),
        };
        let (dx, dy) = disc_origin(geometry, &self.config, w, h);
        (wx + dx + size / 2.0, wy + dy + size / 2.0)
    }

    pub fn begin_move_drag(&mut self, from_touch: bool, now_ms: f64) {
        if !self.move_mode {
            return;
        }
        self.fly_from = None;
        self.fly_to = None;
        self.move_drag_from_touch = from_touch;
        self.move_drag_last_x = 0.0;
        self.move_drag_last_y = 0.0;
        self.move_exit_deadline_ms = None;
        self.move_drag_base_x = self.move_x;
        self.move_drag_base_y = self.move_y;
        let _ = now_ms;
    }

    pub fn update_move_drag(&mut self, ox: f64, oy: f64) {
        if !self.move_mode {
            return;
        }
        let dead_zone = self.config.appearance.thresholds.drag_dead_zone;
        if !self.move_dragging && ox.abs() <= dead_zone && oy.abs() <= dead_zone {
            return;
        }
        self.move_dragging = true;
        let (x_key, _) = self.free_margin_keys();
        let kx = if x_key == "right" { -1.0 } else { 1.0 };
        let (_, y_key) = self.free_margin_keys();
        let ky = if y_key == "bottom" { -1.0 } else { 1.0 };
        if self.move_drag_from_touch {
            let dx = (ox - self.move_drag_last_x).clamp(-64.0, 64.0);
            let dy = (oy - self.move_drag_last_y).clamp(-64.0, 64.0);
            self.move_drag_last_x = ox;
            self.move_drag_last_y = oy;
            self.move_x += dx * kx;
            self.move_y += dy * ky;
            return;
        }
        let sx = ox + kx * (self.move_x - self.move_drag_base_x);
        let sy = oy + ky * (self.move_y - self.move_drag_base_y);
        self.move_x = self.move_drag_base_x + sx * kx;
        self.move_y = self.move_drag_base_y + sy * ky;
    }

    pub fn nearest_dock_point(&self, cx: f64, cy: f64) -> (String, (f64, f64), f64) {
        let mut best = self.geometry.position.clone();
        let mut best_centre = self.overflow_disc_centre_for(&self.geometry);
        let mut best_dist = f64::INFINITY;
        for position in POSITIONS {
            let geometry = dock_geometry(position, &self.config.layout);
            let centre = self.overflow_disc_centre_for(&geometry);
            let distance = ((centre.0 - cx).powi(2) + (centre.1 - cy).powi(2)).sqrt();
            if distance < best_dist {
                best_dist = distance;
                best = position.to_string();
                best_centre = centre;
            }
        }
        (best, best_centre, best_dist)
    }

    /// Drag release: snap to the nearest placement and persist the candidate.
    pub fn end_move_drag(&mut self, now_ms: f64) -> bool {
        if !self.move_mode {
            return false;
        }
        if !self.move_dragging {
            self.arm_move_timeout(now_ms);
            return false;
        }
        self.move_dragging = false;
        let current = self.overflow_disc_centre_live();
        let (position, centre, _) = self.nearest_dock_point(current.0, current.1);
        self.move_snap_pos = Some(position);
        let target = self.free_margins_for_disc_centre(centre.0, centre.1);
        let dur = self.config.timing.move_snap.max(0.0);
        if dur <= 0.0 {
            self.move_x = target.0;
            self.move_y = target.1;
        } else {
            self.fly_from = Some((self.move_x, self.move_y));
            self.fly_to = Some(target);
            self.fly_start_ms = now_ms;
            self.fly_dur_ms = dur;
        }
        self.arm_move_timeout(now_ms);
        true
    }

    pub fn move_snap_pos(&self) -> Option<&str> {
        self.move_snap_pos.as_deref()
    }

    fn arm_move_timeout(&mut self, now_ms: f64) {
        self.move_exit_deadline_ms = Some(now_ms + self.config.timing.move_mode_timeout.max(0.0));
    }

    /// Double-click commit: exit move mode; report a rebuild when the placement
    /// changed.
    pub fn commit_move(&mut self) -> RowAction {
        if !self.move_mode {
            return RowAction::None;
        }
        self.fly_from = None;
        self.fly_to = None;
        if self
            .move_snap_pos
            .as_ref()
            .is_some_and(|position| position != &self.geometry.position)
        {
            self.move_exit_deadline_ms = None;
            self.move_mode = false;
            self.move_dragging = false;
            RowAction::RebuildDock
        } else {
            self.exit_move_mode();
            RowAction::ExitMoveMode
        }
    }

    /// Advance timed row behaviour for one timestamp.
    pub fn tick(&mut self, now_ms: f64) -> RowAction {
        self.last_now_ms = now_ms;
        self.advance_fly(now_ms);
        self.advance_animations(now_ms);
        if let Some(deadline) = self.move_exit_deadline_ms
            && now_ms >= deadline
            && self.move_mode
            && !self.move_dragging
        {
            self.move_exit_deadline_ms = None;
            if self
                .move_snap_pos
                .as_ref()
                .is_some_and(|position| position != &self.geometry.position)
            {
                self.move_mode = false;
                self.move_dragging = false;
                return RowAction::RebuildDock;
            }
            self.exit_move_mode();
            return RowAction::ExitMoveMode;
        }
        if let Some(deadline) = self.collapse_deadline_ms
            && now_ms >= deadline
        {
            self.collapse_deadline_ms = None;
            if self.move_mode || !self.revealed || self.has_keeper() {
                self.refresh_session(now_ms);
            } else {
                self.collapse(now_ms);
            }
        }
        if self.revealing && self.entry_anims.is_empty() && self.caret_anim.is_none() {
            self.revealing = false;
            if self.revealed {
                self.refresh_session(now_ms);
            } else {
                return RowAction::Collapse;
            }
        }
        if self.settle_after_anim
            && !self.revealing
            && self.entry_anims.is_empty()
            && self.pending_appear.is_empty()
            && self.caret_anim.is_none()
        {
            self.settle_after_anim = false;
            return RowAction::SettleBand;
        }
        RowAction::None
    }

    fn advance_fly(&mut self, now_ms: f64) {
        let (Some(from), Some(to)) = (self.fly_from, self.fly_to) else {
            return;
        };
        let progress = if self.fly_dur_ms <= 0.0 {
            1.0
        } else {
            ((now_ms - self.fly_start_ms) / self.fly_dur_ms).clamp(0.0, 1.0)
        };
        let eased = if progress < 0.5 {
            2.0 * progress * progress
        } else {
            1.0 - (-2.0 * progress + 2.0).powi(2) / 2.0
        };
        self.move_x = from.0 + (to.0 - from.0) * eased;
        self.move_y = from.1 + (to.1 - from.1) * eased;
        if progress >= 1.0 {
            self.move_x = to.0;
            self.move_y = to.1;
            self.fly_from = None;
            self.fly_to = None;
        }
    }

    pub fn free_margins(&self) -> (f64, f64) {
        (self.move_x, self.move_y)
    }

    pub fn set_free_margins(&mut self, x: f64, y: f64) {
        self.move_x = x;
        self.move_y = y;
    }

    pub fn set_applet_attention(&mut self, name: &str, active: bool) {
        self.attention.insert(name.to_string(), active);
    }

    pub fn set_dock_visible(&mut self, visible: bool, now_ms: f64) {
        if self.dock_visible == visible {
            return;
        }
        self.dock_visible = visible;
        self.ghosted = !visible;
        if visible {
            let revealed = self.revealed;
            self.apply_offsets(revealed);
            let hidden_names = self.hidden_names();
            for entry in &mut self.entries {
                let hidden = entry.name != "overflow" && hidden_names.contains(&entry.name);
                entry.hidden = hidden;
                entry.suppressed = false;
                entry.appear = if hidden { 0.0 } else { 1.0 };
            }
            self.refresh_session(now_ms);
        } else {
            self.revealed = false;
            self.revealing = false;
            self.pending_visible.clear();
            self.pending_hide.clear();
            self.entry_anims.clear();
            self.pending_appear.clear();
            self.revealed_entries.clear();
            self.collapse_deadline_ms = None;
            self.overflow_rot = self.caret_angles.0;
            for entry in &mut self.entries {
                entry.hidden = true;
                entry.suppressed = true;
                entry.appear = 0.0;
            }
        }
    }

    /// Slots currently displayed (including overflow and revealed icons).
    pub fn displayed_entries(&self) -> Vec<&RowEntry> {
        self.entries
            .iter()
            .filter(|entry| !entry.hidden && !self.ghosted)
            .collect()
    }

    /// Earliest pending row timer, in milliseconds.
    pub fn next_deadline_ms(&self, now_ms: f64) -> Option<f64> {
        let framerate = self.config.timing.framerate;
        let fly_end = self.fly_to.map(|_| self.fly_start_ms + self.fly_dur_ms);
        let anim_end = self
            .entry_anims
            .values()
            .map(|anim| anim.start_ms + anim.slot_dur_ms.max(anim.appear_dur_ms))
            .min_by(|a, b| a.total_cmp(b));
        let pending_start = self
            .pending_appear
            .values()
            .map(|appear| appear.start_ms)
            .min_by(|a, b| a.total_cmp(b));
        let caret_end = self.caret_anim.map(|anim| anim.start_ms + anim.dur_ms);
        let fly_frame = self.fly_to.and_then(|_| {
            crate::live::frame_deadline_ms(self.fly_start_ms, self.fly_dur_ms, now_ms, framerate)
        });
        let anim_frame = self
            .entry_anims
            .values()
            .filter_map(|anim| {
                crate::live::frame_deadline_ms(
                    anim.start_ms,
                    anim.slot_dur_ms.max(anim.appear_dur_ms),
                    now_ms,
                    framerate,
                )
            })
            .min_by(|a, b| a.total_cmp(b));
        let caret_frame = self.caret_anim.and_then(|anim| {
            crate::live::frame_deadline_ms(anim.start_ms, anim.dur_ms, now_ms, framerate)
        });
        [
            self.collapse_deadline_ms,
            self.move_exit_deadline_ms,
            pending_start,
            fly_end,
            anim_end,
            caret_end,
            fly_frame,
            anim_frame,
            caret_frame,
        ]
        .into_iter()
        .flatten()
        .filter(|value| value.is_finite())
        .min_by(|a, b| a.total_cmp(b))
    }

    pub fn debug_snap_info(&self) -> String {
        let current = self.overflow_disc_centre_live();
        let mut lines = vec![format!("live=({:.0},{:.0})", current.0, current.1)];
        let mut best = self.geometry.position.clone();
        let mut best_dist = f64::INFINITY;
        for position in POSITIONS {
            let geometry = dock_geometry(position, &self.config.layout);
            let centre = self.overflow_disc_centre_for(&geometry);
            let distance = ((centre.0 - current.0).powi(2) + (centre.1 - current.1).powi(2)).sqrt();
            lines.push(format!(
                "{position}=({:.0},{:.0}) d={distance:.0}",
                centre.0, centre.1
            ));
            if distance < best_dist {
                best_dist = distance;
                best = position.to_string();
            }
        }
        lines.push(format!("nearest={best} ({best_dist:.0}px)"));
        lines.join("\n")
    }

    pub fn debug_info(&self) -> String {
        let hidden = self.hidden_names();
        let offsets: Vec<String> = self
            .entries
            .iter()
            .map(|entry| format!("{}={:.0}", entry.name, entry.slot))
            .collect();
        let pending_visible: Vec<String> = self.pending_visible.iter().cloned().collect();
        let cursor_inside: Vec<String> = self.cursor_inside.iter().cloned().collect();
        let panel_open: Vec<String> = self.panel_open.iter().cloned().collect();
        format!(
            "pos={} | mode={} | moveMode={} dragging={} | revealed={} revealing={} | overflowPanel={} | hidden=[{}] | pendingVisible=[{}] | cursorInside=[{}] | panelOpenSet=[{}] | offsets={}",
            self.geometry.position,
            self.mode.as_str(),
            self.move_mode,
            self.move_dragging,
            self.revealed,
            self.revealing,
            self.overflow_panel_open,
            hidden.join(","),
            pending_visible.join(","),
            cursor_inside.join(","),
            panel_open.join(","),
            offsets.join(" ")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DockConfig;

    fn row(config: DockConfig, position: &str, mode: OverflowMode) -> DockRow {
        DockRow::new(config, position, mode, 1440.0, 900.0)
    }

    fn fixture_row() -> DockRow {
        let config = DockConfig::default();
        let mut row = DockRow::with_applets(
            config,
            vec![
                "performance".into(),
                "battery".into(),
                "media".into(),
                "volume".into(),
                "brightness".into(),
                "screengrab".into(),
                "wifi".into(),
                "bluetooth".into(),
                "workspaces".into(),
                "keyboard".into(),
                "lockSession".into(),
                "power".into(),
            ],
            "bottom-middle",
            OverflowMode::Auto,
            1440.0,
            900.0,
        );
        row.initial_layout();
        row
    }

    #[test]
    fn auto_mode_parks_status_and_dial_applets_then_reveals() {
        let mut row = fixture_row();
        assert!(row.effective_hidden("battery"));
        assert!(row.effective_hidden("volume"));
        assert!(row.effective_hidden("brightness"));
        assert!(!row.effective_hidden("wifi"));
        row.set_applet_hidden("wifi", true);
        assert!(row.effective_hidden("wifi"));
        let hidden_before = row.hidden_names();
        assert!(hidden_before.contains(&"wifi".to_string()));
        let overflow_slot = row.entry("overflow").unwrap().slot;
        assert_eq!(row.entry("volume").unwrap().slot, overflow_slot);
        assert!(row.begin_reveal(0.0));
        assert!(row.is_revealed());
        assert!(row.is_revealing());
        assert!(!row.entry("volume").unwrap().hidden);
        row.tick(300.0);
        assert!(row.entry("volume").unwrap().slot > row.entry("overflow").unwrap().slot);
        row.complete_session(300.0);
        assert!(!row.is_revealing());
        assert!(row.has_collapse_deadline());
    }

    #[test]
    fn reveal_idle_collapses_only_when_no_keeper_remains() {
        let mut row = fixture_row();
        row.begin_reveal(0.0);
        row.complete_session(0.0);
        let idle = row.config().timing.overflow_idle;
        assert_eq!(row.tick(idle - 1.0), RowAction::None);
        assert!(row.is_revealed());
        row.cursor_enter("volume", 100.0);
        assert_eq!(row.tick(idle + 50.0), RowAction::None);
        row.cursor_leave("volume", idle + 60.0);
        let deadline = row.collapse_deadline_ms.unwrap();
        assert_eq!(row.tick(deadline), RowAction::None);
        assert!(!row.is_revealed());
        assert!(row.is_revealing());
        assert_eq!(row.tick(deadline + 600.0), RowAction::Collapse);
        row.complete_session(deadline + 600.0);
        assert!(row.entry("volume").unwrap().hidden);
        assert_eq!(
            row.entry("volume").unwrap().slot,
            row.entry("overflow").unwrap().slot
        );
    }

    #[test]
    fn auto_mode_parks_dial_applets_at_every_position_and_show_mode_never_reveals() {
        let config = DockConfig::default();
        let applets: Vec<String> = ["battery", "volume", "brightness", "wifi"]
            .into_iter()
            .map(String::from)
            .collect();
        for position in crate::layout::POSITIONS {
            let mut auto = DockRow::with_applets(
                config.clone(),
                applets.clone(),
                position,
                OverflowMode::Auto,
                1440.0,
                900.0,
            );
            auto.initial_layout();
            for name in ["battery", "volume", "brightness"] {
                assert!(auto.effective_hidden(name), "{position} auto hides {name}");
            }
            assert!(!auto.effective_hidden("wifi"), "{position} auto keeps wifi");
            assert!(auto.begin_reveal(0.0), "{position} auto reveals");

            let mut show = DockRow::with_applets(
                config.clone(),
                applets.clone(),
                position,
                OverflowMode::Show,
                1440.0,
                900.0,
            );
            show.initial_layout();
            assert!(
                show.hidden_names().is_empty(),
                "{position} show parks nothing"
            );
            assert!(show.entries().iter().all(|entry| !entry.hidden));
            assert!(!show.begin_reveal(0.0), "{position} show has no reveal");
            assert!(!show.is_revealed());
        }
    }

    #[test]
    fn show_mode_orders_applets_before_overflow_on_every_position() {
        let config = DockConfig::default();
        for (screen_w, screen_h) in [(1440.0, 900.0), (900.0, 1440.0)] {
            for position in crate::layout::POSITIONS {
                let mut row = DockRow::new(
                    config.clone(),
                    position,
                    OverflowMode::Show,
                    screen_w,
                    screen_h,
                );
                row.initial_layout();
                row.settle_animations();
                let geometry = row.geometry().clone();
                let mut expected: Vec<String> = config.applets.clone();
                expected.push("overflow".to_string());
                let slots = row_offsets(
                    &geometry,
                    expected.len(),
                    screen_w,
                    screen_h,
                    &config.layout,
                );
                let offsets = row.compute_offsets_for(&geometry, false);
                for (name, slot) in expected.iter().zip(slots.iter()) {
                    assert_eq!(
                        offsets[name], *slot,
                        "{position} {screen_w}x{screen_h} {name} slot"
                    );
                    let entry = row.entry(name).unwrap();
                    assert!(!entry.hidden, "{position} {name} visible in show");
                    assert_eq!(entry.slot, *slot, "{position} {name} entry slot");
                }
                let mut painted: Vec<(f64, String)> = expected
                    .iter()
                    .map(|name| (offsets[name], name.clone()))
                    .collect();
                painted.sort_by(|a, b| a.0.total_cmp(&b.0));
                let order: Vec<String> = painted.into_iter().map(|(_, name)| name).collect();
                assert_eq!(
                    order, expected,
                    "{position} {screen_w}x{screen_h} show order"
                );
                assert_eq!(offsets["overflow"], *slots.last().unwrap());
            }
        }
    }

    #[test]
    fn show_mode_keeps_deactivated_applets_parked_with_ordered_visible_applets() {
        let config = DockConfig::default();
        for position in crate::layout::POSITIONS {
            let mut row = DockRow::new(config.clone(), position, OverflowMode::Show, 1440.0, 900.0);
            row.initial_layout();
            row.set_applet_deactivated("workspaces", true);
            row.set_applet_deactivated("keyboard", true);
            row.settle_animations();
            let geometry = row.geometry().clone();
            let visible: Vec<String> = config
                .applets
                .iter()
                .filter(|name| *name != "workspaces" && *name != "keyboard")
                .cloned()
                .collect();
            let mut expected: Vec<String> = visible.clone();
            expected.push("overflow".to_string());
            let slots = row_offsets(&geometry, expected.len(), 1440.0, 900.0, &config.layout);
            let offsets = row.compute_offsets_for(&geometry, false);
            let overflow_slot = offsets["overflow"];
            for name in ["workspaces", "keyboard"] {
                assert_eq!(
                    offsets[name], overflow_slot,
                    "{position} {name} parks at overflow"
                );
                let entry = row.entry(name).unwrap();
                assert!(entry.hidden, "{position} {name} stays hidden");
                assert_eq!(entry.slot, overflow_slot);
            }
            for (name, slot) in expected.iter().zip(slots.iter()) {
                assert_eq!(
                    offsets[name], *slot,
                    "{position} {name} visible slot with deactivated hidden"
                );
                assert!(!row.entry(name).unwrap().hidden);
            }
            let mut painted: Vec<(f64, String)> = expected
                .iter()
                .map(|name| (offsets[name], name.clone()))
                .collect();
            painted.sort_by(|a, b| a.0.total_cmp(&b.0));
            let order: Vec<String> = painted.into_iter().map(|(_, name)| name).collect();
            assert_eq!(order, expected, "{position} hidden show order");
        }
    }

    #[test]
    fn auto_and_hide_modes_keep_overflow_anchor_and_fan_direction_parity() {
        let config = DockConfig::default();
        let applets: Vec<String> = ["performance", "battery", "wifi"]
            .into_iter()
            .map(String::from)
            .collect();
        let icon = config.layout.icon_size;
        let spacing = config.layout.spacing;
        let step = icon + spacing;
        for position in crate::layout::POSITIONS {
            let mut auto = DockRow::with_applets(
                config.clone(),
                applets.clone(),
                position,
                OverflowMode::Auto,
                1440.0,
                900.0,
            );
            auto.initial_layout();
            auto.settle_animations();
            let geometry = auto.geometry().clone();
            let end = geometry.row_align == RowAlign::End;
            let collapsed = auto.compute_offsets_for(&geometry, false);
            if end {
                assert_eq!(collapsed["performance"], collapsed["overflow"] + step);
                assert_eq!(collapsed["wifi"], collapsed["overflow"] + 2.0 * step);
            } else {
                assert_eq!(collapsed["overflow"], collapsed["wifi"] + step);
            }
            assert_eq!(collapsed["battery"], collapsed["overflow"]);
            assert!(auto.begin_reveal(0.0));
            auto.complete_session(0.0);
            let revealed = auto.compute_offsets_for(&geometry, true);
            if end {
                assert_eq!(revealed["battery"], revealed["overflow"] - step);
                assert!(revealed["battery"] < revealed["overflow"]);
                assert!(revealed["overflow"] < revealed["performance"]);
                assert!(revealed["performance"] < revealed["wifi"]);
            } else {
                assert_eq!(revealed["battery"], revealed["overflow"] + step);
                assert!(revealed["performance"] < revealed["wifi"]);
                assert!(revealed["wifi"] < revealed["overflow"]);
                assert!(revealed["overflow"] < revealed["battery"]);
            }

            let mut hide = DockRow::with_applets(
                config.clone(),
                applets.clone(),
                position,
                OverflowMode::Hide,
                1440.0,
                900.0,
            );
            hide.initial_layout();
            hide.settle_animations();
            let collapsed = hide.compute_offsets_for(&geometry, false);
            for name in ["performance", "battery", "wifi"] {
                assert_eq!(collapsed[name], collapsed["overflow"]);
            }
            assert!(hide.begin_reveal(0.0));
            hide.complete_session(0.0);
            let revealed = hide.compute_offsets_for(&geometry, true);
            for (index, name) in ["performance", "battery", "wifi"].into_iter().enumerate() {
                let expected = if end {
                    revealed["overflow"] - step * (index as f64 + 1.0)
                } else {
                    revealed["overflow"] + step * (index as f64 + 1.0)
                };
                assert_eq!(
                    revealed[name], expected,
                    "{position} hide reveal fan for {name}"
                );
            }
            if end {
                assert!(revealed["wifi"] < revealed["battery"]);
                assert!(revealed["battery"] < revealed["performance"]);
                assert!(revealed["performance"] < revealed["overflow"]);
            } else {
                assert!(revealed["overflow"] < revealed["performance"]);
                assert!(revealed["performance"] < revealed["battery"]);
                assert!(revealed["battery"] < revealed["wifi"]);
            }
        }
    }

    #[test]
    fn show_mode_transitions_settle_in_expected_order_across_positions() {
        let config = DockConfig::default();
        for position in crate::layout::POSITIONS {
            for from in [OverflowMode::Auto, OverflowMode::Hide] {
                let mut row = DockRow::new(config.clone(), position, from, 1440.0, 900.0);
                row.initial_layout();
                row.settle_animations();
                if row.begin_reveal(0.0) {
                    row.complete_session(0.0);
                }
                row.set_mode(OverflowMode::Show, 100.0);
                let mut t = 100.0;
                for _ in 0..500 {
                    row.tick(t);
                    if !row.is_animating() && !row.is_revealing() {
                        break;
                    }
                    let next = row.next_deadline_ms(t).expect("transition frame deadline");
                    assert!(next > t, "stalled transition {position} {from:?}");
                    t = next;
                }
                assert!(!row.is_animating(), "{position} {from:?}->show settled");
                let geometry = row.geometry().clone();
                let offsets = row.compute_offsets_for(&geometry, row.revealed);
                let expected: Vec<String> = config
                    .applets
                    .iter()
                    .cloned()
                    .chain(["overflow".to_string()])
                    .collect();
                let mut painted: Vec<(f64, String)> = expected
                    .iter()
                    .map(|name| (offsets[name], name.clone()))
                    .collect();
                painted.sort_by(|a, b| a.0.total_cmp(&b.0));
                let order: Vec<String> = painted.into_iter().map(|(_, name)| name).collect();
                assert_eq!(order, expected, "{position} {from:?}->show order");
                for name in &expected {
                    let entry = row.entry(name).unwrap();
                    assert!(!entry.hidden, "{position} {from:?}->show {name} visible");
                    assert_eq!(entry.slot, offsets[name]);
                    assert_eq!(entry.appear, 1.0);
                }
            }
        }
    }

    #[test]
    fn mode_switches_override_rules_and_save_handled_by_host() {
        let mut row = fixture_row();
        row.set_mode(OverflowMode::Show, 0.0);
        assert!(!row.effective_hidden("volume"));
        assert!(!row.effective_hidden("wifi"));
        assert!(!row.entry("wifi").unwrap().hidden);
        row.set_mode(OverflowMode::Hide, 0.0);
        row.settle_animations();
        assert!(row.effective_hidden("wifi"));
        assert!(row.entry("wifi").unwrap().hidden);
        row.set_applet_deactivated("wifi", true);
        row.set_mode(OverflowMode::Show, 0.0);
        row.settle_animations();
        assert!(row.effective_hidden("wifi"));
    }

    #[test]
    fn mode_change_animates_hidden_and_added_applets_to_final_layout() {
        let mut row = fixture_row();
        let icon = row.config().layout.icon_size;
        let volume_start = row.entry("volume").unwrap().slot;
        let wifi_start = row.entry("wifi").unwrap().slot;
        let overflow_start = row.entry("overflow").unwrap().slot;
        row.set_mode(OverflowMode::Show, 100.0);
        let show_targets = row.compute_offsets_for(&row.geometry.clone(), false);
        assert!(row.is_animating());
        assert!(row.next_deadline_ms(100.0).is_some());
        let volume = row.entry("volume").unwrap();
        assert!(!volume.hidden);
        assert!(volume.suppressed);
        assert_eq!(volume.appear, 0.0);
        assert_eq!(volume.slot, show_targets["volume"]);

        row.tick(250.0);
        let volume = row.entry("volume").unwrap();
        assert_eq!(volume.appear, 0.0);
        let wifi = row.entry("wifi").unwrap();
        let wifi_target = show_targets["wifi"];
        assert!(
            wifi.slot > wifi_start.min(wifi_target) && wifi.slot < wifi_start.max(wifi_target),
            "staying entry glides while added entries wait: slot={} start={} target={}",
            wifi.slot,
            wifi_start,
            wifi_target
        );

        row.tick(550.0);
        let volume = row.entry("volume").unwrap();
        assert!(volume.appear > 0.0 && volume.appear < 1.0);
        assert_eq!(volume.slot, show_targets["volume"]);

        row.tick(800.0);
        let volume = row.entry("volume").unwrap();
        assert!(!row.is_animating());
        assert!(!volume.suppressed);
        assert_eq!(volume.appear, 1.0);
        assert_eq!(volume.slot, show_targets["volume"]);
        assert!(row.next_deadline_ms(800.0).is_none());

        row.set_mode(OverflowMode::Hide, 1_000.0);
        let hide_targets = row.compute_offsets_for(&row.geometry.clone(), false);
        assert!(row.is_animating());
        let wifi = row.entry("wifi").unwrap();
        assert!(!wifi.hidden);
        assert!(wifi.suppressed);
        assert_eq!(wifi.appear, 1.0);
        assert_eq!(wifi.slot, show_targets["wifi"]);
        assert_eq!(
            row.entry("overflow").unwrap().slot,
            show_targets["overflow"]
        );
        row.tick(1_300.0);
        let wifi = row.entry("wifi").unwrap();
        assert!(wifi.appear > 0.0 && wifi.appear < 1.0);
        assert_eq!(wifi.slot, show_targets["wifi"]);
        assert_eq!(
            row.entry("overflow").unwrap().slot,
            show_targets["overflow"]
        );
        row.tick(1_750.0);
        assert!(row.entry("wifi").unwrap().hidden);
        let overflow = row.entry("overflow").unwrap();
        assert!(overflow.slot < show_targets["overflow"]);
        assert!(overflow.slot > hide_targets["overflow"]);
        row.tick(2_000.0);
        assert!(!row.is_animating());
        for name in ["performance", "battery", "volume", "wifi"] {
            let entry = row.entry(name).unwrap();
            assert!(entry.hidden, "{name} must park after fade out");
            assert_eq!(entry.appear, 0.0);
            assert_eq!(entry.slot, hide_targets[name]);
        }
        let overflow = row.entry("overflow").unwrap();
        assert!(!overflow.hidden);
        assert_eq!(overflow.appear, 1.0);
        assert!(row.next_deadline_ms(2_000.0).is_none());
        assert_eq!(
            row.target_band(icon).unwrap().1 - row.target_band(icon).unwrap().0,
            icon
        );

        row.set_mode(OverflowMode::Auto, 2_200.0);
        assert!(row.is_animating());
        assert!(row.entry("volume").unwrap().hidden);
        assert!(!row.entry("wifi").unwrap().hidden);
        assert!(row.entry("wifi").unwrap().suppressed);
        assert_eq!(row.entry("wifi").unwrap().appear, 0.0);
        row.tick(2_350.0);
        assert!(row.is_animating());
        assert!(row.entry("wifi").unwrap().appear == 0.0);
        row.tick(2_700.0);
        assert!(row.is_animating());
        let appear = row.entry("wifi").unwrap().appear;
        assert!(appear > 0.0 && appear < 1.0);
        row.tick(2_900.0);
        assert!(!row.is_animating());
        assert!(row.entry("volume").unwrap().hidden);
        assert!(!row.entry("wifi").unwrap().hidden);
        assert!(!row.entry("wifi").unwrap().suppressed);
        assert_eq!(row.entry("wifi").unwrap().appear, 1.0);
        let _ = (volume_start, overflow_start);
    }

    #[test]
    fn mode_transitions_keep_painted_boxes_disjoint_and_match_settled_render() {
        let config = DockConfig::default();
        let icon = config.layout.icon_size;
        let modes = [OverflowMode::Show, OverflowMode::Hide, OverflowMode::Auto];
        for position in crate::layout::POSITIONS {
            for from in modes {
                for to in modes {
                    let mut row = DockRow::with_applets(
                        config.clone(),
                        config.applets.clone(),
                        position,
                        from,
                        1440.0,
                        900.0,
                    );
                    row.initial_layout();
                    row.settle_animations();
                    row.set_mode(to, 0.0);
                    let mut t = 0.0_f64;
                    loop {
                        row.tick(t);
                        let mut painted: Vec<(String, f64)> = row
                            .entries()
                            .iter()
                            .filter(|entry| !entry.hidden && entry.appear > 0.001)
                            .map(|entry| (entry.name.clone(), entry.slot))
                            .collect();
                        painted.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
                        for pair in painted.windows(2) {
                            assert!(
                                pair[1].1 >= pair[0].1 + icon - 0.5,
                                "{position} {from:?}->{to:?} t={t}: {} at {} overlaps {} at {}",
                                pair[0].0,
                                pair[0].1,
                                pair[1].0,
                                pair[1].1
                            );
                        }
                        let done = !row.is_animating();
                        if done {
                            break;
                        }
                        let deadline = row
                            .next_deadline_ms(t)
                            .expect("animating transition exposes a frame deadline");
                        assert!(deadline > t, "transition deadline must advance");
                        t = deadline;
                        assert!(t <= 2_000.0, "transition did not settle");
                    }
                    let settled = row.entries().to_vec();
                    let final_offsets = row.compute_offsets_for(row.geometry(), row.revealed);
                    let hidden = row.hidden_names();
                    for entry in &settled {
                        assert_eq!(entry.slot, final_offsets[&entry.name]);
                        if entry.name != "overflow" && hidden.contains(&entry.name) {
                            assert!(entry.hidden);
                            assert_eq!(entry.appear, 0.0);
                        } else {
                            assert!(!entry.hidden);
                            assert_eq!(entry.appear, 1.0);
                            assert!(!entry.suppressed);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn mode_switch_during_reveal_settles_disjoint_without_crossing() {
        let config = DockConfig::default();
        let icon = config.layout.icon_size;
        let modes = [OverflowMode::Show, OverflowMode::Hide, OverflowMode::Auto];
        for position in crate::layout::POSITIONS {
            for from in modes {
                for to in modes {
                    if from == to {
                        continue;
                    }
                    let mut row = DockRow::with_applets(
                        config.clone(),
                        config.applets.clone(),
                        position,
                        from,
                        1440.0,
                        900.0,
                    );
                    row.initial_layout();
                    row.settle_animations();
                    if row.begin_reveal(0.0) {
                        row.complete_session(0.0);
                    }
                    row.set_mode(to, 100.0);
                    let mut t = 100.0_f64;
                    loop {
                        row.tick(t);
                        let mut painted: Vec<(String, f64)> = row
                            .entries()
                            .iter()
                            .filter(|entry| !entry.hidden && entry.appear > 0.001)
                            .map(|entry| (entry.name.clone(), entry.slot))
                            .collect();
                        painted.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
                        for pair in painted.windows(2) {
                            assert!(
                                pair[1].1 >= pair[0].1 + icon - 0.5,
                                "{position} {from:?}->{to:?} t={t}: {} ({}) overlaps {} ({})",
                                pair[0].0,
                                pair[0].1,
                                pair[1].0,
                                pair[1].1
                            );
                        }
                        if !row.is_animating()
                            && !row.is_revealing()
                            && row.collapse_deadline_ms.is_none()
                        {
                            break;
                        }
                        let next = row.next_deadline_ms(t).or(row.collapse_deadline_ms);
                        let Some(next) = next else { break };
                        assert!(next > t || t > 5_000.0, "stalled at {t}");
                        t = next;
                        assert!(t <= 5_000.0, "transition did not settle");
                    }
                    let offsets = row.compute_offsets_for(row.geometry(), row.revealed);
                    let hidden = row.hidden_names();
                    for entry in row.entries() {
                        assert!(
                            (entry.slot - offsets[&entry.name]).abs() < 0.5,
                            "{position} {from:?}->{to:?}: {} at {} expected {}",
                            entry.name,
                            entry.slot,
                            offsets[&entry.name]
                        );
                        if entry.name != "overflow" && hidden.contains(&entry.name) {
                            assert!(
                                entry.hidden,
                                "{position} {from:?}->{to:?}: {} not hidden",
                                entry.name
                            );
                        } else {
                            assert!(
                                !entry.hidden,
                                "{position} {from:?}->{to:?}: {} hidden",
                                entry.name
                            );
                            assert_eq!(entry.appear, 1.0);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn show_mode_during_reveal_ends_the_session_and_rehomes_fanout() {
        let mut row = fixture_row();
        row.begin_reveal(0.0);
        row.complete_session(0.0);
        assert!(row.is_revealed());
        let slot = row.entry("volume").unwrap().slot;
        row.set_mode(OverflowMode::Show, 100.0);
        assert!(!row.is_revealed());
        assert!(row.is_animating());
        assert!(row.pending_visible.is_empty());
        assert!(!row.entry("volume").unwrap().hidden);
        assert_eq!(row.entry("volume").unwrap().slot, slot);
        row.settle_animations();
        let offsets = row.compute_offsets_for(row.geometry(), row.revealed);
        assert_eq!(row.entry("volume").unwrap().slot, offsets["volume"]);
        assert_eq!(row.entry("overflow").unwrap().slot, offsets["overflow"]);
        assert_eq!(row.entry("volume").unwrap().appear, 1.0);
    }

    #[test]
    fn deactivated_applets_never_fan_out_in_reveal() {
        let mut row = fixture_row();
        row.set_applet_deactivated("volume", true);
        row.begin_reveal(0.0);
        assert!(
            !row.hidden_names().contains(&"volume".to_string())
                || row.entry("volume").unwrap().slot == row.entry("overflow").unwrap().slot
        );
        assert!(row.entry("volume").unwrap().hidden);
    }

    #[test]
    fn move_mode_drag_touch_uses_increments_and_pointer_uses_absolute() {
        let config = DockConfig::default();
        let mut row = row(config, "bottom-middle", OverflowMode::Auto);
        row.initial_layout();
        row.enter_move_mode(0.0);
        assert!(row.is_move_mode());
        assert!(row.entry("volume").is_none() || row.entry("volume").unwrap().hidden);
        assert!(!row.entry("overflow").unwrap().hidden);
        let start = row.free_margins();
        row.begin_move_drag(true, 0.0);
        row.update_move_drag(2.0, 1.0);
        assert!(!row.is_moving_drag());
        row.update_move_drag(20.0, 10.0);
        assert!(row.is_moving_drag());
        let after_touch = row.free_margins();
        assert_eq!(after_touch.0, start.0 + 20.0);
        assert_eq!(after_touch.1, start.1 - 10.0);
        row.update_move_drag(200.0, 10.0);
        let clamped = row.free_margins();
        assert_eq!(clamped.0, after_touch.0 + 64.0);

        let mut pointer = row;
        pointer.exit_move_mode();
        pointer.enter_move_mode(0.0);
        let base = pointer.free_margins();
        pointer.begin_move_drag(false, 0.0);
        pointer.update_move_drag(30.0, 20.0);
        let after = pointer.free_margins();
        assert_eq!(after.0, base.0 + 30.0);
        assert_eq!(after.1, base.1 - 20.0);
        pointer.update_move_drag(0.0, 0.0);
        assert_eq!(pointer.free_margins(), after);
    }

    #[test]
    fn move_release_snaps_nearest_and_commit_reports_rebuild() {
        let config = DockConfig::default();
        let mut row = row(config, "bottom-middle", OverflowMode::Auto);
        row.initial_layout();
        row.enter_move_mode(0.0);
        let (start_x, start_y) = row.free_margins();
        row.begin_move_drag(false, 0.0);
        row.update_move_drag(0.0, -800.0);
        assert!(row.end_move_drag(0.0));
        let snapped = row.move_snap_pos().unwrap().to_string();
        assert_eq!(snapped, "top-middle");
        assert_eq!(row.free_margins().0, start_x);
        assert!(row.free_margins().1 > start_y);
        assert_eq!(row.commit_move(), RowAction::RebuildDock);
        assert!(!row.is_move_mode());
    }

    #[test]
    fn move_timeout_exits_and_rebuild_reports_on_changed_position() {
        let config = DockConfig::default();
        let mut row = row(config, "bottom-middle", OverflowMode::Auto);
        row.initial_layout();
        row.enter_move_mode(0.0);
        let timeout = row.config().timing.move_mode_timeout;
        assert_eq!(row.tick(timeout - 1.0), RowAction::None);
        assert_eq!(row.tick(timeout), RowAction::ExitMoveMode);
        assert!(!row.is_move_mode());
    }

    #[test]
    fn dock_visibility_ghosts_and_restores_effective_row() {
        let mut row = fixture_row();
        row.set_dock_visible(false, 0.0);
        assert!(row.is_ghosted());
        assert!(row.displayed_entries().is_empty());
        row.set_dock_visible(true, 100.0);
        assert!(!row.is_ghosted());
        assert!(!row.displayed_entries().is_empty());
        assert!(row.entry("volume").unwrap().hidden);
        assert!(!row.entry("wifi").unwrap().hidden);
    }

    #[test]
    fn right_corner_dock_places_overflow_first_and_fans_inboard() {
        let config = DockConfig::default();
        let mut row = DockRow::with_applets(
            config,
            vec!["wifi".into(), "volume".into()],
            "bottom-right",
            OverflowMode::Auto,
            1440.0,
            900.0,
        );
        row.initial_layout();
        let visible = row.visible_names();
        assert_eq!(visible, vec!["wifi"]);
        let offsets = row.compute_offsets_for(row.geometry(), false);
        assert!(offsets["overflow"] < offsets["wifi"]);
        row.begin_reveal(0.0);
        let revealed = row.compute_offsets_for(row.geometry(), true);
        assert!(revealed["volume"] < revealed["overflow"]);
        assert!(revealed["wifi"] > revealed["overflow"]);
    }

    #[test]
    fn move_mode_margin_resets_to_current_placement_after_screen_size_change() {
        let config = DockConfig::default();
        let mut row = DockRow::with_applets(
            config.clone(),
            vec!["volume".into(), "wifi".into()],
            "top-right",
            OverflowMode::Show,
            1440.0,
            900.0,
        );
        row.initial_layout();
        row.enter_move_mode(0.0);
        row.set_free_margins(200.0, 100.0);
        assert_eq!(row.free_margins(), (200.0, 100.0));
        row.set_screen_size(900.0, 1440.0);
        assert!(row.is_move_mode());
        assert_eq!(
            row.geometry().position,
            "top-right",
            "position stays user-set"
        );
        let geometry = row.geometry().clone();
        let centre = row.overflow_disc_centre_for(&geometry);
        let expected = row.free_margins_for_disc_centre(centre.0, centre.1);
        assert_eq!(row.free_margins(), expected);
        assert_ne!(
            row.free_margins(),
            (200.0, 100.0),
            "stale drag offset dropped"
        );
        row.exit_move_mode();
        let offsets = row.compute_offsets_for(&row.geometry().clone(), false);
        assert_eq!(row.entry("wifi").unwrap().slot, offsets["wifi"]);
        assert!(row.entry("wifi").unwrap().slot < 900.0);
    }

    #[test]
    fn panel_open_defers_hide_until_close() {
        let mut row = fixture_row();
        row.set_panel_open("wifi", true);
        row.set_applet_hidden("wifi", true);
        assert!(!row.entry("wifi").unwrap().hidden);
        row.set_panel_open("wifi", false);
        assert!(row.entry("wifi").unwrap().hidden);
    }
}
