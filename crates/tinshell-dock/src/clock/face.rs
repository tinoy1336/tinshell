//! Clock face geometry and painting for the dock clock applet.
use super::*;

/// Clock geometry as fractions of the disc radius.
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

pub(super) fn shadow_paint(config: &DockConfig, fade: f64) -> Paint {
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

impl Notch {
    fn new(centre: Point, angle: f64, hand: HandGeometry, scale: f64) -> Self {
        Self {
            centre,
            angle,
            r1: scale * hand.r1,
            r2: scale * hand.r2,
            thickness: scale * hand.t,
        }
    }

    fn offset(self, offset: f64) -> Self {
        Self {
            centre: Point::new(self.centre.x + offset, self.centre.y + offset),
            ..self
        }
    }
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
    config: &DockConfig,
    canvas: &Canvas,
    notch: &Notch,
    paint: Paint,
    fade: f64,
) {
    draw_shadowed_notch_scaled(config, canvas, notch, paint, fade, 1.0);
}

fn draw_shadowed_notch_scaled(
    config: &DockConfig,
    canvas: &Canvas,
    notch: &Notch,
    paint: Paint,
    fade: f64,
    layer_alpha: f64,
) {
    let offset = config.appearance.text_shadow.offset;
    draw_notch(
        canvas,
        &notch.offset(offset),
        shadow_paint(config, fade * layer_alpha.clamp(0.0, 1.0)),
    );
    draw_notch(canvas, notch, paint);
}

fn draw_shadowed_dot(
    config: &DockConfig,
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

pub(super) fn paint_tick_scale(
    config: &DockConfig,
    canvas: &Canvas,
    cx: f64,
    cy: f64,
    r: f64,
    state: &ClockState,
    fade: f64,
) {
    let clock = &config.appearance.clock;
    let ticks = notch_ticks(RIM_MARKER_COUNT, clock.minor_ticks_per_gap);
    let slots = ticks.len().max(1) as u32;
    let idle = clock.dot.scaled_alpha(fade);
    let geom = CLOCK_GEOMETRY;
    let layers: Vec<NotchLayer> = match &state.notch_layers {
        Some(layers) if !layers.is_empty() => layers.clone(),
        _ => state
            .notch
            .as_ref()
            .map(|(value, bands)| NotchLayer {
                value: *value,
                bands: bands.clone(),
                alpha: 1.0,
            })
            .into_iter()
            .collect(),
    };
    for tick in ticks {
        let angle = -PI / 2.0 + f64::from(tick.slot) * (TAU / f64::from(slots));
        if layers.len() <= 1 {
            let colour = layers
                .first()
                .and_then(|layer| notch_slot_colour(layer.value, slots, &layer.bands, tick.slot))
                .map(|colour| colour.scaled_alpha(fade * layers[0].alpha.clamp(0.0, 1.0)))
                .unwrap_or(idle);
            let layer_alpha = layers
                .first()
                .map(|layer| layer.alpha.clamp(0.0, 1.0))
                .unwrap_or(1.0);
            draw_ticks(
                config,
                canvas,
                Point::new(cx, cy),
                r,
                angle,
                &TickPaint {
                    tick: &tick,
                    colour,
                    fade,
                    geom,
                    layer_alpha,
                },
            );
            continue;
        }
        for layer in &layers {
            if let Some(colour) = notch_slot_colour(layer.value, slots, &layer.bands, tick.slot) {
                let layer_alpha = layer.alpha.clamp(0.0, 1.0);
                let colour = colour.scaled_alpha(fade * layer_alpha);
                if colour.a <= 0.001 {
                    continue;
                }
                draw_ticks(
                    config,
                    canvas,
                    Point::new(cx, cy),
                    r,
                    angle,
                    &TickPaint {
                        tick: &tick,
                        colour,
                        fade,
                        geom,
                        layer_alpha,
                    },
                );
            }
        }
        let incoming_lit = layers.last().is_some_and(|layer| {
            notch_slot_colour(layer.value, slots, &layer.bands, tick.slot).is_some()
        });
        if !incoming_lit {
            draw_ticks(
                config,
                canvas,
                Point::new(cx, cy),
                r,
                angle,
                &TickPaint {
                    tick: &tick,
                    colour: idle,
                    fade,
                    geom,
                    layer_alpha: 1.0,
                },
            );
        }
    }
}

struct TickPaint<'a> {
    tick: &'a NotchTick,
    colour: Paint,
    fade: f64,
    geom: ClockGeometry,
    layer_alpha: f64,
}

fn draw_ticks(
    config: &DockConfig,
    canvas: &Canvas,
    centre: Point,
    r: f64,
    angle: f64,
    paint: &TickPaint<'_>,
) {
    let TickPaint {
        tick,
        colour,
        fade,
        geom,
        layer_alpha,
    } = *paint;
    let notch = if tick.major {
        Notch::new(centre, angle, geom.tick, r)
    } else {
        Notch {
            centre,
            angle,
            r1: r * geom.minor.inset,
            r2: r * (geom.minor.inset + geom.minor.length),
            thickness: r * geom.minor.t,
        }
    };
    let paint = if tick.major {
        colour
    } else {
        colour.with_alpha(colour.a * geom.minor.alpha)
    };
    draw_shadowed_notch_scaled(config, canvas, &notch, paint, fade, layer_alpha);
}

fn paint_rim_dots(config: &DockConfig, canvas: &Canvas, cx: f64, cy: f64, r: f64, fade: f64) {
    let geom = CLEAN_GEOMETRY;
    let colour = config.appearance.clock.dot.scaled_alpha(fade);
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
    config: &DockConfig,
    canvas: &Canvas,
    cx: f64,
    cy: f64,
    r: f64,
    time: &DialTime,
    fade: f64,
) {
    let clock = &config.appearance.clock;
    let geom = CLOCK_GEOMETRY;
    let centre = Point::new(cx, cy);
    draw_shadowed_notch(
        config,
        canvas,
        &Notch::new(centre, -PI / 2.0 + time.hour * (TAU / 12.0), geom.hour, r),
        clock.hour.scaled_alpha(fade),
        fade,
    );
    draw_shadowed_notch(
        config,
        canvas,
        &Notch::new(
            centre,
            -PI / 2.0 + time.minute * (TAU / 60.0),
            geom.minute,
            r,
        ),
        clock.minute.scaled_alpha(fade),
        fade,
    );
    draw_shadowed_notch(
        config,
        canvas,
        &Notch::new(centre, second_hand_angle(time), geom.second, r),
        clock.second.scaled_alpha(fade),
        fade,
    );
}

fn centre_dot_colour(config: &DockConfig, state: &ClockState, fade: f64) -> Paint {
    match state.recording_pulse {
        Some(pulse) => {
            let rc = config.appearance.recording_colour;
            Paint::new(
                rc.rgb[0],
                rc.rgb[1],
                rc.rgb[2],
                config.appearance.clock.centre.alpha * fade * (0.3 + 0.7 * pulse.clamp(0.0, 1.0)),
            )
        }
        None => config.appearance.clock.centre.scaled_alpha(fade),
    }
}

fn paint_centre_dot(
    config: &DockConfig,
    canvas: &Canvas,
    cx: f64,
    cy: f64,
    r: f64,
    state: &ClockState,
    fade: f64,
) {
    draw_shadowed_dot(
        config,
        canvas,
        cx,
        cy,
        r * CLOCK_GEOMETRY.centre_dot,
        centre_dot_colour(config, state, fade),
        fade,
    );
}

fn text_lines(config: &DockConfig, state: &ClockState) -> Vec<String> {
    if let Some(readout) = &state.readout {
        return vec![readout.clone()];
    }
    if config.appearance.clock.digital_layout == ClockLayout::OneLine {
        vec![format!("{}:{}", state.time.hh, state.time.mm)]
    } else {
        vec![state.time.hh.clone(), state.time.mm.clone()]
    }
}

fn paint_digital_text(
    config: &DockConfig,
    canvas: &Canvas,
    cx: f64,
    cy: f64,
    state: &ClockState,
    fade: f64,
) {
    let fs = config.fonts.label_size;
    let line_height = fs;
    let layers: Vec<TextLayer> = match &state.text_layers {
        Some(layers) if !layers.is_empty() => layers.clone(),
        _ => vec![TextLayer {
            lines: text_lines(config, state),
            alpha: 1.0,
        }],
    };
    for layer in layers {
        let alpha = fade * layer.alpha.clamp(0.0, 1.0);
        if alpha <= 0.001 {
            continue;
        }
        let colour = match state.recording_pulse {
            Some(pulse) => {
                let rc = config.appearance.recording_colour;
                Paint::new(
                    rc.rgb[0],
                    rc.rgb[1],
                    rc.rgb[2],
                    config.appearance.clock.text.alpha
                        * alpha
                        * (0.3 + 0.7 * pulse.clamp(0.0, 1.0)),
                )
            }
            None => config.appearance.clock.text.scaled_alpha(alpha),
        };
        let shadow = Some((
            shadow_paint(config, alpha),
            config.appearance.text_shadow.offset,
        ));
        for (index, line) in layer.lines.iter().enumerate() {
            let y = if layer.lines.len() == 1 {
                cy
            } else if index == 0 {
                cy - line_height * 0.55
            } else {
                cy + line_height * 0.55
            };
            if state.readout.is_some() && line.chars().all(|c| c.is_ascii_digit()) {
                let _ = canvas.draw_digits(&tinshell_draw::GlyphRun {
                    centre: Point::new(cx, y),
                    text: line,
                    family: &config.fonts.family,
                    size_px: fs,
                    colour,
                    weight: TextStyleWeight::Bold,
                    shadow,
                });
            } else {
                let _ = canvas.draw_glyph(
                    cx,
                    y,
                    line,
                    &tinshell_draw::GlyphStyle {
                        family: &config.fonts.family,
                        size_px: fs,
                        colour,
                        weight: TextStyleWeight::Bold,
                        shadow,
                    },
                );
            }
        }
    }
}

/// Draw the clock face centred at `(cx, cy)` with disc radius `r`.
pub fn draw_clock_face(
    config: &DockConfig,
    canvas: &Canvas,
    cx: f64,
    cy: f64,
    r: f64,
    state: &ClockState,
) {
    let fade = state.fade.clamp(0.0, 1.0);
    let clock = &config.appearance.clock;
    match clock.mode {
        ClockMode::Digital => {
            paint_tick_scale(config, canvas, cx, cy, r, state, fade);
            draw_shadowed_notch(
                config,
                canvas,
                &Notch::new(
                    Point::new(cx, cy),
                    second_hand_angle(&state.time),
                    CLOCK_GEOMETRY.second,
                    r,
                ),
                clock.second.scaled_alpha(fade),
                fade,
            );
            paint_digital_text(config, canvas, cx, cy, state, fade);
        }
        ClockMode::Clean => {
            paint_rim_dots(config, canvas, cx, cy, r, fade);
            let centre = centre_dot_colour(config, state, fade);
            let centre_paint = if state.recording_pulse.is_some() {
                let rc = config.appearance.recording_colour;
                Paint::new(rc.rgb[0], rc.rgb[1], rc.rgb[2], centre.a)
            } else {
                centre
            };
            draw_shadowed_dot(
                config,
                canvas,
                cx,
                cy,
                r * CLEAN_GEOMETRY.centre_dot,
                centre_paint,
                fade,
            );
            let geom = CLEAN_GEOMETRY;
            draw_shadowed_notch(
                config,
                canvas,
                &Notch::new(
                    Point::new(cx, cy),
                    -PI / 2.0 + state.time.hour * (TAU / 12.0),
                    geom.hour,
                    r,
                ),
                clock.hour.scaled_alpha(fade),
                fade,
            );
            draw_shadowed_notch(
                config,
                canvas,
                &Notch::new(
                    Point::new(cx, cy),
                    -PI / 2.0 + state.time.minute * (TAU / 60.0),
                    geom.minute,
                    r,
                ),
                clock.minute.scaled_alpha(fade),
                fade,
            );
        }
        ClockMode::Analogue => {
            paint_tick_scale(config, canvas, cx, cy, r, state, fade);
            paint_centre_dot(config, canvas, cx, cy, r, state, fade);
            paint_hands(config, canvas, cx, cy, r, &state.time, fade);
        }
    }
}
