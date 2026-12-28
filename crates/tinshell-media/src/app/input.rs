//! Pointer, drag, touch, key and scroll handling for media windows.

use super::*;

/// Movement in logical pixels before a single touch is no longer a tap.
const TOUCH_TAP_SLOP_PX: f64 = 8.0;

fn contacts_midpoint_distance(
    contacts: &[(i32, f64, f64)],
    first: i32,
    second: i32,
) -> Option<((f64, f64), f64)> {
    let a = contacts.iter().find(|contact| contact.0 == first)?;
    let b = contacts.iter().find(|contact| contact.0 == second)?;
    let midpoint = ((a.1 + b.1) / 2.0, (a.2 + b.2) / 2.0);
    let distance = (a.1 - b.1).hypot(a.2 - b.2);
    Some((midpoint, distance))
}

impl MediaApp {
    pub(super) fn cancel_window_gestures(&mut self, id: usize) {
        if self.pointer_pan.is_some_and(|pan| pan.window_id == id) {
            self.pointer_pan = None;
        }
        if self
            .media_drag
            .as_ref()
            .is_some_and(|drag| drag.window_id == id)
        {
            self.media_drag = None;
            self.pending_drag_start = None;
        }
        self.touch.remove(&id);
    }

    pub(super) fn handle_media_pointer(
        &mut self,
        id: usize,
        kind: PointerKind,
        x: f64,
        y: f64,
        serial: Option<u32>,
        allow_drag: bool,
    ) -> bool {
        if self.window(id).is_some_and(|window| window.state.loading) {
            return true;
        }
        let Some(layout) = self.layout_for(id) else {
            return false;
        };
        let hit = media_hit_map(&layout).hit(Point::new(x, y));
        let overlay = self
            .window(id)
            .is_some_and(|window| media_point_on_overlay(&layout, &window.state, x, y));
        let context = MediaPointerContext {
            id,
            hit,
            x,
            y,
            now: self.now_ms,
            auto_hide: self.auto_hide_ms(),
            seek: layout.seek,
            overlay,
        };
        match kind {
            PointerKind::Motion | PointerKind::Enter => self.handle_media_motion(context),
            PointerKind::Leave => {
                if self.pointer_pan.is_some_and(|pan| pan.window_id == id) {
                    self.pointer_pan = None;
                }
                if self
                    .media_drag
                    .as_ref()
                    .is_some_and(|drag| drag.window_id == id && !drag.requested)
                {
                    self.media_drag = None;
                }
                if let Some(window) = self.window_mut(id) {
                    window.state.hover_name = false;
                    window.state.hover_zoom = false;
                }
                true
            }
            PointerKind::Press(0x110) => {
                self.handle_media_primary_press(context, serial, allow_drag)
            }
            PointerKind::Release(0x110) => {
                if self.pointer_pan.is_some_and(|pan| pan.window_id == id) {
                    self.pointer_pan = None;
                }
                self.finish_media_scrub(id);
                true
            }
            PointerKind::Axis { dy, .. } => self.apply_media_scroll(
                id,
                dy,
                false,
                (!overlay && hit.is_none()).then_some((x, y)),
            ),
            PointerKind::ScrollAxis {
                dy, source, stop, ..
            } => {
                if stop {
                    if let Some(window) = self.window_mut(id) {
                        window.state.reset_scroll_acc();
                    }
                    return true;
                }
                self.apply_media_scroll(
                    id,
                    dy,
                    source.is_touchpad(),
                    (!overlay && hit.is_none()).then_some((x, y)),
                )
            }
            PointerKind::Press(_) | PointerKind::Release(_) => true,
        }
    }

    fn finish_media_scrub(&mut self, id: usize) {
        let mut rate = None;
        if let Some(window) = self.window_mut(id)
            && window.state.scrubbing
        {
            rate = window.state.end_scrub();
        }
        if let Some(rate) = rate
            && let Some(window) = self.window_mut(id)
        {
            window.pipeline.set_speed(rate);
        }
        if rate.is_some() {
            self.mark_state_changed();
        }
        if self
            .media_drag
            .as_ref()
            .is_some_and(|drag| drag.window_id == id)
        {
            self.media_drag = None;
            self.pending_drag_start = None;
        }
        if self.pointer_pan.is_some_and(|pan| pan.window_id == id) {
            self.pointer_pan = None;
        }
    }

    fn apply_media_scroll(
        &mut self,
        id: usize,
        dy: f64,
        touchpad_unit: bool,
        anchor: Option<(f64, f64)>,
    ) -> bool {
        if let Some(window) = self.window_mut(id) {
            let handled = window.state.apply_scroll_at(dy, touchpad_unit, anchor);
            if handled {
                self.mark_state_changed();
            }
            return handled;
        }
        false
    }

    fn update_pointer_pan(&mut self, id: usize, x: f64, y: f64) -> bool {
        let (dx, dy) = match self.pointer_pan.as_mut() {
            Some(pan) if pan.window_id == id => {
                let dx = x - pan.last_x;
                let dy = y - pan.last_y;
                pan.last_x = x;
                pan.last_y = y;
                (dx, dy)
            }
            _ => return false,
        };
        self.window_mut(id)
            .is_some_and(|window| window.state.pan_by(dx, dy))
    }

    pub(super) fn handle_media_motion(&mut self, context: MediaPointerContext) -> bool {
        let MediaPointerContext {
            id,
            hit,
            x,
            y,
            now,
            auto_hide,
            seek,
            ..
        } = context;
        let panned = self.update_pointer_pan(id, x, y);
        let mut seek_seconds = None;
        let mut rate = None;
        if let Some(window) = self.window_mut(id) {
            window.state.hover_name = hit == Some(NAME_BUTTON);
            window.state.hover_zoom = hit == Some(ZOOM_BUTTON);
            window.state.on_motion(now, auto_hide);
            if window.state.scrubbing
                && let Some(seek) = seek
            {
                let update =
                    window
                        .state
                        .update_scrub(x - seek.x, y - seek.y, seek.width, 0.0, seek.height);
                seek_seconds = update.seek_seconds;
                rate = update.rate;
            }
        }
        if let Some(window) = self.window_mut(id) {
            if let Some(seconds) = seek_seconds {
                window.pipeline.seek_seconds(seconds);
            }
            if let Some(rate) = rate {
                window.pipeline.set_speed(rate);
            }
        }
        if seek_seconds.is_some() || rate.is_some() || panned {
            self.mark_state_changed();
        }
        self.update_media_drag(id, x, y);
        true
    }

    pub(super) fn handle_media_primary_press(
        &mut self,
        context: MediaPointerContext,
        serial: Option<u32>,
        allow_drag: bool,
    ) -> bool {
        let MediaPointerContext {
            id,
            hit,
            x,
            y,
            now,
            auto_hide,
            seek,
            overlay,
        } = context;
        if hit == Some(NAME_BUTTON) {
            self.request_picker(id);
            return true;
        }
        if hit == Some(ZOOM_BUTTON) {
            if let Some(window) = self.window_mut(id) {
                let action = if matches!(window.state.zoom, crate::zoom::Zoom::Fit) {
                    crate::zoom::ZoomAction::Actual
                } else {
                    crate::zoom::ZoomAction::Fit
                };
                window.state.set_zoom(action);
            }
            self.mark_state_changed();
            return true;
        }
        if hit == Some(SEEK_CATCHER)
            && let Some(seek) = seek
        {
            let speed = self
                .window(id)
                .map(|window| window.pipeline.status().speed)
                .unwrap_or(1.0);
            let mut seek_seconds = None;
            if let Some(window) = self.window_mut(id) {
                seek_seconds = window.state.begin_scrub(x - seek.x, seek.width, speed);
            }
            if let Some(seconds) = seek_seconds
                && let Some(window) = self.window_mut(id)
            {
                window.pipeline.seek_seconds(seconds);
            }
            if seek_seconds.is_some() {
                self.mark_state_changed();
            }
            return true;
        }
        if let Some(window) = self.window_mut(id) {
            window.state.on_motion(now, auto_hide);
        }
        let can_pan = self.window(id).is_some_and(|window| window.state.can_pan());
        if can_pan && !overlay {
            self.pointer_pan = Some(MediaPanDrag {
                window_id: id,
                last_x: x,
                last_y: y,
            });
        } else if allow_drag {
            self.begin_media_drag(id, x, y, serial);
        }
        true
    }

    pub fn set_active_zoom(&mut self, action: crate::zoom::ZoomAction) -> bool {
        let Some(index) = self.active_index() else {
            return false;
        };
        if self.windows[index].state.loading {
            return false;
        }
        self.windows[index].state.set_zoom(action);
        self.pump();
        self.mark_state_changed();
        true
    }

    pub fn debug_viewer_json(&self) -> serde_json::Value {
        let Some(index) = self.active_viewer_index() else {
            return serde_json::json!({"error": "no viewer window"});
        };
        let state = &self.windows[index].state;
        serde_json::json!({
            "mode": state.mode.as_str(),
            "path": state.path,
            "frames": state.animation_frames(),
        })
    }
    pub(super) fn begin_media_drag(&mut self, id: usize, x: f64, y: f64, serial: Option<u32>) {
        let Some(path) = self.current_media_path(id) else {
            return;
        };
        self.media_drag = Some(MediaDrag {
            window_id: id,
            start_x: x,
            start_y: y,
            path,
            serial: serial.unwrap_or(0),
            requested: false,
        });
    }

    pub(super) fn update_media_drag(&mut self, id: usize, x: f64, y: f64) {
        let request = {
            let Some(drag) = self.media_drag.as_mut() else {
                return;
            };
            if drag.window_id != id || drag.requested {
                return;
            }
            let dx = x - drag.start_x;
            let dy = y - drag.start_y;
            if dx * dx + dy * dy < MEDIA_DRAG_THRESHOLD_PX * MEDIA_DRAG_THRESHOLD_PX {
                return;
            }
            drag.requested = true;
            Some((drag.serial, drag.path.clone()))
        };
        let Some((serial, path)) = request else {
            return;
        };
        match crate::render::render_drag_icon(&self.render_style) {
            Ok(icon) => {
                self.pending_drag_start = Some(DragStartRequest {
                    serial,
                    paths: vec![path],
                    text: None,
                    icon,
                });
            }
            Err(_) => {
                if let Some(drag) = self.media_drag.as_mut() {
                    drag.requested = false;
                }
            }
        }
    }

    fn start_touch_pinch(&mut self, id: usize, first: i32, second: i32) {
        let Some((midpoint, distance)) = self
            .touch
            .get(&id)
            .and_then(|touch| contacts_midpoint_distance(&touch.contacts, first, second))
        else {
            if let Some(touch) = self.touch.get_mut(&id) {
                touch.mode = MediaTouchMode::Suppressed;
            }
            return;
        };
        let anchor = self
            .window(id)
            .and_then(|window| window.state.pinch_anchor(midpoint, distance));
        let Some(anchor) = anchor else {
            if let Some(touch) = self.touch.get_mut(&id) {
                touch.mode = MediaTouchMode::Suppressed;
            }
            return;
        };
        if let Some(touch) = self.touch.get_mut(&id) {
            touch.mode = MediaTouchMode::Pinch {
                first,
                second,
                anchor,
            };
        }
    }

    fn apply_touch_pinch(&mut self, id: usize) {
        let Some((first, second, anchor)) = self.touch.get(&id).and_then(|touch| {
            if let MediaTouchMode::Pinch {
                first,
                second,
                anchor,
            } = &touch.mode
            {
                Some((*first, *second, *anchor))
            } else {
                None
            }
        }) else {
            return;
        };
        let Some((midpoint, distance)) = self
            .touch
            .get(&id)
            .and_then(|touch| contacts_midpoint_distance(&touch.contacts, first, second))
        else {
            return;
        };
        let changed = self
            .window_mut(id)
            .is_some_and(|window| window.state.apply_pinch(anchor, midpoint, distance));
        if changed {
            self.mark_state_changed();
        }
    }

    pub(super) fn handle_media_touch(
        &mut self,
        id: usize,
        phase: TouchPhase,
        contact_id: i32,
        x: f64,
        y: f64,
    ) -> bool {
        if self.window(id).is_some_and(|window| window.state.loading) {
            return true;
        }
        match phase {
            TouchPhase::Down => self.handle_touch_down(id, contact_id, x, y),
            TouchPhase::Motion => self.handle_touch_motion(id, contact_id, x, y),
            TouchPhase::Up => self.handle_touch_up(id, contact_id),
            TouchPhase::Cancel => self.cancel_touch_gesture(id),
        }
    }

    fn handle_touch_down(&mut self, id: usize, contact_id: i32, x: f64, y: f64) -> bool {
        if self.pointer_pan.is_some_and(|pan| pan.window_id == id) {
            self.pointer_pan = None;
        }
        let existing = self.touch.get(&id).map_or(0, |touch| touch.contacts.len());
        if existing == 0 {
            let layout = self.layout_for(id);
            let hit = layout
                .as_ref()
                .and_then(|layout| media_hit_map(layout).hit(Point::new(x, y)));
            let now = self.now_ms;
            let auto_hide = self.auto_hide_ms();
            if let Some(window) = self.window_mut(id) {
                window.state.on_motion(now, auto_hide);
            }
            let kind = if hit == Some(SEEK_CATCHER) {
                self.handle_media_pointer(id, PointerKind::Press(0x110), x, y, None, false);
                SingleTouch::Scrub
            } else if hit.is_some() {
                SingleTouch::Button { x, y, moved: false }
            } else {
                SingleTouch::Content {
                    last_x: x,
                    last_y: y,
                }
            };
            let mut touch = MediaTouchState::default();
            touch.contacts.push((contact_id, x, y));
            touch.mode = MediaTouchMode::Single {
                contact: contact_id,
                kind,
            };
            self.touch.insert(id, touch);
            return true;
        }
        if let Some(touch) = self.touch.get_mut(&id) {
            if let Some(contact) = touch.contacts.iter_mut().find(|c| c.0 == contact_id) {
                contact.1 = x;
                contact.2 = y;
            } else {
                touch.contacts.push((contact_id, x, y));
            }
        }
        let pinching = matches!(
            self.touch.get(&id).map(|touch| &touch.mode),
            Some(MediaTouchMode::Pinch { .. })
        );
        if !pinching {
            let mode = self
                .touch
                .get_mut(&id)
                .map(|touch| std::mem::replace(&mut touch.mode, MediaTouchMode::Suppressed))
                .unwrap_or(MediaTouchMode::Idle);
            if let MediaTouchMode::Single {
                kind: SingleTouch::Scrub,
                ..
            } = mode
            {
                self.finish_media_scrub(id);
            }
            let contacts: Vec<(i32, f64, f64)> = self
                .touch
                .get(&id)
                .map(|touch| touch.contacts.clone())
                .unwrap_or_default();
            if contacts.len() >= 2 {
                self.start_touch_pinch(id, contacts[0].0, contacts[1].0);
            }
        }
        true
    }

    fn handle_touch_motion(&mut self, id: usize, contact_id: i32, x: f64, y: f64) -> bool {
        let Some(mode) = self.touch.get(&id).map(|touch| touch.mode.clone()) else {
            return true;
        };
        let Some(touch) = self.touch.get_mut(&id) else {
            return true;
        };
        let Some(contact) = touch.contacts.iter_mut().find(|c| c.0 == contact_id) else {
            return true;
        };
        contact.1 = x;
        contact.2 = y;
        match mode {
            MediaTouchMode::Pinch { .. } => {
                self.apply_touch_pinch(id);
            }
            MediaTouchMode::Single { contact, kind } if contact == contact_id => match kind {
                SingleTouch::Scrub => {
                    self.handle_media_pointer(id, PointerKind::Motion, x, y, None, false);
                }
                SingleTouch::Content { last_x, last_y, .. } => {
                    let dx = x - last_x;
                    let dy = y - last_y;
                    if let Some(touch) = self.touch.get_mut(&id)
                        && let MediaTouchMode::Single {
                            kind: SingleTouch::Content { last_x, last_y, .. },
                            ..
                        } = &mut touch.mode
                    {
                        *last_x = x;
                        *last_y = y;
                    }
                    let moved = self
                        .window_mut(id)
                        .is_some_and(|window| window.state.pan_by(dx, dy));
                    if moved {
                        self.mark_state_changed();
                    }
                }
                SingleTouch::Button {
                    x: origin_x,
                    y: origin_y,
                    moved,
                } => {
                    let moved_now = moved || (x - origin_x).hypot(y - origin_y) > TOUCH_TAP_SLOP_PX;
                    if let Some(touch) = self.touch.get_mut(&id)
                        && let MediaTouchMode::Single {
                            kind:
                                SingleTouch::Button {
                                    moved: stored_moved,
                                    ..
                                },
                            ..
                        } = &mut touch.mode
                    {
                        *stored_moved = moved_now;
                    }
                }
            },
            _ => {}
        }
        true
    }

    fn handle_touch_up(&mut self, id: usize, contact_id: i32) -> bool {
        let Some(touch) = self.touch.get(&id) else {
            return true;
        };
        let mode = touch.mode.clone();
        if let Some(touch) = self.touch.get_mut(&id) {
            touch.contacts.retain(|contact| contact.0 != contact_id);
        }
        let (remaining, contacts) = match self.touch.get(&id) {
            Some(touch) => (touch.contacts.len(), touch.contacts.clone()),
            None => (0, Vec::new()),
        };
        match mode {
            MediaTouchMode::Pinch { first, second, .. } => {
                if contact_id == first || contact_id == second {
                    if remaining >= 2 {
                        let first = contacts[0].0;
                        let second = contacts[1].0;
                        self.start_touch_pinch(id, first, second);
                    } else if let Some(touch) = self.touch.get_mut(&id) {
                        touch.mode = if remaining == 0 {
                            MediaTouchMode::Idle
                        } else {
                            MediaTouchMode::Suppressed
                        };
                    }
                } else if remaining == 0
                    && let Some(touch) = self.touch.get_mut(&id)
                {
                    touch.mode = MediaTouchMode::Idle;
                }
            }
            MediaTouchMode::Single { contact, kind } if contact == contact_id => {
                if let Some(touch) = self.touch.get_mut(&id) {
                    touch.mode = if remaining == 0 {
                        MediaTouchMode::Idle
                    } else {
                        MediaTouchMode::Suppressed
                    };
                }
                match kind {
                    SingleTouch::Scrub => self.finish_media_scrub(id),
                    SingleTouch::Button {
                        moved: false, x, y, ..
                    } => {
                        self.handle_media_pointer(id, PointerKind::Press(0x110), x, y, None, false);
                        self.handle_media_pointer(
                            id,
                            PointerKind::Release(0x110),
                            x,
                            y,
                            None,
                            false,
                        );
                    }
                    SingleTouch::Button { .. } | SingleTouch::Content { .. } => {}
                }
            }
            _ => {
                if remaining == 0
                    && let Some(touch) = self.touch.get_mut(&id)
                {
                    touch.mode = MediaTouchMode::Idle;
                }
            }
        }
        if remaining == 0 {
            self.touch.remove(&id);
        }
        true
    }

    fn cancel_touch_gesture(&mut self, id: usize) -> bool {
        self.touch.remove(&id);
        if self.pointer_pan.is_some_and(|pan| pan.window_id == id) {
            self.pointer_pan = None;
        }
        let mut rate = None;
        if let Some(window) = self.window_mut(id) {
            window.state.hover_name = false;
            window.state.hover_zoom = false;
            if window.state.scrubbing {
                rate = window.state.end_scrub();
            }
        }
        if let Some(rate) = rate
            && let Some(window) = self.window_mut(id)
        {
            window.pipeline.set_speed(rate);
        }
        if rate.is_some() {
            self.mark_state_changed();
        }
        true
    }

    pub fn handle_key(&mut self, key: tinshell_ui::Key, modifiers: tinshell_ui::Modifiers) -> bool {
        let Some(index) = self.active_index() else {
            return false;
        };
        if self.windows[index].state.loading {
            return false;
        }
        match self.windows[index].state.handle_key(key, modifiers) {
            KeyOutcome::Unhandled => false,
            KeyOutcome::Consumed => {
                self.refresh_active();
                self.mark_state_changed();
                true
            }
            KeyOutcome::ToggleTransport => {
                self.windows[index].pipeline.toggle();
                self.pump();
                self.mark_state_changed();
                true
            }
        }
    }

    /// Handle a pointer motion over the active window.
    pub fn handle_motion(&mut self) {
        let auto_hide = self.auto_hide_ms();
        let now = self.now_ms;
        if let Some(index) = self.active_index()
            && !self.windows[index].state.loading
        {
            self.windows[index].state.on_motion(now, auto_hide);
        }
    }

    pub fn handle_scroll(&mut self, dy: f64, touchpad_unit: bool) -> bool {
        let Some(index) = self.active_index() else {
            return false;
        };
        let handled = self.windows[index].state.apply_scroll(dy, touchpad_unit);
        if handled {
            self.mark_state_changed();
        }
        handled
    }
}
