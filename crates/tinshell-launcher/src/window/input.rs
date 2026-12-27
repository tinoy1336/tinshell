use super::*;

impl LauncherWindow {
    /// Update hover targets for a pointer position.
    pub fn pointer_move(
        &mut self,
        point: tinshell_draw::Point,
        width: f64,
        height: f64,
        store: &ConfigStore,
    ) {
        self.hovered_row = None;
        self.hovered_prime = None;
        self.hovered_emoji = None;
        let layout = self.layout(width, height, store);
        for slot in &layout.rows {
            for (entry_index, rect) in &slot.emoji_cells {
                if point_in(*rect, point) {
                    self.hovered_emoji = Some(*entry_index);
                    return;
                }
            }
            if let Some(prime) = slot.prime_rect
                && point_in(prime, point)
            {
                self.hovered_prime = Some(slot.index);
                self.hovered_row = Some(slot.index);
                return;
            }
            if point_in(slot.rect, point) {
                self.hovered_row = Some(slot.index);
                return;
            }
        }
    }

    pub fn pointer_leave(&mut self) {
        self.hovered_row = None;
        self.hovered_prime = None;
        self.hovered_emoji = None;
        self.text_dragging = false;
    }

    /// Press inside the entry to place the caret and anchor a drag selection.
    pub fn pointer_press_text(
        &mut self,
        point: tinshell_draw::Point,
        width: f64,
        height: f64,
        store: &ConfigStore,
    ) -> bool {
        let layout = self.layout(width, height, store);
        if !point_in(layout.entry_row, point) {
            return false;
        }
        self.selection_start = None;
        self.selection_end = None;
        crate::v1_render::entry_press_at_x(self, &layout, point.x);
        self.text_dragging = true;
        true
    }

    /// Extend an active entry drag selection to pointer position.
    pub fn pointer_drag_text(
        &mut self,
        point: tinshell_draw::Point,
        width: f64,
        height: f64,
        store: &ConfigStore,
    ) -> bool {
        if !self.text_dragging {
            return false;
        }
        let layout = self.layout(width, height, store);
        crate::v1_render::entry_drag_to_x(self, &layout, point.x);
        true
    }

    /// End an active entry drag selection.
    pub fn pointer_release_text(&mut self) -> bool {
        let was_dragging = self.text_dragging;
        self.text_dragging = false;
        was_dragging
    }

    pub fn activate_selected(&mut self, ctx: &SourceContext<'_>) -> Activation {
        let index = self.selected;
        let count = self.results.len();
        if let Some(activation) = self.activate_index(index, ctx) {
            return activation;
        }
        Activation {
            action: self
                .results
                .get(index)
                .map(|row| row.action.clone())
                .unwrap_or(RowAction::Refuse),
            hide: !self.visible,
            selected: index,
            count,
            ran: false,
        }
    }

    pub fn activate_selected_with(
        &mut self,
        pick_prime: bool,
        ctx: &SourceContext<'_>,
    ) -> Activation {
        let Some(row) = self.results.get(self.selected).cloned() else {
            return Activation {
                action: RowAction::Refuse,
                hide: false,
                selected: self.selected,
                count: self.results.len(),
                ran: false,
            };
        };
        let action = if pick_prime {
            row.run_prime.as_deref().cloned()
        } else {
            row.run_stack.as_deref().cloned()
        };
        let Some(action) = action else {
            return self.activate_selected(ctx);
        };
        let selected = self.selected;
        let count = self.results.len();
        if matches!(
            action,
            RowAction::Launch { .. } | RowAction::Open(_) | RowAction::Spawn(_)
        ) {
            if let Some(query) = self.activation_query(&row, ctx) {
                self.record_activation_history(&query);
            }
            self.hide();
        }
        let activation = Activation {
            action,
            hide: true,
            selected,
            count,
            ran: true,
        };
        self.last_activation = Some(activation.clone());
        activation
    }

    pub(super) fn emoji_active_entry(&self) -> Option<String> {
        let index = self.emoji_row_index()?;
        self.results[index]
            .emoji_entries
            .get(self.emoji_selected)
            .map(|entry| entry.glyph.clone())
    }

    /// Shift+Enter on the active grid: buffer one glyph and stay open.
    pub fn emoji_append_pending(&mut self, store: &ConfigStore) -> bool {
        let Some(glyph) = self.emoji_active_entry() else {
            return false;
        };
        self.pending_glyphs.push(glyph.clone());
        self.pending_records.push(glyph);
        self.retarget_height(store);
        true
    }

    pub(super) fn emoji_pick_selected(&mut self) -> bool {
        let Some(glyph) = self.emoji_active_entry() else {
            return false;
        };
        self.pending_records.push(glyph.clone());
        self.pending_insertion = Some(glyph);
        self.hide();
        true
    }

    pub(super) fn emoji_commit_pending(&mut self) -> bool {
        if self.pending_glyphs.is_empty() {
            return false;
        }
        let glyphs = self.pending_glyphs.join("");
        self.pending_glyphs.clear();
        self.pending_insertion = Some(glyphs);
        self.hide();
        true
    }

    /// Plain Enter or plain click on the emoji grid.
    pub fn emoji_confirm(&mut self) -> bool {
        if !self.pending_glyphs.is_empty() {
            self.emoji_commit_pending()
        } else {
            self.emoji_pick_selected()
        }
    }

    pub(super) fn handle_tab(&mut self, shift: bool, ctx: &SourceContext<'_>) -> bool {
        self.autofill.set_home(std::path::PathBuf::from(&ctx.home));
        if let Some(result) = self
            .autofill
            .on_tab_with(self.input.text(), shift, &path_extract)
        {
            self.input.set_text(&result.text);
            self.selection_start = Some(result.committed_len);
            self.selection_end = Some(result.text.chars().count());
            let batch = self.combiner.query_did_change(&result.text, ctx);
            self.apply_batch(batch, ctx.config);
            return true;
        }
        false
    }

    /// Apply a clipboard editing shortcut to the entry.
    pub fn handle_clipboard_key(
        &mut self,
        key: Key,
        modifiers: Modifiers,
        ctx: &SourceContext<'_>,
        clipboard: &mut dyn tinshell_ui::TextClipboard,
    ) -> KeyOutcome {
        if !self.visible || self.emoji_grid_active() {
            return KeyOutcome::Unhandled;
        }
        if self
            .input
            .handle_key_with_clipboard(&key, &modifiers, clipboard)
        {
            self.selection_start = None;
            self.selection_end = None;
            let text = self.input.text().to_string();
            self.autofill.on_input(&text);
            let batch = self.combiner.query_did_change(&text, ctx);
            self.apply_batch(batch, ctx.config);
            KeyOutcome::Handled
        } else {
            KeyOutcome::Unhandled
        }
    }

    /// Dispatch one key event.
    pub fn handle_key(
        &mut self,
        key: Key,
        modifiers: Modifiers,
        ctx: &SourceContext<'_>,
    ) -> KeyOutcome {
        if !self.visible {
            return KeyOutcome::Unhandled;
        }
        if modifiers.ctrl {
            self.ctrl_held = true;
        }
        if modifiers.shift {
            self.shift_held = true;
        }
        match key {
            Key::Escape => {
                self.hide();
                KeyOutcome::Hide
            }
            Key::Enter => self.handle_enter_key(modifiers, ctx),
            Key::Tab => {
                if modifiers.shift {
                    if self.handle_tab(true, ctx) {
                        return KeyOutcome::Handled;
                    }
                    self.move_selection(-1, ctx.config);
                } else if self.handle_tab(false, ctx) {
                    return KeyOutcome::Handled;
                } else {
                    self.move_selection(1, ctx.config);
                }
                KeyOutcome::Handled
            }
            Key::Down => {
                if self.emoji_grid_active() {
                    self.move_emoji_selection(config::emoji_columns(ctx.config) as i32, ctx.config);
                } else {
                    self.move_selection(1, ctx.config);
                }
                KeyOutcome::Handled
            }
            Key::Up => {
                if self.emoji_grid_active() {
                    self.move_emoji_selection(
                        -(config::emoji_columns(ctx.config) as i32),
                        ctx.config,
                    );
                } else {
                    self.move_selection(-1, ctx.config);
                }
                KeyOutcome::Handled
            }
            Key::Left => {
                if self.emoji_grid_active() {
                    self.move_emoji_selection(-1, ctx.config);
                    KeyOutcome::Handled
                } else {
                    self.autofill.reset();
                    self.selection_start = None;
                    self.selection_end = None;
                    self.input.handle_key(&key, &modifiers);
                    KeyOutcome::Handled
                }
            }
            Key::Right => {
                if self.emoji_grid_active() {
                    self.move_emoji_selection(1, ctx.config);
                    KeyOutcome::Handled
                } else if let Some(query) = self
                    .results
                    .get(self.selected)
                    .and_then(|row| self.recent_query_for_row(row, ctx))
                {
                    self.set_query(&query, ctx);
                    KeyOutcome::Handled
                } else {
                    self.autofill.set_home(std::path::PathBuf::from(&ctx.home));
                    if let Some(result) = self
                        .autofill
                        .on_accept_with(self.input.text(), &path_extract)
                    {
                        self.input.set_text(&result.text);
                        self.selection_start = None;
                        self.selection_end = None;
                        KeyOutcome::Handled
                    } else {
                        self.selection_start = None;
                        self.selection_end = None;
                        self.input.handle_key(&key, &modifiers);
                        KeyOutcome::Handled
                    }
                }
            }
            other => {
                if self.input.handle_key(&other, &modifiers) {
                    self.selection_start = None;
                    self.selection_end = None;
                    let text = self.input.text().to_string();
                    self.autofill.on_input(&text);
                    let batch = self.combiner.query_did_change(&text, ctx);
                    self.apply_batch(batch, ctx.config);
                    KeyOutcome::Handled
                } else {
                    KeyOutcome::Unhandled
                }
            }
        }
    }

    pub(super) fn handle_enter_key(
        &mut self,
        modifiers: Modifiers,
        ctx: &SourceContext<'_>,
    ) -> KeyOutcome {
        if modifiers.ctrl {
            let activation = self.activate_selected_with(true, ctx);
            KeyOutcome::Activate(activation)
        } else if modifiers.shift {
            if self.emoji_grid_active() {
                self.emoji_append_pending(ctx.config);
                KeyOutcome::Handled
            } else {
                let activation = self.activate_selected_with(false, ctx);
                KeyOutcome::Activate(activation)
            }
        } else if self.results.is_empty()
            || matches!(
                self.results.get(self.selected).map(|row| &row.action),
                Some(RowAction::Refuse | RowAction::Preview | RowAction::SetQuery(_))
            )
        {
            KeyOutcome::Handled
        } else {
            let activation = self.activate_selected(ctx);
            if activation.hide || matches!(activation.action, RowAction::CommitQuery(_)) {
                KeyOutcome::Activate(activation)
            } else {
                KeyOutcome::Handled
            }
        }
    }

    /// Apply one click at a logical point. Returns an activation when the click
    /// lands on a row that activates.
    pub fn click(
        &mut self,
        point: tinshell_draw::Point,
        shift: bool,
        width: f64,
        height: f64,
        ctx: &SourceContext<'_>,
    ) -> Option<Activation> {
        let layout = self.layout(width, height, ctx.config);
        let sx = layout.card.width / (layout.card.width + 12.0);
        let sy = layout.card.height / (layout.card.height + 12.0);
        let content = Rect::new(
            layout.card.x + 6.0 * sx,
            layout.card.y + 6.0 * sy,
            layout.card.width * sx,
            layout.card.height * sy,
        );
        if !point_in(content, point) {
            self.hide();
            return None;
        }
        if point_in(layout.entry_row, point) {
            self.selection_start = None;
            self.selection_end = None;
            crate::v1_render::entry_press_at_x(self, &layout, point.x);
            return None;
        }
        for slot in &layout.rows {
            for (entry_index, rect) in &slot.emoji_cells {
                if point_in(*rect, point) {
                    self.emoji_selected = *entry_index;
                    if shift {
                        self.emoji_append_pending(ctx.config);
                        return None;
                    }
                    self.emoji_confirm();
                    return None;
                }
            }
            if let Some(prime) = slot.prime_rect
                && point_in(prime, point)
            {
                self.selected = slot.index;
                return Some(self.activate_selected_with(true, ctx));
            }
            if point_in(slot.rect, point) {
                let now = std::time::Instant::now();
                if let Some((index, at)) = self.last_click
                    && index == slot.index
                    && now.duration_since(at) < CLICK_DEBOUNCE
                {
                    self.last_click = Some((index, now));
                    return None;
                }
                self.last_click = Some((slot.index, now));
                self.selected = slot.index;
                return self.activate_index(slot.index, ctx);
            }
        }
        None
    }

    pub fn reset_click_count(&mut self) {
        self.last_click = None;
    }

    pub fn handle_scroll(
        &mut self,
        point: tinshell_draw::Point,
        dy: f64,
        unit: ScrollUnit,
        width: f64,
        height: f64,
        store: &ConfigStore,
    ) -> bool {
        let layout = self.layout(width, height, store);
        for slot in &layout.rows {
            if let Some(grid) = slot.grid_rect
                && point_in(grid, point)
            {
                return self.apply_emoji_scroll(unit, dy, store);
            }
        }
        if point_in(layout.list, point) {
            return self.apply_list_scroll(unit, dy, store);
        }
        false
    }

    /// Cancel kinetic scrolling on both launcher surfaces.
    pub fn cancel_flicks(&mut self) {
        self.flick_list.cancel();
        self.flick_list_px = 0.0;
        self.flick_emoji.cancel();
        self.flick_emoji_px = 0.0;
    }

    /// Feed one touchpad sample into the list or emoji grid under `point`.
    #[allow(clippy::too_many_arguments)]
    pub fn touchpad_scroll(
        &mut self,
        point: tinshell_draw::Point,
        dx: f64,
        dy: f64,
        source: tinshell_ui::scroll::ScrollSource,
        stop: bool,
        timestamp_ms: u64,
        width: f64,
        height: f64,
        store: &ConfigStore,
    ) -> bool {
        let layout = self.layout(width, height, store);
        let on_emoji = layout
            .rows
            .iter()
            .any(|slot| slot.grid_rect.is_some_and(|grid| point_in(grid, point)));
        if on_emoji {
            self.flick_emoji.input(dx, dy, source, stop, timestamp_ms);
            if dy != 0.0 || dx != 0.0 {
                self.flick_emoji_px += dy;
                self.apply_emoji_pixel_scroll(store);
            }
            return true;
        }
        if point_in(layout.list, point) {
            self.flick_list.input(dx, dy, source, stop, timestamp_ms);
            if dy != 0.0 || dx != 0.0 {
                self.flick_list_px += dy;
                self.apply_list_pixel_scroll(store);
            }
            return true;
        }
        false
    }

    pub(super) fn apply_list_pixel_scroll(&mut self, store: &ConfigStore) -> bool {
        let pitch = self.list_pitch(store).max(1.0);
        let steps = (self.flick_list_px / pitch).trunc() as i32;
        if steps == 0 || self.results.is_empty() {
            return false;
        }
        self.flick_list_px -= steps as f64 * pitch;
        self.selected = step_selection(self.selected, steps, self.results.len());
        self.follow_selection_animated(store);
        true
    }

    pub(super) fn apply_emoji_pixel_scroll(&mut self, store: &ConfigStore) -> bool {
        let pitch = EMOJI_ROW_PITCH.max(1.0);
        let steps = (self.flick_emoji_px / pitch).trunc() as i32;
        if steps == 0 {
            return false;
        }
        self.flick_emoji_px -= steps as f64 * pitch;
        let rows = self.emoji_grid_rows_for(store);
        let visible = config::emoji_visible_rows(store);
        let next = clamp_offset(self.emoji_scroll_row as f64 + steps as f64, rows, visible);
        if next as usize == self.emoji_scroll_row {
            return false;
        }
        self.emoji_scroll_row = next as usize;
        true
    }

    /// Advance kinetic glides on both launcher surfaces.
    pub fn advance_flicks(&mut self, now_ms: u64, store: &ConfigStore) -> bool {
        let mut changed = false;
        if self.flick_list.is_active() {
            let mut residual = self.flick_list_px;
            let _ = self.flick_list.advance(now_ms as f64, |_dx, dy| {
                residual += dy;
                (0.0, dy)
            });
            self.flick_list_px = residual;
            changed |= self.apply_list_pixel_scroll(store);
        }
        if self.flick_emoji.is_active() {
            let mut residual = self.flick_emoji_px;
            let _ = self.flick_emoji.advance(now_ms as f64, |_dx, dy| {
                residual += dy;
                (0.0, dy)
            });
            self.flick_emoji_px = residual;
            changed |= self.apply_emoji_pixel_scroll(store);
        }
        changed
    }
}
