//! Performance applet: CPU and RAM rings with temperature and profile steps.

use tinshell_draw::{OverlapRing, Paint, RingLayer, TextStyleWeight};

use crate::applet::{Applet, AppletIcon};
use crate::domains::power_profile::{Profile, profile_to_restore};
use crate::domains::system::gpu_colour;
use crate::ring_spinner::{ChaseSpinnerFrame, chase_ring_layer};

use super::{DISC_COLOUR, LABEL_SIZE, RING_THICKNESS, SHADOW};
const DEGREE_SIZE: f64 = 8.0;

/// Threshold percentages for the CPU ring colour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CpuThresholds {
    pub cpu_mid: f64,
    pub cpu_high: f64,
}

impl Default for CpuThresholds {
    fn default() -> Self {
        Self {
            cpu_mid: 50.0,
            cpu_high: 80.0,
        }
    }
}

/// GPU status colour bucket retained for applet state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemperatureColour {
    Red,
    Yellow,
    Green,
    None,
}

impl TemperatureColour {
    pub fn from_status(status: Option<&str>) -> Self {
        match gpu_colour(status) {
            "red" => TemperatureColour::Red,
            "yellow" => TemperatureColour::Yellow,
            "green" => TemperatureColour::Green,
            _ => TemperatureColour::None,
        }
    }

    pub fn paint(self) -> Paint {
        match self {
            TemperatureColour::Red => Paint::new(0.9, 0.2, 0.2, 0.9),
            TemperatureColour::Yellow => Paint::new(0.9, 0.85, 0.2, 0.9),
            TemperatureColour::Green => Paint::new(0.2, 0.9, 0.2, 0.9),
            TemperatureColour::None => Paint::new(0.95, 0.95, 0.95, 0.9),
        }
    }
}

/// RGB and alpha stops for the continuous CPU ring gradient.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CpuRingStops {
    pub low: Paint,
    pub mid: Paint,
    pub high: Paint,
}

impl Default for CpuRingStops {
    fn default() -> Self {
        Self {
            low: Paint::new(0.3, 0.8, 0.95, 1.0),
            mid: Paint::new(1.0, 0.7, 0.3, 1.0),
            high: Paint::new(1.0, 0.3, 0.3, 1.0),
        }
    }
}

fn lerp_paint(from: Paint, to: Paint, t: f64) -> Paint {
    let t = t.clamp(0.0, 1.0);
    Paint::new(
        from.r + (to.r - from.r) * t,
        from.g + (to.g - from.g) * t,
        from.b + (to.b - from.b) * t,
        from.a + (to.a - from.a) * t,
    )
}

/// Continuous CPU ring colour: low to mid over 0..cpuMid, mid to high over
/// cpuMid..cpuHigh, and high at or above cpuHigh.
pub fn cpu_ring_colour_with_stops(
    cpu_pct: f64,
    thresholds: CpuThresholds,
    stops: CpuRingStops,
) -> Paint {
    let CpuRingStops { low, mid, high } = stops;
    if !cpu_pct.is_finite() {
        return if cpu_pct > 0.0 { high } else { low };
    }
    let pct = cpu_pct.max(0.0);
    let mid_t = thresholds.cpu_mid;
    let high_t = thresholds.cpu_high;
    if mid_t.is_finite() && high_t.is_finite() && mid_t > 0.0 && high_t > mid_t {
        if pct <= 0.0 {
            return low;
        }
        if pct < mid_t {
            return lerp_paint(low, mid, pct / mid_t);
        }
        if pct < high_t {
            return lerp_paint(mid, high, (pct - mid_t) / (high_t - mid_t));
        }
        return high;
    }
    if high_t.is_finite() && high_t > 0.0 {
        if pct <= 0.0 {
            return low;
        }
        if pct >= high_t {
            return high;
        }
        return lerp_paint(low, high, pct / high_t);
    }
    if pct <= 0.0 { low } else { high }
}

/// CPU ring colour from the configured thresholds and default stops.
pub fn cpu_ring_colour(cpu_pct: f64, thresholds: CpuThresholds) -> Paint {
    cpu_ring_colour_with_stops(cpu_pct, thresholds, CpuRingStops::default())
}

/// RAM ring colour, matching the shipped green default.
pub fn ram_ring_colour() -> Paint {
    Paint::new(0.35, 0.85, 0.35, 1.0)
}

/// dGPU usage ring colour, matching the shipped violet default.
pub fn gpu_ring_colour() -> Paint {
    Paint::new(0.70, 0.45, 0.95, 1.0)
}

/// VRAM usage ring colour, matching the shipped slate-blue default.
pub fn vram_ring_colour() -> Paint {
    Paint::new(0.42, 0.56, 0.75, 1.0)
}

/// Chase spinner ring colour, matching the configured yellow default.
pub fn spinner_ring_colour() -> Paint {
    Paint::new(0.9, 0.85, 0.2, 0.9)
}

/// Thickness for the inner ring layer, matching the outer layer.
pub fn inner_ring_thickness(outer_thickness: f64) -> f64 {
    if outer_thickness.is_finite() {
        outer_thickness.max(0.0)
    } else {
        0.0
    }
}

/// Radius offset that places the inner ring layer flush inside the outer ring.
pub fn inner_ring_radius_offset(outer_thickness: f64) -> f64 {
    -inner_ring_thickness(outer_thickness)
}

/// Outer CPU and RAM ring layer for one performance icon.
pub fn performance_outer_layer(
    outer_thickness: f64,
    cpu: OverlapRing,
    ram: OverlapRing,
) -> RingLayer {
    RingLayer {
        rings: vec![cpu, ram],
        radius_offset: 0.0,
        thickness: Some(outer_thickness),
    }
}

/// Inner ring layer for the dGPU/VRAM pair or the chase spinner.
pub fn performance_inner_layer(outer_thickness: f64, rings: Vec<OverlapRing>) -> RingLayer {
    RingLayer {
        rings,
        radius_offset: inner_ring_radius_offset(outer_thickness),
        thickness: Some(inner_ring_thickness(outer_thickness)),
    }
}

/// Build the two performance ring layers: CPU and RAM outside, optional dGPU
/// usage and VRAM inside.
pub fn performance_ring_layers(
    outer_thickness: f64,
    cpu: OverlapRing,
    ram: OverlapRing,
    gpu: Option<OverlapRing>,
    vram: Option<OverlapRing>,
) -> [RingLayer; 2] {
    let mut inner = Vec::new();
    if let Some(ring) = gpu {
        inner.push(ring);
    }
    if let Some(ring) = vram {
        inner.push(ring);
    }
    [
        performance_outer_layer(outer_thickness, cpu, ram),
        performance_inner_layer(outer_thickness, inner),
    ]
}

/// Inner chase-spinner ring layer in the same slot as dGPU/VRAM.
pub fn performance_spinner_layer(
    outer_thickness: f64,
    frame: ChaseSpinnerFrame,
    colour: Paint,
) -> RingLayer {
    chase_ring_layer(
        frame,
        colour,
        inner_ring_radius_offset(outer_thickness),
        inner_ring_thickness(outer_thickness),
    )
}

/// Panel step for a profile: zero is Auto.
pub fn profile_to_step(profile: Profile) -> usize {
    match profile {
        Profile::PowerSaver => 1,
        Profile::Balanced => 2,
        Profile::Performance => 3,
        Profile::Unknown => 2,
    }
}

/// Profile selected by a panel step.
pub fn step_to_profile(step: usize) -> Profile {
    match step {
        1 => Profile::PowerSaver,
        2 => Profile::Balanced,
        3 => Profile::Performance,
        _ => Profile::Balanced,
    }
}

/// Profile auto mode applies for the current AC state.
pub fn auto_target_profile(ac_online: bool) -> Profile {
    if ac_online {
        Profile::Balanced
    } else {
        Profile::PowerSaver
    }
}

/// Profile restored at mount when the daemon reports `current`.
pub fn restored_profile(current: Profile, stored: Option<Profile>) -> Option<Profile> {
    profile_to_restore(current, stored)
}

/// Step labels in panel order.
pub const STEP_LABELS: [&str; 4] = ["Auto", "Powersave", "Balanced", "Performance"];

/// Step glyphs in panel order, using the shipped icon defaults.
pub const STEP_GLYPHS: [&str; 4] = ["\u{f1e6}", "\u{f06c}", "\u{eeb2}", "\u{f135}"];

/// Step colours in panel order, using the shipped appearance defaults.
pub fn step_colour(step: usize) -> Paint {
    match step {
        0 => Paint::new(0.3, 0.6, 0.95, 0.9),
        1 => Paint::new(0.2, 0.8, 0.2, 0.9),
        2 => Paint::new(0.92, 0.92, 0.92, 0.8),
        3 => Paint::new(0.85, 0.25, 0.25, 0.8),
        _ => Paint::new(0.92, 0.92, 0.92, 0.8),
    }
}

/// Temperature digits shown inside the ring.
pub fn temperature_reading(cpu_temp: Option<f64>) -> String {
    match cpu_temp {
        Some(value) if value.is_finite() => format!("{}", value.round() as i64),
        _ => "--".to_string(),
    }
}

/// Temperature readout with the degree glyph.
pub fn temperature_label(cpu_temp: Option<f64>) -> String {
    format!("{}°", temperature_reading(cpu_temp))
}

/// Degree Celsius thresholds for the temperature readout gradient.
pub const TEMPERATURE_NEUTRAL_C: f64 = 45.0;
pub const TEMPERATURE_WARM_C: f64 = 60.0;
pub const TEMPERATURE_ORANGE_C: f64 = 75.0;
pub const TEMPERATURE_HOT_C: f64 = 88.0;

/// RGB stops for the continuous temperature readout colour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TemperatureTextStops {
    pub neutral: Paint,
    pub warm: Paint,
    pub orange: Paint,
    pub hot: Paint,
}

impl Default for TemperatureTextStops {
    fn default() -> Self {
        Self {
            neutral: Paint::new(0.90, 0.90, 0.90, 1.0),
            warm: Paint::new(1.0, 0.82, 0.40, 1.0),
            orange: Paint::new(1.0, 0.624, 0.263, 1.0),
            hot: Paint::new(1.0, 0.30, 0.30, 1.0),
        }
    }
}

/// Continuous temperature readout colour: neutral at or below 45 °C, warm gold
/// at 60 °C, orange at 75 °C and red at or above 88 °C. Missing values stay
/// neutral.
pub fn temperature_text_colour_with_stops(
    cpu_temp: Option<f64>,
    stops: TemperatureTextStops,
) -> Paint {
    let TemperatureTextStops {
        neutral,
        warm,
        orange,
        hot,
    } = stops;
    let Some(temp) = cpu_temp.filter(|value| value.is_finite()) else {
        return neutral;
    };
    if temp <= TEMPERATURE_NEUTRAL_C {
        return neutral;
    }
    if temp < TEMPERATURE_WARM_C {
        return lerp_paint(
            neutral,
            warm,
            (temp - TEMPERATURE_NEUTRAL_C) / (TEMPERATURE_WARM_C - TEMPERATURE_NEUTRAL_C),
        );
    }
    if temp < TEMPERATURE_ORANGE_C {
        return lerp_paint(
            warm,
            orange,
            (temp - TEMPERATURE_WARM_C) / (TEMPERATURE_ORANGE_C - TEMPERATURE_WARM_C),
        );
    }
    if temp < TEMPERATURE_HOT_C {
        return lerp_paint(
            orange,
            hot,
            (temp - TEMPERATURE_ORANGE_C) / (TEMPERATURE_HOT_C - TEMPERATURE_ORANGE_C),
        );
    }
    hot
}

/// Temperature readout colour using the shipped stops.
pub fn temperature_text_colour(cpu_temp: Option<f64>) -> Paint {
    temperature_text_colour_with_stops(cpu_temp, TemperatureTextStops::default())
}

/// Performance applet state.
#[derive(Debug, Clone, PartialEq)]
pub struct PerformanceState {
    pub cpu_pct: f64,
    pub ram_pct: f64,
    pub gpu_usage: Option<f64>,
    pub vram_usage: Option<f64>,
    pub gpu_spinner: Option<ChaseSpinnerFrame>,
    pub cpu_temp: Option<f64>,
    pub temperature_colour: TemperatureColour,
    pub profile: Profile,
    pub auto_mode: bool,
    pub step: usize,
    pub uptime_secs: f64,
}

impl Default for PerformanceState {
    fn default() -> Self {
        Self {
            cpu_pct: 0.0,
            ram_pct: 0.0,
            gpu_usage: None,
            vram_usage: None,
            gpu_spinner: None,
            cpu_temp: None,
            temperature_colour: TemperatureColour::None,
            profile: Profile::Balanced,
            auto_mode: false,
            step: 2,
            uptime_secs: 0.0,
        }
    }
}

impl PerformanceState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_cpu(&mut self, cpu_pct: f64) {
        self.cpu_pct = cpu_pct;
    }

    pub fn set_ram(&mut self, ram_pct: f64) {
        self.ram_pct = ram_pct;
    }

    pub fn set_gpu_usage(&mut self, usage: Option<f64>) {
        self.gpu_usage = usage
            .filter(|value| value.is_finite())
            .map(|value| value.clamp(0.0, 100.0));
    }

    pub fn set_vram_usage(&mut self, usage: Option<f64>) {
        self.vram_usage = usage
            .filter(|value| value.is_finite())
            .map(|value| value.clamp(0.0, 100.0));
    }

    pub fn set_gpu_spinner(&mut self, frame: Option<ChaseSpinnerFrame>) {
        self.gpu_spinner = frame;
    }

    pub fn set_temperature(&mut self, cpu_temp: Option<f64>) {
        self.cpu_temp = cpu_temp;
    }

    pub fn set_gpu_status(&mut self, status: Option<&str>) {
        self.temperature_colour = TemperatureColour::from_status(status);
    }

    /// Apply one daemon profile read. Returns a restore write when the stored pick differs.
    pub fn apply_profile_read(
        &mut self,
        current: Profile,
        stored: Option<Profile>,
    ) -> Option<Profile> {
        if current != Profile::Unknown {
            self.profile = current;
        }
        if self.auto_mode {
            return None;
        }
        let restore = profile_to_restore(current, stored)?;
        self.profile = restore;
        self.step = profile_to_step(restore);
        Some(restore)
    }

    /// Select one panel step. Returns the profile to write for the selection.
    pub fn select_step(&mut self, step: usize, ac_online: bool) -> Option<Profile> {
        if step == 0 {
            self.auto_mode = true;
            self.step = 0;
            return Some(auto_target_profile(ac_online));
        }
        self.auto_mode = false;
        self.step = step;
        let profile = step_to_profile(step);
        self.profile = profile;
        Some(profile)
    }

    /// Profile auto mode should apply on a poll tick when it differs from the daemon reading.
    pub fn auto_poll_target(&self, current: Profile, ac_online: bool) -> Option<Profile> {
        if !self.auto_mode || current == Profile::Unknown {
            return None;
        }
        let target = auto_target_profile(ac_online);
        (target != current).then_some(target)
    }
}

/// Draw one performance icon from its state.
pub fn draw_performance_icon(icon: &AppletIcon<'_>, state: &PerformanceState, ring_fill: f64) {
    let fill = tinshell_draw::clamp01(ring_fill);
    let (cx, cy) = icon.center;
    let diameter = icon.size;
    icon.canvas.fill_circle(cx, cy, diameter / 2.0, DISC_COLOUR);
    if fill > 0.001 {
        let radius = (diameter - RING_THICKNESS) / 2.0;
        let centre = tinshell_draw::Point::new(cx, cy);
        let base_angle = -std::f64::consts::FRAC_PI_2;
        let cpu = OverlapRing {
            value: state.cpu_pct,
            colour: cpu_ring_colour(state.cpu_pct, CpuThresholds::default()),
            radius_offset: 0.0,
            thickness: None,
        };
        let ram = OverlapRing {
            value: state.ram_pct,
            colour: ram_ring_colour(),
            radius_offset: 0.0,
            thickness: None,
        };
        let outer = performance_outer_layer(RING_THICKNESS, cpu, ram);
        icon.canvas
            .draw_ring_layers(centre, radius, RING_THICKNESS, &[outer], fill, base_angle);
        if let Some(frame) = state.gpu_spinner {
            let inner = performance_spinner_layer(RING_THICKNESS, frame, spinner_ring_colour());
            icon.canvas.draw_ring_layers(
                centre,
                radius,
                RING_THICKNESS,
                &[inner],
                fill,
                frame.base_angle,
            );
        } else {
            let mut inner = Vec::new();
            if let Some(usage) = state.gpu_usage {
                inner.push(OverlapRing {
                    value: usage,
                    colour: gpu_ring_colour(),
                    radius_offset: 0.0,
                    thickness: None,
                });
            }
            if let Some(usage) = state.vram_usage {
                inner.push(OverlapRing {
                    value: usage,
                    colour: vram_ring_colour(),
                    radius_offset: 0.0,
                    thickness: None,
                });
            }
            if !inner.is_empty() {
                let layer = performance_inner_layer(RING_THICKNESS, inner);
                icon.canvas.draw_ring_layers(
                    centre,
                    radius,
                    RING_THICKNESS,
                    &[layer],
                    fill,
                    base_angle,
                );
            }
        }
    }
    let base = temperature_text_colour(state.cpu_temp);
    let colour = base.with_alpha(base.a * fill);
    if colour.a >= 0.001 {
        let reading = temperature_reading(state.cpu_temp);
        let family = &icon.style.font_family;
        let shadow = SHADOW.with_alpha(colour.a * SHADOW.a);
        let _ = icon.canvas.draw_glyph(
            cx - 1.0,
            cy,
            &reading,
            &tinshell_draw::GlyphStyle {
                family,
                size_px: LABEL_SIZE,
                colour,
                weight: TextStyleWeight::Normal,
                shadow: Some((shadow, 1.0)),
            },
        );
        let _ = icon.canvas.draw_glyph(
            cx + 5.0,
            cy - 3.0,
            "°",
            &tinshell_draw::GlyphStyle {
                family,
                size_px: DEGREE_SIZE,
                colour,
                weight: TextStyleWeight::Normal,
                shadow: Some((shadow, 1.0)),
            },
        );
    }
}

pub struct PerformanceApplet {
    state: PerformanceState,
}

impl PerformanceApplet {
    pub fn new() -> Self {
        Self {
            state: PerformanceState::new(),
        }
    }

    pub fn with_state(state: PerformanceState) -> Self {
        Self { state }
    }

    pub fn state(&self) -> &PerformanceState {
        &self.state
    }

    pub fn state_mut(&mut self) -> &mut PerformanceState {
        &mut self.state
    }

    pub fn set_state(&mut self, state: PerformanceState) {
        self.state = state;
    }

    pub fn draw(&self, icon: &AppletIcon<'_>, ring_fill: f64) {
        draw_performance_icon(icon, &self.state, ring_fill);
    }
}

impl Default for PerformanceApplet {
    fn default() -> Self {
        Self::new()
    }
}

impl Applet for PerformanceApplet {
    fn key(&self) -> &'static str {
        "performance"
    }

    fn draw_icon(&self, icon: &AppletIcon<'_>) {
        draw_performance_icon(icon, &self.state, 1.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_ui::{HeadlessSurface, RenderTarget, UiStyle};

    fn render(applet: &PerformanceApplet) -> Vec<u8> {
        let style = UiStyle::builtin();
        HeadlessSurface::render_png(RenderTarget::new(34.0, 34.0, 2.0), |canvas| {
            let icon = AppletIcon {
                canvas,
                style: &style,
                center: (17.0, 17.0),
                size: 34.0,
                colour: Paint::new(0.94, 0.94, 0.94, 0.92),
                glyph: Some("\u{f1e6}"),
            };
            applet.draw_icon(&icon);
        })
        .unwrap()
    }

    fn assert_paint(actual: Paint, expected: Paint) {
        for (label, actual, expected) in [
            ("r", actual.r, expected.r),
            ("g", actual.g, expected.g),
            ("b", actual.b, expected.b),
            ("a", actual.a, expected.a),
        ] {
            assert!(
                (actual - expected).abs() < 1e-12,
                "{label}: {actual} != {expected}"
            );
        }
    }

    #[test]
    fn cpu_ring_colour_interpolates_between_thresholds() {
        let thresholds = CpuThresholds::default();
        assert_paint(
            cpu_ring_colour(0.0, thresholds),
            Paint::new(0.3, 0.8, 0.95, 1.0),
        );
        assert_paint(
            cpu_ring_colour(25.0, thresholds),
            Paint::new(0.65, 0.75, 0.625, 1.0),
        );
        assert_paint(
            cpu_ring_colour(50.0, thresholds),
            Paint::new(1.0, 0.7, 0.3, 1.0),
        );
        assert_paint(
            cpu_ring_colour(65.0, thresholds),
            Paint::new(1.0, 0.5, 0.3, 1.0),
        );
        assert_paint(
            cpu_ring_colour(80.0, thresholds),
            Paint::new(1.0, 0.3, 0.3, 1.0),
        );
        assert_eq!(
            cpu_ring_colour(95.0, thresholds),
            cpu_ring_colour(80.0, thresholds)
        );
    }

    #[test]
    fn cpu_ring_colour_guards_degenerate_thresholds() {
        let equal = CpuThresholds {
            cpu_mid: 50.0,
            cpu_high: 50.0,
        };
        assert_paint(
            cpu_ring_colour(25.0, equal),
            Paint::new(0.65, 0.55, 0.625, 1.0),
        );
        let inverted = CpuThresholds {
            cpu_mid: 80.0,
            cpu_high: 50.0,
        };
        assert_paint(
            cpu_ring_colour(25.0, inverted),
            cpu_ring_colour(25.0, equal),
        );
        let zero_mid = CpuThresholds {
            cpu_mid: 0.0,
            cpu_high: 80.0,
        };
        assert_paint(
            cpu_ring_colour(0.0, zero_mid),
            Paint::new(0.3, 0.8, 0.95, 1.0),
        );
        assert!(cpu_ring_colour(40.0, zero_mid).r.is_finite());
        let zero_all = CpuThresholds {
            cpu_mid: 0.0,
            cpu_high: 0.0,
        };
        assert_eq!(
            cpu_ring_colour(0.0, zero_all),
            cpu_ring_colour(-10.0, zero_all)
        );
        assert_paint(
            cpu_ring_colour(10.0, zero_all),
            Paint::new(1.0, 0.3, 0.3, 1.0),
        );
        let thresholds = CpuThresholds::default();
        assert_eq!(
            cpu_ring_colour(f64::NAN, thresholds),
            cpu_ring_colour(0.0, thresholds)
        );
        assert_eq!(
            cpu_ring_colour(f64::INFINITY, thresholds),
            cpu_ring_colour(80.0, thresholds)
        );
        assert_eq!(
            cpu_ring_colour(f64::NEG_INFINITY, thresholds),
            cpu_ring_colour(0.0, thresholds)
        );
    }

    #[test]
    fn cpu_ring_colour_interpolates_custom_stops_alpha() {
        let stops = CpuRingStops {
            low: Paint::new(0.0, 0.0, 0.0, 0.2),
            mid: Paint::new(1.0, 0.0, 0.0, 0.6),
            high: Paint::new(1.0, 1.0, 0.0, 1.0),
        };
        assert_paint(
            cpu_ring_colour_with_stops(25.0, CpuThresholds::default(), stops),
            Paint::new(0.5, 0.0, 0.0, 0.4),
        );
        assert_paint(
            cpu_ring_colour_with_stops(65.0, CpuThresholds::default(), stops),
            Paint::new(1.0, 0.5, 0.0, 0.8),
        );
    }

    #[test]
    fn ram_ring_colour_keeps_shipped_green_default() {
        assert_eq!(ram_ring_colour(), Paint::new(0.35, 0.85, 0.35, 1.0));
    }

    #[test]
    fn gpu_and_vram_ring_colours_are_distinct_from_existing_rings() {
        let gpu = gpu_ring_colour();
        let vram = vram_ring_colour();
        assert_eq!(gpu, Paint::new(0.70, 0.45, 0.95, 1.0));
        assert_eq!(vram, Paint::new(0.42, 0.56, 0.75, 1.0));
        for existing in [
            CpuRingStops::default().low,
            CpuRingStops::default().mid,
            CpuRingStops::default().high,
            ram_ring_colour(),
            Paint::new(0.96, 0.55, 0.75, 1.0),
        ] {
            assert_ne!(gpu, existing);
            assert_ne!(vram, existing);
        }
        assert_ne!(gpu, vram);
    }

    #[test]
    fn performance_ring_layers_place_inner_rings_flush_with_outer() {
        assert!((inner_ring_thickness(2.5) - 2.5).abs() < 1e-12);
        assert!((inner_ring_radius_offset(2.5) + 2.5).abs() < 1e-12);
        assert!((inner_ring_thickness(4.0) - 4.0).abs() < 1e-12);
        assert!((inner_ring_radius_offset(4.0) + 4.0).abs() < 1e-12);
        let cpu = OverlapRing {
            value: 40.0,
            colour: cpu_ring_colour(40.0, CpuThresholds::default()),
            radius_offset: 0.0,
            thickness: None,
        };
        let ram = OverlapRing {
            value: 50.0,
            colour: ram_ring_colour(),
            radius_offset: 0.0,
            thickness: None,
        };
        let gpu = OverlapRing {
            value: 30.0,
            colour: gpu_ring_colour(),
            radius_offset: 0.0,
            thickness: None,
        };
        let vram = OverlapRing {
            value: 60.0,
            colour: vram_ring_colour(),
            radius_offset: 0.0,
            thickness: None,
        };
        let layers = performance_ring_layers(2.5, cpu, ram, Some(gpu), Some(vram));
        assert_eq!(layers.len(), 2);
        assert_eq!(layers[0].rings.len(), 2);
        assert_eq!(layers[0].radius_offset, 0.0);
        assert_eq!(layers[1].rings.len(), 2);
        assert!(layers[1].radius_offset < 0.0);
        assert_eq!(layers[1].thickness, layers[0].thickness);
        let groups = tinshell_draw::ring_layer_groups(&layers, 15.75, 2.5);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].radius, 15.75);
        assert!(groups[1].radius < groups[0].radius);
        assert!(groups[1].radius - groups[1].thickness / 2.0 > 0.0);
        assert_eq!(groups[1].thickness, groups[0].thickness);
        let outer_inner_edge = groups[0].radius - groups[0].thickness / 2.0;
        let inner_outer_edge = groups[1].radius + groups[1].thickness / 2.0;
        assert!(
            (outer_inner_edge - inner_outer_edge).abs() < 1e-12,
            "inner ring must sit flush against outer: {outer_inner_edge} vs {inner_outer_edge}"
        );

        let without_gpu = performance_ring_layers(2.5, cpu, ram, None, None);
        assert!(without_gpu[1].rings.is_empty());
        assert!(tinshell_draw::ring_layer_groups(&without_gpu, 15.75, 2.5).len() == 1);
    }

    #[test]
    fn temperature_reading_formats_missing_and_rounded_values() {
        assert_eq!(temperature_reading(None), "--");
        assert_eq!(temperature_reading(Some(f64::NAN)), "--");
        assert_eq!(temperature_reading(Some(42.4)), "42");
        assert_eq!(temperature_reading(Some(42.6)), "43");
        assert_eq!(temperature_label(Some(42.0)), "42°");
        assert_eq!(temperature_label(None), "--°");
    }

    #[test]
    fn profile_step_mapping_and_auto_targets() {
        assert_eq!(profile_to_step(Profile::PowerSaver), 1);
        assert_eq!(profile_to_step(Profile::Balanced), 2);
        assert_eq!(profile_to_step(Profile::Performance), 3);
        assert_eq!(profile_to_step(Profile::Unknown), 2);
        assert_eq!(step_to_profile(1), Profile::PowerSaver);
        assert_eq!(step_to_profile(2), Profile::Balanced);
        assert_eq!(step_to_profile(3), Profile::Performance);
        assert_eq!(step_to_profile(99), Profile::Balanced);
        assert_eq!(auto_target_profile(true), Profile::Balanced);
        assert_eq!(auto_target_profile(false), Profile::PowerSaver);
        assert_eq!(STEP_LABELS[0], "Auto");
        assert_eq!(STEP_LABELS[3], "Performance");
    }

    #[test]
    fn state_applies_daemon_reads_restore_and_step_selection() {
        let mut state = PerformanceState::new();
        assert_eq!(
            state.apply_profile_read(Profile::Performance, Some(Profile::PowerSaver)),
            Some(Profile::PowerSaver)
        );
        assert_eq!(state.profile, Profile::PowerSaver);
        assert_eq!(state.step, 1);

        let mut untouched = PerformanceState::new();
        assert_eq!(
            untouched.apply_profile_read(Profile::Unknown, Some(Profile::Performance)),
            None
        );
        assert_eq!(untouched.profile, Profile::Balanced);

        assert_eq!(state.select_step(3, true), Some(Profile::Performance));
        assert!(!state.auto_mode);
        assert_eq!(state.select_step(0, false), Some(Profile::PowerSaver));
        assert!(state.auto_mode);
        assert_eq!(
            state.auto_poll_target(Profile::Balanced, false),
            Some(Profile::PowerSaver)
        );
        assert_eq!(state.auto_poll_target(Profile::PowerSaver, false), None);
        assert_eq!(state.auto_poll_target(Profile::Balanced, true), None);
        assert_eq!(state.auto_poll_target(Profile::Unknown, false), None);
    }

    #[test]
    fn temperature_colour_maps_gpu_status() {
        assert_eq!(
            TemperatureColour::from_status(Some("active")),
            TemperatureColour::Red
        );
        assert_eq!(
            TemperatureColour::from_status(Some("suspended")),
            TemperatureColour::Green
        );
        assert_eq!(
            TemperatureColour::from_status(Some("idle")),
            TemperatureColour::Yellow
        );
        assert_eq!(
            TemperatureColour::from_status(None),
            TemperatureColour::None
        );
    }

    #[test]
    fn temperature_readout_ignores_gpu_status() {
        let render_status = |status: Option<&str>| {
            let mut applet = PerformanceApplet::new();
            let mut state = applet.state().clone();
            state.set_cpu(45.0);
            state.set_ram(30.0);
            state.set_temperature(Some(58.0));
            state.set_gpu_status(status);
            applet.set_state(state);
            render(&applet)
        };
        let baseline = render_status(None);
        for status in [
            Some("active"),
            Some("suspended"),
            Some("idle"),
            Some("resuming"),
            Some("suspending"),
        ] {
            assert_eq!(
                render_status(status),
                baseline,
                "gpu status {status:?} must not tint the temperature readout"
            );
        }
    }

    #[test]
    fn temperature_text_colour_follows_continuous_stops() {
        let neutral = Paint::new(0.90, 0.90, 0.90, 1.0);
        let warm = Paint::new(1.0, 0.82, 0.40, 1.0);
        let orange = Paint::new(1.0, 0.624, 0.263, 1.0);
        let hot = Paint::new(1.0, 0.30, 0.30, 1.0);

        assert_paint(temperature_text_colour(Some(45.0)), neutral);
        assert_paint(temperature_text_colour(Some(30.0)), neutral);
        assert_paint(temperature_text_colour(Some(60.0)), warm);
        assert_paint(temperature_text_colour(Some(75.0)), orange);
        assert_paint(temperature_text_colour(Some(88.0)), hot);
        assert_paint(temperature_text_colour(Some(110.0)), hot);

        assert_paint(
            temperature_text_colour(Some(52.5)),
            Paint::new(0.95, 0.86, 0.65, 1.0),
        );
        assert_paint(
            temperature_text_colour(Some(67.5)),
            Paint::new(1.0, 0.722, 0.3315, 1.0),
        );
        assert_paint(
            temperature_text_colour(Some(81.5)),
            Paint::new(1.0, 0.462, 0.2815, 1.0),
        );

        assert_paint(temperature_text_colour(None), neutral);
        assert_paint(temperature_text_colour(Some(f64::NAN)), neutral);
        assert_paint(temperature_text_colour(Some(f64::INFINITY)), neutral);
    }

    #[test]
    fn spinner_ring_uses_the_configured_yellow_default() {
        assert_paint(spinner_ring_colour(), TemperatureColour::Yellow.paint());
        assert_paint(spinner_ring_colour(), Paint::new(0.9, 0.85, 0.2, 0.9));
    }

    #[test]
    fn render_is_deterministic_and_state_visible() {
        let mut cold = PerformanceApplet::new();
        let first = render(&cold);
        let second = render(&cold);
        assert_eq!(first, second);
        assert!(first.starts_with(&[0x89, b'P', b'N', b'G']));

        let mut state = cold.state_mut().clone();
        state.set_cpu(90.0);
        state.set_ram(40.0);
        state.set_temperature(Some(71.0));
        state.set_gpu_status(Some("active"));
        cold.set_state(state);
        let warm = render(&cold);
        assert_ne!(first, warm);
    }

    #[test]
    fn unavailable_gpu_rings_are_omitted_and_available_rings_change_the_render() {
        let mut base = PerformanceApplet::new();
        let baseline = render(&base);
        let mut absent = base.state().clone();
        absent.set_gpu_usage(None);
        absent.set_vram_usage(None);
        base.set_state(absent);
        assert_eq!(render(&base), baseline);

        let mut state = base.state().clone();
        state.set_gpu_usage(Some(55.0));
        base.set_state(state);
        let gpu_only = render(&base);
        assert_ne!(gpu_only, baseline);

        let mut state = base.state().clone();
        state.set_vram_usage(Some(70.0));
        base.set_state(state);
        let both = render(&base);
        assert_ne!(both, gpu_only);

        let mut clamped = PerformanceState::new();
        clamped.set_gpu_usage(Some(f64::NAN));
        clamped.set_vram_usage(Some(140.0));
        assert_eq!(clamped.gpu_usage, None);
        assert_eq!(clamped.vram_usage, Some(100.0));
    }

    #[test]
    fn spinner_frame_replaces_usage_rings_in_standalone_render() {
        use crate::ring_spinner::{CHASE_BASE_ANGLE, ChasePhase, ChaseSpinnerFrame};
        let mut applet = PerformanceApplet::new();
        let mut state = applet.state().clone();
        state.set_gpu_usage(Some(60.0));
        state.set_vram_usage(Some(50.0));
        applet.set_state(state);
        let usage = render(&applet);

        let mut state = applet.state().clone();
        let frame = ChaseSpinnerFrame {
            value: 50.0,
            base_angle: CHASE_BASE_ANGLE,
            phase: ChasePhase::Filling,
        };
        state.set_gpu_spinner(Some(frame));
        applet.set_state(state);
        let spinner = render(&applet);
        assert_ne!(spinner, usage, "spinner changes the inner slot");

        let mut state = applet.state().clone();
        state.set_gpu_usage(None);
        state.set_vram_usage(None);
        applet.set_state(state);
        let spinner_only = render(&applet);
        assert_eq!(
            spinner, spinner_only,
            "spinner hides the usage rings while active"
        );
    }
}
