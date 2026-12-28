//! Annotation tool and stroke model with Cairo/Pango rendering helpers.

use std::f64::consts::{PI, TAU};

use cairo::{LineCap, LineJoin};
use serde::{Deserialize, Serialize};
use tinshell_draw::{Canvas, Rect};
use tinshell_ui::{pango, pangocairo};

/// Arrowhead wing length as a multiple of the stroke width.
pub const ARROW_WING_WIDTH_MULT: f64 = 4.0;
/// Shorter image side in pixels where the chosen tool width maps 1:1.
pub const REFERENCE_STROKE_DIMENSION: f64 = 1080.0;
/// Highlighter wash opacity.
pub const HIGHLIGHT_ALPHA: f64 = 0.35;
/// Highlighter width multiplier.
pub const HIGHLIGHT_WIDTH_MULT: f64 = 3.0;

/// Active annotation tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolMode {
    Freehand,
    Highlight,
    Arrow,
    Rect,
    Ellipse,
    Text,
    /// No active drawing tool: the canvas drags the current image out.
    Cursor,
}

impl ToolMode {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "freehand" | "pen" => Some(ToolMode::Freehand),
            "highlight" => Some(ToolMode::Highlight),
            "arrow" => Some(ToolMode::Arrow),
            "rect" => Some(ToolMode::Rect),
            "ellipse" | "circle" => Some(ToolMode::Ellipse),
            "text" => Some(ToolMode::Text),
            "cursor" | "none" => Some(ToolMode::Cursor),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ToolMode::Freehand => "freehand",
            ToolMode::Highlight => "highlight",
            ToolMode::Arrow => "arrow",
            ToolMode::Rect => "rect",
            ToolMode::Ellipse => "ellipse",
            ToolMode::Text => "text",
            ToolMode::Cursor => "cursor",
        }
    }
}

/// Active tool settings. Geometry lives in image pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolState {
    pub mode: ToolMode,
    pub colour: String,
    pub line_width: f64,
    pub font_size: f64,
}

impl ToolState {
    pub fn new(mode: ToolMode, colour: impl Into<String>, line_width: f64, font_size: f64) -> Self {
        Self {
            mode,
            colour: colour.into(),
            line_width,
            font_size,
        }
    }
}

/// One recorded annotation stroke in image-space pixels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum Stroke {
    #[serde(rename = "freehand")]
    Freehand {
        colour: String,
        width: f64,
        points: Vec<[f64; 2]>,
        #[serde(default, skip_serializing_if = "is_false")]
        highlighter: bool,
    },
    #[serde(rename = "arrow")]
    Arrow {
        colour: String,
        width: f64,
        from: [f64; 2],
        to: [f64; 2],
    },
    #[serde(rename = "rect")]
    Rect {
        colour: String,
        width: f64,
        from: [f64; 2],
        to: [f64; 2],
        #[serde(default, skip_serializing_if = "is_false")]
        ellipse: bool,
    },
    #[serde(rename = "text")]
    Text {
        colour: String,
        width: f64,
        pos: [f64; 2],
        text: String,
        font_size: f64,
    },
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Parse `#rrggbb` into red, green and blue channels in 0..1.
pub fn hex_to_rgb(text: &str) -> [f64; 3] {
    let trimmed = text.trim();
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if hex.len() != 6 || !hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return [0.15, 0.15, 0.15];
    }
    let Ok(value) = u32::from_str_radix(hex, 16) else {
        return [0.15, 0.15, 0.15];
    };
    [
        f64::from(((value >> 16) & 0xff) as u8) / 255.0,
        f64::from(((value >> 8) & 0xff) as u8) / 255.0,
        f64::from((value & 0xff) as u8) / 255.0,
    ]
}

fn source_alpha(stroke: &Stroke) -> f64 {
    match stroke {
        Stroke::Freehand {
            highlighter: true, ..
        } => HIGHLIGHT_ALPHA,
        _ => 1.0,
    }
}

fn draw_dot(canvas: &Canvas, x: f64, y: f64, radius: f64) {
    let cr = canvas.context();
    cr.new_path();
    cr.move_to(x + radius, y);
    cr.arc(x, y, radius, 0.0, TAU);
    let _ = cr.fill();
}

/// Arrowhead wing endpoints: the arrow tip plus the two wing ends.
pub fn arrow_wings(from: [f64; 2], to: [f64; 2], width: f64) -> Option<[[f64; 2]; 2]> {
    let (x0, y0) = (from[0], from[1]);
    let (x1, y1) = (to[0], to[1]);
    let dx = x1 - x0;
    let dy = y1 - y0;
    if dx.hypot(dy) < 1.0 {
        return None;
    }
    let angle = dy.atan2(dx);
    let wing = width * ARROW_WING_WIDTH_MULT;
    let mut ends = [[0.0, 0.0]; 2];
    for (index, sign) in [1.0_f64, -1.0].into_iter().enumerate() {
        let a = angle + sign * (PI / 6.0);
        ends[index] = [x1 - wing * a.cos(), y1 - wing * a.sin()];
    }
    Some(ends)
}

/// Scale chosen tool widths into image pixels by the shorter image side.
/// Zero or non-finite dimensions keep the chosen width as image pixels.
pub fn image_stroke_scale(image_width: f64, image_height: f64) -> f64 {
    if !image_width.is_finite() || !image_height.is_finite() {
        return 1.0;
    }
    let short_side = image_width.min(image_height);
    if short_side <= 0.0 {
        return 1.0;
    }
    let scale = short_side / REFERENCE_STROKE_DIMENSION;
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

/// Convert a chosen tool width into the image-space stroke width for an image.
pub fn stroke_width_for_image(chosen_width: f64, image_width: f64, image_height: f64) -> f64 {
    let chosen = if chosen_width.is_finite() && chosen_width > 0.0 {
        chosen_width
    } else {
        1.0
    };
    chosen * image_stroke_scale(image_width, image_height)
}

/// Effective line width in image pixels after the highlighter multiplier.
pub fn stroke_line_width(stroke: &Stroke) -> f64 {
    match stroke {
        Stroke::Freehand {
            width, highlighter, ..
        } if *highlighter => width * HIGHLIGHT_WIDTH_MULT,
        Stroke::Freehand { width, .. }
        | Stroke::Arrow { width, .. }
        | Stroke::Rect { width, .. }
        | Stroke::Text { width, .. } => *width,
    }
}

/// Replay one stroke onto a Cairo canvas. `scale` maps image-space units to
/// device pixels; the canvas passes the fit scale, the export passes 1.
pub fn render_stroke(canvas: &Canvas, stroke: &Stroke, scale: f64) {
    render_stroke_impl(canvas, stroke, scale, None);
}

/// Replay one stroke using `context_scale` for the Pango layout matrix.
pub fn render_stroke_with_context_scale(
    canvas: &Canvas,
    stroke: &Stroke,
    scale: f64,
    context_scale: f64,
) {
    render_stroke_impl(canvas, stroke, scale, Some(context_scale));
}

fn render_stroke_impl(canvas: &Canvas, stroke: &Stroke, scale: f64, context_scale: Option<f64>) {
    let [r, g, b] = hex_to_rgb(stroke_colour(stroke));
    let cr = canvas.context();
    let _ = cr.save();
    cr.scale(scale, scale);
    cr.set_source_rgba(r, g, b, source_alpha(stroke));

    match stroke {
        Stroke::Freehand {
            width,
            points,
            highlighter,
            ..
        } => draw_freehand(canvas, cr, *width, points, *highlighter),
        Stroke::Arrow {
            width, from, to, ..
        } => draw_arrow(canvas, cr, *width, *from, *to),
        Stroke::Rect {
            width,
            from,
            to,
            ellipse,
            ..
        } => draw_rect_stroke(cr, *width, *from, *to, *ellipse),
        Stroke::Text {
            pos,
            text,
            font_size,
            ..
        } => draw_text_stroke(cr, *pos, text, *font_size, context_scale),
    }
    let _ = cr.restore();
}

fn draw_freehand(
    canvas: &Canvas,
    cr: &cairo::Context,
    width: f64,
    points: &[[f64; 2]],
    highlighter: bool,
) {
    if points.is_empty() {
        return;
    }
    let width = if highlighter {
        width * HIGHLIGHT_WIDTH_MULT
    } else {
        width
    };
    if points.len() == 1 {
        draw_dot(canvas, points[0][0], points[0][1], width / 2.0);
        return;
    }
    cr.set_line_width(width);
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);
    cr.new_path();
    cr.move_to(points[0][0], points[0][1]);
    for point in &points[1..] {
        cr.line_to(point[0], point[1]);
    }
    let _ = cr.stroke();
}

fn draw_arrow(canvas: &Canvas, cr: &cairo::Context, width: f64, from: [f64; 2], to: [f64; 2]) {
    cr.set_line_width(width);
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);
    let len = (to[0] - from[0]).hypot(to[1] - from[1]);
    if len < 1.0 {
        draw_dot(canvas, to[0], to[1], width / 2.0);
        return;
    }
    cr.new_path();
    cr.move_to(from[0], from[1]);
    cr.line_to(to[0], to[1]);
    let _ = cr.stroke();
    if let Some(ends) = arrow_wings(from, to, width) {
        for end in ends {
            cr.new_path();
            cr.move_to(to[0], to[1]);
            cr.line_to(end[0], end[1]);
            let _ = cr.stroke();
        }
    }
}

fn draw_rect_stroke(cr: &cairo::Context, width: f64, from: [f64; 2], to: [f64; 2], ellipse: bool) {
    cr.set_line_width(width);
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);
    if ellipse {
        let rx = (to[0] - from[0]).abs() / 2.0;
        let ry = (to[1] - from[1]).abs() / 2.0;
        if rx >= 0.5 && ry >= 0.5 {
            let _ = cr.save();
            cr.translate((from[0] + to[0]) / 2.0, (from[1] + to[1]) / 2.0);
            cr.scale(rx, ry);
            cr.new_path();
            cr.arc(0.0, 0.0, 1.0, 0.0, TAU);
            let _ = cr.restore();
            let _ = cr.stroke();
        }
        return;
    }
    cr.new_path();
    cr.rectangle(
        from[0].min(to[0]),
        from[1].min(to[1]),
        (to[0] - from[0]).abs(),
        (to[1] - from[1]).abs(),
    );
    let _ = cr.stroke();
}

fn draw_text_stroke(
    cr: &cairo::Context,
    pos: [f64; 2],
    text: &str,
    font_size: f64,
    context_scale: Option<f64>,
) {
    let ctx_scale = context_scale.unwrap_or_else(|| cr.matrix().xx());
    let temp_surface =
        cairo::ImageSurface::create(cairo::Format::ARgb32, 1, 1).expect("one pixel surface");
    let temp_cr = cairo::Context::new(&temp_surface).expect("temporary context");
    temp_cr.scale(ctx_scale, ctx_scale);
    let mut options = cairo::FontOptions::new().expect("font options");
    options.set_antialias(cairo::Antialias::Gray);
    options.set_hint_style(cairo::HintStyle::Slight);
    options.set_hint_metrics(cairo::HintMetrics::On);
    temp_cr.set_font_options(&options);
    let layout = pangocairo::functions::create_layout(&temp_cr);
    layout.set_text(text);
    let mut description = pango::FontDescription::new();
    description.set_family(&tinshell_ui::UiStyle::builtin().font_family);
    description.set_absolute_size(font_size * f64::from(pango::SCALE));
    layout.set_font_description(Some(&description));
    layout.set_alignment(pango::Alignment::Left);
    cr.set_font_options(&options);
    cr.move_to(pos[0], pos[1]);
    pangocairo::functions::show_layout(cr, &layout);
}

fn stroke_colour(stroke: &Stroke) -> &str {
    match stroke {
        Stroke::Freehand { colour, .. }
        | Stroke::Arrow { colour, .. }
        | Stroke::Rect { colour, .. }
        | Stroke::Text { colour, .. } => colour,
    }
}

/// Image-space bounds of one stroke including its ink width.
pub fn stroke_bounds(stroke: &Stroke) -> Rect {
    let pad = ink_padding(stroke);
    match stroke {
        Stroke::Freehand { points, .. } => {
            if points.is_empty() {
                return Rect::new(0.0, 0.0, 0.0, 0.0);
            }
            let (mut min_x, mut max_x) = (points[0][0], points[0][0]);
            let (mut min_y, mut max_y) = (points[0][1], points[0][1]);
            for point in &points[1..] {
                min_x = min_x.min(point[0]);
                max_x = max_x.max(point[0]);
                min_y = min_y.min(point[1]);
                max_y = max_y.max(point[1]);
            }
            Rect::new(
                min_x - pad,
                min_y - pad,
                (max_x - min_x) + pad * 2.0,
                (max_y - min_y) + pad * 2.0,
            )
        }
        Stroke::Arrow {
            from, to, width, ..
        } => {
            let mut min_x = from[0].min(to[0]);
            let mut max_x = from[0].max(to[0]);
            let mut min_y = from[1].min(to[1]);
            let mut max_y = from[1].max(to[1]);
            if let Some(ends) = arrow_wings(*from, *to, *width) {
                for end in ends {
                    min_x = min_x.min(end[0]);
                    max_x = max_x.max(end[0]);
                    min_y = min_y.min(end[1]);
                    max_y = max_y.max(end[1]);
                }
            }
            Rect::new(
                min_x - pad,
                min_y - pad,
                (max_x - min_x) + pad * 2.0,
                (max_y - min_y) + pad * 2.0,
            )
        }
        Stroke::Rect { from, to, .. } => Rect::new(
            from[0].min(to[0]) - pad,
            from[1].min(to[1]) - pad,
            (to[0] - from[0]).abs() + pad * 2.0,
            (to[1] - from[1]).abs() + pad * 2.0,
        ),
        Stroke::Text {
            pos,
            text,
            font_size,
            ..
        } => Rect::new(
            pos[0],
            pos[1],
            (text.chars().count() as f64 * font_size * 0.6).max(*font_size),
            font_size * 1.2,
        ),
    }
}

fn ink_padding(stroke: &Stroke) -> f64 {
    match stroke {
        Stroke::Text { .. } => 0.0,
        Stroke::Freehand {
            highlighter: true,
            width,
            ..
        } => width * HIGHLIGHT_WIDTH_MULT / 2.0,
        other => stroke_line_width(other) / 2.0,
    }
}

/// True when `point` is within `tolerance` of the stroke's ink.
pub fn hit_test_stroke(stroke: &Stroke, point: [f64; 2], tolerance: f64) -> bool {
    let pad = ink_padding(stroke) + tolerance;
    match stroke {
        Stroke::Freehand { points, .. } => {
            if points.is_empty() {
                return false;
            }
            if points.len() == 1 {
                return distance(points[0], point) <= pad.max(1.0);
            }
            points
                .windows(2)
                .any(|pair| point_segment_distance(point, pair[0], pair[1]) <= pad)
        }
        Stroke::Arrow {
            from, to, width, ..
        } => {
            let reach = width / 2.0 + tolerance;
            if point_segment_distance(point, *from, *to) <= reach {
                return true;
            }
            match arrow_wings(*from, *to, *width) {
                Some(ends) => ends
                    .iter()
                    .any(|end| point_segment_distance(point, *to, *end) <= reach),
                None => distance(*to, point) <= reach.max(1.0),
            }
        }
        Stroke::Rect {
            from,
            to,
            ellipse,
            width,
            ..
        } => {
            let reach = width / 2.0 + tolerance;
            if *ellipse {
                let rx = (to[0] - from[0]).abs() / 2.0;
                let ry = (to[1] - from[1]).abs() / 2.0;
                if rx < 0.5 || ry < 0.5 {
                    return false;
                }
                let cx = (from[0] + to[0]) / 2.0;
                let cy = (from[1] + to[1]) / 2.0;
                let dx = (point[0] - cx) / (rx + reach);
                let dy = (point[1] - cy) / (ry + reach);
                let outer = dx * dx + dy * dy <= 1.0;
                let inner_dx = (point[0] - cx) / (rx - reach).max(1e-6);
                let inner_dy = (point[1] - cy) / (ry - reach).max(1e-6);
                let inner =
                    rx > reach && ry > reach && inner_dx * inner_dx + inner_dy * inner_dy <= 1.0;
                outer && !inner
            } else {
                let min_x = from[0].min(to[0]);
                let max_x = from[0].max(to[0]);
                let min_y = from[1].min(to[1]);
                let max_y = from[1].max(to[1]);
                let left = [min_x, min_y];
                let top = [max_x, min_y];
                let right = [max_x, max_y];
                let bottom = [min_x, max_y];
                point_segment_distance(point, left, bottom) <= reach
                    || point_segment_distance(point, bottom, right) <= reach
                    || point_segment_distance(point, right, top) <= reach
                    || point_segment_distance(point, top, left) <= reach
            }
        }
        Stroke::Text { .. } => {
            let bounds = stroke_bounds(stroke);
            point[0] >= bounds.x - tolerance
                && point[0] < bounds.right() + tolerance
                && point[1] >= bounds.y - tolerance
                && point[1] < bounds.bottom() + tolerance
        }
    }
}

fn distance(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn point_segment_distance(point: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let length_sq = dx * dx + dy * dy;
    if length_sq <= f64::EPSILON {
        return distance(point, a);
    }
    let t = (((point[0] - a[0]) * dx + (point[1] - a[1]) * dy) / length_sq).clamp(0.0, 1.0);
    let proj = [a[0] + t * dx, a[1] + t * dy];
    distance(point, proj)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_ui::{HeadlessSurface, RenderTarget};

    fn pixel(surface: &cairo::ImageSurface, x: i32, y: i32) -> (u8, u8, u8, u8) {
        let stride = surface.stride();
        let mut out = (0, 0, 0, 0);
        let _ = surface.with_data(|data| {
            let offset = (y * stride + x * 4) as usize;
            out = (
                data[offset + 2],
                data[offset + 1],
                data[offset],
                data[offset + 3],
            );
        });
        out
    }

    #[test]
    fn tool_names_and_colours_match_expected_spellings() {
        assert_eq!(ToolMode::parse("pen"), Some(ToolMode::Freehand));
        assert_eq!(ToolMode::parse("circle"), Some(ToolMode::Ellipse));
        assert_eq!(ToolMode::parse("unknown"), None);
        assert_eq!(ToolMode::Freehand.as_str(), "freehand");
        assert_eq!(hex_to_rgb("#ff8000"), [1.0, 128.0 / 255.0, 0.0]);
        assert_eq!(hex_to_rgb("nope"), [0.15, 0.15, 0.15]);
    }

    #[test]
    fn stroke_serializes_with_old_type_tags() {
        let stroke = Stroke::Rect {
            colour: "#8ab5f7".into(),
            width: 9.0,
            from: [1.0, 2.0],
            to: [3.0, 4.0],
            ellipse: false,
        };
        let value = serde_json::to_value(&stroke).unwrap();
        assert_eq!(value["type"], "rect");
        assert_eq!(value["from"], serde_json::json!([1.0, 2.0]));
        assert!(value.get("ellipse").is_none());
    }

    #[test]
    fn arrow_wing_length_scales_with_stroke_width() {
        let from = [0.0, 0.0];
        let to = [100.0, 0.0];
        let ends = arrow_wings(from, to, 2.0).unwrap();
        assert!((ends[0][0] - (100.0 - 8.0 * (PI / 6.0).cos())).abs() < 1e-9);
        assert!((ends[0][1] + 8.0 * (PI / 6.0).sin()).abs() < 1e-9);
        assert!((ends[1][1] - 8.0 * (PI / 6.0).sin()).abs() < 1e-9);
        let wide = arrow_wings(from, to, 10.0).unwrap();
        assert!((wide[0][0] - (100.0 - 40.0 * (PI / 6.0).cos())).abs() < 1e-9);
        assert!(arrow_wings(from, from, 4.0).is_none());
    }

    #[test]
    fn stroke_width_scales_with_the_shorter_image_side() {
        assert_eq!(image_stroke_scale(1920.0, 1080.0), 1.0);
        assert_eq!(image_stroke_scale(1080.0, 1920.0), 1.0);
        assert!((image_stroke_scale(540.0, 960.0) - 0.5).abs() < 1e-12);
        assert!((image_stroke_scale(2160.0, 3840.0) - 2.0).abs() < 1e-12);
        assert!((stroke_width_for_image(9.0, 360.0, 640.0) - 3.0).abs() < 1e-12);
        assert_eq!(image_stroke_scale(0.0, 1080.0), 1.0);
        assert_eq!(image_stroke_scale(1080.0, 0.0), 1.0);
        assert_eq!(image_stroke_scale(f64::NAN, 1080.0), 1.0);
        assert_eq!(image_stroke_scale(f64::INFINITY, 1080.0), 1.0);
        assert_eq!(stroke_width_for_image(9.0, 0.0, 0.0), 9.0);
        assert_eq!(stroke_width_for_image(0.0, 1080.0, 1080.0), 1.0);
        assert!(image_stroke_scale(16.0, 16.0) > 0.0);
        assert!(
            (image_stroke_scale(32.0, 32.0) / image_stroke_scale(16.0, 16.0) - 2.0).abs() < 1e-12
        );
    }

    #[test]
    fn freehand_renders_dot_polyline_and_translucent_highlighter() {
        let stroke = Stroke::Freehand {
            colour: "#ff0000".into(),
            width: 4.0,
            points: vec![[10.0, 10.0]],
            highlighter: false,
        };
        let surface = HeadlessSurface::render(RenderTarget::new(20.0, 20.0, 1.0), |canvas| {
            render_stroke(canvas, &stroke, 1.0);
        })
        .unwrap();
        assert_eq!(pixel(&surface, 10, 10).0, 255);
        assert_eq!(pixel(&surface, 10, 10).3, 255);
        let line = Stroke::Freehand {
            colour: "#ff0000".into(),
            width: 4.0,
            points: vec![[4.0, 10.0], [16.0, 10.0]],
            highlighter: false,
        };
        let surface = HeadlessSurface::render(RenderTarget::new(20.0, 20.0, 1.0), |canvas| {
            render_stroke(canvas, &line, 1.0);
        })
        .unwrap();
        assert_eq!(pixel(&surface, 10, 10), (255, 0, 0, 255));
        assert_eq!(pixel(&surface, 10, 14).3, 0);
        let highlight = Stroke::Freehand {
            colour: "#ff0000".into(),
            width: 4.0,
            points: vec![[4.0, 10.0], [16.0, 10.0]],
            highlighter: true,
        };
        let surface = HeadlessSurface::render(RenderTarget::new(20.0, 20.0, 1.0), |canvas| {
            render_stroke(canvas, &highlight, 1.0);
        })
        .unwrap();
        let alpha = pixel(&surface, 10, 10).3;
        assert!(alpha > 80 && alpha < 100, "highlighter alpha was {alpha}");
    }

    #[test]
    fn arrow_rect_and_ellipse_draw_expected_pixels() {
        let arrow = Stroke::Arrow {
            colour: "#00ff00".into(),
            width: 2.0,
            from: [4.0, 10.0],
            to: [24.0, 10.0],
        };
        let surface = HeadlessSurface::render(RenderTarget::new(30.0, 20.0, 1.0), |canvas| {
            render_stroke(canvas, &arrow, 1.0);
        })
        .unwrap();
        assert_eq!(pixel(&surface, 12, 10), (0, 255, 0, 255));
        assert_eq!(pixel(&surface, 4, 10).1, 255);

        let rect = Stroke::Rect {
            colour: "#0000ff".into(),
            width: 2.0,
            from: [4.0, 4.0],
            to: [16.0, 16.0],
            ellipse: false,
        };
        let surface = HeadlessSurface::render(RenderTarget::new(20.0, 20.0, 1.0), |canvas| {
            render_stroke(canvas, &rect, 1.0);
        })
        .unwrap();
        assert_eq!(pixel(&surface, 10, 4).2, 255);
        assert_eq!(pixel(&surface, 10, 10).3, 0);

        let ellipse = match &rect {
            Stroke::Rect {
                colour,
                width,
                from,
                to,
                ..
            } => Stroke::Rect {
                colour: colour.clone(),
                width: *width,
                from: *from,
                to: *to,
                ellipse: true,
            },
            other => unreachable!("{other:?}"),
        };
        let surface = HeadlessSurface::render(RenderTarget::new(20.0, 20.0, 1.0), |canvas| {
            render_stroke(canvas, &ellipse, 1.0);
        })
        .unwrap();
        assert_eq!(pixel(&surface, 10, 4).2, 255);
        assert_eq!(pixel(&surface, 4, 10).2, 255);
        assert_eq!(pixel(&surface, 10, 10).3, 0);
    }

    #[test]
    fn text_stroke_draws_ink_at_its_position() {
        let stroke = Stroke::Text {
            colour: "#ffffff".into(),
            width: 9.0,
            pos: [2.0, 2.0],
            text: "T".into(),
            font_size: 20.0,
        };
        let surface = HeadlessSurface::render(RenderTarget::new(40.0, 40.0, 1.0), |canvas| {
            render_stroke(canvas, &stroke, 1.0);
        })
        .unwrap();
        let mut lit = false;
        for y in 0..40 {
            for x in 0..40 {
                if pixel(&surface, x, y).3 > 0 {
                    lit = true;
                }
            }
        }
        assert!(lit);
    }

    #[test]
    fn hit_testing_matches_stroke_geometry_and_bounds() {
        let line = Stroke::Freehand {
            colour: "#ff0000".into(),
            width: 4.0,
            points: vec![[2.0, 10.0], [20.0, 10.0]],
            highlighter: false,
        };
        assert!(hit_test_stroke(&line, [10.0, 11.0], 0.0));
        assert!(!hit_test_stroke(&line, [10.0, 15.0], 0.0));
        let rect = Stroke::Rect {
            colour: "#000000".into(),
            width: 2.0,
            from: [5.0, 5.0],
            to: [25.0, 25.0],
            ellipse: false,
        };
        assert!(hit_test_stroke(&rect, [15.0, 5.0], 0.5));
        assert!(!hit_test_stroke(&rect, [15.0, 15.0], 0.5));
        let bounds = stroke_bounds(&rect);
        assert_eq!(bounds, Rect::new(4.0, 4.0, 22.0, 22.0));
    }

    #[test]
    fn render_target_scale_scales_strokes() {
        let stroke = Stroke::Freehand {
            colour: "#ff0000".into(),
            width: 2.0,
            points: vec![[0.0, 0.0], [10.0, 0.0]],
            highlighter: false,
        };
        let surface = HeadlessSurface::render(RenderTarget::new(30.0, 10.0, 2.0), |canvas| {
            render_stroke(canvas, &stroke, 1.0);
        })
        .unwrap();
        assert_eq!(pixel(&surface, 20, 0).0, 255);
        assert_eq!(pixel(&surface, 20, 10).3, 0);
    }
}
