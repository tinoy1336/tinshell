//! Geometry helpers and Cairo painting macros for headless renders.
//! `tinshell-ui` does not re-export its draw types, so the macros expand
//! inside the callback where the context type stays inferred.

use tinshell_ui::{HeadlessSurface, RenderTarget};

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

/// Measure one text run at `size` with the Cairo toy text backend.
pub fn measure_text_width(text: &str, size: f64) -> f64 {
    let mut width = 0.0;
    let target = RenderTarget::new(1.0, 1.0, 1.0);
    let _ = HeadlessSurface::render(target, |canvas| {
        let cr = canvas.context();
        cr.set_font_size(size);
        if let Ok(extents) = cr.text_extents(text) {
            width = extents.x_advance();
        }
    });
    width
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
        let cr = $cr;
        let rect = $rect;
        let text = $text;
        let colour = $colour;
        let _ = cr.save();
        cr.set_font_size($size);
        cr.set_source_rgba(colour.r, colour.g, colour.b, colour.a);
        let fitted: String = {
            let mut raw = text.to_string();
            if let Ok(ext) = cr.text_extents(&raw) {
                if ext.x_advance() > rect.width && rect.width > 0.0 {
                    let mut prefix = String::new();
                    for ch in text.chars() {
                        let candidate = format!("{prefix}{ch}…");
                        let fits = cr
                            .text_extents(&candidate)
                            .map(|ext| ext.x_advance() <= rect.width)
                            .unwrap_or(false);
                        if !fits {
                            break;
                        }
                        prefix.push(ch);
                    }
                    raw = format!("{prefix}…");
                }
            }
            raw
        };
        let extents = cr.text_extents(&fitted).ok();
        let (width, height, x_bearing, y_bearing) = extents
            .map(|ext| {
                (
                    ext.x_advance(),
                    ext.height(),
                    ext.x_bearing(),
                    ext.y_bearing(),
                )
            })
            .unwrap_or((0.0, $size, 0.0, -$size));
        let x = match $align {
            $crate::paint::PaintAlign::Left => rect.x,
            $crate::paint::PaintAlign::Centre => rect.x + (rect.width - width) / 2.0,
            $crate::paint::PaintAlign::Right => rect.right() - width,
        };
        let y = rect.y + (rect.height - height) / 2.0 - y_bearing;
        cr.move_to(x - x_bearing, y);
        let _ = cr.show_text(&fitted);
        let _ = cr.restore();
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
        let lines = wrap_text("hello world\nnext", 12.0, 30.0);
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
