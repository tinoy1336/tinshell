//! Files window colours read from config.

use serde_json::Value;
use tinshell_config::ConfigStore;
use tinshell_draw::Paint;
use tinshell_ui::card::parse_colour;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FilesStyle {
    pub card: Paint,
    pub text: Paint,
    pub accent: Paint,
    pub selection: Paint,
    pub hover: Paint,
    pub font_size: f64,
    pub icon_size: f64,
}

impl Default for FilesStyle {
    fn default() -> Self {
        Self {
            card: Paint::new(10.0 / 255.0, 12.0 / 255.0, 17.0 / 255.0, 0.5),
            text: Paint::from_rgb8(230, 230, 230, 1.0),
            accent: Paint::from_rgb8(138, 181, 247, 1.0),
            selection: Paint::from_rgb8(138, 181, 247, 0.35),
            hover: Paint::new(1.0, 1.0, 1.0, 0.08),
            font_size: 16.0,
            icon_size: 22.0,
        }
    }
}

impl FilesStyle {
    pub fn from_store(store: &ConfigStore) -> Self {
        let fallback = Self::default();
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
        Self {
            card: parse_colour(card, card_alpha).unwrap_or(fallback.card),
            text: parse_colour(text, 1.0).unwrap_or(fallback.text),
            accent: parse_colour(accent, 1.0).unwrap_or(fallback.accent),
            selection: parse_colour(selection, 0.35).unwrap_or(fallback.selection),
            hover: parse_colour(hover, 0.08).unwrap_or(fallback.hover),
            font_size: store
                .get("appearance.fontSize")
                .and_then(Value::as_f64)
                .unwrap_or(16.0),
            icon_size: store
                .get("appearance.iconSize")
                .and_then(Value::as_f64)
                .unwrap_or(22.0),
        }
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
        assert_eq!(style.accent, Paint::from_rgb8(138, 181, 247, 1.0));
    }
}
