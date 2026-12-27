//! Shared animated `...` loading placeholder for image and file surfaces.

use tinshell_draw::{Canvas, LayoutMetrics, Paint, Rect, TextStyle, TextStyleWeight};

use crate::glow::{self, HOVER_GLOW_COLOUR};
use crate::pango::Layout;

/// Milliseconds each glow phase stays active.
pub const FRAME_MS: u64 = 140;
/// Ping-pong glow phases: left, middle, right, middle.
pub const FRAME_COUNT: u8 = 4;
/// Blur radius for the glowing dot.
pub const GLOW_BLUR: f64 = 8.0;

const PLACEHOLDER_TEXT: &str = "...";

/// Call-site loading placeholder size derived from the viewport extent:
/// `((min(width, height) * 0.14).round().clamp(24.0, 44.0))`. Notes, Media and
/// Annotate call this instead of fixed per-app dot sizes.
pub fn call_site_size(viewport: Rect) -> f64 {
    (viewport.width.min(viewport.height) * 0.14)
        .round()
        .clamp(24.0, 44.0)
}

/// Centred three-dot geometry and active glow phase for one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LoadingDots {
    pub bounds: Rect,
    pub rects: [Rect; 3],
    pub glow_dot: usize,
}

/// Ping-pong glow dot index for one loading animation frame:
/// left (0), middle (1), right (2), middle (1), left (0), ...
pub fn glow_dot_index(frame: u8) -> usize {
    match frame % FRAME_COUNT {
        0 => 0,
        1 => 1,
        2 => 2,
        _ => 1,
    }
}

fn measure_canvas<T>(draw: impl FnOnce(&Canvas) -> T) -> T {
    let (surface, cr) = Canvas::new_surface(1, 1).expect("one pixel surface");
    let canvas = Canvas::new(&cr);
    let out = draw(&canvas);
    drop(cr);
    drop(surface);
    out
}

fn text_style(family: &str, size: f64, colour: Paint) -> TextStyle {
    let mut style = TextStyle::new(size, colour);
    style.family = family.to_string();
    style.weight = TextStyleWeight::Normal;
    style
}

fn text_layout(
    canvas: &Canvas,
    family: &str,
    size: f64,
    colour: Paint,
    text: &str,
) -> (Layout, LayoutMetrics) {
    let layout = canvas.pango_layout_logical(text, &text_style(family, size, colour));
    let metrics = canvas.layout_metrics(&layout);
    (layout, metrics)
}

fn text_metrics(family: &str, size: f64, colour: Paint, text: &str) -> LayoutMetrics {
    measure_canvas(|canvas| text_layout(canvas, family, size, colour, text).1)
}

/// Lay out the three dots centred inside `viewport` at `size` logical pixels.
pub fn layout(font_family: &str, size: f64, viewport: Rect, frame: u8) -> LoadingDots {
    let white = Paint::new(1.0, 1.0, 1.0, 1.0);
    let note_metrics = text_metrics(font_family, size, white, PLACEHOLDER_TEXT);
    let width = note_metrics.ink_width.max(1.0);
    let height = note_metrics.ink_height.max(1.0);
    let bounds = Rect::new(
        (viewport.x + (viewport.width - width) / 2.0).round(),
        (viewport.y + (viewport.height - height) / 2.0).round(),
        width,
        height,
    );
    let (placeholder, placeholder_metrics) =
        measure_canvas(|canvas| text_layout(canvas, font_family, size, white, PLACEHOLDER_TEXT));
    let dot_metrics = text_metrics(font_family, size, white, ".");
    let origin_x = (bounds.x - placeholder_metrics.ink_x).round();
    let origin_y = (bounds.y - placeholder_metrics.ink_y).round();
    let scale = f64::from(crate::pango::SCALE);
    let rects = [0i32, 1, 2].map(|byte_index| {
        let pos = placeholder.index_to_pos(byte_index);
        let draw_x = (origin_x + f64::from(pos.x()) / scale).round();
        Rect::new(
            draw_x + dot_metrics.ink_x,
            origin_y + dot_metrics.ink_y,
            dot_metrics.ink_width,
            dot_metrics.ink_height,
        )
    });
    LoadingDots {
        bounds,
        rects,
        glow_dot: glow_dot_index(frame),
    }
}

fn draw_layout_hclip(canvas: &Canvas, x: f64, y: f64, layout: &Layout) {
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

impl LoadingDots {
    /// Paint the dots and their glowing phase at `font_family`/`size`.
    pub fn paint(
        &self,
        canvas: &Canvas,
        font_family: &str,
        size: f64,
        base_ink: Paint,
        glow_ink: Paint,
    ) {
        let base_style = text_style(font_family, size, base_ink);
        let glow_style = text_style(font_family, size, glow_ink);
        let base_layout = canvas.pango_layout_logical(".", &base_style);
        let base_metrics = canvas.layout_metrics(&base_layout);
        let glow_layout = canvas.pango_layout_logical(".", &glow_style);
        let glow_metrics = canvas.layout_metrics(&glow_layout);
        for rect in &self.rects {
            let x = (rect.x - base_metrics.ink_x).round();
            let y = (rect.y - base_metrics.ink_y).round();
            draw_layout_hclip(canvas, x, y, &base_layout);
        }
        let rect = self.rects[self.glow_dot.min(self.rects.len() - 1)];
        let x = (rect.x - glow_metrics.ink_x).round();
        let y = (rect.y - glow_metrics.ink_y).round();
        let _ = glow::draw_text_glow(
            canvas,
            &glow_layout,
            x,
            y,
            &glow_metrics,
            HOVER_GLOW_COLOUR,
            GLOW_BLUR,
        );
        draw_layout_hclip(canvas, x, y, &glow_layout);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HeadlessSurface;
    use crate::headless::RenderTarget;

    #[test]
    fn glow_ping_pongs_left_middle_right_middle() {
        assert_eq!([0u8, 1, 2, 3, 4, 5].map(glow_dot_index), [0, 1, 2, 1, 0, 1]);
    }

    #[test]
    fn layout_centres_three_dots_and_respects_call_site_size() {
        let view = Rect::new(10.0, 20.0, 300.0, 200.0);
        let small = layout("Noto Sans", 12.0, view, 0);
        let large = layout("Noto Sans", 24.0, view, 2);
        assert_eq!(small.glow_dot, 0);
        assert_eq!(large.glow_dot, 2);
        assert!(large.rects[0].height > small.rects[0].height);
        for dots in [small, large] {
            let min_x = dots
                .rects
                .iter()
                .map(|rect| rect.x)
                .fold(f64::INFINITY, f64::min);
            let max_x = dots
                .rects
                .iter()
                .map(|rect| rect.right())
                .fold(f64::NEG_INFINITY, f64::max);
            let min_y = dots
                .rects
                .iter()
                .map(|rect| rect.y)
                .fold(f64::INFINITY, f64::min);
            let max_y = dots
                .rects
                .iter()
                .map(|rect| rect.bottom())
                .fold(f64::NEG_INFINITY, f64::max);
            assert!(((min_x + max_x) / 2.0 - (view.x + view.width / 2.0)).abs() <= 1.01);
            assert!(((min_y + max_y) / 2.0 - (view.y + view.height / 2.0)).abs() <= 1.01);
        }
    }

    #[test]
    fn paint_lights_only_the_active_dot() {
        let view = Rect::new(0.0, 0.0, 160.0, 80.0);
        let dots = layout("Noto Sans", 18.0, view, 2);
        let surface = HeadlessSurface::render(RenderTarget::new(160.0, 80.0, 1.0), |canvas| {
            canvas.fill_rect(view, Paint::new(0.0, 0.0, 0.0, 1.0));
            dots.paint(
                canvas,
                "Noto Sans",
                18.0,
                Paint::new(1.0, 1.0, 1.0, 0.45),
                Paint::new(1.0, 1.0, 1.0, 1.0),
            );
        })
        .unwrap();
        let stride = surface.stride();
        let mut data = Vec::new();
        let _ = surface.with_data(|bytes| data.extend_from_slice(bytes));
        let score = |rect: Rect| -> u32 {
            let mut best = 0u32;
            for y in rect.y.floor() as i32..=rect.bottom().ceil() as i32 {
                for x in rect.x.floor() as i32..=rect.right().ceil() as i32 {
                    let offset = (y * stride + x * 4) as usize;
                    let sum = u32::from(data[offset])
                        + u32::from(data[offset + 1])
                        + u32::from(data[offset + 2])
                        + u32::from(data[offset + 3]);
                    best = best.max(sum);
                }
            }
            best
        };
        let scores: Vec<u32> = dots.rects.iter().map(|rect| score(*rect)).collect();
        let brightest = scores
            .iter()
            .enumerate()
            .max_by_key(|(_, score)| **score)
            .map(|(index, _)| index)
            .unwrap();
        assert_eq!(brightest, 2, "scores: {scores:?}");
    }
    #[test]
    fn call_site_size_scales_with_the_viewport_and_clamps() {
        assert_eq!(call_site_size(Rect::new(0.0, 0.0, 400.0, 300.0)), 42.0);
        assert_eq!(call_site_size(Rect::new(0.0, 0.0, 100.0, 100.0)), 24.0);
        assert_eq!(call_site_size(Rect::new(0.0, 0.0, 1000.0, 1000.0)), 44.0);
    }
}
