//! Dock row coordinator: visibility, offset slots, overflow reveal and move mode.
use crate::config::{APPLET_BATTERY, APPLET_BRIGHTNESS, APPLET_OVERFLOW, APPLET_VOLUME};

use std::collections::{BTreeMap, BTreeSet};

use crate::config::DockConfig;
use crate::layout::{
    Axis, DockGeometry, POSITIONS, RowAlign, disc_origin, dock_geometry, overflow_caret_angles,
    row_offsets, window_dims,
};
use crate::state::OverflowMode;

/// Applets the overflow dial reads in auto and hide modes.
pub const DIAL_APPLETS: [&str; 3] = [APPLET_BATTERY, APPLET_VOLUME, APPLET_BRIGHTNESS];

const EASE_OUT_CUBIC: u8 = 1;
const EASE_CUBIC_IN: u8 = 2;
const EASE_OUT_QUARTIC: u8 = 3;

/// Multiplier applied to hide -> show phase durations. 1.0 uses
/// `timing.pillAnim` per phase.
pub(crate) const HIDE_SHOW_EVAL_SPEED_FACTOR: f64 = 1.0;

fn ease_by(kind: u8, t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    match kind {
        EASE_OUT_CUBIC => 1.0 - (1.0 - t).powi(3),
        EASE_CUBIC_IN => t * t * t,
        EASE_OUT_QUARTIC => 1.0 - (1.0 - t).powi(4),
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

struct HiddenPlacement {
    start: f64,
    step: f64,
    park: f64,
    ignore_deactivated: bool,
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
    include_overflow: bool,
    strip: bool,
    pending_hide: BTreeSet<String>,
    pending_visible: BTreeSet<String>,
    pending_appear: BTreeMap<String, PendingAppear>,
    revealed_entries: BTreeSet<String>,
    deferred_reconcile: bool,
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
    hide_show: Option<hide_show::HideShowTransition>,
    interaction_blocked: bool,
}

/// Whether a row carries the dock overflow control or is a plain strip.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RowShape {
    Dock,
    Strip,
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
        Self::with_options(
            config,
            applets,
            position,
            mode,
            screen_w,
            screen_h,
            RowShape::Dock,
        )
    }
    /// Build a linear applet strip with no overflow dial or reveal control.
    /// Visibility follows explicit hidden/deactivated flags only; used by the
    /// greeter so the shared live models and renderers drive its strip.
    pub fn strip(
        config: DockConfig,
        applets: Vec<String>,
        position: &str,
        screen_w: f64,
        screen_h: f64,
    ) -> Self {
        let mut row = Self::with_options(
            config,
            applets,
            position,
            OverflowMode::Show,
            screen_w,
            screen_h,
            RowShape::Strip,
        );
        row.initial_layout();
        row
    }
    fn with_options(
        config: DockConfig,
        applets: Vec<String>,
        position: &str,
        mode: OverflowMode,
        screen_w: f64,
        screen_h: f64,
        shape: RowShape,
    ) -> Self {
        let include_overflow = matches!(shape, RowShape::Dock);
        let strip = matches!(shape, RowShape::Strip);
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
        if include_overflow {
            entries.push(RowEntry {
                name: APPLET_OVERFLOW.to_string(),
                slot: 0.0,
                hidden: false,
                suppressed: false,
                panel_open: false,
                panel_oh: icon_size,
                region_oh: icon_size,
                appear: 1.0,
            });
        }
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
            include_overflow,
            strip,
            pending_hide: BTreeSet::new(),
            pending_visible: BTreeSet::new(),
            pending_appear: BTreeMap::new(),
            revealed_entries: BTreeSet::new(),
            deferred_reconcile: false,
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
            hide_show: None,
            interaction_blocked: false,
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
            || self.hide_show.is_some()
    }
    /// Row span of the final layout for the current mode.
    pub fn target_band(&self, icon_size: f64) -> Option<(f64, f64)> {
        let offsets = self.compute_offsets_for(&self.geometry, self.revealed);
        let mut start = f64::INFINITY;
        let mut end = f64::NEG_INFINITY;
        for entry in &self.entries {
            if entry.name != APPLET_OVERFLOW && self.effective_hidden(&entry.name) {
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
    /// reveal envelope over entries active in the current tablet state; deactivated
    /// tablet-only entries are excluded so the settled allocation can shrink.
    pub fn allocation_band(&self, icon_size: f64) -> Option<(f64, f64)> {
        let mut start = f64::INFINITY;
        let mut end = f64::NEG_INFINITY;
        for mode in [OverflowMode::Auto, OverflowMode::Show, OverflowMode::Hide] {
            let offsets = self.compute_offsets_for_with(&self.geometry, true, mode, false);
            for entry in &self.entries {
                if self.deactivated.contains(&entry.name) {
                    continue;
                }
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
            let interrupted = self.hide_show.is_some() || self.interaction_blocked;
            let position = self.geometry.position.clone();
            self.geometry = dock_geometry(&position, &self.config.layout);
            self.caret_angles = overflow_caret_angles(&self.geometry);
            if self.laid_out {
                if interrupted {
                    self.settle_to_show_settled();
                } else {
                    self.initial_layout();
                }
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
                let interrupted = self.hide_show.is_some() || self.interaction_blocked;
                if interrupted {
                    self.settle_to_show_settled();
                    return;
                }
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
    /// Visibility policy for one applet.
    pub fn effective_hidden(&self, name: &str) -> bool {
        if self.deactivated.contains(name) {
            return true;
        }
        if self.strip {
            return self.auto_hidden.get(name).copied().unwrap_or(false);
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
        if self.strip {
            return self.auto_hidden.get(name).copied().unwrap_or(false);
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
        let hidden = self.hidden_names_for(mode, ignore_deactivated);
        let visible = self.visible_names_for(mode, ignore_deactivated);
        if !self.include_overflow {
            self.place_offsets_without_overflow(
                &mut offsets,
                geometry,
                revealed,
                &visible,
                &hidden,
            );
            return offsets;
        }
        // Show mode has no hidden fan, so the overflow clock stays after the
        // applet list on end-aligned docks. Auto and hide keep the inboard
        // overflow slot so revealed entries fan away from the dock edge.
        let overflow_first = geometry.row_align == RowAlign::End && mode != OverflowMode::Show;
        if overflow_first {
            self.place_offsets_overflow_first(
                &mut offsets,
                geometry,
                revealed,
                ignore_deactivated,
                &visible,
                &hidden,
            );
            return offsets;
        }
        self.place_offsets_overflow_last(
            &mut offsets,
            geometry,
            revealed,
            ignore_deactivated,
            &visible,
            &hidden,
        );
        offsets
    }
    fn layout_slots(&self, geometry: &DockGeometry, count: usize) -> Vec<f64> {
        row_offsets(
            geometry,
            count,
            self.screen_w,
            self.screen_h,
            &self.config.layout,
        )
    }
    fn place_visible_offsets(
        &self,
        offsets: &mut BTreeMap<String, f64>,
        visible: &[String],
        slots: &[f64],
    ) {
        for (index, name) in visible.iter().enumerate() {
            offsets.insert(name.clone(), slots[index]);
        }
    }
    fn place_hidden_offsets(
        &self,
        offsets: &mut BTreeMap<String, f64>,
        hidden: &[String],
        revealed: bool,
        placement: HiddenPlacement,
    ) {
        if !revealed {
            for name in hidden {
                offsets.insert(name.clone(), placement.park);
            }
            return;
        }
        let mut next = placement.start;
        for name in hidden
            .iter()
            .filter(|name| placement.ignore_deactivated || !self.deactivated.contains(*name))
        {
            offsets.insert(name.clone(), next);
            next += placement.step;
        }
        if !placement.ignore_deactivated {
            for name in hidden
                .iter()
                .filter(|name| self.deactivated.contains(*name))
            {
                offsets.insert(name.clone(), placement.park);
            }
        }
    }
    fn place_offsets_without_overflow(
        &self,
        offsets: &mut BTreeMap<String, f64>,
        geometry: &DockGeometry,
        revealed: bool,
        visible: &[String],
        hidden: &[String],
    ) {
        let size = self.config.layout.icon_size;
        let spacing = self.config.layout.spacing;
        let slots = self.layout_slots(geometry, visible.len());
        self.place_visible_offsets(offsets, visible, &slots);
        let hidden_slot = slots
            .last()
            .copied()
            .or_else(|| self.layout_slots(geometry, 1).first().copied())
            .unwrap_or(0.0);
        let start = slots
            .last()
            .map(|slot| slot + size + spacing)
            .unwrap_or(hidden_slot);
        self.place_hidden_offsets(
            offsets,
            hidden,
            revealed,
            HiddenPlacement {
                start,
                step: size + spacing,
                park: hidden_slot,
                ignore_deactivated: true,
            },
        );
    }
    fn place_offsets_overflow_first(
        &self,
        offsets: &mut BTreeMap<String, f64>,
        geometry: &DockGeometry,
        revealed: bool,
        ignore_deactivated: bool,
        visible: &[String],
        hidden: &[String],
    ) {
        let size = self.config.layout.icon_size;
        let spacing = self.config.layout.spacing;
        let slots = self.layout_slots(geometry, visible.len() + 1);
        let overflow = slots.first().copied().unwrap_or(0.0);
        offsets.insert(APPLET_OVERFLOW.to_string(), overflow);
        self.place_visible_offsets(offsets, visible, &slots[1..]);
        self.place_hidden_offsets(
            offsets,
            hidden,
            revealed,
            HiddenPlacement {
                start: overflow - (size + spacing),
                step: -(size + spacing),
                park: overflow,
                ignore_deactivated,
            },
        );
    }
    fn place_offsets_overflow_last(
        &self,
        offsets: &mut BTreeMap<String, f64>,
        geometry: &DockGeometry,
        revealed: bool,
        ignore_deactivated: bool,
        visible: &[String],
        hidden: &[String],
    ) {
        let size = self.config.layout.icon_size;
        let spacing = self.config.layout.spacing;
        let slots = self.layout_slots(geometry, visible.len() + 1);
        self.place_visible_offsets(offsets, visible, &slots);
        let overflow = slots[visible.len()];
        offsets.insert(APPLET_OVERFLOW.to_string(), overflow);
        self.place_hidden_offsets(
            offsets,
            hidden,
            revealed,
            HiddenPlacement {
                start: overflow + (size + spacing),
                step: size + spacing,
                park: overflow,
                ignore_deactivated,
            },
        );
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
            if entry.name == APPLET_OVERFLOW {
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
        if self.hide_show.is_some() || self.interaction_blocked {
            self.settle_to_show_settled();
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
    /// Update a deactivation flag without starting its visibility animation so
    /// the layer allocation can settle first.
    pub fn stage_applet_deactivated(&mut self, name: &str, deactivated: bool) {
        if !self.applets.iter().any(|candidate| candidate == name) {
            return;
        }
        let changed = if deactivated {
            self.deactivated.insert(name.to_string())
        } else {
            self.deactivated.remove(name)
        };
        if changed {
            self.deferred_reconcile = true;
        }
    }
    pub fn has_deferred_reconcile(&self) -> bool {
        self.deferred_reconcile
    }
    pub fn has_pending_visible(&self) -> bool {
        !self.pending_visible.is_empty()
    }
    pub fn clear_deferred_reconcile(&mut self) {
        self.deferred_reconcile = false;
    }
    pub fn flush_deferred_reconcile(&mut self, now_ms: f64) {
        if !self.deferred_reconcile {
            return;
        }
        self.deferred_reconcile = false;
        self.pending_visible.clear();
        self.last_now_ms = now_ms;
        self.reconcile_visibility();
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
        if !self.revealed
            || self.move_mode
            || self.blocks_interaction()
            || !self.effective_hidden(name)
        {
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
    /// Advance timed row behaviour for one timestamp.
    pub fn tick(&mut self, now_ms: f64) -> RowAction {
        self.last_now_ms = now_ms;
        self.advance_fly(now_ms);
        self.advance_animations(now_ms);
        self.advance_hide_show_transition(now_ms);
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
    pub fn set_applet_attention(&mut self, name: &str, active: bool) {
        self.attention.insert(name.to_string(), active);
    }
    pub fn set_dock_visible(&mut self, visible: bool, now_ms: f64) {
        if self.hide_show.is_some() || self.interaction_blocked {
            self.settle_to_show_settled();
        }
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
                let hidden = entry.name != APPLET_OVERFLOW && hidden_names.contains(&entry.name);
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
        let hide_show_frame = self
            .hide_show
            .as_ref()
            .and_then(|transition| transition.next_deadline_ms(now_ms, framerate));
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
            hide_show_frame,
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

mod hide_show;
mod move_mode;
mod reveal;

#[cfg(test)]
mod tests;
