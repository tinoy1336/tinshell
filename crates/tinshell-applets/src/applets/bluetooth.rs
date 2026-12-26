//! Bluetooth dock applet module.
//!
//! Draws the adapter/pairing glyph and exposes the step selector and the
//! pairing menu model. BlueZ drops adapter power across reboots, so the applet
//! restores the stored choice once the adapter appears.

use serde_json::Value;
use tinshell_draw::{Canvas, OverlapRing, Paint, TextStyleWeight};

use crate::applet::{Applet, AppletIcon};
use crate::backend::BackendUpdate;
use crate::domains::bluetooth::{BluetoothActionResult, BluetoothDevice, BluetoothStatus};

pub const POLL_MS: u64 = 30_000;
pub const MENU_POLL_MS: u64 = 2000;
pub const RESTORE_ATTEMPTS: u32 = 20;
pub const RESTORE_RETRY_MS: u64 = 1000;
pub const CONNECT_REFRESH_DELAY_MS: u64 = 800;
pub const DISCONNECT_REFRESH_DELAY_MS: u64 = 400;
pub const REMOVE_REFRESH_DELAY_MS: u64 = 300;
pub const DISCOVERY_REFRESH_DELAY_MS: u64 = 1200;
pub const ACTION_WATCHDOG_MS: u64 = 20_000;

#[derive(Debug, Clone, PartialEq)]
pub struct BluetoothIcons {
    pub disabled: String,
    pub idle: String,
    pub connected: String,
    pub off: String,
    pub on: String,
    pub reconnect: String,
    pub open: String,
    pub menu_check: String,
    pub menu_forget: String,
    pub menu_bluetooth: String,
    pub menu_audio: String,
    pub menu_keyboard: String,
    pub menu_mouse: String,
    pub menu_phone: String,
    pub menu_watch: String,
    pub menu_headphones: String,
    pub menu_spinner: String,
}

impl Default for BluetoothIcons {
    fn default() -> Self {
        Self {
            disabled: "\u{f00b2}".into(),
            idle: "\u{f00af}".into(),
            connected: "\u{f00b1}".into(),
            off: "\u{f00b2}".into(),
            on: "\u{f00af}".into(),
            reconnect: "\u{ead2}".into(),
            open: "\u{f00b3}".into(),
            menu_check: "\u{f012c}".into(),
            menu_forget: "\u{f0a79}".into(),
            menu_bluetooth: "\u{f00af}".into(),
            menu_audio: "\u{f00b0}".into(),
            menu_keyboard: "\u{f030c}".into(),
            menu_mouse: "\u{f037d}".into(),
            menu_phone: "\u{f011c}".into(),
            menu_watch: "\u{f0589}".into(),
            menu_headphones: "\u{f02cb}".into(),
            menu_spinner: "\u{f0450}".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct BluetoothConfig {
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
    pub icons: BluetoothIcons,
    pub step_colours: [Paint; 4],
    pub poll_ms: u64,
    pub menu_poll_ms: u64,
}

impl Default for BluetoothConfig {
    fn default() -> Self {
        Self {
            layout_icon_size: 34.0,
            font_family: "JetBrainsMono Nerd Font".into(),
            font_icon_size: 15.0,
            ring_thickness: 2.5,
            disc: Paint::new(0.04, 0.05, 0.07, 0.45),
            backdrop_alpha: 0.35,
            disc_over_backdrop: true,
            glyph_colour: Paint::new(0.94, 0.94, 0.94, 0.92),
            text_shadow: Paint::new(0.0, 0.0, 0.0, 0.44),
            text_shadow_offset: 1.0,
            ring_down: Paint::new(0.2, 0.8, 0.2, 1.0),
            ring_up: Paint::new(1.0, 0.6, 0.15, 1.0),
            icons: BluetoothIcons::default(),
            step_colours: [
                Paint::new(0.85, 0.25, 0.25, 0.8),
                Paint::new(0.2, 0.8, 0.2, 0.9),
                Paint::new(0.3, 0.6, 0.95, 0.9),
                Paint::new(0.92, 0.92, 0.92, 0.8),
            ],
            poll_ms: POLL_MS,
            menu_poll_ms: MENU_POLL_MS,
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
    let items = object.get("rgb").and_then(Value::as_array);
    let channels = items.and_then(|items| {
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

impl BluetoothConfig {
    pub fn from_dock_config(root: &Value) -> Self {
        let defaults = Self::default();
        let layout = root.get("layout");
        let fonts = root.get("fonts");
        let timing = root.get("timing");
        let appearance = root.get("appearance");
        let icons = appearance.and_then(|value| value.get("icons"));
        let wifi_rate = appearance
            .and_then(|value| value.get("ringColours"))
            .and_then(|value| value.get("wifiRate"));
        let step_items = appearance
            .and_then(|value| value.get("stepColours"))
            .and_then(|value| value.get("bluetooth"))
            .and_then(Value::as_array);
        let mut steps = defaults.step_colours;
        if let Some(items) = step_items {
            for (index, item) in items.iter().take(4).enumerate() {
                steps[index] = parse_paint(Some(item), defaults.step_colours[index]);
            }
        }
        let fallback = BluetoothIcons::default();
        let icon = |key: &str, default: &str| string_at(icons.and_then(|v| v.get(key)), default);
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
            icons: BluetoothIcons {
                disabled: icon("bluetoothDisabled", &fallback.disabled),
                idle: icon("bluetoothIdle", &fallback.idle),
                connected: icon("bluetoothConnected", &fallback.connected),
                off: icon("bluetoothOff", &fallback.off),
                on: icon("bluetoothOn", &fallback.on),
                reconnect: icon("bluetoothReconnect", &fallback.reconnect),
                open: icon("bluetoothOpen", &fallback.open),
                menu_check: icon("menuCheck", &fallback.menu_check),
                menu_forget: icon("menuForget", &fallback.menu_forget),
                menu_bluetooth: icon("menuBluetooth", &fallback.menu_bluetooth),
                menu_audio: icon("menuAudio", &fallback.menu_audio),
                menu_keyboard: icon("menuKeyboard", &fallback.menu_keyboard),
                menu_mouse: icon("menuMouse", &fallback.menu_mouse),
                menu_phone: icon("menuPhone", &fallback.menu_phone),
                menu_watch: icon("menuWatch", &fallback.menu_watch),
                menu_headphones: icon("menuHeadphones", &fallback.menu_headphones),
                menu_spinner: icon("menuSpinner", &fallback.menu_spinner),
            },
            step_colours: steps,
            poll_ms: number_at(
                timing
                    .and_then(|v| v.get("poll"))
                    .and_then(|v| v.get("bluetooth")),
                defaults.poll_ms as f64,
            )
            .max(0.0) as u64,
            menu_poll_ms: number_at(
                timing
                    .and_then(|v| v.get("poll"))
                    .and_then(|v| v.get("bluetoothMenu")),
                defaults.menu_poll_ms as f64,
            )
            .max(0.0) as u64,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BluetoothStep {
    pub label: &'static str,
    pub emoji: String,
}

pub fn steps(config: &BluetoothConfig) -> [BluetoothStep; 4] {
    [
        BluetoothStep {
            label: "Disable Bluetooth",
            emoji: config.icons.off.clone(),
        },
        BluetoothStep {
            label: "Enable Bluetooth",
            emoji: config.icons.on.clone(),
        },
        BluetoothStep {
            label: "Scan Bluetooth",
            emoji: config.icons.reconnect.clone(),
        },
        BluetoothStep {
            label: "Open menu",
            emoji: config.icons.open.clone(),
        },
    ]
}

pub fn pick_icon(status: Option<&BluetoothStatus>, config: &BluetoothConfig) -> String {
    let icons = &config.icons;
    match status {
        Some(status) if status.enabled && status.connected => icons.connected.clone(),
        Some(status) if status.enabled => icons.idle.clone(),
        _ => icons.disabled.clone(),
    }
}

/// Map a BlueZ device Icon property to the menu's type glyph.
pub fn type_glyph(icon: &str, icons: &BluetoothIcons) -> String {
    let lower = icon.to_lowercase();
    let has = |needle: &str| lower.contains(needle);
    if has("keyboard") {
        icons.menu_keyboard.clone()
    } else if has("mouse") {
        icons.menu_mouse.clone()
    } else if has("headset") || has("headphone") {
        icons.menu_headphones.clone()
    } else if has("audio") || has("speaker") {
        icons.menu_audio.clone()
    } else if has("phone") || has("cellular") {
        icons.menu_phone.clone()
    } else if has("watch") {
        icons.menu_watch.clone()
    } else {
        icons.menu_bluetooth.clone()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BluetoothStepCommand {
    SetEnabled(bool),
    Persist(bool),
    StartDiscovery,
    StopDiscovery,
    OpenMenu,
    CloseMenu,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BluetoothStepEffect {
    pub commands: Vec<BluetoothStepCommand>,
    pub close: bool,
    pub external_change: Option<u8>,
    pub spin: Option<bool>,
}

/// Bluetooth ring fill targets derived from connection and discovery state.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BluetoothRates {
    pub down_ring: f64,
    pub up_ring: f64,
}

/// Full down arc while a device is connected, full up arc while discovery runs.
pub fn ring_targets(enabled: bool, connected: bool, discovering: bool) -> BluetoothRates {
    BluetoothRates {
        down_ring: if enabled && connected { 100.0 } else { 0.0 },
        up_ring: if enabled && discovering { 100.0 } else { 0.0 },
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BluetoothRefresh {
    pub external_change: Option<u8>,
    pub persist: Option<bool>,
    pub spin_step2: bool,
}

/// Startup restore decision: the persisted choice to apply when it differs
/// from the adapter's current power state, or `None` to leave it alone.
pub fn restore_target(saved: Option<bool>, actual: bool) -> Option<bool> {
    match saved {
        Some(saved) if saved != actual => Some(saved),
        _ => None,
    }
}

pub struct BluetoothApplet {
    config: BluetoothConfig,
    status: BluetoothStatus,
    rates: BluetoothRates,
    last_persisted: Option<bool>,
    pub restore_settled: bool,
    discovering: bool,
}

impl BluetoothApplet {
    pub fn new() -> Self {
        Self::with_config(BluetoothConfig::default())
    }

    pub fn with_config(config: BluetoothConfig) -> Self {
        Self {
            config,
            status: BluetoothStatus {
                enabled: false,
                connected: false,
            },
            rates: BluetoothRates::default(),
            last_persisted: None,
            restore_settled: false,
            discovering: false,
        }
    }

    pub fn config(&self) -> &BluetoothConfig {
        &self.config
    }

    pub fn status(&self) -> &BluetoothStatus {
        &self.status
    }

    pub fn rates(&self) -> &BluetoothRates {
        &self.rates
    }

    pub fn set_rates(&mut self, rates: BluetoothRates) {
        self.rates = rates;
    }

    pub fn set_last_persisted(&mut self, value: Option<bool>) {
        self.last_persisted = value;
    }

    pub fn last_persisted(&self) -> Option<bool> {
        self.last_persisted
    }

    /// Apply one status poll. The host persists `persist` when present and
    /// sets the scan step's spin from `spin_step2`.
    pub fn refresh(
        &mut self,
        status: BluetoothStatus,
        discovering: bool,
        menu_open: bool,
    ) -> BluetoothRefresh {
        let external_change = if menu_open {
            None
        } else {
            Some(if status.enabled { 1 } else { 0 })
        };
        let persist = if self.restore_settled && self.last_persisted != Some(status.enabled) {
            self.last_persisted = Some(status.enabled);
            Some(status.enabled)
        } else {
            None
        };
        self.status = status;
        self.rates = ring_targets(self.status.enabled, self.status.connected, discovering);
        BluetoothRefresh {
            external_change,
            persist,
            spin_step2: discovering,
        }
    }

    /// Complete the startup restore once the adapter is up. Returns the value
    /// to apply when it differs from the adapter's current power state.
    pub fn settle_restore(&mut self, stored: Option<bool>, actual: bool) -> Option<bool> {
        let target = restore_target(stored, actual);
        if let Some(value) = target {
            self.last_persisted = Some(value);
        }
        self.restore_settled = true;
        target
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

    pub fn on_select(&mut self, step: u8, pinned: bool, discovering: bool) -> BluetoothStepEffect {
        let mut effect = BluetoothStepEffect {
            commands: Vec::new(),
            close: false,
            external_change: None,
            spin: None,
        };
        match step {
            0 => {
                effect
                    .commands
                    .push(BluetoothStepCommand::SetEnabled(false));
                effect.commands.push(BluetoothStepCommand::Persist(false));
                self.last_persisted = Some(false);
            }
            1 => {
                effect.commands.push(BluetoothStepCommand::SetEnabled(true));
                effect.commands.push(BluetoothStepCommand::Persist(true));
                self.last_persisted = Some(true);
            }
            2 => {
                if self.status.enabled {
                    let next_discovering = !discovering;
                    effect.spin = Some(next_discovering);
                    effect.commands.push(if discovering {
                        BluetoothStepCommand::StopDiscovery
                    } else {
                        BluetoothStepCommand::StartDiscovery
                    });
                }
                effect.external_change = Some(self.initial_step());
            }
            3 => {
                if pinned {
                    effect.commands.push(BluetoothStepCommand::CloseMenu);
                    effect.close = true;
                } else {
                    effect.commands.push(BluetoothStepCommand::OpenMenu);
                }
            }
            _ => {}
        }
        if step != 3 && !pinned {
            effect.close = true;
        }
        effect
    }

    pub fn draw_at(&self, canvas: &Canvas, cx: f64, cy: f64, size: f64, ring_fill: f64) {
        let ring_fill = ring_fill.clamp(0.0, 1.0);
        canvas.fill_circle(cx, cy, size / 2.0, self.config.disc_paint());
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
            canvas.draw_overlap_rings(
                cx,
                cy,
                ring_radius,
                thickness,
                &rings,
                ring_fill,
                -std::f64::consts::FRAC_PI_2,
            );
        }
        let glyph = pick_icon(Some(&self.status), &self.config);
        let glyph_colour = self
            .config
            .glyph_colour
            .with_alpha(self.config.glyph_colour.a * ring_fill);
        let shadow = (
            self.config
                .shadow_paint(self.config.text_shadow.a * ring_fill),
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

impl Default for BluetoothApplet {
    fn default() -> Self {
        Self::new()
    }
}

impl Applet for BluetoothApplet {
    fn key(&self) -> &'static str {
        "bluetooth"
    }

    fn draw_icon(&self, icon: &AppletIcon<'_>) {
        self.draw_at(icon.canvas, icon.center.0, icon.center.1, icon.size, 1.0);
    }

    fn on_backend_update(&mut self, update: &BackendUpdate) {
        if update.domain == "bluetooth" && update.member == "bluetoothStatus" {
            if let Ok(status) = serde_json::from_value::<BluetoothStatus>(update.value.clone()) {
                self.refresh(status, self.discovering, false);
            }
        } else if update.domain == "bluetooth"
            && update.member == "adapterDiscovering"
            && let Some(discovering) = update.value.as_bool()
        {
            self.discovering = discovering;
            self.rates = ring_targets(self.status.enabled, self.status.connected, discovering);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BluetoothDeviceStatus {
    None,
    Check,
    Spinner,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BluetoothMenuRowKind {
    Info {
        text: String,
        danger: bool,
    },
    Spinner,
    Device {
        path: String,
        emoji: String,
        busy: bool,
        status: BluetoothDeviceStatus,
        connected: bool,
        paired: bool,
        trusted: bool,
        muted: bool,
        forget: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BluetoothMenuRow {
    pub kind: BluetoothMenuRowKind,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BluetoothMenuAction {
    Render,
    Connect { path: String, paired: bool },
    Disconnect { path: String },
    Remove { path: String },
    StartDiscovery,
    StopDiscovery,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BluetoothMenuState {
    pub enabled: bool,
    pub discovering: bool,
    pub devices: Vec<BluetoothDevice>,
    pub busy_path: Option<String>,
    pub error: Option<String>,
    pub we_started_discovery: bool,
    last_snap: String,
}

impl BluetoothMenuState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn snapshot(&self) -> String {
        let devs: Vec<Value> = self
            .devices
            .iter()
            .map(|device| {
                serde_json::json!([
                    device.path,
                    device.name,
                    device.icon,
                    device.connected,
                    device.paired,
                    device.trusted
                ])
            })
            .collect();
        serde_json::json!({
            "enabled": self.enabled,
            "discovering": self.discovering,
            "busy": self.busy_path,
            "error": self.error,
            "devs": devs,
        })
        .to_string()
    }

    /// Update from one poll. Returns true when the rendered state changed.
    pub fn refresh_from(
        &mut self,
        enabled: bool,
        discovering: bool,
        devices: Vec<BluetoothDevice>,
    ) -> bool {
        self.enabled = enabled;
        self.discovering = discovering;
        self.devices = devices;
        let current = self.snapshot();
        if current != self.last_snap {
            self.last_snap = current;
            true
        } else {
            false
        }
    }

    pub fn spinner_active(&self) -> bool {
        self.busy_path.is_some() || (self.discovering && self.devices.is_empty())
    }

    pub fn build_rows(&self, config: &BluetoothConfig) -> Vec<BluetoothMenuRow> {
        let mut rows = Vec::new();
        if !self.enabled {
            rows.push(BluetoothMenuRow {
                kind: BluetoothMenuRowKind::Info {
                    text: "Bluetooth is off".into(),
                    danger: false,
                },
                text: "Bluetooth is off".into(),
            });
            return rows;
        }
        if self.devices.is_empty() {
            if self.discovering {
                rows.push(BluetoothMenuRow {
                    kind: BluetoothMenuRowKind::Spinner,
                    text: String::new(),
                });
            } else {
                rows.push(BluetoothMenuRow {
                    kind: BluetoothMenuRowKind::Info {
                        text: "No devices found".into(),
                        danger: false,
                    },
                    text: "No devices found".into(),
                });
            }
        }
        for device in &self.devices {
            let busy = self.busy_path.as_deref() == Some(device.path.as_str());
            let status = if busy {
                BluetoothDeviceStatus::Spinner
            } else if device.connected || device.paired {
                BluetoothDeviceStatus::Check
            } else {
                BluetoothDeviceStatus::None
            };
            rows.push(BluetoothMenuRow {
                kind: BluetoothMenuRowKind::Device {
                    path: device.path.clone(),
                    emoji: type_glyph(&device.icon, &config.icons),
                    busy,
                    status,
                    connected: device.connected,
                    paired: device.paired,
                    trusted: device.trusted,
                    muted: !device.paired && !device.connected && !device.trusted,
                    forget: device.paired || device.trusted || device.connected,
                },
                text: device.name.clone(),
            });
        }
        if let Some(error) = &self.error {
            rows.push(BluetoothMenuRow {
                kind: BluetoothMenuRowKind::Info {
                    text: error.clone(),
                    danger: true,
                },
                text: error.clone(),
            });
        }
        rows
    }

    /// Decide whether opening the menu should start discovery. Records the
    /// ownership flag so closing stops only a scan this menu started.
    pub fn prepare_open(
        &mut self,
        enabled: bool,
        discovering: bool,
    ) -> Option<BluetoothMenuAction> {
        if enabled && !discovering {
            self.we_started_discovery = true;
            Some(BluetoothMenuAction::StartDiscovery)
        } else {
            None
        }
    }

    /// Close the menu. Returns the stop action when this menu started a scan.
    pub fn close(&mut self) -> Option<BluetoothMenuAction> {
        if self.we_started_discovery {
            self.we_started_discovery = false;
            Some(BluetoothMenuAction::StopDiscovery)
        } else {
            None
        }
    }

    pub fn click_device(&mut self, device: &BluetoothDevice) -> Option<BluetoothMenuAction> {
        if self.busy_path.is_some() {
            return None;
        }
        if device.connected {
            self.busy_path = Some(device.path.clone());
            self.error = None;
            return Some(BluetoothMenuAction::Disconnect {
                path: device.path.clone(),
            });
        }
        self.busy_path = Some(device.path.clone());
        self.error = None;
        Some(BluetoothMenuAction::Connect {
            path: device.path.clone(),
            paired: device.paired,
        })
    }

    pub fn complete_connect(&mut self, result: BluetoothActionResult) -> u64 {
        self.busy_path = None;
        if !result.ok {
            self.error = Some(result.error.unwrap_or_else(|| "Connection failed".into()));
        }
        CONNECT_REFRESH_DELAY_MS
    }

    pub fn complete_disconnect(&mut self, result: BluetoothActionResult) -> u64 {
        self.busy_path = None;
        if !result.ok {
            self.error = Some(result.error.unwrap_or_else(|| "Disconnect failed".into()));
        }
        DISCONNECT_REFRESH_DELAY_MS
    }

    pub fn begin_remove(&mut self, path: &str) -> Option<BluetoothMenuAction> {
        if self.busy_path.is_some() {
            return None;
        }
        Some(BluetoothMenuAction::Remove {
            path: path.to_string(),
        })
    }

    pub fn complete_remove(&mut self, result: BluetoothActionResult) -> u64 {
        if !result.ok {
            self.error = Some(result.error.unwrap_or_else(|| "Forget failed".into()));
        }
        REMOVE_REFRESH_DELAY_MS
    }

    pub fn action_watchdog_expired(&mut self) -> bool {
        if self.busy_path.is_some() {
            self.busy_path = None;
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

    fn device(
        name: &str,
        icon: &str,
        connected: bool,
        paired: bool,
        trusted: bool,
    ) -> BluetoothDevice {
        BluetoothDevice {
            path: format!("/org/bluez/hci0/dev_{name}"),
            name: name.into(),
            address: "AA:BB:CC:DD:EE:FF".into(),
            connected,
            paired,
            trusted,
            icon: icon.into(),
        }
    }

    #[test]
    fn icon_selection_matches_adapter_and_connection_state() {
        let config = BluetoothConfig::default();
        assert_eq!(pick_icon(None, &config), config.icons.disabled);
        let disabled = BluetoothStatus {
            enabled: false,
            connected: true,
        };
        assert_eq!(pick_icon(Some(&disabled), &config), config.icons.disabled);
        let idle = BluetoothStatus {
            enabled: true,
            connected: false,
        };
        assert_eq!(pick_icon(Some(&idle), &config), config.icons.idle);
        let connected = BluetoothStatus {
            enabled: true,
            connected: true,
        };
        assert_eq!(pick_icon(Some(&connected), &config), config.icons.connected);
    }

    #[test]
    fn process_glyphs_cover_keyboard_mouse_headset_audio_phone_watch_and_fallback() {
        let icons = BluetoothIcons::default();
        assert_eq!(type_glyph("input-keyboard", &icons), icons.menu_keyboard);
        assert_eq!(type_glyph("input-mouse", &icons), icons.menu_mouse);
        assert_eq!(type_glyph("audio-headset", &icons), icons.menu_headphones);
        assert_eq!(
            type_glyph("audio-headphones", &icons),
            icons.menu_headphones
        );
        assert_eq!(type_glyph("audio-card", &icons), icons.menu_audio);
        assert_eq!(type_glyph("audio-speakers", &icons), icons.menu_audio);
        assert_eq!(type_glyph("phone", &icons), icons.menu_phone);
        assert_eq!(type_glyph("cellular", &icons), icons.menu_phone);
        assert_eq!(type_glyph("watch", &icons), icons.menu_watch);
        assert_eq!(type_glyph("", &icons), icons.menu_bluetooth);
        assert_eq!(type_glyph("unknown", &icons), icons.menu_bluetooth);
    }

    #[test]
    fn default_config_and_parsing_match_dock_defaults() {
        let config = BluetoothConfig::default();
        assert_eq!(config.layout_icon_size, 34.0);
        assert_eq!(config.font_icon_size, 15.0);
        assert_eq!(config.ring_thickness, 2.5);
        assert_eq!(config.ring_down, Paint::new(0.2, 0.8, 0.2, 1.0));
        assert_eq!(config.ring_up, Paint::new(1.0, 0.6, 0.15, 1.0));
        assert_eq!(config.icons.disabled, "\u{f00b2}");
        assert_eq!(config.icons.idle, "\u{f00af}");
        assert_eq!(config.icons.connected, "\u{f00b1}");
        assert_eq!(config.step_colours[0], Paint::new(0.85, 0.25, 0.25, 0.8));
        assert!((config.effective_disc_alpha() - 0.1).abs() < 1e-12);
        let root = serde_json::json!({
            "layout": {"iconSize": 36},
            "fonts": {"family": "Mono"},
            "appearance": {
                "ringThickness": 3.0,
                "icons": {"bluetoothIdle": "I"},
                "disc": {"rgb": [0.1, 0.1, 0.1], "alpha": 0.7},
                "backdrop": {"alpha": 0.2},
                "ringColours": {"wifiRate": {
                    "down": {"rgb": [0.1, 0.9, 0.2], "alpha": 0.8},
                    "up": {"rgb": [0.9, 0.4, 0.1], "alpha": 0.7}
                }}
            },
            "timing": {"poll": {"bluetooth": 500, "bluetoothMenu": 250}}
        });
        let parsed = BluetoothConfig::from_dock_config(&root);
        assert_eq!(parsed.layout_icon_size, 36.0);
        assert_eq!(parsed.ring_thickness, 3.0);
        assert_eq!(parsed.ring_down, Paint::new(0.1, 0.9, 0.2, 0.8));
        assert_eq!(parsed.ring_up, Paint::new(0.9, 0.4, 0.1, 0.7));
        assert_eq!(parsed.font_family, "Mono");
        assert_eq!(parsed.icons.idle, "I");
        assert_eq!(parsed.icons.connected, "\u{f00b1}");
        assert_eq!(parsed.disc, Paint::new(0.1, 0.1, 0.1, 0.7));
        assert_eq!(parsed.backdrop_alpha, 0.2);
        assert_eq!(parsed.poll_ms, 500);
        assert_eq!(parsed.menu_poll_ms, 250);
    }

    #[test]
    fn steps_and_restore_target_follow_old_rules() {
        let config = BluetoothConfig::default();
        let list = steps(&config);
        assert_eq!(list[0].label, "Disable Bluetooth");
        assert_eq!(list[1].label, "Enable Bluetooth");
        assert_eq!(list[2].label, "Scan Bluetooth");
        assert_eq!(list[3].label, "Open menu");
        assert_eq!(list[0].emoji, config.icons.off);
        assert_eq!(list[3].emoji, config.icons.open);

        assert_eq!(restore_target(Some(false), true), Some(false));
        assert_eq!(restore_target(Some(true), false), Some(true));
        assert_eq!(restore_target(Some(true), true), None);
        assert_eq!(restore_target(None, true), None);
    }

    #[test]
    fn restore_settles_and_persists_external_changes_afterwards() {
        let mut applet = BluetoothApplet::new();
        // Before settle, a disabled status must not clobber the stored "on".
        let refresh = applet.refresh(
            BluetoothStatus {
                enabled: true,
                connected: false,
            },
            false,
            false,
        );
        assert_eq!(refresh.persist, None);
        assert_eq!(refresh.external_change, Some(1));
        assert!(!refresh.spin_step2);
        // Restore applies saved false over boot-on true.
        assert_eq!(applet.settle_restore(Some(false), true), Some(false));
        assert!(applet.restore_settled);
        assert_eq!(applet.last_persisted(), Some(false));
        // Later external changes persist.
        let refresh = applet.refresh(
            BluetoothStatus {
                enabled: true,
                connected: false,
            },
            true,
            false,
        );
        assert_eq!(refresh.persist, Some(true));
        assert!(refresh.spin_step2);
        assert_eq!(applet.last_persisted(), Some(true));
        // Menu open suppresses the external step update.
        let refresh = applet.refresh(
            BluetoothStatus {
                enabled: false,
                connected: false,
            },
            false,
            true,
        );
        assert_eq!(refresh.external_change, None);
        assert_eq!(refresh.persist, Some(false));
    }

    #[test]
    fn step_selector_emits_commands_and_never_starts_discovery_when_off() {
        let mut applet = BluetoothApplet::new();
        applet.refresh(
            BluetoothStatus {
                enabled: true,
                connected: false,
            },
            false,
            false,
        );
        let disable = applet.on_select(0, false, false);
        assert_eq!(
            disable.commands,
            vec![
                BluetoothStepCommand::SetEnabled(false),
                BluetoothStepCommand::Persist(false)
            ]
        );
        assert!(disable.close);
        assert_eq!(applet.last_persisted(), Some(false));

        let enable = applet.on_select(1, true, false);
        assert_eq!(
            enable.commands,
            vec![
                BluetoothStepCommand::SetEnabled(true),
                BluetoothStepCommand::Persist(true)
            ]
        );
        assert!(!enable.close);
        assert_eq!(applet.last_persisted(), Some(true));

        let start = applet.on_select(2, true, false);
        assert_eq!(start.commands, vec![BluetoothStepCommand::StartDiscovery]);
        assert_eq!(start.spin, Some(true));
        assert_eq!(start.external_change, Some(1));
        let stop = applet.on_select(2, true, true);
        assert_eq!(stop.commands, vec![BluetoothStepCommand::StopDiscovery]);
        assert_eq!(stop.spin, Some(false));

        let open = applet.on_select(3, false, false);
        assert_eq!(open.commands, vec![BluetoothStepCommand::OpenMenu]);
        assert!(!open.close);
        let close = applet.on_select(3, true, false);
        assert_eq!(close.commands, vec![BluetoothStepCommand::CloseMenu]);
        assert!(close.close);

        let mut off = BluetoothApplet::new();
        let off_scan = off.on_select(2, false, false);
        assert!(off_scan.commands.is_empty());
        assert_eq!(off_scan.external_change, Some(0));
        assert!(off_scan.close);
    }

    #[test]
    fn menu_rows_order_info_devices_and_error() {
        let config = BluetoothConfig::default();
        let mut menu = BluetoothMenuState::new();
        let rows = menu.build_rows(&config);
        assert_eq!(
            rows,
            vec![BluetoothMenuRow {
                kind: BluetoothMenuRowKind::Info {
                    text: "Bluetooth is off".into(),
                    danger: false
                },
                text: "Bluetooth is off".into()
            }]
        );

        menu.enabled = true;
        menu.discovering = true;
        assert_eq!(
            menu.build_rows(&config),
            vec![BluetoothMenuRow {
                kind: BluetoothMenuRowKind::Spinner,
                text: String::new()
            }]
        );
        menu.discovering = false;
        assert_eq!(
            menu.build_rows(&config)[0].kind,
            BluetoothMenuRowKind::Info {
                text: "No devices found".into(),
                danger: false
            }
        );

        menu.devices = vec![
            device("Headset", "audio-headset", true, true, false),
            device("New", "", false, false, false),
            device("Keyboard", "input-keyboard", false, true, false),
        ];
        menu.error = Some("Connection failed".into());
        let rows = menu.build_rows(&config);
        assert_eq!(rows.len(), 4);
        assert!(matches!(
            &rows[0].kind,
            BluetoothMenuRowKind::Device { status: BluetoothDeviceStatus::Check, connected: true, emoji, forget: true, muted: false, .. }
                if emoji == &config.icons.menu_headphones
        ));
        assert!(matches!(
            &rows[1].kind,
            BluetoothMenuRowKind::Device {
                status: BluetoothDeviceStatus::None,
                forget: false,
                muted: true,
                ..
            }
        ));
        assert!(matches!(
            &rows[2].kind,
            BluetoothMenuRowKind::Device {
                paired: true,
                status: BluetoothDeviceStatus::Check,
                forget: true,
                ..
            }
        ));
        assert_eq!(
            rows[3].kind,
            BluetoothMenuRowKind::Info {
                text: "Connection failed".into(),
                danger: true
            }
        );
    }

    #[test]
    fn device_actions_pair_then_connect_and_keep_remove_unblocked_by_busy() {
        let mut menu = BluetoothMenuState::new();
        menu.enabled = true;
        let unpaired = device("New", "", false, false, false);
        let paired = device("Pair", "", false, true, false);
        let connected = device("On", "", true, true, false);

        assert_eq!(
            menu.click_device(&unpaired),
            Some(BluetoothMenuAction::Connect {
                path: unpaired.path.clone(),
                paired: false
            })
        );
        assert!(menu.spinner_active());
        assert_eq!(menu.click_device(&paired), None);
        assert!(menu.action_watchdog_expired());
        assert!(!menu.action_watchdog_expired());

        assert_eq!(
            menu.click_device(&paired),
            Some(BluetoothMenuAction::Connect {
                path: paired.path.clone(),
                paired: true
            })
        );
        assert_eq!(
            menu.complete_connect(BluetoothActionResult::err("pair failed")),
            CONNECT_REFRESH_DELAY_MS
        );
        assert_eq!(menu.error.as_deref(), Some("pair failed"));
        assert_eq!(menu.busy_path, None);

        assert_eq!(
            menu.click_device(&connected),
            Some(BluetoothMenuAction::Disconnect {
                path: connected.path.clone()
            })
        );
        assert_eq!(
            menu.complete_disconnect(BluetoothActionResult::ok()),
            DISCONNECT_REFRESH_DELAY_MS
        );
        assert_eq!(menu.error.as_deref(), None);

        assert_eq!(
            menu.begin_remove(&paired.path),
            Some(BluetoothMenuAction::Remove {
                path: paired.path.clone()
            })
        );
        assert_eq!(
            menu.complete_remove(BluetoothActionResult::err("remove failed")),
            REMOVE_REFRESH_DELAY_MS
        );
        assert_eq!(menu.error.as_deref(), Some("remove failed"));
    }

    #[test]
    fn menu_tracks_discovery_ownership_and_snapshot_changes() {
        let mut menu = BluetoothMenuState::new();
        assert_eq!(
            menu.prepare_open(true, false),
            Some(BluetoothMenuAction::StartDiscovery)
        );
        assert!(menu.we_started_discovery);
        assert_eq!(menu.prepare_open(true, true), None);
        assert_eq!(menu.close(), Some(BluetoothMenuAction::StopDiscovery));
        assert_eq!(menu.close(), None);
        let mut menu = BluetoothMenuState::new();
        assert_eq!(menu.prepare_open(true, true), None);
        assert_eq!(menu.close(), None);

        let mut menu = BluetoothMenuState::new();
        assert!(menu.refresh_from(true, false, vec![device("A", "", false, false, false)]));
        assert!(!menu.refresh_from(true, false, vec![device("A", "", false, false, false)]));
        assert!(menu.refresh_from(true, false, vec![device("A", "", true, false, false)]));
        assert_eq!(
            menu.complete_remove(BluetoothActionResult::ok()),
            REMOVE_REFRESH_DELAY_MS
        );
    }

    #[test]
    fn ring_targets_follow_connection_and_discovery_states() {
        assert_eq!(ring_targets(false, true, true), BluetoothRates::default());
        assert_eq!(
            ring_targets(true, true, false),
            BluetoothRates {
                down_ring: 100.0,
                up_ring: 0.0
            }
        );
        assert_eq!(
            ring_targets(true, false, true),
            BluetoothRates {
                down_ring: 0.0,
                up_ring: 100.0
            }
        );
        let mut applet = BluetoothApplet::new();
        applet.refresh(
            BluetoothStatus {
                enabled: true,
                connected: true,
            },
            false,
            false,
        );
        assert_eq!(
            *applet.rates(),
            BluetoothRates {
                down_ring: 100.0,
                up_ring: 0.0
            }
        );
        applet.refresh(
            BluetoothStatus {
                enabled: true,
                connected: false,
            },
            true,
            false,
        );
        assert_eq!(
            *applet.rates(),
            BluetoothRates {
                down_ring: 0.0,
                up_ring: 100.0
            }
        );
        applet.on_backend_update(&BackendUpdate::new(
            "bluetooth",
            "adapterDiscovering",
            serde_json::json!(false),
        ));
        assert_eq!(*applet.rates(), BluetoothRates::default());
    }

    #[test]
    fn draw_paints_bluetooth_rings_with_wifi_rate_colours() {
        let target = RenderTarget::new(34.0, 34.0, 2.0);
        let surface = |applet: &BluetoothApplet| {
            HeadlessSurface::render(target, |canvas| {
                applet.draw_at(canvas, 17.0, 17.0, 34.0, 1.0);
            })
            .unwrap()
        };
        let pixel_at = |surface: &cairo::ImageSurface, x: i32, y: i32| -> (u8, u8, u8, u8) {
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
        };
        let mut connected = BluetoothApplet::new();
        connected.refresh(
            BluetoothStatus {
                enabled: true,
                connected: true,
            },
            false,
            false,
        );
        let connected_surface = surface(&connected);
        for (x, y) in [(34, 3), (3, 34), (65, 34)] {
            let (r, g, b, a) = pixel_at(&connected_surface, x, y);
            assert!(
                a > 100 && g > r + 40 && g > b + 40,
                "connected down ring at ({x},{y}) green: {r},{g},{b},{a}"
            );
        }
        let (r, g, b, _) = pixel_at(&connected_surface, 34, 3);
        assert!(!(r > g && r > b), "connected state paints no up ring");

        let mut discovering = BluetoothApplet::new();
        discovering.refresh(
            BluetoothStatus {
                enabled: true,
                connected: false,
            },
            true,
            false,
        );
        let discovering_surface = surface(&discovering);
        for (x, y) in [(34, 3), (3, 34), (65, 34)] {
            let (r, g, b, a) = pixel_at(&discovering_surface, x, y);
            assert!(
                a > 100 && r > g && g > b && r > 180,
                "discovering up ring at ({x},{y}) orange: {r},{g},{b},{a}"
            );
        }
        let disabled = surface(&BluetoothApplet::new());
        let (r, g, b, _) = pixel_at(&disabled, 34, 3);
        assert!(
            !(r > g && r > b) && !(g > r + 40),
            "disabled paints no ring"
        );
    }

    #[test]
    fn draw_is_deterministic_and_changes_between_states() {
        let applet = BluetoothApplet::new();
        let target = RenderTarget::new(34.0, 34.0, 2.0);
        let png = |applet: &BluetoothApplet, ring_fill: f64| {
            HeadlessSurface::render_png(target, |canvas| {
                applet.draw_at(canvas, 17.0, 17.0, 34.0, ring_fill);
            })
            .unwrap()
        };
        let disabled = png(&applet, 1.0);
        assert_eq!(disabled, png(&applet, 1.0));
        assert_ne!(disabled, png(&applet, 0.0));

        let mut connected = BluetoothApplet::with_config(BluetoothConfig::default());
        connected.refresh(
            BluetoothStatus {
                enabled: true,
                connected: true,
            },
            false,
            false,
        );
        assert_ne!(disabled, png(&connected, 1.0));
    }

    #[test]
    fn backend_updates_apply_status_and_discovery_flag() {
        let mut applet = BluetoothApplet::new();
        applet.on_backend_update(&BackendUpdate::new(
            "bluetooth",
            "adapterDiscovering",
            serde_json::json!(true),
        ));
        applet.on_backend_update(&BackendUpdate::new(
            "bluetooth",
            "bluetoothStatus",
            serde_json::json!({"enabled": true, "connected": true}),
        ));
        assert!(applet.status().enabled);
        assert!(applet.status().connected);
        assert_eq!(applet.initial_step(), 1);
    }
}
