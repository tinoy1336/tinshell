//! Pointer, drag, touch, key and scroll handling for media windows.

use super::*;

impl MediaApp {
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
        let context = MediaPointerContext {
            id,
            hit,
            x,
            y,
            now: self.now_ms,
            auto_hide: self.auto_hide_ms(),
            seek: layout.seek,
        };
        match kind {
            PointerKind::Motion | PointerKind::Enter => self.handle_media_motion(context),
            PointerKind::Leave => {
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
                true
            }
            PointerKind::Axis { dy, .. } => {
                if let Some(window) = self.window_mut(id) {
                    let handled = window.state.apply_scroll(dy, false);
                    if handled {
                        self.mark_state_changed();
                    }
                    return handled;
                }
                false
            }
            PointerKind::ScrollAxis { dy, .. } => {
                if let Some(window) = self.window_mut(id) {
                    let handled = window.state.apply_scroll(dy, false);
                    if handled {
                        self.mark_state_changed();
                    }
                    return handled;
                }
                false
            }
            PointerKind::Press(_) | PointerKind::Release(_) => true,
        }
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
        } = context;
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
        if seek_seconds.is_some() || rate.is_some() {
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
        if allow_drag {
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

    pub(super) fn handle_media_touch(
        &mut self,
        id: usize,
        phase: TouchPhase,
        x: f64,
        y: f64,
    ) -> bool {
        if self.window(id).is_some_and(|window| window.state.loading) {
            return true;
        }
        match phase {
            TouchPhase::Down => {
                self.handle_media_pointer(id, PointerKind::Press(0x110), x, y, None, false)
            }
            TouchPhase::Motion => {
                self.handle_media_pointer(id, PointerKind::Motion, x, y, None, false)
            }
            TouchPhase::Up => {
                self.handle_media_pointer(id, PointerKind::Release(0x110), x, y, None, false)
            }
            TouchPhase::Cancel => {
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
        }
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
