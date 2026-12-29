use super::*;
use crate::config::APPLET_OVERFLOW;

struct ReconcilePlan {
    offsets: BTreeMap<String, f64>,
    slot_dur: f64,
    hide_targets: BTreeSet<String>,
    unhide_targets: BTreeSet<String>,
    now_ms: f64,
    snapshot: Vec<(String, f64, bool, bool)>,
}

struct ModeSwitchPlan {
    offsets: BTreeMap<String, f64>,
    slot_dur: f64,
    hide_targets: BTreeSet<String>,
    to_unhide_set: BTreeSet<String>,
    already_hidden: BTreeSet<String>,
    was_revealed: bool,
    glide_start: f64,
    snapshot: Vec<(String, f64, bool)>,
}

fn overflow_applet_anim(
    from_slot: f64,
    to_slot: f64,
    start_ms: f64,
    config: &crate::config::DockConfig,
    hide_at_end: bool,
) -> EntryAnim {
    EntryAnim {
        from_slot,
        to_slot,
        start_ms,
        slot_dur_ms: overflow_eval_duration_ms(config.timing.pill_anim),
        slot_ease: EASE_OUT_CUBIC,
        hide_at_end,
    }
}

impl DockRow {
    /// Stage status-driven visibility changes on the shared per-applet overflow
    /// transition: departing and arriving applets glide between dock slots and
    /// the parked overflow slot, and staying entries glide to slots.
    pub(super) fn reconcile_visibility(&mut self) {
        if !self.laid_out || self.move_mode || self.external_interaction_blocked() {
            return;
        }
        if !self.dock_visible {
            self.apply_offsets(self.revealed);
            return;
        }
        if self.revealed {
            let offsets = self.compute_offsets_for_with(&self.geometry, true, self.mode, true);
            for entry in &mut self.entries {
                if let Some(slot) = offsets.get(&entry.name) {
                    entry.slot = *slot;
                }
            }
            return;
        }
        let now_ms = self.last_now_ms;
        if now_ms <= 0.0 {
            self.reconcile_instant_visibility();
            return;
        }
        let plan = self.reconcile_plan(now_ms);
        self.entry_anims.clear();
        let mut scheduled = false;
        for item in plan.snapshot.clone() {
            scheduled |= self.apply_reconcile_entry(item, &plan);
        }
        if scheduled {
            self.settle_after_anim = true;
        }
    }
    fn reconcile_instant_visibility(&mut self) {
        self.finish_animations();
        self.apply_offsets(false);
        let hidden_names = self.hidden_names();
        for entry in &mut self.entries {
            let hidden = entry.name != APPLET_OVERFLOW && hidden_names.contains(&entry.name);
            entry.hidden = hidden;
            entry.suppressed = false;
        }
    }
    fn reconcile_plan(&self, now_ms: f64) -> ReconcilePlan {
        let offsets = self.compute_offsets_for(&self.geometry, false);
        let slot_dur = overflow_eval_duration_ms(self.config.timing.pill_anim);
        let snapshot: Vec<(String, f64, bool, bool)> = self
            .entries
            .iter()
            .map(|entry| {
                (
                    entry.name.clone(),
                    entry.slot,
                    entry.hidden,
                    entry.suppressed,
                )
            })
            .collect();
        let hide_targets: BTreeSet<String> = snapshot
            .iter()
            .filter(|(name, _, hidden, _)| {
                name != APPLET_OVERFLOW && !*hidden && self.effective_hidden(name)
            })
            .map(|(name, _, _, _)| name.clone())
            .collect();
        let unhide_targets: BTreeSet<String> = snapshot
            .iter()
            .filter(|(name, _, hidden, _)| {
                name != APPLET_OVERFLOW && !self.effective_hidden(name) && *hidden
            })
            .map(|(name, _, _, _)| name.clone())
            .collect();
        ReconcilePlan {
            offsets,
            slot_dur,
            hide_targets,
            unhide_targets,
            now_ms,
            snapshot,
        }
    }
    fn apply_reconcile_entry(
        &mut self,
        item: (String, f64, bool, bool),
        plan: &ReconcilePlan,
    ) -> bool {
        let (name, slot, hidden, suppressed) = item;
        let target = plan.offsets.get(&name).copied().unwrap_or(slot);
        if plan.hide_targets.contains(&name) {
            return self.apply_reconcile_hide(&name, slot, plan);
        }
        if plan.unhide_targets.contains(&name) {
            return self.apply_reconcile_unhide(&name, slot, target, plan);
        }
        if name != APPLET_OVERFLOW && self.effective_hidden(&name) {
            self.set_entry_state(&name, true, false, target);
            return false;
        }
        if hidden && let Some(entry) = self.entry_mut(&name) {
            entry.hidden = false;
            entry.suppressed = false;
            entry.slot = slot;
        }
        if suppressed && name != APPLET_OVERFLOW {
            return false;
        }
        if (target - slot).abs() >= 0.5 && !hidden {
            self.entry_anims.insert(
                name,
                EntryAnim {
                    from_slot: slot,
                    to_slot: target,
                    start_ms: plan.now_ms,
                    slot_dur_ms: plan.slot_dur,
                    slot_ease: 0,
                    hide_at_end: false,
                },
            );
            true
        } else {
            if let Some(entry) = self.entry_mut(&name) {
                entry.slot = target;
            }
            false
        }
    }
    fn set_entry_state(&mut self, name: &str, hidden: bool, suppressed: bool, slot: f64) {
        if let Some(entry) = self.entry_mut(name) {
            entry.hidden = hidden;
            entry.suppressed = suppressed;
            entry.slot = slot;
        }
    }
    fn apply_reconcile_hide(&mut self, name: &str, slot: f64, plan: &ReconcilePlan) -> bool {
        let target = plan.offsets.get(name).copied().unwrap_or(slot);
        if plan.slot_dur <= 0.0 {
            self.set_entry_state(name, true, false, target);
            return false;
        }
        self.set_entry_state(name, false, true, slot);
        self.entry_anims.insert(
            name.to_string(),
            overflow_applet_anim(slot, target, plan.now_ms, &self.config, true),
        );
        true
    }
    fn apply_reconcile_unhide(
        &mut self,
        name: &str,
        from_slot: f64,
        target: f64,
        plan: &ReconcilePlan,
    ) -> bool {
        if plan.slot_dur <= 0.0 {
            self.set_entry_state(name, false, false, target);
            return false;
        }
        self.set_entry_state(name, false, false, from_slot);
        self.entry_anims.insert(
            name.to_string(),
            overflow_applet_anim(from_slot, target, plan.now_ms, &self.config, false),
        );
        true
    }
    pub(super) fn apply_visibility_change(
        &mut self,
        name: &str,
        now_hidden: bool,
        previous_hidden: bool,
    ) {
        if self.move_mode {
            return;
        }
        if !self.strip && self.include_overflow && self.laid_out {
            if self.external_interaction_blocked() || self.free_movement_busy(self.last_now_ms) {
                self.defer_visibility_movement(name, now_hidden, previous_hidden);
                return;
            }
        } else if self.external_interaction_blocked() {
            return;
        }
        if now_hidden {
            if self.panel_open.contains(name) {
                self.pending_hide.insert(name.to_string());
                self.deferred_movement = !self.strip && self.include_overflow;
                return;
            }
            self.reconcile_visibility();
        } else {
            if self.revealed {
                self.pending_visible.insert(name.to_string());
                return;
            }
            self.reconcile_visibility();
        }
    }
    pub(super) fn do_hide(&mut self, _name: &str) {
        if !self.begin_current_visibility_transition(self.last_now_ms) {
            self.reconcile_visibility();
        }
    }
    pub(super) fn do_unhide(&mut self, _name: &str) {
        if !self.begin_current_visibility_transition(self.last_now_ms) {
            self.reconcile_visibility();
        }
    }
    pub(super) fn apply_pending_visible(&mut self) {
        if self.move_mode || self.blocks_interaction() {
            return;
        }
        if !self.strip && self.include_overflow {
            if self.deferred_movement
                || !self.pending_visible.is_empty()
                || !self.pending_hide.is_empty()
            {
                self.deferred_movement = true;
                self.flush_deferred_visibility_movement(self.last_now_ms);
            }
            return;
        }
        if self.pending_visible.is_empty() {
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
    pub fn refresh_session(&mut self, now_ms: f64) {
        if self.move_mode || self.blocks_interaction() {
            return;
        }
        self.collapse_deadline_ms = None;
        if !self.revealed || self.revealing || self.has_keeper() {
            return;
        }
        self.collapse_deadline_ms = Some(now_ms + self.config.timing.overflow_idle.max(0.0));
    }
    pub fn begin_reveal(&mut self, now_ms: f64) -> bool {
        if self.revealed || !self.dock_visible || self.blocks_interaction() {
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
        for name in &hidden {
            let Some(current) = self.entry(name).cloned() else {
                continue;
            };
            let target = offsets.get(name).copied().unwrap_or(current.slot);
            if let Some(entry) = self.entry_mut(name) {
                entry.hidden = false;
                entry.suppressed = false;
                entry.slot = current.slot;
            }
            self.entry_anims.insert(
                name.clone(),
                overflow_applet_anim(current.slot, target, now_ms, &self.config, false),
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
        if self.overflow_transition.is_some() || self.interaction_blocked {
            let mode = self.overflow_transition_target().unwrap_or(self.mode);
            self.finish_transition_layout(mode);
        }
        self.deferred_movement = false;
        self.deferred_hidden_base.clear();
        self.finish_animations();
        self.entry_anims.clear();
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
            if entry.name != APPLET_OVERFLOW && hidden.contains(&entry.name) {
                entry.hidden = true;
                entry.suppressed = false;
            } else if entry.name != APPLET_OVERFLOW && !entry.hidden {
                entry.suppressed = false;
            }
        }
        self.overflow_rot = if self.revealed {
            self.caret_angles.1
        } else {
            self.caret_angles.0
        };
    }
    pub(super) fn finish_animations(&mut self) {
        let anims: Vec<(String, EntryAnim)> =
            std::mem::take(&mut self.entry_anims).into_iter().collect();
        for (name, anim) in anims {
            if let Some(entry) = self.entry_mut(&name) {
                entry.slot = anim.to_slot;
                if anim.hide_at_end {
                    entry.hidden = true;
                    entry.suppressed = false;
                }
            }
        }
        if let Some(anim) = self.caret_anim.take() {
            self.overflow_rot = anim.to;
        }
    }
    /// Complete a running reveal or collapse animation and arm the idle timer.
    pub fn complete_session(&mut self, now_ms: f64) {
        self.complete_session_inner(now_ms, false);
    }
    /// Finish a collapse session while leaving pending visible applets staged
    /// until the pill layer extent configures.
    pub fn complete_session_deferred(&mut self, now_ms: f64) {
        self.complete_session_inner(now_ms, true);
    }
    pub(super) fn complete_session_inner(&mut self, now_ms: f64, defer_pending: bool) {
        self.finish_animations();
        if !self.revealing {
            if !self.revealed {
                self.finalize_collapsed_session(defer_pending);
            }
            return;
        }
        self.revealing = false;
        if !self.revealed {
            self.finalize_collapsed_session(defer_pending);
        }
        self.refresh_session(now_ms);
    }
    pub(super) fn finalize_collapsed_session(&mut self, defer_pending: bool) {
        self.revealed_entries.clear();
        let hidden = self.hidden_names();
        for name in hidden {
            if let Some(entry) = self.entry_mut(&name) {
                entry.hidden = true;
                entry.suppressed = false;
            }
        }
        self.overflow_rot = self.caret_angles.0;
        self.apply_offsets(false);
        if defer_pending && !self.pending_visible.is_empty() {
            self.deferred_reconcile = true;
        } else {
            self.apply_pending_visible();
        }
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
            }
            self.entry_anims.insert(
                name,
                overflow_applet_anim(current.slot, target, now_ms, &self.config, true),
            );
        }
        self.start_caret_anim(self.caret_angles.0, now_ms, true);
        if self.entry_anims.is_empty() && self.caret_anim.is_none() {
            self.revealing = false;
            return false;
        }
        true
    }
    pub(super) fn start_caret_anim(&mut self, to: f64, now_ms: f64, reverse: bool) {
        let dur = overflow_eval_duration_ms(self.config.timing.appear_anim);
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
    pub(super) fn advance_animations(&mut self, now_ms: f64) {
        self.advance_entry_anims(now_ms);
        self.advance_caret_anim(now_ms);
    }
    fn advance_entry_anims(&mut self, now_ms: f64) {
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
            let slot =
                anim.from_slot + (anim.to_slot - anim.from_slot) * ease_by(anim.slot_ease, slot_t);
            if let Some(entry) = self.entry_mut(name) {
                entry.slot = slot;
            }
            if slot_t >= 1.0 {
                done.push(name.clone());
            }
        }
        let mut parked = false;
        for name in done {
            if let Some(anim) = self.entry_anims.remove(&name)
                && let Some(entry) = self.entry_mut(&name)
            {
                entry.slot = anim.to_slot;
                if anim.hide_at_end {
                    entry.hidden = true;
                    entry.suppressed = false;
                    parked = true;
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
    }
    fn advance_caret_anim(&mut self, now_ms: f64) {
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
    pub(super) fn advance_fly(&mut self, now_ms: f64) {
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
    pub fn set_mode(&mut self, mode: OverflowMode, now_ms: f64) {
        if self.overflow_transition.is_some() || self.interaction_blocked {
            self.settle_transition_end();
        }
        if self.mode == mode {
            return;
        }
        let previous_mode = self.mode;
        if is_overflow_transition_pair(previous_mode, mode)
            && !self.strip
            && self.include_overflow
            && self.laid_out
            && !self.move_mode
        {
            self.begin_overflow_transition(mode, now_ms);
            return;
        }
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
        let plan = self.mode_switch_plan(previous_mode, &previous, now_ms);
        self.entry_anims.clear();
        for item in plan.snapshot.clone() {
            self.apply_mode_switch_entry(item, &plan);
        }
        if plan.was_revealed {
            self.apply_pending_visible();
        }
        if !self.entry_anims.is_empty() {
            self.settle_after_anim = true;
        }
    }
    fn mode_switch_plan(
        &mut self,
        _previous_mode: OverflowMode,
        previous: &BTreeMap<String, bool>,
        now_ms: f64,
    ) -> ModeSwitchPlan {
        let (hide_now, to_unhide_set, already_hidden) = self.mode_visibility_changes(previous);
        let was_revealed = self.revealed;
        if was_revealed {
            self.end_reveal_for_mode_switch();
        }
        let fanned: BTreeSet<String> = if was_revealed {
            std::mem::take(&mut self.revealed_entries)
        } else {
            BTreeSet::new()
        };
        let offsets = self.compute_offsets_for(&self.geometry, self.revealed);
        let slot_dur = self.config.timing.pill_anim.max(0.0);
        let snapshot: Vec<(String, f64, bool)> = self
            .entries
            .iter()
            .map(|entry| (entry.name.clone(), entry.slot, entry.hidden))
            .collect();
        let hide_targets =
            self.mode_switch_hide_targets(&snapshot, &hide_now, was_revealed, &fanned, previous);
        ModeSwitchPlan {
            offsets,
            slot_dur,
            hide_targets,
            to_unhide_set,
            already_hidden,
            was_revealed,
            glide_start: now_ms,
            snapshot,
        }
    }
    fn end_reveal_for_mode_switch(&mut self) {
        self.revealed = false;
        self.revealing = false;
        self.collapse_deadline_ms = None;
        self.pending_visible.clear();
        self.overflow_rot = self.caret_angles.0;
        self.caret_anim = None;
    }
    fn mode_switch_hide_targets(
        &self,
        snapshot: &[(String, f64, bool)],
        hide_now: &[String],
        was_revealed: bool,
        fanned: &BTreeSet<String>,
        previous: &BTreeMap<String, bool>,
    ) -> BTreeSet<String> {
        snapshot
            .iter()
            .filter(|(name, _, hidden)| {
                !*hidden
                    && (hide_now.contains(name)
                        || (self.deactivated.contains(name) && self.effective_hidden(name))
                        || (was_revealed
                            && (fanned.contains(name)
                                || previous.get(name).copied().unwrap_or(false))))
            })
            .map(|(name, _, _)| name.clone())
            .collect()
    }
    fn mode_visibility_changes(
        &mut self,
        previous: &BTreeMap<String, bool>,
    ) -> (Vec<String>, BTreeSet<String>, BTreeSet<String>) {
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
        let to_unhide_set: BTreeSet<String> = to_unhide.into_iter().collect();
        (hide_now, to_unhide_set, already_hidden)
    }
    fn apply_mode_switch_entry(&mut self, item: (String, f64, bool), plan: &ModeSwitchPlan) {
        let (name, slot, hidden) = item;
        let target = plan.offsets.get(&name).copied().unwrap_or(slot);
        if name == APPLET_OVERFLOW {
            if !hidden && (target - slot).abs() >= 0.5 {
                self.entry_anims.insert(
                    name.clone(),
                    EntryAnim {
                        from_slot: slot,
                        to_slot: target,
                        start_ms: plan.glide_start,
                        slot_dur_ms: plan.slot_dur,
                        slot_ease: 0,
                        hide_at_end: false,
                    },
                );
            } else if let Some(entry) = self.entry_mut(&name) {
                entry.slot = target;
            }
            return;
        }
        if plan.hide_targets.contains(&name) && !hidden {
            if let Some(entry) = self.entry_mut(&name) {
                entry.hidden = true;
                entry.suppressed = false;
                entry.slot = target;
            }
            return;
        }
        if plan.to_unhide_set.contains(&name) {
            if !self.dock_visible {
                return;
            }
            if let Some(entry) = self.entry_mut(&name) {
                entry.hidden = false;
                entry.suppressed = false;
                entry.slot = target;
            }
            return;
        }
        if plan.already_hidden.contains(&name) {
            if self.revealed && !hidden {
                return;
            }
            if let Some(entry) = self.entry_mut(&name) {
                entry.hidden = true;
                entry.suppressed = false;
                entry.slot = target;
            }
            return;
        }
        if !hidden && (target - slot).abs() >= 0.5 {
            if let Some(entry) = self.entry_mut(&name) {
                entry.slot = slot;
            }
            self.entry_anims.insert(
                name,
                EntryAnim {
                    from_slot: slot,
                    to_slot: target,
                    start_ms: plan.glide_start,
                    slot_dur_ms: plan.slot_dur,
                    slot_ease: 0,
                    hide_at_end: false,
                },
            );
        } else if !hidden && let Some(entry) = self.entry_mut(&name) {
            entry.slot = target;
        }
    }
}
