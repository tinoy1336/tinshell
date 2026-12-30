use super::*;
use crate::config::{APPLET_BATTERY, APPLET_MEDIA, APPLET_OVERFLOW, APPLET_WORKSPACES};

fn push_deadline(earliest: &mut Option<u64>, deadline: u64) {
    *earliest = Some(earliest.map_or(deadline, |current| current.min(deadline)));
}

fn push_frame_deadline(earliest: &mut Option<u64>, deadline: f64) {
    push_deadline(earliest, deadline.ceil().max(0.0) as u64);
}

impl DockApp {
    /// Earliest timer deadline cached at the end of the last tick.
    pub fn cached_deadline_ms(&self) -> Option<u64> {
        self.deadline_cache
    }
    /// Earliest timer deadline for the shared loop wait.
    pub fn next_deadline_ms(&self) -> Option<u64> {
        self.compute_deadline_ms()
    }
    pub(super) fn compute_deadline_ms(&self) -> Option<u64> {
        let now = self.host_now_ms as f64;
        let mut earliest: Option<u64> = None;
        if let Some(deadline) = self.clock_deadline_ms {
            push_deadline(&mut earliest, deadline);
        }
        self.push_clock_deadlines(now, &mut earliest);
        self.push_panel_fade_deadlines(now, &mut earliest);
        self.push_state_deadlines(now, &mut earliest);
        self.push_menu_deadlines(now, &mut earliest);
        earliest
    }
    fn push_clock_deadlines(&self, now: f64, earliest: &mut Option<u64>) {
        if !self.typed_config.appearance.clock.enabled {
            return;
        }
        if let Some(deadline) = self.clock_timeline.next_deadline_ms() {
            push_deadline(earliest, deadline);
        }
        let framerate = self.typed_config.timing.framerate;
        if let Some(deadline) = self.clock_timeline.next_frame_ms(now, framerate) {
            push_frame_deadline(earliest, deadline);
        }
        for deadline in [
            self.clock_notch_fade.next_frame_ms(now, framerate),
            self.clock_text_fade.next_frame_ms(now, framerate),
        ]
        .into_iter()
        .flatten()
        {
            push_frame_deadline(earliest, deadline);
        }
    }
    fn push_panel_fade_deadlines(&self, now: f64, earliest: &mut Option<u64>) {
        if !self.touch_hold_active()
            && let Some(deadline) = self.panel_auto_close.deadline_ms()
        {
            push_frame_deadline(earliest, deadline);
        }
        let framerate = self.typed_config.timing.framerate;
        if let Some(deadline) = self.fade.next_frame_ms(now, framerate) {
            push_frame_deadline(earliest, deadline);
        }
        if let Some(deadline) = self.overflow_move_glyph.next_frame_ms(now, framerate) {
            push_frame_deadline(earliest, deadline);
        }
        if let Some(deadline) = self.menus.next_frame_ms(now, framerate) {
            push_frame_deadline(earliest, deadline);
        }
    }
    fn push_state_deadlines(&self, now: f64, earliest: &mut Option<u64>) {
        for deadline in [
            self.router.next_deadline_ms(),
            self.row.next_deadline_ms(now),
            self.live.next_deadline_ms(now, &self.typed_config),
            self.models
                .next_deadline_ms(self.host_now_ms as f64, &self.typed_config),
        ]
        .into_iter()
        .flatten()
        {
            if deadline.is_finite() {
                push_frame_deadline(earliest, deadline);
            }
        }
        if let Some(transient) = &self.clock_lanes.transient {
            push_frame_deadline(earliest, transient.until_ms);
        }
        if self.clock_smooth_active(self.host_now_ms) {
            let interval = crate::live::frame_interval_ms(self.typed_config.timing.framerate)
                .unwrap_or(1_000.0);
            push_deadline(
                earliest,
                self.host_now_ms
                    .saturating_add(interval.ceil().max(1.0) as u64),
            );
        }
        if let Some(deadline) = self.backend_poll_deadlines.values().copied().min() {
            push_deadline(earliest, deadline);
        }
        if let Some(deadline) = self.live_commits.next_deadline_ms() {
            push_deadline(earliest, deadline);
        }
        if let Some(pending) = &self.pending_capture {
            push_deadline(earliest, pending.due_ms);
        }
    }
    fn push_menu_deadlines(&self, now: f64, earliest: &mut Option<u64>) {
        let framerate = self.typed_config.timing.framerate;
        if let Some(deadline) = self.menu_spinner.next_deadline_ms(now, framerate) {
            push_frame_deadline(earliest, deadline);
        }
        if !self.menu_scrollbar_enabled() {
            return;
        }
        if let Some(deadline) = self.menus.scrollbar.next_deadline_ms(now, framerate) {
            push_frame_deadline(earliest, deadline);
        }
        if let Some(deadline) = self.menus.flick.next_deadline_ms(now, framerate) {
            push_frame_deadline(earliest, deadline);
        }
    }
    pub(super) fn clock_is_active(&self) -> bool {
        self.row.is_move_mode()
            || self.row.is_revealed()
            || self.row.is_revealing()
            || self.pending_move_entry.is_some()
            || self.clock.panel_toggled
            || self.clock.cursor_in_overflow
    }
    /// Advance clock, fade, input and row timers using the system clock.
    pub fn tick(&mut self, now_ms: u64) {
        self.tick_with_clock(now_ms, None);
    }
    /// Host loop tick: skip full timer work when no deadline is due and no
    /// state or backend wake needs draining.
    pub fn host_tick(&mut self, now_ms: u64) {
        if self
            .deadline_cache
            .is_some_and(|deadline| now_ms < deadline)
            && !self.scene_dirty
            && !self.backend.wake_pending()
        {
            self.host_now_ms = now_ms;
            self.host_anchor = std::time::Instant::now();
            self.host_anchor_ms = now_ms;
            return;
        }
        self.full_tick_count = self.full_tick_count.wrapping_add(1);
        self.tick(now_ms);
    }
    /// Advance all dock timers for `now_ms`, optionally stamping `wall`.
    pub fn tick_with_clock(&mut self, now_ms: u64, wall: Option<DialTime>) {
        let had_due_deadline = self
            .deadline_cache
            .is_some_and(|deadline| now_ms >= deadline);
        let clock_before = self.clock_hash();
        let now = now_ms as f64;
        self.host_now_ms = now_ms;
        self.host_anchor = std::time::Instant::now();
        self.host_anchor_ms = now_ms;
        self.advance_startup_animation(now_ms);
        self.row.advance_visibility_timers(now);
        self.sync_applet_visibility();
        let capture_changed = self.tick_pending_capture(now_ms);
        let live_commits_changed = self.flush_due_live_commits(now_ms);
        self.tick_clock_state(now, now_ms, wall);
        let routed = self.router.tick(&self.row, &self.typed_config, now);
        self.apply_route_events(routed, now);
        let recording_before = self.models.screengrab.recording;
        let backend_changed = self.poll_backend(now_ms);
        let menu_changed = self.poll_open_menu(now_ms);
        let menu_flick_changed = self.advance_menu_flick(now);
        let menu_scrollbar_changed = self.tick_menu_scrollbar(now);
        if let Some(name) = self.panel_hub.current().map(str::to_string)
            && self.panel_pinned_by_menu(&name)
        {
            self.live.cancel_leave(&name);
        }
        let live_closed = self.tick_live_sessions(now, now_ms);
        let actions_changed = self.tick_models_and_actions(now, now_ms, recording_before);
        self.tick_panel_auto_close(now);
        let action = self.row.tick(now);
        let row_changed = !matches!(action, RowAction::None);
        self.apply_row_action(action, now);
        self.advance_pending_move_request(now_ms);
        self.advance_pending_move_entry(now_ms);
        self.advance_pending_overflow_transition(now);
        self.advance_shutdown(now_ms);
        self.overflow_move_glyph.advance(now);
        self.update_clock_readouts(now_ms);
        let settled = self.sync_model_visibility();
        self.apply_route_events(settled, now);
        self.sync_interaction_resume(now_ms);
        let menu_fade_changed = self.menus.tick(now);
        let clock_changed = clock_before != self.clock_hash();
        if had_due_deadline
            || self.scene_dirty
            || backend_changed
            || menu_changed
            || menu_flick_changed
            || menu_scrollbar_changed
            || menu_fade_changed
            || capture_changed
            || live_commits_changed
            || actions_changed
            || live_closed
            || row_changed
            || clock_changed
        {
            self.refresh_live_samples();
        }
        self.deadline_cache = self.compute_deadline_ms();
        self.refresh_bindings_revision();
    }
    fn tick_clock_state(&mut self, now: f64, now_ms: u64, wall: Option<DialTime>) {
        if !self.typed_config.appearance.clock.enabled {
            self.clock_deadline_ms = None;
            return;
        }
        let reappeared = self.clock_timeline.reappear_pending()
            && self
                .clock_timeline
                .reappear_at_ms()
                .is_some_and(|at| now >= at);
        let due_clock = self
            .clock_deadline_ms
            .is_some_and(|deadline| now_ms >= deadline);
        if due_clock {
            self.clock_timeline
                .stamp(wall.unwrap_or_else(wall_dial_time));
            let interval = self.typed_config.timing.clock_tick_ms.max(1.0) as u64;
            self.clock_deadline_ms = Some(now_ms.saturating_add(interval));
        } else if reappeared {
            self.clock_timeline
                .stamp(wall.unwrap_or_else(wall_dial_time));
        }
        let active = self.clock_is_active();
        let mut state = self.clock_timeline.advance(now, active, &self.typed_config);
        state.panel_toggled = self.clock.panel_toggled;
        state.cursor_in_overflow = self.clock.cursor_in_overflow;
        state.notch = self.clock.notch.take();
        state.notch_layers = self.clock.notch_layers.take();
        state.text_layers = self.clock.text_layers.take();
        state.recording_pulse = self.clock.recording_pulse;
        self.clock = state;
    }
    fn tick_live_sessions(&mut self, now: f64, _now_ms: u64) -> bool {
        let live_tick = {
            let config = &self.typed_config;
            self.live.tick(now, config)
        };
        let live_closed = !live_tick.close_finished.is_empty();
        for name in live_tick.close_finished {
            if name == APPLET_OVERFLOW {
                let config = self.typed_config.clone();
                self.live.clear_panel(APPLET_OVERFLOW, now, &config);
                self.finalize_overflow_close(now);
            } else if self.panel_hub.current() == Some(name.as_str()) {
                self.close_open_panel(now);
            } else {
                self.finish_retired_panel(&name, now);
            }
        }
        self.sync_panel_growths();
        if !self.live.panel_opening(APPLET_BATTERY) {
            self.models
                .battery
                .slider
                .release_settle_hold(now, &self.typed_config);
        }
        if !self.live.panel_opening(APPLET_WORKSPACES) {
            self.models
                .workspaces
                .slider
                .release_settle_hold(now, &self.typed_config);
        }
        live_closed
    }
    fn tick_models_and_actions(&mut self, now: f64, now_ms: u64, recording_before: bool) -> bool {
        self.sync_applet_visibility();
        self.models.media.panel_open = self.live.panel_open(APPLET_MEDIA);
        self.models.open_panel = self.live.active_panel_name();
        let actions = self
            .models
            .tick(&mut self.backend, &self.typed_config, now_ms);
        let actions_changed = !actions.is_empty();
        for action in actions {
            let StepAction::Select { key, step } = action;
            self.run_step_action(&key, step, now_ms);
        }
        self.update_menu_spinner(now_ms);
        if self.models.pointer_drag.is_none() {
            self.sync_screengrab_step(now_ms);
        }
        self.prune_menu_option_pin();
        if recording_before && !self.models.screengrab.recording && self.capture_active {
            self.capture_active = false;
            self.sync_capture_visibility(now);
        }
        actions_changed
    }
    fn tick_panel_auto_close(&mut self, now: f64) {
        if self.touch_hold_active() || !self.panel_auto_close.tick(now) {
            return;
        }
        let grace = self.typed_config.timing.leave_grace.max(0.0);
        if self.panel_hub.is_open() {
            let pinned = self
                .panel_hub
                .current()
                .is_some_and(|name| self.panel_pinned_by_menu(name));
            if !pinned {
                if grace <= 0.0 {
                    self.begin_close_open_panel(now);
                } else {
                    self.live.schedule_auto_close_leave(now, grace);
                }
            }
        } else if self.row.is_overflow_panel_open() {
            if grace <= 0.0 {
                self.close_overflow_panel(now);
            } else {
                self.live.schedule_auto_close_leave(now, grace);
            }
        }
    }
}
