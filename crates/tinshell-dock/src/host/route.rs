use super::*;
use crate::config::{
    APPLET_BATTERY, APPLET_BLUETOOTH, APPLET_KEYBOARD, APPLET_LOCK_SESSION, APPLET_MEDIA,
    APPLET_OVERFLOW, APPLET_POWER, APPLET_SCREENGRAB, APPLET_WIFI, APPLET_WORKSPACES,
};

impl DockApp {
    pub(super) fn touch_hold_active(&self) -> bool {
        !self.touch_holds.is_empty()
    }
    pub(super) fn set_touch_hold(&mut self, id: i32, held: bool, now: f64) {
        let changed = if held {
            self.touch_holds.insert(id)
        } else {
            self.touch_holds.remove(&id)
        };
        if !changed {
            return;
        }
        let active = self.touch_hold_active();
        self.panel_auto_close.set_touch_held(active, now);
        if active {
            if let Some(name) = self.panel_hub.current().map(str::to_string) {
                self.live.cancel_leave(&name);
            }
            if let Some(name) = self.live.active_panel_name() {
                self.live.cancel_leave(&name);
            }
        }
    }
    pub(super) fn corner_cancel(&mut self, now: f64) {
        if self.row.is_move_mode() {
            self.cancel_move_mode(now.max(0.0) as u64);
            return;
        }
        if self.panel_hub.is_open() {
            self.begin_close_open_panel(now);
        }
        if self.row.is_overflow_panel_open() {
            self.close_overflow_panel(now);
        }
        self.close_menu(self.host_now_ms);
    }
    /// Exit move mode from a cancel command, rebuilding if the placement changed.
    pub(crate) fn cancel_move_mode(&mut self, now_ms: u64) {
        if !self.row.is_move_mode() {
            return;
        }
        let action = self.row.commit_move();
        self.apply_row_action_with_exit(action, now_ms as f64, MoveExitCause::Explicit);
        self.update_clock_readouts(now_ms);
        self.sync_model_visibility();
        self.refresh_live_samples();
    }
    pub(super) fn close_keyboard_dismiss(&mut self, now: f64) {
        if self.menus.open.is_some() {
            self.close_menu(self.host_now_ms);
            return;
        }
        self.corner_cancel(now);
    }
    /// Apply routed row events to panel, reveal and clock state, returning the
    /// events for applet consumers.
    pub fn apply_route_events(&mut self, events: Vec<RouteEvent>, now_ms: f64) -> Vec<RouteEvent> {
        if self.row.blocks_interaction() {
            return Vec::new();
        }
        for event in &events {
            match event {
                RouteEvent::HoverEnter(name) => {
                    self.row.cursor_enter(name, now_ms);
                    self.live.cancel_leave(name);
                    if name == APPLET_OVERFLOW {
                        self.clock.cursor_in_overflow = true;
                    }
                }
                RouteEvent::HoverLeave(name) => {
                    self.row.cursor_leave(name, now_ms);
                    if name == APPLET_OVERFLOW {
                        self.clock.cursor_in_overflow = false;
                    }
                    if !self.panel_pinned_by_menu(name) && !self.touch_hold_active() {
                        self.live.schedule_leave(
                            name,
                            now_ms,
                            self.typed_config.timing.leave_grace,
                        );
                    }
                }
                RouteEvent::Leave(name) => {
                    self.row.cursor_leave(name, now_ms);
                    if name == APPLET_OVERFLOW {
                        self.clock.cursor_in_overflow = false;
                    }
                    if !self.panel_pinned_by_menu(name) && !self.touch_hold_active() {
                        self.live.schedule_leave(
                            name,
                            now_ms,
                            self.typed_config.timing.leave_grace,
                        );
                    }
                }
                RouteEvent::Enter(name) => {
                    self.row.note_interaction(name, now_ms);
                    self.live.cancel_leave(name);
                    self.open_panel_from_route(name, PanelOrigin::Pointer, now_ms, false);
                }
                RouteEvent::Motion(name) => {
                    self.row.note_interaction(name, now_ms);
                    self.live.cancel_leave(name);
                    if self.live.is_closing(name) && !self.row.is_move_mode() {
                        self.open_panel_from_route(name, PanelOrigin::Pointer, now_ms, false);
                    }
                }
                RouteEvent::PressOpen {
                    name,
                    origin,
                    from_touch,
                    ..
                } => {
                    if *from_touch {
                        self.row.cursor_leave(name, now_ms);
                        if name == APPLET_OVERFLOW {
                            self.clock.cursor_in_overflow = false;
                        }
                    }
                    self.open_panel_from_route(name, *origin, now_ms, true);
                }
            }
        }
        events
    }
    pub(super) fn open_panel_from_route(
        &mut self,
        name: &str,
        origin: PanelOrigin,
        now_ms: f64,
        toggle: bool,
    ) {
        if self.row.is_move_mode() || self.row.blocks_interaction() {
            return;
        }
        if name == APPLET_LOCK_SESSION {
            let config = self.typed_config.clone();
            self.models.refresh_group(
                &mut self.backend,
                &config,
                APPLET_LOCK_SESSION,
                now_ms.max(0.0) as u64,
                None,
                None,
            );
        }
        if !toggle
            && let Some(current) = self.panel_hub.current()
            && current != name
            && self.panel_pinned_by_menu(current)
        {
            return;
        }
        if name == APPLET_OVERFLOW {
            self.open_overflow_from_route(origin, now_ms, toggle);
            return;
        }
        if self.panel_hub.current() == Some(name) {
            self.row.note_interaction(name, now_ms);
            let config = self.typed_config.clone();
            let outcome = self.live.open_panel(name, origin, now_ms, &config);
            if origin == PanelOrigin::Touch {
                self.panel_hub.set_origin(PanelOrigin::Touch);
                self.panel_auto_close
                    .set_panel_state(true, PanelOrigin::Touch, now_ms);
            }
            if outcome == PanelOpenOutcome::Reopened {
                self.apply_panel_growth(name);
            }
            self.refresh_live_samples();
            return;
        }
        let _ = self.panel_hub.open_panel(name, origin);
        self.row.set_panel_open(name, true);
        let config = self.typed_config.clone();
        self.live.open_panel(name, origin, now_ms, &config);
        self.begin_model_panel(name);
        self.sync_panel_growths();
        self.panel_auto_close.set_panel_state(true, origin, now_ms);
        self.router
            .recompute_band(&self.row, &self.typed_config, now_ms);
        self.refresh_live_samples();
    }
    fn open_overflow_from_route(&mut self, origin: PanelOrigin, now_ms: f64, toggle: bool) {
        if self.row.is_overflow_panel_open() {
            if toggle {
                self.close_overflow_panel(now_ms);
            } else if self.live.is_closing(APPLET_OVERFLOW) {
                self.reopen_overflow_panel(origin, now_ms);
            } else {
                self.live.cancel_leave(APPLET_OVERFLOW);
            }
            return;
        }
        self.begin_overflow_panel_open(origin, now_ms);
    }
    fn reopen_overflow_panel(&mut self, origin: PanelOrigin, now_ms: f64) {
        let config = self.typed_config.clone();
        let outcome = self
            .live
            .open_panel(APPLET_OVERFLOW, origin, now_ms, &config);
        self.row.set_overflow_panel_open(true, now_ms);
        self.row.set_panel_open(APPLET_OVERFLOW, true);
        self.clock.panel_toggled = true;
        self.panel_hub.set_origin(origin);
        self.panel_auto_close.set_panel_state(true, origin, now_ms);
        if outcome == PanelOpenOutcome::Reopened {
            self.apply_panel_growth(APPLET_OVERFLOW);
        }
        self.router
            .recompute_band(&self.row, &self.typed_config, now_ms);
        self.refresh_live_samples();
    }
    fn begin_overflow_panel_open(&mut self, origin: PanelOrigin, now_ms: f64) {
        let config = self.typed_config.clone();
        if self.panel_hub.is_open() {
            self.panel_hub.close_open_panel();
            self.panel_auto_close
                .set_panel_state(false, PanelOrigin::Pointer, now_ms);
            self.models.pointer_drag = None;
        }
        let mode_step = match self.row.mode() {
            crate::state::OverflowMode::Hide => 0,
            crate::state::OverflowMode::Show => 1,
            crate::state::OverflowMode::Auto => 2,
        };
        self.models.overflow.set_direct(mode_step);
        self.row.set_overflow_panel_open(true, now_ms);
        self.row.set_panel_open(APPLET_OVERFLOW, true);
        self.clock.panel_toggled = true;
        self.panel_hub.set_origin(origin);
        self.panel_auto_close.set_panel_state(true, origin, now_ms);
        self.live
            .open_panel(APPLET_OVERFLOW, origin, now_ms, &config);
        self.apply_panel_growth(APPLET_OVERFLOW);
        if self.row.begin_reveal(now_ms)
            && let Some((start, end)) = self.row.revealed_band(self.typed_config.layout.icon_size)
        {
            self.router.provision_band(start, end, now_ms);
        }
        self.router
            .recompute_band(&self.row, &self.typed_config, now_ms);
        self.refresh_live_samples();
    }
    /// Panel opened: seed continuous model panels at their target value.
    pub fn begin_model_panel(&mut self, name: &str) {
        match name {
            APPLET_BATTERY => self.models.battery.slider.begin_open(),
            APPLET_WORKSPACES => self.models.workspaces.slider.begin_open(),
            _ => {}
        }
    }
    /// Start the closing timeline for the open panel. Teardown stays deferred
    /// until the cubic ease-in close reaches zero growth.
    pub fn begin_close_open_panel(&mut self, now_ms: f64) {
        let Some(name) = self.panel_hub.current().map(str::to_string) else {
            return;
        };
        self.models.pointer_drag = None;
        let config = self.typed_config.clone();
        if self.live.panel.name.as_deref() != Some(name.as_str()) || self.live.panel.closing {
            return;
        }
        self.live
            .panel
            .start_close(now_ms, config.timing.pill_anim.max(0.0));
        if !self.live.panel.is_animating() {
            self.close_open_panel(now_ms);
            return;
        }
        self.sync_panel_growths();
        self.refresh_live_samples();
    }
    /// Close the current applet panel and refresh the row band.
    pub fn close_open_panel(&mut self, now_ms: f64) -> Option<String> {
        let name = self.panel_hub.close_open_panel()?;
        let config = self.typed_config.clone();
        self.live.clear_panel(&name, now_ms, &config);
        match name.as_str() {
            APPLET_BATTERY => self.models.battery.slider.on_panel_closed(),
            APPLET_WORKSPACES => self.models.workspaces.slider.on_panel_closed(),
            _ => {}
        }
        self.row.set_panel_open(&name, false);
        self.row.detach_panel(&name);
        self.row.end_reveal(now_ms);
        self.panel_auto_close
            .set_panel_state(false, PanelOrigin::Pointer, now_ms);
        self.router
            .settle_band(&self.row, &self.typed_config, now_ms);
        self.models.pointer_drag = None;
        self.refresh_live_samples();
        Some(name)
    }
    pub(super) fn finish_retired_panel(&mut self, name: &str, now_ms: f64) {
        let config = self.typed_config.clone();
        self.live.clear_panel(name, now_ms, &config);
        match name {
            APPLET_BATTERY => self.models.battery.slider.on_panel_closed(),
            APPLET_WORKSPACES => self.models.workspaces.slider.on_panel_closed(),
            _ => {}
        }
        self.row.set_panel_open(name, false);
        self.row.detach_panel(name);
        self.row.end_reveal(now_ms);
        self.refresh_live_samples();
    }
    fn tablet_deactivation_changed(&self) -> bool {
        if !self.models.tablet_seeded {
            return false;
        }
        let desired = !self.models.tablet;
        let workspaces = self.row.deactivated().contains(APPLET_WORKSPACES);
        let keyboard = self.row.deactivated().contains(APPLET_KEYBOARD);
        desired != workspaces || desired != keyboard
    }
    /// Apply live hide/deactivate/attention rules from the applet models.
    pub fn sync_model_visibility(&mut self) -> Vec<RouteEvent> {
        if self.shutdown_phase.is_some() || self.quit_requested {
            self.sync_applet_visibility();
            let now = self.host_now_ms as f64;
            if self.row.is_animating() {
                self.router
                    .recompute_band(&self.row, &self.typed_config, now);
            }
            return Vec::new();
        }
        if self.pending_overflow_transition.is_some() || self.row.defers_model_visibility() {
            if self.tablet_deactivation_changed() {
                self.interrupt_overflow_transition(self.host_now_ms as f64);
            } else {
                self.sync_applet_visibility();
                let now = self.host_now_ms as f64;
                self.refresh_allocation_band(now, false);
                if self.row.is_animating() {
                    self.router
                        .recompute_band(&self.row, &self.typed_config, now);
                } else {
                    let _ = self.router.settle_band(&self.row, &self.typed_config, now);
                }
                return Vec::new();
            }
        }
        let was_transitioning = self.row.is_overflow_transitioning();
        let models = &self.models;
        if models.tablet_seeded {
            let deactivated = !models.tablet;
            if deactivated {
                self.row.clear_deferred_reconcile();
                self.row.set_applet_deactivated(APPLET_WORKSPACES, true);
                self.row.set_applet_deactivated(APPLET_KEYBOARD, true);
            } else if !self.row.is_revealed() && self.configured_pill_size.is_some() {
                self.row.stage_applet_deactivated(APPLET_WORKSPACES, false);
                self.row.stage_applet_deactivated(APPLET_KEYBOARD, false);
            } else {
                self.row.set_applet_deactivated(APPLET_WORKSPACES, false);
                self.row.set_applet_deactivated(APPLET_KEYBOARD, false);
            }
        }
        self.row.set_applet_hidden(APPLET_LOCK_SESSION, true);
        self.row.set_applet_hidden(APPLET_POWER, true);
        self.row.set_applet_hidden(APPLET_WIFI, models.wifi.hidden);
        self.row
            .set_applet_hidden(APPLET_BLUETOOTH, models.bluetooth.hidden);
        self.row
            .set_applet_hidden(APPLET_SCREENGRAB, models.screengrab.hidden);
        self.row
            .set_applet_hidden(APPLET_MEDIA, models.media.hidden);
        self.row
            .set_applet_attention(APPLET_SCREENGRAB, models.screengrab.attention);
        let now = self.host_now_ms as f64;
        self.row.flush_deferred_visibility_movement(now);
        self.lock_input_for_visibility_transition(was_transitioning, now);
        self.sync_applet_visibility();
        let allow_shrink = !self.row.is_revealed()
            && !self.row.is_revealing()
            && !self.row.is_animating()
            && !self.row.is_move_mode();
        self.refresh_allocation_band(now, allow_shrink);
        let mut settled = if self.row.is_revealing() || self.row.is_animating() {
            self.router
                .recompute_band(&self.row, &self.typed_config, now);
            Vec::new()
        } else {
            self.router.settle_band(&self.row, &self.typed_config, now)
        };
        settled.extend(self.flush_deferred_pill_layout(now));
        settled
    }
    /// Start a staged visibility animation once the pill layer extent matches
    /// the requested allocation, so the first frame lands on the resized layer.
    pub(super) fn flush_deferred_pill_layout(&mut self, now: f64) -> Vec<RouteEvent> {
        if !self.row.has_deferred_reconcile() {
            return Vec::new();
        }
        if self.configured_pill_size != Some(self.layer_specs()[0].wire_size()) {
            return Vec::new();
        }
        let was_transitioning = self.row.is_overflow_transitioning();
        self.row.flush_deferred_reconcile(now);
        self.lock_input_for_visibility_transition(was_transitioning, now);
        self.scene_dirty = true;
        self.deadline_cache = Some(0);
        self.router
            .recompute_band(&self.row, &self.typed_config, now);
        self.refresh_live_samples();
        self.router.settle_band(&self.row, &self.typed_config, now)
    }
    pub(crate) fn close_overflow_panel(&mut self, now_ms: f64) {
        let config = self.typed_config.clone();
        if !self.panel_hub.is_open() {
            self.panel_auto_close
                .set_panel_state(false, PanelOrigin::Pointer, now_ms);
        }
        if self.live.panel_open(APPLET_OVERFLOW) {
            if !self.live.is_closing(APPLET_OVERFLOW) {
                self.live
                    .panel
                    .start_close(now_ms, config.timing.pill_anim.max(0.0));
            }
            return;
        }
        self.finalize_overflow_close(now_ms);
    }
    pub(crate) fn finalize_overflow_close(&mut self, now_ms: f64) {
        if !self.panel_hub.is_open() {
            self.panel_auto_close
                .set_panel_state(false, PanelOrigin::Pointer, now_ms);
        }
        self.row.set_panel_open(APPLET_OVERFLOW, false);
        self.row.detach_panel(APPLET_OVERFLOW);
        self.row.set_overflow_panel_open(false, now_ms);
        self.clock.panel_toggled = false;
        self.row.end_reveal(now_ms);
        self.router
            .recompute_band(&self.row, &self.typed_config, now_ms);
    }
    pub(super) fn panel_open_at(&self, x: f64, y: f64) -> Option<String> {
        let current = self.panel_hub.current().map(str::to_string).or_else(|| {
            (self.row.is_overflow_panel_open() && self.live.panel_open(APPLET_OVERFLOW))
                .then(|| APPLET_OVERFLOW.to_string())
        })?;
        let (captured, hit) = self.router.capture_at(&self.row, &self.typed_config, x, y);
        (captured && hit.as_deref() == Some(current.as_str())).then_some(current)
    }
}
