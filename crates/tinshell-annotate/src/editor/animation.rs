//! Animated image frame timing for the editor canvas.

use super::*;

impl EditorWindow {
    pub(super) fn reset_animation(&mut self) {
        self.animation_frame = 0;
        self.animation_deadline = None;
        self.animation_surface = None;
    }

    pub(super) fn animation_running(&self) -> bool {
        self.window_focused
            && self.is_presented()
            && !self.is_torn_down()
            && !self.loading
            && self
                .image
                .as_ref()
                .and_then(|image| image.animation.as_ref())
                .is_some_and(|animation| animation.frames.len() > 1)
    }

    /// Current displayed GIF frame index.
    pub fn animation_frame_index(&self) -> usize {
        self.animation_frame
    }

    pub fn window_focused(&self) -> bool {
        self.window_focused
    }

    pub fn animation_active(&self) -> bool {
        self.animation_running()
    }

    /// Next animation frame deadline, or `now_ms` to arm an active animation.
    pub(crate) fn animation_deadline_ms(&self, now_ms: u64) -> Option<u64> {
        if !self.animation_running() {
            return None;
        }
        Some(self.animation_deadline.unwrap_or(now_ms))
    }

    /// Pause or resume GIF playback with window focus.
    pub(crate) fn set_window_focused(&mut self, focused: bool, now_ms: u64) {
        self.window_focused = focused;
        if focused {
            self.advance_animation(now_ms);
        } else {
            self.animation_deadline = None;
        }
    }

    /// Advance displayed GIF frames against the window frame deadline.
    pub(crate) fn advance_animation(&mut self, now_ms: u64) {
        if !self.animation_running() {
            self.animation_deadline = None;
            return;
        }
        let (frame_count, frames) = {
            let Some(animation) = self
                .image
                .as_ref()
                .and_then(|image| image.animation.as_ref())
            else {
                self.animation_deadline = None;
                return;
            };
            (
                animation.frames.len(),
                std::sync::Arc::clone(&animation.frames),
            )
        };
        if frame_count <= 1 {
            self.animation_deadline = None;
            return;
        }
        if self.animation_frame >= frame_count {
            self.animation_frame = 0;
            self.animation_surface = None;
        }
        let delay = |index: usize| {
            frames[index]
                .delay_ms
                .max(tinshell_media::animated::MIN_DELAY_MS)
        };
        let Some(mut deadline) = self.animation_deadline else {
            self.animation_deadline = Some(now_ms.saturating_add(delay(self.animation_frame)));
            return;
        };
        if now_ms < deadline {
            return;
        }
        let mut steps = 0usize;
        let mut changed = false;
        while now_ms >= deadline && steps < frame_count {
            self.animation_frame = (self.animation_frame + 1) % frame_count;
            changed = true;
            deadline = deadline.saturating_add(delay(self.animation_frame));
            steps += 1;
        }
        if now_ms >= deadline {
            deadline = now_ms.saturating_add(delay(self.animation_frame));
        }
        if changed {
            self.animation_surface = None;
        }
        self.animation_deadline = Some(deadline);
    }

    /// Premultiplied surface for the current non-first GIF frame, cached by
    /// frame index until the displayed frame changes.
    pub(crate) fn animation_preview_surface(&mut self) -> Option<ImageSurface> {
        let (width, height, frames) = {
            let animation = self.image.as_ref()?.animation.as_ref()?;
            if self.animation_frame == 0 || animation.frames.len() <= 1 {
                return None;
            }
            (
                animation.width,
                animation.height,
                std::sync::Arc::clone(&animation.frames),
            )
        };
        if self
            .animation_surface
            .as_ref()
            .is_none_or(|(index, _)| *index != self.animation_frame)
        {
            let frame = frames.get(self.animation_frame)?;
            let surface = surface_from_straight_rgba(width, height, &frame.rgba).ok()?;
            self.animation_surface = Some((self.animation_frame, surface));
        }
        self.animation_surface
            .as_ref()
            .map(|(_, surface)| surface.clone())
    }
}
