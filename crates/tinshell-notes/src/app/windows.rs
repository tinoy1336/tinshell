//! Window registration, open/close, presentation and session info.

use super::*;

impl NotesApp {
    pub(super) fn register_window(&mut self, window: OpenWindow, now_ms: u64) {
        let path = window.path.clone();
        let title = window.editor.title().to_string();
        self.notes.insert(OpenNote {
            path: path.clone(),
            geometry: None,
        });
        self.session
            .track_window(&path, title, &mut self.state, now_ms);
        self.windows.push(window);
    }

    pub fn present_note(&mut self, path: &str) {
        if let Some(window) = self.windows.iter_mut().find(|window| window.path == path) {
            window.frame.present();
        }
    }

    pub fn focus_note(&mut self, path: &str) {
        let now = self.now;
        if let Some(window) = self.windows.iter_mut().find(|window| window.path == path) {
            window.editor.focus_text_at(now);
            self.session.set_active(Some(path));
        }
    }

    pub(super) fn reveal_note(&mut self, path: &str, now_ms: u64) {
        if let Some(window) = self.windows.iter_mut().find(|window| window.path == path) {
            if window.editor.is_loading() {
                window.loading_reveal = Some(now_ms);
            } else {
                window.editor.reveal(now_ms);
            }
        }
    }

    /// Cancel the deferred cold-start default.
    pub fn cancel_cold_start_default(&mut self) {
        self.cold_start.resolve();
    }

    /// Open a brand-new empty note, focused; the closed stack is ignored.
    pub fn open_fresh_note(&mut self, now_ms: u64) {
        self.cancel_cold_start_default();
        self.open_blank_note(now_ms);
    }

    pub(super) fn open_blank_note(&mut self, now_ms: u64) {
        let storage = store::storage_dir(&self.env.paths, &self.config);
        let base_ms = if now_ms == 0 {
            tinshell_app::localtime::now_ms()
        } else {
            now_ms as i64
        };
        let mut delta_seconds = 0i64;
        let (name, path_string) = loop {
            let name = store::new_note_name(base_ms.saturating_add(delta_seconds * 1000));
            let path = storage.join(&name);
            let path_string = path.to_string_lossy().into_owned();
            if self.window_index(&path_string).is_none() && !path.exists() {
                break (name, path_string);
            }
            delta_seconds += 1;
        };
        let window = self.build_window(
            &name,
            Some(String::new()),
            &path_string,
            EditorOptions::default(),
            now_ms,
        );
        self.register_window(window, now_ms);
        self.present_note(&path_string);
        self.focus_note(&path_string);
    }

    /// Reopen the newest closed note, or open a blank note when none remain.
    pub fn reopen_or_blank_note(&mut self, now_ms: u64) {
        self.cancel_cold_start_default();
        if !self.reopen_last_closed(now_ms) {
            self.open_blank_note(now_ms);
        }
    }

    /// Create or focus a note by name or path.
    pub fn open_note_by_name(&mut self, name_or_path: &str, now_ms: u64) -> Result<(), String> {
        let Some(path) = store::resolve_note_path(&self.env.paths, &self.config, name_or_path)
        else {
            return Err("empty note name".to_string());
        };
        let path_string = path.to_string_lossy().into_owned();
        self.cancel_cold_start_default();
        if self.window_index(&path_string).is_some() {
            self.present_note(&path_string);
            return Ok(());
        }
        let name = file_basename(&path_string);
        let window = self.build_window(&name, None, &path_string, EditorOptions::default(), now_ms);
        self.register_window(window, now_ms);
        self.present_note(&path_string);
        self.focus_note(&path_string);
        Ok(())
    }

    /// Reopen a note without focusing it (session restore).
    pub fn open_note_silent(&mut self, name_or_path: &str, now_ms: u64) {
        let Some(path) = store::resolve_note_path(&self.env.paths, &self.config, name_or_path)
        else {
            return;
        };
        let path_string = path.to_string_lossy().into_owned();
        if self.window_index(&path_string).is_some() {
            return;
        }
        let name = file_basename(&path_string);
        let window = self.build_window(
            &name,
            None,
            &path_string,
            EditorOptions {
                grab_focus: false,
                restoring: true,
            },
            now_ms,
        );
        self.register_window(window, now_ms);
        self.present_note(&path_string);
    }

    /// Close an open note by name or path. The file stays on disk.
    pub fn close_note(&mut self, name_or_path: &str, now_ms: u64) -> Result<(), String> {
        let Some(path) = store::resolve_note_path(&self.env.paths, &self.config, name_or_path)
        else {
            return Err("empty note name".to_string());
        };
        let path_string = path.to_string_lossy().into_owned();
        if self.window_index(&path_string).is_none() {
            return Err(format!("not open: {name_or_path}"));
        }
        self.close_window(&path_string, CloseMode::User, now_ms);
        Ok(())
    }

    /// Single close path: teardown, registry drop, session bookkeeping, destroy.
    pub fn close_window(&mut self, path: &str, mode: CloseMode, now_ms: u64) {
        let Some(index) = self.window_index(path) else {
            return;
        };
        if self.windows[index].editor.is_torn() {
            return;
        }
        self.windows[index].editor.teardown(&mut self.state, now_ms);
        let mut window = self.windows.remove(index);
        window.frame.destroy();
        self.notes.remove(path);
        match mode {
            CloseMode::User => {
                let geometry =
                    self.session
                        .untrack_window(path, &mut self.state, self.hypr.as_mut(), now_ms);
                self.session
                    .record_closed(path, geometry.as_ref(), &mut self.state);
                history_store::prune_history_files(&self.env.paths);
                if self.windows.is_empty() {
                    self.unload_requested = true;
                }
            }
            CloseMode::Unmount | CloseMode::Restart => {}
        }
        if self.windows.is_empty() && self.quit_when_empty {
            self.quit_requested = true;
        }
    }

    /// Drop a window destroyed outside the close path, without recording it
    /// in the closed stack.
    pub fn destroy_backstop(&mut self, path: &str, now_ms: u64) {
        let Some(index) = self.window_index(path) else {
            return;
        };
        let mut window = self.windows.remove(index);
        window.frame.destroy();
        self.notes.remove(path);
        let _ = self
            .session
            .untrack_window(path, &mut self.state, self.hypr.as_mut(), now_ms);
        if self.windows.is_empty() {
            self.unload_requested = true;
            if self.quit_when_empty {
                self.quit_requested = true;
            }
        }
    }

    /// Pop the newest restorable closed note and focus it.
    pub fn reopen_last_closed(&mut self, now_ms: u64) -> bool {
        let Some(path) = self
            .session
            .reopen_last_closed(&mut self.state, self.hypr.as_mut())
        else {
            return false;
        };
        let _ = self.open_note_by_name(&path, now_ms);
        self.present_note(&path);
        self.focus_note(&path);
        true
    }

    /// Names of note files in the storage directory, sorted.
    pub fn note_names(&self) -> Vec<String> {
        store::list_notes(&store::storage_dir(&self.env.paths, &self.config))
    }

    /// Edit chains of open notes as compact JSON, or the no-notes text.
    pub fn history_dump(&self) -> String {
        if self.windows.is_empty() {
            return "no open notes".to_string();
        }
        let infos: Vec<HistoryInfo> = self
            .windows
            .iter()
            .map(|window| window.editor.history_info())
            .collect();
        serde_json::to_string(&infos).unwrap_or_else(|_| "[]".to_string())
    }

    /// Session debug JSON.
    pub fn session_debug_state(&self) -> String {
        self.session.debug_state()
    }
}
