//! Shared UI style tokens derived from the theme.

use std::sync::OnceLock;

use serde_json::Value;
use tinshell_config::ConfigStore;
use tinshell_draw::Paint;
use tinshell_theme::Theme;

use crate::card::parse_colour;

/// Inherited GTK 10 pt font at the live 96 dpi settings portal.
pub const LIVE_INHERITED_FONT_SIZE: f64 = 13653.0 / 1024.0;

/// Colours, radii and text sizes used by the shared widgets.
#[derive(Debug, Clone, PartialEq)]
pub struct UiStyle {
    pub font_family: String,
    pub body_size: f64,
    pub small_size: f64,
    pub title_size: f64,
    pub ink: Paint,
    pub ink_emphasis: Paint,
    pub ink_muted: Paint,
    pub ink_faint: Paint,
    pub accent: Paint,
    pub surface: Paint,
    pub panel: Paint,
    pub hover: Paint,
    pub selected: Paint,
    pub hairline: Paint,
    pub danger: Paint,
    pub panel_radius: f64,
    pub row_radius: f64,
    pub row_padding: (f64, f64),
    pub row_height: f64,
    pub gap: f64,
    pub focus_ring: f64,
}

impl UiStyle {
    /// Build widget tokens from the suite theme.
    pub fn from_theme(theme: &Theme) -> Self {
        Self {
            font_family: theme.font_family.clone(),
            body_size: theme.font_size_body,
            small_size: 11.0,
            title_size: 14.0,
            ink: theme.ink.into(),
            ink_emphasis: theme.ink_emphasis.into(),
            ink_muted: theme.ink_muted.into(),
            ink_faint: theme.ink_faint.into(),
            accent: theme.accent.into(),
            surface: theme.surface.into(),
            panel: theme.panel.into(),
            hover: theme.wash.into(),
            selected: theme.row_selected.into(),
            hairline: theme.hairline.into(),
            danger: Paint::from_rgb8(230, 77, 77, 0.95),
            panel_radius: theme.panel_radius,
            row_radius: theme.row_radius,
            row_padding: theme.row_padding,
            row_height: 40.0,
            gap: 8.0,
            focus_ring: 1.5,
        }
    }

    /// Shipped token values.
    pub fn builtin() -> Self {
        static BUILTIN: OnceLock<UiStyle> = OnceLock::new();
        BUILTIN
            .get_or_init(|| Self::from_theme(&Theme::builtin()))
            .clone()
    }
}

/// Card-window colours shared by the persistent card apps.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CardStyle {
    pub card: Paint,
    pub text: Paint,
    pub accent: Paint,
    pub selection: Paint,
    pub hover: Paint,
}

impl Default for CardStyle {
    fn default() -> Self {
        Self {
            card: Paint::new(10.0 / 255.0, 12.0 / 255.0, 17.0 / 255.0, 0.5),
            text: Paint::from_rgb8(230, 230, 230, 1.0),
            accent: Paint::from_rgb8(138, 181, 247, 1.0),
            selection: Paint::from_rgb8(138, 181, 247, 0.35),
            hover: Paint::new(1.0, 1.0, 1.0, 0.08),
        }
    }
}

impl CardStyle {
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
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_style_reads_defaults() {
        let store = ConfigStore::new(
            "/nonexistent/card.json",
            tinshell_config::Schema::default(),
            serde_json::json!({}),
        );
        let style = CardStyle::from_store(&store);
        assert_eq!(style.accent, Paint::from_rgb8(138, 181, 247, 1.0));
        assert!((style.card.a - 0.5).abs() < 1e-12);
    }
}
