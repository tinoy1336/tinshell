//! Card window colour tokens derived from an app's appearance config.

use tinshell_draw::Paint;

use crate::style::UiStyle;

/// Colour strings from a card app's `appearance` object.
#[derive(Debug, Clone, PartialEq)]
pub struct CardAppearance {
    pub card_colour: String,
    pub card_alpha: f64,
    pub text_colour: String,
    pub accent_colour: String,
    pub hover_colour: String,
    pub selection_colour: String,
    pub font_size: f64,
}

impl Default for CardAppearance {
    fn default() -> Self {
        Self {
            card_colour: "#0a0c11".to_string(),
            card_alpha: 0.5,
            text_colour: "#e6e6e6".to_string(),
            accent_colour: "#8ab5f7".to_string(),
            hover_colour: "rgba(255, 255, 255, 0.08)".to_string(),
            selection_colour: "rgba(138, 181, 247, 0.35)".to_string(),
            font_size: 16.0,
        }
    }
}

/// Resolved paint values for the shared card frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CardPalette {
    pub card: Paint,
    pub ink: Paint,
    pub ink_text: Paint,
    pub ink_icon: Paint,
    pub ink_muted: Paint,
    pub ink_dim: Paint,
    pub accent: Paint,
    pub accent_hover: Paint,
    pub hover: Paint,
    pub selection: Paint,
    pub hairline: Paint,
    pub primary_ink: Paint,
    pub danger: Paint,
    pub font_size: f64,
}

impl CardPalette {
    /// Parse the appearance strings, falling back to the suite style tokens.
    pub fn from_appearance(appearance: &CardAppearance, fallback: &UiStyle) -> Self {
        let ink = parse_colour(&appearance.text_colour, 1.0).unwrap_or(fallback.ink);
        let accent = parse_colour(&appearance.accent_colour, 1.0).unwrap_or(fallback.accent);
        let card =
            parse_colour(&appearance.card_colour, appearance.card_alpha).unwrap_or(fallback.panel);
        let hover = parse_colour(&appearance.hover_colour, 0.08).unwrap_or(fallback.hover);
        let selection =
            parse_colour(&appearance.selection_colour, 0.35).unwrap_or(fallback.selected);
        Self {
            card,
            ink,
            ink_text: ink.with_alpha(0.65),
            ink_icon: ink.with_alpha(0.85),
            ink_muted: ink.with_alpha(0.5),
            ink_dim: ink.with_alpha(0.4),
            accent,
            accent_hover: accent.with_alpha(0.85),
            hover,
            selection,
            hairline: fallback.hairline,
            primary_ink: Paint::from_rgb8(26, 26, 26, 1.0),
            danger: fallback.danger,
            font_size: appearance.font_size,
        }
    }

    /// Palette built from the shared style tokens.
    pub fn from_style(style: &UiStyle) -> Self {
        Self {
            card: style.panel,
            ink: style.ink,
            ink_text: style.ink.with_alpha(0.65),
            ink_icon: style.ink.with_alpha(0.85),
            ink_muted: style.ink_muted,
            ink_dim: style.ink_faint,
            accent: style.accent,
            accent_hover: style.accent.with_alpha(0.85),
            hover: style.hover,
            selection: style.selected,
            hairline: style.hairline,
            primary_ink: Paint::from_rgb8(26, 26, 26, 1.0),
            danger: style.danger,
            font_size: style.body_size,
        }
    }
}

/// Parse `#rrggbb`, `rgb(r, g, b)` or `rgba(r, g, b, a)` into a paint value.
/// The fallback alpha applies to the hex and `rgb()` forms.
pub fn parse_colour(text: &str, default_alpha: f64) -> Option<Paint> {
    let trimmed = text.trim();
    if let Some(hex) = trimmed.strip_prefix('#') {
        if hex.len() != 6 || !hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
            return None;
        }
        let value = u32::from_str_radix(hex, 16).ok()?;
        let r = f64::from(((value >> 16) & 0xff) as u8) / 255.0;
        let g = f64::from(((value >> 8) & 0xff) as u8) / 255.0;
        let b = f64::from((value & 0xff) as u8) / 255.0;
        return Some(Paint::new(r, g, b, default_alpha));
    }
    let (prefix, rest) = trimmed.split_once('(')?;
    let inside = rest.strip_suffix(')')?;
    let parts: Vec<&str> = inside.split(',').map(str::trim).collect();
    match prefix.trim() {
        "rgb" if parts.len() == 3 => {
            let r = parts[0].parse::<f64>().ok()?;
            let g = parts[1].parse::<f64>().ok()?;
            let b = parts[2].parse::<f64>().ok()?;
            if !(0.0..=255.0).contains(&r)
                || !(0.0..=255.0).contains(&g)
                || !(0.0..=255.0).contains(&b)
            {
                return None;
            }
            Some(Paint::new(r / 255.0, g / 255.0, b / 255.0, default_alpha))
        }
        "rgba" if parts.len() == 4 => {
            let r = parts[0].parse::<f64>().ok()?;
            let g = parts[1].parse::<f64>().ok()?;
            let b = parts[2].parse::<f64>().ok()?;
            let a = parts[3].parse::<f64>().ok()?;
            if !(0.0..=255.0).contains(&r)
                || !(0.0..=255.0).contains(&g)
                || !(0.0..=255.0).contains(&b)
                || !(0.0..=1.0).contains(&a)
            {
                return None;
            }
            Some(Paint::new(r / 255.0, g / 255.0, b / 255.0, a))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_draw::Paint;

    fn approx(left: Paint, right: Paint) -> bool {
        (left.r - right.r).abs() < 1e-12
            && (left.g - right.g).abs() < 1e-12
            && (left.b - right.b).abs() < 1e-12
            && (left.a - right.a).abs() < 1e-12
    }

    #[test]
    fn parses_hex_rgb_and_rgba_colours() {
        let hex = parse_colour("#010203", 0.5).unwrap();
        assert!(approx(
            hex,
            Paint::new(1.0 / 255.0, 2.0 / 255.0, 3.0 / 255.0, 0.5)
        ));
        let rgb = parse_colour("rgb(0, 128, 255)", 0.75).unwrap();
        assert!(approx(rgb, Paint::new(0.0, 128.0 / 255.0, 1.0, 0.75)));
        let rgba = parse_colour("rgba(255, 255, 255, 0.10)", 1.0).unwrap();
        assert!(approx(rgba, Paint::new(1.0, 1.0, 1.0, 0.10)));
        assert!(parse_colour("not-a-colour", 1.0).is_none());
        assert!(parse_colour("rgb(300, 0, 0)", 1.0).is_none());
        assert!(parse_colour("#12345", 1.0).is_none());
    }

    #[test]
    fn appearance_derives_ink_levels_and_card_alpha() {
        let style = UiStyle::builtin();
        let palette = CardPalette::from_appearance(&CardAppearance::default(), &style);
        assert!((palette.card.a - 0.5).abs() < 1e-12);
        assert!((palette.ink.a - 1.0).abs() < 1e-12);
        assert!((palette.ink_text.a - 0.65).abs() < 1e-12);
        assert!((palette.ink_icon.a - 0.85).abs() < 1e-12);
        assert!((palette.ink_muted.a - 0.5).abs() < 1e-12);
        assert!((palette.ink_dim.a - 0.4).abs() < 1e-12);
        assert!((palette.accent_hover.a - 0.85).abs() < 1e-12);
        let opaque = Paint::from_rgb8(26, 26, 26, 1.0);
        assert!(approx(palette.primary_ink, opaque));
    }
}
