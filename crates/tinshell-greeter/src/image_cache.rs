//! Bounded decoded-image cache for greeter lock paint frames.

use std::cell::RefCell;
use std::path::Path;

use cairo::ImageSurface;
use tinshell_ui::image::{ImageError, load_still as decode_still};
use tinshell_ui::image_cache::{SourceKey, SurfaceCache};

const MAX_ENTRIES: usize = 4;
const MAX_BYTES: usize = 64 * 1024 * 1024;

thread_local! {
    static CACHE: RefCell<SurfaceCache> =
        RefCell::new(SurfaceCache::new(MAX_ENTRIES, MAX_BYTES));
}

/// Decode a still image, reusing the surface while the file's length and
/// modification time stay unchanged.
pub(crate) fn load_still(path: &Path) -> Result<ImageSurface, ImageError> {
    let Some(key) = SourceKey::from_path(path, 0, 0) else {
        return decode_still(path);
    };
    CACHE.with(|cache| cache.borrow_mut().get_or_load(key, || decode_still(path)))
}
