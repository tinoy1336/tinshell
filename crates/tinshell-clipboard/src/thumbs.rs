//! Cached 96 px image thumbnails for picker rows.

#[cfg(test)]
use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, File};
use std::path::Path;

use cairo::{Format, ImageSurface};

use crate::store::{ClipboardEntry, ClipboardStore, ImageExt};

/// Long-edge cap of a cached thumbnail in pixels.
pub const THUMB_PX: i32 = 96;

/// Cache version written beside cached thumbnails. A mismatch discards the
/// derived PNGs so backfill rebuilds them from the image blobs.
pub const THUMBNAIL_CACHE_VERSION: u32 = 2;
const THUMBNAIL_VERSION_FILE: &str = ".version";

/// Thumbnail build or decode failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThumbError {
    MissingSource,
    Decode(String),
    Encode(String),
    Io(String),
}

impl std::fmt::Display for ThumbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ThumbError::MissingSource => write!(f, "source image is missing"),
            ThumbError::Decode(message) => write!(f, "image decode failed: {message}"),
            ThumbError::Encode(message) => write!(f, "thumbnail encode failed: {message}"),
            ThumbError::Io(message) => write!(f, "thumbnail io failed: {message}"),
        }
    }
}

impl std::error::Error for ThumbError {}

/// Scale a decoded image surface to fit a square `max_px` box, keeping aspect.
/// Cairo's good filter averages premultiplied pixels over each footprint, so
/// large screenshots downsample without aliasing and transparency keeps alpha.
pub fn scale_surface(
    source: &ImageSurface,
    max_px: i32,
) -> Result<(ImageSurface, i32, i32), ThumbError> {
    let width = source.width();
    let height = source.height();
    if width <= 0 || height <= 0 || max_px <= 0 {
        return Err(ThumbError::Decode("empty image surface".to_string()));
    }
    let longest = width.max(height);
    let scale = f64::from(max_px) / f64::from(longest);
    let target_w = ((f64::from(width) * scale).round() as i32).max(1);
    let target_h = ((f64::from(height) * scale).round() as i32).max(1);
    let out = ImageSurface::create(Format::ARgb32, target_w, target_h)
        .map_err(|error| ThumbError::Decode(error.to_string()))?;
    {
        let cr =
            cairo::Context::new(&out).map_err(|error| ThumbError::Decode(error.to_string()))?;
        let pattern = cairo::SurfacePattern::create(source);
        pattern.set_extend(cairo::Extend::Pad);
        pattern.set_filter(cairo::Filter::Good);
        pattern.set_matrix(cairo::Matrix::new(
            f64::from(width) / f64::from(target_w),
            0.0,
            0.0,
            f64::from(height) / f64::from(target_h),
            0.0,
            0.0,
        ));
        cr.set_source(&pattern)
            .map_err(|error| ThumbError::Decode(error.to_string()))?;
        cr.paint()
            .map_err(|error| ThumbError::Decode(error.to_string()))?;
    }
    out.flush();
    Ok((out, target_w, target_h))
}

/// Decode `source`, scale it to the thumbnail cap and write it as PNG to `out`.
/// GIF sources decode through the shared still loader so the first frame is
/// cached like a PNG.
pub fn build_thumbnail(source: &Path, out: &Path) -> Result<(i32, i32), ThumbError> {
    if !source.is_file() {
        return Err(ThumbError::MissingSource);
    }
    let decoded = tinshell_ui::image::load_still(source).map_err(|error| match error {
        tinshell_ui::image::ImageError::Io(message) => ThumbError::Io(message),
        other => ThumbError::Decode(other.to_string()),
    })?;
    let (surface, width, height) = scale_surface(&decoded, THUMB_PX)?;
    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent).map_err(|error| ThumbError::Io(error.to_string()))?;
    }
    let mut encoded = Vec::new();
    surface
        .write_to_png(&mut encoded)
        .map_err(|error| ThumbError::Encode(error.to_string()))?;
    tinshell_fs::write_atomic(out, &encoded).map_err(|error| ThumbError::Io(error.to_string()))?;
    if let Some(parent) = out.parent() {
        write_cache_marker(parent);
    }
    Ok((width, height))
}

fn write_cache_marker(dir: &Path) {
    let expected = format!("{THUMBNAIL_CACHE_VERSION}\n");
    let marker = dir.join(THUMBNAIL_VERSION_FILE);
    if fs::read_to_string(&marker).ok().as_deref() == Some(expected.as_str()) {
        return;
    }
    // The marker is advisory cache metadata; a failed write only leaves the
    // cache stale so the next mount rebuilds it.
    let _ = tinshell_fs::write_atomic(&marker, expected.as_bytes());
}

/// Thumbnail build attempts and decoded textures for one process instance.
pub struct ThumbnailStore {
    store: ClipboardStore,
    attempted: HashSet<String>,
    textures: HashMap<String, ImageSurface>,
    pending: VecDeque<(String, ImageExt)>,
    scanned_revision: Option<u64>,
    #[cfg(test)]
    stat_count: Cell<u64>,
}

impl ThumbnailStore {
    pub fn new(store: ClipboardStore) -> Self {
        let mut thumbs = Self {
            store,
            attempted: HashSet::new(),
            textures: HashMap::new(),
            pending: VecDeque::new(),
            scanned_revision: None,
            #[cfg(test)]
            stat_count: Cell::new(0),
        };
        thumbs.invalidate_stale_cache();
        thumbs
    }

    /// Drop cached thumbnail PNGs from an older cache version so they are
    /// rebuilt from the image blobs. History, pins and image blobs stay put.
    fn invalidate_stale_cache(&mut self) {
        let dir = self.store.thumbs_dir();
        if !dir.is_dir() {
            return;
        }
        let expected = format!("{THUMBNAIL_CACHE_VERSION}\n");
        let marker = dir.join(THUMBNAIL_VERSION_FILE);
        if fs::read_to_string(&marker).ok().as_deref() == Some(expected.as_str()) {
            return;
        }
        if let Ok(entries) = fs::read_dir(&dir) {
            for item in entries.flatten() {
                let name = item.file_name();
                let Some(name) = name.to_str() else {
                    continue;
                };
                if name.ends_with(".png") {
                    let _ = fs::remove_file(item.path());
                }
            }
        }
        write_cache_marker(&dir);
    }

    pub fn has_thumb(&self, id: &str) -> bool {
        #[cfg(test)]
        self.stat_count.set(self.stat_count.get() + 1);
        self.store.thumbnail_path(id).is_file()
    }

    /// Build the cached thumbnail for `id` when missing. A failed attempt is
    /// remembered so a corrupt source is not retried on every row rebuild.
    pub fn ensure_thumb(&mut self, id: &str, ext: ImageExt) -> bool {
        self.pending.retain(|(candidate, _)| candidate != id);
        if self.has_thumb(id) {
            return true;
        }
        if !self.attempted.insert(id.to_string()) {
            return false;
        }
        let out = self.store.thumbnail_path(id);
        let src = self.store.image_path_for(id, ext);
        build_thumbnail(&src, &out).is_ok()
    }

    fn refresh_missing(&mut self) {
        let revision = self.store.history_meta_revision();
        if self.scanned_revision == Some(revision) {
            return;
        }
        self.pending = self
            .store
            .image_rows()
            .into_iter()
            .filter(|(id, _)| !self.attempted.contains(id) && !self.has_thumb(id))
            .collect();
        self.scanned_revision = Some(revision);
    }

    /// True while known history rows still need a thumbnail.
    pub fn has_pending_backfill(&mut self) -> bool {
        self.refresh_missing();
        !self.pending.is_empty()
    }

    /// Pop and build the next known missing thumbnail.
    pub fn backfill_pending_step(&mut self) -> Option<String> {
        self.refresh_missing();
        loop {
            let (id, ext) = self.pending.pop_front()?;
            if self.attempted.contains(&id) {
                continue;
            }
            self.ensure_thumb(&id, ext);
            return Some(id);
        }
    }

    #[cfg(test)]
    pub(crate) fn stat_count(&self) -> u64 {
        self.stat_count.get()
    }

    /// Decoded cached thumbnail for `id`, loaded from disk once.
    pub fn texture(&mut self, id: &str) -> Option<&ImageSurface> {
        if !self.textures.contains_key(id) {
            let path = self.store.thumbnail_path(id);
            let mut file = File::open(path).ok()?;
            let surface = ImageSurface::create_from_png(&mut file).ok()?;
            self.textures.insert(id.to_string(), surface);
        }
        self.textures.get(id)
    }

    /// Drop decoded textures for ids that left the history.
    pub fn prune_textures(&mut self, live_ids: &[String]) {
        let live: HashSet<&str> = live_ids.iter().map(String::as_str).collect();
        self.textures.retain(|id, _| live.contains(id.as_str()));
    }

    /// Image entries whose cached thumbnail file is missing.
    pub fn missing_thumbs(&self, entries: &[ClipboardEntry]) -> Vec<(String, ImageExt)> {
        entries
            .iter()
            .filter(|entry| entry.mime == crate::store::EntryMime::Image)
            .filter(|entry| !self.has_thumb(&entry.id))
            .filter(|entry| !self.attempted.contains(&entry.id))
            .map(|entry| (entry.id.clone(), entry.image_ext.unwrap_or(ImageExt::Png)))
            .collect()
    }

    /// Build at most one missing thumbnail, for idle-tick backfill.
    pub fn backfill_step(&mut self, entries: &[ClipboardEntry]) -> Option<String> {
        let missing = self.missing_thumbs(entries);
        let (id, ext) = missing.into_iter().next()?;
        self.ensure_thumb(&id, ext);
        Some(id)
    }
}

/// Generated PNG fixture for tests and thumbnails.
#[cfg(test)]
fn write_fixture_png(path: &Path, width: i32, height: i32, colour: tinshell_draw::Paint) {
    let surface = ImageSurface::create(Format::ARgb32, width, height).unwrap();
    {
        let cr = cairo::Context::new(&surface).unwrap();
        let canvas = tinshell_draw::Canvas::new(&cr);
        canvas.fill_rect(
            tinshell_draw::Rect::new(0.0, 0.0, width as f64, height as f64),
            colour,
        );
    }
    surface
        .write_to_png(&mut File::create(path).unwrap())
        .unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::scratch;
    use tinshell_draw::Paint;

    #[test]
    fn build_thumbnail_scales_long_edge_to_96_and_keeps_aspect() {
        let dir = scratch("thumbs", "scale");
        let src = dir.join("src.png");
        let out = dir.join("thumbs/abc.png");
        write_fixture_png(&src, 200, 100, Paint::from_rgb8(10, 20, 30, 1.0));
        let (w, h) = build_thumbnail(&src, &out).unwrap();
        assert_eq!((w, h), (96, 48));
        let mut file = File::open(&out).unwrap();
        let decoded = ImageSurface::create_from_png(&mut file).unwrap();
        assert_eq!(decoded.width(), 96);
        assert_eq!(decoded.height(), 48);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn wide_and_tall_sources_keep_aspect_ratios() {
        let dir = scratch("thumbs", "aspects");
        for (name, width, height, expected) in
            [("wide", 978, 92, (96, 9)), ("tall", 462, 1010, (44, 96))]
        {
            let src = dir.join(format!("{name}.png"));
            let out = dir.join("thumbs").join(format!("{name}.png"));
            write_fixture_png(&src, width, height, Paint::from_rgb8(10, 20, 30, 1.0));
            assert_eq!(build_thumbnail(&src, &out).unwrap(), expected);
            let mut file = File::open(&out).unwrap();
            let decoded = ImageSurface::create_from_png(&mut file).unwrap();
            assert_eq!((decoded.width(), decoded.height()), expected);
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn gif_still_builds_thumbnail_through_shared_decoder() {
        let dir = scratch("thumbs", "gif");
        let store = ClipboardStore::new(&dir);
        const GIF_1X1: &[u8] = &[
            0x47, 0x49, 0x46, 0x38, 0x39, 0x61, 0x01, 0x00, 0x01, 0x00, 0x80, 0x00, 0x00, 0x00,
            0x00, 0x00, 0xff, 0xff, 0xff, 0x2c, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00,
            0x00, 0x02, 0x02, 0x44, 0x01, 0x00, 0x3b,
        ];
        assert!(store.save_image("gif1", GIF_1X1, ImageExt::Gif));
        let mut thumbs = ThumbnailStore::new(store);
        assert!(thumbs.ensure_thumb("gif1", ImageExt::Gif));
        assert!(thumbs.has_thumb("gif1"));
        assert_eq!(thumbs.texture("gif1").unwrap().width(), 96);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn small_image_scales_up_to_the_thumbnail_box() {
        let dir = scratch("thumbs", "small");
        let src = dir.join("small.png");
        let out = dir.join("small-thumb.png");
        write_fixture_png(&src, 40, 20, Paint::from_rgb8(200, 100, 50, 1.0));
        let (w, h) = build_thumbnail(&src, &out).unwrap();
        assert_eq!((w, h), (96, 48));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn ensure_thumb_is_cached_and_failed_attempt_is_remembered() {
        let dir = scratch("thumbs", "cache");
        let store = ClipboardStore::new(&dir);
        assert!(store.save_image("id1", b"not a png", ImageExt::Png));
        let mut thumbs = ThumbnailStore::new(store);
        assert!(!thumbs.ensure_thumb("id1", ImageExt::Png));
        // Second call is dropped by the attempted set without touching disk.
        assert!(!thumbs.ensure_thumb("id1", ImageExt::Png));
        assert!(!thumbs.has_thumb("id1"));

        let mut good = ThumbnailStore::new(ClipboardStore::new(&dir));
        let src = dir.join("img/good.png");
        write_fixture_png(&src, 100, 50, Paint::from_rgb8(0, 0, 255, 1.0));
        assert!(good.ensure_thumb("good", ImageExt::Png));
        assert!(good.has_thumb("good"));
        let first = good.texture("good");
        assert!(first.is_some());
        assert_eq!(good.texture("good").unwrap().width(), 96);
        let _ = fs::remove_dir_all(dir);
    }

    fn write_stripe_fixture_png(path: &Path, width: i32, height: i32) {
        let stride = Format::ARgb32.stride_for_width(width as u32).unwrap() as usize;
        let mut data = vec![0u8; stride * height as usize];
        for y in 0..height as usize {
            let ink: u8 = if y % 2 == 0 { 0 } else { 255 };
            for x in 0..width as usize {
                let offset = y * stride + x * 4;
                data[offset] = ink;
                data[offset + 1] = ink;
                data[offset + 2] = ink;
                data[offset + 3] = 255;
            }
        }
        let surface =
            ImageSurface::create_for_data(data, Format::ARgb32, width, height, stride as i32)
                .unwrap();
        surface
            .write_to_png(&mut File::create(path).unwrap())
            .unwrap();
    }

    fn write_split_alpha_fixture_png(path: &Path, width: i32, height: i32) {
        let surface = ImageSurface::create(Format::ARgb32, width, height).unwrap();
        {
            let cr = cairo::Context::new(&surface).unwrap();
            cr.set_source_rgba(1.0, 0.0, 0.0, 1.0);
            cr.rectangle(0.0, 0.0, f64::from(width) * 0.4, f64::from(height));
            cr.fill().unwrap();
        }
        surface
            .write_to_png(&mut File::create(path).unwrap())
            .unwrap();
    }

    fn surface_pixel(surface: &ImageSurface, x: i32, y: i32) -> [u8; 4] {
        let offset = (y * surface.stride() + x * 4) as usize;
        let mut out = [0u8; 4];
        let _ = surface.with_data(|data| {
            let b = data[offset];
            let g = data[offset + 1];
            let r = data[offset + 2];
            let a = data[offset + 3];
            out = [r, g, b, a];
        });
        out
    }

    #[test]
    fn large_screenshot_downscale_averages_fine_lines_without_stripes() {
        let dir = scratch("thumbs", "stripes");
        let src = dir.join("src.png");
        let out = dir.join("thumb.png");
        write_stripe_fixture_png(&src, 2400, 1180);
        let (w, h) = build_thumbnail(&src, &out).unwrap();
        assert_eq!((w, h), (96, 47));
        let mut file = File::open(&out).unwrap();
        let decoded = ImageSurface::create_from_png(&mut file).unwrap();
        for y in 0..decoded.height() {
            for x in 0..decoded.width() {
                let [r, g, b, a] = surface_pixel(&decoded, x, y);
                assert_eq!(a, 255, "alpha at {x},{y}");
                assert_eq!((r, g), (b, b), "neutral ink at {x},{y}");
                assert!(
                    (r as i32 - 128).abs() <= 8,
                    "aliased stripe at {x},{y}: {r}"
                );
            }
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn transparent_source_keeps_see_through_area_and_premultiplied_edge() {
        let dir = scratch("thumbs", "alpha");
        let src = dir.join("src.png");
        let out = dir.join("thumb.png");
        write_split_alpha_fixture_png(&src, 400, 200);
        let (w, h) = build_thumbnail(&src, &out).unwrap();
        assert_eq!((w, h), (96, 48));
        let mut file = File::open(&out).unwrap();
        let decoded = ImageSurface::create_from_png(&mut file).unwrap();
        let left = surface_pixel(&decoded, 8, 24);
        assert_eq!(left, [255, 0, 0, 255]);
        let right = surface_pixel(&decoded, 88, 24);
        assert_eq!(right[3], 0, "transparent half stays transparent: {right:?}");
        let mut blended = 0;
        for x in 34..44 {
            let [r, g, b, a] = surface_pixel(&decoded, x, 24);
            assert!(
                r >= g && r >= b,
                "red stays dominant at {x}: {:?}",
                [r, g, b, a]
            );
            assert!(
                r <= a,
                "premultiplied red exceeds alpha at {x}: {:?}",
                [r, g, b, a]
            );
            if a > 0 && a < 255 {
                blended += 1;
            }
        }
        assert!(blended > 0, "edge blends alpha");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn stale_cache_version_invalidates_thumbs_and_rebuilds_from_blob() {
        let dir = scratch("thumbs", "cache-version");
        let store = ClipboardStore::new(&dir);
        let src = dir.join("src.png");
        write_fixture_png(&src, 200, 100, Paint::from_rgb8(10, 20, 30, 1.0));
        let bytes = fs::read(&src).unwrap();
        assert!(store.save_image("id1", &bytes, ImageExt::Png));
        fs::create_dir_all(store.thumbs_dir()).unwrap();
        // Old-version cache with a stale wrong-sized thumbnail.
        write_fixture_png(
            &store.thumbnail_path("id1"),
            32,
            32,
            Paint::from_rgb8(1, 2, 3, 1.0),
        );
        fs::write(store.thumbs_dir().join(".version"), "1\n").unwrap();
        let keep = store.thumbs_dir().join("keep.txt");
        fs::write(&keep, b"keep").unwrap();

        let mut thumbs = ThumbnailStore::new(store.clone());
        assert!(!thumbs.has_thumb("id1"), "old cache version is invalidated");
        assert!(store.image_path("id1").is_file(), "image blob stays put");
        assert!(keep.is_file(), "unrelated files stay put");
        let entries = vec![ClipboardEntry::image("id1", 1, ImageExt::Png, None)];
        assert_eq!(thumbs.missing_thumbs(&entries).len(), 1);
        assert!(thumbs.ensure_thumb("id1", ImageExt::Png));
        assert_eq!(thumbs.texture("id1").unwrap().width(), 96);
        assert_eq!(thumbs.texture("id1").unwrap().height(), 48);

        // A current-version cache keeps the rebuilt thumbnail.
        let rebuilt = fs::read(store.thumbnail_path("id1")).unwrap();
        let mut again = ThumbnailStore::new(store.clone());
        assert!(again.has_thumb("id1"));
        assert_eq!(fs::read(store.thumbnail_path("id1")).unwrap(), rebuilt);
        assert!(again.texture("id1").is_some());

        // A legacy cache with no version marker is invalidated and rebuilt.
        fs::remove_file(store.thumbs_dir().join(".version")).unwrap();
        let mut legacy = ThumbnailStore::new(store.clone());
        assert!(
            !legacy.has_thumb("id1"),
            "unversioned legacy cache is invalidated"
        );
        assert!(legacy.ensure_thumb("id1", ImageExt::Png));
        assert_eq!(legacy.texture("id1").unwrap().width(), 96);
        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn thumbnail_and_marker_replace_symlinks_without_following() {
        use std::os::unix::fs::symlink;

        let dir = scratch("thumbs", "symlink");
        let src = dir.join("src.png");
        write_fixture_png(&src, 200, 100, Paint::from_rgb8(10, 20, 30, 1.0));
        let out = dir.join("thumbs/abc.png");
        fs::create_dir_all(out.parent().unwrap()).unwrap();
        let victim = dir.join("victim.txt");
        fs::write(&victim, b"keep").unwrap();
        symlink(&victim, &out).unwrap();
        let marker = out.parent().unwrap().join(THUMBNAIL_VERSION_FILE);
        let marker_victim = dir.join("marker-victim.txt");
        fs::write(&marker_victim, b"marker-keep").unwrap();
        symlink(&marker_victim, &marker).unwrap();

        let (w, h) = build_thumbnail(&src, &out).unwrap();
        assert_eq!((w, h), (96, 48));
        assert_eq!(fs::read(&victim).unwrap(), b"keep");
        assert_eq!(fs::read(&marker_victim).unwrap(), b"marker-keep");
        assert!(fs::symlink_metadata(&out).unwrap().file_type().is_file());
        assert!(fs::symlink_metadata(&marker).unwrap().file_type().is_file());
        assert_eq!(
            fs::read_to_string(&marker).unwrap(),
            format!("{THUMBNAIL_CACHE_VERSION}\n")
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn backfill_reports_missing_image_entries_and_prune_bounds_textures() {
        let dir = scratch("thumbs", "backfill");
        let store = ClipboardStore::new(&dir);
        let entries = vec![
            ClipboardEntry::image("a", 1, ImageExt::Png, None),
            ClipboardEntry::text("t", 2, "text"),
        ];
        let mut thumbs = ThumbnailStore::new(store);
        assert_eq!(
            thumbs.missing_thumbs(&entries),
            vec![("a".to_string(), ImageExt::Png)]
        );
        assert_eq!(thumbs.backfill_step(&entries), Some("a".to_string()));
        assert!(thumbs.missing_thumbs(&entries).is_empty());
        thumbs.prune_textures(&[]);
        assert!(thumbs.texture("a").is_none());
        let _ = fs::remove_dir_all(dir);
    }
}
