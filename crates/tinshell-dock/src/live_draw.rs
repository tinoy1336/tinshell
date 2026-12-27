//! Live Cairo/Pango drawing for applet panels and icons.
//! Formulas use the shared renderer geometry with live config sizes and backend
//! samples each frame.
use crate::config::{APPLET_BLUETOOTH, APPLET_LOCK_SESSION, APPLET_MEDIA, APPLET_OVERFLOW};

use cairo::{FillRule, FontSlant, FontWeight};
use tinshell_draw::OverlapRing;
use tinshell_draw::{Canvas, LineCapStyle, Paint, Rect};

use crate::clock::{ClockState, draw_clock_face};
use crate::config::{ConfigColour, DockConfig};
use crate::layout::{Axis, DockGeometry};
use crate::panels::panel_pill_geometry;

/// Colour resolved from a battery band.
pub type Rgba = [f64; 4];

pub fn paint_of(colour: ConfigColour) -> Paint {
    colour.paint()
}

pub fn rgba(colour: ConfigColour) -> Rgba {
    [colour.rgb[0], colour.rgb[1], colour.rgb[2], colour.alpha]
}

pub fn rgba_paint(colour: Rgba) -> Paint {
    Paint::new(colour[0], colour[1], colour[2], colour[3])
}

fn disc(canvas: &Canvas, config: &DockConfig, cx: f64, cy: f64, size: f64) {
    canvas.fill_circle(cx, cy, size / 2.0, config.disc_paint());
}

#[allow(clippy::too_many_arguments)]
pub fn draw_glyph_centered(
    config: &DockConfig,
    canvas: &Canvas,
    cx: f64,
    cy: f64,
    text: &str,
    font_size: f64,
    colour: Rgba,
    shadow_alpha: f64,
    bold: bool,
) {
    let cr = canvas.context();
    cr.select_font_face(
        &config.fonts.family,
        FontSlant::Normal,
        if bold {
            FontWeight::Bold
        } else {
            FontWeight::Normal
        },
    );
    cr.set_font_size(font_size);
    let Ok(ext) = cr.text_extents(text) else {
        return;
    };
    let tx = cx - ext.width() / 2.0 - ext.x_bearing();
    let ty = cy - ext.height() / 2.0 - ext.y_bearing();
    if shadow_alpha > 0.0 {
        let sh = config.appearance.text_shadow;
        cr.set_source_rgba(sh.rgb[0], sh.rgb[1], sh.rgb[2], shadow_alpha);
        cr.move_to(tx + sh.offset, ty + sh.offset);
        let _ = cr.show_text(text);
    }
    cr.set_source_rgba(colour[0], colour[1], colour[2], colour[3]);
    cr.move_to(tx, ty);
    let _ = cr.show_text(text);
}

#[allow(clippy::too_many_arguments)]
pub fn draw_rings_at(
    canvas: &Canvas,
    cx: f64,
    cy: f64,
    radius: f64,
    thickness: f64,
    rings: &[(f64, f64, Paint)],
    ring_fill: f64,
) {
    let rf = ring_fill.clamp(0.0, 1.0);
    if rf < 0.001 {
        return;
    }
    for (start, end, colour) in rings {
        let s = start.clamp(0.0, 100.0);
        let e = end.clamp(s, 100.0);
        if e <= s {
            continue;
        }
        canvas.draw_rings(
            cx,
            cy,
            radius,
            thickness,
            &[tinshell_draw::RingSpec {
                start: s,
                end: e,
                colour: *colour,
            }],
            rf,
            LineCapStyle::Round,
        );
    }
}

pub fn battery_level_colour(config: &DockConfig, percentage: f64, status: &str) -> ConfigColour {
    let colours = &config.appearance.ring_colours.battery;
    if status == "Charging" {
        return colours.get("charging").copied().unwrap_or(ConfigColour {
            rgb: [0.3, 0.6, 0.95],
            alpha: 0.9,
        });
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

/// Battery ring bands split at the machine charge limit.
pub fn battery_bands(
    config: &DockConfig,
    percentage: f64,
    status: &str,
    cap: Option<f64>,
) -> Vec<(f64, f64, ConfigColour)> {
    let pct = percentage.clamp(0.0, 100.0);
    let level_band = |end: f64| (0.0, end, battery_level_colour(config, end, status));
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

pub fn wifi_glyph(config: &DockConfig, icon: &str) -> String {
    let icons = &config.appearance.icons;
    match icon {
        "wifiDisabled" => icons.wifi_disabled.clone(),
        "wifiScanningWeak" => icons.wifi_scanning_weak.clone(),
        "wifiScanningFair" => icons.wifi_scanning_fair.clone(),
        "wifiScanningGood" => icons.wifi_scanning_good.clone(),
        "wifiScanningStrong" => icons.wifi_scanning_strong.clone(),
        "wifiConnectedWeak" => icons.wifi_connected_weak.clone(),
        "wifiConnectedFair" => icons.wifi_connected_fair.clone(),
        "wifiConnectedGood" => icons.wifi_connected_good.clone(),
        "wifiConnectedStrong" => icons.wifi_connected_strong.clone(),
        "wifiNoInternetWeak" => icons.wifi_no_internet_weak.clone(),
        "wifiNoInternetFair" => icons.wifi_no_internet_fair.clone(),
        "wifiNoInternetGood" => icons.wifi_no_internet_good.clone(),
        "wifiNoInternetStrong" => icons.wifi_no_internet_strong.clone(),
        other => {
            if other.is_empty() {
                icons.wifi_connected_strong.clone()
            } else {
                other.to_string()
            }
        }
    }
}

pub fn bluetooth_glyph(config: &DockConfig, icon: &str) -> String {
    let icons = &config.appearance.icons;
    match icon {
        "bluetoothDisabled" => icons.bluetooth_disabled.clone(),
        "bluetoothConnected" => icons.bluetooth_connected.clone(),
        "bluetoothIdle" => icons.bluetooth_idle.clone(),
        other => {
            if other.is_empty() {
                icons.bluetooth_idle.clone()
            } else {
                other.to_string()
            }
        }
    }
}

/// Paint the disc and applet content for one icon-sized square.
#[allow(clippy::too_many_arguments)]
pub fn draw_step_icon(
    canvas: &Canvas,
    config: &DockConfig,
    key: &str,
    icon: &crate::live::StepIcon,
    cx: f64,
    cy: f64,
    size: f64,
    ring_fill: f64,
    glyph_fill: f64,
    skip_disc: bool,
) {
    let rf = ring_fill.clamp(0.0, 1.0);
    let gf = glyph_fill.clamp(0.0, 1.0);
    let thickness = config.appearance.ring_thickness;
    let radius = (size - thickness) / 2.0;
    if !skip_disc {
        disc(canvas, config, cx, cy, size);
    }
    match icon {
        crate::live::StepIcon::Performance {
            cpu,
            ram,
            temp,
            gpu_colour,
        } => {
            if rf > 0.001 {
                let ring = &config.appearance.ring_colours.cpu;
                let cpu_colour = if *cpu > config.appearance.thresholds.cpu_high {
                    ring.get("high")
                } else if *cpu > config.appearance.thresholds.cpu_mid {
                    ring.get("mid")
                } else {
                    ring.get("low")
                }
                .copied()
                .unwrap_or(ConfigColour {
                    rgb: [0.3, 0.8, 0.95],
                    alpha: 1.0,
                });
                let ram_colour = config.appearance.ring_colours.ram;
                let rings = [
                    OverlapRing {
                        value: *cpu,
                        colour: paint_of(cpu_colour),
                        radius_offset: 0.0,
                        thickness: None,
                    },
                    OverlapRing {
                        value: *ram,
                        colour: paint_of(ram_colour),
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
            draw_performance_temp(canvas, config, *temp, gpu_colour, cx, cy, gf);
        }
        crate::live::StepIcon::Media {
            progress,
            player,
            playing,
        } => {
            if rf > 0.001 && *progress > 0.001 {
                let mc = config
                    .appearance
                    .ring_colours
                    .media_by_player
                    .get(player)
                    .copied()
                    .unwrap_or(config.appearance.ring_colours.media);
                draw_rings_at(
                    canvas,
                    cx,
                    cy,
                    radius,
                    thickness,
                    &[(0.0, progress * 100.0, paint_of(mc))],
                    rf,
                );
            }
            let glyph = if *playing {
                &config.appearance.icons.media_paused
            } else {
                &config.appearance.icons.media_playing
            };
            draw_glyph_centered(
                config,
                canvas,
                cx,
                cy,
                glyph,
                config.fonts.icon_size,
                [0.9, 0.9, 0.9, gf],
                config.appearance.text_shadow.alpha * gf,
                false,
            );
        }
        crate::live::StepIcon::Wifi {
            glyph,
            down_ring,
            up_ring,
        } => {
            if rf > 0.001 && (*down_ring > 0.0 || *up_ring > 0.0) {
                let down = config
                    .appearance
                    .ring_colours
                    .wifi_rate
                    .get("down")
                    .copied()
                    .unwrap_or(ConfigColour {
                        rgb: [0.38, 0.82, 0.42],
                        alpha: 1.0,
                    });
                let up = config
                    .appearance
                    .ring_colours
                    .wifi_rate
                    .get("up")
                    .copied()
                    .unwrap_or(ConfigColour {
                        rgb: [0.98, 0.67, 0.35],
                        alpha: 1.0,
                    });
                let rings = [
                    OverlapRing {
                        value: *down_ring,
                        colour: paint_of(down),
                        radius_offset: 0.0,
                        thickness: None,
                    },
                    OverlapRing {
                        value: *up_ring,
                        colour: paint_of(up),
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
            draw_glyph_centered(
                config,
                canvas,
                cx,
                cy,
                &wifi_glyph(config, glyph),
                config.fonts.icon_size,
                [gc.rgb[0], gc.rgb[1], gc.rgb[2], gc.alpha * gf],
                config.appearance.text_shadow.alpha * gf,
                false,
            );
        }
        crate::live::StepIcon::Bluetooth {
            glyph,
            down_ring,
            up_ring,
        } => {
            let connected = glyph.as_str() == "bluetoothConnected";
            if rf > 0.001 && connected && (*down_ring > 0.0 || *up_ring > 0.0) {
                let down = config
                    .appearance
                    .ring_colours
                    .bluetooth_rate
                    .get("down")
                    .copied()
                    .unwrap_or(ConfigColour {
                        rgb: [0.54, 0.71, 0.97],
                        alpha: 1.0,
                    });
                let up = config
                    .appearance
                    .ring_colours
                    .bluetooth_rate
                    .get("up")
                    .copied()
                    .unwrap_or(ConfigColour {
                        rgb: [0.72, 0.55, 0.95],
                        alpha: 1.0,
                    });
                let rings = [
                    OverlapRing {
                        value: *down_ring,
                        colour: paint_of(down),
                        radius_offset: 0.0,
                        thickness: None,
                    },
                    OverlapRing {
                        value: *up_ring,
                        colour: paint_of(up),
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
            let gc = if connected {
                config
                    .appearance
                    .ring_colours
                    .volume_by_type
                    .get(APPLET_BLUETOOTH)
                    .copied()
                    .unwrap_or(ConfigColour {
                        rgb: [0.54, 0.71, 0.97],
                        alpha: 1.0,
                    })
            } else {
                config.appearance.glyph_colour
            };
            draw_glyph_centered(
                config,
                canvas,
                cx,
                cy,
                &bluetooth_glyph(config, glyph),
                config.fonts.icon_size,
                [gc.rgb[0], gc.rgb[1], gc.rgb[2], gc.alpha * gf],
                config.appearance.text_shadow.alpha * gf,
                false,
            );
        }
        crate::live::StepIcon::Screengrab {
            recording,
            blink_ms,
            elapsed,
        } => {
            if *recording {
                let rc = config.appearance.recording_colour;
                let attention = 0.5
                    + 0.5
                        * (std::f64::consts::TAU * blink_ms
                            / config.timing.recording_blink.max(1.0))
                        .sin();
                let gc = config.appearance.glyph_colour;
                let pulse = gc.alpha * gf * (0.3 + 0.7 * attention);
                draw_glyph_centered(
                    config,
                    canvas,
                    cx,
                    cy,
                    &config.appearance.icons.screengrab_recording,
                    config.fonts.icon_size,
                    [rc.rgb[0], rc.rgb[1], rc.rgb[2], pulse],
                    config.appearance.text_shadow.alpha * gf,
                    false,
                );
                let pt = config.appearance.pct_text_colour;
                let cr = canvas.context();
                cr.select_font_face(&config.fonts.family, FontSlant::Normal, FontWeight::Normal);
                cr.set_font_size(config.fonts.label_size);
                if let Ok(ext) = cr.text_extents(elapsed) {
                    cr.set_source_rgba(pt.rgb[0], pt.rgb[1], pt.rgb[2], pt.alpha * gf);
                    cr.move_to(
                        cx - ext.width() / 2.0 - ext.x_bearing(),
                        cy + size / 2.0 - 5.0 - ext.height() / 2.0 - ext.y_bearing(),
                    );
                    let _ = cr.show_text(elapsed);
                }
            } else {
                let gc = config.appearance.glyph_colour;
                draw_glyph_centered(
                    config,
                    canvas,
                    cx,
                    cy,
                    &config.appearance.icons.screengrab_idle,
                    config.fonts.icon_size,
                    [gc.rgb[0], gc.rgb[1], gc.rgb[2], gc.alpha * gf],
                    config.appearance.text_shadow.alpha * gf,
                    false,
                );
            }
        }
        crate::live::StepIcon::Keyboard => {
            let gc = config.appearance.glyph_colour;
            draw_glyph_centered(
                config,
                canvas,
                cx,
                cy,
                &config.appearance.icons.keyboard_show,
                config.fonts.icon_size,
                [gc.rgb[0], gc.rgb[1], gc.rgb[2], gc.alpha * gf],
                config.appearance.text_shadow.alpha * gf,
                false,
            );
        }
        crate::live::StepIcon::LockSession {
            inhibit,
            dnd_enabled,
        } => {
            let glyph = config
                .appearance
                .icons
                .lock_session_disc_glyph(*inhibit, *dnd_enabled);
            let colour = config.lock_session_disc_colour(*inhibit, *dnd_enabled);
            draw_glyph_centered(
                config,
                canvas,
                cx,
                cy,
                glyph,
                config.fonts.icon_size,
                [
                    colour.rgb[0],
                    colour.rgb[1],
                    colour.rgb[2],
                    colour.alpha * gf,
                ],
                config.appearance.text_shadow.alpha * gf,
                false,
            );
        }
        crate::live::StepIcon::Power { uptime } => {
            let sh = config.appearance.text_shadow;
            if let Some(text) = uptime {
                let ut = config.appearance.uptime_text_colour;
                draw_glyph_centered(
                    config,
                    canvas,
                    cx,
                    cy,
                    text,
                    config.fonts.label_size,
                    [ut.rgb[0], ut.rgb[1], ut.rgb[2], ut.alpha * gf],
                    sh.alpha * gf,
                    false,
                );
            } else {
                let gc = config.appearance.glyph_colour;
                draw_glyph_centered(
                    config,
                    canvas,
                    cx,
                    cy,
                    &config.appearance.icons.shutdown,
                    config.fonts.icon_size,
                    [gc.rgb[0], gc.rgb[1], gc.rgb[2], gc.alpha * gf],
                    sh.alpha * gf,
                    false,
                );
            }
        }
        crate::live::StepIcon::Overflow {
            clock_fade,
            caret_angle,
            clock,
            recording_pulse,
        } => {
            draw_overflow_icon(
                canvas,
                config,
                cx,
                cy,
                size,
                rf,
                *clock_fade,
                *caret_angle,
                clock,
                *recording_pulse,
            );
        }
        crate::live::StepIcon::None => {
            let _ = key;
        }
    }
}

fn draw_performance_temp(
    canvas: &Canvas,
    config: &DockConfig,
    temp: Option<f64>,
    gpu_colour: &str,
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
        .get(gpu_colour)
        .copied()
        .map(paint_of)
        .unwrap_or(Paint::new(0.95, 0.95, 0.95, 0.9));
    let a = colour.a * alpha;
    let num = match temp {
        Some(value) => format!("{}", value.round()),
        None => "0".to_string(),
    };
    let deg = "°";
    cr.select_font_face(&config.fonts.family, FontSlant::Normal, FontWeight::Normal);
    cr.set_font_size(config.fonts.label_size);
    let Ok(num_ext) = cr.text_extents(&num) else {
        return;
    };
    let num_x = cx - num_ext.width() / 2.0 - num_ext.x_bearing() - 1.0;
    let num_y = cy - num_ext.height() / 2.0 - num_ext.y_bearing();
    cr.set_source_rgba(sh.rgb[0], sh.rgb[1], sh.rgb[2], a * sh.alpha);
    cr.move_to(num_x + sh.offset, num_y + sh.offset);
    let _ = cr.show_text(&num);
    cr.set_source_rgba(colour.r, colour.g, colour.b, a);
    cr.move_to(num_x, num_y);
    let _ = cr.show_text(&num);
    cr.set_font_size(config.fonts.degree_size);
    cr.set_source_rgba(sh.rgb[0], sh.rgb[1], sh.rgb[2], a * sh.alpha);
    cr.move_to(num_x + num_ext.width() + 1.0, num_y - 1.0);
    let _ = cr.show_text(deg);
    cr.set_source_rgba(colour.r, colour.g, colour.b, a);
    cr.move_to(num_x + num_ext.width(), num_y - 2.0);
    let _ = cr.show_text(deg);
}

#[allow(clippy::too_many_arguments)]
pub fn draw_overflow_icon(
    canvas: &Canvas,
    config: &DockConfig,
    cx: f64,
    cy: f64,
    size: f64,
    ring_fill: f64,
    clock_fade: f64,
    caret_angle: f64,
    clock: &ClockState,
    recording_pulse: Option<f64>,
) {
    let rf = ring_fill.clamp(0.0, 1.0);
    let clock_on = config.appearance.clock.enabled && clock_fade > 0.001 && rf > 0.001;
    let caret_fade = if clock_on { 1.0 - clock_fade } else { 1.0 };
    crate::clock::draw_caret_glyph_pulse(
        config,
        canvas,
        cx,
        cy,
        caret_angle,
        rf * caret_fade,
        recording_pulse,
    );
    if clock_on {
        let mut state = clock.clone();
        state.fade = clock_fade * rf;
        state.recording_pulse = recording_pulse;
        draw_clock_face(config, canvas, cx, cy, size / 2.0, &state);
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_continuous_panel(
    canvas: &Canvas,
    config: &DockConfig,
    geometry: &DockGeometry,
    slot: f64,
    value: f64,
    growth: f64,
    mut draw_icon: impl FnMut(&Canvas, f64, f64, f64, f64, bool),
) {
    let icon_size = config.layout.icon_size;
    let pill_height = config.layout.pill_height;
    let growth = growth.clamp(0.0, 1.0);
    let oh = (icon_size + growth * (pill_height - icon_size)).round();
    let pill = panel_pill_geometry(config, geometry, growth, value, 0.0, 100.0);
    let top = if geometry.grow_dir < 0 {
        pill_height - oh
    } else {
        0.0
    };
    let radius = icon_size / 2.0;
    let cx = icon_size / 2.0;
    let icon_in_pill = pill.icon_centre_y - top;
    let centre_local = if geometry.grow_dir < 0 {
        icon_in_pill
    } else {
        oh - icon_in_pill
    };
    let recording = cairo::RecordingSurface::create(
        cairo::Content::ColorAlpha,
        Some(cairo::Rectangle::new(0.0, 0.0, icon_size, oh)),
    )
    .unwrap();
    {
        let cr = cairo::Context::new(&recording).unwrap();
        let local = Canvas::new(&cr);
        let cr = local.context();
        let semi = radius;
        let cap_bottom = oh - semi;
        let disc_top = centre_local - semi;
        let _ = cr.save();
        if oh < pill_height {
            cr.rectangle(0.0, 0.0, icon_size, oh);
            cr.clip();
        }
        if disc_top > 0.5 {
            cr.new_path();
            cr.move_to(cx - semi, semi);
            cr.arc(
                cx,
                semi,
                semi,
                std::f64::consts::PI,
                2.0 * std::f64::consts::PI,
            );
            cr.line_to(cx + semi, centre_local);
            cr.arc_negative(cx, centre_local, semi, 0.0, std::f64::consts::PI);
            cr.close_path();
            let track = config.backdrop_lift();
            cr.set_source_rgba(track.r, track.g, track.b, track.a);
            let _ = cr.fill();
        }
        cr.new_path();
        cr.move_to(cx - semi, centre_local);
        cr.arc(
            cx,
            centre_local,
            semi,
            std::f64::consts::PI,
            2.0 * std::f64::consts::PI,
        );
        cr.line_to(cx + semi, cap_bottom);
        cr.arc(cx, cap_bottom, semi, 0.0, std::f64::consts::PI);
        cr.close_path();
        let disc_paint = config.disc_paint();
        cr.set_source_rgba(disc_paint.r, disc_paint.g, disc_paint.b, disc_paint.a);
        let _ = cr.fill();
        let _ = cr.restore();
    }
    let cr = canvas.context();
    let _ = cr.save();
    match geometry.grow_axis {
        Axis::Y => {
            cr.translate(slot, top);
            if geometry.grow_dir > 0 {
                cr.translate(0.0, oh);
                cr.scale(1.0, -1.0);
            }
        }
        Axis::X => {
            if geometry.grow_dir < 0 {
                cr.transform(cairo::Matrix::new(0.0, 1.0, 1.0, 0.0, top, slot));
            } else {
                cr.transform(cairo::Matrix::new(0.0, 1.0, -1.0, 0.0, top + oh, slot));
            }
        }
    }
    let _ = cr.set_source_surface(&recording, 0.0, 0.0);
    let _ = cr.paint();
    let _ = cr.restore();
    let (ix, iy) = match geometry.grow_axis {
        Axis::Y => (slot, pill.icon_top_y),
        Axis::X => (pill.icon_top_y, slot),
    };
    let rf = crate::live::ring_fill_for(config, geometry, pill.oh, value);
    crate::render::paint_widget(canvas, ix, iy, icon_size, icon_size, |local| {
        draw_icon(local, icon_size / 2.0, icon_size / 2.0, icon_size, rf, true);
    });
}

pub fn step_option_positions(
    config: &DockConfig,
    geometry: &DockGeometry,
    count: usize,
) -> Vec<f64> {
    let n = count.saturating_sub(1).max(1) as f64;
    (0..count)
        .map(|index| crate::panels::value_to_icon_centre_y(config, geometry, index as f64, 0.0, n))
        .collect()
}

fn step_pill_track(canvas: &Canvas, config: &DockConfig, top_y: f64, oh: f64, icon_centre: f64) {
    let icon_size = config.layout.icon_size;
    let cx = icon_size / 2.0;
    let semi = icon_size / 2.0;
    let cap_bottom = top_y + oh - semi;
    let track = config.backdrop_lift();
    let cr = canvas.context();
    let _ = cr.save();
    cr.new_path();
    cr.rectangle(0.0, top_y, icon_size, oh);
    cr.set_fill_rule(FillRule::EvenOdd);
    cr.new_sub_path();
    cr.arc(cx, icon_centre, semi, 0.0, std::f64::consts::TAU);
    cr.clip();
    cr.set_fill_rule(FillRule::Winding);
    cr.new_path();
    cr.rectangle(
        cx - semi,
        top_y + semi,
        2.0 * semi,
        icon_centre - top_y - semi,
    );
    cr.new_sub_path();
    cr.arc(cx, top_y + semi, semi, 0.0, std::f64::consts::TAU);
    cr.set_source_rgba(track.r, track.g, track.b, track.a);
    let _ = cr.fill();
    cr.new_path();
    cr.rectangle(cx - semi, icon_centre, 2.0 * semi, cap_bottom - icon_centre);
    cr.new_sub_path();
    cr.arc(cx, cap_bottom, semi, 0.0, std::f64::consts::TAU);
    let _ = cr.fill();
    let _ = cr.restore();
}

/// Clip to the grown segment of the pill, including its rounded leading cap.
fn clip_grown_step_pill(
    cr: &cairo::Context,
    geometry: &DockGeometry,
    icon_size: f64,
    top: f64,
    oh: f64,
) {
    use std::f64::consts::PI;
    let semi = icon_size / 2.0;
    cr.new_path();
    match geometry.grow_axis {
        Axis::Y => {
            let cx = semi;
            if geometry.grow_dir < 0 {
                let cap = top + semi;
                cr.move_to(cx - semi, top + oh);
                cr.line_to(cx - semi, cap);
                cr.arc(cx, cap, semi, PI, 2.0 * PI);
                cr.line_to(cx + semi, top + oh);
            } else {
                let cap = top + oh - semi;
                cr.move_to(cx - semi, top);
                cr.line_to(cx - semi, cap);
                cr.arc_negative(cx, cap, semi, PI, 0.0);
                cr.line_to(cx + semi, top);
            }
        }
        Axis::X => {
            if geometry.grow_dir < 0 {
                let cap = top + semi;
                cr.move_to(top + oh, 0.0);
                cr.line_to(cap, 0.0);
                cr.arc_negative(cap, semi, semi, -PI / 2.0, -1.5 * PI);
                cr.line_to(top + oh, icon_size);
            } else {
                let cap = top + oh - semi;
                cr.move_to(top, 0.0);
                cr.line_to(cap, 0.0);
                cr.arc(cap, semi, semi, -PI / 2.0, PI / 2.0);
                cr.line_to(top, icon_size);
            }
        }
    }
    cr.close_path();
}

#[allow(clippy::too_many_arguments)]
pub fn draw_step_emojis(
    canvas: &Canvas,
    config: &DockConfig,
    geometry: &DockGeometry,
    options: &[(String, ConfigColour)],
    skip_step0: bool,
    fade: f64,
    clip: Option<(f64, f64)>,
    curved: bool,
    spin_index: Option<usize>,
    spin_angle: f64,
) {
    let horizontal = geometry.grow_axis == Axis::X;
    let icon_size = config.layout.icon_size;
    let pill_height = config.layout.pill_height;
    let (w, h) = if horizontal {
        (pill_height, icon_size)
    } else {
        (icon_size, pill_height)
    };
    let fade = fade.clamp(0.0, 1.0);
    if fade <= 0.001 {
        return;
    }
    let cr = canvas.context();
    let _ = cr.save();
    if let Some((clip_top, clip_h)) = clip {
        if curved {
            clip_grown_step_pill(cr, geometry, icon_size, clip_top, clip_h);
        } else if horizontal {
            cr.rectangle(clip_top, 0.0, clip_h, h);
        } else {
            cr.rectangle(0.0, clip_top, w, clip_h);
        }
        cr.clip();
    }
    let positions = step_option_positions(config, geometry, options.len());
    cr.select_font_face(&config.fonts.family, FontSlant::Normal, FontWeight::Normal);
    cr.set_font_size(config.fonts.icon_size);
    let sh = config.appearance.text_shadow;
    for (index, (emoji, colour)) in options.iter().enumerate() {
        if skip_step0 && index == 0 {
            continue;
        }
        let pos = positions.get(index).copied().unwrap_or(0.0);
        let Ok(ext) = cr.text_extents(emoji) else {
            continue;
        };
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
        let rotating = spin_index == Some(index) && spin_angle.abs() > 0.001;
        let _ = cr.save();
        if rotating {
            let rcx = tx + ext.x_bearing() + ext.width() / 2.0;
            let rcy = ty + ext.y_bearing() + ext.height() / 2.0;
            cr.translate(rcx, rcy);
            cr.rotate(-spin_angle);
            cr.translate(-rcx, -rcy);
        }
        cr.set_source_rgba(sh.rgb[0], sh.rgb[1], sh.rgb[2], 0.4 * fade);
        cr.move_to(tx + sh.offset, ty + sh.offset);
        let _ = cr.show_text(emoji);
        cr.set_source_rgba(
            colour.rgb[0],
            colour.rgb[1],
            colour.rgb[2],
            colour.alpha.max(0.9) * fade,
        );
        cr.move_to(tx, ty);
        let _ = cr.show_text(emoji);
        let _ = cr.restore();
    }
    let _ = cr.restore();
}

#[allow(clippy::too_many_arguments)]
pub fn draw_step_panel(
    canvas: &Canvas,
    config: &DockConfig,
    geometry: &DockGeometry,
    slot: f64,
    display: f64,
    count: usize,
    growth: f64,
    options: &[(String, ConfigColour)],
    skip_step0: bool,
    icon: &crate::live::StepIcon,
    key: &str,
    spin_index: Option<usize>,
    spin_angle: f64,
    glyph_reveal: crate::render::StepGlyphReveal,
) {
    let icon_size = config.layout.icon_size;
    let pill_height = config.layout.pill_height;
    let growth = growth.clamp(0.0, 1.0);
    let oh = (icon_size + growth * (pill_height - icon_size)).round();
    let top = if geometry.grow_dir < 0 {
        pill_height - oh
    } else {
        0.0
    };
    let n = count.saturating_sub(1).max(1) as f64;
    let centre = crate::panels::value_to_icon_centre_y(config, geometry, display, 0.0, n);
    let target_iy = (centre - icon_size / 2.0).round();
    let dock_icon_top = if geometry.grow_dir < 0 {
        pill_height - icon_size
    } else {
        0.0
    };
    let lead = if geometry.grow_dir < 0 {
        top
    } else {
        top + oh - icon_size
    };
    let iy140 = if geometry.grow_dir < 0 {
        target_iy.max(lead)
    } else {
        target_iy.min(lead)
    };
    let icon_top = top
        + if geometry.grow_dir < 0 {
            (iy140 - lead).round()
        } else {
            iy140.round()
        };
    let icon_local = icon_top - top;
    let centre_local = if geometry.grow_dir < 0 {
        icon_local + icon_size / 2.0
    } else {
        oh - (icon_local + icon_size / 2.0)
    };
    let recording = cairo::RecordingSurface::create(
        cairo::Content::ColorAlpha,
        Some(cairo::Rectangle::new(0.0, 0.0, icon_size, oh)),
    )
    .unwrap();
    {
        let cr = cairo::Context::new(&recording).unwrap();
        let local = Canvas::new(&cr);
        step_pill_track(&local, config, 0.0, oh, centre_local);
    }
    let cr = canvas.context();
    let _ = cr.save();
    match geometry.grow_axis {
        Axis::Y => {
            cr.translate(slot, top);
            if geometry.grow_dir > 0 {
                cr.translate(0.0, oh);
                cr.scale(1.0, -1.0);
            }
        }
        Axis::X => {
            if geometry.grow_dir < 0 {
                cr.transform(cairo::Matrix::new(0.0, 1.0, 1.0, 0.0, top, slot));
            } else {
                cr.transform(cairo::Matrix::new(0.0, 1.0, -1.0, 0.0, top + oh, slot));
            }
        }
    }
    let _ = cr.set_source_surface(&recording, 0.0, 0.0);
    let _ = cr.paint();
    let _ = cr.restore();

    let same_as_step0 = matches!(key, APPLET_MEDIA);
    let same_as_option0 = same_as_step0 && display.round() <= 0.0;
    let lock_same_option0 = key == APPLET_LOCK_SESSION
        && display.round() <= 0.0
        && options.first().is_some_and(|(glyph, colour)| match icon {
            crate::live::StepIcon::LockSession {
                inhibit,
                dnd_enabled,
            } => config.lock_session_option_matches_disc(*inhibit, *dnd_enabled, glyph, *colour),
            _ => false,
        });
    let v1_reference = glyph_reveal == crate::render::StepGlyphReveal::V1Reference;
    // Live panels retract the ring from panel growth even when the selected
    // circle stays on option 0, where the glyph itself must stay opaque.
    let ring_fill = if v1_reference && same_as_option0 {
        1.0
    } else {
        1.0 - growth
    };
    // A same-glyph, same-colour leading option stays opaque; changed glyphs
    // or colours crossfade with the applet's own fading icon.
    let glyph_fill = if same_as_option0 || lock_same_option0 {
        1.0
    } else {
        1.0 - growth
    };
    let skip0 = (same_as_option0 && geometry.grow_axis == Axis::Y && skip_step0)
        || (lock_same_option0 && skip_step0);
    let (ix, iy) = match geometry.grow_axis {
        Axis::Y => (slot, icon_top),
        Axis::X => (icon_top, slot),
    };
    let settled_overflow = key == APPLET_OVERFLOW && growth >= 0.999;
    let (disc_icon, draw_glyph) = if settled_overflow {
        (&crate::live::StepIcon::None, false)
    } else {
        (icon, glyph_fill > 0.001)
    };
    crate::render::paint_widget(canvas, ix, iy, icon_size, icon_size, |local| {
        draw_step_icon(
            local,
            config,
            key,
            disc_icon,
            icon_size / 2.0,
            icon_size / 2.0,
            icon_size,
            ring_fill,
            0.0,
            false,
        );
    });
    if draw_glyph {
        let glyph_top = dock_icon_top;
        let (gx, gy) = match geometry.grow_axis {
            Axis::Y => (slot, glyph_top),
            Axis::X => (glyph_top, slot),
        };
        crate::render::paint_widget(canvas, gx, gy, icon_size, icon_size, |local| {
            draw_step_icon(
                local,
                config,
                key,
                icon,
                icon_size / 2.0,
                icon_size / 2.0,
                icon_size,
                0.0,
                glyph_fill,
                true,
            );
        });
    }
    let (pill_x, pill_y, pill_w, pill_h) = match geometry.grow_axis {
        Axis::Y => (slot, 0.0, icon_size, pill_height),
        Axis::X => (0.0, slot, pill_height, icon_size),
    };
    let (glyph_fade, curved) = match glyph_reveal {
        crate::render::StepGlyphReveal::V1Reference => (growth, false),
        crate::render::StepGlyphReveal::Curved => (growth, true),
    };
    crate::render::paint_widget(canvas, pill_x, pill_y, pill_w, pill_h, |local| {
        draw_step_emojis(
            local,
            config,
            geometry,
            options,
            skip0,
            glyph_fade,
            if oh < pill_height {
                Some((top, oh))
            } else {
                None
            },
            curved,
            spin_index,
            spin_angle,
        );
    });
    let _ = (dock_icon_top, iy140);
}

/// Draw one closed icon for a step applet.
#[allow(clippy::too_many_arguments)]
pub fn draw_closed_step_icon(
    canvas: &Canvas,
    config: &DockConfig,
    key: &str,
    icon: &crate::live::StepIcon,
    cx: f64,
    cy: f64,
    size: f64,
    ring_fill: f64,
) {
    draw_step_icon(
        canvas, config, key, icon, cx, cy, size, ring_fill, ring_fill, false,
    );
}

/// Stub used by tests for the capture overlay geometry.
pub fn overlay_rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
    Rect::new(x, y, width, height)
}

/// Draw a rounded rectangle with the given radius.
pub fn rounded_rect(canvas: &Canvas, rect: Rect, radius: f64, colour: Paint) {
    canvas.rounded_rect_path(rect, tinshell_draw::CornerRadii::uniform(radius));
    let cr = canvas.context();
    cr.set_source_rgba(colour.r, colour.g, colour.b, colour.a);
    let _ = cr.fill();
}

/// Draw a border ring with a given line width.
pub fn stroke_rounded_rect(canvas: &Canvas, rect: Rect, radius: f64, width: f64, colour: Paint) {
    let cr = canvas.context();
    let r = radius.min(rect.width / 2.0).min(rect.height / 2.0);
    cr.new_path();
    cr.arc(
        rect.x + r,
        rect.y + r,
        r,
        std::f64::consts::PI,
        1.5 * std::f64::consts::PI,
    );
    cr.arc(
        rect.x + rect.width - r,
        rect.y + r,
        r,
        1.5 * std::f64::consts::PI,
        2.0 * std::f64::consts::PI,
    );
    cr.arc(
        rect.x + rect.width - r,
        rect.y + rect.height - r,
        r,
        0.0,
        0.5 * std::f64::consts::PI,
    );
    cr.arc(
        rect.x + r,
        rect.y + rect.height - r,
        r,
        0.5 * std::f64::consts::PI,
        std::f64::consts::PI,
    );
    cr.close_path();
    cr.set_line_width(width);
    cr.set_source_rgba(colour.r, colour.g, colour.b, colour.a);
    let _ = cr.stroke();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DockConfig;
    use crate::layout::dock_geometry;
    use crate::render::StepGlyphReveal;

    fn max_alpha_in(bytes: &[u8], width: usize, x0: usize, x1: usize, y0: usize, y1: usize) -> u8 {
        let mut max = 0u8;
        for y in y0..y1 {
            for x in x0..x1 {
                max = max.max(bytes[(y * width + x) * 4 + 3]);
            }
        }
        max
    }

    fn render_step_options(reveal: StepGlyphReveal, growth: f64, label: &str) -> Vec<u8> {
        let config = DockConfig::default();
        let geometry = dock_geometry("bottom-middle", &config.layout);
        let options = vec![(
            label.to_string(),
            crate::config::ConfigColour {
                rgb: [1.0, 1.0, 1.0],
                alpha: 1.0,
            },
        )];
        let (surface, cr) = Canvas::new_surface(34, 140).unwrap();
        let canvas = Canvas::new(&cr);
        canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
        draw_step_panel(
            &canvas,
            &config,
            &geometry,
            0.0,
            0.0,
            1,
            growth,
            &options,
            false,
            &crate::live::StepIcon::None,
            "performance",
            None,
            0.0,
            reveal,
        );
        surface.flush();
        let mut bytes = Vec::new();
        surface
            .with_data(|data| bytes.extend_from_slice(data))
            .unwrap();
        bytes
    }

    fn count_step_pixels(
        geometry: &DockGeometry,
        key: &str,
        icon: &crate::live::StepIcon,
        display: f64,
        growth: f64,
        reveal: StepGlyphReveal,
    ) -> (usize, usize) {
        let config = DockConfig::default();
        let (w, h) = match geometry.grow_axis {
            Axis::Y => (34u32, 140u32),
            Axis::X => (140u32, 34u32),
        };
        let options = vec![
            (
                String::new(),
                crate::config::ConfigColour {
                    rgb: [0.92, 0.92, 0.92],
                    alpha: 0.8,
                },
            );
            4
        ];
        let (surface, cr) = Canvas::new_surface(w as i32, h as i32).unwrap();
        let canvas = Canvas::new(&cr);
        canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
        draw_step_panel(
            &canvas,
            &config,
            geometry,
            0.0,
            display,
            options.len(),
            growth,
            &options,
            true,
            icon,
            key,
            None,
            0.0,
            reveal,
        );
        surface.flush();
        let mut colored = 0usize;
        let mut white = 0usize;
        surface
            .with_data(|data| {
                let stride = surface.stride() as usize;
                for y in 0..h as usize {
                    for x in 0..w as usize {
                        let i = y * stride + x * 4;
                        let b = u32::from(data[i]);
                        let g = u32::from(data[i + 1]);
                        let r = u32::from(data[i + 2]);
                        let a = u32::from(data[i + 3]);
                        if a > 20 && r.max(g).max(b) - r.min(g).min(b) > 40 {
                            colored += 1;
                        }
                        if a > 150
                            && r > 180
                            && g > 180
                            && b > 180
                            && r.max(g).max(b) - r.min(g).min(b) < 20
                        {
                            white += 1;
                        }
                    }
                }
            })
            .unwrap();
        (colored, white)
    }

    #[test]
    fn media_option0_ring_retracts_with_panel_growth_while_glyph_stays_opaque() {
        let config = DockConfig::default();
        let media = crate::live::StepIcon::Media {
            progress: 0.5,
            player: String::new(),
            playing: true,
        };
        for position in ["top-right", "bottom-left", "right-middle", "left-top"] {
            let geometry = dock_geometry(position, &config.layout);
            let (ring0, glyph0) = count_step_pixels(
                &geometry,
                "media",
                &media,
                0.0,
                0.0,
                StepGlyphReveal::Curved,
            );
            let (ring_half, glyph_half) = count_step_pixels(
                &geometry,
                "media",
                &media,
                0.0,
                0.5,
                StepGlyphReveal::Curved,
            );
            let (ring_full, glyph_full) = count_step_pixels(
                &geometry,
                "media",
                &media,
                0.0,
                1.0,
                StepGlyphReveal::Curved,
            );
            assert!(
                ring0 > ring_half,
                "{position}: option 1 ring did not retract"
            );
            assert!(
                ring_half > 0 && ring_full == 0,
                "{position}: ring counts {ring0}/{ring_half}/{ring_full}"
            );
            assert!(glyph0 > 0 && glyph_half > 0 && glyph_full > 0);
            assert!(
                glyph_full * 4 >= glyph0 * 3,
                "{position}: option 1 glyph faded with the ring: {glyph0}/{glyph_half}/{glyph_full}"
            );
            let (ring_legacy, _) = count_step_pixels(
                &geometry,
                "media",
                &media,
                0.0,
                0.5,
                StepGlyphReveal::V1Reference,
            );
            assert_eq!(
                ring_legacy, ring0,
                "{position}: reference frames keep the legacy full ring"
            );
        }
    }

    #[test]
    fn moving_option_selection_keeps_ring_and_glyph_following_growth() {
        let config = DockConfig::default();
        let media = crate::live::StepIcon::Media {
            progress: 0.5,
            player: String::new(),
            playing: true,
        };
        for position in ["top-right", "bottom-middle", "right-middle", "left-middle"] {
            let geometry = dock_geometry(position, &config.layout);
            let (ring0, glyph0) = count_step_pixels(
                &geometry,
                "media",
                &media,
                2.0,
                0.0,
                StepGlyphReveal::Curved,
            );
            let (ring_half, _) = count_step_pixels(
                &geometry,
                "media",
                &media,
                2.0,
                0.5,
                StepGlyphReveal::Curved,
            );
            let (ring_full, glyph_full) = count_step_pixels(
                &geometry,
                "media",
                &media,
                2.0,
                1.0,
                StepGlyphReveal::Curved,
            );
            assert!(ring0 > ring_half && ring_half > 0 && ring_full == 0);
            assert!(
                glyph0 > 0 && glyph_full == 0,
                "{position}: moving selection keeps v1 glyph fade"
            );
        }
    }

    #[test]
    fn applet_glyph_stays_anchored_while_step_disc_animates() {
        let config = DockConfig::default();
        let geometry = dock_geometry("bottom-middle", &config.layout);
        let w = config.layout.icon_size as i32;
        let h = config.layout.pill_height as i32;
        let centroid =
            |key: &str, icon: &crate::live::StepIcon, display: f64, growth: f64| -> f64 {
                let (surface, cr) = Canvas::new_surface(w, h).unwrap();
                let canvas = Canvas::new(&cr);
                canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
                let colour = crate::config::ConfigColour {
                    rgb: [1.0, 1.0, 1.0],
                    alpha: 1.0,
                };
                let options = vec![(String::new(), colour); 4];
                draw_step_panel(
                    &canvas,
                    &config,
                    &geometry,
                    0.0,
                    display,
                    options.len(),
                    growth,
                    &options,
                    matches!(key, "media"),
                    icon,
                    key,
                    None,
                    0.0,
                    StepGlyphReveal::Curved,
                );
                surface.flush();
                let mut sum = 0.0;
                let mut count = 0usize;
                surface
                    .with_data(|data| {
                        let stride = surface.stride() as usize;
                        for y in 0..h as usize {
                            for x in 0..w as usize {
                                let i = y * stride + x * 4;
                                let b = u32::from(data[i]);
                                let g = u32::from(data[i + 1]);
                                let r = u32::from(data[i + 2]);
                                let a = u32::from(data[i + 3]);
                                if a > 60 && r > 60 && g > 60 && b > 60 {
                                    sum += y as f64;
                                    count += 1;
                                }
                            }
                        }
                    })
                    .unwrap();
                assert!(
                    count > 0,
                    "glyph missing for {key} display={display} growth={growth}"
                );
                sum / count as f64
            };
        let media = crate::live::StepIcon::Media {
            progress: 0.0,
            player: String::new(),
            playing: true,
        };
        let baseline = centroid("media", &media, 0.0, 1.0);
        for display in [0.15, 0.3, 0.45] {
            let y = centroid("media", &media, display, 1.0);
            assert!(
                (y - baseline).abs() < 0.5,
                "media play glyph dragged with the disc at display={display}: {baseline} -> {y}"
            );
        }
        let keyboard = crate::live::StepIcon::Keyboard;
        let baseline = centroid("keyboard", &keyboard, 0.0, 0.5);
        for display in [0.3, 0.6, 0.9] {
            let y = centroid("keyboard", &keyboard, display, 0.5);
            assert!(
                (y - baseline).abs() < 0.5,
                "applet glyph dragged with the disc at display={display}: {baseline} -> {y}"
            );
        }
    }

    #[test]
    fn curved_step_first_option_fades_with_panel_growth() {
        let baseline = render_step_options(StepGlyphReveal::Curved, 0.5, "");
        let zero = render_step_options(StepGlyphReveal::Curved, 0.0, "A");
        let quarter = render_step_options(StepGlyphReveal::Curved, 0.25, "A");
        let half = render_step_options(StepGlyphReveal::Curved, 0.5, "A");
        let full = render_step_options(StepGlyphReveal::Curved, 1.0, "A");
        let legacy_half = render_step_options(StepGlyphReveal::V1Reference, 0.5, "A");
        let alpha = |bytes: &[u8]| max_alpha_in(bytes, 34, 0, 34, 112, 134);
        assert!(alpha(&zero) <= alpha(&quarter));
        assert!(
            alpha(&quarter) > alpha(&baseline),
            "first option glyph appears while the panel opens"
        );
        assert!(alpha(&quarter) < alpha(&half));
        assert!(alpha(&half) < alpha(&full));
        assert!(alpha(&full) >= 240);
        assert!(alpha(&half) <= 190, "half growth keeps the crossfade alpha");
        assert_eq!(
            alpha(&half),
            alpha(&legacy_half),
            "live and reference frames share the opening glyph fade"
        );
    }

    fn clip_mask_alpha(geometry: &DockGeometry, w: u32, h: u32, top: f64, oh: f64) -> Vec<u8> {
        let (surface, cr) = Canvas::new_surface(w as i32, h as i32).unwrap();
        cr.save().unwrap();
        clip_grown_step_pill(&cr, geometry, 34.0, top, oh);
        cr.clip();
        cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
        cr.rectangle(0.0, 0.0, f64::from(w), f64::from(h));
        cr.fill().unwrap();
        cr.restore().unwrap();
        surface.flush();
        let mut bytes = Vec::new();
        surface
            .with_data(|data| bytes.extend_from_slice(data))
            .unwrap();
        bytes
    }

    #[test]
    fn curved_step_mask_follows_rounded_leading_cap() {
        let config = DockConfig::default();
        let bottom = dock_geometry("bottom-middle", &config.layout);
        assert!(bottom.grow_dir < 0);
        let top = 53.0;
        let oh = 87.0;
        let alpha = |bytes: &[u8], w: usize, x: usize, y: usize| bytes[(y * w + x) * 4 + 3];
        let vertical = clip_mask_alpha(&bottom, 34, 140, top, oh);
        assert_eq!(
            alpha(&vertical, 34, 1, 54),
            0,
            "top-left corner outside cap"
        );
        assert_eq!(
            alpha(&vertical, 34, 32, 54),
            0,
            "top-right corner outside cap"
        );
        assert!(alpha(&vertical, 34, 17, 54) > 0, "cap tip centre painted");
        assert!(alpha(&vertical, 34, 1, 71) > 0, "wall below cap painted");

        let right = dock_geometry("right-middle", &config.layout);
        assert!(right.grow_dir < 0);
        let horizontal = clip_mask_alpha(&right, 140, 34, top, oh);
        assert_eq!(alpha(&horizontal, 140, 54, 1), 0, "left cap corner outside");
        assert_eq!(
            alpha(&horizontal, 140, 54, 32),
            0,
            "left cap corner outside"
        );
        assert!(
            alpha(&horizontal, 140, 54, 17) > 0,
            "cap tip centre painted"
        );
        assert!(alpha(&horizontal, 140, 71, 1) > 0, "wall past cap painted");
    }

    #[test]
    fn lock_session_panel_option0_paints_option_glyph_and_red_locked_colour() {
        let config = DockConfig::default();
        let render = |position: &str, option_glyph: &str, locked: bool| -> Vec<u8> {
            let geometry = dock_geometry(position, &config.layout);
            let (w, h) = match geometry.grow_axis {
                Axis::Y => (34u32, 140u32),
                Axis::X => (140u32, 34u32),
            };
            let colour = config.lock_session_step_colour(0, locked, false);
            let options = vec![
                (option_glyph.to_string(), colour),
                ("\u{f0f3}".to_string(), colour),
                ("\u{f0f6}".to_string(), colour),
                ("\u{f08b}".to_string(), colour),
            ];
            let (surface, cr) = Canvas::new_surface(w as i32, h as i32).unwrap();
            let canvas = Canvas::new(&cr);
            canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
            draw_step_panel(
                &canvas,
                &config,
                &geometry,
                0.0,
                0.0,
                options.len(),
                0.5,
                &options,
                true,
                &crate::live::StepIcon::LockSession {
                    inhibit: locked,
                    dnd_enabled: false,
                },
                "lockSession",
                None,
                0.0,
                StepGlyphReveal::Curved,
            );
            surface.flush();
            let mut bytes = Vec::new();
            surface
                .with_data(|data| bytes.extend_from_slice(data))
                .unwrap();
            bytes
        };
        let red_dominant = |bytes: &[u8]| {
            bytes
                .chunks_exact(4)
                .filter(|pixel| {
                    pixel[3] > 0
                        && u16::from(pixel[2]) > u16::from(pixel[1]) + 30
                        && u16::from(pixel[2]) > u16::from(pixel[0]) + 30
                })
                .count()
        };
        for position in ["bottom-middle", "right-middle"] {
            let unlocked = render(position, "\u{f033f}", false);
            let locked_glyph = render(position, "\u{f033e}", false);
            assert_ne!(
                unlocked, locked_glyph,
                "{position}: option 0 paints options[0] glyph rather than the four-state disc glyph"
            );
            let locked = render(position, "\u{f033e}", true);
            assert_eq!(
                red_dominant(&unlocked),
                0,
                "{position}: unlocked option 0 stays neutral"
            );
            assert!(
                red_dominant(&locked) > 0,
                "{position}: locked option 0 is danger red"
            );
            assert_ne!(
                locked_glyph, locked,
                "{position}: locked option 0 colour differs"
            );
        }
    }

    #[test]
    fn lock_session_panel_glyphs_crossfade_with_open_and_close_growth() {
        let config = DockConfig::default();
        let render = |position: &str,
                      growth: f64,
                      icon: &crate::live::StepIcon,
                      options: &[(String, crate::config::ConfigColour)]|
         -> Vec<u8> {
            let geometry = dock_geometry(position, &config.layout);
            let (w, h) = match geometry.grow_axis {
                Axis::Y => (34u32, 140u32),
                Axis::X => (140u32, 34u32),
            };
            let (surface, cr) = Canvas::new_surface(w as i32, h as i32).unwrap();
            let canvas = Canvas::new(&cr);
            canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
            draw_step_panel(
                &canvas,
                &config,
                &geometry,
                0.0,
                0.0,
                options.len(),
                growth,
                options,
                true,
                icon,
                "lockSession",
                None,
                0.0,
                StepGlyphReveal::Curved,
            );
            surface.flush();
            let mut bytes = Vec::new();
            surface
                .with_data(|data| bytes.extend_from_slice(data))
                .unwrap();
            bytes
        };
        let red_dominant = |bytes: &[u8]| {
            bytes
                .chunks_exact(4)
                .filter(|pixel| {
                    pixel[3] > 20
                        && u16::from(pixel[2]) > u16::from(pixel[1]) + 30
                        && u16::from(pixel[2]) > u16::from(pixel[0]) + 30
                })
                .count()
        };
        let danger = config.appearance.menu.danger;
        let option0 = vec![
            ("\u{f033e}".to_string(), danger),
            (String::new(), danger),
            (String::new(), danger),
            (String::new(), danger),
        ];
        let empty = vec![
            (String::new(), danger),
            (String::new(), danger),
            (String::new(), danger),
            (String::new(), danger),
        ];
        let closed = crate::live::StepIcon::LockSession {
            inhibit: true,
            dnd_enabled: true,
        };
        let growths = [0.0, 0.25, 0.5, 1.0];
        for position in ["bottom-middle", "right-middle"] {
            let option_counts: Vec<usize> = growths
                .iter()
                .map(|growth| {
                    red_dominant(&render(
                        position,
                        *growth,
                        &crate::live::StepIcon::None,
                        &option0,
                    ))
                })
                .collect();
            assert_eq!(
                option_counts[0], 0,
                "{position}: option 0 alpha starts at zero"
            );
            assert!(
                option_counts[1] > 0
                    && option_counts[2] > option_counts[1]
                    && option_counts[3] > option_counts[2],
                "{position}: option 0 fades in with growth: {option_counts:?}"
            );
            let closing: Vec<usize> = growths
                .iter()
                .rev()
                .map(|growth| {
                    red_dominant(&render(
                        position,
                        *growth,
                        &crate::live::StepIcon::None,
                        &option0,
                    ))
                })
                .collect();
            assert_eq!(
                closing,
                option_counts.iter().rev().copied().collect::<Vec<_>>()
            );

            let closed_counts: Vec<usize> = growths
                .iter()
                .map(|growth| red_dominant(&render(position, *growth, &closed, &empty)))
                .collect();
            assert!(
                closed_counts[0] > closed_counts[2]
                    && closed_counts[2] > 0
                    && closed_counts[3] == 0,
                "{position}: closed applet glyph fades out with growth: {closed_counts:?}"
            );
        }
    }

    #[test]
    fn lock_session_panel_matches_shared_applet_panel_fade_and_clip() {
        let config = DockConfig::default();
        let render = |key: &str, position: &str, growth: f64, reveal: StepGlyphReveal| -> Vec<u8> {
            let geometry = dock_geometry(position, &config.layout);
            let (w, h) = match geometry.grow_axis {
                Axis::Y => (34u32, 140u32),
                Axis::X => (140u32, 34u32),
            };
            let colour = config.appearance.glyph_colour;
            let options = vec![
                ("\u{f033e}".to_string(), colour),
                ("\u{f0f3}".to_string(), colour),
                ("\u{f0f6}".to_string(), colour),
                ("\u{f08b}".to_string(), colour),
            ];
            let (surface, cr) = Canvas::new_surface(w as i32, h as i32).unwrap();
            let canvas = Canvas::new(&cr);
            canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
            draw_step_panel(
                &canvas,
                &config,
                &geometry,
                0.0,
                0.0,
                options.len(),
                growth,
                &options,
                true,
                &crate::live::StepIcon::None,
                key,
                None,
                0.0,
                reveal,
            );
            surface.flush();
            let mut bytes = Vec::new();
            surface
                .with_data(|data| bytes.extend_from_slice(data))
                .unwrap();
            bytes
        };
        for position in ["bottom-middle", "right-middle"] {
            for reveal in [StepGlyphReveal::Curved, StepGlyphReveal::V1Reference] {
                for growth in [0.0, 0.25, 0.5, 1.0] {
                    assert_eq!(
                        render("lockSession", position, growth, reveal),
                        render("wifi", position, growth, reveal),
                        "{position} growth={growth} {reveal:?}: lockSession uses shared panel fade and clip"
                    );
                }
            }
        }
    }

    #[test]
    fn lock_session_same_glyph_colour_option0_stays_opaque_and_changed_states_crossfade() {
        let config = DockConfig::default();
        let render = |position: &str, growth: f64, inhibit: bool, dnd_enabled: bool| -> Vec<u8> {
            let geometry = dock_geometry(position, &config.layout);
            let (w, h) = match geometry.grow_axis {
                Axis::Y => (34u32, 140u32),
                Axis::X => (140u32, 34u32),
            };
            let icons = &config.appearance.icons;
            let glyph0 = if inhibit {
                icons.lock_session_locked_allowed.clone()
            } else {
                icons.lock_session_unlocked_allowed.clone()
            };
            let colour = config.lock_session_step_colour(0, inhibit, dnd_enabled);
            let options = vec![
                (glyph0, colour),
                (String::new(), colour),
                (String::new(), colour),
                (String::new(), colour),
            ];
            let (surface, cr) = Canvas::new_surface(w as i32, h as i32).unwrap();
            let canvas = Canvas::new(&cr);
            canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
            draw_step_panel(
                &canvas,
                &config,
                &geometry,
                0.0,
                0.0,
                options.len(),
                growth,
                &options,
                true,
                &crate::live::StepIcon::LockSession {
                    inhibit,
                    dnd_enabled,
                },
                "lockSession",
                None,
                0.0,
                StepGlyphReveal::Curved,
            );
            surface.flush();
            let mut bytes = Vec::new();
            surface
                .with_data(|data| bytes.extend_from_slice(data))
                .unwrap();
            bytes
        };
        let white_pixels = |bytes: &[u8]| {
            bytes
                .chunks_exact(4)
                .filter(|pixel| {
                    pixel[3] > 20
                        && pixel[0] > 25
                        && pixel[1] > 25
                        && pixel[2] > 25
                        && pixel[2].max(pixel[1]).max(pixel[0])
                            - pixel[2].min(pixel[1]).min(pixel[0])
                            < 20
                })
                .count()
        };
        let red_pixels = |bytes: &[u8]| {
            bytes
                .chunks_exact(4)
                .filter(|pixel| {
                    pixel[3] > 20
                        && u16::from(pixel[2]) > u16::from(pixel[1]) + 30
                        && u16::from(pixel[2]) > u16::from(pixel[0]) + 30
                })
                .count()
        };
        for position in ["bottom-middle", "right-middle"] {
            let unlocked: Vec<usize> = [0.0, 0.25, 0.5, 1.0]
                .iter()
                .map(|growth| white_pixels(&render(position, *growth, false, false)))
                .collect();
            assert!(
                unlocked[0] > 0,
                "{position}: unlocked option 0 starts visible"
            );
            assert!(
                unlocked.iter().all(|count| *count == unlocked[0]),
                "{position}: same glyph and colour stays opaque: {unlocked:?}"
            );

            let locked: Vec<usize> = [0.0, 0.25, 0.5, 1.0]
                .iter()
                .map(|growth| red_pixels(&render(position, *growth, true, false)))
                .collect();
            assert!(locked[0] > 0, "{position}: locked option 0 starts visible");
            assert!(
                locked.iter().all(|count| *count == locked[0]),
                "{position}: locked same glyph and danger red stays opaque: {locked:?}"
            );

            let option0: Vec<usize> = [0.0, 0.25, 0.5, 1.0]
                .iter()
                .map(|growth| white_pixels(&render(position, *growth, false, true)))
                .collect();
            let closed: Vec<usize> = [0.0, 0.25, 0.5, 1.0]
                .iter()
                .map(|growth| red_pixels(&render(position, *growth, false, true)))
                .collect();
            assert_eq!(
                option0[0], 0,
                "{position}: blocked option 0 fades in from zero"
            );
            assert!(
                option0[1] > 0 && option0[2] > option0[1] && option0[3] > option0[2],
                "{position}: blocked option 0 crossfades with growth: {option0:?}"
            );
            assert!(
                closed[0] > closed[2] && closed[2] > 0 && closed[3] == 0,
                "{position}: blocked closed glyph fades out with growth: {closed:?}"
            );

            let blocked_a = render(position, 0.0, true, true);
            let blocked_mid = render(position, 0.5, true, true);
            let blocked_b = render(position, 1.0, true, true);
            assert_ne!(blocked_a, blocked_b);
            assert_ne!(blocked_mid, blocked_a);
            assert_ne!(blocked_mid, blocked_b);
        }
    }

    #[test]
    fn lock_session_alert_states_paint_danger_red_and_allowed_stays_neutral() {
        let config = DockConfig::default();
        let render = |inhibit: bool, dnd_enabled: bool| -> Vec<u8> {
            let (surface, cr) = Canvas::new_surface(34, 34).unwrap();
            let canvas = Canvas::new(&cr);
            canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
            draw_step_icon(
                &canvas,
                &config,
                "lockSession",
                &crate::live::StepIcon::LockSession {
                    inhibit,
                    dnd_enabled,
                },
                17.0,
                17.0,
                34.0,
                1.0,
                1.0,
                false,
            );
            surface.flush();
            let mut bytes = Vec::new();
            surface
                .with_data(|data| bytes.extend_from_slice(data))
                .unwrap();
            bytes
        };
        let red_dominant = |bytes: &[u8]| {
            bytes
                .chunks_exact(4)
                .filter(|pixel| {
                    pixel[3] > 0
                        && u16::from(pixel[2]) > u16::from(pixel[1]) + 30
                        && u16::from(pixel[2]) > u16::from(pixel[0]) + 30
                })
                .count()
        };
        let outer_red = |bytes: &[u8]| {
            bytes
                .chunks_exact(4)
                .enumerate()
                .filter(|(index, pixel)| {
                    let x = index % 34;
                    x >= 31
                        && pixel[3] > 0
                        && u16::from(pixel[2]) > u16::from(pixel[1]) + 30
                        && u16::from(pixel[2]) > u16::from(pixel[0]) + 30
                })
                .count()
        };
        assert_eq!(red_dominant(&render(false, false)), 0);
        for (inhibit, dnd) in [(false, true), (true, false), (true, true)] {
            let frame = render(inhibit, dnd);
            assert!(red_dominant(&frame) > 0);
            assert_eq!(outer_red(&frame), 0, "no lockSession ring decoration");
        }
    }

    fn render_bluetooth_step(
        glyph: &str,
        down_ring: f64,
        up_ring: f64,
        config: &DockConfig,
    ) -> Vec<u8> {
        let (surface, cr) = Canvas::new_surface(34, 34).unwrap();
        let canvas = Canvas::new(&cr);
        canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
        draw_step_icon(
            &canvas,
            config,
            "bluetooth",
            &crate::live::StepIcon::Bluetooth {
                glyph: glyph.to_string(),
                down_ring,
                up_ring,
            },
            17.0,
            17.0,
            34.0,
            1.0,
            1.0,
            false,
        );
        surface.flush();
        let mut bytes = Vec::new();
        surface
            .with_data(|data| bytes.extend_from_slice(data))
            .unwrap();
        bytes
    }

    fn render_wifi_step(glyph: &str, down_ring: f64, up_ring: f64, config: &DockConfig) -> Vec<u8> {
        let (surface, cr) = Canvas::new_surface(34, 34).unwrap();
        let canvas = Canvas::new(&cr);
        canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
        draw_step_icon(
            &canvas,
            config,
            "wifi",
            &crate::live::StepIcon::Wifi {
                glyph: glyph.to_string(),
                down_ring,
                up_ring,
            },
            17.0,
            17.0,
            34.0,
            1.0,
            1.0,
            false,
        );
        surface.flush();
        let mut bytes = Vec::new();
        surface
            .with_data(|data| bytes.extend_from_slice(data))
            .unwrap();
        bytes
    }

    fn count_bluetooth_pixels(
        bytes: &[u8],
        inner: bool,
        channel_test: impl Fn(&[u8]) -> bool,
    ) -> usize {
        bytes
            .chunks_exact(4)
            .enumerate()
            .filter(|(index, pixel)| {
                let x = (*index % 34) as f64 + 0.5;
                let y = (*index / 34) as f64 + 0.5;
                let distance_sq = (x - 17.0).powi(2) + (y - 17.0).powi(2);
                let radius_ok = if inner {
                    distance_sq <= 12.0_f64.powi(2)
                } else {
                    distance_sq > 12.0_f64.powi(2)
                };
                radius_ok && pixel[3] > 0 && channel_test(pixel)
            })
            .count()
    }

    fn blue_dominant(pixel: &[u8]) -> bool {
        u16::from(pixel[0]) > u16::from(pixel[2]) + 20
            && u16::from(pixel[1]) > u16::from(pixel[2]) + 10
    }

    fn violet_dominant(pixel: &[u8]) -> bool {
        u16::from(pixel[2]) > u16::from(pixel[1]) + 30
            && u16::from(pixel[0]) > u16::from(pixel[1]) + 30
    }

    fn red_dominant(pixel: &[u8]) -> bool {
        u16::from(pixel[2]) > u16::from(pixel[0]) + 20
            && u16::from(pixel[2]) > u16::from(pixel[1]) + 20
    }

    #[test]
    fn bluetooth_step_icon_draws_blue_down_and_violet_up_rings() {
        let config = DockConfig::default();
        let idle = render_bluetooth_step("bluetoothConnected", 0.0, 0.0, &config);
        assert_eq!(count_bluetooth_pixels(&idle, false, blue_dominant), 0);
        assert_eq!(count_bluetooth_pixels(&idle, false, violet_dominant), 0);
        let down_only = render_bluetooth_step("bluetoothConnected", 80.0, 0.0, &config);
        assert!(
            count_bluetooth_pixels(&down_only, false, blue_dominant) > 0,
            "blue download arc missing"
        );
        assert_eq!(
            count_bluetooth_pixels(&down_only, false, violet_dominant),
            0
        );
        let up_only = render_bluetooth_step("bluetoothConnected", 0.0, 80.0, &config);
        assert_eq!(count_bluetooth_pixels(&up_only, false, blue_dominant), 0);
        assert!(
            count_bluetooth_pixels(&up_only, false, violet_dominant) > 0,
            "violet upload arc missing"
        );
        let custom = DockConfig::from_value(&serde_json::json!({
            "appearance": {"ringColours": {"bluetoothRate": {
                "down": {"rgb": [0.0, 0.0, 1.0], "alpha": 1.0},
                "up": {"rgb": [0.5, 0.0, 0.5], "alpha": 1.0}
            }}}
        }));
        assert_eq!(
            render_bluetooth_step("bluetoothConnected", 80.0, 80.0, &config),
            render_bluetooth_step("bluetoothConnected", 80.0, 80.0, &config)
        );
        assert_ne!(
            render_bluetooth_step("bluetoothConnected", 80.0, 0.0, &custom),
            down_only
        );
    }

    #[test]
    fn bluetooth_connected_glyph_uses_bluetooth_volume_colour() {
        let config = DockConfig::default();
        let connected = render_bluetooth_step("bluetoothConnected", 0.0, 0.0, &config);
        assert!(
            count_bluetooth_pixels(&connected, true, blue_dominant) > 0,
            "connected bluetooth glyph must use the bluetooth volume ring colour"
        );
        for state in ["bluetoothIdle", "bluetoothDisabled"] {
            let frame = render_bluetooth_step(state, 0.0, 0.0, &config);
            assert_eq!(
                count_bluetooth_pixels(&frame, true, blue_dominant),
                0,
                "{state} glyph must keep the default ink"
            );
        }
        let overridden = DockConfig::from_value(&serde_json::json!({
            "appearance": {"ringColours": {"volumeByType": {
                "bluetooth": {"rgb": [1.0, 0.0, 0.0], "alpha": 1.0}
            }}}
        }));
        let red_connected = render_bluetooth_step("bluetoothConnected", 0.0, 0.0, &overridden);
        assert!(count_bluetooth_pixels(&red_connected, true, red_dominant) > 0);
    }

    #[test]
    fn wifi_zero_throughput_paints_no_rings() {
        let config = DockConfig::from_value(&serde_json::json!({
            "appearance": {"ringColours": {"wifiRate": {
                "down": {"rgb": [0.0, 0.5, 1.0], "alpha": 1.0},
                "up": {"rgb": [1.0, 0.0, 0.0], "alpha": 1.0}
            }}}
        }));
        let zero = render_wifi_step("wifiConnectedStrong", 0.0, 0.0, &config);
        assert_eq!(count_bluetooth_pixels(&zero, false, blue_dominant), 0);
        assert_eq!(count_bluetooth_pixels(&zero, false, red_dominant), 0);
        let down = render_wifi_step("wifiConnectedStrong", 80.0, 0.0, &config);
        assert!(count_bluetooth_pixels(&down, false, blue_dominant) > 0);
        assert_eq!(count_bluetooth_pixels(&down, false, red_dominant), 0);
        let up = render_wifi_step("wifiConnectedStrong", 0.0, 80.0, &config);
        assert_eq!(count_bluetooth_pixels(&up, false, blue_dominant), 0);
        assert!(count_bluetooth_pixels(&up, false, red_dominant) > 0);
    }

    #[test]
    fn bluetooth_idle_and_zero_throughput_paint_no_rings() {
        let config = DockConfig::default();
        for (glyph, down, up) in [
            ("bluetoothConnected", 0.0, 0.0),
            ("bluetoothIdle", 0.0, 0.0),
            ("bluetoothDisabled", 0.0, 0.0),
            ("bluetoothIdle", 80.0, 80.0),
            ("bluetoothDisabled", 80.0, 80.0),
        ] {
            let frame = render_bluetooth_step(glyph, down, up, &config);
            assert_eq!(
                count_bluetooth_pixels(&frame, false, blue_dominant),
                0,
                "{glyph} {down}/{up} must not paint blue throughput rings"
            );
            assert_eq!(
                count_bluetooth_pixels(&frame, false, violet_dominant),
                0,
                "{glyph} {down}/{up} must not paint violet throughput rings"
            );
        }
    }

    #[test]
    fn overflow_clock_uses_the_passed_clock_fade_once() {
        let config = DockConfig::default();
        let render = |state_fade: f64| -> Vec<u8> {
            let mut clock = ClockState::resting(crate::clock::DialTime::fixed(12, 0, 0));
            clock.fade = state_fade;
            let (surface, cr) = Canvas::new_surface(34, 34).unwrap();
            let canvas = Canvas::new(&cr);
            canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
            draw_overflow_icon(
                &canvas, &config, 17.0, 17.0, 34.0, 1.0, 0.5, 0.0, &clock, None,
            );
            surface.flush();
            let mut bytes = Vec::new();
            surface
                .with_data(|data| bytes.extend_from_slice(data))
                .unwrap();
            bytes
        };
        assert_eq!(render(0.5), render(1.0));
    }
}
