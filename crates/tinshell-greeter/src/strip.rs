//! Greeter applet strip model, local OS domains, session socket client and
//! logind power actions.

use std::collections::BTreeMap;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use tinshell_applets::applet::Applet;
use tinshell_applets::backend::Backend;
use tinshell_applets::domains::battery::BatteryDomain;
use tinshell_applets::domains::brightness::BrightnessDomain;
use tinshell_applets::domains::cpu::CpuDomain;
use tinshell_applets::domains::fs::{FsDomain, run_bounded};
use tinshell_applets::domains::power_profile::PowerProfileDomain;
use tinshell_applets::domains::power_supply_events::PowerSupplyEventsDomain;
use tinshell_applets::domains::system::SystemDomain;
use tinshell_applets::domains::tlp::TlpDomain;
use tinshell_applets::domains::volume::{SpeakerKind, VolumeDomain, VolumeState, no_sink_state};
use tinshell_applets::domains::{Domain, unknown};
use tinshell_dock::applet_live::{
    ContinuousLive, StepLive, step_coord_for_value, step_value_from_coord,
};
use tinshell_dock::config::DockConfig;
use tinshell_dock::fade::Fade;
use tinshell_dock::layout::dock_geometry;
use tinshell_dock::live::{
    EasedValue, LiveApplet, PanelAnimation, StepIcon, ValueTick, frame_interval_ms, growth_oh,
    ring_fill_for,
};
use tinshell_dock::panels::icon_centre_y_to_value;
use tinshell_dock::region::{
    CaptureAxes, CaptureShape, compile_capture_region, panel_capture_shape,
};
use tinshell_dock::render::{BatterySample, LiveVisual, StepGlyphReveal, StepSample};
use tinshell_draw::Point;
use tinshell_ipc::applets::{
    APPLETS_SOCKET_PROTO, AppletEnvelope, AppletError, ClientFrame, ServerFrame,
};
use tinshell_ipc::{read_frame, write_frame};

use crate::render::{StripRenderCell, visible_row_width};

/// Safety interval between volume probe requests; completed probe events drive
/// the reading in between.
pub const VOLUME_SAFETY_POLL_MS: u64 = 5_000;
/// Redraw cadence of the media progress ring while a player is playing.
pub const MEDIA_PROGRESS_TICK_MS: u64 = 50;
const MAX_EASE_STEPS: usize = 64;

/// Domains the greeter binds in process, before any user session exists.
pub const LOCAL_DOMAINS: &[&str] = &[
    "battery",
    "brightness",
    "cpu",
    "system",
    "power-profile",
    "tlp",
    "power-supply-events",
    "volume",
    "fs",
];

/// Domains read from the session applets socket.
pub const SESSION_SOCKET_DOMAINS: &[&str] = &["mpris", "media-window"];

/// Power actions the greeter calls directly on logind.
pub const POWER_ACTIONS: &[&str] = &["sleep", "hibernate", "reboot", "shutdown"];

/// logind D-Bus destination.
pub const LOGIND_DEST: &str = "org.freedesktop.login1";
/// logind D-Bus object path.
pub const LOGIND_PATH: &str = "/org/freedesktop/login1";
/// logind manager interface.
pub const LOGIND_IFACE: &str = "org.freedesktop.login1.Manager";
/// Bound on one logind call.
pub const LOGIND_TIMEOUT_MS: u64 = 10_000;

/// Readings a data cell needs before it may leave the parked state.
pub const DATA_GATED_APPLETS: &[&str] = &["battery", "brightness", "performance", "media"];

/// Action selected through the applet strip.
#[derive(Debug, Clone, PartialEq)]
pub enum StripAction {
    Volume(f64),
    Brightness(f64),
    Battery(f64),
    Performance(usize),
    Media(usize),
    Power(String),
}

/// Result of one pointer release over the strip.
#[derive(Debug, Clone, PartialEq)]
pub struct StripRelease {
    pub handled: bool,
    pub action: Option<StripAction>,
}

#[derive(Debug, Clone, PartialEq)]
struct StripDrag {
    name: String,
    press_coord: f64,
    anchor_value: f64,
    start_display: f64,
    dragging: bool,
}

/// One applet reading passed into strip rendering.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StripIconSample {
    pub available: bool,
    pub percent: Option<f64>,
    pub muted: bool,
    pub glyph: Option<String>,
}

/// Unwrapped MPRIS state carried by the strip model.
#[derive(Debug, Clone, PartialEq)]
pub struct MediaStripState {
    pub no_player: bool,
    pub playing: bool,
    pub player: String,
    pub title: String,
    pub artist: String,
    pub position_us: i64,
    pub length_us: i64,
    pub sampled_at_us: i64,
    base_position_us: i64,
    anchor_ms: u64,
}

impl Default for MediaStripState {
    fn default() -> Self {
        Self {
            no_player: true,
            playing: false,
            player: String::new(),
            title: String::new(),
            artist: String::new(),
            position_us: 0,
            length_us: 0,
            sampled_at_us: 0,
            base_position_us: 0,
            anchor_ms: 0,
        }
    }
}

impl MediaStripState {
    /// Parse one `mprisState` reply, unwrapping the `event` array when present.
    pub fn from_envelope(value: &Value, now_ms: u64) -> Option<Self> {
        let state = match value.get("event").and_then(Value::as_array) {
            Some(events) => events.first()?.clone(),
            None => value.clone(),
        };
        let object = state.as_object()?;
        let no_player = object
            .get("noPlayer")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let playing = object
            .get("playing")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let position_us = object
            .get("positionUs")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .max(0);
        let length_us = object
            .get("lengthUs")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .max(0);
        Some(Self {
            no_player,
            playing: !no_player && playing,
            player: object
                .get("player")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            title: object
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            artist: object
                .get("artist")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            position_us,
            length_us,
            sampled_at_us: object
                .get("sampledAtUs")
                .and_then(Value::as_i64)
                .unwrap_or(0),
            base_position_us: position_us,
            anchor_ms: now_ms,
        })
    }

    /// Current playback progress 0..1, extrapolated while playing.
    pub fn progress_at(&self, now_ms: u64) -> f64 {
        if self.length_us <= 0 {
            return 0.0;
        }
        let elapsed_us = now_ms
            .saturating_sub(self.anchor_ms)
            .min(i64::MAX as u64 / 1000) as i64
            * 1000;
        let position = if self.playing {
            self.base_position_us.saturating_add(elapsed_us)
        } else {
            self.base_position_us
        };
        (position as f64 / self.length_us as f64).clamp(0.0, 1.0)
    }
}

#[derive(Debug, Clone)]
struct BatteryMotion {
    reading: f64,
    eased: EasedValue,
    next_ms: Option<u64>,
    wattage: Option<f64>,
    wattage_tick: ValueTick,
}

#[derive(Debug, Clone)]
struct PerformanceMotion {
    cpu_reading: f64,
    ram_reading: f64,
    cpu: EasedValue,
    ram: EasedValue,
    cpu_next: Option<u64>,
    ram_next: Option<u64>,
    temp: Option<f64>,
    temp_tick: ValueTick,
}

#[derive(Debug, Clone)]
enum CellMotion {
    Volume(LiveApplet),
    Brightness(LiveApplet),
    Battery(BatteryMotion),
    Performance(PerformanceMotion),
}

/// A logind call produced for one power action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogindCall {
    pub method: String,
    pub argv: Vec<String>,
}

/// Strip cells and transport availability.
#[derive(Debug, Clone)]
pub struct StripState {
    pub applets: Vec<String>,
    pub cells: Vec<StripCell>,
    pub transport_up: bool,
    pub samples: BTreeMap<String, StripIconSample>,
    pub media: MediaStripState,
    now_ms: u64,
    config: DockConfig,
    volume_kind: String,
    battery_status: String,
    gpu_colour: String,
    motions: BTreeMap<String, CellMotion>,
    appears: BTreeMap<String, Fade>,
    pub panel: PanelAnimation,
    pub closing_panels: BTreeMap<String, PanelAnimation>,
    steps: BTreeMap<String, StepLive>,
    battery_slider: ContinuousLive,
    battery_cap: Option<f64>,
    battery_cap_verified: bool,
    uptime: Option<String>,
    drag: Option<StripDrag>,
    press_handled: bool,
}

impl PartialEq for StripState {
    fn eq(&self, other: &Self) -> bool {
        self.applets == other.applets
            && self.cells == other.cells
            && self.transport_up == other.transport_up
            && self.samples == other.samples
            && self.media == other.media
    }
}

/// Visibility and gate state for one hosted applet.
#[derive(Debug, Clone, PartialEq)]
pub struct StripCell {
    pub name: String,
    pub row_hidden: bool,
    pub deactivated: bool,
    pub gate: bool,
    pub via_transport: bool,
    pub follows: Option<String>,
    pub visible: bool,
}

impl StripCell {
    pub fn new(name: &str) -> Self {
        let follows = (name == "volume").then(|| "media".to_string());
        let is_power = name == "power";
        let gated = DATA_GATED_APPLETS.contains(&name) || name == "media";
        let via_transport = matches!(name, "media" | "mpris" | "media-window");
        Self {
            name: name.to_string(),
            row_hidden: false,
            deactivated: false,
            gate: is_power || !gated,
            via_transport,
            follows,
            visible: false,
        }
    }
}

impl StripState {
    /// Build cells for the ordered applet list.
    pub fn new(applets: &[String]) -> Self {
        let cells = applets.iter().map(|name| StripCell::new(name)).collect();
        let mut state = Self {
            applets: applets.to_vec(),
            cells,
            transport_up: false,
            samples: BTreeMap::new(),
            media: MediaStripState::default(),
            now_ms: 0,
            config: DockConfig::default(),
            volume_kind: "speaker".to_string(),
            battery_status: String::new(),
            gpu_colour: "none".to_string(),
            motions: BTreeMap::new(),
            appears: BTreeMap::new(),
            panel: PanelAnimation::default(),
            closing_panels: BTreeMap::new(),
            steps: ["performance", "media", "power"]
                .into_iter()
                .map(|name| (name.to_string(), StepLive::new(0)))
                .collect(),
            battery_slider: ContinuousLive::new(100.0, 5.0),
            battery_cap: None,
            battery_cap_verified: false,
            uptime: None,
            drag: None,
            press_handled: false,
        };
        state.recompute();
        state.appears.clear();
        state
    }

    pub fn set_config(&mut self, config: DockConfig) {
        self.config = config;
    }

    /// Record the machine charge threshold read from the backend. Only a
    /// verified reading updates the slider; failed reads keep the last one.
    pub fn set_battery_cap(&mut self, cap: Option<f64>) {
        let Some(cap) = cap
            .filter(|value| value.is_finite())
            .map(|value| value.clamp(0.0, 100.0))
        else {
            return;
        };
        self.battery_cap = Some(cap);
        self.battery_cap_verified = true;
        let now = self.now_ms as f64;
        let config = self.config.clone();
        let (panel_open, panel_closing) = self.panel_open_flags("battery");
        self.battery_slider
            .apply(cap, now, &config, panel_open, panel_closing);
    }

    /// Record the formatted system uptime shown on the power applet.
    pub fn set_uptime(&mut self, uptime: Option<String>) {
        self.uptime = uptime;
    }

    pub fn selected_step(&self, key: &str) -> Option<usize> {
        self.steps
            .get(key)
            .map(|step| step.display.round() as usize)
    }

    pub fn panel_name(&self) -> Option<&str> {
        self.panel.name.as_deref()
    }

    pub fn panel_growth(&self, name: &str) -> Option<f64> {
        if self.panel.name.as_deref() == Some(name) {
            return Some(self.panel.growth);
        }
        self.closing_panels.get(name).map(|panel| panel.growth)
    }

    fn panel_open_flags(&self, name: &str) -> (bool, bool) {
        let active = self.panel.name.as_deref() == Some(name);
        let closing = (active && self.panel.closing) || self.closing_panels.contains_key(name);
        (active || self.closing_panels.contains_key(name), closing)
    }

    fn visible_slots(&self) -> Vec<(String, f64)> {
        let icon_size = self.config.layout.icon_size;
        let spacing = self.config.layout.spacing;
        let mut slot = 0.0;
        let mut out = Vec::new();
        for cell in &self.cells {
            if !cell.visible {
                continue;
            }
            out.push((cell.name.clone(), slot));
            slot += icon_size + spacing;
        }
        out
    }

    pub fn row_width(&self) -> f64 {
        visible_row_width(
            self.cells.iter().map(|cell| cell.visible),
            self.config.layout.icon_size,
            self.config.layout.spacing,
        )
    }

    pub fn strip_origin(
        &self,
        screen_width: f64,
        screen_height: f64,
        margin_bottom: f64,
    ) -> (f64, f64) {
        let width = self.row_width();
        let height = self.config.layout.pill_height;
        (
            ((screen_width - width) / 2.0).max(0.0),
            (screen_height - margin_bottom - height).max(0.0),
        )
    }

    fn step_emojis(&self, key: &str) -> Vec<String> {
        let icons = &self.config.appearance.icons;
        match key {
            "performance" => vec![
                icons.auto_profile.clone(),
                icons.power_saver.clone(),
                icons.balanced.clone(),
                icons.performance_profile.clone(),
            ],
            "media" => vec![
                if self.media.playing {
                    icons.media_pause.clone()
                } else {
                    icons.media_playing.clone()
                },
                icons.media_open.clone(),
                icons.media_prev.clone(),
                icons.media_next.clone(),
            ],
            "power" => vec![
                icons.sleep.clone(),
                icons.hibernate.clone(),
                icons.restart.clone(),
                icons.shutdown.clone(),
            ],
            _ => Vec::new(),
        }
    }

    /// Applet under a screen-space point, using the strip's disc and panel shapes.
    pub fn hit_applet(
        &self,
        point: Point,
        screen_width: f64,
        screen_height: f64,
        margin_bottom: f64,
    ) -> Option<String> {
        let geometry = dock_geometry("bottom-middle", &self.config.layout);
        let axes = CaptureAxes::from_geometry(&geometry);
        let icon_size = self.config.layout.icon_size;
        let pill_height = self.config.layout.pill_height;
        let (origin_x, origin_y) = self.strip_origin(screen_width, screen_height, margin_bottom);
        let local_x = point.x - origin_x;
        let local_y = point.y - origin_y;
        for (name, slot) in self.visible_slots().into_iter().rev() {
            let shape = if self.panel_growth(&name).is_some() {
                panel_capture_shape(
                    axes,
                    geometry.grow_dir,
                    pill_height,
                    slot,
                    growth_oh(&self.config, 1.0),
                    icon_size,
                )
            } else {
                CaptureShape::Disc {
                    x: slot.round(),
                    y: (pill_height - icon_size).round(),
                    d: icon_size,
                }
            };
            if compile_capture_region(&[shape], axes).contains(local_x, local_y) {
                return Some(name);
            }
        }
        None
    }

    /// Open an applet panel and start its growth timeline. The previous panel
    /// closes with the cubic ease-in timeline while this one opens.
    pub fn open_panel(&mut self, name: &str) {
        let config = self.config.clone();
        let now = self.now_ms as f64;
        let pill_anim = config.timing.pill_anim.max(0.0);
        if self.panel.name.as_deref() == Some(name) {
            if self.panel.closing {
                self.panel.reopen(now, pill_anim);
                self.begin_panel_applets(name, now, &config);
            }
            return;
        }
        if !self.cell(name).is_some_and(|cell| cell.visible) {
            self.close_panel();
            return;
        }
        if let Some(mut existing) = self.closing_panels.remove(name) {
            self.retire_active_panel(now, &config);
            existing.leave_deadline_ms = None;
            existing.reopen(now, pill_anim);
            self.panel = existing;
            self.begin_panel_applets(name, now, &config);
            self.drag = None;
            return;
        }
        self.retire_active_panel(now, &config);
        let mut panel = PanelAnimation::default();
        panel.name = Some(name.to_string());
        panel.start_open(now, pill_anim);
        self.panel = panel;
        self.begin_panel_applets(name, now, &config);
        self.drag = None;
    }

    fn begin_panel_applets(&mut self, name: &str, now: f64, config: &DockConfig) {
        match name {
            "volume" => {
                if let Some(CellMotion::Volume(applet)) = self.motions.get_mut("volume") {
                    applet.begin_open(now, config);
                }
            }
            "brightness" => {
                if let Some(CellMotion::Brightness(applet)) = self.motions.get_mut("brightness") {
                    applet.begin_open(now, config);
                }
            }
            "battery" => self.battery_slider.begin_open(),
            _ => {}
        }
    }

    fn retire_active_panel(&mut self, now: f64, config: &DockConfig) {
        let Some(name) = self.panel.name.clone() else {
            return;
        };
        let mut current = std::mem::take(&mut self.panel);
        current.leave_deadline_ms = None;
        if !current.closing {
            current.start_close(now, config.timing.pill_anim.max(0.0));
        }
        if current.closing && !current.is_animating() {
            self.finish_panel_closed(&name, now, config);
            return;
        }
        self.closing_panels.insert(name, current);
    }

    fn finish_panel_closed(&mut self, name: &str, now: f64, config: &DockConfig) {
        match name {
            "volume" => {
                if let Some(CellMotion::Volume(applet)) = self.motions.get_mut("volume") {
                    applet.on_panel_closed(now, config);
                }
            }
            "brightness" => {
                if let Some(CellMotion::Brightness(applet)) = self.motions.get_mut("brightness") {
                    applet.on_panel_closed(now, config);
                }
            }
            "battery" => self.battery_slider.on_panel_closed(),
            "power" => {
                // Power options are one-shot actions, so the closed disc stays
                // on its resting glyph instead of the last chosen option.
                if let Some(step) = self.steps.get_mut("power") {
                    step.set_direct(0);
                }
            }
            _ => {}
        }
        if self.drag.as_ref().is_some_and(|drag| drag.name == name) {
            self.drag = None;
        }
    }

    /// Start the open applet panel's close timeline.
    pub fn close_panel(&mut self) {
        self.drag = None;
        let Some(name) = self.panel.name.clone() else {
            return;
        };
        if self.panel.closing {
            return;
        }
        let config = self.config.clone();
        let now = self.now_ms as f64;
        self.panel
            .start_close(now, config.timing.pill_anim.max(0.0));
        if !self.panel.is_animating() {
            self.panel = PanelAnimation::default();
            self.finish_panel_closed(&name, now, &config);
        }
    }

    pub fn pointer_press(
        &mut self,
        point: Point,
        screen_width: f64,
        screen_height: f64,
        margin_bottom: f64,
        from_touch: bool,
    ) -> bool {
        if let Some(name) = self.hit_applet(point, screen_width, screen_height, margin_bottom) {
            let same_open =
                self.panel.name.as_deref() == Some(name.as_str()) && !self.panel.closing;
            if same_open {
                self.begin_drag(
                    &name,
                    point,
                    screen_width,
                    screen_height,
                    margin_bottom,
                    from_touch,
                );
            } else {
                self.open_panel(&name);
            }
            self.press_handled = true;
            return true;
        }
        if self.panel.name.is_some() || !self.closing_panels.is_empty() {
            self.close_panel();
            self.press_handled = true;
            return true;
        }
        self.press_handled = false;
        false
    }

    fn begin_drag(
        &mut self,
        name: &str,
        point: Point,
        screen_width: f64,
        screen_height: f64,
        margin_bottom: f64,
        _from_touch: bool,
    ) {
        let (_, origin_y) = self.strip_origin(screen_width, screen_height, margin_bottom);
        let press_coord = point.y - origin_y;
        let (anchor_value, start_display) = match name {
            "volume" | "brightness" => {
                let target = match self.motions.get(name) {
                    Some(CellMotion::Volume(applet) | CellMotion::Brightness(applet)) => {
                        (applet.target, applet.display)
                    }
                    _ => (0.0, 0.0),
                };
                if let Some(CellMotion::Volume(applet) | CellMotion::Brightness(applet)) =
                    self.motions.get_mut(name)
                {
                    applet.begin_drag();
                }
                target
            }
            "battery" => (self.battery_slider.target, self.battery_slider.display),
            other => {
                let display = self
                    .steps
                    .get(other)
                    .map(|step| step.display)
                    .unwrap_or(0.0);
                (display, display)
            }
        };
        self.drag = Some(StripDrag {
            name: name.to_string(),
            press_coord,
            anchor_value,
            start_display,
            dragging: false,
        });
    }

    /// Route pointer motion over the strip, opening the hovered applet panel.
    pub fn pointer_move(
        &mut self,
        point: Point,
        screen_width: f64,
        screen_height: f64,
        margin_bottom: f64,
    ) -> bool {
        if self.drag.is_some() {
            self.update_drag(point, screen_width, screen_height, margin_bottom);
            return true;
        }
        if let Some(name) = self.hit_applet(point, screen_width, screen_height, margin_bottom) {
            if self.panel.name.as_deref() != Some(name.as_str()) || self.panel.closing {
                self.open_panel(&name);
            }
            return true;
        }
        if self.panel.name.is_some() {
            self.close_panel();
        }
        false
    }

    fn update_drag(
        &mut self,
        point: Point,
        screen_width: f64,
        screen_height: f64,
        margin_bottom: f64,
    ) {
        let Some(drag) = self.drag.clone() else {
            return;
        };
        let (_, origin_y) = self.strip_origin(screen_width, screen_height, margin_bottom);
        let coord = point.y - origin_y;
        let off = coord - drag.press_coord;
        let config = self.config.clone();
        let geometry = dock_geometry("bottom-middle", &config.layout);
        let dead_zone = config.appearance.thresholds.drag_dead_zone.max(0.0);
        if !drag.dragging && off.abs() <= dead_zone {
            return;
        }
        if let Some(pointer) = self.drag.as_mut() {
            pointer.dragging = true;
        }
        let icon_size = config.layout.icon_size;
        let pill_height = config.layout.pill_height;
        let range = (pill_height - icon_size).max(1.0) / 100.0;
        match drag.name.as_str() {
            "volume" | "brightness" => {
                let raw =
                    (drag.anchor_value + geometry.grow_dir as f64 * off / range).clamp(0.0, 100.0);
                let target = raw.round().clamp(0.0, 100.0);
                if let Some(CellMotion::Volume(applet) | CellMotion::Brightness(applet)) =
                    self.motions.get_mut(&drag.name)
                {
                    applet.display = raw;
                    applet.target = target;
                }
            }
            "battery" => {
                let raw = drag.anchor_value + geometry.grow_dir as f64 * off / range;
                self.battery_slider.drag_to(raw);
            }
            other => {
                let count = self.step_emojis(other).len().max(2);
                let anchor_centre =
                    step_coord_for_value(&config, &geometry, drag.anchor_value, count);
                let display = step_value_from_coord(&config, &geometry, anchor_centre + off, count)
                    .clamp(0.0, (count - 1) as f64);
                if let Some(step) = self.steps.get_mut(other) {
                    step.drag_to(display);
                }
            }
        }
    }

    /// Finish a click or drag over the open panel and return its committed action.
    pub fn pointer_release(
        &mut self,
        point: Point,
        screen_width: f64,
        screen_height: f64,
        margin_bottom: f64,
    ) -> StripRelease {
        let handled = self.press_handled || self.drag.is_some();
        self.press_handled = false;
        let Some(drag) = self.drag.take() else {
            return StripRelease {
                handled,
                action: None,
            };
        };
        let (_, origin_y) = self.strip_origin(screen_width, screen_height, margin_bottom);
        let coord = point.y - origin_y;
        let config = self.config.clone();
        let geometry = dock_geometry("bottom-middle", &config.layout);
        let action = match drag.name.as_str() {
            "volume" | "brightness" => {
                let value = if drag.dragging {
                    match self.motions.get(&drag.name) {
                        Some(CellMotion::Volume(applet) | CellMotion::Brightness(applet)) => {
                            applet.target
                        }
                        _ => drag.start_display,
                    }
                } else {
                    icon_centre_y_to_value(&config, &geometry, coord, 0.0, 100.0)
                        .round()
                        .clamp(0.0, 100.0)
                };
                if let Some(CellMotion::Volume(applet) | CellMotion::Brightness(applet)) =
                    self.motions.get_mut(&drag.name)
                {
                    applet.end_drag();
                    applet.display = value;
                    applet.target = value;
                }
                Some(if drag.name == "volume" {
                    StripAction::Volume(value)
                } else {
                    StripAction::Brightness(value)
                })
            }
            "battery" => {
                let value = if drag.dragging {
                    self.battery_slider.target
                } else {
                    let click = icon_centre_y_to_value(&config, &geometry, coord, 0.0, 100.0);
                    self.battery_slider.click_value(click);
                    self.battery_slider.target
                };
                self.battery_slider.reading = value;
                self.battery_cap = Some(value);
                Some(StripAction::Battery(value))
            }
            other => {
                let count = self.step_emojis(other).len().max(2);
                let raw = if drag.dragging {
                    self.steps
                        .get(other)
                        .map(|step| step.display)
                        .unwrap_or(drag.start_display)
                } else {
                    step_value_from_coord(&config, &geometry, coord, count)
                };
                let target = raw.round().clamp(0.0, (count - 1) as f64) as usize;
                if let Some(step) = self.steps.get_mut(other) {
                    step.start_snap(target, self.now_ms as f64, config.timing.step_snap.max(0.0));
                }
                Some(match other {
                    "performance" => StripAction::Performance(target),
                    "media" => StripAction::Media(target),
                    "power" => StripAction::Power(power_action_for_step(target).to_string()),
                    _ => {
                        return StripRelease {
                            handled,
                            action: None,
                        };
                    }
                })
            }
        };
        StripRelease { handled, action }
    }

    pub fn pointer_leave(&mut self) {
        if self.drag.is_none() {
            self.close_panel();
        }
    }

    pub fn pointer_cancel(&mut self) {
        if let Some(drag) = self.drag.take() {
            match drag.name.as_str() {
                "volume" | "brightness" => {
                    if let Some(CellMotion::Volume(applet) | CellMotion::Brightness(applet)) =
                        self.motions.get_mut(&drag.name)
                    {
                        applet.end_drag();
                        applet.display = drag.start_display;
                        applet.target = drag.anchor_value;
                    }
                }
                "battery" => {
                    self.battery_slider.display = drag.start_display;
                    self.battery_slider.target = (drag.start_display / 5.0).round() * 5.0;
                }
                other => {
                    if let Some(step) = self.steps.get_mut(other) {
                        step.drag_to(drag.start_display);
                    }
                }
            }
        }
        self.press_handled = false;
    }

    fn active_panel_visible(&self) -> bool {
        self.panel
            .name
            .as_deref()
            .and_then(|name| self.cell(name))
            .is_some_and(|cell| cell.visible)
    }

    pub fn set_now_ms(&mut self, now_ms: u64) {
        self.now_ms = now_ms;
    }

    pub fn now_ms(&self) -> u64 {
        self.now_ms
    }

    fn cell(&self, name: &str) -> Option<&StripCell> {
        self.cells.iter().find(|cell| cell.name == name)
    }

    fn cell_mut(&mut self, name: &str) -> Option<&mut StripCell> {
        self.cells.iter_mut().find(|cell| cell.name == name)
    }

    /// Recompute every derived cell visibility.
    pub fn recompute(&mut self) {
        let names: Vec<String> = self.cells.iter().map(|cell| cell.name.clone()).collect();
        let previous: BTreeMap<String, bool> = self
            .cells
            .iter()
            .map(|cell| (cell.name.clone(), cell.visible))
            .collect();
        for name in &names {
            let Some(cell) = self.cell(name) else {
                continue;
            };
            let visible = match &cell.follows {
                Some(source) => self.cell(source).is_some_and(|cell| cell.visible),
                None => {
                    !cell.row_hidden
                        && !cell.deactivated
                        && cell.gate
                        && (!cell.via_transport || self.transport_up)
                }
            };
            if let Some(cell) = self.cell_mut(name) {
                cell.visible = visible;
            }
            match (previous.get(name).copied().unwrap_or(false), visible) {
                (false, true) => {
                    self.appears.insert(
                        name.clone(),
                        Fade::fade_in(0.0, self.now_ms as f64, self.config.timing.fade_anim),
                    );
                }
                (true, false) => {
                    self.appears.remove(name);
                }
                _ => {}
            }
        }
        if !self.active_panel_visible() {
            self.close_panel();
        }
    }

    /// Store one sample and open that cell's gate when data is real.
    pub fn set_sample(&mut self, name: &str, sample: StripIconSample) {
        let usable = sample.available;
        let now = self.now_ms;
        let config = self.config.clone();
        let (panel_open, panel_closing) = self.panel_open_flags(name);
        match name {
            "volume" => {
                let reading = sample.percent.unwrap_or(0.0);
                let kind = self.volume_kind.clone();
                if let Some(CellMotion::Volume(applet)) = self.motions.get_mut("volume") {
                    applet.apply_reading(
                        reading,
                        sample.muted,
                        usable,
                        &kind,
                        now as f64,
                        &config,
                        panel_open,
                        panel_closing,
                    );
                } else {
                    let state = VolumeState {
                        available: usable,
                        volume: reading,
                        muted: sample.muted,
                        kind: SpeakerKind::parse(&kind).unwrap_or(SpeakerKind::Speaker),
                    };
                    let applet = LiveApplet::from_volume(&state, now as f64, &config);
                    self.motions
                        .insert("volume".to_string(), CellMotion::Volume(applet));
                }
            }
            "brightness" => {
                let reading = sample.percent.unwrap_or(0.0);
                if let Some(CellMotion::Brightness(applet)) = self.motions.get_mut("brightness") {
                    applet.apply_reading(
                        reading,
                        false,
                        usable,
                        "",
                        now as f64,
                        &config,
                        panel_open,
                        panel_closing,
                    );
                } else {
                    let applet = LiveApplet::from_brightness(reading, now as f64, &config);
                    self.motions
                        .insert("brightness".to_string(), CellMotion::Brightness(applet));
                }
            }
            "battery" => {
                let reading = sample.percent.unwrap_or(0.0);
                if let Some(CellMotion::Battery(motion)) = self.motions.get_mut("battery") {
                    update_eased_motion(
                        &mut motion.eased,
                        &mut motion.next_ms,
                        &mut motion.reading,
                        reading,
                        now,
                        &config,
                    );
                } else {
                    let mut eased = EasedValue::new();
                    eased.adopt(reading);
                    self.motions.insert(
                        "battery".to_string(),
                        CellMotion::Battery(BatteryMotion {
                            reading,
                            eased,
                            next_ms: None,
                            wattage: None,
                            wattage_tick: ValueTick::new(0.5),
                        }),
                    );
                }
            }
            "performance" => {
                let reading = sample.percent.unwrap_or(0.0);
                match self.motions.get_mut("performance") {
                    Some(CellMotion::Performance(motion)) => {
                        update_eased_motion(
                            &mut motion.cpu,
                            &mut motion.cpu_next,
                            &mut motion.cpu_reading,
                            reading,
                            now,
                            &config,
                        );
                    }
                    _ => {
                        let mut cpu = EasedValue::new();
                        cpu.adopt(reading);
                        let mut ram = EasedValue::new();
                        ram.adopt(0.0);
                        self.motions.insert(
                            "performance".to_string(),
                            CellMotion::Performance(PerformanceMotion {
                                cpu_reading: reading,
                                ram_reading: 0.0,
                                cpu,
                                ram,
                                cpu_next: None,
                                ram_next: None,
                                temp: None,
                                temp_tick: ValueTick::new(1.0),
                            }),
                        );
                    }
                }
            }
            _ => {}
        }
        self.samples.insert(name.to_string(), sample);
        let transport_up = self.transport_up;
        if let Some(cell) = self.cell_mut(name) {
            let transport_ok = !cell.via_transport || transport_up;
            cell.gate = usable && transport_ok;
        }
        self.recompute();
    }

    pub fn set_volume_state(&mut self, available: bool, volume: f64, muted: bool, kind: &str) {
        self.volume_kind = kind.to_string();
        let glyph = if muted {
            "muted"
        } else if volume <= 0.0 {
            "silent"
        } else {
            "volume"
        };
        self.set_sample(
            "volume",
            StripIconSample {
                available,
                percent: Some(volume),
                muted,
                glyph: Some(glyph.to_string()),
            },
        );
    }

    pub fn set_brightness_state(&mut self, screen: f64) {
        self.set_sample(
            "brightness",
            StripIconSample {
                available: true,
                percent: Some(screen),
                muted: false,
                glyph: None,
            },
        );
    }

    pub fn set_battery_state(&mut self, percentage: f64, status: &str, wattage: Option<f64>) {
        self.battery_status = status.to_string();
        self.set_sample(
            "battery",
            StripIconSample {
                available: true,
                percent: Some(percentage),
                muted: false,
                glyph: None,
            },
        );
        let now = self.now_ms;
        let config = self.config.clone();
        if let Some(CellMotion::Battery(motion)) = self.motions.get_mut("battery") {
            let changed = motion.wattage != wattage;
            motion.wattage = wattage;
            if changed {
                motion
                    .wattage_tick
                    .update(wattage.map(f64::abs), true, now as f64, &config);
            }
        }
    }

    pub fn set_performance_ram(&mut self, ram: f64) {
        let now = self.now_ms;
        let config = self.config.clone();
        if let Some(CellMotion::Performance(motion)) = self.motions.get_mut("performance") {
            update_eased_motion(
                &mut motion.ram,
                &mut motion.ram_next,
                &mut motion.ram_reading,
                ram,
                now,
                &config,
            );
        } else {
            let cpu_reading = self
                .samples
                .get("performance")
                .and_then(|sample| sample.percent)
                .unwrap_or(0.0);
            let mut cpu = EasedValue::new();
            cpu.adopt(cpu_reading);
            let mut ram_eased = EasedValue::new();
            ram_eased.adopt(ram);
            self.motions.insert(
                "performance".to_string(),
                CellMotion::Performance(PerformanceMotion {
                    cpu_reading,
                    ram_reading: ram,
                    cpu,
                    ram: ram_eased,
                    cpu_next: None,
                    ram_next: None,
                    temp: None,
                    temp_tick: ValueTick::new(1.0),
                }),
            );
        }
    }

    pub fn set_performance_temp(&mut self, temp: Option<f64>) {
        let Some(temp) = temp.filter(|value| value.is_finite()) else {
            return;
        };
        let now = self.now_ms;
        let config = self.config.clone();
        if let Some(CellMotion::Performance(motion)) = self.motions.get_mut("performance") {
            motion.temp = Some(temp);
            motion
                .temp_tick
                .update(Some(temp), true, now as f64, &config);
            return;
        }
        let cpu_reading = self
            .samples
            .get("performance")
            .and_then(|sample| sample.percent)
            .unwrap_or(0.0);
        let mut cpu = EasedValue::new();
        cpu.adopt(cpu_reading);
        let mut ram = EasedValue::new();
        ram.adopt(0.0);
        let mut temp_tick = ValueTick::new(1.0);
        temp_tick.update(Some(temp), true, now as f64, &config);
        self.motions.insert(
            "performance".to_string(),
            CellMotion::Performance(PerformanceMotion {
                cpu_reading,
                ram_reading: 0.0,
                cpu,
                ram,
                cpu_next: None,
                ram_next: None,
                temp: Some(temp),
                temp_tick,
            }),
        );
    }

    pub fn set_performance_gpu_colour(&mut self, colour: &str) {
        self.gpu_colour = colour.to_string();
    }

    /// Apply one unwrapped MPRIS state to the media cell and playback model.
    pub fn set_media_state(&mut self, media: MediaStripState) {
        let no_player = media.no_player;
        self.media = media;
        self.set_transport(true);
        if no_player {
            self.set_deactivated("media", true);
            self.set_sample(
                "media",
                StripIconSample {
                    available: false,
                    percent: None,
                    muted: false,
                    glyph: None,
                },
            );
            return;
        }
        self.set_deactivated("media", false);
        let progress = self.media.progress_at(self.now_ms);
        let playing = self.media.playing;
        self.set_sample(
            "media",
            StripIconSample {
                available: true,
                percent: Some(progress * 100.0),
                muted: false,
                glyph: Some(if playing { "pause" } else { "play" }.to_string()),
            },
        );
    }

    /// Mark a first-sample probe as answered without storing a value.
    pub fn set_sample_ready(&mut self, name: &str, ready: bool) {
        let transport_up = self.transport_up;
        if let Some(cell) = self.cell_mut(name) {
            let transport_ok = !cell.via_transport || transport_up;
            cell.gate = ready && transport_ok;
        }
        self.recompute();
    }

    /// Session applets socket availability changed.
    pub fn set_transport(&mut self, up: bool) {
        self.transport_up = up;
        for cell in &mut self.cells {
            if cell.via_transport {
                cell.gate = cell.gate && up;
            }
        }
        self.recompute();
    }

    /// Park or reveal one cell through dock row policy. The power cell is
    /// never parked because its logind actions have no session dependency.
    pub fn set_row_hidden(&mut self, name: &str, hidden: bool) {
        if let Some(cell) = self.cell_mut(name) {
            cell.row_hidden = if name == "power" { false } else { hidden };
        }
        self.recompute();
    }

    /// Deactivate one cell; the media applet uses this when no player exists.
    pub fn set_deactivated(&mut self, name: &str, deactivated: bool) {
        if let Some(cell) = self.cell_mut(name) {
            cell.deactivated = deactivated;
        }
        self.recompute();
    }

    /// Advance panel timelines, eased values, fades and readout ticks to
    /// `now_ms`.
    pub fn advance(&mut self, now_ms: u64, config: &DockConfig) -> bool {
        self.now_ms = now_ms;
        if self.config != *config {
            self.config = config.clone();
        }
        let now = now_ms as f64;
        let mut changed = false;
        let panel_before = self.panel.clone();
        let closing_before = self.closing_panels.clone();
        if self.panel.name.is_some() {
            let finished = self.panel.advance(now);
            if finished || (self.panel.closing && !self.panel.is_animating()) {
                if let Some(name) = self.panel.name.clone() {
                    self.finish_panel_closed(&name, now, config);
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
                self.finish_panel_closed(&key, now, config);
            }
        }
        changed |= self.panel != panel_before || self.closing_panels != closing_before;
        let active_name = self.panel.name.clone();
        let active_closing = self.panel.closing;
        let active_opening = !active_closing && self.panel.is_animating();
        let closing_names: Vec<String> = self.closing_panels.keys().cloned().collect();
        for motion in self.motions.values_mut() {
            match motion {
                CellMotion::Volume(applet) | CellMotion::Brightness(applet) => {
                    let name = applet.key.clone();
                    let active = active_name.as_deref() == Some(name.as_str());
                    let retiring = closing_names.iter().any(|key| key == &name);
                    let open = active || retiring;
                    let closing = (active && active_closing) || retiring;
                    let opening = active && active_opening;
                    let before = (
                        applet.display,
                        applet.target,
                        applet.eased.value(),
                        applet.eased.moving(),
                        applet.ring_fade.clone(),
                        applet.glyph_fade.clone(),
                    );
                    applet.advance(now, config, open, closing, opening);
                    let after = (
                        applet.display,
                        applet.target,
                        applet.eased.value(),
                        applet.eased.moving(),
                        applet.ring_fade.clone(),
                        applet.glyph_fade.clone(),
                    );
                    changed |= before != after;
                }
                CellMotion::Battery(motion) => {
                    changed |= advance_eased_motion(
                        &mut motion.eased,
                        &mut motion.next_ms,
                        motion.reading,
                        now,
                        config,
                    );
                    motion
                        .wattage_tick
                        .update(motion.wattage.map(f64::abs), true, now, config);
                    changed |= motion.wattage_tick.advance(now, config);
                }
                CellMotion::Performance(motion) => {
                    changed |= advance_eased_motion(
                        &mut motion.cpu,
                        &mut motion.cpu_next,
                        motion.cpu_reading,
                        now,
                        config,
                    );
                    changed |= advance_eased_motion(
                        &mut motion.ram,
                        &mut motion.ram_next,
                        motion.ram_reading,
                        now,
                        config,
                    );
                    changed |= motion.temp_tick.advance(now, config);
                }
            }
        }
        let slider_before = self.battery_slider.clone();
        self.battery_slider.tick(now, config);
        changed |= self.battery_slider != slider_before;
        for step in self.steps.values_mut() {
            let before = step.clone();
            let _ = step.tick(now, config);
            changed |= *step != before;
        }
        let appears_before = self.appears.len();
        self.appears.retain(|_, fade| !fade.is_done(now));
        changed |= self.appears.len() != appears_before;
        changed
    }

    /// Earliest animation or progress deadline for the strip.
    pub fn next_deadline_ms(&self, now_ms: u64, config: &DockConfig) -> Option<u64> {
        let now = now_ms as f64;
        let mut next: Option<u64> = None;
        let mut push = |candidate: Option<f64>| {
            let Some(value) = candidate.filter(|value| value.is_finite()) else {
                return;
            };
            let ms = value.ceil().max(0.0) as u64;
            next = Some(next.map_or(ms, |current| current.min(ms)));
        };
        let framerate = config.timing.framerate;
        push(self.panel.next_deadline_ms(now, framerate));
        for panel in self.closing_panels.values() {
            push(panel.next_deadline_ms(now, framerate));
        }
        push(self.battery_slider.next_deadline_ms(now, config));
        for step in self.steps.values() {
            push(step.next_deadline_ms(now, config));
        }
        for motion in self.motions.values() {
            match motion {
                CellMotion::Volume(applet) | CellMotion::Brightness(applet) => {
                    push(applet.next_deadline_ms(now, config));
                }
                CellMotion::Battery(motion) => {
                    push(motion.next_ms.map(|due| due as f64));
                    push(motion.wattage_tick.next_deadline_ms());
                }
                CellMotion::Performance(motion) => {
                    push(motion.cpu_next.map(|due| due as f64));
                    push(motion.ram_next.map(|due| due as f64));
                    push(motion.temp_tick.next_deadline_ms());
                }
            }
        }
        for fade in self.appears.values() {
            push(fade.next_frame_ms(now, config.timing.framerate));
        }
        if !self.media.no_player && self.media.playing && self.media.length_us > 0 {
            push(Some((now_ms + MEDIA_PROGRESS_TICK_MS) as f64));
        }
        next
    }

    /// Visible applet names in configured order.
    pub fn visible_names(&self) -> Vec<String> {
        self.cells
            .iter()
            .filter(|cell| cell.visible)
            .map(|cell| cell.name.clone())
            .collect()
    }

    /// Render cells for the strip painter.
    pub fn render_cells(&self) -> Vec<StripRenderCell> {
        let geometry = dock_geometry("bottom-middle", &self.config.layout);
        self.cells
            .iter()
            .map(|cell| {
                let sample = self.samples.get(&cell.name).cloned().unwrap_or_default();
                let mut visual = None;
                let mut live = None;
                let panel_growth = cell
                    .visible
                    .then(|| self.panel_growth(&cell.name))
                    .flatten();
                let panel_open = panel_growth.is_some();
                let growth = panel_growth.unwrap_or(0.0);
                let oh = growth_oh(&self.config, growth);
                let step_display = self
                    .steps
                    .get(&cell.name)
                    .map(|step| step.display)
                    .unwrap_or(0.0);
                match cell.name.as_str() {
                    "volume" => {
                        if let Some(CellMotion::Volume(applet)) = self.motions.get("volume") {
                            live = Some(applet.sample(
                                panel_open,
                                growth,
                                oh,
                                &self.config,
                                &geometry,
                            ));
                        }
                    }
                    "brightness" => {
                        if let Some(CellMotion::Brightness(applet)) = self.motions.get("brightness")
                        {
                            live = Some(applet.sample(
                                panel_open,
                                growth,
                                oh,
                                &self.config,
                                &geometry,
                            ));
                        }
                    }
                    "battery" => {
                        if let Some(CellMotion::Battery(motion)) = self.motions.get("battery") {
                            let value = if panel_open {
                                self.battery_slider.current(true)
                            } else {
                                motion.eased.value()
                            };
                            let text_value = if panel_open {
                                self.battery_slider.text_value(value, 0.0, 100.0)
                            } else {
                                motion.eased.value()
                            };
                            let ring_fill = if panel_open {
                                ring_fill_for(&self.config, &geometry, oh, value)
                            } else {
                                1.0
                            };
                            visual = Some(LiveVisual::Battery(BatterySample {
                                value,
                                text_value,
                                percentage: motion.reading,
                                status: self.battery_status.clone(),
                                wattage: motion.wattage,
                                wattage_readout: motion
                                    .wattage
                                    .map(|_| motion.wattage_tick.value()),
                                cap: if self.battery_cap_verified {
                                    self.battery_cap
                                } else {
                                    None
                                },
                                counter: None,
                                watt_colour: "none".to_string(),
                                growth,
                                ring_fill,
                                level_fade: Vec::new(),
                            }));
                        }
                    }
                    "performance" => {
                        if let Some(CellMotion::Performance(motion)) =
                            self.motions.get("performance")
                        {
                            let temp = motion.temp.map(|_| motion.temp_tick.value());
                            visual = Some(LiveVisual::Step(StepSample {
                                key: "performance".to_string(),
                                steps: self.step_emojis("performance"),
                                display: step_display,
                                growth,
                                ring_fill: 1.0 - growth,
                                skip_step0: false,
                                spin_index: None,
                                spin_angle: 0.0,
                                glyph_reveal: StepGlyphReveal::Curved,
                                icon: StepIcon::Performance {
                                    cpu: motion.cpu.value(),
                                    ram: motion.ram.value(),
                                    temp,
                                    gpu_colour: self.gpu_colour.clone(),
                                },
                            }));
                        }
                    }
                    "media" if !self.media.no_player && sample.available => {
                        visual = Some(LiveVisual::Step(StepSample {
                            key: "media".to_string(),
                            steps: self.step_emojis("media"),
                            display: step_display,
                            growth,
                            ring_fill: 1.0 - growth,
                            skip_step0: true,
                            spin_index: None,
                            spin_angle: 0.0,
                            glyph_reveal: StepGlyphReveal::Curved,
                            icon: StepIcon::Media {
                                progress: self.media.progress_at(self.now_ms),
                                player: self.media.player.clone(),
                                playing: self.media.playing,
                            },
                        }));
                    }
                    "power" => {
                        visual = Some(LiveVisual::Step(StepSample {
                            key: "power".to_string(),
                            steps: self.step_emojis("power"),
                            display: step_display,
                            growth,
                            ring_fill: if panel_open { 1.0 - growth } else { 1.0 },
                            skip_step0: false,
                            spin_index: None,
                            spin_angle: 0.0,
                            glyph_reveal: StepGlyphReveal::Curved,
                            icon: StepIcon::Power {
                                uptime: self.uptime.clone(),
                            },
                        }));
                    }
                    _ => {}
                }
                let appear = self
                    .appears
                    .get(&cell.name)
                    .map(|fade| fade.sample(self.now_ms as f64))
                    .unwrap_or(1.0);
                StripRenderCell {
                    name: cell.name.clone(),
                    sample,
                    visible: cell.visible,
                    visual,
                    live,
                    appear,
                    panel_open,
                    growth,
                }
            })
            .collect()
    }
}

fn update_eased_motion(
    eased: &mut EasedValue,
    next_ms: &mut Option<u64>,
    reading_slot: &mut f64,
    reading: f64,
    now_ms: u64,
    config: &DockConfig,
) {
    *reading_slot = reading;
    if !eased.seeded() {
        eased.adopt(reading);
        *next_ms = None;
        return;
    }
    if eased.behind(reading) {
        if next_ms.is_none() {
            let interval = frame_interval_ms(config.timing.framerate).unwrap_or(0.0);
            if interval > 0.0 {
                *next_ms = Some(now_ms + interval.ceil() as u64);
            }
        }
    } else {
        eased.advance(reading);
        *next_ms = None;
    }
}

fn advance_eased_motion(
    eased: &mut EasedValue,
    next_ms: &mut Option<u64>,
    reading: f64,
    now_ms: f64,
    config: &DockConfig,
) -> bool {
    let Some(mut due) = *next_ms else {
        return false;
    };
    let Some(interval) = frame_interval_ms(config.timing.framerate) else {
        eased.adopt(reading);
        *next_ms = None;
        return true;
    };
    let mut moved = false;
    let mut steps = 0usize;
    while steps < MAX_EASE_STEPS && now_ms + 1e-6 >= due as f64 {
        let moving = eased.advance(reading);
        moved = true;
        steps += 1;
        if !moving {
            *next_ms = None;
            return moved;
        }
        due = due.saturating_add(interval.ceil().max(1.0) as u64);
        *next_ms = Some(due);
    }
    moved
}

/// Greeter strip configuration and hosted applets.
pub struct StripHost {
    pub applets: Vec<Box<dyn Applet>>,
    pub margin_bottom: f64,
    pub state: StripState,
}

impl StripHost {
    pub fn new(margin_bottom: f64) -> Self {
        Self {
            applets: Vec::new(),
            margin_bottom,
            state: StripState::new(&[]),
        }
    }

    /// Build a host from the configured applet names and side margin.
    pub fn with_applets(applets: &[String], margin_bottom: f64) -> Self {
        let mounted = applets
            .iter()
            .filter_map(|name| tinshell_applets::from_key(name))
            .collect();
        Self {
            applets: mounted,
            margin_bottom,
            state: StripState::new(applets),
        }
    }

    /// True when the greeter answers this domain in process.
    pub fn is_local_domain(domain: &str) -> bool {
        LOCAL_DOMAINS.contains(&domain)
    }

    /// True when the domain travels over the session applets socket.
    pub fn is_session_domain(domain: &str) -> bool {
        SESSION_SOCKET_DOMAINS.contains(&domain)
    }
}

/// Power applet step to the logind action name.
pub fn power_action_for_step(step: usize) -> &'static str {
    match step {
        0 => "sleep",
        1 => "hibernate",
        2 => "reboot",
        _ => "shutdown",
    }
}

/// logind Manager method for a greeter power action. Session actions such as
/// lock and logout return none because the greeter has no session to end.
pub fn logind_method(action: &str) -> Option<&'static str> {
    match action {
        "sleep" => Some("Suspend"),
        "hibernate" => Some("Hibernate"),
        "reboot" => Some("Reboot"),
        "shutdown" => Some("PowerOff"),
        _ => None,
    }
}

/// busctl argument vector for one power action.
pub fn logind_call(action: &str) -> Option<LogindCall> {
    let method = logind_method(action)?;
    Some(LogindCall {
        method: method.to_string(),
        argv: vec![
            "--system".into(),
            "call".into(),
            LOGIND_DEST.into(),
            LOGIND_PATH.into(),
            LOGIND_IFACE.into(),
            method.into(),
            "b".into(),
            "true".into(),
        ],
    })
}

/// Run one power action through an injected runner.
pub fn execute_power_action_with(
    action: &str,
    runner: &mut dyn FnMut(&LogindCall) -> bool,
) -> bool {
    let Some(call) = logind_call(action) else {
        return false;
    };
    runner(&call)
}

/// Run one power action with busctl, bounded so a stuck bus cannot hang the
/// screen.
pub fn execute_power_action(action: &str) -> bool {
    let Some(call) = logind_call(action) else {
        return false;
    };
    let args: Vec<&str> = call.argv.iter().map(String::as_str).collect();
    match run_bounded("busctl", &args, LOGIND_TIMEOUT_MS) {
        Ok(output) => output.success,
        Err(_) => false,
    }
}

/// Volume cell policy: the lock mode reads the live sink; before login there
/// is no session audio and the cell reports no sink.
pub fn volume_available(is_lock: bool) -> bool {
    is_lock
}

/// Paths the greeter strip reads for live hardware readings.
#[derive(Debug, Clone)]
pub struct StripPaths {
    pub battery_capacity: PathBuf,
    pub battery_charge_threshold: PathBuf,
    pub backlight_dir: PathBuf,
    pub proc_stat: PathBuf,
    pub proc_meminfo: PathBuf,
}

impl Default for StripPaths {
    fn default() -> Self {
        Self {
            battery_capacity: PathBuf::from("/sys/class/power_supply/BAT0/capacity"),
            battery_charge_threshold: PathBuf::from(
                "/sys/class/power_supply/BAT0/charge_control_end_threshold",
            ),
            backlight_dir: PathBuf::from("/sys/class/backlight"),
            proc_stat: PathBuf::from("/proc/stat"),
            proc_meminfo: PathBuf::from("/proc/meminfo"),
        }
    }
}

/// True when the battery capacity source has a numeric reading.
pub fn battery_capacity_readable(path: &Path) -> bool {
    std::fs::read_to_string(path)
        .ok()
        .is_some_and(|raw| raw.trim().parse::<i32>().is_ok())
}

/// True when any backlight device exposes a brightness level.
pub fn brightness_level_readable(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.filter_map(Result::ok).any(|entry| {
        std::fs::read_to_string(entry.path().join("brightness"))
            .map(|raw| !raw.trim().is_empty())
            .unwrap_or(false)
    })
}

/// True when the CPU and memory counter sources are readable.
pub fn performance_counters_readable(stat: &Path, meminfo: &Path) -> bool {
    let stat_ok = std::fs::read_to_string(stat)
        .map(|text| text.contains("cpu "))
        .unwrap_or(false);
    let mem_ok = std::fs::read_to_string(meminfo)
        .map(|text| !text.trim().is_empty())
        .unwrap_or(false);
    stat_ok && mem_ok
}

struct GreeterFsDomain {
    inner: FsDomain,
}

impl Domain for GreeterFsDomain {
    fn name(&self) -> &'static str {
        "fs"
    }

    fn members(&self) -> &'static [&'static str] {
        self.inner.members()
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        match member {
            "readUserFileAsync" => Ok(serde_json::json!({"ok": false, "contents": ""})),
            "writeUserFileAsync" => Ok(Value::Bool(false)),
            other => self.inner.call(other, args),
        }
    }
}

struct GreeterVolumeDomain {
    inner: VolumeDomain,
    allow_sink: bool,
}

impl Domain for GreeterVolumeDomain {
    fn name(&self) -> &'static str {
        "volume"
    }

    fn members(&self) -> &'static [&'static str] {
        self.inner.members()
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        if member == "volumeState" && !self.allow_sink {
            return Ok(no_sink_state().to_json());
        }
        if member == "sinkReady" && !self.allow_sink {
            return Ok(Value::Bool(false));
        }
        if matches!(member, "setVolume" | "setMuted") && !self.allow_sink {
            return Ok(Value::Null);
        }
        match member {
            "volumeState" | "sinkReady" | "setVolume" | "setMuted" => self.inner.call(member, args),
            other => unknown("volume", other),
        }
    }
}

/// Build the in-process backend with the greeter's local domains. Before
/// login the volume domain answers no sink.
pub fn local_backend(is_lock: bool) -> Backend {
    let mut backend = Backend::empty();
    backend.register_domain(Box::new(BatteryDomain));
    backend.register_domain(Box::new(BrightnessDomain));
    backend.register_domain(Box::new(CpuDomain));
    backend.register_domain(Box::new(SystemDomain));
    backend.register_domain(Box::new(PowerProfileDomain));
    backend.register_domain(Box::new(TlpDomain::default()));
    backend.register_domain(Box::new(PowerSupplyEventsDomain));
    backend.register_domain(Box::new(GreeterVolumeDomain {
        inner: VolumeDomain,
        allow_sink: volume_available(is_lock),
    }));
    backend.register_domain(Box::new(GreeterFsDomain { inner: FsDomain }));
    backend
}

/// Error from one applets socket request.
#[derive(Debug, thiserror::Error)]
pub enum StripSocketError {
    #[error("applets socket io failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("applets socket frame failed: {0}")]
    Frame(String),
    #[error("applets socket answered {0}")]
    Protocol(String),
}

/// Client that sends one Hello and one Request over the applets socket.
pub struct SessionSocketClient {
    path: PathBuf,
    timeout: Duration,
    next_id: u64,
}

impl SessionSocketClient {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            timeout: Duration::from_secs(2),
            next_id: 0,
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn id(&mut self) -> String {
        self.next_id += 1;
        self.next_id.to_string()
    }

    /// Call one domain member over the applets socket.
    pub fn request(
        &mut self,
        domain: &str,
        member: &str,
        args: &[Value],
    ) -> Result<AppletEnvelope, StripSocketError> {
        let mut stream = UnixStream::connect(&self.path)?;
        stream.set_read_timeout(Some(self.timeout))?;
        stream.set_write_timeout(Some(self.timeout))?;
        let mut reader = stream.try_clone()?;
        let hello_id = self.id();
        let hello = ClientFrame::Hello {
            id: hello_id,
            proto: APPLETS_SOCKET_PROTO,
        };
        write_frame(&mut stream, &hello, tinshell_ipc::MAX_FRAME_BYTES)
            .map_err(|error| StripSocketError::Frame(error.to_string()))?;
        let hello_reply: ServerFrame = read_frame(&mut reader, tinshell_ipc::MAX_FRAME_BYTES)
            .map_err(|error| StripSocketError::Frame(error.to_string()))?;
        match hello_reply {
            ServerFrame::Hello { proto, .. } if proto == APPLETS_SOCKET_PROTO => {}
            ServerFrame::Hello { proto, .. } => {
                return Err(StripSocketError::Protocol(format!(
                    "unsupported applets protocol {proto}"
                )));
            }
            ServerFrame::Reply { .. } => {
                return Err(StripSocketError::Protocol(
                    "expected hello reply".to_string(),
                ));
            }
        }
        let request_id = self.id();
        let request = ClientFrame::Request {
            id: request_id.clone(),
            domain: domain.to_string(),
            member: member.to_string(),
            args: args.to_vec(),
        };
        write_frame(&mut stream, &request, tinshell_ipc::MAX_FRAME_BYTES)
            .map_err(|error| StripSocketError::Frame(error.to_string()))?;
        let reply: ServerFrame = read_frame(&mut reader, tinshell_ipc::MAX_FRAME_BYTES)
            .map_err(|error| StripSocketError::Frame(error.to_string()))?;
        match reply {
            ServerFrame::Reply { id, envelope } if id == request_id => Ok(envelope),
            ServerFrame::Reply { id, .. } => Err(StripSocketError::Protocol(format!(
                "reply id {id} did not match {request_id}"
            ))),
            ServerFrame::Hello { .. } => Err(StripSocketError::Protocol(
                "expected request reply".to_string(),
            )),
        }
    }
}

/// Probe for the session media state through the applets socket.
pub fn probe_session_media(
    client: &mut SessionSocketClient,
) -> Result<AppletEnvelope, StripSocketError> {
    client.request("mpris", "mprisState", &[])
}

#[cfg(test)]
#[path = "strip_tests.rs"]
mod tests;
