use super::*;
use crate::config::APPLET_BATTERY;

/// Battery applet live state.
#[derive(Debug, Clone)]
pub struct BatteryLive {
    pub percentage: f64,
    pub wattage: Option<f64>,
    pub wattage_tick: ValueTick,
    pub status: String,
    pub ac_online: Option<bool>,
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
    /// True after the first successful batteryState read in this process.
    pub readable: bool,
}

impl Default for BatteryLive {
    fn default() -> Self {
        Self {
            percentage: 100.0,
            wattage: None,
            wattage_tick: ValueTick::new(1.0),
            status: "Unknown".to_string(),
            ac_online: None,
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
            readable: false,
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

/// One parsed GPU telemetry response.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GpuReading {
    pub client: bool,
    pub usage: Option<f64>,
    pub vram: Option<f64>,
}

/// Performance applet live state.
#[derive(Debug, Clone)]
pub struct PerformanceLive {
    pub cpu: f64,
    pub ram: f64,
    pub gpu_status: Option<String>,
    pub gpu_next_probe_ms: Option<f64>,
    pub gpu_spinner: tinshell_applets::ring_spinner::ChaseSpinner,
    pub gpu_spinner_deferred: bool,
    pub gpu_pending: Option<GpuReading>,
    pub temp: Option<f64>,
    pub temp_tick: ValueTick,
    pub gpu_colour: String,
    pub profile: String,
    pub auto_mode: bool,
    pub cpu_smoother: RingSmoother,
    pub ram_smoother: RingSmoother,
    pub gpu_smoother: RingSmoother,
    pub vram_smoother: RingSmoother,
    pub step: StepLive,
    pub tlp_colour: String,
    pub profile_restored: bool,
    pub visible: bool,
    pub poll_visible: bool,
    /// True after the first CPU and memory readings succeeded.
    pub readable: bool,
}

impl Default for PerformanceLive {
    fn default() -> Self {
        Self {
            cpu: 0.0,
            ram: 0.0,
            gpu_status: None,
            gpu_next_probe_ms: None,
            gpu_spinner: tinshell_applets::ring_spinner::ChaseSpinner::default(),
            gpu_spinner_deferred: false,
            gpu_pending: None,
            temp: None,
            temp_tick: ValueTick::new(1.0),
            gpu_colour: "none".to_string(),
            profile: "balanced".to_string(),
            auto_mode: false,
            cpu_smoother: RingSmoother::new(),
            ram_smoother: RingSmoother::new(),
            gpu_smoother: RingSmoother::new(),
            vram_smoother: RingSmoother::new(),
            step: StepLive::new(2),
            tlp_colour: "none".to_string(),
            profile_restored: false,
            visible: true,
            poll_visible: false,
            readable: false,
        }
    }
}

/// Closed media progress ring refresh cadence.
pub const MEDIA_PROGRESS_CLOSED_MS: f64 = 1_000.0;
/// Open media panel progress animation cadence.
pub const MEDIA_PROGRESS_OPEN_MS: f64 = 50.0;
/// Quantized steps for the closed media progress ring.
pub const MEDIA_PROGRESS_CLOSED_STEPS: f64 = 200.0;
/// Position error above normal playback drift that marks a skip or scrub.
pub const MEDIA_SEEK_DISCONTINUITY_US: i64 = 1_500_000;
/// Duration of the directional media ring sweep after a skip or scrub.
pub const MEDIA_SEEK_SWEEP_MS: f64 = 240.0;
/// Grace before a missing player hides the media applet. One second covers a
/// skip gap across the greeter's 1 s MPRIS poll.
pub const MEDIA_HIDE_GRACE_MS: f64 = 1_000.0;

/// Playback direction of a detected skip or scrub.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaSeekDirection {
    Backward,
    Forward,
}

/// Directional media progress ring motion between two sampled positions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MediaSeekMotion {
    pub direction: MediaSeekDirection,
    pub from: f64,
    pub to: f64,
    pub start_ms: f64,
    pub dur_ms: f64,
}

impl MediaSeekMotion {
    pub fn is_complete(&self, now_ms: f64) -> bool {
        !now_ms.is_finite() || self.dur_ms <= 0.0 || now_ms >= self.start_ms + self.dur_ms
    }

    pub fn value(&self, now_ms: f64) -> f64 {
        if self.is_complete(now_ms) {
            return self.to;
        }
        let t = ((now_ms - self.start_ms) / self.dur_ms).clamp(0.0, 1.0);
        (self.from + (self.to - self.from) * ease_out_cubic(t)).clamp(0.0, 1.0)
    }
}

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
    /// Deadline for a pending hide after a no-player reading.
    pub hide_deadline_ms: Option<f64>,
    /// True when the media applet is painted in the dock row.
    pub visible: bool,
    /// True while the media panel is open or retiring.
    pub panel_open: bool,
    pub goto_origin: Option<(Option<String>, i64)>,
    pub step: StepLive,
    pub progress_next_ms: Option<f64>,
    pub(super) progress_panel_open: bool,
    /// Directional ring sweep started by a detected skip or scrub.
    pub seek_motion: Option<MediaSeekMotion>,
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
            hide_deadline_ms: None,
            visible: true,
            panel_open: false,
            goto_origin: None,
            step: StepLive::new(0),
            progress_next_ms: None,
            progress_panel_open: false,
            seek_motion: None,
        }
    }
}

impl MediaLive {
    pub(super) fn raw_progress(&self, now_ms: f64) -> f64 {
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
        if let Some(motion) = self.seek_motion
            && !motion.is_complete(now_ms)
        {
            return motion.value(now_ms);
        }
        let raw = self.raw_progress(now_ms);
        if self.panel_open {
            return raw;
        }
        if raw >= 1.0 {
            return 1.0;
        }
        (raw * MEDIA_PROGRESS_CLOSED_STEPS).floor() / MEDIA_PROGRESS_CLOSED_STEPS
    }

    /// Next frame deadline while the seek sweep runs, or None when settled.
    pub fn seek_deadline_ms(&self, now_ms: f64, framerate: f64) -> Option<f64> {
        let motion = self.seek_motion?;
        if motion.is_complete(now_ms) {
            return Some(motion.start_ms + motion.dur_ms);
        }
        frame_deadline_ms(motion.start_ms, motion.dur_ms, now_ms, framerate)
    }
}

/// Wi-Fi applet live state.
#[derive(Debug, Clone)]
pub struct WifiLive {
    pub enabled: bool,
    pub pending_toggle: Option<bool>,
    pub pending_toggle_previous: Option<bool>,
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
            pending_toggle: None,
            pending_toggle_previous: None,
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
        if let Some(signal) = value.get("signal").and_then(Value::as_i64) {
            self.signal = signal;
        }
        if let Some(connectivity) = value.get("connectivity").and_then(Value::as_str) {
            self.connectivity = connectivity.to_string();
        }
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

pub(super) fn low_battery_state_path() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .map(|home| std::path::PathBuf::from(home).join(".local").join("state"))
        })
        .unwrap_or_else(|| std::path::PathBuf::from("/tmp"));
    base.join("tinshell")
        .join("apps")
        .join(APPLET_BATTERY)
        .join("state.json")
}

pub(super) fn read_low_battery_warned() -> bool {
    let Ok(text) = std::fs::read_to_string(low_battery_state_path()) else {
        return false;
    };
    serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|value| value.get("lowBatteryWarned").and_then(Value::as_bool))
        .unwrap_or(false)
}

pub(super) fn write_low_battery_warned(warned: bool) {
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

/// WiFi rate rings glide over this fixed span between 1.5 s net samples.
pub const WIFI_RING_SMOOTH_MS: f64 = 500.0;
/// Bluetooth rate rings glide over this fixed span between 1.5 s rate samples.
pub const BLUETOOTH_RING_SMOOTH_MS: f64 = 500.0;
pub(super) const RING_DEADBAND: f64 = 2.0;

pub(super) fn wall_epoch_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}
