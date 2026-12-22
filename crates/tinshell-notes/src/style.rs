//! Notes window colours, typography, padding and card tokens.

use serde_json::Value;
use tinshell_config::ConfigStore;
use tinshell_draw::Paint;
use tinshell_ui::card::parse_colour;
use tinshell_ui::{LIVE_INHERITED_FONT_SIZE, UiStyle};

/// Compositor blur radius requested by the note card.
pub const NOTE_BLUR_RADIUS: f64 = 20.0;
/// Note window corner radius from the compositor rule and theme token.
pub const NOTE_PANEL_RADIUS: f64 = 14.0;
/// Minimum note window width.
pub const NOTE_MIN_WIDTH: f64 = 220.0;
/// Minimum note window height.
pub const NOTE_MIN_HEIGHT: f64 = 160.0;
/// Fade-in duration after a restored note is revealed.
pub const NOTE_REVEAL_FADE_MS: f64 = 150.0;
/// Overlay scrollbar visibility window after a scroll event.
pub const SCROLLBAR_HIDE_DELAY_MS: u64 = 1000;

#[derive(Debug, Clone, PartialEq)]
pub struct NotesStyle {
    pub card: Paint,
    pub text: Paint,
    pub caret: Paint,
    pub selection: Paint,
    pub scrollbar_thumb: Paint,
    pub font_family: String,
    pub font_size: f64,
    pub padding: f64,
    pub panel_radius: f64,
    pub blur: f64,
}

impl Default for NotesStyle {
    fn default() -> Self {
        Self {
            card: Paint::new(10.0 / 255.0, 12.0 / 255.0, 17.0 / 255.0, 0.5),
            text: Paint::from_rgb8(230, 230, 230, 1.0),
            caret: Paint::from_rgb8(138, 181, 247, 1.0),
            selection: Paint::from_rgb8(138, 181, 247, 0.45),
            scrollbar_thumb: Paint::from_rgb8(255, 255, 255, 0.22),
            font_family: UiStyle::builtin().font_family,
            font_size: LIVE_INHERITED_FONT_SIZE,
            padding: 8.0,
            panel_radius: NOTE_PANEL_RADIUS,
            blur: NOTE_BLUR_RADIUS,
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
        let padding = store
            .get("window.padding")
            .and_then(Value::as_f64)
            .unwrap_or(8.0)
            .max(0.0);
        Self {
            card: parse_colour(card_colour, card_alpha).unwrap_or(fallback.card),
            text: parse_colour(text_colour, 1.0).unwrap_or(fallback.text),
            caret: parse_colour(caret_colour, 1.0).unwrap_or(fallback.caret),
            selection: parse_colour(selection_colour, 0.45).unwrap_or(fallback.selection),
            padding,
            ..fallback
        }
    }

    /// Selected-text paint for a selection range.
    pub fn selection_paint(&self) -> Paint {
        self.selection
    }

    /// GTK popover menu tokens from the notes dynamic CSS block.
    pub fn text_edit_menu_theme(&self) -> tinshell_ui::TextEditMenuTheme {
        tinshell_ui::TextEditMenuTheme {
            panel: self.card,
            ink: self.text,
            ink_disabled: self.text.with_alpha(0.55),
            hover: Paint::new(0.0, 0.0, 0.0, 0.15),
            separator: Paint::new(0.0, 0.0, 0.0, 0.12),
            radius: self.panel_radius,
            item_radius: 8.0,
            padding: 6.0,
            item_pad_x: 14.0,
            item_pad_y: 6.0,
            item_margin_x: 4.0,
            item_margin_y: 2.0,
            sep_margin_x: 12.0,
            sep_margin_y: 4.0,
            font_family: self.font_family.clone(),
            font_size: 12.0,
            blur: self.blur,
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
        assert_eq!(style.font_size, LIVE_INHERITED_FONT_SIZE);
        assert_eq!(style.padding, 8.0);
        assert!((style.card.a - 0.5).abs() < 1e-12);
        assert_eq!(style.panel_radius, 14.0);
        assert_eq!(style.blur, 20.0);
        assert_eq!(style.scrollbar_thumb, Paint::from_rgb8(255, 255, 255, 0.22));
    }

    #[test]
    fn configured_font_size_does_not_change_live_inherited_text_size() {
        let tmp =
            std::env::temp_dir().join(format!("tinshell-notes-font-{}.json", std::process::id()));
        std::fs::write(&tmp, r#"{"appearance":{"fontSize":28}}"#).unwrap();
        let mut store = ConfigStore::new(&tmp, crate::config::schema(), crate::config::defaults());
        store.reload().unwrap();
        assert_eq!(store.get("appearance.fontSize"), Some(&Value::from(28)));
        assert_eq!(
            NotesStyle::from_store(&store).font_size,
            LIVE_INHERITED_FONT_SIZE
        );
        let _ = std::fs::remove_file(&tmp);
    }
}
