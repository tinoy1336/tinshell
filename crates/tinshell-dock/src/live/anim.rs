//! Eased animation primitives for dock live values.
use super::*;
use crate::config::FadeEasing;

/// Fraction of the remaining distance one release-settle frame closes.
pub const SETTLE_FACTOR: f64 = 0.4;
/// Distance under which a release settle snaps to the quantized target.
pub const SETTLE_EPSILON: f64 = 0.05;

/// Per-frame glide from a dragged fractional display to its quantized target.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReleaseSettle {
    active: bool,
    held: bool,
    next_ms: Option<f64>,
}

impl ReleaseSettle {
    pub fn new() -> Self {
        Self {
            active: false,
            held: false,
            next_ms: None,
        }
    }

    pub fn is_active(&self) -> bool {
        self.active || self.held
    }

    pub fn is_held(&self) -> bool {
        self.held
    }

    pub fn next_deadline_ms(&self) -> Option<f64> {
        self.next_ms
    }

    pub fn start(&mut self, now_ms: f64, config: &DockConfig, defer: bool) {
        self.active = !defer;
        self.held = defer;
        if defer {
            self.next_ms = None;
            return;
        }
        self.next_ms = frame_interval_ms(config.timing.framerate).map(|interval| now_ms + interval);
        if self.next_ms.is_none() {
            self.active = false;
        }
    }

    pub fn release_hold(&mut self, now_ms: f64, config: &DockConfig) {
        if !self.held {
            return;
        }
        self.held = false;
        self.active = true;
        self.next_ms = frame_interval_ms(config.timing.framerate).map(|interval| now_ms + interval);
        if self.next_ms.is_none() {
            self.active = false;
        }
    }

    pub fn cancel(&mut self) {
        self.active = false;
        self.held = false;
        self.next_ms = None;
    }

    /// Advance due frames. Returns true when the painted display moved or settled.
    pub fn tick(
        &mut self,
        display: &mut f64,
        target: f64,
        now_ms: f64,
        config: &DockConfig,
    ) -> bool {
        if !self.active {
            return false;
        }
        let Some(interval) = frame_interval_ms(config.timing.framerate) else {
            *display = target;
            self.cancel();
            return true;
        };
        let mut due = self.next_ms.unwrap_or(now_ms + interval);
        let mut moved = false;
        let mut steps = 0usize;
        while steps < MAX_EASED_FRAMES_PER_TICK && now_ms + 1e-6 >= due {
            let diff = target - *display;
            if diff.abs() < SETTLE_EPSILON {
                *display = target;
                self.cancel();
                return true;
            }
            *display += diff * SETTLE_FACTOR;
            moved = true;
            steps += 1;
            due += interval;
            self.next_ms = Some(due);
        }
        moved
    }
}

impl Default for ReleaseSettle {
    fn default() -> Self {
        Self::new()
    }
}

/// Fraction of the remaining distance one closed ring frame closes.
pub const EASE_FACTOR: f64 = 0.3;
/// Distance under which an eased value snaps to its reading.
pub const EASE_EPSILON: f64 = 0.3;
/// Closed ring samples that advance at the configured framerate.
pub(super) const MAX_EASED_FRAMES_PER_TICK: usize = 512;

pub fn ease_cubic_in(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * t
}

pub fn ease_quad_in_out(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        2.0 * t * t
    } else {
        -1.0 + (4.0 - 2.0 * t) * t
    }
}

pub fn ease_out_cubic(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

pub fn ease_cubic_in_out(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

pub fn fade_ease(easing: FadeEasing, t: f64) -> f64 {
    match easing {
        FadeEasing::Linear => t.clamp(0.0, 1.0),
        FadeEasing::EaseOut => ease_out_cubic(t),
        FadeEasing::EaseInOut => ease_cubic_in_out(t),
    }
}

/// Frame interval in milliseconds for a configured framerate.
pub fn frame_interval_ms(framerate: f64) -> Option<f64> {
    if framerate.is_finite() && framerate > 0.0 {
        Some(1000.0 / framerate)
    } else {
        None
    }
}

/// Next animation frame deadline, clamped to the animation end.
pub fn frame_deadline_ms(start_ms: f64, dur_ms: f64, now_ms: f64, framerate: f64) -> Option<f64> {
    if !start_ms.is_finite() || !dur_ms.is_finite() || dur_ms <= 0.0 {
        return None;
    }
    let end = start_ms + dur_ms;
    if now_ms >= end {
        return None;
    }
    let Some(interval) = frame_interval_ms(framerate) else {
        return Some(end);
    };
    let elapsed = (now_ms - start_ms).max(0.0);
    let steps = (elapsed / interval + 1e-9).floor() + 1.0;
    let next = (start_ms + steps * interval).min(end);
    Some(if next <= now_ms { end } else { next })
}

/// Numeric readout tick: walks a readout from its previous value to the newest
/// reading at the configured framerate and tick duration.
#[derive(Debug, Clone)]
pub struct ValueTick {
    target: f64,
    current: f64,
    seeded: bool,
    kicked: Option<f64>,
    animating: bool,
    visible: bool,
    next_ms: Option<f64>,
    deadband: f64,
}

fn value_tick_factor(tick_anim_ms: f64, framerate: f64) -> f64 {
    if !tick_anim_ms.is_finite() || tick_anim_ms <= 0.0 {
        return 1.0;
    }
    if !framerate.is_finite() || framerate <= 0.0 {
        return 0.3;
    }
    if tick_anim_ms > 1.0 {
        let frames = (tick_anim_ms * framerate) / 1000.0;
        1.0 - 0.01_f64.powf(1.0 / frames)
    } else {
        tick_anim_ms
    }
}

impl ValueTick {
    pub fn new(deadband: f64) -> Self {
        Self {
            target: 0.0,
            current: 0.0,
            seeded: false,
            kicked: None,
            animating: false,
            visible: true,
            next_ms: None,
            deadband,
        }
    }

    pub fn value(&self) -> f64 {
        if self.seeded {
            self.current
        } else {
            self.target
        }
    }

    pub fn is_animating(&self) -> bool {
        self.animating
    }

    pub fn next_deadline_ms(&self) -> Option<f64> {
        if self.animating { self.next_ms } else { None }
    }

    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
        if !visible {
            self.animating = false;
            self.next_ms = None;
        }
    }

    /// Feed one readout reading. A reading that is absent (None or non-finite)
    /// leaves the target and painted value alone.
    pub fn update(
        &mut self,
        reading: Option<f64>,
        visible: bool,
        now_ms: f64,
        config: &DockConfig,
    ) {
        self.visible = visible;
        if !visible {
            self.animating = false;
            self.next_ms = None;
        }
        let Some(reading) = reading.filter(|value| value.is_finite()) else {
            return;
        };
        self.target = reading;
        if !visible {
            return;
        }
        if let Some(kicked) = self.kicked
            && (reading - kicked).abs() <= self.deadband
        {
            return;
        }
        self.kicked = Some(reading);
        if !config.timing.tick_anim.is_finite() || config.timing.tick_anim <= 0.0 {
            self.seeded = true;
            self.current = reading;
            self.animating = false;
            self.next_ms = None;
            return;
        }
        if !self.seeded {
            self.seeded = true;
            self.current = reading;
            self.animating = false;
            self.next_ms = None;
            return;
        }
        if (reading - self.current).abs() > self.deadband && !self.animating {
            let interval = frame_interval_ms(config.timing.framerate).unwrap_or(0.0);
            self.animating = true;
            self.next_ms = Some(now_ms + interval);
        }
    }

    /// Advance due frames up to `now_ms`. Returns true when the painted value
    /// moved or settled on the target.
    pub fn advance(&mut self, now_ms: f64, config: &DockConfig) -> bool {
        if !self.animating {
            self.next_ms = None;
            return false;
        }
        if !self.visible {
            self.animating = false;
            self.next_ms = None;
            return false;
        }
        if !config.timing.tick_anim.is_finite() || config.timing.tick_anim <= 0.0 {
            self.current = self.target;
            self.animating = false;
            self.next_ms = None;
            return true;
        }
        let Some(interval) = frame_interval_ms(config.timing.framerate) else {
            self.current = self.target;
            self.animating = false;
            self.next_ms = None;
            return true;
        };
        if interval <= 0.0 {
            self.current = self.target;
            self.animating = false;
            self.next_ms = None;
            return true;
        }
        let factor =
            value_tick_factor(config.timing.tick_anim, config.timing.framerate).clamp(0.0, 1.0);
        let due = self.next_ms.unwrap_or(now_ms + interval);
        if now_ms + 1e-6 < due {
            return false;
        }
        let diff = self.target - self.current;
        if diff.abs() < 0.8 {
            self.current = self.target;
            self.animating = false;
            self.next_ms = None;
            return true;
        }
        self.current += diff * factor;
        let next = due + interval;
        // One ease step runs per frame callback; a late host tick drops missed
        // frames instead of catching up several steps in one tick.
        self.next_ms = Some(if now_ms + 1e-6 >= next {
            now_ms + interval
        } else {
            next
        });
        true
    }
}

/// Shared spinner timing: one revolution every 2500 ms and a 250 ms upright ease-back.
pub const SPIN_TURN_MS: f64 = 2500.0;
pub const SPIN_EASE_BACK_MS: f64 = 250.0;

/// Rotating spinner angle shared by menu connecting, scanning and busy rows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpinnerState {
    angle: f64,
    spinning: bool,
    easing: bool,
    ease_from: f64,
    ease_to: f64,
    ease_start_ms: f64,
    last_ms: f64,
}

impl SpinnerState {
    pub fn new() -> Self {
        Self {
            angle: 0.0,
            spinning: false,
            easing: false,
            ease_from: 0.0,
            ease_to: 0.0,
            ease_start_ms: 0.0,
            last_ms: 0.0,
        }
    }

    pub fn angle(&self) -> f64 {
        self.angle
    }

    pub fn is_active(&self) -> bool {
        self.spinning || self.easing
    }

    pub fn set_spinning(&mut self, on: bool, now_ms: f64) {
        if on {
            if !self.spinning {
                if !self.last_ms.is_finite() || self.last_ms <= 0.0 {
                    self.last_ms = now_ms;
                }
                if self.angle.abs() <= 0.001 {
                    self.angle = 0.001;
                }
                self.spinning = true;
                self.easing = false;
            }
            return;
        }
        if !self.spinning {
            return;
        }
        self.spinning = false;
        if self.angle.abs() <= 0.005 {
            self.angle = 0.0;
            self.easing = false;
            return;
        }
        self.easing = true;
        self.ease_from = self.angle;
        self.ease_to = (self.angle / std::f64::consts::TAU).round() * std::f64::consts::TAU;
        self.ease_start_ms = now_ms;
    }

    pub fn tick(&mut self, now_ms: f64) {
        if self.spinning {
            let dt = ((now_ms - self.last_ms) / 1000.0).max(0.0);
            self.angle += std::f64::consts::TAU * dt * 1000.0 / SPIN_TURN_MS;
            self.last_ms = now_ms;
        } else if self.easing {
            let t = ((now_ms - self.ease_start_ms) / SPIN_EASE_BACK_MS).clamp(0.0, 1.0);
            self.angle = self.ease_from + (self.ease_to - self.ease_from) * ease_out_cubic(t);
            if t >= 1.0 {
                self.angle = 0.0;
                self.easing = false;
            }
        }
    }

    pub fn next_deadline_ms(&self, now_ms: f64, framerate: f64) -> Option<f64> {
        if self.spinning {
            frame_interval_ms(framerate).map(|interval| now_ms + interval)
        } else if self.easing {
            frame_deadline_ms(self.ease_start_ms, SPIN_EASE_BACK_MS, now_ms, framerate)
        } else {
            None
        }
    }
}

impl Default for SpinnerState {
    fn default() -> Self {
        Self::new()
    }
}

/// Poll-duration ring smoother with a deadband and first-sample adoption.
#[derive(Debug, Clone, PartialEq)]
pub struct RingSmoother {
    target: f64,
    current: f64,
    seeded: bool,
    running: bool,
    next_ms: Option<f64>,
}

impl RingSmoother {
    pub fn new() -> Self {
        Self {
            target: 0.0,
            current: 0.0,
            seeded: false,
            running: false,
            next_ms: None,
        }
    }

    pub fn value(&self) -> f64 {
        if self.seeded {
            self.current
        } else {
            self.target
        }
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn next_deadline_ms(&self) -> Option<f64> {
        if self.running { self.next_ms } else { None }
    }

    /// Stop easing until a later visible change starts it again.
    pub fn stop(&mut self) {
        self.running = false;
        self.next_ms = None;
    }

    /// Start a visible glide from `start` toward `target`. Used when a ring
    /// appears after a spinner resolves and must grow from zero.
    pub fn kick_from(
        &mut self,
        start: f64,
        target: f64,
        now_ms: f64,
        config: &DockConfig,
        _duration_ms: f64,
        visible: bool,
    ) {
        let start = if start.is_finite() {
            start.max(0.0)
        } else {
            0.0
        };
        self.seeded = true;
        self.current = start;
        self.target = if target.is_finite() {
            target.max(0.0)
        } else {
            start
        };
        self.running = false;
        self.next_ms = None;
        if !visible {
            return;
        }
        if (self.target - self.current).abs() > f64::EPSILON {
            self.running = true;
            self.next_ms =
                frame_interval_ms(config.timing.framerate).map(|interval| now_ms + interval);
            if self.next_ms.is_none() {
                self.current = self.target;
                self.running = false;
            }
        }
    }

    pub fn kick(
        &mut self,
        target: f64,
        now_ms: f64,
        config: &DockConfig,
        _duration_ms: f64,
        deadband: f64,
        visible: bool,
    ) {
        if !target.is_finite() {
            return;
        }
        self.target = target.max(0.0);
        if !visible {
            self.running = false;
            self.next_ms = None;
            return;
        }
        if !self.seeded {
            self.seeded = true;
            self.current = target;
            self.running = false;
            self.next_ms = None;
            return;
        }
        let crossing_zero =
            (self.current <= 0.0 && target > 0.0) || (self.current > 0.0 && target <= 0.0);
        if (crossing_zero || (target - self.current).abs() > deadband) && !self.running {
            self.running = true;
            self.next_ms =
                frame_interval_ms(config.timing.framerate).map(|interval| now_ms + interval);
            if self.next_ms.is_none() {
                self.current = target;
                self.running = false;
            }
        }
    }

    pub fn tick(
        &mut self,
        now_ms: f64,
        config: &DockConfig,
        duration_ms: f64,
        visible: bool,
    ) -> bool {
        if !self.running {
            self.next_ms = None;
            return false;
        }
        if !visible {
            self.running = false;
            self.next_ms = None;
            return false;
        }
        let Some(interval) = frame_interval_ms(config.timing.framerate) else {
            self.current = self.target;
            self.running = false;
            self.next_ms = None;
            return true;
        };
        let factor = smoother_factor(duration_ms, config.timing.framerate).clamp(0.0, 1.0);
        let due = self.next_ms.unwrap_or(now_ms + interval);
        if now_ms + 1e-6 < due {
            return false;
        }
        let diff = self.target - self.current;
        if diff.abs() < 0.8 {
            self.current = self.target;
            self.running = false;
            self.next_ms = None;
            return true;
        }
        self.current += diff * factor;
        let next = due + interval;
        self.next_ms = Some(if now_ms + 1e-6 >= next {
            now_ms + interval
        } else {
            next
        });
        true
    }
}

impl Default for RingSmoother {
    fn default() -> Self {
        Self::new()
    }
}

fn smoother_factor(duration_ms: f64, framerate: f64) -> f64 {
    if !duration_ms.is_finite() || duration_ms <= 0.0 {
        return 0.3;
    }
    if duration_ms > 1.0 {
        if !framerate.is_finite() || framerate <= 0.0 {
            return 0.3;
        }
        return 1.0 - 0.01_f64.powf(1.0 / ((duration_ms * framerate) / 1000.0));
    }
    duration_ms
}

/// Closed-state ring value smoother: 30% of the remaining distance per frame.
#[derive(Debug, Clone, PartialEq)]
pub struct EasedValue {
    value: f64,
    seeded: bool,
    moving: bool,
}

impl EasedValue {
    pub fn new() -> Self {
        Self {
            value: 0.0,
            seeded: false,
            moving: false,
        }
    }

    pub fn value(&self) -> f64 {
        self.value
    }

    pub fn seeded(&self) -> bool {
        self.seeded
    }

    pub fn moving(&self) -> bool {
        self.moving
    }

    pub fn behind(&self, reading: f64) -> bool {
        self.seeded && reading.is_finite() && (reading - self.value).abs() >= EASE_EPSILON
    }

    /// Advance one frame toward `reading`. False once settled on it.
    pub fn advance(&mut self, reading: f64) -> bool {
        if !reading.is_finite() {
            self.moving = false;
            return false;
        }
        if !self.seeded {
            self.seeded = true;
            self.value = reading;
            self.moving = false;
            return false;
        }
        let diff = reading - self.value;
        if diff.abs() < EASE_EPSILON {
            self.value = reading;
            self.moving = false;
            return false;
        }
        self.value += diff * EASE_FACTOR;
        self.moving = true;
        true
    }

    pub fn adopt(&mut self, reading: f64) {
        if reading.is_finite() {
            self.seeded = true;
            self.value = reading;
        }
        self.moving = false;
    }
}

impl Default for EasedValue {
    fn default() -> Self {
        Self::new()
    }
}

/// Cross-fade of one element's outgoing and incoming inputs.
#[derive(Debug, Clone, PartialEq)]
pub struct ElementFade<T: Clone + PartialEq> {
    incoming: Option<T>,
    outgoing: Option<T>,
    progress: f64,
    start_ms: f64,
    dur_ms: f64,
    easing: FadeEasing,
    animating: bool,
}

impl<T: Clone + PartialEq> ElementFade<T> {
    pub fn new() -> Self {
        Self {
            incoming: None,
            outgoing: None,
            progress: 1.0,
            start_ms: 0.0,
            dur_ms: 0.0,
            easing: FadeEasing::Linear,
            animating: false,
        }
    }

    pub fn is_animating(&self) -> bool {
        self.animating
    }

    pub fn progress(&self) -> f64 {
        self.progress
    }

    pub fn incoming(&self) -> Option<&T> {
        self.incoming.as_ref()
    }

    /// Replace the incoming state in place without starting a cross-fade.
    pub fn replace_state(&mut self, state: T) {
        match &mut self.incoming {
            None => {
                self.incoming = Some(state.clone());
                self.outgoing = Some(state);
                self.progress = 1.0;
                self.animating = false;
            }
            Some(current) => {
                *current = state.clone();
                if !self.animating {
                    self.outgoing = Some(state);
                }
            }
        }
    }

    /// Feed the current state. A changed state starts a fresh transition.
    pub fn set_state(&mut self, state: T, now_ms: f64, dur_ms: f64, easing: FadeEasing) {
        match &self.incoming {
            None => {
                self.incoming = Some(state.clone());
                self.outgoing = Some(state);
                self.progress = 1.0;
                self.animating = false;
            }
            Some(current) if *current == state => {}
            Some(current) => {
                self.outgoing = Some(current.clone());
                self.incoming = Some(state);
                self.start_ms = now_ms;
                self.dur_ms = dur_ms.max(0.0);
                self.easing = easing;
                self.progress = 0.0;
                if !self.start_ms.is_finite() || self.dur_ms <= 0.0 || !dur_ms.is_finite() {
                    self.progress = 1.0;
                    self.outgoing = self.incoming.clone();
                    self.animating = false;
                } else {
                    self.animating = true;
                }
            }
        }
    }

    /// Update the eased progress for `now_ms`, settling at the end.
    pub fn advance(&mut self, now_ms: f64) {
        if !self.animating {
            return;
        }
        let t = if self.dur_ms <= 0.0 {
            1.0
        } else {
            ((now_ms - self.start_ms) / self.dur_ms).clamp(0.0, 1.0)
        };
        self.progress = fade_ease(self.easing, t);
        if t >= 1.0 {
            self.progress = 1.0;
            self.outgoing = self.incoming.clone();
            self.animating = false;
        }
    }

    /// Painted layers: outgoing then incoming while fading, else one layer.
    pub fn layers(&self) -> Vec<(T, f64)> {
        let Some(incoming) = &self.incoming else {
            return Vec::new();
        };
        if self.animating && self.progress < 1.0 {
            let outgoing = self.outgoing.as_ref().unwrap_or(incoming);
            vec![
                (outgoing.clone(), 1.0 - self.progress),
                (incoming.clone(), self.progress),
            ]
        } else {
            vec![(incoming.clone(), 1.0)]
        }
    }

    pub fn next_frame_ms(&self, now_ms: f64, framerate: f64) -> Option<f64> {
        if !self.animating {
            return None;
        }
        frame_deadline_ms(self.start_ms, self.dur_ms, now_ms, framerate)
    }
}

impl<T: Clone + PartialEq> Default for ElementFade<T> {
    fn default() -> Self {
        Self::new()
    }
}
