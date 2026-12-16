//! Files window colours and text sizes read from config.

use serde_json::Value;
use tinshell_config::ConfigStore;
use tinshell_draw::Paint;
use tinshell_ui::card::parse_colour;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FilesStyle {
    pub card: Paint,
    pub ink: Paint,
    pub text: Paint,
    pub icon: Paint,
    pub muted: Paint,
    pub dim: Paint,
    pub accent: Paint,
    pub selection: Paint,
    pub hover: Paint,
    pub hairline: Paint,
    pub font_size: f64,
    pub icon_size: f64,
    pub meta_size: f64,
    pub empty_size: f64,
}

impl FilesStyle {
    pub fn default_style() -> Self {
        let ink = Paint::from_rgb8(230, 230, 230, 1.0);
        Self {
            card: Paint::new(10.0 / 255.0, 12.0 / 255.0, 17.0 / 255.0, 0.5),
            ink,
            text: ink.with_alpha(0.65),
            icon: ink.with_alpha(0.85),
            muted: ink.with_alpha(0.5),
            dim: ink.with_alpha(0.4),
            accent: Paint::from_rgb8(138, 181, 247, 1.0),
            selection: Paint::new(138.0 / 255.0, 181.0 / 255.0, 247.0 / 255.0, 0.35),
            hover: Paint::new(1.0, 1.0, 1.0, 0.08),
            hairline: Paint::new(1.0, 1.0, 1.0, 0.06),
            font_size: 16.0,
            icon_size: 22.0,
            meta_size: 13.0,
            empty_size: 14.0,
        }
    }
}

impl Default for FilesStyle {
    fn default() -> Self {
        Self::default_style()
    }
}

impl FilesStyle {
    pub fn from_store(store: &ConfigStore) -> Self {
        let fallback = Self::default_style();
        let text = store
            .get("appearance.textColour")
            .and_then(Value::as_str)
            .unwrap_or("#e6e6e6");
        let card = store
            .get("appearance.cardColour")
            .and_then(Value::as_str)
            .unwrap_or("#0a0c11");
        let card_alpha = store
            .get("appearance.cardAlpha")
            .and_then(Value::as_f64)
            .unwrap_or(0.5);
        let accent = store
            .get("appearance.accentColour")
            .and_then(Value::as_str)
            .unwrap_or("#8ab5f7");
        let selection = store
            .get("appearance.selectionColour")
            .and_then(Value::as_str)
            .unwrap_or("rgba(138, 181, 247, 0.35)");
        let hover = store
            .get("appearance.hoverColour")
            .and_then(Value::as_str)
            .unwrap_or("rgba(255, 255, 255, 0.08)");
        let font_size = store
            .get("appearance.fontSize")
            .and_then(Value::as_f64)
            .unwrap_or(16.0);
        let icon_size = store
            .get("appearance.iconSize")
            .and_then(Value::as_f64)
            .unwrap_or(22.0);
        let ink = parse_colour(text, 1.0).unwrap_or(fallback.ink);
        let mut style = Self {
            card: parse_colour(card, card_alpha).unwrap_or(fallback.card),
            ink,
            text: ink.with_alpha(0.65),
            icon: ink.with_alpha(0.85),
            muted: ink.with_alpha(0.5),
            dim: ink.with_alpha(0.4),
            accent: parse_colour(accent, 1.0).unwrap_or(fallback.accent),
            selection: parse_colour(selection, 0.35).unwrap_or(fallback.selection),
            hover: parse_colour(hover, 0.08).unwrap_or(fallback.hover),
            hairline: fallback.hairline,
            font_size,
            icon_size,
            meta_size: (font_size - 3.0).max(10.0),
            empty_size: 14.0,
        };
        style.text = style.ink.with_alpha(0.65);
        style.icon = style.ink.with_alpha(0.85);
        style.muted = style.ink.with_alpha(0.5);
        style.dim = style.ink.with_alpha(0.4);
        style
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_reads_defaults() {
        let store = ConfigStore::new(
            "/nonexistent/files.json",
            crate::config::schema(),
            crate::config::defaults(),
        );
        let style = FilesStyle::from_store(&store);
        assert_eq!(style.font_size, 16.0);
        assert_eq!(style.icon_size, 22.0);
        assert_eq!(style.meta_size, 13.0);
        assert_eq!(style.accent, Paint::from_rgb8(138, 181, 247, 1.0));
        assert!((style.card.a - 0.5).abs() < 1e-12);
        assert!((style.selection.a - 0.35).abs() < 1e-12);
        assert!((style.hover.a - 0.08).abs() < 1e-12);
    }
}
