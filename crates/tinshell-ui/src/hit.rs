//! Pointer hit regions collected during one frame.

use tinshell_draw::{Point, Rect};
pub use tinshell_window::CursorRole;

use crate::geometry::rect_contains;

/// Stable widget identifier within a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WidgetId(pub u64);

/// One interactive rectangle registered during layout.
#[derive(Debug, Clone, PartialEq)]
pub struct HitRegion {
    pub id: WidgetId,
    pub rect: Rect,
    pub focusable: bool,
    pub scrollable: bool,
    pub cursor: CursorRole,
}

impl HitRegion {
    pub fn new(id: WidgetId, rect: Rect) -> Self {
        Self {
            id,
            rect,
            focusable: false,
            scrollable: false,
            cursor: CursorRole::Default,
        }
    }

    pub fn focusable(mut self) -> Self {
        self.focusable = true;
        self
    }

    pub fn scrollable(mut self) -> Self {
        self.scrollable = true;
        self
    }

    pub fn cursor(mut self, role: CursorRole) -> Self {
        self.cursor = role;
        self
    }
}

/// Ordered hit regions for the current frame. Later regions sit above earlier
/// ones, so a hit test walks the list in reverse.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HitMap {
    regions: Vec<HitRegion>,
}

impl HitMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, region: HitRegion) {
        self.regions.push(region);
    }

    pub fn clear(&mut self) {
        self.regions.clear();
    }

    pub fn regions(&self) -> &[HitRegion] {
        &self.regions
    }

    /// Topmost interactive region at `point`.
    pub fn hit(&self, point: Point) -> Option<WidgetId> {
        self.regions
            .iter()
            .rev()
            .find(|region| rect_contains(region.rect, point))
            .map(|region| region.id)
    }

    /// Topmost scrollable region at `point`.
    pub fn scroll_target(&self, point: Point) -> Option<WidgetId> {
        self.regions
            .iter()
            .rev()
            .find(|region| region.scrollable && rect_contains(region.rect, point))
            .map(|region| region.id)
    }

    /// Cursor role of the topmost region at `point`.
    pub fn cursor_at(&self, point: Point) -> CursorRole {
        self.regions
            .iter()
            .rev()
            .find(|region| rect_contains(region.rect, point))
            .map(|region| region.cursor)
            .unwrap_or(CursorRole::Default)
    }

    pub fn is_focusable(&self, id: WidgetId) -> bool {
        self.regions
            .iter()
            .find(|region| region.id == id)
            .is_some_and(|region| region.focusable)
    }

    /// Move focus to `id` when it is focusable; `None` clears focus.
    pub fn resolve_focus(&self, id: Option<WidgetId>) -> Option<WidgetId> {
        id.filter(|candidate| self.is_focusable(*candidate))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hit_test_returns_topmost_and_scroll_target() {
        let mut map = HitMap::new();
        let low = WidgetId(1);
        let high = WidgetId(2);
        map.push(HitRegion::new(low, Rect::new(0.0, 0.0, 100.0, 100.0)).scrollable());
        map.push(HitRegion::new(high, Rect::new(20.0, 20.0, 20.0, 20.0)).focusable());
        assert_eq!(map.hit(Point::new(25.0, 25.0)), Some(high));
        assert_eq!(map.hit(Point::new(5.0, 5.0)), Some(low));
        assert_eq!(map.hit(Point::new(200.0, 5.0)), None);
        assert_eq!(map.scroll_target(Point::new(25.0, 25.0)), Some(low));
        assert_eq!(map.resolve_focus(Some(high)), Some(high));
        assert_eq!(map.resolve_focus(Some(low)), None);
    }

    #[test]
    fn cursor_role_follows_the_topmost_region_and_defaults_outside() {
        let mut map = HitMap::new();
        map.push(HitRegion::new(
            WidgetId(1),
            Rect::new(0.0, 0.0, 100.0, 100.0),
        ));
        map.push(
            HitRegion::new(WidgetId(2), Rect::new(40.0, 0.0, 8.0, 100.0))
                .cursor(CursorRole::EwResize),
        );
        assert_eq!(map.cursor_at(Point::new(44.0, 50.0)), CursorRole::EwResize);
        assert_eq!(map.cursor_at(Point::new(10.0, 50.0)), CursorRole::Default);
        assert_eq!(map.cursor_at(Point::new(200.0, 50.0)), CursorRole::Default);
        map.push(HitRegion::new(WidgetId(3), Rect::new(42.0, 40.0, 4.0, 4.0)));
        assert_eq!(map.cursor_at(Point::new(44.0, 42.0)), CursorRole::Default);
    }
}
