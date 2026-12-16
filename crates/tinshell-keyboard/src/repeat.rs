//! Client-side key repeat state driven by explicit timestamps.

/// Repeat phase reported by `keyboard repeat get`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RepeatPhase {
    #[default]
    None,
    Delay,
    Repeat,
}

impl RepeatPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            RepeatPhase::None => "none",
            RepeatPhase::Delay => "delay",
            RepeatPhase::Repeat => "repeat",
        }
    }
}

/// Repeat timer state for one held key.
#[derive(Debug, Clone, Default)]
pub struct RepeatState {
    phase: RepeatPhase,
    keysym: Option<String>,
    delay_ms: u64,
    rate_hz: f64,
    deadline: Option<u64>,
}

impl RepeatState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn phase(&self) -> RepeatPhase {
        self.phase
    }

    pub fn keysym(&self) -> Option<&str> {
        self.keysym.as_deref()
    }

    /// Delay and rate used by the active repeat.
    pub fn timing(&self) -> (u64, f64) {
        (self.delay_ms, self.rate_hz)
    }

    pub fn deadline(&self) -> Option<u64> {
        self.deadline
    }

    /// Arm a repeat for `keysym` after `delay_ms`, then every period.
    pub fn start(&mut self, keysym: &str, now_ms: u64, delay_ms: u64, rate_hz: f64) {
        self.stop();
        self.phase = RepeatPhase::Delay;
        self.keysym = Some(keysym.to_string());
        self.delay_ms = delay_ms;
        self.rate_hz = rate_hz;
        self.deadline = Some(now_ms.saturating_add(delay_ms));
    }

    /// Cancel any pending repeat.
    pub fn stop(&mut self) {
        self.phase = RepeatPhase::None;
        self.keysym = None;
        self.deadline = None;
    }

    /// Advance to `now_ms` and return the keysym to deliver, if due.
    pub fn tick(&mut self, now_ms: u64) -> Option<String> {
        let deadline = self.deadline?;
        if now_ms < deadline {
            return None;
        }
        let keysym = self.keysym.clone()?;
        match self.phase {
            RepeatPhase::None => None,
            RepeatPhase::Delay => {
                self.phase = RepeatPhase::Repeat;
                self.deadline = Some(now_ms.saturating_add(period_ms(self.rate_hz)));
                Some(keysym)
            }
            RepeatPhase::Repeat => {
                self.deadline = Some(now_ms.saturating_add(period_ms(self.rate_hz)));
                Some(keysym)
            }
        }
    }
}

/// Period between repeat ticks in whole milliseconds.
pub fn period_ms(rate_hz: f64) -> u64 {
    if !rate_hz.is_finite() || rate_hz <= 0.0 {
        return 1000;
    }
    let period = (1000.0 / rate_hz).trunc();
    if period < 1.0 { 1 } else { period as u64 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeat_waits_delay_then_emits_at_period() {
        let mut repeat = RepeatState::new();
        assert_eq!(repeat.phase(), RepeatPhase::None);
        assert_eq!(repeat.tick(0), None);
        repeat.start("a", 100, 400, 30.0);
        assert_eq!(repeat.phase(), RepeatPhase::Delay);
        assert_eq!(repeat.keysym(), Some("a"));
        assert_eq!(repeat.deadline(), Some(500));
        assert_eq!(repeat.tick(499), None);
        assert_eq!(repeat.tick(500), Some("a".to_string()));
        assert_eq!(repeat.phase(), RepeatPhase::Repeat);
        assert_eq!(repeat.deadline(), Some(533));
        assert_eq!(repeat.tick(532), None);
        assert_eq!(repeat.tick(533), Some("a".to_string()));
        assert_eq!(repeat.deadline(), Some(566));
    }

    #[test]
    fn stop_and_restart_clear_pending_state() {
        let mut repeat = RepeatState::new();
        repeat.start("BackSpace", 0, 400, 30.0);
        repeat.start("space", 10, 100, 10.0);
        assert_eq!(repeat.keysym(), Some("space"));
        assert_eq!(repeat.deadline(), Some(110));
        repeat.stop();
        assert_eq!(repeat.phase(), RepeatPhase::None);
        assert_eq!(repeat.keysym(), None);
        assert_eq!(repeat.deadline(), None);
        assert_eq!(repeat.tick(1000), None);
    }

    #[test]
    fn period_truncates_to_whole_milliseconds() {
        assert_eq!(period_ms(30.0), 33);
        assert_eq!(period_ms(4.0), 250);
        assert_eq!(period_ms(2000.0), 1);
        assert_eq!(period_ms(0.0), 1000);
        assert_eq!(period_ms(-4.0), 1000);
    }
}
