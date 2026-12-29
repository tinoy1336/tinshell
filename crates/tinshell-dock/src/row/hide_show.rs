use super::*;
use crate::config::APPLET_OVERFLOW;

/// Stages of the hide -> show overflow transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HideShowStage {
    /// Pill a-edge and overflow grow toward the final show a-edge.
    GrowA,
    /// Overflow sweeps toward the final b-edge while applets reveal in place.
    SweepB,
}

/// State for the hide -> show dock overflow transition.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct HideShowTransition {
    stage: HideShowStage,
    a_from: f64,
    a_to: f64,
    hide_b_edge: f64,
    final_b_edge: f64,
    final_overflow_slot: f64,
    final_offsets: BTreeMap<String, f64>,
    reveal_order: Vec<(String, f64)>,
    revealed_count: usize,
    grow_start_ms: f64,
    grow_dur_ms: f64,
    sweep_start_ms: f64,
    sweep_dur_ms: f64,
    pill_span: Option<(f64, f64)>,
    icon_size: f64,
}

impl HideShowTransition {
    fn build(row: &DockRow) -> Option<Self> {
        let geometry = &row.geometry;
        let hide_offsets = row.compute_offsets_for_with(geometry, false, OverflowMode::Hide, false);
        let show_offsets = row.compute_offsets_for_with(geometry, false, OverflowMode::Show, false);
        let hide_slot = hide_offsets.get(APPLET_OVERFLOW).copied()?;
        let final_overflow_slot = show_offsets.get(APPLET_OVERFLOW).copied()?;
        let icon_size = row.config.layout.icon_size;
        let visible_show = row.visible_names_for(OverflowMode::Show, false);
        let a_to = visible_show
            .first()
            .and_then(|name| show_offsets.get(name).copied())
            .unwrap_or(final_overflow_slot);
        let final_b_edge = visible_show
            .iter()
            .filter_map(|name| show_offsets.get(name))
            .chain(show_offsets.get(APPLET_OVERFLOW))
            .map(|slot| *slot + icon_size)
            .fold(f64::NEG_INFINITY, f64::max);
        let hide_b_edge = hide_slot + icon_size;
        let reveal_order: Vec<(String, f64)> = visible_show
            .iter()
            .filter_map(|name| {
                show_offsets
                    .get(name)
                    .copied()
                    .map(|slot| (name.clone(), slot))
            })
            .collect();
        let pill_anim = row.config.timing.pill_anim.max(0.0) * HIDE_SHOW_EVAL_SPEED_FACTOR;
        let grow_dist = (a_to - hide_slot).abs();
        let sweep_dist = (final_overflow_slot - a_to).abs();
        let grow_dur_ms = if grow_dist >= 0.5 && pill_anim > 0.0 {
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
            stage: HideShowStage::GrowA,
            a_from: hide_slot,
            a_to,
            hide_b_edge,
            final_b_edge,
            final_overflow_slot,
            final_offsets: show_offsets,
            reveal_order,
            revealed_count: 0,
            grow_start_ms: 0.0,
            grow_dur_ms,
            sweep_start_ms: 0.0,
            sweep_dur_ms,
            pill_span: None,
            icon_size,
        })
    }

    pub(super) fn pill_span(&self) -> Option<(f64, f64)> {
        self.pill_span
    }

    fn has_motion(&self) -> bool {
        self.grow_dur_ms > 0.0 || self.sweep_dur_ms > 0.0
    }

    fn enter_growth(&mut self, row: &mut DockRow, now_ms: f64) {
        self.stage = if self.grow_dur_ms > 0.0 {
            HideShowStage::GrowA
        } else {
            HideShowStage::SweepB
        };
        self.grow_start_ms = now_ms;
        self.sweep_start_ms = if self.grow_dur_ms > 0.0 {
            now_ms + self.grow_dur_ms
        } else {
            now_ms
        };
        row.start_hide_show_entries(self);
    }

    fn advance(&mut self, row: &mut DockRow, now_ms: f64) -> bool {
        if !self.has_motion() {
            return true;
        }
        if self.stage == HideShowStage::GrowA {
            let t = if self.grow_dur_ms <= 0.0 {
                1.0
            } else {
                ((now_ms - self.grow_start_ms) / self.grow_dur_ms).clamp(0.0, 1.0)
            };
            let eased = ease_by(EASE_OUT_CUBIC, t);
            let a_edge = self.a_from + (self.a_to - self.a_from) * eased;
            if let Some(entry) = row.entry_mut(APPLET_OVERFLOW) {
                entry.slot = a_edge;
            }
            self.pill_span = Some((a_edge, self.hide_b_edge));
            if t < 1.0 {
                return false;
            }
            if let Some(entry) = row.entry_mut(APPLET_OVERFLOW) {
                entry.slot = self.a_to;
            }
            self.pill_span = Some((self.a_to, self.hide_b_edge));
            if self.sweep_dur_ms <= 0.0 {
                return true;
            }
            self.stage = HideShowStage::SweepB;
        }
        if self.stage == HideShowStage::SweepB {
            let t = if self.sweep_dur_ms <= 0.0 {
                1.0
            } else {
                ((now_ms - self.sweep_start_ms) / self.sweep_dur_ms).clamp(0.0, 1.0)
            };
            let eased = ease_by(EASE_OUT_QUARTIC, t);
            let s = self.a_to + (self.final_overflow_slot - self.a_to) * eased;
            if let Some(entry) = row.entry_mut(APPLET_OVERFLOW) {
                entry.slot = s;
            }
            let b_edge = (s + self.icon_size)
                .max(self.hide_b_edge)
                .min(self.final_b_edge);
            self.pill_span = Some((self.a_to, b_edge));
            while self.revealed_count < self.reveal_order.len() {
                let Some((name, slot)) = self.reveal_order.get(self.revealed_count) else {
                    break;
                };
                // Reveal once the disc's a-side edge passes the slot, so the
                // occluded applet emerges as a crescent as the disc moves on.
                if s <= *slot + 1e-9 {
                    break;
                }
                let name = name.clone();
                let slot = *slot;
                if let Some(entry) = row.entry_mut(&name) {
                    entry.slot = slot;
                    entry.hidden = false;
                    entry.suppressed = false;
                    entry.appear = 1.0;
                }
                self.revealed_count += 1;
            }
            if t >= 1.0 {
                return true;
            }
        }
        false
    }

    pub(super) fn next_deadline_ms(&self, now_ms: f64, framerate: f64) -> Option<f64> {
        match self.stage {
            HideShowStage::GrowA => crate::live::frame_deadline_ms(
                self.grow_start_ms,
                self.grow_dur_ms,
                now_ms,
                framerate,
            ),
            HideShowStage::SweepB => crate::live::frame_deadline_ms(
                self.sweep_start_ms,
                self.sweep_dur_ms,
                now_ms,
                framerate,
            ),
        }
    }
}

impl DockRow {
    /// Begin the hide -> show transition once the overflow panel and reveal fan
    /// are closed and settled. Does not force-close an open overflow.
    pub fn begin_hide_show_transition(&mut self, now_ms: f64) -> bool {
        if self.strip || !self.include_overflow || !self.laid_out || self.move_mode {
            return false;
        }
        if self.hide_show.is_some() {
            return true;
        }
        if self.revealed || self.revealing || self.overflow_panel_open {
            return false;
        }
        let Some(mut transition) = HideShowTransition::build(self) else {
            return false;
        };
        self.pending_visible.clear();
        self.pending_hide.clear();
        self.collapse_deadline_ms = None;
        self.revealed_entries.clear();
        self.overflow_rot = self.caret_angles.0;
        if transition.has_motion() {
            transition.enter_growth(self, now_ms);
        }
        self.hide_show = Some(transition);
        self.advance_hide_show_transition(now_ms);
        self.hide_show.is_some()
    }

    pub(super) fn start_hide_show_entries(&mut self, transition: &HideShowTransition) {
        self.mode = OverflowMode::Show;
        self.revealed = false;
        self.revealing = false;
        self.revealed_entries.clear();
        self.entry_anims.clear();
        self.pending_appear.clear();
        self.pending_visible.clear();
        self.pending_hide.clear();
        self.caret_anim = None;
        self.collapse_deadline_ms = None;
        self.overflow_rot = self.caret_angles.0;
        for entry in &mut self.entries {
            entry.suppressed = false;
            entry.slot = transition
                .final_offsets
                .get(&entry.name)
                .copied()
                .unwrap_or(entry.slot);
            if entry.name == APPLET_OVERFLOW {
                entry.hidden = false;
                entry.appear = 1.0;
                entry.slot = transition.a_from;
            } else {
                entry.hidden = true;
                entry.appear = 0.0;
            }
        }
    }

    /// Advance the active hide -> show transition by one timestamp. Returns
    /// true when it has completed and settled to the final show layout.
    pub(super) fn advance_hide_show_transition(&mut self, now_ms: f64) -> bool {
        let Some(mut transition) = self.hide_show.take() else {
            return false;
        };
        let done = transition.advance(self, now_ms);
        if done {
            self.finish_hide_show_layout();
            self.settle_after_anim = true;
        } else {
            self.hide_show = Some(transition);
        }
        done
    }

    /// Settle immediately to the final show layout, clearing any transition and
    /// interaction block. Used by interruptions and by zero-distance changes.
    pub fn settle_to_show_settled(&mut self) {
        self.finish_hide_show_layout();
        self.settle_after_anim = false;
    }

    pub(super) fn finish_hide_show_layout(&mut self) {
        self.mode = OverflowMode::Show;
        let offsets =
            self.compute_offsets_for_with(&self.geometry, false, OverflowMode::Show, false);
        let hidden = self.hidden_names_for(OverflowMode::Show, false);
        self.entry_anims.clear();
        self.pending_appear.clear();
        self.pending_visible.clear();
        self.pending_hide.clear();
        self.revealed_entries.clear();
        self.revealed = false;
        self.revealing = false;
        self.collapse_deadline_ms = None;
        self.caret_anim = None;
        self.deferred_reconcile = false;
        self.hide_show = None;
        self.interaction_blocked = false;
        self.overflow_rot = self.caret_angles.0;
        for entry in &mut self.entries {
            if let Some(slot) = offsets.get(&entry.name) {
                entry.slot = *slot;
            }
            entry.suppressed = false;
            if entry.name == APPLET_OVERFLOW || !hidden.contains(&entry.name) {
                entry.hidden = false;
                entry.appear = 1.0;
            } else {
                entry.hidden = true;
                entry.appear = 0.0;
            }
        }
    }

    /// True while the hide -> show transition or an external block blocks input.
    pub fn blocks_interaction(&self) -> bool {
        self.interaction_blocked || self.hide_show.is_some()
    }

    /// Set an external interaction block (used at hide -> show motion start).
    pub fn set_interaction_blocked(&mut self, blocked: bool) {
        self.interaction_blocked = blocked;
    }

    pub fn is_hide_show_transitioning(&self) -> bool {
        self.hide_show.is_some()
    }

    /// Slot of the overflow disc masking applet paint during the hide -> show
    /// sweep, or `None` outside the sweep phase.
    pub fn hide_show_occluder_slot(&self) -> Option<f64> {
        let transition = self.hide_show.as_ref()?;
        if transition.stage != HideShowStage::SweepB {
            return None;
        }
        self.entries
            .iter()
            .find(|entry| entry.name == APPLET_OVERFLOW)
            .map(|entry| entry.slot)
    }

    /// Painted pill span override during the hide -> show transition.
    pub fn hide_show_pill_span(&self) -> Option<(f64, f64)> {
        self.hide_show
            .as_ref()
            .and_then(HideShowTransition::pill_span)
    }
}
