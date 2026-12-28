use super::*;

impl BrowserWindow {
    /// Control click: run internal controls and report app-level ones.
    pub fn click_control(
        &mut self,
        control: BrowserControl,
        hub: &ListingHub,
        preview_store: &mut PreviewStore,
    ) -> ControlOutcome {
        match control {
            BrowserControl::Back => {
                self.back(hub);
                ControlOutcome::Handled
            }
            BrowserControl::Forward => {
                self.forward(hub);
                ControlOutcome::Handled
            }
            BrowserControl::Up => {
                self.up(hub);
                ControlOutcome::Handled
            }
            BrowserControl::Reload => {
                self.reload(hub);
                ControlOutcome::Handled
            }
            BrowserControl::Preview => {
                self.toggle_preview(preview_store);
                ControlOutcome::Handled
            }
            BrowserControl::Hidden => ControlOutcome::ToggleHidden,
            BrowserControl::NewFolder => ControlOutcome::NewFolderPrompt,
            BrowserControl::NewWindow => ControlOutcome::NewWindow(self.path.clone()),
        }
    }

    /// Window-level key release handling for the armed confirmation action.
    pub fn handle_key_release(&mut self, key: Key, hub: &ListingHub) -> BrowserKeyOutcome {
        if self.pending_confirmation.is_some() {
            if key == Key::Enter {
                let action = self
                    .pending_confirmation
                    .as_mut()
                    .and_then(|pending| pending.popup.take_pressed());
                match action {
                    Some(ConfirmAction::Confirm) => {
                        if let Err(error) = self.confirm_pending_confirmation(hub) {
                            self.set_error(Some(error));
                        }
                    }
                    Some(ConfirmAction::Cancel) => self.cancel_pending_confirmation(),
                    None => {}
                }
            }
            return BrowserKeyOutcome::Handled;
        }
        BrowserKeyOutcome::None
    }

    /// Window-level key handling: path edit keys, list keys and shortcuts.
    pub fn handle_key(
        &mut self,
        key: Key,
        modifiers: Modifiers,
        hub: &ListingHub,
    ) -> BrowserKeyOutcome {
        self.cancel_flicks();
        if self.pending_confirmation.is_some() {
            return self.handle_confirmation_key(key);
        }
        if self.status_rename.is_some() {
            return self.handle_status_rename_key(key, modifiers, hub);
        }
        if self.path_bar.is_editing() {
            return self.handle_path_edit_key(key, modifiers, hub);
        }
        if self.breadcrumb_menu.is_some()
            && let Some(outcome) = self.handle_breadcrumb_menu_key(key, modifiers, hub)
        {
            return outcome;
        }
        if let Some(outcome) = self.handle_shortcut_key(key, modifiers, hub) {
            return outcome;
        }
        if modifiers.shift
            && !modifiers.ctrl
            && !modifiers.alt
            && !modifiers.super_key
            && self.handle_shift_selection_key(key)
        {
            return BrowserKeyOutcome::Handled;
        }
        if modifiers.ctrl || modifiers.alt || modifiers.super_key {
            return BrowserKeyOutcome::None;
        }
        self.handle_plain_key(key, hub)
    }

    pub(super) fn handle_confirmation_key(&mut self, key: Key) -> BrowserKeyOutcome {
        match key {
            Key::Escape => {
                self.cancel_pending_confirmation();
            }
            Key::Tab | Key::Left | Key::Right => {
                if let Some(pending) = self.pending_confirmation.as_mut() {
                    pending.popup.set_pressed(None);
                    pending.popup.toggle_focus();
                }
            }
            Key::Enter => {
                if let Some(pending) = self.pending_confirmation.as_mut() {
                    let action = pending.popup.focus;
                    pending.popup.set_pressed(Some(action));
                }
            }
            _ => {
                if let Some(pending) = self.pending_confirmation.as_mut() {
                    pending.popup.set_pressed(None);
                }
            }
        }
        BrowserKeyOutcome::Handled
    }

    pub(super) fn handle_breadcrumb_menu_key(
        &mut self,
        key: Key,
        modifiers: Modifiers,
        hub: &ListingHub,
    ) -> Option<BrowserKeyOutcome> {
        let layout = crate::render::compute_layout(self).breadcrumb_menu?;
        let mut hover = self.hover_breadcrumb_menu_row;
        let outcome = if let Some(menu) = self.breadcrumb_menu.as_mut() {
            tinshell_ui::path_navigator::route_breadcrumb_popup_key(
                key, modifiers, menu, &layout, &mut hover,
            )
        } else {
            tinshell_ui::path_navigator::BreadcrumbPopupKeyOutcome::None
        };
        self.hover_breadcrumb_menu_row = hover;
        match outcome {
            tinshell_ui::path_navigator::BreadcrumbPopupKeyOutcome::Close => {
                self.close_breadcrumb_menu();
                Some(BrowserKeyOutcome::Handled)
            }
            tinshell_ui::path_navigator::BreadcrumbPopupKeyOutcome::Activate(index) => {
                let target = self
                    .breadcrumb_menu
                    .as_ref()
                    .and_then(|menu| menu.entries.get(index))
                    .map(|entry| entry.path.clone());
                if let Some(target) = target {
                    self.navigate_segment(&target, hub);
                    return Some(BrowserKeyOutcome::Handled);
                }
                None
            }
            tinshell_ui::path_navigator::BreadcrumbPopupKeyOutcome::None => {
                if matches!(key, Key::Up | Key::Down) {
                    Some(BrowserKeyOutcome::Handled)
                } else {
                    None
                }
            }
        }
    }

    pub(super) fn handle_shortcut_key(
        &mut self,
        key: Key,
        modifiers: Modifiers,
        hub: &ListingHub,
    ) -> Option<BrowserKeyOutcome> {
        if modifiers.ctrl
            && let Some(outcome) = self.handle_ctrl_shortcut(key, modifiers, hub)
        {
            return Some(outcome);
        }
        if modifiers.alt
            && let Some(outcome) = self.handle_alt_shortcut(key, hub)
        {
            return Some(outcome);
        }
        if modifiers.ctrl || modifiers.alt {
            return None;
        }
        match key {
            Key::Backspace => {
                self.up(hub);
                Some(BrowserKeyOutcome::Handled)
            }
            Key::Delete => Some(BrowserKeyOutcome::TrashSelected),
            _ => None,
        }
    }

    fn handle_ctrl_shortcut(
        &mut self,
        key: Key,
        modifiers: Modifiers,
        hub: &ListingHub,
    ) -> Option<BrowserKeyOutcome> {
        if modifiers.shift && matches!(key, Key::Character('N')) {
            return Some(BrowserKeyOutcome::NewWindow(self.path.clone()));
        }
        if !modifiers.shift && key == Key::Character('n') {
            return Some(BrowserKeyOutcome::NewFolderPrompt);
        }
        if modifiers.shift && key == Key::Character('n') {
            return Some(BrowserKeyOutcome::NewWindow(self.path.clone()));
        }
        if key == Key::Character('h') {
            return Some(BrowserKeyOutcome::ToggleHidden);
        }
        if key == Key::Character('r') {
            self.reload(hub);
            return Some(BrowserKeyOutcome::Handled);
        }
        if !modifiers.alt && !modifiers.shift && key == Key::Character('c') {
            return Some(BrowserKeyOutcome::CopySelected);
        }
        if !modifiers.alt && !modifiers.shift && key == Key::Character('v') {
            return Some(BrowserKeyOutcome::PasteClipboard);
        }
        if !modifiers.alt && key == Key::Character('a') {
            self.select_all();
            return Some(BrowserKeyOutcome::Handled);
        }
        if key == Key::Character('l') {
            self.begin_status_path_edit();
            return Some(BrowserKeyOutcome::Handled);
        }
        None
    }

    fn begin_status_path_edit(&mut self) {
        self.status_rename = None;
        self.rename_autofill.reset();
        self.path_autofill
            .set_home(std::path::PathBuf::from(&self.home));
        self.path_autofill.reset();
        self.path_bar.begin_edit();
        self.caret_pulse.touch(self.now_ms);
    }

    fn handle_alt_shortcut(&mut self, key: Key, hub: &ListingHub) -> Option<BrowserKeyOutcome> {
        match key {
            Key::Left => self.back(hub),
            Key::Right => self.forward(hub),
            Key::Up => self.up(hub),
            _ => return None,
        }
        Some(BrowserKeyOutcome::Handled)
    }

    pub(super) fn handle_shift_selection_key(&mut self, key: Key) -> bool {
        match key {
            Key::Down => self.step_selection_extend(1),
            Key::Up => self.step_selection_extend(-1),
            Key::Home => {
                self.extend_selection_to(0);
                true
            }
            Key::End if !self.rows.is_empty() => {
                self.extend_selection_to(self.rows.len() - 1);
                true
            }
            Key::PageDown => {
                let step = (self.viewport_height() / ROW_HEIGHT).floor().max(1.0) as isize;
                self.step_selection_extend(step)
            }
            Key::PageUp => {
                let step = (self.viewport_height() / ROW_HEIGHT).floor().max(1.0) as isize;
                self.step_selection_extend(-step)
            }
            _ => false,
        }
    }

    pub(super) fn handle_plain_key(&mut self, key: Key, hub: &ListingHub) -> BrowserKeyOutcome {
        match key {
            Key::Down => {
                self.step_selection(1);
                BrowserKeyOutcome::Handled
            }
            Key::Up => {
                self.step_selection(-1);
                BrowserKeyOutcome::Handled
            }
            Key::Home => {
                self.select(Some(0));
                BrowserKeyOutcome::Handled
            }
            Key::End => {
                if let Some(last) = self.rows.len().checked_sub(1) {
                    self.select(Some(last));
                }
                BrowserKeyOutcome::Handled
            }
            Key::PageDown => {
                let step = (self.viewport_height() / ROW_HEIGHT).floor().max(1.0) as isize;
                self.step_selection(step);
                BrowserKeyOutcome::Handled
            }
            Key::PageUp => {
                let step = (self.viewport_height() / ROW_HEIGHT).floor().max(1.0) as isize;
                self.step_selection(-step);
                BrowserKeyOutcome::Handled
            }
            Key::Enter => match self.open_selected(hub) {
                Some(action) => BrowserKeyOutcome::Open(action),
                None => BrowserKeyOutcome::Handled,
            },
            Key::Escape => BrowserKeyOutcome::None,
            _ => BrowserKeyOutcome::None,
        }
    }

    pub(super) fn apply_autofill(input: &mut TextInput, result: AutofillResult) {
        let len = result.text.chars().count();
        let committed = result.committed_len.min(len);
        input.set_text(result.text);
        if committed < len {
            input.set_selection(committed, len);
        } else {
            input.clear_selection();
            input.set_cursor(len);
        }
    }

    pub(super) fn handle_path_edit_key(
        &mut self,
        key: Key,
        modifiers: Modifiers,
        hub: &ListingHub,
    ) -> BrowserKeyOutcome {
        if modifiers.alt || modifiers.super_key {
            return BrowserKeyOutcome::None;
        }
        if modifiers.ctrl
            && !matches!(
                key,
                Key::Character('a' | 'A' | 'c' | 'C' | 'x' | 'X' | 'v' | 'V')
                    | Key::Backspace
                    | Key::Delete
                    | Key::Left
                    | Key::Right
            )
        {
            return BrowserKeyOutcome::None;
        }
        if key == Key::Tab && !modifiers.ctrl {
            let text = self.path_bar.input().text().to_string();
            if let Some(result) = self.path_autofill.on_tab(&text, modifiers.shift) {
                Self::apply_autofill(self.path_bar.input_mut(), result);
                return BrowserKeyOutcome::Handled;
            }
            return BrowserKeyOutcome::None;
        }
        if key == Key::Right && !modifiers.ctrl && !modifiers.shift {
            let text = self.path_bar.input().text().to_string();
            if let Some(result) = self.path_autofill.on_accept(&text) {
                Self::apply_autofill(self.path_bar.input_mut(), result);
                return BrowserKeyOutcome::Handled;
            }
            self.path_autofill.reset();
        }
        match key {
            Key::Enter => {
                let text = self.path_bar.input().text().to_string();
                if self.commit_typed_path(&text, hub) {
                    self.path_bar.end_edit();
                    self.path_autofill.reset();
                }
                BrowserKeyOutcome::Handled
            }
            Key::Escape => {
                self.path_bar.end_edit();
                self.path_autofill.reset();
                BrowserKeyOutcome::Handled
            }
            other => {
                let mut clipboard = tinshell_ui::SystemTextClipboard;
                let handled = self.path_bar.input_mut().handle_key_with_clipboard(
                    &other,
                    &modifiers,
                    &mut clipboard,
                );
                if handled {
                    self.caret_pulse.touch(self.now_ms);
                    let text = self.path_bar.input().text().to_string();
                    if matches!(
                        other,
                        Key::Left | Key::Right | Key::Up | Key::Down | Key::Home | Key::End
                    ) {
                        self.path_autofill.reset();
                    } else {
                        self.path_autofill.on_input(&text);
                    }
                }
                BrowserKeyOutcome::Handled
            }
        }
    }

    /// Handle a click on the path bar tail, entering edit mode.
    pub fn click_path_tail(&mut self) {
        self.hover_segment = None;
        self.status_rename = None;
        self.rename_autofill.reset();
        self.path_autofill
            .set_home(std::path::PathBuf::from(&self.home));
        self.path_autofill.reset();
        self.path_bar.begin_edit();
        self.caret_pulse.touch(self.now_ms);
    }

    /// Navigate from a path bar segment target.
    pub fn navigate_segment(&mut self, target: &str, hub: &ListingHub) {
        self.navigate(target, hub);
    }

    /// The previewed entry when the preview's open action fires, checked
    /// against the path the pane holds.
    pub fn preview_open_target(&self, path: &str) -> Option<DirEntry> {
        self.preview.open_target(path)
    }

    /// Run the preview's open action for `path`, navigating directly or
    /// returning a launch action.
    pub fn preview_open_action(&mut self, path: &str, hub: &ListingHub) -> Option<RowAction> {
        let entry = self.preview_open_target(path)?;
        let action = row_action(&entry);
        if let RowAction::Navigate(target) = &action {
            self.navigate(target, hub);
            return None;
        }
        Some(action)
    }
}
