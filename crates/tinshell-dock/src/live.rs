//! Live applet value state, hover panel timelines and cross-fades.
use crate::config::{APPLET_BRIGHTNESS, APPLET_VOLUME};

use std::collections::BTreeMap;

use tinshell_applets::applets::brightness::{clamp_brightness, format_brightness_readout};
use tinshell_applets::applets::volume::{
    clamp_volume, format_volume_readout, volume_glyph, volume_ring_colour,
};
use tinshell_applets::domains::volume::{SpeakerKind, VolumeState};
use tinshell_draw::Paint;

use crate::clock::ClockState;
use crate::config::{DockConfig, FadeEasing};
use crate::input::PanelOrigin;
use crate::layout::DockGeometry;
use crate::panels::value_to_icon_centre_y;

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
const MAX_EASED_FRAMES_PER_TICK: usize = 512;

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

/// One continuous applet's live state and fades.
#[derive(Debug, Clone)]
pub struct LiveApplet {
    pub key: String,
    pub reading: f64,
    pub muted: bool,
    pub available: bool,
    pub kind: String,
    pub eased: EasedValue,
    eased_next_ms: Option<f64>,
    pub display: f64,
    pub target: f64,
    pub dragging: bool,
    external: Option<ExternalGlide>,
    pub settle: ReleaseSettle,
    pub ring_fade: ElementFade<Paint>,
    pub glyph_fade: ElementFade<String>,
    pub visible: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ExternalGlide {
    from: f64,
    start_ms: f64,
    dur_ms: f64,
}

/// Live icon data for one step applet.
#[derive(Debug, Clone, PartialEq)]
pub enum StepIcon {
    Performance {
        cpu: f64,
        ram: f64,
        temp: Option<f64>,
        gpu_colour: String,
    },
    Media {
        progress: f64,
        player: String,
        playing: bool,
    },
    Wifi {
        glyph: String,
        down_ring: f64,
        up_ring: f64,
    },
    Bluetooth {
        glyph: String,
        down_ring: f64,
        up_ring: f64,
    },
    Screengrab {
        recording: bool,
        blink_ms: f64,
        elapsed: String,
    },
    Keyboard,
    LockSession {
        inhibit: bool,
        dnd_enabled: bool,
    },
    Power {
        uptime: Option<String>,
    },
    Overflow {
        clock_fade: f64,
        caret_angle: f64,
        clock: ClockState,
        recording_pulse: Option<f64>,
    },
    None,
}

/// Draw inputs for one live applet sample.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveSample {
    pub value: f64,
    pub ring_fill: f64,
    pub growth: f64,
    pub dragging: bool,
    pub available: bool,
    pub muted: bool,
    pub ring_layers: Vec<(Paint, f64)>,
    pub glyph_layers: Vec<(String, f64)>,
}

fn snap_value(key: &str, value: f64) -> f64 {
    let clamped = if key == APPLET_VOLUME {
        clamp_volume(value)
    } else {
        clamp_brightness(value)
    };
    clamped.round().clamp(0.0, 100.0)
}

impl LiveApplet {
    pub fn new(
        key: &str,
        reading: f64,
        muted: bool,
        available: bool,
        kind: &str,
        now_ms: f64,
        config: &DockConfig,
    ) -> Self {
        let reading = if key == APPLET_VOLUME {
            clamp_volume(reading)
        } else {
            clamp_brightness(reading)
        };
        let mut eased = EasedValue::new();
        eased.adopt(reading);
        let target = snap_value(key, reading);
        let mut applet = Self {
            key: key.to_string(),
            reading,
            muted,
            available,
            kind: kind.to_string(),
            eased,
            eased_next_ms: None,
            display: target,
            target,
            dragging: false,
            external: None,
            settle: ReleaseSettle::new(),
            ring_fade: ElementFade::new(),
            glyph_fade: ElementFade::new(),
            visible: true,
        };
        applet.advance(now_ms, config, false, false, false);
        applet
    }

    pub fn from_volume(state: &VolumeState, now_ms: f64, config: &DockConfig) -> Self {
        Self::new(
            APPLET_VOLUME,
            state.volume,
            state.muted,
            state.available,
            state.kind.as_str(),
            now_ms,
            config,
        )
    }

    pub fn from_brightness(screen: f64, now_ms: f64, config: &DockConfig) -> Self {
        Self::new(APPLET_BRIGHTNESS, screen, false, true, "", now_ms, config)
    }

    pub fn current_value(&self, panel_open: bool) -> f64 {
        if panel_open {
            self.display
        } else {
            self.eased.value()
        }
    }

    /// Hand value control to a live drag and stop any backend glide or release
    /// settle from moving the slider under the pointer.
    pub fn begin_drag(&mut self) {
        self.dragging = true;
        self.external = None;
        self.settle.cancel();
    }

    pub fn end_drag(&mut self) {
        self.dragging = false;
    }

    fn ring_colour_state(&self, config: &DockConfig) -> Paint {
        if self.key == APPLET_VOLUME {
            let colours = &config.appearance.ring_colours;
            let by_type: BTreeMap<String, Paint> = colours
                .volume_by_type
                .iter()
                .map(|(name, colour)| (name.clone(), colour.paint()))
                .collect();
            let kind = SpeakerKind::parse(&self.kind).unwrap_or(SpeakerKind::Speaker);
            volume_ring_colour(kind, colours.volume.paint(), &by_type)
        } else {
            config.appearance.ring_colours.brightness.paint()
        }
    }

    fn glyph_state(&self, value: f64, config: &DockConfig) -> String {
        if self.key == APPLET_VOLUME {
            volume_glyph(value, self.muted, config.appearance.thresholds.volume_high).to_string()
        } else {
            config.appearance.icons.brightness.clone()
        }
    }

    fn advance_external(&mut self, now_ms: f64) -> bool {
        let Some(glide) = self.external else {
            return false;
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
        true
    }

    fn advance_eased(&mut self, now_ms: f64, config: &DockConfig) {
        let Some(mut due) = self.eased_next_ms else {
            return;
        };
        let interval = frame_interval_ms(config.timing.framerate);
        let mut steps = 0;
        while steps < MAX_EASED_FRAMES_PER_TICK {
            if now_ms + 1e-6 < due {
                break;
            }
            let moving = self.eased.advance(self.reading);
            if !moving {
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

    /// Advance one tick and refresh the element fades.
    pub fn advance(
        &mut self,
        now_ms: f64,
        config: &DockConfig,
        panel_open: bool,
        panel_closing: bool,
        panel_opening: bool,
    ) {
        if !self.visible {
            self.external = None;
            self.settle.cancel();
            self.eased_next_ms = None;
            return;
        }
        if panel_closing {
            self.external = None;
            self.settle.cancel();
        }
        if self.settle.is_held() && !panel_opening {
            self.settle.release_hold(now_ms, config);
        }
        if !self.dragging {
            if !self.settle.is_active() {
                self.advance_external(now_ms);
            }
            if self
                .settle
                .tick(&mut self.display, self.target, now_ms, config)
            {
                self.external = None;
            }
        }
        self.advance_eased(now_ms, config);
        let value = self.current_value(panel_open);
        let ring = self.ring_colour_state(config);
        let glyph = self.glyph_state(value, config);
        self.ring_fade.set_state(
            ring,
            now_ms,
            config.timing.fade_anim,
            config.timing.fade_easing,
        );
        self.glyph_fade.set_state(
            glyph,
            now_ms,
            config.timing.fade_anim,
            config.timing.fade_easing,
        );
        self.ring_fade.advance(now_ms);
        self.glyph_fade.advance(now_ms);
    }

    /// Apply a fresh reading from the backend.
    #[allow(clippy::too_many_arguments)]
    pub fn apply_reading(
        &mut self,
        reading: f64,
        muted: bool,
        available: bool,
        kind: &str,
        now_ms: f64,
        config: &DockConfig,
        panel_open: bool,
        panel_closing: bool,
    ) {
        let reading = if self.key == APPLET_VOLUME {
            clamp_volume(reading)
        } else {
            clamp_brightness(reading)
        };
        self.advance_external(now_ms);
        let old_target = self.target;
        self.reading = reading;
        self.muted = muted;
        self.available = available;
        self.kind = kind.to_string();
        if !self.dragging {
            let new_target = snap_value(&self.key, reading);
            self.target = new_target;
            if panel_open && !panel_closing && new_target != old_target {
                self.start_external(now_ms, config.timing.external_change.max(0.0));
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
        self.advance(now_ms, config, panel_open, panel_closing, false);
    }

    /// Start the per-frame release glide toward the quantized target.
    pub fn start_settle(&mut self, now_ms: f64, config: &DockConfig, defer: bool) {
        self.external = None;
        self.settle.start(now_ms, config, defer);
    }

    fn start_external(&mut self, now_ms: f64, dur_ms: f64) {
        if dur_ms <= 0.0 || !dur_ms.is_finite() || self.display == self.target {
            self.display = self.target;
            self.external = None;
            return;
        }
        self.external = Some(ExternalGlide {
            from: self.display,
            start_ms: now_ms,
            dur_ms,
        });
    }

    /// Opening a settled panel starts the icon at its value target.
    pub fn begin_open(&mut self, now_ms: f64, config: &DockConfig) {
        self.external = None;
        self.settle.cancel();
        self.target = snap_value(&self.key, self.reading);
        self.display = self.target;
        self.advance(now_ms, config, true, false, false);
    }

    /// Closing finished; drop the panel-driven display state.
    pub fn on_panel_closed(&mut self, now_ms: f64, config: &DockConfig) {
        self.dragging = false;
        self.external = None;
        self.settle.cancel();
        self.display = self.target;
        self.advance(now_ms, config, false, false, false);
    }

    pub fn next_deadline_ms(&self, now_ms: f64, config: &DockConfig) -> Option<f64> {
        if !self.visible {
            return None;
        }
        let framerate = config.timing.framerate;
        let external = self
            .external
            .and_then(|glide| frame_deadline_ms(glide.start_ms, glide.dur_ms, now_ms, framerate));
        let fade_ring = self.ring_fade.next_frame_ms(now_ms, framerate);
        let fade_glyph = self.glyph_fade.next_frame_ms(now_ms, framerate);
        [
            external,
            self.eased_next_ms,
            self.settle.next_deadline_ms(),
            fade_ring,
            fade_glyph,
        ]
        .into_iter()
        .flatten()
        .filter(|value| value.is_finite())
        .min_by(|a, b| a.total_cmp(b))
    }

    pub fn sample(
        &self,
        panel_open: bool,
        growth: f64,
        oh: f64,
        config: &DockConfig,
        geometry: &DockGeometry,
    ) -> LiveSample {
        let value = self.current_value(panel_open);
        let ring_fill = if panel_open {
            ring_fill_for(config, geometry, oh, value)
        } else {
            1.0
        };
        LiveSample {
            value,
            ring_fill,
            growth: if panel_open { growth } else { 0.0 },
            dragging: self.dragging,
            available: self.available,
            muted: self.muted,
            ring_layers: self.ring_fade.layers(),
            glyph_layers: self.glyph_fade.layers(),
        }
    }
}

/// Grown pill extent for one growth fraction, rounded like the renderer.
pub fn growth_oh(config: &DockConfig, growth: f64) -> f64 {
    let icon_size = config.layout.icon_size;
    let pill_height = config.layout.pill_height;
    (icon_size + growth.clamp(0.0, 1.0) * (pill_height - icon_size)).round()
}

/// Travel ring fill: retracts from 1 to 0 as the icon rises to its target.
pub fn ring_fill_for(config: &DockConfig, geometry: &DockGeometry, oh: f64, value: f64) -> f64 {
    let icon_size = config.layout.icon_size;
    let pill_height = config.layout.pill_height;
    let centre = value_to_icon_centre_y(config, geometry, value, 0.0, 100.0);
    let target_iy = (centre - icon_size / 2.0).round();
    let dock_icon_top = if geometry.grow_dir < 0 {
        pill_height - icon_size
    } else {
        0.0
    };
    let travel = (dock_icon_top - target_iy).abs();
    let risen = if travel > 0.001 {
        ((oh - icon_size) / travel).clamp(0.0, 1.0)
    } else {
        let range = (pill_height - icon_size).max(f64::EPSILON);
        ((oh - icon_size) / range).clamp(0.0, 1.0)
    };
    (1.0 - risen).max(0.0)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum GrowthPhase {
    Open,
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct GrowthAnim {
    from: f64,
    start_ms: f64,
    dur_ms: f64,
    phase: GrowthPhase,
}

/// Open/close pill timeline for the single open panel.
#[derive(Debug, Clone, PartialEq)]
pub struct PanelAnimation {
    pub name: Option<String>,
    pub growth: f64,
    anim: Option<GrowthAnim>,
    pub closing: bool,
    pub origin: PanelOrigin,
    pub leave_deadline_ms: Option<f64>,
}

impl Default for PanelAnimation {
    fn default() -> Self {
        Self {
            name: None,
            growth: 0.0,
            anim: None,
            closing: false,
            origin: PanelOrigin::Pointer,
            leave_deadline_ms: None,
        }
    }
}

impl PanelAnimation {
    fn new(name: &str, origin: PanelOrigin, now_ms: f64, pill_anim: f64) -> Self {
        let mut animation = Self {
            name: Some(name.to_string()),
            growth: 0.0,
            anim: None,
            closing: false,
            origin,
            leave_deadline_ms: None,
        };
        animation.start_open(now_ms, pill_anim);
        animation
    }

    pub fn start_open(&mut self, now_ms: f64, pill_anim: f64) {
        self.leave_deadline_ms = None;
        self.closing = false;
        if self.growth >= 1.0 {
            self.growth = 1.0;
            self.anim = None;
            return;
        }
        let dur_ms = (pill_anim.max(0.0)) * (1.0 - self.growth.clamp(0.0, 1.0));
        if dur_ms <= 0.0 || !now_ms.is_finite() {
            self.growth = 1.0;
            self.anim = None;
            return;
        }
        self.anim = Some(GrowthAnim {
            from: self.growth,
            start_ms: now_ms,
            dur_ms,
            phase: GrowthPhase::Open,
        });
    }

    pub fn reopen(&mut self, now_ms: f64, pill_anim: f64) {
        self.start_open(now_ms, pill_anim);
    }

    pub fn start_close(&mut self, now_ms: f64, pill_anim: f64) {
        self.leave_deadline_ms = None;
        self.closing = true;
        let dur_ms = pill_anim.max(0.0);
        if dur_ms <= 0.0 || !now_ms.is_finite() {
            self.growth = 0.0;
            self.anim = None;
            return;
        }
        self.anim = Some(GrowthAnim {
            from: self.growth,
            start_ms: now_ms,
            dur_ms,
            phase: GrowthPhase::Close,
        });
    }

    pub fn schedule_leave(&mut self, now_ms: f64, grace_ms: f64) {
        if self.closing || self.name.is_none() {
            return;
        }
        self.leave_deadline_ms = Some(now_ms + grace_ms.max(0.0));
    }

    pub fn cancel_leave(&mut self) {
        self.leave_deadline_ms = None;
    }

    pub fn is_animating(&self) -> bool {
        self.anim.is_some()
    }

    /// Advance growth for `now_ms`. True when a close animation finished.
    pub fn advance(&mut self, now_ms: f64) -> bool {
        let Some(anim) = self.anim else {
            return false;
        };
        let t = if anim.dur_ms <= 0.0 {
            1.0
        } else {
            ((now_ms - anim.start_ms) / anim.dur_ms).clamp(0.0, 1.0)
        };
        match anim.phase {
            GrowthPhase::Open => {
                self.growth = anim.from + t * (1.0 - anim.from);
                if t >= 1.0 {
                    self.growth = 1.0;
                    self.anim = None;
                }
                false
            }
            GrowthPhase::Close => {
                self.growth = anim.from * (1.0 - ease_cubic_in(t));
                if t >= 1.0 {
                    self.growth = 0.0;
                    self.anim = None;
                    return self.closing;
                }
                false
            }
        }
    }

    pub fn next_deadline_ms(&self, now_ms: f64, framerate: f64) -> Option<f64> {
        let growth = self
            .anim
            .and_then(|anim| frame_deadline_ms(anim.start_ms, anim.dur_ms, now_ms, framerate));
        [growth, self.leave_deadline_ms]
            .into_iter()
            .flatten()
            .filter(|value| value.is_finite())
            .min_by(|a, b| a.total_cmp(b))
    }
}

/// Result of a panel open request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelOpenOutcome {
    Opened,
    Reopened,
    AlreadyOpen,
}

/// Outcome of one live timeline tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveTick {
    pub close_finished: Vec<String>,
}

/// Live applet state and the active panel animation.
#[derive(Debug, Default)]
pub struct LiveState {
    pub applets: BTreeMap<String, LiveApplet>,
    pub panel: PanelAnimation,
    pub closing_panels: BTreeMap<String, PanelAnimation>,
}

impl LiveState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn has_applet(&self, key: &str) -> bool {
        self.applets.contains_key(key)
    }

    pub fn applet(&self, key: &str) -> Option<&LiveApplet> {
        self.applets.get(key)
    }

    pub fn applet_mut(&mut self, key: &str) -> Option<&mut LiveApplet> {
        self.applets.get_mut(key)
    }

    pub fn open_panel(
        &mut self,
        name: &str,
        origin: PanelOrigin,
        now_ms: f64,
        config: &DockConfig,
    ) -> PanelOpenOutcome {
        let now = now_ms;
        if self.panel.name.as_deref() == Some(name) {
            if origin == PanelOrigin::Touch {
                self.panel.origin = PanelOrigin::Touch;
            }
            if self.panel.closing {
                self.panel.reopen(now, config.timing.pill_anim.max(0.0));
                if let Some(applet) = self.applets.get_mut(name) {
                    applet.begin_open(now, config);
                }
                return PanelOpenOutcome::Reopened;
            }
            self.panel.cancel_leave();
            return PanelOpenOutcome::AlreadyOpen;
        }
        if let Some(mut existing) = self.closing_panels.remove(name) {
            self.retire_active_panel(now, config);
            if origin == PanelOrigin::Touch {
                existing.origin = PanelOrigin::Touch;
            }
            existing.leave_deadline_ms = None;
            existing.reopen(now, config.timing.pill_anim.max(0.0));
            self.panel = existing;
            if let Some(applet) = self.applets.get_mut(name) {
                applet.begin_open(now, config);
            }
            return PanelOpenOutcome::Reopened;
        }
        self.retire_active_panel(now, config);
        self.panel = PanelAnimation::new(name, origin, now, config.timing.pill_anim.max(0.0));
        if let Some(applet) = self.applets.get_mut(name) {
            applet.begin_open(now, config);
        }
        PanelOpenOutcome::Opened
    }

    fn retire_active_panel(&mut self, now_ms: f64, config: &DockConfig) -> Option<String> {
        let mut current = std::mem::take(&mut self.panel);
        let name = current.name.clone()?;
        current.leave_deadline_ms = None;
        if !current.closing {
            current.start_close(now_ms, config.timing.pill_anim.max(0.0));
        }
        self.closing_panels.insert(name, current);
        None
    }

    pub fn active_panel_name(&self) -> Option<String> {
        self.panel.name.clone()
    }

    pub fn panel_growth(&self, name: &str) -> Option<f64> {
        if self.panel.name.as_deref() == Some(name) {
            return Some(self.panel.growth);
        }
        self.closing_panels.get(name).map(|panel| panel.growth)
    }

    pub fn panel_growths(&self) -> Vec<(String, f64)> {
        let mut growths = Vec::new();
        if let Some(name) = &self.panel.name {
            growths.push((name.clone(), self.panel.growth));
        }
        for (name, panel) in &self.closing_panels {
            growths.push((name.clone(), panel.growth));
        }
        growths
    }

    pub fn clear_panel(&mut self, name: &str, now_ms: f64, config: &DockConfig) {
        let active_match = self.panel.name.as_deref() == Some(name);
        let closing = self.closing_panels.remove(name);
        if !active_match && closing.is_none() {
            return;
        }
        if active_match {
            self.panel = PanelAnimation::default();
        }
        if let Some(applet) = self.applets.get_mut(name) {
            applet.on_panel_closed(now_ms, config);
        }
    }

    pub fn schedule_leave(&mut self, name: &str, now_ms: f64, grace_ms: f64) {
        if self.panel.name.as_deref() == Some(name) && self.panel.origin == PanelOrigin::Pointer {
            self.panel.schedule_leave(now_ms, grace_ms);
        }
    }

    /// Arm the leave grace for a panel whose auto-close timer fired. Tablet
    /// and touch panels never see a pointer leave, so they use the same grace
    /// and close animation the pointer path runs.
    pub fn schedule_auto_close_leave(&mut self, now_ms: f64, grace_ms: f64) {
        if self.panel.name.is_some() {
            self.panel.schedule_leave(now_ms, grace_ms);
        }
    }

    pub fn cancel_leave(&mut self, name: &str) {
        if self.panel.name.as_deref() == Some(name) {
            self.panel.cancel_leave();
        }
    }

    pub fn panel_opening(&self, name: &str) -> bool {
        self.panel.name.as_deref() == Some(name) && !self.panel.closing && self.panel.is_animating()
    }

    pub fn is_closing(&self, name: &str) -> bool {
        (self.panel.name.as_deref() == Some(name) && self.panel.closing)
            || self.closing_panels.contains_key(name)
    }

    pub fn panel_open(&self, name: &str) -> bool {
        self.panel.name.as_deref() == Some(name) || self.closing_panels.contains_key(name)
    }

    pub fn close_finished(&mut self) -> Option<String> {
        if self.panel.closing && self.panel.anim.is_none() && self.panel.growth <= 0.0 {
            return self.panel.name.take();
        }
        None
    }

    pub fn tick(&mut self, now_ms: f64, config: &DockConfig) -> LiveTick {
        let now = now_ms;
        let mut close_finished = Vec::new();
        if self.panel.name.is_some() {
            if self
                .panel
                .leave_deadline_ms
                .is_some_and(|deadline| now >= deadline)
                && !self.panel.closing
            {
                self.panel
                    .start_close(now, config.timing.pill_anim.max(0.0));
            }
            let finished = self.panel.advance(now);
            if (finished || !self.panel.is_animating()) && self.panel.closing {
                if let Some(finished_name) = self.panel.name.take() {
                    if let Some(applet) = self.applets.get_mut(&finished_name) {
                        applet.on_panel_closed(now, config);
                    }
                    close_finished.push(finished_name);
                }
                self.panel = PanelAnimation::default();
            }
        }
        let closing_names: Vec<String> = self.closing_panels.keys().cloned().collect();
        for key in closing_names {
            let finished = self
                .closing_panels
                .get_mut(&key)
                .is_some_and(|panel| panel.advance(now));
            let idle = self
                .closing_panels
                .get(&key)
                .is_some_and(|panel| !panel.is_animating());
            if finished || idle {
                self.closing_panels.remove(&key);
                if let Some(applet) = self.applets.get_mut(&key) {
                    applet.on_panel_closed(now, config);
                }
                close_finished.push(key);
            }
        }
        let panel_name = self.panel.name.clone();
        let panel_closing = self.panel.closing;
        let panel_opening = !panel_closing && self.panel.is_animating();
        for (name, applet) in &mut self.applets {
            let active = panel_name.as_deref() == Some(name.as_str());
            let retiring = self.closing_panels.contains_key(name.as_str());
            let open = active || retiring;
            let closing = (active && panel_closing) || retiring;
            let opening = active && panel_opening;
            applet.advance(now, config, open, closing, opening);
        }
        LiveTick { close_finished }
    }

    pub fn next_deadline_ms(&self, now_ms: f64, config: &DockConfig) -> Option<f64> {
        let framerate = config.timing.framerate;
        let mut earliest: Option<f64> = None;
        let mut consider = |deadline: Option<f64>| {
            if let Some(value) = deadline.filter(|value| value.is_finite()) {
                earliest = Some(earliest.map_or(value, |current| current.min(value)));
            }
        };
        consider(self.panel.next_deadline_ms(now_ms, framerate));
        for panel in self.closing_panels.values() {
            consider(panel.next_deadline_ms(now_ms, framerate));
        }
        for applet in self.applets.values() {
            consider(applet.next_deadline_ms(now_ms, config));
        }
        earliest
    }
}

/// Debug snapshot of one applet's live state.
pub fn live_debug_line(
    name: &str,
    applet: &LiveApplet,
    panel: &PanelAnimation,
    config: &DockConfig,
    geometry: &DockGeometry,
) -> String {
    let panel_open = panel.name.as_deref() == Some(name);
    let growth = if panel_open { panel.growth } else { 0.0 };
    let oh = {
        let icon_size = config.layout.icon_size;
        let pill_height = config.layout.pill_height;
        (icon_size + growth * (pill_height - icon_size)).round()
    };
    let sample = applet.sample(panel_open, growth, oh, config, geometry);
    let readout = if name == APPLET_VOLUME {
        format_volume_readout(sample.value)
    } else {
        format_brightness_readout(sample.value)
    };
    format!(
        "{name} reading={:.1} value={:.1} readout={readout} available={} muted={} kind={} panelOpen={} phase={} growth={:.3} oh={:.0} ringFill={:.3} display={:.1} target={:.1} eased={:.1} ringFade={:.3} glyphFade={:.3} leaveDeadline={}",
        applet.reading,
        sample.value,
        applet.available,
        applet.muted,
        applet.kind,
        panel_open,
        if panel_open {
            if panel.closing {
                "close"
            } else if panel.is_animating() {
                "open"
            } else {
                "open-settled"
            }
        } else {
            "closed"
        },
        growth,
        oh,
        sample.ring_fill,
        applet.display,
        applet.target,
        applet.eased.value(),
        if applet.ring_fade.is_animating() {
            applet.ring_fade.progress()
        } else {
            1.0
        },
        if applet.glyph_fade.is_animating() {
            applet.glyph_fade.progress()
        } else {
            1.0
        },
        panel
            .leave_deadline_ms
            .map(|deadline| format!("{deadline:.0}"))
            .unwrap_or_else(|| "none".to_string())
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easings_match_shipped_curves() {
        assert!((ease_cubic_in(0.5) - 0.125).abs() < 1e-12);
        assert!((ease_quad_in_out(0.25) - 0.125).abs() < 1e-12);
        assert!((ease_quad_in_out(0.5) - 0.5).abs() < 1e-12);
        assert!((ease_quad_in_out(0.75) - 0.875).abs() < 1e-12);
        assert!((ease_out_cubic(0.5) - 0.875).abs() < 1e-12);
        assert!((fade_ease(FadeEasing::EaseInOut, 0.5) - 0.5).abs() < 1e-12);
        assert_eq!(fade_ease(FadeEasing::Linear, 0.25), 0.25);
    }

    #[test]
    fn eased_value_moves_thirty_percent_and_snaps_within_epsilon() {
        let mut eased = EasedValue::new();
        assert!(!eased.seeded());
        assert!(!eased.advance(100.0));
        assert!(eased.seeded());
        assert_eq!(eased.value(), 100.0);
        assert!(eased.behind(40.0));
        assert!(eased.advance(40.0));
        assert!((eased.value() - 82.0).abs() < 1e-9);
        assert!(eased.advance(40.0));
        assert!((eased.value() - 69.4).abs() < 1e-9);
        let mut settled = false;
        for _ in 0..40 {
            if !eased.advance(40.0) {
                settled = true;
                break;
            }
        }
        assert!(settled);
        assert_eq!(eased.value(), 40.0);
        assert!(!eased.behind(40.0));
        assert!(!eased.advance(f64::NAN));
    }

    #[test]
    fn value_tick_walks_between_readings_at_framerate_and_settles() {
        let config = DockConfig::default();
        let mut tick = ValueTick::new(1.0);
        tick.update(Some(60.0), true, 0.0, &config);
        assert_eq!(tick.value(), 60.0);
        assert!(!tick.is_animating());
        assert!(tick.next_deadline_ms().is_none());

        tick.update(Some(70.0), true, 100.0, &config);
        assert!(tick.is_animating());
        let deadline = tick.next_deadline_ms().expect("walk deadline");
        assert!((deadline - (100.0 + 1000.0 / config.timing.framerate)).abs() < 1e-6);
        let mut now = 100.0;
        tick.advance(now, &config);
        let mut previous = tick.value();
        let mut saw_intermediate = false;
        let mut frames = 0;
        while let Some(next) = tick.next_deadline_ms() {
            now = next;
            let changed = tick.advance(now, &config);
            if changed && tick.value() > previous && tick.value() < 70.0 {
                saw_intermediate = true;
            }
            previous = tick.value();
            frames += 1;
            assert!(frames < 1_000, "walk did not settle");
        }
        assert!(saw_intermediate);
        assert_eq!(
            frames, 100,
            "v1 smoother 60fps walk of 10 units settles in 100 frames"
        );
        assert!((1_700.0..1_800.0).contains(&now));
        assert_eq!(tick.value(), 70.0);
        assert!(!tick.is_animating());
        assert!(tick.next_deadline_ms().is_none());
    }

    #[test]
    fn value_tick_matches_v1_probe_rise_and_fall_frames() {
        let config = DockConfig::default();
        let mut tick = ValueTick::new(1.0);
        tick.update(None, true, 0.0, &config);
        tick.update(Some(40.0), true, 0.0, &config);
        tick.update(Some(70.0), true, 0.0, &config);
        let mut rise = Vec::new();
        let mut now = tick.next_deadline_ms().unwrap() - 1000.0 / 60.0;
        while let Some(deadline) = tick.next_deadline_ms() {
            now = deadline;
            tick.advance(now, &config);
            rise.push(tick.value());
        }
        assert_eq!(rise.len(), 143);
        for (got, want) in rise
            .iter()
            .zip([40.757793, 41.496445, 42.216438, 42.918245])
        {
            assert!((got - want).abs() < 1e-6, "rise frame {got} != {want}");
        }
        assert_eq!(tick.value(), 70.0);

        let fall_start = now;
        tick.update(Some(50.0), true, fall_start, &config);
        let mut fall = Vec::new();
        while let Some(deadline) = tick.next_deadline_ms() {
            now = deadline;
            tick.advance(now, &config);
            fall.push(tick.value());
        }
        assert_eq!(fall.len(), 127);
        for (got, want) in fall.iter().zip([69.494805, 69.00237, 68.522375, 68.054504]) {
            assert!((got - want).abs() < 1e-6, "fall frame {got} != {want}");
        }
        assert!((now - fall_start - 127.0 * 1000.0 / 60.0).abs() < 1e-3);
        assert_eq!(tick.value(), 50.0);
    }

    #[test]
    fn value_tick_late_tick_advances_one_v1_frame_and_rebases() {
        let config = DockConfig::default();
        let factor = 1.0 - 0.01_f64.powf(1.0 / 180.0);
        let mut tick = ValueTick::new(1.0);
        tick.update(Some(60.0), true, 0.0, &config);
        tick.update(Some(70.0), true, 0.0, &config);
        assert!(tick.advance(100.0, &config));
        assert!((tick.value() - (60.0 + 10.0 * factor)).abs() < 1e-9);
        assert!((tick.next_deadline_ms().unwrap() - (100.0 + 1000.0 / 60.0)).abs() < 1e-6);
        assert!(!tick.advance(110.0, &config));

        let mut ring = RingSmoother::new();
        ring.kick(10.0, 0.0, &config, 3000.0, 2.0, true);
        ring.kick(20.0, 0.0, &config, 3000.0, 2.0, true);
        assert!(ring.tick(100.0, &config, 3000.0, true));
        assert!((ring.value() - (10.0 + 10.0 * factor)).abs() < 1e-9);
        assert!((ring.next_deadline_ms().unwrap() - (100.0 + 1000.0 / 60.0)).abs() < 1e-6);
        assert!(!ring.tick(110.0, &config, 3000.0, true));
    }

    #[test]
    fn value_tick_deadband_absence_hidden_and_zero_duration() {
        let config = DockConfig::default();
        let mut tick = ValueTick::new(1.0);
        tick.update(Some(50.0), true, 0.0, &config);
        tick.update(Some(50.6), true, 0.0, &config);
        assert!(!tick.is_animating());
        tick.update(Some(52.6), true, 0.0, &config);
        assert!(tick.is_animating());
        let mut now = tick.next_deadline_ms().unwrap();
        tick.advance(now, &config);
        for _ in 1..5 {
            now = tick.next_deadline_ms().unwrap();
            tick.advance(now, &config);
        }
        let mid = tick.value();
        assert!(mid > 50.0 && mid < 52.6);

        tick.update(None, true, now, &config);
        assert_eq!(tick.value(), mid);
        tick.set_visible(false);
        assert!(tick.next_deadline_ms().is_none());
        let hidden = tick.value();
        tick.advance(now + 1_000.0, &config);
        assert_eq!(tick.value(), hidden);
        tick.update(Some(90.0), false, now, &config);
        assert!(tick.next_deadline_ms().is_none());
        tick.update(Some(90.0), true, now, &config);
        assert!(tick.is_animating());
        for _ in 0..1_000 {
            let Some(next) = tick.next_deadline_ms() else {
                break;
            };
            now = next;
            tick.advance(now, &config);
        }
        assert_eq!(tick.value(), 90.0);
        assert!(!tick.is_animating());

        let mut slow = DockConfig::default();
        slow.timing.tick_anim = 600.0;
        slow.timing.framerate = 30.0;
        let mut timed = ValueTick::new(1.0);
        timed.update(Some(10.0), true, 0.0, &slow);
        timed.update(Some(20.0), true, 0.0, &slow);
        assert_eq!(timed.next_deadline_ms(), Some(1000.0 / 30.0));
        let mut frames = 0;
        let mut now;
        while let Some(next) = timed.next_deadline_ms() {
            now = next;
            timed.advance(now, &slow);
            frames += 1;
            assert!(frames < 500);
        }
        assert_eq!(timed.value(), 20.0);
        assert!(frames > 1);

        let mut snap = DockConfig::default();
        snap.timing.tick_anim = 0.0;
        let mut tick = ValueTick::new(1.0);
        tick.update(Some(10.0), true, 0.0, &snap);
        tick.update(Some(90.0), true, 0.0, &snap);
        assert_eq!(tick.value(), 90.0);
        assert!(!tick.is_animating());
        assert!(tick.next_deadline_ms().is_none());
    }

    #[test]
    fn element_fade_cross_fades_with_eased_progress_and_settles() {
        let mut fade = ElementFade::new();
        fade.set_state("a", 0.0, 180.0, FadeEasing::EaseOut);
        assert_eq!(fade.layers(), vec![("a", 1.0)]);
        assert!(!fade.is_animating());
        fade.set_state("b", 1000.0, 180.0, FadeEasing::EaseOut);
        assert!(fade.is_animating());
        assert_eq!(fade.progress(), 0.0);
        assert_eq!(fade.layers(), vec![("a", 1.0), ("b", 0.0)]);
        fade.advance(1090.0);
        let progress = fade.progress();
        assert!((progress - 0.875).abs() < 1e-12);
        let layers = fade.layers();
        assert_eq!(layers[0].0, "a");
        assert!((layers[0].1 - 0.125).abs() < 1e-12);
        assert_eq!(layers[1].0, "b");
        assert!((layers[1].1 - 0.875).abs() < 1e-12);
        fade.advance(1180.0);
        assert!(!fade.is_animating());
        assert_eq!(fade.layers(), vec![("b", 1.0)]);
    }

    #[test]
    fn zero_fade_duration_settles_immediately() {
        let mut fade = ElementFade::new();
        fade.set_state(1, 0.0, 0.0, FadeEasing::EaseOut);
        fade.set_state(2, 10.0, 0.0, FadeEasing::EaseOut);
        assert!(!fade.is_animating());
        assert_eq!(fade.layers(), vec![(2, 1.0)]);
    }

    #[test]
    fn frame_deadline_follows_framerate_and_clamps_to_end() {
        assert_eq!(
            frame_deadline_ms(0.0, 300.0, 0.0, 60.0),
            Some(1000.0 / 60.0)
        );
        let next = frame_deadline_ms(0.0, 300.0, 20.0, 60.0).unwrap();
        assert!((next - 2000.0 / 60.0).abs() < 1e-9);
        assert_eq!(frame_deadline_ms(0.0, 300.0, 299.0, 60.0), Some(300.0));
        assert_eq!(frame_deadline_ms(0.0, 300.0, 300.0, 60.0), None);
        assert_eq!(frame_deadline_ms(0.0, 100.0, 0.0, 0.0), Some(100.0));
    }

    #[test]
    fn panel_animation_opens_linearly_and_closes_with_cubic_ease_in() {
        let mut panel = PanelAnimation::new("volume", PanelOrigin::Pointer, 0.0, 300.0);
        assert_eq!(panel.growth, 0.0);
        assert!(!panel.advance(150.0));
        assert!((panel.growth - 0.5).abs() < 1e-12);
        assert!(!panel.advance(300.0));
        assert_eq!(panel.growth, 1.0);
        assert!(!panel.is_animating());
        panel.start_close(2000.0, 300.0);
        assert!(panel.closing);
        assert!(!panel.advance(2150.0));
        assert!((panel.growth - (1.0 - 0.125)).abs() < 1e-12);
        assert!(panel.advance(2300.0));
        assert_eq!(panel.growth, 0.0);
        assert!(!panel.is_animating());
    }

    #[test]
    fn release_settle_walks_forty_percent_per_frame_and_defers_while_opening() {
        let config = DockConfig::default();
        let mut applet = LiveApplet::new("volume", 50.0, false, true, "speaker", 0.0, &config);
        applet.display = 57.4;
        applet.target = 57.0;
        applet.start_settle(0.0, &config, true);
        applet.advance(16.0, &config, true, false, true);
        assert_eq!(applet.display, 57.4, "held while the panel opens");
        applet.advance(300.0, &config, true, false, false);
        assert_eq!(applet.display, 57.4);
        let mut now = 300.0;
        let mut intermediate = 0usize;
        let mut previous = applet.display;
        while let Some(deadline) = applet.next_deadline_ms(now, &config) {
            now = deadline;
            applet.advance(now, &config, true, false, false);
            assert!(applet.display <= previous + 1e-9);
            if (applet.display - 57.0).abs() > 0.05 {
                assert!(applet.display > 57.0);
                intermediate += 1;
            }
            previous = applet.display;
        }
        assert!(intermediate >= 2, "only {intermediate} settle frames");
        assert_eq!(applet.display, 57.0);
    }

    #[test]
    fn ring_smoother_glides_over_poll_duration_with_deadband() {
        let mut config = DockConfig::default();
        config.timing.poll.insert("cpu".to_string(), 3000.0);
        let mut smoother = RingSmoother::new();
        smoother.kick(40.0, 0.0, &config, 3000.0, 2.0, true);
        assert_eq!(smoother.value(), 40.0);
        assert!(!smoother.is_running());
        smoother.kick(41.5, 0.0, &config, 3000.0, 2.0, true);
        assert!(!smoother.is_running(), "inside the 2.0 deadband");
        smoother.kick(60.0, 100.0, &config, 3000.0, 2.0, true);
        assert!(smoother.is_running());
        let mut frames = 0usize;
        let mut previous = smoother.value();
        let mut intermediate = 0usize;
        while let Some(next) = smoother.next_deadline_ms() {
            smoother.tick(next, &config, 3000.0, true);
            if smoother.value() < 60.0 && smoother.value() > previous {
                intermediate += 1;
            }
            previous = smoother.value();
            frames += 1;
            assert!(frames < 1000);
        }
        assert!(intermediate >= 5);
        assert_eq!(smoother.value(), 60.0);
        assert!(frames > 30, "poll-duration glide took only {frames} frames");
    }

    #[test]
    fn ring_smoother_decays_to_zero_and_restarts_over_frames() {
        let config = DockConfig::default();
        let mut smoother = RingSmoother::new();
        smoother.kick(10.0, 0.0, &config, 3000.0, 2.0, true);
        assert_eq!(smoother.value(), 10.0);
        assert!(!smoother.is_running());
        smoother.kick(0.0, 1500.0, &config, 3000.0, 2.0, true);
        assert_eq!(smoother.value(), 10.0, "zero target must not snap on kick");
        assert!(smoother.is_running());
        assert!(smoother.next_deadline_ms().is_some());
        let mut frames = 0usize;
        let mut intermediate = 0usize;
        while let Some(next) = smoother.next_deadline_ms() {
            smoother.tick(next, &config, 3000.0, true);
            let value = smoother.value();
            assert!((0.0..=10.0).contains(&value));
            if value > 0.0 && value < 10.0 {
                intermediate += 1;
            }
            frames += 1;
            assert!(frames < 1000);
        }
        assert!(intermediate >= 3, "decay only had {intermediate} frames");
        assert_eq!(smoother.value(), 0.0);
        assert!(!smoother.is_running());
        assert!(smoother.next_deadline_ms().is_none());

        smoother.kick(40.0, 3000.0, &config, 3000.0, 2.0, true);
        assert_eq!(
            smoother.value(),
            0.0,
            "zero to nonzero must start on a frame"
        );
        assert!(smoother.is_running());
        let first = smoother.next_deadline_ms().unwrap();
        smoother.tick(first, &config, 3000.0, true);
        let first_value = smoother.value();
        assert!(first_value > 0.0 && first_value < 40.0);
        let mut rise_frames = 0usize;
        while let Some(next) = smoother.next_deadline_ms() {
            smoother.tick(next, &config, 3000.0, true);
            rise_frames += 1;
            assert!(rise_frames < 1000);
        }
        assert_eq!(smoother.value(), 40.0);
        assert!(rise_frames > 3);
    }

    #[test]
    fn ring_smoother_decays_small_zero_and_handles_rapid_target_changes() {
        let config = DockConfig::default();
        let mut smoother = RingSmoother::new();
        smoother.kick(2.0, 0.0, &config, 3000.0, 2.0, true);
        smoother.kick(0.0, 1500.0, &config, 3000.0, 2.0, true);
        assert!(smoother.is_running());
        assert_eq!(smoother.value(), 2.0);
        let first = smoother.next_deadline_ms().unwrap();
        smoother.tick(first, &config, 3000.0, true);
        assert!(smoother.value() > 0.0 && smoother.value() < 2.0);
        while let Some(next) = smoother.next_deadline_ms() {
            smoother.tick(next, &config, 3000.0, true);
        }
        assert_eq!(smoother.value(), 0.0);

        smoother.kick(80.0, 4000.0, &config, 3000.0, 2.0, true);
        let mid_deadline = smoother.next_deadline_ms().unwrap();
        smoother.tick(mid_deadline, &config, 3000.0, true);
        let mid = smoother.value();
        assert!(mid > 0.0 && mid < 80.0);
        smoother.kick(20.0, mid_deadline + 1.0, &config, 3000.0, 2.0, true);
        assert_eq!(smoother.value(), mid, "rapid retarget keeps current frame");
        assert!(smoother.is_running());
        let next = smoother.next_deadline_ms().unwrap();
        smoother.tick(next, &config, 3000.0, true);
        let toward = smoother.value();
        assert!(toward > mid && toward < 20.0, "retarget glides toward 20");
        smoother.kick(0.0, next + 1.0, &config, 3000.0, 2.0, true);
        assert_eq!(smoother.value(), toward, "reversing to zero does not snap");
        let reverse = smoother.next_deadline_ms().unwrap();
        smoother.tick(reverse, &config, 3000.0, true);
        let after = smoother.value();
        assert!(after > 0.0 && after < toward, "reversal glides down");
        while let Some(deadline) = smoother.next_deadline_ms() {
            smoother.tick(deadline, &config, 3000.0, true);
        }
        assert_eq!(smoother.value(), 0.0);
        assert!(!smoother.is_running());
    }

    #[test]
    fn spinner_turns_every_2500ms_and_eases_back_over_250ms() {
        let mut spinner = SpinnerState::new();
        spinner.set_spinning(true, 0.0);
        assert!(spinner.is_active());
        assert_eq!(spinner.next_deadline_ms(0.0, 60.0), Some(1000.0 / 60.0));
        spinner.tick(SPIN_TURN_MS);
        let turned = spinner.angle();
        assert!((turned - std::f64::consts::TAU).abs() < 1e-9 || turned > 0.0);
        assert!(turned > 6.0);
        spinner.set_spinning(false, SPIN_TURN_MS);
        let start = spinner.angle();
        spinner.tick(SPIN_TURN_MS + SPIN_EASE_BACK_MS / 2.0);
        assert!(spinner.angle() != start);
        assert!(spinner.is_active());
        spinner.tick(SPIN_TURN_MS + SPIN_EASE_BACK_MS);
        assert_eq!(spinner.angle(), 0.0);
        assert!(!spinner.is_active());
        assert!(
            spinner
                .next_deadline_ms(SPIN_TURN_MS + SPIN_EASE_BACK_MS, 60.0)
                .is_none()
        );
    }

    #[test]
    fn ring_fill_retracts_with_panel_growth_when_target_equals_dock_origin() {
        let config = DockConfig::default();
        let icon = config.layout.icon_size;
        let pill = config.layout.pill_height;
        for position in [
            "bottom-middle",
            "bottom-left",
            "bottom-right",
            "top-middle",
            "top-left",
            "top-right",
            "left-middle",
            "left-top",
            "left-bottom",
            "right-middle",
            "right-top",
            "right-bottom",
        ] {
            let geometry = crate::layout::dock_geometry(position, &config.layout);
            assert!((ring_fill_for(&config, &geometry, icon, 0.0) - 1.0).abs() < 1e-9);
            let mid = growth_oh(&config, 0.5);
            let mid_fill = ring_fill_for(&config, &geometry, mid, 0.0);
            assert!(
                (mid_fill - 0.5).abs() < 0.01,
                "{position}: target at origin must follow panel growth, got {mid_fill}"
            );
            assert!(
                ring_fill_for(&config, &geometry, pill, 0.0) < 0.001,
                "{position}: ring must retract at full growth"
            );

            // Moving values keep the travel mapping: a closer target retracts
            // the ring before the pill reaches full height.
            let moving = ring_fill_for(&config, &geometry, mid, 50.0);
            assert!(
                moving < mid_fill,
                "{position}: moving target should retract sooner, got {moving} vs {mid_fill}"
            );
            assert!(ring_fill_for(&config, &geometry, pill, 100.0) < 0.001);
        }
    }

    #[test]
    fn panel_reopen_reverses_from_current_growth() {
        let mut panel = PanelAnimation::new("volume", PanelOrigin::Pointer, 0.0, 300.0);
        panel.advance(300.0);
        panel.start_close(1000.0, 300.0);
        panel.advance(1150.0);
        let mid = panel.growth;
        assert!((mid - 0.875).abs() < 1e-12);
        panel.reopen(1150.0, 300.0);
        assert!(!panel.closing);
        let dur = 300.0 * (1.0 - mid);
        assert!(!panel.advance(1150.0 + dur / 2.0));
        assert!((panel.growth - (mid + 0.5 * (1.0 - mid))).abs() < 1e-12);
        panel.advance(1150.0 + dur);
        assert_eq!(panel.growth, 1.0);
    }
}
