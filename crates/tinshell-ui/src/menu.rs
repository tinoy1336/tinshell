//! Fixed-width item menu panel with placement and row hit testing.

use tinshell_draw::{Canvas, CornerRadii, Point, Rect};

use crate::geometry::Size;
use crate::popup::{PopupPlacement, PopupSide};
use crate::row::{RowItem, RowState, draw_row};
use crate::style::UiStyle;

/// One menu entry.
#[derive(Debug, Clone, PartialEq)]
pub struct MenuItem {
    pub item: RowItem,
}

impl MenuItem {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            item: RowItem::new(label),
        }
    }

    pub fn glyph(mut self, glyph: impl Into<String>) -> Self {
        self.item = self.item.glyph(glyph);
        self
    }

    pub fn trailing(mut self, text: impl Into<String>) -> Self {
        self.item = self.item.trailing(text);
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.item = self.item.enabled(enabled);
        self
    }
}

/// Open menu panel with optional hovered and active rows.
#[derive(Debug, Clone, PartialEq)]
pub struct Menu {
    pub rect: Rect,
    pub items: Vec<MenuItem>,
    pub hovered: Option<usize>,
    pub active: Option<usize>,
    pub pad: f64,
    pub row_height: f64,
}

impl Menu {
    /// Build a menu from an anchor rectangle using popup placement.
    pub fn anchored(
        anchor: Rect,
        width: f64,
        items: Vec<MenuItem>,
        bounds: Rect,
        style: &UiStyle,
    ) -> Self {
        let pad = style.row_padding.0;
        let height = pad * 2.0 + items.len() as f64 * style.row_height;
        let rect = PopupPlacement::new(anchor, Size::new(width, height), bounds)
            .side(PopupSide::Auto)
            .place();
        Self {
            rect,
            items,
            hovered: None,
            active: None,
            pad,
            row_height: style.row_height,
        }
    }

    /// Rectangle of one row.
    pub fn item_rect(&self, index: usize) -> Rect {
        Rect::new(
            self.rect.x + 2.0,
            self.rect.y + self.pad + index as f64 * self.row_height,
            (self.rect.width - 4.0).max(0.0),
            self.row_height,
        )
    }

    /// Row index under `point`, if any.
    pub fn hit_index(&self, point: Point) -> Option<usize> {
        if !crate::geometry::rect_contains(self.rect, point) {
            return None;
        }
        let local = (point.y - self.rect.y - self.pad).max(0.0);
        let index = (local / self.row_height).floor() as usize;
        (index < self.items.len()).then_some(index)
    }

    /// Width of the whole panel for a column of labels, clamped by `max_width`.
    pub fn width_for(style: &UiStyle, max_width: f64) -> f64 {
        max_width.max(160.0) + style.row_padding.1 * 2.0
    }

    /// Paint the panel and its rows.
    pub fn draw(&self, canvas: &Canvas, style: &UiStyle) {
        canvas.fill_rounded_rect(
            self.rect,
            CornerRadii::uniform(style.panel_radius),
            style.panel,
        );
        canvas.stroke_rounded_rect(
            self.rect,
            CornerRadii::uniform(style.panel_radius),
            style.hairline,
            1.0,
        );
        for (index, entry) in self.items.iter().enumerate() {
            let state = RowState {
                hovered: self.hovered == Some(index),
                active: self.active == Some(index),
                focused: self.hovered == Some(index),
            };
            draw_row(canvas, style, self.item_rect(index), &entry.item, state);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_hit_test_maps_point_to_row() {
        let style = UiStyle::builtin();
        let bounds = Rect::new(0.0, 0.0, 800.0, 600.0);
        let anchor = Rect::new(100.0, 300.0, 34.0, 34.0);
        let menu = Menu::anchored(
            anchor,
            300.0,
            vec![
                MenuItem::new("one"),
                MenuItem::new("two"),
                MenuItem::new("three"),
            ],
            bounds,
            &style,
        );
        let second = menu.item_rect(1);
        assert_eq!(
            menu.hit_index(Point::new(second.x + 5.0, second.y + 5.0)),
            Some(1)
        );
        assert_eq!(menu.hit_index(Point::new(0.0, 0.0)), None);
        assert_eq!(
            menu.hit_index(Point::new(second.x + 5.0, menu.rect.bottom() + 1.0)),
            None
        );
    }
}
