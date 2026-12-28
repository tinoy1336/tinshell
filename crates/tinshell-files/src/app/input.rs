use super::*;

use super::gesture::SwipeSample;

#[derive(Clone, Copy)]
pub(super) struct ScrollSample {
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) dx: f64,
    pub(super) dy: f64,
    pub(super) source: ScrollSource,
    pub(super) stop: bool,
    pub(super) timestamp_ms: u64,
}

impl FilesApp {
    pub(super) fn control_for_id(window: &BrowserWindow, id: u64) -> Option<BrowserControl> {
        let _ = window;
        BrowserControl::ALL
            .into_iter()
            .find(|control| control.id() == id)
    }

    pub(super) fn header_sort_key(window: &BrowserWindow, x: f64, y: f64) -> Option<SortKey> {
        let columns = crate::render::compute_layout(window).columns?;
        let point = Point::new(x, y);
        let inside = |rect: Rect| {
            point.x >= rect.x
                && point.x < rect.right()
                && point.y >= rect.y
                && point.y < rect.bottom()
        };
        if inside(columns.name_header) {
            Some(SortKey::Name)
        } else if columns.size_header.is_some_and(inside) {
            Some(SortKey::Size)
        } else if columns.modified_header.is_some_and(inside) {
            Some(SortKey::Modified)
        } else {
            None
        }
    }

    #[cfg(test)]
    pub(super) fn handle_pointer(
        &mut self,
        window_id: u64,
        kind: PointerKind,
        x: f64,
        y: f64,
    ) -> bool {
        self.handle_pointer_with_modifiers(window_id, kind, x, y, KeyModifiers::default(), None)
    }

    pub fn handle_pointer_with_modifiers(
        &mut self,
        window_id: u64,
        kind: PointerKind,
        x: f64,
        y: f64,
        modifiers: KeyModifiers,
        serial: Option<u32>,
    ) -> bool {
        if self.registry.get(window_id).is_none() {
            return false;
        }
        if self
            .drag
            .as_ref()
            .is_some_and(|drag| drag.window_id == window_id)
        {
            match kind {
                PointerKind::Motion | PointerKind::Enter => {
                    self.update_drag_motion(window_id, x, y);
                    return true;
                }
                PointerKind::Release(button) if button == POINTER_PRIMARY => {
                    self.finish_drag_pointer(window_id, x, y);
                    return true;
                }
                _ => {}
            }
        }
        if matches!(kind, PointerKind::Press(_)) {
            self.cancel_swipe();
            if let Some(window) = self.registry.get_mut(window_id) {
                window.cancel_flicks();
            }
        }
        if self.registry.get(window_id).is_some_and(|window| {
            window.pending_confirmation.is_some() && window.confirmation_interactive()
        }) {
            return self.handle_confirmation_pointer(window_id, kind, Point::new(x, y));
        }
        if self.scrollbar_drag.is_some() {
            match kind {
                PointerKind::Motion | PointerKind::Enter => {
                    self.update_scrollbar_drag(x, y);
                }
                PointerKind::Release(_) => {
                    self.scrollbar_drag = None;
                }
                _ => {}
            }
            return true;
        }
        match kind {
            PointerKind::Motion | PointerKind::Enter => self.handle_pointer_motion(window_id, x, y),
            PointerKind::Leave => self.handle_pointer_leave(window_id),
            PointerKind::Press(button) if button == POINTER_PRIMARY => {
                self.handle_pointer_press(window_id, x, y, modifiers, serial)
            }
            PointerKind::Release(button) if button == POINTER_PRIMARY => {
                self.handle_pointer_release(window_id, x, y)
            }
            PointerKind::Axis { .. } | PointerKind::ScrollAxis { .. } => {
                self.handle_pointer_axis(window_id, x, y, kind)
            }
            PointerKind::Press(_) | PointerKind::Release(_) => false,
        }
    }
    pub(super) fn handle_confirmation_pointer(
        &mut self,
        window_id: u64,
        kind: PointerKind,
        point: Point,
    ) -> bool {
        match kind {
            PointerKind::Motion | PointerKind::Enter => {
                let action = self.registry.get(window_id).and_then(|window| {
                    crate::render::compute_layout(window)
                        .confirm_popup
                        .and_then(|layout| layout.action_at(point))
                });
                if let Some(window) = self.registry.get_mut(window_id)
                    && let Some(pending) = window.pending_confirmation.as_mut()
                {
                    pending.popup.set_hover(action);
                }
                true
            }
            PointerKind::Leave => {
                if let Some(window) = self.registry.get_mut(window_id)
                    && let Some(pending) = window.pending_confirmation.as_mut()
                {
                    pending.popup.clear_transient();
                }
                true
            }
            PointerKind::Press(button) if button == POINTER_PRIMARY => {
                let layout = self
                    .registry
                    .get(window_id)
                    .and_then(|window| crate::render::compute_layout(window).confirm_popup);
                let Some(layout) = layout else {
                    return true;
                };
                let action = layout.action_at(point);
                let inside = layout.contains(point);
                let hub = &self.hub;
                if let Some(window) = self.registry.get_mut(window_id) {
                    if let Some(pending) = window.pending_confirmation.as_mut() {
                        pending.popup.clear_transient();
                    }
                    match action {
                        Some(tinshell_ui::confirm_popup::ConfirmAction::Cancel) => {
                            window.cancel_pending_confirmation();
                        }
                        Some(tinshell_ui::confirm_popup::ConfirmAction::Confirm) => {
                            if let Err(error) = window.confirm_pending_confirmation(hub) {
                                window.set_error(Some(error));
                            }
                            self.registry.focus(window_id);
                        }
                        None if !inside => {
                            window.cancel_pending_confirmation();
                        }
                        None => {}
                    }
                }
                true
            }
            PointerKind::Press(_)
            | PointerKind::Release(_)
            | PointerKind::Axis { .. }
            | PointerKind::ScrollAxis { .. } => true,
        }
    }

    pub(super) fn handle_pointer_motion(&mut self, window_id: u64, x: f64, y: f64) -> bool {
        if let Some((owner, anchor)) = self.status_rename_drag
            && owner == window_id
        {
            let layout = self
                .registry
                .get(window_id)
                .map(crate::render::compute_layout);
            if let (Some(window), Some(layout)) = (self.registry.get_mut(window_id), layout) {
                crate::render::status_rename_drag_to(window, &layout, x, anchor);
            }
            return true;
        }
        if let Some((owner, anchor)) = self.path_edit_drag
            && owner == window_id
        {
            let layout = self
                .registry
                .get(window_id)
                .map(crate::render::compute_layout);
            if let (Some(window), Some(layout)) = (self.registry.get_mut(window_id), layout) {
                crate::render::path_edit_drag_to(window, &layout, x, anchor);
            }
            return true;
        }
        if let Some(drag) = self.path_drag
            && drag.window_id == window_id
        {
            let dx = x - drag.start_x;
            if drag.moved || dx.abs() > PATH_DRAG_THRESHOLD {
                if let Some(window) = self.registry.get_mut(window_id) {
                    crate::render::scroll_path_bar_to(window, drag.start_offset - dx);
                    window.hover_segment = None;
                    window.path_tooltip = None;
                }
                if let Some(active) = self.path_drag.as_mut() {
                    active.moved = true;
                }
                return true;
            }
        }
        let hit = self.pointer_hit(window_id, x, y);
        let control = hit.and_then(|id| {
            self.registry
                .get(window_id)
                .and_then(|window| Self::control_for_id(window, id.0))
        });
        let row_count = self
            .registry
            .get(window_id)
            .map_or(0, |window| window.rows.len() as u64);
        let row = if self.column_drag.is_some() || self.divider_dragging {
            None
        } else {
            hit.and_then(|id| {
                (id.0 >= HIT_ROW_BASE && id.0 < HIT_ROW_BASE + row_count)
                    .then(|| (id.0 - HIT_ROW_BASE) as usize)
            })
        };
        let segment = hit.and_then(|id| {
            (HIT_SEGMENT_BASE..=HIT_SEGMENT_END)
                .contains(&id.0)
                .then(|| (id.0 - HIT_SEGMENT_BASE) as usize)
        });
        let breadcrumb_row = hit.and_then(|id| {
            (id.0 >= HIT_BREADCRUMB_ROW_BASE).then(|| (id.0 - HIT_BREADCRUMB_ROW_BASE) as usize)
        });
        let column = if hit == Some(WidgetId(HIT_COLUMN_HEADER)) {
            self.registry
                .get(window_id)
                .and_then(|window| Self::header_sort_key(window, x, y))
        } else {
            None
        };
        let status_hover = hit == Some(WidgetId(HIT_STATUS_NAME));
        if let Some(window) = self.registry.get_mut(window_id) {
            if window.hover_control != control {
                window.tooltip = None;
                window.tooltip_since = control.map(|_| Instant::now());
            }
            if window.hover_segment != segment {
                window.path_tooltip = None;
                window.path_tooltip_since = segment.map(|_| Instant::now());
            }
            window.hover_control = control;
            window.hover_row = row;
            window.hover_segment = segment;
            window.hover_column = column;
            window.hover_breadcrumb_menu_row = breadcrumb_row;
            window.hover_status_name = status_hover;
            window.header_state.hovered = control.map(|value| WidgetId(value.id()));
        }
        if self.divider_dragging {
            self.update_divider_drag(window_id, x);
        } else if self.column_drag.is_some() {
            self.update_column_drag(x);
        }
        let now = self.now;
        if let Some(window) = self.registry.get_mut(window_id) {
            window.update_listing_scrollbar_pointer(x, y, now);
        }
        true
    }
    pub(super) fn handle_pointer_leave(&mut self, window_id: u64) -> bool {
        self.status_rename_drag = None;
        self.path_edit_drag = None;
        self.path_drag = None;
        self.pressed_path_caret = None;
        self.path_touch = None;
        self.cancel_swipe_for_window(window_id);
        let now = self.now;
        if let Some(window) = self.registry.get_mut(window_id) {
            window.hover_control = None;
            window.tooltip = None;
            window.tooltip_since = None;
            window.path_tooltip = None;
            window.path_tooltip_since = None;
            window.hover_row = None;
            window.hover_segment = None;
            window.hover_column = None;
            window.hover_breadcrumb_menu_row = None;
            window.hover_status_name = false;
            window.header_state.hovered = None;
            window.set_listing_scrollbar_pointer(false, false, now);
        }
        true
    }
    pub(super) fn handle_pointer_press(
        &mut self,
        window_id: u64,
        x: f64,
        y: f64,
        modifiers: KeyModifiers,
        serial: Option<u32>,
    ) -> bool {
        let hit = self.prepare_pointer_press(window_id, x, y);
        if self.begin_scrollbar_drag(window_id, x, y) {
            return true;
        }
        if self.registry.get(window_id).is_some_and(|window| {
            window.breadcrumb_menu.is_some() && window.breadcrumb_menu_interactive()
        }) {
            return self.handle_breadcrumb_menu_pointer_press(window_id, hit);
        }
        if self
            .registry
            .get(window_id)
            .is_some_and(|window| window.status_rename.is_some())
            && self.handle_status_rename_pointer_press(window_id, x, y, hit)
        {
            return true;
        }
        let Some(id) = hit else {
            return self.in_listing_scrollbar_gutter(window_id, x, y);
        };
        if self.press_chrome_hit(window_id, id, x) {
            return true;
        }
        if self.handle_row_pointer_press(window_id, id, x, y, modifiers, serial) {
            return true;
        }
        if id.0 == HIT_COLUMN_HEADER {
            return self.press_column_header(window_id, x, y);
        }
        if id.0 == HIT_PATH_ENTRY || (HIT_SEGMENT_BASE..=HIT_SEGMENT_END).contains(&id.0) {
            return self.handle_path_hit_press(window_id, id, x);
        }
        id.0 == HIT_LIST
    }

    fn press_chrome_hit(&mut self, window_id: u64, id: WidgetId, x: f64) -> bool {
        if id.0 == HIT_STATUS_NAME {
            if let Some(window) = self.registry.get_mut(window_id) {
                window.begin_status_rename();
            }
            return true;
        }
        if id.0 == HIT_STATUS || id.0 == HIT_PREVIEW_DETAILS || id.0 == HIT_HEADER_ABSORB {
            return true;
        }
        if let Some(boundary) = ColumnResizeBoundary::from_hit_id(id.0) {
            self.begin_column_drag(window_id, boundary, x);
            return true;
        }
        if id.0 == HIT_PREVIEW_DIVIDER {
            self.begin_divider_drag(window_id, x);
            return true;
        }
        if let Some(control) = self
            .registry
            .get(window_id)
            .and_then(|window| Self::control_for_id(window, id.0))
        {
            if let Some(window) = self.registry.get_mut(window_id) {
                window.pressed_control = Some(control);
            }
            self.pointer_pressed_control = Some((window_id, id.0));
            return true;
        }
        false
    }

    fn handle_path_hit_press(&mut self, window_id: u64, id: WidgetId, x: f64) -> bool {
        let editing = self
            .registry
            .get(window_id)
            .is_some_and(|window| window.path_bar.is_editing());
        if !editing
            && let Some(start_offset) = self.registry.get(window_id).and_then(|window| {
                let (_, offset, max_offset) = crate::render::path_bar_scroll_bounds(window);
                (max_offset > 0.0).then_some(offset)
            })
        {
            self.path_drag = Some(PathScrollDrag {
                window_id,
                start_x: x,
                start_offset,
                moved: false,
            });
            return true;
        }
        if id.0 == HIT_PATH_ENTRY {
            if editing {
                let layout = self
                    .registry
                    .get(window_id)
                    .map(crate::render::compute_layout);
                let index = self
                    .registry
                    .get_mut(window_id)
                    .zip(layout.as_ref())
                    .and_then(|(window, layout)| {
                        crate::render::path_edit_press_at(window, layout, x)
                    });
                if let Some(index) = index {
                    if let Some(window) = self.registry.get_mut(window_id) {
                        window.reset_path_autofill();
                    }
                    self.path_edit_drag = Some((window_id, index));
                    self.registry.focus(window_id);
                    return true;
                }
            }
            if let Some(window) = self.registry.get_mut(window_id)
                && !window.path_bar.is_editing()
            {
                window.click_path_tail();
                window.hover_segment = None;
            }
        }
        true
    }

    pub(super) fn press_column_header(&mut self, window_id: u64, x: f64, y: f64) -> bool {
        self.column_drag = None;
        self.pointer_pressed_control = None;
        self.last_row_press = None;
        self.drag = None;
        self.clear_drop_hover_for(window_id);
        let key = self
            .registry
            .get(window_id)
            .and_then(|window| Self::header_sort_key(window, x, y));
        if let (Some(key), Some(window)) = (key, self.registry.get_mut(window_id)) {
            window.hover_column = Some(key);
            window.sort_by_column(key);
        }
        true
    }

    pub(super) fn prepare_pointer_press(
        &mut self,
        window_id: u64,
        x: f64,
        y: f64,
    ) -> Option<WidgetId> {
        if let Some(window) = self.registry.get_mut(window_id) {
            window.tooltip = None;
            window.tooltip_since = None;
            window.path_tooltip = None;
            window.path_tooltip_since = None;
        }
        let hit = self.pointer_hit(window_id, x, y);
        let (path_editing, rename_active, inside_path_edit, inside_rename) =
            match self.registry.get(window_id) {
                Some(window) => {
                    let path_editing = window.path_bar.is_editing();
                    let rename_active = window.status_rename.is_some();
                    let inside_path_edit = path_editing && hit == Some(WidgetId(HIT_PATH_ENTRY));
                    let inside_rename = rename_active && {
                        let layout = crate::render::compute_layout(window);
                        let area = crate::render::status_rename_area(&layout);
                        x >= area.x && x < area.right() && y >= area.y && y < area.bottom()
                    };
                    (path_editing, rename_active, inside_path_edit, inside_rename)
                }
                None => (false, false, false, false),
            };
        let blur_path = path_editing && !inside_path_edit;
        let blur_rename = rename_active && !inside_rename;
        if blur_path || blur_rename {
            self.path_edit_drag = None;
            self.status_rename_drag = None;
            if let Some(window) = self.registry.get_mut(window_id) {
                if blur_path {
                    window.blur_path_edit();
                }
                if blur_rename {
                    window.blur_status_rename();
                }
            }
            self.registry.focus(window_id);
        }
        hit
    }

    pub(super) fn handle_breadcrumb_menu_pointer_press(
        &mut self,
        window_id: u64,
        hit: Option<WidgetId>,
    ) -> bool {
        let caret_press = self.registry.get(window_id).and_then(|window| {
            let id = hit?;
            if !(HIT_SEGMENT_BASE..=HIT_SEGMENT_END).contains(&id.0) {
                return None;
            }
            let index = (id.0 - HIT_SEGMENT_BASE) as usize;
            crate::render::compute_layout(window)
                .segments
                .get(index)
                .filter(|segment| segment.target.is_empty())
                .map(|_| index)
        });
        if let Some(index) = caret_press {
            self.pressed_path_caret = Some((window_id, index));
            return true;
        }
        let target = hit
            .and_then(|id| {
                (id.0 >= HIT_BREADCRUMB_ROW_BASE).then(|| (id.0 - HIT_BREADCRUMB_ROW_BASE) as usize)
            })
            .and_then(|row| {
                self.registry.get(window_id).and_then(|window| {
                    window
                        .breadcrumb_menu
                        .as_ref()
                        .and_then(|menu| menu.entries.get(row))
                        .map(|entry| entry.path.clone())
                })
            });
        if let Some(window) = self.registry.get_mut(window_id) {
            window.close_breadcrumb_menu();
        }
        if let Some(target) = target {
            self.click_segment(window_id, &target);
        }
        true
    }

    pub(super) fn handle_status_rename_pointer_press(
        &mut self,
        window_id: u64,
        x: f64,
        y: f64,
        hit: Option<WidgetId>,
    ) -> bool {
        let layout = self
            .registry
            .get(window_id)
            .map(crate::render::compute_layout);
        let rename_hit =
            self.registry
                .get(window_id)
                .zip(layout.as_ref())
                .and_then(|(window, layout)| {
                    let area = crate::render::status_rename_area(layout);
                    (x >= area.x && x < area.right() && y >= area.y && y < area.bottom())
                        .then(|| crate::render::status_rename_index_at(window, layout, x))
                        .flatten()
                });
        if let Some(target) = rename_hit {
            let index = self
                .registry
                .get_mut(window_id)
                .zip(layout.as_ref())
                .and_then(|(window, layout)| {
                    crate::render::status_rename_press_at(window, layout, x)
                })
                .unwrap_or(target);
            if let Some(window) = self.registry.get_mut(window_id) {
                window.reset_rename_autofill();
            }
            self.status_rename_drag = Some((window_id, index));
            self.registry.focus(window_id);
            return true;
        }
        if hit.is_some_and(|id| id.0 == HIT_STATUS_NAME) {
            return true;
        }
        self.status_rename_drag = None;
        if let Some(window) = self.registry.get_mut(window_id) {
            window.cancel_status_rename();
        }
        if hit.is_none_or(|id| id.0 == HIT_STATUS) {
            return true;
        }
        false
    }

    pub(super) fn handle_row_pointer_press(
        &mut self,
        window_id: u64,
        id: WidgetId,
        x: f64,
        y: f64,
        modifiers: KeyModifiers,
        serial: Option<u32>,
    ) -> bool {
        let row_count = self
            .registry
            .get(window_id)
            .map_or(0, |window| window.rows.len() as u64);
        if id.0 >= HIT_ROW_BASE && id.0 < HIT_ROW_BASE + row_count {
            let index = (id.0 - HIT_ROW_BASE) as usize;
            if modifiers.shift {
                self.last_row_press = None;
                self.drag = None;
                let now_ms = self.now;
                if let Some(window) = self.registry.get_mut(window_id) {
                    window.drag_ghost = None;
                    window.clear_drop_hover();
                    let before = window.scroll.offset;
                    window.extend_selection_to(index);
                    if window.scroll.offset != before {
                        window.note_listing_scrollbar_activity(now_ms);
                    }
                }
                return true;
            }
            if modifiers.ctrl {
                self.last_row_press = None;
                self.drag = None;
                let now_ms = self.now;
                if let Some(window) = self.registry.get_mut(window_id) {
                    window.drag_ghost = None;
                    window.clear_drop_hover();
                    let before = window.scroll.offset;
                    window.toggle_row(index);
                    if window.scroll.offset != before {
                        window.note_listing_scrollbar_activity(now_ms);
                    }
                }
                return true;
            }
            let now = Instant::now();
            let double = matches!(
                self.last_row_press,
                Some((last_window, last_index, at))
                    if last_window == window_id
                        && last_index == index
                        && now.duration_since(at).as_millis() <= u128::from(DOUBLE_CLICK_MS)
            );
            if double {
                self.last_row_press = None;
                self.drag = None;
                self.clear_drop_hover_for(window_id);
                let _ = self.activate_row(window_id, index);
            } else {
                self.last_row_press = Some((window_id, index, now));
                let now_ms = self.now;
                let mut preserve = false;
                let mut paths = Vec::new();
                let mut emoji = "\u{2754}";
                if let Some(window) = self.registry.get_mut(window_id) {
                    let selected = window.selected_entries();
                    let row_selected = window.is_row_selected(index);
                    preserve = row_selected && selected.len() > 1;
                    if preserve {
                        paths = selected.iter().map(|entry| entry.path.clone()).collect();
                        emoji = selected
                            .first()
                            .map(|entry| crate::fs::file_emoji(entry))
                            .unwrap_or(emoji);
                        window.drag_ghost = None;
                    } else {
                        let row = window.rows.get(index);
                        emoji = row.map(crate::fs::file_emoji).unwrap_or(emoji);
                        paths = row
                            .map(|entry| vec![entry.path.clone()])
                            .unwrap_or_default();
                        let before = window.scroll.offset;
                        window.click_row(index);
                        if window.scroll.offset != before {
                            window.note_listing_scrollbar_activity(now_ms);
                        }
                    }
                }
                let count = paths.len();
                self.drag = Some(InternalDrag {
                    window_id,
                    press_index: index,
                    start_x: x,
                    start_y: y,
                    last_x: x,
                    last_y: y,
                    paths,
                    emoji,
                    count,
                    started: false,
                    wayland_requested: false,
                    serial: serial.unwrap_or(0),
                    pressed_selected: preserve,
                });
            }
            return true;
        }
        false
    }

    pub(super) fn handle_pointer_release(&mut self, window_id: u64, x: f64, y: f64) -> bool {
        if let Some((press_window, press_index)) = self.pressed_path_caret.take()
            && press_window == window_id
            && self.release_path_caret(window_id, x, y, press_index)
        {
            return true;
        }
        if self.release_path_drag(window_id, x, y) || self.release_drag_state(window_id, x) {
            return true;
        }
        let hit = self.pointer_hit(window_id, x, y);
        let pressed = self.pointer_pressed_control.take();
        if let Some(window) = self.registry.get_mut(window_id) {
            window.pressed_control = None;
        }
        if self.release_pressed_control(window_id, pressed, hit) {
            return true;
        }
        let Some(id) = hit else {
            return self.in_listing_scrollbar_gutter(window_id, x, y);
        };
        self.release_hit_action(window_id, id);
        true
    }

    fn release_path_caret(&mut self, window_id: u64, x: f64, y: f64, press_index: usize) -> bool {
        let release_caret = self.pointer_hit(window_id, x, y).and_then(|id| {
            if !(HIT_SEGMENT_BASE..=HIT_SEGMENT_END).contains(&id.0) {
                return None;
            }
            let index = (id.0 - HIT_SEGMENT_BASE) as usize;
            self.registry.get(window_id).and_then(|window| {
                crate::render::compute_layout(window)
                    .segments
                    .get(index)
                    .filter(|segment| segment.target.is_empty())
                    .map(|_| index)
            })
        });
        if release_caret != Some(press_index) {
            return false;
        }
        let already_open = self
            .registry
            .get(window_id)
            .and_then(|window| window.breadcrumb_menu.as_ref())
            .is_some_and(|menu| menu.arrow_index == press_index);
        if already_open {
            if let Some(window) = self.registry.get_mut(window_id) {
                window.close_breadcrumb_menu();
            }
        } else {
            self.open_breadcrumb_menu(window_id, press_index);
        }
        true
    }

    fn release_path_drag(&mut self, window_id: u64, x: f64, y: f64) -> bool {
        let Some(drag) = self.path_drag else {
            return false;
        };
        if drag.window_id != window_id {
            return false;
        }
        self.path_drag = None;
        if drag.moved {
            return true;
        }
        let hit = self.pointer_hit(window_id, x, y);
        if let Some(id) = hit {
            if id.0 == HIT_PATH_ENTRY {
                if let Some(window) = self.registry.get_mut(window_id) {
                    window.click_path_tail();
                    window.hover_segment = None;
                }
            } else if (HIT_SEGMENT_BASE..=HIT_SEGMENT_END).contains(&id.0) {
                let index = (id.0 - HIT_SEGMENT_BASE) as usize;
                self.activate_segment_hit(window_id, index);
            }
        }
        true
    }

    fn release_drag_state(&mut self, window_id: u64, x: f64) -> bool {
        if self.scrollbar_drag.is_some() {
            self.scrollbar_drag = None;
            return true;
        }
        if self
            .status_rename_drag
            .is_some_and(|(owner, _)| owner == window_id)
        {
            self.status_rename_drag = None;
            return true;
        }
        if self
            .path_edit_drag
            .is_some_and(|(owner, _)| owner == window_id)
        {
            self.path_edit_drag = None;
            return true;
        }
        if self.divider_dragging {
            self.update_divider_drag(window_id, x);
            self.divider_dragging = false;
            self.divider_drag = None;
            return true;
        }
        if self.column_drag.is_some() {
            self.update_column_drag(x);
            self.column_drag = None;
            return true;
        }
        false
    }

    fn release_pressed_control(
        &mut self,
        window_id: u64,
        pressed: Option<(u64, u64)>,
        hit: Option<WidgetId>,
    ) -> bool {
        let Some((pressed_window, control_id)) = pressed else {
            return false;
        };
        if pressed_window == window_id && hit.is_some_and(|id| id.0 == control_id) {
            let control = self
                .registry
                .get(window_id)
                .and_then(|window| Self::control_for_id(window, control_id));
            if let Some(control) = control {
                let _ = self.handle_control(window_id, control);
            }
        }
        true
    }

    fn release_hit_action(&mut self, window_id: u64, id: WidgetId) {
        if id.0 == HIT_PREVIEW_OPEN {
            let target = self.registry.get(window_id).and_then(|window| {
                window
                    .preview
                    .current
                    .as_ref()
                    .map(|entry| entry.path.clone())
            });
            if let Some(path) = target {
                let _ = self.activate_preview_open(window_id, &path);
            }
            return;
        }
        if (HIT_SEGMENT_BASE..=HIT_SEGMENT_END).contains(&id.0) {
            let index = (id.0 - HIT_SEGMENT_BASE) as usize;
            self.activate_segment_hit(window_id, index);
        }
    }
    pub(super) fn handle_pointer_axis(
        &mut self,
        window_id: u64,
        x: f64,
        y: f64,
        kind: PointerKind,
    ) -> bool {
        match kind {
            PointerKind::Axis { dx, dy } => {
                self.cancel_swipe();
                self.handle_scroll_input(
                    window_id,
                    ScrollSample {
                        x,
                        y,
                        dx,
                        dy,
                        source: ScrollSource::Wheel,
                        stop: false,
                        timestamp_ms: self.now,
                    },
                )
            }
            PointerKind::ScrollAxis {
                dx,
                dy,
                source,
                stop,
                timestamp_ms,
            } => {
                if source.is_touchpad()
                    && self.handle_swipe_axis(
                        window_id,
                        SwipeSample {
                            x,
                            y,
                            dx,
                            dy,
                            stop,
                            timestamp_ms,
                        },
                    )
                {
                    return true;
                }
                if !source.is_touchpad() {
                    self.cancel_swipe();
                }
                let source = match source {
                    AxisSource::Wheel => ScrollSource::Wheel,
                    AxisSource::Finger => ScrollSource::Finger,
                    AxisSource::Continuous => ScrollSource::Continuous,
                    AxisSource::Unknown => ScrollSource::Unknown,
                };
                self.handle_scroll_input(
                    window_id,
                    ScrollSample {
                        x,
                        y,
                        dx,
                        dy,
                        source,
                        stop,
                        timestamp_ms,
                    },
                )
            }
            _ => false,
        }
    }

    pub(super) fn handle_scroll_input(&mut self, window_id: u64, sample: ScrollSample) -> bool {
        let ScrollSample { x, y, .. } = sample;
        let active_input = self
            .registry
            .get(window_id)
            .is_some_and(|window| window.path_bar.is_editing() || window.status_rename.is_some());
        if active_input {
            self.blur_active_text_input(window_id);
        }
        let Some(window) = self.registry.get(window_id) else {
            return false;
        };
        let point = Point::new(x, y);
        let (path_area, path_offset, max_path_offset) =
            crate::render::path_bar_scroll_bounds(window);
        let path_scrollable = !window.path_bar.is_editing()
            && max_path_offset > 0.0
            && point.x >= path_area.x
            && point.x < path_area.right()
            && point.y >= path_area.y
            && point.y < path_area.bottom();
        if path_scrollable {
            self.scroll_path_flicks(window_id, sample, path_offset, max_path_offset);
            return true;
        }
        let layout = crate::render::compute_layout(window);
        let map = layout.hit_map(window);
        if scroll_absorbed_by_chrome(&map, point) {
            return true;
        }
        let target = match self.scrollbar_target_at(window_id, x, y) {
            Some(ScrollbarTarget::Listing) => Some(WidgetId(HIT_LIST)),
            Some(ScrollbarTarget::PreviewDetails) => Some(WidgetId(HIT_PREVIEW_DETAILS)),
            Some(ScrollbarTarget::BreadcrumbHorizontal) | None => map.scroll_target(point),
        };
        match target {
            Some(WidgetId(HIT_BREADCRUMB_MENU)) => {
                scroll_breadcrumb_menu_target(self, window_id, &layout, sample)
            }
            Some(WidgetId(HIT_LIST)) => self.scroll_listing_flicks(window_id, sample),
            Some(WidgetId(HIT_PREVIEW_DETAILS)) => {
                self.scroll_preview_details_flicks(window_id, &layout, sample)
            }
            _ => false,
        }
    }

    fn blur_active_text_input(&mut self, window_id: u64) {
        self.path_edit_drag = None;
        self.status_rename_drag = None;
        if let Some(window) = self.registry.get_mut(window_id) {
            window.blur_text_inputs();
        }
        self.registry.focus(window_id);
    }

    fn scroll_path_flicks(
        &mut self,
        window_id: u64,
        sample: ScrollSample,
        path_offset: f64,
        max_path_offset: f64,
    ) {
        let ScrollSample { dx, dy, .. } = sample;
        let Some(window) = self.registry.get_mut(window_id) else {
            return;
        };
        window
            .flicks
            .path
            .input(dx, dy, sample.source, sample.stop, sample.timestamp_ms);
        let delta = if dx != 0.0 { dx } else { dy };
        if delta == 0.0 {
            return;
        }
        let current = path_offset.clamp(0.0, max_path_offset);
        let next = (current + delta).clamp(0.0, max_path_offset);
        if (next - current).abs() > f64::EPSILON || window.path_scroll.is_none() {
            window.path_scroll = Some(next);
        }
        window.hover_segment = None;
        window.path_tooltip = None;
        window.close_breadcrumb_menu();
    }

    fn scroll_listing_flicks(&mut self, window_id: u64, sample: ScrollSample) -> bool {
        let ScrollSample { dx, dy, .. } = sample;
        let now = self.now;
        if let Some(window) = self.registry.get_mut(window_id) {
            window
                .flicks
                .listing
                .input(dx, dy, sample.source, sample.stop, sample.timestamp_ms);
            if dy != 0.0 {
                window.scroll_listing_by(dy, now);
            }
        }
        true
    }

    fn scroll_preview_details_flicks(
        &mut self,
        window_id: u64,
        layout: &crate::render::BrowserLayout,
        sample: ScrollSample,
    ) -> bool {
        let Some(preview) = layout.preview.as_ref() else {
            return false;
        };
        let Some(window) = self.registry.get_mut(window_id) else {
            return false;
        };
        let ScrollSample { dx, dy, .. } = sample;
        let viewport = preview.details.map(|rect| rect.height).unwrap_or(0.0);
        window
            .preview
            .details_scroll
            .resize(preview.details_content_height, viewport);
        window
            .flicks
            .details
            .input(dx, dy, sample.source, sample.stop, sample.timestamp_ms);
        if dy != 0.0 {
            window.preview.details_scroll.scroll_by(dy);
        }
        true
    }
}

fn scroll_absorbed_by_chrome(map: &tinshell_ui::HitMap, point: Point) -> bool {
    matches!(
        map.hit(point),
        Some(id) if id.0 == HIT_STATUS
            || id.0 == HIT_STATUS_NAME
            || id.0 == HIT_HEADER_ABSORB
            || id.0 == HIT_COLUMN_HEADER
            || matches!(id.0, 500..=502)
            || (1..=9).contains(&id.0)
            || (HIT_SEGMENT_BASE..=HIT_SEGMENT_END).contains(&id.0)
    )
}

fn scroll_breadcrumb_menu_target(
    app: &mut FilesApp,
    window_id: u64,
    layout: &crate::render::BrowserLayout,
    sample: ScrollSample,
) -> bool {
    let Some(menu_layout) = layout.breadcrumb_menu.as_ref() else {
        return false;
    };
    let ScrollSample { dx, dy, .. } = sample;
    let Some(window) = app.registry.get_mut(window_id) else {
        return false;
    };
    window
        .flicks
        .breadcrumb
        .input(dx, dy, sample.source, sample.stop, sample.timestamp_ms);
    if let Some(menu) = window.breadcrumb_menu.as_mut() {
        tinshell_ui::path_navigator::scroll_breadcrumb_popup(menu, menu_layout, dx, dy);
    }
    true
}
