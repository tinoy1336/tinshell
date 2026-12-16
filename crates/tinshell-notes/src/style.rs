//! Notes window colours and text size read from config.

use serde_json::Value;
use tinshell_config::ConfigStore;
use tinshell_draw::Paint;
use tinshell_ui::card::parse_colour;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NotesStyle {
    pub card: Paint,
    pub text: Paint,
    pub caret: Paint,
    pub selection: Paint,
    pub font_size: f64,
}

impl Default for NotesStyle {
    fn default() -> Self {
        Self {
            card: Paint::new(10.0 / 255.0, 12.0 / 255.0, 17.0 / 255.0, 0.5),
            text: Paint::from_rgb8(230, 230, 230, 1.0),
            caret: Paint::from_rgb8(138, 181, 247, 1.0),
            selection: Paint::from_rgb8(138, 181, 247, 0.45),
            font_size: 16.0,
        }
    }
}

impl NotesStyle {
    pub fn from_store(store: &ConfigStore) -> Self {
        let fallback = Self::default();
        let text_colour = store
            .get("appearance.textColour")
            .and_then(Value::as_str)
            .unwrap_or("#e6e6e6");
        let card_colour = store
            .get("appearance.cardColour")
            .and_then(Value::as_str)
            .unwrap_or("#0a0c11");
        let card_alpha = store
            .get("appearance.cardAlpha")
            .and_then(Value::as_f64)
            .unwrap_or(0.5);
        let caret_colour = store
            .get("appearance.caretColour")
            .and_then(Value::as_str)
            .unwrap_or("#8ab5f7");
        let selection_colour = store
            .get("appearance.selectionColour")
            .and_then(Value::as_str)
            .unwrap_or("rgba(138, 181, 247, 0.45)");
        let font_size = store
            .get("appearance.fontSize")
            .and_then(Value::as_f64)
            .unwrap_or(16.0);
        Self {
            card: parse_colour(card_colour, card_alpha).unwrap_or(fallback.card),
            text: parse_colour(text_colour, 1.0).unwrap_or(fallback.text),
            caret: parse_colour(caret_colour, 1.0).unwrap_or(fallback.caret),
            selection: parse_colour(selection_colour, 0.45).unwrap_or(fallback.selection),
            font_size,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_reads_appearance_values_from_defaults() {
        let store = ConfigStore::new(
            "/nonexistent/notes.json",
            crate::config::schema(),
            crate::config::defaults(),
        );
        let style = NotesStyle::from_store(&store);
        assert_eq!(style.text, Paint::from_rgb8(230, 230, 230, 1.0));
        assert_eq!(style.caret, Paint::from_rgb8(138, 181, 247, 1.0));
        assert_eq!(style.font_size, 16.0);
        assert!((style.card.a - 0.5).abs() < 1e-12);
    }
}
