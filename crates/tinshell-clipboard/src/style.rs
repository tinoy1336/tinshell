//! Clipboard picker appearance tokens derived from the app config.

use crate::capture::CaptureSettings;
use serde_json::Value;
use tinshell_config::ConfigStore;
use tinshell_draw::Paint;
use tinshell_theme::Theme;
use tinshell_ui::UiStyle;

/// Picker colours, radii and window bounds resolved from config.
#[derive(Debug, Clone, PartialEq)]
pub struct ClipboardStyle {
    pub font_family: String,
    pub body_size: f64,
    pub card: Paint,
    pub radius: f64,
    pub row_radius: f64,
    pub ink: Paint,
    pub ink_emphasis: Paint,
    pub muted: Paint,
    pub accent: Paint,
    pub hover_bg: Paint,
    pub focus_bg: Paint,
    pub pin_badge: Paint,
    pub timestamp: Paint,
    pub selected_timestamp: Paint,
    pub scrollbar: Paint,
    pub width_fraction: f64,
    pub max_width: f64,
    pub max_height: f64,
    pub persist_images: bool,
    pub max_entries: usize,
}

fn get<'a>(config: &'a ConfigStore, path: &str) -> Option<&'a Value> {
    config.get(path)
}

fn get_bool(config: &ConfigStore, path: &str, fallback: bool) -> bool {
    get(config, path)
        .and_then(Value::as_bool)
        .unwrap_or(fallback)
}

fn get_f64(config: &ConfigStore, path: &str, fallback: f64) -> f64 {
    get(config, path)
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
        .unwrap_or(fallback)
}

fn get_usize(config: &ConfigStore, path: &str, fallback: usize) -> usize {
    get(config, path)
        .and_then(Value::as_u64)
        .map(|value| value as usize)
        .unwrap_or(fallback)
}

fn get_string(config: &ConfigStore, path: &str, fallback: &str) -> String {
    get(config, path)
        .and_then(Value::as_str)
        .unwrap_or(fallback)
        .to_string()
}

/// Parse a hex or rgb/rgba CSS colour. Returns None for unsupported syntax.
pub fn parse_css_colour(raw: &str) -> Option<Paint> {
    let text = raw.trim();
    if let Some(hex) = text.strip_prefix('#') {
        if hex.len() == 6 && hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            return Some(Paint::from_rgb8(r, g, b, 1.0));
        }
        return None;
    }
    let lower = text.to_ascii_lowercase();
    let (body, alpha_default) = if let Some(rest) = lower.strip_prefix("rgba(") {
        (rest.strip_suffix(')')?, false)
    } else if let Some(rest) = lower.strip_prefix("rgb(") {
        (rest.strip_suffix(')')?, true)
    } else {
        return None;
    };
    let parts: Vec<&str> = body.split(',').map(str::trim).collect();
    let expected_parts = if alpha_default { 3 } else { 4 };
    if parts.len() != expected_parts {
        return None;
    }
    let r: u8 = parts[0].parse().ok()?;
    let g: u8 = parts[1].parse().ok()?;
    let b: u8 = parts[2].parse().ok()?;
    let alpha = if alpha_default {
        1.0
    } else {
        parts[3].parse::<f64>().ok()?
    };
    if !(0.0..=1.0).contains(&alpha) {
        return None;
    }
    Some(Paint::from_rgb8(r, g, b, alpha))
}

impl ClipboardStyle {
    /// Capture limits read without resolving the full picker style.
    pub fn capture_settings(config: &ConfigStore) -> CaptureSettings {
        CaptureSettings {
            persist_images: get_bool(config, "persistImages", true),
            max_entries: get_usize(config, "maxEntries", 100).max(1),
        }
    }

    /// Resolve appearance tokens and window bounds from the config store.
    pub fn from_config(config: &ConfigStore) -> Self {
        let capture = Self::capture_settings(config);
        let theme = Theme::builtin();
        let ui = UiStyle::builtin();
        let rgb = get(config, "appearance.cardRgb")
            .and_then(Value::as_array)
            .and_then(|items| {
                let values: Option<Vec<u8>> = items
                    .iter()
                    .map(|item| item.as_u64().and_then(|n| u8::try_from(n).ok()))
                    .collect();
                let values = values?;
                (values.len() == 3).then_some([values[0], values[1], values[2]])
            })
            .unwrap_or([10, 12, 17]);
        let card_alpha = get_f64(config, "appearance.cardAlpha", 0.5).clamp(0.0, 1.0);
        let radius = get_f64(config, "appearance.radius", 14.0).clamp(0.0, 64.0);
        let ink = get_string(config, "appearance.ink", "#e6e6e6");
        let muted = get_string(config, "appearance.muted", "#a6a6a6");
        let accent = get_string(config, "appearance.accent", "#8ab5f7");
        let hover_bg = get_string(config, "appearance.hoverBg", "rgba(255, 255, 255, 0.10)");
        let focus_bg = get_string(config, "appearance.focusBg", "rgba(10, 12, 17, 0.72)");
        let fallback_focus = Paint::from(theme.row_selected);
        Self {
            font_family: ui.font_family.clone(),
            body_size: ui.body_size,
            card: Paint::from_rgb8(rgb[0], rgb[1], rgb[2], card_alpha),
            radius,
            row_radius: (radius - 2.0).max(8.0),
            ink: parse_css_colour(&ink).unwrap_or_else(|| Paint::from(theme.ink)),
            ink_emphasis: Paint::from(theme.ink_emphasis),
            muted: parse_css_colour(&muted).unwrap_or_else(|| Paint::from(theme.ink_muted)),
            accent: parse_css_colour(&accent).unwrap_or_else(|| Paint::from(theme.accent)),
            hover_bg: parse_css_colour(&hover_bg)
                .unwrap_or_else(|| Paint::from_rgb8(255, 255, 255, 0.10)),
            focus_bg: parse_css_colour(&focus_bg).unwrap_or(fallback_focus),
            pin_badge: Paint::from_rgb8(166, 166, 166, 0.6),
            timestamp: Paint::from_rgb8(166, 166, 166, 1.0),
            selected_timestamp: Paint::from_rgb8(255, 255, 255, 0.7),
            scrollbar: Paint::from(theme.scrollbar_thumb),
            width_fraction: get_f64(config, "window.width", 0.5).clamp(0.05, 1.0),
            max_width: get_f64(config, "window.maxWidth", 800.0).max(200.0),
            max_height: get_f64(config, "window.maxHeight", 600.0).max(120.0),
            persist_images: capture.persist_images,
            max_entries: capture.max_entries,
        }
    }

    /// Card width for a monitor width, capped by maxWidth and at least 200.
    pub fn card_width(&self, monitor_width: f64) -> f64 {
        let scaled = (monitor_width * self.width_fraction).round();
        scaled.min(self.max_width).max(200.0)
    }

    /// Card height ceiling for a monitor height: config cap up to 90% of the
    /// monitor, at least 120.
    pub fn max_card_height(&self, monitor_height: f64) -> f64 {
        let monitor_cap = (monitor_height * 0.9).round();
        self.max_height.min(monitor_cap).max(120.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;
    use tinshell_paths::{MapEnv, Paths};

    fn paths(dir: &std::path::Path) -> Paths {
        let env = MapEnv::new()
            .with("HOME", dir.join("home").to_string_lossy())
            .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
            .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
            .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
            .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
            .with("XDG_RUNTIME_DIR", dir.join("runtime").to_string_lossy())
            .with("TINSHELL_DEV", "1")
            .with("TINSHELL_VAR_DIR", dir.join("var").to_string_lossy())
            .with("TINSHELL_RUN_DIR", dir.join("run").to_string_lossy())
            .with(
                "TINSHELL_GREETER_DIR",
                dir.join("greeter").to_string_lossy(),
            )
            .with("TINSHELL_SPLASH_DIR", dir.join("splash").to_string_lossy())
            .with(
                "TINSHELL_CRASH_LOG",
                dir.join("crash.log").to_string_lossy(),
            );
        Paths::resolve(&env).unwrap()
    }

    #[test]
    fn defaults_resolve_to_shipped_appearance_tokens() {
        let dir =
            std::env::temp_dir().join(format!("tinshell-clipboard-style-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = config::open(&paths(&dir));
        let style = ClipboardStyle::from_config(&store);
        assert_eq!(style.card, Paint::from_rgb8(10, 12, 17, 0.5));
        assert_eq!(style.radius, 14.0);
        assert_eq!(style.row_radius, 12.0);
        assert_eq!(style.ink, Paint::from_rgb8(230, 230, 230, 1.0));
        assert_eq!(style.muted, Paint::from_rgb8(166, 166, 166, 1.0));
        assert_eq!(style.accent, Paint::from_rgb8(138, 181, 247, 1.0));
        assert_eq!(style.hover_bg, Paint::from_rgb8(255, 255, 255, 0.10));
        assert_eq!(style.focus_bg, Paint::from_rgb8(10, 12, 17, 0.72));
        assert!(style.persist_images);
        assert_eq!(style.max_entries, 100);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn config_overrides_colours_and_window_bounds() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-clipboard-style-override-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = paths(&dir);
        std::fs::create_dir_all(&p.config_dir).unwrap();
        std::fs::write(
            p.config_file("clipboard"),
            r##"{"capture":false,"maxEntries":20,"persistImages":false,"window":{"width":0.25,"maxWidth":300,"maxHeight":240},"appearance":{"cardRgb":[1,2,3],"cardAlpha":0.25,"radius":20,"ink":"#010203","muted":"#040506","accent":"#070809","hoverBg":"rgba(10, 20, 30, 0.5)","focusBg":"#0a0b0c"}}"##,
        )
        .unwrap();
        let store = config::open(&p);
        let style = ClipboardStyle::from_config(&store);
        assert_eq!(style.card, Paint::from_rgb8(1, 2, 3, 0.25));
        assert_eq!(style.radius, 20.0);
        assert_eq!(style.row_radius, 18.0);
        assert_eq!(style.hover_bg, Paint::from_rgb8(10, 20, 30, 0.5));
        assert_eq!(style.focus_bg, Paint::from_rgb8(10, 11, 12, 1.0));
        assert!(!style.persist_images);
        assert_eq!(style.max_entries, 20);
        let capture = ClipboardStyle::capture_settings(&store);
        assert!(!capture.persist_images);
        assert_eq!(capture.max_entries, 20);
        assert_eq!(style.card_width(1280.0), 300.0);
        assert_eq!(style.card_width(400.0), 200.0);
        assert_eq!(style.max_card_height(900.0), 240.0);
        assert_eq!(style.max_card_height(200.0), 180.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn css_colour_parser_rejects_malformed_values() {
        assert!(parse_css_colour("#12345").is_none());
        assert!(parse_css_colour("rgba(1,2,3)").is_none());
        assert!(parse_css_colour("rgb(1,2,3,4)").is_none());
        assert!(parse_css_colour("rgba(1,2,3,2)").is_none());
        assert!(parse_css_colour("var(--x)").is_none());
        assert_eq!(
            parse_css_colour("rgb(1, 2, 3)"),
            Some(Paint::from_rgb8(1, 2, 3, 1.0))
        );
    }
}
