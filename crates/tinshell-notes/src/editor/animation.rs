//! Animated image deadlines and frame ticking.

use super::*;

impl NoteEditor {
    /// Next frame deadline for visible GIF image blocks while this note can
    /// animate; paused while restoring, unfocused or hidden.
    pub fn image_animation_deadline(&self, now_ms: u64) -> Option<u64> {
        if self.torn
            || self.loading
            || self.restoring
            || !self.focused
            || self.pad_opacity(now_ms) <= 0.001
        {
            return None;
        }
        let mut animations = self.image_animations.borrow_mut();
        animations.refresh(
            Path::new(&self.path),
            self.buffer.text(),
            self.text_revision,
            now_ms,
        );
        animations.deadline(now_ms)
    }

    /// Next frame deadline for animated image blocks visible in the current
    /// window; offscreen GIFs do not arm redraw deadlines.
    pub fn image_animation_deadline_in_view(
        &self,
        now_ms: u64,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
    ) -> Option<u64> {
        if self.torn
            || self.loading
            || self.restoring
            || !self.focused
            || self.pad_opacity(now_ms) <= 0.001
        {
            return None;
        }
        let mut animations = self.image_animations.borrow_mut();
        animations.refresh(
            Path::new(&self.path),
            self.buffer.text(),
            self.text_revision,
            now_ms,
        );
        match crate::render::editor_visible_animated_paths(self, style, width, height) {
            Some(paths) => animations.deadline_for(&paths),
            None => animations.deadline(now_ms),
        }
    }

    pub(super) fn advance_image_animations(&mut self, now_ms: u64) {
        let active =
            !self.torn && !self.restoring && self.focused && self.pad_opacity(now_ms) > 0.001;
        let mut animations = self.image_animations.borrow_mut();
        if active {
            animations.refresh(
                Path::new(&self.path),
                self.buffer.text(),
                self.text_revision,
                now_ms,
            );
        }
        animations.advance(now_ms, active);
    }

    pub(crate) fn paint_animated_image(
        &self,
        canvas: &tinshell_draw::Canvas,
        path: &Path,
        dest: tinshell_draw::Rect,
    ) -> bool {
        self.image_animations
            .borrow_mut()
            .paint_frame(canvas, path, dest)
    }

    #[cfg(test)]
    pub(crate) fn animation_cached_surface_count(&self) -> usize {
        self.image_animations.borrow().cached_surface_count()
    }

    /// Advance the shared scrollbar, GIF animations and the throttled auto-save timer.
    pub fn tick(&mut self, now_ms: u64, state: &mut NotesState, store: &ConfigStore) -> bool {
        if let Some(menu) = &mut self.context_menu {
            menu.tick(now_ms);
            if menu.is_closed() {
                self.context_menu = None;
            }
        }
        if self.torn || self.loading {
            return false;
        }
        self.scrollbar.tick(now_ms as f64);
        self.advance_image_animations(now_ms);
        let Some(deadline) = self.save_deadline else {
            return false;
        };
        if deadline > now_ms {
            return false;
        }
        self.save_deadline = None;
        let contents = self.buffer.text().to_string();
        let ok = store::write_note_async(&self.paths, store, Path::new(&self.path), &contents);
        if ok {
            self.persist_history_now(state, now_ms);
        }
        ok
    }

    /// Flush pending edits and history on focus loss.
    pub fn focus_lost(&mut self, now_ms: u64, state: &mut NotesState, store: &ConfigStore) {
        self.focused = false;
        self.close_context_menu(now_ms);
        self.end_drag_select();
        if self.torn {
            return;
        }
        if self.save_deadline.take().is_some() {
            let contents = self.buffer.text().to_string();
            let ok = store::write_note_async(&self.paths, store, Path::new(&self.path), &contents);
            if ok {
                self.settle_history(state, now_ms);
            }
        } else {
            self.settle_history(state, now_ms);
        }
    }
}
