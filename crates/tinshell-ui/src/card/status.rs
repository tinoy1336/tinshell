//! Card status line state and drawing.

use tinshell_draw::{Canvas, Rect, TextStyle};

use crate::card::frame::{
    CARD_STATUS_FONT_SIZE, CARD_STATUS_PAD_BOTTOM, CARD_STATUS_PAD_SIDE, CARD_STATUS_PAD_TOP,
};
use crate::card::palette::CardPalette;
use crate::style::UiStyle;
use crate::text::{TextAlign, draw_text};

/// One left-aligned status line under the card body.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CardStatusBar {
    pub text: String,
}

impl CardStatusBar {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
    }

    pub fn clear(&mut self) {
        self.text.clear();
    }
}

/// Paint the status line inside its bar rectangle.
pub fn draw_status(
    canvas: &Canvas,
    rect: Rect,
    status: &CardStatusBar,
    palette: &CardPalette,
    style: &UiStyle,
) {
    if status.text.is_empty() {
        return;
    }
    let inner = Rect::new(
        rect.x + CARD_STATUS_PAD_SIDE,
        rect.y + CARD_STATUS_PAD_TOP,
        (rect.width - 2.0 * CARD_STATUS_PAD_SIDE).max(0.0),
        (rect.height - CARD_STATUS_PAD_TOP - CARD_STATUS_PAD_BOTTOM).max(0.0),
    );
    let mut text_style = TextStyle::new(CARD_STATUS_FONT_SIZE, palette.ink_muted);
    text_style.family = style.font_family.clone();
    draw_text(canvas, inner, &status.text, &text_style, TextAlign::Left);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_text_updates_and_clears() {
        let mut status = CardStatusBar::new();
        status.set_text("3 items");
        assert_eq!(status.text, "3 items");
        status.clear();
        assert!(status.text.is_empty());
    }

    #[test]
    fn status_label_clip_keeps_ascender_tops() {
        use crate::card::palette::CardPalette;
        use crate::test_support::{assert_vertical_ink_clip_keeps_pixels, builtin_style};
        use tinshell_draw::TextStyleWeight;

        let style = builtin_style();
        let palette = CardPalette::from_style(&style);
        let rect = Rect::new(0.0, 0.0, 300.0, 26.0);
        let inner = Rect::new(
            rect.x + CARD_STATUS_PAD_SIDE,
            rect.y + CARD_STATUS_PAD_TOP,
            rect.width - 2.0 * CARD_STATUS_PAD_SIDE,
            rect.height - CARD_STATUS_PAD_TOP - CARD_STATUS_PAD_BOTTOM,
        );
        let mut status = CardStatusBar::new();
        status.set_text("wallpapers");
        let mut text_style = TextStyle::new(CARD_STATUS_FONT_SIZE, palette.ink_muted);
        text_style.family = style.font_family.clone();
        text_style.weight = TextStyleWeight::Normal;
        for scale in [1.0, 2.0] {
            assert_vertical_ink_clip_keeps_pixels(
                "status",
                scale,
                &status.text,
                &text_style,
                inner,
                false,
                |canvas| draw_status(canvas, rect, &status, &palette, &style),
            );
        }
    }
}
