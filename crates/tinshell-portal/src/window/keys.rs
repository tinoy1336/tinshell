use super::*;

impl ChooserWindow {
    /// Route one key press through the dialog.
    pub fn handle_key(&mut self, key: Key, modifiers: Modifiers) -> KeyOutcome {
        if let Some(outcome) = self.handle_breadcrumb_popup_key(key, modifiers) {
            return outcome;
        }
        if self.modal.is_some() {
            return self.handle_modal_key(key);
        }
        if self.path_editing {
            return self.handle_path_edit_key(key, modifiers);
        }
        if key == Key::Escape {
            self.close();
            return KeyOutcome::Handled;
        }
        if modifiers.ctrl && !modifiers.alt && !modifiers.shift && self.handle_ctrl_shortcut(key) {
            return KeyOutcome::Handled;
        }
        if modifiers.alt && self.handle_alt_navigation(key) {
            return KeyOutcome::Handled;
        }
        if self.focus == Focus::Name && self.is_save() {
            let mut clipboard = tinshell_ui::SystemTextClipboard;
            let changed =
                self.name_input
                    .handle_key_with_clipboard(&key, &modifiers, &mut clipboard);
            if changed {
                self.follow_current_item();
            }
            self.caret_pulse.touch(self.now_ms);
            if key != Key::Enter {
                return KeyOutcome::Handled;
            }
        }
        if key == Key::Backspace && !modifiers.ctrl && !modifiers.alt {
            self.up();
            return KeyOutcome::Handled;
        }
        if key == Key::Enter {
            self.activate_on_enter();
            return KeyOutcome::Handled;
        }
        self.handle_list_navigation(key)
    }

    pub(super) fn handle_breadcrumb_popup_key(
        &mut self,
        key: Key,
        modifiers: Modifiers,
    ) -> Option<KeyOutcome> {
        if !self.breadcrumb_popup_interactive() {
            return None;
        }
        let layout = self.breadcrumb_popup_layout()?;
        let mut hover = self.hover_breadcrumb_row;
        let outcome = if let Some(menu) = self.breadcrumb_popup.as_mut() {
            route_breadcrumb_popup_key(key, modifiers, menu, &layout, &mut hover)
        } else {
            tinshell_ui::path_navigator::BreadcrumbPopupKeyOutcome::None
        };
        self.hover_breadcrumb_row = hover;
        match outcome {
            tinshell_ui::path_navigator::BreadcrumbPopupKeyOutcome::Close => {
                self.close_breadcrumb_popup();
                Some(KeyOutcome::Handled)
            }
            tinshell_ui::path_navigator::BreadcrumbPopupKeyOutcome::Activate(index) => {
                let target = self
                    .breadcrumb_popup
                    .as_ref()
                    .and_then(|menu| menu.entries.get(index))
                    .map(|entry| entry.path.clone());
                self.close_breadcrumb_popup();
                if let Some(target) = target {
                    self.navigate(&target, true);
                }
                Some(KeyOutcome::Handled)
            }
            tinshell_ui::path_navigator::BreadcrumbPopupKeyOutcome::None => {
                if matches!(key, Key::Up | Key::Down) {
                    Some(KeyOutcome::Handled)
                } else {
                    None
                }
            }
        }
    }

    pub(super) fn handle_modal_key(&mut self, key: Key) -> KeyOutcome {
        match key {
            Key::Escape => {
                self.modal_cancel();
                KeyOutcome::Handled
            }
            Key::Enter => {
                self.modal_ok();
                KeyOutcome::Handled
            }
            _ => KeyOutcome::Ignored,
        }
    }

    pub(super) fn handle_path_edit_key(&mut self, key: Key, modifiers: Modifiers) -> KeyOutcome {
        match key {
            Key::Enter => {
                let text = self.path_input.text().to_string();
                if self.commit_typed_path(&text) {
                    self.end_path_edit();
                }
                self.caret_pulse.touch(self.now_ms);
                KeyOutcome::Handled
            }
            Key::Escape => {
                self.end_path_edit();
                KeyOutcome::Handled
            }
            Key::Tab => KeyOutcome::Handled,
            other => {
                let mut clipboard = tinshell_ui::SystemTextClipboard;
                let changed =
                    self.path_input
                        .handle_key_with_clipboard(&other, &modifiers, &mut clipboard);
                self.caret_pulse.touch(self.now_ms);
                if changed || modifiers.ctrl {
                    KeyOutcome::Handled
                } else {
                    KeyOutcome::Ignored
                }
            }
        }
    }

    pub(super) fn handle_ctrl_shortcut(&mut self, key: Key) -> bool {
        match key {
            Key::Character('l') => {
                self.begin_path_edit();
                true
            }
            Key::Character('h') => {
                self.toggle_hidden();
                true
            }
            Key::Character('r') => {
                self.reload_now();
                true
            }
            Key::Character('a') if self.multi_select() && self.focus != Focus::Name => {
                self.select_all();
                true
            }
            _ => false,
        }
    }

    pub(super) fn handle_alt_navigation(&mut self, key: Key) -> bool {
        match key {
            Key::Up => {
                self.up();
                true
            }
            Key::Left => {
                self.back();
                true
            }
            Key::Right => {
                self.forward();
                true
            }
            _ => false,
        }
    }

    pub(super) fn activate_on_enter(&mut self) {
        if self.focus == Focus::Name && self.is_save() {
            self.try_accept();
            return;
        }
        let rows = self.visible_entries();
        let Some(path) = &self.cursor else {
            let _ = self.try_accept();
            return;
        };
        match rows.iter().position(|entry| &entry.path == path) {
            Some(index) => self.activate_row(index),
            None => {
                let _ = self.try_accept();
            }
        }
    }

    pub(super) fn handle_list_navigation(&mut self, key: Key) -> KeyOutcome {
        let rows = self.visible_entries();
        if rows.is_empty() {
            return KeyOutcome::Ignored;
        }
        let current = self
            .cursor
            .as_ref()
            .and_then(|path| rows.iter().position(|entry| &entry.path == path));
        let last = rows.len() - 1;
        let next = match key {
            Key::Up => current.map(|index| index.saturating_sub(1)).unwrap_or(0),
            Key::Down => current.map(|index| (index + 1).min(last)).unwrap_or(0),
            Key::Home => 0,
            Key::End => last,
            Key::PageUp => current.map(|index| index.saturating_sub(10)).unwrap_or(0),
            Key::PageDown => current.map(|index| (index + 10).min(last)).unwrap_or(last),
            _ => return KeyOutcome::Ignored,
        };
        self.set_cursor_index(&rows, next);
        KeyOutcome::Handled
    }
}
