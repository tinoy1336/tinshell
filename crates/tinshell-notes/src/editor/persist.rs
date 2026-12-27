//! Teardown, save-as and history metadata.

use super::*;

impl NoteEditor {
    pub(super) fn flush_now(&mut self, state: &mut NotesState, now_ms: u64) {
        self.save_deadline = None;
        let contents = self.buffer.text().to_string();
        let _ = store::write_note_sync(Path::new(&self.path), &contents);
        self.persist_history_now(state, now_ms);
    }

    /// Flush unless the window has been torn down.
    pub fn flush(&mut self, state: &mut NotesState, now_ms: u64) {
        if self.torn || self.loading {
            return;
        }
        self.flush_now(state, now_ms);
    }

    /// Flush and latch teardown; later operations write nothing.
    pub fn teardown(&mut self, state: &mut NotesState, now_ms: u64) {
        if self.torn {
            return;
        }
        self.torn = true;
        if self.loading {
            return;
        }
        self.flush_now(state, now_ms);
    }

    /// Ctrl+S: write the named save target, if one exists.
    pub fn save_named(&mut self) -> bool {
        if self.torn {
            return false;
        }
        let Some(named) = self.named_path.clone() else {
            return false;
        };
        let contents = self.buffer.text().to_string();
        let exported =
            match images::prepare_export(Path::new(&self.path), Path::new(&named), &contents) {
                Ok(contents) => contents,
                Err(error) => {
                    eprintln!("tinshell-notes: export failed: {error}");
                    return false;
                }
            };
        store::write_note_sync(Path::new(&named), &exported)
    }

    /// Prompt payload for save-as.
    pub fn save_as_prompt(&self, store: &ConfigStore) -> SaveAsPrompt {
        let first = crate::markdown::display_title(self.buffer.text());
        let default_path = store::save_as_default_path(&self.paths, store, &first, &self.base_name);
        SaveAsPrompt {
            mode: "text".to_string(),
            title: "save note as file".to_string(),
            body: "Write this note to a markdown file.".to_string(),
            placeholder: default_path.to_string_lossy().into_owned(),
        }
    }

    /// Claim the save-as slot for one in-flight prompt.
    pub fn begin_save_as(&mut self) -> Option<u64> {
        if self.saving || self.torn {
            return None;
        }
        static SAVE_AS_SEQ: AtomicU64 = AtomicU64::new(0);
        self.saving = true;
        let token = SAVE_AS_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
        self.saving_token = Some(token);
        Some(token)
    }

    /// Apply one prompt answer to this editor's save-as slot.
    pub fn apply_save_as(
        &mut self,
        state: &mut NotesState,
        store: &ConfigStore,
        token: u64,
        answer: Option<String>,
    ) -> SaveAsOutcome {
        if self.saving_token != Some(token) {
            return SaveAsOutcome::Skipped;
        }
        self.saving = false;
        self.saving_token = None;
        (|| {
            let answer = answer?;
            let out = answer.trim();
            if out.is_empty() || out.starts_with("error:") {
                return Some(SaveAsOutcome::Cancelled);
            }
            if self.torn {
                return Some(SaveAsOutcome::Cancelled);
            }
            let target = store::expand_tilde(out, &self.paths.home);
            if let Some(parent) = Path::new(&target)
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
            {
                let _ = store::ensure_dir(parent);
            }
            let contents = self.buffer.text().to_string();
            let exported = match images::prepare_export(
                Path::new(&self.path),
                Path::new(&target),
                &contents,
            ) {
                Ok(contents) => contents,
                Err(error) => {
                    eprintln!("tinshell-notes: export failed: {error}");
                    return Some(SaveAsOutcome::Failed);
                }
            };
            if !store::write_note_async(&self.paths, store, Path::new(&target), &exported) {
                return Some(SaveAsOutcome::Failed);
            }
            self.named_path = Some(target.clone());
            let _ = SessionTracker::set_named_target(state, &self.path, &target);
            Some(SaveAsOutcome::Saved(target))
        })()
        .unwrap_or(SaveAsOutcome::Cancelled)
    }

    /// Run the save-as prompt, write the target, remember it and notify.
    pub fn save_as_with(
        &mut self,
        state: &mut NotesState,
        store: &ConfigStore,
        prompter: &mut dyn NotePrompter,
        _now_ms: u64,
    ) -> SaveAsOutcome {
        let Some(token) = self.begin_save_as() else {
            return SaveAsOutcome::Skipped;
        };
        let prompt = self.save_as_prompt(store);
        let answer = prompter.ask_input(&prompt);
        let outcome = self.apply_save_as(state, store, token, answer);
        if let SaveAsOutcome::Saved(target) = &outcome {
            prompter.notify_saved(target);
        }
        outcome
    }

    /// Edit history summary for the `notes history` command.
    pub fn history_info(&self) -> HistoryInfo {
        HistoryInfo {
            path: self.path.clone(),
            steps: self.history.steps.len(),
            at: self.history.at,
            folded: self.history.folded,
            read_only: !self.history_writable,
        }
    }

    /// True while a save-as prompt is running.
    pub fn is_saving(&self) -> bool {
        self.saving
    }

    /// Configured auto-save delay used by this editor.
    pub fn debounce_ms(&self) -> u64 {
        self.debounce_ms
    }

    /// Current history chain, for tests and debug views.
    pub fn history_steps(&self) -> &[HistoryStep] {
        &self.history.steps
    }

    /// Current owner stamped on the chain.
    pub fn history_owner(&self) -> &HistoryOwner {
        &self.history.owner
    }
}
