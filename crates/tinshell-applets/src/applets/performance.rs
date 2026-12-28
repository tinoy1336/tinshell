//! Performance applet: CPU and RAM rings with temperature and profile steps.

use tinshell_draw::{OverlapRing, Paint, TextStyleWeight};

use crate::applet::{Applet, AppletIcon};
use crate::domains::power_profile::{Profile, profile_to_restore};
use crate::domains::system::gpu_colour;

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

/// GPU status colour bucket used for the temperature readout.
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

/// Performance applet state.
#[derive(Debug, Clone, PartialEq)]
pub struct PerformanceState {
    pub cpu_pct: f64,
    pub ram_pct: f64,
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
        let rings = [
            OverlapRing {
                value: state.cpu_pct,
                colour: cpu_ring_colour(state.cpu_pct, CpuThresholds::default()),
                radius_offset: 0.0,
                thickness: None,
            },
            OverlapRing {
                value: state.ram_pct,
                colour: ram_ring_colour(),
                radius_offset: 0.0,
                thickness: None,
            },
        ];
        icon.canvas.draw_overlap_rings(
            tinshell_draw::Point::new(cx, cy),
            radius,
            RING_THICKNESS,
            &rings,
            fill,
            -std::f64::consts::FRAC_PI_2,
        );
    }
    let base = state.temperature_colour.paint();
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
}
