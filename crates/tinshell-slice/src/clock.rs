//! Clock applet drawing and pure geometry for the vertical slice.

use std::f64::consts::{PI, TAU};

use tinshell_draw::{Canvas, LineCapStyle, Paint, Point, TextStyleWeight};

use crate::config::{ConfigColour, SliceConfig};

pub const RIM_MARKER_COUNT: u32 = 12;

#[derive(Debug, Clone, PartialEq)]
pub struct DialTime {
    pub second: u32,
    pub minute: f64,
    pub hour: f64,
    pub hh: String,
    pub mm: String,
}

impl DialTime {
    /// Pin a local wall-clock reading.
    pub fn fixed(hour: u32, minute: u32, second: u32) -> Self {
        let hour = hour % 24;
        let minute_f = minute as f64 + second as f64 / 60.0;
        Self {
            second: second % 60,
            minute: minute_f,
            hour: (hour % 12) as f64 + minute_f / 60.0,
            hh: format!("{hour:02}"),
            mm: format!("{minute:02}"),
        }
    }
}

pub fn second_hand_angle(time: &DialTime) -> f64 {
    -PI / 2.0 + f64::from(time.second) * (TAU / 60.0)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NotchTick {
    pub slot: u32,
    pub major: bool,
}

/// Two-tier tick scale: `count` majors with `minor_per_gap` sub-ticks between
/// adjacent majors.
pub fn notch_ticks(count: u32, minor_per_gap: u32) -> Vec<NotchTick> {
    if count == 0 {
        return Vec::new();
    }
    let gap = minor_per_gap + 1;
    (0..count * gap)
        .map(|slot| NotchTick {
            slot,
            major: slot % gap == 0,
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HandGeometry {
    pub r1: f64,
    pub r2: f64,
    pub t: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MinorTickGeometry {
    pub inset: f64,
    pub length: f64,
    pub t: f64,
    pub alpha: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClockGeometry {
    pub dot_centre: f64,
    pub dot_radius: f64,
    pub centre_dot: f64,
    pub hour: HandGeometry,
    pub minute: HandGeometry,
    pub second: HandGeometry,
    pub tick: HandGeometry,
    pub minor: MinorTickGeometry,
}

pub const CLOCK_GEOMETRY: ClockGeometry = ClockGeometry {
    dot_centre: 16.0 / 18.0,
    dot_radius: (1.3 * 0.75) / 18.0,
    centre_dot: 3.0 / 18.0,
    hour: HandGeometry {
        r1: 11.0 / 18.0,
        r2: 15.5 / 18.0,
        t: 3.0 / 18.0,
    },
    minute: HandGeometry {
        r1: 10.0 / 18.0,
        r2: 16.0 / 18.0,
        t: 2.0 / 18.0,
    },
    second: HandGeometry {
        r1: 10.2 / 18.0,
        r2: 16.5 / 18.0,
        t: 1.275 / 18.0,
    },
    tick: HandGeometry {
        r1: 15.0 / 18.0,
        r2: 16.5 / 18.0,
        t: 1.275 / 18.0,
    },
    minor: MinorTickGeometry {
        inset: 15.5 / 18.0,
        length: 0.85 / 18.0,
        t: 0.7 / 18.0,
        alpha: 0.65,
    },
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CleanGeometry {
    pub dot_centre: f64,
    pub dot_radius: f64,
    pub centre_dot: f64,
    pub hour: HandGeometry,
    pub minute: HandGeometry,
}

pub const CLEAN_GEOMETRY: CleanGeometry = CleanGeometry {
    dot_centre: 16.0 / 18.0,
    dot_radius: (1.5 * 0.75) / 18.0,
    centre_dot: 3.0 / 18.0,
    hour: HandGeometry {
        r1: 12.0 / 18.0,
        r2: 15.0 / 18.0,
        t: 4.0 / 18.0,
    },
    minute: HandGeometry {
        r1: 8.0 / 18.0,
        r2: 16.5 / 18.0,
        t: 1.8 / 18.0,
    },
};

/// State for one clock applet slot.
#[derive(Debug, Clone, PartialEq)]
pub struct ClockState {
    pub time: DialTime,
    pub visible: bool,
    /// Text shown in place of the time, such as a transient volume reading.
    pub readout: Option<String>,
    pub hovered: bool,
    pub active: bool,
    pub fade: f64,
}

impl ClockState {
    pub fn resting(time: DialTime) -> Self {
        Self {
            time,
            visible: true,
            readout: None,
            hovered: false,
            active: false,
            fade: 1.0,
        }
    }

    /// Clock is drawn only when enabled, visible, settled and not hovered or
    /// active.
    pub fn shows_clock(&self, config: &SliceConfig) -> bool {
        config.appearance.clock.enabled
            && self.visible
            && self.fade > 0.001
            && !self.hovered
            && !self.active
    }

    /// Caret rotation in radians: upright at rest and on hover, quarter-turned
    /// while the row is active.
    pub fn caret_angle(&self) -> f64 {
        if self.active { PI / 2.0 } else { 0.0 }
    }
}

fn tick_paint(colour: ConfigColour, fade: f64) -> Paint {
    colour.scaled_alpha(fade)
}

fn shadow_paint(config: &SliceConfig, fade: f64) -> Paint {
    config
        .appearance
        .text_shadow
        .paint(config.appearance.text_shadow.alpha * fade.clamp(0.0, 1.0))
}

#[derive(Debug, Clone, Copy)]
struct Notch {
    centre: Point,
    angle: f64,
    r1: f64,
    r2: f64,
    thickness: f64,
}

fn draw_notch(canvas: &Canvas, notch: &Notch, paint: Paint) {
    let Notch {
        centre,
        angle,
        r1,
        r2,
        thickness,
    } = *notch;
    let from = Point::new(centre.x + r1 * angle.cos(), centre.y + r1 * angle.sin());
    let to = Point::new(centre.x + r2 * angle.cos(), centre.y + r2 * angle.sin());
    canvas.stroke_line(from, to, paint, thickness, LineCapStyle::Round);
}

fn draw_shadowed_notch(
    config: &SliceConfig,
    canvas: &Canvas,
    notch: &Notch,
    paint: Paint,
    fade: f64,
) {
    let offset = config.appearance.text_shadow.offset;
    let shadow = Notch {
        centre: Point::new(notch.centre.x + offset, notch.centre.y + offset),
        ..*notch
    };
    draw_notch(canvas, &shadow, shadow_paint(config, fade));
    draw_notch(canvas, notch, paint);
}

fn draw_shadowed_dot(
    config: &SliceConfig,
    canvas: &Canvas,
    cx: f64,
    cy: f64,
    radius: f64,
    paint: Paint,
    fade: f64,
) {
    let offset = config.appearance.text_shadow.offset;
    canvas.fill_circle(cx + offset, cy + offset, radius, shadow_paint(config, fade));
    canvas.fill_circle(cx, cy, radius, paint);
}

fn paint_rim_ticks(config: &SliceConfig, canvas: &Canvas, cx: f64, cy: f64, r: f64, fade: f64) {
    let clock = &config.appearance.clock;
    let ticks = notch_ticks(RIM_MARKER_COUNT, clock.minor_ticks_per_gap);
    let slots = ticks.len().max(1) as f64;
    let colour = tick_paint(clock.dot, fade);
    let geom = CLOCK_GEOMETRY;
    for tick in ticks {
        let angle = -PI / 2.0 + f64::from(tick.slot) * (TAU / slots);
        if tick.major {
            draw_shadowed_notch(
                config,
                canvas,
                &Notch {
                    centre: Point::new(cx, cy),
                    angle,
                    r1: r * geom.tick.r1,
                    r2: r * geom.tick.r2,
                    thickness: r * geom.tick.t,
                },
                colour,
                fade,
            );
        } else {
            draw_shadowed_notch(
                config,
                canvas,
                &Notch {
                    centre: Point::new(cx, cy),
                    angle,
                    r1: r * geom.minor.inset,
                    r2: r * (geom.minor.inset + geom.minor.length),
                    thickness: r * geom.minor.t,
                },
                colour.with_alpha(colour.a * geom.minor.alpha),
                fade,
            );
        }
    }
}

fn paint_rim_dots(config: &SliceConfig, canvas: &Canvas, cx: f64, cy: f64, r: f64, fade: f64) {
    let geom = CLEAN_GEOMETRY;
    let colour = tick_paint(config.appearance.clock.dot, fade);
    for index in 0..4 {
        let angle = -PI / 2.0 + f64::from(index) * (TAU / 4.0);
        draw_shadowed_dot(
            config,
            canvas,
            cx + r * geom.dot_centre * angle.cos(),
            cy + r * geom.dot_centre * angle.sin(),
            r * geom.dot_radius,
            colour,
            fade,
        );
    }
}

fn paint_hands(
    config: &SliceConfig,
    canvas: &Canvas,
    centre: Point,
    r: f64,
    time: &DialTime,
    geom: ClockGeometry,
    fade: f64,
) {
    let clock = &config.appearance.clock;
    draw_shadowed_notch(
        config,
        canvas,
        &Notch {
            centre,
            angle: -PI / 2.0 + time.hour * (TAU / 12.0),
            r1: r * geom.hour.r1,
            r2: r * geom.hour.r2,
            thickness: r * geom.hour.t,
        },
        tick_paint(clock.hour, fade),
        fade,
    );
    draw_shadowed_notch(
        config,
        canvas,
        &Notch {
            centre,
            angle: -PI / 2.0 + time.minute * (TAU / 60.0),
            r1: r * geom.minute.r1,
            r2: r * geom.minute.r2,
            thickness: r * geom.minute.t,
        },
        tick_paint(clock.minute, fade),
        fade,
    );
    draw_shadowed_notch(
        config,
        canvas,
        &Notch {
            centre,
            angle: second_hand_angle(time),
            r1: r * geom.second.r1,
            r2: r * geom.second.r2,
            thickness: r * geom.second.t,
        },
        tick_paint(clock.second, fade),
        fade,
    );
}

fn paint_centre_dot(
    config: &SliceConfig,
    canvas: &Canvas,
    cx: f64,
    cy: f64,
    radius: f64,
    fade: f64,
) {
    draw_shadowed_dot(
        config,
        canvas,
        cx,
        cy,
        radius,
        config.appearance.clock.centre.scaled_alpha(fade),
        fade,
    );
}

fn text_lines(config: &SliceConfig, state: &ClockState) -> Vec<String> {
    if let Some(readout) = &state.readout {
        return vec![readout.clone()];
    }
    let clock = &config.appearance.clock;
    if clock.digital_layout == crate::config::ClockLayout::OneLine {
        vec![format!("{}:{}", state.time.hh, state.time.mm)]
    } else {
        vec![state.time.hh.clone(), state.time.mm.clone()]
    }
}

fn paint_digital_text(
    config: &SliceConfig,
    canvas: &Canvas,
    cx: f64,
    cy: f64,
    state: &ClockState,
    fade: f64,
) {
    let fs = config.fonts.label_size;
    let line_height = fs;
    let lines = text_lines(config, state);
    let colour = config.appearance.clock.text.scaled_alpha(fade);
    let shadow = (
        config
            .appearance
            .text_shadow
            .paint(config.appearance.text_shadow.alpha * fade),
        config.appearance.text_shadow.offset,
    );
    for (index, line) in lines.iter().enumerate() {
        let y = if lines.len() == 1 {
            cy
        } else if index == 0 {
            cy - line_height * 0.55
        } else {
            cy + line_height * 0.55
        };
        let _ = canvas.draw_glyph(
            cx,
            y,
            line,
            &tinshell_draw::GlyphStyle {
                family: &config.fonts.family,
                size_px: fs,
                colour,
                weight: TextStyleWeight::Bold,
                shadow: Some(shadow),
            },
        );
    }
}

/// Draw the clock face inside a disc centred at `(cx, cy)`.
pub fn draw_clock_face(
    config: &SliceConfig,
    canvas: &Canvas,
    cx: f64,
    cy: f64,
    r: f64,
    state: &ClockState,
) {
    let fade = state.fade.clamp(0.0, 1.0);
    let mode = config.appearance.clock.mode;
    match mode {
        crate::config::ClockMode::Digital => {
            paint_rim_ticks(config, canvas, cx, cy, r, fade);
            draw_shadowed_notch(
                config,
                canvas,
                &Notch {
                    centre: Point::new(cx, cy),
                    angle: second_hand_angle(&state.time),
                    r1: r * CLOCK_GEOMETRY.second.r1,
                    r2: r * CLOCK_GEOMETRY.second.r2,
                    thickness: r * CLOCK_GEOMETRY.second.t,
                },
                tick_paint(config.appearance.clock.second, fade),
                fade,
            );
            paint_digital_text(config, canvas, cx, cy, state, fade);
        }
        crate::config::ClockMode::Clean => {
            paint_rim_dots(config, canvas, cx, cy, r, fade);
            paint_centre_dot(config, canvas, cx, cy, r * CLEAN_GEOMETRY.centre_dot, fade);
            draw_shadowed_notch(
                config,
                canvas,
                &Notch {
                    centre: Point::new(cx, cy),
                    angle: -PI / 2.0 + state.time.hour * (TAU / 12.0),
                    r1: r * CLEAN_GEOMETRY.hour.r1,
                    r2: r * CLEAN_GEOMETRY.hour.r2,
                    thickness: r * CLEAN_GEOMETRY.hour.t,
                },
                tick_paint(config.appearance.clock.hour, fade),
                fade,
            );
            draw_shadowed_notch(
                config,
                canvas,
                &Notch {
                    centre: Point::new(cx, cy),
                    angle: -PI / 2.0 + state.time.minute * (TAU / 60.0),
                    r1: r * CLEAN_GEOMETRY.minute.r1,
                    r2: r * CLEAN_GEOMETRY.minute.r2,
                    thickness: r * CLEAN_GEOMETRY.minute.t,
                },
                tick_paint(config.appearance.clock.minute, fade),
                fade,
            );
        }
        crate::config::ClockMode::Analogue => {
            paint_rim_ticks(config, canvas, cx, cy, r, fade);
            paint_centre_dot(config, canvas, cx, cy, r * CLOCK_GEOMETRY.centre_dot, fade);
            paint_hands(
                config,
                canvas,
                Point::new(cx, cy),
                r,
                &state.time,
                CLOCK_GEOMETRY,
                fade,
            );
        }
    }
}

/// Draw the overflow caret in place of the clock with its screen-space shadow.
pub fn draw_caret_glyph(
    config: &SliceConfig,
    canvas: &Canvas,
    cx: f64,
    cy: f64,
    state: &ClockState,
) {
    let glyph = &config.appearance.icons.overflow;
    let size = config.fonts.icon_size;
    let family = &config.fonts.family;
    let angle = state.caret_angle();
    let shadow = config
        .appearance
        .text_shadow
        .paint(config.appearance.text_shadow.alpha);
    let offset = config.appearance.text_shadow.offset;
    let colour = config.appearance.glyph_colour.paint();
    let cr = canvas.context();
    let _ = cr.save();
    cr.translate(cx + offset, cy + offset);
    cr.rotate(angle);
    let _ = canvas.draw_glyph(
        0.0,
        0.0,
        glyph,
        &tinshell_draw::GlyphStyle {
            family,
            size_px: size,
            colour: shadow,
            weight: TextStyleWeight::Normal,
            shadow: None,
        },
    );
    let _ = cr.restore();
    let _ = cr.save();
    cr.translate(cx, cy);
    cr.rotate(angle);
    let _ = canvas.draw_glyph(
        0.0,
        0.0,
        glyph,
        &tinshell_draw::GlyphStyle {
            family,
            size_px: size,
            colour,
            weight: TextStyleWeight::Normal,
            shadow: None,
        },
    );
    let _ = cr.restore();
}

/// Draw either the clock face or the overflow caret for a disc at `(cx, cy)`.
pub fn draw_clock_applet(
    config: &SliceConfig,
    canvas: &Canvas,
    cx: f64,
    cy: f64,
    state: &ClockState,
) {
    let radius = config.layout.icon_size / 2.0;
    if state.shows_clock(config) {
        draw_clock_face(config, canvas, cx, cy, radius, state);
    } else {
        draw_caret_glyph(config, canvas, cx, cy, state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{differing_pixels, surface_pixel};
    use tinshell_draw::{Canvas, Paint};

    fn render_clock(config: &SliceConfig, state: &ClockState) -> (cairo::ImageSurface, Vec<u8>) {
        let (surface, cr) = Canvas::new_surface(80, 80).unwrap();
        let canvas = Canvas::new(&cr);
        canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
        canvas.fill_circle(40.0, 40.0, 17.0, config.disc_paint());
        draw_clock_applet(config, &canvas, 40.0, 40.0, state);
        surface.flush();
        let mut bytes = Vec::new();
        surface
            .with_data(|data| bytes.extend_from_slice(data))
            .unwrap();
        (surface, bytes)
    }

    #[test]
    fn fixed_reading_matches_v1_dial_time() {
        let time = DialTime::fixed(12, 0, 0);
        assert_eq!(time.hh, "12");
        assert_eq!(time.mm, "00");
        assert_eq!(time.hour, 0.0);
        assert_eq!(time.minute, 0.0);
        assert_eq!(time.second, 0);
        let time = DialTime::fixed(13, 30, 15);
        assert_eq!(time.hh, "13");
        assert_eq!(time.mm, "30");
        assert!((time.minute - 30.25).abs() < 1e-12);
        assert!((time.hour - 1.504_166_666_666_666_6).abs() < 1e-12);
        assert!(
            (second_hand_angle(&DialTime::fixed(0, 0, 15)) + PI / 2.0 - PI / 2.0).abs() < 1e-12
        );
    }

    #[test]
    fn notch_ticks_place_majors_every_gap() {
        let ticks = notch_ticks(12, 3);
        assert_eq!(ticks.len(), 48);
        assert!(ticks.iter().filter(|tick| tick.major).count() == 12);
        for (index, tick) in ticks.iter().enumerate() {
            assert_eq!(tick.slot, index as u32);
            assert_eq!(tick.major, index % 4 == 0);
        }
        assert!(notch_ticks(12, 0).iter().all(|tick| tick.major));
        assert!(notch_ticks(0, 3).is_empty());
    }

    #[test]
    fn geometry_stays_inside_the_disc_radius() {
        let geom = CLOCK_GEOMETRY;
        assert!(geom.second.r2 + geom.second.t / 2.0 <= 17.5 / 18.0);
        assert!(geom.tick.r2 + geom.tick.t / 2.0 <= 17.5 / 18.0);
        assert!(geom.minor.inset + geom.minor.length + geom.minor.t / 2.0 <= 17.5 / 18.0);
        assert!(geom.hour.r2 > geom.hour.r1);
        assert!(geom.minute.r2 > geom.hour.r2);
        assert!(geom.second.r2 > geom.minute.r2);
        assert!(geom.hour.t > geom.minute.t);
        assert!(geom.minute.t > geom.second.t);
    }

    #[test]
    fn clock_modes_render_distinct_pixels() {
        let mut config = SliceConfig::default();
        let time = DialTime::fixed(12, 0, 0);
        let state = ClockState::resting(time);
        let (_, digital) = render_clock(&config, &state);
        config.appearance.clock.mode = crate::config::ClockMode::Analogue;
        let (_, analogue) = render_clock(&config, &state);
        config.appearance.clock.mode = crate::config::ClockMode::Clean;
        let (_, clean) = render_clock(&config, &state);
        assert!(differing_pixels(&digital, &analogue) > 20);
        assert!(differing_pixels(&digital, &clean) > 20);
        assert!(differing_pixels(&analogue, &clean) > 20);
    }

    #[test]
    fn digital_layout_and_readout_change_text_pixels() {
        let config = SliceConfig::default();
        let time = DialTime::fixed(12, 0, 0);
        let stacked = ClockState::resting(time.clone());
        let (_, stacked_bytes) = render_clock(&config, &stacked);
        let mut one_line_config = config.clone();
        one_line_config.appearance.clock.digital_layout = crate::config::ClockLayout::OneLine;
        let (_, one_line_bytes) = render_clock(&one_line_config, &stacked);
        assert!(differing_pixels(&stacked_bytes, &one_line_bytes) > 20);

        let mut readout = stacked.clone();
        readout.readout = Some("72".to_string());
        let (_, readout_bytes) = render_clock(&config, &readout);
        assert!(differing_pixels(&stacked_bytes, &readout_bytes) > 20);
    }

    #[test]
    fn hover_and_active_hide_clock_and_rotate_caret() {
        let config = SliceConfig::default();
        let time = DialTime::fixed(12, 0, 0);
        let resting = ClockState::resting(time);
        assert!(resting.shows_clock(&config));
        let (_, resting_bytes) = render_clock(&config, &resting);

        let mut hovered = resting.clone();
        hovered.hovered = true;
        assert!(!hovered.shows_clock(&config));
        assert_eq!(hovered.caret_angle(), 0.0);
        let (_, hovered_bytes) = render_clock(&config, &hovered);
        assert!(differing_pixels(&resting_bytes, &hovered_bytes) > 20);

        let mut active = resting.clone();
        active.active = true;
        assert!(!active.shows_clock(&config));
        assert!((active.caret_angle() - PI / 2.0).abs() < 1e-12);
        let (_, active_bytes) = render_clock(&config, &active);
        assert!(differing_pixels(&hovered_bytes, &active_bytes) > 10);
    }

    #[test]
    fn second_hand_tip_is_red_at_twelve_oclock() {
        let config = SliceConfig::default();
        let state = ClockState::resting(DialTime::fixed(12, 0, 0));
        let (surface, _) = render_clock(&config, &state);
        let r = 17.0;
        let y = (40.0 - r * CLOCK_GEOMETRY.second.r2).round() as i32;
        let (red, green, blue, alpha) = surface_pixel(&surface, 40, y);
        assert!(alpha > 100, "expected opaque hand tip, got alpha {alpha}");
        assert!(
            red > green + 40 && red > blue + 40,
            "expected red second hand at tip, got ({red}, {green}, {blue}, {alpha})"
        );
    }

    #[test]
    fn disabled_clock_draws_caret_instead() {
        let mut config = SliceConfig::default();
        let state = ClockState::resting(DialTime::fixed(12, 0, 0));
        let (_, enabled_bytes) = render_clock(&config, &state);
        config.appearance.clock.enabled = false;
        let (_, disabled_bytes) = render_clock(&config, &state);
        assert!(differing_pixels(&enabled_bytes, &disabled_bytes) > 20);
    }
}
