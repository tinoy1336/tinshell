//! Deterministic Cairo/Pango painting for the dock pill and its applets.
use crate::config::{
    APPLET_BLUETOOTH, APPLET_BRIGHTNESS, APPLET_KEYBOARD, APPLET_LOCK_SESSION, APPLET_MEDIA,
    APPLET_OVERFLOW, APPLET_PERFORMANCE, APPLET_POWER, APPLET_SCREENGRAB, APPLET_VOLUME,
    APPLET_WIFI,
};

use std::collections::BTreeMap;

use cairo::{FillRule, ImageSurface};
use tinshell_applets::applets::brightness::format_brightness_readout;
use tinshell_applets::applets::volume::format_volume_readout;
use tinshell_draw::{Canvas, CornerRadii, Paint, Point, Rect, RingSpec, TextStyleWeight};
use tinshell_ui::{HeadlessSurface, RenderTarget, UiError};

use crate::clock::{ClockState, draw_clock_applet};
use crate::config::DockConfig;
use crate::layout::{Axis, DockGeometry};
use crate::live::LiveSample;
use crate::panels::panel_pill_geometry;
use crate::row::DockRow;

mod scene;
pub use scene::*;

fn stadium_path(canvas: &Canvas, rect: Rect) {
    canvas.rounded_rect_path(
        rect,
        CornerRadii::uniform(rect.width.min(rect.height) / 2.0),
    );
}

fn band_rect(geometry: &DockGeometry, r0: f64, r1: f64, g0: f64, g1: f64) -> Rect {
    match geometry.grow_axis {
        Axis::Y => Rect::new(r0, g0, r1 - r0, g1 - g0),
        Axis::X => Rect::new(g0, r0, g1 - g0, r1 - r0),
    }
}

/// Paint the pill backdrop: the icon strip, open-panel stadiums and the lift
/// with disc holes.
pub fn draw_pill_backdrop(
    config: &DockConfig,
    canvas: &Canvas,
    geometry: &DockGeometry,
    strip_span: (f64, f64),
    panels: &[(f64, f64)],
    disc_slots: &[f64],
) {
    let th = config.layout.icon_size.round();
    let lg = config.layout.pill_height.round();
    let flush = if geometry.grow_dir < 0 { lg - th } else { 0.0 }.round();
    let strip = band_rect(geometry, strip_span.0, strip_span.1, flush, flush + th);
    let mut stadiums = Vec::new();
    for (slot, panel_oh) in panels {
        let oh = panel_oh.round().clamp(th, lg);
        let go = if geometry.grow_dir < 0 { lg - oh } else { 0.0 };
        let rect = band_rect(geometry, *slot, *slot + th, go, go + oh);
        if rect.width > 0.0 && rect.height > 0.0 {
            stadiums.push(rect);
        }
    }

    let cr = canvas.context();
    let base = config.backdrop_paint();
    let _ = cr.save();
    cr.set_fill_rule(FillRule::Winding);
    cr.set_source_rgba(base.r, base.g, base.b, base.a);
    if strip.width > 0.0 && strip.height > 0.0 {
        stadium_path(canvas, strip);
    }
    for stadium in &stadiums {
        stadium_path(canvas, *stadium);
    }
    let _ = cr.fill();

    let lift = config.backdrop_lift();
    if lift.a > 0.0 && strip.width > 0.0 && strip.height > 0.0 {
        let outer = Rect::new(
            strip.x - 1.0,
            strip.y - 1.0,
            strip.width + 2.0,
            strip.height + 2.0,
        );
        // Each slot hole clips on its own so overlapping slots clear the union
        // instead of toggling an even-odd fill back on under the eclipse disc.
        let _ = cr.save();
        cr.new_path();
        stadium_path(canvas, strip);
        cr.clip();
        for slot in disc_slots {
            let rect = band_rect(geometry, *slot, *slot + th, flush, flush + th);
            if rect.width <= 0.0 || rect.height <= 0.0 {
                continue;
            }
            cr.new_path();
            cr.set_fill_rule(FillRule::EvenOdd);
            cr.rectangle(outer.x, outer.y, outer.width, outer.height);
            cr.new_sub_path();
            cr.arc(
                rect.x + rect.width / 2.0,
                rect.y + rect.height / 2.0,
                th / 2.0 + 0.5,
                0.0,
                std::f64::consts::TAU,
            );
            cr.clip();
        }
        for stadium in &stadiums {
            cr.new_path();
            cr.set_fill_rule(FillRule::EvenOdd);
            cr.rectangle(outer.x, outer.y, outer.width, outer.height);
            stadium_path(canvas, *stadium);
            cr.clip();
        }
        cr.new_path();
        cr.set_fill_rule(FillRule::Winding);
        stadium_path(canvas, strip);
        cr.set_source_rgba(lift.r, lift.g, lift.b, lift.a);
        let _ = cr.fill();
        let _ = cr.restore();
    }
    let _ = cr.restore();
}

fn draw_glyph(
    config: &DockConfig,
    canvas: &Canvas,
    centre: Point,
    text: &str,
    font_size: f64,
    colour: Paint,
    weight: TextStyleWeight,
) {
    let shadow = config.appearance.text_shadow;
    let shadow_paint = shadow.paint(shadow.alpha);
    let _ = canvas.draw_glyph(
        centre.x,
        centre.y,
        text,
        &tinshell_draw::GlyphStyle {
            family: &config.fonts.family,
            size_px: font_size,
            colour,
            weight,
            shadow: Some((shadow_paint, shadow.offset)),
        },
    );
}

fn ring_colour(config: &DockConfig, name: &str) -> Paint {
    match name {
        APPLET_VOLUME => config.appearance.ring_colours.volume.paint(),
        APPLET_BRIGHTNESS => config.appearance.ring_colours.brightness.paint(),
        _ => config.appearance.unfilled.paint(),
    }
}

fn icon_xy(scene: &DockScene<'_>, slot: f64) -> (f64, f64) {
    let size = scene.config.layout.icon_size;
    let height = scene.config.layout.pill_height;
    let flush = if scene.geometry.grow_dir < 0 {
        height - size
    } else {
        0.0
    }
    .round();
    let fx = slot.round();
    match scene.geometry.grow_axis {
        Axis::Y => (fx, flush),
        Axis::X => (flush, fx),
    }
}

fn draw_live_glyph(
    canvas: &Canvas,
    config: &DockConfig,
    centre: Point,
    text: &str,
    font_size: f64,
    colour: Paint,
    shadow_alpha: f64,
) {
    let shadow = config.appearance.text_shadow;
    let shadow_paint = (shadow_alpha > 0.001).then(|| (shadow.paint(shadow_alpha), shadow.offset));
    let _ = canvas.draw_glyph(
        centre.x,
        centre.y,
        text,
        &tinshell_draw::GlyphStyle {
            family: &config.fonts.family,
            size_px: font_size,
            colour,
            weight: TextStyleWeight::Normal,
            shadow: shadow_paint,
        },
    );
}

fn draw_live_number(
    canvas: &Canvas,
    config: &DockConfig,
    centre: Point,
    text: &str,
    font_size: f64,
    colour: Paint,
    shadow_alpha: f64,
) {
    let shadow = config.appearance.text_shadow;
    let shadow_paint = (shadow_alpha > 0.001).then(|| (shadow.paint(shadow_alpha), shadow.offset));
    let _ = canvas.draw_digits(&tinshell_draw::GlyphRun {
        centre,
        text,
        family: &config.fonts.family,
        size_px: font_size,
        colour,
        weight: TextStyleWeight::Normal,
        shadow: shadow_paint,
    });
}

pub(crate) fn paint_widget(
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
        let cr = cairo::Context::new(&recording).unwrap();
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

fn paint_continuous_pill_local(canvas: &Canvas, config: &DockConfig, oh: f64, icon_centre: f64) {
    let icon_size = config.layout.icon_size;
    let pill_height = config.layout.pill_height;
    let cr = canvas.context();
    let cx = icon_size / 2.0;
    let semi = icon_size / 2.0;
    let cap_bottom = oh - semi;
    let disc_top = icon_centre - semi;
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
        cr.line_to(cx + semi, icon_centre);
        cr.arc_negative(cx, icon_centre, semi, 0.0, std::f64::consts::PI);
        cr.close_path();
        let track = config.backdrop_lift();
        cr.set_source_rgba(track.r, track.g, track.b, track.a);
        let _ = cr.fill();
    }
    cr.new_path();
    cr.move_to(cx - semi, icon_centre);
    cr.arc(
        cx,
        icon_centre,
        semi,
        std::f64::consts::PI,
        2.0 * std::f64::consts::PI,
    );
    cr.line_to(cx + semi, cap_bottom);
    cr.arc(cx, cap_bottom, semi, 0.0, std::f64::consts::PI);
    cr.close_path();
    let disc = config.disc_paint();
    cr.set_source_rgba(disc.r, disc.g, disc.b, disc.a);
    let _ = cr.fill();
    let _ = cr.restore();
}

/// Paint the grown continuous pill cap at a row slot.
pub(crate) fn paint_pill_grown(
    canvas: &Canvas,
    config: &DockConfig,
    geometry: &DockGeometry,
    slot: f64,
    top: f64,
    oh: f64,
    centre_local: f64,
) {
    let icon_size = config.layout.icon_size;
    let recording = cairo::RecordingSurface::create(
        cairo::Content::ColorAlpha,
        Some(cairo::Rectangle::new(0.0, 0.0, icon_size, oh)),
    )
    .unwrap();
    {
        let cr = cairo::Context::new(&recording).unwrap();
        let local = Canvas::new(&cr);
        paint_continuous_pill_local(&local, config, oh, centre_local);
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
}

fn draw_continuous_pill(
    canvas: &Canvas,
    config: &DockConfig,
    geometry: &DockGeometry,
    slot: f64,
    live: &LiveSample,
) {
    let icon_size = config.layout.icon_size;
    let pill_height = config.layout.pill_height;
    let growth = live.growth.clamp(0.0, 1.0);
    let oh = (icon_size + growth * (pill_height - icon_size)).round();
    if oh <= 0.0 {
        return;
    }
    let top = if geometry.grow_dir < 0 {
        pill_height - oh
    } else {
        0.0
    };
    let pill = if live.dragging {
        crate::panels::panel_pill_geometry_dragging(
            config, geometry, growth, live.value, 0.0, 100.0,
        )
    } else {
        panel_pill_geometry(config, geometry, growth, live.value, 0.0, 100.0)
    };
    let icon_centre_global = pill.icon_centre_y;
    let icon_in_pill = icon_centre_global - top;
    let centre_local = if geometry.grow_dir < 0 {
        icon_in_pill
    } else {
        oh - icon_in_pill
    };
    paint_pill_grown(canvas, config, geometry, slot, top, oh, centre_local);
}

fn draw_live_entry_local(
    canvas: &Canvas,
    config: &DockConfig,
    name: &str,
    live: &LiveSample,
    cx: f64,
    cy: f64,
    skip_disc: bool,
) {
    let size = config.layout.icon_size;
    let radius = size / 2.0;

    if name == APPLET_VOLUME && !live.available {
        let dd = config.appearance.disabled_disc;
        let alpha = (dd.alpha - config.appearance.backdrop.alpha).clamp(0.0, 1.0);
        canvas.fill_circle(
            cx,
            cy,
            radius,
            Paint::new(dd.rgb[0], dd.rgb[1], dd.rgb[2], alpha),
        );
        let dg = config.appearance.disabled_glyph;
        let shadow_alpha = 0.31;
        let shadow = config.appearance.text_shadow;
        let _ = canvas.draw_glyph(
            cx,
            cy,
            &config.appearance.icons.volume_silent,
            &tinshell_draw::GlyphStyle {
                family: &config.fonts.family,
                size_px: config.fonts.icon_size,
                colour: Paint::new(dg.rgb[0], dg.rgb[1], dg.rgb[2], dg.alpha),
                weight: TextStyleWeight::Normal,
                shadow: Some((shadow.paint(shadow_alpha), shadow.offset)),
            },
        );
        return;
    }
    if !skip_disc {
        canvas.fill_circle(cx, cy, radius, config.disc_paint());
    }
    let thickness = config.appearance.ring_thickness;
    let ring_radius = (size - thickness) / 2.0;
    if live.value > 0.0 && !live.muted {
        for (paint, alpha) in &live.ring_layers {
            if *alpha <= 0.001 {
                continue;
            }
            let ring = RingSpec {
                start: 0.0,
                end: live.value.clamp(0.0, 100.0),
                colour: Paint::new(paint.r, paint.g, paint.b, paint.a * alpha),
            };
            canvas.draw_rings(
                Point::new(cx, cy),
                ring_radius,
                thickness,
                &[ring],
                live.ring_fill,
            );
        }
    }
    let rf = live.ring_fill.clamp(0.0, 1.0);
    let glyph_face = live.glyph_face_alpha.clamp(0.0, 1.0);
    let readout_face = live.readout_face_alpha.clamp(0.0, 1.0);
    if rf > 0.001 {
        for (glyph, alpha) in &live.glyph_layers {
            let weight = rf * alpha * glyph_face;
            if weight <= 0.001 {
                continue;
            }
            draw_live_glyph(
                canvas,
                config,
                Point::new(cx, cy),
                glyph,
                config.fonts.icon_size,
                Paint::new(0.9, 0.9, 0.9, weight),
                config.appearance.text_shadow.alpha * weight,
            );
        }
    }
    let readout_alpha = ((1.0 - rf) + rf * readout_face).clamp(0.0, 1.0);
    if readout_alpha > 0.001 {
        let text = if name == APPLET_VOLUME {
            format_volume_readout(live.value)
        } else {
            format_brightness_readout(live.value)
        };
        let pt = config.appearance.pct_text_colour;
        draw_live_number(
            canvas,
            config,
            Point::new(cx, cy),
            &text,
            config.fonts.label_size,
            Paint::new(pt.rgb[0], pt.rgb[1], pt.rgb[2], pt.alpha * readout_alpha),
            0.0,
        );
    }
}

pub(crate) fn step_colour_list<'a>(
    config: &'a DockConfig,
    key: &str,
) -> &'a [crate::config::ConfigColour] {
    let colours = &config.appearance.step_colours;
    match key {
        APPLET_PERFORMANCE => &colours.performance,
        APPLET_MEDIA => &colours.media,
        APPLET_WIFI => &colours.wifi,
        APPLET_BLUETOOTH => &colours.bluetooth,
        APPLET_KEYBOARD => &colours.keyboard,
        APPLET_LOCK_SESSION => &colours.lock_session,
        APPLET_POWER => &colours.power,
        APPLET_SCREENGRAB => &colours.screengrab,
        APPLET_OVERFLOW => &colours.overflow,
        _ => &[],
    }
}

fn visual_centre(sample: &AppletSample) -> Option<(f64, f64, f64)> {
    match sample.visual.as_ref()? {
        LiveVisual::Battery(s) => Some((s.value, s.growth, s.ring_fill)),
        LiveVisual::Workspaces(s) => Some((s.value, s.growth, s.ring_fill)),
        LiveVisual::Step(s) => Some((s.display, s.growth, s.ring_fill)),
    }
}

fn battery_watt_colour(config: &DockConfig, sample: &BatterySample) -> crate::config::ConfigColour {
    let key = if tinshell_applets::domains::battery::ac_connected_while_discharging(
        sample.ac_online,
        &sample.status,
    ) {
        "red"
    } else {
        sample.watt_colour.as_str()
    };
    config
        .appearance
        .battery_watt_colours
        .get(key)
        .or_else(|| config.appearance.battery_watt_colours.get("none"))
        .copied()
        .unwrap_or(crate::config::ConfigColour {
            rgb: [0.95, 0.95, 0.95],
            alpha: 1.0,
        })
}

fn draw_battery_icon(
    canvas: &Canvas,
    config: &DockConfig,
    sample: &BatterySample,
    centre: Point,
    size: f64,
    ring_fill: f64,
    skip_disc: bool,
) {
    let (cx, cy) = (centre.x, centre.y);
    let thickness = config.appearance.ring_thickness;
    let radius = (size - thickness) / 2.0;
    let rf = ring_fill.clamp(0.0, 1.0);
    if !skip_disc {
        canvas.fill_circle(cx, cy, size / 2.0, config.disc_paint());
    }
    if rf > 0.001 {
        let cap = sample.cap.map(|cap| cap.clamp(0.0, 100.0));
        let bands = crate::live_draw::battery_bands(config, sample.percentage, &sample.status, cap);
        let reserved: Vec<(f64, f64, tinshell_draw::Paint)> = bands
            .get(1..)
            .unwrap_or(&[])
            .iter()
            .map(|band| (band.0, band.1, band.2.paint()))
            .collect();
        crate::live_draw::draw_rings_at(canvas, cx, cy, radius, thickness, &reserved, rf);
        let level = bands
            .first()
            .copied()
            .unwrap_or((0.0, 0.0, config.appearance.unfilled));
        if sample.level_fade.is_empty() {
            crate::live_draw::draw_rings_at(
                canvas,
                cx,
                cy,
                radius,
                thickness,
                &[(level.0, level.1, level.2.paint())],
                rf,
            );
        } else {
            for (colour, alpha) in &sample.level_fade {
                if *alpha <= 0.001 {
                    continue;
                }
                let mut paint = colour.paint();
                paint.a *= *alpha;
                crate::live_draw::draw_rings_at(
                    canvas,
                    cx,
                    cy,
                    radius,
                    thickness,
                    &[(level.0, level.1, paint)],
                    rf,
                );
            }
        }
        let colour = battery_watt_colour(config, sample);
        let glyph_colour = [colour.rgb[0], colour.rgb[1], colour.rgb[2], 0.9 * rf];
        let shadow_alpha = config.appearance.text_shadow.alpha * rf;
        let (glyph, font_size) = if let Some(counter) = sample.counter.as_deref() {
            (counter.to_string(), config.fonts.label_size)
        } else {
            match sample.wattage {
                Some(0.0) => (
                    config.appearance.icons.battery_idle.clone(),
                    config.fonts.icon_size,
                ),
                Some(watts) => (
                    format!("{}W", sample.wattage_readout.unwrap_or(watts).round()),
                    config.fonts.label_size,
                ),
                None => ("--W".to_string(), config.fonts.label_size),
            }
        };
        crate::live_draw::draw_glyph_centered(
            config,
            canvas,
            &crate::live_draw::CenteredGlyph {
                text: &glyph,
                centre: Point::new(cx, cy),
                font_size,
                colour: glyph_colour,
                shadow_alpha,
                bold: false,
            },
        );
    }
    let pct_alpha = 1.0 - rf;
    if pct_alpha > 0.001 {
        let pt = config.appearance.pct_text_colour;
        let text = format!("{}", sample.text_value.round());
        crate::live_draw::draw_glyph_centered(
            config,
            canvas,
            &crate::live_draw::CenteredGlyph {
                text: &text,
                centre: Point::new(cx, cy),
                font_size: config.fonts.label_size,
                colour: [pt.rgb[0], pt.rgb[1], pt.rgb[2], pt.alpha * 0.95 * pct_alpha],
                shadow_alpha: 0.0,
                bold: false,
            },
        );
    }
}

fn draw_workspaces_icon(
    canvas: &Canvas,
    config: &DockConfig,
    workspace: i64,
    cx: f64,
    cy: f64,
    size: f64,
    skip_disc: bool,
) {
    if !skip_disc {
        canvas.fill_circle(cx, cy, size / 2.0, config.disc_paint());
    }
    let text = workspace.clamp(1, 11).to_string();
    let gc = config.appearance.glyph_colour;
    crate::live_draw::draw_glyph_centered(
        config,
        canvas,
        &crate::live_draw::CenteredGlyph {
            text: &text,
            centre: Point::new(cx, cy),
            font_size: config.fonts.label_size,
            colour: [gc.rgb[0], gc.rgb[1], gc.rgb[2], gc.alpha],
            shadow_alpha: config.appearance.text_shadow.alpha,
            bold: false,
        },
    );
}

fn draw_visual_entry(
    canvas: &Canvas,
    scene: &DockScene<'_>,
    entry: &SceneEntry,
    visual: &LiveVisual,
) {
    match visual {
        LiveVisual::Battery(sample) => draw_battery_visual(canvas, scene, entry, sample),
        LiveVisual::Workspaces(sample) => draw_workspaces_visual(canvas, scene, entry, sample),
        LiveVisual::Step(sample) => draw_step_visual(canvas, scene, entry, sample),
    }
}

fn draw_battery_visual(
    canvas: &Canvas,
    scene: &DockScene<'_>,
    entry: &SceneEntry,
    sample: &BatterySample,
) {
    let config = scene.config;
    let size = config.layout.icon_size;
    if entry.panel_open {
        crate::live_draw::draw_continuous_panel(
            canvas,
            config,
            scene.geometry,
            entry.slot,
            sample.value,
            sample.growth,
            |local, cx, cy, sz, rf, skip| {
                draw_battery_icon(local, config, sample, Point::new(cx, cy), sz, rf, skip)
            },
        );
        return;
    }
    let (x, y) = icon_xy(scene, entry.slot);
    draw_battery_icon(
        canvas,
        config,
        sample,
        Point::new(x + size / 2.0, y + size / 2.0),
        size,
        sample.ring_fill,
        false,
    );
}

fn draw_workspaces_visual(
    canvas: &Canvas,
    scene: &DockScene<'_>,
    entry: &SceneEntry,
    sample: &WorkspacesSample,
) {
    let config = scene.config;
    let size = config.layout.icon_size;
    if entry.panel_open {
        crate::live_draw::draw_continuous_panel(
            canvas,
            config,
            scene.geometry,
            entry.slot,
            sample.value,
            sample.growth,
            |local, cx, cy, sz, _rf, skip| {
                draw_workspaces_icon(local, config, sample.workspace, cx, cy, sz, skip)
            },
        );
        return;
    }
    let (x, y) = icon_xy(scene, entry.slot);
    draw_workspaces_icon(
        canvas,
        config,
        sample.workspace,
        x + size / 2.0,
        y + size / 2.0,
        size,
        false,
    );
}

fn step_sample_options(
    config: &DockConfig,
    sample: &StepSample,
) -> Vec<(String, crate::config::ConfigColour)> {
    let colours = step_colour_list(config, &sample.key);
    let (lock_inhibit, lock_dnd) = match sample.icon {
        crate::live::StepIcon::LockSession {
            inhibit,
            dnd_enabled,
        } => (inhibit, dnd_enabled),
        _ => (false, false),
    };
    sample
        .steps
        .iter()
        .enumerate()
        .map(|(index, emoji)| {
            let colour = if sample.key == APPLET_LOCK_SESSION {
                config.lock_session_step_colour(index, lock_inhibit, lock_dnd)
            } else {
                colours
                    .get(index)
                    .copied()
                    .unwrap_or(config.appearance.glyph_colour)
            };
            (emoji.clone(), colour)
        })
        .collect()
}

fn draw_step_visual(
    canvas: &Canvas,
    scene: &DockScene<'_>,
    entry: &SceneEntry,
    sample: &StepSample,
) {
    let config = scene.config;
    let size = config.layout.icon_size;
    if entry.panel_open {
        let options = step_sample_options(config, sample);
        crate::live_draw::draw_step_panel(
            canvas,
            config,
            scene.geometry,
            &crate::live_draw::StepPanelSpec {
                slot: entry.slot,
                display: sample.display,
                count: sample.steps.len(),
                growth: sample.growth,
                options: &options,
                skip_step0: sample.skip_step0,
                icon: &sample.icon,
                key: &sample.key,
                spin_index: sample.spin_index,
                spin_angle: sample.spin_angle,
                glyph_reveal: sample.glyph_reveal,
            },
        );
        return;
    }
    let (x, y) = icon_xy(scene, entry.slot);
    crate::live_draw::draw_closed_step_icon(
        canvas,
        config,
        &sample.key,
        &sample.icon,
        Point::new(x + size / 2.0, y + size / 2.0),
        size,
        sample.ring_fill,
    );
}

fn icon_xy_for(scene: &DockScene<'_>, entry: &SceneEntry) -> (f64, f64) {
    if !entry.panel_open {
        return icon_xy(scene, entry.slot);
    }
    let sample = scene.samples.get(&entry.name);
    if let Some((value, growth, _)) = sample.and_then(visual_centre) {
        let size = scene.config.layout.icon_size;
        let pill = panel_pill_geometry(scene.config, scene.geometry, growth, value, 0.0, 100.0);
        return match scene.geometry.grow_axis {
            Axis::Y => (entry.slot.round(), pill.icon_centre_y - size / 2.0),
            Axis::X => (pill.icon_centre_y - size / 2.0, entry.slot.round()),
        };
    }
    let Some(live) = sample.and_then(|sample| sample.live.as_ref()) else {
        return icon_xy(scene, entry.slot);
    };
    let size = scene.config.layout.icon_size;
    let radius = size / 2.0;
    let pill = if live.dragging {
        crate::panels::panel_pill_geometry_dragging(
            scene.config,
            scene.geometry,
            live.growth,
            live.value,
            0.0,
            100.0,
        )
    } else {
        panel_pill_geometry(
            scene.config,
            scene.geometry,
            live.growth,
            live.value,
            0.0,
            100.0,
        )
    };
    match scene.geometry.grow_axis {
        Axis::Y => (entry.slot.round(), pill.icon_centre_y - radius),
        Axis::X => (pill.icon_centre_y - radius, entry.slot.round()),
    }
}

fn generic_entry_local(
    canvas: &Canvas,
    scene: &DockScene<'_>,
    entry: &SceneEntry,
    cx: f64,
    cy: f64,
) {
    let config = scene.config;
    let size = config.layout.icon_size;
    let radius = size / 2.0;
    let sample = scene.samples.get(&entry.name);
    canvas.fill_circle(cx, cy, radius, config.disc_paint());
    if entry.name == APPLET_OVERFLOW {
        draw_clock_applet(
            config,
            canvas,
            cx,
            cy,
            scene.clock,
            scene.row_active,
            scene.caret_angle,
        );
        return;
    }
    if let Some(sample) = sample {
        if let Some(percent) = sample.percent {
            let thickness = config.appearance.ring_thickness;
            let ring_radius = (size - thickness) / 2.0;
            let ring = RingSpec {
                start: 0.0,
                end: percent.clamp(0.0, 100.0),
                colour: ring_colour(config, &entry.name),
            };
            canvas.draw_rings(Point::new(cx, cy), ring_radius, thickness, &[ring], 1.0);
            if let Some(glyph) = config.fallback_glyph(&entry.name) {
                draw_glyph(
                    config,
                    canvas,
                    Point::new(cx, cy),
                    glyph,
                    config.fonts.icon_size,
                    Paint::new(0.9, 0.9, 0.9, 1.0),
                    TextStyleWeight::Normal,
                );
            }
            return;
        }
        if let Some(label) = &sample.label {
            draw_glyph(
                config,
                canvas,
                Point::new(cx, cy),
                label,
                config.fonts.label_size,
                config.appearance.glyph_colour.paint(),
                TextStyleWeight::Normal,
            );
            return;
        }
    }
    if let Some(glyph) = config.fallback_glyph(&entry.name) {
        draw_glyph(
            config,
            canvas,
            Point::new(cx, cy),
            glyph,
            config.fonts.icon_size,
            config.appearance.glyph_colour.paint(),
            TextStyleWeight::Normal,
        );
    }
}

fn draw_closed_entry_local(canvas: &Canvas, scene: &DockScene<'_>, entry: &SceneEntry) {
    let config = scene.config;
    let size = config.layout.icon_size;
    let cx = size / 2.0;
    let cy = size / 2.0;
    let sample = scene.samples.get(&entry.name);
    if let Some(visual) = sample.and_then(|sample| sample.visual.as_ref()) {
        match visual {
            LiveVisual::Battery(sample) => draw_battery_icon(
                canvas,
                config,
                sample,
                Point::new(cx, cy),
                size,
                sample.ring_fill,
                false,
            ),
            LiveVisual::Workspaces(sample) => {
                draw_workspaces_icon(canvas, config, sample.workspace, cx, cy, size, false)
            }
            LiveVisual::Step(sample) => crate::live_draw::draw_closed_step_icon(
                canvas,
                config,
                &sample.key,
                &sample.icon,
                Point::new(cx, cy),
                size,
                sample.ring_fill,
            ),
        }
        return;
    }
    if let Some(live) = sample.and_then(|sample| sample.live.as_ref()) {
        draw_live_entry_local(canvas, config, &entry.name, live, cx, cy, false);
        return;
    }
    generic_entry_local(canvas, scene, entry, cx, cy);
}

fn draw_scene_entry(canvas: &Canvas, scene: &DockScene<'_>, entry: &SceneEntry) {
    let config = scene.config;
    let size = config.layout.icon_size;
    let sample = scene.samples.get(&entry.name);
    if !entry.panel_open {
        let (x, y) = icon_xy(scene, entry.slot);
        let live_entry =
            sample.is_some_and(|sample| sample.live.is_some() || sample.visual.is_some());
        if live_entry {
            paint_widget(canvas, x, y, size, size, |local| {
                draw_closed_entry_local(local, scene, entry);
            });
        } else {
            generic_entry_local(canvas, scene, entry, x + size / 2.0, y + size / 2.0);
        }
        return;
    }
    if let Some(visual) = sample.and_then(|sample| sample.visual.as_ref()) {
        draw_visual_entry(canvas, scene, entry, visual);
        return;
    }
    if let Some(live) = sample.and_then(|sample| sample.live.as_ref()) {
        draw_continuous_pill(canvas, config, scene.geometry, entry.slot, live);
        let (x, y) = icon_xy_for(scene, entry);
        paint_widget(canvas, x, y, size, size, |local| {
            draw_live_entry_local(
                local,
                config,
                &entry.name,
                live,
                size / 2.0,
                size / 2.0,
                true,
            );
        });
        return;
    }
    let (x, y) = if sample.and_then(|sample| sample.percent).is_some() {
        let (ix, iy) = icon_xy_for(scene, entry);
        (ix, iy)
    } else {
        icon_xy(scene, entry.slot)
    };
    paint_widget(canvas, x, y, size, size, |local| {
        generic_entry_local(local, scene, entry, size / 2.0, size / 2.0);
    });
}

fn live_strip_span(scene: &DockScene<'_>) -> (f64, f64) {
    if let Some((start, end)) = scene.pill_span {
        let a = start.clamp(0.0, scene.band_len);
        let b = end.clamp(a, scene.band_len);
        return (a, b);
    }
    let icon_size = scene.config.layout.icon_size;
    let mut start = f64::INFINITY;
    let mut end = f64::NEG_INFINITY;
    for entry in &scene.entries {
        if entry.hidden {
            continue;
        }
        start = start.min(entry.slot);
        end = end.max(entry.slot + icon_size);
    }
    if !start.is_finite() {
        return (0.0, scene.band_len);
    }
    let a = start.clamp(0.0, scene.band_len);
    let b = end.clamp(a, scene.band_len);
    (a, b)
}

/// Paint one applet through the eclipse mask: render it unclipped into a group,
/// then clip that group's paint to the disc complement. Clipping the
/// pre-rasterized group keeps glyph antialias identical to the unmasked paint.
fn draw_entry_outside_disc(
    canvas: &Canvas,
    scene: &DockScene<'_>,
    entry: &SceneEntry,
    centre: Point,
    radius: f64,
) {
    let cr = canvas.context();
    let _ = cr.save();
    cr.push_group();
    draw_scene_entry(canvas, scene, entry);
    let _ = cr.pop_group_to_source();
    let _ = cr.save();
    cr.new_path();
    cr.set_fill_rule(FillRule::EvenOdd);
    cr.rectangle(0.0, 0.0, scene.width, scene.height);
    cr.new_sub_path();
    cr.arc(centre.x, centre.y, radius, 0.0, std::f64::consts::TAU);
    cr.clip();
    let _ = cr.paint();
    let _ = cr.restore();
    let _ = cr.restore();
}

/// Draw one complete dock frame into `canvas`.
pub fn draw_scene(canvas: &Canvas, scene: &DockScene<'_>) {
    let displayed: Vec<&SceneEntry> = scene.entries.iter().filter(|entry| !entry.hidden).collect();
    let panels: Vec<(f64, f64)> = displayed
        .iter()
        .filter(|entry| entry.panel_open && !entry.suppressed)
        .map(|entry| (entry.slot, entry.panel_oh))
        .collect();
    let disc_slots: Vec<f64> = displayed
        .iter()
        .filter(|entry| !entry.panel_open && !entry.suppressed)
        .map(|entry| entry.slot)
        .collect();
    let recorded = scene.entries.iter().any(|entry| {
        scene
            .samples
            .get(&entry.name)
            .is_some_and(|sample| sample.live.is_some() || sample.visual.is_some())
    });
    if recorded {
        paint_widget(canvas, 0.0, 0.0, scene.width, scene.height, |local| {
            draw_pill_backdrop(
                scene.config,
                local,
                scene.geometry,
                live_strip_span(scene),
                &panels,
                &disc_slots,
            );
        });
    } else {
        draw_pill_backdrop(
            scene.config,
            canvas,
            scene.geometry,
            live_strip_span(scene),
            &panels,
            &disc_slots,
        );
    }
    if let Some(occluder) = scene.reveal_occluder {
        let icon_size = scene.config.layout.icon_size;
        let (ox, oy) = icon_xy(scene, occluder.slot);
        let centre = Point::new(ox + icon_size / 2.0, oy + icon_size / 2.0);
        let radius = icon_size / 2.0;
        let mut overflow = None;
        for entry in displayed {
            if entry.name == APPLET_OVERFLOW {
                overflow = Some(entry);
                continue;
            }
            draw_entry_outside_disc(canvas, scene, entry, centre, radius);
        }
        if let Some(entry) = overflow {
            draw_scene_entry(canvas, scene, entry);
        }
        return;
    }
    for entry in displayed {
        draw_scene_entry(canvas, scene, entry);
    }
}

/// Render one scene into a Cairo surface at the given pixel scale.
pub fn render_scene_surface(scene: &DockScene<'_>, scale: f64) -> Result<ImageSurface, UiError> {
    let target = RenderTarget::new(scene.width, scene.height, scale);
    HeadlessSurface::render(target, |canvas| {
        if scene.opacity < 0.999 {
            canvas.paint_group(scene.opacity.clamp(0.0, 1.0), |group| {
                draw_scene(group, scene)
            });
        } else {
            draw_scene(canvas, scene);
        }
    })
}

/// Render one scene into PNG bytes at the given pixel scale.
pub fn render_scene_png(scene: &DockScene<'_>, scale: f64) -> Result<Vec<u8>, UiError> {
    let target = RenderTarget::new(scene.width, scene.height, scale);
    HeadlessSurface::render_png(target, |canvas| {
        if scene.opacity < 0.999 {
            canvas.paint_group(scene.opacity.clamp(0.0, 1.0), |group| {
                draw_scene(group, scene)
            });
        } else {
            draw_scene(canvas, scene);
        }
    })
}

/// Render a row state directly.
pub fn render_row_png(
    config: &DockConfig,
    row: &DockRow,
    clock: &ClockState,
    samples: &BTreeMap<String, AppletSample>,
    scale: f64,
) -> Result<Vec<u8>, UiError> {
    let scene = DockScene::from_row(config, row, clock, samples);
    render_scene_png(&scene, scale)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::DialTime;
    use crate::config::DockConfig;
    use crate::layout::dock_geometry;
    use crate::live::ReadingUpdate;
    use crate::row::DockRow;
    use crate::state::OverflowMode;
    use std::io::Cursor;

    fn sample_map() -> BTreeMap<String, AppletSample> {
        let mut samples = BTreeMap::new();
        samples.insert("volume".into(), AppletSample::percent(72.0));
        samples.insert("brightness".into(), AppletSample::percent(60.0));
        samples.insert("workspaces".into(), AppletSample::label("3"));
        samples
    }

    fn reference_scene<'a>(
        config: &'a DockConfig,
        geometry: &'a DockGeometry,
        clock: &'a ClockState,
        samples: &'a BTreeMap<String, AppletSample>,
    ) -> DockScene<'a> {
        let icon_size = config.layout.icon_size;
        let spacing = config.layout.spacing;
        DockScene::manual(
            config,
            geometry,
            vec![
                static_scene_entry("volume", 0.0, false, icon_size),
                static_scene_entry("brightness", icon_size + spacing, false, icon_size),
                static_scene_entry("workspaces", 2.0 * (icon_size + spacing), false, icon_size),
            ],
            clock,
            samples,
        )
    }

    fn render_scene(scene: &DockScene<'_>) -> Vec<u8> {
        render_scene_png(scene, 2.0).unwrap()
    }

    struct BandScene<'a> {
        config: &'a DockConfig,
        row: &'a DockRow,
        clock: &'a ClockState,
        samples: &'a BTreeMap<String, AppletSample>,
    }

    fn static_scene_entry(name: &str, slot: f64, panel_open: bool, panel_oh: f64) -> SceneEntry {
        SceneEntry {
            name: name.into(),
            slot,
            hidden: false,
            suppressed: false,
            panel_open,
            panel_oh,
        }
    }

    fn painted_entries(row: &DockRow) -> Vec<&crate::row::RowEntry> {
        let mut painted: Vec<&crate::row::RowEntry> =
            row.entries().iter().filter(|entry| !entry.hidden).collect();
        painted.sort_by(|a, b| a.slot.total_cmp(&b.slot));
        painted
    }

    fn assert_painted_layout(row: &DockRow, icon: f64, label: &str) {
        let painted: Vec<&crate::row::RowEntry> =
            row.entries().iter().filter(|entry| !entry.hidden).collect();
        let mut opaque: Vec<&crate::row::RowEntry> = painted
            .iter()
            .copied()
            .filter(|entry| !entry.suppressed)
            .collect();
        opaque.sort_by(|a, b| a.slot.total_cmp(&b.slot));
        let occluder = row.transition_occluder_slot();
        if let Some(slot) = occluder {
            let overflow = row
                .entry(crate::config::APPLET_OVERFLOW)
                .expect("overflow entry");
            assert_eq!(slot, overflow.slot, "{label}: occluder follows overflow");
        }
        for pair in opaque.windows(2) {
            if pair[1].slot >= pair[0].slot + icon - 0.5 {
                continue;
            }
            let overflow_pair = pair[0].name == crate::config::APPLET_OVERFLOW
                || pair[1].name == crate::config::APPLET_OVERFLOW;
            assert!(
                !overflow_pair || occluder.is_some(),
                "{label}: {} overlaps overflow {} without crescent occlusion",
                pair[0].name,
                pair[1].name
            );
        }
    }

    fn band_bounds(painted: &[&crate::row::RowEntry], icon: f64) -> (f64, f64) {
        let min = painted
            .iter()
            .map(|entry| entry.slot)
            .fold(f64::INFINITY, f64::min);
        let max = painted
            .iter()
            .map(|entry| entry.slot + icon)
            .fold(f64::NEG_INFINITY, f64::max);
        (min, (max - min).max(icon).round())
    }

    fn assert_band_paint(
        scene_input: &BandScene<'_>,
        painted: &[&crate::row::RowEntry],
        min: f64,
        band_len: f64,
        pill_height: u32,
        label: &str,
    ) {
        let config = scene_input.config;
        let icon = config.layout.icon_size;
        let scene = DockScene::from_row_in_band(
            scene_input.config,
            scene_input.row,
            scene_input.clock,
            scene_input.samples,
            min,
            band_len,
        );
        let mut surface = render_scene_surface(&scene, 1.0).unwrap();
        assert_eq!(surface.height() as u32, pill_height);
        let stride = surface.stride() as usize;
        let width = surface.width() as usize;
        let data = surface.data().unwrap();
        let y0 = if config.layout.pill_height > icon {
            (pill_height as f64 - icon).round() as usize
        } else {
            0
        };
        for entry in painted {
            let x0 = (entry.slot - min).round() as i64;
            assert!(
                x0 >= 0 && x0 + icon as i64 <= width as i64,
                "{label}: {} clips outside band",
                entry.name
            );
            let mut alpha = 0u8;
            for y in y0..(y0 + icon as usize).min(pill_height as usize) {
                for x in (x0 as usize)..(x0 as usize + icon as usize).min(width) {
                    alpha = alpha.max(data[y * stride + x * 4 + 3]);
                }
            }
            assert!(alpha > 0, "{label}: {} has no painted pixels", entry.name);
        }
    }

    fn render_pixels(scene: &DockScene<'_>, scale: f64) -> (usize, usize, Vec<u8>) {
        let mut surface = render_scene_surface(scene, scale).unwrap();
        let width = surface.width() as usize;
        let height = surface.height() as usize;
        let stride = surface.stride() as usize;
        let data = surface.data().unwrap();
        let mut pixels = Vec::with_capacity(width * height * 4);
        for y in 0..height {
            pixels.extend_from_slice(&data[y * stride..y * stride + width * 4]);
        }
        (width, height, pixels)
    }

    fn pixel_channel_diff(left: &[u8], right: &[u8]) -> u8 {
        left.iter()
            .zip(right.iter())
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0)
    }

    fn changed_pixel_count(left: &[u8], right: &[u8], threshold: u8) -> usize {
        left.chunks_exact(4)
            .zip(right.chunks_exact(4))
            .filter(|(a, b)| pixel_channel_diff(a, b) >= threshold)
            .count()
    }

    fn scene_with<'a>(
        scene: &DockScene<'a>,
        entries: Vec<SceneEntry>,
        reveal_occluder: Option<RevealOccluder>,
    ) -> DockScene<'a> {
        DockScene {
            config: scene.config,
            geometry: scene.geometry,
            width: scene.width,
            height: scene.height,
            band_len: scene.band_len,
            entries,
            clock: scene.clock,
            row_active: scene.row_active,
            revealed: scene.revealed,
            caret_angle: scene.caret_angle,
            samples: scene.samples,
            opacity: scene.opacity,
            pill_span: scene.pill_span,
            reveal_occluder,
        }
    }

    fn manual_occlusion_scene<'a>(
        config: &'a DockConfig,
        geometry: &'a DockGeometry,
        clock: &'a ClockState,
        samples: &'a BTreeMap<String, AppletSample>,
        hidden: bool,
        occluder: Option<f64>,
    ) -> DockScene<'a> {
        let icon = config.layout.icon_size;
        let mut scene = DockScene::manual(
            config,
            geometry,
            vec![SceneEntry {
                name: "probe".into(),
                slot: 0.0,
                hidden,
                suppressed: false,
                panel_open: false,
                panel_oh: icon,
            }],
            clock,
            samples,
        );
        scene.reveal_occluder = occluder.map(|slot| RevealOccluder { slot });
        scene
    }

    fn decode(bytes: &[u8]) -> (i32, i32, Vec<u8>) {
        let surface = cairo::ImageSurface::create_from_png(&mut Cursor::new(bytes)).unwrap();
        let width = surface.width();
        let height = surface.height();
        let stride = surface.stride();
        let mut rgba = Vec::new();
        surface
            .with_data(|data| {
                for y in 0..height {
                    for x in 0..width {
                        let offset = (y * stride + x * 4) as usize;
                        rgba.push(data[offset + 2]);
                        rgba.push(data[offset + 1]);
                        rgba.push(data[offset]);
                        rgba.push(data[offset + 3]);
                    }
                }
            })
            .unwrap();
        (width, height, rgba)
    }

    #[test]
    fn battery_watt_readout_turns_red_only_when_ac_online_while_discharging() {
        let config = DockConfig::default();
        let red_pixels = |status: &str, ac_online: Option<bool>, watt_colour: &str| -> usize {
            let sample = BatterySample {
                value: 50.0,
                text_value: 50.0,
                percentage: 50.0,
                status: status.to_string(),
                ac_online,
                wattage: Some(15.0),
                wattage_readout: None,
                cap: None,
                counter: None,
                watt_colour: watt_colour.to_string(),
                growth: 0.0,
                ring_fill: 1.0,
                level_fade: Vec::new(),
            };
            let (surface, cr) = Canvas::new_surface(34, 34).unwrap();
            let canvas = Canvas::new(&cr);
            canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
            draw_battery_icon(
                &canvas,
                &config,
                &sample,
                Point::new(17.0, 17.0),
                34.0,
                1.0,
                false,
            );
            surface.flush();
            let mut count = 0usize;
            surface
                .with_data(|data| {
                    let stride = surface.stride() as usize;
                    for y in 0..34usize {
                        for x in 0..34usize {
                            let i = y * stride + x * 4;
                            let b = u32::from(data[i]);
                            let g = u32::from(data[i + 1]);
                            let r = u32::from(data[i + 2]);
                            let a = u32::from(data[i + 3]);
                            if a > 60 && r > g + 40 && r > b + 40 {
                                count += 1;
                            }
                        }
                    }
                })
                .unwrap();
            count
        };
        assert!(
            red_pixels("Discharging", Some(true), "none") > 0,
            "AC online while discharging must paint the watt readout red"
        );
        assert!(
            red_pixels("Discharging", Some(true), "green") > 0,
            "discharging while on AC overrides the profile colour"
        );
        assert_eq!(
            red_pixels("Charging", Some(true), "none"),
            0,
            "charging on AC keeps the normal watt colour"
        );
        assert_eq!(
            red_pixels("Full", Some(true), "none"),
            0,
            "plugged idle keeps the normal watt colour"
        );
        assert_eq!(
            red_pixels("Discharging", Some(false), "none"),
            0,
            "unplugged discharging keeps the normal watt colour"
        );
        assert_eq!(
            red_pixels("Discharging", None, "none"),
            0,
            "unknown AC state keeps the normal watt colour"
        );
    }

    #[test]
    fn renders_are_deterministic_and_dimensions_follow_layout() {
        let config = DockConfig::default();
        let geometry = dock_geometry("bottom-middle", &config.layout);
        let clock = ClockState::resting(DialTime::fixed(12, 0, 0));
        let samples = sample_map();
        let scene = reference_scene(&config, &geometry, &clock, &samples);
        assert_eq!(scene.width, 114.0);
        assert_eq!(scene.height, 140.0);
        let first = render_scene(&scene);
        let second = render_scene(&scene);
        assert_eq!(first, second);
        let (width, height, _) = decode(&first);
        assert_eq!((width, height), (228, 280));
    }

    #[test]
    fn clock_hover_and_active_states_render_distinct_carets() {
        let config = DockConfig::default();
        let geometry = dock_geometry("bottom-middle", &config.layout);
        let samples = sample_map();
        fn clock_scene<'a>(
            config: &'a DockConfig,
            geometry: &'a DockGeometry,
            clock: &'a ClockState,
            samples: &'a BTreeMap<String, AppletSample>,
            caret_angle: f64,
        ) -> DockScene<'a> {
            let icon_size = config.layout.icon_size;
            let spacing = config.layout.spacing;
            let mut scene = DockScene::manual(
                config,
                geometry,
                vec![
                    static_scene_entry("overflow", icon_size + spacing, false, icon_size),
                    static_scene_entry("workspaces", 2.0 * (icon_size + spacing), false, icon_size),
                ],
                clock,
                samples,
            );
            scene.caret_angle = caret_angle;
            scene
        }
        let resting = ClockState::resting(DialTime::fixed(12, 0, 0));
        let hovered = ClockState::hovering(DialTime::fixed(12, 0, 0));
        let active = ClockState::active(DialTime::fixed(12, 0, 0));
        let base = render_scene_png(
            &clock_scene(&config, &geometry, &resting, &samples, 0.0),
            2.0,
        )
        .unwrap();
        let hover = render_scene_png(
            &clock_scene(&config, &geometry, &hovered, &samples, 0.0),
            2.0,
        )
        .unwrap();
        let active_bytes = render_scene_png(
            &clock_scene(
                &config,
                &geometry,
                &active,
                &samples,
                std::f64::consts::PI / 2.0,
            ),
            2.0,
        )
        .unwrap();
        assert_ne!(base, hover);
        assert_ne!(hover, active_bytes);
    }

    #[test]
    fn row_scene_covers_default_reveal_and_move_states() {
        let config = DockConfig::default();
        let samples = sample_map();
        let clock = ClockState::resting(DialTime::fixed(12, 0, 0));
        let mut row = DockRow::with_applets(
            config.clone(),
            vec![
                "volume".into(),
                "brightness".into(),
                "workspaces".into(),
                "wifi".into(),
            ],
            "bottom-middle",
            OverflowMode::Auto,
            1440.0,
            900.0,
        );
        row.initial_layout();
        let default_scene = DockScene::from_row(&config, &row, &clock, &samples);
        let default_png = render_row_png(&config, &row, &clock, &samples, 2.0).unwrap();
        let (width, height, _) = decode(&default_png);
        assert_eq!(width, (default_scene.width * 2.0) as i32);
        assert_eq!(height, 280);

        row.begin_reveal(0.0);
        row.complete_session(0.0);
        let revealed_png = render_row_png(&config, &row, &clock, &samples, 2.0).unwrap();
        assert_ne!(default_png, revealed_png);

        row.enter_move_mode(0.0);
        let move_png = render_row_png(&config, &row, &clock, &samples, 2.0).unwrap();
        assert_ne!(default_png, move_png);
        let (move_width, move_height, _) = decode(&move_png);
        assert_eq!((move_width, move_height), (68, 280));
    }

    #[test]
    fn live_volume_frames_render_growth_and_ring_crossfade() {
        use tinshell_applets::domains::volume::{SpeakerKind, VolumeState};
        let config = DockConfig::default();
        let geometry = dock_geometry("bottom-middle", &config.layout);
        let clock = ClockState::resting(DialTime::fixed(12, 0, 0));
        let state = VolumeState {
            available: true,
            volume: 72.0,
            muted: false,
            kind: SpeakerKind::Speaker,
        };
        let applet = crate::live::LiveApplet::from_volume(&state, 0.0, &config);
        let render = |panel_open: bool, growth: f64, oh: f64| {
            let sample = applet.sample(panel_open, growth, oh, &config, &geometry);
            let mut samples = BTreeMap::new();
            samples.insert("volume".into(), AppletSample::live(sample));
            let scene = DockScene::manual(
                &config,
                &geometry,
                vec![static_scene_entry("volume", 0.0, panel_open, oh)],
                &clock,
                &samples,
            );
            render_scene_png(&scene, 2.0).unwrap()
        };
        let resting = render(false, 0.0, 34.0);
        assert_eq!(resting, render(false, 0.0, 34.0));
        let opening = render(true, 0.5, 87.0);
        let settled = render(true, 1.0, 140.0);
        assert_ne!(resting, opening);
        assert_ne!(opening, settled);
        assert_eq!(settled, render(true, 1.0, 140.0));
    }

    #[test]
    fn live_volume_and_brightness_transient_crossfade_glyph_to_readout_and_back() {
        use tinshell_applets::domains::volume::{SpeakerKind, VolumeState};
        let config = DockConfig::default();
        let geometry = dock_geometry("bottom-middle", &config.layout);
        let clock = ClockState::resting(DialTime::fixed(12, 0, 0));
        let render = |name: &str, applet: &crate::live::LiveApplet, scale: f64| {
            let sample = applet.sample(false, 0.0, 34.0, &config, &geometry);
            let mut samples = BTreeMap::new();
            samples.insert(name.into(), AppletSample::live(sample));
            let scene = DockScene::manual(
                &config,
                &geometry,
                vec![static_scene_entry(name, 0.0, false, 34.0)],
                &clock,
                &samples,
            );
            render_scene_png(&scene, scale).unwrap()
        };

        for scale in [1.0, 2.0] {
            let state = VolumeState {
                available: true,
                volume: 72.0,
                muted: false,
                kind: SpeakerKind::Speaker,
            };
            let mut volume = crate::live::LiveApplet::from_volume(&state, 0.0, &config);
            let resting = render("volume", &volume, scale);
            volume.apply_reading(&ReadingUpdate {
                reading: 40.0,
                muted: false,
                available: true,
                kind: "speaker",
                now_ms: 1_000.0,
                config: &config,
                panel_open: false,
                panel_closing: false,
            });
            assert_eq!(render("volume", &volume, scale), resting);
            volume.advance(1_090.0, &config, false, false, false);
            let mid = render("volume", &volume, scale);
            assert_ne!(mid, resting, "volume mid crossfade at {scale}x");
            volume.advance(1_180.0, &config, false, false, false);
            let readout = render("volume", &volume, scale);
            assert_ne!(readout, resting, "volume readout at {scale}x");
            assert_ne!(readout, mid, "volume readout differs from mid at {scale}x");
            volume.advance(3_000.0, &config, false, false, false);
            volume.advance(3_180.0, &config, false, false, false);
            let returned = render("volume", &volume, scale);
            let mut settled = crate::live::LiveApplet::from_volume(
                &VolumeState {
                    available: true,
                    volume: 40.0,
                    muted: false,
                    kind: SpeakerKind::Speaker,
                },
                0.0,
                &config,
            );
            settled.advance(3_180.0, &config, false, false, false);
            assert_eq!(
                returned,
                render("volume", &settled, scale),
                "volume glyph returns after hold at {scale}x"
            );

            let mut brightness = crate::live::LiveApplet::from_brightness(80.0, 0.0, &config);
            let resting = render("brightness", &brightness, scale);
            brightness.apply_reading(&ReadingUpdate {
                reading: 30.0,
                muted: false,
                available: true,
                kind: "",
                now_ms: 1_000.0,
                config: &config,
                panel_open: false,
                panel_closing: false,
            });
            assert_eq!(render("brightness", &brightness, scale), resting);
            brightness.advance(1_090.0, &config, false, false, false);
            let mid = render("brightness", &brightness, scale);
            assert_ne!(mid, resting, "brightness mid crossfade at {scale}x");
            brightness.advance(1_180.0, &config, false, false, false);
            let readout = render("brightness", &brightness, scale);
            assert_ne!(readout, resting, "brightness readout at {scale}x");
            assert_ne!(
                readout, mid,
                "brightness readout differs from mid at {scale}x"
            );
            brightness.advance(3_000.0, &config, false, false, false);
            brightness.advance(3_180.0, &config, false, false, false);
            let returned = render("brightness", &brightness, scale);
            let mut settled = crate::live::LiveApplet::from_brightness(30.0, 0.0, &config);
            settled.advance(3_180.0, &config, false, false, false);
            assert_eq!(
                returned,
                render("brightness", &settled, scale),
                "brightness glyph returns after hold at {scale}x"
            );
        }
    }

    #[test]
    fn clock_modes_render_distinct_dock_frames() {
        let mut config = DockConfig::default();
        let samples = BTreeMap::new();
        let mut row = DockRow::with_applets(
            config.clone(),
            vec!["volume".into()],
            "bottom-middle",
            OverflowMode::Show,
            1440.0,
            900.0,
        );
        row.initial_layout();
        let time = DialTime::fixed(12, 0, 0);
        let clock = ClockState::resting(time);
        let digital = render_row_png(&config, &row, &clock, &samples, 2.0).unwrap();
        config.appearance.clock.mode = crate::config::ClockMode::Analogue;
        let analogue = render_row_png(&config, &row, &clock, &samples, 2.0).unwrap();
        config.appearance.clock.mode = crate::config::ClockMode::Clean;
        let clean = render_row_png(&config, &row, &clock, &samples, 2.0).unwrap();
        assert_ne!(digital, analogue);
        assert_ne!(analogue, clean);
    }

    #[test]
    fn mode_transition_frames_from_revealed_session_settle_to_fresh_pixels() {
        let config = DockConfig::default();
        let samples = sample_map();
        let clock = ClockState::resting(DialTime::fixed(12, 0, 0));
        let icon = config.layout.icon_size;
        let pill_height = config.layout.pill_height.round() as u32;
        let settle_limit_ms =
            config.timing.pill_anim * crate::row::OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR * 4.0
                + 5_000.0;
        let modes = [OverflowMode::Show, OverflowMode::Hide, OverflowMode::Auto];
        for from in modes {
            for to in modes {
                if from == to {
                    continue;
                }
                let mut row = DockRow::with_applets(
                    config.clone(),
                    config.applets.clone(),
                    "bottom-middle",
                    from,
                    1440.0,
                    900.0,
                );
                row.initial_layout();
                row.settle_animations();
                let revealed = row.begin_reveal(0.0);
                if revealed {
                    row.complete_session(0.0);
                }
                row.set_mode(to, 100.0);
                let mut t = 100.0_f64;
                let mut pending_transition =
                    crate::row::is_overflow_transition_pair(from, to) && row.is_revealed();
                loop {
                    row.tick(t);
                    let painted = painted_entries(&row);
                    let label = format!("{from:?}->{to:?} reveal={revealed} t={t}");
                    assert_painted_layout(&row, icon, &label);
                    let (min, band_len) = band_bounds(&painted, icon);
                    let scene_input = BandScene {
                        config: &config,
                        row: &row,
                        clock: &clock,
                        samples: &samples,
                    };
                    assert_band_paint(&scene_input, &painted, min, band_len, pill_height, &label);
                    if pending_transition
                        && !row.is_animating()
                        && !row.is_revealing()
                        && !row.has_collapse_deadline()
                    {
                        assert!(
                            !row.is_revealed(),
                            "normal collapse settles before transition"
                        );
                        pending_transition = false;
                        row.set_mode(to, t);
                        assert!(
                            row.is_animating(),
                            "transition starts once overflow settled"
                        );
                        continue;
                    }
                    if !row.is_animating() && !row.is_revealing() && !row.has_collapse_deadline() {
                        assert!(
                            !pending_transition,
                            "collapse must settle before transition"
                        );
                        break;
                    }
                    t = row.next_deadline_ms(t).expect("transition frame deadline");
                    assert!(
                        t <= settle_limit_ms,
                        "{from:?}->{to:?} reveal={revealed} t={t} limit={settle_limit_ms}"
                    );
                }
                let mut fresh = DockRow::with_applets(
                    config.clone(),
                    config.applets.clone(),
                    "bottom-middle",
                    to,
                    1440.0,
                    900.0,
                );
                fresh.initial_layout();
                fresh.settle_animations();
                let final_scene = DockScene::from_row(&config, &row, &clock, &samples);
                let fresh_scene = DockScene::from_row(&config, &fresh, &clock, &samples);
                assert_eq!(
                    render_scene_png(&final_scene, 1.0).unwrap(),
                    render_scene_png(&fresh_scene, 1.0).unwrap(),
                    "{from:?}->{to:?} reveal={revealed} final pixels must match settled"
                );
            }
        }
    }

    #[test]
    fn visibility_transitions_use_shared_overflow_animation_and_settle_to_fresh_pixels() {
        let config = DockConfig::default();
        let samples = sample_map();
        let clock = ClockState::resting(DialTime::fixed(12, 0, 0));
        let duration = config.timing.pill_anim * crate::row::OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR;
        let mut row = DockRow::with_applets(
            config.clone(),
            config.applets.clone(),
            "bottom-middle",
            OverflowMode::Auto,
            1440.0,
            900.0,
        );
        row.initial_layout();
        row.settle_animations();
        let frame_before =
            render_scene_png(&DockScene::from_row(&config, &row, &clock, &samples), 1.0).unwrap();
        row.tick(100.0);
        row.set_applet_hidden("wifi", true);
        assert!(row.is_overflow_transitioning(), "hide must transition");
        assert!(row.blocks_interaction());
        row.tick(100.0 + duration / 4.0);
        let scene = DockScene::from_row(&config, &row, &clock, &samples);
        assert!(scene.reveal_occluder.is_some(), "hide sweep occludes");
        let frame_mid = render_scene_png(&scene, 1.0).unwrap();
        assert_ne!(
            frame_mid, frame_before,
            "hide must paint intermediate frames"
        );
        row.tick(100.0 + 2.0 * duration);
        assert!(row.entry("wifi").unwrap().hidden);
        assert!(!row.is_overflow_transitioning());
        assert!(!row.blocks_interaction());
        assert!(!row.is_animating());
        let mut fresh = DockRow::with_applets(
            config.clone(),
            config.applets.clone(),
            "bottom-middle",
            OverflowMode::Auto,
            1440.0,
            900.0,
        );
        fresh.initial_layout();
        fresh.set_applet_hidden("wifi", true);
        fresh.settle_animations();
        assert_eq!(
            render_scene_png(&DockScene::from_row(&config, &row, &clock, &samples), 1.0).unwrap(),
            render_scene_png(&DockScene::from_row(&config, &fresh, &clock, &samples), 1.0).unwrap(),
            "hidden row must settle to fresh pixels"
        );

        let t0 = 100.0 + 2.0 * duration + 100.0;
        row.tick(t0);
        row.set_applet_hidden("wifi", false);
        assert!(row.is_overflow_transitioning(), "unhide must transition");
        assert!(row.blocks_interaction());
        assert!(row.entry("wifi").unwrap().hidden);
        row.tick(t0 + duration / 2.0);
        let scene = DockScene::from_row(&config, &row, &clock, &samples);
        assert!(scene.reveal_occluder.is_some(), "unhide grow occludes");
        let frame_mid = render_scene_png(&scene, 1.0).unwrap();
        assert_ne!(
            frame_mid, frame_before,
            "unhide must paint intermediate frames"
        );
        row.tick(t0 + duration + duration / 2.0);
        let scene = DockScene::from_row(&config, &row, &clock, &samples);
        assert!(scene.reveal_occluder.is_some(), "unhide sweep occludes");
        assert!(!row.entry("wifi").unwrap().hidden);
        row.tick(t0 + 2.0 * duration);
        assert!(!row.is_animating());
        assert!(!row.is_overflow_transitioning());
        assert!(!row.blocks_interaction());
        let mut fresh = DockRow::with_applets(
            config.clone(),
            config.applets.clone(),
            "bottom-middle",
            OverflowMode::Auto,
            1440.0,
            900.0,
        );
        fresh.initial_layout();
        fresh.settle_animations();
        assert_eq!(
            render_scene_png(&DockScene::from_row(&config, &row, &clock, &samples), 1.0).unwrap(),
            render_scene_png(&DockScene::from_row(&config, &fresh, &clock, &samples), 1.0).unwrap(),
            "unhidden row must settle to fresh pixels"
        );
    }

    #[test]
    fn overflow_expansion_and_contraction_paint_full_opacity_outside_eclipse_mask() {
        let config = DockConfig::default();
        let samples = sample_map();
        let clock = ClockState::resting(DialTime::fixed(12, 0, 0));
        let icon = config.layout.icon_size;
        let duration = crate::row::overflow_eval_duration_ms(config.timing.pill_anim);
        for position in ["bottom-middle", "right-middle"] {
            for scale in [1.0, 2.0] {
                for expanding in [true, false] {
                    let mut row = transition_test_row(position, OverflowMode::Auto);
                    let start = if expanding {
                        1_000.0
                    } else {
                        assert!(row.begin_reveal(1_000.0));
                        row.complete_session(1_000.0);
                        1_000.0
                    };
                    if expanding {
                        assert!(row.begin_reveal(start));
                    } else {
                        assert!(row.collapse(start));
                    }
                    let mut checked = 0usize;
                    for step in 1..=15 {
                        let fraction = f64::from(step) / 16.0;
                        let t = start + duration * fraction;
                        row.tick(t);
                        assert!(row.is_revealing(), "{position} {scale}x t={t}: fan active");
                        let scene = DockScene::from_row(&config, &row, &clock, &samples);
                        let occluder = scene
                            .reveal_occluder
                            .expect("fan transition masks through the eclipse disc");
                        for entry in row.entries() {
                            if entry.name != "overflow" && !entry.hidden {
                                assert!(
                                    !entry.suppressed || !expanding,
                                    "{position} {scale}x t={t}: {} visible",
                                    entry.name
                                );
                            }
                        }
                        let reference_entries: Vec<SceneEntry> = scene
                            .entries
                            .iter()
                            .map(|entry| SceneEntry {
                                name: entry.name.clone(),
                                slot: entry.slot,
                                hidden: entry.hidden,
                                suppressed: entry.suppressed,
                                panel_open: entry.panel_open,
                                panel_oh: entry.panel_oh,
                            })
                            .collect();
                        let reference = scene_with(&scene, reference_entries, None);
                        let (width, height, masked) = render_pixels(&scene, scale);
                        let (_, _, full) = render_pixels(&reference, scale);
                        let Some(target) = scene.entries.iter().find(|entry| {
                            entry.name != "overflow"
                                && !entry.hidden
                                && (0.15 * icon..=0.75 * icon)
                                    .contains(&(entry.slot - occluder.slot).abs())
                        }) else {
                            continue;
                        };
                        checked += 1;
                        let (ix, iy) = icon_xy(&scene, target.slot);
                        let (ox, oy) = icon_xy(&scene, occluder.slot);
                        let centre = Point::new(ox + icon / 2.0, oy + icon / 2.0);
                        let radius = icon / 2.0;
                        let margin = 2.5 / scale;
                        let mut outside_pixels = 0usize;
                        let mut masked_inside = 0usize;
                        for py in 0..height {
                            for px in 0..width {
                                let lx = (px as f64 + 0.5) / scale;
                                let ly = (py as f64 + 0.5) / scale;
                                let offset = (py * width + px) * 4;
                                let dist =
                                    ((lx - centre.x).powi(2) + (ly - centre.y).powi(2)).sqrt();
                                let in_box =
                                    lx >= ix && lx <= ix + icon && ly >= iy && ly <= iy + icon;
                                if in_box
                                    && dist > radius + margin
                                    && pixel_channel_diff(
                                        &masked[offset..offset + 4],
                                        &full[offset..offset + 4],
                                    ) >= 3
                                {
                                    outside_pixels += 1;
                                }
                                if dist < radius - 1.0
                                    && pixel_channel_diff(
                                        &masked[offset..offset + 4],
                                        &full[offset..offset + 4],
                                    ) >= 8
                                {
                                    masked_inside += 1;
                                }
                            }
                        }
                        assert_eq!(
                            outside_pixels, 0,
                            "{position} {scale}x t={t} expanding={expanding}: {} outside the disc must paint at full opacity",
                            target.name
                        );
                        assert!(
                            masked_inside > 0,
                            "{position} {scale}x t={t} expanding={expanding}: {} overlap is masked",
                            target.name
                        );
                    }
                    assert!(
                        checked >= 2,
                        "{position} {scale}x expanding={expanding}: eclipse frames checked {checked}"
                    );
                }
            }
        }
    }

    #[test]
    fn hide_to_show_frames_paint_growing_pill_and_crescent_reveal() {
        let config = DockConfig::default();
        let samples = sample_map();
        let clock = ClockState::resting(DialTime::fixed(12, 0, 0));
        let icon = config.layout.icon_size;
        let applets = vec![
            "volume".to_string(),
            "brightness".to_string(),
            "workspaces".to_string(),
        ];
        let mut row = DockRow::with_applets(
            config.clone(),
            applets.clone(),
            "bottom-middle",
            OverflowMode::Hide,
            1440.0,
            900.0,
        );
        row.initial_layout();
        row.settle_animations();
        row.tick(1_000.0);
        let hide_slot = row.entry("overflow").unwrap().slot;
        let hide_png = render_row_png(&config, &row, &clock, &samples, 1.0).unwrap();

        row.set_mode(OverflowMode::Show, 1_000.0);
        let duration = config.timing.pill_anim * crate::row::OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR;
        row.tick(1_000.0 + duration / 2.0);
        let mid_scene = DockScene::from_row(&config, &row, &clock, &samples);
        let (a_edge, b_edge) = row.transition_pill_span().expect("transition pill span");
        assert!(a_edge < hide_slot);
        assert_eq!(b_edge, hide_slot + icon);
        let expected_local = (0.0, b_edge - a_edge);
        let (span_start, span_end) = mid_scene.pill_span.expect("scene pill span");
        assert!((span_start - expected_local.0).abs() < 1e-6);
        assert!((span_end - expected_local.1).abs() < 1e-6);
        let mid_png = render_scene_png(&mid_scene, 1.0).unwrap();
        assert_ne!(mid_png, hide_png, "growing pill paints new frames");
        let mut surface = render_scene_surface(&mid_scene, 1.0).unwrap();
        let stride = surface.stride() as usize;
        let width = surface.width() as usize;
        let height = surface.height() as usize;
        let data = surface.data().unwrap();
        let empty_x = ((icon + 12.0) as usize).min(width.saturating_sub(1));
        let flush = if mid_scene.geometry.grow_dir < 0 {
            (config.layout.pill_height - icon).round().max(0.0) as usize
        } else {
            0
        };
        let mut empty_alpha = 0u8;
        for y in flush..(flush + icon.round() as usize).min(height) {
            empty_alpha = empty_alpha.max(data[y * stride + empty_x * 4 + 3]);
        }
        assert!(
            empty_alpha > 0,
            "growing empty pill area paints the pill backdrop"
        );
        for entry in row.entries() {
            if entry.name != "overflow" {
                assert!(entry.hidden, "applets stay hidden during grow phase");
            }
        }

        row.tick(1_000.0 + duration);
        let mut t = 1_000.0 + duration;
        let mut saw_crescent_reveal = false;
        while row.is_animating() {
            t = row.next_deadline_ms(t).expect("hide->show frame deadline");
            row.tick(t);
            if !saw_crescent_reveal
                && row
                    .entries()
                    .iter()
                    .any(|entry| entry.name != "overflow" && !entry.hidden)
            {
                saw_crescent_reveal = true;
                let scene = DockScene::from_row(&config, &row, &clock, &samples);
                let revealed = scene
                    .entries
                    .iter()
                    .find(|entry| entry.name != "overflow" && !entry.hidden)
                    .expect("revealed applet");
                let overflow = scene
                    .entries
                    .iter()
                    .find(|entry| entry.name == "overflow")
                    .expect("overflow entry");
                assert_eq!(
                    scene.reveal_occluder.map(|occluder| occluder.slot),
                    Some(overflow.slot),
                    "scene occluder follows the overflow disc"
                );
                let mut surface = render_scene_surface(&scene, 1.0).unwrap();
                let stride = surface.stride() as usize;
                let height = surface.height() as usize;
                let width = surface.width() as usize;
                let data = surface.data().unwrap();
                let x0 = revealed.slot.round().max(0.0) as usize;
                let x1 = (x0 + icon.round() as usize).min(width);
                let mut painted = 0u32;
                for y in 0..height {
                    for x in x0..x1 {
                        if data[y * stride + x * 4 + 3] > 0 {
                            painted += 1;
                        }
                    }
                }
                assert!(painted > 0, "revealed applet paints at full alpha");
            }
        }
        assert!(saw_crescent_reveal);
        assert!(!row.blocks_interaction());
    }

    #[test]
    fn crescent_occluder_masks_applet_progression_at_1x_and_2x() {
        let config = DockConfig::default();
        let clock = ClockState::resting(DialTime::fixed(12, 0, 0));
        let icon = config.layout.icon_size;
        let samples = BTreeMap::new();
        for position in ["bottom-middle", "right-middle"] {
            let geometry = dock_geometry(position, &config.layout);
            for scale in [1.0, 2.0] {
                let mut baseline_config = config.clone();
                baseline_config.appearance.disc.alpha = baseline_config.appearance.backdrop.alpha;
                let hidden = manual_occlusion_scene(
                    &baseline_config,
                    &geometry,
                    &clock,
                    &samples,
                    false,
                    None,
                );
                let full =
                    manual_occlusion_scene(&config, &geometry, &clock, &samples, false, None);
                let (width, height, hidden_px) = render_pixels(&hidden, scale);
                let (_, _, full_px) = render_pixels(&full, scale);
                let full_count = changed_pixel_count(&hidden_px, &full_px, 8);
                assert!(full_count > 0, "{position} scale {scale}: applet paints");
                let mut visible_counts = Vec::new();
                for fraction in [0.0, 0.25, 0.5, 0.75, 1.0] {
                    let slot = fraction * icon;
                    let scene = manual_occlusion_scene(
                        &config,
                        &geometry,
                        &clock,
                        &samples,
                        false,
                        Some(slot),
                    );
                    let (clip_width, clip_height, clip_px) = render_pixels(&scene, scale);
                    assert_eq!((clip_width, clip_height), (width, height));
                    let (ix, iy) = icon_xy(&scene, slot);
                    let centre = Point::new(ix + icon / 2.0, iy + icon / 2.0);
                    let radius = icon / 2.0;
                    let mut inside_checked = 0usize;
                    for py in 0..clip_height {
                        for px in 0..clip_width {
                            let lx = (px as f64 + 0.5) / scale;
                            let ly = (py as f64 + 0.5) / scale;
                            let dist = ((lx - centre.x).powi(2) + (ly - centre.y).powi(2)).sqrt();
                            let offset = (py * clip_width + px) * 4;
                            if dist > radius + 2.5 {
                                let diff = pixel_channel_diff(
                                    &clip_px[offset..offset + 4],
                                    &full_px[offset..offset + 4],
                                );
                                assert!(
                                    diff <= 8,
                                    "{position} scale {scale} slot {slot}: outside disc keeps applet paint at ({lx},{ly}) diff={diff}"
                                );
                            } else if dist < radius - 1.0 {
                                inside_checked += 1;
                                assert_eq!(
                                    &clip_px[offset..offset + 4],
                                    &hidden_px[offset..offset + 4],
                                    "{position} scale {scale} slot {slot}: disc masks applet paint"
                                );
                            }
                        }
                    }
                    if fraction < 1.0 {
                        assert!(inside_checked > 0);
                    }
                    visible_counts.push(changed_pixel_count(&clip_px, &hidden_px, 8));
                }
                assert!(
                    visible_counts.windows(2).all(|pair| pair[0] <= pair[1]),
                    "{position} scale {scale}: crescent never shrinks {visible_counts:?}"
                );
                assert!(
                    visible_counts[0] < visible_counts[1]
                        && visible_counts[1] < visible_counts[2]
                        && visible_counts[2] < visible_counts[3],
                    "{position} scale {scale}: crescent grows as the disc passes {visible_counts:?}"
                );
                assert!(
                    (visible_counts[4] as f64) >= 0.95 * full_count as f64,
                    "{position} scale {scale}: disc clears to the full applet"
                );
            }
        }
    }

    #[test]
    fn hide_to_show_eclipse_mask_draws_only_uncovered_crescent_at_1x_and_2x() {
        let config = DockConfig::default();
        let samples = sample_map();
        let clock = ClockState::resting(DialTime::fixed(12, 0, 0));
        let icon = config.layout.icon_size;
        let target_name = "volume";
        for position in ["bottom-middle", "right-middle"] {
            for scale in [1.0, 2.0] {
                let mut row = DockRow::with_applets(
                    config.clone(),
                    vec!["volume".into(), "brightness".into(), "workspaces".into()],
                    position,
                    OverflowMode::Hide,
                    1440.0,
                    900.0,
                );
                row.initial_layout();
                row.settle_animations();
                row.tick(1_000.0);
                row.set_mode(OverflowMode::Show, 1_000.0);
                let mut t = 1_000.0;
                let mut reached = false;
                for _ in 0..2_000 {
                    t = row.next_deadline_ms(t).expect("hide->show deadline");
                    row.tick(t);
                    let scene = DockScene::from_row(&config, &row, &clock, &samples);
                    let Some(occluder) = scene.reveal_occluder else {
                        continue;
                    };
                    let Some(target) = scene
                        .entries
                        .iter()
                        .find(|entry| entry.name == target_name && !entry.hidden)
                    else {
                        continue;
                    };
                    if occluder.slot - target.slot >= icon * 0.45 {
                        reached = true;
                        break;
                    }
                }
                assert!(reached, "sweep reaches halfway eclipse");
                let scene = DockScene::from_row(&config, &row, &clock, &samples);
                let occluder = scene.reveal_occluder.expect("sweep occluder");
                let target = scene
                    .entries
                    .iter()
                    .find(|entry| entry.name == target_name)
                    .expect("revealed target")
                    .clone();
                assert!(
                    occluder.slot > target.slot && occluder.slot < target.slot + icon,
                    "{position} scale {scale}: disc overlaps the revealed applet"
                );
                let hidden_scene = scene_with(
                    &scene,
                    scene
                        .entries
                        .iter()
                        .cloned()
                        .map(|mut entry| {
                            if entry.name == target_name {
                                entry.hidden = true;
                            }
                            entry
                        })
                        .collect(),
                    Some(occluder),
                );
                let full_scene = scene_with(&scene, scene.entries.clone(), None);
                let (width, height, clipped_px) = render_pixels(&scene, scale);
                let (_, _, hidden_px) = render_pixels(&hidden_scene, scale);
                let (_, _, full_px) = render_pixels(&full_scene, scale);
                assert_eq!(hidden_px.len(), clipped_px.len());
                assert_eq!(full_px.len(), clipped_px.len());
                let (ix, iy) = icon_xy(&scene, occluder.slot);
                let centre = Point::new(ix + icon / 2.0, iy + icon / 2.0);
                let radius = icon / 2.0;
                let interior_margin = 2.5 / scale;
                let mut edge_antialias = 0usize;
                for py in 0..height {
                    for px in 0..width {
                        let lx = (px as f64 + 0.5) / scale;
                        let ly = (py as f64 + 0.5) / scale;
                        let dist = ((lx - centre.x).powi(2) + (ly - centre.y).powi(2)).sqrt();
                        let offset = (py * width + px) * 4;
                        let clipped = &clipped_px[offset..offset + 4];
                        let hidden = &hidden_px[offset..offset + 4];
                        let full = &full_px[offset..offset + 4];
                        if dist < radius - interior_margin {
                            assert_eq!(
                                clipped, hidden,
                                "{position} scale {scale}: disc interior has no applet at ({lx},{ly})"
                            );
                        } else if dist > radius + 2.5 {
                            let diff = pixel_channel_diff(clipped, full);
                            assert!(
                                diff <= 2,
                                "{position} scale {scale}: uncovered region keeps applet paint at ({lx},{ly}) diff={diff} clipped={clipped:?} full={full:?} hidden={hidden:?}"
                            );
                        } else if pixel_channel_diff(full, hidden) >= 8
                            && pixel_channel_diff(clipped, hidden) >= 1
                            && pixel_channel_diff(clipped, full) >= 1
                        {
                            edge_antialias += 1;
                        }
                    }
                }
                assert!(
                    edge_antialias > 0,
                    "{position} scale {scale}: eclipse edge is antialiased"
                );
                let visible = changed_pixel_count(&clipped_px, &hidden_px, 8);
                let full = changed_pixel_count(&full_px, &hidden_px, 8);
                assert!(
                    visible > 0 && visible < full,
                    "{position} scale {scale}: halfway frame draws only the uncovered crescent visible={visible} full={full}"
                );
            }
        }
    }

    #[test]
    fn hide_to_show_crescent_occluder_tracks_disc_at_1x_and_2x() {
        let config = DockConfig::default();
        let samples = sample_map();
        let clock = ClockState::resting(DialTime::fixed(12, 0, 0));
        let icon = config.layout.icon_size;
        for position in ["bottom-middle", "right-middle"] {
            for scale in [1.0, 2.0] {
                let mut row = DockRow::with_applets(
                    config.clone(),
                    vec!["volume".into(), "brightness".into(), "workspaces".into()],
                    position,
                    OverflowMode::Hide,
                    1440.0,
                    900.0,
                );
                row.initial_layout();
                row.settle_animations();
                row.tick(1_000.0);
                row.set_mode(OverflowMode::Show, 1_000.0);
                let mut t = 1_000.0;
                let mut saw_crescent_overlap = false;
                while row.is_animating() {
                    t = row.next_deadline_ms(t).expect("hide->show deadline");
                    row.tick(t);
                    let occluder = row.transition_occluder_slot();
                    let scene = DockScene::from_row(&config, &row, &clock, &samples);
                    let overflow = scene
                        .entries
                        .iter()
                        .find(|entry| entry.name == "overflow")
                        .expect("overflow entry");
                    let overflow_slot = overflow.slot;
                    let scene_occluder = scene.reveal_occluder.map(|occluder| occluder.slot);
                    match occluder {
                        Some(slot) => {
                            assert!(
                                (slot - row.entry("overflow").unwrap().slot).abs() < 1e-9,
                                "{position} scale {scale}: row occluder tracks overflow"
                            );
                            assert_eq!(
                                scene_occluder,
                                Some(overflow_slot),
                                "{position} scale {scale}: scene occluder tracks overflow"
                            );
                        }
                        None => assert_eq!(scene_occluder, None),
                    }
                    let overlapping = occluder.is_some()
                        && scene.entries.iter().any(|entry| {
                            entry.name != "overflow"
                                && !entry.hidden
                                && entry.slot < overflow_slot
                                && overflow_slot < entry.slot + icon - 0.5
                        });
                    if overlapping && !saw_crescent_overlap {
                        saw_crescent_overlap = true;
                        let mut unclipped = DockScene::from_row(&config, &row, &clock, &samples);
                        unclipped.reveal_occluder = None;
                        let (width, height, clipped_px) = render_pixels(&scene, scale);
                        let (_, _, unclipped_px) = render_pixels(&unclipped, scale);
                        assert_ne!(
                            clipped_px, unclipped_px,
                            "{position} scale {scale}: crescent clip changes pixels"
                        );
                        let (ix, iy) = icon_xy(&scene, scene_occluder.expect("scene occluder"));
                        let centre = Point::new(ix + icon / 2.0, iy + icon / 2.0);
                        let radius = icon / 2.0;
                        let mut changed = 0usize;
                        let mut outside = Vec::new();
                        for py in 0..height {
                            for px in 0..width {
                                let offset = (py * width + px) * 4;
                                let diff = pixel_channel_diff(
                                    &clipped_px[offset..offset + 4],
                                    &unclipped_px[offset..offset + 4],
                                );
                                if diff >= 8 {
                                    changed += 1;
                                    let lx = (px as f64 + 0.5) / scale;
                                    let ly = (py as f64 + 0.5) / scale;
                                    let dist =
                                        ((lx - centre.x).powi(2) + (ly - centre.y).powi(2)).sqrt();
                                    if dist > radius + 2.5 {
                                        outside.push((lx, ly, dist));
                                    }
                                }
                            }
                        }
                        assert!(
                            outside.is_empty(),
                            "{position} scale {scale}: crescent diff outside disc at {outside:?}"
                        );
                        assert!(changed > 0, "{position} scale {scale}: disc masks applet");
                    }
                }
                assert!(
                    saw_crescent_overlap,
                    "{position} scale {scale}: sweep produced a crescent overlap"
                );
                assert!(!row.blocks_interaction());
                assert_eq!(row.transition_occluder_slot(), None);
                assert!(!row.is_overflow_transitioning());
            }
        }
    }

    #[test]
    fn hide_to_show_final_pixels_match_settled_show_across_positions_and_scales() {
        let config = DockConfig::default();
        let samples = sample_map();
        let clock = ClockState::resting(DialTime::fixed(12, 0, 0));
        let settle_limit_ms =
            config.timing.pill_anim * crate::row::OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR * 2.0
                + 2_000.0;
        let applets = vec![
            "volume".to_string(),
            "brightness".to_string(),
            "workspaces".to_string(),
        ];
        for position in [
            "bottom-middle",
            "bottom-left",
            "bottom-right",
            "left-middle",
            "right-top",
            "top-left",
        ] {
            for scale in [1.0, 2.0] {
                let mut row = DockRow::with_applets(
                    config.clone(),
                    applets.clone(),
                    position,
                    OverflowMode::Hide,
                    1440.0,
                    900.0,
                );
                row.initial_layout();
                row.settle_animations();
                row.tick(1_000.0);
                row.set_mode(OverflowMode::Show, 1_000.0);
                let mut t = 1_000.0;
                while row.is_animating() {
                    t = row.next_deadline_ms(t).expect("hide->show deadline");
                    row.tick(t);
                    assert!(t <= settle_limit_ms, "{position} transition did not settle");
                }
                let mut fresh = DockRow::with_applets(
                    config.clone(),
                    applets.clone(),
                    position,
                    OverflowMode::Show,
                    1440.0,
                    900.0,
                );
                fresh.initial_layout();
                fresh.settle_animations();
                let final_scene = DockScene::from_row(&config, &row, &clock, &samples);
                let fresh_scene = DockScene::from_row(&config, &fresh, &clock, &samples);
                assert_eq!(
                    render_scene_png(&final_scene, scale).unwrap(),
                    render_scene_png(&fresh_scene, scale).unwrap(),
                    "{position} scale {scale} final pixels match settled show"
                );
            }
        }
    }

    #[test]
    fn mode_transition_frames_render_moving_boxes_and_settle_to_settled_pixels() {
        let config = DockConfig::default();
        let samples = sample_map();
        let clock = ClockState::resting(DialTime::fixed(12, 0, 0));
        let icon = config.layout.icon_size;
        let pill_height = config.layout.pill_height.round() as u32;
        let settle_limit_ms =
            config.timing.pill_anim * crate::row::OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR * 2.0
                + 2_000.0;
        let pairs = [
            (OverflowMode::Show, OverflowMode::Hide),
            (OverflowMode::Hide, OverflowMode::Show),
            (OverflowMode::Auto, OverflowMode::Show),
            (OverflowMode::Show, OverflowMode::Auto),
            (OverflowMode::Auto, OverflowMode::Hide),
            (OverflowMode::Hide, OverflowMode::Auto),
        ];
        for (from, to) in pairs {
            let mut row = DockRow::with_applets(
                config.clone(),
                config.applets.clone(),
                "bottom-middle",
                from,
                1440.0,
                900.0,
            );
            row.initial_layout();
            row.settle_animations();
            row.set_mode(to, 0.0);
            let mut t = 0.0_f64;
            loop {
                row.tick(t);
                let painted = painted_entries(&row);
                let label = format!("{from:?}->{to:?} t={t}");
                assert_painted_layout(&row, icon, &label);
                let (min, band_len) = band_bounds(&painted, icon);
                let scene_input = BandScene {
                    config: &config,
                    row: &row,
                    clock: &clock,
                    samples: &samples,
                };
                assert_band_paint(&scene_input, &painted, min, band_len, pill_height, &label);
                if !row.is_animating() {
                    break;
                }
                t = row.next_deadline_ms(t).expect("transition frame deadline");
                assert!(t <= settle_limit_ms);
            }
            let mut fresh = DockRow::with_applets(
                config.clone(),
                config.applets.clone(),
                "bottom-middle",
                to,
                1440.0,
                900.0,
            );
            fresh.initial_layout();
            fresh.settle_animations();
            let final_scene = DockScene::from_row(&config, &row, &clock, &samples);
            let fresh_scene = DockScene::from_row(&config, &fresh, &clock, &samples);
            assert_eq!(
                render_scene_png(&final_scene, 1.0).unwrap(),
                render_scene_png(&fresh_scene, 1.0).unwrap(),
                "{from:?}->{to:?} final pixels must match the settled state"
            );
        }
    }

    #[test]
    fn laptop_to_tablet_frames_use_shared_overflow_animation_and_snap_to_fresh_layout() {
        let config = DockConfig::default();
        let samples = sample_map();
        let clock = ClockState::resting(DialTime::fixed(12, 0, 0));
        let icon = config.layout.icon_size;
        let pill_height = config.layout.pill_height.round() as usize;
        for position in crate::layout::POSITIONS {
            let mut row = DockRow::with_applets(
                config.clone(),
                config.applets.clone(),
                position,
                OverflowMode::Auto,
                1440.0,
                900.0,
            );
            row.initial_layout();
            row.set_applet_deactivated("workspaces", true);
            row.set_applet_deactivated("keyboard", true);
            row.set_applet_hidden("lockSession", true);
            row.set_applet_hidden("power", true);
            row.settle_animations();
            row.tick(1000.0);
            row.stage_applet_deactivated("workspaces", false);
            row.stage_applet_deactivated("keyboard", false);
            row.flush_deferred_reconcile(1000.0);
            let restore_offsets = row.compute_offsets_for(row.geometry(), false);
            let slide = row
                .entries()
                .iter()
                .find(|entry| {
                    entry.name != "overflow"
                        && !entry.hidden
                        && (entry.slot - restore_offsets[&entry.name]).abs() > 0.5
                })
                .map(|entry| (entry.name.clone(), entry.slot, restore_offsets[&entry.name]));
            let duration =
                config.timing.pill_anim * crate::row::OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR;
            let settle_limit = 1000.0 + 2.0 * duration + 5_000.0;
            assert!(
                row.is_overflow_transitioning(),
                "{position}: restore did not transition"
            );
            let mut t = 1000.0;
            let mut saw_occluder = false;
            let mut saw_revealed = false;
            let mut saw_slide = false;
            for frame in 0..2_000 {
                row.tick(t);
                let painted = painted_entries(&row);
                if row.transition_occluder_slot().is_some() {
                    saw_occluder = true;
                }
                if !row.entry("workspaces").unwrap().hidden {
                    saw_revealed = true;
                }
                if let Some((name, slide_start, slide_target)) = &slide {
                    let slide_slot = row.entry(name).unwrap().slot;
                    if (slide_slot - *slide_start).abs() > 0.5
                        && (slide_slot - *slide_target).abs() > 0.5
                    {
                        saw_slide = true;
                    }
                }
                let scene = DockScene::from_row(&config, &row, &clock, &samples);
                let mut surface = render_scene_surface(&scene, 1.0).unwrap();
                let stride = surface.stride() as usize;
                let width = surface.width() as usize;
                let height = surface.height() as usize;
                let data = surface.data().unwrap();
                let flush = if row.geometry().grow_dir < 0 {
                    pill_height.saturating_sub(icon.round() as usize)
                } else {
                    0
                };
                for entry in painted {
                    let scene_entry = scene
                        .entries
                        .iter()
                        .find(|candidate| candidate.name == entry.name)
                        .unwrap();
                    let along = scene_entry.slot.round().max(0.0) as usize;
                    let along_end = (along + icon.round() as usize).min(width.max(height));
                    let flush_end = (flush + icon.round() as usize).min(width.max(height));
                    let (bx0, bx1, by0, by1) = match row.geometry().grow_axis {
                        crate::layout::Axis::Y => (
                            along.min(width),
                            along_end.min(width),
                            flush.min(height),
                            flush_end.min(height),
                        ),
                        crate::layout::Axis::X => (
                            flush.min(width),
                            flush_end.min(width),
                            along.min(height),
                            along_end.min(height),
                        ),
                    };
                    assert!(
                        bx1 > bx0 && by1 > by0,
                        "{position}: {} clips outside band",
                        entry.name
                    );
                    let mut painted_pixels = 0u32;
                    for y in by0..by1 {
                        for x in bx0..bx1 {
                            if data[y * stride + x * 4 + 3] > 0 {
                                painted_pixels += 1;
                            }
                        }
                    }
                    assert!(
                        painted_pixels > 0,
                        "{position} frame {frame} t={t}: {} has no pixels",
                        entry.name
                    );
                }
                if !row.is_animating() {
                    break;
                }
                t = row.next_deadline_ms(t).expect("restore deadline");
                assert!(t < settle_limit, "{position}: restore did not settle");
                assert!(frame + 1 < 2_000, "{position}: restore did not settle");
            }
            assert!(!row.is_animating(), "{position}: restore stuck animating");
            assert!(
                saw_occluder,
                "{position}: tablet restore uses eclipse occluder"
            );
            assert!(
                saw_revealed,
                "{position}: tablet restore reveals during sweep"
            );
            if slide.is_some() {
                assert!(saw_slide, "{position}: staying applets did not migrate");
            }
            for name in ["workspaces", "keyboard"] {
                let entry = row.entry(name).unwrap();
                assert!(
                    !entry.hidden && !entry.suppressed,
                    "{position}: {name} hidden"
                );
            }
            let mut fresh = DockRow::with_applets(
                config.clone(),
                config.applets.clone(),
                position,
                OverflowMode::Auto,
                1440.0,
                900.0,
            );
            fresh.initial_layout();
            fresh.set_applet_hidden("lockSession", true);
            fresh.set_applet_hidden("power", true);
            fresh.settle_animations();
            assert_eq!(
                render_scene_png(&DockScene::from_row(&config, &row, &clock, &samples), 1.0)
                    .unwrap(),
                render_scene_png(&DockScene::from_row(&config, &fresh, &clock, &samples), 1.0)
                    .unwrap(),
                "{position}: settled restore differs from fresh tablet layout"
            );
        }
    }

    fn transition_test_row(position: &str, mode: OverflowMode) -> DockRow {
        let config = DockConfig::default();
        let applets = [
            "performance",
            "volume",
            "wifi",
            "workspaces",
            "media",
            "battery",
        ];
        let mut row = DockRow::with_applets(
            config,
            applets.iter().map(|name| (*name).to_string()).collect(),
            position,
            mode,
            1440.0,
            900.0,
        );
        row.set_applet_hidden("wifi", true);
        row.set_applet_deactivated("media", true);
        row.initial_layout();
        row.settle_animations();
        row.tick(1_000.0);
        row
    }

    #[test]
    fn four_overflow_transitions_match_reversed_frames_and_eclipse_at_1x_and_2x() {
        let config = DockConfig::default();
        let samples = sample_map();
        let clock = ClockState::resting(DialTime::fixed(12, 0, 0));
        let icon = config.layout.icon_size;
        let duration = config.timing.pill_anim * crate::row::OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR;
        let total = 2.0 * duration;
        let fractions = [0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875];
        for target_mode in [OverflowMode::Show, OverflowMode::Auto] {
            for position in ["bottom-middle", "right-middle"] {
                for scale in [1.0, 2.0] {
                    let fresh_hide = transition_test_row(position, OverflowMode::Hide);
                    let fresh_target = transition_test_row(position, target_mode);
                    let hide_png = render_scene_png(
                        &DockScene::from_row(&config, &fresh_hide, &clock, &samples),
                        scale,
                    )
                    .unwrap();
                    let target_png = render_scene_png(
                        &DockScene::from_row(&config, &fresh_target, &clock, &samples),
                        scale,
                    )
                    .unwrap();
                    let mut saw_occluder = false;
                    let mut saw_mask = false;
                    for fraction in fractions {
                        let elapsed = total * fraction;
                        let mut forward = transition_test_row(position, OverflowMode::Hide);
                        forward.set_mode(target_mode, 1_000.0);
                        forward.tick(1_000.0 + (total - elapsed));
                        let mut reverse = transition_test_row(position, target_mode);
                        reverse.set_mode(OverflowMode::Hide, 1_000.0);
                        reverse.tick(1_000.0 + elapsed);
                        let forward_scene =
                            DockScene::from_row(&config, &forward, &clock, &samples);
                        let reverse_scene =
                            DockScene::from_row(&config, &reverse, &clock, &samples);
                        let label = format!("{target_mode:?} {position} {scale}x f={fraction}");
                        let forward_png = render_scene_png(&forward_scene, scale).unwrap();
                        let reverse_png = render_scene_png(&reverse_scene, scale).unwrap();
                        assert_eq!(
                            forward_png, reverse_png,
                            "{label}: reverse frame pixels match forward"
                        );
                        if let Some(occluder) = forward_scene.reveal_occluder {
                            saw_occluder = true;
                            let overlaps = forward_scene.entries.iter().any(|entry| {
                                entry.name != "overflow"
                                    && !entry.hidden
                                    && (occluder.slot - entry.slot).abs() < icon
                            });
                            if overlaps && !saw_mask {
                                saw_mask = true;
                                let forward_unclipped =
                                    scene_with(&forward_scene, forward_scene.entries.clone(), None);
                                let reverse_unclipped =
                                    scene_with(&reverse_scene, reverse_scene.entries.clone(), None);
                                assert_ne!(
                                    render_scene_png(&forward_unclipped, scale).unwrap(),
                                    forward_png,
                                    "{label}: forward eclipse mask changes pixels"
                                );
                                assert_ne!(
                                    render_scene_png(&reverse_unclipped, scale).unwrap(),
                                    reverse_png,
                                    "{label}: reverse eclipse mask changes pixels"
                                );
                            }
                        }
                    }
                    assert!(saw_occluder, "{target_mode:?} {position}: sweep occluder");
                    assert!(saw_mask, "{target_mode:?} {position}: eclipse mask overlap");

                    let mut forward = transition_test_row(position, OverflowMode::Hide);
                    forward.set_mode(target_mode, 1_000.0);
                    let forward_start = render_scene_png(
                        &DockScene::from_row(&config, &forward, &clock, &samples),
                        scale,
                    )
                    .unwrap();
                    assert_eq!(
                        forward_start, hide_png,
                        "{target_mode:?} {position}: forward start matches hide"
                    );
                    forward.tick(1_000.0 + total);
                    assert!(!forward.is_animating());
                    assert!(!forward.is_overflow_transitioning());
                    assert_eq!(forward.transition_occluder_slot(), None);
                    assert_eq!(forward.transition_pill_span(), None);
                    assert!(forward.next_deadline_ms(1_000.0 + total).is_none());
                    assert_eq!(
                        render_scene_png(
                            &DockScene::from_row(&config, &forward, &clock, &samples),
                            scale
                        )
                        .unwrap(),
                        target_png,
                        "{target_mode:?} {position}: forward end matches target"
                    );

                    let mut reverse = transition_test_row(position, target_mode);
                    reverse.set_mode(OverflowMode::Hide, 1_000.0);
                    let reverse_start = render_scene_png(
                        &DockScene::from_row(&config, &reverse, &clock, &samples),
                        scale,
                    )
                    .unwrap();
                    assert_eq!(
                        reverse_start, target_png,
                        "{target_mode:?} {position}: reverse start matches target"
                    );
                    reverse.tick(1_000.0 + total);
                    assert!(!reverse.is_animating());
                    assert!(!reverse.is_overflow_transitioning());
                    assert_eq!(reverse.transition_occluder_slot(), None);
                    assert_eq!(reverse.transition_pill_span(), None);
                    assert!(reverse.next_deadline_ms(1_000.0 + total).is_none());
                    assert_eq!(
                        render_scene_png(
                            &DockScene::from_row(&config, &reverse, &clock, &samples),
                            scale
                        )
                        .unwrap(),
                        hide_png,
                        "{target_mode:?} {position}: reverse end matches hide"
                    );
                }
            }
        }
    }

    #[test]
    fn auto_show_transitions_match_reversed_frames_and_expand_applets_at_1x_and_2x() {
        let config = DockConfig::default();
        let samples = sample_map();
        let clock = ClockState::resting(DialTime::fixed(12, 0, 0));
        let icon = config.layout.icon_size;
        let duration = config.timing.pill_anim * crate::row::OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR;
        let total = 2.0 * duration;
        let fractions = [0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875];
        let reveal_names = ["volume", "wifi", "battery"];
        for position in ["bottom-middle", "right-middle"] {
            for scale in [1.0, 2.0] {
                let fresh_auto = transition_test_row(position, OverflowMode::Auto);
                let fresh_show = transition_test_row(position, OverflowMode::Show);
                let auto_png = render_scene_png(
                    &DockScene::from_row(&config, &fresh_auto, &clock, &samples),
                    scale,
                )
                .unwrap();
                let show_png = render_scene_png(
                    &DockScene::from_row(&config, &fresh_show, &clock, &samples),
                    scale,
                )
                .unwrap();
                let mut revealed = std::collections::BTreeSet::new();
                let mut saw_mask = false;
                for fraction in fractions {
                    let elapsed = total * fraction;
                    let mut forward = transition_test_row(position, OverflowMode::Auto);
                    forward.set_mode(OverflowMode::Show, 1_000.0);
                    forward.tick(1_000.0 + (total - elapsed));
                    let mut reverse = transition_test_row(position, OverflowMode::Show);
                    reverse.set_mode(OverflowMode::Auto, 1_000.0);
                    reverse.tick(1_000.0 + elapsed);
                    let forward_scene = DockScene::from_row(&config, &forward, &clock, &samples);
                    let reverse_scene = DockScene::from_row(&config, &reverse, &clock, &samples);
                    let label = format!("auto/show {position} {scale}x f={fraction}");
                    let forward_png = render_scene_png(&forward_scene, scale).unwrap();
                    let reverse_png = render_scene_png(&reverse_scene, scale).unwrap();
                    assert_eq!(forward_png, reverse_png, "{label}: reverse pixels");
                    if let Some(occluder) = forward_scene.reveal_occluder {
                        for name in reveal_names {
                            let Some(entry) = forward_scene
                                .entries
                                .iter()
                                .find(|entry| entry.name == name)
                            else {
                                continue;
                            };
                            if !entry.hidden {
                                assert!(
                                    occluder.slot >= entry.slot - 1e-6,
                                    "{label}: {name} expands behind the disc"
                                );
                                revealed.insert(name.to_string());
                            }
                        }
                        if !saw_mask
                            && reveal_names.iter().any(|name| {
                                forward_scene.entries.iter().any(|entry| {
                                    entry.name == *name
                                        && !entry.hidden
                                        && (occluder.slot - entry.slot).abs() < icon
                                })
                            })
                        {
                            saw_mask = true;
                            let forward_unclipped =
                                scene_with(&forward_scene, forward_scene.entries.clone(), None);
                            let reverse_unclipped =
                                scene_with(&reverse_scene, reverse_scene.entries.clone(), None);
                            assert_ne!(
                                render_scene_png(&forward_unclipped, scale).unwrap(),
                                forward_png,
                                "{label}: forward eclipse mask changes pixels"
                            );
                            assert_ne!(
                                render_scene_png(&reverse_unclipped, scale).unwrap(),
                                reverse_png,
                                "{label}: reverse eclipse mask changes pixels"
                            );
                        }
                    }
                }
                assert!(saw_mask, "{position} {scale}x: eclipse mask overlap");
                for name in reveal_names {
                    assert!(
                        revealed.contains(name),
                        "{position} {scale}x: {name} never revealed under the disc"
                    );
                }
                let mut forward = transition_test_row(position, OverflowMode::Auto);
                forward.set_mode(OverflowMode::Show, 1_000.0);
                let start_png = render_scene_png(
                    &DockScene::from_row(&config, &forward, &clock, &samples),
                    scale,
                )
                .unwrap();
                assert_eq!(start_png, auto_png, "{position}: forward start");
                forward.tick(1_000.0 + total);
                assert!(!forward.is_animating());
                assert!(!forward.is_overflow_transitioning());
                assert!(!forward.blocks_interaction());
                assert_eq!(forward.transition_occluder_slot(), None);
                assert_eq!(forward.transition_pill_span(), None);
                assert!(forward.next_deadline_ms(1_000.0 + total).is_none());
                assert_eq!(
                    render_scene_png(
                        &DockScene::from_row(&config, &forward, &clock, &samples),
                        scale
                    )
                    .unwrap(),
                    show_png,
                    "{position}: forward end"
                );
                let mut reverse = transition_test_row(position, OverflowMode::Show);
                reverse.set_mode(OverflowMode::Auto, 1_000.0);
                let reverse_start = render_scene_png(
                    &DockScene::from_row(&config, &reverse, &clock, &samples),
                    scale,
                )
                .unwrap();
                assert_eq!(reverse_start, show_png, "{position}: reverse start");
                reverse.tick(1_000.0 + total);
                assert!(!reverse.is_animating());
                assert!(!reverse.is_overflow_transitioning());
                assert!(!reverse.blocks_interaction());
                assert_eq!(reverse.transition_occluder_slot(), None);
                assert_eq!(reverse.transition_pill_span(), None);
                assert!(reverse.next_deadline_ms(1_000.0 + total).is_none());
                assert_eq!(
                    render_scene_png(
                        &DockScene::from_row(&config, &reverse, &clock, &samples),
                        scale
                    )
                    .unwrap(),
                    auto_png,
                    "{position}: reverse end"
                );
            }
        }
    }

    #[test]
    fn overflowed_applets_eclipse_under_disc_with_overflow_on_top_at_1x_and_2x() {
        let config = DockConfig::default();
        let samples = sample_map();
        let clock = ClockState::resting(DialTime::fixed(12, 0, 0));
        let icon = config.layout.icon_size;
        for position in ["bottom-middle", "right-middle"] {
            for scale in [1.0, 2.0] {
                for (from, to) in [
                    (OverflowMode::Hide, OverflowMode::Show),
                    (OverflowMode::Show, OverflowMode::Hide),
                ] {
                    let mut row = transition_test_row(position, from);
                    row.set_mode(to, 1_000.0);
                    let mut t = 1_000.0;
                    let mut checked = false;
                    while row.is_animating() {
                        t = row.next_deadline_ms(t).expect("transition deadline");
                        row.tick(t);
                        let scene = DockScene::from_row(&config, &row, &clock, &samples);
                        let Some(occluder) = scene.reveal_occluder else {
                            continue;
                        };
                        let target = scene.entries.iter().find(|entry| {
                            if entry.name == "overflow" || entry.hidden {
                                return false;
                            }
                            let delta = (entry.slot - occluder.slot).abs();
                            delta > icon * 0.2 && delta < icon * 0.8
                        });
                        let Some(target) = target.cloned() else {
                            continue;
                        };
                        let label = format!("{position} {scale}x {from:?}->{to:?} {}", target.name);
                        let (width, height, clipped) = render_pixels(&scene, scale);
                        let base_scene = scene_with(
                            &scene,
                            scene
                                .entries
                                .iter()
                                .cloned()
                                .map(|mut entry| {
                                    if entry.name != "overflow" {
                                        entry.hidden = true;
                                    }
                                    entry
                                })
                                .collect(),
                            Some(occluder),
                        );
                        let (_, _, base) = render_pixels(&base_scene, scale);
                        let overflow_missing = scene_with(
                            &scene,
                            scene
                                .entries
                                .iter()
                                .cloned()
                                .map(|mut entry| {
                                    if entry.name == "overflow" {
                                        entry.hidden = true;
                                    }
                                    entry
                                })
                                .collect(),
                            Some(occluder),
                        );
                        let (_, _, without_overflow) = render_pixels(&overflow_missing, scale);
                        let (ix, iy) = icon_xy(&scene, occluder.slot);
                        let centre = Point::new(ix + icon / 2.0, iy + icon / 2.0);
                        let radius = icon / 2.0;
                        let margin = 2.5 / scale;
                        let mut outside_pixels = 0usize;
                        let mut overflow_pixels = 0usize;
                        for py in 0..height {
                            for px in 0..width {
                                let lx = (px as f64 + 0.5) / scale;
                                let ly = (py as f64 + 0.5) / scale;
                                let dist =
                                    ((lx - centre.x).powi(2) + (ly - centre.y).powi(2)).sqrt();
                                let offset = (py * width + px) * 4;
                                let pixel = &clipped[offset..offset + 4];
                                if dist < radius - margin {
                                    assert_eq!(
                                        pixel,
                                        &base[offset..offset + 4],
                                        "{label}: disc interior hides underlying applet pixels"
                                    );
                                    if pixel_channel_diff(
                                        pixel,
                                        &without_overflow[offset..offset + 4],
                                    ) >= 8
                                    {
                                        overflow_pixels += 1;
                                    }
                                } else if dist > radius + 2.5
                                    && pixel_channel_diff(pixel, &base[offset..offset + 4]) >= 8
                                {
                                    outside_pixels += 1;
                                }
                            }
                        }
                        assert!(
                            overflow_pixels > 0,
                            "{label}: overflow applet paints on top inside the disc"
                        );
                        assert!(
                            outside_pixels > 0,
                            "{label}: overflowed applet paints outside the disc"
                        );
                        checked = true;
                        break;
                    }
                    assert!(
                        checked,
                        "{position} {scale}x {from:?}->{to:?}: moving applet overlaps the eclipse disc"
                    );
                    while row.is_animating() {
                        t = row.next_deadline_ms(t).expect("settle deadline");
                        row.tick(t);
                    }
                    assert!(row.next_deadline_ms(t).is_none());
                }
            }
        }
    }
}
