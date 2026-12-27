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
use tinshell_draw::{Canvas, CornerRadii, LineCapStyle, Paint, Rect, RingSpec, TextStyleWeight};
use tinshell_ui::{HeadlessSurface, RenderTarget, UiError};

use crate::clock::{ClockState, draw_clock_applet};
use crate::config::DockConfig;
use crate::layout::{Axis, DockGeometry};
use crate::live::LiveSample;
use crate::panels::panel_pill_geometry;
use crate::row::DockRow;

/// Battery icon and panel inputs.
#[derive(Debug, Clone, PartialEq)]
pub struct BatterySample {
    pub value: f64,
    pub text_value: f64,
    pub percentage: f64,
    pub status: String,
    pub wattage: Option<f64>,
    pub wattage_readout: Option<f64>,
    pub cap: Option<f64>,
    pub counter: Option<String>,
    pub watt_colour: String,
    pub growth: f64,
    pub ring_fill: f64,
    pub level_fade: Vec<(crate::config::ConfigColour, f64)>,
}

/// Workspaces icon and panel inputs.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkspacesSample {
    pub value: f64,
    pub text_value: f64,
    pub workspace: i64,
    pub growth: f64,
    pub ring_fill: f64,
}

/// How a step panel paints its option glyphs while the pill grows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepGlyphReveal {
    /// Reference frames: opacity follows growth under a flat reveal edge.
    V1Reference,
    /// Live panels: glyphs stay opaque and uncover through the rounded pill cap.
    Curved,
}

/// Step applet icon and panel inputs.
#[derive(Debug, Clone, PartialEq)]
pub struct StepSample {
    pub key: String,
    pub steps: Vec<String>,
    pub display: f64,
    pub growth: f64,
    pub ring_fill: f64,
    pub skip_step0: bool,
    pub spin_index: Option<usize>,
    pub spin_angle: f64,
    pub icon: crate::live::StepIcon,
    pub glyph_reveal: StepGlyphReveal,
}

/// Live visual data for one applet entry.
#[derive(Debug, Clone, PartialEq)]
pub enum LiveVisual {
    Battery(BatterySample),
    Workspaces(WorkspacesSample),
    Step(StepSample),
}

/// Fixture value fed into one applet draw for renders and previews.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AppletSample {
    pub percent: Option<f64>,
    pub label: Option<String>,
    pub live: Option<LiveSample>,
    pub visual: Option<LiveVisual>,
}

impl AppletSample {
    pub fn percent(value: f64) -> Self {
        Self {
            percent: Some(value),
            label: None,
            live: None,
            visual: None,
        }
    }

    pub fn label(value: impl Into<String>) -> Self {
        Self {
            percent: None,
            label: Some(value.into()),
            live: None,
            visual: None,
        }
    }

    pub fn live(sample: LiveSample) -> Self {
        Self {
            percent: Some(sample.value),
            label: None,
            live: Some(sample),
            visual: None,
        }
    }

    pub fn visual(visual: LiveVisual) -> Self {
        let percent = match &visual {
            LiveVisual::Battery(sample) => Some(sample.value),
            LiveVisual::Workspaces(sample) => Some(sample.value),
            LiveVisual::Step(_) => None,
        };
        Self {
            percent,
            label: None,
            live: None,
            visual: Some(visual),
        }
    }
}

/// One entry of a dock render in surface-local row coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct SceneEntry {
    pub name: String,
    pub slot: f64,
    pub hidden: bool,
    pub suppressed: bool,
    pub appear: f64,
    pub panel_open: bool,
    pub panel_oh: f64,
}

/// Complete input for one dock frame.
pub struct DockScene<'a> {
    pub config: &'a DockConfig,
    pub geometry: &'a DockGeometry,
    pub width: f64,
    pub height: f64,
    pub band_len: f64,
    pub entries: Vec<SceneEntry>,
    pub clock: &'a ClockState,
    pub row_active: bool,
    pub revealed: bool,
    pub caret_angle: f64,
    pub samples: &'a BTreeMap<String, AppletSample>,
    pub opacity: f64,
}

impl<'a> DockScene<'a> {
    /// Build a frame from a row state; entry slots become surface-local.
    pub fn from_row(
        config: &'a DockConfig,
        row: &'a DockRow,
        clock: &'a ClockState,
        samples: &'a BTreeMap<String, AppletSample>,
    ) -> Self {
        let icon_size = config.layout.icon_size;
        let mut min = f64::INFINITY;
        let mut max = f64::NEG_INFINITY;
        for entry in row.entries() {
            if entry.hidden {
                continue;
            }
            min = min.min(entry.slot);
            max = max.max(entry.slot + icon_size);
        }
        let (band_start, band_len) = if min.is_finite() {
            (min, max - min)
        } else {
            (0.0, icon_size)
        };
        Self::from_row_in_band(config, row, clock, samples, band_start, band_len)
    }

    /// Build a frame from a row state against an explicit surface band.
    pub fn from_row_in_band(
        config: &'a DockConfig,
        row: &'a DockRow,
        clock: &'a ClockState,
        samples: &'a BTreeMap<String, AppletSample>,
        band_start: f64,
        band_len: f64,
    ) -> Self {
        let entries: Vec<SceneEntry> = row
            .entries()
            .iter()
            .map(|entry| SceneEntry {
                name: entry.name.clone(),
                slot: entry.slot - band_start,
                hidden: entry.hidden,
                suppressed: entry.suppressed,
                appear: entry.appear,
                panel_open: entry.panel_open,
                panel_oh: entry.panel_oh,
            })
            .collect();
        let band_len = band_len.max(config.layout.icon_size);
        let pill_height = config.layout.pill_height;
        let (width, height) = match row.geometry().grow_axis {
            Axis::Y => (band_len, pill_height),
            Axis::X => (pill_height, band_len),
        };
        Self {
            config,
            geometry: row.geometry(),
            width,
            height,
            band_len,
            entries,
            clock,
            row_active: row.is_move_mode() || row.is_revealed(),
            revealed: row.is_revealed(),
            caret_angle: row.overflow_caret_rot(),
            samples,
            opacity: 1.0,
        }
    }

    /// Build a frame from explicit local slots and dimensions.
    pub fn manual(
        config: &'a DockConfig,
        geometry: &'a DockGeometry,
        entries: Vec<SceneEntry>,
        clock: &'a ClockState,
        samples: &'a BTreeMap<String, AppletSample>,
    ) -> Self {
        let icon_size = config.layout.icon_size;
        let pill_height = config.layout.pill_height;
        let mut max = 0.0f64;
        for entry in &entries {
            if !entry.hidden {
                max = max.max(entry.slot + icon_size);
            }
        }
        let band_len = if max > 0.0 { max } else { icon_size };
        let (width, height) = match geometry.grow_axis {
            Axis::Y => (band_len, pill_height),
            Axis::X => (pill_height, band_len),
        };
        Self {
            config,
            geometry,
            width,
            height,
            band_len,
            entries,
            clock,
            row_active: false,
            revealed: false,
            caret_angle: crate::layout::overflow_caret_angles(geometry).0,
            samples,
            opacity: 1.0,
        }
    }
}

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
        let _ = cr.save();
        cr.new_path();
        stadium_path(canvas, strip);
        cr.clip();
        cr.new_path();
        stadium_path(canvas, strip);
        for slot in disc_slots {
            let rect = band_rect(geometry, *slot, *slot + th, flush, flush + th);
            if rect.width <= 0.0 || rect.height <= 0.0 {
                continue;
            }
            cr.new_sub_path();
            cr.arc(
                rect.x + rect.width / 2.0,
                rect.y + rect.height / 2.0,
                th / 2.0 + 0.5,
                0.0,
                std::f64::consts::TAU,
            );
        }
        for stadium in &stadiums {
            stadium_path(canvas, *stadium);
        }
        cr.set_fill_rule(FillRule::EvenOdd);
        cr.set_source_rgba(lift.r, lift.g, lift.b, lift.a);
        let _ = cr.fill();
        let _ = cr.restore();
    }
    let _ = cr.restore();
}

#[allow(clippy::too_many_arguments)]
fn draw_glyph(
    config: &DockConfig,
    canvas: &Canvas,
    cx: f64,
    cy: f64,
    text: &str,
    font_size: f64,
    colour: Paint,
    weight: TextStyleWeight,
) {
    let shadow = config.appearance.text_shadow;
    let shadow_paint = shadow.paint(shadow.alpha);
    let _ = canvas.draw_glyph(
        cx,
        cy,
        text,
        &config.fonts.family,
        font_size,
        colour,
        weight,
        Some((shadow_paint, shadow.offset)),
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

#[allow(clippy::too_many_arguments)]
fn draw_live_glyph(
    canvas: &Canvas,
    config: &DockConfig,
    cx: f64,
    cy: f64,
    text: &str,
    font_size: f64,
    colour: Paint,
    shadow_alpha: f64,
) {
    let shadow = config.appearance.text_shadow;
    let shadow_paint = (shadow_alpha > 0.001).then(|| (shadow.paint(shadow_alpha), shadow.offset));
    let _ = canvas.draw_glyph(
        cx,
        cy,
        text,
        &config.fonts.family,
        font_size,
        colour,
        TextStyleWeight::Normal,
        shadow_paint,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_live_number(
    canvas: &Canvas,
    config: &DockConfig,
    cx: f64,
    cy: f64,
    text: &str,
    font_size: f64,
    colour: Paint,
    shadow_alpha: f64,
) {
    let shadow = config.appearance.text_shadow;
    let shadow_paint = (shadow_alpha > 0.001).then(|| (shadow.paint(shadow_alpha), shadow.offset));
    let _ = canvas.draw_digits(
        cx,
        cy,
        text,
        &config.fonts.family,
        font_size,
        colour,
        TextStyleWeight::Normal,
        shadow_paint,
    );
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
            &config.fonts.family,
            config.fonts.icon_size,
            Paint::new(dg.rgb[0], dg.rgb[1], dg.rgb[2], dg.alpha),
            TextStyleWeight::Normal,
            Some((shadow.paint(shadow_alpha), shadow.offset)),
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
                cx,
                cy,
                ring_radius,
                thickness,
                &[ring],
                live.ring_fill,
                LineCapStyle::Round,
            );
        }
    }
    let rf = live.ring_fill.clamp(0.0, 1.0);
    if rf > 0.001 {
        for (glyph, alpha) in &live.glyph_layers {
            let weight = rf * alpha;
            if weight <= 0.001 {
                continue;
            }
            draw_live_glyph(
                canvas,
                config,
                cx,
                cy,
                glyph,
                config.fonts.icon_size,
                Paint::new(0.9, 0.9, 0.9, weight),
                config.appearance.text_shadow.alpha * weight,
            );
        }
    }
    if 1.0 - rf > 0.001 {
        let text = if name == APPLET_VOLUME {
            format_volume_readout(live.value)
        } else {
            format_brightness_readout(live.value)
        };
        let pt = config.appearance.pct_text_colour;
        draw_live_number(
            canvas,
            config,
            cx,
            cy,
            &text,
            config.fonts.label_size,
            Paint::new(pt.rgb[0], pt.rgb[1], pt.rgb[2], pt.alpha * (1.0 - rf)),
            0.0,
        );
    }
}

fn step_colour_list<'a>(config: &'a DockConfig, key: &str) -> &'a [crate::config::ConfigColour] {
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

#[allow(clippy::too_many_arguments)]
fn draw_battery_icon(
    canvas: &Canvas,
    config: &DockConfig,
    sample: &BatterySample,
    cx: f64,
    cy: f64,
    size: f64,
    ring_fill: f64,
    skip_disc: bool,
) {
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
        let colour = config
            .appearance
            .battery_watt_colours
            .get(&sample.watt_colour)
            .or_else(|| config.appearance.battery_watt_colours.get("none"))
            .copied()
            .unwrap_or(crate::config::ConfigColour {
                rgb: [0.95, 0.95, 0.95],
                alpha: 1.0,
            });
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
            cx,
            cy,
            &glyph,
            font_size,
            glyph_colour,
            shadow_alpha,
            false,
        );
    }
    let pct_alpha = 1.0 - rf;
    if pct_alpha > 0.001 {
        let pt = config.appearance.pct_text_colour;
        let text = format!("{}", sample.text_value.round());
        crate::live_draw::draw_glyph_centered(
            config,
            canvas,
            cx,
            cy,
            &text,
            config.fonts.label_size,
            [pt.rgb[0], pt.rgb[1], pt.rgb[2], pt.alpha * 0.95 * pct_alpha],
            0.0,
            false,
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
        cx,
        cy,
        &text,
        config.fonts.label_size,
        [gc.rgb[0], gc.rgb[1], gc.rgb[2], gc.alpha],
        config.appearance.text_shadow.alpha,
        false,
    );
}

fn draw_visual_entry(
    canvas: &Canvas,
    scene: &DockScene<'_>,
    entry: &SceneEntry,
    visual: &LiveVisual,
) {
    let config = scene.config;
    let size = config.layout.icon_size;
    match visual {
        LiveVisual::Battery(sample) => {
            if entry.panel_open {
                crate::live_draw::draw_continuous_panel(
                    canvas,
                    config,
                    scene.geometry,
                    entry.slot,
                    sample.value,
                    sample.growth,
                    |local, cx, cy, sz, rf, skip| {
                        draw_battery_icon(local, config, sample, cx, cy, sz, rf, skip)
                    },
                );
            } else {
                let (x, y) = icon_xy(scene, entry.slot);
                draw_battery_icon(
                    canvas,
                    config,
                    sample,
                    x + size / 2.0,
                    y + size / 2.0,
                    size,
                    sample.ring_fill,
                    false,
                );
            }
        }
        LiveVisual::Workspaces(sample) => {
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
            } else {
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
        }
        LiveVisual::Step(sample) => {
            let colours = step_colour_list(config, &sample.key);
            let (lock_inhibit, lock_dnd) = match sample.icon {
                crate::live::StepIcon::LockSession {
                    inhibit,
                    dnd_enabled,
                } => (inhibit, dnd_enabled),
                _ => (false, false),
            };
            let options: Vec<(String, crate::config::ConfigColour)> = sample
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
                .collect();
            if entry.panel_open {
                crate::live_draw::draw_step_panel(
                    canvas,
                    config,
                    scene.geometry,
                    entry.slot,
                    sample.display,
                    sample.steps.len(),
                    sample.growth,
                    &options,
                    sample.skip_step0,
                    &sample.icon,
                    &sample.key,
                    sample.spin_index,
                    sample.spin_angle,
                    sample.glyph_reveal,
                );
            } else {
                let (x, y) = icon_xy(scene, entry.slot);
                crate::live_draw::draw_closed_step_icon(
                    canvas,
                    config,
                    &sample.key,
                    &sample.icon,
                    x + size / 2.0,
                    y + size / 2.0,
                    size,
                    sample.ring_fill,
                );
            }
        }
    }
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
            canvas.draw_rings(
                cx,
                cy,
                ring_radius,
                thickness,
                &[ring],
                1.0,
                LineCapStyle::Round,
            );
            if let Some(glyph) = config.fallback_glyph(&entry.name) {
                draw_glyph(
                    config,
                    canvas,
                    cx,
                    cy,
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
                cx,
                cy,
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
            cx,
            cy,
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
                cx,
                cy,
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
                cx,
                cy,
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
    let icon_size = scene.config.layout.icon_size;
    let mut start = f64::INFINITY;
    let mut end = f64::NEG_INFINITY;
    for entry in &scene.entries {
        if entry.hidden || (entry.suppressed && entry.appear <= 0.001) {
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

/// Draw one complete dock frame into `canvas`.
pub fn draw_scene(canvas: &Canvas, scene: &DockScene<'_>) {
    let displayed: Vec<&SceneEntry> = scene
        .entries
        .iter()
        .filter(|entry| !entry.hidden && (!entry.suppressed || entry.appear > 0.001))
        .collect();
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
    for entry in displayed {
        let appear = entry.appear.clamp(0.0, 1.0);
        if appear <= 0.001 {
            continue;
        }
        if appear < 0.999 {
            canvas.paint_group(appear, |group| draw_scene_entry(group, scene, entry));
        } else {
            draw_scene_entry(canvas, scene, entry);
        }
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
                SceneEntry {
                    name: "volume".into(),
                    slot: 0.0,
                    hidden: false,
                    suppressed: false,
                    appear: 1.0,
                    panel_open: false,
                    panel_oh: icon_size,
                },
                SceneEntry {
                    name: "brightness".into(),
                    slot: icon_size + spacing,
                    hidden: false,
                    suppressed: false,
                    appear: 1.0,
                    panel_open: false,
                    panel_oh: icon_size,
                },
                SceneEntry {
                    name: "workspaces".into(),
                    slot: 2.0 * (icon_size + spacing),
                    hidden: false,
                    suppressed: false,
                    appear: 1.0,
                    panel_open: false,
                    panel_oh: icon_size,
                },
            ],
            clock,
            samples,
        )
    }

    fn render_scene(scene: &DockScene<'_>) -> Vec<u8> {
        render_scene_png(scene, 2.0).unwrap()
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
                    SceneEntry {
                        name: "overflow".into(),
                        slot: icon_size + spacing,
                        hidden: false,
                        suppressed: false,
                        appear: 1.0,
                        panel_open: false,
                        panel_oh: icon_size,
                    },
                    SceneEntry {
                        name: "workspaces".into(),
                        slot: 2.0 * (icon_size + spacing),
                        hidden: false,
                        suppressed: false,
                        appear: 1.0,
                        panel_open: false,
                        panel_oh: icon_size,
                    },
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
                vec![SceneEntry {
                    name: "volume".into(),
                    slot: 0.0,
                    hidden: false,
                    suppressed: false,
                    appear: 1.0,
                    panel_open,
                    panel_oh: oh,
                }],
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
    fn mode_transition_frames_from_revealed_session_stay_disjoint_and_settle() {
        let config = DockConfig::default();
        let samples = sample_map();
        let clock = ClockState::resting(DialTime::fixed(12, 0, 0));
        let icon = config.layout.icon_size;
        let pill_height = config.layout.pill_height.round() as u32;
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
                loop {
                    row.tick(t);
                    let mut painted: Vec<&crate::row::RowEntry> = row
                        .entries()
                        .iter()
                        .filter(|entry| !entry.hidden && entry.appear > 0.001)
                        .collect();
                    painted.sort_by(|a, b| a.slot.total_cmp(&b.slot));
                    for pair in painted.windows(2) {
                        assert!(
                            pair[1].slot >= pair[0].slot + icon - 0.5,
                            "{from:?}->{to:?} reveal={revealed} t={t}: {} overlaps {}",
                            pair[0].name,
                            pair[1].name
                        );
                    }
                    let min = painted
                        .iter()
                        .map(|entry| entry.slot)
                        .fold(f64::INFINITY, f64::min);
                    let max = painted
                        .iter()
                        .map(|entry| entry.slot + icon)
                        .fold(f64::NEG_INFINITY, f64::max);
                    let band_len = (max - min).max(icon).round();
                    let scene =
                        DockScene::from_row_in_band(&config, &row, &clock, &samples, min, band_len);
                    let mut surface = render_scene_surface(&scene, 1.0).unwrap();
                    assert_eq!(surface.height() as u32, pill_height);
                    let stride = surface.stride() as usize;
                    let width = surface.width() as usize;
                    let data = surface.data().unwrap();
                    for entry in &painted {
                        let x0 = (entry.slot - min).round() as i64;
                        assert!(x0 >= 0 && x0 + icon as i64 <= width as i64);
                        let y0 = if config.layout.pill_height > icon {
                            (pill_height as f64 - icon).round() as usize
                        } else {
                            0
                        };
                        let mut alpha = 0u8;
                        for y in y0..(y0 + icon as usize).min(pill_height as usize) {
                            for x in x0 as usize..(x0 as usize + icon as usize).min(width) {
                                alpha = alpha.max(data[y * stride + x * 4 + 3]);
                            }
                        }
                        assert!(
                            alpha > 0,
                            "{from:?}->{to:?} reveal={revealed} t={t}: {} blank",
                            entry.name
                        );
                    }
                    if !row.is_animating() && !row.is_revealing() && !row.has_collapse_deadline() {
                        break;
                    }
                    t = row.next_deadline_ms(t).expect("transition frame deadline");
                    assert!(t <= 5_000.0);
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

    fn visibility_frame_check(
        config: &DockConfig,
        row: &DockRow,
        clock: &ClockState,
        samples: &BTreeMap<String, AppletSample>,
        label: &str,
    ) {
        let icon = config.layout.icon_size;
        let mut painted: Vec<&crate::row::RowEntry> = row
            .entries()
            .iter()
            .filter(|entry| !entry.hidden && entry.appear > 0.001)
            .collect();
        painted.sort_by(|a, b| a.slot.total_cmp(&b.slot));
        for pair in painted.windows(2) {
            assert!(
                pair[1].slot >= pair[0].slot + icon - 0.5,
                "{label}: {} overlaps {}",
                pair[0].name,
                pair[1].name
            );
        }
        let scene = DockScene::from_row(config, row, clock, samples);
        let mut surface = render_scene_surface(&scene, 1.0).unwrap();
        let stride = surface.stride() as usize;
        let width = surface.width() as usize;
        let height = surface.height() as usize;
        let data = surface.data().unwrap();
        for entry in painted {
            let scene_entry = scene
                .entries
                .iter()
                .find(|candidate| candidate.name == entry.name)
                .unwrap();
            let x0 = scene_entry.slot.round().max(0.0) as usize;
            let y0 = height.saturating_sub(icon.round() as usize);
            let mut painted_pixels = 0u32;
            for y in y0..height {
                for x in x0..(x0 + icon.round() as usize).min(width) {
                    if data[y * stride + x * 4 + 3] > 0 {
                        painted_pixels += 1;
                    }
                }
            }
            assert!(
                painted_pixels > 0,
                "{label}: {} has no pixels in its box",
                entry.name
            );
        }
    }

    #[test]
    fn visibility_transitions_animate_disjoint_boxes_and_settle_to_fresh_pixels() {
        let config = DockConfig::default();
        let samples = sample_map();
        let clock = ClockState::resting(DialTime::fixed(12, 0, 0));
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
        let wifi_start = row.entry("wifi").unwrap().slot;
        let frame_before =
            render_scene_png(&DockScene::from_row(&config, &row, &clock, &samples), 1.0).unwrap();
        row.tick(100.0);
        row.set_applet_hidden("wifi", true);
        assert!(row.is_animating(), "hide must animate");
        let geometry = row.geometry().clone();
        let target_hidden = row.compute_offsets_for(&geometry, false);
        row.tick(400.0);
        let wifi = row.entry("wifi").unwrap();
        assert!(!wifi.hidden && wifi.suppressed);
        assert!(wifi.appear > 0.0 && wifi.appear < 1.0);
        assert_eq!(wifi.slot, wifi_start);
        let frame_mid =
            render_scene_png(&DockScene::from_row(&config, &row, &clock, &samples), 1.0).unwrap();
        assert_ne!(
            frame_mid, frame_before,
            "hide must paint intermediate frames"
        );
        visibility_frame_check(&config, &row, &clock, &samples, "hide fade");
        row.tick(850.0);
        assert!(row.entry("wifi").unwrap().hidden);
        let moved = row
            .entries()
            .iter()
            .filter(|entry| entry.name != "overflow")
            .any(|entry| {
                let target = target_hidden
                    .get(&entry.name)
                    .copied()
                    .unwrap_or(entry.slot);
                (entry.slot - target).abs() > 0.5
            });
        assert!(moved, "staying entries glide after the fade-out");
        visibility_frame_check(&config, &row, &clock, &samples, "hide glide");
        assert_eq!(row.tick(1_000.0), crate::row::RowAction::SettleBand);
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

        row.tick(1_100.0);
        row.set_applet_hidden("wifi", false);
        assert!(row.is_animating(), "unhide must animate");
        assert!(!row.entry("wifi").unwrap().hidden);
        assert!(row.entry("wifi").unwrap().suppressed);
        row.tick(1_250.0);
        let wifi = row.entry("wifi").unwrap();
        assert!(wifi.suppressed && wifi.appear < 0.001);
        visibility_frame_check(&config, &row, &clock, &samples, "unhide glide");
        row.tick(1_450.0);
        let wifi = row.entry("wifi").unwrap();
        assert!(wifi.appear > 0.0 && wifi.appear < 1.0);
        visibility_frame_check(&config, &row, &clock, &samples, "unhide appear");
        row.tick(1_700.0);
        assert!(!row.is_animating());
        assert!(!row.entry("wifi").unwrap().suppressed);
        assert_eq!(row.entry("wifi").unwrap().appear, 1.0);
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
    fn mode_transition_frames_render_disjoint_boxes_and_settle_to_settled_pixels() {
        let config = DockConfig::default();
        let samples = sample_map();
        let clock = ClockState::resting(DialTime::fixed(12, 0, 0));
        let icon = config.layout.icon_size;
        let pill_height = config.layout.pill_height.round() as u32;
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
                let mut painted: Vec<&crate::row::RowEntry> = row
                    .entries()
                    .iter()
                    .filter(|entry| !entry.hidden && entry.appear > 0.001)
                    .collect();
                painted.sort_by(|a, b| a.slot.total_cmp(&b.slot));
                for pair in painted.windows(2) {
                    assert!(
                        pair[1].slot >= pair[0].slot + icon - 0.5,
                        "{from:?}->{to:?} t={t}: {} overlaps {}",
                        pair[0].name,
                        pair[1].name
                    );
                }
                let min = painted
                    .iter()
                    .map(|entry| entry.slot)
                    .fold(f64::INFINITY, f64::min);
                let max = painted
                    .iter()
                    .map(|entry| entry.slot + icon)
                    .fold(f64::NEG_INFINITY, f64::max);
                let band_len = (max - min).max(icon).round();
                let scene =
                    DockScene::from_row_in_band(&config, &row, &clock, &samples, min, band_len);
                let mut surface = render_scene_surface(&scene, 1.0).unwrap();
                assert_eq!(surface.height() as u32, pill_height);
                let stride = surface.stride() as usize;
                let width = surface.width() as usize;
                let data = surface.data().unwrap();
                for entry in &painted {
                    let x0 = (entry.slot - min).round() as i64;
                    assert!(x0 >= 0, "{from:?}->{to:?} t={t}: {} clips left", entry.name);
                    assert!(
                        x0 + icon as i64 <= width as i64,
                        "{from:?}->{to:?} t={t}: {} clips right at {x0} of {width}",
                        entry.name
                    );
                    let y0 = if config.layout.pill_height > icon {
                        (pill_height as f64 - icon).round() as usize
                    } else {
                        0
                    };
                    let mut alpha = 0u8;
                    for y in y0..(y0 + icon as usize).min(pill_height as usize) {
                        for x in x0 as usize..(x0 as usize + icon as usize).min(width) {
                            alpha = alpha.max(data[y * stride + x * 4 + 3]);
                        }
                    }
                    assert!(
                        alpha > 0,
                        "{from:?}->{to:?} t={t}: {} has no painted pixels",
                        entry.name
                    );
                }
                if !row.is_animating() {
                    break;
                }
                t = row.next_deadline_ms(t).expect("transition frame deadline");
                assert!(t <= 2_000.0);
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
    fn laptop_to_tablet_frames_stay_disjoint_and_snap_to_fresh_layout() {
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
            let overflow_start = row.entry("overflow").unwrap().slot;
            row.set_applet_deactivated("workspaces", false);
            row.set_applet_deactivated("keyboard", false);
            assert!(row.is_animating(), "{position}: restore did not animate");
            let mut t = 1000.0;
            let mut mid_appear = 0usize;
            let mut saw_glide = false;
            for frame in 0..200 {
                row.tick(t);
                let mut painted: Vec<&crate::row::RowEntry> = row
                    .entries()
                    .iter()
                    .filter(|entry| !entry.hidden && entry.appear > 0.001)
                    .collect();
                painted.sort_by(|a, b| a.slot.total_cmp(&b.slot));
                for pair in painted.windows(2) {
                    assert!(
                        pair[1].slot >= pair[0].slot + icon - 0.5,
                        "{position} frame {frame} t={t}: {} at {} overlaps {} at {}",
                        pair[0].name,
                        pair[0].slot,
                        pair[1].name,
                        pair[1].slot
                    );
                }
                let workspaces_appear = row.entry("workspaces").unwrap().appear;
                if workspaces_appear > 0.001 && workspaces_appear < 0.999 {
                    mid_appear += 1;
                }
                if (row.entry("overflow").unwrap().slot - overflow_start).abs() > 0.5
                    && workspaces_appear <= 0.001
                {
                    saw_glide = true;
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
                assert!(t < 5000.0, "{position}: restore did not settle");
            }
            assert!(!row.is_animating(), "{position}: restore stuck animating");
            assert!(mid_appear >= 2, "{position}: appear frames {mid_appear}");
            assert!(saw_glide, "{position}: new applets appeared before glide");
            for name in ["workspaces", "keyboard"] {
                let entry = row.entry(name).unwrap();
                assert!(
                    !entry.hidden && !entry.suppressed,
                    "{position}: {name} hidden"
                );
                assert_eq!(entry.appear, 1.0, "{position}: {name} appear");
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
}
