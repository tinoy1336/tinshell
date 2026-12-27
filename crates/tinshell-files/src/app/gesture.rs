use super::*;

impl FilesApp {
    pub(super) fn swipe_allowed(&self, window_id: u64, x: f64, y: f64) -> bool {
        let Some(window) = self.registry.get(window_id) else {
            return false;
        };
        if window.pending_confirmation.is_some()
            || window.breadcrumb_menu_interactive()
            || window.path_bar.is_editing()
            || window.status_rename.is_some()
        {
            return false;
        }
        let layout = crate::render::compute_layout(window);
        y >= crate::browser::HEADER_HEIGHT
            && y < layout.status.y
            && x >= 0.0
            && x < layout.surface.width
    }

    pub(super) fn swipe_direction_available(
        &self,
        window_id: u64,
        direction: SwipeDirection,
    ) -> bool {
        self.registry
            .get(window_id)
            .is_some_and(|window| match direction {
                SwipeDirection::Back => window.can_go_back(),
                SwipeDirection::Forward => window.can_go_forward(),
            })
    }

    pub(super) fn swipe_release_direction(
        &self,
        window_id: u64,
        gesture: &SwipeGesture,
    ) -> Option<SwipeDirection> {
        if gesture.axis != SwipeAxis::Horizontal {
            return None;
        }
        let direction = gesture.direction?;
        let travelled = match direction {
            SwipeDirection::Back => -gesture.dx_active,
            SwipeDirection::Forward => gesture.dx_active,
        };
        (travelled >= SWIPE_NAV_THRESHOLD_PX
            && self.swipe_direction_available(window_id, direction))
        .then_some(direction)
    }

    pub(super) fn set_swipe_glow(&mut self, window_id: u64, direction: Option<SwipeDirection>) {
        if let Some(window) = self.registry.get_mut(window_id) {
            window.swipe_glow = direction;
        }
    }

    pub(super) fn cancel_swipe(&mut self) {
        if let Some(gesture) = self.swipe.take() {
            self.set_swipe_glow(gesture.window_id, None);
        }
    }

    pub(super) fn cancel_swipe_for_window(&mut self, window_id: u64) {
        if self
            .swipe
            .is_some_and(|gesture| gesture.window_id == window_id)
        {
            self.cancel_swipe();
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn handle_swipe_axis(
        &mut self,
        window_id: u64,
        x: f64,
        y: f64,
        dx: f64,
        dy: f64,
        stop: bool,
        timestamp_ms: u64,
    ) -> bool {
        if self
            .swipe
            .is_some_and(|gesture| gesture.window_id != window_id)
        {
            self.cancel_swipe();
        }
        if !stop
            && self.swipe.is_some_and(|gesture| {
                timestamp_ms.saturating_sub(gesture.last_timestamp_ms) > SWIPE_TIMEOUT_MS
            })
        {
            self.cancel_swipe();
        }
        if self.swipe.is_none() {
            if stop || !self.swipe_allowed(window_id, x, y) {
                return false;
            }
            self.swipe = Some(SwipeGesture {
                window_id,
                dx_total: 0.0,
                dy_total: 0.0,
                dx_active: 0.0,
                axis: SwipeAxis::Undecided,
                direction: None,
                last_timestamp_ms: timestamp_ms,
            });
        }
        let mut consume = false;
        if let Some(gesture) = self.swipe.as_mut() {
            gesture.dx_total += dx;
            gesture.dy_total += dy;
            gesture.last_timestamp_ms = timestamp_ms;
            if gesture.axis == SwipeAxis::Undecided {
                let abs_x = gesture.dx_total.abs();
                let abs_y = gesture.dy_total.abs();
                if abs_x >= SWIPE_AXIS_LOCK_PX || abs_y >= SWIPE_AXIS_LOCK_PX {
                    if abs_x >= abs_y * SWIPE_AXIS_DOMINANCE {
                        gesture.axis = SwipeAxis::Horizontal;
                    } else if abs_y > abs_x * SWIPE_AXIS_DOMINANCE {
                        gesture.axis = SwipeAxis::Vertical;
                    }
                }
            }
            if gesture.axis == SwipeAxis::Horizontal {
                consume = true;
                if gesture.direction.is_none() {
                    gesture.direction = swipe_direction_for_dx(gesture.dx_total);
                    gesture.dx_active = gesture.dx_total;
                } else if let Some(frame_direction) = swipe_direction_for_dx(dx)
                    && gesture.direction != Some(frame_direction)
                {
                    gesture.direction = Some(frame_direction);
                    gesture.dx_active = dx;
                } else {
                    gesture.dx_active += dx;
                }
            }
        }
        let release = self
            .swipe
            .as_ref()
            .and_then(|gesture| self.swipe_release_direction(window_id, gesture));
        if stop {
            self.cancel_swipe();
            if let Some(direction) = release {
                self.swipe_navigate(window_id, direction);
            }
        } else {
            self.set_swipe_glow(window_id, release);
        }
        consume
    }

    pub(super) fn swipe_navigate(&mut self, window_id: u64, direction: SwipeDirection) {
        let hub = &self.hub;
        if let Some(window) = self.registry.get_mut(window_id) {
            window.cancel_flicks();
            window.swipe_glow = None;
            match direction {
                SwipeDirection::Back => window.back(hub),
                SwipeDirection::Forward => window.forward(hub),
            }
        }
    }

    pub(super) fn handle_touch(
        &mut self,
        window_id: u64,
        phase: TouchPhase,
        x: f64,
        y: f64,
    ) -> bool {
        match phase {
            TouchPhase::Down => {
                self.cancel_swipe_for_window(window_id);
                if let Some(window) = self.registry.get_mut(window_id) {
                    window.cancel_flicks();
                }
                let active_input = self.registry.get(window_id).is_some_and(|window| {
                    window.path_bar.is_editing() || window.status_rename.is_some()
                });
                if active_input {
                    self.path_edit_drag = None;
                    self.status_rename_drag = None;
                    if let Some(window) = self.registry.get_mut(window_id) {
                        window.blur_text_inputs();
                    }
                    self.registry.focus(window_id);
                }
                let Some(window) = self.registry.get(window_id) else {
                    return false;
                };
                let (path_area, path_offset, max_path_offset) =
                    crate::render::path_bar_scroll_bounds(window);
                if !window.path_bar.is_editing()
                    && max_path_offset > 0.0
                    && x >= path_area.x
                    && x < path_area.right()
                    && y >= path_area.y
                    && y < path_area.bottom()
                {
                    self.path_touch = Some((window_id, x, path_offset));
                    return true;
                }
                let Some(window) = self.registry.get_mut(window_id) else {
                    return false;
                };
                let layout = crate::render::compute_layout(window);
                let Some(preview) = layout.preview else {
                    return false;
                };
                let Some(details) = preview.details else {
                    return false;
                };
                if x < details.x || x >= details.right() || y < details.y || y >= details.bottom() {
                    return false;
                }
                let viewport = details.height;
                window
                    .preview
                    .details_scroll
                    .resize(preview.details_content_height, viewport);
                self.preview_touch = Some((window_id, y, window.preview.details_scroll.offset));
                true
            }
            TouchPhase::Motion => {
                if let Some((owner, start_x, start_offset)) = self.path_touch {
                    if owner != window_id {
                        return false;
                    }
                    if let Some(window) = self.registry.get_mut(window_id) {
                        crate::render::scroll_path_bar_to(window, start_offset + (start_x - x));
                        window.hover_segment = None;
                        window.path_tooltip = None;
                    }
                    return true;
                }
                let Some((owner, start_y, start_offset)) = self.preview_touch else {
                    return false;
                };
                if owner != window_id {
                    return false;
                }
                let Some(window) = self.registry.get_mut(window_id) else {
                    self.preview_touch = None;
                    return false;
                };
                let layout = crate::render::compute_layout(window);
                if let Some(preview) = layout.preview {
                    let viewport = preview.details.map(|rect| rect.height).unwrap_or(0.0);
                    window
                        .preview
                        .details_scroll
                        .resize(preview.details_content_height, viewport);
                }
                window
                    .preview
                    .details_scroll
                    .scroll_to(start_offset + start_y - y);
                true
            }
            TouchPhase::Up | TouchPhase::Cancel => {
                let preview = self
                    .preview_touch
                    .take()
                    .is_some_and(|(owner, _, _)| owner == window_id);
                let path = self
                    .path_touch
                    .take()
                    .is_some_and(|(owner, _, _)| owner == window_id);
                preview || path
            }
        }
    }
}
