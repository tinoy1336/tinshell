//! Undo, redo and history persistence within the editor.

use super::*;

impl NoteEditor {
    pub(super) fn apply_replay(&mut self, text: &str, cursor: usize, now_ms: u64) {
        self.applying = true;
        let mut buffer = TextBuffer::with_text(text);
        let clamped = cursor.min(buffer.char_count());
        buffer.set_cursor(clamped);
        self.buffer = buffer;
        self.bump_text_revision();
        self.pending_layout_edit.set(None);
        self.history_base_deferred = crate::history::exceeds_text_cap(text)
            && self.history.base.is_empty()
            && !text.is_empty();
        self.update_title();
        if crate::history::exceeds_text_cap(text) {
            self.last_text.clear();
            self.last_text_valid = false;
        } else {
            self.last_text = text.to_string();
            self.last_text_valid = true;
        }
        self.last_caret = clamped;
        self.isolate_next_step = false;
        self.applying = false;
        self.arm_save_timer(now_ms);
    }

    /// Undo one edit from the chain; false when nothing was reverted.
    pub fn undo(&mut self, now_ms: u64) -> bool {
        if self.torn {
            return false;
        }
        let Some(replay) = undo_step(&self.history, self.buffer.text()) else {
            return false;
        };
        self.history = replay.history;
        self.apply_replay(&replay.text, replay.cursor, now_ms);
        true
    }

    /// Redo one edit from the chain; false when nothing was replayed.
    pub fn redo(&mut self, now_ms: u64) -> bool {
        if self.torn {
            return false;
        }
        let Some(replay) = redo_step(&self.history, self.buffer.text()) else {
            return false;
        };
        self.history = replay.history;
        self.apply_replay(&replay.text, replay.cursor, now_ms);
        true
    }

    /// Persist the history chain with this process as owner.
    pub fn persist_history_now(&mut self, state: &mut NotesState, now_ms: u64) {
        let _ = state;
        if !self.history_writable {
            return;
        }
        if self.history_base_deferred {
            self.history.set_base(self.buffer.text());
            self.history_base_deferred = false;
        }
        self.history.cursor = self.buffer.cursor();
        self.history.owner = history_store::current_owner(&self.instance);
        self.history.updated = (tinshell_app::localtime::now_ms().max(0) / 1000) as u64;
        let _ = now_ms;
        let _ = history_store::save_for_note(&self.paths, &self.history);
    }

    /// Persist the chain unless the window has been torn down.
    pub fn persist_history(&mut self, state: &mut NotesState, now_ms: u64) {
        if self.torn {
            return;
        }
        self.persist_history_now(state, now_ms);
    }

    pub(super) fn settle_history(&mut self, state: &mut NotesState, now_ms: u64) {
        if self.torn {
            return;
        }
        self.persist_history(state, now_ms);
        self.history = history_store::reconcile(
            &self.history,
            &self.path,
            &store::read_note(Path::new(&self.path)),
        );
    }
}
