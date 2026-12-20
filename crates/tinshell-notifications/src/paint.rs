//! Geometry helpers and Cairo painting macros for headless renders.

use tinshell_ui::{
    HeadlessSurface, Paint as UiPaint, RenderTarget, TextStyle, TextStyleWeight, UiStyle,
    measure_text,
};

use crate::style::Rgba;

/// Logical rectangle used by notification layout.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect2 {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect2 {
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn right(self) -> f64 {
        self.x + self.width
    }

    pub fn bottom(self) -> f64 {
        self.y + self.height
    }

    pub fn contains(self, x: f64, y: f64) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }

    pub fn shifted(self, dx: f64, dy: f64) -> Self {
        Self::new(self.x + dx, self.y + dy, self.width, self.height)
    }

    pub fn inset(self, x: f64, y: f64) -> Self {
        Self::new(
            self.x + x,
            self.y + y,
            (self.width - x * 2.0).max(0.0),
            (self.height - y * 2.0).max(0.0),
        )
    }
}

/// Text horizontal alignment in a box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaintAlign {
    Left,
    Centre,
    Right,
}

/// Convert a notification colour to the shared draw colour.
pub fn ui_paint(colour: Rgba) -> UiPaint {
    UiPaint::new(colour.r, colour.g, colour.b, colour.a)
}

/// Build a shared Pango text style for one notification run.
pub fn ui_text_style(size: f64, colour: Rgba) -> TextStyle {
    let ui = UiStyle::builtin();
    let mut style = TextStyle::new(size, ui_paint(colour));
    style.family = ui.font_family;
    style
}

/// Measure one text run at `size` with the shared Pango layout.
pub fn measure_text_width(text: &str, size: f64) -> f64 {
    let mut width = 0.0;
    let target = RenderTarget::new(1.0, 1.0, 1.0);
    let style = ui_text_style(size, Rgba::new(1.0, 1.0, 1.0, 1.0));
    let _ = HeadlessSurface::render(target, |canvas| {
        width = measure_text(canvas, text, &style).logical_width;
    });
    width
}

/// Measure one text run with an explicit weight.
pub fn measure_text_width_weight(text: &str, size: f64, weight: TextStyleWeight) -> f64 {
    let mut width = 0.0;
    let target = RenderTarget::new(1.0, 1.0, 1.0);
    let mut style = ui_text_style(size, Rgba::new(1.0, 1.0, 1.0, 1.0));
    style.weight = weight;
    let _ = HeadlessSurface::render(target, |canvas| {
        let layout = canvas.pango_layout_logical(text, &style);
        width = canvas.layout_metrics(&layout).logical_width;
    });
    width
}

/// Height of a wrapped text layout at `width` logical pixels.
pub fn measure_wrapped_height(text: &str, size: f64, weight: TextStyleWeight, width: f64) -> f64 {
    let mut height = 0.0;
    let target = RenderTarget::new(1.0, 1.0, 1.0);
    let mut style = ui_text_style(size, Rgba::new(1.0, 1.0, 1.0, 1.0));
    style.weight = weight;
    style.wrap_width = Some(width.max(1.0));
    let _ = HeadlessSurface::render(target, |canvas| {
        let layout = canvas.pango_layout_logical(text, &style);
        let (_, pixel_h) = canvas.layout_pixel_size(&layout);
        height = f64::from(pixel_h);
    });
    height
}

/// Wrap `text` into lines no wider than `max_width`, preserving newlines.
pub fn wrap_text(text: &str, size: f64, max_width: f64) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        if paragraph.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut current = String::new();
        for word in paragraph.split(' ') {
            let candidate = if current.is_empty() {
                word.to_string()
            } else {
                format!("{current} {word}")
            };
            if measure_text_width(&candidate, size) <= max_width || current.is_empty() {
                if measure_text_width(&candidate, size) > max_width && current.is_empty() {
                    // Break a single word that exceeds the line width.
                    let mut piece = String::new();
                    for ch in word.chars() {
                        let next = format!("{piece}{ch}");
                        if measure_text_width(&next, size) > max_width && !piece.is_empty() {
                            lines.push(std::mem::take(&mut piece));
                        }
                        piece.push(ch);
                    }
                    current = piece;
                } else {
                    current = candidate;
                }
            } else {
                lines.push(std::mem::take(&mut current));
                current = word.to_string();
            }
        }
        if !current.is_empty() {
            lines.push(current);
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

macro_rules! rounded_path {
    ($cr:expr, $rect:expr, $radius:expr) => {{
        let cr = $cr;
        let rect = $rect;
        let max: f64 = rect.width.min(rect.height) / 2.0;
        let r: f64 = ($radius as f64).clamp(0.0, max);
        let (x, y, w, h) = (rect.x, rect.y, rect.width, rect.height);
        cr.new_sub_path();
        if r > 0.0 {
            cr.arc(x + w - r, y + r, r, -std::f64::consts::FRAC_PI_2, 0.0);
            cr.arc(x + w - r, y + h - r, r, 0.0, std::f64::consts::FRAC_PI_2);
            cr.arc(
                x + r,
                y + h - r,
                r,
                std::f64::consts::FRAC_PI_2,
                std::f64::consts::PI,
            );
            cr.arc(
                x + r,
                y + r,
                r,
                std::f64::consts::PI,
                3.0 * std::f64::consts::FRAC_PI_2,
            );
        } else {
            cr.move_to(x + w, y);
            cr.line_to(x + w, y + h);
            cr.line_to(x, y + h);
            cr.line_to(x, y);
        }
        cr.close_path();
    }};
}

macro_rules! paint_rounded {
    ($cr:expr, $rect:expr, $radius:expr, $colour:expr) => {{
        let cr = $cr;
        let colour = $colour;
        let _ = cr.save();
        cr.set_source_rgba(colour.r, colour.g, colour.b, colour.a);
        $crate::paint::rounded_path!(cr, $rect, $radius);
        let _ = cr.fill();
        let _ = cr.restore();
    }};
}

macro_rules! paint_rounded_stroke {
    ($cr:expr, $rect:expr, $radius:expr, $colour:expr, $width:expr) => {{
        let cr = $cr;
        let colour = $colour;
        let _ = cr.save();
        cr.set_source_rgba(colour.r, colour.g, colour.b, colour.a);
        cr.set_line_width($width);
        $crate::paint::rounded_path!(cr, $rect, $radius);
        let _ = cr.stroke();
        let _ = cr.restore();
    }};
}

macro_rules! paint_circle {
    ($cr:expr, $cx:expr, $cy:expr, $radius:expr, $colour:expr) => {{
        let cr = $cr;
        let colour = $colour;
        let _ = cr.save();
        cr.set_source_rgba(colour.r, colour.g, colour.b, colour.a);
        cr.new_path();
        cr.arc($cx, $cy, $radius, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
        let _ = cr.restore();
    }};
}

#[allow(unused_macros)]
macro_rules! paint_halo {
    ($cr:expr, $cx:expr, $cy:expr, $radius:expr, $colour:expr, $core_alpha:expr) => {{
        let cr = $cr;
        let colour = $colour;
        for step in (0..8).rev() {
            let fraction = (step as f64 + 1.0) / 8.0;
            let alpha = ($core_alpha) * (1.0 - fraction).powf(1.6);
            if alpha > 0.001 {
                let _ = cr.save();
                cr.set_source_rgba(colour.r, colour.g, colour.b, alpha);
                cr.new_path();
                cr.arc($cx, $cy, $radius * fraction, 0.0, std::f64::consts::TAU);
                let _ = cr.fill();
                let _ = cr.restore();
            }
        }
    }};
}

macro_rules! paint_text {
    ($cr:expr, $rect:expr, $text:expr, $size:expr, $colour:expr, $align:expr) => {{
        let canvas = tinshell_ui::Canvas::new($cr);
        let rect = $rect;
        let text = $text.to_string();
        let style = $crate::paint::ui_text_style($size, $colour);
        let align = match $align {
            $crate::paint::PaintAlign::Left => tinshell_ui::TextAlign::Left,
            $crate::paint::PaintAlign::Centre => tinshell_ui::TextAlign::Center,
            $crate::paint::PaintAlign::Right => tinshell_ui::TextAlign::Right,
        };
        let _ = tinshell_ui::draw_text(
            &canvas,
            tinshell_ui::Rect::new(rect.x, rect.y, rect.width, rect.height),
            &text,
            &style,
            align,
        );
    }};
}

macro_rules! paint_artwork {
    ($cr:expr, $rect:expr, $path:expr, $radius:expr, $cover:expr) => {{
        let canvas = tinshell_ui::Canvas::new($cr);
        let rect = tinshell_ui::Rect::new($rect.x, $rect.y, $rect.width, $rect.height);
        match tinshell_ui::image::load_still(std::path::Path::new($path)) {
            Ok(surface) => {
                let cr = canvas.context();
                let _ = cr.save();
                canvas.rounded_rect_path(rect, tinshell_ui::CornerRadii::uniform($radius));
                cr.clip();
                if $cover {
                    let width = f64::from(surface.width());
                    let height = f64::from(surface.height());
                    let side = width.min(height);
                    let source = tinshell_ui::Rect::new(
                        (width - side) / 2.0,
                        (height - side) / 2.0,
                        side,
                        side,
                    );
                    tinshell_ui::image::paint_image_region(&canvas, &surface, source, rect, 1.0);
                } else {
                    tinshell_ui::image::paint_image(&canvas, &surface, rect, 1.0);
                }
                let _ = cr.restore();
                true
            }
            Err(_) => false,
        }
    }};
}

macro_rules! paint_text_lines {
    ($cr:expr, $rect:expr, $lines:expr, $size:expr, $line_height:expr, $colour:expr, $align:expr) => {{
        let cr = $cr;
        let rect = $rect;
        let mut y = rect.y;
        for line in $lines {
            let line_rect = crate::paint::Rect2::new(rect.x, y, rect.width, $line_height);
            $crate::paint::paint_text!(cr, line_rect, line, $size, $colour, $align);
            y += $line_height;
            if y >= rect.bottom() {
                break;
            }
        }
    }};
}

pub(crate) use paint_text;
pub(crate) use rounded_path;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::Rgba;

    #[test]
    fn rect_geometry_and_wrap_are_deterministic() {
        let rect = Rect2::new(10.0, 20.0, 100.0, 40.0);
        assert_eq!(rect.right(), 110.0);
        assert_eq!(rect.bottom(), 60.0);
        assert!(rect.contains(10.0, 20.0));
        assert!(!rect.contains(110.0, 20.0));
        assert_eq!(rect.inset(5.0, 2.0), Rect2::new(15.0, 22.0, 90.0, 36.0));
        let lines = wrap_text("hello world\nnext", 12.0, 60.0);
        assert!(lines.len() >= 3);
        assert_eq!(lines[0], "hello");
    }

    #[test]
    fn rounded_and_text_painting_render_without_cairo_errors() {
        let target = RenderTarget::new(120.0, 60.0, 1.0);
        let first = HeadlessSurface::render_png(target, |canvas| {
            let cr = canvas.context();
            paint_rounded!(
                cr,
                Rect2::new(4.0, 4.0, 100.0, 40.0),
                10.0,
                Rgba::new(0.1, 0.2, 0.3, 0.8)
            );
            paint_text!(
                cr,
                Rect2::new(8.0, 8.0, 90.0, 20.0),
                "hello",
                12.0,
                Rgba::new(1.0, 1.0, 1.0, 1.0),
                PaintAlign::Left
            );
        })
        .unwrap();
        let second = HeadlessSurface::render_png(target, |canvas| {
            let cr = canvas.context();
            paint_rounded!(
                cr,
                Rect2::new(4.0, 4.0, 100.0, 40.0),
                10.0,
                Rgba::new(0.1, 0.2, 0.3, 0.8)
            );
            paint_text!(
                cr,
                Rect2::new(8.0, 8.0, 90.0, 20.0),
                "hello",
                12.0,
                Rgba::new(1.0, 1.0, 1.0, 1.0),
                PaintAlign::Left
            );
        })
        .unwrap();
        assert_eq!(first, second);
        assert!(first.starts_with(&[0x89, b'P', b'N', b'G']));
    }
}
