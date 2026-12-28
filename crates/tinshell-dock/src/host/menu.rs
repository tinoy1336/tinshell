use super::*;
use crate::config::{APPLET_BLUETOOTH, APPLET_SCREENGRAB, APPLET_WIFI};

struct MenuPress<'a> {
    rows: &'a [crate::menu::Row],
    bindings: &'a [crate::menu::MenuBinding],
    panel: tinshell_draw::Rect,
    point: tinshell_draw::Point,
    pointer: bool,
    now: f64,
}

impl DockApp {
    pub(super) fn poll_open_menu(&mut self, now_ms: u64) -> bool {
        let (key, poll_key) = match self.menus.open {
            Some(crate::app::MenuKind::Wifi) => ("wifiMenu", APPLET_WIFI),
            Some(crate::app::MenuKind::Bluetooth) => ("bluetoothMenu", APPLET_BLUETOOTH),
            _ => return false,
        };
        let deadline = self.backend_poll_deadlines.get(key).copied().unwrap_or(0);
        if now_ms < deadline {
            return false;
        }
        self.refresh_open_menu();
        let interval_ms = self
            .typed_config
            .timing
            .poll
            .get(key)
            .or_else(|| self.typed_config.timing.poll.get(poll_key))
            .copied()
            .unwrap_or(2000.0)
            .ceil()
            .max(1.0) as u64;
        self.backend_poll_deadlines
            .insert(key.to_string(), now_ms.saturating_add(interval_ms));
        self.sync_menu_panel();
        self.refresh_live_samples();
        true
    }
    /// A wifi, bluetooth or capture panel pinned open by its own GUI menu
    /// ignores pointer-leave and tablet/touch auto-close until that menu closes.
    pub(super) fn panel_pinned_by_menu(&self, name: &str) -> bool {
        self.menus.option_pin.as_deref() == Some(name) || self.menu_open_pins_applet(name)
    }
    pub(super) fn menu_open_pins_applet(&self, name: &str) -> bool {
        match name {
            APPLET_WIFI => self.menus.open == Some(crate::app::MenuKind::Wifi),
            APPLET_BLUETOOTH => self.menus.open == Some(crate::app::MenuKind::Bluetooth),
            APPLET_SCREENGRAB => matches!(
                self.menus.open,
                Some(
                    crate::app::MenuKind::ScreengrabCapture
                        | crate::app::MenuKind::ScreengrabSettings
                )
            ),
            _ => false,
        }
    }
    pub(super) fn step_selection_pins_menu(&self, key: &str, selected: usize) -> bool {
        if self.menu_open_pins_applet(key) {
            return true;
        }
        match (key, selected) {
            (APPLET_WIFI | APPLET_BLUETOOTH, 3) => true,
            (APPLET_SCREENGRAB, 0 | 3) => true,
            (APPLET_SCREENGRAB, 1) => !self.models.screengrab.recording,
            _ => false,
        }
    }
    pub(super) fn prune_menu_option_pin(&mut self) {
        let Some(key) = self.menus.option_pin.clone() else {
            return;
        };
        if !self
            .models
            .step_live(&key)
            .is_some_and(|step| step.is_animating())
        {
            self.menus.option_pin = None;
        }
    }
    pub(super) fn menu_row_width(&self, rows_len: usize, panel: tinshell_draw::Rect) -> f64 {
        crate::menu::menu_row_width(&self.typed_config, rows_len, panel)
    }
    pub(super) fn update_menu_scrollbar_pointer(
        &mut self,
        rows: &[crate::menu::Row],
        panel: tinshell_draw::Rect,
        x: f64,
        y: f64,
        pointer: bool,
        now: f64,
    ) {
        let overflow = crate::menu::menu_scrollbar_overflows(rows, panel);
        let hover = self.menus.scrollbar.hover_rect(panel);
        let near = pointer
            && overflow
            && x >= hover.x
            && x <= hover.right()
            && y >= hover.y
            && y <= hover.bottom();
        self.menus.scrollbar.set_pointer(near, near, now);
    }
    pub(super) fn menu_scrollbar_enabled(&self) -> bool {
        self.menus.open.is_some_and(|kind| {
            kind != crate::app::MenuKind::ScreengrabCapture && self.menus.panel_rect.is_some()
        })
    }
    pub(super) fn tick_menu_scrollbar(&mut self, now: f64) -> bool {
        if !self.menu_scrollbar_enabled() {
            return false;
        }
        let factor = self.menus.scrollbar.factor();
        let opacity = self.menus.scrollbar.opacity();
        self.menus.scrollbar.tick(now);
        (self.menus.scrollbar.factor() - factor).abs() > f64::EPSILON
            || (self.menus.scrollbar.opacity() - opacity).abs() > f64::EPSILON
    }
    pub(super) fn advance_menu_flick(&mut self, now: f64) -> bool {
        if self.menus.open.is_none() || !self.menus.flick.is_active() {
            return false;
        }
        let Some(model) = self.live_menu_model() else {
            return false;
        };
        let rows = model.rows;
        let panel = match self.menus.panel_rect {
            Some(panel) => panel,
            None => match crate::menu::shell_menu_panel(&self.typed_config, &rows) {
                Ok(panel) => panel,
                Err(_) => return false,
            },
        };
        let mut state = crate::menu::menu_scroll_state(&rows, panel, self.menus.scroll);
        if !self.menus.flick.advance_scroll_state(&mut state, now) {
            return false;
        }
        self.menus.scroll = state.offset;
        self.menus.scrollbar.note_activity(now);
        if let Some((x, y)) = self.menus.pointer {
            self.update_menu_scrollbar_pointer(&rows, panel, x, y, true, now);
            self.update_menu_hover(&rows, panel, x, y, true, now);
        }
        self.scene_dirty = true;
        true
    }
    /// Resolve the hovered row and eye hover for a menu point.
    pub(super) fn update_menu_hover(
        &mut self,
        rows: &[crate::menu::Row],
        panel: tinshell_draw::Rect,
        x: f64,
        y: f64,
        pointer: bool,
        _now: f64,
    ) -> Option<usize> {
        let clip_top = panel.y + crate::menu::MENU_PAD;
        let inner_h = (panel.height - 2.0 * crate::menu::MENU_PAD).max(0.0);
        let row_width = self.menu_row_width(rows.len(), panel);
        let viewport_left = panel.x + crate::menu::MENU_PAD;
        let inside_x = x >= viewport_left && x <= viewport_left + row_width;
        let inside_y = y >= clip_top && y <= clip_top + inner_h;
        let scroll = self.menus.scroll;
        let row_at = if inside_x && inside_y {
            let offset = y - clip_top + scroll;
            (offset >= 0.0)
                .then(|| (offset / crate::menu::ROW_HEIGHT).floor() as usize)
                .filter(|index| *index < rows.len())
        } else {
            None
        };
        let eye_at = if pointer {
            row_at.and_then(|index| {
                let row = rows.get(index)?;
                if !matches!(row.kind, crate::menu::RowKind::PasswordEntry { .. }) {
                    return None;
                }
                let row_rect = tinshell_draw::Rect::new(
                    viewport_left,
                    clip_top + index as f64 * crate::menu::ROW_HEIGHT - scroll,
                    row_width,
                    crate::menu::ROW_HEIGHT,
                );
                let eye = crate::menu::password_eye_rect(row_rect, &self.typed_config);
                (x >= eye.x && x <= eye.right() && y >= eye.y && y <= eye.bottom()).then_some(index)
            })
        } else {
            None
        };
        self.menus.hovered_row = row_at;
        self.menus.hovered_eye_row = eye_at;
        row_at
    }
    pub(super) fn menu_row_rect(
        &self,
        rows_len: usize,
        panel: tinshell_draw::Rect,
        index: usize,
    ) -> tinshell_draw::Rect {
        let row_width = self.menu_row_width(rows_len, panel);
        tinshell_draw::Rect::new(
            panel.x + crate::menu::MENU_PAD,
            panel.y + crate::menu::MENU_PAD + index as f64 * crate::menu::ROW_HEIGHT
                - self.menus.scroll,
            row_width,
            crate::menu::ROW_HEIGHT,
        )
    }
    pub(super) fn press_menu_text_row(
        &mut self,
        index: usize,
        rows: &[crate::menu::Row],
        bindings: &[crate::menu::MenuBinding],
        panel: tinshell_draw::Rect,
        x: f64,
        y: f64,
    ) -> bool {
        let Some(row) = rows.get(index) else {
            return false;
        };
        let row_rect = self.menu_row_rect(rows.len(), panel, index);
        match &row.kind {
            crate::menu::RowKind::Entry {
                label,
                value,
                cursor,
                ..
            } => {
                let Some(crate::menu::MenuAction::SgEdit { field }) = bindings
                    .get(index)
                    .and_then(|binding| binding.body.clone().or_else(|| binding.trailing.clone()))
                else {
                    return false;
                };
                let Ok((_surface, cr)) = tinshell_draw::Canvas::new_surface(8, 8) else {
                    return false;
                };
                let canvas = tinshell_draw::Canvas::new(&cr);
                let click_index = crate::menu::inline_entry_index_at_x(
                    &canvas,
                    &self.typed_config,
                    row_rect,
                    label,
                    value,
                    *cursor,
                    x,
                );
                let already_editing = self
                    .menus
                    .edit
                    .as_ref()
                    .is_some_and(|edit| edit.field == field);
                if !already_editing {
                    self.apply_menu_action(
                        crate::menu::MenuAction::SgEdit { field },
                        self.host_now_ms,
                    );
                }
                if let Some(edit) = self.menus.edit.as_mut()
                    && edit.field == field
                {
                    let index = click_index.min(edit.buffer.char_count());
                    edit.buffer.set_cursor(index);
                    edit.buffer.move_cursor_to(index, true);
                }
                self.menus.text_drag = Some(crate::menu::MenuTextDrag {
                    target: crate::menu::MenuTextTarget::Entry(field),
                    row: index,
                });
                true
            }
            crate::menu::RowKind::PasswordEntry {
                value,
                visible,
                cursor,
                ..
            } => {
                let eye = crate::menu::password_eye_rect(row_rect, &self.typed_config);
                if x >= eye.x && x <= eye.right() && y >= eye.y && y <= eye.bottom() {
                    return false;
                }
                let Ok((_surface, cr)) = tinshell_draw::Canvas::new_surface(8, 8) else {
                    return false;
                };
                let canvas = tinshell_draw::Canvas::new(&cr);
                let click_index = crate::menu::password_entry_index_at_x(
                    &canvas,
                    &self.typed_config,
                    row_rect,
                    value,
                    *visible,
                    *cursor,
                    x,
                );
                let cursor_index = click_index.min(self.models.wifi.password_buffer.char_count());
                self.models.wifi.password_buffer.set_cursor(cursor_index);
                self.models
                    .wifi
                    .password_buffer
                    .move_cursor_to(cursor_index, true);
                self.menus.text_drag = Some(crate::menu::MenuTextDrag {
                    target: crate::menu::MenuTextTarget::Password,
                    row: index,
                });
                true
            }
            _ => false,
        }
    }
    pub(super) fn drag_menu_text_row(
        &mut self,
        drag: crate::menu::MenuTextDrag,
        rows: &[crate::menu::Row],
        panel: tinshell_draw::Rect,
        x: f64,
    ) -> bool {
        let Some(row) = rows.get(drag.row) else {
            self.menus.text_drag = None;
            return false;
        };
        let row_rect = self.menu_row_rect(rows.len(), panel, drag.row);
        match (drag.target, &row.kind) {
            (
                crate::menu::MenuTextTarget::Entry(field),
                crate::menu::RowKind::Entry {
                    label,
                    value,
                    cursor,
                    ..
                },
            ) => {
                if !self
                    .menus
                    .edit
                    .as_ref()
                    .is_some_and(|edit| edit.field == field)
                {
                    self.menus.text_drag = None;
                    return false;
                }
                let Ok((_surface, cr)) = tinshell_draw::Canvas::new_surface(8, 8) else {
                    return false;
                };
                let canvas = tinshell_draw::Canvas::new(&cr);
                let index = crate::menu::inline_entry_index_at_x(
                    &canvas,
                    &self.typed_config,
                    row_rect,
                    label,
                    value,
                    *cursor,
                    x,
                );
                let Some(edit) = self.menus.edit.as_mut() else {
                    return false;
                };
                edit.buffer.move_cursor_to(index, true)
            }
            (
                crate::menu::MenuTextTarget::Password,
                crate::menu::RowKind::PasswordEntry {
                    value,
                    visible,
                    cursor,
                    ..
                },
            ) => {
                let Ok((_surface, cr)) = tinshell_draw::Canvas::new_surface(8, 8) else {
                    return false;
                };
                let canvas = tinshell_draw::Canvas::new(&cr);
                let index = crate::menu::password_entry_index_at_x(
                    &canvas,
                    &self.typed_config,
                    row_rect,
                    value,
                    *visible,
                    *cursor,
                    x,
                );
                self.models.wifi.password_buffer.move_cursor_to(index, true)
            }
            _ => {
                self.menus.text_drag = None;
                false
            }
        }
    }
    pub(super) fn handle_menu_pointer(
        &mut self,
        kind: &PointerKind,
        x: f64,
        y: f64,
        source: InputSource,
        now: f64,
    ) {
        let Some(open) = self.menus.open else {
            return;
        };
        if open == crate::app::MenuKind::ScreengrabCapture {
            self.handle_capture_overlay_pointer(kind, x, y);
            return;
        }
        let Some(model) = self.live_menu_model() else {
            return;
        };
        let rows = model.rows.clone();
        let bindings = model.bindings.clone();
        let panel = crate::menu::shell_menu_panel(&self.typed_config, &rows)
            .unwrap_or(tinshell_draw::Rect::new(0.0, 0.0, 320.0, 296.0));
        let inner_h = (panel.height - 2.0 * crate::menu::MENU_PAD).max(0.0);
        let pointer = matches!(source, InputSource::Pointer);
        match kind {
            PointerKind::Motion | PointerKind::Enter => {
                if pointer {
                    self.menus.pointer = Some((x, y));
                }
                self.update_menu_scrollbar_pointer(&rows, panel, x, y, pointer, now);
                self.update_menu_hover(&rows, panel, x, y, pointer, now);
                if let Some(drag) = self.menus.text_drag {
                    self.drag_menu_text_row(drag, &rows, panel, x);
                }
                self.refresh_live_samples();
            }
            PointerKind::Leave => {
                self.menus.flick.cancel();
                self.menus.pointer = None;
                self.menus.hovered_row = None;
                self.menus.hovered_eye_row = None;
                self.menus.text_drag = None;
                self.menus.scrollbar.set_pointer(false, false, now);
                self.refresh_live_samples();
            }
            PointerKind::Axis { dy, .. } => {
                self.menus.flick.cancel();
                let content = rows.len() as f64 * crate::menu::ROW_HEIGHT;
                let max_scroll = (content - inner_h).max(0.0);
                self.menus.scroll = (self.menus.scroll + dy).clamp(0.0, max_scroll);
                if *dy != 0.0 {
                    self.menus.scrollbar.note_activity(now);
                }
                self.update_menu_scrollbar_pointer(&rows, panel, x, y, pointer, now);
                self.update_menu_hover(&rows, panel, x, y, pointer, now);
                self.refresh_live_samples();
            }
            PointerKind::ScrollAxis {
                dx,
                dy,
                source,
                stop,
                timestamp_ms,
            } => {
                let source = tinshell_ui::scroll::ScrollSource::from(*source);
                self.menus
                    .flick
                    .input(*dx, *dy, source, *stop, *timestamp_ms);
                if pointer {
                    self.menus.pointer = Some((x, y));
                }
                if *dy != 0.0 {
                    let content = rows.len() as f64 * crate::menu::ROW_HEIGHT;
                    let max_scroll = (content - inner_h).max(0.0);
                    self.menus.scroll = (self.menus.scroll + *dy).clamp(0.0, max_scroll);
                    self.menus.scrollbar.note_activity(now);
                }
                self.update_menu_scrollbar_pointer(&rows, panel, x, y, pointer, now);
                self.update_menu_hover(&rows, panel, x, y, pointer, now);
                self.refresh_live_samples();
            }
            PointerKind::Press(button) if *button == PRIMARY_POINTER_BUTTON => {
                self.handle_menu_pointer_press(&MenuPress {
                    rows: &rows,
                    bindings: &bindings,
                    panel,
                    point: tinshell_draw::Point::new(x, y),
                    pointer,
                    now,
                });
            }
            PointerKind::Release(button)
                if *button == PRIMARY_POINTER_BUTTON && self.menus.text_drag.is_some() =>
            {
                self.menus.text_drag = None;
                self.refresh_live_samples();
            }
            _ => {}
        }
    }
    fn handle_capture_overlay_pointer(&mut self, kind: &PointerKind, x: f64, y: f64) {
        let overlay = self.capture_overlay_geometry();
        if matches!(kind, PointerKind::Press(PRIMARY_POINTER_BUTTON))
            && let Some(index) =
                crate::menu::capture_overlay_button_at_in(x, y, overlay.width, overlay.height)
        {
            let choices = ["fullscreen", "window", "select", "cancel"];
            let mode = choices[index].to_string();
            self.apply_menu_action(crate::menu::MenuAction::Capture { mode }, self.host_now_ms);
        }
    }
    fn handle_menu_pointer_press(&mut self, press: &MenuPress<'_>) {
        let MenuPress {
            rows,
            bindings,
            panel,
            point,
            pointer,
            now,
        } = *press;
        let (x, y) = (point.x, point.y);
        self.menus.flick.cancel();
        self.menus.pointer = Some((x, y));
        self.update_menu_scrollbar_pointer(rows, panel, x, y, pointer, now);
        let row_at = self.update_menu_hover(rows, panel, x, y, pointer, now);
        let mut handled = false;
        if let Some(index) = row_at {
            handled = self.press_menu_text_row(index, rows, bindings, panel, x, y);
            if !handled && let Some(binding) = bindings.get(index).cloned() {
                let row_width = self.menu_row_width(rows.len(), panel);
                let row_right = panel.x + crate::menu::MENU_PAD + row_width;
                let trailing_zone = row_right - crate::menu::ROW_R - crate::menu::ACTION_BOX;
                let action = if x >= trailing_zone {
                    binding.trailing.or(binding.body)
                } else {
                    binding.body.clone()
                };
                if let Some(action) = action {
                    self.apply_menu_action(action, self.host_now_ms);
                    handled = true;
                }
            }
        }
        if handled && self.menus.open.is_some() {
            self.sync_menu_panel();
            if let Some(model) = self.live_menu_model() {
                let rows = model.rows;
                let panel =
                    crate::menu::shell_menu_panel(&self.typed_config, &rows).unwrap_or(panel);
                self.update_menu_hover(&rows, panel, x, y, pointer, now);
            }
            self.refresh_live_samples();
        }
    }
    pub(super) fn sync_menu_panel(&mut self) {
        let Some(model) = self.live_menu_model() else {
            return;
        };
        let panel = if model.rows.is_empty() {
            None
        } else {
            crate::menu::shell_menu_panel(&self.typed_config, &model.rows).ok()
        };
        if self.menus.panel_rect != panel {
            let overflowing =
                panel.is_some_and(|rect| crate::menu::menu_scrollbar_overflows(&model.rows, rect));
            self.menus.panel_rect = panel;
            if !overflowing {
                self.menus.scrollbar = tinshell_ui::scroll::Scrollbar::new(
                    tinshell_ui::scroll::ScrollbarSpec::dock_menu(),
                );
            }
            self.scene_dirty = true;
            self.bindings_revision = self.bindings_revision.wrapping_add(1);
        }
        if let Some(hovered) = self.menus.hovered_row
            && hovered >= model.rows.len()
        {
            self.menus.hovered_row = None;
        }
        if let Some(eye) = self.menus.hovered_eye_row {
            let password_row = model
                .rows
                .get(eye)
                .is_some_and(|row| matches!(row.kind, crate::menu::RowKind::PasswordEntry { .. }));
            if !password_row {
                self.menus.hovered_eye_row = None;
            }
        }
    }
}
