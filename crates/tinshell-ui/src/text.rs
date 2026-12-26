//! Text drawing and measurement helpers.

use tinshell_draw::{Canvas, LayoutMetrics, Paint, Rect, TextStyle, TextStyleWeight};

use crate::style::UiStyle;

/// Horizontal alignment inside a rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

/// Build a Pango text style from the UI tokens.
pub fn style_text(style: &UiStyle, size: f64, colour: Paint, weight: TextStyleWeight) -> TextStyle {
    let mut text = TextStyle::new(size, colour);
    text.family = style.font_family.clone();
    text.weight = weight;
    text
}

/// Measure text with its style.
pub fn measure_text(canvas: &Canvas, text: &str, style: &TextStyle) -> LayoutMetrics {
    let layout = canvas.pango_layout(text, style);
    canvas.layout_metrics(&layout)
}

/// Draw one line of text vertically centred in `rect` with the chosen
/// horizontal alignment. Text is clipped horizontally by the style ellipsis
/// when it exceeds the rectangle width.
pub fn draw_text(
    canvas: &Canvas,
    rect: Rect,
    text: &str,
    style: &TextStyle,
    align: TextAlign,
) -> LayoutMetrics {
    let mut fitted = style.clone();
    fitted.wrap_width = Some(rect.width.max(0.0));
    fitted.ellipsize = true;
    let layout = canvas.pango_layout(text, &fitted);
    let metrics = canvas.layout_metrics(&layout);
    let x = match align {
        TextAlign::Left => rect.x,
        TextAlign::Center => rect.x + (rect.width - metrics.logical_width) / 2.0,
        TextAlign::Right => rect.right() - metrics.logical_width,
    };
    let y = rect.y + (rect.height - metrics.ink_height) / 2.0;
    canvas.draw_text(x, y, text, &fitted)
}

/// Draw text centred on a point.
pub fn draw_text_centered(
    canvas: &Canvas,
    cx: f64,
    cy: f64,
    text: &str,
    style: &TextStyle,
) -> LayoutMetrics {
    let metrics = measure_text(canvas, text, style);
    canvas.draw_text(
        cx - metrics.logical_width / 2.0,
        cy - metrics.ink_height / 2.0,
        text,
        style,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::assert_vertical_ink_clip_keeps_pixels;
    use tinshell_draw::{Paint, Rect, TextStyle, TextStyleWeight};

    #[test]
    fn draw_text_vertical_ink_clip_keeps_ascender_tops() {
        for scale in [1.0, 2.0] {
            for (text, size, weight, rect) in [
                (
                    "3.7 MP",
                    12.0,
                    TextStyleWeight::Normal,
                    Rect::new(10.0, 10.0, 80.0, 16.0),
                ),
                (
                    "wallpapers",
                    13.0,
                    TextStyleWeight::Bold,
                    Rect::new(10.0, 10.0, 96.0, 17.0),
                ),
            ] {
                let mut style = TextStyle::new(size, Paint::new(1.0, 1.0, 1.0, 1.0));
                style.weight = weight;
                assert_vertical_ink_clip_keeps_pixels(
                    "draw_text",
                    scale,
                    text,
                    &style,
                    rect,
                    false,
                    |canvas| {
                        draw_text(canvas, rect, text, &style, TextAlign::Left);
                    },
                );
            }
        }
    }

    #[test]
    fn path_bar_segment_label_clip_keeps_ascender_tops() {
        let mut style = TextStyle::new(13.0, Paint::new(1.0, 1.0, 1.0, 1.0));
        style.weight = TextStyleWeight::Bold;
        let label = Rect::new(16.0, 8.0, 110.0, 28.0);
        for scale in [1.0, 2.0] {
            assert_vertical_ink_clip_keeps_pixels(
                "path segment",
                scale,
                "wallpapers",
                &style,
                label,
                true,
                |canvas| {
                    let layout = canvas.pango_layout_logical("wallpapers", &style);
                    let metrics = canvas.layout_metrics(&layout);
                    let y =
                        label.y + ((label.height - metrics.logical_height.ceil()) * 0.5).floor();
                    canvas.draw_layout(label.x, y, &layout);
                },
            );
        }
    }
}
