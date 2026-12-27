use super::*;
use crate::config::{
    APPLET_BATTERY, APPLET_BLUETOOTH, APPLET_BRIGHTNESS, APPLET_OVERFLOW, APPLET_SCREENGRAB,
    APPLET_VOLUME, APPLET_WIFI, APPLET_WORKSPACES,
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
    pub(super) fn prepare_pointer_after_move(&mut self, x: f64, y: f64, now: f64) {
        self.clear_hover_state(now);
        self.router.clear_touch_press();
        self.router.last_leave = None;
        self.router.last_pointer = Some((x, y));
        self.router.last_in_bounds_motion_ms = now;
        self.router.now_ms = now;
    }
    pub(super) fn clear_move_mode_state(&mut self, now_ms: u64) {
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
        let mode_step = match self.row.mode() {
            crate::state::OverflowMode::Hide => 0,
            crate::state::OverflowMode::Show => 1,
            crate::state::OverflowMode::Auto => 2,
        };
        self.models.overflow.set_direct(mode_step);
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
            MoveExitCause::Timeout | MoveExitCause::Explicit => {
                self.clock_timeline.show_now(wall_dial_time())
            }
            MoveExitCause::Touch => self.clock_timeline.fade_in_now(now, &config),
            MoveExitCause::Pointer { .. } => {
                if active {
                    self.clock_timeline.advance(now, true, &config)
                } else {
                    self.clock_timeline.fade_in_now(now, &config)
                }
            }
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
        let start_muted = if name == APPLET_VOLUME {
            self.live
                .applet(APPLET_VOLUME)
                .is_some_and(|applet| applet.muted)
        } else {
            false
        };
        let (anchor_value, anchor_centre, start_display) = match name {
            APPLET_VOLUME | APPLET_BRIGHTNESS => {
                let applet = self.live.applet(name);
                let target = applet.map(|applet| applet.target).unwrap_or(0.0);
                let display = applet.map(|applet| applet.display).unwrap_or(0.0);
                (
                    target,
                    crate::panels::value_to_icon_centre_y(&config, &geometry, target, 0.0, 100.0),
                    display,
                )
            }
            APPLET_BATTERY => {
                let slider = &self.models.battery.slider;
                (
                    slider.target,
                    crate::panels::value_to_icon_centre_y(
                        &config,
                        &geometry,
                        slider.target,
                        0.0,
                        100.0,
                    ),
                    slider.display,
                )
            }
            APPLET_WORKSPACES => {
                let slider = &self.models.workspaces.slider;
                (
                    slider.target,
                    crate::panels::value_to_icon_centre_y(
                        &config,
                        &geometry,
                        slider.target,
                        0.0,
                        100.0,
                    ),
                    slider.display,
                )
            }
            other => {
                let count = self.models.step_emojis(other, &config).len().max(2);
                let display = self
                    .models
                    .step_live(other)
                    .map(|step| step.display)
                    .unwrap_or(0.0);
                (
                    display,
                    crate::applet_live::step_coord_for_value(&config, &geometry, display, count),
                    display,
                )
            }
        };
        if matches!(name, APPLET_VOLUME | APPLET_BRIGHTNESS)
            && let Some(applet) = self.live.applet_mut(name)
        {
            applet.begin_drag();
        }
        self.models.pointer_drag = Some(crate::applet_live::PanelPointer {
            name: name.to_string(),
            press_coord: coord,
            anchor_value,
            anchor_centre,
            start_display,
            start_muted,
            dragging: false,
            from_touch,
            origin,
        });
    }
    pub(super) fn update_panel_drag(&mut self, x: f64, y: f64, now: f64) {
        let geometry = self.row.geometry().clone();
        let config = self.typed_config.clone();
        let coord = crate::applet_live::panel_value_coord(&geometry, x, y);
        let Some(drag) = self.models.pointer_drag.clone() else {
            return;
        };
        let off = coord - drag.press_coord;
        if !drag.dragging && off.abs() <= config.appearance.thresholds.drag_dead_zone.max(0.0) {
            return;
        }
        if let Some(pointer) = self.models.pointer_drag.as_mut() {
            pointer.dragging = true;
        }
        match drag.name.as_str() {
            APPLET_VOLUME | APPLET_BRIGHTNESS => {
                let range = (config.layout.pill_height - config.layout.icon_size).max(1.0) / 100.0;
                let raw =
                    (drag.anchor_value + geometry.grow_dir as f64 * off / range).clamp(0.0, 100.0);
                let target = raw.round().clamp(0.0, 100.0);
                if let Some(applet) = self.live.applet_mut(&drag.name) {
                    applet.display = raw;
                    applet.target = target;
                }
                self.apply_live_commit_state(&drag.name, target);
                self.live_commits
                    .schedule(&drag.name, target, now.max(0.0) as u64);
            }
            APPLET_BATTERY => {
                let range = (config.layout.pill_height - config.layout.icon_size).max(1.0) / 100.0;
                let raw = drag.anchor_value + geometry.grow_dir as f64 * off / range;
                self.models.battery.slider.drag_to(raw);
            }
            APPLET_WORKSPACES => {
                let range = (config.layout.pill_height - config.layout.icon_size).max(1.0) / 100.0;
                let raw = drag.anchor_value + geometry.grow_dir as f64 * off / range;
                self.models.workspaces.slider.drag_to(raw);
            }
            other => {
                let count = self.models.step_emojis(other, &config).len().max(2);
                let display = crate::applet_live::step_value_from_coord(
                    &config,
                    &geometry,
                    drag.anchor_centre + off,
                    count,
                );
                if let Some(step) = self.models.step_live_mut(other) {
                    step.drag_to(display.clamp(0.0, (count - 1) as f64));
                }
            }
        }
        self.refresh_live_samples();
    }
    pub(super) fn finish_panel_drag(&mut self, x: f64, y: f64, now: f64) {
        let geometry = self.row.geometry().clone();
        let config = self.typed_config.clone();
        let coord = crate::applet_live::panel_value_coord(&geometry, x, y);
        let Some(drag) = self.models.pointer_drag.take() else {
            return;
        };
        match drag.name.as_str() {
            APPLET_VOLUME | APPLET_BRIGHTNESS => {
                let value = if drag.dragging {
                    self.live
                        .applet(&drag.name)
                        .map(|applet| applet.target)
                        .unwrap_or(drag.start_display)
                } else {
                    crate::panels::icon_centre_y_to_value(&config, &geometry, coord, 0.0, 100.0)
                        .round()
                        .clamp(0.0, 100.0)
                };
                let opening = self.live.panel_opening(&drag.name);
                if let Some(applet) = self.live.applet_mut(&drag.name) {
                    applet.end_drag();
                    if drag.dragging {
                        applet.target = value;
                        applet.start_settle(now, &config, opening);
                    } else {
                        applet.display = value;
                        applet.target = value;
                        applet.start_settle(now, &config, false);
                    }
                }
                if let Some(commit_value) =
                    self.live_commits
                        .take_final(&drag.name, value, now.max(0.0) as u64)
                {
                    self.commit_live_continuous(&drag.name, commit_value);
                }
            }
            APPLET_BATTERY => {
                let opening = self.live.panel_opening(APPLET_BATTERY);
                let slider = &mut self.models.battery.slider;
                if drag.dragging {
                    slider.start_settle(now, &config, opening);
                } else {
                    let value = crate::panels::icon_centre_y_to_value(
                        &config, &geometry, coord, 0.0, 100.0,
                    );
                    slider.click_value(value);
                }
                let value = slider.target;
                self.commit_continuous_value(APPLET_BATTERY, value, now);
            }
            APPLET_WORKSPACES => {
                let opening = self.live.panel_opening(APPLET_WORKSPACES);
                let slider = &mut self.models.workspaces.slider;
                if drag.dragging {
                    slider.start_settle(now, &config, opening);
                } else {
                    let value = crate::panels::icon_centre_y_to_value(
                        &config, &geometry, coord, 0.0, 100.0,
                    );
                    slider.click_value(value);
                }
                let value = slider.target;
                self.commit_continuous_value(APPLET_WORKSPACES, value, now);
            }
            other => {
                let count = self.models.step_emojis(other, &config).len().max(2);
                let target = if drag.dragging {
                    self.models
                        .step_live(other)
                        .map(|step| step.display)
                        .unwrap_or(0.0)
                } else {
                    crate::applet_live::step_value_from_coord(&config, &geometry, coord, count)
                }
                .round()
                .clamp(0.0, (count - 1) as f64) as usize;
                let pins_menu = matches!(other, APPLET_WIFI | APPLET_BLUETOOTH | APPLET_SCREENGRAB)
                    && self.step_selection_pins_menu(other, target);
                if let Some(step) = self.models.step_live_mut(other) {
                    step.start_snap(target, now, config.timing.step_snap.max(0.0));
                }
                if matches!(other, APPLET_WIFI | APPLET_BLUETOOTH | APPLET_SCREENGRAB) {
                    if pins_menu {
                        self.menus.option_pin = Some(other.to_string());
                        self.live.cancel_leave(other);
                    } else if self.menus.option_pin.as_deref() == Some(other) {
                        self.menus.option_pin = None;
                    }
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
        match drag.name.as_str() {
            APPLET_VOLUME | APPLET_BRIGHTNESS => {
                self.live_commits.cancel(&drag.name);
                if let Some(applet) = self.live.applet_mut(&drag.name) {
                    applet.end_drag();
                    applet.display = drag.start_display;
                    applet.target = drag.anchor_value;
                    applet.reading = drag.anchor_value;
                    if drag.name == APPLET_VOLUME {
                        applet.muted = drag.start_muted;
                    }
                }
            }
            APPLET_BATTERY => {
                let slider = &mut self.models.battery.slider;
                slider.display = drag.start_display;
                slider.target = (drag.start_display / slider.step).round() * slider.step;
            }
            APPLET_WORKSPACES => {
                let slider = &mut self.models.workspaces.slider;
                slider.display = drag.start_display;
                slider.target = (drag.start_display / slider.step).round() * slider.step;
            }
            other => {
                if let Some(step) = self.models.step_live_mut(other) {
                    step.drag_to(drag.start_display);
                }
            }
        }
    }
    pub(super) fn apply_row_action(&mut self, action: RowAction, now_ms: f64) {
        self.apply_row_action_with_exit(action, now_ms, MoveExitCause::Timeout);
    }
    pub(super) fn pill_layer_origin(&self) -> Option<(f64, f64)> {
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
    /// Move mode collapses the layer to the overflow disc; translate a pointer
    /// coordinate into the restored full-band surface after the origin moves.
    pub(super) fn moved_pointer(
        &self,
        old_origin: Option<(f64, f64)>,
        x: f64,
        y: f64,
    ) -> (f64, f64) {
        let Some(old) = old_origin else {
            return (x, y);
        };
        let Some(new) = self.pill_layer_origin() else {
            return (x, y);
        };
        (x + old.0 - new.0, y + old.1 - new.1)
    }
    pub(super) fn apply_row_action_with_exit(
        &mut self,
        action: RowAction,
        now_ms: f64,
        cause: MoveExitCause,
    ) {
        let old_origin = match cause {
            MoveExitCause::Pointer { .. } => self.pill_layer_origin(),
            _ => None,
        };
        match action {
            RowAction::None => {}
            RowAction::Collapse => {
                let layout_pending = self.configured_pill_size.is_some()
                    && self.configured_pill_size != Some(self.layer_specs()[0].wire_size());
                if layout_pending && self.row.has_pending_visible() {
                    self.row.complete_session_deferred(now_ms);
                } else {
                    self.row.complete_session(now_ms);
                }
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
                if let Some(position) = self.row.move_snap_pos().map(ToString::to_string) {
                    self.state.set_position(&position);
                }
                self.rebuild_row();
                self.clear_move_mode_state(now_ms.max(0.0) as u64);
                self.clear_row_cursor_state(now_ms);
                match cause {
                    MoveExitCause::Pointer { x, y } => {
                        let (x, y) = self.moved_pointer(old_origin, x, y);
                        self.prepare_pointer_after_move(x, y, now_ms);
                        let events =
                            self.router
                                .rearm_after_move(&self.row, &self.typed_config, now_ms);
                        self.apply_route_events(events, now_ms);
                    }
                    MoveExitCause::Touch => {
                        self.clear_hover_state(now_ms);
                        self.router.forget_pointer();
                        self.router.clear_touch_press();
                    }
                    MoveExitCause::Timeout | MoveExitCause::Explicit => {
                        self.clear_hover_state(now_ms);
                        self.router.forget_pointer();
                        self.router.clear_touch_press();
                    }
                }
                self.rearm_clock_after_move(now_ms, cause);
            }
            RowAction::ExitMoveMode => {
                self.clear_move_mode_state(now_ms.max(0.0) as u64);
                self.clear_row_cursor_state(now_ms);
                let events = match cause {
                    MoveExitCause::Pointer { x, y } => {
                        self.clear_hover_state(now_ms);
                        self.router.forget_pointer();
                        self.router.clear_touch_press();
                        let mut events =
                            self.router
                                .settle_band(&self.row, &self.typed_config, now_ms);
                        let (x, y) = self.moved_pointer(old_origin, x, y);
                        self.prepare_pointer_after_move(x, y, now_ms);
                        events.extend(self.router.rearm_after_move(
                            &self.row,
                            &self.typed_config,
                            now_ms,
                        ));
                        events
                    }
                    MoveExitCause::Touch => {
                        self.clear_hover_state(now_ms);
                        self.router.forget_pointer();
                        self.router.clear_touch_press();
                        self.router
                            .settle_band(&self.row, &self.typed_config, now_ms)
                    }
                    MoveExitCause::Timeout | MoveExitCause::Explicit => {
                        self.clear_hover_state(now_ms);
                        self.router.forget_pointer();
                        self.router.clear_touch_press();
                        self.router
                            .settle_band(&self.row, &self.typed_config, now_ms)
                    }
                };
                self.apply_route_events(events, now_ms);
                self.rearm_clock_after_move(now_ms, cause);
            }
        }
    }
}
