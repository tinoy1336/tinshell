//! Dock clock and overflow caret drawing, timing and readout policy.

use std::f64::consts::{PI, TAU};

use tinshell_draw::{Canvas, LineCapStyle, Paint, Point, TextStyleWeight};

use crate::config::{ClockLayout, ClockMode, ConfigColour, DockConfig, RingColours, Thresholds};

pub const RIM_MARKER_COUNT: u32 = 12;

/// Local wall-clock reading pinned to the second boundary.
#[derive(Debug, Clone, PartialEq)]
pub struct DialTime {
    pub second: u32,
    pub minute: f64,
    pub hour: f64,
    pub hh: String,
    pub mm: String,
}

impl DialTime {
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

    /// Dial reading for an epoch second in an explicit local offset.
    pub fn from_local_epoch(epoch: i64, offset_seconds: i64) -> Self {
        let local = epoch.saturating_add(offset_seconds);
        let day = local.rem_euclid(86_400);
        let hour = (day / 3_600) as u32;
        let minute = ((day % 3_600) / 60) as u32;
        let second = (day % 60) as u32;
        Self::fixed(hour, minute, second)
    }
}

pub fn second_hand_angle(time: &DialTime) -> f64 {
    -PI / 2.0 + f64::from(time.second) * (TAU / 60.0)
}

/// One tick of the two-tier rim scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NotchTick {
    pub slot: u32,
    pub major: bool,
}

/// Build the two-tier tick scale: `count` majors with `minor_per_gap`
/// sub-ticks between adjacent majors.
pub fn notch_ticks(count: u32, minor_per_gap: u32) -> Vec<NotchTick> {
    if count == 0 {
        return Vec::new();
    }
    let gap = minor_per_gap.saturating_add(1);
    (0..count * gap)
        .map(|slot| NotchTick {
            slot,
            major: slot % gap == 0,
        })
        .collect()
}

/// Lit marker count for a 0..100 reading. Zero still lights the first marker.
pub fn lit_marker_count(value: f64, count: u32) -> u32 {
    let count = count as i64;
    if count <= 0 {
        return 0;
    }
    let pct = if value.is_finite() {
        value.clamp(0.0, 100.0)
    } else {
        0.0
    };
    (((pct * count as f64) / 100.0).floor() as i64 + 1).clamp(0, count) as u32
}

/// One coloured span of a dial scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NotchBand {
    pub start: f64,
    pub end: f64,
    pub colour: ConfigColour,
}

/// Colour a rim slot paints for one reading, or none when the slot is unlit
/// or uncovered by the bands.
pub fn notch_slot_colour(
    value: f64,
    count: u32,
    bands: &[NotchBand],
    slot: u32,
) -> Option<ConfigColour> {
    let lit = lit_marker_count(value, count);
    if bands.is_empty() || slot >= lit {
        return None;
    }
    let at = if count > 0 {
        f64::from(slot) * 100.0 / f64::from(count)
    } else {
        0.0
    };
    bands
        .iter()
        .find(|band| at <= band.end)
        .or_else(|| bands.last())
        .map(|band| band.colour)
}

/// One painted layer of the dial's notch run during a cross-fade.
#[derive(Debug, Clone, PartialEq)]
pub struct NotchLayer {
    pub value: f64,
    pub bands: Vec<NotchBand>,
    pub alpha: f64,
}

/// One painted layer of the dial's text line during a cross-fade.
#[derive(Debug, Clone, PartialEq)]
pub struct TextLayer {
    pub lines: Vec<String>,
    pub alpha: f64,
}

/// Identity of the dial's text line; digit changes within one source adopt at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialTextIdentity {
    Time,
    Readout(ReadoutSource),
}

/// Dial text state fed to the cross-fade element.
#[derive(Debug, Clone)]
pub struct DialTextState {
    pub lines: Vec<String>,
    pub identity: DialTextIdentity,
}

impl PartialEq for DialTextState {
    fn eq(&self, other: &Self) -> bool {
        self.identity == other.identity
    }
}

/// Dial notch run fed to the cross-fade element; band spans/colours are the identity.
#[derive(Debug, Clone)]
pub struct NotchRunState {
    pub value: f64,
    pub bands: Vec<NotchBand>,
}

impl PartialEq for NotchRunState {
    fn eq(&self, other: &Self) -> bool {
        self.bands == other.bands
    }
}

/// Dial state for one dock render or host frame.
#[derive(Debug, Clone, PartialEq)]
pub struct ClockState {
    pub time: DialTime,
    pub fade: f64,
    pub cursor_in_overflow: bool,
    pub panel_toggled: bool,
    pub readout: Option<String>,
    pub notch: Option<(f64, Vec<NotchBand>)>,
    pub notch_layers: Option<Vec<NotchLayer>>,
    pub text_layers: Option<Vec<TextLayer>>,
    pub recording_pulse: Option<f64>,
}

impl ClockState {
    pub fn resting(time: DialTime) -> Self {
        Self {
            time,
            fade: 1.0,
            cursor_in_overflow: false,
            panel_toggled: false,
            readout: None,
            notch: None,
            notch_layers: None,
            text_layers: None,
            recording_pulse: None,
        }
    }

    /// Fixture state with the pointer resting on the overflow icon.
    pub fn hovering(time: DialTime) -> Self {
        let mut state = Self::resting(time);
        state.cursor_in_overflow = true;
        state
    }

    /// Fixture state with an overflow panel, reveal or move mode active.
    pub fn active(time: DialTime) -> Self {
        let mut state = Self::resting(time);
        state.panel_toggled = true;
        state
    }

    pub fn with_readout(mut self, value: impl Into<String>) -> Self {
        self.readout = Some(value.into());
        self
    }

    pub fn with_notch(mut self, value: f64, bands: Vec<NotchBand>) -> Self {
        self.notch = Some((value, bands));
        self
    }

    /// True while anything should hide the clock face: row reveal/move/panel or
    /// pointer hovering over the overflow icon.
    pub fn is_active(&self, row_active: bool) -> bool {
        row_active || self.panel_toggled || self.cursor_in_overflow
    }

    /// True when the clock face is drawn instead of the caret glyph.
    pub fn shows_clock(&self, config: &DockConfig, row_active: bool) -> bool {
        config.appearance.clock.enabled && self.fade > 0.001 && !self.is_active(row_active)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadoutSource {
    Volume,
    Brightness,
    Battery,
}

#[derive(Debug, Clone, PartialEq)]
struct Tween {
    from: f64,
    to: f64,
    start_ms: f64,
    dur_ms: f64,
}

/// Deterministic clock visibility and readout timeline.
#[derive(Debug, Clone, PartialEq)]
pub struct ClockTimeline {
    pub time: DialTime,
    fade: f64,
    tween: Option<Tween>,
    active: bool,
    reappear_at_ms: Option<f64>,
    readout: Option<(String, ReadoutSource)>,
    readout_until_ms: Option<f64>,
}

fn ease_quad_in_out(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        2.0 * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(2) / 2.0
    }
}

impl ClockTimeline {
    pub fn new(time: DialTime) -> Self {
        Self {
            time,
            fade: 1.0,
            tween: None,
            active: false,
            reappear_at_ms: None,
            readout: None,
            readout_until_ms: None,
        }
    }

    pub fn stamp(&mut self, time: DialTime) {
        self.time = time;
    }

    /// Show the clock face immediately, clearing fade and reappear timers.
    pub fn show_now(&mut self, time: DialTime) -> ClockState {
        self.time = time;
        self.fade = 1.0;
        self.tween = None;
        self.active = false;
        self.reappear_at_ms = None;
        self.sample()
    }

    /// Fade the clock face in from its current visibility immediately, without
    /// arming the idle reappear delay.
    pub fn fade_in_now(&mut self, now_ms: f64, config: &DockConfig) -> ClockState {
        self.active = false;
        self.reappear_at_ms = None;
        self.start_tween(1.0, now_ms, config);
        self.sample()
    }

    /// Start a fade toward `to` over the configured pill animation span.
    fn start_tween(&mut self, to: f64, now_ms: f64, config: &DockConfig) {
        if (to - self.fade).abs() < 0.001 {
            self.fade = to;
            self.tween = None;
            return;
        }
        let dur = config.timing.pill_anim.max(0.0);
        if dur <= 0.0 {
            self.fade = to;
            self.tween = None;
            return;
        }
        if self.tween.as_ref().is_some_and(|tween| tween.to == to) {
            return;
        }
        self.tween = Some(Tween {
            from: self.fade,
            to,
            start_ms: now_ms,
            dur_ms: dur,
        });
    }

    /// Advance the visibility policy for one timestamp.
    pub fn advance(&mut self, now_ms: f64, row_active: bool, config: &DockConfig) -> ClockState {
        if let Some(tween) = &self.tween {
            let progress = if tween.dur_ms <= 0.0 {
                1.0
            } else {
                ((now_ms - tween.start_ms) / tween.dur_ms).clamp(0.0, 1.0)
            };
            self.fade = tween.from + (tween.to - tween.from) * ease_quad_in_out(progress);
            if progress >= 1.0 {
                self.fade = tween.to;
                self.tween = None;
            }
        }
        if let Some(until) = self.readout_until_ms
            && now_ms >= until
        {
            self.readout = None;
            self.readout_until_ms = None;
        }
        if row_active {
            self.reappear_at_ms = None;
            self.active = true;
            self.start_tween(0.0, now_ms, config);
        } else {
            if self.active {
                self.active = false;
                if self.fade <= 0.001 {
                    self.arm_reappear(now_ms, config);
                } else {
                    self.start_tween(0.0, now_ms, config);
                }
            } else if self.tween.is_none() && self.fade <= 0.001 && self.reappear_at_ms.is_none() {
                self.arm_reappear(now_ms, config);
            }
            if let Some(at) = self.reappear_at_ms
                && now_ms >= at
            {
                self.reappear_at_ms = None;
                self.start_tween(1.0, now_ms, config);
            }
        }
        self.sample()
    }

    fn arm_reappear(&mut self, now_ms: f64, config: &DockConfig) {
        self.reappear_at_ms = Some(now_ms + config.appearance.clock.reappear_ms.max(0.0));
    }

    pub fn sample(&self) -> ClockState {
        let mut state = ClockState::resting(self.time.clone());
        state.fade = self.fade;
        state.readout = self.readout.as_ref().map(|(text, _)| text.clone());
        state
    }

    pub fn fade(&self) -> f64 {
        self.fade
    }

    pub fn reappear_pending(&self) -> bool {
        self.reappear_at_ms.is_some()
    }

    pub fn reappear_at_ms(&self) -> Option<f64> {
        self.reappear_at_ms
    }

    /// Next frame deadline for an active fade tween at the configured framerate.
    pub fn next_frame_ms(&self, now_ms: f64, framerate: f64) -> Option<f64> {
        let tween = self.tween.as_ref()?;
        if tween.dur_ms <= 0.0 {
            return None;
        }
        let end = tween.start_ms + tween.dur_ms;
        if now_ms >= end {
            return None;
        }
        let interval = if framerate.is_finite() && framerate > 0.0 {
            1000.0 / framerate
        } else {
            return Some(end);
        };
        let elapsed = (now_ms - tween.start_ms).max(0.0);
        let steps = (elapsed / interval).floor() + 1.0;
        Some((tween.start_ms + steps * interval).min(end))
    }

    /// Earliest pending clock transition, in monotonic milliseconds.
    pub fn next_deadline_ms(&self) -> Option<u64> {
        let tween_end = self
            .tween
            .as_ref()
            .map(|tween| tween.start_ms + tween.dur_ms);
        [tween_end, self.reappear_at_ms, self.readout_until_ms]
            .into_iter()
            .flatten()
            .filter(|value| value.is_finite())
            .min_by(|a, b| a.total_cmp(b))
            .map(|value| value.max(0.0) as u64)
    }

    /// Put a value readout on the dial text line for the hold span.
    pub fn show_readout(
        &mut self,
        value: f64,
        source: ReadoutSource,
        now_ms: f64,
        config: &DockConfig,
    ) {
        self.readout = Some((format!("{}", value.round() as i64), source));
        self.readout_until_ms = Some(now_ms + config.appearance.clock.transient_hold_ms.max(0.0));
    }

    /// Source of the readout on the dial, or none when the line shows the time.
    pub fn readout_source(&self) -> Option<ReadoutSource> {
        self.readout
            .as_ref()
            .filter(|_| self.readout_until_ms.is_some())
            .map(|(_, source)| *source)
    }

    /// Update the readout digits without restarting the hold span.
    pub fn set_readout_value(&mut self, value: f64) {
        if let Some((text, _)) = &mut self.readout {
            *text = format!("{}", value.round() as i64);
        }
    }
}

/// Battery colour policy for the dial's charge scale.
pub fn battery_colour_for(
    percentage: f64,
    status: &str,
    thresholds: &Thresholds,
    colours: &RingColours,
) -> ConfigColour {
    if status == "Charging" {
        return colours
            .battery
            .get("charging")
            .copied()
            .unwrap_or(ConfigColour {
                rgb: [0.3, 0.6, 0.95],
                alpha: 0.9,
            });
    }
    let pct = if percentage.is_finite() {
        percentage.clamp(0.0, 100.0)
    } else {
        0.0
    };
    let level_colour = if pct <= thresholds.battery_low {
        colours.battery.get("low")
    } else if pct <= thresholds.battery_warn {
        colours.battery.get("warn")
    } else {
        colours.battery.get("ok")
    }
    .copied()
    .unwrap_or(ConfigColour {
        rgb: [0.2, 0.8, 0.2],
        alpha: 0.9,
    });
    if matches!(status, "Full" | "Not charging") {
        colours
            .battery
            .get("plugged")
            .copied()
            .unwrap_or(level_colour)
    } else {
        level_colour
    }
}

/// Bands for the battery scale: the level span, the reserved span to the cap
/// and the over-cap charging span.
pub fn battery_ring_bands(
    percentage: f64,
    status: &str,
    thresholds: &Thresholds,
    colours: &RingColours,
    cap: Option<f64>,
) -> Vec<NotchBand> {
    let pct = if percentage.is_finite() {
        percentage.clamp(0.0, 100.0)
    } else {
        0.0
    };
    let level_band = |end: f64| NotchBand {
        start: 0.0,
        end,
        colour: battery_colour_for(end, status, thresholds, colours),
    };
    let Some(cap) = cap else {
        return vec![level_band(pct)];
    };
    let cap_pct = if cap.is_finite() {
        cap.clamp(0.0, 100.0)
    } else {
        100.0
    };
    if cap_pct > pct {
        let mut bands = vec![level_band(pct)];
        if let Some(cap_colour) = colours.battery.get("cap").copied() {
            bands.push(NotchBand {
                start: pct,
                end: cap_pct,
                colour: cap_colour,
            });
        }
        return bands;
    }
    if pct > cap_pct {
        let charging = colours
            .battery
            .get("charging")
            .copied()
            .unwrap_or(level_band(pct).colour);
        return vec![
            level_band(cap_pct),
            NotchBand {
                start: cap_pct,
                end: pct,
                colour: charging,
            },
        ];
    }
    vec![level_band(pct)]
}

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

fn shadow_paint(config: &DockConfig, fade: f64) -> Paint {
    config
        .appearance
        .text_shadow
        .paint(config.appearance.text_shadow.alpha * fade.clamp(0.0, 1.0))
}

#[allow(clippy::too_many_arguments)]
fn draw_notch(
    canvas: &Canvas,
    cx: f64,
    cy: f64,
    angle: f64,
    r1: f64,
    r2: f64,
    thickness: f64,
    paint: Paint,
) {
    let from = Point::new(cx + r1 * angle.cos(), cy + r1 * angle.sin());
    let to = Point::new(cx + r2 * angle.cos(), cy + r2 * angle.sin());
    canvas.stroke_line(from, to, paint, thickness, LineCapStyle::Round);
}

#[allow(clippy::too_many_arguments)]
fn draw_shadowed_notch(
    config: &DockConfig,
    canvas: &Canvas,
    cx: f64,
    cy: f64,
    angle: f64,
    r1: f64,
    r2: f64,
    thickness: f64,
    paint: Paint,
    fade: f64,
) {
    draw_shadowed_notch_scaled(
        config, canvas, cx, cy, angle, r1, r2, thickness, paint, fade, 1.0,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_shadowed_notch_scaled(
    config: &DockConfig,
    canvas: &Canvas,
    cx: f64,
    cy: f64,
    angle: f64,
    r1: f64,
    r2: f64,
    thickness: f64,
    paint: Paint,
    fade: f64,
    layer_alpha: f64,
) {
    let offset = config.appearance.text_shadow.offset;
    draw_notch(
        canvas,
        cx + offset,
        cy + offset,
        angle,
        r1,
        r2,
        thickness,
        shadow_paint(config, fade * layer_alpha.clamp(0.0, 1.0)),
    );
    draw_notch(canvas, cx, cy, angle, r1, r2, thickness, paint);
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

fn paint_tick_scale(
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
                cx,
                cy,
                r,
                angle,
                &tick,
                colour,
                fade,
                geom,
                layer_alpha,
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
                    cx,
                    cy,
                    r,
                    angle,
                    &tick,
                    colour,
                    fade,
                    geom,
                    layer_alpha,
                );
            }
        }
        let incoming_lit = layers.last().is_some_and(|layer| {
            notch_slot_colour(layer.value, slots, &layer.bands, tick.slot).is_some()
        });
        if !incoming_lit {
            draw_ticks(
                config, canvas, cx, cy, r, angle, &tick, idle, fade, geom, 1.0,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_ticks(
    config: &DockConfig,
    canvas: &Canvas,
    cx: f64,
    cy: f64,
    r: f64,
    angle: f64,
    tick: &NotchTick,
    colour: Paint,
    fade: f64,
    geom: ClockGeometry,
    layer_alpha: f64,
) {
    if tick.major {
        draw_shadowed_notch_scaled(
            config,
            canvas,
            cx,
            cy,
            angle,
            r * geom.tick.r1,
            r * geom.tick.r2,
            r * geom.tick.t,
            colour,
            fade,
            layer_alpha,
        );
    } else {
        draw_shadowed_notch_scaled(
            config,
            canvas,
            cx,
            cy,
            angle,
            r * geom.minor.inset,
            r * (geom.minor.inset + geom.minor.length),
            r * geom.minor.t,
            colour.with_alpha(colour.a * geom.minor.alpha),
            fade,
            layer_alpha,
        );
    }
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

#[allow(clippy::too_many_arguments)]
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
    draw_shadowed_notch(
        config,
        canvas,
        cx,
        cy,
        -PI / 2.0 + time.hour * (TAU / 12.0),
        r * geom.hour.r1,
        r * geom.hour.r2,
        r * geom.hour.t,
        clock.hour.scaled_alpha(fade),
        fade,
    );
    draw_shadowed_notch(
        config,
        canvas,
        cx,
        cy,
        -PI / 2.0 + time.minute * (TAU / 60.0),
        r * geom.minute.r1,
        r * geom.minute.r2,
        r * geom.minute.t,
        clock.minute.scaled_alpha(fade),
        fade,
    );
    draw_shadowed_notch(
        config,
        canvas,
        cx,
        cy,
        second_hand_angle(time),
        r * geom.second.r1,
        r * geom.second.r2,
        r * geom.second.t,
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
                let _ = canvas.draw_digits(
                    cx,
                    y,
                    line,
                    &config.fonts.family,
                    fs,
                    colour,
                    TextStyleWeight::Bold,
                    shadow,
                );
            } else {
                let _ = canvas.draw_glyph(
                    cx,
                    y,
                    line,
                    &config.fonts.family,
                    fs,
                    colour,
                    TextStyleWeight::Bold,
                    shadow,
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
                cx,
                cy,
                second_hand_angle(&state.time),
                r * CLOCK_GEOMETRY.second.r1,
                r * CLOCK_GEOMETRY.second.r2,
                r * CLOCK_GEOMETRY.second.t,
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
                cx,
                cy,
                -PI / 2.0 + state.time.hour * (TAU / 12.0),
                r * geom.hour.r1,
                r * geom.hour.r2,
                r * geom.hour.t,
                clock.hour.scaled_alpha(fade),
                fade,
            );
            draw_shadowed_notch(
                config,
                canvas,
                cx,
                cy,
                -PI / 2.0 + state.time.minute * (TAU / 60.0),
                r * geom.minute.r1,
                r * geom.minute.r2,
                r * geom.minute.t,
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

/// Draw the rotated overflow caret glyph with its screen-space shadow.
pub fn draw_caret_glyph(
    config: &DockConfig,
    canvas: &Canvas,
    cx: f64,
    cy: f64,
    angle: f64,
    fade: f64,
) {
    draw_caret_glyph_pulse(config, canvas, cx, cy, angle, fade, None);
}

/// Draw the overflow caret, tinted and pulsed red while recording attention is active.
pub fn draw_caret_glyph_pulse(
    config: &DockConfig,
    canvas: &Canvas,
    cx: f64,
    cy: f64,
    angle: f64,
    fade: f64,
    recording_pulse: Option<f64>,
) {
    let glyph = &config.appearance.icons.overflow;
    let size = config.fonts.icon_size;
    let family = &config.fonts.family;
    let offset = config.appearance.text_shadow.offset;
    let shadow = if recording_pulse.is_some() {
        let rc = config.appearance.recording_colour;
        Paint::new(
            rc.rgb[0],
            rc.rgb[1],
            rc.rgb[2],
            config.appearance.text_shadow.alpha * fade * 0.5,
        )
    } else {
        shadow_paint(config, fade)
    };
    let colour = match recording_pulse {
        Some(pulse) => {
            let rc = config.appearance.recording_colour;
            let gc = config.appearance.glyph_colour;
            Paint::new(
                rc.rgb[0],
                rc.rgb[1],
                rc.rgb[2],
                gc.alpha * fade * (0.3 + 0.7 * pulse.clamp(0.0, 1.0)),
            )
        }
        None => config.appearance.glyph_colour.scaled_alpha(fade),
    };
    let cr = canvas.context();
    let _ = cr.save();
    cr.translate(cx + offset, cy + offset);
    cr.rotate(angle);
    let _ = canvas.draw_glyph(
        0.0,
        0.0,
        glyph,
        family,
        size,
        shadow,
        TextStyleWeight::Normal,
        None,
    );
    let _ = cr.restore();
    let _ = cr.save();
    cr.translate(cx, cy);
    cr.rotate(angle);
    let _ = canvas.draw_glyph(
        0.0,
        0.0,
        glyph,
        family,
        size,
        colour,
        TextStyleWeight::Normal,
        None,
    );
    let _ = cr.restore();
}

/// Draw clock face or caret for a disc centred at `(cx, cy)`.
#[allow(clippy::too_many_arguments)]
pub fn draw_clock_applet(
    config: &DockConfig,
    canvas: &Canvas,
    cx: f64,
    cy: f64,
    state: &ClockState,
    row_active: bool,
    caret_angle: f64,
) {
    let radius = config.layout.icon_size / 2.0;
    if state.shows_clock(config, row_active) {
        draw_clock_face(config, canvas, cx, cy, radius, state);
    } else {
        draw_caret_glyph(config, canvas, cx, cy, caret_angle, 1.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DockConfig;
    use tinshell_draw::Canvas;

    fn render_clock(
        config: &DockConfig,
        state: &ClockState,
        active: bool,
    ) -> (cairo::ImageSurface, Vec<u8>) {
        let (surface, cr) = Canvas::new_surface(80, 80).unwrap();
        let canvas = Canvas::new(&cr);
        canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
        canvas.fill_circle(40.0, 40.0, 17.0, config.disc_paint());
        let angle = if state.panel_toggled { PI / 2.0 } else { 0.0 };
        let _ = active;
        draw_clock_applet(config, &canvas, 40.0, 40.0, state, false, angle);
        surface.flush();
        let mut bytes = Vec::new();
        surface
            .with_data(|data| bytes.extend_from_slice(data))
            .unwrap();
        (surface, bytes)
    }

    fn differing_pixels(a: &[u8], b: &[u8]) -> usize {
        a.chunks_exact(4)
            .zip(b.chunks_exact(4))
            .filter(|(left, right)| left != right)
            .count()
    }

    #[test]
    fn fixed_reading_and_angles_match_dial_time() {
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
        assert!((second_hand_angle(&DialTime::fixed(0, 0, 15))).abs() < 1e-12);
    }

    #[test]
    fn local_epoch_conversion_applies_timezone_offset() {
        let utc_noon = 1_767_268_800; // 2026-01-01 12:00:00 UTC
        let utc = DialTime::from_local_epoch(utc_noon, 0);
        assert_eq!(
            (utc.hh.as_str(), utc.mm.as_str(), utc.second),
            ("12", "00", 0)
        );
        let mst = DialTime::from_local_epoch(utc_noon, -7 * 3_600);
        assert_eq!(
            (mst.hh.as_str(), mst.mm.as_str(), mst.second),
            ("05", "00", 0)
        );
        let previous_day = DialTime::from_local_epoch(0, -3_600);
        assert_eq!(
            (
                previous_day.hh.as_str(),
                previous_day.mm.as_str(),
                previous_day.second
            ),
            ("23", "00", 0)
        );
    }

    #[test]
    fn notch_scale_and_marker_lit_counts_follow_thresholds() {
        let ticks = notch_ticks(12, 3);
        assert_eq!(ticks.len(), 48);
        assert_eq!(ticks.iter().filter(|tick| tick.major).count(), 12);
        assert_eq!(lit_marker_count(0.0, 12), 1);
        assert_eq!(lit_marker_count(100.0, 12), 12);
        assert_eq!(lit_marker_count(72.0, 48), 35);
        assert_eq!(lit_marker_count(f64::NAN, 12), 1);
        let colour = ConfigColour {
            rgb: [1.0, 0.0, 0.0],
            alpha: 0.9,
        };
        let bands = [NotchBand {
            start: 0.0,
            end: 100.0,
            colour,
        }];
        assert_eq!(notch_slot_colour(0.0, 12, &bands, 0), Some(colour));
        assert_eq!(notch_slot_colour(0.0, 12, &bands, 1), None);
        assert_eq!(notch_slot_colour(100.0, 12, &bands, 11), Some(colour));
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
        let mut config = DockConfig::default();
        let time = DialTime::fixed(12, 0, 0);
        let state = ClockState::resting(time);
        let (_, digital) = render_clock(&config, &state, false);
        config.appearance.clock.mode = ClockMode::Analogue;
        let (_, analogue) = render_clock(&config, &state, false);
        config.appearance.clock.mode = ClockMode::Clean;
        let (_, clean) = render_clock(&config, &state, false);
        assert!(differing_pixels(&digital, &analogue) > 20);
        assert!(differing_pixels(&digital, &clean) > 20);
        assert!(differing_pixels(&analogue, &clean) > 20);
    }

    #[test]
    fn digital_layout_and_readout_change_text_pixels() {
        let config = DockConfig::default();
        let time = DialTime::fixed(12, 0, 0);
        let stacked = ClockState::resting(time);
        let (_, stacked_bytes) = render_clock(&config, &stacked, false);
        let mut one_line = config.clone();
        one_line.appearance.clock.digital_layout = ClockLayout::OneLine;
        let (_, one_line_bytes) = render_clock(&one_line, &stacked, false);
        assert!(differing_pixels(&stacked_bytes, &one_line_bytes) > 20);
        let readout = stacked.with_readout("72");
        let (_, readout_bytes) = render_clock(&config, &readout, false);
        assert!(differing_pixels(&stacked_bytes, &readout_bytes) > 20);
    }

    #[test]
    fn reappear_fade_frames_render_hidden_mid_and_visible_states() {
        let config = DockConfig::default();
        let time = DialTime::fixed(12, 0, 0);
        let mut hidden = ClockState::resting(time.clone());
        hidden.fade = 0.0;
        let mut mid = ClockState::resting(time.clone());
        mid.fade = 0.5;
        let visible = ClockState::resting(time);
        let (_, hidden_bytes) = render_clock(&config, &hidden, false);
        let (_, mid_bytes) = render_clock(&config, &mid, false);
        let (_, visible_bytes) = render_clock(&config, &visible, false);
        assert_eq!(hidden_bytes, render_clock(&config, &hidden, false).1);
        assert_eq!(mid_bytes, render_clock(&config, &mid, false).1);
        assert_eq!(visible_bytes, render_clock(&config, &visible, false).1);
        assert!(differing_pixels(&hidden_bytes, &mid_bytes) > 0);
        assert!(differing_pixels(&mid_bytes, &visible_bytes) > 0);
        assert!(differing_pixels(&hidden_bytes, &visible_bytes) > 0);
    }

    #[test]
    fn hover_and_active_hide_clock_and_draw_caret() {
        let config = DockConfig::default();
        let time = DialTime::fixed(12, 0, 0);
        let resting = ClockState::resting(time.clone());
        assert!(resting.shows_clock(&config, false));
        let (_, resting_bytes) = render_clock(&config, &resting, false);
        let hovered = ClockState::hovering(time.clone());
        assert!(hovered.is_active(false));
        assert!(!hovered.shows_clock(&config, false));
        let (_, hovered_bytes) = render_clock(&config, &hovered, false);
        assert!(differing_pixels(&resting_bytes, &hovered_bytes) > 20);
        let active = ClockState::active(time);
        let (_, active_bytes) = render_clock(&config, &active, true);
        assert!(differing_pixels(&hovered_bytes, &active_bytes) > 20);
        let revealed = ClockState::resting(DialTime::fixed(12, 0, 0));
        assert!(!revealed.shows_clock(&config, true));
    }

    #[test]
    fn battery_bands_split_at_cap_and_status() {
        let config = DockConfig::default();
        let thresholds = &config.appearance.thresholds;
        let colours = &config.appearance.ring_colours;
        let bands = battery_ring_bands(50.0, "Discharging", thresholds, colours, Some(80.0));
        assert_eq!(bands.len(), 2);
        assert_eq!(bands[1].start, 50.0);
        assert_eq!(bands[1].end, 80.0);
        let over = battery_ring_bands(90.0, "Discharging", thresholds, colours, Some(80.0));
        assert_eq!(over.len(), 2);
        assert_eq!(over[1].start, 80.0);
        assert_eq!(over[1].end, 90.0);
        let charging = battery_ring_bands(10.0, "Charging", thresholds, colours, None);
        assert_eq!(charging.len(), 1);
        assert_eq!(
            charging[0].colour,
            config.appearance.ring_colours.battery["charging"]
        );
        let plugged = battery_ring_bands(100.0, "Full", thresholds, colours, None);
        assert_eq!(
            plugged[0].colour,
            config.appearance.ring_colours.battery["plugged"]
        );
    }

    #[test]
    fn timeline_hides_reappears_and_expires_readout() {
        let config = DockConfig::default();
        let mut timeline = ClockTimeline::new(DialTime::fixed(12, 0, 0));
        assert_eq!(timeline.fade(), 1.0);
        timeline.advance(0.0, true, &config);
        let state = timeline.advance(150.0, true, &config);
        assert!(state.fade > 0.0 && state.fade < 1.0);
        assert_eq!(timeline.advance(300.0, true, &config).fade, 0.0);
        timeline.advance(400.0, false, &config);
        assert!(timeline.reappear_pending());
        let state = timeline.advance(400.0 + config.appearance.clock.reappear_ms, false, &config);
        assert!(state.fade >= 0.0 && state.fade < 1.0);
        assert_eq!(
            timeline
                .advance(
                    400.0 + config.appearance.clock.reappear_ms + 300.0,
                    false,
                    &config
                )
                .fade,
            1.0
        );
        timeline.show_readout(72.3, ReadoutSource::Volume, 1000.0, &config);
        assert_eq!(timeline.sample().readout.as_deref(), Some("72"));
        timeline.advance(
            1000.0 + config.appearance.clock.transient_hold_ms,
            false,
            &config,
        );
        assert!(timeline.sample().readout.is_none());
    }

    #[test]
    fn notch_cross_fade_does_not_paint_idle_under_lit_ticks() {
        let config = DockConfig::default();
        let purple = config.appearance.ring_colours.battery["plugged"];
        let orange = config.appearance.ring_colours.volume_by_type["usb"];
        let purple_bands = vec![NotchBand {
            start: 0.0,
            end: 100.0,
            colour: purple,
        }];
        let orange_bands = vec![NotchBand {
            start: 0.0,
            end: 100.0,
            colour: orange,
        }];
        let render = |layers: Vec<NotchLayer>| -> Vec<u8> {
            let (surface, cr) = Canvas::new_surface(80, 80).unwrap();
            let canvas = Canvas::new(&cr);
            canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
            let mut state = ClockState::resting(DialTime::fixed(12, 0, 0));
            state.notch = Some((
                layers.last().unwrap().value,
                layers.last().unwrap().bands.clone(),
            ));
            state.notch_layers = Some(layers);
            paint_tick_scale(&config, &canvas, 40.0, 40.0, 17.0, &state, 1.0);
            surface.flush();
            let mut bytes = Vec::new();
            surface
                .with_data(|data| bytes.extend_from_slice(data))
                .unwrap();
            bytes
        };
        let max_delta = |a: &[u8], b: &[u8]| -> u8 {
            let mut max = 0u8;
            for index in (0..a.len()).step_by(4) {
                if a[index + 3] < 200 {
                    continue;
                }
                for channel in 0..4 {
                    max = max.max(a[index + channel].abs_diff(b[index + channel]));
                }
            }
            max
        };
        let settled_purple = render(vec![NotchLayer {
            value: 100.0,
            bands: purple_bands.clone(),
            alpha: 1.0,
        }]);
        let start = render(vec![
            NotchLayer {
                value: 100.0,
                bands: purple_bands.clone(),
                alpha: 0.99,
            },
            NotchLayer {
                value: 100.0,
                bands: orange_bands.clone(),
                alpha: 0.01,
            },
        ]);
        assert!(
            max_delta(&settled_purple, &start) <= 6,
            "crossfade start paints extra idle underlay: delta {}",
            max_delta(&settled_purple, &start)
        );
        let settled_orange = render(vec![NotchLayer {
            value: 62.0,
            bands: orange_bands.clone(),
            alpha: 1.0,
        }]);
        let end = render(vec![
            NotchLayer {
                value: 100.0,
                bands: purple_bands,
                alpha: 0.01,
            },
            NotchLayer {
                value: 62.0,
                bands: orange_bands,
                alpha: 0.99,
            },
        ]);
        assert!(
            max_delta(&settled_orange, &end) <= 8,
            "crossfade end jumps to settled colour: delta {}",
            max_delta(&settled_orange, &end)
        );
    }
}
