//! Context-menu commands, drops, key handling and save-as prompts.

use super::*;

impl NotesApp {
    /// Apply one edit context-menu command to an open note.
    pub fn invoke_context_command(
        &mut self,
        path: &str,
        command: TextEditCommand,
        now_ms: u64,
    ) -> bool {
        let Some(index) = self.window_index(path) else {
            return false;
        };
        if self.windows[index].editor.is_loading() {
            return false;
        }
        let mut changed = false;
        let mut handled = false;
        match command {
            TextEditCommand::Cut => {
                if let Some(image) = self.windows[index].editor.selected_image_for_copy() {
                    let _ = self.image_clipboard.write_image(&image);
                    changed = self.windows[index].editor.delete_selection(now_ms);
                    handled = changed;
                } else if let Some(text) = self.windows[index].editor.cut_selection(now_ms) {
                    self.clipboard.write_text(&text);
                    changed = true;
                    handled = true;
                }
            }
            TextEditCommand::Copy => {
                if let Some(image) = self.windows[index].editor.selected_image_for_copy() {
                    let _ = self.image_clipboard.write_image(&image);
                    handled = true;
                } else if let Some(text) = self.windows[index].editor.selected_text() {
                    self.clipboard.write_text(&text);
                    handled = true;
                }
            }
            TextEditCommand::Paste => {
                let file_images = self.image_clipboard.read_file_images();
                for image in &file_images {
                    changed = self.windows[index].editor.paste_image(image, now_ms) || changed;
                }
                handled = changed;
                if !handled {
                    if let Some(text) = self.clipboard.read_text() {
                        changed = self.windows[index].editor.paste_text(&text, now_ms);
                        handled = changed;
                    } else if let Some(image) = self.image_clipboard.read_image() {
                        changed = self.windows[index].editor.paste_image(&image, now_ms);
                        handled = changed;
                    }
                }
            }
            TextEditCommand::Delete => {
                changed = self.windows[index].editor.delete_selection(now_ms);
                handled = changed;
            }
            TextEditCommand::SelectAll => {
                self.windows[index].editor.select_all_text();
                handled = true;
            }
        }
        self.windows[index].editor.close_context_menu();
        if changed {
            let title = self.windows[index].editor.title().to_string();
            if self.windows[index].frame.title() != title {
                self.windows[index].frame.set_title(title.clone());
                self.session.update_title(path, &title);
            }
            self.reveal_caret(path);
        }
        handled
    }

    pub(super) fn handle_note_drop(
        &mut self,
        path: &str,
        x: f64,
        y: f64,
        paths: &[String],
    ) -> bool {
        if self
            .editor_for(path)
            .is_some_and(|editor| editor.is_loading())
        {
            return false;
        }
        let items = match prepare_note_drop(path, paths) {
            Ok(items) => items,
            Err(error) => {
                eprintln!("tinshell-notes: drop rejected: {error}");
                return false;
            }
        };
        let Some(index) = self.window_index(path) else {
            return false;
        };
        if self.windows[index].editor.is_torn() {
            return false;
        }
        let (width, height) = self.window_dimensions(path);
        let style = crate::style::NotesStyle::from_store(&self.config);
        if self.windows[index].editor.context_menu().is_some() {
            self.windows[index].editor.close_context_menu();
        }
        let _ = self.windows[index]
            .editor
            .place_drop_caret(&style, width, height, x, y);
        let mut changed = false;
        for item in items {
            let inserted = match item {
                NoteDropItem::Image(image) => {
                    self.windows[index].editor.paste_image(&image, self.now)
                }
                NoteDropItem::Link { label, destination } => {
                    let markdown = format!("[{label}]({destination})");
                    self.windows[index].editor.paste_text(&markdown, self.now)
                }
            };
            changed = inserted || changed;
        }
        if changed {
            let title = self.windows[index].editor.title().to_string();
            if self.windows[index].frame.title() != title {
                self.windows[index].frame.set_title(title.clone());
                self.session.update_title(path, &title);
            }
            self.reveal_caret(path);
        }
        changed
    }

    pub(super) fn reveal_caret(&mut self, path: &str) {
        let (width, height) = self.window_dimensions(path);
        let style = crate::style::NotesStyle::from_store(&self.config);
        if let Some(window) = self
            .windows
            .iter_mut()
            .find(|window| window.path == path && !window.editor.is_torn())
        {
            window.editor.reveal_caret(&style, width, height);
        }
    }

    pub(super) fn window_dimensions(&self, path: &str) -> (f64, f64) {
        self.windows
            .iter()
            .find(|window| window.path == path && !window.editor.is_torn())
            .map(|window| (window.width, window.height))
            .unwrap_or_else(|| config::window_size(&self.config))
    }

    pub(super) fn menu_command_at(
        &self,
        path: &str,
        x: f64,
        y: f64,
    ) -> Option<(TextEditCommand, bool)> {
        let window = self.windows.iter().find(|window| window.path == path)?;
        let style = crate::style::NotesStyle::from_store(&self.config);
        let (width, height) = self.window_dimensions(path);
        let menu = window.editor.context_menu_layout(&style, width, height)?;
        let row = menu.row_at(tinshell_draw::Point::new(x, y))?;
        Some((
            row,
            menu.command_at(tinshell_draw::Point::new(x, y)) == Some(row),
        ))
    }

    pub(super) fn menu_contains(&self, path: &str, x: f64, y: f64) -> bool {
        let Some(window) = self.windows.iter().find(|window| window.path == path) else {
            return false;
        };
        let style = crate::style::NotesStyle::from_store(&self.config);
        let (width, height) = self.window_dimensions(path);
        window
            .editor
            .context_menu_layout(&style, width, height)
            .is_some_and(|menu| menu.contains(tinshell_draw::Point::new(x, y)))
    }

    pub(super) fn context_menu_key(
        &mut self,
        path: &str,
        key: Key,
        now_ms: u64,
    ) -> Option<NoteKeyAction> {
        let has_menu = self
            .editor_for(path)
            .is_some_and(|editor| editor.context_menu().is_some());
        if !has_menu {
            return None;
        }
        match key {
            Key::Escape => {
                self.editor_for_mut(path)?.close_context_menu();
                Some(NoteKeyAction::Handled)
            }
            Key::Up | Key::Down => {
                let style = crate::style::NotesStyle::from_store(&self.config);
                let (width, height) = self.window_dimensions(path);
                let editor = self.editor_for_mut(path)?;
                let layout = editor.context_menu_layout(&style, width, height)?;
                let enabled: Vec<TextEditCommand> = layout
                    .rows
                    .iter()
                    .filter(|row| row.enabled)
                    .filter_map(|row| match row.kind {
                        tinshell_ui::TextEditRowKind::Command(command) => Some(command),
                        tinshell_ui::TextEditRowKind::Separator => None,
                    })
                    .collect();
                if enabled.is_empty() {
                    return Some(NoteKeyAction::Handled);
                }
                let current = editor
                    .context_menu()
                    .and_then(|state| state.hovered)
                    .and_then(|hovered| enabled.iter().position(|item| *item == hovered));
                let next = match (key, current) {
                    (Key::Down, Some(index)) => (index + 1) % enabled.len(),
                    (Key::Down, None) => 0,
                    (Key::Up, Some(index)) => (index + enabled.len() - 1) % enabled.len(),
                    (Key::Up, None) => enabled.len() - 1,
                    _ => 0,
                };
                if let Some(state) = editor.context_menu_mut() {
                    state.hovered = Some(enabled[next]);
                }
                Some(NoteKeyAction::Handled)
            }
            Key::Enter => {
                let command = self
                    .editor_for(path)
                    .and_then(|editor| editor.context_menu())
                    .and_then(|state| state.hovered);
                if let Some(command) = command {
                    self.invoke_context_command(path, command, now_ms);
                } else {
                    self.editor_for_mut(path)?.close_context_menu();
                }
                Some(NoteKeyAction::Handled)
            }
            _ => {
                self.editor_for_mut(path)?.close_context_menu();
                None
            }
        }
    }

    /// Route one key press into an open note and run its chord actions.
    pub fn handle_note_key(
        &mut self,
        path: &str,
        key: Key,
        modifiers: Modifiers,
        now_ms: u64,
    ) -> NoteKeyAction {
        if self
            .editor_for(path)
            .is_some_and(|editor| editor.is_loading())
        {
            return NoteKeyAction::Ignored;
        }
        if let Some(action) = self.context_menu_key(path, key, now_ms) {
            return action;
        }
        if modifiers.ctrl
            && !modifiers.alt
            && !modifiers.super_key
            && let Key::Character(ch) = key
        {
            match ch.to_ascii_lowercase() {
                'c' => {
                    self.invoke_context_command(path, TextEditCommand::Copy, now_ms);
                    return NoteKeyAction::Handled;
                }
                'x' => {
                    self.invoke_context_command(path, TextEditCommand::Cut, now_ms);
                    return NoteKeyAction::Handled;
                }
                'v' => {
                    self.invoke_context_command(path, TextEditCommand::Paste, now_ms);
                    return NoteKeyAction::Handled;
                }
                _ => {}
            }
        }
        let Some(index) = self.window_index(path) else {
            return NoteKeyAction::Ignored;
        };
        let (width, height) = self.window_dimensions(path);
        let style = crate::style::NotesStyle::from_store(&self.config);
        let action = self.windows[index]
            .editor
            .handle_key_in_view(key, modifiers, now_ms, &style, width, height);
        let title = self.windows[index].editor.title().to_string();
        if self.windows[index].frame.title() != title {
            self.windows[index].frame.set_title(title.clone());
            self.session.update_title(path, &title);
        }
        if action != NoteKeyAction::Ignored {
            self.reveal_caret(path);
        }
        match action {
            NoteKeyAction::SaveAs => {
                self.start_save_as(path, now_ms);
            }
            NoteKeyAction::Reopen => {
                self.reopen_last_closed(now_ms);
            }
            _ => {}
        }
        action
    }

    /// Insert committed multi-character text into one note.
    pub fn type_note_text(&mut self, path: &str, text: &str, now_ms: u64) -> bool {
        let Some(index) = self.window_index(path) else {
            return false;
        };
        if self.windows[index].editor.is_loading() {
            return false;
        }
        let Some(index) = self.window_index(path) else {
            return false;
        };
        let changed = self.windows[index].editor.type_text(text, now_ms);
        if !changed {
            return false;
        }
        let title = self.windows[index].editor.title().to_string();
        if self.windows[index].frame.title() != title {
            self.windows[index].frame.set_title(title.clone());
            self.session.update_title(path, &title);
        }
        self.reveal_caret(path);
        true
    }

    /// Run the save-as prompt for one open note synchronously.
    pub fn save_as_for(&mut self, path: &str, now_ms: u64) -> SaveAsOutcome {
        let Some(index) = self.window_index(path) else {
            return SaveAsOutcome::Skipped;
        };
        self.windows[index].editor.save_as_with(
            &mut self.state,
            &self.config,
            self.prompter.as_mut(),
            now_ms,
        )
    }

    /// Start the save-as prompt off the event loop and apply any ready answer.
    pub fn start_save_as(&mut self, path: &str, now_ms: u64) -> bool {
        let Some(index) = self.window_index(path) else {
            return false;
        };
        let Some(token) = self.windows[index].editor.begin_save_as() else {
            return false;
        };
        let prompt = self.windows[index].editor.save_as_prompt(&self.config);
        let receiver = self.prompter.ask_input_async(&prompt);
        self.save_as_inflight.push(SaveAsInflight {
            path: path.to_string(),
            token,
            receiver,
        });
        self.process_save_as(now_ms);
        true
    }

    /// Drain completed save-as prompts and apply their answers.
    pub fn process_save_as(&mut self, now_ms: u64) {
        if self.save_as_inflight.is_empty() {
            return;
        }
        let mut pending = Vec::new();
        let mut ready = Vec::new();
        for entry in self.save_as_inflight.drain(..) {
            match entry.receiver.try_recv() {
                Ok(answer) => ready.push((entry.path, entry.token, answer)),
                Err(TryRecvError::Empty) => pending.push(entry),
                Err(TryRecvError::Disconnected) => ready.push((entry.path, entry.token, None)),
            }
        }
        self.save_as_inflight = pending;
        for (path, token, answer) in ready {
            self.finish_save_as(&path, token, answer, now_ms);
        }
    }

    pub(super) fn finish_save_as(
        &mut self,
        path: &str,
        token: u64,
        answer: Option<String>,
        _now_ms: u64,
    ) {
        let Some(index) = self.window_index(path) else {
            return;
        };
        let outcome =
            self.windows[index]
                .editor
                .apply_save_as(&mut self.state, &self.config, token, answer);
        if let SaveAsOutcome::Saved(target) = outcome {
            self.prompter.notify_saved(&target);
        }
    }

    /// Flush pending edits and settle history when a note loses focus.
    pub fn focus_lost(&mut self, path: &str, now_ms: u64) {
        let Some(index) = self.window_index(path) else {
            return;
        };
        let before = self.windows[index].editor.title().to_string();
        self.windows[index]
            .editor
            .focus_lost(now_ms, &mut self.state, &self.config);
        if self.windows[index].editor.title() != before {
            let title = self.windows[index].editor.title().to_string();
            self.windows[index].frame.set_title(title);
        }
    }
}
