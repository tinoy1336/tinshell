use super::*;
use crate::config::APPLET_OVERFLOW;

/// Curves for the two transition phases. Grow/migration uses quartic ease-out
/// and the overflow sweep plus revealed-applet travel use cubic ease-out;
/// reverse transitions evaluate the same curves backward.
const GROW_EASE: u8 = EASE_OUT_QUARTIC;
const SWEEP_EASE: u8 = EASE_OUT_CUBIC;

/// One logical dock layout for a transition endpoint.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct TransitionFrame {
    pub(super) visible: Vec<String>,
    pub(super) offsets: BTreeMap<String, f64>,
}

/// Active phase of the unified overflow mode transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TransitionStage {
    /// Pill growth and applet migration toward the target layout.
    GrowA,
    /// Overflow disc sweeps between the a-most empty slot and final overflow slot
    /// while overflowed applets move out from or back under the disc.
    SweepB,
}

/// One parametrized reveal or reverse-conceal transition between two overflow
/// modes. Hide transitions use the hide slot as the growing a-edge; Auto<->Show
/// transitions grow both pill edges to the Show layout while Auto-visible
/// applets migrate and only the mode-difference applets travel under the
/// eclipse disc. Reverse transitions evaluate the same geometry and curves
/// backward in time.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct OverflowTransition {
    end_mode: OverflowMode,
    reveal: bool,
    stage: TransitionStage,
    mask_active: bool,
    a_from: f64,
    a_to: f64,
    grow_b_from: f64,
    grow_b_to: f64,
    overflow_from: f64,
    sweep_from: f64,
    final_overflow_slot: f64,
    final_b_edge: f64,
    final_offsets: BTreeMap<String, f64>,
    /// Applets visible in both layouts: `(start_slot, final_slot)`.
    moving_offsets: BTreeMap<String, (f64, f64)>,
    reveal_order: Vec<(String, f64)>,
    mask_in_grow: bool,
    grow_start_ms: f64,
    grow_dur_ms: f64,
    sweep_start_ms: f64,
    sweep_dur_ms: f64,
    sweep_tracks_overflow: bool,
    pill_span: Option<(f64, f64)>,
    icon_size: f64,
    temporal_start: TransitionFrame,
    final_visible: BTreeSet<String>,
    visibility_change: bool,
}

impl OverflowTransition {
    fn build(row: &DockRow, from_mode: OverflowMode, to_mode: OverflowMode) -> Option<Self> {
        if from_mode == to_mode {
            return None;
        }
        let reveal = match (from_mode, to_mode) {
            (OverflowMode::Hide, _) => true,
            (_, OverflowMode::Hide) => false,
            (OverflowMode::Auto, OverflowMode::Show) => true,
            (OverflowMode::Show, OverflowMode::Auto) => false,
            _ => return None,
        };
        let from_frame = row.transition_frame_for_mode(from_mode);
        let to_frame = row.transition_frame_for_mode(to_mode);
        Self::build_frames(row, from_frame, to_frame, from_mode, reveal, to_mode, false)
    }

    fn build_frames(
        row: &DockRow,
        temporal_start: TransitionFrame,
        temporal_target: TransitionFrame,
        from_mode: OverflowMode,
        reveal: bool,
        end_mode: OverflowMode,
        visibility_change: bool,
    ) -> Option<Self> {
        let final_visible: BTreeSet<String> = temporal_target.visible.iter().cloned().collect();
        let (forward_start, forward_target) = if reveal {
            (temporal_start.clone(), temporal_target.clone())
        } else {
            (temporal_target.clone(), temporal_start.clone())
        };
        let start_offsets = forward_start.offsets.clone();
        let target_offsets = forward_target.offsets.clone();
        let start_overflow_slot = start_offsets.get(APPLET_OVERFLOW).copied()?;
        let final_overflow_slot = target_offsets.get(APPLET_OVERFLOW).copied()?;
        let icon_size = row.config.layout.icon_size;
        let start_visible = forward_start.visible.clone();
        let target_visible = forward_target.visible.clone();
        let start_set: BTreeSet<&str> = start_visible.iter().map(String::as_str).collect();
        let target_set: BTreeSet<&str> = target_visible.iter().map(String::as_str).collect();
        let moving_offsets: BTreeMap<String, (f64, f64)> = start_visible
            .iter()
            .filter(|name| target_set.contains(name.as_str()))
            .filter_map(|name| {
                Some((
                    name.clone(),
                    (*start_offsets.get(name)?, *target_offsets.get(name)?),
                ))
            })
            .collect();
        let mut reveal_order: Vec<(String, f64)> = target_visible
            .iter()
            .filter(|name| !start_set.contains(name.as_str()))
            .filter_map(|name| {
                target_offsets
                    .get(name)
                    .copied()
                    .map(|slot| (name.clone(), slot))
            })
            .collect();
        let start_a_edge = start_visible
            .iter()
            .filter_map(|name| start_offsets.get(name).copied())
            .chain([start_overflow_slot])
            .fold(f64::INFINITY, f64::min);
        let start_b_edge = start_visible
            .iter()
            .filter_map(|name| start_offsets.get(name))
            .map(|slot| *slot + icon_size)
            .chain([start_overflow_slot + icon_size])
            .fold(f64::NEG_INFINITY, f64::max);
        let final_a_edge = target_visible
            .iter()
            .filter_map(|name| target_offsets.get(name).copied())
            .chain([final_overflow_slot])
            .fold(f64::INFINITY, f64::min);
        let final_b_edge = target_visible
            .iter()
            .filter_map(|name| target_offsets.get(name))
            .map(|slot| *slot + icon_size)
            .chain([final_overflow_slot + icon_size])
            .fold(f64::NEG_INFINITY, f64::max);
        let hide_pair = end_mode == OverflowMode::Hide || from_mode == OverflowMode::Hide;
        let overflow_leading = reveal_order
            .first()
            .is_some_and(|(_, slot)| final_overflow_slot < *slot);
        let sweep_tracks_overflow = hide_pair && overflow_leading && !reveal_order.is_empty();
        let (a_from, a_to, grow_b_from, grow_b_to, overflow_from, sweep_from) = if hide_pair {
            let sweep_from = if overflow_leading && !reveal_order.is_empty() {
                final_b_edge - icon_size
            } else {
                final_a_edge
            };
            (
                start_overflow_slot,
                final_a_edge,
                start_b_edge,
                start_b_edge,
                start_overflow_slot,
                sweep_from,
            )
        } else {
            // Auto and Show share applet order. The pill grows to the Show
            // layout, staying applets migrate to their new slots, and overflow
            // stops at the a-most newly revealed slot before sweeping to b.
            let a_most_empty = reveal_order
                .iter()
                .map(|(_, slot)| *slot)
                .min_by(|left, right| left.total_cmp(right));
            let sweep_from = if overflow_leading {
                final_b_edge - icon_size
            } else {
                a_most_empty.unwrap_or(start_overflow_slot)
            };
            (
                start_a_edge,
                final_a_edge,
                start_b_edge,
                final_b_edge,
                start_overflow_slot,
                sweep_from,
            )
        };
        let sweep_increasing = final_overflow_slot >= sweep_from;
        reveal_order.sort_by(|left, right| left.1.total_cmp(&right.1));
        if !sweep_increasing {
            reveal_order.reverse();
        }
        let pill_anim = overflow_eval_duration_ms(row.config.timing.pill_anim);
        let moving_dist = moving_offsets
            .values()
            .map(|(start, final_slot)| (final_slot - start).abs())
            .fold(0.0_f64, f64::max);
        let grow_dist = [
            (a_to - a_from).abs(),
            (grow_b_to - grow_b_from).abs(),
            (sweep_from - overflow_from).abs(),
            moving_dist,
        ]
        .into_iter()
        .fold(0.0_f64, f64::max);
        let sweep_dist = (final_overflow_slot - sweep_from).abs();
        let grow_dur_ms = if !sweep_tracks_overflow && grow_dist >= 0.5 && pill_anim > 0.0 {
            pill_anim
        } else {
            0.0
        };
        let sweep_dur_ms = if sweep_dist >= 0.5 && pill_anim > 0.0 {
            pill_anim
        } else {
            0.0
        };
        Some(Self {
            end_mode,
            reveal,
            stage: TransitionStage::GrowA,
            mask_active: false,
            a_from,
            a_to,
            grow_b_from,
            grow_b_to,
            overflow_from,
            sweep_from,
            final_overflow_slot,
            final_b_edge,
            final_offsets: target_offsets,
            moving_offsets,
            reveal_order,
            mask_in_grow: !hide_pair,
            grow_start_ms: 0.0,
            grow_dur_ms,
            sweep_start_ms: 0.0,
            sweep_dur_ms,
            sweep_tracks_overflow,
            pill_span: None,
            icon_size,
            temporal_start,
            final_visible,
            visibility_change,
        })
    }

    pub(super) fn end_mode(&self) -> OverflowMode {
        self.end_mode
    }

    pub(super) fn pill_span(&self) -> Option<(f64, f64)> {
        self.pill_span
    }

    pub(super) fn can_retarget_visibility_at(&self, now_ms: f64) -> bool {
        self.visibility_change && now_ms <= self.origin_start_ms() + 1e-6
    }

    fn has_motion(&self) -> bool {
        self.grow_dur_ms > 0.0 || self.sweep_dur_ms > 0.0
    }

    fn total_dur_ms(&self) -> f64 {
        self.grow_dur_ms + self.sweep_dur_ms
    }

    fn origin_start_ms(&self) -> f64 {
        if self.reveal {
            self.grow_start_ms
        } else {
            self.sweep_start_ms
        }
    }

    fn enter(&mut self, row: &mut DockRow, now_ms: f64) {
        self.grow_start_ms = if self.reveal {
            now_ms
        } else {
            now_ms + self.sweep_dur_ms
        };
        self.sweep_start_ms = if self.reveal {
            now_ms + self.grow_dur_ms
        } else {
            now_ms
        };
        self.stage = if self.reveal {
            if self.grow_dur_ms > 0.0 {
                TransitionStage::GrowA
            } else {
                TransitionStage::SweepB
            }
        } else if self.sweep_dur_ms > 0.0 {
            TransitionStage::SweepB
        } else {
            TransitionStage::GrowA
        };
        row.start_overflow_transition_entries(self);
    }

    fn apply_grow(&mut self, row: &mut DockRow, t: f64) {
        let eased = ease_by(GROW_EASE, t);
        let a_edge = self.a_from + (self.a_to - self.a_from) * eased;
        let b_edge = self.grow_b_from + (self.grow_b_to - self.grow_b_from) * eased;
        let overflow_slot = self.overflow_from + (self.sweep_from - self.overflow_from) * eased;
        if let Some(entry) = row.entry_mut(APPLET_OVERFLOW) {
            entry.hidden = false;
            entry.suppressed = false;
            entry.slot = overflow_slot;
        }
        for entry in &mut row.entries {
            if entry.name == APPLET_OVERFLOW {
                continue;
            }
            entry.suppressed = false;
            entry.hidden = true;
            if let Some((start_slot, final_slot)) = self.moving_offsets.get(&entry.name) {
                entry.slot = *start_slot + (*final_slot - *start_slot) * eased;
                entry.hidden = false;
            } else if let Some(slot) = self.final_offsets.get(&entry.name) {
                entry.slot = *slot;
            }
        }
        self.pill_span = Some((a_edge, b_edge));
    }

    fn apply_sweep(&mut self, row: &mut DockRow, t: f64) {
        let eased = ease_by(SWEEP_EASE, t);
        let s = self.sweep_from + (self.final_overflow_slot - self.sweep_from) * eased;
        if let Some(entry) = row.entry_mut(APPLET_OVERFLOW) {
            entry.hidden = false;
            entry.suppressed = false;
            entry.slot = s;
        }
        let (a_edge, b_edge) = if self.sweep_tracks_overflow {
            (s, self.final_b_edge)
        } else {
            (
                self.a_to,
                (s + self.icon_size)
                    .max(self.grow_b_to)
                    .min(self.final_b_edge),
            )
        };
        self.pill_span = Some((a_edge, b_edge));
        for (name, (_, final_slot)) in &self.moving_offsets {
            if let Some(entry) = row.entry_mut(name) {
                entry.slot = *final_slot;
                entry.hidden = false;
                entry.suppressed = false;
            }
        }
        // Applets taking or leaving dock slots stay at their final positions;
        // the sweeping overflow disc reveals them once it passes their slot and
        // hides them in reverse while the eclipse mask trims the overlap.
        let increasing = self.final_overflow_slot >= self.sweep_from;
        for (name, slot) in &self.reveal_order {
            let passed = if increasing {
                s > *slot + 1e-9
            } else {
                s < *slot - 1e-9
            };
            if let Some(entry) = row.entry_mut(name) {
                entry.slot = *slot;
                entry.hidden = !passed;
                entry.suppressed = false;
            }
        }
    }

    fn advance(&mut self, row: &mut DockRow, now_ms: f64) -> bool {
        if !self.has_motion() {
            return true;
        }
        let total = self.total_dur_ms();
        let elapsed = (now_ms - self.origin_start_ms()).max(0.0);
        if elapsed >= total {
            return true;
        }
        if self.reveal {
            if elapsed < self.grow_dur_ms {
                self.stage = TransitionStage::GrowA;
                self.mask_active = self.mask_in_grow && elapsed > 1e-9;
                self.apply_grow(row, elapsed / self.grow_dur_ms);
            } else {
                self.stage = TransitionStage::SweepB;
                self.mask_active = true;
                let t = if self.sweep_dur_ms <= 0.0 {
                    1.0
                } else {
                    ((elapsed - self.grow_dur_ms) / self.sweep_dur_ms).clamp(0.0, 1.0)
                };
                self.apply_sweep(row, t);
            }
        } else if self.sweep_dur_ms > 0.0 && elapsed <= self.sweep_dur_ms + 1e-9 {
            self.stage = TransitionStage::SweepB;
            // The settled target frame has no eclipse mask; activate it as
            // soon as reverse motion starts.
            self.mask_active = elapsed > 1e-9;
            let t = 1.0 - (elapsed / self.sweep_dur_ms).clamp(0.0, 1.0);
            self.apply_sweep(row, t);
        } else {
            self.stage = TransitionStage::GrowA;
            self.mask_active = self.mask_in_grow && elapsed > 1e-9;
            let raw = if self.grow_dur_ms <= 0.0 {
                1.0
            } else {
                ((elapsed - self.sweep_dur_ms) / self.grow_dur_ms).clamp(0.0, 1.0)
            };
            self.apply_grow(row, 1.0 - raw);
        }
        false
    }

    pub(super) fn next_deadline_ms(&self, now_ms: f64, framerate: f64) -> Option<f64> {
        if !self.has_motion() {
            return None;
        }
        let total = self.total_dur_ms();
        let elapsed = (now_ms - self.origin_start_ms()).max(0.0);
        if elapsed >= total {
            return None;
        }
        if self.reveal {
            if elapsed < self.grow_dur_ms {
                crate::live::frame_deadline_ms(
                    self.grow_start_ms,
                    self.grow_dur_ms,
                    now_ms,
                    framerate,
                )
            } else {
                crate::live::frame_deadline_ms(
                    self.sweep_start_ms,
                    self.sweep_dur_ms,
                    now_ms,
                    framerate,
                )
            }
        } else if self.sweep_dur_ms > 0.0 && elapsed <= self.sweep_dur_ms + 1e-9 {
            if elapsed < self.sweep_dur_ms {
                crate::live::frame_deadline_ms(
                    self.sweep_start_ms,
                    self.sweep_dur_ms,
                    now_ms,
                    framerate,
                )
            } else {
                crate::live::frame_deadline_ms(
                    self.grow_start_ms,
                    self.grow_dur_ms,
                    now_ms,
                    framerate,
                )
            }
        } else {
            crate::live::frame_deadline_ms(self.grow_start_ms, self.grow_dur_ms, now_ms, framerate)
        }
    }
}

impl DockRow {
    pub(super) fn transition_frame_for_mode(&self, mode: OverflowMode) -> TransitionFrame {
        let visible = self.visible_names_for(mode, false);
        let offsets = self.compute_offsets_for_visible_mode(&self.geometry, mode, &visible);
        TransitionFrame { visible, offsets }
    }

    pub(super) fn transition_frame_from_entries(&self) -> TransitionFrame {
        let visible: Vec<String> = self
            .entries
            .iter()
            .filter(|entry| entry.name != APPLET_OVERFLOW && !entry.hidden && !entry.suppressed)
            .map(|entry| entry.name.clone())
            .collect();
        let offsets: BTreeMap<String, f64> = self
            .entries
            .iter()
            .map(|entry| (entry.name.clone(), entry.slot))
            .collect();
        TransitionFrame { visible, offsets }
    }

    /// Start a shared overflow transition for an applet visibility change
    /// within the current mode. Same-timestamp follow-up changes retarget the
    /// original start frame so one transition covers the whole batch.
    pub(super) fn start_visibility_transition(
        &mut self,
        start_frame: TransitionFrame,
        now_ms: f64,
    ) -> bool {
        self.deferred_hidden_base.clear();
        let target_frame = self.transition_frame_for_mode(self.mode);
        let start_set: BTreeSet<&str> = start_frame.visible.iter().map(String::as_str).collect();
        let target_set: BTreeSet<&str> = target_frame.visible.iter().map(String::as_str).collect();
        let added: Vec<&str> = target_set
            .iter()
            .filter(|name| !start_set.contains(*name))
            .copied()
            .collect();
        let removed: Vec<&str> = start_set
            .iter()
            .filter(|name| !target_set.contains(*name))
            .copied()
            .collect();
        if added.is_empty() && removed.is_empty() {
            return false;
        }
        if !added.is_empty() && !removed.is_empty() {
            self.finish_transition_layout(self.mode);
            return true;
        }
        if now_ms <= 0.0 {
            self.finish_transition_layout(self.mode);
            return true;
        }
        let reveal = !added.is_empty();
        let mut start = start_frame;
        if let Some(active) = self.overflow_transition.as_ref() {
            if active.can_retarget_visibility_at(now_ms) {
                start = active.temporal_start.clone();
            } else {
                return true;
            }
        } else if self.revealed
            || self.revealing
            || self.overflow_panel_open
            || self.strip
            || !self.include_overflow
            || !self.laid_out
            || self.move_mode
        {
            return false;
        }
        let Some(mut transition) = OverflowTransition::build_frames(
            self,
            start,
            target_frame,
            self.mode,
            reveal,
            self.mode,
            true,
        ) else {
            return false;
        };
        self.pending_visible.clear();
        self.pending_hide.clear();
        self.deferred_movement = false;
        self.deferred_reconcile = false;
        self.collapse_deadline_ms = None;
        self.revealed_entries.clear();
        self.overflow_rot = self.caret_angles.0;
        if transition.has_motion() {
            transition.enter(self, now_ms);
        }
        self.overflow_transition = Some(transition);
        self.advance_overflow_transition(now_ms);
        true
    }

    pub(super) fn interrupt_mode_transition_for_visibility_change(&mut self) {
        let active_mode_transition = self
            .overflow_transition
            .as_ref()
            .is_some_and(|transition| !transition.visibility_change);
        if active_mode_transition || self.interaction_blocked {
            self.settle_transition_end();
        }
    }

    pub(super) fn begin_current_visibility_transition(&mut self, now_ms: f64) -> bool {
        let start = self.transition_frame_from_entries();
        self.start_visibility_transition(start, now_ms)
    }

    pub(super) fn apply_visibility_transition_change(
        &mut self,
        name: &str,
        now_hidden: bool,
        previous_hidden: bool,
        start_frame: TransitionFrame,
    ) -> bool {
        if self.move_mode {
            return false;
        }
        if self.strip || !self.include_overflow || !self.laid_out {
            return false;
        }
        if now_hidden && self.panel_open.contains(name) {
            self.defer_visibility_movement(name, true, previous_hidden);
            return true;
        }
        if self.free_movement_busy(self.last_now_ms) {
            self.defer_visibility_movement(name, now_hidden, previous_hidden);
            return true;
        }
        let transition = self.start_visibility_transition(start_frame.clone(), self.last_now_ms);
        if !transition && self.overflow_transition.is_none() {
            let target = self.transition_frame_for_mode(self.mode);
            let start_set: BTreeSet<&str> =
                start_frame.visible.iter().map(String::as_str).collect();
            let target_set: BTreeSet<&str> = target.visible.iter().map(String::as_str).collect();
            if start_set != target_set {
                self.defer_visibility_movement(name, now_hidden, previous_hidden);
                return true;
            }
        }
        transition || self.overflow_transition.is_some()
    }

    /// Begin a transition between any two overflow modes once the overflow
    /// panel and reveal fan are closed and settled. Does not force-close an
    /// open overflow.
    pub fn begin_overflow_transition(&mut self, target_mode: OverflowMode, now_ms: f64) -> bool {
        let from_mode = self.mode;
        self.begin_overflow_transition_from(from_mode, target_mode, now_ms)
    }

    /// Begin a transition from an explicit source layout to `target_mode`.
    pub fn begin_overflow_transition_from(
        &mut self,
        from_mode: OverflowMode,
        target_mode: OverflowMode,
        now_ms: f64,
    ) -> bool {
        if self.strip || !self.include_overflow || !self.laid_out || self.move_mode {
            return false;
        }
        if self.overflow_transition.is_some() {
            return true;
        }
        if self.revealed || self.revealing || self.overflow_panel_open {
            return false;
        }
        self.deferred_hidden_base.clear();
        let Some(mut transition) = OverflowTransition::build(self, from_mode, target_mode) else {
            return false;
        };
        self.pending_visible.clear();
        self.pending_hide.clear();
        self.deferred_movement = false;
        self.deferred_reconcile = false;
        self.collapse_deadline_ms = None;
        self.revealed_entries.clear();
        self.overflow_rot = self.caret_angles.0;
        if transition.has_motion() {
            transition.enter(self, now_ms);
        }
        self.overflow_transition = Some(transition);
        self.advance_overflow_transition(now_ms);
        self.overflow_transition.is_some()
    }

    pub(super) fn start_overflow_transition_entries(&mut self, transition: &OverflowTransition) {
        self.mode = transition.end_mode;
        self.revealed = false;
        self.revealing = false;
        self.revealed_entries.clear();
        self.entry_anims.clear();
        self.pending_visible.clear();
        self.pending_hide.clear();
        self.caret_anim = None;
        self.collapse_deadline_ms = None;
        self.overflow_rot = self.caret_angles.0;
        let reveal_names: BTreeSet<&str> = transition
            .reveal_order
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        for entry in &mut self.entries {
            entry.suppressed = false;
            entry.slot = transition
                .final_offsets
                .get(&entry.name)
                .copied()
                .unwrap_or(entry.slot);
            if entry.name == APPLET_OVERFLOW {
                entry.hidden = false;
                entry.slot = if transition.reveal {
                    transition.overflow_from
                } else {
                    transition.final_overflow_slot
                };
            } else if let Some((start_slot, final_slot)) =
                transition.moving_offsets.get(&entry.name)
            {
                entry.hidden = false;
                entry.slot = if transition.reveal {
                    *start_slot
                } else {
                    *final_slot
                };
            } else if reveal_names.contains(entry.name.as_str()) {
                entry.hidden = transition.reveal;
            } else {
                entry.hidden = true;
            }
        }
    }

    /// Advance the active overflow transition by one timestamp. Returns true
    /// when it has completed and settled to its final mode layout.
    pub(super) fn advance_overflow_transition(&mut self, now_ms: f64) -> bool {
        let Some(mut transition) = self.overflow_transition.take() else {
            return false;
        };
        let done = transition.advance(self, now_ms);
        if done {
            let visible = transition.final_visible.clone();
            self.finish_transition_layout_with_visibility(transition.end_mode(), Some(&visible));
            self.settle_after_anim = true;
        } else {
            self.overflow_transition = Some(transition);
        }
        done
    }

    pub(super) fn finish_transition_layout(&mut self, mode: OverflowMode) {
        self.finish_transition_layout_with_visibility(mode, None);
    }

    pub(super) fn finish_transition_layout_with_visibility(
        &mut self,
        mode: OverflowMode,
        visible: Option<&BTreeSet<String>>,
    ) {
        let settle = visible.is_none();
        if settle {
            self.deferred_movement = false;
            self.deferred_hidden_base.clear();
            self.deferred_reconcile = false;
            self.pending_visible.clear();
            self.pending_hide.clear();
        }
        self.mode = mode;
        let offsets = self.compute_offsets_for_with(&self.geometry, false, mode, false);
        let hidden = self.hidden_names_for(mode, false);
        self.entry_anims.clear();
        self.revealed_entries.clear();
        self.revealed = false;
        self.revealing = false;
        self.collapse_deadline_ms = None;
        self.caret_anim = None;
        self.overflow_transition = None;
        self.interaction_blocked = false;
        self.overflow_rot = self.caret_angles.0;
        for entry in &mut self.entries {
            if let Some(slot) = offsets.get(&entry.name) {
                entry.slot = *slot;
            }
            entry.suppressed = false;
            let hidden_by_target = visible
                .map(|set| !set.contains(&entry.name))
                .unwrap_or_else(|| hidden.contains(&entry.name));
            entry.hidden = entry.name != APPLET_OVERFLOW && hidden_by_target;
        }
    }

    /// Settle immediately to a final mode layout, clearing any transition and
    /// interaction block. Used by interruptions and by zero-distance changes.
    pub fn settle_to_mode_settled(&mut self, mode: OverflowMode) {
        self.finish_transition_layout(mode);
        self.settle_after_anim = false;
    }

    pub(super) fn settle_transition_end(&mut self) {
        let mode = self.overflow_transition_target().unwrap_or(self.mode);
        self.settle_to_mode_settled(mode);
    }

    pub fn overflow_transition_target(&self) -> Option<OverflowMode> {
        self.overflow_transition
            .as_ref()
            .map(OverflowTransition::end_mode)
    }

    /// True while any applet movement transition or an external block
    /// blocks dock input.
    pub fn blocks_interaction(&self) -> bool {
        self.external_interaction_blocked() || (self.strip && !self.entry_anims.is_empty())
    }

    pub(super) fn external_interaction_blocked(&self) -> bool {
        self.interaction_blocked || self.overflow_transition.is_some()
    }

    /// True while a mode transition or external block holds model visibility
    /// updates. Applet visibility transitions keep syncing live models.
    pub fn defers_model_visibility(&self) -> bool {
        self.interaction_blocked
            || self
                .overflow_transition
                .as_ref()
                .is_some_and(|transition| !transition.visibility_change)
    }

    /// Set an external interaction block (used at transition motion start).
    pub fn set_interaction_blocked(&mut self, blocked: bool) {
        self.interaction_blocked = blocked;
    }

    pub fn is_overflow_transitioning(&self) -> bool {
        self.overflow_transition.is_some()
    }

    /// True while an active transition is in its overflow disc sweep phase.
    pub fn transition_sweep_active(&self) -> bool {
        self.overflow_transition
            .as_ref()
            .is_some_and(|transition| transition.stage == TransitionStage::SweepB)
    }

    /// Slot of the overflow disc masking applet paint during an overflow
    /// transition or expansion/contraction fan, or `None` when no disc masks.
    pub fn transition_occluder_slot(&self) -> Option<f64> {
        let masked = self.revealing
            || self
                .overflow_transition
                .as_ref()
                .is_some_and(|transition| transition.mask_active);
        if !masked {
            return None;
        }
        self.entries
            .iter()
            .find(|entry| entry.name == APPLET_OVERFLOW)
            .map(|entry| entry.slot)
    }

    /// Painted pill span override during the overflow transition.
    pub fn transition_pill_span(&self) -> Option<(f64, f64)> {
        self.overflow_transition
            .as_ref()
            .and_then(OverflowTransition::pill_span)
    }
}
