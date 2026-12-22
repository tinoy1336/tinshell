//! Appearance tokens resolved from the notifications config.

use serde_json::Value;
use tinshell_config::ConfigStore;

/// Straight-alpha colour with 0..1 channels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

impl Rgba {
    pub const fn new(r: f64, g: f64, b: f64, a: f64) -> Self {
        Self { r, g, b, a }
    }

    pub fn from_rgb8(r: u8, g: u8, b: u8, a: f64) -> Self {
        Self {
            r: f64::from(r) / 255.0,
            g: f64::from(g) / 255.0,
            b: f64::from(b) / 255.0,
            a,
        }
    }

    pub const fn with_alpha(self, a: f64) -> Self {
        Self { a, ..self }
    }

    pub fn scaled(self, factor: f64) -> Self {
        Self {
            r: (self.r * factor).clamp(0.0, 1.0),
            g: (self.g * factor).clamp(0.0, 1.0),
            b: (self.b * factor).clamp(0.0, 1.0),
            a: self.a,
        }
    }
}

/// Parse `#rrggbb` with the supplied alpha.
pub fn parse_hex(hex: &str, alpha: f64) -> Option<Rgba> {
    let trimmed = hex.trim().strip_prefix('#').unwrap_or(hex.trim());
    if trimmed.len() != 6 || !trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let value = u32::from_str_radix(trimmed, 16).ok()?;
    Some(Rgba::from_rgb8(
        ((value >> 16) & 0xff) as u8,
        ((value >> 8) & 0xff) as u8,
        (value & 0xff) as u8,
        alpha,
    ))
}

/// Parse an `#rrggbb`, `rgb(...)` or `rgba(...)` colour string.
pub fn parse_colour(text: &str, fallback_alpha: f64) -> Option<Rgba> {
    let value = text.trim();
    if value.starts_with('#') {
        return parse_hex(value, 1.0);
    }
    let lower = value.to_ascii_lowercase();
    let inner = lower
        .strip_prefix("rgba(")
        .or_else(|| lower.strip_prefix("rgb("))?
        .strip_suffix(')')?;
    let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
    if parts.len() != 3 && parts.len() != 4 {
        return None;
    }
    let r: f64 = parts[0].parse().ok()?;
    let g: f64 = parts[1].parse().ok()?;
    let b: f64 = parts[2].parse().ok()?;
    let a = if parts.len() == 4 {
        parts[3].parse().ok()?
    } else {
        fallback_alpha
    };
    Some(Rgba::new(
        r / 255.0,
        g / 255.0,
        b / 255.0,
        a.clamp(0.0, 1.0),
    ))
}

/// Factor applied to the card colour for the critical tier.
pub const CRITICAL_DARKEN: f64 = 0.7;
/// Accent tint alpha of the critical glow.
pub const CRITICAL_GLOW_ALPHA: f64 = 0.22;
/// Hover halo core alpha for centre control glyphs.
pub const CONTROL_GLOW_ALPHA: f64 = 0.22;

/// Resolved notification style values.
#[derive(Debug, Clone, PartialEq)]
pub struct NotificationStyle {
    pub card_rgb: [u8; 3],
    pub card_alpha: f64,
    pub card_alpha_critical: f64,
    pub radius: f64,
    pub ink: Rgba,
    pub muted: Rgba,
    pub accent: Rgba,
    pub hover_bg: Rgba,
    pub focus_bg: Rgba,
    pub close_bg: Rgba,
    pub close_bg_hover: Rgba,
    pub action_bg: Rgba,
    pub icon_size: f64,
    pub thumbnail_size: f64,
    pub body_image_radius: f64,
    pub summary_font_size: f64,
    pub body_font_size: f64,
    pub time_font_size: f64,
    pub hide_on_action: bool,
    pub transition_ms: f64,
    pub collapse_ms: f64,
    pub popup_width: f64,
    pub popup_spacing: f64,
    pub popup_max_visible: usize,
    pub popup_timeout_s: f64,
    pub popup_timeout_low_s: f64,
    pub popup_timeout_critical_s: f64,
    pub centre_width: f64,
    pub centre_min_height: f64,
    pub centre_max_height: f64,
    pub grouping_enabled: bool,
    pub code_apps: Vec<String>,
    pub code_strong: Vec<String>,
    pub code_weak: Vec<String>,
    pub code_context: Vec<String>,
}

impl NotificationStyle {
    /// Resolve tokens from the live config tree.
    pub fn from_config(config: &ConfigStore) -> Self {
        let get = |path: &str| config.get(path).cloned();
        let rgb = get("appearance.cardRgb")
            .and_then(|value| value.as_array().cloned())
            .map(|values| {
                let channel = |index: usize| {
                    values
                        .get(index)
                        .and_then(Value::as_u64)
                        .unwrap_or(0)
                        .min(255) as u8
                };
                [channel(0), channel(1), channel(2)]
            })
            .unwrap_or([10, 12, 17]);
        let colour = |path: &str, fallback: Rgba| {
            get(path)
                .and_then(|value| value.as_str().map(str::to_string))
                .and_then(|text| parse_colour(&text, fallback.a))
                .unwrap_or(fallback)
        };
        let number =
            |path: &str, fallback: f64| get(path).and_then(|v| v.as_f64()).unwrap_or(fallback);
        let integer = |path: &str, fallback: f64| {
            get(path)
                .and_then(|v| v.as_u64().map(|n| n as f64).or_else(|| v.as_f64()))
                .unwrap_or(fallback)
        };
        let boolean =
            |path: &str, fallback: bool| get(path).and_then(|v| v.as_bool()).unwrap_or(fallback);
        let strings = |path: &str| {
            get(path)
                .and_then(|v| v.as_array().cloned())
                .map(|items| {
                    items
                        .into_iter()
                        .filter_map(|item| item.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default()
        };
        let max_visible = integer("popup.maxVisible", 5.0).max(1.0) as usize;
        Self {
            card_rgb: rgb,
            card_alpha: number("appearance.cardAlpha", 0.5),
            card_alpha_critical: number("appearance.cardAlphaCritical", 0.62),
            radius: integer("appearance.radius", 14.0),
            ink: colour("appearance.ink", Rgba::from_rgb8(230, 230, 230, 1.0)),
            muted: colour("appearance.muted", Rgba::from_rgb8(166, 166, 166, 1.0)),
            accent: colour("appearance.accent", Rgba::from_rgb8(138, 181, 247, 1.0)),
            hover_bg: colour("appearance.hoverBg", Rgba::new(1.0, 1.0, 1.0, 0.10)),
            focus_bg: colour("appearance.focusBg", Rgba::from_rgb8(10, 12, 17, 0.72)),
            close_bg: colour("appearance.closeBg", Rgba::new(1.0, 1.0, 1.0, 0.10)),
            close_bg_hover: colour("appearance.closeBgHover", Rgba::new(1.0, 1.0, 1.0, 0.18)),
            action_bg: colour("appearance.actionBg", Rgba::new(1.0, 1.0, 1.0, 0.08)),
            icon_size: integer("appearance.iconSize", 48.0),
            thumbnail_size: integer("appearance.thumbnailSize", 80.0),
            body_image_radius: integer("appearance.bodyImageRadius", 12.0),
            summary_font_size: integer("appearance.summaryFontSize", 14.0),
            body_font_size: integer("appearance.bodyFontSize", 13.0),
            time_font_size: integer("appearance.timeFontSize", 14.0),
            hide_on_action: boolean("behaviour.hideOnAction", true),
            transition_ms: integer("timing.transitionMs", 200.0),
            collapse_ms: integer("timing.collapseMs", 400.0),
            popup_width: integer("popup.width", 360.0),
            popup_spacing: integer("popup.spacing", 8.0),
            popup_max_visible: max_visible,
            popup_timeout_s: number("popup.timeout", 15.0),
            popup_timeout_low_s: number("popup.timeoutLow", 8.0),
            popup_timeout_critical_s: number("popup.timeoutCritical", 0.0),
            centre_width: integer("centre.width", 500.0),
            centre_min_height: integer("centre.minHeight", 220.0),
            centre_max_height: integer("centre.maxHeight", 600.0),
            grouping_enabled: boolean("grouping.enabled", true),
            code_apps: strings("code.apps"),
            code_strong: strings("code.keywords.strong"),
            code_weak: strings("code.keywords.weak"),
            code_context: strings("code.keywords.context"),
        }
    }

    /// Card fill for the urgency tier.
    pub fn card_fill(&self, critical: bool) -> Rgba {
        if critical {
            let dark = self
                .card_rgb
                .map(|c| (f64::from(c) * CRITICAL_DARKEN).round().clamp(0.0, 255.0) as u8);
            Rgba::from_rgb8(dark[0], dark[1], dark[2], self.card_alpha_critical)
        } else {
            Rgba::from_rgb8(
                self.card_rgb[0],
                self.card_rgb[1],
                self.card_rgb[2],
                self.card_alpha,
            )
        }
    }

    /// Popup expiry in seconds for one urgency tier.
    pub fn timeout_seconds(&self, urgency: tinshell_services::Urgency) -> f64 {
        match urgency {
            tinshell_services::Urgency::Critical => self.popup_timeout_critical_s,
            tinshell_services::Urgency::Low => self.popup_timeout_low_s,
            tinshell_services::Urgency::Normal => self.popup_timeout_s,
        }
    }

    /// Popup timeout in milliseconds; zero or negative means sticky.
    pub fn timeout_ms(&self, urgency: tinshell_services::Urgency) -> Option<u64> {
        let seconds = self.timeout_seconds(urgency);
        (seconds > 0.0).then(|| (seconds * 1000.0).round() as u64)
    }

    /// Theme faint ink colour for the scrollbar thumb.
    pub fn ink_faint(&self) -> Rgba {
        Rgba::new(1.0, 1.0, 1.0, 0.25)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_config::ConfigStore;

    fn store() -> ConfigStore {
        ConfigStore::new(
            "/tmp/finn-style-test-never-written.json",
            crate::config::schema(),
            crate::config::defaults(),
        )
    }

    #[test]
    fn default_style_tokens_match_shipped_appearance() {
        let style = NotificationStyle::from_config(&store());
        assert_eq!(style.card_rgb, [10, 12, 17]);
        assert_eq!(style.card_alpha, 0.5);
        assert_eq!(style.card_alpha_critical, 0.62);
        assert_eq!(style.radius, 14.0);
        assert_eq!(style.ink, Rgba::from_rgb8(230, 230, 230, 1.0));
        assert_eq!(style.muted, Rgba::from_rgb8(166, 166, 166, 1.0));
        assert_eq!(style.accent, Rgba::from_rgb8(138, 181, 247, 1.0));
        assert_eq!(style.icon_size, 48.0);
        assert_eq!(style.thumbnail_size, 80.0);
        assert_eq!(style.body_image_radius, 12.0);
        assert_eq!(style.summary_font_size, 14.0);
        assert_eq!(style.body_font_size, 13.0);
        assert_eq!(style.time_font_size, 14.0);
        assert_eq!(style.hover_bg, Rgba::new(1.0, 1.0, 1.0, 0.10));
        assert_eq!(style.action_bg, Rgba::new(1.0, 1.0, 1.0, 0.08));
    }

    #[test]
    fn configured_radius_overrides_the_default_card_corner_token() {
        let mut defaults = crate::config::defaults();
        defaults["appearance"]["radius"] = serde_json::json!(18);
        let style = NotificationStyle::from_config(&ConfigStore::new(
            "/tmp/finn-style-radius-test-never-written.json",
            crate::config::schema(),
            defaults,
        ));
        assert_eq!(style.radius, 18.0);
    }

    #[test]
    fn colour_parser_accepts_hex_rgb_and_rgba() {
        assert_eq!(
            parse_colour("#010203", 1.0),
            Some(Rgba::from_rgb8(1, 2, 3, 1.0))
        );
        let rgba = parse_colour("rgba(255, 255, 255, 0.10)", 1.0).unwrap();
        assert!((rgba.r - 1.0).abs() < 1e-9);
        assert!((rgba.a - 0.10).abs() < 1e-9);
        let rgb = parse_colour("rgb(0, 128, 255)", 0.5).unwrap();
        assert!((rgb.g - 128.0 / 255.0).abs() < 1e-9);
        assert_eq!(parse_colour("not-a-colour", 1.0), None);
    }

    #[test]
    fn critical_fill_darkens_and_uses_critical_alpha() {
        let style = NotificationStyle::from_config(&store());
        let fill = style.card_fill(true);
        assert_eq!((fill.r * 255.0).round() as u8, 7);
        assert_eq!((fill.g * 255.0).round() as u8, 8);
        assert_eq!((fill.b * 255.0).round() as u8, 12);
        assert_eq!(fill.a, 0.62);
    }

    #[test]
    fn timeout_defaults_follow_shipped_values() {
        let style = NotificationStyle::from_config(&store());
        let urgency = tinshell_services::Urgency::Normal;
        assert_eq!(style.timeout_ms(urgency), Some(15_000));
        assert_eq!(
            style.timeout_ms(tinshell_services::Urgency::Low),
            Some(8_000)
        );
        assert_eq!(style.timeout_ms(tinshell_services::Urgency::Critical), None);
    }
}
