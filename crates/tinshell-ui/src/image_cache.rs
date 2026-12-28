//! Bounded decoded-image surface cache keyed by path, dimensions and file stamp.

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use cairo::ImageSurface;

use crate::image::ImageError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceKey {
    pub path: PathBuf,
    pub max_width: i32,
    pub max_height: i32,
    pub len: u64,
    pub modified_secs: u64,
    pub modified_nanos: u32,
}

impl SourceKey {
    pub fn from_path(path: &Path, max_width: i32, max_height: i32) -> Option<Self> {
        let meta = fs::metadata(path).ok()?;
        let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        Some(Self {
            path: path.to_path_buf(),
            max_width,
            max_height,
            len: meta.len(),
            modified_secs: modified.as_secs(),
            modified_nanos: modified.subsec_nanos(),
        })
    }
}

struct CacheEntry {
    key: SourceKey,
    surface: ImageSurface,
    bytes: usize,
}

/// Least-recently-used decoded surfaces with entry and byte caps.
pub struct SurfaceCache {
    entries: VecDeque<CacheEntry>,
    max_entries: usize,
    max_bytes: usize,
}

impl SurfaceCache {
    pub fn new(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            max_entries,
            max_bytes,
        }
    }

    pub fn get_or_load<F>(&mut self, key: SourceKey, load: F) -> Result<ImageSurface, ImageError>
    where
        F: FnOnce() -> Result<ImageSurface, ImageError>,
    {
        if let Some(index) = self.entries.iter().position(|entry| entry.key == key) {
            let entry = self
                .entries
                .remove(index)
                .expect("index came from position");
            let surface = entry.surface.clone();
            self.entries.push_back(entry);
            return Ok(surface);
        }
        let surface = load()?;
        let bytes = surface_bytes(&surface);
        self.entries.retain(|entry| {
            !(entry.key.path == key.path
                && entry.key.max_width == key.max_width
                && entry.key.max_height == key.max_height)
        });
        if self.max_entries == 0 || bytes > self.max_bytes {
            return Ok(surface);
        }
        while !self.entries.is_empty()
            && (self.entries.len() >= self.max_entries
                || self.total_bytes().saturating_add(bytes) > self.max_bytes)
        {
            self.entries.pop_front();
        }
        self.entries.push_back(CacheEntry {
            key,
            surface: surface.clone(),
            bytes,
        });
        Ok(surface)
    }

    pub fn total_bytes(&self) -> usize {
        self.entries.iter().map(|entry| entry.bytes).sum()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

fn surface_bytes(surface: &ImageSurface) -> usize {
    let width = usize::try_from(surface.width()).unwrap_or(0);
    let height = usize::try_from(surface.height()).unwrap_or(0);
    width.saturating_mul(height).saturating_mul(4)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cairo::Format;

    fn key(name: &str, len: u64, modified_secs: u64) -> SourceKey {
        SourceKey {
            path: PathBuf::from(name),
            max_width: 64,
            max_height: 64,
            len,
            modified_secs,
            modified_nanos: 0,
        }
    }

    fn surface(width: i32, height: i32) -> ImageSurface {
        ImageSurface::create(Format::ARgb32, width, height).unwrap()
    }

    #[test]
    fn cache_hit_reuses_surface_without_loading_again() {
        let mut cache = SurfaceCache::new(4, 4096);
        let mut loads = 0;
        let first = cache
            .get_or_load(key("/tmp/a.png", 10, 1), || {
                loads += 1;
                Ok(surface(4, 4))
            })
            .unwrap();
        let second = cache
            .get_or_load(key("/tmp/a.png", 10, 1), || {
                loads += 1;
                Ok(surface(4, 4))
            })
            .unwrap();
        assert_eq!(loads, 1);
        assert_eq!((first.width(), first.height()), (4, 4));
        assert_eq!((second.width(), second.height()), (4, 4));
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn changed_source_identity_misses_and_evicts_stale_path_entry() {
        let mut cache = SurfaceCache::new(4, 4096);
        let mut loads = 0;
        let first = cache
            .get_or_load(key("/tmp/a.png", 10, 1), || {
                loads += 1;
                Ok(surface(4, 4))
            })
            .unwrap();
        let first_ptr = first.clone();
        drop(first);
        let updated = cache
            .get_or_load(key("/tmp/a.png", 20, 2), || {
                loads += 1;
                Ok(surface(8, 8))
            })
            .unwrap();
        assert_eq!(loads, 2);
        assert_eq!((updated.width(), updated.height()), (8, 8));
        assert_eq!(cache.len(), 1);
        assert_eq!((first_ptr.width(), first_ptr.height()), (4, 4));
    }

    #[test]
    fn entry_and_byte_caps_evict_least_recently_used_entries() {
        let mut cache = SurfaceCache::new(2, 4096);
        for name in ["/tmp/a.png", "/tmp/b.png"] {
            cache
                .get_or_load(key(name, 10, 1), || Ok(surface(4, 4)))
                .unwrap();
        }
        // Touch the oldest entry so the second becomes the eviction candidate.
        cache
            .get_or_load(key("/tmp/a.png", 10, 1), || Ok(surface(4, 4)))
            .unwrap();
        cache
            .get_or_load(key("/tmp/c.png", 10, 1), || Ok(surface(4, 4)))
            .unwrap();
        assert_eq!(cache.len(), 2);
        assert!(
            cache
                .entries
                .iter()
                .all(|entry| entry.key.path != Path::new("/tmp/b.png"))
        );
        assert!(cache.total_bytes() <= 4096);
    }
}
