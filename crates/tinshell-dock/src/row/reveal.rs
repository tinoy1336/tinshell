use super::*;
use crate::config::APPLET_OVERFLOW;

struct ReconcilePlan {
    offsets: BTreeMap<String, f64>,
    slot_dur: f64,
    appear_dur: f64,
    out_dur: f64,
    hide_targets: BTreeSet<String>,
    unhide_targets: BTreeSet<String>,
    now_ms: f64,
    glide_start: f64,
    appear_start: f64,
    snapshot: Vec<(String, f64, f64, bool, bool)>,
}

struct ModeSwitchPlan {
    offsets: BTreeMap<String, f64>,
    slot_dur: f64,
    appear_dur: f64,
    out_dur: f64,
    hide_targets: BTreeSet<String>,
    to_unhide_set: BTreeSet<String>,
    already_hidden: BTreeSet<String>,
    reappear_targets: BTreeSet<String>,
    was_revealed: bool,
    now_ms: f64,
    glide_start: f64,
    appear_start: f64,
    snapshot: Vec<(String, f64, f64, bool)>,
}

fn mode_out_fade_ms(
    snapshot: &[(String, f64, f64, bool)],
    hide_targets: &BTreeSet<String>,
    out_dur: f64,
) -> f64 {
    let fading = snapshot.iter().any(|(name, _, appear, hidden)| {
        !*hidden && hide_targets.contains(name) && *appear > 0.001
    });
    if out_dur > 0.0 && fading {
        out_dur
    } else {
        0.0
    }
}

fn mode_switch_stay_glides(
    snapshot: &[(String, f64, f64, bool)],
    offsets: &BTreeMap<String, f64>,
    hide_targets: &BTreeSet<String>,
    to_unhide_set: &BTreeSet<String>,
    already_hidden: &BTreeSet<String>,
) -> bool {
    snapshot.iter().any(|(name, slot, _, hidden)| {
        if *hidden {
            return false;
        }
        let target = offsets.get(name).copied().unwrap_or(*slot);
        if name == APPLET_OVERFLOW {
            return (target - *slot).abs() >= 0.5;
        }
        if hide_targets.contains(name)
            || to_unhide_set.contains(name)
            || already_hidden.contains(name)
        {
            return false;
        }
        (target - *slot).abs() >= 0.5
    })
}

impl DockRow {
    /// Stage status-driven visibility changes: fade departing applets in place,
    /// glide staying entries, then fade added entries in at their final slots.
    /// Phases keep painted boxes disjoint.
    pub(super) fn reconcile_visibility(&mut self) {
        if !self.laid_out || self.move_mode {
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
        self.pending_appear.clear();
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
            entry.appear = if hidden { 0.0 } else { 1.0 };
        }
    }
    fn reconcile_plan(&self, now_ms: f64) -> ReconcilePlan {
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
                name != APPLET_OVERFLOW && !*hidden && self.effective_hidden(name)
            })
            .map(|(name, _, _, _, _)| name.clone())
            .collect();
        let unhide_targets: BTreeSet<String> = snapshot
            .iter()
            .filter(|(name, _, appear, hidden, suppressed)| {
                name != APPLET_OVERFLOW
                    && !self.effective_hidden(name)
                    && (*hidden || (*suppressed && *appear < 0.999))
            })
            .map(|(name, _, _, _, _)| name.clone())
            .collect();
        let fade_ms = if out_dur > 0.0
            && snapshot.iter().any(|(name, _, appear, hidden, _)| {
                !*hidden && *appear > 0.001 && hide_targets.contains(name)
            }) {
            out_dur
        } else {
            0.0
        };
        let stay_glides = snapshot.iter().any(|(name, slot, _, hidden, suppressed)| {
            if *hidden || *suppressed {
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
        ReconcilePlan {
            offsets,
            slot_dur,
            appear_dur,
            out_dur,
            hide_targets,
            unhide_targets,
            now_ms,
            glide_start,
            appear_start: glide_start + glide_ms,
            snapshot,
        }
    }
    fn apply_reconcile_entry(
        &mut self,
        item: (String, f64, f64, bool, bool),
        plan: &ReconcilePlan,
    ) -> bool {
        let (name, slot, appear, hidden, suppressed) = item;
        let target = plan.offsets.get(&name).copied().unwrap_or(slot);
        if plan.hide_targets.contains(&name) {
            return self.apply_reconcile_hide(&name, slot, appear, plan);
        }
        if plan.unhide_targets.contains(&name) {
            return self.apply_reconcile_unhide(&name, target, plan);
        }
        if name != APPLET_OVERFLOW && self.effective_hidden(&name) {
            self.set_entry_state(&name, true, false, 0.0, target);
            return false;
        }
        if hidden && let Some(entry) = self.entry_mut(&name) {
            entry.hidden = false;
            entry.suppressed = false;
            entry.appear = if name == APPLET_OVERFLOW { 1.0 } else { appear };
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
                    from_appear: appear,
                    to_appear: appear,
                    start_ms: plan.glide_start,
                    slot_dur_ms: plan.slot_dur,
                    appear_dur_ms: 0.0,
                    slot_ease: 0,
                    appear_ease: 0,
                    unhide_at_start: false,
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
    fn set_entry_state(
        &mut self,
        name: &str,
        hidden: bool,
        suppressed: bool,
        appear: f64,
        slot: f64,
    ) {
        if let Some(entry) = self.entry_mut(name) {
            entry.hidden = hidden;
            entry.suppressed = suppressed;
            entry.appear = appear;
            entry.slot = slot;
        }
    }
    fn apply_reconcile_hide(
        &mut self,
        name: &str,
        slot: f64,
        appear: f64,
        plan: &ReconcilePlan,
    ) -> bool {
        let target = plan.offsets.get(name).copied().unwrap_or(slot);
        if appear <= 0.001 || plan.out_dur <= 0.0 {
            self.set_entry_state(name, true, false, 0.0, target);
            return false;
        }
        self.set_entry_state(name, false, true, appear, slot);
        self.entry_anims.insert(
            name.to_string(),
            EntryAnim {
                from_slot: slot,
                to_slot: slot,
                from_appear: appear,
                to_appear: 0.0,
                start_ms: plan.now_ms,
                slot_dur_ms: 0.0,
                appear_dur_ms: plan.out_dur,
                slot_ease: 0,
                appear_ease: EASE_CUBIC_IN,
                unhide_at_start: false,
            },
        );
        true
    }
    fn apply_reconcile_unhide(&mut self, name: &str, target: f64, plan: &ReconcilePlan) -> bool {
        if plan.appear_dur <= 0.0 {
            self.set_entry_state(name, false, false, 1.0, target);
            return false;
        }
        self.set_entry_state(name, false, true, 0.0, target);
        self.entry_anims.insert(
            name.to_string(),
            EntryAnim {
                from_slot: target,
                to_slot: target,
                from_appear: 0.0,
                to_appear: 1.0,
                start_ms: plan.appear_start,
                slot_dur_ms: 0.0,
                appear_dur_ms: plan.appear_dur,
                slot_ease: 0,
                appear_ease: EASE_OUT_CUBIC,
                unhide_at_start: true,
            },
        );
        true
    }
    pub(super) fn apply_visibility_change(&mut self, name: &str, now_hidden: bool) {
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
                return;
            }
            self.reconcile_visibility();
        }
    }
    pub(super) fn do_hide(&mut self, _name: &str) {
        self.reconcile_visibility();
    }
    pub(super) fn do_unhide(&mut self, _name: &str) {
        self.reconcile_visibility();
    }
    pub(super) fn apply_pending_visible(&mut self) {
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
            if entry.name != APPLET_OVERFLOW && hidden.contains(&entry.name) {
                entry.hidden = true;
                entry.suppressed = false;
                entry.appear = 0.0;
            } else if entry.name != APPLET_OVERFLOW && !entry.hidden {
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
    pub(super) fn finish_animations(&mut self) {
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
                entry.appear = 0.0;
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
    pub(super) fn start_caret_anim(&mut self, to: f64, now_ms: f64, reverse: bool) {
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
    pub(super) fn advance_animations(&mut self, now_ms: f64) {
        self.advance_pending_appears(now_ms);
        self.advance_entry_anims(now_ms);
        self.advance_caret_anim(now_ms);
    }
    fn advance_pending_appears(&mut self, now_ms: f64) {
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
    fn apply_mode_hide_target(
        &mut self,
        name: String,
        slot: f64,
        target: f64,
        appear: f64,
        plan: &ModeSwitchPlan,
    ) {
        let reappears = plan.reappear_targets.contains(&name);
        if appear <= 0.001 || plan.out_dur <= 0.0 {
            if let Some(entry) = self.entry_mut(&name) {
                entry.hidden = !reappears;
                entry.suppressed = reappears;
                entry.appear = 0.0;
                entry.slot = target;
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
                    start_ms: plan.now_ms,
                    slot_dur_ms: 0.0,
                    appear_dur_ms: plan.out_dur,
                    slot_ease: 0,
                    appear_ease: EASE_CUBIC_IN,
                    unhide_at_start: false,
                },
            );
        }
        if reappears {
            self.pending_appear.insert(
                name,
                PendingAppear {
                    slot: target,
                    start_ms: plan.appear_start,
                    dur_ms: plan.appear_dur,
                },
            );
        }
    }
    fn apply_mode_unhide_target(&mut self, name: String, target: f64, plan: &ModeSwitchPlan) {
        if !self.dock_visible {
            return;
        }
        if plan.appear_dur <= 0.0 {
            if let Some(entry) = self.entry_mut(&name) {
                entry.hidden = false;
                entry.suppressed = false;
                entry.slot = target;
                entry.appear = 1.0;
            }
            return;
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
                start_ms: plan.appear_start,
                slot_dur_ms: 0.0,
                appear_dur_ms: plan.appear_dur,
                slot_ease: 0,
                appear_ease: EASE_OUT_CUBIC,
                unhide_at_start: true,
            },
        );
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
        let plan = self.mode_switch_plan(previous_mode, &previous, now_ms);
        self.entry_anims.clear();
        self.pending_appear.clear();
        for item in plan.snapshot.clone() {
            self.apply_mode_switch_entry(item, &plan);
        }
        if plan.was_revealed {
            self.apply_pending_visible();
        }
        if !self.entry_anims.is_empty() || !self.pending_appear.is_empty() {
            self.settle_after_anim = true;
        }
    }
    fn mode_switch_plan(
        &mut self,
        previous_mode: OverflowMode,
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
        let appear_dur = self.config.timing.appear_anim.max(0.0);
        let out_dur = self.config.timing.appear_out_anim.max(0.0);
        // End-aligned docks put overflow before visible applets outside Show
        // mode; crossing Show therefore rehomes visible applets behind a
        // fade/glide/appear sequence so painted boxes never cross the clock.
        let show_crosses = self.geometry.row_align == RowAlign::End
            && (previous_mode == OverflowMode::Show || self.mode == OverflowMode::Show);
        let snapshot: Vec<(String, f64, f64, bool)> = self
            .entries
            .iter()
            .map(|entry| (entry.name.clone(), entry.slot, entry.appear, entry.hidden))
            .collect();
        // A mode switch ends any reveal session: fan-out entries fade out at
        // slots that belong to other applets in the new layout, the row glides,
        // then they fade back in at their new slots so painted boxes stay disjoint.
        let hide_targets = self.mode_switch_hide_targets(
            &snapshot,
            &hide_now,
            was_revealed,
            &fanned,
            previous,
            show_crosses,
        );
        let fade_ms = mode_out_fade_ms(&snapshot, &hide_targets, out_dur);
        let stay_glides = mode_switch_stay_glides(
            &snapshot,
            &offsets,
            &hide_targets,
            &to_unhide_set,
            &already_hidden,
        );
        let glide_ms = if stay_glides { slot_dur } else { 0.0 };
        let glide_start = now_ms + fade_ms;
        let reappear_targets = self.mode_switch_reappear_targets(
            &snapshot,
            show_crosses,
            was_revealed,
            &fanned,
            previous,
        );
        ModeSwitchPlan {
            offsets,
            slot_dur,
            appear_dur,
            out_dur,
            hide_targets,
            to_unhide_set,
            already_hidden,
            reappear_targets,
            was_revealed,
            now_ms,
            glide_start,
            appear_start: glide_start + glide_ms,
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
        snapshot: &[(String, f64, f64, bool)],
        hide_now: &[String],
        was_revealed: bool,
        fanned: &BTreeSet<String>,
        previous: &BTreeMap<String, bool>,
        show_crosses: bool,
    ) -> BTreeSet<String> {
        snapshot
            .iter()
            .filter(|(name, _, _, hidden)| {
                !*hidden
                    && (hide_now.contains(name)
                        || (self.deactivated.contains(name) && self.effective_hidden(name))
                        || (was_revealed
                            && (fanned.contains(name)
                                || previous.get(name).copied().unwrap_or(false)))
                        || (show_crosses && name != APPLET_OVERFLOW))
            })
            .map(|(name, _, _, _)| name.clone())
            .collect()
    }
    fn mode_switch_reappear_targets(
        &self,
        snapshot: &[(String, f64, f64, bool)],
        show_crosses: bool,
        was_revealed: bool,
        fanned: &BTreeSet<String>,
        previous: &BTreeMap<String, bool>,
    ) -> BTreeSet<String> {
        snapshot
            .iter()
            .map(|(name, _, _, _)| name)
            .filter(|name| {
                self.dock_visible
                    && !self.effective_hidden(name)
                    && (show_crosses
                        || (was_revealed
                            && (fanned.contains(*name)
                                || previous.get(*name).copied().unwrap_or(false))))
            })
            .cloned()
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
    fn apply_mode_switch_entry(&mut self, item: (String, f64, f64, bool), plan: &ModeSwitchPlan) {
        let (name, slot, appear, hidden) = item;
        let target = plan.offsets.get(&name).copied().unwrap_or(slot);
        if name == APPLET_OVERFLOW {
            if !hidden && (target - slot).abs() >= 0.5 {
                self.entry_anims.insert(
                    name.clone(),
                    EntryAnim {
                        from_slot: slot,
                        to_slot: target,
                        from_appear: appear,
                        to_appear: appear,
                        start_ms: plan.glide_start,
                        slot_dur_ms: plan.slot_dur,
                        appear_dur_ms: 0.0,
                        slot_ease: 0,
                        appear_ease: 0,
                        unhide_at_start: false,
                    },
                );
            } else if let Some(entry) = self.entry_mut(&name) {
                entry.slot = target;
            }
            return;
        }
        if plan.hide_targets.contains(&name) && !hidden {
            self.apply_mode_hide_target(name, slot, target, appear, plan);
            return;
        }
        if plan.to_unhide_set.contains(&name) {
            self.apply_mode_unhide_target(name, target, plan);
            return;
        }
        if plan.already_hidden.contains(&name) {
            if self.revealed && !hidden {
                return;
            }
            if let Some(entry) = self.entry_mut(&name) {
                entry.hidden = true;
                entry.suppressed = false;
                entry.appear = 0.0;
                entry.slot = target;
            }
            return;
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
                    start_ms: plan.glide_start,
                    slot_dur_ms: plan.slot_dur,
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
}
