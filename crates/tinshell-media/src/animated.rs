//! Animated image playback timing. Frames come from a decoder loop; this
//! type tracks the clock, scaled frame cap and diagnostic frame count.

/// Longest edge an animation frame is scaled to for small inline surfaces.
pub const FRAME_PX: f64 = 96.0;
/// Frame delays below this value clamp up, because some encoders emit zero.
pub const MIN_DELAY_MS: u64 = 20;

/// Per-player animation clock state. Each player owns its own state so two
/// animated rows never share one timer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnimatedPlayerState {
    delay_ms: u64,
    running: bool,
    frames: u64,
    max_px: u32,
}

impl AnimatedPlayerState {
    pub fn new(max_px: u32) -> Self {
        Self {
            delay_ms: MIN_DELAY_MS,
            running: false,
            frames: 0,
            max_px,
        }
    }

    pub fn start(&mut self) {
        self.running = true;
    }

    pub fn stop(&mut self) {
        self.running = false;
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn frames(&self) -> u64 {
        self.frames
    }

    pub fn max_px(&self) -> u32 {
        self.max_px
    }

    pub fn delay_ms(&self) -> u64 {
        self.delay_ms
    }

    /// Record one painted frame and schedule the next delay.
    pub fn advance(&mut self, delay_ms: u64) -> u64 {
        self.frames += 1;
        self.delay_ms = delay_ms.max(MIN_DELAY_MS);
        self.delay_ms
    }

    /// Scaled frame size preserving aspect ratio and never upscaling.
    pub fn scaled_size(&self, width: u32, height: u32) -> (u32, u32) {
        if width == 0 || height == 0 {
            return (0, 0);
        }
        let longest = width.max(height);
        if self.max_px == 0 || longest <= self.max_px {
            return (width, height);
        }
        let scale = f64::from(self.max_px) / f64::from(longest);
        (
            ((f64::from(width) * scale).round() as u32).max(1),
            ((f64::from(height) * scale).round() as u32).max(1),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_tracks_frames_and_minimum_delay() {
        let mut player = AnimatedPlayerState::new(FRAME_PX as u32);
        assert!(!player.is_running());
        player.start();
        assert!(player.is_running());
        assert_eq!(player.advance(0), MIN_DELAY_MS);
        assert_eq!(player.advance(80), 80);
        assert_eq!(player.frames(), 2);
        player.stop();
        assert!(!player.is_running());
    }

    #[test]
    fn scaled_size_fits_within_cap_without_upscaling() {
        let player = AnimatedPlayerState::new(96);
        assert_eq!(player.scaled_size(48, 32), (48, 32));
        assert_eq!(player.scaled_size(192, 96), (96, 48));
        assert_eq!(player.scaled_size(0, 96), (0, 0));
        assert_eq!(player.max_px(), 96);
    }
}
