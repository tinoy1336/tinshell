//! Bounded decoded-image cache for greeter lock paint frames.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use cairo::ImageSurface;
use tinshell_ui::image::{ImageError, load_still as decode_still};

const MAX_ENTRIES: usize = 4;
const MAX_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SourceKey {
    pub(crate) path: PathBuf,
    pub(crate) len: u64,
    pub(crate) modified_secs: u64,
    pub(crate) modified_nanos: u32,
}

impl SourceKey {
    pub(crate) fn from_path(path: &Path) -> Option<Self> {
        let meta = fs::metadata(path).ok()?;
        let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        Some(Self {
            path: path.to_path_buf(),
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
pub(crate) struct SurfaceCache {
    entries: VecDeque<CacheEntry>,
    max_entries: usize,
    max_bytes: usize,
}

impl SurfaceCache {
    pub(crate) fn new(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            max_entries,
            max_bytes,
        }
    }

    pub(crate) fn get_or_load<F>(
        &mut self,
        key: SourceKey,
        load: F,
    ) -> Result<ImageSurface, ImageError>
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
        self.entries.retain(|entry| entry.key.path != key.path);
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

    fn total_bytes(&self) -> usize {
        self.entries.iter().map(|entry| entry.bytes).sum()
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
}

fn surface_bytes(surface: &ImageSurface) -> usize {
    let width = usize::try_from(surface.width()).unwrap_or(0);
    let height = usize::try_from(surface.height()).unwrap_or(0);
    width.saturating_mul(height).saturating_mul(4)
}

thread_local! {
    static CACHE: RefCell<SurfaceCache> =
        RefCell::new(SurfaceCache::new(MAX_ENTRIES, MAX_BYTES));
}

/// Decode a still image, reusing the surface while the file's length and
/// modification time stay unchanged.
pub(crate) fn load_still(path: &Path) -> Result<ImageSurface, ImageError> {
    let Some(key) = SourceKey::from_path(path) else {
        return decode_still(path);
    };
    CACHE.with(|cache| cache.borrow_mut().get_or_load(key, || decode_still(path)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cairo::Format;

    fn key(name: &str, len: u64, modified_secs: u64) -> SourceKey {
        SourceKey {
            path: PathBuf::from(name),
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
            .get_or_load(key("/etc/greetd/wallpaper.png", 10, 1), || {
                loads += 1;
                Ok(surface(8, 4))
            })
            .unwrap();
        let second = cache
            .get_or_load(key("/etc/greetd/wallpaper.png", 10, 1), || {
                loads += 1;
                Ok(surface(8, 4))
            })
            .unwrap();
        assert_eq!(loads, 1);
        assert_eq!((first.width(), first.height()), (8, 4));
        assert_eq!((second.width(), second.height()), (8, 4));
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn changed_source_identity_misses_and_evicts_stale_path_entry() {
        let mut cache = SurfaceCache::new(4, 4096);
        let mut loads = 0;
        let first = cache
            .get_or_load(key("/etc/greetd/wallpaper.png", 10, 1), || {
                loads += 1;
                Ok(surface(8, 4))
            })
            .unwrap();
        let first_clone = first.clone();
        drop(first);
        let updated = cache
            .get_or_load(key("/etc/greetd/wallpaper.png", 20, 2), || {
                loads += 1;
                Ok(surface(16, 8))
            })
            .unwrap();
        assert_eq!(loads, 2);
        assert_eq!((updated.width(), updated.height()), (16, 8));
        assert_eq!(cache.len(), 1);
        assert_eq!((first_clone.width(), first_clone.height()), (8, 4));
    }

    #[test]
    fn entry_and_byte_caps_evict_least_recently_used_entries() {
        let mut cache = SurfaceCache::new(2, 4096);
        let mut loads = 0;
        for name in ["/tmp/a.png", "/tmp/b.png"] {
            cache
                .get_or_load(key(name, 10, 1), || {
                    loads += 1;
                    Ok(surface(4, 4))
                })
                .unwrap();
        }
        cache
            .get_or_load(key("/tmp/a.png", 10, 1), || {
                loads += 1;
                Ok(surface(4, 4))
            })
            .unwrap();
        cache
            .get_or_load(key("/tmp/c.png", 10, 1), || {
                loads += 1;
                Ok(surface(4, 4))
            })
            .unwrap();
        assert_eq!(loads, 3);
        assert_eq!(cache.len(), 2);
        cache
            .get_or_load(key("/tmp/a.png", 10, 1), || {
                loads += 1;
                Ok(surface(4, 4))
            })
            .unwrap();
        assert_eq!(loads, 3);
        cache
            .get_or_load(key("/tmp/b.png", 10, 1), || {
                loads += 1;
                Ok(surface(4, 4))
            })
            .unwrap();
        assert_eq!(loads, 4);

        let mut small = SurfaceCache::new(4, 4 * 4 * 4);
        small
            .get_or_load(key("/tmp/d.png", 10, 1), || Ok(surface(4, 4)))
            .unwrap();
        small
            .get_or_load(key("/tmp/e.png", 10, 1), || Ok(surface(4, 4)))
            .unwrap();
        assert_eq!(small.len(), 1);
        let oversized = small
            .get_or_load(key("/tmp/f.png", 10, 1), || Ok(surface(8, 8)))
            .unwrap();
        assert_eq!((oversized.width(), oversized.height()), (8, 8));
        assert_eq!(small.len(), 1);
    }
}
