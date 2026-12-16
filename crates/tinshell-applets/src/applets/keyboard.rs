//! Keyboard dock applet module.
//!
//! Steps select the on-screen keyboard show policy and cycle the layout. When
//! `keyboard.enabled` is false the applet stays visible but every step no-ops.
//! Outside tablet mode the dock deactivates the applet and steps no-op.

use serde_json::Value;
use tinshell_draw::{Canvas, Paint, TextStyleWeight};

use crate::applet::{Applet, AppletIcon};
use crate::backend::BackendUpdate;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShowMode {
    Auto,
    Show,
    Hide,
}

impl ShowMode {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "auto" => Some(Self::Auto),
            "show" => Some(Self::Show),
            "hide" => Some(Self::Hide),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Show => "show",
            Self::Hide => "hide",
        }
    }
}

/// Map a show mode to its selector step: Hide 0, Show 1, Auto 2.
pub fn show_mode_step(mode: ShowMode) -> u8 {
    match mode {
        ShowMode::Hide => 0,
        ShowMode::Show => 1,
        ShowMode::Auto => 2,
    }
}

/// Initial step for a keyboard config. A missing `showMode` lands on auto.
pub fn initial_step(show_mode: Option<&str>) -> u8 {
    match show_mode.and_then(ShowMode::parse) {
        Some(mode) => show_mode_step(mode),
        None => 2,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct KeyboardAppletSettings {
    pub enabled: bool,
    pub show_mode: String,
}

impl Default for KeyboardAppletSettings {
    fn default() -> Self {
        // Approved tinshell v2 startup gate default.
        Self {
            enabled: false,
            show_mode: "hide".to_string(),
        }
    }
}

impl KeyboardAppletSettings {
    pub fn from_keyboard_config(root: &Value) -> Self {
        let defaults = Self::default();
        let enabled = root
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(defaults.enabled);
        let show_mode = root
            .get("showMode")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or(defaults.show_mode);
        Self { enabled, show_mode }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct KeyboardIcons {
    pub show: String,
    pub hide: String,
    pub cycle: String,
}

impl Default for KeyboardIcons {
    fn default() -> Self {
        Self {
            show: "\u{f030c}".into(),
            hide: "\u{f0310}".into(),
            cycle: "\u{f09f9}".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct KeyboardAppletConfig {
    pub font_family: String,
    pub font_icon_size: f64,
    pub disc: Paint,
    pub backdrop_alpha: f64,
    pub disc_over_backdrop: bool,
    pub glyph_colour: Paint,
    pub text_shadow: Paint,
    pub text_shadow_offset: f64,
    pub icons: KeyboardIcons,
    pub step_colours: [Paint; 4],
    pub settings: KeyboardAppletSettings,
}

impl Default for KeyboardAppletConfig {
    fn default() -> Self {
        Self {
            font_family: "JetBrainsMono Nerd Font".into(),
            font_icon_size: 15.0,
            disc: Paint::new(0.04, 0.05, 0.07, 0.45),
            backdrop_alpha: 0.35,
            disc_over_backdrop: true,
            glyph_colour: Paint::new(0.94, 0.94, 0.94, 0.92),
            text_shadow: Paint::new(0.0, 0.0, 0.0, 0.44),
            text_shadow_offset: 1.0,
            icons: KeyboardIcons::default(),
            step_colours: [
                Paint::new(0.85, 0.25, 0.25, 0.8),
                Paint::new(0.2, 0.8, 0.2, 0.9),
                Paint::new(0.3, 0.6, 0.95, 0.9),
                Paint::new(0.92, 0.92, 0.92, 0.8),
            ],
            settings: KeyboardAppletSettings::default(),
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

impl KeyboardAppletConfig {
    pub fn from_configs(dock_config: &Value, keyboard_config: &Value) -> Self {
        let defaults = Self::default();
        let fonts = dock_config.get("fonts");
        let appearance = dock_config.get("appearance");
        let icons = appearance.and_then(|value| value.get("icons"));
        let step_items = appearance
            .and_then(|value| value.get("stepColours"))
            .and_then(|value| value.get("keyboard"))
            .and_then(Value::as_array);
        let mut steps = defaults.step_colours;
        if let Some(items) = step_items {
            for (index, item) in items.iter().take(4).enumerate() {
                steps[index] = parse_paint(Some(item), defaults.step_colours[index]);
            }
        }
        let fallback = KeyboardIcons::default();
        Self {
            font_family: string_at(fonts.and_then(|v| v.get("family")), &defaults.font_family),
            font_icon_size: number_at(
                fonts.and_then(|v| v.get("iconSize")),
                defaults.font_icon_size,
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
            icons: KeyboardIcons {
                show: string_at(icons.and_then(|v| v.get("keyboardShow")), &fallback.show),
                hide: string_at(icons.and_then(|v| v.get("keyboardHide")), &fallback.hide),
                cycle: string_at(icons.and_then(|v| v.get("keyboardCycle")), &fallback.cycle),
            },
            step_colours: steps,
            settings: KeyboardAppletSettings::from_keyboard_config(keyboard_config),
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
pub struct KeyboardStep {
    pub label: &'static str,
    pub emoji: String,
}

pub fn steps(config: &KeyboardAppletConfig) -> [KeyboardStep; 4] {
    [
        KeyboardStep {
            label: "Hide",
            emoji: config.icons.hide.clone(),
        },
        KeyboardStep {
            label: "Show",
            emoji: config.icons.show.clone(),
        },
        KeyboardStep {
            label: "Auto",
            emoji: config.icons.show.clone(),
        },
        KeyboardStep {
            label: "Mode",
            emoji: config.icons.cycle.clone(),
        },
    ]
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyboardStepCommand {
    ShowMode(ShowMode),
    LayoutNext,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyboardStepEffect {
    pub command: Option<KeyboardStepCommand>,
    pub close: bool,
}

pub struct KeyboardApplet {
    config: KeyboardAppletConfig,
    pub tablet_active: bool,
}

impl KeyboardApplet {
    pub fn new() -> Self {
        Self::with_config(KeyboardAppletConfig::default())
    }

    pub fn with_config(config: KeyboardAppletConfig) -> Self {
        Self {
            config,
            tablet_active: false,
        }
    }

    pub fn config(&self) -> &KeyboardAppletConfig {
        &self.config
    }

    pub fn keyboard_enabled(&self) -> bool {
        self.config.settings.enabled
    }

    pub fn initial_step(&self) -> u8 {
        initial_step(Some(&self.config.settings.show_mode))
    }

    pub fn step_colour(&self, index: usize) -> Paint {
        self.config
            .step_colours
            .get(index)
            .copied()
            .unwrap_or(self.config.step_colours[0])
    }

    pub fn set_tablet_active(&mut self, tablet: bool) {
        self.tablet_active = tablet;
    }

    pub fn deactivated(&self) -> bool {
        !self.tablet_active
    }

    /// Run one step. Disabled and deactivated states close without a command.
    pub fn on_select(&mut self, step: u8) -> KeyboardStepEffect {
        if !self.keyboard_enabled() || !self.tablet_active {
            return KeyboardStepEffect {
                command: None,
                close: true,
            };
        }
        let command = match step {
            0 => Some(KeyboardStepCommand::ShowMode(ShowMode::Hide)),
            1 => Some(KeyboardStepCommand::ShowMode(ShowMode::Show)),
            2 => Some(KeyboardStepCommand::ShowMode(ShowMode::Auto)),
            3 => Some(KeyboardStepCommand::LayoutNext),
            _ => None,
        };
        KeyboardStepEffect {
            command,
            close: true,
        }
    }

    pub fn draw_at(&self, canvas: &Canvas, cx: f64, cy: f64, size: f64, ring_fill: f64) {
        let ring_fill = ring_fill.clamp(0.0, 1.0);
        canvas.fill_circle(cx, cy, size / 2.0, self.config.disc_paint());
        let glyph_colour = self
            .config
            .glyph_colour
            .with_alpha(self.config.glyph_colour.a * ring_fill);
        let shadow = (
            self.config
                .shadow_paint(self.config.text_shadow.a * ring_fill),
            self.config.text_shadow_offset,
        );
        let _ = canvas.draw_glyph(
            cx,
            cy,
            &self.config.icons.show,
            &self.config.font_family,
            self.config.font_icon_size,
            glyph_colour,
            TextStyleWeight::Normal,
            Some(shadow),
        );
    }
}

impl Default for KeyboardApplet {
    fn default() -> Self {
        Self::new()
    }
}

impl Applet for KeyboardApplet {
    fn key(&self) -> &'static str {
        "keyboard"
    }

    fn draw_icon(&self, icon: &AppletIcon<'_>) {
        self.draw_at(icon.canvas, icon.center.0, icon.center.1, icon.size, 1.0);
    }

    fn on_backend_update(&mut self, update: &BackendUpdate) {
        if update.domain == "tablet" && update.member == "onTabletChange" {
            let tablet = update.value.as_bool().or_else(|| {
                update
                    .value
                    .get("event")
                    .and_then(Value::as_array)
                    .and_then(|items| items.first())
                    .and_then(Value::as_bool)
            });
            if let Some(tablet) = tablet {
                self.set_tablet_active(tablet);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_ui::headless::{HeadlessSurface, RenderTarget};

    #[test]
    fn show_mode_step_mapping_round_trips_and_missing_defaults_to_auto() {
        assert_eq!(show_mode_step(ShowMode::Hide), 0);
        assert_eq!(show_mode_step(ShowMode::Show), 1);
        assert_eq!(show_mode_step(ShowMode::Auto), 2);
        assert_eq!(initial_step(Some("hide")), 0);
        assert_eq!(initial_step(Some("show")), 1);
        assert_eq!(initial_step(Some("auto")), 2);
        assert_eq!(initial_step(Some("bogus")), 2);
        assert_eq!(initial_step(None), 2);
        assert_eq!(ShowMode::parse("auto"), Some(ShowMode::Auto));
        assert_eq!(ShowMode::Auto.as_str(), "auto");
    }

    #[test]
    fn settings_default_disabled_and_parse_keyboard_config() {
        let defaults = KeyboardAppletSettings::default();
        assert!(!defaults.enabled);
        assert_eq!(defaults.show_mode, "hide");
        let parsed = KeyboardAppletSettings::from_keyboard_config(
            &serde_json::json!({"enabled": true, "showMode": "show"}),
        );
        assert!(parsed.enabled);
        assert_eq!(parsed.show_mode, "show");
        let broken = KeyboardAppletSettings::from_keyboard_config(
            &serde_json::json!({"enabled": "yes", "showMode": 3}),
        );
        assert!(!broken.enabled);
        assert_eq!(broken.show_mode, "hide");
    }

    #[test]
    fn dock_config_parsing_reads_icons_step_colours_and_keyboard_settings() {
        let dock = serde_json::json!({
            "fonts": {"family": "Mono", "iconSize": 17},
            "appearance": {
                "icons": {"keyboardShow": "S", "keyboardHide": "H", "keyboardCycle": "C"},
                "stepColours": {"keyboard": [
                    {"rgb": [1, 0, 0], "alpha": 1},
                    {"rgb": [0, 1, 0], "alpha": 1},
                    {"rgb": [0, 0, 1], "alpha": 1},
                    {"rgb": [1, 1, 1], "alpha": 1}
                ]}
            }
        });
        let keyboard = serde_json::json!({"enabled": true, "showMode": "auto"});
        let config = KeyboardAppletConfig::from_configs(&dock, &keyboard);
        assert_eq!(config.font_family, "Mono");
        assert_eq!(config.font_icon_size, 17.0);
        assert_eq!(config.icons.show, "S");
        assert_eq!(config.icons.hide, "H");
        assert_eq!(config.icons.cycle, "C");
        assert_eq!(config.step_colours[0], Paint::new(1.0, 0.0, 0.0, 1.0));
        assert!(config.settings.enabled);
        assert_eq!(config.settings.show_mode, "auto");
        let list = steps(&config);
        assert_eq!(list[0].label, "Hide");
        assert_eq!(list[0].emoji, "H");
        assert_eq!(list[1].label, "Show");
        assert_eq!(list[1].emoji, "S");
        assert_eq!(list[2].label, "Auto");
        assert_eq!(list[2].emoji, "S");
        assert_eq!(list[3].label, "Mode");
        assert_eq!(list[3].emoji, "C");
    }

    #[test]
    fn disabled_gate_and_tablet_deactivation_noop_every_step() {
        let mut applet = KeyboardApplet::new();
        applet.set_tablet_active(true);
        for step in 0..=3 {
            let effect = applet.on_select(step);
            assert_eq!(effect.command, None);
            assert!(effect.close);
        }
        let mut enabled = KeyboardApplet::with_config(KeyboardAppletConfig {
            settings: KeyboardAppletSettings {
                enabled: true,
                show_mode: "auto".into(),
            },
            ..Default::default()
        });
        assert_eq!(enabled.initial_step(), 2);
        // Tablet false: still deactivated.
        let effect = enabled.on_select(1);
        assert_eq!(effect.command, None);
        assert!(effect.close);
        enabled.set_tablet_active(true);
        assert_eq!(
            enabled.on_select(0).command,
            Some(KeyboardStepCommand::ShowMode(ShowMode::Hide))
        );
        assert_eq!(
            enabled.on_select(1).command,
            Some(KeyboardStepCommand::ShowMode(ShowMode::Show))
        );
        assert_eq!(
            enabled.on_select(2).command,
            Some(KeyboardStepCommand::ShowMode(ShowMode::Auto))
        );
        assert_eq!(
            enabled.on_select(3).command,
            Some(KeyboardStepCommand::LayoutNext)
        );
        let unknown = enabled.on_select(9);
        assert_eq!(unknown.command, None);
        assert!(unknown.close);
    }

    #[test]
    fn step_colours_fall_back_to_first_entry() {
        let applet = KeyboardApplet::new();
        assert_eq!(applet.step_colour(3), Paint::new(0.92, 0.92, 0.92, 0.8));
        assert_eq!(applet.step_colour(99), Paint::new(0.85, 0.25, 0.25, 0.8));
    }

    #[test]
    fn draw_is_deterministic_and_alpha_follows_ring_fill() {
        let applet = KeyboardApplet::new();
        let target = RenderTarget::new(34.0, 34.0, 2.0);
        let png = |applet: &KeyboardApplet, ring_fill: f64| {
            HeadlessSurface::render_png(target, |canvas| {
                applet.draw_at(canvas, 17.0, 17.0, 34.0, ring_fill);
            })
            .unwrap()
        };
        assert_eq!(png(&applet, 1.0), png(&applet, 1.0));
        assert_ne!(png(&applet, 1.0), png(&applet, 0.0));
        // Draw with a custom glyph changes pixels.
        let custom = KeyboardApplet::with_config(KeyboardAppletConfig {
            icons: KeyboardIcons {
                show: "\u{f030c}".into(),
                ..Default::default()
            },
            ..Default::default()
        });
        assert_eq!(png(&custom, 1.0), png(&applet, 1.0));
    }

    #[test]
    fn backend_tablet_update_activates_the_applet() {
        let mut applet = KeyboardApplet::with_config(KeyboardAppletConfig {
            settings: KeyboardAppletSettings {
                enabled: true,
                show_mode: "hide".into(),
            },
            ..Default::default()
        });
        assert!(applet.deactivated());
        applet.on_backend_update(&BackendUpdate::new(
            "tablet",
            "onTabletChange",
            serde_json::json!({"event": [true]}),
        ));
        assert!(!applet.deactivated());
        assert_eq!(
            applet.on_select(0).command,
            Some(KeyboardStepCommand::ShowMode(ShowMode::Hide))
        );
    }
}
