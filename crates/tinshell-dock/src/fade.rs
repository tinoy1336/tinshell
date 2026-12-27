//! Whole-dock opacity fade timing for map fade-in and quit fade-out.

/// Fast fade span used for both directions.
pub const FADE_MS: f64 = 200.0;

/// Cubic ease-out curve matching the dock opacity fades.
pub fn ease_out_cubic(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// One timed fade from `from` to `to`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fade {
    from: f64,
    to: f64,
    start_ms: f64,
    duration_ms: f64,
    done: bool,
}

impl Fade {
    /// Start a fade-in from the current opacity to 1.
    pub fn fade_in(from: f64, start_ms: f64, duration_ms: f64) -> Self {
        Self {
            from,
            to: 1.0,
            start_ms,
            duration_ms: duration_ms.max(0.0),
            done: duration_ms <= 0.0 || from >= 1.0,
        }
    }

    /// Start a fade-out from the current opacity to 0.
    pub fn fade_out(from: f64, start_ms: f64, duration_ms: f64) -> Self {
        Self {
            from,
            to: 0.0,
            start_ms,
            duration_ms: duration_ms.max(0.0),
            done: duration_ms <= 0.0 || from <= 0.0,
        }
    }

    /// Opacity at `now_ms`.
    pub fn sample(&self, now_ms: f64) -> f64 {
        if self.done {
            return self.to;
        }
        let progress = if self.duration_ms <= 0.0 {
            1.0
        } else {
            ((now_ms - self.start_ms) / self.duration_ms).clamp(0.0, 1.0)
        };
        self.from + (self.to - self.from) * ease_out_cubic(progress)
    }

    pub fn is_done(&self, now_ms: f64) -> bool {
        self.done || now_ms - self.start_ms >= self.duration_ms
    }

    /// Mark a timed fade settled once its end has been reached.
    pub fn settle(&mut self, now_ms: f64) -> bool {
        if self.done || now_ms - self.start_ms < self.duration_ms {
            return false;
        }
        self.done = true;
        true
    }

    pub fn target(&self) -> f64 {
        self.to
    }

    /// Deadline for the next frame while the fade is still running.
    pub fn deadline_ms(&self) -> Option<f64> {
        (!self.done).then_some(self.start_ms + self.duration_ms)
    }

    /// Next frame deadline at the configured framerate, clamped to the fade end.
    pub fn next_frame_ms(&self, now_ms: f64, framerate: f64) -> Option<f64> {
        if self.done || self.duration_ms <= 0.0 {
            return None;
        }
        let end = self.start_ms + self.duration_ms;
        if now_ms >= end {
            return None;
        }
        let interval = if framerate.is_finite() && framerate > 0.0 {
            1000.0 / framerate
        } else {
            return Some(end);
        };
        let elapsed = (now_ms - self.start_ms).max(0.0);
        let steps = (elapsed / interval).floor() + 1.0;
        Some((self.start_ms + steps * interval).min(end))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fade_in_eases_to_full_opacity() {
        let fade = Fade::fade_in(0.0, 100.0, FADE_MS);
        assert_eq!(fade.sample(100.0), 0.0);
        assert!((fade.sample(200.0) - 0.875).abs() < 1e-12);
        assert_eq!(fade.sample(300.0), 1.0);
        assert!(fade.is_done(300.0));
        assert!(!fade.is_done(299.0));
    }

    #[test]
    fn fade_out_eases_to_zero_and_zero_duration_snaps() {
        let fade = Fade::fade_out(1.0, 0.0, FADE_MS);
        assert_eq!(fade.sample(0.0), 1.0);
        assert!((fade.sample(100.0) - 0.125).abs() < 1e-12);
        assert_eq!(fade.sample(200.0), 0.0);
        assert!(fade.is_done(200.0));

        let instant = Fade::fade_out(1.0, 0.0, 0.0);
        assert!(instant.is_done(0.0));
        assert_eq!(instant.sample(0.0), 0.0);
        assert_eq!(Fade::fade_in(1.0, 0.0, 200.0).sample(0.0), 1.0);
    }

    #[test]
    fn settle_marks_a_timed_fade_done_once_at_its_end() {
        let mut fade = Fade::fade_in(0.0, 100.0, FADE_MS);
        assert!(!fade.settle(299.0));
        assert!(fade.deadline_ms().is_some());
        assert!(fade.settle(300.0));
        assert!(!fade.settle(300.0));
        assert!(fade.deadline_ms().is_none());
        assert_eq!(fade.sample(300.0), 1.0);

        let mut running = Fade::fade_out(1.0, 100.0, FADE_MS);
        assert!(!running.settle(299.0));
        assert!(running.deadline_ms().is_some());
    }
}
