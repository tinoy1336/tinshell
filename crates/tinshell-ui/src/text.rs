//! Text drawing and measurement helpers.

use tinshell_draw::{Canvas, LayoutMetrics, Paint, Rect, TextStyle, TextStyleWeight};

use crate::glow::{self, HOVER_GLOW_BLUR, HOVER_GLOW_COLOUR};
use crate::pango::Layout;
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

/// Run a draw closure against a one-pixel measurement canvas.
pub fn measure_canvas<R>(draw: impl FnOnce(&Canvas) -> R) -> R {
    let (surface, cr) = Canvas::new_surface(1, 1).expect("one pixel surface");
    let canvas = Canvas::new(&cr);
    let out = draw(&canvas);
    drop(cr);
    drop(surface);
    out
}

/// Place measured text inside `rect` using fractional alignment factors.
pub fn aligned_text_xy(
    rect: Rect,
    metrics: &LayoutMetrics,
    xalign: f64,
    yalign: f64,
) -> (f64, f64) {
    let pixel_width = metrics.logical_width.ceil();
    let pixel_height = metrics.logical_height.ceil();
    (
        rect.x + ((rect.width - pixel_width) * xalign).floor(),
        rect.y + ((rect.height - pixel_height) * yalign).floor(),
    )
}

/// Draw a layout clipped horizontally to its ink extent and unbounded
/// vertically so glyph ascenders and descenders are never cut.
pub fn draw_layout_hclip(canvas: &Canvas, x: f64, y: f64, layout: &Layout) {
    let metrics = canvas.layout_metrics(layout);
    let left = (x + metrics.ink_x).floor();
    let right = (x + metrics.ink_x + metrics.ink_width).ceil();
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(left, -10000.0, (right - left).max(0.0), 20000.0);
    cr.clip();
    canvas.draw_layout(x, y, layout);
    let _ = cr.restore();
}

/// Draw an aligned layout without glow.
pub fn draw_aligned(
    canvas: &Canvas,
    rect: Rect,
    layout: &Layout,
    metrics: &LayoutMetrics,
    xalign: f64,
    yalign: f64,
) {
    draw_aligned_with_glow(canvas, rect, layout, metrics, xalign, yalign, None);
}

/// Draw an aligned layout with an optional hover glow behind it.
pub fn draw_aligned_with_glow(
    canvas: &Canvas,
    rect: Rect,
    layout: &Layout,
    metrics: &LayoutMetrics,
    xalign: f64,
    yalign: f64,
    glow: Option<(&Layout, &LayoutMetrics)>,
) {
    draw_aligned_with_glow_colour(
        canvas,
        &AlignedGlowLayout {
            rect,
            layout,
            metrics,
            xalign,
            yalign,
            glow,
            glow_colour: HOVER_GLOW_COLOUR,
        },
    );
}

/// Placement and optional glow for an aligned layout.
pub struct AlignedGlowLayout<'a> {
    pub rect: Rect,
    pub layout: &'a Layout,
    pub metrics: &'a LayoutMetrics,
    pub xalign: f64,
    pub yalign: f64,
    pub glow: Option<(&'a Layout, &'a LayoutMetrics)>,
    pub glow_colour: Paint,
}

/// Draw an aligned layout with an optional glow in a chosen colour.
pub fn draw_aligned_with_glow_colour(canvas: &Canvas, text: &AlignedGlowLayout<'_>) {
    let AlignedGlowLayout {
        rect,
        layout,
        metrics,
        xalign,
        yalign,
        glow,
        glow_colour,
    } = *text;
    let (x, y) = aligned_text_xy(rect, metrics, xalign, yalign);
    if let Some((glow_layout, glow_metrics)) = glow {
        glow::draw_text_glow(
            canvas,
            glow_layout,
            x,
            y,
            glow_metrics,
            glow_colour,
            HOVER_GLOW_BLUR,
        );
    }
    draw_layout_hclip(canvas, x, y, layout);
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
