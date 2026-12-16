//! Pointer hit regions collected during one frame.

use tinshell_draw::{Point, Rect};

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
}

impl HitRegion {
    pub fn new(id: WidgetId, rect: Rect) -> Self {
        Self {
            id,
            rect,
            focusable: false,
            scrollable: false,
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
}
