use super::*;

impl BrowserWindow {
    /// Begin inline renaming of the selected entry in the status bar.
    pub fn begin_status_rename(&mut self) -> bool {
        if self.error.is_some() {
            return false;
        }
        let Some(entry) = self.selected().cloned() else {
            return false;
        };
        let mut input = TextInput::with_text(entry.display_name);
        input.select_all();
        self.rename_autofill
            .set_base_dir(Some(std::path::PathBuf::from(&self.path)));
        self.rename_autofill.reset();
        self.status_rename = Some(StatusRename {
            target_path: entry.path,
            input,
        });
        self.caret_pulse.touch(self.now_ms);
        true
    }

    pub fn cancel_status_rename(&mut self) {
        self.status_rename = None;
        self.rename_autofill.reset();
    }

    /// Leave path-edit mode and restore breadcrumbs.
    pub fn blur_path_edit(&mut self) {
        if self.path_bar.is_editing() {
            self.path_bar.end_edit();
        }
        self.path_autofill.reset();
    }

    pub fn reset_path_autofill(&mut self) {
        self.path_autofill.reset();
    }

    pub fn reset_rename_autofill(&mut self) {
        self.rename_autofill.reset();
    }

    /// Cancel inline status rename on blur.
    pub fn blur_status_rename(&mut self) {
        if self.status_rename.is_some() {
            self.cancel_status_rename();
        }
    }

    /// Blur every active text input and restore listing keyboard focus.
    pub fn blur_text_inputs(&mut self) {
        self.blur_path_edit();
        self.blur_status_rename();
        self.clear_confirmation_glow();
    }

    /// Clear confirmation hover and armed key-press glow without closing it.
    pub fn clear_confirmation_glow(&mut self) {
        if let Some(pending) = self.pending_confirmation.as_mut() {
            pending.popup.clear_transient();
        }
    }

    /// Commit the status-bar rename through the existing rename path. Invalid
    /// or conflicting names keep the entry unchanged and surface the error.
    pub fn commit_status_rename(&mut self, hub: &ListingHub) -> bool {
        let Some(rename) = self.status_rename.take() else {
            return false;
        };
        self.rename_autofill.reset();
        if self.selected().map(|entry| entry.path.as_str()) != Some(rename.target_path.as_str()) {
            return false;
        }
        let name = rename.input.text().to_string();
        match self.rename_selected(&name, hub) {
            Ok(()) => true,
            Err(error) => {
                self.set_error(Some(error));
                false
            }
        }
    }

    pub(super) fn handle_status_rename_key(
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
            let text = self
                .status_rename
                .as_ref()
                .map(|rename| rename.input.text().to_string())
                .unwrap_or_default();
            if let Some(result) = self.rename_autofill.on_tab(&text, modifiers.shift) {
                if let Some(rename) = self.status_rename.as_mut() {
                    Self::apply_autofill(&mut rename.input, result);
                }
                return BrowserKeyOutcome::Handled;
            }
            return BrowserKeyOutcome::None;
        }
        if key == Key::Right && !modifiers.ctrl && !modifiers.shift {
            let text = self
                .status_rename
                .as_ref()
                .map(|rename| rename.input.text().to_string())
                .unwrap_or_default();
            if let Some(result) = self.rename_autofill.on_accept(&text) {
                if let Some(rename) = self.status_rename.as_mut() {
                    Self::apply_autofill(&mut rename.input, result);
                }
                return BrowserKeyOutcome::Handled;
            }
            self.rename_autofill.reset();
        }
        match key {
            Key::Enter => {
                self.commit_status_rename(hub);
                BrowserKeyOutcome::Handled
            }
            Key::Escape => {
                self.cancel_status_rename();
                BrowserKeyOutcome::Handled
            }
            other => {
                let mut clipboard = tinshell_ui::SystemTextClipboard;
                let mut handled = false;
                if let Some(rename) = self.status_rename.as_mut() {
                    handled =
                        rename
                            .input
                            .handle_key_with_clipboard(&other, &modifiers, &mut clipboard);
                }
                if handled {
                    self.caret_pulse.touch(self.now_ms);
                    let text = self
                        .status_rename
                        .as_ref()
                        .map(|rename| rename.input.text().to_string())
                        .unwrap_or_default();
                    if matches!(
                        other,
                        Key::Left | Key::Right | Key::Up | Key::Down | Key::Home | Key::End
                    ) {
                        self.rename_autofill.reset();
                    } else {
                        self.rename_autofill.on_input(&text);
                    }
                }
                BrowserKeyOutcome::Handled
            }
        }
    }

    pub fn empty_text(&self) -> &'static str {
        if self.error.is_some() {
            "cannot read this folder"
        } else {
            "empty folder"
        }
    }

    pub fn update_status(&mut self) {
        self.status.set_text(self.status_text());
    }

    /// Create a directory in the current directory.
    pub fn mkdir(&mut self, name: &str, hub: &ListingHub) -> Result<(), String> {
        let clean = clean_name(name);
        if clean.is_empty() {
            return Err("invalid name".to_string());
        }
        let target = crate::fs::join(&self.path, &clean);
        mkdir_path(&target)?;
        self.reload(hub);
        Ok(())
    }

    /// Rename the selected entry; collisions open a confirmation popup.
    pub fn rename_selected(&mut self, new_name: &str, hub: &ListingHub) -> Result<(), String> {
        let Some(selected) = self.selected().cloned() else {
            return Err("nothing selected".to_string());
        };
        if let Some(target_path) = rename_target_conflict(&selected.path, new_name)? {
            let clean = new_name.trim().to_string();
            let body = format!(
                "\"{}\" already exists, overwrite it with \"{}\"",
                clean, selected.display_name
            );
            self.confirm_fade = Some(PopupFade::opening(self.now_ms));
            self.closing_confirmation = None;
            self.confirm_frost_cache.borrow_mut().take();
            self.pending_confirmation = Some(PendingConfirmation {
                popup: ConfirmPopup::new("file already exists", Some(body)),
                kind: PendingConfirmationKind::RenameOverwrite {
                    source_path: selected.path,
                    new_name: clean,
                    target_path,
                },
            });
            return Ok(());
        }
        rename_path(&selected.path, new_name)?;
        self.reload(hub);
        Ok(())
    }

    /// Open the in-window trash confirmation for every selected entry.
    pub fn request_trash_selected(&mut self, use_trash: bool) -> Result<(), String> {
        let selected: Vec<DirEntry> = self.selected_entries().into_iter().cloned().collect();
        if selected.is_empty() {
            return Err("nothing selected".to_string());
        }
        let label = |entry: &DirEntry| {
            if entry.is_dir {
                format!("{}/", entry.display_name)
            } else {
                entry.display_name.clone()
            }
        };
        let (title, body) = if selected.len() == 1 {
            (
                if use_trash {
                    "move to trash".to_string()
                } else {
                    "delete permanently".to_string()
                },
                label(&selected[0]),
            )
        } else {
            let count = selected.len();
            let title = if use_trash {
                format!("move {count} items to trash")
            } else {
                format!("delete {count} items permanently")
            };
            let mut names: Vec<String> = selected.iter().take(3).map(label).collect();
            if count > names.len() {
                names.push(format!("and {} more", count - names.len()));
            }
            (title, names.join(", "))
        };
        self.confirm_fade = Some(PopupFade::opening(self.now_ms));
        self.closing_confirmation = None;
        self.confirm_frost_cache.borrow_mut().take();
        self.pending_confirmation = Some(PendingConfirmation {
            popup: ConfirmPopup::new(title, Some(body)),
            kind: PendingConfirmationKind::Trash {
                paths: selected.into_iter().map(|entry| entry.path).collect(),
                use_trash,
            },
        });
        Ok(())
    }

    /// Remove the active confirmation so its retained visual copy can fade
    /// out without keeping hit regions or keyboard focus active.
    pub(super) fn take_pending_confirmation_for_fade(&mut self) -> Option<PendingConfirmationKind> {
        let layout = crate::render::compute_layout(self).confirm_popup;
        let Some(mut pending) = self.pending_confirmation.take() else {
            self.confirm_fade = None;
            return None;
        };
        pending.popup.clear_transient();
        if let Some(layout) = layout {
            self.closing_confirmation = Some(ClosingConfirmation {
                popup: pending.popup,
                layout,
                fade: PopupFade::closing(self.now_ms),
            });
        }
        self.confirm_fade = None;
        Some(pending.kind)
    }

    pub fn cancel_pending_confirmation(&mut self) {
        let _ = self.take_pending_confirmation_for_fade();
    }

    pub fn confirm_pending_confirmation(&mut self, hub: &ListingHub) -> Result<(), String> {
        let Some(kind) = self.take_pending_confirmation_for_fade() else {
            return Ok(());
        };
        self.apply_pending_confirmation(kind, hub)
    }

    pub(super) fn apply_pending_confirmation(
        &mut self,
        kind: PendingConfirmationKind,
        hub: &ListingHub,
    ) -> Result<(), String> {
        let pending = PendingConfirmation {
            popup: ConfirmPopup::new("", None),
            kind,
        };
        match pending.kind {
            PendingConfirmationKind::Trash { paths, use_trash } => {
                self.remove_entries(&paths, use_trash, hub)
            }
            PendingConfirmationKind::RenameOverwrite {
                source_path,
                new_name,
                target_path,
            } => {
                if crate::fs::rename_target_conflict(&source_path, &new_name)?.is_some() {
                    rename_path_overwrite(&source_path, &new_name)?;
                } else {
                    rename_path(&source_path, &new_name)?;
                }
                let _ = target_path;
                self.reload(hub);
                Ok(())
            }
            PendingConfirmationKind::PasteOverwrite {
                sources,
                dest_dir,
                conflicts,
            } => self.perform_paste(&sources, &dest_dir, &conflicts, hub),
            PendingConfirmationKind::DropOverwrite {
                sources,
                dest_dir,
                conflicts,
                action,
            } => self.perform_drop(&sources, &dest_dir, &conflicts, action, hub),
        }
    }

    /// Copy the selected entries to the app clipboard.
    pub fn copy_selected(&mut self) -> Result<Vec<String>, String> {
        let paths: Vec<String> = self
            .selected_entries()
            .into_iter()
            .map(|entry| entry.path.clone())
            .collect();
        if paths.is_empty() {
            return Err("nothing selected".to_string());
        }
        self.error = None;
        if self.footer_flash.kind() == Some(tinshell_ui::FooterMessageKind::Error) {
            self.footer_flash.clear();
        }
        self.update_status();
        Ok(paths)
    }

    /// Paste copied paths into this window's directory. Existing top-level
    /// names open the shared confirmation instead of overwriting silently.
    pub fn paste_from_clipboard(
        &mut self,
        sources: &[String],
        hub: &ListingHub,
    ) -> Result<(), String> {
        if sources.is_empty() {
            return Err("nothing to paste".to_string());
        }
        let mut conflicts = Vec::new();
        let mut names = Vec::new();
        for source in sources {
            if std::fs::symlink_metadata(source).is_err() {
                return Err(format!(
                    "cannot paste: {} no longer exists",
                    basename(source)
                ));
            }
            let name = basename(source);
            let target = crate::fs::join(&self.path, &name);
            if target == *source {
                return Err(format!("cannot copy \"{name}\" onto itself"));
            }
            let prefix = if source.ends_with('/') {
                source.clone()
            } else {
                format!("{source}/")
            };
            if target.starts_with(&prefix) {
                return Err(format!("cannot copy \"{name}\" into itself"));
            }
            if std::fs::symlink_metadata(&target).is_ok() {
                conflicts.push(target);
                names.push(name);
            }
        }
        if conflicts.is_empty() {
            return self.perform_paste(sources, &self.path.clone(), &[], hub);
        }
        let body = if names.len() == 1 {
            format!("\"{}\" already exists, overwrite it", names[0])
        } else {
            format!(
                "{} items already exist ({}), overwrite them",
                names.len(),
                names.join(", ")
            )
        };
        self.confirm_fade = Some(PopupFade::opening(self.now_ms));
        self.closing_confirmation = None;
        self.confirm_frost_cache.borrow_mut().take();
        self.pending_confirmation = Some(PendingConfirmation {
            popup: ConfirmPopup::new("file already exists", Some(body)),
            kind: PendingConfirmationKind::PasteOverwrite {
                sources: sources.to_vec(),
                dest_dir: self.path.clone(),
                conflicts,
            },
        });
        Ok(())
    }

    pub(super) fn perform_paste(
        &mut self,
        sources: &[String],
        dest_dir: &str,
        conflicts: &[String],
        hub: &ListingHub,
    ) -> Result<(), String> {
        let mut first_target = None;
        for source in sources {
            let target = crate::fs::join(dest_dir, &basename(source));
            let overwrite = conflicts.iter().any(|conflict| conflict == &target);
            copy_path(source, &target, overwrite)?;
            first_target.get_or_insert(target);
        }
        self.pending_reveal = first_target;
        self.set_error(None);
        self.reload(hub);
        Ok(())
    }

    /// Drop source paths into `dest_dir`, refusing self/descendant moves and
    /// guarding name collisions with the shared confirmation popup.
    pub fn drop_paths(
        &mut self,
        sources: &[String],
        dest_dir: &str,
        action: DropAction,
        hub: &ListingHub,
    ) -> Result<(), String> {
        if sources.is_empty() {
            return Err("nothing to drop".to_string());
        }
        if !std::path::Path::new(dest_dir).is_dir() {
            return Err(format!("not a directory: {dest_dir}"));
        }
        let mut conflicts = Vec::new();
        let mut names = Vec::new();
        for source in sources {
            if std::fs::symlink_metadata(source).is_err() {
                return Err(format!(
                    "cannot drop: {} no longer exists",
                    basename(source)
                ));
            }
            let name = basename(source);
            let target = crate::fs::join(dest_dir, &name);
            if target == *source {
                return Err(format!("cannot drop \"{name}\" onto itself"));
            }
            let prefix = if source.ends_with('/') {
                source.clone()
            } else {
                format!("{source}/")
            };
            if target.starts_with(&prefix) {
                return Err(format!("cannot drop \"{name}\" into itself"));
            }
            if std::fs::symlink_metadata(&target).is_ok() {
                conflicts.push(target);
                names.push(name);
            }
        }
        if conflicts.is_empty() {
            return self.perform_drop(sources, dest_dir, &[], action, hub);
        }
        let body = if names.len() == 1 {
            format!("\"{}\" already exists, overwrite it", names[0])
        } else {
            format!(
                "{} items already exist ({}), overwrite them",
                names.len(),
                names.join(", ")
            )
        };
        self.confirm_fade = Some(PopupFade::opening(self.now_ms));
        self.closing_confirmation = None;
        self.confirm_frost_cache.borrow_mut().take();
        self.pending_confirmation = Some(PendingConfirmation {
            popup: ConfirmPopup::new("file already exists", Some(body)),
            kind: PendingConfirmationKind::DropOverwrite {
                sources: sources.to_vec(),
                dest_dir: dest_dir.to_string(),
                conflicts,
                action,
            },
        });
        Ok(())
    }

    pub(super) fn perform_drop(
        &mut self,
        sources: &[String],
        dest_dir: &str,
        conflicts: &[String],
        action: DropAction,
        hub: &ListingHub,
    ) -> Result<(), String> {
        let mut first_target = None;
        for source in sources {
            let target = crate::fs::join(dest_dir, &basename(source));
            let overwrite = conflicts.iter().any(|conflict| conflict == &target);
            match action {
                DropAction::Move => crate::fs::move_path(source, &target, overwrite)?,
                DropAction::Copy => copy_path(source, &target, overwrite)?,
            }
            first_target.get_or_insert(target);
        }
        self.pending_reveal = first_target;
        self.drag_ghost = None;
        self.set_error(None);
        self.reload(hub);
        Ok(())
    }

    /// Move or delete one path and reload on success.
    pub fn remove_entry(
        &mut self,
        path: &str,
        use_trash: bool,
        hub: &ListingHub,
    ) -> Result<(), String> {
        self.remove_entries(&[path.to_string()], use_trash, hub)
    }

    /// Move or delete every path that still exists, reloading once afterwards.
    pub fn remove_entries(
        &mut self,
        paths: &[String],
        use_trash: bool,
        hub: &ListingHub,
    ) -> Result<(), String> {
        if paths.is_empty() {
            return Err("nothing selected".to_string());
        }
        let mut removed = 0usize;
        let mut errors = Vec::new();
        for path in paths {
            if std::fs::symlink_metadata(path).is_err() {
                continue;
            }
            let result = if use_trash {
                trash_path(path, &self.data_home)
            } else {
                delete_path(path)
            };
            match result {
                Ok(()) => removed += 1,
                Err(error) => errors.push(error),
            }
        }
        if removed > 0 || errors.is_empty() {
            self.reload(hub);
        }
        if errors.is_empty() {
            self.set_error(None);
            return Ok(());
        }
        let error = if errors.len() == 1 {
            errors.remove(0)
        } else {
            format!("{} items failed: {}", errors.len(), errors.join("; "))
        };
        self.set_error(Some(error.clone()));
        Err(error)
    }

    /// Navigate to a target's parent and select it after the listing lands.
    pub fn reveal(&mut self, target: &str, hub: &ListingHub) -> Result<(), String> {
        let absolute = absolute_path(target, &self.home);
        let parent = dirname(&absolute);
        self.pending_reveal = Some(absolute);
        if self.path == parent {
            self.reload(hub);
        } else {
            self.navigate(&parent, hub);
        }
        Ok(())
    }

    /// Build the prompt request for trashing the selected entry.
    pub fn trash_prompt(&self) -> Option<PromptRequest> {
        let selected = self.selected()?;
        Some(PromptRequest::ConfirmTrash {
            window_id: self.id,
            path: selected.path.clone(),
            display_name: selected.display_name.clone(),
            is_dir: selected.is_dir,
            use_trash: self.trash.use_trash,
        })
    }

    /// Build the prompt request for the new-folder dialog.
    pub fn new_folder_prompt(&self) -> PromptRequest {
        PromptRequest::NewFolder {
            window_id: self.id,
            dir: self.path.clone(),
        }
    }
}
