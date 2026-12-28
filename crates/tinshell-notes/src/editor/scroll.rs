//! Scroll offset, flick gesture and scrollbar state.

use super::*;

impl NoteEditor {
    pub fn save_deadline(&self) -> Option<u64> {
        self.save_deadline
    }

    pub fn named_path(&self) -> Option<&str> {
        self.named_path.as_deref()
    }

    pub fn scroll_offset(&self) -> f64 {
        self.scroll_offset
    }

    /// Persisted view snapshot: caret, selection endpoints and scroll offset.
    pub fn view_state(&self) -> (usize, Option<(usize, usize)>, f64) {
        (
            self.buffer.cursor(),
            self.buffer.selection(),
            self.scroll_offset,
        )
    }

    pub fn set_scroll_offset(&mut self, offset: f64) {
        self.scroll_offset = offset.max(0.0);
    }

    pub fn scroll_by(&mut self, delta: f64, content_height: f64, viewport_height: f64) {
        let max = (content_height - viewport_height).max(0.0);
        let current = self.scroll_offset.clamp(0.0, max);
        self.scroll_offset = (current + delta).clamp(0.0, max);
    }

    /// Record one axis input and apply its immediate delta. Wheel input cancels
    /// any glide and stays stepwise; touchpad input samples velocity.
    pub fn flick_input(
        &mut self,
        sample: FlickSample,
        content_height: f64,
        viewport_height: f64,
        now_ms: u64,
    ) -> bool {
        let FlickSample {
            dx,
            dy,
            source,
            stop,
            timestamp_ms,
        } = sample;
        self.flick.input(dx, dy, source, stop, timestamp_ms);
        if dy != 0.0 {
            self.scroll_by_at(dy, content_height, viewport_height, now_ms)
        } else {
            false
        }
    }

    /// Cancel an active kinetic glide.
    pub fn cancel_flick(&mut self) {
        self.flick.cancel();
    }

    /// Advance one kinetic frame and apply its clamped delta.
    pub fn advance_flick(
        &mut self,
        now_ms: u64,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
    ) -> bool {
        if !self.flick.is_active() || self.torn {
            return false;
        }
        let (content_height, viewport_height) =
            crate::render::editor_scroll_extent(self, style, width, height);
        let max = (content_height - viewport_height).max(0.0);
        let mut offset = self.scroll_offset.clamp(0.0, max);
        let before = offset;
        let _ = self.flick.advance(now_ms as f64, |_dx, dy| {
            let next = (offset + dy).clamp(0.0, max);
            let applied = next - offset;
            offset = next;
            (0.0, applied)
        });
        if (offset - before).abs() <= f64::EPSILON {
            return false;
        }
        self.scroll_offset = offset;
        self.mark_scroll_activity(now_ms);
        true
    }

    /// Next kinetic frame or gesture-release deadline.
    pub fn flick_deadline(&self, now_ms: u64) -> Option<u64> {
        self.flick
            .next_deadline_ms(now_ms as f64, 60.0)
            .map(|deadline| deadline.ceil().max(now_ms as f64) as u64)
    }

    /// Scroll and show the overlay scrollbar for the GTK hide window.
    pub fn scroll_by_at(
        &mut self,
        delta: f64,
        content_height: f64,
        viewport_height: f64,
        now_ms: u64,
    ) -> bool {
        let max = (content_height - viewport_height).max(0.0);
        let before = self.scroll_offset.clamp(0.0, max);
        self.scroll_by(delta, content_height, viewport_height);
        let changed = (self.scroll_offset - before).abs() > f64::EPSILON;
        if changed {
            self.mark_scroll_activity(now_ms);
        }
        changed
    }

    /// Keep the shared thin scrollbar strip visible until the hide delay elapses.
    pub fn mark_scroll_activity(&mut self, now_ms: u64) {
        self.scrollbar.note_activity(now_ms as f64);
    }

    pub fn set_scrollbar_hovered(&mut self, hovered: bool) {
        self.set_scrollbar_pointer(hovered, 0);
    }

    /// Update shared scrollbar hover/proximity state at `now_ms`.
    pub fn set_scrollbar_pointer(&mut self, hovered: bool, now_ms: u64) {
        let was_hovered = self.scrollbar_hovered;
        self.scrollbar_hovered = hovered;
        self.scrollbar.set_pointer(hovered, hovered, now_ms as f64);
        if was_hovered && !hovered {
            self.scrollbar.note_activity(now_ms as f64);
        }
    }

    /// Test and update hover/proximity against the shared notes scrollbar strip.
    pub fn scrollbar_pointer_at(
        &mut self,
        style: &crate::style::NotesStyle,
        width: f64,
        height: f64,
        x: f64,
        y: f64,
        now_ms: u64,
    ) -> bool {
        let viewport = crate::render::notes_scrollbar_viewport(style, width, height);
        let zone = self.scrollbar.hover_rect(viewport);
        let hovered = x >= zone.x && x < zone.right() && y >= zone.y && y < zone.bottom();
        self.set_scrollbar_pointer(hovered, now_ms);
        hovered
    }

    pub fn scrollbar_hovered(&self) -> bool {
        self.scrollbar_hovered
    }

    pub(crate) fn scrollbar(&self) -> &Scrollbar {
        &self.scrollbar
    }

    /// True while the shared thin scrollbar strip has visible opacity.
    pub fn scroll_indicator_visible(&self, _now_ms: u64) -> bool {
        self.scrollbar_hovered || self.scrollbar.opacity() > 0.001
    }

    /// Next deadline that advances or hides the shared scrollbar.
    pub fn scroll_indicator_deadline(&self, now_ms: u64) -> Option<u64> {
        self.scrollbar
            .next_deadline_ms(now_ms as f64, 60.0)
            .map(|deadline| deadline.ceil().max(now_ms as f64) as u64)
    }
}
