//! Live applet state fed by the applets backend.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use serde_json::Value;
use tinshell_applets::Backend;
use tinshell_applets::applets::battery::ChargeCounter;
use tinshell_applets::domains::battery::battery_ac_state;
use tinshell_ipc::applets::AppletEnvelope;
use tinshell_ui::TextBuffer;

use crate::clock::ReadoutSource;
use crate::config::{ConfigColour, DockConfig};
use crate::input::PanelOrigin;
use crate::layout::{Axis, DockGeometry};
use crate::live::{
    EasedValue, ElementFade, ReleaseSettle, RingSmoother, SPIN_EASE_BACK_MS, SPIN_TURN_MS,
    StepIcon, ValueTick, ease_out_cubic, ease_quad_in_out, frame_deadline_ms, frame_interval_ms,
};
use crate::panels::{icon_centre_y_to_value, value_to_icon_centre_y};
use crate::runner::ExternalRunner;

fn value_of<F>(envelope: AppletEnvelope, read: F) -> Option<Value>
where
    F: FnOnce(&Value) -> Option<Value>,
{
    match envelope {
        AppletEnvelope::Ok(value) => read(&value).or(Some(value)),
        AppletEnvelope::Error(_) => None,
    }
}

fn event_values(value: &Value) -> Vec<Value> {
    value
        .get("event")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_else(|| vec![value.clone()])
}

fn option_f64_changed(before: Option<f64>, after: Option<f64>) -> bool {
    match (before, after) {
        (None, None) => false,
        (Some(a), Some(b)) => (a - b).abs() > f64::EPSILON,
        _ => true,
    }
}

fn call_ok(backend: &mut Backend, domain: &str, member: &str, args: &[Value]) -> Option<Value> {
    value_of(backend.call(domain, member, args), |value| {
        Some(value.clone())
    })
}

fn call_str(backend: &mut Backend, domain: &str, member: &str, args: &[Value]) -> Option<String> {
    match backend.call(domain, member, args) {
        AppletEnvelope::Ok(Value::String(text)) => Some(text),
        _ => None,
    }
}

fn call_bool(backend: &mut Backend, domain: &str, member: &str, args: &[Value]) -> Option<bool> {
    match backend.call(domain, member, args) {
        AppletEnvelope::Ok(Value::Bool(value)) => Some(value),
        _ => None,
    }
}

/// Close animation for one step applet.
#[derive(Debug, Clone, Copy, PartialEq)]
struct StepAnim {
    from: f64,
    to: f64,
    start_ms: f64,
    dur_ms: f64,
    commit: bool,
}

/// Live step selector animation state shared by step applets.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StepLive {
    pub display: f64,
    pub target: f64,
    anim: Option<StepAnim>,
    pub spin_index: Option<usize>,
    pub spin_angle: f64,
    spin_active: bool,
    spin_ease_from: f64,
    spin_ease_to: f64,
    spin_ease_start_ms: f64,
    spin_last_ms: f64,
    spinning: bool,
}

impl StepLive {
    pub fn new(step: usize) -> Self {
        Self {
            display: step as f64,
            target: step as f64,
            ..Self::default()
        }
    }

    pub fn is_animating(&self) -> bool {
        self.anim.is_some() || self.spinning
    }

    pub fn start_external(&mut self, step: usize, now_ms: f64, dur_ms: f64) {
        let to = step as f64;
        // A pending snap keeps its commit; external changes wait for it.
        if self.anim.is_some_and(|anim| anim.commit) {
            self.target = to;
            return;
        }
        let same_target = (self.target - to).abs() < 0.001;
        self.target = to;
        if same_target {
            if self.anim.is_none() && (self.display - to).abs() > 0.001 {
                self.start_external_glide(now_ms, dur_ms);
            }
            return;
        }
        self.start_external_glide(now_ms, dur_ms);
    }

    fn start_external_glide(&mut self, now_ms: f64, dur_ms: f64) {
        let to = self.target;
        if dur_ms <= 0.0 || !now_ms.is_finite() || (self.display - to).abs() <= 0.001 {
            self.display = to;
            self.anim = None;
            return;
        }
        self.anim = Some(StepAnim {
            from: self.display,
            to,
            start_ms: now_ms,
            dur_ms,
            commit: false,
        });
    }

    pub fn start_snap(&mut self, step: usize, now_ms: f64, dur_ms: f64) {
        let to = step as f64;
        self.target = to;
        if dur_ms <= 0.0 || !now_ms.is_finite() {
            self.display = to;
            self.anim = None;
            return;
        }
        self.anim = Some(StepAnim {
            from: self.display,
            to,
            start_ms: now_ms,
            dur_ms,
            commit: true,
        });
    }

    pub fn set_direct(&mut self, step: usize) {
        self.display = step as f64;
        self.target = step as f64;
        self.anim = None;
    }

    pub fn drag_to(&mut self, value: f64) {
        self.display = value;
        self.target = value;
        self.anim = None;
    }

    pub fn set_spin(&mut self, index: usize, active: bool, now_ms: f64) {
        if active {
            self.spin_index = Some(index);
            self.spin_active = true;
            self.spinning = true;
            if self.spin_last_ms <= 0.0 {
                self.spin_last_ms = now_ms;
            }
            return;
        }
        self.spin_active = false;
        if self.spin_angle.abs() <= 0.001 {
            self.spin_index = None;
            self.spin_angle = 0.0;
            self.spinning = false;
            return;
        }
        self.spinning = true;
        self.spin_ease_from = self.spin_angle;
        self.spin_ease_to =
            (self.spin_angle / (2.0 * std::f64::consts::PI)).round() * 2.0 * std::f64::consts::PI;
        self.spin_ease_start_ms = now_ms;
    }

    /// Advance animations for `now_ms`. Returns the selected step once a snap
    /// animation commits.
    pub fn tick(&mut self, now_ms: f64, config: &DockConfig) -> Option<usize> {
        let mut commit = None;
        if let Some(anim) = self.anim {
            let t = if anim.dur_ms <= 0.0 {
                1.0
            } else {
                ((now_ms - anim.start_ms) / anim.dur_ms).clamp(0.0, 1.0)
            };
            self.display = anim.from + (anim.to - anim.from) * ease_quad_in_out(t);
            if t >= 1.0 {
                self.display = anim.to;
                self.anim = None;
                if anim.commit {
                    commit = Some(anim.to.round().max(0.0) as usize);
                }
                if (self.target - self.display).abs() > 0.001 {
                    self.start_external_glide(now_ms, config.timing.external_change.max(0.0));
                }
            }
        }
        if self.spinning {
            if self.spin_active {
                let dt = ((now_ms - self.spin_last_ms) / 1000.0).max(0.0);
                self.spin_angle += std::f64::consts::TAU * dt * 1000.0 / SPIN_TURN_MS;
                self.spin_last_ms = now_ms;
            } else {
                let t = ((now_ms - self.spin_ease_start_ms) / SPIN_EASE_BACK_MS).clamp(0.0, 1.0);
                self.spin_angle = self.spin_ease_from
                    + (self.spin_ease_to - self.spin_ease_from) * ease_out_cubic(t);
                if t >= 1.0 {
                    self.spin_angle = 0.0;
                    self.spin_index = None;
                    self.spinning = false;
                }
            }
        }
        commit
    }

    pub fn next_deadline_ms(&self, now_ms: f64, config: &DockConfig) -> Option<f64> {
        let anim = self.anim.and_then(|anim| {
            frame_deadline_ms(anim.start_ms, anim.dur_ms, now_ms, config.timing.framerate)
        });
        let spin = if self.spinning {
            if self.spin_active {
                frame_interval_ms(config.timing.framerate).map(|interval| now_ms + interval)
            } else {
                frame_deadline_ms(
                    self.spin_ease_start_ms,
                    SPIN_EASE_BACK_MS,
                    now_ms,
                    config.timing.framerate,
                )
            }
        } else {
            None
        };
        [anim, spin]
            .into_iter()
            .flatten()
            .min_by(|a, b| a.total_cmp(b))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ExternalGlide {
    from: f64,
    start_ms: f64,
    dur_ms: f64,
}

/// Continuous slider state shared by battery and workspaces.
#[derive(Debug, Clone, PartialEq)]
pub struct ContinuousLive {
    pub reading: f64,
    pub display: f64,
    pub target: f64,
    pub eased: EasedValue,
    eased_next_ms: Option<f64>,
    external: Option<ExternalGlide>,
    settle: ReleaseSettle,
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

    fn advance_external(&mut self, now_ms: f64) {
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
struct PendingLiveCommit {
    value: f64,
    due_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct AwaitingReading {
    target: f64,
    since_ms: u64,
}

/// Coalesces live volume and brightness commits and guards newer local targets
/// from stale backend readings.
#[derive(Debug, Clone, Default)]
pub struct LiveCommitQueue {
    pending: BTreeMap<String, PendingLiveCommit>,
    awaiting: BTreeMap<String, AwaitingReading>,
}

impl LiveCommitQueue {
    fn clamp(value: f64) -> f64 {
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

/// Battery applet live state.
#[derive(Debug, Clone)]
pub struct BatteryLive {
    pub percentage: f64,
    pub wattage: Option<f64>,
    pub wattage_tick: ValueTick,
    pub status: String,
    pub cap: Option<f64>,
    pub cap_verified: bool,
    pub counter: Option<String>,
    pub watt_colour: String,
    pub slider: ContinuousLive,
    pub level_fade: ElementFade<ConfigColour>,
    pub charge_counter: ChargeCounter,
    pub charge_loaded: bool,
    pub plugged_idle: bool,
    pub warned: bool,
    pub warned_loaded: bool,
    pub visible: bool,
    pub poll_visible: bool,
}

impl Default for BatteryLive {
    fn default() -> Self {
        Self {
            percentage: 100.0,
            wattage: None,
            wattage_tick: ValueTick::new(1.0),
            status: "Unknown".to_string(),
            cap: None,
            cap_verified: false,
            counter: None,
            watt_colour: "none".to_string(),
            slider: ContinuousLive::new(100.0, 5.0),
            level_fade: ElementFade::new(),
            charge_counter: ChargeCounter::new(0),
            charge_loaded: false,
            plugged_idle: false,
            warned: false,
            warned_loaded: false,
            visible: true,
            poll_visible: false,
        }
    }
}

/// Workspaces applet live state.
#[derive(Debug, Clone)]
pub struct WorkspacesLive {
    pub active: i64,
    pub slider: ContinuousLive,
}

impl Default for WorkspacesLive {
    fn default() -> Self {
        Self {
            active: 0,
            slider: ContinuousLive::new(0.0, 10.0),
        }
    }
}

/// Performance applet live state.
#[derive(Debug, Clone)]
pub struct PerformanceLive {
    pub cpu: f64,
    pub ram: f64,
    pub temp: Option<f64>,
    pub temp_tick: ValueTick,
    pub gpu_colour: String,
    pub profile: String,
    pub auto_mode: bool,
    pub cpu_smoother: RingSmoother,
    pub ram_smoother: RingSmoother,
    pub step: StepLive,
    pub tlp_colour: String,
    pub profile_restored: bool,
    pub visible: bool,
    pub poll_visible: bool,
}

impl Default for PerformanceLive {
    fn default() -> Self {
        Self {
            cpu: 0.0,
            ram: 0.0,
            temp: None,
            temp_tick: ValueTick::new(1.0),
            gpu_colour: "none".to_string(),
            profile: "balanced".to_string(),
            auto_mode: false,
            cpu_smoother: RingSmoother::new(),
            ram_smoother: RingSmoother::new(),
            step: StepLive::new(2),
            tlp_colour: "none".to_string(),
            profile_restored: false,
            visible: true,
            poll_visible: false,
        }
    }
}

/// Closed media progress ring refresh cadence.
pub const MEDIA_PROGRESS_CLOSED_MS: f64 = 1_000.0;
/// Open media panel progress animation cadence.
pub const MEDIA_PROGRESS_OPEN_MS: f64 = 50.0;
/// Quantized steps for the closed media progress ring.
pub const MEDIA_PROGRESS_CLOSED_STEPS: f64 = 200.0;

/// Media applet live state.
#[derive(Debug, Clone)]
pub struct MediaLive {
    pub playing: bool,
    pub no_player: bool,
    pub player: String,
    pub title: String,
    pub artist: String,
    pub position_us: i64,
    pub length_us: i64,
    pub sampled_at_ms: f64,
    pub last_active_ms: Option<f64>,
    pub idle_overflowed: bool,
    pub despawned: bool,
    pub hidden: bool,
    /// True when the media applet is painted in the dock row.
    pub visible: bool,
    /// True while the media panel is open or retiring.
    pub panel_open: bool,
    pub goto_origin: Option<(Option<String>, i64)>,
    pub step: StepLive,
    pub progress_next_ms: Option<f64>,
    progress_panel_open: bool,
}

impl Default for MediaLive {
    fn default() -> Self {
        Self {
            playing: false,
            no_player: true,
            player: String::new(),
            title: String::new(),
            artist: String::new(),
            position_us: 0,
            length_us: 0,
            sampled_at_ms: 0.0,
            last_active_ms: None,
            idle_overflowed: false,
            despawned: true,
            hidden: true,
            visible: true,
            panel_open: false,
            goto_origin: None,
            step: StepLive::new(0),
            progress_next_ms: None,
            progress_panel_open: false,
        }
    }
}

impl MediaLive {
    fn raw_progress(&self, now_ms: f64) -> f64 {
        if self.length_us <= 0 {
            return 0.0;
        }
        let elapsed_us = if self.playing {
            ((now_ms - self.sampled_at_ms).max(0.0) * 1000.0) as i64
        } else {
            0
        };
        let pos = self.position_us.saturating_add(elapsed_us);
        (pos as f64 / self.length_us as f64).clamp(0.0, 1.0)
    }

    pub fn progress(&self, now_ms: f64) -> f64 {
        let raw = self.raw_progress(now_ms);
        if self.panel_open {
            return raw;
        }
        if raw >= 1.0 {
            return 1.0;
        }
        (raw * MEDIA_PROGRESS_CLOSED_STEPS).floor() / MEDIA_PROGRESS_CLOSED_STEPS
    }
}

/// Wi-Fi applet live state.
#[derive(Debug, Clone)]
pub struct WifiLive {
    pub enabled: bool,
    pub connected: bool,
    pub signal: i64,
    pub connectivity: String,
    pub down_ring: f64,
    pub up_ring: f64,
    pub down_smoother: RingSmoother,
    pub up_smoother: RingSmoother,
    pub glyph_fade: ElementFade<String>,
    pub step: StepLive,
    pub scanning: bool,
    pub scan_deadline_ms: Option<f64>,
    pub hidden: bool,
    pub menu_scan: bool,
    pub networks: Vec<crate::menu::WifiNet>,
    pub saved: Vec<String>,
    pub connecting: Option<String>,
    pub pending_action: Option<String>,
    pub pending_ssid: Option<String>,
    pub pending_security: String,
    pub pending_password: bool,
    pub password_for: Option<String>,
    pub password_buffer: TextBuffer,
    pub password_visible: bool,
    pub menu_error: Option<String>,
    pub scanned: bool,
    pub net_visible: bool,
    pub last_net_down: Option<f64>,
    pub last_net_up: Option<f64>,
}

impl Default for WifiLive {
    fn default() -> Self {
        Self {
            enabled: false,
            connected: false,
            signal: 0,
            connectivity: "none".to_string(),
            down_ring: 0.0,
            up_ring: 0.0,
            down_smoother: RingSmoother::new(),
            up_smoother: RingSmoother::new(),
            glyph_fade: ElementFade::new(),
            step: StepLive::new(0),
            scanning: false,
            scan_deadline_ms: None,
            hidden: true,
            menu_scan: false,
            networks: Vec::new(),
            saved: Vec::new(),
            connecting: None,
            pending_action: None,
            pending_ssid: None,
            pending_security: String::new(),
            pending_password: false,
            password_for: None,
            password_buffer: TextBuffer::new().masked(true),
            password_visible: false,
            menu_error: None,
            scanned: false,
            net_visible: false,
            last_net_down: None,
            last_net_up: None,
        }
    }
}

impl WifiLive {
    pub fn menu_view(&self) -> crate::menu::WifiMenuView {
        crate::menu::WifiMenuView {
            enabled: self.enabled,
            connected: self.connected,
            networks: self.networks.clone(),
            connecting: self.connecting.clone(),
            password_for: self.password_for.clone(),
            password_text: self.password_buffer.text().to_string(),
            password_visible: self.password_visible,
            password_cursor: self.password_buffer.cursor(),
            password_focused: true,
            saved: self.saved.clone(),
            error: self.menu_error.clone(),
            scanned: self.scanned,
        }
    }

    pub fn glyph_name(&self) -> &'static str {
        if !self.enabled {
            return "wifiDisabled";
        }
        if !self.connected {
            return match self.signal {
                ..=25 => "wifiScanningWeak",
                26..=50 => "wifiScanningFair",
                51..=75 => "wifiScanningGood",
                _ => "wifiScanningStrong",
            };
        }
        let no_internet = self.connectivity != "full" && self.connectivity != "unknown";
        if no_internet {
            return match self.signal {
                ..=25 => "wifiNoInternetWeak",
                26..=50 => "wifiNoInternetFair",
                51..=75 => "wifiNoInternetGood",
                _ => "wifiNoInternetStrong",
            };
        }
        match self.signal {
            ..=25 => "wifiConnectedWeak",
            26..=50 => "wifiConnectedFair",
            51..=75 => "wifiConnectedGood",
            _ => "wifiConnectedStrong",
        }
    }
}

/// Bluetooth applet live state.
#[derive(Debug, Clone)]
pub struct BluetoothLive {
    pub enabled: bool,
    pub connected: bool,
    pub discovering: bool,
    pub down_ring: f64,
    pub up_ring: f64,
    pub down_smoother: RingSmoother,
    pub up_smoother: RingSmoother,
    pub net_visible: bool,
    pub last_net_down: Option<f64>,
    pub last_net_up: Option<f64>,
    pub glyph_fade: ElementFade<String>,
    pub step: StepLive,
    pub hidden: bool,
    pub restore_settled: bool,
    pub adapter_exists: Option<bool>,
    pub devices: Vec<crate::menu::BtDevice>,
    pub busy_path: Option<String>,
    pub pending_action: Option<String>,
    pub pending_path: Option<String>,
    pub pending_then_connect: bool,
    pub pending_toggle: Option<bool>,
    pub pending_toggle_previous: Option<bool>,
    pub menu_error: Option<String>,
    pub we_started_discovery: bool,
}

impl Default for BluetoothLive {
    fn default() -> Self {
        Self {
            enabled: false,
            connected: false,
            discovering: false,
            down_ring: 0.0,
            up_ring: 0.0,
            down_smoother: RingSmoother::new(),
            up_smoother: RingSmoother::new(),
            net_visible: false,
            last_net_down: None,
            last_net_up: None,
            glyph_fade: ElementFade::new(),
            step: StepLive::new(0),
            hidden: true,
            restore_settled: false,
            adapter_exists: None,
            devices: Vec::new(),
            busy_path: None,
            pending_action: None,
            pending_path: None,
            pending_then_connect: false,
            pending_toggle: None,
            pending_toggle_previous: None,
            menu_error: None,
            we_started_discovery: false,
        }
    }
}

impl BluetoothLive {
    /// Apply a status value unless a pending toggle still holds a different
    /// state. Only a pushed status event confirms and clears the pending
    /// toggle; ordinary polls never do.
    pub fn apply_status(&mut self, value: &Value, confirm_toggle: bool) -> bool {
        if let Some(enabled) = value.get("enabled").and_then(Value::as_bool) {
            if let Some(desired) = self.pending_toggle {
                if enabled != desired {
                    return false;
                }
                if confirm_toggle {
                    self.pending_toggle = None;
                    self.pending_toggle_previous = None;
                }
            }
            self.enabled = enabled;
        }
        if let Some(connected) = value.get("connected").and_then(Value::as_bool) {
            self.connected = connected;
        }
        true
    }

    pub fn accept_enabled(&mut self, enabled: bool) -> bool {
        if let Some(desired) = self.pending_toggle
            && enabled != desired
        {
            return false;
        }
        self.enabled = enabled;
        true
    }

    pub fn rollback_toggle(&mut self) -> Option<bool> {
        self.pending_toggle = None;
        let previous = self.pending_toggle_previous.take();
        if let Some(previous) = previous {
            self.enabled = previous;
        }
        previous
    }

    pub fn menu_view(&self) -> crate::menu::BluetoothMenuView {
        crate::menu::BluetoothMenuView {
            enabled: self.enabled,
            discovering: self.discovering,
            devices: self.devices.clone(),
            busy_path: self.busy_path.clone(),
            error: self.menu_error.clone(),
        }
    }

    pub fn glyph_name(&self) -> &'static str {
        if !self.enabled {
            "bluetoothDisabled"
        } else if self.connected {
            "bluetoothConnected"
        } else {
            "bluetoothIdle"
        }
    }
}

/// Screengrab applet live state.
#[derive(Debug, Clone)]
pub struct ScreengrabLive {
    pub recording: bool,
    pub start_ms: Option<f64>,
    pub blink_ms: f64,
    pub hidden: bool,
    pub attention: bool,
    pub step: StepLive,
}

impl Default for ScreengrabLive {
    fn default() -> Self {
        Self {
            recording: false,
            start_ms: None,
            blink_ms: 0.0,
            hidden: true,
            attention: false,
            step: StepLive::new(0),
        }
    }
}

/// Power applet live state.
#[derive(Debug, Clone)]
pub struct PowerLive {
    pub uptime: Option<f64>,
    pub text: Option<String>,
    pub step: StepLive,
}

impl Default for PowerLive {
    fn default() -> Self {
        Self {
            uptime: None,
            text: None,
            step: StepLive::new(0),
        }
    }
}

/// Keyboard applet live state.
#[derive(Debug, Clone)]
pub struct KeyboardLive {
    pub show_mode: String,
    pub tablet_active: bool,
    pub enabled: bool,
    pub step: StepLive,
}

impl Default for KeyboardLive {
    fn default() -> Self {
        Self {
            show_mode: "auto".to_string(),
            tablet_active: false,
            enabled: false,
            step: StepLive::new(2),
        }
    }
}

/// LockSession applet live state.
#[derive(Debug, Clone)]
pub struct LockSessionLive {
    pub inhibit: bool,
    pub pending_inhibit: Option<bool>,
    pub pending_inhibit_previous: Option<bool>,
    pub dnd_enabled: bool,
    pub step: StepLive,
}

impl Default for LockSessionLive {
    fn default() -> Self {
        Self {
            inhibit: false,
            pending_inhibit: None,
            pending_inhibit_previous: None,
            dnd_enabled: false,
            step: StepLive::new(0),
        }
    }
}

impl LockSessionLive {
    pub fn pending_inhibit(&self) -> Option<bool> {
        self.pending_inhibit
    }

    /// True while notifications popups are allowed (DND disabled).
    pub fn notifications_allowed(&self) -> bool {
        !self.dnd_enabled
    }

    pub fn notifications_blocked(&self) -> bool {
        self.dnd_enabled
    }

    /// Apply the notifications DND state from a poll or pushed event.
    pub fn apply_dnd_state(&mut self, enabled: bool) -> bool {
        self.dnd_enabled = enabled;
        true
    }

    /// Apply an inhibit reading. A mismatching poll or push is stale while a
    /// toggle is pending; only a pushed confirmation clears the intent.
    pub fn apply_inhibit_status(&mut self, active: bool, confirm: bool) -> bool {
        if let Some(desired) = self.pending_inhibit {
            if active != desired {
                return false;
            }
            if confirm {
                self.pending_inhibit = None;
                self.pending_inhibit_previous = None;
            }
        }
        self.inhibit = active;
        true
    }

    pub fn accept_inhibit_state(&mut self, active: bool) -> bool {
        if let Some(desired) = self.pending_inhibit
            && active != desired
        {
            return false;
        }
        self.inhibit = active;
        true
    }

    pub fn resolve_inhibit_result(&mut self, ok: bool, reported: Option<bool>) -> bool {
        if let Some(desired) = self.pending_inhibit {
            if reported.is_some_and(|active| active != desired) {
                return false;
            }
            if ok {
                if let Some(active) = reported {
                    self.inhibit = active;
                }
                self.pending_inhibit = None;
                self.pending_inhibit_previous = None;
            } else {
                self.rollback_inhibit();
            }
            return ok;
        }
        if ok && let Some(active) = reported {
            self.inhibit = active;
        }
        ok
    }

    pub fn rollback_inhibit(&mut self) -> Option<bool> {
        self.pending_inhibit = None;
        let previous = self.pending_inhibit_previous.take();
        if let Some(previous) = previous {
            self.inhibit = previous;
        }
        previous
    }
}

/// All live applet state beyond volume and brightness.
#[derive(Debug, Default)]
pub struct LiveModels {
    pub battery: BatteryLive,
    pub workspaces: WorkspacesLive,
    pub performance: PerformanceLive,
    pub media: MediaLive,
    pub wifi: WifiLive,
    pub bluetooth: BluetoothLive,
    pub screengrab: ScreengrabLive,
    pub power: PowerLive,
    pub keyboard: KeyboardLive,
    pub lock_session: LockSessionLive,
    pub overflow: StepLive,
    pub tablet: bool,
    pub tablet_seeded: bool,
    pub open_panel: Option<String>,
    pub now_ms: f64,
    pub pointer_drag: Option<PanelPointer>,
    pub external: Option<Arc<dyn ExternalRunner>>,
}

/// Active pointer or touch interaction on an open applet panel.
#[derive(Debug, Clone, PartialEq)]
pub struct PanelPointer {
    pub name: String,
    pub press_coord: f64,
    pub anchor_value: f64,
    pub anchor_centre: f64,
    pub start_display: f64,
    pub start_muted: bool,
    pub dragging: bool,
    pub from_touch: bool,
    pub origin: PanelOrigin,
}

/// One transient dial readout (volume or brightness adjustment).
#[derive(Debug, Clone, PartialEq)]
pub struct ClockTransient {
    pub source: ReadoutSource,
    pub value: f64,
    pub colour: ConfigColour,
    pub until_ms: f64,
}

/// Clock dial readout lanes comparing readings against their last values.
#[derive(Debug, Clone, Default)]
pub struct ClockLaneState {
    pub volume_baseline: Option<f64>,
    pub volume_device: Option<String>,
    pub volume_seen: bool,
    pub brightness_baseline: Option<f64>,
    pub last_ac: Option<String>,
    pub transient: Option<ClockTransient>,
    pub battery_smoother: EasedValue,
    pub transient_smoother: EasedValue,
}

/// Action requested by a step selection, applied by the dock host.
#[derive(Debug, Clone, PartialEq)]
pub enum StepAction {
    Select { key: String, step: usize },
}

impl LiveModels {
    pub fn new() -> Self {
        Self {
            overflow: StepLive::new(2),
            ..Self::default()
        }
    }

    pub fn applet_visible(&self, key: &str) -> bool {
        if self.open_panel.as_deref() == Some(key) {
            return true;
        }
        match key {
            "wifi" => !self.wifi.hidden,
            "bluetooth" => !self.bluetooth.hidden,
            "screengrab" => !self.screengrab.hidden,
            "media" => !self.media.hidden && (self.media.visible || self.media.panel_open),
            "performance" => self.performance.visible,
            "battery" => self.battery.visible,
            _ => true,
        }
    }

    pub fn battery_sample(
        &self,
        config: &DockConfig,
        geometry: &DockGeometry,
        panel_open: bool,
    ) -> crate::render::BatterySample {
        let value = self.battery.slider.current(panel_open);
        let text_value = self.battery.slider.text_value(value, 0.0, 100.0);
        let growth = if panel_open { 1.0 } else { 0.0 };
        let _ = geometry;
        let level = self.battery.level_fade.layers();
        crate::render::BatterySample {
            value,
            text_value,
            percentage: self.battery.percentage,
            status: self.battery.status.clone(),
            wattage: self.battery.wattage,
            wattage_readout: self
                .battery
                .wattage
                .map(|_| self.battery.wattage_tick.value()),
            cap: if self.battery.cap_verified {
                self.battery.cap
            } else {
                None
            },
            counter: self.battery.counter.clone(),
            watt_colour: self.battery.watt_colour.clone(),
            growth,
            ring_fill: if panel_open {
                crate::live::ring_fill_for(
                    config,
                    geometry,
                    crate::live::growth_oh(config, 1.0),
                    value,
                )
            } else {
                1.0
            },
            level_fade: level,
        }
    }

    pub fn workspaces_sample(&self, panel_open: bool) -> crate::render::WorkspacesSample {
        let value = self.workspaces.slider.current(panel_open);
        let text_value = self.workspaces.slider.text_value(value, 0.0, 100.0);
        let workspace = if panel_open {
            (1.0 + (value / 10.0).round()).clamp(1.0, 11.0) as i64
        } else {
            self.workspaces.active.max(1)
        };
        crate::render::WorkspacesSample {
            value,
            text_value,
            workspace,
            growth: if panel_open { 1.0 } else { 0.0 },
            ring_fill: 1.0,
        }
    }

    /// Step emoji list for one applet key, using live config and state.
    pub fn step_emojis(&self, key: &str, config: &DockConfig) -> Vec<String> {
        let icons = &config.appearance.icons;
        match key {
            "performance" => vec![
                icons.auto_profile.clone(),
                icons.power_saver.clone(),
                icons.balanced.clone(),
                icons.performance_profile.clone(),
            ],
            "media" => {
                let swap = false;
                let play = if self.media.playing {
                    icons.media_pause.clone()
                } else {
                    icons.media_playing.clone()
                };
                let goto = if self.media.goto_origin.is_some() {
                    icons.media_return.clone()
                } else {
                    icons.media_open.clone()
                };
                if swap {
                    vec![
                        play,
                        goto,
                        icons.media_next.clone(),
                        icons.media_prev.clone(),
                    ]
                } else {
                    vec![
                        play,
                        goto,
                        icons.media_prev.clone(),
                        icons.media_next.clone(),
                    ]
                }
            }
            "wifi" => vec![
                icons.wifi_off.clone(),
                icons.wifi_on.clone(),
                icons.wifi_reconnect.clone(),
                icons.wifi_open.clone(),
            ],
            "bluetooth" => vec![
                icons.bluetooth_off.clone(),
                icons.bluetooth_on.clone(),
                icons.bluetooth_reconnect.clone(),
                icons.bluetooth_open.clone(),
            ],
            "keyboard" => vec![
                icons.keyboard_hide.clone(),
                icons.keyboard_show.clone(),
                icons.keyboard_show.clone(),
                icons.keyboard_cycle.clone(),
            ],
            "lockSession" => vec![
                if self.lock_session.inhibit {
                    icons.lock_session_locked_allowed.clone()
                } else {
                    icons.lock_session_unlocked_allowed.clone()
                },
                if self.lock_session.dnd_enabled {
                    icons.notifications_blocked.clone()
                } else {
                    icons.notifications.clone()
                },
                icons.lock.clone(),
                icons.logout.clone(),
            ],
            "power" => vec![
                icons.sleep.clone(),
                icons.hibernate.clone(),
                icons.restart.clone(),
                icons.shutdown.clone(),
            ],
            "screengrab" => vec![
                icons.screengrab_still.clone(),
                if self.screengrab.recording {
                    icons.screengrab_recording.clone()
                } else {
                    icons.screengrab_video.clone()
                },
                icons.screengrab_files.clone(),
                icons.screengrab_settings.clone(),
            ],
            "overflow" => vec![
                icons.overflow_hide_all.clone(),
                icons.overflow_show_all.clone(),
                icons.overflow_auto.clone(),
                icons.overflow_move.clone(),
            ],
            _ => Vec::new(),
        }
    }

    pub fn step_live(&self, key: &str) -> Option<&StepLive> {
        match key {
            "performance" => Some(&self.performance.step),
            "media" => Some(&self.media.step),
            "wifi" => Some(&self.wifi.step),
            "bluetooth" => Some(&self.bluetooth.step),
            "screengrab" => Some(&self.screengrab.step),
            "power" => Some(&self.power.step),
            "keyboard" => Some(&self.keyboard.step),
            "lockSession" => Some(&self.lock_session.step),
            "overflow" => Some(&self.overflow),
            _ => None,
        }
    }

    pub fn step_live_mut(&mut self, key: &str) -> Option<&mut StepLive> {
        match key {
            "performance" => Some(&mut self.performance.step),
            "media" => Some(&mut self.media.step),
            "wifi" => Some(&mut self.wifi.step),
            "bluetooth" => Some(&mut self.bluetooth.step),
            "screengrab" => Some(&mut self.screengrab.step),
            "power" => Some(&mut self.power.step),
            "keyboard" => Some(&mut self.keyboard.step),
            "lockSession" => Some(&mut self.lock_session.step),
            "overflow" => Some(&mut self.overflow),
            _ => None,
        }
    }

    fn step_icon(&self, key: &str, _config: &DockConfig, now_ms: f64) -> StepIcon {
        match key {
            "performance" => StepIcon::Performance {
                cpu: self.performance.cpu_smoother.value(),
                ram: self.performance.ram_smoother.value(),
                temp: self
                    .performance
                    .temp
                    .map(|_| self.performance.temp_tick.value()),
                gpu_colour: self.performance.gpu_colour.clone(),
            },
            "media" => StepIcon::Media {
                progress: self.media.progress(now_ms),
                player: self.media.player.clone(),
                playing: self.media.playing,
            },
            "wifi" => StepIcon::Wifi {
                glyph: self.wifi.glyph_name().to_string(),
                down_ring: self.wifi.down_ring,
                up_ring: self.wifi.up_ring,
            },
            "bluetooth" => StepIcon::Bluetooth {
                glyph: self.bluetooth.glyph_name().to_string(),
                down_ring: self.bluetooth.down_ring,
                up_ring: self.bluetooth.up_ring,
            },
            "screengrab" => {
                let start = self.screengrab.start_ms.unwrap_or(now_ms);
                let secs = ((now_ms - start).max(0.0) / 1000.0).floor() as i64;
                StepIcon::Screengrab {
                    recording: self.screengrab.recording,
                    blink_ms: (now_ms - start).max(0.0),
                    elapsed: format!("{}:{:02}", secs / 60, secs % 60),
                }
            }
            "keyboard" => StepIcon::Keyboard,
            "lockSession" => StepIcon::LockSession {
                inhibit: self.lock_session.inhibit,
                dnd_enabled: self.lock_session.dnd_enabled,
            },
            "power" => StepIcon::Power {
                uptime: self.power.text.clone(),
            },
            _ => StepIcon::None,
        }
    }

    pub fn step_sample(
        &self,
        key: &str,
        config: &DockConfig,
        now_ms: f64,
        growth: f64,
        ring_fill: Option<f64>,
    ) -> crate::render::StepSample {
        let step = self.step_live(key).cloned().unwrap_or_default();
        let steps = self.step_emojis(key, config);
        let same_as_step0 = matches!(key, "media" | "lockSession");
        let rf = ring_fill.unwrap_or(1.0 - growth);
        crate::render::StepSample {
            key: key.to_string(),
            steps,
            display: step.display,
            growth,
            ring_fill: rf,
            skip_step0: same_as_step0,
            spin_index: step.spin_index,
            spin_angle: step.spin_angle,
            icon: self.step_icon(key, config, now_ms),
            glyph_reveal: crate::render::StepGlyphReveal::Curved,
        }
    }

    /// Refresh one polling group.
    #[allow(clippy::too_many_arguments)]
    pub fn refresh_group(
        &mut self,
        backend: &mut Backend,
        config: &DockConfig,
        group: &str,
        now_ms: u64,
        panel_open: Option<&str>,
        panel_closing: Option<&str>,
    ) {
        let now = now_ms as f64;
        self.now_ms = now;
        match group {
            "performance" => self.refresh_performance(backend, config, now),
            "performance.profile" => self.refresh_performance_profile(backend, config, now),
            "wifi.net" => self.refresh_wifi_net(backend, config, now),
            "battery" => self.refresh_battery(backend, config, now, panel_open, panel_closing),
            "battery.cap" => self.refresh_battery(backend, config, now, panel_open, panel_closing),
            "workspaces" => {
                self.refresh_workspaces(backend, config, now, panel_open, panel_closing)
            }
            "media" => self.refresh_media(backend, config, now),
            "wifi" => self.refresh_wifi(backend, config, now),
            "bluetooth" => self.refresh_bluetooth(backend, config, now),
            "bluetooth.net" => self.refresh_bluetooth_net(backend, config, now),
            "screengrab" => self.refresh_screengrab(backend, config, now),
            "power" => self.refresh_power(backend, now),
            "keyboard" => self.refresh_keyboard(backend, config, now),
            "lockSession" => self.refresh_lock_session(backend, now),
            "tablet" => self.refresh_tablet(backend, config, now),
            _ => {}
        }
    }

    /// One-line debug snapshot for an applet backed by the live models.
    pub fn debug_line(&self, name: &str) -> Option<String> {
        match name {
            "battery" => Some(format!(
                "battery percentage={:.1} status={} wattage={:?} cap={:?} verified={} counter={:?} value={:.1} display={:.1} target={:.1} usable={} pluggedIdle={}",
                self.battery.percentage,
                self.battery.status,
                self.battery.wattage,
                self.battery.cap,
                self.battery.cap_verified,
                self.battery.counter,
                self.battery.slider.current(false),
                self.battery.slider.display,
                self.battery.slider.target,
                self.battery.slider.reading,
                self.battery.plugged_idle
            )),
            "workspaces" => Some(format!(
                "workspaces active={} value={:.1} display={:.1} target={:.1}",
                self.workspaces.active,
                self.workspaces.slider.current(false),
                self.workspaces.slider.display,
                self.workspaces.slider.target
            )),
            "performance" => Some(format!(
                "performance cpu={:.1} ram={:.1} temp={:?} gpu={} profile={} auto={} step={:.1} spin={:?}",
                self.performance.cpu,
                self.performance.ram,
                self.performance.temp,
                self.performance.gpu_colour,
                self.performance.profile,
                self.performance.auto_mode,
                self.performance.step.display,
                self.performance.step.spin_index
            )),
            "media" => Some(format!(
                "media playing={} noPlayer={} player={} lengthUs={} progress={:.3} hidden={} step={:.1}",
                self.media.playing,
                self.media.no_player,
                self.media.player,
                self.media.length_us,
                self.media.progress(self.now_ms),
                self.media.hidden,
                self.media.step.display
            )),
            "wifi" => Some(format!(
                "wifi enabled={} connected={} signal={} connectivity={} glyph={} scanning={} hidden={} step={:.1} downRing={:.1} upRing={:.1}",
                self.wifi.enabled,
                self.wifi.connected,
                self.wifi.signal,
                self.wifi.connectivity,
                self.wifi.glyph_name(),
                self.wifi.scanning,
                self.wifi.hidden,
                self.wifi.step.display,
                self.wifi.down_ring,
                self.wifi.up_ring
            )),
            "bluetooth" => Some(format!(
                "bluetooth enabled={} connected={} discovering={} glyph={} hidden={} step={:.1} downRing={:.1} upRing={:.1}",
                self.bluetooth.enabled,
                self.bluetooth.connected,
                self.bluetooth.discovering,
                self.bluetooth.glyph_name(),
                self.bluetooth.hidden,
                self.bluetooth.step.display,
                self.bluetooth.down_ring,
                self.bluetooth.up_ring
            )),
            "screengrab" => Some(format!(
                "screengrab recording={} blinkMs={:.0} hidden={} attention={} step={:.1}",
                self.screengrab.recording,
                self.screengrab.blink_ms,
                self.screengrab.hidden,
                self.screengrab.attention,
                self.screengrab.step.display
            )),
            "power" => Some(format!(
                "power uptime={:?} text={:?} step={:.1}",
                self.power.uptime, self.power.text, self.power.step.display
            )),
            "keyboard" => Some(format!(
                "keyboard showMode={} tabletActive={} enabled={} step={:.1}",
                self.keyboard.show_mode,
                self.keyboard.tablet_active,
                self.keyboard.enabled,
                self.keyboard.step.display
            )),
            "lockSession" => Some(format!(
                "lockSession inhibit={} dndEnabled={} step={:.1}",
                self.lock_session.inhibit,
                self.lock_session.dnd_enabled,
                self.lock_session.step.display
            )),
            "overflow" => Some(format!(
                "overflowStep value={:.1} target={:.1} spin={:?} tablet={} seeded={}",
                self.overflow.display,
                self.overflow.target,
                self.overflow.spin_index,
                self.tablet,
                self.tablet_seeded
            )),
            _ => None,
        }
    }

    pub fn refresh_all(
        &mut self,
        backend: &mut Backend,
        config: &DockConfig,
        now_ms: u64,
        panel_open: Option<&str>,
        panel_closing: Option<&str>,
    ) {
        let now = now_ms as f64;
        self.now_ms = now;
        self.refresh_performance(backend, config, now);
        self.refresh_battery(backend, config, now, panel_open, panel_closing);
        self.refresh_workspaces(backend, config, now, panel_open, panel_closing);
        self.refresh_media(backend, config, now);
        self.refresh_wifi(backend, config, now);
        self.refresh_bluetooth(backend, config, now);
        self.refresh_screengrab(backend, config, now);
        self.refresh_power(backend, now);
        self.refresh_keyboard(backend, config, now);
        self.refresh_lock_session(backend, now);
        self.refresh_tablet(backend, config, now);
    }

    pub fn tick(
        &mut self,
        backend: &mut Backend,
        config: &DockConfig,
        now_ms: u64,
    ) -> Vec<StepAction> {
        let now = now_ms as f64;
        self.now_ms = now;
        let mut actions = Vec::new();

        // Performance ring smoothers and readouts.
        let performance_visible = self.applet_visible("performance");
        let battery_visible = self.applet_visible("battery");
        let workspaces_visible = self.applet_visible("workspaces");
        let wifi_visible = self.applet_visible("wifi");
        let bluetooth_visible = self.applet_visible("bluetooth");
        let media_visible = self.applet_visible("media");
        let screengrab_visible = self.applet_visible("screengrab");
        let power_visible = self.applet_visible("power");
        let keyboard_visible = self.applet_visible("keyboard");
        let lock_visible = self.applet_visible("lockSession");
        let overflow_visible = self.applet_visible("overflow");
        let cpu_duration = config.timing.poll.get("cpu").copied().unwrap_or(3000.0);
        let ram_duration = config.timing.poll.get("ram").copied().unwrap_or(5000.0);
        self.performance
            .cpu_smoother
            .tick(now, config, cpu_duration, performance_visible);
        self.performance
            .ram_smoother
            .tick(now, config, ram_duration, performance_visible);
        self.wifi
            .down_smoother
            .tick(now, config, WIFI_RING_SMOOTH_MS, wifi_visible);
        self.wifi
            .up_smoother
            .tick(now, config, WIFI_RING_SMOOTH_MS, wifi_visible);
        self.wifi.down_ring = self.wifi.down_smoother.value();
        self.wifi.up_ring = self.wifi.up_smoother.value();
        self.bluetooth
            .down_smoother
            .tick(now, config, BLUETOOTH_RING_SMOOTH_MS, bluetooth_visible);
        self.bluetooth
            .up_smoother
            .tick(now, config, BLUETOOTH_RING_SMOOTH_MS, bluetooth_visible);
        self.bluetooth.down_ring = self.bluetooth.down_smoother.value();
        self.bluetooth.up_ring = self.bluetooth.up_smoother.value();
        self.performance.temp_tick.set_visible(performance_visible);
        self.performance.temp_tick.advance(now, config);
        self.battery.wattage_tick.set_visible(battery_visible);
        self.battery.wattage_tick.advance(now, config);
        if performance_visible && let Some(value) = self.performance.profile_step() {
            self.performance
                .step
                .start_external(value, now, config.timing.external_change);
        }

        for (key, live, visible) in [
            (
                "performance",
                &mut self.performance.step,
                performance_visible,
            ),
            ("media", &mut self.media.step, media_visible),
            ("wifi", &mut self.wifi.step, wifi_visible),
            ("bluetooth", &mut self.bluetooth.step, bluetooth_visible),
            ("screengrab", &mut self.screengrab.step, screengrab_visible),
            ("power", &mut self.power.step, power_visible),
            ("keyboard", &mut self.keyboard.step, keyboard_visible),
            ("lockSession", &mut self.lock_session.step, lock_visible),
            ("overflow", &mut self.overflow, overflow_visible),
        ] {
            if !visible {
                continue;
            }
            if let Some(step) = live.tick(now, config) {
                actions.push(StepAction::Select {
                    key: key.to_string(),
                    step,
                });
            }
        }

        // Continuous sliders only advance while their applets are painted.
        if battery_visible {
            self.battery.slider.tick(now, config);
            self.battery.level_fade.advance(now);
        }
        if workspaces_visible {
            self.workspaces.slider.tick(now, config);
        }

        // Battery charge counter and recording blink.
        if self.battery.charge_counter.active() {
            self.battery.counter = Some(self.battery.charge_counter.text(wall_epoch_seconds()));
        } else {
            self.battery.counter = None;
        }
        if self.screengrab.recording {
            self.screengrab.blink_ms = (now - self.screengrab.start_ms.unwrap_or(now)).max(0.0);
        }

        // Media progress tick while playing. A closed ring updates on a
        // quantized slow cadence; an open panel animates smoothly.
        let media_progress_active = self.media.playing
            && self.media.length_us > 0
            && !self.media.hidden
            && (self.media.visible || self.media.panel_open)
            && self.applet_visible("media");
        let panel_changed = self.media.progress_panel_open != self.media.panel_open;
        self.media.progress_panel_open = self.media.panel_open;
        if media_progress_active {
            let interval = if self.media.panel_open {
                MEDIA_PROGRESS_OPEN_MS
            } else {
                MEDIA_PROGRESS_CLOSED_MS
            };
            if self.media.progress_next_ms.is_none()
                || panel_changed
                || self
                    .media
                    .progress_next_ms
                    .is_some_and(|deadline| now >= deadline)
            {
                self.media.progress_next_ms = Some(now + interval);
            }
        } else {
            self.media.progress_next_ms = None;
        }

        // Wifi scan window and menu scan re-arm.
        if wifi_visible
            && let Some(deadline) = self.wifi.scan_deadline_ms
            && now >= deadline
        {
            if self.wifi.menu_scan {
                self.wifi.scan_deadline_ms = Some(now + 2800.0);
            } else {
                self.wifi.scan_deadline_ms = None;
                self.wifi.scanning = false;
                self.wifi.step.set_spin(2, false, now);
            }
        }

        // Media idle overflow.
        if !self.media.playing
            && !self.media.no_player
            && !self.media.idle_overflowed
            && let Some(last) = self.media.last_active_ms
            && now - last >= config.timing.media_idle_ms.max(0.0)
        {
            self.media.idle_overflowed = true;
            self.media.hidden = true;
        }
        let _ = backend;
        actions
    }

    pub fn next_deadline_ms(&self, now_ms: f64, config: &DockConfig) -> Option<f64> {
        let now = now_ms;
        let mut earliest: Option<f64> = None;
        let mut consider = |deadline: Option<f64>| {
            if let Some(value) = deadline.filter(|value| value.is_finite()) {
                earliest = Some(earliest.map_or(value, |current| current.min(value)));
            }
        };
        let framerate = config.timing.framerate;
        if self.applet_visible("battery") {
            consider(self.battery.slider.next_deadline_ms(now, config));
            consider(self.battery.level_fade.next_frame_ms(now, framerate));
            consider(self.battery.wattage_tick.next_deadline_ms());
            if self.battery.plugged_idle {
                consider(Some(now + 1000.0));
            }
        }
        if self.applet_visible("workspaces") {
            consider(self.workspaces.slider.next_deadline_ms(now, config));
        }
        if self.applet_visible("performance") {
            consider(self.performance.cpu_smoother.next_deadline_ms());
            consider(self.performance.ram_smoother.next_deadline_ms());
            consider(self.performance.temp_tick.next_deadline_ms());
        }
        if self.applet_visible("wifi") {
            consider(self.wifi.glyph_fade.next_frame_ms(now, framerate));
            consider(self.wifi.scan_deadline_ms);
            consider(self.wifi.down_smoother.next_deadline_ms());
            consider(self.wifi.up_smoother.next_deadline_ms());
        }
        if self.applet_visible("bluetooth") {
            consider(self.bluetooth.glyph_fade.next_frame_ms(now, framerate));
            consider(self.bluetooth.down_smoother.next_deadline_ms());
            consider(self.bluetooth.up_smoother.next_deadline_ms());
        }
        if self.applet_visible("media") {
            consider(self.media.progress_next_ms);
            if !self.media.playing
                && !self.media.no_player
                && !self.media.idle_overflowed
                && let Some(last) = self.media.last_active_ms
            {
                consider(Some(last + config.timing.media_idle_ms.max(0.0)));
            }
        }
        for key in [
            "performance",
            "media",
            "wifi",
            "bluetooth",
            "screengrab",
            "power",
            "keyboard",
            "lockSession",
            "overflow",
        ] {
            if !self.applet_visible(key) {
                continue;
            }
            if let Some(step) = self.step_live(key) {
                consider(step.next_deadline_ms(now, config));
            }
        }
        if self.applet_visible("screengrab") && self.screengrab.recording {
            consider(Some(now + 1000.0 / framerate.max(1.0)));
        }
        earliest
    }

    fn refresh_performance(&mut self, backend: &mut Backend, config: &DockConfig, now: f64) {
        let visible = self.applet_visible("performance");
        let visibility_changed = self.performance.poll_visible != visible;
        self.performance.poll_visible = visible;
        if let AppletEnvelope::Ok(value) = backend.call("cpu", "cpuUtilization", &[])
            && let Some(cpu) = value.as_f64()
        {
            let changed = (cpu - self.performance.cpu).abs() > f64::EPSILON;
            self.performance.cpu = cpu;
            if changed || visibility_changed {
                let duration = config.timing.poll.get("cpu").copied().unwrap_or(3000.0);
                self.performance.cpu_smoother.kick(
                    cpu,
                    now,
                    config,
                    duration,
                    RING_DEADBAND,
                    visible,
                );
            }
        }
        if let AppletEnvelope::Ok(value) = backend.call("cpu", "ramUtilization", &[])
            && let Some(ram) = value.as_f64()
        {
            let changed = (ram - self.performance.ram).abs() > f64::EPSILON;
            self.performance.ram = ram;
            if changed || visibility_changed {
                let duration = config.timing.poll.get("ram").copied().unwrap_or(5000.0);
                self.performance.ram_smoother.kick(
                    ram,
                    now,
                    config,
                    duration,
                    RING_DEADBAND,
                    visible,
                );
            }
        }
        let new_temp = match backend.call("cpu", "cpuTemperature", &[]) {
            AppletEnvelope::Ok(Value::Number(number)) => number.as_f64(),
            _ => self.performance.temp,
        };
        let temp_changed = option_f64_changed(self.performance.temp, new_temp);
        self.performance.temp = new_temp;
        if let AppletEnvelope::Ok(value) = backend.call("system", "systemTick", &[])
            && let Some(status) = value.get("gpuStatus").and_then(Value::as_str)
        {
            self.performance.gpu_colour = call_str(
                backend,
                "system",
                "gpuColour",
                &[Value::String(status.to_string())],
            )
            .unwrap_or_else(|| "none".to_string());
        }
        self.refresh_profile_fields(backend, config, now);
        if let Some(tlp) = call_str(backend, "tlp", "tlpProfile", &[]) {
            self.performance.tlp_colour =
                call_str(backend, "tlp", "tlpProfileColour", &[Value::String(tlp)])
                    .unwrap_or_else(|| "none".to_string());
        }
        if temp_changed || visibility_changed {
            self.performance
                .temp_tick
                .update(self.performance.temp, visible, now, config);
        }
    }

    fn refresh_profile_fields(&mut self, backend: &mut Backend, config: &DockConfig, now: f64) {
        if let Some(profile) = call_str(backend, "power-profile", "readProfile", &[])
            && profile != "unknown"
        {
            self.performance.profile = profile;
        }
        if let Some(auto) = call_bool(
            backend,
            "power-profile",
            "profileStore.get",
            &[Value::String("autoProfile".to_string())],
        ) {
            self.performance.auto_mode = auto;
        }
        if self.performance.auto_mode {
            if self.performance.profile != "unknown" {
                let on_ac = match backend.call(
                    "fs",
                    "readFileAsync",
                    &[Value::String(
                        "/sys/class/power_supply/AC0/online".to_string(),
                    )],
                ) {
                    AppletEnvelope::Ok(Value::String(text)) => {
                        matches!(text.trim(), "1" | "true" | "yes")
                    }
                    _ => matches!(
                        tinshell_applets::domains::battery::battery_ac_state(&self.battery.status),
                        Some("charging")
                    ),
                };
                let target = if on_ac { "balanced" } else { "power-saver" };
                if target != self.performance.profile {
                    let _ = backend.call(
                        "power-profile",
                        "writeProfile",
                        &[Value::String(target.to_string())],
                    );
                    self.performance.profile = target.to_string();
                    let step = match target {
                        "power-saver" => 1,
                        "performance" => 3,
                        _ => 2,
                    };
                    self.performance
                        .step
                        .start_external(step, now, config.timing.external_change);
                }
            }
        } else if !self.performance.profile_restored {
            self.performance.profile_restored = true;
            if let Some(stored) = call_str(
                backend,
                "power-profile",
                "profileStore.get",
                &[Value::String("profile".to_string())],
            ) && matches!(stored.as_str(), "performance" | "balanced" | "power-saver")
                && self.performance.profile != "unknown"
                && stored != self.performance.profile
            {
                let _ = backend.call(
                    "power-profile",
                    "writeProfile",
                    &[Value::String(stored.clone())],
                );
                self.performance.profile = stored.clone();
                let step = match stored.as_str() {
                    "power-saver" => 1,
                    "performance" => 3,
                    _ => 2,
                };
                self.performance
                    .step
                    .start_external(step, now, config.timing.external_change);
            }
        }
    }

    fn refresh_performance_profile(
        &mut self,
        backend: &mut Backend,
        config: &DockConfig,
        now: f64,
    ) {
        self.refresh_profile_fields(backend, config, now);
    }

    fn refresh_battery(
        &mut self,
        backend: &mut Backend,
        config: &DockConfig,
        now: f64,
        panel_open: Option<&str>,
        panel_closing: Option<&str>,
    ) {
        let visible = self.applet_visible("battery");
        let visibility_changed = self.battery.poll_visible != visible;
        self.battery.poll_visible = visible;
        let old_wattage = self.battery.wattage;
        if let AppletEnvelope::Ok(value) = backend.call("battery", "batteryState", &[]) {
            if let Some(pct) = value.get("percentage").and_then(Value::as_f64) {
                self.battery.percentage = pct.clamp(0.0, 100.0);
            }
            self.battery.wattage = value.get("wattage").and_then(Value::as_f64);
            if let Some(status) = value.get("status").and_then(Value::as_str) {
                self.battery.status = status.to_string();
            }
        }
        if option_f64_changed(old_wattage, self.battery.wattage) || visibility_changed {
            self.battery.wattage_tick.update(
                self.battery.wattage.map(f64::abs),
                visible,
                now,
                config,
            );
        }
        let stored = match backend.call(
            "battery",
            "chargeThresholdStore.get",
            &[Value::String("chargeThreshold".to_string())],
        ) {
            AppletEnvelope::Ok(Value::Number(number)) => number.as_f64(),
            _ => None,
        };
        let sysfs = match backend.call(
            "fs",
            "readFileAsync",
            &[Value::String(
                "/sys/class/power_supply/BAT0/charge_control_end_threshold".to_string(),
            )],
        ) {
            AppletEnvelope::Ok(Value::String(text)) => text.trim().parse::<f64>().ok(),
            _ => None,
        };
        if let Some(sysfs) = sysfs {
            if let Some(stored) = stored
                && (sysfs - stored).abs() > 0.5
            {
                let _ = backend.call(
                    "fs",
                    "writeFileAsync",
                    &[
                        Value::String(
                            "/sys/class/power_supply/BAT0/charge_control_end_threshold".to_string(),
                        ),
                        Value::String(format!("{}", stored.round())),
                    ],
                );
            }
            self.battery.cap = Some(stored.unwrap_or(sysfs).clamp(0.0, 100.0));
            self.battery.cap_verified = true;
        } else if let Some(stored) = stored {
            self.battery.cap = Some(stored.clamp(0.0, 100.0));
            self.battery.cap_verified = true;
        }
        let open = panel_open == Some("battery");
        let closing = panel_closing == Some("battery");
        let cap_value = self.battery.cap.unwrap_or(100.0);
        self.battery
            .slider
            .apply(cap_value, now, config, open, closing);
        let ac = battery_ac_state(&self.battery.status);
        let idle = ac == Some("plugged");
        if !self.battery.charge_loaded {
            let stored = match backend.call(
                "battery",
                "pluggedSinceStore.get",
                &[Value::String("pluggedSince".to_string())],
            ) {
                AppletEnvelope::Ok(Value::Number(number)) => {
                    number.as_f64().unwrap_or(0.0).round() as i64
                }
                _ => 0,
            };
            self.battery.charge_counter = ChargeCounter::new(stored);
            self.battery.charge_loaded = true;
        }
        let mut counter = self.battery.charge_counter.clone();
        counter.observe(idle, wall_epoch_seconds(), &mut |value| {
            let _ = backend.call(
                "battery",
                "pluggedSinceStore.set",
                &[
                    Value::String("pluggedSince".to_string()),
                    Value::from(value),
                ],
            );
        });
        self.battery.charge_counter = counter;
        self.battery.plugged_idle = self.battery.charge_counter.active();
        let level = crate::live_draw::battery_level_colour(
            config,
            self.battery.percentage,
            &self.battery.status,
        );
        self.battery.level_fade.set_state(
            level,
            now,
            config.timing.fade_anim,
            config.timing.fade_easing,
        );
        self.battery.level_fade.advance(now);
        if !self.battery.warned_loaded {
            self.battery.warned = read_low_battery_warned();
            self.battery.warned_loaded = true;
        }
        let reading = tinshell_applets::applets::battery::BatteryReading {
            percentage: self.battery.percentage,
            wattage: self.battery.wattage,
            status: self.battery.status.clone(),
        };
        match tinshell_applets::applets::battery::low_warning_step(
            &reading,
            config.appearance.thresholds.battery_low,
            self.battery.warned,
        ) {
            tinshell_applets::applets::battery::LowWarningAction::Warn => {
                self.battery.warned = true;
                write_low_battery_warned(true);
                let body = format!("{}% remaining", reading.percentage.round());
                if let Some(runner) = self.external.clone() {
                    std::thread::spawn(move || {
                        let args = vec![
                            "-a".to_string(),
                            "Battery".to_string(),
                            "-u".to_string(),
                            "normal".to_string(),
                            "Battery low".to_string(),
                            body,
                        ];
                        let _ = runner.run(Path::new("notify-send"), &args);
                    });
                }
            }
            tinshell_applets::applets::battery::LowWarningAction::Rearm => {
                self.battery.warned = false;
                write_low_battery_warned(false);
            }
            tinshell_applets::applets::battery::LowWarningAction::Idle => {}
        }
        let tlp = call_str(backend, "tlp", "tlpProfile", &[]).unwrap_or_default();
        if !tlp.is_empty() {
            self.battery.watt_colour =
                call_str(backend, "tlp", "tlpProfileColour", &[Value::String(tlp)])
                    .unwrap_or_else(|| "none".to_string());
        }
        let _ = ac;
    }

    fn refresh_workspaces(
        &mut self,
        backend: &mut Backend,
        config: &DockConfig,
        now: f64,
        panel_open: Option<&str>,
        panel_closing: Option<&str>,
    ) {
        if let AppletEnvelope::Ok(value) = backend.call("workspaces", "fetchWorkspaceState", &[]) {
            for event in event_values(&value) {
                if let Some(active) = event.get("active").and_then(Value::as_f64) {
                    self.workspaces.active = active.round() as i64;
                    let reading = ((self.workspaces.active.max(1) - 1) * 10).min(100) as f64;
                    self.workspaces.slider.apply(
                        reading,
                        now,
                        config,
                        panel_open == Some("workspaces"),
                        panel_closing == Some("workspaces"),
                    );
                }
            }
        }
    }

    fn refresh_media(&mut self, backend: &mut Backend, config: &DockConfig, now: f64) {
        let Some(value) = call_ok(backend, "mpris", "mprisState", &[]) else {
            return;
        };
        self.apply_media_update(&value, config, now);
    }

    /// Apply one MPRIS state value from a poll or pushed event.
    pub fn apply_media_update(&mut self, value: &Value, _config: &DockConfig, now: f64) {
        let Some(state) = value
            .get("event")
            .and_then(Value::as_array)
            .and_then(|events| events.first().cloned())
            .or_else(|| value.get("event").is_none().then_some(value.clone()))
        else {
            return;
        };
        let no_player = state
            .get("noPlayer")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let playing = state
            .get("playing")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if no_player {
            self.media.no_player = true;
            self.media.playing = false;
            self.media.despawned = true;
            self.media.hidden = true;
            self.media.last_active_ms = None;
            self.media.idle_overflowed = false;
            self.media.position_us = 0;
            self.media.length_us = 0;
            self.media.progress_next_ms = None;
            return;
        }
        let was_playing = self.media.playing;
        self.media.no_player = false;
        self.media.despawned = false;
        self.media.playing = playing;
        self.media.player = state
            .get("player")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        self.media.title = state
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        self.media.artist = state
            .get("artist")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        self.media.position_us = state.get("positionUs").and_then(Value::as_i64).unwrap_or(0);
        self.media.length_us = state.get("lengthUs").and_then(Value::as_i64).unwrap_or(0);
        self.media.sampled_at_ms = now;
        if playing {
            self.media.last_active_ms = Some(now);
            self.media.idle_overflowed = false;
            self.media.hidden = false;
        } else {
            if was_playing || self.media.last_active_ms.is_none() {
                self.media.last_active_ms = Some(now);
            }
            if !self.media.idle_overflowed {
                self.media.hidden = false;
            }
        }
    }

    fn apply_wifi_status_fields(&mut self, value: &Value) {
        if let Some(enabled) = value.get("enabled").and_then(Value::as_bool) {
            self.wifi.enabled = enabled;
        }
        if let Some(connected) = value.get("connected").and_then(Value::as_bool) {
            self.wifi.connected = connected;
        }
        if let Some(signal) = value.get("signal").and_then(Value::as_i64) {
            self.wifi.signal = signal;
        }
        if let Some(connectivity) = value.get("connectivity").and_then(Value::as_str) {
            self.wifi.connectivity = connectivity.to_string();
        }
        if !self.wifi.enabled {
            self.wifi.networks.clear();
            self.wifi.saved.clear();
            self.wifi.scanned = false;
            self.wifi.scanning = false;
            self.wifi.menu_scan = false;
            self.wifi.scan_deadline_ms = None;
            self.wifi.password_for = None;
            self.wifi.password_buffer.set_text("");
            self.wifi.password_visible = false;
        }
    }

    fn parse_wifi_networks(items: Vec<Value>) -> Vec<crate::menu::WifiNet> {
        items
            .into_iter()
            .filter_map(|item| {
                Some(crate::menu::WifiNet {
                    ssid: item.get("ssid")?.as_str()?.to_string(),
                    signal: item.get("signal")?.as_i64()?,
                    security: item
                        .get("security")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    in_use: item.get("inUse").and_then(Value::as_bool).unwrap_or(false),
                })
            })
            .collect()
    }

    fn parse_saved_ssids(items: Vec<Value>) -> Vec<String> {
        items
            .into_iter()
            .filter_map(|item| item.as_str().map(str::to_string))
            .collect()
    }

    fn apply_wifi_networks_list(&mut self, networks: Vec<crate::menu::WifiNet>) {
        self.wifi.networks = networks;
        if let Some(ssid) = &self.wifi.password_for
            && !self.wifi.networks.iter().any(|net| &net.ssid == ssid)
        {
            self.wifi.password_for = None;
            self.wifi.password_buffer.set_text("");
            self.wifi.password_visible = false;
        }
    }

    /// Apply a pushed scan result and finish the scan indicator.
    pub fn apply_wifi_networks(&mut self, value: &Value) {
        let Some(items) = value.as_array().cloned() else {
            return;
        };
        let networks = Self::parse_wifi_networks(items);
        self.apply_wifi_networks_list(networks);
        self.wifi.scanned = true;
        self.wifi.scanning = false;
        self.wifi.scan_deadline_ms = None;
    }

    /// Apply a pushed saved-network list.
    pub fn apply_wifi_saved(&mut self, value: &Value) {
        if let Some(items) = value.as_array().cloned() {
            self.wifi.saved = Self::parse_saved_ssids(items);
        }
    }

    /// Apply a completed Wi-Fi action result delivered as an event.
    pub fn apply_wifi_action_result(
        &mut self,
        value: &Value,
        backend: &mut Backend,
        config: &DockConfig,
        now_ms: u64,
    ) {
        let action = value
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let ok = value.get("ok").and_then(Value::as_bool).unwrap_or(false);
        let error = value
            .get("error")
            .and_then(Value::as_str)
            .map(str::to_string);
        let pending_ssid = self.wifi.pending_ssid.take();
        let pending_security = std::mem::take(&mut self.wifi.pending_security);
        let pending_password = std::mem::take(&mut self.wifi.pending_password);
        self.wifi.pending_action = None;
        self.wifi.connecting = None;
        if ok {
            self.wifi.menu_error = None;
            self.refresh_wifi(backend, config, now_ms as f64);
            return;
        }
        if action == "connect"
            && !pending_password
            && !pending_security.is_empty()
            && let Some(ssid) = pending_ssid
            && !ssid.is_empty()
        {
            self.wifi.password_for = Some(ssid);
            self.wifi.password_buffer.set_text("");
            self.wifi.password_visible = false;
            self.wifi.menu_error = None;
            return;
        }
        let fallback = match action.as_str() {
            "connect" => "Connection failed",
            "disconnect" => "Disconnect failed",
            "forget" => "Forget failed",
            _ => "Wi-Fi action failed",
        };
        self.wifi.menu_error = Some(error.unwrap_or_else(|| fallback.to_string()));
    }

    fn apply_wifi_snapshot_fields(&mut self, value: &Value) {
        if let Some(status) = value.get("status").filter(|status| status.is_object()) {
            self.apply_wifi_status_fields(status);
        } else {
            self.apply_wifi_status_fields(value);
        }
        if !self.wifi.enabled {
            return;
        }
        if let Some(networks) = value.get("networks").and_then(Value::as_array) {
            let parsed = Self::parse_wifi_networks(networks.clone());
            let scanning = value
                .get("scanning")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if !parsed.is_empty() {
                self.apply_wifi_networks_list(parsed);
                self.wifi.scanned = true;
            } else if !scanning {
                self.apply_wifi_networks_list(parsed);
            }
        }
        if let Some(saved) = value.get("saved").and_then(Value::as_array) {
            self.wifi.saved = Self::parse_saved_ssids(saved.clone());
        }
        if let Some(scanning) = value.get("scanning").and_then(Value::as_bool) {
            self.wifi.scanning = scanning;
            if scanning && self.wifi.networks.is_empty() {
                self.wifi.scanned = false;
            }
        }
        if let Some(pending) = value.get("pendingAction").and_then(Value::as_str) {
            let pending = pending.strip_suffix("Wifi").unwrap_or(pending).to_string();
            self.wifi.pending_action = Some(pending);
            if self.wifi.connecting.is_none() {
                self.wifi.connecting = Some(String::new());
            }
        }
    }

    fn finish_wifi_refresh(&mut self, backend: &mut Backend, config: &DockConfig, now: f64) {
        self.wifi.hidden = !self.wifi.enabled;
        let glyph = self.wifi.glyph_name().to_string();
        if self.applet_visible("wifi") {
            self.wifi.step.start_external(
                if self.wifi.enabled { 1 } else { 0 },
                now,
                config.timing.external_change,
            );
            self.wifi.glyph_fade.set_state(
                glyph,
                now,
                config.timing.fade_anim,
                config.timing.fade_easing,
            );
            self.wifi.glyph_fade.advance(now);
        } else {
            self.wifi
                .step
                .set_direct(if self.wifi.enabled { 1 } else { 0 });
            self.wifi.glyph_fade.replace_state(glyph);
        }
        self.refresh_wifi_net(backend, config, now);
        self.wifi.step.set_spin(
            2,
            self.applet_visible("wifi") && (self.wifi.scanning || self.wifi.menu_scan),
            now,
        );
    }

    fn refresh_wifi_net(&mut self, backend: &mut Backend, config: &DockConfig, now: f64) {
        let visible = self.applet_visible("wifi");
        if !visible {
            self.wifi.net_visible = false;
            self.wifi.down_smoother.stop();
            self.wifi.up_smoother.stop();
            return;
        }
        let visibility_changed = !self.wifi.net_visible;
        self.wifi.net_visible = true;
        let args = serde_json::json!({
            "floor": config.appearance.wifi.floor,
            "windowSeconds": config.appearance.wifi.window,
        });
        if let AppletEnvelope::Ok(value) = backend.call("network", "netState", &[args]) {
            if let Some(down) = value.get("downRing").and_then(Value::as_f64) {
                let changed = option_f64_changed(self.wifi.last_net_down, Some(down));
                self.wifi.last_net_down = Some(down);
                if changed || visibility_changed {
                    self.wifi.down_smoother.kick(
                        down,
                        now,
                        config,
                        WIFI_RING_SMOOTH_MS,
                        RING_DEADBAND,
                        true,
                    );
                }
            }
            if let Some(up) = value.get("upRing").and_then(Value::as_f64) {
                let changed = option_f64_changed(self.wifi.last_net_up, Some(up));
                self.wifi.last_net_up = Some(up);
                if changed || visibility_changed {
                    self.wifi.up_smoother.kick(
                        up,
                        now,
                        config,
                        WIFI_RING_SMOOTH_MS,
                        RING_DEADBAND,
                        true,
                    );
                }
            }
            self.wifi.down_ring = self.wifi.down_smoother.value();
            self.wifi.up_ring = self.wifi.up_smoother.value();
        }
    }

    fn refresh_wifi(&mut self, backend: &mut Backend, config: &DockConfig, now: f64) {
        if let AppletEnvelope::Ok(value) = backend.call("wifi", "wifiStatus", &[]) {
            self.apply_wifi_status_fields(&value);
        }
        self.finish_wifi_refresh(backend, config, now);
    }

    /// Apply a pushed wifiStatus value without another backend query.
    pub fn apply_wifi_status_update(
        &mut self,
        value: &Value,
        backend: &mut Backend,
        config: &DockConfig,
        now_ms: u64,
    ) {
        self.now_ms = now_ms as f64;
        self.apply_wifi_status_fields(value);
        self.finish_wifi_refresh(backend, config, now_ms as f64);
    }

    fn refresh_bluetooth(&mut self, backend: &mut Backend, config: &DockConfig, now: f64) {
        if let AppletEnvelope::Ok(value) = backend.call("bluetooth", "bluetoothStatus", &[]) {
            let _ = self.bluetooth.apply_status(&value, false);
        }
        if let Some(discovering) = call_bool(backend, "bluetooth", "adapterDiscovering", &[]) {
            self.bluetooth.discovering = discovering;
        }
        let adapter_exists = match self.bluetooth.adapter_exists {
            Some(exists) => Some(exists),
            None => {
                let exists = call_bool(backend, "bluetooth", "adapterExists", &[]);
                self.bluetooth.adapter_exists = exists;
                exists
            }
        };
        if !self.bluetooth.restore_settled {
            if let Some(enabled) = call_bool(
                backend,
                "bluetooth",
                "bluetoothEnabledStore.get",
                &[Value::String("bluetoothEnabled".to_string())],
            ) && adapter_exists.unwrap_or(false)
            {
                if enabled != self.bluetooth.enabled {
                    let _ =
                        backend.call("bluetooth", "setBluetoothEnabled", &[Value::Bool(enabled)]);
                }
                self.bluetooth.restore_settled = true;
            } else if adapter_exists == Some(false) {
                self.bluetooth.restore_settled = true;
            }
        }
        self.finish_bluetooth_refresh(config, now);
        self.refresh_bluetooth_net(backend, config, now);
    }

    fn finish_bluetooth_refresh(&mut self, config: &DockConfig, now: f64) {
        if !self.bluetooth.enabled {
            self.bluetooth.devices.clear();
            self.bluetooth.discovering = false;
            self.bluetooth.busy_path = None;
            self.bluetooth.pending_action = None;
            self.bluetooth.pending_path = None;
            self.bluetooth.pending_then_connect = false;
        }
        self.bluetooth.hidden = !self.bluetooth.enabled;
        let glyph = self.bluetooth.glyph_name().to_string();
        if self.applet_visible("bluetooth") {
            self.bluetooth.step.start_external(
                if self.bluetooth.enabled { 1 } else { 0 },
                now,
                config.timing.external_change,
            );
            self.bluetooth.glyph_fade.set_state(
                glyph,
                now,
                config.timing.fade_anim,
                config.timing.fade_easing,
            );
            self.bluetooth.glyph_fade.advance(now);
        } else {
            self.bluetooth
                .step
                .set_direct(if self.bluetooth.enabled { 1 } else { 0 });
            self.bluetooth.glyph_fade.replace_state(glyph);
        }
        self.bluetooth.step.set_spin(
            2,
            self.applet_visible("bluetooth") && self.bluetooth.discovering,
            now,
        );
    }

    fn refresh_bluetooth_net(&mut self, backend: &mut Backend, config: &DockConfig, now: f64) {
        let visible = self.applet_visible("bluetooth");
        if !visible {
            self.bluetooth.net_visible = false;
            self.bluetooth.down_smoother.stop();
            self.bluetooth.up_smoother.stop();
            return;
        }
        let visibility_changed = !self.bluetooth.net_visible;
        self.bluetooth.net_visible = true;
        let args = serde_json::json!({
            "floor": tinshell_applets::domains::bluetooth::RATE_DEFAULT_FLOOR,
            "windowSeconds": tinshell_applets::domains::bluetooth::RATE_DEFAULT_WINDOW_SECONDS,
        });
        if let AppletEnvelope::Ok(value) = backend.call("bluetooth", "bluetoothRate", &[args]) {
            if let Some(down) = value.get("downRing").and_then(Value::as_f64) {
                let changed = option_f64_changed(self.bluetooth.last_net_down, Some(down));
                self.bluetooth.last_net_down = Some(down);
                if changed || visibility_changed {
                    self.bluetooth.down_smoother.kick(
                        down,
                        now,
                        config,
                        BLUETOOTH_RING_SMOOTH_MS,
                        RING_DEADBAND,
                        true,
                    );
                }
            }
            if let Some(up) = value.get("upRing").and_then(Value::as_f64) {
                let changed = option_f64_changed(self.bluetooth.last_net_up, Some(up));
                self.bluetooth.last_net_up = Some(up);
                if changed || visibility_changed {
                    self.bluetooth.up_smoother.kick(
                        up,
                        now,
                        config,
                        BLUETOOTH_RING_SMOOTH_MS,
                        RING_DEADBAND,
                        true,
                    );
                }
            }
            self.bluetooth.down_ring = self.bluetooth.down_smoother.value();
            self.bluetooth.up_ring = self.bluetooth.up_smoother.value();
        }
    }

    /// Apply a pushed Bluetooth status without another backend query.
    pub fn apply_bluetooth_status_update(&mut self, value: &Value, config: &DockConfig, now: f64) {
        let _ = self.bluetooth.apply_status(value, true);
        self.finish_bluetooth_refresh(config, now);
    }

    /// Apply a pushed Bluetooth device list.
    pub fn apply_bluetooth_devices(&mut self, value: &Value) {
        let Some(items) = value.as_array() else {
            return;
        };
        if !self.bluetooth.enabled {
            self.bluetooth.devices.clear();
            return;
        }
        self.bluetooth.devices = items
            .iter()
            .filter_map(|item| {
                Some(crate::menu::BtDevice {
                    path: item.get("path")?.as_str()?.to_string(),
                    name: item.get("name")?.as_str()?.to_string(),
                    icon: item
                        .get("icon")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    connected: item
                        .get("connected")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    paired: item.get("paired").and_then(Value::as_bool).unwrap_or(false),
                    trusted: item
                        .get("trusted")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                })
            })
            .collect();
    }

    /// Apply a pushed adapter presence flag and update restore state.
    pub fn apply_bluetooth_adapter_exists(
        &mut self,
        exists: bool,
        backend: &mut Backend,
        config: &DockConfig,
        now: f64,
    ) {
        self.bluetooth.adapter_exists = Some(exists);
        if !exists {
            self.bluetooth.restore_settled = true;
            if self.bluetooth.pending_toggle.is_none() {
                self.bluetooth.enabled = false;
            }
            self.bluetooth.connected = false;
            self.finish_bluetooth_refresh(config, now);
            return;
        }
        if !self.bluetooth.restore_settled
            && let Some(enabled) = call_bool(
                backend,
                "bluetooth",
                "bluetoothEnabledStore.get",
                &[Value::String("bluetoothEnabled".to_string())],
            )
        {
            if enabled != self.bluetooth.enabled {
                let _ = backend.call("bluetooth", "setBluetoothEnabled", &[Value::Bool(enabled)]);
            }
            self.bluetooth.restore_settled = true;
        }
    }

    /// Apply a pushed discovering flag.
    pub fn apply_bluetooth_discovering(
        &mut self,
        discovering: bool,
        config: &DockConfig,
        now: f64,
    ) {
        self.bluetooth.discovering = discovering && self.bluetooth.enabled;
        self.finish_bluetooth_refresh(config, now);
    }

    /// Apply a completed Bluetooth action result delivered as an event.
    pub fn apply_bluetooth_action_result(
        &mut self,
        value: &Value,
        backend: &mut Backend,
        config: &DockConfig,
        now: f64,
    ) {
        let action = value
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let ok = value.get("ok").and_then(Value::as_bool).unwrap_or(false);
        let error = value
            .get("error")
            .and_then(Value::as_str)
            .map(str::to_string);
        if action == "setEnabled" {
            let reported = value.get("enabled").and_then(Value::as_bool);
            if let Some(desired) = self.bluetooth.pending_toggle {
                if reported.is_some_and(|enabled| enabled != desired) {
                    return;
                }
                if ok {
                    if let Some(enabled) = reported {
                        self.bluetooth.enabled = enabled;
                    }
                    self.bluetooth.menu_error = None;
                    self.finish_bluetooth_refresh(config, now);
                } else {
                    self.bluetooth.rollback_toggle();
                    self.bluetooth.menu_error =
                        Some(error.unwrap_or_else(|| "Bluetooth toggle failed".into()));
                    self.refresh_bluetooth(backend, config, now);
                }
                return;
            }
            if !ok {
                self.bluetooth.menu_error =
                    Some(error.unwrap_or_else(|| "Bluetooth toggle failed".into()));
            }
            self.refresh_bluetooth(backend, config, now);
            return;
        }
        let pending_path = self.bluetooth.pending_path.take();
        let then_connect = std::mem::take(&mut self.bluetooth.pending_then_connect);
        self.bluetooth.pending_action = None;
        self.bluetooth.busy_path = None;
        if ok && action == "pairDevice" && then_connect {
            if let Some(path) = pending_path {
                self.bluetooth.busy_path = Some(path.clone());
                self.bluetooth.pending_action = Some("connectDevice".to_string());
                self.bluetooth.pending_path = Some(path.clone());
                let result = backend.call("bluetooth", "connectDevice", &[Value::String(path)]);
                if !matches!(&result, AppletEnvelope::Ok(value) if value.get("pending").and_then(Value::as_bool) == Some(true))
                {
                    self.bluetooth.pending_action = None;
                    self.bluetooth.busy_path = None;
                    let (ok, error) = crate::app::connect_result(result);
                    if !ok {
                        self.bluetooth.menu_error =
                            Some(error.unwrap_or_else(|| "Connection failed".into()));
                    }
                }
            }
        } else if ok {
            self.bluetooth.menu_error = None;
        } else {
            let fallback = match action.as_str() {
                "startDiscovery" | "stopDiscovery" => "Discovery failed",
                "disconnectDevice" => "Disconnect failed",
                "removeDevice" => "Forget failed",
                "pairDevice" => "Pairing failed",
                _ => "Connection failed",
            };
            self.bluetooth.menu_error = Some(error.unwrap_or_else(|| fallback.to_string()));
        }
        let _ = (config, now);
    }

    /// Refresh Wi-Fi menu data from cached snapshots and queued scans.
    pub fn refresh_wifi_menu(&mut self, backend: &mut Backend) {
        let mut from_snapshot = false;
        if let AppletEnvelope::Ok(value) = backend.call("wifi", "wifiSnapshot", &[])
            && value.is_object()
            && (value.get("status").is_some() || value.get("networks").is_some())
        {
            self.apply_wifi_snapshot_fields(&value);
            from_snapshot = true;
        }
        if !from_snapshot
            && let AppletEnvelope::Ok(value) = backend.call("wifi", "wifiStatus", &[])
            && let Some(enabled) = value.get("enabled").and_then(Value::as_bool)
        {
            self.apply_wifi_status_fields(&value);
            let _ = enabled;
        }
        if !self.wifi.enabled {
            self.wifi.networks.clear();
            self.wifi.saved.clear();
            return;
        }
        let scanning_now = self.wifi.scanning;
        if let AppletEnvelope::Ok(Value::Array(items)) =
            backend.call("wifi", "scanWifiNetworks", &[])
        {
            let parsed = Self::parse_wifi_networks(items);
            if !parsed.is_empty() || !scanning_now {
                self.apply_wifi_networks_list(parsed.clone());
                if !parsed.is_empty() {
                    self.wifi.scanned = true;
                }
            }
        }
        if let AppletEnvelope::Ok(Value::Array(items)) = backend.call("wifi", "savedSsidList", &[])
        {
            self.wifi.saved = Self::parse_saved_ssids(items);
        }
    }

    /// Refresh Bluetooth menu data from the backend.
    pub fn refresh_bluetooth_menu(&mut self, backend: &mut Backend) {
        if let Some(enabled) = call_bool(backend, "bluetooth", "isBluetoothEnabled", &[]) {
            let _ = self.bluetooth.accept_enabled(enabled);
        }
        if !self.bluetooth.enabled {
            self.bluetooth.discovering = false;
            self.bluetooth.devices.clear();
            return;
        }
        self.bluetooth.discovering =
            call_bool(backend, "bluetooth", "adapterDiscovering", &[]).unwrap_or(false);
        if let AppletEnvelope::Ok(Value::Array(items)) =
            backend.call("bluetooth", "listBluetoothDevices", &[])
        {
            self.apply_bluetooth_devices(&Value::Array(items));
        }
    }

    fn refresh_screengrab(&mut self, backend: &mut Backend, config: &DockConfig, now: f64) {
        let recording = call_bool(backend, "screengrab", "isRecording", &[]).unwrap_or(false);
        self.apply_recording_state(recording, now);
        let _ = config;
    }

    /// Apply recording state from a pushed event or the safety poll.
    pub fn apply_recording_state(&mut self, recording: bool, now: f64) {
        if recording && !self.screengrab.recording {
            self.screengrab.start_ms = Some(now);
        }
        if !recording {
            self.screengrab.start_ms = None;
        }
        self.screengrab.recording = recording;
        self.screengrab.hidden = !recording;
        self.screengrab.attention = recording;
    }

    /// True when a safety poll observed the recorder stop on its own.
    pub fn screengrab_recording_ended(&self, backend: &mut Backend) -> bool {
        let recording = call_bool(backend, "screengrab", "isRecording", &[]).unwrap_or(false);
        self.screengrab.recording && !recording
    }

    fn refresh_power(&mut self, backend: &mut Backend, now: f64) {
        self.power.uptime = match backend.call("system", "systemUptime", &[]) {
            AppletEnvelope::Ok(Value::Number(number)) => number.as_f64(),
            _ => None,
        };
        self.power.text = self
            .power
            .uptime
            .map(|seconds| format_elapsed(seconds as i64));
        let _ = now;
    }

    fn refresh_keyboard(&mut self, backend: &mut Backend, config: &DockConfig, now: f64) {
        if let Some(mode) = call_str(backend, "keyboard", "showMode", &[]) {
            self.keyboard.show_mode = mode;
        }
        if let Some(enabled) = call_bool(backend, "keyboard", "enabled", &[]) {
            self.keyboard.enabled = enabled;
        }
        let step = match self.keyboard.show_mode.as_str() {
            "hide" => 0,
            "show" => 1,
            _ => 2,
        };
        if self.applet_visible("keyboard") {
            self.keyboard
                .step
                .start_external(step, now, config.timing.external_change);
        } else {
            self.keyboard.step.set_direct(step);
        }
    }

    fn refresh_lock_session(&mut self, backend: &mut Backend, _now: f64) {
        if let Some(active) = call_bool(backend, "power", "isInhibitActive", &[]) {
            self.lock_session.apply_inhibit_status(active, false);
        }
        if let Some(enabled) = call_bool(backend, "notifications", "isDndEnabled", &[]) {
            self.lock_session.apply_dnd_state(enabled);
        }
    }

    fn refresh_tablet(&mut self, backend: &mut Backend, config: &DockConfig, now: f64) {
        if let Some(info) = call_str(backend, "tablet", "tabletInfo", &[]) {
            let tablet = info
                .split_whitespace()
                .any(|token| token == "tablet=yes" || token == "tablet=true");
            self.tablet = tablet;
            self.tablet_seeded = true;
            self.keyboard.tablet_active = tablet;
            if tablet && self.keyboard.show_mode.is_empty() {
                self.keyboard.show_mode = "auto".to_string();
            }
        }
        let _ = (config, now);
    }
}

/// Action requested by a selected step.
#[allow(clippy::too_many_arguments)]
pub fn execute_step_action(
    backend: &mut Backend,
    models: &mut LiveModels,
    config: &DockConfig,
    key: &str,
    step: usize,
    now_ms: u64,
    external: &Arc<dyn ExternalRunner>,
    home: &Path,
) {
    let now = now_ms as f64;
    match key {
        "performance" => match step {
            0 => {
                let _ = backend.call(
                    "power-profile",
                    "profileStore.set",
                    &[Value::String("autoProfile".to_string()), Value::Bool(true)],
                );
                let on_ac = matches!(
                    backend.call(
                        "fs",
                        "readFileAsync",
                        &[Value::String("/sys/class/power_supply/AC0/online".to_string())],
                    ),
                    AppletEnvelope::Ok(Value::String(ref text)) if text.trim() == "1"
                );
                let target = if on_ac { "balanced" } else { "power-saver" };
                let _ = backend.call(
                    "power-profile",
                    "writeProfile",
                    &[Value::String(target.to_string())],
                );
                models.performance.auto_mode = true;
                models.performance.profile = target.to_string();
                models.performance.profile_restored = true;
            }
            other => {
                let profile = match other {
                    1 => "power-saver",
                    2 => "balanced",
                    _ => "performance",
                };
                let _ = backend.call(
                    "power-profile",
                    "profileStore.set",
                    &[Value::String("autoProfile".to_string()), Value::Bool(false)],
                );
                let _ = backend.call(
                    "power-profile",
                    "profileStore.set",
                    &[
                        Value::String("profile".to_string()),
                        Value::String(profile.to_string()),
                    ],
                );
                let _ = backend.call(
                    "power-profile",
                    "writeProfile",
                    &[Value::String(profile.to_string())],
                );
                models.performance.auto_mode = false;
                models.performance.profile = profile.to_string();
                models.performance.profile_restored = true;
            }
        },
        "media" => match step {
            0 => {
                let _ = backend.call("mpris", "playPause", &[]);
            }
            1 => {
                let hyprctl = |args: &[&str]| {
                    let args: Vec<String> = args.iter().map(|arg| (*arg).to_string()).collect();
                    external.run(Path::new("hyprctl"), &args)
                };
                if let Some(output) = hyprctl(&["-j", "clients"]) {
                    let clients = String::from_utf8_lossy(&output.stdout).to_string();
                    if let AppletEnvelope::Ok(window) = backend.call(
                        "media-window",
                        "findMediaWindow",
                        &[
                            Value::String(clients.clone()),
                            Value::String(models.media.player.clone()),
                            Value::String(models.media.title.clone()),
                            Value::String(models.media.artist.clone()),
                        ],
                    ) {
                        if let Some(origin) = models.media.goto_origin.take() {
                            let addr = origin.0.filter(|addr| clients.contains(addr));
                            let dispatch = if let Some(addr) = addr {
                                Some(("focuswindow", format!("address:{addr}")))
                            } else {
                                Some(("workspace", origin.1.to_string()))
                            };
                            if let Some((verb, arg)) = dispatch {
                                let _ = hyprctl(&["dispatch", verb, &arg]);
                            }
                        } else {
                            let addr = window.get("addr").and_then(Value::as_str);
                            let ws = window.get("ws").and_then(Value::as_i64);
                            let origin_ws = hyprctl(&["-j", "activeworkspace"])
                                .and_then(|out| {
                                    serde_json::from_slice::<Value>(&out.stdout)
                                        .ok()
                                        .and_then(|v| v.get("id").and_then(Value::as_i64))
                                })
                                .unwrap_or(1);
                            models.media.goto_origin = Some((addr.map(str::to_string), origin_ws));
                            if let Some(addr) = addr {
                                let _ = hyprctl(&[
                                    "dispatch",
                                    "focuswindow",
                                    &format!("address:{addr}"),
                                ]);
                            } else if let Some(ws) = ws {
                                let _ = hyprctl(&["dispatch", "workspace", &ws.to_string()]);
                            }
                        }
                    }
                }
            }
            2 => {
                let _ = backend.call("mpris", "previous", &[]);
            }
            3 => {
                let _ = backend.call("mpris", "next", &[]);
            }
            _ => {}
        },
        "wifi" => match step {
            0 => {
                let _ = backend.call("wifi", "setWifiEnabled", &[Value::Bool(false)]);
            }
            1 => {
                let _ = backend.call("wifi", "setWifiEnabled", &[Value::Bool(true)]);
            }
            2 if models.wifi.enabled => {
                if models.wifi.scanning {
                    models.wifi.scanning = false;
                    models.wifi.menu_scan = false;
                    models.wifi.scan_deadline_ms = None;
                    models.wifi.step.set_spin(2, false, now);
                } else {
                    models.wifi.scanning = true;
                    let _ = backend.call("wifi", "rescanWifi", &[]);
                    models.wifi.scan_deadline_ms = Some(now + 2800.0);
                    models.wifi.step.set_spin(2, true, now);
                }
            }
            3 => {}
            _ => {}
        },
        "bluetooth" => match step {
            0 | 1 => {
                let enable = step == 1;
                if models.bluetooth.pending_toggle == Some(enable) {
                    return;
                }
                if models.bluetooth.pending_toggle.is_none() {
                    models.bluetooth.pending_toggle_previous = Some(models.bluetooth.enabled);
                }
                models.bluetooth.pending_toggle = Some(enable);
                models.bluetooth.enabled = enable;
                models.bluetooth.menu_error = None;
                models.finish_bluetooth_refresh(config, now);
                let result =
                    backend.call("bluetooth", "setBluetoothEnabled", &[Value::Bool(enable)]);
                let _ = backend.call(
                    "bluetooth",
                    "bluetoothEnabledStore.set",
                    &[
                        Value::String("bluetoothEnabled".to_string()),
                        Value::Bool(enable),
                    ],
                );
                if !crate::app::action_is_pending(&result) {
                    let (ok, error) = crate::app::connect_result(result);
                    if ok {
                        models.bluetooth.pending_toggle = None;
                        models.bluetooth.pending_toggle_previous = None;
                        models.finish_bluetooth_refresh(config, now);
                    } else {
                        models.bluetooth.rollback_toggle();
                        models.bluetooth.menu_error =
                            Some(error.unwrap_or_else(|| "Bluetooth toggle failed".into()));
                        models.refresh_bluetooth(backend, config, now);
                    }
                }
            }
            2 if models.bluetooth.enabled => {
                let discovering =
                    call_bool(backend, "bluetooth", "adapterDiscovering", &[]).unwrap_or(false);
                if discovering {
                    let _ = backend.call("bluetooth", "stopDiscovery", &[]);
                } else {
                    let _ = backend.call("bluetooth", "startDiscovery", &[]);
                }
            }
            3 => {}
            _ => {}
        },
        "lockSession" => match step {
            0 => {
                let desired = !models.lock_session.inhibit;
                if models.lock_session.pending_inhibit == Some(desired) {
                    return;
                }
                if models.lock_session.pending_inhibit.is_none() {
                    models.lock_session.pending_inhibit_previous =
                        Some(models.lock_session.inhibit);
                }
                models.lock_session.pending_inhibit = Some(desired);
                models.lock_session.inhibit = desired;
                let result = backend.call(
                    "power",
                    "executePowerAction",
                    &[Value::String("inhibit".to_string()), Value::Bool(true)],
                );
                if matches!(result, AppletEnvelope::Error(_)) {
                    models.lock_session.rollback_inhibit();
                }
            }
            1 => {
                let desired = !models.lock_session.dnd_enabled;
                match backend.call("notifications", "setDnd", &[Value::Bool(desired)]) {
                    AppletEnvelope::Ok(value) => {
                        let reported = value.as_bool().unwrap_or(desired);
                        models.lock_session.apply_dnd_state(reported);
                    }
                    AppletEnvelope::Error(_) => {}
                }
            }
            2 => {
                let _ = backend.call(
                    "power",
                    "executePowerAction",
                    &[Value::String("lock".to_string()), Value::Bool(true)],
                );
            }
            3 => {
                let _ = backend.call(
                    "power",
                    "executePowerAction",
                    &[Value::String("logout".to_string()), Value::Bool(true)],
                );
            }
            _ => {}
        },
        "power" => {
            let action = match step {
                0 => "sleep",
                1 => "hibernate",
                2 => "reboot",
                _ => "shutdown",
            };
            let _ = backend.call(
                "power",
                "executePowerAction",
                &[Value::String(action.to_string()), Value::Bool(true)],
            );
        }
        "keyboard" => {
            let enabled = call_bool(backend, "keyboard", "enabled", &[]).unwrap_or(false);
            if enabled && models.keyboard.tablet_active {
                let mode = match step {
                    0 => Some("hide"),
                    1 => Some("show"),
                    2 => Some("auto"),
                    _ => None,
                };
                if let Some(mode) = mode {
                    let _ = backend.call(
                        "keyboard",
                        "setShowMode",
                        &[Value::String(mode.to_string())],
                    );
                    models.keyboard.show_mode = mode.to_string();
                    models.keyboard.step.set_direct(step);
                    models.keyboard.step.target = step as f64;
                } else if step == 3 {
                    let _ = backend.call("keyboard", "nextLayout", &[]);
                    models.keyboard.step.set_direct(3);
                    models.keyboard.step.target = 3.0;
                }
            }
        }
        "screengrab" => match step {
            0 | 1 | 3 => {}
            2 => {
                let dir = config.screengrab.dir.clone();
                let home = home.to_path_buf();
                let runner = external.clone();
                std::thread::spawn(move || {
                    let expanded = if let Some(rest) = dir.strip_prefix("~/") {
                        home.join(rest).to_string_lossy().to_string()
                    } else {
                        dir
                    };
                    let _ = runner.run(Path::new("xdg-open"), &[expanded]);
                });
            }
            _ => {}
        },
        _ => {}
    }
}

fn low_battery_state_path() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .map(|home| std::path::PathBuf::from(home).join(".local").join("state"))
        })
        .unwrap_or_else(|| std::path::PathBuf::from("/tmp"));
    base.join("tinshell")
        .join("apps")
        .join("battery")
        .join("state.json")
}

fn read_low_battery_warned() -> bool {
    let Ok(text) = std::fs::read_to_string(low_battery_state_path()) else {
        return false;
    };
    serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|value| value.get("lowBatteryWarned").and_then(Value::as_bool))
        .unwrap_or(false)
}

fn write_low_battery_warned(warned: bool) {
    let path = low_battery_state_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let text = serde_json::json!({
        "version": 1,
        "lowBatteryWarned": warned
    })
    .to_string();
    let _ = std::fs::write(&path, format!("{text}\n"));
}

pub fn format_elapsed(seconds: i64) -> String {
    let seconds = seconds.max(0);
    if seconds < 60 {
        return format!("{seconds}s");
    }
    let minutes = ((seconds as f64) / 60.0).round() as i64;
    if minutes < 60 {
        return format!("{minutes}m");
    }
    let hours = ((seconds as f64) / 3600.0).round() as i64;
    if hours < 100 {
        return format!("{hours}h");
    }
    let days = ((seconds as f64) / 86_400.0).round() as i64;
    format!("{days}d")
}

impl PerformanceLive {
    pub fn profile_step(&self) -> Option<usize> {
        if self.auto_mode {
            return Some(0);
        }
        Some(match self.profile.as_str() {
            "power-saver" => 1,
            "performance" => 3,
            _ => 2,
        })
    }
}

/// Pointer helpers for panel drags shared with the renderer.
pub fn panel_grow_coord(geometry: &DockGeometry, x: f64, y: f64) -> f64 {
    match geometry.row_axis {
        Axis::Y => x,
        Axis::X => y,
    }
}

pub fn panel_value_coord(geometry: &DockGeometry, x: f64, y: f64) -> f64 {
    match geometry.grow_axis {
        Axis::Y => y,
        Axis::X => x,
    }
}

/// WiFi rate rings glide over this fixed span between 1.5 s net samples.
pub const WIFI_RING_SMOOTH_MS: f64 = 500.0;
/// Bluetooth rate rings glide over this fixed span between 1.5 s rate samples.
pub const BLUETOOTH_RING_SMOOTH_MS: f64 = 500.0;
const RING_DEADBAND: f64 = 2.0;

fn wall_epoch_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

pub fn step_value_from_coord(
    config: &DockConfig,
    geometry: &DockGeometry,
    coord: f64,
    count: usize,
) -> f64 {
    let max = count.saturating_sub(1).max(1) as f64;
    icon_centre_y_to_value(config, geometry, coord, 0.0, max)
}

pub fn step_coord_for_value(
    config: &DockConfig,
    geometry: &DockGeometry,
    value: f64,
    count: usize,
) -> f64 {
    let max = count.saturating_sub(1).max(1) as f64;
    value_to_icon_centre_y(config, geometry, value, 0.0, max)
}
