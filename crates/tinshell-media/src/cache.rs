//! Decoded-still LRU cache. Decoding is the cost of a ring flip, so recently
//! shown stills and the preloaded neighbour stay decoded until evicted.

use std::collections::VecDeque;
use std::rc::Rc;

use cairo::ImageSurface;

use crate::window::{STILL_CACHE_MAX, STILL_CACHE_PX};

/// Still decode failure returned by the app cache helper.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("still decode failed: {0}")]
pub enum StillCacheError {
    Decode(String),
}

struct CacheEntry {
    key: String,
    surface: Rc<ImageSurface>,
    px: usize,
}

/// Least-recently-used cache capped by pixel budget and entry count.
pub struct StillCache {
    entries: VecDeque<CacheEntry>,
    px: usize,
    max_px: usize,
    max_entries: usize,
}

impl Default for StillCache {
    fn default() -> Self {
        Self::new()
    }
}

impl StillCache {
    pub fn new() -> Self {
        Self::with_limits(STILL_CACHE_PX, STILL_CACHE_MAX)
    }

    pub fn with_limits(max_px: usize, max_entries: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            px: 0,
            max_px,
            max_entries,
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn pixel_count(&self) -> usize {
        self.px
    }

    pub fn get(&mut self, key: &str) -> Option<Rc<ImageSurface>> {
        let index = self.entries.iter().position(|entry| entry.key == key)?;
        let entry = self.entries.remove(index)?;
        let surface = Rc::clone(&entry.surface);
        self.entries.push_back(entry);
        Some(surface)
    }

    /// Insert one decoded still. Returns false when the entry is larger than
    /// the whole budget and was therefore not cached.
    pub fn insert(&mut self, key: impl Into<String>, surface: Rc<ImageSurface>) -> bool {
        let width = surface.width().max(0) as usize;
        let height = surface.height().max(0) as usize;
        let px = width.saturating_mul(height);
        if px == 0 || px > self.max_px {
            return false;
        }
        let key = key.into();
        if let Some(index) = self.entries.iter().position(|entry| entry.key == key)
            && let Some(entry) = self.entries.remove(index)
        {
            self.px = self.px.saturating_sub(entry.px);
        }
        self.entries.push_back(CacheEntry { key, surface, px });
        self.px += px;
        while self.px > self.max_px || self.entries.len() > self.max_entries.max(1) {
            let Some(oldest) = self.entries.pop_front() else {
                break;
            };
            self.px = self.px.saturating_sub(oldest.px);
        }
        true
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.px = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_draw::{Canvas, Paint, Rect};

    fn surface(width: i32, height: i32) -> Rc<ImageSurface> {
        let (surface, cr) = Canvas::new_surface(width, height).unwrap();
        let canvas = Canvas::new(&cr);
        canvas.fill_rect(
            Rect::new(0.0, 0.0, f64::from(width), f64::from(height)),
            Paint::new(1.0, 0.0, 0.0, 1.0),
        );
        Rc::new(surface)
    }

    #[test]
    fn lru_order_and_pixel_budget_evict_oldest() {
        let mut cache = StillCache::with_limits(100, 2);
        let a = surface(10, 5);
        let b = surface(10, 5);
        let c = surface(10, 5);
        assert!(cache.insert("a", Rc::clone(&a)));
        assert!(cache.insert("b", Rc::clone(&b)));
        assert!(cache.get("a").is_some());
        assert!(cache.insert("c", Rc::clone(&c)));
        assert_eq!(cache.len(), 2);
        assert!(cache.get("b").is_none());
        assert!(cache.get("a").is_some());
        assert!(cache.get("c").is_some());

        let huge = surface(20, 20);
        assert!(!cache.insert("huge", huge));
        cache.clear();
        assert!(cache.is_empty());
        assert_eq!(cache.pixel_count(), 0);
    }
}
