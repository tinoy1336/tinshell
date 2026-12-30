use super::*;
use crate::config::{
    APPLET_BLUETOOTH, APPLET_OVERFLOW, APPLET_SCREENGRAB, APPLET_WIFI, APPLET_WORKSPACES,
};

impl DockApp {
    pub(super) fn handle_move_pointer(
        &mut self,
        kind: &PointerKind,
        x: f64,
        y: f64,
        now: f64,
    ) -> bool {
        if !self.row.is_move_mode() {
            return false;
        }
        match kind {
            PointerKind::Press(button) if *button == PRIMARY_POINTER_BUTTON => {
                if self
                    .router
                    .hit(&self.row, &self.typed_config, x, y)
                    .as_deref()
                    != Some(APPLET_OVERFLOW)
                {
                    return true;
                }
                self.router.clear_touch_press();
                if self.move_double_press(now) {
                    self.commit_move_cancel(now, InputSource::Pointer, Some((x, y)));
                    return true;
                }
                self.move_last_press_ms = Some(now);
                self.move_pointer_down = true;
                self.move_drag_origin = Some((x, y));
                self.row.begin_move_drag(false, now);
                true
            }
            PointerKind::Motion => {
                if self.move_pointer_down {
                    let origin = self.move_drag_origin.unwrap_or((x, y));
                    self.row.update_move_drag(x - origin.0, y - origin.1);
                    if self.row.is_moving_drag() {
                        // A real drag is not a double click: motion resets the
                        // gesture click press counter.
                        self.move_last_press_ms = None;
                        self.router.forget_pointer();
                    }
                    self.refresh_live_samples();
                }
                true
            }
            PointerKind::Release(button) if *button == PRIMARY_POINTER_BUTTON => {
                if self.move_pointer_down {
                    self.move_pointer_down = false;
                    self.move_drag_origin = None;
                    if self.row.end_move_drag(now)
                        && let Some(position) = self.row.move_snap_pos().map(ToString::to_string)
                    {
                        self.state.set_position(&position);
                    }
                    self.refresh_live_samples();
                }
                true
            }
            _ => true,
        }
    }
    pub(super) fn handle_move_touch(
        &mut self,
        phase: &TouchPhase,
        x: f64,
        y: f64,
        now: f64,
    ) -> bool {
        if !self.row.is_move_mode() {
            return false;
        }
        match phase {
            TouchPhase::Down => {
                if self
                    .router
                    .hit(&self.row, &self.typed_config, x, y)
                    .as_deref()
                    != Some(APPLET_OVERFLOW)
                {
                    return true;
                }
                self.router.note_touch_press(now);
                if self.move_double_press(now) {
                    self.commit_move_cancel(now, InputSource::Touch, None);
                    return true;
                }
                self.move_last_press_ms = Some(now);
                self.move_pointer_down = true;
                self.move_drag_origin = Some((x, y));
                self.row.begin_move_drag(true, now);
                true
            }
            TouchPhase::Motion => {
                if self.move_pointer_down {
                    let origin = self.move_drag_origin.unwrap_or((x, y));
                    self.row.update_move_drag(x - origin.0, y - origin.1);
                    if self.row.is_moving_drag() {
                        self.move_last_press_ms = None;
                    }
                    self.refresh_live_samples();
                }
                true
            }
            TouchPhase::Up | TouchPhase::Cancel => {
                if self.move_pointer_down {
                    self.move_pointer_down = false;
                    self.move_drag_origin = None;
                    if self.row.end_move_drag(now)
                        && let Some(position) = self.row.move_snap_pos().map(ToString::to_string)
                    {
                        self.state.set_position(&position);
                    }
                    self.refresh_live_samples();
                }
                true
            }
        }
    }
    pub(super) fn move_double_press(&self, now: f64) -> bool {
        self.move_last_press_ms
            .is_some_and(|last| now - last >= 0.0 && now - last <= MOVE_DOUBLE_PRESS_MS)
    }
    pub(super) fn commit_move_cancel(
        &mut self,
        now: f64,
        source: InputSource,
        pointer: Option<(f64, f64)>,
    ) {
        self.move_last_press_ms = None;
        self.move_pointer_down = false;
        self.move_drag_origin = None;
        if let Some(position) = self.row.move_snap_pos().map(ToString::to_string) {
            self.state.set_position(&position);
        }
        self.move_cancel_rearm = true;
        if let (InputSource::Pointer, Some((x, y))) = (source, pointer)
            && let Some((ox, oy)) = self.pill_layer_origin()
        {
            self.cursor_screen = Some((x + ox, y + oy));
        }
        let cause = match source {
            InputSource::Pointer => {
                let (x, y) = pointer.unwrap_or((0.0, 0.0));
                MoveExitCause::Pointer { x, y }
            }
            InputSource::Touch => MoveExitCause::Touch,
        };
        let action = self.row.commit_move();
        self.apply_row_action_with_exit(action, now, cause);
        self.update_clock_readouts(now.max(0.0) as u64);
        self.sync_model_visibility();
        self.refresh_live_samples();
    }
    pub(super) fn clear_row_cursor_state(&mut self, now: f64) {
        let names: Vec<String> = self.row.cursor_inside().iter().cloned().collect();
        for name in names {
            self.row.cursor_leave(&name, now);
        }
    }
    pub(crate) fn enter_move_mode_now(
        &mut self,
        now_ms: u64,
        return_mode: crate::state::OverflowMode,
    ) {
        let now = now_ms as f64;
        self.move_pointer_down = false;
        self.move_drag_origin = None;
        self.move_last_press_ms = None;
        self.close_overflow_panel(now);
        self.row.set_interaction_blocked(false);
        self.row.enter_move_mode(now);
        self.move_return_mode = Some(return_mode);
        self.router
            .collapse_to_slot(&self.row, &self.typed_config, APPLET_OVERFLOW, now);
        let dur = self.typed_config.timing.fade_anim.max(0.0);
        let easing = self.typed_config.timing.fade_easing;
        self.overflow_move_glyph.set_state(true, now, dur, easing);
        self.scene_dirty = true;
        self.deadline_cache = Some(0);
        self.sync_applet_visibility();
        self.refresh_live_samples();
    }
    pub(super) fn clear_move_mode_state(
        &mut self,
        now_ms: u64,
        return_mode: crate::state::OverflowMode,
    ) {
        self.move_pointer_down = false;
        self.move_drag_origin = None;
        self.move_last_press_ms = None;
        self.move_cancel_rearm = false;
        if self.row.is_move_mode() {
            self.row.exit_move_mode();
        }
        let now = now_ms as f64;
        let config = self.typed_config.clone();
        if self.live.panel_open(APPLET_OVERFLOW) || self.live.is_closing(APPLET_OVERFLOW) {
            self.live.clear_panel(APPLET_OVERFLOW, now, &config);
        }
        if self.panel_hub.current() == Some(APPLET_OVERFLOW) {
            self.panel_hub.close_open_panel();
        }
        self.panel_auto_close
            .set_panel_state(false, PanelOrigin::Pointer, now);
        self.row.set_overflow_panel_open(false, now);
        self.row.set_panel_open(APPLET_OVERFLOW, false);
        self.row.detach_panel(APPLET_OVERFLOW);
        self.row.end_reveal(now);
        self.clock.panel_toggled = false;
        self.clock.cursor_in_overflow = false;
        let mode_step = match return_mode {
            crate::state::OverflowMode::Hide => 0,
            crate::state::OverflowMode::Show => 1,
            crate::state::OverflowMode::Auto => 2,
        };
        self.models.overflow.set_direct(mode_step);
        let dur = self.typed_config.timing.fade_anim.max(0.0);
        let easing = self.typed_config.timing.fade_easing;
        self.overflow_move_glyph.set_state(false, now, dur, easing);
        self.router.clear_touch_press();
        self.router.set_band_frozen(false);
    }
    /// Resume the overflow clock after move exit according to how it ended.
    pub(super) fn rearm_clock_after_move(&mut self, now_ms: f64, cause: MoveExitCause) {
        let now_u = now_ms.max(0.0) as u64;
        let now = now_ms.max(0.0);
        if !self.typed_config.appearance.clock.enabled {
            self.clock_deadline_ms = None;
            return;
        }
        let interval = self.typed_config.timing.clock_tick_ms.max(1.0) as u64;
        self.clock_deadline_ms = Some(now_u.saturating_add(interval));
        let config = self.typed_config.clone();
        let active = self.clock_is_active();
        let mut state = match cause {
            MoveExitCause::Pointer { .. } if active => {
                self.clock_timeline.advance(now, true, &config)
            }
            _ => self.clock_timeline.fade_in_now(now, &config),
        };
        state.panel_toggled = self.clock.panel_toggled;
        state.cursor_in_overflow = self.clock.cursor_in_overflow;
        state.notch = self.clock.notch.take();
        state.notch_layers = self.clock.notch_layers.take();
        state.text_layers = self.clock.text_layers.take();
        state.recording_pulse = self.clock.recording_pulse;
        self.clock = state;
        self.scene_dirty = true;
        self.deadline_cache = Some(0);
    }
    /// Handle pointer events that belong to the open applet panel.
    pub(super) fn handle_panel_pointer(
        &mut self,
        kind: &PointerKind,
        x: f64,
        y: f64,
        source: InputSource,
        now: f64,
    ) -> bool {
        match kind {
            PointerKind::Press(button) if *button == PRIMARY_POINTER_BUTTON => {
                if let Some(name) = self.panel_open_at(x, y) {
                    self.begin_panel_drag(&name, x, y, source, now);
                    return true;
                }
                false
            }
            PointerKind::Motion => {
                if self.models.pointer_drag.is_some() {
                    self.update_panel_drag(x, y, now);
                    return true;
                }
                false
            }
            PointerKind::Release(button) if *button == PRIMARY_POINTER_BUTTON => {
                if self.models.pointer_drag.is_some() {
                    self.finish_panel_drag(x, y, now);
                    return true;
                }
                false
            }
            PointerKind::Leave => self.models.pointer_drag.is_some(),
            _ => false,
        }
    }
    pub(super) fn handle_panel_touch(
        &mut self,
        phase: &TouchPhase,
        x: f64,
        y: f64,
        now: f64,
    ) -> bool {
        match phase {
            TouchPhase::Down => {
                if let Some(name) = self.panel_open_at(x, y) {
                    self.panel_hub.set_origin(PanelOrigin::Touch);
                    self.panel_auto_close
                        .set_panel_state(true, PanelOrigin::Touch, now);
                    self.begin_panel_drag(&name, x, y, InputSource::Touch, now);
                    return true;
                }
                false
            }
            TouchPhase::Motion => {
                if self.models.pointer_drag.is_some() {
                    self.update_panel_drag(x, y, now);
                    return true;
                }
                false
            }
            TouchPhase::Up => {
                if self.models.pointer_drag.is_some() {
                    self.finish_panel_drag(x, y, now);
                    self.panel_auto_close.note_touch_interaction(now);
                    return true;
                }
                false
            }
            TouchPhase::Cancel => {
                if self.models.pointer_drag.is_some() {
                    self.cancel_panel_drag();
                    return true;
                }
                false
            }
        }
    }
    pub(super) fn begin_panel_drag(
        &mut self,
        name: &str,
        x: f64,
        y: f64,
        source: InputSource,
        _now: f64,
    ) {
        let geometry = self.row.geometry().clone();
        let config = self.typed_config.clone();
        let coord = crate::applet_live::panel_value_coord(&geometry, x, y);
        let from_touch = source == InputSource::Touch;
        let origin = self.panel_hub.origin().unwrap_or(PanelOrigin::Pointer);
        let mut state = crate::applet_live::DragState {
            live: &mut self.live,
            models: &mut self.models,
            live_commits: &mut self.live_commits,
        };
        if name == APPLET_WORKSPACES {
            crate::applet_live::begin_workspace_panel_drag_state(
                name, coord, &geometry, &config, origin, from_touch, &mut state,
            );
        } else {
            crate::applet_live::begin_panel_drag_state(
                name, coord, &geometry, &config, origin, from_touch, &mut state,
            );
        }
    }
    pub(super) fn update_panel_drag(&mut self, x: f64, y: f64, now: f64) {
        let geometry = self.row.geometry().clone();
        let config = self.typed_config.clone();
        let coord = crate::applet_live::panel_value_coord(&geometry, x, y);
        let is_workspace = self
            .models
            .pointer_drag
            .as_ref()
            .is_some_and(|drag| drag.name == APPLET_WORKSPACES);
        let updated = if is_workspace {
            crate::applet_live::update_workspace_panel_drag_state(
                coord,
                &geometry,
                &config,
                &mut self.models,
            )
        } else {
            let mut state = crate::applet_live::DragState {
                live: &mut self.live,
                models: &mut self.models,
                live_commits: &mut self.live_commits,
            };
            crate::applet_live::update_panel_drag_state(
                coord,
                &geometry,
                &config,
                &mut state,
                now.max(0.0) as u64,
            )
        };
        if updated {
            self.refresh_live_samples();
        }
    }
    pub(super) fn finish_panel_drag(&mut self, x: f64, y: f64, now: f64) {
        let geometry = self.row.geometry().clone();
        let config = self.typed_config.clone();
        let coord = crate::applet_live::panel_value_coord(&geometry, x, y);
        let Some(drag) = self.models.pointer_drag.take() else {
            return;
        };
        if drag.name == APPLET_WORKSPACES {
            let value = crate::applet_live::finish_workspace_panel_drag_state(
                &drag,
                coord,
                &geometry,
                &config,
                now,
                &self.live,
                &mut self.models,
            );
            self.commit_continuous_value(APPLET_WORKSPACES, value, now);
        } else {
            let finish = {
                let mut state = crate::applet_live::DragState {
                    live: &mut self.live,
                    models: &mut self.models,
                    live_commits: &mut self.live_commits,
                };
                crate::applet_live::finish_panel_drag_state(
                    &drag, coord, &geometry, &config, now, &mut state,
                )
            };
            for commit in finish.commits {
                match commit {
                    crate::applet_live::DragCommit::Live { key, value } => {
                        self.commit_live_continuous(&key, value)
                    }
                    crate::applet_live::DragCommit::Value { key, value } => {
                        self.commit_continuous_value(&key, value, now)
                    }
                }
            }
            if let Some((other, target)) = finish.step_target
                && matches!(
                    other.as_str(),
                    APPLET_WIFI | APPLET_BLUETOOTH | APPLET_SCREENGRAB
                )
            {
                if self.step_selection_pins_menu(&other, target) {
                    self.live.cancel_leave(&other);
                    self.menus.option_pin = Some(other);
                } else if self.menus.option_pin.as_deref() == Some(other.as_str()) {
                    self.menus.option_pin = None;
                }
            }
        }
        if drag.from_touch || drag.origin == PanelOrigin::Touch {
            self.panel_auto_close.note_touch_interaction(now);
        }
        self.refresh_live_samples();
    }
    pub(super) fn cancel_panel_drag(&mut self) {
        // Restore the value the drag started from.
        let Some(drag) = self.models.pointer_drag.take() else {
            return;
        };
        if drag.name == APPLET_WORKSPACES {
            crate::applet_live::cancel_workspace_panel_drag_state(&drag, &mut self.models);
        } else {
            let mut state = crate::applet_live::DragState {
                live: &mut self.live,
                models: &mut self.models,
                live_commits: &mut self.live_commits,
            };
            crate::applet_live::cancel_panel_drag_state(&drag, &mut state);
        }
    }
    pub(super) fn apply_row_action(&mut self, action: RowAction, now_ms: f64) {
        self.apply_row_action_with_exit(action, now_ms, MoveExitCause::Timeout);
    }
    pub(crate) fn pill_layer_origin(&self) -> Option<(f64, f64)> {
        let spec = self.layer_specs().into_iter().next()?;
        let (width, height) = spec.wire_size();
        let width = f64::from(width);
        let height = f64::from(height);
        let x = if spec.anchors.contains(Anchors::LEFT) {
            f64::from(spec.margins.left)
        } else if spec.anchors.contains(Anchors::RIGHT) {
            self.screen_size.0 - f64::from(spec.margins.right) - width
        } else {
            (self.screen_size.0 - width) / 2.0
        };
        let y = if spec.anchors.contains(Anchors::TOP) {
            f64::from(spec.margins.top)
        } else if spec.anchors.contains(Anchors::BOTTOM) {
            self.screen_size.1 - f64::from(spec.margins.bottom) - height
        } else {
            (self.screen_size.1 - height) / 2.0
        };
        Some((x, y))
    }
    pub(super) fn apply_row_action_with_exit(
        &mut self,
        action: RowAction,
        now_ms: f64,
        cause: MoveExitCause,
    ) {
        match action {
            RowAction::None => {}
            RowAction::Collapse => {
                let was_transitioning = self.row.is_overflow_transitioning();
                let layout_pending = self.configured_pill_size.is_some()
                    && self.configured_pill_size != Some(self.layer_specs()[0].wire_size());
                if layout_pending && self.row.has_pending_visible() {
                    self.row.complete_session_deferred(now_ms);
                } else {
                    self.row.complete_session(now_ms);
                }
                self.lock_input_for_visibility_transition(was_transitioning, now_ms);
                self.refresh_allocation_band(now_ms, true);
                let events = self
                    .router
                    .settle_band(&self.row, &self.typed_config, now_ms);
                self.apply_route_events(events, now_ms);
            }
            RowAction::SettleBand => {
                self.refresh_allocation_band(now_ms, true);
                let events = self
                    .router
                    .settle_band(&self.row, &self.typed_config, now_ms);
                self.apply_route_events(events, now_ms);
            }
            RowAction::RebuildDock => {
                let was_move = self.move_return_mode.is_some();
                let return_mode = self
                    .pending_overflow_transition
                    .take()
                    .or_else(|| self.move_return_mode.take())
                    .unwrap_or_else(|| self.state.overflow_mode_value());
                if let Some(position) = self.row.move_snap_pos().map(ToString::to_string) {
                    self.state.set_position(&position);
                }
                self.rebuild_row();
                self.clear_move_mode_state(now_ms.max(0.0) as u64, return_mode);
                self.clear_row_cursor_state(now_ms);
                self.clear_hover_state(now_ms);
                self.router.forget_pointer();
                self.router.clear_touch_press();
                let events = Vec::new();
                if was_move
                    && !self.suppress_move_return_transition
                    && return_mode != crate::state::OverflowMode::Hide
                {
                    self.row
                        .settle_to_mode_settled(crate::state::OverflowMode::Hide);
                    self.start_mode_transition_motion(
                        crate::state::OverflowMode::Hide,
                        return_mode,
                        now_ms.max(0.0) as u64,
                    );
                }
                self.apply_route_events(events, now_ms);
                if was_move {
                    self.pending_cursor_route = true;
                    self.sync_interaction_resume(now_ms.max(0.0) as u64);
                }
                self.rearm_clock_after_move(now_ms, cause);
            }
            RowAction::ExitMoveMode => {
                let was_move = self.move_return_mode.is_some();
                let return_mode = self
                    .pending_overflow_transition
                    .take()
                    .or_else(|| self.move_return_mode.take())
                    .unwrap_or_else(|| self.row.mode());
                self.clear_move_mode_state(now_ms.max(0.0) as u64, return_mode);
                self.clear_row_cursor_state(now_ms);
                self.clear_hover_state(now_ms);
                self.router.forget_pointer();
                self.router.clear_touch_press();
                let events = self
                    .router
                    .settle_band(&self.row, &self.typed_config, now_ms);
                if was_move
                    && !self.suppress_move_return_transition
                    && return_mode != crate::state::OverflowMode::Hide
                {
                    self.row
                        .settle_to_mode_settled(crate::state::OverflowMode::Hide);
                    self.start_mode_transition_motion(
                        crate::state::OverflowMode::Hide,
                        return_mode,
                        now_ms.max(0.0) as u64,
                    );
                }
                self.apply_route_events(events, now_ms);
                if was_move {
                    self.pending_cursor_route = true;
                    self.sync_interaction_resume(now_ms.max(0.0) as u64);
                }
                self.rearm_clock_after_move(now_ms, cause);
            }
        }
    }
}
