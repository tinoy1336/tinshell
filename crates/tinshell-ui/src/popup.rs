//! Popup placement relative to an anchor rectangle.

use tinshell_draw::{Point, Rect};

use crate::geometry::{Size, rect_contains};

/// Preferred popup side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopupSide {
    Above,
    Below,
    Right,
    Left,
    Auto,
}

/// Placement inputs for an anchored popup.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PopupPlacement {
    pub anchor: Rect,
    pub size: Size,
    pub bounds: Rect,
    pub side: PopupSide,
    pub gap: f64,
}

impl PopupPlacement {
    pub fn new(anchor: Rect, size: Size, bounds: Rect) -> Self {
        Self {
            anchor,
            size,
            bounds,
            side: PopupSide::Auto,
            gap: 8.0,
        }
    }

    pub fn side(mut self, side: PopupSide) -> Self {
        self.side = side;
        self
    }

    pub fn gap(mut self, gap: f64) -> Self {
        self.gap = gap;
        self
    }

    /// Resolve the popup rectangle, clamped inside `bounds`.
    pub fn place(&self) -> Rect {
        let below_space = self.bounds.bottom() - self.anchor.bottom() - self.gap;
        let above_space = self.anchor.y - self.bounds.y - self.gap;
        let side = match self.side {
            PopupSide::Auto => {
                let fits_below = below_space >= self.size.height;
                let fits_above = above_space >= self.size.height;
                if fits_below {
                    PopupSide::Below
                } else if fits_above || above_space >= below_space {
                    PopupSide::Above
                } else {
                    PopupSide::Below
                }
            }
            other => other,
        };
        let (x, y) = match side {
            PopupSide::Below => (
                self.anchor.x + (self.anchor.width - self.size.width) / 2.0,
                self.anchor.bottom() + self.gap,
            ),
            PopupSide::Above => (
                self.anchor.x + (self.anchor.width - self.size.width) / 2.0,
                self.anchor.y - self.gap - self.size.height,
            ),
            PopupSide::Right => (
                self.anchor.right() + self.gap,
                self.anchor.y + (self.anchor.height - self.size.height) / 2.0,
            ),
            PopupSide::Left => (
                self.anchor.x - self.gap - self.size.width,
                self.anchor.y + (self.anchor.height - self.size.height) / 2.0,
            ),
            PopupSide::Auto => unreachable!("auto side resolved above"),
        };
        let x = clamp_axis(x, self.size.width, self.bounds.x, self.bounds.right());
        let y = clamp_axis(y, self.size.height, self.bounds.y, self.bounds.bottom());
        Rect::new(x, y, self.size.width, self.size.height)
    }
}

fn clamp_axis(value: f64, size: f64, min: f64, max: f64) -> f64 {
    let limit = (max - size).max(min);
    value.clamp(min, limit)
}

/// True when `point` lies in the placement's anchor or resolved popup.
pub fn popup_contains(placement: &PopupPlacement, point: Point) -> bool {
    rect_contains(placement.anchor, point) || rect_contains(placement.place(), point)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_prefers_below_then_above_and_clamps_to_bounds() {
        let bounds = Rect::new(0.0, 0.0, 800.0, 600.0);
        let anchor = Rect::new(100.0, 400.0, 40.0, 40.0);
        let below = PopupPlacement::new(anchor, Size::new(320.0, 100.0), bounds).place();
        assert_eq!(below, Rect::new(0.0, 448.0, 320.0, 100.0));
        let tall_anchor = Rect::new(100.0, 520.0, 40.0, 40.0);
        let above = PopupPlacement::new(tall_anchor, Size::new(320.0, 200.0), bounds).place();
        assert_eq!(above.y, 520.0 - 8.0 - 200.0);
        assert_eq!(above.x, 0.0);
    }

    #[test]
    fn explicit_sides_place_around_anchor() {
        let bounds = Rect::new(0.0, 0.0, 1000.0, 800.0);
        let anchor = Rect::new(300.0, 300.0, 40.0, 40.0);
        let right = PopupPlacement::new(anchor, Size::new(120.0, 80.0), bounds)
            .side(PopupSide::Right)
            .place();
        assert_eq!(right, Rect::new(348.0, 280.0, 120.0, 80.0));
        let left = PopupPlacement::new(anchor, Size::new(120.0, 80.0), bounds)
            .side(PopupSide::Left)
            .place();
        assert_eq!(left, Rect::new(172.0, 280.0, 120.0, 80.0));
    }
}
