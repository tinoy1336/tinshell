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

/// Multiplier applied to overflow transition and expansion/contraction phase
/// durations. 1.0 uses the configured timing; 2.0 slows every overflow
/// transition and fan movement to half speed.
pub(crate) const OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR: f64 = 2.0;

/// Scale a timing duration into the slowed overflow evaluation pace.
pub(super) fn overflow_eval_duration_ms(base_ms: f64) -> f64 {
    base_ms.max(0.0) * OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR
}

/// True for every mode change handled by the eclipse transition.
pub(crate) fn is_overflow_transition_pair(from: OverflowMode, to: OverflowMode) -> bool {
    matches!(
        (from, to),
        (OverflowMode::Hide, OverflowMode::Show)
            | (OverflowMode::Hide, OverflowMode::Auto)
            | (OverflowMode::Show, OverflowMode::Hide)
            | (OverflowMode::Auto, OverflowMode::Hide)
            | (OverflowMode::Auto, OverflowMode::Show)
            | (OverflowMode::Show, OverflowMode::Auto)
    )
}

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
    start_ms: f64,
    slot_dur_ms: f64,
    slot_ease: u8,
    hide_at_end: bool,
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
    revealed_entries: BTreeSet<String>,
    deferred_reconcile: bool,
    deferred_movement: bool,
    deferred_hidden_base: BTreeMap<String, bool>,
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
    overflow_transition: Option<transition::OverflowTransition>,
    interaction_blocked: bool,
    visibility_advanced_ms: Option<f64>,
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
            revealed_entries: BTreeSet::new(),
            deferred_reconcile: false,
            deferred_movement: false,
            deferred_hidden_base: BTreeMap::new(),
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
            overflow_transition: None,
            interaction_blocked: false,
            visibility_advanced_ms: None,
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
    /// True while the applet is painted in the row. Drives visual activity
    /// and animation deadlines through every transition path.
    pub fn applet_activity_visible(&self, name: &str) -> bool {
        self.entry(name)
            .is_none_or(|entry| entry.panel_open || !entry.hidden)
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
            || self.caret_anim.is_some()
            || self.fly_to.is_some()
            || self.overflow_transition.is_some()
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
            let offsets = self.compute_offsets_for_allocation(&self.geometry, true, mode);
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
    /// Carry layout-independent visibility flags into a rebuilt row.
    pub fn inherit_visibility_from(&mut self, previous: &DockRow) {
        self.auto_hidden = previous
            .auto_hidden
            .iter()
            .filter(|(name, _)| self.applets.contains(name))
            .map(|(name, hidden)| (name.clone(), *hidden))
            .collect();
        self.deactivated = previous
            .deactivated
            .iter()
            .filter(|name| self.applets.contains(name))
            .cloned()
            .collect();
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
            let interrupted = self.overflow_transition.is_some() || self.interaction_blocked;
            let position = self.geometry.position.clone();
            self.geometry = dock_geometry(&position, &self.config.layout);
            self.caret_angles = overflow_caret_angles(&self.geometry);
            if self.laid_out {
                if interrupted {
                    self.settle_transition_end();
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
                let interrupted = self.overflow_transition.is_some() || self.interaction_blocked;
                if interrupted {
                    self.settle_transition_end();
                    return;
                }
                if self.is_animating() || self.revealing {
                    self.finish_animations();
                    self.entry_anims.clear();
                    self.caret_anim = None;
                    self.settle_after_anim = false;
                    self.revealing = false;
                }
                self.apply_offsets(self.revealed);
            }
        }
    }
    /// Visibility policy for one applet, including pending deferred changes.
    pub fn effective_hidden(&self, name: &str) -> bool {
        self.effective_hidden_for(name, self.mode, false)
    }
    fn desired_hidden_for(&self, name: &str, mode: OverflowMode, ignore_deactivated: bool) -> bool {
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
    fn effective_hidden_for(
        &self,
        name: &str,
        mode: OverflowMode,
        ignore_deactivated: bool,
    ) -> bool {
        if !ignore_deactivated
            && self.deferred_movement
            && self.include_overflow
            && !self.strip
            && let Some(hidden) = self.deferred_hidden_base.get(name)
        {
            return *hidden;
        }
        self.desired_hidden_for(name, mode, ignore_deactivated)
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
    fn compute_offsets_for_visible_mode(
        &self,
        geometry: &DockGeometry,
        mode: OverflowMode,
        visible: &[String],
    ) -> BTreeMap<String, f64> {
        let visible_set: BTreeSet<&str> = visible.iter().map(String::as_str).collect();
        let hidden: Vec<String> = self
            .applets
            .iter()
            .filter(|name| !visible_set.contains(name.as_str()))
            .cloned()
            .collect();
        let mut offsets = BTreeMap::new();
        if !self.include_overflow {
            self.place_offsets_without_overflow(&mut offsets, geometry, false, visible, &hidden);
            return offsets;
        }
        let overflow_first = geometry.row_align == RowAlign::End && mode != OverflowMode::Show;
        if overflow_first {
            self.place_offsets_overflow_first(
                &mut offsets,
                geometry,
                false,
                false,
                visible,
                &hidden,
            );
        } else {
            self.place_offsets_overflow_last(
                &mut offsets,
                geometry,
                false,
                false,
                visible,
                &hidden,
            );
        }
        offsets
    }
    fn compute_offsets_for_with(
        &self,
        geometry: &DockGeometry,
        revealed: bool,
        mode: OverflowMode,
        ignore_deactivated: bool,
    ) -> BTreeMap<String, f64> {
        self.compute_offsets_for_with_deferred(geometry, revealed, mode, ignore_deactivated, true)
    }
    fn compute_offsets_for_allocation(
        &self,
        geometry: &DockGeometry,
        revealed: bool,
        mode: OverflowMode,
    ) -> BTreeMap<String, f64> {
        self.compute_offsets_for_with_deferred(geometry, revealed, mode, false, false)
    }
    fn compute_offsets_for_with_deferred(
        &self,
        geometry: &DockGeometry,
        revealed: bool,
        mode: OverflowMode,
        ignore_deactivated: bool,
        use_deferred_baseline: bool,
    ) -> BTreeMap<String, f64> {
        let mut offsets = BTreeMap::new();
        let hidden_fn = |name: &String| {
            if use_deferred_baseline {
                self.effective_hidden_for(name, mode, ignore_deactivated)
            } else {
                self.desired_hidden_for(name, mode, ignore_deactivated)
            }
        };
        let hidden: Vec<String> = self
            .applets
            .iter()
            .filter(|name| hidden_fn(name))
            .cloned()
            .collect();
        let visible: Vec<String> = self
            .applets
            .iter()
            .filter(|name| !hidden_fn(name))
            .cloned()
            .collect();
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
            } else if hidden.contains(&entry.name) {
                entry.hidden = true;
                entry.suppressed = false;
            } else {
                entry.hidden = false;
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
        let start_frame = self.laid_out.then(|| self.transition_frame_from_entries());
        let prev_effective = self.desired_hidden_for(name, self.mode, false);
        self.auto_hidden.insert(name.to_string(), hidden);
        let new_effective = self.desired_hidden_for(name, self.mode, false);
        if prev_effective == new_effective || !self.laid_out {
            return;
        }
        if let Some(frame) = start_frame
            && self.apply_visibility_transition_change(name, new_effective, prev_effective, frame)
        {
            return;
        }
        self.apply_visibility_change(name, new_effective, prev_effective);
    }
    pub fn set_applet_deactivated(&mut self, name: &str, deactivated: bool) {
        if !self.applets.iter().any(|candidate| candidate == name) {
            return;
        }
        let previous = self.deactivated.contains(name);
        if previous == deactivated {
            return;
        }
        self.interrupt_mode_transition_for_visibility_change();
        let start_frame = self.laid_out.then(|| self.transition_frame_from_entries());
        let prev_effective = self.desired_hidden_for(name, self.mode, false);
        if deactivated {
            self.deactivated.insert(name.to_string());
        } else {
            self.deactivated.remove(name);
        }
        let new_effective = self.desired_hidden_for(name, self.mode, false);
        if !self.laid_out {
            return;
        }
        if prev_effective == new_effective {
            if new_effective
                && !self.move_mode
                && self.entry(name).is_some_and(|entry| !entry.hidden)
            {
                if self.panel_open.contains(name) || self.free_movement_busy(self.last_now_ms) {
                    self.defer_visibility_movement(name, true, true);
                    return;
                }
                self.do_hide(name);
            }
            return;
        }
        if let Some(frame) = start_frame
            && self.apply_visibility_transition_change(name, new_effective, prev_effective, frame)
        {
            return;
        }
        self.apply_visibility_change(name, new_effective, prev_effective);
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
    pub fn has_deferred_movement(&self) -> bool {
        self.deferred_movement
    }
    pub fn has_pending_visible(&self) -> bool {
        !self.pending_visible.is_empty()
    }
    pub fn clear_deferred_reconcile(&mut self) {
        self.deferred_reconcile = false;
    }
    fn record_pending_visibility(&mut self) {
        for name in self.applets.clone() {
            let hidden = self.desired_hidden_for(&name, self.mode, false);
            let Some(entry) = self.entry(&name) else {
                continue;
            };
            let committed = self
                .deferred_hidden_base
                .get(&name)
                .copied()
                .unwrap_or(entry.hidden || self.hidden_names().contains(&name));
            if committed == hidden {
                self.pending_hide.remove(&name);
                self.pending_visible.remove(&name);
                continue;
            }
            self.deferred_hidden_base
                .entry(name.clone())
                .or_insert(committed);
            if hidden {
                self.pending_visible.remove(&name);
                self.pending_hide.insert(name);
            } else {
                self.pending_hide.remove(&name);
                self.pending_visible.insert(name);
            }
        }
        if self.deferred_hidden_base.is_empty() && !self.deferred_reconcile {
            self.deferred_movement = false;
        }
    }
    fn free_movement_busy(&self, now_ms: f64) -> bool {
        if self.strip || !self.include_overflow || !self.laid_out {
            return false;
        }
        let retarget = self
            .overflow_transition
            .as_ref()
            .is_some_and(|transition| transition.can_retarget_visibility_at(now_ms));
        self.overflow_panel_open
            || self.panel_open.contains(APPLET_OVERFLOW)
            || self.revealed
            || self.revealing
            || !self.entry_anims.is_empty()
            || self.caret_anim.is_some()
            || (self.overflow_transition.is_some() && !retarget)
            || self
                .pending_hide
                .iter()
                .any(|name| self.panel_open.contains(name))
    }
    fn defer_visibility_movement(&mut self, name: &str, now_hidden: bool, previous_hidden: bool) {
        let base = *self
            .deferred_hidden_base
            .entry(name.to_string())
            .or_insert(previous_hidden);
        if base == now_hidden {
            self.deferred_hidden_base.remove(name);
            self.pending_hide.remove(name);
            self.pending_visible.remove(name);
            self.record_pending_visibility();
            if self.deferred_hidden_base.is_empty() && !self.deferred_reconcile {
                self.deferred_movement = false;
            }
            return;
        }
        if now_hidden {
            self.pending_hide.insert(name.to_string());
            self.pending_visible.remove(name);
        } else {
            self.pending_visible.insert(name.to_string());
            self.pending_hide.remove(name);
        }
        self.deferred_movement = true;
    }
    /// Start the deferred free applet movement once the overflow applet is
    /// closed, the overflow is fully contracted and no movement is active.
    pub fn flush_deferred_visibility_movement(&mut self, now_ms: f64) -> bool {
        if !self.deferred_movement {
            return false;
        }
        if self.strip || !self.include_overflow || !self.laid_out || self.move_mode {
            return false;
        }
        if self.overflow_panel_open
            || self.panel_open.contains(APPLET_OVERFLOW)
            || self.revealed
            || self.revealing
            || !self.entry_anims.is_empty()
            || self.caret_anim.is_some()
            || self.overflow_transition.is_some()
            || self.deferred_reconcile
            || self
                .pending_hide
                .iter()
                .any(|name| self.panel_open.contains(name))
        {
            return false;
        }
        self.last_now_ms = now_ms;
        let start = self.transition_frame_from_entries();
        self.deferred_movement = false;
        self.deferred_hidden_base.clear();
        let started = self.start_visibility_transition(start, now_ms);
        if started && self.overflow_transition.is_some() {
            return true;
        }
        self.deferred_movement = false;
        self.pending_visible.clear();
        self.pending_hide.clear();
        started
    }
    pub fn flush_deferred_reconcile(&mut self, now_ms: f64) {
        if !self.deferred_reconcile {
            return;
        }
        self.deferred_reconcile = false;
        self.last_now_ms = now_ms;
        self.record_pending_visibility();
        if self.free_movement_busy(now_ms) {
            self.deferred_movement = true;
            return;
        }
        if !self.begin_current_visibility_transition(now_ms) {
            self.reconcile_visibility();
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
            if self.pending_hide.remove(name)
                && self.desired_hidden_for(name, self.mode, false)
                && !self.move_mode
            {
                if self.free_movement_busy(self.last_now_ms) {
                    self.pending_hide.insert(name.to_string());
                    self.deferred_movement = true;
                } else if !self.begin_current_visibility_transition(self.last_now_ms) {
                    self.reconcile_visibility();
                }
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
    pub(super) fn advance_visibility_timers(&mut self, now_ms: f64) {
        if self.visibility_advanced_ms == Some(now_ms) {
            return;
        }
        self.visibility_advanced_ms = Some(now_ms);
        self.last_now_ms = now_ms;
        self.advance_animations(now_ms);
        self.advance_overflow_transition(now_ms);
    }
    pub fn tick(&mut self, now_ms: f64) -> RowAction {
        self.last_now_ms = now_ms;
        self.advance_fly(now_ms);
        if self.visibility_advanced_ms.take() != Some(now_ms) {
            self.advance_animations(now_ms);
            self.advance_overflow_transition(now_ms);
        }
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
        if self.overflow_transition.is_some() || self.interaction_blocked {
            self.settle_transition_end();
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
            }
            self.refresh_session(now_ms);
        } else {
            self.revealed = false;
            self.revealing = false;
            self.pending_visible.clear();
            self.pending_hide.clear();
            self.deferred_movement = false;
            self.deferred_hidden_base.clear();
            self.entry_anims.clear();
            self.revealed_entries.clear();
            self.collapse_deadline_ms = None;
            self.overflow_rot = self.caret_angles.0;
            for entry in &mut self.entries {
                entry.hidden = true;
                entry.suppressed = true;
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
            .map(|anim| anim.start_ms + anim.slot_dur_ms)
            .min_by(|a, b| a.total_cmp(b));
        let caret_end = self.caret_anim.map(|anim| anim.start_ms + anim.dur_ms);
        let fly_frame = self.fly_to.and_then(|_| {
            crate::live::frame_deadline_ms(self.fly_start_ms, self.fly_dur_ms, now_ms, framerate)
        });
        let anim_frame = self
            .entry_anims
            .values()
            .filter_map(|anim| {
                crate::live::frame_deadline_ms(anim.start_ms, anim.slot_dur_ms, now_ms, framerate)
            })
            .min_by(|a, b| a.total_cmp(b));
        let caret_frame = self.caret_anim.and_then(|anim| {
            crate::live::frame_deadline_ms(anim.start_ms, anim.dur_ms, now_ms, framerate)
        });
        let transition_frame = self
            .overflow_transition
            .as_ref()
            .and_then(|transition| transition.next_deadline_ms(now_ms, framerate));
        [
            self.collapse_deadline_ms,
            self.move_exit_deadline_ms,
            fly_end,
            anim_end,
            caret_end,
            fly_frame,
            anim_frame,
            caret_frame,
            transition_frame,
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

mod move_mode;
mod reveal;
mod transition;

#[cfg(test)]
mod tests;
