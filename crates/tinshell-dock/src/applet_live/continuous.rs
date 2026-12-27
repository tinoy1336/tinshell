use super::*;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct ExternalGlide {
    pub(super) from: f64,
    pub(super) start_ms: f64,
    pub(super) dur_ms: f64,
}

/// Continuous slider state shared by battery and workspaces.
#[derive(Debug, Clone, PartialEq)]
pub struct ContinuousLive {
    pub reading: f64,
    pub display: f64,
    pub target: f64,
    pub eased: EasedValue,
    pub(super) eased_next_ms: Option<f64>,
    pub(super) external: Option<ExternalGlide>,
    pub(super) settle: ReleaseSettle,
    pub step: f64,
}

impl ContinuousLive {
    pub fn new(reading: f64, step: f64) -> Self {
        let mut eased = EasedValue::new();
        eased.adopt(reading);
        let target = (reading / step).round() * step;
        Self {
            reading,
            display: target,
            target,
            eased,
            eased_next_ms: None,
            external: None,
            settle: ReleaseSettle::new(),
            step,
        }
    }

    pub fn text_value(&self, value: f64, min: f64, max: f64) -> f64 {
        let quantized = (value / self.step).round() * self.step;
        quantized.clamp(min, max)
    }

    pub fn apply(
        &mut self,
        reading: f64,
        now_ms: f64,
        config: &DockConfig,
        panel_open: bool,
        panel_closing: bool,
    ) {
        self.advance_external(now_ms);
        let reading_changed = (reading - self.reading).abs() > 1e-6;
        let old = self.target;
        self.reading = reading;
        if !reading_changed {
            return;
        }
        if self.settle.is_active() {
            self.target = (reading / self.step).round() * self.step;
            return;
        }
        let target = (reading / self.step).round() * self.step;
        self.target = target;
        if panel_open && !panel_closing && target != old {
            let dur = config.timing.external_change.max(0.0);
            if dur <= 0.0 || self.display == target {
                self.display = target;
                self.external = None;
            } else {
                self.external = Some(ExternalGlide {
                    from: self.display,
                    start_ms: now_ms,
                    dur_ms: dur,
                });
            }
        }
        if !self.eased.seeded() {
            self.eased.adopt(reading);
        } else if self.eased.behind(reading) {
            if self.eased_next_ms.is_none() {
                let interval = frame_interval_ms(config.timing.framerate).unwrap_or(0.0);
                self.eased_next_ms = Some(now_ms + interval);
            }
        } else {
            self.eased.advance(reading);
            self.eased_next_ms = None;
        }
    }

    pub(super) fn advance_external(&mut self, now_ms: f64) {
        let Some(glide) = self.external else {
            return;
        };
        let t = if glide.dur_ms <= 0.0 {
            1.0
        } else {
            ((now_ms - glide.start_ms) / glide.dur_ms).clamp(0.0, 1.0)
        };
        self.display = glide.from + (self.target - glide.from) * ease_quad_in_out(t);
        if t >= 1.0 {
            self.display = self.target;
            self.external = None;
        }
    }

    pub fn begin_open(&mut self) {
        self.external = None;
        self.settle.cancel();
        self.target = (self.reading / self.step).round() * self.step;
        self.display = self.target;
    }

    pub fn on_panel_closed(&mut self) {
        self.external = None;
        self.settle.cancel();
        self.display = self.target;
    }

    pub fn start_settle(&mut self, now_ms: f64, config: &DockConfig, defer: bool) {
        self.external = None;
        self.settle.start(now_ms, config, defer);
    }

    pub fn release_settle_hold(&mut self, now_ms: f64, config: &DockConfig) {
        self.settle.release_hold(now_ms, config);
    }

    pub fn tick(&mut self, now_ms: f64, config: &DockConfig) {
        if !self.settle.is_active() {
            self.advance_external(now_ms);
        }
        if self
            .settle
            .tick(&mut self.display, self.target, now_ms, config)
        {
            self.external = None;
        }
        let Some(mut due) = self.eased_next_ms else {
            return;
        };
        let interval = frame_interval_ms(config.timing.framerate);
        let mut steps = 0;
        while steps < 512 {
            if now_ms + 1e-6 < due {
                break;
            }
            if !self.eased.advance(self.reading) {
                self.eased_next_ms = None;
                return;
            }
            let Some(interval) = interval else {
                self.eased.adopt(self.reading);
                self.eased_next_ms = None;
                return;
            };
            due += interval;
            self.eased_next_ms = Some(due);
            steps += 1;
        }
    }

    pub fn next_deadline_ms(&self, now_ms: f64, config: &DockConfig) -> Option<f64> {
        let framerate = config.timing.framerate;
        let external = self
            .external
            .and_then(|glide| frame_deadline_ms(glide.start_ms, glide.dur_ms, now_ms, framerate));
        let eased = self.eased_next_ms;
        [external, eased, self.settle.next_deadline_ms()]
            .into_iter()
            .flatten()
            .min_by(|a, b| a.total_cmp(b))
    }

    pub fn current(&self, panel_open: bool) -> f64 {
        if panel_open {
            self.display
        } else {
            self.eased.value()
        }
    }

    /// Slider drag update. Returns the quantized target value.
    pub fn drag_to(&mut self, display: f64) {
        self.display = display.clamp(0.0, 100.0);
        self.target = (self.display / self.step).round() * self.step;
    }

    pub fn click_value(&mut self, value: f64) {
        let snapped = (value.clamp(0.0, 100.0) / self.step).round() * self.step;
        self.display = snapped;
        self.target = snapped;
        self.external = None;
    }

    pub fn settle(&mut self) {
        self.display = self.target;
        self.external = None;
        self.settle.cancel();
    }
}

/// Minimum spacing between live volume and brightness backend writes.
pub const LIVE_COMMIT_INTERVAL_MS: u64 = 33;
/// Local target readings stop rejecting backend state after this window.
pub const AWAITING_READING_TIMEOUT_MS: u64 = 5000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct PendingLiveCommit {
    pub(super) value: f64,
    pub(super) due_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct AwaitingReading {
    pub(super) target: f64,
    pub(super) since_ms: u64,
}

/// Coalesces live volume and brightness commits and guards newer local targets
/// from stale backend readings.
#[derive(Debug, Clone, Default)]
pub struct LiveCommitQueue {
    pub(super) pending: BTreeMap<String, PendingLiveCommit>,
    pub(super) awaiting: BTreeMap<String, AwaitingReading>,
}

impl LiveCommitQueue {
    pub(super) fn clamp(value: f64) -> f64 {
        value.clamp(0.0, 100.0)
    }

    /// Record the latest drag target for a throttled backend write.
    pub fn schedule(&mut self, key: &str, value: f64, now_ms: u64) {
        if !value.is_finite() {
            return;
        }
        let value = Self::clamp(value);
        match self.pending.get_mut(key) {
            Some(pending) => pending.value = value,
            None => {
                self.pending.insert(
                    key.to_string(),
                    PendingLiveCommit {
                        value,
                        due_ms: now_ms.saturating_add(LIVE_COMMIT_INTERVAL_MS),
                    },
                );
            }
        }
        self.awaiting.insert(
            key.to_string(),
            AwaitingReading {
                target: value,
                since_ms: now_ms,
            },
        );
    }

    /// Take every pending value whose throttle window elapsed.
    pub fn take_due(&mut self, now_ms: u64) -> Vec<(String, f64)> {
        let due: Vec<String> = self
            .pending
            .iter()
            .filter(|(_, pending)| now_ms >= pending.due_ms)
            .map(|(key, _)| key.clone())
            .collect();
        let mut values = Vec::with_capacity(due.len());
        for key in due {
            if let Some(pending) = self.pending.remove(&key) {
                self.awaiting.insert(
                    key.clone(),
                    AwaitingReading {
                        target: pending.value,
                        since_ms: now_ms,
                    },
                );
                values.push((key, pending.value));
            }
        }
        values
    }

    /// Commit the exact final drag or click value unless it was just sent.
    pub fn take_final(&mut self, key: &str, value: f64, now_ms: u64) -> Option<f64> {
        if !value.is_finite() {
            return None;
        }
        let value = Self::clamp(value);
        let had_pending = self.pending.remove(key).is_some();
        let already_sent = self
            .awaiting
            .get(key)
            .is_some_and(|awaiting| (awaiting.target - value).abs() < 0.5);
        if !had_pending && already_sent {
            return None;
        }
        self.awaiting.insert(
            key.to_string(),
            AwaitingReading {
                target: value,
                since_ms: now_ms,
            },
        );
        Some(value)
    }

    /// Drop throttled writes and local target protection on drag cancel.
    pub fn cancel(&mut self, key: &str) {
        self.pending.remove(key);
        self.awaiting.remove(key);
    }

    /// True when a backend reading may replace the local live reading.
    pub fn accept_reading(&mut self, key: &str, reading: f64, now_ms: u64) -> bool {
        let Some(awaiting) = self.awaiting.get(key).copied() else {
            return true;
        };
        if (awaiting.target.round() - reading.round()).abs() < 0.5
            || now_ms.saturating_sub(awaiting.since_ms) >= AWAITING_READING_TIMEOUT_MS
        {
            self.awaiting.remove(key);
            return true;
        }
        false
    }

    pub fn next_deadline_ms(&self) -> Option<u64> {
        self.pending.values().map(|pending| pending.due_ms).min()
    }

    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    pub fn awaiting_len(&self) -> usize {
        self.awaiting.len()
    }
}
