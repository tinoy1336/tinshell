//! Logical-pixel geometry helpers shared by widgets.

use tinshell_draw::{Point, Rect};
use tinshell_window::{ContentExtent, InputRegion, RectI};

/// Width and height in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

impl Size {
    pub const fn new(width: f64, height: f64) -> Self {
        Self { width, height }
    }

    pub const fn zero() -> Self {
        Self::new(0.0, 0.0)
    }

    /// Whole logical-pixel content extent; a non-positive axis stays unset so
    /// the surface keeps its declared dimension.
    pub fn content_extent(self) -> ContentExtent {
        let axis =
            |value: f64| (value.is_finite() && value > 0.0).then(|| value.round().max(1.0) as u32);
        ContentExtent::axes(axis(self.width), axis(self.height))
    }
}

/// Edge spacing in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Insets {
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    pub left: f64,
}

impl Insets {
    pub const fn new(top: f64, right: f64, bottom: f64, left: f64) -> Self {
        Self {
            top,
            right,
            bottom,
            left,
        }
    }

    pub const fn all(value: f64) -> Self {
        Self::new(value, value, value, value)
    }

    pub const fn horizontal_vertical(horizontal: f64, vertical: f64) -> Self {
        Self::new(vertical, horizontal, vertical, horizontal)
    }
}

/// Half-open containment with float coordinates.
pub fn rect_contains(rect: Rect, point: Point) -> bool {
    point.x >= rect.x && point.y >= rect.y && point.x < rect.right() && point.y < rect.bottom()
}

/// Shrink a rectangle by edge insets, keeping zero minimum sizes.
pub fn rect_inset(rect: Rect, insets: Insets) -> Rect {
    let width = (rect.width - insets.left - insets.right).max(0.0);
    let height = (rect.height - insets.top - insets.bottom).max(0.0);
    Rect::new(rect.x + insets.left, rect.y + insets.top, width, height)
}

/// Move a rectangle to a new origin.
pub fn rect_at(rect: Rect, x: f64, y: f64) -> Rect {
    Rect::new(x, y, rect.width, rect.height)
}

/// Convert a logical rectangle to integer surface pixels at `scale`.
pub fn to_wire_rect(rect: Rect, scale: f64) -> RectI {
    let x = (rect.x * scale).round() as i32;
    let y = (rect.y * scale).round() as i32;
    let width = (rect.width * scale).round() as i32;
    let height = (rect.height * scale).round() as i32;
    RectI::new(x, y, width, height)
}

/// Build an input region from logical rectangles at `scale`.
pub fn input_region(rects: &[Rect], scale: f64) -> InputRegion {
    let mut region = InputRegion::new();
    for rect in rects {
        region.add(to_wire_rect(*rect, scale));
    }
    region
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_open_rect_edges_are_testable() {
        let rect = Rect::new(10.0, 20.0, 30.0, 40.0);
        assert!(rect_contains(rect, Point::new(10.0, 20.0)));
        assert!(rect_contains(rect, Point::new(39.9, 59.9)));
        assert!(!rect_contains(rect, Point::new(40.0, 59.0)));
        assert!(!rect_contains(rect, Point::new(39.0, 60.0)));
    }

    #[test]
    fn size_content_extent_rounds_positive_axes_and_leaves_empty_axes_unset() {
        assert_eq!(
            Size::new(319.6, 84.2).content_extent(),
            ContentExtent::new(320, 84)
        );
        assert_eq!(
            Size::new(0.0, -2.0).content_extent(),
            ContentExtent::axes(None, None)
        );
        assert_eq!(
            Size::new(f64::NAN, 12.0).content_extent(),
            ContentExtent::axes(None, Some(12))
        );
    }

    #[test]
    fn inset_and_wire_scaling_round_pixels() {
        let rect = rect_inset(
            Rect::new(0.0, 0.0, 100.0, 50.0),
            Insets::new(5.0, 10.0, 5.0, 10.0),
        );
        assert_eq!(rect, Rect::new(10.0, 5.0, 80.0, 40.0));
        assert_eq!(to_wire_rect(rect, 2.0), RectI::new(20, 10, 160, 80));
        let region = input_region(&[rect], 1.0);
        assert_eq!(region.rects(), &[RectI::new(10, 5, 80, 40)]);
    }
}
