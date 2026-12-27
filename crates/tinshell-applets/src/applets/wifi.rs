//! Wifi dock applet module.
//!
//! Draws the connection-state glyph with overlapping download and upload rate
//! rings, and exposes the step selector and menu model for the host.

use std::f64::consts::PI;

use serde_json::Value;
use tinshell_draw::{Canvas, OverlapRing, Paint, TextStyleWeight};

use crate::applet::{Applet, AppletIcon};
use crate::backend::BackendUpdate;
use crate::domains::wifi::{WifiActionResult, WifiNetwork, WifiStatus};

pub const SCAN_WINDOW_MS: u64 = 2800;
pub const POLL_MS: u64 = 30_000;
pub const CONNECT_RETRY_DELAY_MS: u64 = 1200;
pub const FORGET_REFRESH_DELAY_MS: u64 = 500;
pub const DISCONNECT_REFRESH_DELAY_MS: u64 = 500;
pub const ACTION_WATCHDOG_MS: u64 = 20_000;
pub const STATUS_TIMEOUT_MS: u64 = 3000;
pub const SCAN_TIMEOUT_MS: u64 = 4000;
pub const SAVED_TIMEOUT_MS: u64 = 4000;
pub const PRIME_TIMEOUT_MS: u64 = 1500;
pub const MENU_POLL_MS: u64 = 5000;

/// Fallback status when the menu's initial status read times out.
pub fn prime_timeout_status() -> WifiStatus {
    WifiStatus {
        enabled: true,
        connected: false,
        signal: 0,
        connectivity: "unknown".to_string(),
    }
}

/// Fallback status when a menu poll's status read times out.
pub fn refresh_timeout_status() -> WifiStatus {
    prime_timeout_status()
}

#[derive(Debug, Clone, PartialEq)]
pub struct WifiIcons {
    pub wifi_disabled: String,
    pub scanning_weak: String,
    pub scanning_fair: String,
    pub scanning_good: String,
    pub scanning_strong: String,
    pub connected_weak: String,
    pub connected_fair: String,
    pub connected_good: String,
    pub connected_strong: String,
    pub no_internet_weak: String,
    pub no_internet_fair: String,
    pub no_internet_good: String,
    pub no_internet_strong: String,
    pub wifi_off: String,
    pub wifi_on: String,
    pub wifi_reconnect: String,
    pub wifi_open: String,
    pub menu_wifi_weak: String,
    pub menu_wifi_fair: String,
    pub menu_wifi_good: String,
    pub menu_wifi_strong: String,
    pub menu_lock: String,
    pub menu_check: String,
    pub menu_forget: String,
    pub menu_spinner: String,
}

impl Default for WifiIcons {
    fn default() -> Self {
        Self {
            wifi_disabled: "\u{f092e}".into(),
            scanning_weak: "\u{f091f}".into(),
            scanning_fair: "\u{f0922}".into(),
            scanning_good: "\u{f0925}".into(),
            scanning_strong: "\u{f0928}".into(),
            connected_weak: "\u{f0921}".into(),
            connected_fair: "\u{f0924}".into(),
            connected_good: "\u{f0927}".into(),
            connected_strong: "\u{f092a}".into(),
            no_internet_weak: "\u{f0920}".into(),
            no_internet_fair: "\u{f0923}".into(),
            no_internet_good: "\u{f0926}".into(),
            no_internet_strong: "\u{f0929}".into(),
            wifi_off: "\u{f05aa}".into(),
            wifi_on: "\u{f05a9}".into(),
            wifi_reconnect: "\u{ead2}".into(),
            wifi_open: "\u{f16c6}".into(),
            menu_wifi_weak: "\u{f091f}".into(),
            menu_wifi_fair: "\u{f0922}".into(),
            menu_wifi_good: "\u{f0925}".into(),
            menu_wifi_strong: "\u{f0928}".into(),
            menu_lock: "\u{f033e}".into(),
            menu_check: "\u{f012c}".into(),
            menu_forget: "\u{f0a79}".into(),
            menu_spinner: "\u{f0450}".into(),
        }
    }
}

fn colour(red: f64, green: f64, blue: f64, alpha: f64) -> Paint {
    Paint::new(red, green, blue, alpha)
}

#[derive(Debug, Clone, PartialEq)]
pub struct WifiConfig {
    pub layout_icon_size: f64,
    pub font_family: String,
    pub font_icon_size: f64,
    pub ring_thickness: f64,
    pub disc: Paint,
    pub backdrop_alpha: f64,
    pub disc_over_backdrop: bool,
    pub glyph_colour: Paint,
    pub text_shadow: Paint,
    pub text_shadow_offset: f64,
    pub ring_down: Paint,
    pub ring_up: Paint,
    pub icons: WifiIcons,
    pub step_colours: [Paint; 4],
    pub wifi_floor: f64,
    pub wifi_window: f64,
    pub poll_ms: u64,
    pub scan_window_ms: u64,
}

impl Default for WifiConfig {
    fn default() -> Self {
        Self {
            layout_icon_size: 34.0,
            font_family: "JetBrainsMono Nerd Font".into(),
            font_icon_size: 15.0,
            ring_thickness: 2.5,
            disc: colour(0.04, 0.05, 0.07, 0.45),
            backdrop_alpha: 0.35,
            disc_over_backdrop: true,
            glyph_colour: colour(0.94, 0.94, 0.94, 0.92),
            text_shadow: colour(0.0, 0.0, 0.0, 0.44),
            text_shadow_offset: 1.0,
            ring_down: colour(0.56, 0.84, 0.64, 1.0),
            ring_up: colour(0.96, 0.73, 0.55, 1.0),
            icons: WifiIcons::default(),
            step_colours: [
                colour(0.85, 0.25, 0.25, 0.8),
                colour(0.2, 0.8, 0.2, 0.9),
                colour(0.3, 0.6, 0.95, 0.9),
                colour(0.92, 0.92, 0.92, 0.8),
            ],
            wifi_floor: 100_000.0,
            wifi_window: 30.0,
            poll_ms: POLL_MS,
            scan_window_ms: SCAN_WINDOW_MS,
        }
    }
}

fn number_at(value: Option<&Value>, fallback: f64) -> f64 {
    value.and_then(Value::as_f64).unwrap_or(fallback)
}

fn string_at(value: Option<&Value>, fallback: &str) -> String {
    value
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| fallback.to_string())
}

fn parse_paint(value: Option<&Value>, fallback: Paint) -> Paint {
    let Some(object) = value.and_then(Value::as_object) else {
        return fallback;
    };
    let rgb = object.get("rgb").and_then(Value::as_array);
    let channels = rgb.and_then(|items| {
        if items.len() == 3 {
            Some((items[0].as_f64()?, items[1].as_f64()?, items[2].as_f64()?))
        } else {
            None
        }
    });
    match channels {
        Some((red, green, blue)) => {
            Paint::new(red, green, blue, number_at(object.get("alpha"), fallback.a))
        }
        None => fallback,
    }
}

impl WifiConfig {
    /// Read the wifi-relevant keys from a dock config document. Omitted or
    /// malformed keys keep their shipped defaults.
    pub fn from_dock_config(root: &Value) -> Self {
        let defaults = Self::default();
        let layout = root.get("layout");
        let fonts = root.get("fonts");
        let timing = root.get("timing");
        let appearance = root.get("appearance");
        let icons = appearance.and_then(|value| value.get("icons"));
        let ring_colours = appearance.and_then(|value| value.get("ringColours"));
        let wifi_rate = ring_colours.and_then(|value| value.get("wifiRate"));
        let step_colours = appearance
            .and_then(|value| value.get("stepColours"))
            .and_then(|value| value.get("wifi"))
            .and_then(Value::as_array);
        let mut steps = defaults.step_colours;
        if let Some(items) = step_colours {
            for (index, item) in items.iter().take(4).enumerate() {
                steps[index] = parse_paint(Some(item), defaults.step_colours[index]);
            }
        }
        let fallback_icon = WifiIcons::default();
        let icon = |key: &str, default: &str| string_at(icons.and_then(|v| v.get(key)), default);
        let appearance_wifi = appearance.and_then(|value| value.get("wifi"));
        Self {
            layout_icon_size: number_at(
                layout.and_then(|v| v.get("iconSize")),
                defaults.layout_icon_size,
            ),
            font_family: string_at(fonts.and_then(|v| v.get("family")), &defaults.font_family),
            font_icon_size: number_at(
                fonts.and_then(|v| v.get("iconSize")),
                defaults.font_icon_size,
            ),
            ring_thickness: number_at(
                appearance.and_then(|v| v.get("ringThickness")),
                defaults.ring_thickness,
            ),
            disc: parse_paint(appearance.and_then(|v| v.get("disc")), defaults.disc),
            backdrop_alpha: number_at(
                appearance
                    .and_then(|v| v.get("backdrop"))
                    .and_then(|v| v.get("alpha")),
                defaults.backdrop_alpha,
            ),
            disc_over_backdrop: true,
            glyph_colour: parse_paint(
                appearance.and_then(|v| v.get("glyphColour")),
                defaults.glyph_colour,
            ),
            text_shadow: parse_paint(
                appearance.and_then(|v| v.get("textShadow")),
                defaults.text_shadow,
            ),
            text_shadow_offset: number_at(
                appearance
                    .and_then(|v| v.get("textShadow"))
                    .and_then(|v| v.get("offset")),
                defaults.text_shadow_offset,
            ),
            ring_down: parse_paint(wifi_rate.and_then(|v| v.get("down")), defaults.ring_down),
            ring_up: parse_paint(wifi_rate.and_then(|v| v.get("up")), defaults.ring_up),
            icons: WifiIcons {
                wifi_disabled: icon("wifiDisabled", &fallback_icon.wifi_disabled),
                scanning_weak: icon("wifiScanningWeak", &fallback_icon.scanning_weak),
                scanning_fair: icon("wifiScanningFair", &fallback_icon.scanning_fair),
                scanning_good: icon("wifiScanningGood", &fallback_icon.scanning_good),
                scanning_strong: icon("wifiScanningStrong", &fallback_icon.scanning_strong),
                connected_weak: icon("wifiConnectedWeak", &fallback_icon.connected_weak),
                connected_fair: icon("wifiConnectedFair", &fallback_icon.connected_fair),
                connected_good: icon("wifiConnectedGood", &fallback_icon.connected_good),
                connected_strong: icon("wifiConnectedStrong", &fallback_icon.connected_strong),
                no_internet_weak: icon("wifiNoInternetWeak", &fallback_icon.no_internet_weak),
                no_internet_fair: icon("wifiNoInternetFair", &fallback_icon.no_internet_fair),
                no_internet_good: icon("wifiNoInternetGood", &fallback_icon.no_internet_good),
                no_internet_strong: icon("wifiNoInternetStrong", &fallback_icon.no_internet_strong),
                wifi_off: icon("wifiOff", &fallback_icon.wifi_off),
                wifi_on: icon("wifiOn", &fallback_icon.wifi_on),
                wifi_reconnect: icon("wifiReconnect", &fallback_icon.wifi_reconnect),
                wifi_open: icon("wifiOpen", &fallback_icon.wifi_open),
                menu_wifi_weak: icon("menuWifiWeak", &fallback_icon.menu_wifi_weak),
                menu_wifi_fair: icon("menuWifiFair", &fallback_icon.menu_wifi_fair),
                menu_wifi_good: icon("menuWifiGood", &fallback_icon.menu_wifi_good),
                menu_wifi_strong: icon("menuWifiStrong", &fallback_icon.menu_wifi_strong),
                menu_lock: icon("menuLock", &fallback_icon.menu_lock),
                menu_check: icon("menuCheck", &fallback_icon.menu_check),
                menu_forget: icon("menuForget", &fallback_icon.menu_forget),
                menu_spinner: icon("menuSpinner", &fallback_icon.menu_spinner),
            },
            step_colours: steps,
            wifi_floor: number_at(
                appearance_wifi.and_then(|v| v.get("floor")),
                defaults.wifi_floor,
            ),
            wifi_window: number_at(
                appearance_wifi.and_then(|v| v.get("window")),
                defaults.wifi_window,
            ),
            poll_ms: number_at(
                timing
                    .and_then(|v| v.get("poll"))
                    .and_then(|v| v.get("wifi")),
                defaults.poll_ms as f64,
            )
            .max(0.0) as u64,
            scan_window_ms: defaults.scan_window_ms,
        }
    }

    fn effective_disc_alpha(&self) -> f64 {
        if self.disc_over_backdrop {
            (self.disc.a - self.backdrop_alpha).clamp(0.0, 1.0)
        } else {
            self.disc.a
        }
    }

    fn disc_paint(&self) -> Paint {
        self.disc.with_alpha(self.effective_disc_alpha())
    }

    fn shadow_paint(&self, alpha: f64) -> Paint {
        self.text_shadow.with_alpha(alpha)
    }
}

/// The four wifi step options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiStep {
    pub label: &'static str,
    pub emoji: String,
}

pub fn steps(config: &WifiConfig) -> [WifiStep; 4] {
    [
        WifiStep {
            label: "Disable WiFi",
            emoji: config.icons.wifi_off.clone(),
        },
        WifiStep {
            label: "Enable WiFi",
            emoji: config.icons.wifi_on.clone(),
        },
        WifiStep {
            label: "Scan WiFi",
            emoji: config.icons.wifi_reconnect.clone(),
        },
        WifiStep {
            label: "Open menu",
            emoji: config.icons.wifi_open.clone(),
        },
    ]
}

/// Signal buckets shared by the icon picker and the menu glyphs.
pub fn signal_tier(signal: i64) -> u8 {
    if signal <= 25 {
        0
    } else if signal <= 50 {
        1
    } else if signal <= 75 {
        2
    } else {
        3
    }
}

pub fn pick_icon(status: &WifiStatus, config: &WifiConfig) -> String {
    let icons = &config.icons;
    if !status.enabled {
        return icons.wifi_disabled.clone();
    }
    let no_internet = status.connectivity != "full" && status.connectivity != "unknown";
    match (status.connected, no_internet, signal_tier(status.signal)) {
        (false, _, 0) => icons.scanning_weak.clone(),
        (false, _, 1) => icons.scanning_fair.clone(),
        (false, _, 2) => icons.scanning_good.clone(),
        (false, _, _) => icons.scanning_strong.clone(),
        (true, true, 0) => icons.no_internet_weak.clone(),
        (true, true, 1) => icons.no_internet_fair.clone(),
        (true, true, 2) => icons.no_internet_good.clone(),
        (true, true, _) => icons.no_internet_strong.clone(),
        (true, false, 0) => icons.connected_weak.clone(),
        (true, false, 1) => icons.connected_fair.clone(),
        (true, false, 2) => icons.connected_good.clone(),
        (true, false, _) => icons.connected_strong.clone(),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum WifiStepCommand {
    SetEnabled(bool),
    Rescan,
    OpenMenu,
    CloseMenu,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WifiStepEffect {
    pub commands: Vec<WifiStepCommand>,
    pub close: bool,
    pub external_change: Option<u8>,
    pub spin: Option<bool>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WifiRates {
    pub down_ring: f64,
    pub up_ring: f64,
}

impl Default for WifiRates {
    fn default() -> Self {
        Self {
            down_ring: 0.0,
            up_ring: 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiMenuScanEffect {
    pub spin: Option<bool>,
    pub rescan: bool,
}

pub struct WifiApplet {
    config: WifiConfig,
    status: WifiStatus,
    rates: WifiRates,
    pub scanning: bool,
    pub menu_scan: bool,
    scan_remaining_ms: Option<u64>,
    last_tick_ms: Option<u64>,
}

impl WifiApplet {
    pub fn new() -> Self {
        Self::with_config(WifiConfig::default())
    }

    pub fn with_config(config: WifiConfig) -> Self {
        Self {
            config,
            status: WifiStatus::default(),
            rates: WifiRates::default(),
            scanning: false,
            menu_scan: false,
            scan_remaining_ms: None,
            last_tick_ms: None,
        }
    }

    pub fn config(&self) -> &WifiConfig {
        &self.config
    }

    pub fn status(&self) -> &WifiStatus {
        &self.status
    }

    /// Replace the current status. Returns the external step change the host
    /// should apply, unless the menu is open (`menu_open`).
    pub fn set_status(&mut self, status: WifiStatus, menu_open: bool) -> Option<u8> {
        let enabled = status.enabled;
        self.status = status;
        if menu_open {
            None
        } else {
            Some(if enabled { 1 } else { 0 })
        }
    }

    pub fn set_rates(&mut self, rates: WifiRates) {
        self.rates = rates;
    }

    pub fn initial_step(&self) -> u8 {
        if self.status.enabled { 1 } else { 0 }
    }

    pub fn hidden(&self) -> bool {
        !self.status.enabled
    }

    pub fn step_colour(&self, index: usize) -> Paint {
        self.config
            .step_colours
            .get(index)
            .copied()
            .unwrap_or(self.config.step_colours[0])
    }

    pub fn start_scan(&mut self) -> bool {
        if self.scanning {
            return false;
        }
        self.scanning = true;
        self.scan_remaining_ms = Some(self.config.scan_window_ms);
        true
    }

    pub fn stop_scan(&mut self) -> bool {
        self.menu_scan = false;
        let was_scanning = self.scanning || self.scan_remaining_ms.is_some();
        self.scanning = false;
        self.scan_remaining_ms = None;
        was_scanning
    }

    /// Report whether the wifi menu wants the scan glyph spinning. A new scan
    /// also fires a rescan request.
    pub fn set_menu_scan(&mut self, on: bool) -> WifiMenuScanEffect {
        if on {
            self.menu_scan = true;
            if self.start_scan() {
                WifiMenuScanEffect {
                    spin: Some(true),
                    rescan: true,
                }
            } else {
                WifiMenuScanEffect {
                    spin: None,
                    rescan: false,
                }
            }
        } else {
            self.stop_scan();
            WifiMenuScanEffect {
                spin: None,
                rescan: false,
            }
        }
    }

    /// Advance the scan spinner window. Returns true while the spin remains
    /// active, false when it stopped.
    pub fn tick_scan(&mut self, elapsed_ms: u64) -> bool {
        let Some(remaining) = self.scan_remaining_ms else {
            return false;
        };
        let left = remaining.saturating_sub(elapsed_ms);
        if left > 0 {
            self.scan_remaining_ms = Some(left);
            return true;
        }
        if self.menu_scan {
            self.scan_remaining_ms = Some(self.config.scan_window_ms);
            return true;
        }
        self.stop_scan();
        false
    }

    /// Run the step selector. `pinned` means the wifi menu is open, which
    /// keeps enable/disable/reconnect from closing the panel.
    pub fn on_select(&mut self, step: u8, pinned: bool) -> WifiStepEffect {
        let mut effect = WifiStepEffect {
            commands: Vec::new(),
            close: false,
            external_change: None,
            spin: None,
        };
        match step {
            0 => effect.commands.push(WifiStepCommand::SetEnabled(false)),
            1 => effect.commands.push(WifiStepCommand::SetEnabled(true)),
            2 => {
                if self.status.enabled {
                    if self.scanning {
                        self.stop_scan();
                        effect.spin = Some(false);
                    } else {
                        self.start_scan();
                        effect.commands.push(WifiStepCommand::Rescan);
                        effect.spin = Some(true);
                    }
                }
                effect.external_change = Some(self.initial_step());
            }
            3 => {
                if pinned {
                    effect.commands.push(WifiStepCommand::CloseMenu);
                    effect.close = true;
                } else {
                    effect.commands.push(WifiStepCommand::OpenMenu);
                }
            }
            _ => {}
        }
        if step != 3 && !pinned {
            effect.close = true;
        }
        effect
    }

    /// Draw the applet icon at the given centre and box size.
    pub fn draw_at(&self, canvas: &Canvas, cx: f64, cy: f64, size: f64, ring_fill: f64) {
        let ring_fill = ring_fill.clamp(0.0, 1.0);
        let radius = size / 2.0;
        canvas.fill_circle(cx, cy, radius, self.config.disc_paint());
        if ring_fill > 0.001 {
            let thickness = self.config.ring_thickness;
            let ring_radius = (self.config.layout_icon_size - thickness) / 2.0;
            let rings = [
                OverlapRing {
                    value: self.rates.down_ring,
                    colour: self.config.ring_down,
                    radius_offset: 0.0,
                    thickness: None,
                },
                OverlapRing {
                    value: self.rates.up_ring,
                    colour: self.config.ring_up,
                    radius_offset: 0.0,
                    thickness: None,
                },
            ];
            canvas.draw_overlap_rings(cx, cy, ring_radius, thickness, &rings, ring_fill, -PI / 2.0);
        }
        let glyph = pick_icon(&self.status, &self.config);
        let glyph_colour = self
            .config
            .glyph_colour
            .with_alpha(self.config.glyph_colour.a * ring_fill);
        let shadow_alpha = self.config.text_shadow.a * ring_fill;
        let shadow = (
            self.config.shadow_paint(shadow_alpha),
            self.config.text_shadow_offset,
        );
        let _ = canvas.draw_glyph(
            cx,
            cy,
            &glyph,
            &self.config.font_family,
            self.config.font_icon_size,
            glyph_colour,
            TextStyleWeight::Normal,
            Some(shadow),
        );
    }
}

impl Default for WifiApplet {
    fn default() -> Self {
        Self::new()
    }
}

impl Applet for WifiApplet {
    fn key(&self) -> &'static str {
        "wifi"
    }

    fn draw_icon(&self, icon: &AppletIcon<'_>) {
        self.draw_at(icon.canvas, icon.center.0, icon.center.1, icon.size, 1.0);
    }

    fn on_backend_update(&mut self, update: &BackendUpdate) {
        if update.domain == "wifi"
            && update.member == "wifiStatus"
            && let Ok(status) = serde_json::from_value::<WifiStatus>(update.value.clone())
        {
            self.set_status(status, false);
        } else if update.domain == "network"
            && update.member == "netState"
            && let Ok(state) =
                serde_json::from_value::<crate::domains::network::NetState>(update.value.clone())
        {
            self.set_rates(WifiRates {
                down_ring: state.down_ring,
                up_ring: state.up_ring,
            });
        }
    }

    fn tick(&mut self, now_ms: u64) {
        if let Some(previous) = self.last_tick_ms {
            let elapsed = now_ms.saturating_sub(previous);
            if elapsed > 0 {
                self.tick_scan(elapsed);
            }
        }
        self.last_tick_ms = Some(now_ms);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WifiMenuRowKind {
    Info {
        text: String,
        danger: bool,
    },
    Network {
        ssid: String,
        emoji: Option<String>,
        connecting: bool,
        lock: bool,
        check: bool,
        saved: bool,
        forget: bool,
        active: bool,
        signal: i64,
    },
    PasswordEntry {
        ssid: String,
        placeholder: String,
        value: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiMenuRow {
    pub kind: WifiMenuRowKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WifiMenuAction {
    Render,
    Connect {
        ssid: String,
        password: Option<String>,
    },
    Disconnect,
    Forget(String),
    ScanNotify(bool),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WifiMenuState {
    pub enabled: bool,
    pub connected: bool,
    pub networks: Vec<WifiNetwork>,
    pub connecting: Option<String>,
    pub password_for: Option<String>,
    pub password_text: String,
    pub saved: Vec<String>,
    pub error: Option<String>,
    pub scanned: bool,
    pub scan_spun: bool,
}

impl WifiMenuState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn signal_glyph(&self, signal: i64, icons: &WifiIcons) -> String {
        if signal >= 75 {
            icons.menu_wifi_strong.clone()
        } else if signal >= 50 {
            icons.menu_wifi_good.clone()
        } else if signal >= 25 {
            icons.menu_wifi_fair.clone()
        } else {
            icons.menu_wifi_weak.clone()
        }
    }

    pub fn connected_glyph(&self, signal: i64, icons: &WifiIcons) -> String {
        if signal >= 75 {
            icons.connected_strong.clone()
        } else if signal >= 50 {
            icons.connected_good.clone()
        } else if signal >= 25 {
            icons.connected_fair.clone()
        } else {
            icons.connected_weak.clone()
        }
    }

    fn tier(signal: i64) -> u8 {
        if signal >= 75 {
            3
        } else if signal >= 50 {
            2
        } else if signal >= 25 {
            1
        } else {
            0
        }
    }

    /// Renderer change key: only rendered state and signal tiers participate,
    /// so a poll that changes nothing leaves the rows alone.
    pub fn snapshot(&self) -> String {
        let mut saved = self.saved.clone();
        saved.sort();
        let nets: Vec<Value> = self
            .networks
            .iter()
            .map(|network| {
                serde_json::json!([
                    network.ssid,
                    network.in_use,
                    network.security,
                    Self::tier(network.signal)
                ])
            })
            .collect();
        serde_json::json!({
            "enabled": self.enabled,
            "connected": self.connected,
            "connecting": self.connecting,
            "passwordFor": self.password_for,
            "error": self.error,
            "scanned": self.scanned,
            "saved": saved,
            "nets": nets,
        })
        .to_string()
    }

    pub fn apply_status(&mut self, status: &WifiStatus) -> bool {
        self.enabled = status.enabled;
        self.connected = status.connected;
        if !status.enabled {
            self.networks.clear();
            self.saved.clear();
            if self.scan_spun {
                self.scan_spun = false;
                return true;
            }
        }
        false
    }

    pub fn apply_scan(&mut self, networks: Vec<WifiNetwork>) {
        self.networks = networks;
        self.scanned = true;
        if let Some(ssid) = &self.password_for
            && !self.networks.iter().any(|network| &network.ssid == ssid)
        {
            self.password_for = None;
        }
    }

    pub fn apply_saved(&mut self, saved: Vec<String>) {
        self.saved = saved;
    }

    /// Build the rows from state. The error row comes first so it remains
    /// visible inside the menu's row cap.
    pub fn build_rows(&self, config: &WifiConfig) -> Vec<WifiMenuRow> {
        let mut rows = Vec::new();
        if let Some(error) = &self.error {
            rows.push(WifiMenuRow {
                kind: WifiMenuRowKind::Info {
                    text: error.clone(),
                    danger: true,
                },
            });
        }
        if !self.enabled {
            rows.push(WifiMenuRow {
                kind: WifiMenuRowKind::Info {
                    text: "WiFi is off".to_string(),
                    danger: false,
                },
            });
            return rows;
        }
        let current = self.networks.iter().find(|network| network.in_use);
        if self.connected
            && let Some(network) = current
        {
            rows.push(WifiMenuRow {
                kind: WifiMenuRowKind::Network {
                    ssid: network.ssid.clone(),
                    emoji: Some(self.connected_glyph(network.signal, &config.icons)),
                    connecting: false,
                    lock: false,
                    check: true,
                    saved: self.saved.contains(&network.ssid),
                    forget: true,
                    active: true,
                    signal: network.signal,
                },
            });
        }
        let listed: Vec<&WifiNetwork> = self
            .networks
            .iter()
            .filter(|network| !network.in_use)
            .collect();
        if listed.is_empty() && !self.connected {
            rows.push(WifiMenuRow {
                kind: WifiMenuRowKind::Info {
                    text: if self.scanned {
                        "No networks found".to_string()
                    } else {
                        "Scanning…".to_string()
                    },
                    danger: false,
                },
            });
        }
        for network in listed {
            let connecting = self.connecting.as_deref() == Some(network.ssid.as_str());
            rows.push(WifiMenuRow {
                kind: WifiMenuRowKind::Network {
                    ssid: network.ssid.clone(),
                    emoji: if connecting {
                        None
                    } else {
                        Some(self.signal_glyph(network.signal, &config.icons))
                    },
                    connecting,
                    lock: !network.security.is_empty(),
                    check: false,
                    saved: self.saved.contains(&network.ssid),
                    forget: self.saved.contains(&network.ssid),
                    active: false,
                    signal: network.signal,
                },
            });
            if self.password_for.as_deref() == Some(network.ssid.as_str()) {
                rows.push(WifiMenuRow {
                    kind: WifiMenuRowKind::PasswordEntry {
                        ssid: network.ssid.clone(),
                        placeholder: format!("Password for {}", network.ssid),
                        value: self.password_text.clone(),
                    },
                });
            }
        }
        rows
    }

    /// Prime the menu before it maps: the status and active SSID read first so
    /// the window starts at the current-network row.
    pub fn prime(
        &mut self,
        status: Option<&WifiStatus>,
        ssid: Option<&str>,
        config: &WifiConfig,
    ) -> Vec<WifiMenuRow> {
        let status = match status {
            Some(status) => WifiStatus {
                enabled: status.enabled,
                connected: status.connected,
                signal: status.signal,
                connectivity: status.connectivity.clone(),
            },
            None => WifiStatus {
                enabled: true,
                connected: false,
                signal: 0,
                connectivity: "unknown".to_string(),
            },
        };
        if !status.enabled {
            self.enabled = false;
            self.scan_spun = false;
            return vec![WifiMenuRow {
                kind: WifiMenuRowKind::Info {
                    text: "WiFi is off".to_string(),
                    danger: false,
                },
            }];
        }
        self.enabled = true;
        self.connected = status.connected;
        if status.connected
            && let Some(ssid) = ssid
        {
            self.networks = vec![WifiNetwork {
                ssid: ssid.to_string(),
                signal: status.signal,
                security: String::new(),
                in_use: true,
            }];
            self.scan_spun = true;
            return self.build_rows(config);
        }
        self.scan_spun = true;
        vec![WifiMenuRow {
            kind: WifiMenuRowKind::Info {
                text: "Scanning…".to_string(),
                danger: false,
            },
        }]
    }

    pub fn set_error(&mut self, error: Option<String>) {
        self.error = error;
    }

    pub fn set_password_text(&mut self, text: String) {
        self.password_text = text;
    }

    /// Click one network row. Returns the backend action to run.
    pub fn click_network(&mut self, ssid: &str, security: &str) -> Option<WifiMenuAction> {
        if self.connecting.is_some() {
            return None;
        }
        if self.password_for.as_deref() == Some(ssid) {
            self.password_for = None;
            self.password_text.clear();
            return Some(WifiMenuAction::Render);
        }
        self.connecting = Some(ssid.to_string());
        self.password_for = None;
        self.password_text.clear();
        self.error = None;
        let _ = security;
        Some(WifiMenuAction::Connect {
            ssid: ssid.to_string(),
            password: None,
        })
    }

    /// Submit the password entry for the named network.
    pub fn submit_password(&mut self, ssid: &str, password: String) -> Option<WifiMenuAction> {
        if self.connecting.is_some() {
            return None;
        }
        self.connecting = Some(ssid.to_string());
        self.password_for = None;
        self.password_text.clear();
        self.error = None;
        Some(WifiMenuAction::Connect {
            ssid: ssid.to_string(),
            password: Some(password),
        })
    }

    pub fn cancel_password(&mut self) {
        self.password_for = None;
        self.password_text.clear();
    }

    /// Complete a connect attempt. Returns a refresh delay in milliseconds on
    /// success, or `None` after showing the password entry or error row.
    pub fn complete_connect(
        &mut self,
        ssid: &str,
        security: &str,
        password_used: bool,
        result: WifiActionResult,
    ) -> Option<u64> {
        self.connecting = None;
        if result.ok {
            return Some(CONNECT_RETRY_DELAY_MS);
        }
        if !password_used && !security.is_empty() {
            self.password_for = Some(ssid.to_string());
        } else {
            self.error = Some(result.error.unwrap_or_else(|| "Connection failed".into()));
        }
        None
    }

    /// Start disconnecting the active network.
    pub fn begin_disconnect(&mut self, ssid: &str) -> bool {
        if self.connecting.is_some() {
            return false;
        }
        self.connecting = Some(ssid.to_string());
        self.error = None;
        true
    }

    pub fn complete_disconnect(&mut self, result: WifiActionResult) -> u64 {
        self.connecting = None;
        if !result.ok {
            self.error = Some(result.error.unwrap_or_else(|| "Disconnect failed".into()));
        }
        DISCONNECT_REFRESH_DELAY_MS
    }

    /// Start forgetting a saved profile. Returns false while another action
    /// is in flight.
    pub fn begin_forget(&mut self, ssid: &str) -> bool {
        if self.connecting.is_some() {
            return false;
        }
        let _ = ssid;
        true
    }

    pub fn complete_forget(&mut self, result: WifiActionResult) -> u64 {
        if !result.ok {
            self.error = Some(result.error.unwrap_or_else(|| "Forget failed".into()));
        }
        FORGET_REFRESH_DELAY_MS
    }

    /// Clear a stuck connect state after the action watchdog expires.
    pub fn action_watchdog_expired(&mut self) -> bool {
        if self.connecting.is_some() {
            self.connecting = None;
            true
        } else {
            false
        }
    }

    /// Close the menu. Returns true when the applet scan spin must stop.
    pub fn close(&mut self) -> bool {
        if self.scan_spun {
            self.scan_spun = false;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_ui::headless::{HeadlessSurface, RenderTarget};

    fn status(enabled: bool, connected: bool, signal: i64, connectivity: &str) -> WifiStatus {
        WifiStatus {
            enabled,
            connected,
            signal,
            connectivity: connectivity.to_string(),
        }
    }

    #[test]
    fn icon_selection_follows_enabled_connection_internet_and_signal_thresholds() {
        let config = WifiConfig::default();
        let icons = &config.icons;
        assert_eq!(
            pick_icon(&status(false, false, 0, "none"), &config),
            icons.wifi_disabled
        );
        // Not connected: scanning glyph set with <=25/50/75 thresholds.
        assert_eq!(
            pick_icon(&status(true, false, 0, "full"), &config),
            icons.scanning_weak
        );
        assert_eq!(
            pick_icon(&status(true, false, 25, "full"), &config),
            icons.scanning_weak
        );
        assert_eq!(
            pick_icon(&status(true, false, 26, "full"), &config),
            icons.scanning_fair
        );
        assert_eq!(
            pick_icon(&status(true, false, 50, "full"), &config),
            icons.scanning_fair
        );
        assert_eq!(
            pick_icon(&status(true, false, 51, "full"), &config),
            icons.scanning_good
        );
        assert_eq!(
            pick_icon(&status(true, false, 75, "full"), &config),
            icons.scanning_good
        );
        assert_eq!(
            pick_icon(&status(true, false, 76, "full"), &config),
            icons.scanning_strong
        );
        // Connected with no internet (portal, limited, none) uses the no-internet set.
        for connectivity in ["portal", "limited", "none"] {
            assert_eq!(
                pick_icon(&status(true, true, 80, connectivity), &config),
                icons.no_internet_strong
            );
            assert_eq!(
                pick_icon(&status(true, true, 10, connectivity), &config),
                icons.no_internet_weak
            );
        }
        // Unknown connectivity counts as internet-capable.
        assert_eq!(
            pick_icon(&status(true, true, 60, "unknown"), &config),
            icons.connected_good
        );
        assert_eq!(
            pick_icon(&status(true, true, 60, "full"), &config),
            icons.connected_good
        );
    }

    #[test]
    fn default_config_matches_shipped_dock_values() {
        let config = WifiConfig::default();
        assert_eq!(config.layout_icon_size, 34.0);
        assert_eq!(config.ring_thickness, 2.5);
        assert_eq!(config.ring_down, Paint::new(0.56, 0.84, 0.64, 1.0));
        assert_eq!(config.ring_up, Paint::new(0.96, 0.73, 0.55, 1.0));
        assert_eq!(config.font_icon_size, 15.0);
        assert_eq!(config.wifi_floor, 100_000.0);
        assert_eq!(config.wifi_window, 30.0);
        assert_eq!(config.step_colours[0], Paint::new(0.85, 0.25, 0.25, 0.8));
        assert_eq!(config.step_colours[1], Paint::new(0.2, 0.8, 0.2, 0.9));
        assert_eq!(config.icons.wifi_disabled, "\u{f092e}");
        assert_eq!(config.icons.wifi_off, "\u{f05aa}");
        assert!((config.effective_disc_alpha() - 0.1).abs() < 1e-12);
    }

    #[test]
    fn config_parsing_overrides_named_keys_and_keeps_defaults() {
        let root = serde_json::json!({
            "layout": {"iconSize": 40},
            "fonts": {"family": "Mono", "iconSize": 18},
            "appearance": {
                "ringThickness": 3.0,
                "disc": {"rgb": [0.1, 0.2, 0.3], "alpha": 0.5},
                "backdrop": {"alpha": 0.2},
                "glyphColour": {"rgb": [1, 1, 1], "alpha": 0.8},
                "textShadow": {"rgb": [0, 0, 0], "alpha": 0.5, "offset": 2},
                "icons": {"wifiDisabled": "X"},
                "ringColours": {"wifiRate": {"down": {"rgb": [0, 1, 0], "alpha": 0.5}}},
                "wifi": {"floor": 5000, "window": 10},
                "stepColours": {"wifi": [
                    {"rgb": [1, 0, 0], "alpha": 1},
                    {"rgb": [0, 1, 0], "alpha": 1},
                    {"rgb": [0, 0, 1], "alpha": 1},
                    {"rgb": [1, 1, 1], "alpha": 1}
                ]}
            },
            "timing": {"poll": {"wifi": 1000}}
        });
        let config = WifiConfig::from_dock_config(&root);
        assert_eq!(config.layout_icon_size, 40.0);
        assert_eq!(config.font_family, "Mono");
        assert_eq!(config.font_icon_size, 18.0);
        assert_eq!(config.ring_thickness, 3.0);
        assert_eq!(config.disc, Paint::new(0.1, 0.2, 0.3, 0.5));
        assert_eq!(config.backdrop_alpha, 0.2);
        assert_eq!(config.glyph_colour, Paint::new(1.0, 1.0, 1.0, 0.8));
        assert_eq!(config.text_shadow_offset, 2.0);
        assert_eq!(config.icons.wifi_disabled, "X");
        assert_eq!(config.icons.wifi_on, "\u{f05a9}");
        assert_eq!(config.ring_down, Paint::new(0.0, 1.0, 0.0, 0.5));
        assert_eq!(config.ring_up, Paint::new(0.96, 0.73, 0.55, 1.0));
        assert_eq!(config.step_colours[2], Paint::new(0.0, 0.0, 1.0, 1.0));
        assert_eq!(config.wifi_floor, 5000.0);
        assert_eq!(config.wifi_window, 10.0);
        assert_eq!(config.poll_ms, 1000);
        // Malformed values fall back instead of panicking.
        let broken = serde_json::json!({"layout": {"iconSize": "big"}, "appearance": {"disc": {"rgb": [1, 2]}}});
        let fallback = WifiConfig::from_dock_config(&broken);
        assert_eq!(fallback.layout_icon_size, 34.0);
        assert_eq!(fallback.disc, WifiConfig::default().disc);
    }

    #[test]
    fn steps_match_labels_and_emojis() {
        let config = WifiConfig::default();
        let list = steps(&config);
        assert_eq!(list[0].label, "Disable WiFi");
        assert_eq!(list[1].label, "Enable WiFi");
        assert_eq!(list[2].label, "Scan WiFi");
        assert_eq!(list[3].label, "Open menu");
        assert_eq!(list[0].emoji, config.icons.wifi_off);
        assert_eq!(list[1].emoji, config.icons.wifi_on);
        assert_eq!(list[2].emoji, config.icons.wifi_reconnect);
        assert_eq!(list[3].emoji, config.icons.wifi_open);
    }

    #[test]
    fn step_selector_emits_commands_spin_and_close_rules() {
        let mut applet = WifiApplet::new();
        applet.set_status(status(true, true, 80, "full"), false);
        let enable = applet.on_select(1, false);
        assert_eq!(enable.commands, vec![WifiStepCommand::SetEnabled(true)]);
        assert!(enable.close);

        let scan = applet.on_select(2, false);
        assert_eq!(scan.commands, vec![WifiStepCommand::Rescan]);
        assert_eq!(scan.external_change, Some(1));
        assert_eq!(scan.spin, Some(true));
        assert!(scan.close);
        assert!(applet.scanning);

        let cancel_scan = applet.on_select(2, true);
        assert!(cancel_scan.commands.is_empty());
        assert_eq!(cancel_scan.external_change, Some(1));
        assert_eq!(cancel_scan.spin, Some(false));
        assert!(!cancel_scan.close);
        assert!(!applet.scanning);

        let open = applet.on_select(3, false);
        assert_eq!(open.commands, vec![WifiStepCommand::OpenMenu]);
        assert!(!open.close);

        let close_pinned = applet.on_select(3, true);
        assert_eq!(close_pinned.commands, vec![WifiStepCommand::CloseMenu]);
        assert!(close_pinned.close);

        // Scan step while the radio is off only reports the external step.
        let mut disabled = WifiApplet::new();
        let off_scan = disabled.on_select(2, true);
        assert!(off_scan.commands.is_empty());
        assert_eq!(off_scan.external_change, Some(0));
        assert!(!disabled.scanning);
    }

    #[test]
    fn scan_window_rearms_while_menu_scan_is_active() {
        let mut applet = WifiApplet::new();
        assert!(applet.start_scan());
        assert!(!applet.start_scan());
        assert!(applet.tick_scan(2799));
        assert!(applet.scanning);
        assert!(!applet.tick_scan(1));
        assert!(!applet.scanning);
        let scan = applet.set_menu_scan(true);
        assert_eq!(scan.spin, Some(true));
        assert!(scan.rescan);
        assert_eq!(applet.scan_remaining_ms, Some(SCAN_WINDOW_MS));
        assert!(applet.tick_scan(2800));
        assert_eq!(applet.scan_remaining_ms, Some(SCAN_WINDOW_MS));
        applet.set_menu_scan(false);
        assert!(!applet.scanning);
        assert!(!applet.menu_scan);
    }

    #[test]
    fn status_updates_hidden_and_external_step_only_when_menu_closed() {
        let mut applet = WifiApplet::new();
        assert!(applet.hidden());
        assert_eq!(applet.initial_step(), 0);
        assert_eq!(
            applet.set_status(status(true, false, 0, "none"), false),
            Some(1)
        );
        assert!(!applet.hidden());
        assert_eq!(
            applet.set_status(status(false, false, 0, "none"), true),
            None
        );
        assert!(applet.hidden());
    }

    #[test]
    fn menu_priming_and_row_building_follow_old_order() {
        let config = WifiConfig::default();
        let mut menu = WifiMenuState::new();
        // Disabled radio.
        let rows = menu.prime(Some(&status(false, false, 0, "none")), None, &config);
        assert_eq!(
            rows,
            vec![WifiMenuRow {
                kind: WifiMenuRowKind::Info {
                    text: "WiFi is off".into(),
                    danger: false
                }
            }]
        );
        assert!(!menu.scan_spun);

        // Connected: primed row is the current network, scan spin starts.
        let mut menu = WifiMenuState::new();
        let primed = menu.prime(Some(&status(true, true, 82, "full")), Some("Home"), &config);
        assert!(menu.scan_spun);
        assert_eq!(primed.len(), 1);
        assert!(menu.build_rows(&config).iter().any(|row| matches!(
            &row.kind,
            WifiMenuRowKind::Network { ssid, active: true, emoji: Some(glyph), lock, forget, .. }
                if ssid == "Home" && glyph == &config.icons.connected_strong && !lock && *forget
        )));

        // Not connected: Scanning… until the scan lands.
        let mut menu = WifiMenuState::new();
        let primed = menu.prime(Some(&status(true, false, 0, "full")), None, &config);
        assert_eq!(
            primed,
            vec![WifiMenuRow {
                kind: WifiMenuRowKind::Info {
                    text: "Scanning…".into(),
                    danger: false
                }
            }]
        );
        let rows = menu.build_rows(&config);
        assert_eq!(
            rows[0].kind,
            WifiMenuRowKind::Info {
                text: "Scanning…".into(),
                danger: false
            }
        );
        menu.apply_scan(Vec::new());
        assert_eq!(
            menu.build_rows(&config)[0].kind,
            WifiMenuRowKind::Info {
                text: "No networks found".into(),
                danger: false
            }
        );
    }

    #[test]
    fn menu_rows_cap_contract_puts_error_first_and_password_under_network() {
        let config = WifiConfig::default();
        let mut menu = WifiMenuState::new();
        menu.enabled = true;
        menu.connected = true;
        menu.error = Some("failed".into());
        menu.networks = vec![
            WifiNetwork {
                ssid: "Home".into(),
                signal: 80,
                security: "WPA2".into(),
                in_use: true,
            },
            WifiNetwork {
                ssid: "Office".into(),
                signal: 40,
                security: "WPA2".into(),
                in_use: false,
            },
        ];
        menu.saved = vec!["Office".into()];
        menu.connecting = Some("Office".into());
        let rows = menu.build_rows(&config);
        assert_eq!(
            rows[0].kind,
            WifiMenuRowKind::Info {
                text: "failed".into(),
                danger: true
            }
        );
        assert!(matches!(
            &rows[1].kind,
            WifiMenuRowKind::Network { ssid, active: true, lock: false, check: true, saved: false, forget: true, .. } if ssid == "Home"
        ));
        assert!(matches!(
            &rows[2].kind,
            WifiMenuRowKind::Network { ssid, emoji: None, connecting: true, lock: true, check: false, saved: true, forget: true, .. } if ssid == "Office"
        ));
        assert_eq!(rows.len(), 3);
        menu.connecting = None;
        menu.error = None;
        menu.password_for = Some("Office".into());
        menu.password_text = "secret".into();
        let rows = menu.build_rows(&config);
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows[2].kind,
            WifiMenuRowKind::PasswordEntry {
                ssid: "Office".into(),
                placeholder: "Password for Office".into(),
                value: "secret".into()
            }
        );
    }

    #[test]
    fn menu_connect_flow_prompts_for_password_then_shows_failure() {
        let config = WifiConfig::default();
        let mut menu = WifiMenuState::new();
        menu.apply_scan(vec![WifiNetwork {
            ssid: "Office".into(),
            signal: 60,
            security: "WPA2".into(),
            in_use: false,
        }]);
        let action = menu.click_network("Office", "WPA2").unwrap();
        assert_eq!(
            action,
            WifiMenuAction::Connect {
                ssid: "Office".into(),
                password: None
            }
        );
        assert_eq!(menu.connecting.as_deref(), Some("Office"));
        assert_eq!(
            menu.complete_connect(
                "Office",
                "WPA2",
                false,
                WifiActionResult::err("secrets were required")
            ),
            None
        );
        assert_eq!(menu.password_for.as_deref(), Some("Office"));
        assert!(menu.error.is_none());
        assert_eq!(menu.password_text, "");
        menu.set_password_text("pw".into());
        let action = menu.submit_password("Office", "pw".into()).unwrap();
        assert_eq!(
            action,
            WifiMenuAction::Connect {
                ssid: "Office".into(),
                password: Some("pw".into())
            }
        );
        assert!(menu.error.is_none());
        assert_eq!(
            menu.complete_connect(
                "Office",
                "WPA2",
                true,
                WifiActionResult::err("probe: activation failed")
            ),
            None
        );
        assert_eq!(menu.error.as_deref(), Some("probe: activation failed"));
        assert!(menu.build_rows(&config).first().is_some_and(|row| matches!(
            &row.kind,
            WifiMenuRowKind::Info { text, danger: true } if text == "probe: activation failed"
        )));
        // Success schedules the 1200 ms refresh.
        assert_eq!(
            menu.complete_connect("Office", "WPA2", true, WifiActionResult::ok()),
            Some(CONNECT_RETRY_DELAY_MS)
        );
    }

    #[test]
    fn menu_password_click_toggles_closed_and_other_rows_disconnect_and_forget() {
        let mut menu = WifiMenuState::new();
        menu.enabled = true;
        menu.networks = vec![WifiNetwork {
            ssid: "Office".into(),
            signal: 60,
            security: "WPA2".into(),
            in_use: false,
        }];
        menu.password_for = Some("Office".into());
        menu.password_text = "typed".into();
        assert_eq!(
            menu.click_network("Office", "WPA2"),
            Some(WifiMenuAction::Render)
        );
        assert_eq!(menu.password_for, None);
        assert_eq!(menu.password_text, "");

        // Presenting the password entry on an unsaved secured network prompts.
        menu.click_network("Office", "WPA2");
        menu.complete_connect("Office", "WPA2", false, WifiActionResult::err("nope"));
        assert_eq!(menu.password_for.as_deref(), Some("Office"));
        // Open secured network failure never prompts.
        assert_eq!(
            menu.complete_connect("Guest", "", false, WifiActionResult::err("nmcli exit 1")),
            None
        );
        assert_eq!(menu.error.as_deref(), Some("nmcli exit 1"));
        assert_eq!(menu.password_for.as_deref(), Some("Office"));

        assert!(menu.begin_disconnect("Home"));
        assert!(!menu.begin_disconnect("Home"));
        menu.action_watchdog_expired();
        assert_eq!(menu.connecting, None);
        assert_eq!(
            menu.complete_disconnect(WifiActionResult::err("disconnect failed (4)")),
            DISCONNECT_REFRESH_DELAY_MS
        );
        assert_eq!(menu.error.as_deref(), Some("disconnect failed (4)"));
        assert!(menu.begin_forget("Home"));
        assert_eq!(
            menu.complete_forget(WifiActionResult::err("no saved network with that SSID")),
            FORGET_REFRESH_DELAY_MS
        );
        assert_eq!(
            menu.error.as_deref(),
            Some("no saved network with that SSID")
        );
    }

    #[test]
    fn menu_snapshot_tracks_rendered_state_and_signal_tiers_only() {
        let mut menu = WifiMenuState::new();
        menu.enabled = true;
        menu.networks = vec![WifiNetwork {
            ssid: "Home".into(),
            signal: 60,
            security: "WPA2".into(),
            in_use: true,
        }];
        menu.saved = vec!["b".into(), "a".into()];
        let first = menu.snapshot();
        menu.networks[0].signal = 70; // same tier (>=50)
        assert_eq!(menu.snapshot(), first);
        menu.networks[0].signal = 80; // tier 3
        assert_ne!(menu.snapshot(), first);
        menu.saved = vec!["a".into(), "b".into()];
        assert!(menu.snapshot().contains("Home"));
    }

    #[test]
    fn prime_without_status_uses_the_refresh_fallback() {
        let config = WifiConfig::default();
        let mut menu = WifiMenuState::new();
        let rows = menu.prime(None, None, &config);
        assert_eq!(
            rows,
            vec![WifiMenuRow {
                kind: WifiMenuRowKind::Info {
                    text: "Scanning…".into(),
                    danger: false
                }
            }]
        );
        assert!(menu.enabled);
        assert!(!menu.connected);
        assert!(menu.scan_spun);
        assert_eq!(prime_timeout_status(), refresh_timeout_status());
        assert!(prime_timeout_status().enabled);
        assert_eq!(prime_timeout_status().connectivity, "unknown");
    }

    #[test]
    fn menu_close_releases_scan_spin_once() {
        let mut menu = WifiMenuState::new();
        menu.prime(
            Some(&status(true, false, 0, "full")),
            None,
            &WifiConfig::default(),
        );
        assert!(menu.close());
        assert!(!menu.close());
    }

    #[test]
    fn draw_is_deterministic_and_changes_with_state_and_ring_fill() {
        let config = WifiConfig::default();
        let applet = WifiApplet::with_config(config);
        let target = RenderTarget::new(34.0, 34.0, 2.0);
        let png = |applet: &WifiApplet, ring_fill: f64| {
            HeadlessSurface::render_png(target, |canvas| {
                applet.draw_at(canvas, 17.0, 17.0, 34.0, ring_fill);
            })
            .unwrap()
        };
        let disabled = png(&applet, 1.0);
        assert_eq!(disabled, png(&applet, 1.0));
        assert!(disabled.starts_with(&[0x89, b'P', b'N', b'G']));
        let hidden_ring = png(&applet, 0.0);
        assert_ne!(disabled, hidden_ring);

        let mut connected = WifiApplet::with_config(WifiConfig::default());
        connected.set_status(status(true, true, 80, "full"), false);
        connected.set_rates(WifiRates {
            down_ring: 50.0,
            up_ring: 25.0,
        });
        assert_ne!(disabled, png(&connected, 1.0));

        // Disc fill uses disc alpha minus backdrop alpha over a transparent
        // test surface: a point inside the disc away from the glyph reads 0.10.
        let surface = HeadlessSurface::render(target, |canvas| {
            applet.draw_at(canvas, 17.0, 17.0, 34.0, 0.0);
        })
        .unwrap();
        let pixel = pixel_at(&surface, 34, 12);
        assert!(
            pixel.3 > 20 && pixel.3 < 30,
            "disc alpha ~= 26/255, got {pixel:?}"
        );
    }

    fn pixel_at(surface: &cairo::ImageSurface, x: i32, y: i32) -> (u8, u8, u8, u8) {
        let stride = surface.stride();
        let mut pixel = (0, 0, 0, 0);
        surface
            .with_data(|data| {
                let offset = (y * stride + x * 4) as usize;
                pixel = (
                    data[offset + 2],
                    data[offset + 1],
                    data[offset],
                    data[offset + 3],
                );
            })
            .unwrap();
        pixel
    }

    #[test]
    fn backend_updates_set_status_rates_and_tick_closes_scan() {
        let mut applet = WifiApplet::new();
        assert!(applet.start_scan());
        applet.on_backend_update(&BackendUpdate::new(
            "wifi",
            "wifiStatus",
            serde_json::json!({"enabled": true, "connected": true, "signal": 80, "connectivity": "full"}),
        ));
        assert!(applet.status().enabled);
        assert!(!applet.hidden());
        applet.on_backend_update(&BackendUpdate::new(
            "network",
            "netState",
            serde_json::json!({"down": 10, "up": 5, "downRing": 40, "upRing": 20}),
        ));
        assert_eq!(
            applet.rates,
            WifiRates {
                down_ring: 40.0,
                up_ring: 20.0
            }
        );
        applet.tick(1000);
        assert!(applet.scanning);
        applet.tick(1000 + SCAN_WINDOW_MS + 1);
        assert!(!applet.scanning);
    }
}
