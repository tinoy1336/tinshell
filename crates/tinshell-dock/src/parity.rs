//! Deterministic captures of the dock and applet scenarios in the pixel
//! harness manifest.

use cairo::{Context, FontSlant, FontWeight};
use tinshell_draw::{Canvas, OverlapRing, Paint};
use tinshell_ui::{HeadlessSurface, RenderTarget, UiError};

use crate::clock::{ClockState, DialTime, draw_caret_glyph, draw_clock_face};
use crate::config::{ConfigColour, DockConfig};
use crate::layout::{Axis, DockGeometry, RowAlign, dock_geometry};
use crate::render::draw_pill_backdrop;

const SCALE: f64 = 2.0;
const ICON: f64 = 34.0;
const PILL: f64 = 140.0;
const SPACING: f64 = 6.0;
const APP_ORDER: [&str; 12] = [
    "performance",
    "battery",
    "media",
    "volume",
    "brightness",
    "screengrab",
    "wifi",
    "bluetooth",
    "workspaces",
    "keyboard",
    "lockSession",
    "power",
];

/// Every captured dock-pill scenario rendered by this module.
pub const SCENARIOS: [&str; 222] = [
    "applet-battery-hover",
    "applet-battery-panel-open",
    "applet-battery-pressed",
    "applet-battery-resting",
    "applet-battery-variant-0",
    "applet-battery-variant-1",
    "applet-battery-variant-2",
    "applet-battery-variant-3",
    "applet-battery-variant-4",
    "applet-battery-variant-5",
    "applet-battery-variant-7",
    "applet-battery-variant-8",
    "applet-bluetooth-bluetoothConnected-2",
    "applet-bluetooth-bluetoothDisabled-0",
    "applet-bluetooth-bluetoothIdle-1",
    "applet-bluetooth-hover",
    "applet-bluetooth-panel-open",
    "applet-bluetooth-pressed",
    "applet-bluetooth-resting",
    "applet-brightness-hover",
    "applet-brightness-panel-open",
    "applet-brightness-pressed",
    "applet-brightness-resting",
    "applet-brightness-variant-0",
    "applet-brightness-variant-1",
    "applet-brightness-variant-2",
    "applet-brightness-variant-3",
    "applet-brightness-variant-4",
    "applet-brightness-variant-5",
    "applet-keyboard-hover",
    "applet-keyboard-hover-4",
    "applet-keyboard-off-0",
    "applet-keyboard-on-1",
    "applet-keyboard-panel-open",
    "applet-keyboard-pressed",
    "applet-keyboard-resting",
    "applet-lockSession-hover",
    "applet-lockSession-hover-1",
    "applet-lockSession-panel-open",
    "applet-lockSession-pressed",
    "applet-lockSession-pressed-2",
    "applet-lockSession-resting",
    "applet-lockSession-resting-0",
    "applet-media-hover",
    "applet-media-panel-open",
    "applet-media-pressed",
    "applet-media-resting",
    "applet-media-variant-0",
    "applet-media-variant-1",
    "applet-media-variant-2",
    "applet-media-variant-3",
    "applet-media-variant-4",
    "applet-media-variant-5",
    "applet-media-variant-8",
    "applet-performance-cpu-0",
    "applet-performance-cpu-1",
    "applet-performance-cpu-2",
    "applet-performance-hover",
    "applet-performance-panel-open",
    "applet-performance-pressed",
    "applet-performance-profile-6",
    "applet-performance-profile-7",
    "applet-performance-profile-8",
    "applet-performance-profile-9",
    "applet-performance-ram-3",
    "applet-performance-readout-10",
    "applet-performance-resting",
    "applet-performance-temperature-4",
    "applet-performance-temperature-5",
    "applet-power-hover",
    "applet-power-hover-1",
    "applet-power-menu-open-4",
    "applet-power-panel-open",
    "applet-power-pressed",
    "applet-power-resting",
    "applet-power-resting-0",
    "applet-screengrab-hover",
    "applet-screengrab-hover-1",
    "applet-screengrab-idle-0",
    "applet-screengrab-panel-open",
    "applet-screengrab-pressed",
    "applet-screengrab-recording-5",
    "applet-screengrab-recording-6",
    "applet-screengrab-recording-7",
    "applet-screengrab-resting",
    "applet-volume-hover",
    "applet-volume-panel-open",
    "applet-volume-pressed",
    "applet-volume-resting",
    "applet-volume-variant-0",
    "applet-volume-variant-1",
    "applet-volume-variant-2",
    "applet-volume-variant-3",
    "applet-volume-variant-4",
    "applet-volume-variant-5",
    "applet-volume-variant-6",
    "applet-volume-variant-7",
    "applet-volume-variant-8",
    "applet-volume-variant-9",
    "applet-wifi-hover",
    "applet-wifi-panel-open",
    "applet-wifi-pressed",
    "applet-wifi-resting",
    "applet-wifi-wifiConnectedFair-6",
    "applet-wifi-wifiConnectedGood-7",
    "applet-wifi-wifiConnectedStrong-8",
    "applet-wifi-wifiConnectedWeak-5",
    "applet-wifi-wifiDisabled-0",
    "applet-wifi-wifiNoInternetFair-10",
    "applet-wifi-wifiNoInternetGood-11",
    "applet-wifi-wifiNoInternetStrong-12",
    "applet-wifi-wifiNoInternetWeak-9",
    "applet-wifi-wifiScanningFair-2",
    "applet-wifi-wifiScanningGood-3",
    "applet-wifi-wifiScanningStrong-4",
    "applet-wifi-wifiScanningWeak-1",
    "applet-workspaces-1-0",
    "applet-workspaces-10-9",
    "applet-workspaces-11-10",
    "applet-workspaces-2-1",
    "applet-workspaces-3-2",
    "applet-workspaces-4-3",
    "applet-workspaces-5-4",
    "applet-workspaces-6-5",
    "applet-workspaces-7-6",
    "applet-workspaces-8-7",
    "applet-workspaces-9-8",
    "applet-workspaces-hover",
    "applet-workspaces-panel-open",
    "applet-workspaces-pressed",
    "applet-workspaces-resting",
    "applet-workspaces-variant-11",
    "dock-clock-analogue-stacked",
    "dock-clock-clean-stacked",
    "dock-clock-digital-one-line",
    "dock-clock-digital-stacked",
    "dock-clock-overflow-auto",
    "dock-clock-overflow-hide",
    "dock-clock-transient-battery",
    "dock-clock-transient-brightness",
    "dock-clock-transient-volume",
    "dock-clock-overflow-show",
    "dock-move-handle-collapsed",
    "dock-move-idle",
    "dock-move-snapped-resting",
    "dock-overflow-auto-expanded",
    "dock-overflow-hide-expanded",
    "dock-overflow-show-expanded",
    "dock-pill-bottom-left-closed",
    "dock-pill-bottom-left-overflow-revealed",
    "dock-pill-bottom-middle-closed",
    "dock-pill-bottom-middle-overflow-revealed",
    "dock-pill-bottom-right-closed",
    "dock-pill-bottom-right-overflow-revealed",
    "dock-pill-default",
    "dock-pill-left-bottom-closed",
    "dock-pill-left-bottom-overflow-revealed",
    "dock-pill-left-middle-closed",
    "dock-pill-left-middle-overflow-revealed",
    "dock-pill-left-top-closed",
    "dock-pill-left-top-overflow-revealed",
    "dock-pill-right-bottom-closed",
    "dock-pill-right-bottom-overflow-revealed",
    "dock-pill-right-middle-closed",
    "dock-pill-right-middle-overflow-revealed",
    "dock-pill-right-top-closed",
    "dock-pill-right-top-overflow-revealed",
    "dock-pill-top-left-closed",
    "dock-pill-top-left-overflow-revealed",
    "dock-pill-top-middle-closed",
    "dock-pill-top-middle-overflow-revealed",
    "dock-pill-top-right-closed",
    "dock-pill-top-right-overflow-revealed",
    "slice-clock-active",
    "slice-clock-analogue-stacked",
    "slice-clock-clean-stacked",
    "slice-clock-digital-one-line",
    "slice-clock-digital-stacked",
    "slice-clock-hover",
    "slice-clock-transient-volume",
    "applet-battery-panel-closing",
    "applet-battery-panel-opening",
    "applet-bluetooth-panel-closing",
    "applet-bluetooth-panel-opening",
    "applet-brightness-panel-closing",
    "applet-brightness-panel-opening",
    "applet-keyboard-panel-closing",
    "applet-keyboard-panel-opening",
    "applet-lockSession-panel-closing",
    "applet-lockSession-panel-opening",
    "applet-media-panel-closing",
    "applet-media-panel-opening",
    "applet-performance-panel-closing",
    "applet-performance-panel-opening",
    "applet-power-panel-closing",
    "applet-power-panel-opening",
    "applet-screengrab-panel-closing",
    "applet-screengrab-panel-opening",
    "applet-volume-panel-closing",
    "applet-volume-panel-opening",
    "applet-wifi-panel-closing",
    "applet-wifi-panel-opening",
    "applet-workspaces-panel-closing",
    "applet-workspaces-panel-opening",
    "dock-overflow-auto-collapsed-t0ms",
    "dock-overflow-auto-collapsed-t150ms",
    "dock-overflow-auto-collapsed-t300ms",
    "dock-overflow-hide-collapsed-t0ms",
    "dock-overflow-hide-collapsed-t150ms",
    "dock-overflow-hide-collapsed-t300ms",
    "dock-overflow-reveal-f0-t0ms",
    "dock-overflow-reveal-f6-t100ms",
    "dock-overflow-reveal-f12-t200ms",
    "dock-overflow-reveal-f18-t300ms",
    "dock-panel-close-f0-t0ms",
    "dock-panel-close-f9-t150ms",
    "dock-panel-close-f18-t300ms",
    "dock-panel-open-f0-t0ms",
    "dock-panel-open-f14-t225ms",
    "dock-panel-open-f18-t300ms",
    "dock-panel-open-f4-t75ms",
    "dock-panel-open-f9-t150ms",
];

/// Render one captured dock scenario at scale 2.
pub fn render_scenario(id: &str) -> Option<Result<Vec<u8>, UiError>> {
    let config = DockConfig::default();
    if id == "dock-pill-default" {
        return Some(render_dock_pill_default(&config));
    }
    if id == "dock-clock-analogue-stacked" {
        let mut config = config.clone();
        config.appearance.clock.mode = crate::config::ClockMode::Analogue;
        return Some(render_position(&config, "bottom-middle", false));
    }
    if id == "dock-clock-clean-stacked" {
        let mut config = config.clone();
        config.appearance.clock.mode = crate::config::ClockMode::Clean;
        return Some(render_position(&config, "bottom-middle", false));
    }
    if id == "dock-clock-digital-one-line" {
        let mut config = config.clone();
        config.appearance.clock.digital_layout = crate::config::ClockLayout::OneLine;
        return Some(render_position(&config, "bottom-middle", false));
    }
    if id == "dock-clock-digital-stacked" || id == "dock-clock-overflow-auto" {
        return Some(render_position(&config, "bottom-middle", false));
    }
    if id == "dock-clock-overflow-show" {
        return Some(render_show_expanded(&config));
    }
    if let Some(kind) = id.strip_prefix("dock-clock-transient-") {
        return Some(render_clock_transient(&config, kind));
    }
    if id == "dock-clock-overflow-hide" {
        let geometry = dock_geometry("bottom-middle", &config.layout);
        let entries = vec![entry("overflow", 0.0, AppletState::new("overflow"))];
        return Some(render_frame(
            &config,
            &geometry,
            ICON,
            PILL,
            (0.0, ICON),
            &entries,
            None,
            Some(OverflowVisual::NotchClock),
        ));
    }
    if let Some(rest) = id.strip_prefix("slice-clock-") {
        return Some(render_slice_clock(&config, rest));
    }
    if let Some(rest) = id.strip_prefix("dock-panel-") {
        return Some(render_dock_panel(&config, rest));
    }
    if let Some(rest) = id.strip_prefix("dock-overflow-reveal-") {
        return Some(render_overflow_reveal(&config, rest));
    }
    if id.starts_with("dock-overflow-auto-collapsed-")
        || id.starts_with("dock-overflow-hide-collapsed-")
    {
        return Some(render_overflow_collapse(&config, id));
    }
    if let Some(rest) = id.strip_prefix("applet-") {
        return Some(render_applet_scenario(&config, rest));
    }
    match id {
        "dock-overflow-auto-expanded" | "dock-pill-bottom-middle-overflow-revealed" => {
            return Some(render_position(&config, "bottom-middle", true));
        }
        "dock-overflow-show-expanded" => {
            return Some(render_show_expanded(&config));
        }
        "dock-overflow-hide-expanded" => return Some(render_hide_expanded(&config)),
        "dock-move-idle" | "dock-move-handle-collapsed" => {
            return Some(render_move_collapsed(&config));
        }
        "dock-move-snapped-resting" => return Some(render_move_snapped(&config)),
        _ => {}
    }
    if let Some(rest) = id.strip_prefix("dock-pill-") {
        if let Some(position) = rest.strip_suffix("-closed") {
            return Some(render_position(&config, position, false));
        }
        if let Some(position) = rest.strip_suffix("-overflow-revealed") {
            return Some(render_position(&config, position, true));
        }
    }
    None
}

fn paint_of(colour: ConfigColour) -> Paint {
    Paint::new(colour.rgb[0], colour.rgb[1], colour.rgb[2], colour.alpha)
}

fn set_paint(cr: &Context, paint: Paint) {
    cr.set_source_rgba(paint.r, paint.g, paint.b, paint.a);
}

fn draw_disc(cr: &Context, cx: f64, cy: f64, radius: f64, colour: Paint) {
    set_paint(cr, colour);
    cr.new_path();
    cr.arc(cx, cy, radius, 0.0, std::f64::consts::TAU);
    let _ = cr.fill();
}

#[allow(clippy::too_many_arguments)]
fn draw_rings(
    cr: &Context,
    cx: f64,
    cy: f64,
    radius: f64,
    thickness: f64,
    rings: &[(f64, f64, Paint)],
    ring_fill: f64,
    cap_round: bool,
) {
    let rf = ring_fill.clamp(0.0, 1.0);
    if rf < 0.001 {
        return;
    }
    cr.set_line_width(thickness);
    cr.set_line_cap(if cap_round {
        cairo::LineCap::Round
    } else {
        cairo::LineCap::Butt
    });
    for (start, end, colour) in rings {
        let s = start.clamp(0.0, 100.0);
        let e = end.clamp(s, 100.0);
        if e <= s {
            continue;
        }
        let a1 = -std::f64::consts::FRAC_PI_2 + std::f64::consts::TAU * s / 100.0 * rf;
        let a2 = -std::f64::consts::FRAC_PI_2 + std::f64::consts::TAU * e / 100.0 * rf;
        set_paint(cr, *colour);
        cr.new_path();
        cr.arc(cx, cy, radius, a1, a2);
        let _ = cr.stroke();
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_glyph(
    cr: &Context,
    config: &DockConfig,
    cx: f64,
    cy: f64,
    text: &str,
    font_size: f64,
    colour: Paint,
    family: &str,
    shadow_alpha: f64,
    bold: bool,
) {
    cr.select_font_face(
        family,
        FontSlant::Normal,
        if bold {
            FontWeight::Bold
        } else {
            FontWeight::Normal
        },
    );
    cr.set_font_size(font_size);
    let ext = cr.text_extents(text).unwrap();
    let tx = cx - ext.width() / 2.0 - ext.x_bearing();
    let ty = cy - ext.height() / 2.0 - ext.y_bearing();
    if shadow_alpha > 0.0 {
        let sh = config.appearance.text_shadow;
        cr.set_source_rgba(sh.rgb[0], sh.rgb[1], sh.rgb[2], shadow_alpha);
        cr.move_to(tx + sh.offset, ty + sh.offset);
        let _ = cr.show_text(text);
    }
    set_paint(cr, colour);
    cr.move_to(tx, ty);
    let _ = cr.show_text(text);
}

#[derive(Debug, Clone)]
struct AppletState {
    name: String,
    volume: f64,
    muted: bool,
    kind: String,
    volume_available: bool,
    brightness: f64,
    workspace: u32,
    inhibit: bool,
    cpu: f64,
    ram: f64,
    temp: Option<f64>,
    gpu_colour: String,
    percentage: f64,
    status: String,
    wattage: Option<f64>,
    cap: f64,
    counter: Option<String>,
    playback: String,
    player: String,
    progress: f64,
    wifi_icon: String,
    wifi_rate: String,
    bluetooth_icon: String,
    recording: bool,
    blink: f64,
    ring_fill: f64,
}

impl AppletState {
    fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            volume: 72.0,
            muted: false,
            kind: "speaker".to_string(),
            volume_available: true,
            brightness: 60.0,
            workspace: 3,
            inhibit: false,
            cpu: 35.0,
            ram: 60.0,
            temp: Some(52.0),
            gpu_colour: "none".to_string(),
            percentage: 60.0,
            status: "Discharging".to_string(),
            wattage: Some(8.0),
            cap: 80.0,
            counter: None,
            playback: "Paused".to_string(),
            player: "fixture".to_string(),
            progress: 0.25,
            wifi_icon: String::new(),
            wifi_rate: String::new(),
            bluetooth_icon: String::new(),
            recording: false,
            blink: 0.0,
            ring_fill: 1.0,
        }
    }
}

fn applet_ring_colour(config: &DockConfig, name: &str, state: &AppletState) -> Paint {
    match name {
        "volume" => config
            .appearance
            .ring_colours
            .volume_by_type
            .get(&state.kind)
            .copied()
            .map(paint_of)
            .unwrap_or_else(|| paint_of(config.appearance.ring_colours.volume)),
        "brightness" => paint_of(config.appearance.ring_colours.brightness),
        _ => paint_of(config.appearance.unfilled),
    }
}

fn volume_glyph<'a>(config: &'a DockConfig, state: &AppletState) -> &'a str {
    let icons = &config.appearance.icons;
    if state.muted {
        return &icons.volume_muted;
    }
    if state.volume == 0.0 {
        return &icons.volume_silent;
    }
    if state.volume < config.appearance.thresholds.volume_high {
        return &icons.volume_low;
    }
    &icons.volume_high
}

fn effective_disc_alpha(config: &DockConfig) -> f64 {
    config.effective_disc_alpha()
}

fn track_paint(config: &DockConfig) -> Paint {
    config.backdrop_lift()
}

#[allow(clippy::too_many_arguments)]
fn draw_performance(
    canvas: &Canvas,
    config: &DockConfig,
    state: &AppletState,
    cx: f64,
    cy: f64,
    w: f64,
    h: f64,
    ring_fill: f64,
    skip_disc: bool,
) {
    let cr = canvas.context();
    let rf = ring_fill.clamp(0.0, 1.0);
    let size = w.min(h);
    if !skip_disc {
        draw_disc(cr, cx, cy, size / 2.0, config.disc_paint());
    }
    if rf > 0.001 {
        let thickness = config.appearance.ring_thickness;
        let radius = (size - thickness) / 2.0;
        let cpu_pct = state.cpu;
        let ram_pct = state.ram;
        let ring = &config.appearance.ring_colours.cpu;
        let cpu_colour = if cpu_pct > config.appearance.thresholds.cpu_high {
            ring.get("high")
        } else if cpu_pct > config.appearance.thresholds.cpu_mid {
            ring.get("mid")
        } else {
            ring.get("low")
        }
        .copied()
        .map(paint_of)
        .unwrap_or(Paint::new(0.3, 0.8, 0.95, 1.0));
        let ram_colour = paint_of(config.appearance.ring_colours.ram);
        let rings = [
            OverlapRing {
                value: cpu_pct,
                colour: cpu_colour,
                radius_offset: 0.0,
                thickness: None,
            },
            OverlapRing {
                value: ram_pct,
                colour: ram_colour,
                radius_offset: 0.0,
                thickness: None,
            },
        ];
        canvas.draw_overlap_rings(
            cx,
            cy,
            radius,
            thickness,
            &rings,
            rf,
            -std::f64::consts::FRAC_PI_2,
        );
    }
    draw_performance_temp(canvas, config, state, cx, cy, rf);
}

fn draw_performance_temp(
    canvas: &Canvas,
    config: &DockConfig,
    state: &AppletState,
    cx: f64,
    cy: f64,
    alpha: f64,
) {
    if alpha < 0.001 {
        return;
    }
    let cr = canvas.context();
    let sh = config.appearance.text_shadow;
    let colour = config
        .appearance
        .performance_temp_colours
        .get(&state.gpu_colour)
        .copied()
        .map(paint_of)
        .unwrap_or(Paint::new(0.95, 0.95, 0.95, 0.9));
    let a = colour.a * alpha;
    let num = match state.temp {
        Some(value) => format!("{}", value.round()),
        None => "0".to_string(),
    };
    let num = num.as_str();
    let deg = "°";
    cr.select_font_face(&config.fonts.family, FontSlant::Normal, FontWeight::Normal);
    cr.set_font_size(config.fonts.label_size);
    let num_ext = cr.text_extents(num).unwrap();
    let num_x = cx - num_ext.width() / 2.0 - num_ext.x_bearing() - 1.0;
    let num_y = cy - num_ext.height() / 2.0 - num_ext.y_bearing();

    cr.set_source_rgba(sh.rgb[0], sh.rgb[1], sh.rgb[2], a * sh.alpha);
    cr.move_to(num_x + sh.offset, num_y + sh.offset);
    let _ = cr.show_text(num);
    cr.set_source_rgba(colour.r, colour.g, colour.b, a);
    cr.move_to(num_x, num_y);
    let _ = cr.show_text(num);

    cr.set_font_size(config.fonts.degree_size);
    cr.set_source_rgba(sh.rgb[0], sh.rgb[1], sh.rgb[2], a * sh.alpha);
    cr.move_to(num_x + num_ext.width() + 1.0, num_y + 1.0 - 2.0);
    let _ = cr.show_text(deg);
    cr.set_source_rgba(colour.r, colour.g, colour.b, a);
    cr.move_to(num_x + num_ext.width(), num_y - 2.0);
    let _ = cr.show_text(deg);
}

fn battery_colour_for(config: &DockConfig, percentage: f64, status: &str) -> ConfigColour {
    let colours = &config.appearance.ring_colours.battery;
    let charging = colours.get("charging").copied().unwrap_or(ConfigColour {
        rgb: [0.3, 0.6, 0.95],
        alpha: 0.9,
    });
    if status == "Charging" {
        return charging;
    }
    let pct = percentage.clamp(0.0, 100.0);
    let level = if pct <= config.appearance.thresholds.battery_low {
        colours.get("low")
    } else if pct <= config.appearance.thresholds.battery_warn {
        colours.get("warn")
    } else {
        colours.get("ok")
    }
    .copied()
    .unwrap_or(ConfigColour {
        rgb: [0.2, 0.8, 0.2],
        alpha: 0.9,
    });
    if matches!(status, "Full" | "Not charging") {
        colours.get("plugged").copied().unwrap_or(level)
    } else {
        level
    }
}

fn battery_bands(
    config: &DockConfig,
    percentage: f64,
    status: &str,
    cap: Option<f64>,
) -> Vec<(f64, f64, ConfigColour)> {
    let pct = percentage.clamp(0.0, 100.0);
    let level_band = |end: f64| (0.0, end, battery_colour_for(config, end, status));
    let Some(cap) = cap else {
        return vec![level_band(pct)];
    };
    let cap_pct = cap.clamp(0.0, 100.0);
    if cap_pct > pct {
        let mut bands = vec![level_band(pct)];
        if let Some(cap_colour) = config.appearance.ring_colours.battery.get("cap").copied() {
            bands.push((pct, cap_pct, cap_colour));
        }
        return bands;
    }
    if pct > cap_pct {
        let charging = config
            .appearance
            .ring_colours
            .battery
            .get("charging")
            .copied()
            .unwrap_or(ConfigColour {
                rgb: [0.3, 0.6, 0.95],
                alpha: 0.9,
            });
        return vec![level_band(cap_pct), (cap_pct, pct, charging)];
    }
    vec![level_band(pct)]
}

#[allow(clippy::too_many_arguments)]
fn draw_battery(
    canvas: &Canvas,
    config: &DockConfig,
    state: &AppletState,
    cx: f64,
    cy: f64,
    ring_fill: f64,
    skip_disc: bool,
    text_value: f64,
) {
    let cr = canvas.context();
    let size = ICON;
    let thickness = config.appearance.ring_thickness;
    let radius = (size - thickness) / 2.0;
    let rf = ring_fill.clamp(0.0, 1.0);
    let overlay_alpha = rf;
    let pct_alpha = 1.0 - rf;
    if !skip_disc {
        draw_disc(cr, cx, cy, size / 2.0, config.disc_paint());
    }
    if overlay_alpha > 0.001 {
        let cap = state.cap.clamp(0.0, 100.0);
        let bands = battery_bands(config, state.percentage, &state.status, Some(cap));
        let level = bands[0];
        let reserved: Vec<(f64, f64, Paint)> = bands[1..]
            .iter()
            .map(|band| (band.0, band.1, paint_of(band.2)))
            .collect();
        draw_rings(cr, cx, cy, radius, thickness, &reserved, ring_fill, true);
        draw_rings(
            cr,
            cx,
            cy,
            radius,
            thickness,
            &[(level.0, level.1, paint_of(level.2))],
            ring_fill,
            true,
        );
        let colour = config
            .appearance
            .battery_watt_colours
            .get("none")
            .copied()
            .map(paint_of)
            .unwrap_or(Paint::new(0.95, 0.95, 0.95, 1.0));
        let glyph_colour = Paint::new(colour.r, colour.g, colour.b, 0.9 * overlay_alpha);
        let shadow_alpha = config.appearance.text_shadow.alpha * overlay_alpha;
        let (glyph, size) = if let Some(counter) = state.counter.as_deref() {
            (counter.to_string(), config.fonts.label_size)
        } else {
            match state.wattage {
                Some(0.0) => (
                    config.appearance.icons.battery_idle.clone(),
                    config.fonts.icon_size,
                ),
                Some(watts) => (format!("{}W", watts.round()), config.fonts.label_size),
                None => ("--W".to_string(), config.fonts.label_size),
            }
        };
        draw_glyph(
            cr,
            config,
            cx,
            cy,
            &glyph,
            size,
            glyph_colour,
            &config.fonts.family,
            shadow_alpha,
            false,
        );
    }
    if pct_alpha > 0.001 {
        let pt = config.appearance.pct_text_colour;
        let text = format!("{}", text_value.round());
        draw_glyph(
            cr,
            config,
            cx,
            cy,
            &text,
            config.fonts.label_size,
            Paint::new(pt.rgb[0], pt.rgb[1], pt.rgb[2], pt.alpha * 0.95 * pct_alpha),
            &config.fonts.family,
            0.0,
            false,
        );
    }
}

fn draw_volume(
    canvas: &Canvas,
    config: &DockConfig,
    state: &AppletState,
    cx: f64,
    cy: f64,
    ring_fill: f64,
    skip_disc: bool,
) {
    let cr = canvas.context();
    let size = ICON;
    if !state.volume_available {
        let dd = config.appearance.disabled_disc;
        let dg = config.appearance.disabled_glyph;
        let alpha = (dd.alpha - config.appearance.backdrop.alpha).clamp(0.0, 1.0);
        draw_disc(
            cr,
            cx,
            cy,
            size / 2.0,
            Paint::new(dd.rgb[0], dd.rgb[1], dd.rgb[2], alpha),
        );
        draw_glyph(
            cr,
            config,
            cx,
            cy,
            &config.appearance.icons.volume_silent,
            config.fonts.icon_size,
            Paint::new(dg.rgb[0], dg.rgb[1], dg.rgb[2], dg.alpha),
            &config.fonts.family,
            0.31,
            false,
        );
        return;
    }
    let thickness = config.appearance.ring_thickness;
    let radius = (size - thickness) / 2.0;
    if !skip_disc {
        draw_disc(cr, cx, cy, size / 2.0, config.disc_paint());
    }
    if state.volume > 0.0 && !state.muted {
        let colour = applet_ring_colour(config, "volume", state);
        draw_rings(
            cr,
            cx,
            cy,
            radius,
            thickness,
            &[(0.0, state.volume, colour)],
            ring_fill,
            true,
        );
    }
    let rf = ring_fill.clamp(0.0, 1.0);
    if rf > 0.001 {
        let glyph = volume_glyph(config, state);
        draw_glyph(
            cr,
            config,
            cx,
            cy,
            glyph,
            config.fonts.icon_size,
            Paint::new(0.9, 0.9, 0.9, rf),
            &config.fonts.family,
            config.appearance.text_shadow.alpha * rf,
            false,
        );
    }
    if 1.0 - rf > 0.001 {
        let pt = config.appearance.pct_text_colour;
        let text = format!("{}", state.volume.round());
        draw_glyph(
            cr,
            config,
            cx,
            cy,
            &text,
            config.fonts.label_size,
            Paint::new(pt.rgb[0], pt.rgb[1], pt.rgb[2], pt.alpha * (1.0 - rf)),
            &config.fonts.family,
            0.0,
            false,
        );
    }
}

fn draw_brightness(
    canvas: &Canvas,
    config: &DockConfig,
    state: &AppletState,
    cx: f64,
    cy: f64,
    ring_fill: f64,
    skip_disc: bool,
) {
    let cr = canvas.context();
    let size = ICON;
    let thickness = config.appearance.ring_thickness;
    let radius = (size - thickness) / 2.0;
    if !skip_disc {
        draw_disc(cr, cx, cy, size / 2.0, config.disc_paint());
    }
    if state.brightness > 0.0 {
        let colour = paint_of(config.appearance.ring_colours.brightness);
        draw_rings(
            cr,
            cx,
            cy,
            radius,
            thickness,
            &[(0.0, state.brightness, colour)],
            ring_fill,
            true,
        );
    }
    let rf = ring_fill.clamp(0.0, 1.0);
    if rf > 0.001 {
        let glyph = &config.appearance.icons.brightness;
        draw_glyph(
            cr,
            config,
            cx,
            cy,
            glyph,
            config.fonts.icon_size,
            Paint::new(0.9, 0.9, 0.9, rf),
            &config.fonts.family,
            config.appearance.text_shadow.alpha * rf,
            false,
        );
    }
    if 1.0 - rf > 0.001 {
        let pt = config.appearance.pct_text_colour;
        let text = format!("{}", state.brightness.round());
        draw_glyph(
            cr,
            config,
            cx,
            cy,
            &text,
            config.fonts.label_size,
            Paint::new(pt.rgb[0], pt.rgb[1], pt.rgb[2], pt.alpha * (1.0 - rf)),
            &config.fonts.family,
            0.0,
            false,
        );
    }
}

fn draw_workspaces(
    canvas: &Canvas,
    config: &DockConfig,
    state: &AppletState,
    cx: f64,
    cy: f64,
    text_value: Option<f64>,
    skip_disc: bool,
) {
    let cr = canvas.context();
    if !skip_disc {
        draw_disc(cr, cx, cy, ICON / 2.0, config.disc_paint());
    }
    let value = text_value.unwrap_or((state.workspace as f64 - 1.0) * 10.0);
    let ws = (1.0 + (value / 10.0).round()).clamp(1.0, 11.0) as u32;
    let text = ws.to_string();
    let sh = config.appearance.text_shadow;
    let gc = config.appearance.glyph_colour;
    draw_glyph(
        cr,
        config,
        cx,
        cy,
        &text,
        config.fonts.label_size,
        paint_of(gc),
        &config.fonts.family,
        sh.alpha,
        false,
    );
}

fn draw_media(
    canvas: &Canvas,
    config: &DockConfig,
    state: &AppletState,
    cx: f64,
    cy: f64,
    ring_fill: f64,
    skip_disc: bool,
) {
    let cr = canvas.context();
    let size = ICON;
    let rf = ring_fill.clamp(0.0, 1.0);
    if !skip_disc {
        draw_disc(cr, cx, cy, size / 2.0, config.disc_paint());
    }
    if rf > 0.001 {
        let progress = state.progress;
        if progress > 0.001 {
            let mc = config
                .appearance
                .ring_colours
                .media_by_player
                .get(&state.player)
                .or_else(|| {
                    config
                        .appearance
                        .ring_colours
                        .media_by_player
                        .get("fixture")
                })
                .copied()
                .map(paint_of)
                .unwrap_or_else(|| paint_of(config.appearance.ring_colours.media));
            let radius = (size - config.appearance.ring_thickness) / 2.0;
            draw_rings(
                cr,
                cx,
                cy,
                radius,
                config.appearance.ring_thickness,
                &[(0.0, progress * 100.0, mc)],
                rf,
                true,
            );
        }
    }
    let playing = state.playback == "Playing";
    let glyph = if playing {
        &config.appearance.icons.media_paused
    } else {
        &config.appearance.icons.media_playing
    };
    draw_glyph(
        cr,
        config,
        cx,
        cy,
        glyph,
        config.fonts.icon_size,
        Paint::new(0.9, 0.9, 0.9, rf),
        &config.fonts.family,
        config.appearance.text_shadow.alpha * rf,
        false,
    );
}

#[allow(clippy::too_many_arguments)]
fn wifi_glyph<'a>(config: &'a DockConfig, state: &AppletState) -> &'a str {
    let icons = &config.appearance.icons;
    match state.wifi_icon.as_str() {
        "wifiDisabled" => &icons.wifi_disabled,
        "wifiScanningWeak" => &icons.wifi_scanning_weak,
        "wifiScanningFair" => &icons.wifi_scanning_fair,
        "wifiScanningGood" => &icons.wifi_scanning_good,
        "wifiScanningStrong" => &icons.wifi_scanning_strong,
        "wifiConnectedWeak" => &icons.wifi_connected_weak,
        "wifiConnectedFair" => &icons.wifi_connected_fair,
        "wifiConnectedGood" => &icons.wifi_connected_good,
        "wifiConnectedStrong" => &icons.wifi_connected_strong,
        "wifiNoInternetWeak" => &icons.wifi_no_internet_weak,
        "wifiNoInternetFair" => &icons.wifi_no_internet_fair,
        "wifiNoInternetGood" => &icons.wifi_no_internet_good,
        "wifiNoInternetStrong" => &icons.wifi_no_internet_strong,
        _ => &icons.wifi_connected_strong,
    }
}

fn draw_wifi(
    canvas: &Canvas,
    config: &DockConfig,
    state: &AppletState,
    cx: f64,
    cy: f64,
    ring_fill: f64,
    skip_disc: bool,
) {
    let cr = canvas.context();
    let size = ICON;
    let thickness = config.appearance.ring_thickness;
    let radius = (size - thickness) / 2.0;
    let rf = ring_fill.clamp(0.0, 1.0);
    if !skip_disc {
        draw_disc(cr, cx, cy, size / 2.0, config.disc_paint());
    }
    if rf > 0.001 {
        let (down_value, up_value) = match state.wifi_rate.as_str() {
            "down" => (60.0, 10.0),
            "up" => (10.0, 60.0),
            _ => (20.0, 10.0),
        };
        let down = config
            .appearance
            .ring_colours
            .wifi_rate
            .get("down")
            .copied()
            .map(paint_of)
            .unwrap_or(Paint::new(0.5, 0.5, 0.5, 1.0));
        let up = config
            .appearance
            .ring_colours
            .wifi_rate
            .get("up")
            .copied()
            .map(paint_of)
            .unwrap_or(Paint::new(0.5, 0.5, 0.5, 1.0));
        let rings = [
            OverlapRing {
                value: down_value,
                colour: down,
                radius_offset: 0.0,
                thickness: None,
            },
            OverlapRing {
                value: up_value,
                colour: up,
                radius_offset: 0.0,
                thickness: None,
            },
        ];
        canvas.draw_overlap_rings(
            cx,
            cy,
            radius,
            thickness,
            &rings,
            rf,
            -std::f64::consts::FRAC_PI_2,
        );
    }
    let gc = config.appearance.glyph_colour;
    let glyph = wifi_glyph(config, state);
    draw_glyph(
        cr,
        config,
        cx,
        cy,
        glyph,
        config.fonts.icon_size,
        Paint::new(gc.rgb[0], gc.rgb[1], gc.rgb[2], gc.alpha * rf),
        &config.fonts.family,
        config.appearance.text_shadow.alpha * rf,
        false,
    );
}

fn draw_bluetooth(
    canvas: &Canvas,
    config: &DockConfig,
    state: &AppletState,
    cx: f64,
    cy: f64,
    ring_fill: f64,
    skip_disc: bool,
) {
    let cr = canvas.context();
    let rf = ring_fill.clamp(0.0, 1.0);
    if !skip_disc {
        draw_disc(cr, cx, cy, ICON / 2.0, config.disc_paint());
    }
    let gc = config.appearance.glyph_colour;
    let icons = &config.appearance.icons;
    let glyph = match state.bluetooth_icon.as_str() {
        "bluetoothDisabled" => &icons.bluetooth_disabled,
        "bluetoothConnected" => &icons.bluetooth_connected,
        _ => &icons.bluetooth_idle,
    };
    draw_glyph(
        cr,
        config,
        cx,
        cy,
        glyph,
        config.fonts.icon_size,
        Paint::new(gc.rgb[0], gc.rgb[1], gc.rgb[2], gc.alpha * rf),
        &config.fonts.family,
        config.appearance.text_shadow.alpha * rf,
        false,
    );
}

fn draw_screengrab(
    canvas: &Canvas,
    config: &DockConfig,
    state: &AppletState,
    cx: f64,
    cy: f64,
    ring_fill: f64,
    skip_disc: bool,
) {
    let cr = canvas.context();
    let rf = ring_fill.clamp(0.0, 1.0);
    if !skip_disc {
        draw_disc(cr, cx, cy, ICON / 2.0, config.disc_paint());
    }
    let gc = config.appearance.glyph_colour;
    if state.recording {
        let rc = config.appearance.recording_colour;
        let attention = 0.5 + 0.5 * (std::f64::consts::TAU * state.blink / 1200.0).sin();
        let pulse = gc.alpha * rf * (0.3 + 0.7 * attention);
        draw_glyph(
            cr,
            config,
            cx,
            cy,
            &config.appearance.icons.screengrab_recording,
            config.fonts.icon_size,
            Paint::new(rc.rgb[0], rc.rgb[1], rc.rgb[2], pulse),
            &config.fonts.family,
            config.appearance.text_shadow.alpha * rf,
            false,
        );
        let text = "1:05";
        let pt = config.appearance.pct_text_colour;
        cr.select_font_face(&config.fonts.family, FontSlant::Normal, FontWeight::Normal);
        cr.set_font_size(config.fonts.label_size);
        let ext = cr.text_extents(text).unwrap();
        cr.set_source_rgba(pt.rgb[0], pt.rgb[1], pt.rgb[2], pt.alpha * rf);
        cr.move_to(
            cx - ext.width() / 2.0 - ext.x_bearing(),
            cy + ICON / 2.0 - 5.0 - ext.height() / 2.0 - ext.y_bearing(),
        );
        let _ = cr.show_text(text);
    } else {
        let glyph = &config.appearance.icons.screengrab_idle;
        draw_glyph(
            cr,
            config,
            cx,
            cy,
            glyph,
            config.fonts.icon_size,
            Paint::new(gc.rgb[0], gc.rgb[1], gc.rgb[2], gc.alpha * rf),
            &config.fonts.family,
            config.appearance.text_shadow.alpha * rf,
            false,
        );
    }
}

fn draw_keyboard(
    canvas: &Canvas,
    config: &DockConfig,
    cx: f64,
    cy: f64,
    ring_fill: f64,
    skip_disc: bool,
) {
    let cr = canvas.context();
    let rf = ring_fill.clamp(0.0, 1.0);
    if !skip_disc {
        draw_disc(cr, cx, cy, ICON / 2.0, config.disc_paint());
    }
    let glyph = &config.appearance.icons.keyboard_show;
    let gc = config.appearance.glyph_colour;
    draw_glyph(
        cr,
        config,
        cx,
        cy,
        glyph,
        config.fonts.icon_size,
        Paint::new(gc.rgb[0], gc.rgb[1], gc.rgb[2], gc.alpha * rf),
        &config.fonts.family,
        config.appearance.text_shadow.alpha * rf,
        false,
    );
}

fn draw_lock_session(
    canvas: &Canvas,
    config: &DockConfig,
    state: &AppletState,
    cx: f64,
    cy: f64,
    ring_fill: f64,
    skip_disc: bool,
) {
    let cr = canvas.context();
    let rf = ring_fill.clamp(0.0, 1.0);
    if !skip_disc {
        draw_disc(cr, cx, cy, ICON / 2.0, config.disc_paint());
    }
    let glyph = if state.inhibit {
        &config.appearance.icons.sleep_blocked
    } else {
        &config.appearance.icons.sleep_allowed
    };
    draw_glyph(
        cr,
        config,
        cx,
        cy,
        glyph,
        config.fonts.icon_size,
        Paint::new(0.9, 0.9, 0.9, rf),
        &config.fonts.family,
        config.appearance.text_shadow.alpha * rf,
        false,
    );
}

fn draw_power(
    canvas: &Canvas,
    config: &DockConfig,
    cx: f64,
    cy: f64,
    ring_fill: f64,
    skip_disc: bool,
) {
    let cr = canvas.context();
    let rf = ring_fill.clamp(0.0, 1.0);
    if !skip_disc {
        draw_disc(cr, cx, cy, ICON / 2.0, config.disc_paint());
    }
    let ut = config.appearance.uptime_text_colour;
    let sh = config.appearance.text_shadow;
    draw_glyph(
        cr,
        config,
        cx,
        cy,
        "1h",
        config.fonts.label_size,
        Paint::new(ut.rgb[0], ut.rgb[1], ut.rgb[2], ut.alpha * rf),
        &config.fonts.family,
        sh.alpha * rf,
        false,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_applet(
    canvas: &Canvas,
    config: &DockConfig,
    state: &AppletState,
    cx: f64,
    cy: f64,
    ring_fill: f64,
    skip_disc: bool,
    text_value: Option<f64>,
) {
    match state.name.as_str() {
        "performance" => draw_performance(
            canvas, config, state, cx, cy, ICON, ICON, ring_fill, skip_disc,
        ),
        "battery" => {
            let tv = text_value.unwrap_or(state.cap);
            draw_battery(canvas, config, state, cx, cy, ring_fill, skip_disc, tv)
        }
        "media" => draw_media(canvas, config, state, cx, cy, ring_fill, skip_disc),
        "volume" => draw_volume(canvas, config, state, cx, cy, ring_fill, skip_disc),
        "brightness" => draw_brightness(canvas, config, state, cx, cy, ring_fill, skip_disc),
        "screengrab" => draw_screengrab(canvas, config, state, cx, cy, ring_fill, skip_disc),
        "wifi" => draw_wifi(canvas, config, state, cx, cy, ring_fill, skip_disc),
        "bluetooth" => draw_bluetooth(canvas, config, state, cx, cy, ring_fill, skip_disc),
        "workspaces" => draw_workspaces(canvas, config, state, cx, cy, text_value, skip_disc),
        "keyboard" => draw_keyboard(canvas, config, cx, cy, ring_fill, skip_disc),
        "lockSession" => draw_lock_session(canvas, config, state, cx, cy, ring_fill, skip_disc),
        "power" => draw_power(canvas, config, cx, cy, ring_fill, skip_disc),
        _ => {}
    }
}

fn icon_xy(geometry: &DockGeometry, slot: f64) -> (f64, f64) {
    let flush = if geometry.grow_dir < 0 {
        PILL - ICON
    } else {
        0.0
    }
    .round();
    let fx = slot.round();
    match geometry.grow_axis {
        Axis::Y => (fx, flush),
        Axis::X => (flush, fx),
    }
}

fn model_centre_y(geometry: &DockGeometry, value: f64, min: f64, max: f64) -> f64 {
    let centre_at_min = if geometry.grow_dir < 0 {
        PILL - ICON / 2.0
    } else {
        ICON / 2.0
    };
    let centre_at_max = if geometry.grow_dir < 0 {
        ICON / 2.0
    } else {
        PILL - ICON / 2.0
    };
    let span = max - min;
    centre_at_min + ((value.clamp(min, max) - min) / span) * (centre_at_max - centre_at_min)
}

fn panel_icon_top(geometry: &DockGeometry, centre_y: f64) -> f64 {
    let target = (centre_y - ICON / 2.0).round();
    if geometry.grow_dir < 0 {
        target.max(0.0).round()
    } else {
        target.min(PILL - ICON).round()
    }
}

fn panel_icon_centre(geometry: &DockGeometry, icon_top: f64) -> f64 {
    if geometry.grow_dir > 0 {
        PILL - (icon_top + ICON / 2.0)
    } else {
        icon_top + ICON / 2.0
    }
}

fn paint_continuous_pill(
    canvas: &Canvas,
    config: &DockConfig,
    top_y: f64,
    oh: f64,
    icon_centre: f64,
) {
    let cr = canvas.context();
    let cx = ICON / 2.0;
    let semi_r = ICON / 2.0;
    let cap_bottom = top_y + oh - semi_r;
    let disc_top = icon_centre - semi_r;
    let _ = cr.save();
    if oh < PILL {
        cr.rectangle(0.0, top_y, ICON, oh);
        cr.clip();
    }
    if disc_top > top_y + 0.5 {
        cr.new_path();
        cr.move_to(cx - semi_r, top_y + semi_r);
        cr.arc(
            cx,
            top_y + semi_r,
            semi_r,
            std::f64::consts::PI,
            2.0 * std::f64::consts::PI,
        );
        cr.line_to(cx + semi_r, icon_centre);
        cr.arc_negative(cx, icon_centre, semi_r, 0.0, std::f64::consts::PI);
        cr.close_path();
        set_paint(cr, track_paint(config));
        let _ = cr.fill();
    }
    cr.new_path();
    cr.move_to(cx - semi_r, icon_centre);
    cr.arc(
        cx,
        icon_centre,
        semi_r,
        std::f64::consts::PI,
        2.0 * std::f64::consts::PI,
    );
    cr.line_to(cx + semi_r, cap_bottom);
    cr.arc(cx, cap_bottom, semi_r, 0.0, std::f64::consts::PI);
    cr.close_path();
    cr.set_source_rgba(
        config.appearance.disc.rgb[0],
        config.appearance.disc.rgb[1],
        config.appearance.disc.rgb[2],
        effective_disc_alpha(config),
    );
    let _ = cr.fill();
    let _ = cr.restore();
}

fn paint_step_pill(canvas: &Canvas, config: &DockConfig, top_y: f64, oh: f64, icon_centre: f64) {
    let cr = canvas.context();
    let cx = ICON / 2.0;
    let semi_r = ICON / 2.0;
    let cap_bottom = top_y + oh - semi_r;
    let track = track_paint(config);
    let _ = cr.save();
    cr.new_path();
    cr.rectangle(0.0, top_y, ICON, oh);
    cr.set_fill_rule(cairo::FillRule::EvenOdd);
    cr.new_sub_path();
    cr.arc(cx, icon_centre, semi_r, 0.0, std::f64::consts::TAU);
    cr.clip();
    cr.set_fill_rule(cairo::FillRule::Winding);
    cr.new_path();
    cr.rectangle(
        cx - semi_r,
        top_y + semi_r,
        2.0 * semi_r,
        icon_centre - top_y - semi_r,
    );
    cr.new_sub_path();
    cr.arc(cx, top_y + semi_r, semi_r, 0.0, std::f64::consts::TAU);
    set_paint(cr, track);
    let _ = cr.fill();
    cr.new_path();
    cr.rectangle(
        cx - semi_r,
        icon_centre,
        2.0 * semi_r,
        cap_bottom - icon_centre,
    );
    cr.new_sub_path();
    cr.arc(cx, cap_bottom, semi_r, 0.0, std::f64::consts::TAU);
    let _ = cr.fill();
    let _ = cr.restore();
}

fn with_panel_transform(canvas: &Canvas, geometry: &DockGeometry, draw: impl FnOnce(&Context)) {
    let cr = canvas.context();
    let _ = cr.save();
    match geometry.grow_axis {
        Axis::Y => {
            if geometry.grow_dir > 0 {
                cr.translate(0.0, PILL);
                cr.scale(1.0, -1.0);
            }
        }
        Axis::X => {
            cr.translate(0.0, ICON);
            cr.rotate(-std::f64::consts::FRAC_PI_2);
            if geometry.grow_dir > 0 {
                cr.translate(0.0, PILL);
                cr.scale(1.0, -1.0);
            }
        }
    }
    draw(cr);
    let _ = cr.restore();
}

struct StepOption {
    emoji: String,
    colour: Paint,
}

fn paint_step_emojis(
    cr: &Context,
    config: &DockConfig,
    geometry: &DockGeometry,
    options: &[StepOption],
    skip_step0: bool,
    fade: f64,
    clip: Option<(f64, f64)>,
) {
    let horizontal = geometry.grow_axis == Axis::X;
    let (w, h) = if horizontal {
        (PILL, ICON)
    } else {
        (ICON, PILL)
    };
    let fade = fade.clamp(0.0, 1.0);
    if fade <= 0.001 {
        return;
    }
    let _ = cr.save();
    if let Some((clip_top, clip_h)) = clip {
        cr.rectangle(0.0, clip_top, w, clip_h);
        cr.clip();
    }
    let count = options.len() as f64;
    cr.select_font_face(&config.fonts.family, FontSlant::Normal, FontWeight::Normal);
    cr.set_font_size(config.fonts.icon_size);
    let sh = config.appearance.text_shadow;
    for (index, option) in options.iter().enumerate() {
        if skip_step0 && index == 0 {
            continue;
        }
        let pos = model_centre_y(geometry, index as f64, 0.0, count - 1.0);
        let ext = cr.text_extents(&option.emoji).unwrap();
        let tx = if horizontal {
            pos - ext.width() / 2.0 - ext.x_bearing()
        } else {
            w / 2.0 - ext.width() / 2.0 - ext.x_bearing()
        };
        let ty = if horizontal {
            h / 2.0 - ext.height() / 2.0 - ext.y_bearing()
        } else {
            pos - ext.height() / 2.0 - ext.y_bearing()
        };
        cr.set_source_rgba(sh.rgb[0], sh.rgb[1], sh.rgb[2], 0.4 * fade);
        cr.move_to(tx + sh.offset, ty + sh.offset);
        let _ = cr.show_text(&option.emoji);
        let colour = option.colour;
        cr.set_source_rgba(colour.r, colour.g, colour.b, colour.a.max(0.9) * fade);
        cr.move_to(tx, ty);
        let _ = cr.show_text(&option.emoji);
    }
    let _ = cr.restore();
}

fn continuous_panel_state(
    geometry: &DockGeometry,
    name: &str,
    state: &AppletState,
) -> (f64, f64, f64) {
    let (value, min, max) = match name {
        "battery" => (80.0, 0.0, 100.0),
        "workspaces" => ((state.workspace as f64 - 1.0) * 10.0, 0.0, 100.0),
        "brightness" => (state.brightness, 0.0, 100.0),
        _ => (state.volume, 0.0, 100.0),
    };
    let centre = model_centre_y(geometry, value, min, max);
    let icon_top = panel_icon_top(geometry, centre);
    let dock_icon_top = if geometry.grow_dir < 0 {
        PILL - ICON
    } else {
        0.0
    };
    let target_iy = icon_top;
    let travel = (dock_icon_top - target_iy).abs();
    let risen = if travel > 0.001 {
        ((PILL - ICON) / travel).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let ring_fill = (1.0 - risen).max(0.0);
    let text_value = match name {
        "workspaces" => (value / 10.0).round() * 10.0,
        "battery" => (value / 5.0).round() * 5.0,
        _ => value,
    };
    (value, text_value, ring_fill)
}

#[allow(clippy::too_many_arguments)]
fn draw_panel(
    canvas: &Canvas,
    config: &DockConfig,
    geometry: &DockGeometry,
    slot: f64,
    name: &str,
    state: &AppletState,
    step_index: usize,
) {
    let continuous = matches!(name, "volume" | "brightness" | "battery" | "workspaces");
    if continuous {
        let (value, text_value, ring_fill) = continuous_panel_state(geometry, name, state);
        let centre = model_centre_y(geometry, value, 0.0, 100.0);
        let icon_top = panel_icon_top(geometry, centre);
        let icon_centre = panel_icon_centre(geometry, icon_top);
        let (pill_x, pill_y, pill_w, pill_h) = match geometry.grow_axis {
            Axis::Y => (slot, 0.0, ICON, PILL),
            Axis::X => (0.0, slot, PILL, ICON),
        };
        paint_widget(canvas, pill_x, pill_y, pill_w, pill_h, |local| {
            with_panel_transform(local, geometry, |cr| {
                let inner = Canvas::new(cr);
                paint_continuous_pill(&inner, config, 0.0, PILL, icon_centre);
            });
        });
        let (ix, iy) = match geometry.grow_axis {
            Axis::Y => (slot, icon_top),
            Axis::X => (icon_top, slot),
        };
        paint_widget(canvas, ix, iy, ICON, ICON, |local| {
            draw_applet(
                local,
                config,
                state,
                ICON / 2.0,
                ICON / 2.0,
                ring_fill,
                true,
                Some(text_value),
            );
        });
        return;
    }

    let (options, ring_fill, skip_step0) = step_options(config, geometry, name, state, step_index);
    let count = options.len() as f64;
    let centre = model_centre_y(geometry, step_index as f64, 0.0, count - 1.0);
    let icon_top = panel_icon_top(geometry, centre);
    let icon_centre = panel_icon_centre(geometry, icon_top);
    let (pill_x, pill_y, pill_w, pill_h) = match geometry.grow_axis {
        Axis::Y => (slot, 0.0, ICON, PILL),
        Axis::X => (0.0, slot, PILL, ICON),
    };
    paint_widget(canvas, pill_x, pill_y, pill_w, pill_h, |local| {
        with_panel_transform(local, geometry, |cr| {
            let inner = Canvas::new(cr);
            paint_step_pill(&inner, config, 0.0, PILL, icon_centre);
        });
    });
    let (ix, iy) = match geometry.grow_axis {
        Axis::Y => (slot, icon_top),
        Axis::X => (icon_top, slot),
    };
    paint_widget(canvas, ix, iy, ICON, ICON, |local| {
        if name == "overflow" {
            let cr = local.context();
            draw_disc(cr, ICON / 2.0, ICON / 2.0, ICON / 2.0, config.disc_paint());
        } else {
            draw_applet(
                local,
                config,
                state,
                ICON / 2.0,
                ICON / 2.0,
                ring_fill,
                false,
                None,
            );
        }
    });
    paint_widget(canvas, pill_x, pill_y, pill_w, pill_h, |local| {
        paint_step_emojis(
            local.context(),
            config,
            geometry,
            &options,
            skip_step0,
            1.0,
            None,
        );
    });
}

fn panel_growth_oh(growth: f64) -> f64 {
    (ICON + growth.clamp(0.0, 1.0) * (PILL - ICON)).round()
}

fn panel_icon_top_for_growth(geometry: &DockGeometry, oh: f64, target_iy: f64) -> f64 {
    let top_y = if geometry.grow_dir < 0 {
        PILL - oh
    } else {
        0.0
    };
    let lead = if geometry.grow_dir < 0 {
        top_y
    } else {
        oh - ICON
    };
    let iy140 = if geometry.grow_dir < 0 {
        target_iy.max(lead)
    } else {
        target_iy.min(lead)
    };
    let iy = if geometry.grow_dir < 0 {
        (iy140 - lead).round()
    } else {
        iy140.round()
    };
    top_y + iy
}

fn overflow_clock_state(config: &DockConfig, fade: f64) -> ClockState {
    let bands = crate::clock::battery_ring_bands(
        60.0,
        "Discharging",
        &config.appearance.thresholds,
        &config.appearance.ring_colours,
        Some(80.0),
    );
    let mut state = ClockState::resting(DialTime::fixed(12, 0, 0)).with_notch(60.0, bands);
    state.fade = fade.clamp(0.0, 1.0);
    state
}

fn draw_overflow_icon(
    canvas: &Canvas,
    config: &DockConfig,
    cx: f64,
    cy: f64,
    ring_fill: f64,
    clock_fade: f64,
    angle: f64,
) {
    let rf = ring_fill.clamp(0.0, 1.0);
    draw_disc(canvas.context(), cx, cy, ICON / 2.0, config.disc_paint());
    let clock_on = config.appearance.clock.enabled && clock_fade > 0.001;
    let caret_fade = if clock_on { 1.0 - clock_fade } else { 1.0 };
    draw_caret_glyph(config, canvas, cx, cy, angle, rf * caret_fade);
    if clock_on {
        let state = overflow_clock_state(config, clock_fade * rf);
        draw_clock_face(config, canvas, cx, cy, ICON / 2.0, &state);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_panel_growth(
    canvas: &Canvas,
    config: &DockConfig,
    geometry: &DockGeometry,
    slot: f64,
    name: &str,
    state: &AppletState,
    step_index: usize,
    growth: f64,
    overflow_icon: OverflowIconState,
) {
    let growth = growth.clamp(0.0, 1.0);
    let oh = panel_growth_oh(growth);
    let top_y = if geometry.grow_dir < 0 {
        PILL - oh
    } else {
        0.0
    };
    let continuous = matches!(name, "volume" | "brightness" | "battery" | "workspaces");
    if continuous {
        let (value, text_value, _) = continuous_panel_state(geometry, name, state);
        let centre = model_centre_y(geometry, value, 0.0, 100.0);
        let target_iy = (centre - ICON / 2.0).round();
        let dock_icon_top = if geometry.grow_dir < 0 {
            PILL - ICON
        } else {
            0.0
        };
        let travel = (dock_icon_top - target_iy).abs();
        let risen = if travel > 0.001 {
            ((oh - ICON) / travel).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let ring_fill = (1.0 - risen).max(0.0);
        let icon_top = panel_icon_top_for_growth(geometry, oh, target_iy);
        let icon_local = icon_top - top_y;
        paint_widget(canvas, slot, top_y, ICON, oh, |local| {
            let cr = local.context();
            let _ = cr.save();
            if geometry.grow_dir > 0 {
                cr.translate(0.0, oh);
                cr.scale(1.0, -1.0);
            }
            let centre_local = if geometry.grow_dir < 0 {
                icon_local + ICON / 2.0
            } else {
                oh - (icon_local + ICON / 2.0)
            };
            let inner = Canvas::new(cr);
            paint_continuous_pill(&inner, config, 0.0, oh, centre_local);
            let _ = cr.restore();
        });
        paint_widget(canvas, slot, icon_top, ICON, ICON, |local| {
            draw_applet(
                local,
                config,
                state,
                ICON / 2.0,
                ICON / 2.0,
                ring_fill,
                true,
                Some(text_value),
            );
        });
        return;
    }
    let (options, _, _) = step_options(config, geometry, name, state, step_index);
    let count = options.len() as f64;
    let centre = model_centre_y(geometry, step_index as f64, 0.0, count - 1.0);
    let target_iy = (centre - ICON / 2.0).round();
    let icon_top = panel_icon_top_for_growth(geometry, oh, target_iy);
    let icon_local = icon_top - top_y;
    let same_as_step0 = matches!(name, "media" | "lockSession");
    let ring_fill = if same_as_step0 && step_index == 0 {
        1.0
    } else {
        1.0 - growth
    };
    let skip_step0 = same_as_step0 && step_index == 0 && geometry.grow_axis == Axis::Y;
    paint_widget(canvas, slot, top_y, ICON, oh, |local| {
        let cr = local.context();
        let _ = cr.save();
        if geometry.grow_dir > 0 {
            cr.translate(0.0, oh);
            cr.scale(1.0, -1.0);
        }
        let centre_local = if geometry.grow_dir < 0 {
            icon_local + ICON / 2.0
        } else {
            oh - (icon_local + ICON / 2.0)
        };
        let inner = Canvas::new(cr);
        paint_step_pill(&inner, config, 0.0, oh, centre_local);
        let _ = cr.restore();
    });
    paint_widget(canvas, slot, icon_top, ICON, ICON, |local| {
        if name == "overflow" {
            draw_overflow_icon(
                local,
                config,
                ICON / 2.0,
                ICON / 2.0,
                ring_fill,
                overflow_icon.clock_fade,
                overflow_icon.caret_angle,
            );
        } else {
            draw_applet(
                local,
                config,
                state,
                ICON / 2.0,
                ICON / 2.0,
                ring_fill,
                false,
                None,
            );
        }
    });
    paint_widget(canvas, slot, 0.0, ICON, PILL, |local| {
        let clip = if oh < PILL { Some((top_y, oh)) } else { None };
        paint_step_emojis(
            local.context(),
            config,
            geometry,
            &options,
            skip_step0,
            growth,
            clip,
        );
    });
}

fn step_options(
    config: &DockConfig,
    geometry: &DockGeometry,
    name: &str,
    state: &AppletState,
    step_index: usize,
) -> (Vec<StepOption>, f64, bool) {
    let icons = &config.appearance.icons;
    let colours =
        |list: &[ConfigColour]| -> Vec<Paint> { list.iter().copied().map(paint_of).collect() };
    let emojis: Vec<&str> = match name {
        "performance" => vec![
            &icons.auto_profile,
            &icons.power_saver,
            &icons.balanced,
            &icons.performance_profile,
        ],
        "media" => vec![
            &icons.media_playing,
            &icons.media_open,
            &icons.media_prev,
            &icons.media_next,
        ],
        "wifi" => vec![
            &icons.wifi_off,
            &icons.wifi_on,
            &icons.wifi_reconnect,
            &icons.wifi_open,
        ],
        "bluetooth" => vec![
            &icons.bluetooth_off,
            &icons.bluetooth_on,
            &icons.bluetooth_reconnect,
            &icons.bluetooth_open,
        ],
        "keyboard" => vec![
            &icons.keyboard_hide,
            &icons.keyboard_show,
            &icons.keyboard_show,
            &icons.keyboard_cycle,
        ],
        "lockSession" => vec![
            if state.inhibit {
                &icons.sleep_blocked
            } else {
                &icons.sleep_allowed
            },
            &icons.notifications,
            &icons.lock,
            &icons.logout,
        ],
        "power" => vec![
            &icons.sleep,
            &icons.hibernate,
            &icons.restart,
            &icons.shutdown,
        ],
        "screengrab" => vec![
            &icons.screengrab_still,
            &icons.screengrab_video,
            &icons.screengrab_files,
            &icons.screengrab_settings,
        ],
        "overflow" => vec![
            &icons.overflow_hide_all,
            &icons.overflow_show_all,
            &icons.overflow_auto,
            &icons.overflow_move,
        ],
        _ => Vec::new(),
    };
    let palette: Vec<Paint> = match name {
        "performance" => colours(&config.appearance.step_colours.performance),
        "media" => colours(&config.appearance.step_colours.media),
        "wifi" => colours(&config.appearance.step_colours.wifi),
        "bluetooth" => colours(&config.appearance.step_colours.bluetooth),
        "keyboard" => colours(&config.appearance.step_colours.keyboard),
        "lockSession" => colours(&config.appearance.step_colours.lock_session),
        "power" => colours(&config.appearance.step_colours.power),
        "screengrab" => colours(&config.appearance.step_colours.screengrab),
        "overflow" => colours(&config.appearance.step_colours.overflow),
        _ => Vec::new(),
    };
    let options: Vec<StepOption> = emojis
        .into_iter()
        .zip(palette)
        .map(|(emoji, colour)| StepOption {
            emoji: emoji.to_string(),
            colour,
        })
        .collect();
    let same_as_step0 = matches!(name, "media" | "lockSession");
    let ring_fill = if same_as_step0 && step_index == 0 {
        1.0
    } else {
        0.0
    };
    let skip_step0 = same_as_step0 && step_index == 0 && geometry.grow_axis == Axis::Y;
    (options, ring_fill, skip_step0)
}

struct EntrySpec {
    name: String,
    slot: f64,
    state: AppletState,
    intro: f64,
    suppressed: bool,
}

#[derive(Clone, Copy)]
struct OverflowIconState {
    clock_fade: f64,
    caret_angle: f64,
}

#[derive(Clone, Copy)]
struct PanelSpec<'a> {
    name: &'a str,
    slot: f64,
    growth: f64,
    overflow_icon: OverflowIconState,
}

impl<'a> PanelSpec<'a> {
    fn settled(name: &'a str, slot: f64) -> Self {
        Self {
            name,
            slot,
            growth: 1.0,
            overflow_icon: OverflowIconState {
                clock_fade: 0.0,
                caret_angle: 0.0,
            },
        }
    }

    fn animated(name: &'a str, slot: f64, growth: f64) -> Self {
        Self {
            name,
            slot,
            growth,
            overflow_icon: OverflowIconState {
                clock_fade: 0.0,
                caret_angle: 0.0,
            },
        }
    }

    fn with_overflow_icon(mut self, clock_fade: f64, caret_angle: f64) -> Self {
        self.overflow_icon = OverflowIconState {
            clock_fade,
            caret_angle,
        };
        self
    }
}

fn closed_panel_for(name: &str) -> (usize, bool) {
    match name {
        "performance" => (2, false),
        "media" => (0, false),
        "wifi" | "bluetooth" => (1, false),
        "keyboard" | "power" | "screengrab" => (0, false),
        "lockSession" => (0, false),
        "overflow" => (2, false),
        _ => (0, false),
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_widget(
    canvas: &Canvas,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    draw: impl FnOnce(&Canvas),
) {
    let recording = cairo::RecordingSurface::create(
        cairo::Content::ColorAlpha,
        Some(cairo::Rectangle::new(0.0, 0.0, width, height)),
    )
    .unwrap();
    {
        let cr = Context::new(&recording).unwrap();
        let local = Canvas::new(&cr);
        draw(&local);
    }
    let cr = canvas.context();
    let _ = cr.save();
    cr.translate(x, y);
    let _ = cr.set_source_surface(&recording, 0.0, 0.0);
    let _ = cr.paint();
    let _ = cr.restore();
}

fn draw_closed_entry(
    local: &Canvas,
    config: &DockConfig,
    entry: &EntrySpec,
    overflow_visual: &Option<OverflowVisual>,
) {
    let cx = ICON / 2.0;
    let cy = ICON / 2.0;
    let cr = local.context();
    if entry.name == "overflow" {
        draw_disc(cr, cx, cy, ICON / 2.0, config.disc_paint());
        match overflow_visual.clone().unwrap_or(OverflowVisual::Clock) {
            OverflowVisual::Clock => {
                let state = ClockState::resting(DialTime::fixed(12, 0, 0));
                draw_clock_face(config, local, cx, cy, ICON / 2.0, &state);
            }
            OverflowVisual::NotchClock => {
                let state = overflow_clock_state(config, 1.0);
                draw_clock_face(config, local, cx, cy, ICON / 2.0, &state);
            }
            OverflowVisual::Caret(angle) => {
                draw_caret_glyph(config, local, cx, cy, angle, 1.0);
            }
            OverflowVisual::State(state) => {
                draw_clock_face(config, local, cx, cy, ICON / 2.0, &state);
            }
        }
        return;
    }
    let value = match entry.name.as_str() {
        "volume" => entry.state.volume,
        "brightness" => entry.state.brightness,
        "battery" => 80.0,
        "workspaces" => (entry.state.workspace as f64 - 1.0) * 10.0,
        _ => 0.0,
    };
    draw_applet(
        local,
        config,
        &entry.state,
        cx,
        cy,
        entry.state.ring_fill,
        false,
        Some(value),
    );
}

#[allow(clippy::too_many_arguments)]
fn render_frame(
    config: &DockConfig,
    geometry: &DockGeometry,
    width: f64,
    height: f64,
    strip: (f64, f64),
    entries: &[EntrySpec],
    panel: Option<PanelSpec<'_>>,
    overflow_visual: Option<OverflowVisual>,
) -> Result<Vec<u8>, UiError> {
    let target = RenderTarget::new(width, height, SCALE);
    HeadlessSurface::render_png(target, |canvas| {
        let panels: Vec<(f64, f64)> = panel
            .map(|spec| vec![(spec.slot, panel_growth_oh(spec.growth))])
            .unwrap_or_default();
        let disc_slots: Vec<f64> = entries
            .iter()
            .filter(|entry| !entry.suppressed && panel.is_none_or(|spec| entry.name != spec.name))
            .map(|entry| entry.slot)
            .collect();
        paint_widget(canvas, 0.0, 0.0, width, height, |local| {
            draw_pill_backdrop(config, local, geometry, strip, &panels, &disc_slots);
        });
        for entry in entries {
            if let Some(spec) = panel
                && entry.name == spec.name
            {
                let (step_index, _) = closed_panel_for(&entry.name);
                if (spec.growth - 1.0).abs() < 1e-9 {
                    draw_panel(
                        canvas,
                        config,
                        geometry,
                        spec.slot,
                        &entry.name,
                        &entry.state,
                        step_index,
                    );
                } else {
                    draw_panel_growth(
                        canvas,
                        config,
                        geometry,
                        spec.slot,
                        &entry.name,
                        &entry.state,
                        step_index,
                        spec.growth,
                        spec.overflow_icon,
                    );
                }
                continue;
            }
            let (x, y) = icon_xy(geometry, entry.slot);
            paint_widget(canvas, x, y, ICON, ICON, |local| {
                let intro = entry.intro.clamp(0.0, 1.0);
                if intro >= 1.0 {
                    draw_closed_entry(local, config, entry, &overflow_visual);
                } else if intro > 0.0 {
                    local.paint_group(intro, |group| {
                        draw_closed_entry(group, config, entry, &overflow_visual);
                    });
                }
            });
        }
    })
}

#[derive(Debug, Clone)]
enum OverflowVisual {
    Clock,
    NotchClock,
    Caret(f64),
    State(ClockState),
}

fn entry(name: &str, slot: f64, state: AppletState) -> EntrySpec {
    EntrySpec {
        name: name.to_string(),
        slot,
        state,
        intro: 1.0,
        suppressed: false,
    }
}

fn auto_hidden(name: &str) -> bool {
    matches!(
        name,
        "battery" | "volume" | "brightness" | "screengrab" | "lockSession" | "power"
    )
}

fn render_position(
    config: &DockConfig,
    position: &str,
    revealed: bool,
) -> Result<Vec<u8>, UiError> {
    let geometry = dock_geometry(position, &config.layout);
    let visible: Vec<&str> = AppletOrder::visible_for(false, &geometry);
    let hidden: Vec<&str> = AppletOrder::hidden_for(false, &geometry);
    let (width, height) = match geometry.grow_axis {
        Axis::Y => {
            let count = if revealed { 13.0 } else { 7.0 };
            let band = count * ICON + (count - 1.0) * SPACING;
            (band, PILL)
        }
        Axis::X => {
            let count = if revealed { 13.0 } else { 7.0 };
            let band = count * ICON + (count - 1.0) * SPACING;
            (PILL, band)
        }
    };
    let band_len = match geometry.grow_axis {
        Axis::Y => width,
        Axis::X => height,
    };
    let mut entries: Vec<EntrySpec> = Vec::new();
    if !revealed {
        let mut names: Vec<&str> = Vec::new();
        if geometry.row_align == RowAlign::End {
            names.push("overflow");
            names.extend(visible.iter().copied());
        } else {
            names.extend(visible.iter().copied());
            names.push("overflow");
        }
        for (index, name) in names.iter().enumerate() {
            let slot = index as f64 * (ICON + SPACING);
            let state = if *name == "overflow" {
                AppletState::new("overflow")
            } else {
                AppletState::new(name)
            };
            entries.push(entry(name, slot, state));
        }
        render_frame(
            config,
            &geometry,
            width,
            height,
            (0.0, band_len),
            &entries,
            None,
            Some(OverflowVisual::NotchClock),
        )
    } else {
        let mut names: Vec<&str> = Vec::new();
        if geometry.row_align == RowAlign::End {
            names.extend(hidden.iter().rev().copied());
            names.push("overflow");
            names.extend(visible.iter().copied());
        } else {
            names.extend(visible.iter().copied());
            names.push("overflow");
            names.extend(hidden.iter().copied());
        }
        for (index, name) in names.iter().enumerate() {
            let slot = index as f64 * (ICON + SPACING);
            let state = if *name == "overflow" {
                AppletState::new("overflow")
            } else {
                AppletState::new(name)
            };
            entries.push(entry(name, slot, state));
        }
        let overflow_slot = entries
            .iter()
            .find(|entry| entry.name == "overflow")
            .map(|entry| entry.slot)
            .unwrap_or(0.0);
        let panel_open = geometry.row_align != RowAlign::End;
        if panel_open {
            render_frame(
                config,
                &geometry,
                width,
                height,
                (0.0, band_len),
                &entries,
                Some(PanelSpec::settled("overflow", overflow_slot)),
                None,
            )
        } else {
            render_frame(
                config,
                &geometry,
                width,
                height,
                (0.0, band_len),
                &entries,
                None,
                Some(OverflowVisual::Caret(geometry_reveal_angle(&geometry))),
            )
        }
    }
}

fn geometry_reveal_angle(geometry: &DockGeometry) -> f64 {
    crate::layout::overflow_caret_angles(geometry).1
}

fn render_clock_transient(config: &DockConfig, kind: &str) -> Result<Vec<u8>, UiError> {
    let time = DialTime::fixed(12, 0, 0);
    let state = match kind {
        "volume" => {
            let colours = &config.appearance.ring_colours;
            let colour = colours
                .volume_by_type
                .get("speaker")
                .copied()
                .unwrap_or(colours.volume);
            ClockState::resting(time)
                .with_notch(
                    45.0,
                    vec![crate::clock::NotchBand {
                        start: 0.0,
                        end: 100.0,
                        colour,
                    }],
                )
                .with_readout("45")
        }
        "brightness" => {
            let colour = config.appearance.ring_colours.brightness;
            ClockState::resting(time)
                .with_notch(
                    80.0,
                    vec![crate::clock::NotchBand {
                        start: 0.0,
                        end: 100.0,
                        colour,
                    }],
                )
                .with_readout("80")
        }
        "battery" => {
            let bands = crate::clock::battery_ring_bands(
                65.0,
                "Charging",
                &config.appearance.thresholds,
                &config.appearance.ring_colours,
                Some(80.0),
            );
            ClockState::resting(time)
                .with_notch(65.0, bands)
                .with_readout("65")
        }
        _ => ClockState::resting(time),
    };
    let geometry = dock_geometry("bottom-middle", &config.layout);
    let visible: Vec<&str> = AppletOrder::visible_for(false, &geometry);
    let mut names: Vec<&str> = visible.clone();
    names.push("overflow");
    let count = names.len() as f64;
    let width = count * ICON + (count - 1.0) * SPACING;
    let entries: Vec<EntrySpec> = names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            entry(
                name,
                index as f64 * (ICON + SPACING),
                AppletState::new(name),
            )
        })
        .collect();
    render_frame(
        config,
        &geometry,
        width,
        PILL,
        (0.0, width),
        &entries,
        None,
        Some(OverflowVisual::State(state)),
    )
}

fn render_hide_expanded(config: &DockConfig) -> Result<Vec<u8>, UiError> {
    let geometry = dock_geometry("bottom-middle", &config.layout);
    let mut names: Vec<&str> = vec!["overflow"];
    names.extend(APP_ORDER.iter().copied());
    let count = names.len() as f64;
    let width = count * ICON + (count - 1.0) * SPACING;
    let entries: Vec<EntrySpec> = names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            entry(
                name,
                index as f64 * (ICON + SPACING),
                AppletState::new(name),
            )
        })
        .collect();
    render_frame(
        config,
        &geometry,
        width,
        PILL,
        (0.0, width),
        &entries,
        None,
        Some(OverflowVisual::Caret(geometry_reveal_angle(&geometry))),
    )
}

fn render_move_collapsed(config: &DockConfig) -> Result<Vec<u8>, UiError> {
    let geometry = dock_geometry("left-middle", &config.layout);
    let entries = vec![entry("overflow", 0.0, AppletState::new("overflow"))];
    let angle = crate::layout::overflow_caret_angles(&geometry).0;
    render_frame(
        config,
        &geometry,
        PILL,
        ICON,
        (0.0, ICON),
        &entries,
        None,
        Some(OverflowVisual::Caret(angle)),
    )
}

fn render_move_snapped(config: &DockConfig) -> Result<Vec<u8>, UiError> {
    let geometry = dock_geometry("left-middle", &config.layout);
    let visible = AppletOrder::visible_for(false, &geometry);
    let mut names: Vec<&str> = visible;
    names.push("overflow");
    let count = names.len() as f64;
    let height = count * ICON + (count - 1.0) * SPACING;
    let entries: Vec<EntrySpec> = names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            entry(
                name,
                index as f64 * (ICON + SPACING),
                AppletState::new(name),
            )
        })
        .collect();
    let angle = crate::layout::overflow_caret_angles(&geometry).0;
    render_frame(
        config,
        &geometry,
        PILL,
        height,
        (0.0, height),
        &entries,
        None,
        Some(OverflowVisual::Caret(angle)),
    )
}

fn render_dock_pill_default(config: &DockConfig) -> Result<Vec<u8>, UiError> {
    let geometry = dock_geometry("bottom-middle", &config.layout);
    let entries = vec![
        entry("volume", 0.0, AppletState::new("volume")),
        entry("brightness", ICON + SPACING, AppletState::new("brightness")),
        entry(
            "workspaces",
            2.0 * (ICON + SPACING),
            AppletState::new("workspaces"),
        ),
    ];
    let width = 3.0 * ICON + 2.0 * SPACING;
    let target = RenderTarget::new(width, PILL, SCALE);
    HeadlessSurface::render_png(target, |canvas| {
        let disc_slots: Vec<f64> = entries.iter().map(|entry| entry.slot).collect();
        draw_pill_backdrop(config, canvas, &geometry, (0.0, width), &[], &disc_slots);
        let cr = canvas.context();
        for entry in &entries {
            let (x, y) = icon_xy(&geometry, entry.slot);
            let cx = x + ICON / 2.0;
            let cy = y + ICON / 2.0;
            draw_disc(cr, cx, cy, ICON / 2.0, config.disc_paint());
            match entry.name.as_str() {
                "volume" => {
                    let colour = paint_of(config.appearance.ring_colours.volume);
                    draw_rings(
                        cr,
                        cx,
                        cy,
                        (ICON - config.appearance.ring_thickness) / 2.0,
                        config.appearance.ring_thickness,
                        &[(0.0, 72.0, colour)],
                        1.0,
                        true,
                    );
                    draw_glyph(
                        cr,
                        config,
                        cx,
                        cy,
                        &config.appearance.icons.volume_high,
                        config.fonts.icon_size,
                        Paint::new(0.9, 0.9, 0.9, 1.0),
                        &config.fonts.family,
                        config.appearance.text_shadow.alpha,
                        false,
                    );
                }
                "brightness" => {
                    let colour = paint_of(config.appearance.ring_colours.brightness);
                    draw_rings(
                        cr,
                        cx,
                        cy,
                        (ICON - config.appearance.ring_thickness) / 2.0,
                        config.appearance.ring_thickness,
                        &[(0.0, 60.0, colour)],
                        1.0,
                        true,
                    );
                    draw_glyph(
                        cr,
                        config,
                        cx,
                        cy,
                        &config.appearance.icons.brightness,
                        config.fonts.icon_size,
                        Paint::new(0.9, 0.9, 0.9, 1.0),
                        &config.fonts.family,
                        config.appearance.text_shadow.alpha,
                        false,
                    );
                }
                _ => {
                    let gc = config.appearance.glyph_colour;
                    draw_glyph(
                        cr,
                        config,
                        cx,
                        cy,
                        "3",
                        config.fonts.label_size,
                        paint_of(gc),
                        &config.fonts.family,
                        config.appearance.text_shadow.alpha,
                        false,
                    );
                }
            }
        }
    })
}

fn render_slice_clock(config: &DockConfig, rest: &str) -> Result<Vec<u8>, UiError> {
    let mut config = config.clone();
    let (layout, mode, state_kind) = match rest {
        "digital-stacked" => ("stacked", "digital", "rest"),
        "digital-one-line" => ("one-line", "digital", "rest"),
        "analogue-stacked" => ("stacked", "analogue", "rest"),
        "clean-stacked" => ("stacked", "clean", "rest"),
        "transient-volume" => ("stacked", "digital", "readout"),
        "hover" => ("stacked", "digital", "hover"),
        "active" => ("stacked", "digital", "active"),
        _ => ("stacked", "digital", "rest"),
    };
    config.appearance.clock.digital_layout = match layout {
        "one-line" => crate::config::ClockLayout::OneLine,
        _ => crate::config::ClockLayout::Stacked,
    };
    config.appearance.clock.mode = match mode {
        "analogue" => crate::config::ClockMode::Analogue,
        "clean" => crate::config::ClockMode::Clean,
        _ => crate::config::ClockMode::Digital,
    };
    let geometry = dock_geometry("bottom-middle", &config.layout);
    let width = 3.0 * ICON + 2.0 * SPACING;
    let target = RenderTarget::new(width, PILL, SCALE);
    HeadlessSurface::render_png(target, |canvas| {
        let slots = [0.0, ICON + SPACING, 2.0 * (ICON + SPACING)];
        draw_pill_backdrop(&config, canvas, &geometry, (0.0, width), &[], &slots);
        let cr = canvas.context();
        let time = DialTime::fixed(12, 0, 0);
        // Volume slot uses the base ring colour in this paint path.
        let (x, y) = icon_xy(&geometry, 0.0);
        let cx = x + ICON / 2.0;
        let cy = y + ICON / 2.0;
        draw_disc(cr, cx, cy, ICON / 2.0, config.disc_paint());
        let colour = paint_of(config.appearance.ring_colours.volume);
        draw_rings(
            cr,
            cx,
            cy,
            (ICON - config.appearance.ring_thickness) / 2.0,
            config.appearance.ring_thickness,
            &[(0.0, 72.0, colour)],
            1.0,
            true,
        );
        draw_glyph(
            cr,
            &config,
            cx,
            cy,
            &config.appearance.icons.volume_high,
            config.fonts.icon_size,
            Paint::new(0.9, 0.9, 0.9, 1.0),
            &config.fonts.family,
            config.appearance.text_shadow.alpha,
            false,
        );
        // Clock slot.
        let (x, y) = icon_xy(&geometry, ICON + SPACING);
        let cx = x + ICON / 2.0;
        let cy = y + ICON / 2.0;
        draw_disc(cr, cx, cy, ICON / 2.0, config.disc_paint());
        match state_kind {
            "hover" => draw_caret_glyph(&config, canvas, cx, cy, 0.0, 1.0),
            "active" => draw_caret_glyph(&config, canvas, cx, cy, std::f64::consts::FRAC_PI_2, 1.0),
            "readout" => {
                let state = ClockState::resting(time.clone()).with_readout("72");
                draw_clock_face(&config, canvas, cx, cy, ICON / 2.0, &state);
            }
            _ => {
                let state = ClockState::resting(time.clone());
                draw_clock_face(&config, canvas, cx, cy, ICON / 2.0, &state);
            }
        }
        // Workspaces slot.
        let (x, y) = icon_xy(&geometry, 2.0 * (ICON + SPACING));
        let cx = x + ICON / 2.0;
        let cy = y + ICON / 2.0;
        draw_disc(cr, cx, cy, ICON / 2.0, config.disc_paint());
        let gc = config.appearance.glyph_colour;
        draw_glyph(
            cr,
            &config,
            cx,
            cy,
            "3",
            config.fonts.label_size,
            paint_of(gc),
            &config.fonts.family,
            config.appearance.text_shadow.alpha,
            false,
        );
    })
}

fn ease_out_cubic(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

fn ease_quad_in_out(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        2.0 * t * t
    } else {
        -1.0 + (4.0 - 2.0 * t) * t
    }
}

fn ease_cubic_in(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * t
}

fn parse_phase_ms(rest: &str) -> f64 {
    rest.rsplit_once("-t")
        .and_then(|(_, tail)| tail.strip_suffix("ms"))
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or(0.0)
}

fn render_dock_panel(config: &DockConfig, rest: &str) -> Result<Vec<u8>, UiError> {
    let geometry = dock_geometry("bottom-middle", &config.layout);
    let phase = parse_phase_ms(rest);
    let pill_anim = config.timing.pill_anim;
    let growth = if rest.starts_with("open-") {
        (phase / pill_anim).clamp(0.0, 1.0)
    } else if phase >= pill_anim {
        0.0
    } else {
        1.0 - ease_cubic_in(phase / pill_anim)
    };
    let entries = vec![entry("volume", 0.0, AppletState::new("volume"))];
    if rest.starts_with("close-") && phase >= pill_anim {
        return render_frame(
            config,
            &geometry,
            ICON,
            PILL,
            (0.0, ICON),
            &entries,
            None,
            None,
        );
    }
    render_frame(
        config,
        &geometry,
        ICON,
        PILL,
        (0.0, ICON),
        &entries,
        Some(PanelSpec::animated("volume", 0.0, growth)),
        None,
    )
}

fn render_overflow_reveal(config: &DockConfig, rest: &str) -> Result<Vec<u8>, UiError> {
    let phase = parse_phase_ms(rest);
    let t = (phase / config.timing.pill_anim).clamp(0.0, 1.0);
    let geometry = dock_geometry("bottom-middle", &config.layout);
    let step = ICON + SPACING;
    let width = 13.0 * ICON + 12.0 * SPACING;
    let overflow_slot = 6.0 * step;
    let visible = [
        "performance",
        "media",
        "wifi",
        "bluetooth",
        "workspaces",
        "keyboard",
    ];
    let hidden = [
        "battery",
        "volume",
        "brightness",
        "screengrab",
        "lockSession",
        "power",
    ];
    let mut entries: Vec<EntrySpec> = visible
        .iter()
        .enumerate()
        .map(|(index, name)| entry(name, index as f64 * step, AppletState::new(name)))
        .collect();
    entries.push(entry(
        "overflow",
        overflow_slot,
        AppletState::new("overflow"),
    ));
    let spread = ease_out_cubic(t);
    let intro = ease_cubic_in(t);
    for (index, name) in hidden.iter().enumerate() {
        let target = overflow_slot + step * (index as f64 + 1.0);
        let slot = overflow_slot + (target - overflow_slot) * spread;
        let mut e = entry(name, slot, AppletState::new(name));
        e.intro = intro;
        entries.push(e);
    }
    let max_end = entries.iter().map(|e| e.slot + ICON).fold(ICON, f64::max);
    let (resting, reveal_angle) = crate::layout::overflow_caret_angles(&geometry);
    let caret_angle = resting + (reveal_angle - resting) * spread;
    let clock_fade = 1.0 - ease_quad_in_out(t);
    render_frame(
        config,
        &geometry,
        width,
        PILL,
        (0.0, max_end.min(width)),
        &entries,
        Some(
            PanelSpec::animated("overflow", overflow_slot, t)
                .with_overflow_icon(clock_fade, caret_angle),
        ),
        None,
    )
}

fn render_overflow_collapse(config: &DockConfig, id: &str) -> Result<Vec<u8>, UiError> {
    let phase = parse_phase_ms(id);
    let slide_ms = config.timing.appear_out_anim.max(config.timing.pill_anim);
    let t = (phase / slide_ms).clamp(0.0, 1.0);
    let geometry = dock_geometry("bottom-middle", &config.layout);
    let step = ICON + SPACING;
    let width = 13.0 * ICON + 12.0 * SPACING;
    let overflow_slot = 6.0 * step;
    let hide_mode = id.starts_with("dock-overflow-hide-");
    let ease = ease_out_cubic(t);
    let intro = 1.0 - ease;
    let (resting, reveal_angle) = crate::layout::overflow_caret_angles(&geometry);
    let caret_t = (phase / config.timing.appear_anim).clamp(0.0, 1.0);
    let caret_angle = reveal_angle + (resting - reveal_angle) * ease_cubic_in(caret_t);
    let mut entries: Vec<EntrySpec> = Vec::new();
    if hide_mode {
        for (index, name) in APP_ORDER.iter().enumerate() {
            let to = step * (index as f64 + 1.0);
            let slot = to * (1.0 - ease);
            let mut e = entry(name, slot, AppletState::new(name));
            e.intro = intro;
            e.suppressed = true;
            entries.push(e);
        }
        entries.push(entry("overflow", 0.0, AppletState::new("overflow")));
    } else {
        let visible = [
            "performance",
            "media",
            "wifi",
            "bluetooth",
            "workspaces",
            "keyboard",
        ];
        entries.extend(
            visible
                .iter()
                .enumerate()
                .map(|(index, name)| entry(name, index as f64 * step, AppletState::new(name))),
        );
        let hidden = [
            "battery",
            "volume",
            "brightness",
            "screengrab",
            "lockSession",
            "power",
        ];
        for (index, name) in hidden.iter().enumerate() {
            let from = overflow_slot + step * (index as f64 + 1.0);
            let slot = from + (overflow_slot - from) * ease;
            let mut e = entry(name, slot, AppletState::new(name));
            e.intro = intro;
            e.suppressed = true;
            entries.push(e);
        }
        entries.push(entry(
            "overflow",
            overflow_slot,
            AppletState::new("overflow"),
        ));
    }
    let max_end = entries.iter().map(|e| e.slot + ICON).fold(ICON, f64::max);
    render_frame(
        config,
        &geometry,
        width,
        PILL,
        (0.0, max_end.min(width)),
        &entries,
        None,
        Some(OverflowVisual::Caret(caret_angle)),
    )
}

fn render_applet_scenario(config: &DockConfig, rest: &str) -> Result<Vec<u8>, UiError> {
    let geometry = dock_geometry("bottom-middle", &config.layout);
    if let Some(name) = rest.strip_suffix("-panel-opening") {
        let entries = vec![entry(name, 0.0, AppletState::new(name))];
        let growth = 150.0 / config.timing.pill_anim;
        return render_frame(
            config,
            &geometry,
            ICON,
            PILL,
            (0.0, ICON),
            &entries,
            Some(PanelSpec::animated(name, 0.0, growth)),
            None,
        );
    }
    if let Some(name) = rest.strip_suffix("-panel-closing") {
        let entries = vec![entry(name, 0.0, AppletState::new(name))];
        let growth = 1.0 - ease_cubic_in(150.0 / config.timing.pill_anim);
        return render_frame(
            config,
            &geometry,
            ICON,
            PILL,
            (0.0, ICON),
            &entries,
            Some(PanelSpec::animated(name, 0.0, growth)),
            None,
        );
    }
    let (name, panel_open, state) = parse_applet(rest);
    let entries = vec![entry(&name, 0.0, state)];
    if panel_open {
        render_frame(
            config,
            &geometry,
            ICON,
            PILL,
            (0.0, ICON),
            &entries,
            Some(PanelSpec::settled(&name, 0.0)),
            None,
        )
    } else if name == "overflow" {
        render_frame(
            config,
            &geometry,
            ICON,
            PILL,
            (0.0, ICON),
            &entries,
            None,
            Some(OverflowVisual::Clock),
        )
    } else {
        render_frame(
            config,
            &geometry,
            ICON,
            PILL,
            (0.0, ICON),
            &entries,
            None,
            None,
        )
    }
}

fn parse_applet(rest: &str) -> (String, bool, AppletState) {
    let names = [
        "performance",
        "battery",
        "media",
        "volume",
        "brightness",
        "screengrab",
        "wifi",
        "bluetooth",
        "workspaces",
        "keyboard",
        "lockSession",
        "power",
    ];
    for name in names {
        if let Some(suffix) = rest.strip_prefix(name) {
            if suffix == "-resting" {
                return (name.to_string(), false, AppletState::new(name));
            }
            if suffix == "-panel-open" {
                return (name.to_string(), true, AppletState::new(name));
            }
            if suffix == "-hover" || suffix == "-pressed" {
                return (name.to_string(), true, AppletState::new(name));
            }
            if name == "performance" {
                let mut state = AppletState::new(name);
                match suffix {
                    "-cpu-0" => state.cpu = 20.0,
                    "-cpu-1" => state.cpu = 60.0,
                    "-cpu-2" => state.cpu = 92.0,
                    "-ram-3" => state.ram = 61.0,
                    "-temperature-4" => {
                        state.temp = Some(55.0);
                        state.gpu_colour = "green".to_string();
                    }
                    "-temperature-5" => {
                        state.temp = None;
                        state.gpu_colour = "none".to_string();
                    }
                    "-readout-10" => {
                        state.temp = Some(67.0);
                        state.gpu_colour = "yellow".to_string();
                    }
                    "-profile-6" | "-profile-7" | "-profile-8" | "-profile-9" => {}
                    _ => return (name.to_string(), false, AppletState::new(name)),
                }
                if suffix.starts_with("-cpu-")
                    || suffix.starts_with("-ram-")
                    || suffix.starts_with("-temperature-")
                    || suffix.starts_with("-readout-")
                    || suffix.starts_with("-profile-")
                {
                    return (name.to_string(), false, state);
                }
            }
            if name == "battery"
                && let Some(index) = suffix.strip_prefix("-variant-")
            {
                let mut state = AppletState::new(name);
                match index {
                    "0" => {
                        state.percentage = 42.0;
                        state.status = "Charging".to_string();
                        state.wattage = Some(45.0);
                    }
                    "1" => {}
                    "2" => {
                        state.percentage = 25.0;
                        state.wattage = Some(7.0);
                    }
                    "3" => {
                        state.percentage = 10.0;
                        state.wattage = Some(6.0);
                    }
                    "4" => {
                        state.percentage = 80.0;
                        state.status = "Full".to_string();
                        state.wattage = Some(0.0);
                    }
                    "5" => {
                        state.percentage = 90.0;
                        state.status = "Charging".to_string();
                        state.wattage = Some(30.0);
                        state.cap = 80.0;
                    }
                    "7" => {
                        state.percentage = 50.0;
                        state.wattage = None;
                    }
                    "8" => {
                        state.percentage = 50.0;
                        state.status = "Discharging".to_string();
                        state.wattage = Some(9.0);
                        state.ring_fill = 0.0;
                    }
                    _ => return (name.to_string(), false, AppletState::new(name)),
                }
                return (name.to_string(), false, state);
            }
            if name == "media"
                && let Some(index) = suffix.strip_prefix("-variant-")
            {
                let mut state = AppletState::new(name);
                let mut panel_open = false;
                match index {
                    "0" => {
                        state.playback = "Stopped".to_string();
                        state.progress = 0.0;
                    }
                    "1" => {
                        state.playback = "Playing".to_string();
                        state.player = "chromium".to_string();
                        state.progress = 0.25;
                    }
                    "2" => {
                        state.playback = "Playing".to_string();
                        state.player = "mpv".to_string();
                        state.progress = 0.72;
                    }
                    "3" => {
                        state.playback = "Paused".to_string();
                        state.player = "chromium".to_string();
                        state.progress = 0.5;
                    }
                    "4" => {
                        state.playback = "Playing".to_string();
                        state.progress = 0.0;
                    }
                    "5" => {
                        state.playback = "Playing".to_string();
                        state.progress = 1.0;
                    }
                    "8" => panel_open = true,
                    _ => return (name.to_string(), false, AppletState::new(name)),
                }
                return (name.to_string(), panel_open, state);
            }
            if name == "wifi" && suffix.starts_with("-wifi") {
                let mut state = AppletState::new(name);
                let trimmed = suffix.trim_start_matches('-');
                let icon = trimmed
                    .rsplit_once('-')
                    .map(|(icon, _)| icon)
                    .unwrap_or(trimmed);
                state.wifi_icon = icon.to_string();
                state.wifi_rate = match trimmed {
                    "wifiConnectedWeak-5" => "down".to_string(),
                    "wifiConnectedFair-6" => "up".to_string(),
                    _ => String::new(),
                };
                return (name.to_string(), false, state);
            }
            if name == "bluetooth" && suffix.starts_with("-bluetooth") {
                let mut state = AppletState::new(name);
                let trimmed = suffix.trim_start_matches('-');
                let icon = trimmed
                    .rsplit_once('-')
                    .map(|(icon, _)| icon)
                    .unwrap_or(trimmed);
                state.bluetooth_icon = icon.to_string();
                return (name.to_string(), false, state);
            }
            if name == "keyboard" {
                match suffix {
                    "-off-0" | "-on-1" => {
                        return (name.to_string(), false, AppletState::new(name));
                    }
                    "-hover-4" => return (name.to_string(), true, AppletState::new(name)),
                    _ => {}
                }
            }
            if name == "lockSession" {
                match suffix {
                    "-resting-0" => {
                        return (name.to_string(), false, AppletState::new(name));
                    }
                    "-hover-1" | "-pressed-2" => {
                        return (name.to_string(), true, AppletState::new(name));
                    }
                    _ => {}
                }
            }
            if name == "power" {
                match suffix {
                    "-resting-0" => {
                        return (name.to_string(), false, AppletState::new(name));
                    }
                    "-hover-1" | "-menu-open-4" => {
                        return (name.to_string(), true, AppletState::new(name));
                    }
                    _ => {}
                }
            }
            if name == "screengrab" {
                if suffix == "-hover-1" {
                    return (name.to_string(), true, AppletState::new(name));
                }
                if suffix == "-idle-0" {
                    return (name.to_string(), false, AppletState::new(name));
                }
                if let Some(index) = suffix.strip_prefix("-recording-") {
                    let mut state = AppletState::new(name);
                    state.recording = true;
                    state.blink = match index {
                        "5" => 0.0,
                        "6" => 600.0,
                        "7" => 1200.0,
                        _ => 0.0,
                    };
                    return (name.to_string(), false, state);
                }
            }
            if name == "volume"
                && let Some(index) = suffix.strip_prefix("-variant-")
            {
                let mut state = AppletState::new(name);
                match index {
                    "9" => state.volume_available = false,
                    "0" => state.volume = 0.0,
                    "1" => state.volume = 25.0,
                    "2" => state.volume = 72.0,
                    "3" => {
                        state.volume = 80.0;
                        state.muted = true;
                    }
                    "4" => {
                        state.volume = 30.0;
                        state.kind = "headset".to_string();
                    }
                    "5" => {
                        state.volume = 45.0;
                        state.kind = "bluetooth".to_string();
                    }
                    "6" => {
                        state.volume = 55.0;
                        state.kind = "usb".to_string();
                    }
                    "7" => {
                        state.volume = 50.0;
                        state.ring_fill = 0.0;
                    }
                    "8" => {
                        state.volume = 64.0;
                        state.ring_fill = 0.0;
                    }
                    _ => {}
                }
                return (name.to_string(), false, state);
            }
            if name == "brightness"
                && let Some(index) = suffix.strip_prefix("-variant-")
            {
                let mut state = AppletState::new(name);
                state.brightness = match index {
                    "0" => 0.0,
                    "1" => 25.0,
                    "2" => 60.0,
                    "3" => 100.0,
                    "4" => {
                        state.ring_fill = 0.0;
                        50.0
                    }
                    "5" => {
                        state.ring_fill = 0.0;
                        80.0
                    }
                    _ => 60.0,
                };
                return (name.to_string(), false, state);
            }
            if name == "workspaces" {
                if suffix == "-variant-11" {
                    return (name.to_string(), false, AppletState::new(name));
                }
                if let Some(pair) = suffix.strip_prefix('-')
                    && let Some((ws, _prev)) = pair.split_once('-')
                    && let Ok(ws) = ws.parse::<u32>()
                {
                    let mut state = AppletState::new(name);
                    state.workspace = ws.clamp(1, 11);
                    return (name.to_string(), false, state);
                }
            }
        }
    }
    (rest.to_string(), false, AppletState::new("performance"))
}

struct AppletOrder;

impl AppletOrder {
    fn visible_for(_show: bool, _geometry: &DockGeometry) -> Vec<&'static str> {
        APP_ORDER
            .iter()
            .copied()
            .filter(|name| !auto_hidden(name))
            .collect()
    }

    fn hidden_for(_show: bool, _geometry: &DockGeometry) -> Vec<&'static str> {
        APP_ORDER
            .iter()
            .copied()
            .filter(|name| auto_hidden(name))
            .collect()
    }
}

fn render_show_expanded(config: &DockConfig) -> Result<Vec<u8>, UiError> {
    let geometry = dock_geometry("bottom-middle", &config.layout);
    let mut names: Vec<&str> = APP_ORDER.to_vec();
    names.push("overflow");
    let count = names.len() as f64;
    let width = count * ICON + (count - 1.0) * SPACING;
    let entries: Vec<EntrySpec> = names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            entry(
                name,
                index as f64 * (ICON + SPACING),
                AppletState::new(name),
            )
        })
        .collect();
    render_frame(
        config,
        &geometry,
        width,
        PILL,
        (0.0, width),
        &entries,
        None,
        Some(OverflowVisual::Clock),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn decode(bytes: &[u8]) -> (i32, i32, Vec<u8>) {
        let surface = cairo::ImageSurface::create_from_png(&mut Cursor::new(bytes)).unwrap();
        let width = surface.width();
        let height = surface.height();
        let stride = surface.stride();
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        surface
            .with_data(|data| {
                for y in 0..height {
                    let row = (y * stride) as usize;
                    rgba.extend_from_slice(&data[row..row + (width * 4) as usize]);
                }
            })
            .unwrap();
        (width, height, rgba)
    }

    #[test]
    fn manifest_captured_dock_scenarios_are_covered() {
        let manifest: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../harness/manifest/scenarios.json"
            ))
            .unwrap(),
        )
        .unwrap();
        let mut captured: Vec<String> = manifest["scenarios"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|scenario| {
                scenario["surface"] == "dock-pill" && scenario["expected"]["status"] == "captured"
            })
            .map(|scenario| scenario["id"].as_str().unwrap().to_string())
            .collect();
        captured.sort();
        let mut listed: Vec<String> = SCENARIOS.iter().map(|id| id.to_string()).collect();
        listed.sort();
        assert_eq!(captured, listed);
    }

    #[test]
    fn captured_dock_scenarios_match_v1_cairo_pixels() {
        for id in SCENARIOS {
            let actual = render_scenario(id).unwrap().unwrap();
            let expected = std::fs::read(format!(
                "{}/../../harness/expected/v1/{id}.png",
                env!("CARGO_MANIFEST_DIR")
            ))
            .unwrap();
            let (expected_w, expected_h, expected_pixels) = decode(&expected);
            let (actual_w, actual_h, actual_pixels) = decode(&actual);
            assert_eq!(
                (actual_w, actual_h),
                (expected_w, expected_h),
                "{id}: dimensions"
            );
            let differing = expected_pixels
                .chunks_exact(4)
                .zip(actual_pixels.chunks_exact(4))
                .filter(|(left, right)| left != right)
                .count();
            assert_eq!(differing, 0, "{id}: differing pixels");
        }
    }
}
