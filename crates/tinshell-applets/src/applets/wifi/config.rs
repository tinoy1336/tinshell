use super::*;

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

pub(super) fn colour(red: f64, green: f64, blue: f64, alpha: f64) -> Paint {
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
            ring_down: colour(0.38, 0.82, 0.42, 1.0),
            ring_up: colour(0.98, 0.67, 0.35, 1.0),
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
    pub(super) config: WifiConfig,
    pub(super) status: WifiStatus,
    pub(super) rates: WifiRates,
    pub scanning: bool,
    pub menu_scan: bool,
    pub(super) scan_remaining_ms: Option<u64>,
    pub(super) last_tick_ms: Option<u64>,
}
