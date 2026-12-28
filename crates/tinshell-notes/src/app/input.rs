//! Pointer and key event routing for note windows.

use super::*;

pub(super) struct EditorPointerSample<'a> {
    pub(super) index: usize,
    pub(super) path: &'a str,
    pub(super) kind: PointerKind,
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) serial: Option<u32>,
    pub(super) width: f64,
    pub(super) height: f64,
}

impl NotesApp {
    pub(super) fn handle_key_event(
        &mut self,
        path: &str,
        keysym: Option<u32>,
        utf8: Option<&str>,
        modifiers: &tinshell_app::KeyModifiers,
    ) {
        let mods = Modifiers {
            shift: modifiers.shift,
            ctrl: modifiers.ctrl,
            alt: modifiers.alt,
            super_key: modifiers.super_key,
        };
        if !mods.ctrl
            && !mods.alt
            && !mods.super_key
            && let Some(text) = utf8
            && text.chars().count() > 1
            && text.chars().all(|ch| !ch.is_control())
        {
            let _ = self.type_note_text(path, text, self.now);
            return;
        }
        let key = utf8
            .and_then(|text| text.chars().next())
            .filter(|ch| !ch.is_control())
            .map(Key::Character)
            .or_else(|| keysym.and_then(Key::from_keysym));
        let Some(key) = key else {
            return;
        };
        let _ = self.handle_note_key(path, key, mods, self.now);
    }

    pub(super) fn handle_pointer_event(
        &mut self,
        path: &str,
        kind: PointerKind,
        x: f64,
        y: f64,
        serial: Option<u32>,
    ) {
        let (width, height) = self.window_dimensions(path);
        let menu_open = self.editor_for(path).is_some_and(|editor| {
            editor
                .context_menu()
                .is_some_and(|menu| menu.is_interactive())
        });
        if menu_open && self.handle_context_menu_pointer(path, kind, x, y, width, height) {
            return;
        }
        if let Some(index) = self.window_index(path) {
            self.handle_editor_pointer(EditorPointerSample {
                index,
                path,
                kind,
                x,
                y,
                serial,
                width,
                height,
            });
        }
    }

    pub(super) fn handle_context_menu_pointer(
        &mut self,
        path: &str,
        kind: PointerKind,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) -> bool {
        match kind {
            PointerKind::Motion | PointerKind::Enter => {
                let Some(index) = self.window_index(path) else {
                    return true;
                };
                let hovered = self
                    .context_menu_layout_for(path)
                    .and_then(|menu| menu.command_at(tinshell_draw::Point::new(x, y)));
                if let Some(state) = self.windows[index].editor.context_menu_mut() {
                    state.hovered = hovered;
                }
                return true;
            }
            PointerKind::Press(0x110) => {
                let layout = self.context_menu_layout_for(path);
                let inside = layout
                    .as_ref()
                    .is_some_and(|menu| menu.contains(tinshell_draw::Point::new(x, y)));
                if !inside {
                    if let Some(index) = self.window_index(path) {
                        self.windows[index].editor.close_context_menu(self.now);
                    }
                    return true;
                }
                let command = layout
                    .as_ref()
                    .and_then(|menu| menu.row_at(tinshell_draw::Point::new(x, y)));
                if let Some(index) = self.window_index(path)
                    && let Some(state) = self.windows[index].editor.context_menu_mut()
                {
                    state.pressed =
                        command.and_then(|(command, enabled)| enabled.then_some(command));
                    state.hovered = state.pressed;
                }
                return true;
            }
            PointerKind::Release(0x110) => {
                let command = self
                    .context_menu_layout_for(path)
                    .and_then(|menu| menu.row_at(tinshell_draw::Point::new(x, y)));
                let pressed = self
                    .editor_for(path)
                    .and_then(|editor| editor.context_menu())
                    .and_then(|state| state.pressed);
                let chosen = match (pressed, command) {
                    (Some(pressed), Some((command, true))) if pressed == command => Some(command),
                    _ => None,
                };
                if let Some(command) = chosen {
                    self.invoke_context_command(path, command, self.now);
                } else if let Some(index) = self.window_index(path)
                    && let Some(state) = self.windows[index].editor.context_menu_mut()
                {
                    state.pressed = None;
                }
                return true;
            }
            PointerKind::Axis { dx, dy } => {
                self.handle_note_axis(
                    path,
                    NoteAxisSample {
                        width,
                        height,
                        dx,
                        dy,
                        source: ScrollSource::Wheel,
                        stop: false,
                        timestamp_ms: self.now,
                    },
                );
                return true;
            }
            PointerKind::ScrollAxis {
                dx,
                dy,
                source,
                stop,
                timestamp_ms,
            } => {
                let source = tinshell_ui::scroll::ScrollSource::from(source);
                self.handle_note_axis(
                    path,
                    NoteAxisSample {
                        width,
                        height,
                        dx,
                        dy,
                        source,
                        stop,
                        timestamp_ms,
                    },
                );
                return true;
            }
            _ => {}
        }

        false
    }

    pub(super) fn handle_editor_pointer(&mut self, sample: EditorPointerSample<'_>) {
        let EditorPointerSample {
            index,
            path,
            kind,
            x,
            y,
            serial,
            width,
            height,
        } = sample;
        match kind {
            PointerKind::Press(button) if is_secondary_button(button) => {
                let can_paste =
                    self.clipboard.read_text().is_some() || self.image_clipboard.has_image();
                self.windows[index]
                    .editor
                    .open_context_menu(x, y, can_paste, self.now);
            }
            PointerKind::Press(0x110) => {
                self.handle_note_primary_press(EditorPointerSample {
                    index,
                    path,
                    kind,
                    x,
                    y,
                    serial,
                    width,
                    height,
                });
            }
            PointerKind::Motion | PointerKind::Enter => {
                self.handle_note_pointer_motion(index, path, x, y, width, height);
            }
            PointerKind::Leave => {
                if self
                    .note_drag
                    .as_ref()
                    .is_some_and(|drag| drag.path == path)
                {
                    self.note_drag = None;
                }
                self.windows[index]
                    .editor
                    .set_scrollbar_pointer(false, self.now);
                self.windows[index].editor.end_drag_select();
            }
            PointerKind::Release(0x110) => {
                if let Some(drag) = self.note_drag.take_if(|drag| drag.path == path) {
                    if !drag.started {
                        let style = crate::style::NotesStyle::from_store(&self.config);
                        let _ = self.windows[index]
                            .editor
                            .place_drop_caret(&style, width, height, x, y);
                    }
                    self.windows[index].editor.end_drag_select();
                    return;
                }
                self.windows[index].editor.end_drag_select();
            }
            PointerKind::Axis { dx, dy } => {
                self.handle_note_axis(
                    path,
                    NoteAxisSample {
                        width,
                        height,
                        dx,
                        dy,
                        source: ScrollSource::Wheel,
                        stop: false,
                        timestamp_ms: self.now,
                    },
                );
            }
            PointerKind::ScrollAxis {
                dx,
                dy,
                source,
                stop,
                timestamp_ms,
            } => {
                let source = tinshell_ui::scroll::ScrollSource::from(source);
                self.handle_note_axis(
                    path,
                    NoteAxisSample {
                        width,
                        height,
                        dx,
                        dy,
                        source,
                        stop,
                        timestamp_ms,
                    },
                );
            }
            _ => {}
        }
    }

    pub(super) fn handle_note_primary_press(&mut self, sample: EditorPointerSample<'_>) {
        let EditorPointerSample {
            index,
            path,
            x,
            y,
            serial,
            width,
            height,
            ..
        } = sample;
        if self.windows[index]
            .editor
            .context_menu()
            .is_some_and(|menu| menu.is_interactive())
        {
            self.windows[index].editor.close_context_menu(self.now);
            return;
        }
        let style = crate::style::NotesStyle::from_store(&self.config);
        if let Some(destination) = self.windows[index]
            .editor
            .link_at(&style, width, height, x, y)
        {
            if crate::markdown::safe_link_target(&destination).is_some() {
                let _ = self.link_opener.open(&destination);
            }
            self.focus_note(path);
            self.windows[index].editor.reset_blink(self.now);
            return;
        }
        let image_path = self.windows[index].editor.selected_image_path_for_drag();
        if let Some(text) = self.windows[index]
            .editor
            .begin_selection_drag(&style, width, height, x, y, self.now)
        {
            self.note_drag = Some(NoteDragState {
                path: path.to_string(),
                start_x: x,
                start_y: y,
                serial,
                text,
                image_path,
                started: false,
            });
            self.focus_note(path);
            return;
        }
        self.windows[index]
            .editor
            .begin_drag_select(&style, width, height, x, y, self.now);
        self.focus_note(path);
        self.windows[index].editor.reset_blink(self.now);
    }

    pub(super) fn handle_note_pointer_motion(
        &mut self,
        index: usize,
        path: &str,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) {
        let style = crate::style::NotesStyle::from_store(&self.config);
        let viewport = crate::render::notes_viewport(&style, width, height);
        let inside_viewport =
            x >= viewport.x && x < viewport.right() && y >= viewport.y && y < viewport.bottom();
        let mut pending = None;
        let mut fallback_selection = None;
        if let Some(drag) = self.note_drag.as_mut()
            && drag.path == path
            && !drag.started
        {
            let dx = x - drag.start_x;
            let dy = y - drag.start_y;
            if dx * dx + dy * dy >= NOTE_DRAG_THRESHOLD_PX * NOTE_DRAG_THRESHOLD_PX {
                if inside_viewport {
                    drag.started = true;
                    let (paths, text) =
                        note_drag_payload(path, &drag.text, drag.image_path.as_deref());
                    if let Ok(icon) = render_note_drag_icon() {
                        pending = Some(PendingNoteDragStart {
                            paths,
                            text,
                            icon,
                            serial: drag.serial.unwrap_or(0),
                        });
                    }
                } else {
                    fallback_selection = Some((drag.start_x, drag.start_y));
                }
            }
        }
        if let Some((sx, sy)) = fallback_selection {
            self.note_drag = None;
            let _ = self.windows[index]
                .editor
                .begin_drag_select(&style, width, height, sx, sy, self.now);
        }
        if let Some(pending) = pending {
            self.pending_drag_start = Some(pending);
        }
        if self
            .note_drag
            .as_ref()
            .is_some_and(|drag| drag.path == path && drag.started)
        {
            return;
        }
        self.windows[index]
            .editor
            .scrollbar_pointer_at(&style, width, height, x, y, self.now);
        if self.windows[index].editor.is_dragging_text() {
            self.windows[index]
                .editor
                .drag_select_to(&style, width, height, x, y, self.now);
            self.windows[index].editor.reset_blink(self.now);
        }
    }
}
