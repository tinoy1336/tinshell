//! Keyboard colour tokens and the dynamic stylesheet text.

use serde_json::Value;
use tinshell_config::ConfigStore;
use tinshell_draw::Paint;
use tinshell_theme::Theme;

use crate::geometry::{KEY_FONT_SIZE, KEY_RADIUS, js_round};

const DEFAULT_PANEL_RGB: [f64; 3] = [0.09, 0.1, 0.13];
const DEFAULT_PANEL_ALPHA: f64 = 0.72;
const DEFAULT_KEY_RGB: [f64; 3] = [0.17, 0.18, 0.23];
const DEFAULT_KEY_ALPHA: f64 = 0.9;
const DEFAULT_KEY_ACTION_RGB: [f64; 3] = [0.12, 0.13, 0.17];
const DEFAULT_KEY_ACTION_ALPHA: f64 = 0.9;
const DEFAULT_KEY_PRESSED_RGB: [f64; 3] = [0.33, 0.38, 0.52];
const DEFAULT_KEY_PRESSED_ALPHA: f64 = 0.95;
const DEFAULT_TEXT_RGB: [f64; 3] = [0.92, 0.93, 0.95];
const DEFAULT_TEXT_ALPHA: f64 = 1.0;

/// Key interaction state used to pick colours and brightness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct KeyVisualState {
    pub hovered: bool,
    pub pressed: bool,
    pub shift_active: bool,
}

/// Colour and text tokens for the keyboard window.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyboardStyle {
    pub panel: Paint,
    pub key: Paint,
    pub key_action: Paint,
    pub key_pressed: Paint,
    pub text: Paint,
    pub panel_radius: f64,
    pub key_radius: f64,
    pub key_font_size: f64,
    pub font_family: String,
    pub blur_radius: f64,
}

impl KeyboardStyle {
    /// Tokens from the shipped config defaults.
    pub fn defaults() -> Self {
        Self::from_value(&crate::config::defaults())
    }

    /// Tokens from a live keyboard config store.
    pub fn from_config(config: &ConfigStore) -> Self {
        Self::from_value(config.all())
    }

    /// Tokens from a config document, falling back to the shipped defaults.
    pub fn from_value(root: &Value) -> Self {
        let theme = Theme::builtin();
        Self {
            panel: paint_from_value(
                root,
                "appearance.panel",
                DEFAULT_PANEL_RGB,
                DEFAULT_PANEL_ALPHA,
            ),
            key: paint_from_value(root, "appearance.key", DEFAULT_KEY_RGB, DEFAULT_KEY_ALPHA),
            key_action: paint_from_value(
                root,
                "appearance.keyAction",
                DEFAULT_KEY_ACTION_RGB,
                DEFAULT_KEY_ACTION_ALPHA,
            ),
            key_pressed: paint_from_value(
                root,
                "appearance.keyPressed",
                DEFAULT_KEY_PRESSED_RGB,
                DEFAULT_KEY_PRESSED_ALPHA,
            ),
            text: paint_from_value(
                root,
                "appearance.text",
                DEFAULT_TEXT_RGB,
                DEFAULT_TEXT_ALPHA,
            ),
            panel_radius: theme.panel_radius,
            key_radius: KEY_RADIUS,
            key_font_size: KEY_FONT_SIZE,
            font_family: theme.font_family,
            blur_radius: theme.blur,
        }
    }

    /// Unfiltered background and label colours for one key in its visual state.
    pub fn key_base_colours(&self, is_action: bool, state: KeyVisualState) -> (Paint, Paint) {
        let background = if state.pressed || state.shift_active {
            self.key_pressed
        } else if is_action {
            self.key_action
        } else {
            self.key
        };
        (background, self.text)
    }

    /// Brightness filter factor for one key state.
    pub fn key_brightness(state: KeyVisualState) -> f64 {
        if state.shift_active {
            1.5
        } else if state.pressed {
            1.4
        } else if state.hovered {
            1.15
        } else {
            1.0
        }
    }

    /// Background and label colours for one key in its current visual state.
    pub fn key_colours(&self, is_action: bool, state: KeyVisualState) -> (Paint, Paint) {
        let (background, text) = self.key_base_colours(is_action, state);
        let brightness = Self::key_brightness(state);
        (brighten(background, brightness), brighten(text, brightness))
    }
}

fn paint_from_value(
    root: &Value,
    section: &str,
    fallback_rgb: [f64; 3],
    fallback_alpha: f64,
) -> Paint {
    let rgb = rgb_at(root, &format!("{section}.rgb"), fallback_rgb);
    let alpha = number_at(root, &format!("{section}.alpha"), fallback_alpha);
    let red = js_round(rgb[0].clamp(0.0, 1.0) * 255.0) as u8;
    let green = js_round(rgb[1].clamp(0.0, 1.0) * 255.0) as u8;
    let blue = js_round(rgb[2].clamp(0.0, 1.0) * 255.0) as u8;
    Paint::from_rgb8(red, green, blue, alpha.clamp(0.0, 1.0))
}

fn rgb_at(root: &Value, path: &str, fallback: [f64; 3]) -> [f64; 3] {
    let Some(Value::Array(items)) = tinshell_config::dotted_get(root, path) else {
        return fallback;
    };
    if items.len() != 3 {
        return fallback;
    }
    let mut out = [0.0; 3];
    for (index, item) in items.iter().enumerate() {
        let Some(value) = item.as_f64() else {
            return fallback;
        };
        if !value.is_finite() {
            return fallback;
        }
        out[index] = value;
    }
    out
}

fn number_at(root: &Value, path: &str, fallback: f64) -> f64 {
    tinshell_config::dotted_get(root, path)
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
        .unwrap_or(fallback)
}

fn brighten(paint: Paint, factor: f64) -> Paint {
    if factor == 1.0 {
        return paint;
    }
    Paint::new(
        (paint.r * factor).clamp(0.0, 1.0),
        (paint.g * factor).clamp(0.0, 1.0),
        (paint.b * factor).clamp(0.0, 1.0),
        paint.a,
    )
}

fn js_number_string(value: f64) -> String {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 1.0e15 {
        return format!("{}", value as i64);
    }
    serde_json::Number::from_f64(value)
        .map(|number| number.to_string())
        .unwrap_or_else(|| value.to_string())
}

fn rgba_css(root: &Value, section: &str, fallback_rgb: [f64; 3], fallback_alpha: f64) -> String {
    let rgb = rgb_at(root, &format!("{section}.rgb"), fallback_rgb);
    let alpha = number_at(root, &format!("{section}.alpha"), fallback_alpha);
    let red = js_round(rgb[0] * 255.0) as i64;
    let green = js_round(rgb[1] * 255.0) as i64;
    let blue = js_round(rgb[2] * 255.0) as i64;
    format!("rgba({red}, {green}, {blue}, {})", js_number_string(alpha))
}

/// Dynamic stylesheet text built from `appearance.*`.
pub fn dynamic_css(config: &ConfigStore) -> String {
    dynamic_css_from_value(config.all())
}

/// Dynamic stylesheet text for a config document value.
pub fn dynamic_css_from_value(root: &Value) -> String {
    let panel = rgba_css(
        root,
        "appearance.panel",
        DEFAULT_PANEL_RGB,
        DEFAULT_PANEL_ALPHA,
    );
    let key = rgba_css(root, "appearance.key", DEFAULT_KEY_RGB, DEFAULT_KEY_ALPHA);
    let key_action = rgba_css(
        root,
        "appearance.keyAction",
        DEFAULT_KEY_ACTION_RGB,
        DEFAULT_KEY_ACTION_ALPHA,
    );
    let key_pressed = rgba_css(
        root,
        "appearance.keyPressed",
        DEFAULT_KEY_PRESSED_RGB,
        DEFAULT_KEY_PRESSED_ALPHA,
    );
    let text = rgba_css(
        root,
        "appearance.text",
        DEFAULT_TEXT_RGB,
        DEFAULT_TEXT_ALPHA,
    );
    format!(
        "\n/* ── keyboard dynamic tokens (config.appearance.*) ── */\nwindow.keyboard-main .keyboard-root {{\n  background: {panel};\n  /* The frost: the compositor blurs a widget's region only when its\n     stylesheet asks for a background effect. */\n  backdrop-filter: blur(var(--tinshell-blur));\n}}\nwindow.keyboard-main .keycap {{\n  background: {key};\n  color: {text};\n}}\nwindow.keyboard-main .keycap.action {{\n  background: {key_action};\n}}\nwindow.keyboard-main .keycap:active,\nwindow.keyboard-main .keycap.pressed,\nwindow.keyboard-main .keycap.shift-active {{\n  background: {key_pressed};\n  color: {text};\n}}\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn default_tokens_round_channels_to_eight_bit_rgba() {
        let style = KeyboardStyle::defaults();
        assert_eq!(style.panel, Paint::from_rgb8(23, 26, 33, 0.72));
        assert_eq!(style.key, Paint::from_rgb8(43, 46, 59, 0.9));
        assert_eq!(style.key_action, Paint::from_rgb8(31, 33, 43, 0.9));
        assert_eq!(style.key_pressed, Paint::from_rgb8(84, 97, 133, 0.95));
        assert_eq!(style.text, Paint::from_rgb8(235, 237, 242, 1.0));
        assert_eq!(style.panel_radius, 14.0);
        assert_eq!(style.key_radius, 10.0);
        assert_eq!(style.key_font_size, 20.0);
        assert_eq!(style.font_family, "JetBrainsMono Nerd Font");
        assert_eq!(style.blur_radius, 20.0);
    }

    #[test]
    fn custom_values_override_tokens_and_css_uses_rounded_channels() {
        let root = json!({
            "appearance": {
                "panel": {"rgb": [0.0, 0.5, 1.0], "alpha": 0.5},
                "key": {"rgb": [1.0, 0.0, 0.0], "alpha": 0.8},
                "keyAction": {"rgb": [0.2, 0.4, 0.6], "alpha": 0.75},
                "keyPressed": {"rgb": [0.5, 0.5, 0.5], "alpha": 1.0},
                "text": {"rgb": [1.0, 1.0, 1.0], "alpha": 1.0}
            }
        });
        let style = KeyboardStyle::from_value(&root);
        assert_eq!(style.panel, Paint::from_rgb8(0, 128, 255, 0.5));
        assert_eq!(style.key, Paint::from_rgb8(255, 0, 0, 0.8));
        let css = dynamic_css_from_value(&root);
        assert!(css.starts_with("\n/* ── keyboard dynamic tokens"));
        assert!(css.contains("background: rgba(0, 128, 255, 0.5);"));
        assert!(css.contains("background: rgba(255, 0, 0, 0.8);"));
        assert!(css.contains("background: rgba(51, 102, 153, 0.75);"));
        assert!(css.contains("backdrop-filter: blur(var(--tinshell-blur));"));
    }

    #[test]
    fn default_dynamic_css_is_stable() {
        let css = dynamic_css_from_value(&crate::config::defaults());
        assert_eq!(
            css,
            "\n/* ── keyboard dynamic tokens (config.appearance.*) ── */\nwindow.keyboard-main .keyboard-root {\n  background: rgba(23, 26, 33, 0.72);\n  /* The frost: the compositor blurs a widget's region only when its\n     stylesheet asks for a background effect. */\n  backdrop-filter: blur(var(--tinshell-blur));\n}\nwindow.keyboard-main .keycap {\n  background: rgba(43, 46, 59, 0.9);\n  color: rgba(235, 237, 242, 1);\n}\nwindow.keyboard-main .keycap.action {\n  background: rgba(31, 33, 43, 0.9);\n}\nwindow.keyboard-main .keycap:active,\nwindow.keyboard-main .keycap.pressed,\nwindow.keyboard-main .keycap.shift-active {\n  background: rgba(84, 97, 133, 0.95);\n  color: rgba(235, 237, 242, 1);\n}\n"
        );
    }

    #[test]
    fn key_brightness_matches_state_precedence() {
        assert_eq!(
            KeyboardStyle::key_brightness(KeyVisualState::default()),
            1.0
        );
        assert_eq!(
            KeyboardStyle::key_brightness(KeyVisualState {
                hovered: true,
                ..Default::default()
            }),
            1.15
        );
        assert_eq!(
            KeyboardStyle::key_brightness(KeyVisualState {
                hovered: true,
                pressed: true,
                shift_active: false,
            }),
            1.4
        );
        assert_eq!(
            KeyboardStyle::key_brightness(KeyVisualState {
                pressed: true,
                shift_active: true,
                ..Default::default()
            }),
            1.5
        );
    }

    #[test]
    fn key_colours_follow_pressed_and_shift_precedence() {
        let style = KeyboardStyle::defaults();
        let (base, text) = style.key_colours(false, KeyVisualState::default());
        assert_eq!(base, style.key);
        assert_eq!(text, style.text);
        let (hover, _) = style.key_colours(
            false,
            KeyVisualState {
                hovered: true,
                ..Default::default()
            },
        );
        assert_eq!(hover.r, (style.key.r * 1.15).clamp(0.0, 1.0));
        let (action, _) = style.key_colours(true, KeyVisualState::default());
        assert_eq!(action, style.key_action);
        let (pressed, _) = style.key_colours(
            true,
            KeyVisualState {
                hovered: true,
                pressed: true,
                shift_active: false,
            },
        );
        assert_eq!(pressed.r, (style.key_pressed.r * 1.4).clamp(0.0, 1.0));
        let (shift, _) = style.key_colours(
            false,
            KeyVisualState {
                hovered: true,
                pressed: true,
                shift_active: true,
            },
        );
        assert_eq!(shift.r, (style.key_pressed.r * 1.5).clamp(0.0, 1.0));
    }

    #[test]
    fn invalid_values_fall_back_to_defaults() {
        let root = json!({
            "appearance": {
                "panel": {"rgb": [1.0], "alpha": "bad"}
            }
        });
        let style = KeyboardStyle::from_value(&root);
        assert_eq!(style.panel, KeyboardStyle::defaults().panel);
    }
}
