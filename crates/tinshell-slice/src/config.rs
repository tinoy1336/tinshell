//! Config defaults and colour helpers for the milestone 1 slice.

use serde::{Deserialize, Serialize};
use tinshell_draw::Paint;

/// Colour stored as three 0..1 channels and an alpha.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ConfigColour {
    pub rgb: [f64; 3],
    pub alpha: f64,
}

impl ConfigColour {
    pub const fn new(r: f64, g: f64, b: f64, alpha: f64) -> Self {
        Self {
            rgb: [r, g, b],
            alpha,
        }
    }

    pub fn paint(self) -> Paint {
        Paint::new(self.rgb[0], self.rgb[1], self.rgb[2], self.alpha)
    }

    pub fn scaled_alpha(self, factor: f64) -> Paint {
        Paint::new(self.rgb[0], self.rgb[1], self.rgb[2], self.alpha * factor)
    }
}

impl Default for ConfigColour {
    fn default() -> Self {
        Self::new(0.0, 0.0, 0.0, 1.0)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TextShadow {
    pub rgb: [f64; 3],
    pub alpha: f64,
    pub offset: f64,
}

impl Default for TextShadow {
    fn default() -> Self {
        Self {
            rgb: [0.0, 0.0, 0.0],
            alpha: 0.44,
            offset: 1.0,
        }
    }
}

impl TextShadow {
    pub fn paint(&self, alpha: f64) -> Paint {
        Paint::new(self.rgb[0], self.rgb[1], self.rgb[2], alpha)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LayoutConfig {
    pub icon_size: f64,
    pub pill_height: f64,
    pub spacing: f64,
    pub margin_top: f64,
    pub margin_bottom: f64,
    pub margin_left: f64,
    pub margin_right: f64,
}

impl Default for LayoutConfig {
    fn default() -> Self {
        Self {
            icon_size: 34.0,
            pill_height: 140.0,
            spacing: 6.0,
            margin_top: 8.0,
            margin_bottom: 8.0,
            margin_left: 8.0,
            margin_right: 8.0,
        }
    }
}

impl LayoutConfig {
    /// Width of the icon strip for `count` applets.
    pub fn strip_width(&self, count: usize) -> f64 {
        if count == 0 {
            return 0.0;
        }
        let count = count as f64;
        count * self.icon_size + (count - 1.0) * self.spacing
    }

    /// Row-axis origin for one applet slot.
    pub fn slot_x(&self, index: usize) -> f64 {
        index as f64 * (self.icon_size + self.spacing)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FontsConfig {
    pub family: String,
    pub icon_size: f64,
    pub label_size: f64,
    pub degree_size: f64,
}

impl Default for FontsConfig {
    fn default() -> Self {
        Self {
            family: "JetBrainsMono Nerd Font".to_string(),
            icon_size: 15.0,
            label_size: 11.0,
            degree_size: 8.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct IconsConfig {
    pub overflow: String,
    pub overflow_show_all: String,
    pub overflow_hide_all: String,
    pub volume_high: String,
    pub brightness: String,
    pub menu_wifi_strong: String,
    pub menu_lock: String,
    pub menu_check: String,
    pub menu_bluetooth: String,
    pub menu_headphones: String,
    pub menu_keyboard: String,
    pub menu_audio: String,
}

impl Default for IconsConfig {
    fn default() -> Self {
        Self {
            overflow: "\u{f0d8}".to_string(),
            overflow_show_all: "\u{f065}".to_string(),
            overflow_hide_all: "\u{f066}".to_string(),
            volume_high: "\u{f028}".to_string(),
            brightness: "\u{f185}".to_string(),
            menu_wifi_strong: "\u{f0928}".to_string(),
            menu_lock: "\u{f033e}".to_string(),
            menu_check: "\u{f012c}".to_string(),
            menu_bluetooth: "\u{f00af}".to_string(),
            menu_headphones: "\u{f02cb}".to_string(),
            menu_keyboard: "\u{f030c}".to_string(),
            menu_audio: "\u{f00b0}".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MenuConfig {
    pub width: f64,
    pub max_width: f64,
    pub corner_radius: f64,
    pub row_height: f64,
    pub font_size: f64,
    pub emoji_size: f64,
    pub max_rows: usize,
    pub bg: ConfigColour,
    pub row_highlight: ConfigColour,
    pub row_active: ConfigColour,
    pub text: ConfigColour,
    pub muted_text: ConfigColour,
    pub accent: ConfigColour,
    pub glow_alpha: f64,
    pub danger: ConfigColour,
}

impl Default for MenuConfig {
    fn default() -> Self {
        Self {
            width: 320.0,
            max_width: 560.0,
            corner_radius: 14.0,
            row_height: 40.0,
            font_size: 13.0,
            emoji_size: 15.0,
            max_rows: 7,
            bg: ConfigColour::new(0.04, 0.05, 0.07, 0.55),
            row_highlight: ConfigColour::new(1.0, 1.0, 1.0, 0.1),
            row_active: ConfigColour::new(1.0, 1.0, 1.0, 0.16),
            text: ConfigColour::new(0.9, 0.9, 0.9, 0.9),
            muted_text: ConfigColour::new(0.65, 0.65, 0.65, 0.8),
            accent: ConfigColour::new(0.54, 0.71, 0.97, 0.95),
            glow_alpha: 0.22,
            danger: ConfigColour::new(0.9, 0.3, 0.3, 0.9),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClockMode {
    Analogue,
    Digital,
    Clean,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClockLayout {
    Stacked,
    OneLine,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ClockConfig {
    pub enabled: bool,
    pub reappear_ms: u32,
    pub transient_hold_ms: u32,
    pub minor_ticks_per_gap: u32,
    pub mode: ClockMode,
    pub digital_layout: ClockLayout,
    pub text: ConfigColour,
    pub hour: ConfigColour,
    pub minute: ConfigColour,
    pub second: ConfigColour,
    pub centre: ConfigColour,
    pub dot: ConfigColour,
}

impl Default for ClockConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            reappear_ms: 2000,
            transient_hold_ms: 2000,
            minor_ticks_per_gap: 3,
            mode: ClockMode::Digital,
            digital_layout: ClockLayout::Stacked,
            text: ConfigColour::new(0.95, 0.95, 0.95, 0.9),
            hour: ConfigColour::new(1.0, 0.72, 0.25, 0.95),
            minute: ConfigColour::new(0.95, 0.95, 0.95, 0.85),
            second: ConfigColour::new(0.9, 0.25, 0.25, 0.95),
            centre: ConfigColour::new(0.95, 0.95, 0.95, 0.9),
            dot: ConfigColour::new(0.95, 0.95, 0.95, 0.6),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppletColours {
    pub volume: ConfigColour,
    pub brightness: ConfigColour,
}

impl Default for AppletColours {
    fn default() -> Self {
        Self {
            volume: ConfigColour::new(0.54, 0.71, 0.97, 1.0),
            brightness: ConfigColour::new(0.98, 0.89, 0.33, 1.0),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppearanceConfig {
    pub disc: ConfigColour,
    pub unfilled: ConfigColour,
    pub ring_thickness: f64,
    pub backdrop: ConfigColour,
    pub debug_fill: bool,
    pub text_shadow: TextShadow,
    pub glyph_colour: ConfigColour,
    pub pct_text_colour: ConfigColour,
    pub uptime_text_colour: ConfigColour,
    pub disabled_disc: ConfigColour,
    pub disabled_glyph: ConfigColour,
    pub icons: IconsConfig,
    pub ring_colours: AppletColours,
    pub menu: MenuConfig,
    pub clock: ClockConfig,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            disc: ConfigColour::new(0.04, 0.05, 0.07, 0.45),
            unfilled: ConfigColour::new(0.9, 0.9, 0.9, 0.25),
            ring_thickness: 2.5,
            backdrop: ConfigColour::new(0.04, 0.05, 0.07, 0.35),
            debug_fill: false,
            text_shadow: TextShadow::default(),
            glyph_colour: ConfigColour::new(0.94, 0.94, 0.94, 0.92),
            pct_text_colour: ConfigColour::new(1.0, 1.0, 1.0, 1.0),
            uptime_text_colour: ConfigColour::new(0.9, 0.9, 0.9, 1.0),
            disabled_disc: ConfigColour::new(0.04, 0.05, 0.07, 0.3),
            disabled_glyph: ConfigColour::new(0.6, 0.6, 0.6, 0.7),
            icons: IconsConfig::default(),
            ring_colours: AppletColours::default(),
            menu: MenuConfig::default(),
            clock: ClockConfig::default(),
        }
    }
}

/// Slice configuration. Unknown fields from an app config file are ignored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SliceConfig {
    pub layout: LayoutConfig,
    pub fonts: FontsConfig,
    pub appearance: AppearanceConfig,
}

impl SliceConfig {
    /// Parse a dock config document, keeping defaults for omitted fields.
    pub fn from_json(text: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(text)
    }

    /// Available width on the strip after the backdrop compensation is on.
    pub fn effective_disc_alpha(&self) -> f64 {
        (self.appearance.disc.alpha - self.appearance.backdrop.alpha).clamp(0.0, 1.0)
    }

    /// Backdrop lift colour painted over the strip behind the applets.
    pub fn backdrop_lift(&self) -> Paint {
        Paint::new(
            self.appearance.unfilled.rgb[0],
            self.appearance.unfilled.rgb[1],
            self.appearance.unfilled.rgb[2],
            self.effective_disc_alpha() / 2.0,
        )
    }

    pub fn disc_paint(&self) -> Paint {
        Paint::new(
            self.appearance.disc.rgb[0],
            self.appearance.disc.rgb[1],
            self.appearance.disc.rgb[2],
            self.effective_disc_alpha(),
        )
    }

    pub fn backdrop_paint(&self) -> Paint {
        self.appearance.backdrop.paint()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_shipped_dock_values() {
        let config = SliceConfig::default();
        assert_eq!(config.layout.icon_size, 34.0);
        assert_eq!(config.layout.pill_height, 140.0);
        assert_eq!(config.layout.spacing, 6.0);
        assert_eq!(config.fonts.family, "JetBrainsMono Nerd Font");
        assert_eq!(config.appearance.ring_thickness, 2.5);
        assert_eq!(config.appearance.clock.mode, ClockMode::Digital);
        assert_eq!(config.appearance.clock.digital_layout, ClockLayout::Stacked);
        assert_eq!(config.appearance.clock.minor_ticks_per_gap, 3);
        assert_eq!(config.appearance.menu.width, 320.0);
        assert_eq!(config.appearance.menu.corner_radius, 14.0);
        assert_eq!(config.appearance.menu.row_height, 40.0);
        assert_eq!(config.appearance.menu.max_rows, 7);
    }

    #[test]
    fn partial_json_overrides_only_named_keys() {
        let config = SliceConfig::from_json(
            r#"{
                "layout": {"iconSize": 20},
                "appearance": {
                    "clock": {"mode": "analogue", "digitalLayout": "one-line"},
                    "menu": {"rowHeight": 32, "maxRows": 5},
                    "icons": {"overflow": "x"}
                }
            }"#,
        )
        .unwrap();
        assert_eq!(config.layout.icon_size, 20.0);
        assert_eq!(config.layout.pill_height, 140.0);
        assert_eq!(config.appearance.clock.mode, ClockMode::Analogue);
        assert_eq!(config.appearance.clock.digital_layout, ClockLayout::OneLine);
        assert_eq!(config.appearance.menu.row_height, 32.0);
        assert_eq!(config.appearance.menu.max_rows, 5);
        assert_eq!(config.appearance.menu.width, 320.0);
        assert_eq!(config.appearance.icons.overflow, "x");
        assert_eq!(config.appearance.icons.volume_high, "\u{f028}");
        assert_eq!(config.appearance.clock.text.alpha, 0.9);
    }

    #[test]
    fn strip_width_and_slot_origin_follow_layout() {
        let layout = LayoutConfig::default();
        assert_eq!(layout.strip_width(0), 0.0);
        assert_eq!(layout.strip_width(1), 34.0);
        assert_eq!(layout.strip_width(3), 114.0);
        assert_eq!(layout.slot_x(0), 0.0);
        assert_eq!(layout.slot_x(1), 40.0);
        assert_eq!(layout.slot_x(2), 80.0);
    }

    #[test]
    fn backdrop_compensation_subtracts_backdrop_alpha() {
        let config = SliceConfig::default();
        assert!((config.effective_disc_alpha() - 0.1).abs() < 1e-12);
        let lift = config.backdrop_lift();
        assert!((lift.a - 0.05).abs() < 1e-12);
        assert!((lift.r - 0.9).abs() < 1e-12);
        let disc = config.disc_paint();
        assert!((disc.a - 0.1).abs() < 1e-12);
        assert!((disc.r - 0.04).abs() < 1e-12);
    }
}
