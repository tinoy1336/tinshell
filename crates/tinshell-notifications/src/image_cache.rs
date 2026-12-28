//! Bounded decoded-image cache for notification paint frames.

use std::cell::RefCell;
use std::path::Path;

use cairo::ImageSurface;
use tinshell_ui::image::{ImageError, load_still_capped as decode_still_capped};
use tinshell_ui::image_cache::{SourceKey, SurfaceCache};

const MAX_ENTRIES: usize = 16;
const MAX_BYTES: usize = 32 * 1024 * 1024;

thread_local! {
    static CACHE: RefCell<SurfaceCache> =
        RefCell::new(SurfaceCache::new(MAX_ENTRIES, MAX_BYTES));
}

/// Decode a capped notification image, reusing the surface while the file's
/// length and modification time stay unchanged.
pub(crate) fn load_still_capped(
    path: &Path,
    max_width: i32,
    max_height: i32,
) -> Result<ImageSurface, ImageError> {
    let Some(key) = SourceKey::from_path(path, max_width, max_height) else {
        return decode_still_capped(path, max_width, max_height);
    };
    CACHE.with(|cache| {
        cache
            .borrow_mut()
            .get_or_load(key, || decode_still_capped(path, max_width, max_height))
    })
}
