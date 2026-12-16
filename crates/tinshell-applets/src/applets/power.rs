//! Power dock applet module.
//!
//! The disc shows the system uptime when available and the power glyph
//! otherwise. Steps offer sleep, hibernate, restart and shutdown.

use serde_json::Value;
use tinshell_draw::{Canvas, Paint, TextStyleWeight};

use crate::applet::{Applet, AppletIcon};
use crate::backend::BackendUpdate;
use crate::domains::power::PowerAction;

pub const POWER_GLYPH: &str = "\u{f011}";
pub const DEFAULT_UPTIME_POLL_MS: u64 = 1000;

/// Format an elapsed seconds reading as `45s`, `12m`, `3h` or `2d`.
///
/// Seconds are rounded first, then minutes, hours (under 100) and days, so a
/// reading never names a unit lower than its own magnitude.
pub fn format_elapsed(seconds: f64) -> String {
    let valid = if seconds.is_finite() && seconds > 0.0 {
        seconds
    } else {
        0.0
    };
    let s = valid.round();
    if s < 60.0 {
        return format!("{}s", s as u64);
    }
    let m = (s / 60.0).round();
    if m < 60.0 {
        return format!("{}m", m as u64);
    }
    let h = (s / 3600.0).round();
    if h < 100.0 {
        return format!("{}h", h as u64);
    }
    let d = (s / 86400.0).round();
    format!("{}d", d as u64)
}

#[derive(Debug, Clone, PartialEq)]
pub struct PowerIcons {
    pub sleep: String,
    pub hibernate: String,
    pub restart: String,
    pub shutdown: String,
}

impl Default for PowerIcons {
    fn default() -> Self {
        Self {
            sleep: "\u{ed8a}".into(),
            hibernate: "\u{f236}".into(),
            restart: "\u{ead2}".into(),
            shutdown: "\u{f011}".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PowerAppletConfig {
    pub font_family: String,
    pub font_icon_size: f64,
    pub font_label_size: f64,
    pub disc: Paint,
    pub backdrop_alpha: f64,
    pub disc_over_backdrop: bool,
    pub glyph_colour: Paint,
    pub uptime_text_colour: Paint,
    pub text_shadow: Paint,
    pub text_shadow_offset: f64,
    pub icons: PowerIcons,
    pub step_colours: [Paint; 4],
    pub uptime_poll_ms: u64,
}

impl Default for PowerAppletConfig {
    fn default() -> Self {
        Self {
            font_family: "JetBrainsMono Nerd Font".into(),
            font_icon_size: 15.0,
            font_label_size: 11.0,
            disc: Paint::new(0.04, 0.05, 0.07, 0.45),
            backdrop_alpha: 0.35,
            disc_over_backdrop: true,
            glyph_colour: Paint::new(0.94, 0.94, 0.94, 0.92),
            uptime_text_colour: Paint::new(0.9, 0.9, 0.9, 1.0),
            text_shadow: Paint::new(0.0, 0.0, 0.0, 0.44),
            text_shadow_offset: 1.0,
            icons: PowerIcons::default(),
            step_colours: [
                Paint::new(0.92, 0.92, 0.92, 0.8),
                Paint::new(0.92, 0.92, 0.92, 0.8),
                Paint::new(0.3, 0.6, 0.95, 0.9),
                Paint::new(0.85, 0.25, 0.25, 0.8),
            ],
            uptime_poll_ms: DEFAULT_UPTIME_POLL_MS,
        }
    }
}

fn number_at(value: Option<&Value>, fallback: f64) -> f64 {
    value.and_then(Value::as_f64).unwrap_or(fallback)
}

fn string_at(value: Option<&Value>, fallback: &str) -> String {
    value
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| fallback.to_string())
}

fn parse_paint(value: Option<&Value>, fallback: Paint) -> Paint {
    let Some(object) = value.and_then(Value::as_object) else {
        return fallback;
    };
    let items = object.get("rgb").and_then(Value::as_array);
    let channels = items.and_then(|items| {
        if items.len() == 3 {
            Some((items[0].as_f64()?, items[1].as_f64()?, items[2].as_f64()?))
        } else {
            None
        }
    });
    match channels {
        Some((red, green, blue)) => {
            Paint::new(red, green, blue, number_at(object.get("alpha"), fallback.a))
        }
        None => fallback,
    }
}

impl PowerAppletConfig {
    pub fn from_dock_config(root: &Value) -> Self {
        let defaults = Self::default();
        let fonts = root.get("fonts");
        let timing = root.get("timing");
        let appearance = root.get("appearance");
        let icons = appearance.and_then(|value| value.get("icons"));
        let step_items = appearance
            .and_then(|value| value.get("stepColours"))
            .and_then(|value| value.get("power"))
            .and_then(Value::as_array);
        let mut steps = defaults.step_colours;
        if let Some(items) = step_items {
            for (index, item) in items.iter().take(4).enumerate() {
                steps[index] = parse_paint(Some(item), defaults.step_colours[index]);
            }
        }
        let fallback = PowerIcons::default();
        Self {
            font_family: string_at(fonts.and_then(|v| v.get("family")), &defaults.font_family),
            font_icon_size: number_at(
                fonts.and_then(|v| v.get("iconSize")),
                defaults.font_icon_size,
            ),
            font_label_size: number_at(
                fonts.and_then(|v| v.get("labelSize")),
                defaults.font_label_size,
            ),
            disc: parse_paint(appearance.and_then(|v| v.get("disc")), defaults.disc),
            backdrop_alpha: number_at(
                appearance
                    .and_then(|v| v.get("backdrop"))
                    .and_then(|v| v.get("alpha")),
                defaults.backdrop_alpha,
            ),
            disc_over_backdrop: true,
            glyph_colour: parse_paint(
                appearance.and_then(|v| v.get("glyphColour")),
                defaults.glyph_colour,
            ),
            uptime_text_colour: parse_paint(
                appearance.and_then(|v| v.get("uptimeTextColour")),
                defaults.uptime_text_colour,
            ),
            text_shadow: parse_paint(
                appearance.and_then(|v| v.get("textShadow")),
                defaults.text_shadow,
            ),
            text_shadow_offset: number_at(
                appearance
                    .and_then(|v| v.get("textShadow"))
                    .and_then(|v| v.get("offset")),
                defaults.text_shadow_offset,
            ),
            icons: PowerIcons {
                sleep: string_at(icons.and_then(|v| v.get("sleep")), &fallback.sleep),
                hibernate: string_at(icons.and_then(|v| v.get("hibernate")), &fallback.hibernate),
                restart: string_at(icons.and_then(|v| v.get("restart")), &fallback.restart),
                shutdown: string_at(icons.and_then(|v| v.get("shutdown")), &fallback.shutdown),
            },
            step_colours: steps,
            uptime_poll_ms: number_at(
                timing
                    .and_then(|v| v.get("poll"))
                    .and_then(|v| v.get("uptime")),
                defaults.uptime_poll_ms as f64,
            )
            .max(0.0) as u64,
        }
    }

    fn effective_disc_alpha(&self) -> f64 {
        if self.disc_over_backdrop {
            (self.disc.a - self.backdrop_alpha).clamp(0.0, 1.0)
        } else {
            self.disc.a
        }
    }

    fn disc_paint(&self) -> Paint {
        self.disc.with_alpha(self.effective_disc_alpha())
    }

    fn shadow_paint(&self, alpha: f64) -> Paint {
        self.text_shadow.with_alpha(alpha)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PowerStep {
    pub label: &'static str,
    pub emoji: String,
}

pub fn steps(config: &PowerAppletConfig) -> [PowerStep; 4] {
    [
        PowerStep {
            label: "Sleep",
            emoji: config.icons.sleep.clone(),
        },
        PowerStep {
            label: "Hibernate",
            emoji: config.icons.hibernate.clone(),
        },
        PowerStep {
            label: "Restart",
            emoji: config.icons.restart.clone(),
        },
        PowerStep {
            label: "Shutdown",
            emoji: config.icons.shutdown.clone(),
        },
    ]
}

pub struct PowerApplet {
    config: PowerAppletConfig,
    uptime: String,
    hidden: bool,
}

impl PowerApplet {
    pub fn new() -> Self {
        Self::with_config(PowerAppletConfig::default())
    }

    pub fn with_config(config: PowerAppletConfig) -> Self {
        Self {
            config,
            uptime: String::new(),
            hidden: true,
        }
    }

    pub fn config(&self) -> &PowerAppletConfig {
        &self.config
    }

    pub fn uptime(&self) -> &str {
        &self.uptime
    }

    /// Parked in overflow by default.
    pub fn hidden(&self) -> bool {
        self.hidden
    }

    pub fn set_hidden(&mut self, hidden: bool) {
        self.hidden = hidden;
    }

    pub fn initial_step(&self) -> u8 {
        0
    }

    pub fn step_colour(&self, index: usize) -> Paint {
        self.config
            .step_colours
            .get(index)
            .copied()
            .unwrap_or(self.config.step_colours[0])
    }

    /// Apply one uptime read. `None` clears the readout back to the fallback
    /// glyph. Returns true when the displayed text changed.
    pub fn apply_uptime(&mut self, seconds: Option<f64>) -> bool {
        let next = match seconds {
            Some(seconds) => format_elapsed(seconds),
            None => String::new(),
        };
        if next == self.uptime {
            return false;
        }
        self.uptime = next;
        true
    }

    pub fn on_select(&self, step: u8) -> Option<PowerAction> {
        match step {
            0 => Some(PowerAction::Sleep),
            1 => Some(PowerAction::Hibernate),
            2 => Some(PowerAction::Reboot),
            3 => Some(PowerAction::Shutdown),
            _ => None,
        }
    }

    pub fn draw_at(&self, canvas: &Canvas, cx: f64, cy: f64, size: f64, ring_fill: f64) {
        let ring_fill = ring_fill.clamp(0.0, 1.0);
        canvas.fill_circle(cx, cy, size / 2.0, self.config.disc_paint());
        let shadow = (
            self.config
                .shadow_paint(self.config.text_shadow.a * ring_fill),
            self.config.text_shadow_offset,
        );
        if self.uptime.is_empty() {
            let glyph_colour = self
                .config
                .glyph_colour
                .with_alpha(self.config.glyph_colour.a * ring_fill);
            let _ = canvas.draw_glyph(
                cx,
                cy,
                POWER_GLYPH,
                &self.config.font_family,
                self.config.font_icon_size,
                glyph_colour,
                TextStyleWeight::Normal,
                Some(shadow),
            );
            return;
        }
        let text_colour = self
            .config
            .uptime_text_colour
            .with_alpha(self.config.uptime_text_colour.a * ring_fill);
        let _ = canvas.draw_glyph(
            cx,
            cy,
            &self.uptime,
            &self.config.font_family,
            self.config.font_label_size,
            text_colour,
            TextStyleWeight::Normal,
            Some(shadow),
        );
    }
}

impl Default for PowerApplet {
    fn default() -> Self {
        Self::new()
    }
}

impl Applet for PowerApplet {
    fn key(&self) -> &'static str {
        "power"
    }

    fn draw_icon(&self, icon: &AppletIcon<'_>) {
        self.draw_at(icon.canvas, icon.center.0, icon.center.1, icon.size, 1.0);
    }

    fn on_backend_update(&mut self, update: &BackendUpdate) {
        if update.domain == "system" && update.member == "systemUptime" {
            if update.value.is_null() {
                self.apply_uptime(None);
            } else if let Some(seconds) = update.value.as_f64() {
                self.apply_uptime(Some(seconds));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_ui::headless::{HeadlessSurface, RenderTarget};

    #[test]
    fn format_elapsed_rounds_at_unit_boundaries() {
        assert_eq!(format_elapsed(0.0), "0s");
        assert_eq!(format_elapsed(-5.0), "0s");
        assert_eq!(format_elapsed(f64::NAN), "0s");
        assert_eq!(format_elapsed(f64::INFINITY), "0s");
        assert_eq!(format_elapsed(45.0), "45s");
        assert_eq!(format_elapsed(59.4), "59s");
        assert_eq!(format_elapsed(59.6), "1m");
        assert_eq!(format_elapsed(60.0), "1m");
        assert_eq!(format_elapsed(89.0), "1m");
        assert_eq!(format_elapsed(90.0), "2m");
        assert_eq!(format_elapsed(3599.0), "1h");
        assert_eq!(format_elapsed(3600.0), "1h");
        assert_eq!(format_elapsed(99.4 * 3600.0), "99h");
        assert_eq!(format_elapsed(100.0 * 3600.0), "4d");
        assert_eq!(format_elapsed(2.0 * 86400.0), "48h");
        assert_eq!(format_elapsed(8_640_000.0), "100d");
    }

    #[test]
    fn default_config_matches_dock_values_and_parses_overrides() {
        let config = PowerAppletConfig::default();
        assert_eq!(config.font_label_size, 11.0);
        assert_eq!(POWER_GLYPH, "\u{f011}");
        assert_eq!(config.icons.sleep, "\u{ed8a}");
        assert_eq!(config.step_colours[2], Paint::new(0.3, 0.6, 0.95, 0.9));
        assert!((config.effective_disc_alpha() - 0.1).abs() < 1e-12);

        let root = serde_json::json!({
            "fonts": {"family": "Mono", "labelSize": 14},
            "appearance": {
                "icons": {"shutdown": "X"},
                "uptimeTextColour": {"rgb": [0, 1, 0], "alpha": 0.9},
                "stepColours": {"power": [
                    {"rgb": [1, 0, 0], "alpha": 1},
                    {"rgb": [0, 1, 0], "alpha": 1},
                    {"rgb": [0, 0, 1], "alpha": 1},
                    {"rgb": [1, 1, 1], "alpha": 1}
                ]}
            },
            "timing": {"poll": {"uptime": 250}}
        });
        let parsed = PowerAppletConfig::from_dock_config(&root);
        assert_eq!(parsed.font_family, "Mono");
        assert_eq!(parsed.font_label_size, 14.0);
        assert_eq!(parsed.icons.shutdown, "X");
        assert_eq!(parsed.icons.sleep, "\u{ed8a}");
        assert_eq!(parsed.uptime_text_colour, Paint::new(0.0, 1.0, 0.0, 0.9));
        assert_eq!(parsed.step_colours[2], Paint::new(0.0, 0.0, 1.0, 1.0));
        assert_eq!(parsed.uptime_poll_ms, 250);
    }

    #[test]
    fn steps_and_actions_align_in_order() {
        let config = PowerAppletConfig::default();
        let list = steps(&config);
        assert_eq!(list[0].label, "Sleep");
        assert_eq!(list[1].label, "Hibernate");
        assert_eq!(list[2].label, "Restart");
        assert_eq!(list[3].label, "Shutdown");
        assert_eq!(list[0].emoji, config.icons.sleep);
        assert_eq!(list[1].emoji, config.icons.hibernate);
        assert_eq!(list[2].emoji, config.icons.restart);
        assert_eq!(list[3].emoji, config.icons.shutdown);

        let applet = PowerApplet::new();
        assert!(applet.hidden());
        assert_eq!(applet.initial_step(), 0);
        assert_eq!(applet.on_select(0), Some(PowerAction::Sleep));
        assert_eq!(applet.on_select(1), Some(PowerAction::Hibernate));
        assert_eq!(applet.on_select(2), Some(PowerAction::Reboot));
        assert_eq!(applet.on_select(3), Some(PowerAction::Shutdown));
        assert_eq!(applet.on_select(4), None);
    }

    #[test]
    fn uptime_readout_only_reports_text_changes() {
        let mut applet = PowerApplet::new();
        assert_eq!(applet.uptime(), "");
        assert!(applet.apply_uptime(Some(45.0)));
        assert_eq!(applet.uptime(), "45s");
        assert!(!applet.apply_uptime(Some(45.4)));
        assert!(applet.apply_uptime(Some(60.0)));
        assert_eq!(applet.uptime(), "1m");
        assert!(applet.apply_uptime(None));
        assert_eq!(applet.uptime(), "");
        assert!(!applet.apply_uptime(None));
    }

    #[test]
    fn draw_switches_between_power_glyph_and_uptime_text() {
        let mut applet = PowerApplet::new();
        let target = RenderTarget::new(34.0, 34.0, 2.0);
        let png = |applet: &PowerApplet, ring_fill: f64| {
            HeadlessSurface::render_png(target, |canvas| {
                applet.draw_at(canvas, 17.0, 17.0, 34.0, ring_fill);
            })
            .unwrap()
        };
        let fallback = png(&applet, 1.0);
        assert_eq!(fallback, png(&applet, 1.0));
        assert_ne!(fallback, png(&applet, 0.0));
        applet.apply_uptime(Some(2.0 * 3600.0));
        let readout = png(&applet, 1.0);
        assert_ne!(fallback, readout);
        applet.apply_uptime(Some(3.0 * 3600.0));
        assert_ne!(readout, png(&applet, 1.0));
    }

    #[test]
    fn backend_uptime_update_changes_readout_and_null_clears() {
        let mut applet = PowerApplet::new();
        applet.on_backend_update(&BackendUpdate::new(
            "system",
            "systemUptime",
            serde_json::json!(3600),
        ));
        assert_eq!(applet.uptime(), "1h");
        applet.on_backend_update(&BackendUpdate::new(
            "system",
            "systemUptime",
            serde_json::Value::Null,
        ));
        assert_eq!(applet.uptime(), "");
    }
}
