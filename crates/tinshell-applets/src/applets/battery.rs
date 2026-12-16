//! Battery applet: charge ring, wattage readout and charge-threshold slider.

use tinshell_draw::{Paint, RingSpec, TextStyleWeight};

use crate::applet::{Applet, AppletIcon};
use crate::domains::battery::{battery_ac_state, battery_colour, parse_js_int};
use crate::domains::tlp::tlp_profile_colour;

pub const THRESHOLD_SYSFS_PATH: &str = "/sys/class/power_supply/BAT0/charge_control_end_threshold";
pub const LOW_WARNING_KEY: &str = "lowBatteryWarned";
pub const PLUGGED_SINCE_KEY: &str = "pluggedSince";
pub const THRESHOLD_STEP: f64 = 5.0;

const RING_THICKNESS: f64 = 2.5;
const DISC_COLOUR: Paint = Paint::new(0.04, 0.05, 0.07, 0.10);
const LABEL_SIZE: f64 = 11.0;
const GLYPH_SIZE: f64 = 15.0;
const SHADOW: Paint = Paint::new(0.0, 0.0, 0.0, 0.44);
const PCT_TEXT: Paint = Paint::new(1.0, 1.0, 1.0, 1.0);
const BATTERY_IDLE_GLYPH: &str = "\u{f0e7}";

/// Battery percentage thresholds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BatteryThresholds {
    pub battery_low: f64,
    pub battery_warn: f64,
    pub battery_notify_pct: f64,
}

impl Default for BatteryThresholds {
    fn default() -> Self {
        Self {
            battery_low: 15.0,
            battery_warn: 30.0,
            battery_notify_pct: 10.0,
        }
    }
}

/// Ring colour entries used by the battery policy.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BatteryRingColours {
    pub charging: Paint,
    pub plugged: Option<Paint>,
    pub ok: Paint,
    pub warn: Paint,
    pub low: Paint,
    pub cap: Option<Paint>,
}

impl Default for BatteryRingColours {
    fn default() -> Self {
        Self {
            charging: Paint::new(0.3, 0.6, 0.95, 0.9),
            plugged: Some(Paint::new(0.6, 0.35, 0.95, 0.9)),
            ok: Paint::new(0.2, 0.8, 0.2, 0.9),
            warn: Paint::new(0.9, 0.9, 0.2, 0.9),
            low: Paint::new(0.9, 0.2, 0.2, 0.9),
            cap: Some(Paint::new(0.28, 0.28, 0.28, 0.85)),
        }
    }
}

/// One reading from the battery domain.
#[derive(Debug, Clone, PartialEq)]
pub struct BatteryReading {
    pub percentage: f64,
    pub wattage: Option<f64>,
    pub status: String,
}

impl BatteryReading {
    pub fn level(percentage: f64, status: &str) -> Self {
        Self {
            percentage,
            wattage: None,
            status: status.to_string(),
        }
    }
}

impl Default for BatteryReading {
    fn default() -> Self {
        Self {
            percentage: 100.0,
            wattage: None,
            status: "Unknown".to_string(),
        }
    }
}

/// Kind of ring band a battery reading paints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryBandKind {
    Level,
    Cap,
    Overcharge,
}

/// One coloured span of the battery scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BatteryBand {
    pub start: f64,
    pub end: f64,
    pub colour: Paint,
    pub kind: BatteryBandKind,
}

/// Clamp a percentage to the pack range.
pub fn clamp_pct(value: f64) -> f64 {
    if value.is_finite() {
        value.clamp(0.0, 100.0)
    } else {
        0.0
    }
}

/// Colour for one battery reading.
pub fn battery_ring_colour(
    reading: &BatteryReading,
    thresholds: BatteryThresholds,
    colours: BatteryRingColours,
) -> Paint {
    let ac = battery_ac_state(&reading.status);
    if ac == Some("charging") {
        return colours.charging;
    }
    let pct = clamp_pct(reading.percentage);
    let level = battery_colour(
        pct,
        Some(thresholds.battery_low),
        Some(thresholds.battery_warn),
    );
    let level_colour = match level {
        "yellow" => colours.warn,
        "red" => colours.low,
        _ => colours.ok,
    };
    if ac == Some("plugged") {
        return colours.plugged.unwrap_or(level_colour);
    }
    level_colour
}

/// Ring spans split at the machine charge limit.
pub fn battery_ring_bands(
    reading: &BatteryReading,
    thresholds: BatteryThresholds,
    colours: BatteryRingColours,
    cap: Option<f64>,
) -> Vec<BatteryBand> {
    let pct = clamp_pct(reading.percentage);
    let level_band = |end: f64| {
        let colour = battery_ring_colour(
            &BatteryReading {
                percentage: end,
                wattage: None,
                status: reading.status.clone(),
            },
            thresholds,
            colours,
        );
        BatteryBand {
            start: 0.0,
            end,
            colour,
            kind: BatteryBandKind::Level,
        }
    };
    let Some(cap) = cap else {
        return vec![level_band(pct)];
    };
    let cap_pct = clamp_pct(cap);
    if cap_pct > pct {
        let mut bands = vec![level_band(pct)];
        if let Some(cap_colour) = colours.cap {
            bands.push(BatteryBand {
                start: pct,
                end: cap_pct,
                colour: cap_colour,
                kind: BatteryBandKind::Cap,
            });
        }
        return bands;
    }
    if pct > cap_pct {
        return vec![
            level_band(cap_pct),
            BatteryBand {
                start: cap_pct,
                end: pct,
                colour: colours.charging,
                kind: BatteryBandKind::Overcharge,
            },
        ];
    }
    vec![level_band(pct)]
}

/// Configured charge cap, or none when no number was stored.
pub fn configured_charge_cap(value: Option<f64>) -> Option<f64> {
    value.filter(|number| number.is_finite()).map(clamp_pct)
}

/// Elapsed-time text with the unit ladder `s`, `m`, `h`, `d`.
pub fn format_elapsed(seconds: f64) -> String {
    let s = if seconds.is_finite() {
        seconds.max(0.0).round()
    } else {
        0.0
    };
    if s < 60.0 {
        return format!("{}s", s as i64);
    }
    let m = (s / 60.0).round();
    if m < 60.0 {
        return format!("{}m", m as i64);
    }
    let h = (s / 3600.0).round();
    if h < 100.0 {
        return format!("{}h", h as i64);
    }
    let d = (s / 86400.0).round();
    format!("{}d", d as i64)
}

/// Fully-charged counter with a durable start stamp.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChargeCounter {
    resume_at: Option<i64>,
    since: Option<i64>,
}

impl ChargeCounter {
    pub fn new(stored: i64) -> Self {
        Self {
            resume_at: (stored > 0).then_some(stored),
            since: None,
        }
    }

    /// Feed the plugged-and-idle state. Writes the stamp when the state changes.
    pub fn observe(&mut self, plugged_idle: bool, now: i64, write: &mut impl FnMut(i64)) -> bool {
        if plugged_idle {
            if self.since.is_some() {
                return false;
            }
            let start = self.resume_at.take().unwrap_or(now);
            self.since = Some(start);
            write(start);
            return true;
        }
        if self.since.is_none() {
            return false;
        }
        self.since = None;
        write(0);
        true
    }

    pub fn text(&self, now: i64) -> String {
        match self.since {
            Some(since) => format_elapsed((now - since) as f64),
            None => String::new(),
        }
    }

    pub fn active(&self) -> bool {
        self.since.is_some()
    }
}

/// Decision for one low-battery reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LowWarningAction {
    Warn,
    Rearm,
    Idle,
}

impl LowWarningAction {
    pub fn as_str(self) -> &'static str {
        match self {
            LowWarningAction::Warn => "warn",
            LowWarningAction::Rearm => "rearm",
            LowWarningAction::Idle => "idle",
        }
    }
}

/// Crossing rule for the low-battery warning.
pub fn low_warning_step(
    reading: &BatteryReading,
    threshold: f64,
    warned: bool,
) -> LowWarningAction {
    let threshold = if threshold.is_finite() {
        threshold
    } else {
        f64::NEG_INFINITY
    };
    if reading.percentage > threshold {
        return if warned {
            LowWarningAction::Rearm
        } else {
            LowWarningAction::Idle
        };
    }
    if battery_ac_state(&reading.status) == Some("charging") {
        return LowWarningAction::Idle;
    }
    if warned {
        LowWarningAction::Idle
    } else {
        LowWarningAction::Warn
    }
}

/// Low-battery latch with an in-process mirror of the durable flag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LowWarningLatch {
    sent: bool,
}

impl LowWarningLatch {
    pub fn new(warned: bool) -> Self {
        Self { sent: warned }
    }

    pub fn is_warned(&self, external: impl Fn() -> bool) -> bool {
        self.sent || external()
    }

    pub fn handle(
        &mut self,
        reading: &BatteryReading,
        threshold: f64,
        external: impl Fn() -> bool,
        mut on_warn: impl FnMut(f64),
        mut on_rearm: impl FnMut(),
    ) -> LowWarningAction {
        let action = low_warning_step(reading, threshold, self.is_warned(&external));
        if action == LowWarningAction::Warn {
            self.sent = true;
            on_warn(reading.percentage);
        } else if action == LowWarningAction::Rearm {
            self.sent = false;
            on_rearm();
        }
        action
    }
}

/// Parse the sysfs charge limit into a clamped percentage.
pub fn parse_sysfs_threshold(raw: &str) -> Option<f64> {
    parse_js_int(raw).map(|value| clamp_pct(value as f64))
}

/// Suggested sysfs write and durable store value for a chosen threshold.
pub fn rounded_threshold(pct: f64) -> i64 {
    clamp_pct(pct).round() as i64
}

/// Quantize a threshold to the slider step.
pub fn quantize_threshold(value: f64) -> f64 {
    ((clamp_pct(value) / THRESHOLD_STEP).round() * THRESHOLD_STEP).clamp(0.0, 100.0)
}

/// Outcome of one threshold read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ThresholdAction {
    Show(f64),
    WriteStored(f64),
}

/// Decide what the threshold tick shows and whether to re-apply the stored limit.
pub fn threshold_tick(
    fs_available: bool,
    stored: Option<f64>,
    sysfs: Option<f64>,
) -> Option<ThresholdAction> {
    let stored = configured_charge_cap(stored);
    if !fs_available {
        return stored.map(ThresholdAction::Show);
    }
    let Some(sysfs) = sysfs else {
        return stored.map(ThresholdAction::Show);
    };
    match stored {
        None => Some(ThresholdAction::Show(sysfs)),
        Some(limit) if sysfs == limit => Some(ThresholdAction::Show(sysfs)),
        Some(limit) => Some(ThresholdAction::WriteStored(limit)),
    }
}

/// Wattage text colour for a TLP profile colour key.
pub fn battery_watt_colour(profile_colour: &str) -> Paint {
    match profile_colour {
        "red" => Paint::new(0.9, 0.2, 0.2, 1.0),
        "green" => Paint::new(0.2, 0.9, 0.2, 1.0),
        _ => Paint::new(0.95, 0.95, 0.95, 1.0),
    }
}

/// Centre content chosen by the battery glyph.
#[derive(Debug, Clone, PartialEq)]
pub enum CenterContent {
    Counter(String),
    IdleGlyph,
    Watt(String),
    Missing,
}

/// Centre content for one battery state.
pub fn center_content(state: &BatteryState) -> CenterContent {
    if !state.counter_text.is_empty() {
        return CenterContent::Counter(state.counter_text.clone());
    }
    match state.reading.wattage {
        Some(0.0) => CenterContent::IdleGlyph,
        Some(wattage) if wattage.is_finite() => {
            let shown = state.wattage_display.unwrap_or(wattage.abs());
            CenterContent::Watt(format!("{}W", shown.round() as i64))
        }
        _ => CenterContent::Missing,
    }
}

/// Battery applet state.
#[derive(Debug, Clone, PartialEq)]
pub struct BatteryState {
    pub reading: BatteryReading,
    pub threshold_value: f64,
    pub cap_verified: bool,
    pub counter_text: String,
    pub wattage_display: Option<f64>,
    pub watt_colour: Paint,
    pub thresholds: BatteryThresholds,
    pub ring_colours: BatteryRingColours,
}

impl Default for BatteryState {
    fn default() -> Self {
        Self {
            reading: BatteryReading::default(),
            threshold_value: 100.0,
            cap_verified: false,
            counter_text: String::new(),
            wattage_display: None,
            watt_colour: battery_watt_colour("none"),
            thresholds: BatteryThresholds::default(),
            ring_colours: BatteryRingColours::default(),
        }
    }
}

impl BatteryState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_reading(&mut self, reading: BatteryReading) {
        self.reading = reading;
    }

    pub fn set_threshold(&mut self, value: f64, verified: bool) {
        self.threshold_value = clamp_pct(value);
        self.cap_verified = verified;
    }

    pub fn set_counter_text(&mut self, text: impl Into<String>) {
        self.counter_text = text.into();
    }

    pub fn set_profile_colour(&mut self, profile: &str) {
        self.watt_colour = battery_watt_colour(tlp_profile_colour(profile));
    }

    pub fn center(&self) -> CenterContent {
        center_content(self)
    }
}

/// Draw one battery icon from its state.
pub fn draw_battery_icon(
    icon: &AppletIcon<'_>,
    state: &BatteryState,
    ring_fill: f64,
    text_value: f64,
) {
    let fill = tinshell_draw::clamp01(ring_fill);
    let geometry = icon.size;
    let (cx, cy) = icon.center;
    let thickness = RING_THICKNESS;
    let radius = (geometry - thickness) / 2.0;

    icon.canvas.fill_circle(cx, cy, geometry / 2.0, DISC_COLOUR);

    let overlay_alpha = fill;
    let pct_text_alpha = 1.0 - fill;
    if overlay_alpha > 0.001 {
        let cap = state.cap_verified.then(|| clamp_pct(state.threshold_value));
        let bands = battery_ring_bands(&state.reading, state.thresholds, state.ring_colours, cap);
        if let Some(level) = bands.first() {
            let reserved: Vec<RingSpec> = bands
                .iter()
                .skip(1)
                .map(|band| RingSpec {
                    start: band.start,
                    end: band.end,
                    colour: band.colour,
                })
                .collect();
            icon.canvas.draw_rings(
                cx,
                cy,
                radius,
                thickness,
                &reserved,
                fill,
                tinshell_draw::LineCapStyle::Round,
            );
            icon.canvas.draw_rings(
                cx,
                cy,
                radius,
                thickness,
                &[RingSpec {
                    start: level.start,
                    end: level.end,
                    colour: level.colour,
                }],
                fill,
                tinshell_draw::LineCapStyle::Round,
            );
        }
        let colour = state.watt_colour.with_alpha(0.9 * overlay_alpha);
        let shadow = SHADOW.with_alpha(SHADOW.a * overlay_alpha);
        let family = &icon.style.font_family;
        match center_content(state) {
            CenterContent::Counter(text) => {
                let _ = icon.canvas.draw_glyph(
                    cx,
                    cy,
                    &text,
                    family,
                    LABEL_SIZE,
                    colour,
                    TextStyleWeight::Normal,
                    Some((shadow, 1.0)),
                );
            }
            CenterContent::IdleGlyph => {
                let _ = icon.canvas.draw_glyph(
                    cx,
                    cy,
                    BATTERY_IDLE_GLYPH,
                    family,
                    GLYPH_SIZE,
                    colour,
                    TextStyleWeight::Normal,
                    Some((shadow, 1.0)),
                );
            }
            CenterContent::Watt(text) => {
                let _ = icon.canvas.draw_glyph(
                    cx,
                    cy,
                    &text,
                    family,
                    LABEL_SIZE,
                    colour,
                    TextStyleWeight::Normal,
                    Some((shadow, 1.0)),
                );
            }
            CenterContent::Missing => {
                let _ = icon.canvas.draw_glyph(
                    cx,
                    cy,
                    "--W",
                    family,
                    LABEL_SIZE,
                    colour,
                    TextStyleWeight::Normal,
                    Some((shadow, 1.0)),
                );
            }
        }
    }

    if pct_text_alpha > 0.001 {
        let text = format!("{}", text_value.round() as i64);
        let colour = PCT_TEXT.with_alpha(PCT_TEXT.a * 0.95 * pct_text_alpha);
        let _ = icon.canvas.draw_glyph(
            cx,
            cy,
            &text,
            &icon.style.font_family,
            LABEL_SIZE,
            colour,
            TextStyleWeight::Normal,
            None,
        );
    }
}

pub struct BatteryApplet {
    state: BatteryState,
}

impl BatteryApplet {
    pub fn new() -> Self {
        Self {
            state: BatteryState::new(),
        }
    }

    pub fn with_state(state: BatteryState) -> Self {
        Self { state }
    }

    pub fn state(&self) -> &BatteryState {
        &self.state
    }

    pub fn state_mut(&mut self) -> &mut BatteryState {
        &mut self.state
    }

    pub fn set_state(&mut self, state: BatteryState) {
        self.state = state;
    }

    pub fn draw(&self, icon: &AppletIcon<'_>, ring_fill: f64, text_value: f64) {
        draw_battery_icon(icon, &self.state, ring_fill, text_value);
    }
}

impl Default for BatteryApplet {
    fn default() -> Self {
        Self::new()
    }
}

impl Applet for BatteryApplet {
    fn key(&self) -> &'static str {
        "battery"
    }

    fn draw_icon(&self, icon: &AppletIcon<'_>) {
        draw_battery_icon(icon, &self.state, 1.0, self.state.threshold_value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_ui::{HeadlessSurface, RenderTarget, UiStyle};

    fn render(applet: &BatteryApplet, ring_fill: f64, text_value: f64) -> Vec<u8> {
        let style = UiStyle::builtin();
        HeadlessSurface::render_png(RenderTarget::new(34.0, 34.0, 2.0), |canvas| {
            let icon = AppletIcon {
                canvas,
                style: &style,
                center: (17.0, 17.0),
                size: 34.0,
                colour: Paint::new(0.94, 0.94, 0.94, 0.92),
                glyph: Some("\u{f0e7}"),
            };
            applet.draw(&icon, ring_fill, text_value);
        })
        .unwrap()
    }

    #[test]
    fn colour_policy_picks_charging_plugged_and_levels() {
        let colours = BatteryRingColours::default();
        let thresholds = BatteryThresholds::default();
        let charging = BatteryReading::level(5.0, "Charging");
        assert_eq!(
            battery_ring_colour(&charging, thresholds, colours),
            colours.charging
        );
        let plugged = BatteryReading::level(80.0, "Full");
        assert_eq!(
            battery_ring_colour(&plugged, thresholds, colours),
            colours.plugged.unwrap()
        );
        let mut no_plugged = colours;
        no_plugged.plugged = None;
        assert_eq!(
            battery_ring_colour(&plugged, thresholds, no_plugged),
            colours.ok
        );
        assert_eq!(
            battery_ring_colour(
                &BatteryReading::level(20.0, "Discharging"),
                thresholds,
                colours
            ),
            colours.warn
        );
        assert_eq!(
            battery_ring_colour(
                &BatteryReading::level(10.0, "Discharging"),
                thresholds,
                colours
            ),
            colours.low
        );
        assert_eq!(
            battery_ring_colour(&BatteryReading::level(50.0, "Unknown"), thresholds, colours),
            colours.ok
        );
    }

    #[test]
    fn bands_split_at_limit_and_overcharge() {
        let colours = BatteryRingColours::default();
        let thresholds = BatteryThresholds::default();
        let reading = BatteryReading::level(40.0, "Discharging");
        let no_cap = battery_ring_bands(&reading, thresholds, colours, None);
        assert_eq!(no_cap.len(), 1);
        assert_eq!(no_cap[0].start, 0.0);
        assert_eq!(no_cap[0].end, 40.0);
        assert_eq!(no_cap[0].kind, BatteryBandKind::Level);

        let below = battery_ring_bands(&reading, thresholds, colours, Some(80.0));
        assert_eq!(below.len(), 2);
        assert_eq!(below[1].start, 40.0);
        assert_eq!(below[1].end, 80.0);
        assert_eq!(below[1].kind, BatteryBandKind::Cap);
        assert_eq!(below[1].colour, colours.cap.unwrap());

        let above = battery_ring_bands(
            &BatteryReading::level(90.0, "Charging"),
            thresholds,
            colours,
            Some(80.0),
        );
        assert_eq!(above.len(), 2);
        assert_eq!(above[1].start, 80.0);
        assert_eq!(above[1].end, 90.0);
        assert_eq!(above[1].kind, BatteryBandKind::Overcharge);
        assert_eq!(above[1].colour, colours.charging);

        let equal = battery_ring_bands(&reading, thresholds, colours, Some(40.0));
        assert_eq!(equal.len(), 1);
        let mut no_cap_colour = colours;
        no_cap_colour.cap = None;
        let one_band = battery_ring_bands(&reading, thresholds, no_cap_colour, Some(80.0));
        assert_eq!(one_band.len(), 1);
        assert_eq!(configured_charge_cap(Some(f64::NAN)), None);
        assert_eq!(configured_charge_cap(Some(150.0)), Some(100.0));
    }

    #[test]
    fn elapsed_formatter_ladder_and_rounding() {
        assert_eq!(format_elapsed(0.0), "0s");
        assert_eq!(format_elapsed(59.0), "59s");
        assert_eq!(format_elapsed(60.0), "1m");
        assert_eq!(format_elapsed(90.0), "2m");
        assert_eq!(format_elapsed(3600.0), "1h");
        assert_eq!(format_elapsed(356_400.0), "99h");
        assert_eq!(format_elapsed(360_000.0), "4d");
        assert_eq!(format_elapsed(86_400.0), "24h");
        assert_eq!(format_elapsed(-5.0), "0s");
        assert_eq!(format_elapsed(f64::NAN), "0s");
    }

    #[test]
    fn charge_counter_stamps_resumes_and_clears() {
        let mut writes = Vec::new();
        let mut counter = ChargeCounter::new(0);
        assert!(!counter.active());
        assert_eq!(counter.text(1_700_000_000), "");
        assert!(!counter.observe(false, 1_700_000_000, &mut |v| writes.push(v)));
        assert!(counter.observe(true, 1_700_000_000, &mut |v| writes.push(v)));
        assert_eq!(writes, vec![1_700_000_000]);
        assert_eq!(counter.text(1_700_000_090), "2m");
        assert!(!counter.observe(true, 1_700_000_090, &mut |v| writes.push(v)));
        assert!(counter.observe(false, 1_700_000_090, &mut |v| writes.push(v)));
        assert_eq!(writes.last(), Some(&0));
        assert!(!counter.active());

        let mut resumed = ChargeCounter::new(1_700_000_000);
        assert_eq!(resumed.text(1_700_000_600), "");
        let mut resumed_writes = Vec::new();
        assert!(resumed.observe(true, 1_700_000_600, &mut |v| resumed_writes.push(v)));
        assert_eq!(resumed_writes, vec![1_700_000_000]);
        assert_eq!(resumed.text(1_700_000_600), "10m");
    }

    #[test]
    fn low_warning_latch_handles_crossing_charging_and_restart() {
        let reading = BatteryReading::level(9.0, "Discharging");
        assert_eq!(
            low_warning_step(&BatteryReading::level(11.0, "Discharging"), 10.0, false),
            LowWarningAction::Idle
        );
        assert_eq!(
            low_warning_step(&BatteryReading::level(10.0, "Discharging"), 10.0, false),
            LowWarningAction::Warn
        );
        assert_eq!(
            low_warning_step(&BatteryReading::level(11.0, "Discharging"), 10.0, true),
            LowWarningAction::Rearm
        );
        assert_eq!(
            low_warning_step(&BatteryReading::level(5.0, "Charging"), 10.0, false),
            LowWarningAction::Idle
        );
        assert_eq!(
            low_warning_step(&BatteryReading::level(50.0, "Charging"), 10.0, true),
            LowWarningAction::Rearm
        );
        assert_eq!(
            low_warning_step(&BatteryReading::level(9.0, "Discharging"), f64::NAN, false),
            LowWarningAction::Idle
        );

        use std::cell::Cell;

        let flag = Cell::new(false);
        let mut warns = Vec::new();
        let mut rearms = 0;
        let mut latch = LowWarningLatch::new(false);
        let action = latch.handle(
            &reading,
            10.0,
            || flag.get(),
            |pct| {
                warns.push(pct);
                flag.set(true);
            },
            || {
                rearms += 1;
                flag.set(false);
            },
        );
        assert_eq!(action, LowWarningAction::Warn);
        assert_eq!(warns, vec![9.0]);
        assert_eq!(
            latch.handle(
                &BatteryReading::level(8.0, "Discharging"),
                10.0,
                || flag.get(),
                |_| {},
                || {}
            ),
            LowWarningAction::Idle
        );
        assert_eq!(
            latch.handle(
                &BatteryReading::level(12.0, "Discharging"),
                10.0,
                || flag.get(),
                |_| {},
                || {
                    rearms += 1;
                    flag.set(false);
                }
            ),
            LowWarningAction::Rearm
        );
        assert_eq!(rearms, 1);
        assert!(!latch.is_warned(|| flag.get()));
    }

    #[test]
    fn threshold_parse_quantize_and_tick_heal() {
        assert_eq!(parse_sysfs_threshold("80\n"), Some(80.0));
        assert_eq!(parse_sysfs_threshold("150"), Some(100.0));
        assert_eq!(parse_sysfs_threshold("x"), None);
        assert_eq!(rounded_threshold(79.6), 80);
        assert_eq!(quantize_threshold(22.0), 20.0);
        assert_eq!(quantize_threshold(23.0), 25.0);

        assert_eq!(
            threshold_tick(false, Some(80.0), None),
            Some(ThresholdAction::Show(80.0))
        );
        assert_eq!(threshold_tick(false, None, None), None);
        assert_eq!(
            threshold_tick(true, Some(80.0), None),
            Some(ThresholdAction::Show(80.0))
        );
        assert_eq!(
            threshold_tick(true, None, Some(90.0)),
            Some(ThresholdAction::Show(90.0))
        );
        assert_eq!(
            threshold_tick(true, Some(80.0), Some(80.0)),
            Some(ThresholdAction::Show(80.0))
        );
        assert_eq!(
            threshold_tick(true, Some(80.0), Some(100.0)),
            Some(ThresholdAction::WriteStored(80.0))
        );
    }

    #[test]
    fn center_content_orders_counter_idle_and_wattage() {
        let mut state = BatteryState::new();
        assert_eq!(center_content(&state), CenterContent::Missing);
        state.reading.wattage = Some(0.0);
        assert_eq!(center_content(&state), CenterContent::IdleGlyph);
        state.reading.wattage = Some(-12.4);
        state.wattage_display = Some(12.0);
        assert_eq!(
            center_content(&state),
            CenterContent::Watt("12W".to_string())
        );
        state.counter_text = "2m".to_string();
        assert_eq!(
            center_content(&state),
            CenterContent::Counter("2m".to_string())
        );
        state.set_profile_colour("performance");
        assert_eq!(state.watt_colour, Paint::new(0.9, 0.2, 0.2, 1.0));
    }

    #[test]
    fn render_is_deterministic_and_ring_fill_switches_readouts() {
        let mut applet = BatteryApplet::new();
        let mut reading = BatteryReading::level(45.0, "Charging");
        reading.wattage = Some(25.0);
        applet.state_mut().set_reading(reading);
        applet.state_mut().set_threshold(80.0, true);
        let closed = render(&applet, 1.0, 80.0);
        assert_eq!(closed, render(&applet, 1.0, 80.0));
        let open = render(&applet, 0.0, 45.0);
        assert_ne!(closed, open);
    }
}
