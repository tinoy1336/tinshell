//! Scroll offset state, visible range and scrollbar thumb geometry.

use tinshell_draw::{Canvas, CornerRadii, Paint, Rect};

use crate::style::UiStyle;

/// Scroll position for a clipped list.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ScrollState {
    pub offset: f64,
    pub content: f64,
    pub viewport: f64,
}

impl ScrollState {
    pub fn new(content: f64, viewport: f64) -> Self {
        Self {
            offset: 0.0,
            content: content.max(0.0),
            viewport: viewport.max(0.0),
        }
    }

    /// Largest useful offset.
    pub fn max_offset(&self) -> f64 {
        (self.content - self.viewport).max(0.0)
    }

    /// Move by `dy` and clamp to the content bounds. Returns true when the
    /// offset changed.
    pub fn scroll_by(&mut self, dy: f64) -> bool {
        let next = (self.offset + dy).clamp(0.0, self.max_offset());
        let changed = (next - self.offset).abs() > f64::EPSILON;
        self.offset = next;
        changed
    }

    /// Update content and viewport heights, keeping the offset in range.
    pub fn resize(&mut self, content: f64, viewport: f64) {
        self.content = content.max(0.0);
        self.viewport = viewport.max(0.0);
        self.offset = self.offset.clamp(0.0, self.max_offset());
    }

    /// Jump to an offset, clamped to the content bounds.
    pub fn scroll_to(&mut self, offset: f64) -> bool {
        let next = offset.clamp(0.0, self.max_offset());
        let changed = (next - self.offset).abs() > f64::EPSILON;
        self.offset = next;
        changed
    }

    /// Scroll the least amount that makes row `index` visible.
    pub fn ensure_visible(&mut self, index: usize, row_height: f64) -> bool {
        if row_height <= 0.0 {
            return false;
        }
        let top = index as f64 * row_height;
        let bottom = top + row_height;
        if top < self.offset {
            self.scroll_to(top)
        } else if bottom > self.offset + self.viewport {
            self.scroll_to(bottom - self.viewport)
        } else {
            false
        }
    }

    /// Index range of rows visible at `row_height`.
    pub fn visible_range(&self, row_height: f64) -> (usize, usize) {
        if row_height <= 0.0 || self.viewport <= 0.0 {
            return (0, 0);
        }
        let start = (self.offset / row_height).floor().max(0.0) as usize;
        let end = ((self.offset + self.viewport) / row_height).ceil() as usize;
        (start, end)
    }

    /// Scrollbar thumb rectangle inside a vertical track.
    pub fn thumb_rect(&self, track: Rect) -> Option<Rect> {
        if self.content <= self.viewport || self.content <= 0.0 {
            return None;
        }
        let ratio = (self.viewport / self.content).clamp(0.0, 1.0);
        let height = (track.height * ratio).max(12.0).min(track.height);
        let max_offset = self.max_offset();
        let travel = (track.height - height).max(0.0);
        let y = if max_offset > 0.0 {
            track.y + travel * (self.offset / max_offset).clamp(0.0, 1.0)
        } else {
            track.y
        };
        Some(Rect::new(track.x, y, track.width, height))
    }
}

/// Paint a GTK overlay scrollbar thumb with its trough wash and overlap.
pub fn draw_overlay_scrollbar(canvas: &Canvas, thumb: Rect, horizontal: bool) {
    let radii = CornerRadii::uniform(1.0);
    canvas.fill_rounded_rect_masked(thumb, radii, Paint::new(1.0, 1.0, 1.0, 0.22));
    let (wash, overlap) = if horizontal {
        (
            Rect::new(
                thumb.x + 5.0,
                thumb.y - 3.0,
                (thumb.width - 10.0).max(0.0),
                8.0,
            ),
            Rect::new(
                thumb.x + 5.0,
                thumb.y,
                (thumb.width - 10.0).max(0.0),
                thumb.height,
            ),
        )
    } else {
        (
            Rect::new(
                thumb.x - 3.0,
                thumb.y + 5.0,
                8.0,
                (thumb.height - 10.0).max(0.0),
            ),
            Rect::new(
                thumb.x,
                thumb.y + 5.0,
                thumb.width,
                (thumb.height - 10.0).max(0.0),
            ),
        )
    };
    canvas.fill_rect(wash, Paint::new(0.0, 0.0, 0.0, 44.0 / 255.0));
    if overlap.width > 0.0 && overlap.height > 0.0 {
        let cr = canvas.context();
        let _ = cr.save();
        cr.set_operator(cairo::Operator::Source);
        cr.set_source_rgba(74.0 / 255.0, 74.0 / 255.0, 75.0 / 255.0, 173.0 / 255.0);
        cr.rectangle(overlap.x, overlap.y, overlap.width, overlap.height);
        let _ = cr.fill();
        let _ = cr.restore();
    }
}

/// Paint a thin scrollbar thumb when the content overflows.
pub fn draw_scrollbar(canvas: &Canvas, style: &UiStyle, track: Rect, state: &ScrollState) {
    if let Some(thumb) = state.thumb_rect(track) {
        canvas.fill_rounded_rect(
            thumb,
            CornerRadii::uniform(thumb.width / 2.0),
            style.ink_faint,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ensure_visible_moves_the_minimum_offset() {
        let mut state = ScrollState::new(200.0, 50.0);
        assert!(!state.ensure_visible(1, 20.0));
        assert!(state.ensure_visible(5, 20.0));
        assert_eq!(state.offset, 70.0);
        assert!(state.ensure_visible(0, 20.0));
        assert_eq!(state.offset, 0.0);
        assert!(state.scroll_to(500.0));
        assert_eq!(state.offset, 150.0);
    }

    #[test]
    fn scroll_clamps_to_content_and_reports_visible_rows() {
        let mut state = ScrollState::new(100.0, 40.0);
        assert!(!state.scroll_by(-10.0));
        assert!(state.scroll_by(30.0));
        assert_eq!(state.offset, 30.0);
        assert!(state.scroll_by(500.0));
        assert_eq!(state.offset, 60.0);
        assert_eq!(state.visible_range(20.0), (3, 5));
        state.resize(30.0, 40.0);
        assert_eq!(state.offset, 0.0);
    }

    #[test]
    fn thumb_geometry_tracks_offset_and_hides_when_content_fits() {
        let track = Rect::new(98.0, 0.0, 2.0, 100.0);
        let mut state = ScrollState::new(200.0, 50.0);
        let top = state.thumb_rect(track).unwrap();
        assert_eq!(top.y, 0.0);
        assert_eq!(top.height, 25.0);
        state.offset = 150.0;
        let bottom = state.thumb_rect(track).unwrap();
        assert_eq!(bottom.y, 75.0);
        let fitting = ScrollState::new(20.0, 50.0);
        assert_eq!(fitting.thumb_rect(track), None);
    }
}
