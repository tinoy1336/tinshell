//! Row widget used by menus, lists and settings panels.

use tinshell_draw::{Canvas, CornerRadii, Rect, TextStyleWeight};

use crate::icon::draw_icon;
use crate::style::UiStyle;
use crate::text::{TextAlign, draw_text, style_text};

/// One row's content.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RowItem {
    pub label: String,
    pub subtitle: Option<String>,
    pub glyph: Option<String>,
    pub trailing: Option<String>,
    pub muted: bool,
    pub enabled: bool,
}

impl RowItem {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            subtitle: None,
            glyph: None,
            trailing: None,
            muted: false,
            enabled: true,
        }
    }

    pub fn glyph(mut self, glyph: impl Into<String>) -> Self {
        self.glyph = Some(glyph.into());
        self
    }

    pub fn trailing(mut self, trailing: impl Into<String>) -> Self {
        self.trailing = Some(trailing.into());
        self
    }

    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    pub fn muted(mut self) -> Self {
        self.muted = true;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

/// Visual state of one row.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RowState {
    pub hovered: bool,
    pub active: bool,
    pub focused: bool,
}

/// Paint one row: optional highlight, leading glyph, label, optional subtitle
/// and trailing text.
pub fn draw_row(canvas: &Canvas, style: &UiStyle, rect: Rect, item: &RowItem, state: RowState) {
    if state.active || state.hovered || state.focused {
        let fill = if state.active {
            style.selected
        } else {
            style.hover
        };
        canvas.fill_rounded_rect(rect, CornerRadii::uniform(style.row_radius), fill);
    }
    if state.focused {
        canvas.stroke_rounded_rect(
            rect,
            CornerRadii::uniform(style.row_radius),
            style.accent,
            style.focus_ring,
        );
    }

    let colour = if !item.enabled {
        style.ink_faint
    } else if item.muted {
        style.ink_muted
    } else {
        style.ink
    };
    let pad_x = style.row_padding.1;
    let mut label_rect = Rect::new(
        rect.x + pad_x,
        rect.y,
        (rect.width - pad_x * 2.0).max(0.0),
        rect.height,
    );
    if let Some(glyph) = &item.glyph {
        let glyph_size = style.body_size + 2.0;
        let cx = rect.x + pad_x + glyph_size / 2.0;
        let _ = draw_icon(
            canvas,
            cx,
            rect.y + rect.height / 2.0,
            glyph,
            style,
            glyph_size,
            colour,
        );
        let offset = glyph_size + style.gap;
        label_rect = Rect::new(
            label_rect.x + offset,
            label_rect.y,
            (label_rect.width - offset).max(0.0),
            label_rect.height,
        );
    }
    if let Some(trailing) = &item.trailing {
        let trailing_style = style_text(
            style,
            style.small_size,
            style.ink_muted,
            TextStyleWeight::Normal,
        );
        let trailing_rect = Rect::new(label_rect.right() - 72.0, rect.y, 72.0, rect.height);
        let metrics = draw_text(
            canvas,
            trailing_rect,
            trailing,
            &trailing_style,
            TextAlign::Right,
        );
        let trailing_width = metrics.logical_width + style.gap;
        label_rect = Rect::new(
            label_rect.x,
            label_rect.y,
            (label_rect.width - trailing_width).max(0.0),
            label_rect.height,
        );
    }
    if let Some(subtitle) = &item.subtitle {
        let title_style = style_text(style, style.body_size, colour, TextStyleWeight::Normal);
        let sub_style = style_text(
            style,
            style.small_size,
            style.ink_muted,
            TextStyleWeight::Normal,
        );
        let half = rect.height / 2.0;
        let title_rect = Rect::new(label_rect.x, label_rect.y, label_rect.width, half);
        let subtitle_rect = Rect::new(label_rect.x, label_rect.y + half, label_rect.width, half);
        draw_text(
            canvas,
            title_rect,
            &item.label,
            &title_style,
            TextAlign::Left,
        );
        draw_text(canvas, subtitle_rect, subtitle, &sub_style, TextAlign::Left);
    } else {
        let title_style = style_text(style, style.body_size, colour, TextStyleWeight::Normal);
        draw_text(
            canvas,
            label_rect,
            &item.label,
            &title_style,
            TextAlign::Left,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{assert_vertical_ink_clip_keeps_pixels, builtin_style};

    #[test]
    fn row_label_clip_keeps_ascender_tops() {
        let style = builtin_style();
        let rect = Rect::new(10.0, 10.0, 180.0, 24.0);
        let item = RowItem::new("wallpapers");
        let text_style = style_text(&style, style.body_size, style.ink, TextStyleWeight::Normal);
        for scale in [1.0, 2.0] {
            assert_vertical_ink_clip_keeps_pixels(
                "row",
                scale,
                &item.label,
                &text_style,
                rect,
                false,
                |canvas| draw_row(canvas, &style, rect, &item, RowState::default()),
            );
        }
    }
}
