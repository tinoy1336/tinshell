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

/// Scale a decoded image surface down to fit a square `max_px` box, keeping
/// its aspect ratio. Images smaller than the box keep their size.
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
    let src_stride = source.stride() as usize;
    let surface = ImageSurface::create(Format::ARgb32, target_w, target_h)
        .map_err(|error| ThumbError::Decode(error.to_string()))?;
    let dst_stride = surface.stride() as usize;
    let mut dst = vec![0u8; dst_stride * target_h as usize];
    let sx_ratio = f64::from(width) / f64::from(target_w);
    let sy_ratio = f64::from(height) / f64::from(target_h);
    let _ = source.with_data(|src| {
        for ty in 0..target_h {
            let sy = ((f64::from(ty) + 0.5) * sy_ratio - 0.5).clamp(0.0, f64::from(height - 1));
            let y0 = sy.floor() as i32;
            let y1 = (y0 + 1).min(height - 1);
            let fy = sy - f64::from(y0);
            for tx in 0..target_w {
                let sx = ((f64::from(tx) + 0.5) * sx_ratio - 0.5).clamp(0.0, f64::from(width - 1));
                let x0 = sx.floor() as i32;
                let x1 = (x0 + 1).min(width - 1);
                let fx = sx - f64::from(x0);
                let mut channels = [0u8; 4];
                for (channel, out) in channels.iter_mut().enumerate() {
                    let sample = |px: i32, py: i32| -> f64 {
                        let offset = py as usize * src_stride + px as usize * 4 + channel;
                        f64::from(src[offset])
                    };
                    let top = sample(x0, y0) * (1.0 - fx) + sample(x1, y0) * fx;
                    let bottom = sample(x0, y1) * (1.0 - fx) + sample(x1, y1) * fx;
                    *out = (top * (1.0 - fy) + bottom * fy) as u8;
                }
                let dst_offset = ty as usize * dst_stride + tx as usize * 4;
                dst[dst_offset..dst_offset + 4].copy_from_slice(&channels);
            }
        }
    });
    let out =
        ImageSurface::create_for_data(dst, Format::ARgb32, target_w, target_h, dst_stride as i32)
            .map_err(|error| ThumbError::Decode(error.to_string()))?;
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
    let temp = out.with_extension(format!("png.tmp-{}", std::process::id()));
    fs::write(&temp, &encoded).map_err(|error| ThumbError::Io(error.to_string()))?;
    if let Err(error) = fs::rename(&temp, out) {
        let _ = fs::remove_file(&temp);
        return Err(ThumbError::Io(error.to_string()));
    }
    Ok((width, height))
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
        Self {
            store,
            attempted: HashSet::new(),
            textures: HashMap::new(),
            pending: VecDeque::new(),
            scanned_revision: None,
            #[cfg(test)]
            stat_count: Cell::new(0),
        }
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
    use tinshell_draw::Paint;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-clipboard-thumbs-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn build_thumbnail_scales_long_edge_to_96_and_keeps_aspect() {
        let dir = scratch("scale");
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
    fn gif_still_builds_thumbnail_through_shared_decoder() {
        let dir = scratch("gif");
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
        let dir = scratch("small");
        let src = dir.join("small.png");
        let out = dir.join("small-thumb.png");
        write_fixture_png(&src, 40, 20, Paint::from_rgb8(200, 100, 50, 1.0));
        let (w, h) = build_thumbnail(&src, &out).unwrap();
        assert_eq!((w, h), (96, 48));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn ensure_thumb_is_cached_and_failed_attempt_is_remembered() {
        let dir = scratch("cache");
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

    #[test]
    fn backfill_reports_missing_image_entries_and_prune_bounds_textures() {
        let dir = scratch("backfill");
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
