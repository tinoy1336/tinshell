//! Text editing, focus, autofill and context menus for promptd dialogs.
use super::*;

impl DialogState {
    pub fn toggle_eye(&mut self) {
        if !self.entry_visible || !self.eye_visible || self.validating || self.locked {
            return;
        }
        self.entry_masked = !self.entry_masked;
        self.entry.masked = self.entry_masked;
    }

    pub fn select_choice(&mut self, index: usize) {
        if self.kind != Some(DialogKind::Choice) {
            return;
        }
        if index < self.choice_options.len() {
            self.choice_selected = index;
        }
    }

    pub(super) fn active_edit_target(&mut self) -> Option<EditTarget> {
        if self.validating || self.locked {
            return None;
        }
        match self.focus {
            FocusTarget::Entry if self.entry_visible => Some(EditTarget::Entry),
            FocusTarget::FormField(index) if index < self.form_fields.len() => {
                Some(EditTarget::Field(index))
            }
            _ => None,
        }
    }

    pub(super) fn edit_text(&mut self, edit: impl FnOnce(&mut TextInput) -> bool) -> bool {
        let target = self.active_edit_target();
        match target {
            Some(EditTarget::Entry) => {
                let changed = edit(&mut self.entry);
                if changed {
                    self.entry_red_error = false;
                    self.selection = None;
                    if self.kind == Some(DialogKind::Ask) {
                        let text = self.entry.text().to_string();
                        self.path_autofill.on_input(&text);
                    }
                }
                changed
            }
            Some(EditTarget::Field(index)) => {
                let field = &mut self.form_fields[index];
                let changed = edit(&mut field.input);
                if changed {
                    field.selection = None;
                    if !field.masked {
                        let text = field.input.text().to_string();
                        field.autofill.on_input(&text);
                    }
                }
                changed
            }
            None => false,
        }
    }

    pub(super) fn edit_key(&mut self, key: &Key, modifiers: Modifiers) -> bool {
        let target = self.active_edit_target();
        match target {
            Some(EditTarget::Entry) => {
                let changed =
                    self.entry
                        .handle_key_with_clipboard(key, &modifiers, &mut *self.clipboard);
                if changed {
                    self.entry_red_error = false;
                    self.selection = None;
                    if self.kind == Some(DialogKind::Ask) {
                        let text = self.entry.text().to_string();
                        self.path_autofill.on_input(&text);
                    }
                }
                changed
            }
            Some(EditTarget::Field(index)) => {
                let field = &mut self.form_fields[index];
                let changed =
                    field
                        .input
                        .handle_key_with_clipboard(key, &modifiers, &mut *self.clipboard);
                if changed {
                    field.selection = None;
                    if !field.masked {
                        let text = field.input.text().to_string();
                        field.autofill.on_input(&text);
                    }
                }
                changed
            }
            None => false,
        }
    }

    pub fn insert_char(&mut self, ch: char) -> bool {
        self.edit_text(|input| {
            input.insert_char(ch);
            true
        })
    }

    pub fn backspace(&mut self) -> bool {
        self.edit_text(TextInput::backspace)
    }

    pub fn delete(&mut self) -> bool {
        self.edit_text(TextInput::delete)
    }

    pub fn move_left(&mut self) -> bool {
        self.edit_text(TextInput::move_left)
    }

    pub fn move_right(&mut self) -> bool {
        self.edit_text(TextInput::move_right)
    }

    pub fn move_home(&mut self) -> bool {
        self.edit_text(TextInput::move_home)
    }

    pub fn move_end(&mut self) -> bool {
        self.edit_text(TextInput::move_end)
    }

    pub(super) fn autofill_for_focus(&mut self) -> Option<AutofillFocus> {
        match self.focus {
            FocusTarget::Entry
                if self.entry_visible
                    && self.kind == Some(DialogKind::Ask)
                    && self.ask_mode() == Some(InputMode::Text) =>
            {
                Some(AutofillFocus::Entry)
            }
            FocusTarget::FormField(index) if index < self.form_fields.len() => {
                Some(AutofillFocus::Field(index))
            }
            _ => None,
        }
    }

    pub(super) fn apply_autofill_tab(&mut self, shift: bool) -> Option<()> {
        match self.autofill_for_focus()? {
            AutofillFocus::Entry => {
                let text = self.entry.text().to_string();
                let result = self.path_autofill.on_tab(&text, shift)?;
                let len = result.text.chars().count();
                self.entry.set_text(result.text);
                self.selection = Some((result.committed_len, len));
                Some(())
            }
            AutofillFocus::Field(index) => {
                let field = &mut self.form_fields[index];
                if field.masked {
                    return None;
                }
                let text = field.input.text().to_string();
                let result = field.autofill.on_tab(&text, shift)?;
                let len = result.text.chars().count();
                field.input.set_text(result.text);
                field.selection = Some((result.committed_len, len));
                Some(())
            }
        }
    }

    pub(super) fn apply_autofill_accept(&mut self) -> Option<()> {
        match self.autofill_for_focus()? {
            AutofillFocus::Entry => {
                let text = self.entry.text().to_string();
                let result = self.path_autofill.on_accept(&text)?;
                self.entry.set_text(result.text);
                self.selection = None;
                Some(())
            }
            AutofillFocus::Field(index) => {
                let field = &mut self.form_fields[index];
                if field.masked {
                    return None;
                }
                let text = field.input.text().to_string();
                let result = field.autofill.on_accept(&text)?;
                field.input.set_text(result.text);
                field.selection = None;
                Some(())
            }
        }
    }

    pub(super) fn move_form_focus(&mut self, shift: bool) {
        if self.kind != Some(DialogKind::Form) || self.form_fields.is_empty() {
            return;
        }
        let current = match self.focus {
            FocusTarget::FormField(index) => index,
            _ => 0,
        };
        let len = self.form_fields.len();
        let next = if shift {
            (current + len - 1) % len
        } else {
            (current + 1) % len
        };
        self.focus = FocusTarget::FormField(next);
    }

    /// Replace the clipboard transport for edit menu tests.
    pub fn set_clipboard(&mut self, clipboard: Box<dyn TextClipboard>) {
        self.clipboard = clipboard;
    }

    /// Current text input for a focus target, when editable.
    pub(super) fn focused_input(&self) -> Option<&TextInput> {
        if self.validating || self.locked {
            return None;
        }
        match self.focus {
            FocusTarget::Entry if self.entry_visible => Some(&self.entry),
            FocusTarget::FormField(index) => self.form_fields.get(index).map(|field| &field.input),
            _ => None,
        }
    }

    pub(super) fn focused_input_mut(&mut self) -> Option<&mut TextInput> {
        if self.validating || self.locked {
            return None;
        }
        match self.focus {
            FocusTarget::Entry if self.entry_visible => Some(&mut self.entry),
            FocusTarget::FormField(index) => self
                .form_fields
                .get_mut(index)
                .map(|field| &mut field.input),
            _ => None,
        }
    }

    /// Edit menu capabilities for the focused text input.
    pub fn context_menu_capabilities(&self, can_paste: bool) -> Option<TextEditCapabilities> {
        let input = self.focused_input()?;
        Some(TextEditCapabilities::from_text(
            input.selection().is_some(),
            input.char_count() > 0,
            true,
            can_paste,
        ))
    }

    /// Open the text edit context menu at a point for the focused entry.
    pub fn open_context_menu(&mut self, point: tinshell_draw::Point) -> bool {
        if !self.visible || self.validating || self.locked || self.finishing {
            return false;
        }
        let Some(input) = self.focused_input() else {
            return false;
        };
        if !matches!(self.focus, FocusTarget::Entry | FocusTarget::FormField(_)) {
            return false;
        }
        let has_selection = input.selection().is_some();
        let has_text = input.char_count() > 0;
        let can_paste = self.clipboard.read_text().is_some();
        let capabilities =
            TextEditCapabilities::from_text(has_selection, has_text, true, can_paste);
        self.context_menu = Some(TextEditMenuState::new(point, capabilities));
        true
    }

    pub fn close_context_menu(&mut self) {
        self.context_menu = None;
    }

    /// Apply one edit menu command to the focused input.
    pub fn apply_context_command(&mut self, command: TextEditCommand, _now_ms: u64) -> bool {
        let mut changed = false;
        match command {
            TextEditCommand::Copy => {
                if let Some(text) = self.focused_input().and_then(TextInput::selected_text) {
                    self.clipboard.write_text(&text);
                }
            }
            TextEditCommand::Cut => {
                if let Some(text) = self.focused_input().and_then(TextInput::selected_text) {
                    self.clipboard.write_text(&text);
                    changed = self.edit_text(TextInput::delete_selection);
                }
            }
            TextEditCommand::Paste => {
                if let Some(text) = self.clipboard.read_text()
                    && !text.is_empty()
                {
                    changed = self.edit_text(|input| {
                        input.insert_text(&text);
                        true
                    });
                }
            }
            TextEditCommand::Delete => {
                changed = self.edit_text(TextInput::delete_selection);
            }
            TextEditCommand::SelectAll => {
                if let Some(input) = self.focused_input_mut() {
                    let before = (input.cursor(), input.selection());
                    input.select_all();
                    changed = before != (input.cursor(), input.selection());
                }
            }
        }
        self.context_menu = None;
        changed
    }
}
