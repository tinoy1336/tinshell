//! Focus, caret placement, selection drag and key input.

use super::*;

fn text_edit_key(key: Key, modifiers: &Modifiers, plain: bool) -> bool {
    let plain_edit = plain
        && (matches!(key, Key::Enter | Key::Backspace | Key::Delete)
            || matches!(&key, Key::Character(ch) if !ch.is_control()));
    let ctrl_delete = modifiers.ctrl
        && !modifiers.alt
        && !modifiers.super_key
        && matches!(key, Key::Backspace | Key::Delete);
    plain_edit || ctrl_delete
}

fn note_edit_for_key(
    key: Key,
    modifiers: &Modifiers,
    plain: bool,
    before_selection: Option<(usize, usize)>,
    before_cursor: usize,
    after_cursor: usize,
) -> Option<crate::render::NoteEdit> {
    match key {
        Key::Character(_) | Key::Enter if plain => Some(crate::render::NoteEdit {
            start_char: before_selection
                .map(|(start, _)| start)
                .unwrap_or(before_cursor),
            removed_chars: before_selection
                .map(|(start, end)| end.saturating_sub(start))
                .unwrap_or(0),
            inserted_chars: 1,
        }),
        Key::Backspace | Key::Delete => {
            if let Some((start, end)) = before_selection {
                return Some(crate::render::NoteEdit {
                    start_char: start,
                    removed_chars: end.saturating_sub(start),
                    inserted_chars: 0,
                });
            }
            if modifiers.ctrl {
                return matches!(key, Key::Backspace).then(|| crate::render::NoteEdit {
                    start_char: after_cursor,
                    removed_chars: before_cursor.saturating_sub(after_cursor),
                    inserted_chars: 0,
                });
            }
            if matches!(key, Key::Backspace) {
                Some(crate::render::NoteEdit {
                    start_char: before_cursor.saturating_sub(1),
                    removed_chars: usize::from(before_cursor > 0),
                    inserted_chars: 0,
                })
            } else {
                Some(crate::render::NoteEdit {
                    start_char: before_cursor,
                    removed_chars: 1,
                    inserted_chars: 0,
                })
            }
        }
        _ => None,
    }
}

impl NoteEditor {
    pub fn focus_text(&mut self) {
        self.focused = true;
    }

    /// Focus the text view and restart the cursor blink timer.
    pub fn focus_text_at(&mut self, now_ms: u64) {
        self.focused = true;
        self.reset_blink(now_ms);
    }

    pub fn blur_text(&mut self) {
        self.focused = false;
        self.last_click = None;
        self.end_drag_select();
    }

    /// Scroll the least amount that keeps the caret inside the viewport.
    pub fn reveal_caret(&mut self, style: &crate::style::NotesStyle, width: f64, height: f64) {
        if self.torn || !self.focused {
            return;
        }
        self.scroll_offset =
            crate::render::editor_reveal_caret(self, style, width, height, self.scroll_offset);
    }

    /// Reveal a restored note, starting the pad fade-in.
    pub fn reveal(&mut self, now_ms: u64) {
        if self.restoring {
            self.restoring = false;
            self.reveal_started_ms = Some(now_ms);
            if let Some(layout) = self.prepared_layout.take() {
                self.layout_cache.borrow_mut().install_prepared(
                    layout,
                    self.text_revision,
                    Path::new(&self.path),
                    self.buffer.text().len(),
                );
            }
        }
    }

    /// Text opacity for the restore fade: 0 while gated, 1 when settled.
    pub fn pad_opacity(&self, now_ms: u64) -> f64 {
        if self.restoring {
            return 0.0;
        }
        let Some(started) = self.reveal_started_ms else {
            return 1.0;
        };
        let elapsed = now_ms.saturating_sub(started) as f64;
        if elapsed >= crate::style::NOTE_REVEAL_FADE_MS {
            return 1.0;
        }
        let t = (elapsed / crate::style::NOTE_REVEAL_FADE_MS).clamp(0.0, 1.0);
        css_ease_out(t)
    }

    /// Next frame deadline while the restore fade is still advancing.
    pub fn reveal_deadline(&self, now_ms: u64) -> Option<u64> {
        if self.restoring {
            return None;
        }
        let started = self.reveal_started_ms?;
        let end = started.saturating_add(crate::style::NOTE_REVEAL_FADE_MS.ceil() as u64);
        if now_ms >= end {
            return None;
        }
        const REVEAL_FRAME_MS: u64 = 16;
        Some(now_ms.saturating_add(REVEAL_FRAME_MS).min(end))
    }

    pub(super) fn update_title(&mut self) {
        let first_line = crate::markdown::display_title(self.buffer.text());
        let base = if first_line.is_empty() {
            self.base_name.clone()
        } else {
            first_line
        };
        self.title = slice_utf16(&base, 48);
    }

    pub(super) fn arm_save_timer(&mut self, now_ms: u64) {
        if self.save_deadline.is_none() {
            self.save_deadline = Some(now_ms.saturating_add(self.debounce_ms));
        }
    }

    pub(super) fn on_user_edit_with_edit(
        &mut self,
        now_ms: u64,
        edit: Option<crate::render::NoteEdit>,
    ) {
        self.on_user_edit_with_edit_inner(now_ms, edit, false);
    }

    /// Record an automatic typing edit as its own undo step and keep the next
    /// edit separate from it.
    pub(super) fn on_standalone_user_edit_with_edit(
        &mut self,
        now_ms: u64,
        edit: Option<crate::render::NoteEdit>,
    ) {
        self.on_user_edit_with_edit_inner(now_ms, edit, true);
    }

    fn on_user_edit_with_edit_inner(
        &mut self,
        now_ms: u64,
        edit: Option<crate::render::NoteEdit>,
        standalone: bool,
    ) {
        self.bump_text_revision();
        self.record_layout_edit(edit);
        self.update_title();
        let caret = self.buffer.cursor();
        if crate::history::exceeds_text_cap(self.buffer.text()) {
            self.history
                .reanchor_edit_in_place(self.buffer.text(), caret);
            self.history_base_deferred = false;
            self.isolate_next_step = false;
            self.last_text.clear();
            self.last_text_valid = false;
        } else {
            let next = self.buffer.text().to_string();
            let isolated = standalone || self.isolate_next_step;
            if self.last_text_valid {
                let prev = self.last_text.clone();
                self.history = if isolated {
                    record_standalone_step(
                        &self.history,
                        &prev,
                        &next,
                        self.last_caret,
                        caret,
                        now_ms,
                        HistoryOrigin::User,
                    )
                } else {
                    record_step(
                        &self.history,
                        &prev,
                        &next,
                        self.last_caret,
                        caret,
                        now_ms,
                        HistoryOrigin::User,
                    )
                };
                self.isolate_next_step = standalone;
            } else {
                self.history.reanchor_edit_in_place(&next, caret);
                self.isolate_next_step = false;
            }
            self.last_text = next;
            self.last_text_valid = true;
        }
        self.last_caret = caret;
    }

    /// Insert committed text from an input method or multi-character key event.
    pub fn type_text(&mut self, text: &str, now_ms: u64) -> bool {
        if self.torn || self.loading || text.is_empty() {
            return false;
        }
        let selection = self.buffer.selection();
        let start = selection
            .map(|(start, _)| start)
            .unwrap_or_else(|| self.buffer.cursor());
        let removed = selection
            .map(|(start, end)| end.saturating_sub(start))
            .unwrap_or(0);
        self.buffer.insert_str(text);
        self.on_user_edit_with_edit(
            now_ms,
            Some(crate::render::NoteEdit {
                start_char: start,
                removed_chars: removed,
                inserted_chars: text.chars().count(),
            }),
        );
        self.arm_save_timer(now_ms);
        self.reset_blink(now_ms);
        true
    }

    /// Link destination under a window-local pointer point.
    pub fn link_at(
        &self,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
        x: f64,
        y: f64,
    ) -> Option<String> {
        if self.torn {
            return None;
        }
        match crate::render::editor_hit_test(self, style, width, height, self.scroll_offset, x, y)?
        {
            crate::render::NoteHit::Link { destination, .. } => Some(destination),
            _ => None,
        }
    }

    /// Toggle one task-list marker with an undoable one-character raw edit.
    pub fn toggle_checkbox_at(&mut self, toggle_char: usize, now_ms: u64) -> bool {
        if self.torn {
            return false;
        }
        let chars: Vec<char> = self.buffer.text().chars().collect();
        let Some(current) = chars.get(toggle_char).copied() else {
            return false;
        };
        let replacement = match current {
            ' ' => "x",
            'x' | 'X' => " ",
            _ => return false,
        };
        let cursor = self.buffer.cursor();
        if self
            .buffer
            .splice(toggle_char, toggle_char + 1, replacement)
            .is_none()
        {
            return false;
        }
        let clamped = cursor.min(self.buffer.char_count());
        self.buffer.set_cursor(clamped);
        self.on_user_edit_with_edit(
            now_ms,
            Some(crate::render::NoteEdit {
                start_char: toggle_char,
                removed_chars: 1,
                inserted_chars: 1,
            }),
        );
        self.arm_save_timer(now_ms);
        self.reset_blink(now_ms);
        true
    }

    /// Place the caret at a window-local pointer point. Clicking an image block
    /// selects its markdown token.
    pub fn click_caret(
        &mut self,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
        x: f64,
        y: f64,
    ) -> bool {
        if self.torn {
            return false;
        }
        self.scroll_offset =
            crate::render::editor_clamp_scroll(self, style, width, height, self.scroll_offset);
        let Some(hit) =
            crate::render::editor_hit_test(self, style, width, height, self.scroll_offset, x, y)
        else {
            return false;
        };
        let index = match hit {
            crate::render::NoteHit::Caret(index)
            | crate::render::NoteHit::Link { caret: index, .. }
            | crate::render::NoteHit::Checkbox { caret: index, .. } => index,
            crate::render::NoteHit::Image { start, end } => {
                self.buffer.select_range(start, end);
                self.last_caret = self.buffer.cursor();
                self.focus_text();
                return true;
            }
        };
        self.buffer.set_cursor(index);
        self.buffer.clear_selection();
        self.last_caret = index;
        self.focus_text();
        true
    }

    /// Place the caret and open a pointer selection anchor. A second primary
    /// click on the same point selects the word under the pointer.
    pub fn begin_drag_select(
        &mut self,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
        x: f64,
        y: f64,
        now_ms: u64,
    ) -> bool {
        if self.torn {
            return false;
        }
        self.scroll_offset =
            crate::render::editor_clamp_scroll(self, style, width, height, self.scroll_offset);
        let Some(hit) =
            crate::render::editor_hit_test(self, style, width, height, self.scroll_offset, x, y)
        else {
            return false;
        };
        let double_click = self.last_click.is_some_and(|(at, last_x, last_y)| {
            now_ms >= at
                && now_ms - at <= DOUBLE_CLICK_MS
                && (x - last_x).abs() <= DOUBLE_CLICK_SLOP
                && (y - last_y).abs() <= DOUBLE_CLICK_SLOP
        });
        if let crate::render::NoteHit::Checkbox { toggle_char, .. } = hit {
            let toggled = self.toggle_checkbox_at(toggle_char, now_ms);
            self.last_click = None;
            self.drag_anchor = None;
            self.cancel_drag_scroll();
            self.focus_text();
            return toggled;
        }
        if double_click {
            self.last_click = None;
            self.drag_anchor = None;
            self.cancel_drag_scroll();
            match hit {
                crate::render::NoteHit::Caret(index)
                | crate::render::NoteHit::Link { caret: index, .. }
                | crate::render::NoteHit::Checkbox { caret: index, .. } => {
                    if let Some((start, end)) =
                        tinshell_ui::word_range_at(self.buffer.text(), index)
                    {
                        self.buffer.select_range(start, end);
                        self.last_caret = self.buffer.cursor();
                    } else {
                        self.buffer.set_cursor(index);
                        self.buffer.clear_selection();
                        self.last_caret = index;
                    }
                }
                crate::render::NoteHit::Image { start, end } => {
                    self.buffer.select_range(start, end);
                    self.last_caret = self.buffer.cursor();
                }
            }
            self.focus_text();
            return true;
        }
        self.last_click = Some((now_ms, x, y));
        self.drag_pointer = Some((x, y));
        self.drag_scroll_deadline = self.drag_scroll_due(style, width, height, now_ms);
        match hit {
            crate::render::NoteHit::Caret(index)
            | crate::render::NoteHit::Link { caret: index, .. }
            | crate::render::NoteHit::Checkbox { caret: index, .. } => {
                self.buffer.set_cursor(index);
                self.buffer.clear_selection();
                self.drag_anchor = Some(index);
                self.last_caret = index;
            }
            crate::render::NoteHit::Image { start, end } => {
                self.buffer.select_range(start, end);
                self.drag_anchor = Some(start);
                self.last_caret = self.buffer.cursor();
            }
        }
        self.focus_text();
        true
    }

    /// Extend the pointer selection from its anchor to the current point.
    pub fn drag_select_to(
        &mut self,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
        x: f64,
        y: f64,
        now_ms: u64,
    ) -> bool {
        if self.torn || self.drag_anchor.is_none() {
            return false;
        }
        self.last_click = None;
        self.drag_pointer = Some((x, y));
        self.scroll_drag_step(style, width, height, now_ms);
        let extended = self.extend_drag_selection(style, width, height, x, y);
        self.drag_scroll_deadline = self.drag_scroll_due(style, width, height, now_ms);
        extended
    }

    pub(super) fn extend_drag_selection(
        &mut self,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
        x: f64,
        y: f64,
    ) -> bool {
        let Some(anchor) = self.drag_anchor else {
            return false;
        };
        let Some(hit) =
            crate::render::editor_hit_test(self, style, width, height, self.scroll_offset, x, y)
        else {
            return false;
        };
        let index = match hit {
            crate::render::NoteHit::Caret(index)
            | crate::render::NoteHit::Link { caret: index, .. }
            | crate::render::NoteHit::Checkbox { caret: index, .. } => index,
            crate::render::NoteHit::Image { start, end } => {
                if anchor <= start {
                    end
                } else {
                    start
                }
            }
        };
        self.buffer.set_cursor(anchor);
        self.buffer.clear_selection();
        if index > anchor {
            for _ in anchor..index {
                if !self.buffer.move_right(true) {
                    break;
                }
            }
        } else {
            for _ in index..anchor {
                if !self.buffer.move_left(true) {
                    break;
                }
            }
        }
        self.last_caret = self.buffer.cursor();
        true
    }

    pub(super) fn drag_scroll_delta(
        &self,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
    ) -> Option<f64> {
        let (_, y) = self.drag_pointer?;
        let viewport = crate::render::notes_viewport(style, width, height);
        let overflow = if y < viewport.y {
            viewport.y - y
        } else if y >= viewport.bottom() {
            y - viewport.bottom()
        } else {
            return None;
        };
        let step = (overflow * 0.5).clamp(DRAG_SCROLL_MIN_STEP, DRAG_SCROLL_MAX_STEP);
        Some(if y < viewport.y { -step } else { step })
    }

    pub(super) fn scroll_drag_step(
        &mut self,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
        now_ms: u64,
    ) -> bool {
        let Some(delta) = self.drag_scroll_delta(style, width, height) else {
            return false;
        };
        let (content_height, viewport_height) =
            crate::render::editor_scroll_extent(self, style, width, height);
        self.scroll_by_at(delta, content_height, viewport_height, now_ms)
    }

    pub(super) fn drag_scroll_due(
        &self,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
        now_ms: u64,
    ) -> Option<u64> {
        let delta = self.drag_scroll_delta(style, width, height)?;
        let (content_height, viewport_height) =
            crate::render::editor_scroll_extent(self, style, width, height);
        let max = (content_height - viewport_height).max(0.0);
        let scroll = self.scroll_offset.clamp(0.0, max);
        let can_scroll = if delta < 0.0 {
            scroll > 0.0
        } else {
            scroll < max
        };
        can_scroll.then_some(now_ms.saturating_add(DRAG_SCROLL_FRAME_MS))
    }

    /// Next frame deadline while drag selection scrolls past an editor edge.
    pub fn drag_scroll_deadline(&self) -> Option<u64> {
        self.drag_scroll_deadline
    }

    /// Stop pending drag auto-scroll while keeping the selection anchor.
    pub fn cancel_drag_scroll(&mut self) {
        self.drag_pointer = None;
        self.drag_scroll_deadline = None;
    }

    /// Advance one drag-selection auto-scroll frame and extend the selection.
    pub fn advance_drag_scroll(
        &mut self,
        now_ms: u64,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
    ) -> bool {
        if self.torn {
            return false;
        }
        let Some(deadline) = self.drag_scroll_deadline else {
            return false;
        };
        if now_ms < deadline {
            return false;
        }
        self.drag_scroll_deadline = None;
        if self.drag_anchor.is_none() {
            self.drag_pointer = None;
            return false;
        }
        let changed = self.scroll_drag_step(style, width, height, now_ms);
        if changed && let Some((x, y)) = self.drag_pointer {
            self.extend_drag_selection(style, width, height, x, y);
        }
        self.drag_scroll_deadline = self.drag_scroll_due(style, width, height, now_ms);
        changed
    }

    pub fn end_drag_select(&mut self) -> bool {
        let was_dragging = self.drag_anchor.take().is_some();
        self.cancel_drag_scroll();
        was_dragging
    }

    pub fn is_dragging_text(&self) -> bool {
        self.drag_anchor.is_some()
    }

    /// Start a drag-out candidate when the pointer presses inside the current
    /// non-empty selection; returns the selected text for `text/plain`.
    pub fn begin_selection_drag(
        &mut self,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
        x: f64,
        y: f64,
        now_ms: u64,
    ) -> Option<String> {
        if self.torn {
            return None;
        }
        let (start, end) = self.buffer.selection()?;
        if end <= start {
            return None;
        }
        self.scroll_offset =
            crate::render::editor_clamp_scroll(self, style, width, height, self.scroll_offset);
        let hit =
            crate::render::editor_hit_test(self, style, width, height, self.scroll_offset, x, y)?;
        let inside = match hit {
            crate::render::NoteHit::Caret(index) => index >= start && index <= end,
            crate::render::NoteHit::Image {
                start: hit_start,
                end: hit_end,
            } => hit_start >= start && hit_end <= end,
            crate::render::NoteHit::Link { .. } | crate::render::NoteHit::Checkbox { .. } => {
                return None;
            }
        };
        if !inside {
            return None;
        }
        self.last_click = None;
        self.drag_anchor = None;
        self.cancel_drag_scroll();
        self.focus_text();
        self.reset_blink(now_ms);
        Some(self.buffer.selected_text().unwrap_or_default())
    }

    /// Place the caret at a drop point when it hits the editor; otherwise keep
    /// the existing caret.
    pub fn place_drop_caret(
        &mut self,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
        x: f64,
        y: f64,
    ) -> bool {
        if self.torn {
            return false;
        }
        self.scroll_offset =
            crate::render::editor_clamp_scroll(self, style, width, height, self.scroll_offset);
        let Some(hit) =
            crate::render::editor_hit_test(self, style, width, height, self.scroll_offset, x, y)
        else {
            return false;
        };
        let index = match hit {
            crate::render::NoteHit::Caret(index)
            | crate::render::NoteHit::Link { caret: index, .. }
            | crate::render::NoteHit::Checkbox { caret: index, .. } => index,
            crate::render::NoteHit::Image { end, .. } => end,
        };
        self.buffer.set_cursor(index);
        self.buffer.clear_selection();
        self.last_caret = index;
        self.focus_text();
        true
    }

    /// Handle one key press with the current wrapped view for vertical navigation.
    pub fn handle_key_in_view(
        &mut self,
        key: Key,
        modifiers: Modifiers,
        now_ms: u64,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
    ) -> NoteKeyAction {
        if self.torn || self.loading {
            return NoteKeyAction::Ignored;
        }
        let vertical = matches!(key, Key::Up | Key::Down)
            && !modifiers.ctrl
            && !modifiers.alt
            && !modifiers.super_key;
        if vertical {
            self.reset_blink(now_ms);
            let target =
                crate::render::editor_visual_caret_move(self, style, width, height, key == Key::Up);
            let Some(target) = target else {
                return NoteKeyAction::Ignored;
            };
            if self.buffer.move_cursor_to(target, modifiers.shift) {
                self.last_caret = self.buffer.cursor();
                NoteKeyAction::Handled
            } else {
                NoteKeyAction::Ignored
            }
        } else {
            self.handle_key(key, modifiers, now_ms)
        }
    }

    /// Handle one key press, applying note chords and buffer editing.
    pub fn handle_key(&mut self, key: Key, modifiers: Modifiers, now_ms: u64) -> NoteKeyAction {
        if self.torn || self.loading {
            return NoteKeyAction::Ignored;
        }
        if let Some(action) = self.handle_chord(&key, &modifiers, now_ms) {
            return action;
        }
        self.reset_blink(now_ms);
        let plain = !modifiers.ctrl && !modifiers.alt && !modifiers.super_key;
        if plain && key == Key::Tab {
            return self.handle_tab_indent(modifiers.shift, now_ms);
        }
        if plain && key == Key::Enter && self.smart_enter(now_ms) {
            return NoteKeyAction::Handled;
        }
        if plain && key == Key::Backspace && self.smart_backspace(now_ms) {
            return NoteKeyAction::Handled;
        }
        if plain && matches!(key, Key::Backspace | Key::Delete | Key::Left | Key::Right) {
            let note_path = PathBuf::from(&self.path);
            if self.handle_image_key(&note_path, key, modifiers.shift, now_ms) {
                return NoteKeyAction::Handled;
            }
        }
        let edits_text = text_edit_key(key, &modifiers, plain);
        let before_selection = self.buffer.selection();
        let before_cursor = self.buffer.cursor();
        let changed = self.buffer.handle_key(&key, &modifiers);
        if !changed {
            return NoteKeyAction::Ignored;
        }
        if edits_text {
            let edit = note_edit_for_key(
                key,
                &modifiers,
                plain,
                before_selection,
                before_cursor,
                self.buffer.cursor(),
            );
            self.on_user_edit_with_edit(now_ms, edit);
            self.arm_save_timer(now_ms);
        }
        NoteKeyAction::Handled
    }

    fn handle_chord(
        &mut self,
        key: &Key,
        modifiers: &Modifiers,
        now_ms: u64,
    ) -> Option<NoteKeyAction> {
        let Key::Character(ch) = key else {
            return None;
        };
        if !modifiers.ctrl {
            return None;
        }
        match ch {
            's' | 'S' => {
                if modifiers.shift {
                    return Some(NoteKeyAction::SaveAs);
                }
                self.save_named();
                Some(NoteKeyAction::Handled)
            }
            't' | 'T' if modifiers.shift => Some(NoteKeyAction::Reopen),
            'z' | 'Z' => {
                if modifiers.shift {
                    self.redo(now_ms);
                } else {
                    self.undo(now_ms);
                }
                Some(NoteKeyAction::Handled)
            }
            'y' | 'Y' => {
                self.redo(now_ms);
                Some(NoteKeyAction::Handled)
            }
            _ => None,
        }
    }

    pub(super) fn handle_image_key(
        &mut self,
        note_path: &Path,
        key: Key,
        shift: bool,
        now_ms: u64,
    ) -> bool {
        if matches!(key, Key::Backspace | Key::Delete)
            && let Some((start, end)) = self.buffer.selection()
            && images::image_for_selection(note_path, self.buffer.text(), (start, end)).is_some()
        {
            return self.delete_image_range(start, end, now_ms);
        }
        if !crate::render::editor_may_have_images(self) {
            return false;
        }
        let cursor = self.buffer.cursor();
        let Some((start, end)) =
            images::image_range_at_cursor(note_path, self.buffer.text(), cursor)
        else {
            return false;
        };
        match key {
            Key::Right if cursor == start => {
                let changed = self.buffer.move_cursor_to(end, shift);
                if changed {
                    self.last_caret = self.buffer.cursor();
                }
                changed
            }
            Key::Left if cursor == end => {
                let changed = self.buffer.move_cursor_to(start, shift);
                if changed {
                    self.last_caret = self.buffer.cursor();
                }
                changed
            }
            Key::Backspace if cursor == end && self.buffer.selection().is_none() => {
                self.delete_image_range(start, end, now_ms)
            }
            Key::Delete if cursor == start && self.buffer.selection().is_none() => {
                self.delete_image_range(start, end, now_ms)
            }
            _ => false,
        }
    }
}
