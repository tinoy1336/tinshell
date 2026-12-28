//! Animated GIF playback for selected picker rows.
//! The selected row animates while other rows keep their last painted frame;
//! delays clamp to 20 ms and frames cap at 96 px.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use cairo::ImageSurface;
use serde_json::{Value, json};

pub const FRAME_PX: i32 = 96;
pub const MIN_DELAY_MS: i64 = 20;

#[allow(unsafe_code)]
mod ffi {
    use std::ffi::{CString, c_char, c_int, c_long, c_void};
    use std::path::Path;

    use cairo::{Format, ImageSurface};

    #[repr(C)]
    struct GTimeVal {
        tv_sec: c_long,
        tv_usec: c_long,
    }

    #[link(name = "gdk_pixbuf-2.0")]
    // SAFETY: the declared entry points match the installed library's C ABI and
    // are called only with live objects owned by this module.
    unsafe extern "C" {
        fn gdk_pixbuf_animation_new_from_file(
            filename: *const c_char,
            error: *mut *mut c_void,
        ) -> *mut c_void;
        fn gdk_pixbuf_animation_get_iter(
            animation: *mut c_void,
            start_time: *const GTimeVal,
        ) -> *mut c_void;
        fn gdk_pixbuf_animation_iter_get_delay_time(iter: *mut c_void) -> c_int;
        fn gdk_pixbuf_animation_iter_get_pixbuf(iter: *mut c_void) -> *mut c_void;
        fn gdk_pixbuf_animation_iter_advance(
            iter: *mut c_void,
            current_time: *const GTimeVal,
        ) -> c_int;
        fn gdk_pixbuf_get_width(pixbuf: *mut c_void) -> c_int;
        fn gdk_pixbuf_get_height(pixbuf: *mut c_void) -> c_int;
        fn gdk_pixbuf_get_rowstride(pixbuf: *mut c_void) -> c_int;
        fn gdk_pixbuf_get_n_channels(pixbuf: *mut c_void) -> c_int;
        fn gdk_pixbuf_get_pixels(pixbuf: *mut c_void) -> *const u8;
    }

    #[link(name = "gobject-2.0")]
    // SAFETY: g_object_unref matches the GObject C ABI and receives only
    // pointers this module owns a reference to.
    unsafe extern "C" {
        fn g_object_unref(object: *mut c_void);
    }

    fn timeval(elapsed_ms: i64) -> GTimeVal {
        let ms = elapsed_ms.max(0);
        GTimeVal {
            tv_sec: (ms / 1000) as c_long,
            tv_usec: ((ms % 1000) * 1000) as c_long,
        }
    }

    pub fn load_animation(path: &Path) -> Result<*mut c_void, String> {
        let filename = CString::new(path.to_string_lossy().as_bytes())
            .map_err(|_| "invalid gif path".to_string())?;
        // SAFETY: filename is a live NUL-terminated string and the error slot is null.
        let handle =
            unsafe { gdk_pixbuf_animation_new_from_file(filename.as_ptr(), std::ptr::null_mut()) };
        if handle.is_null() {
            Err("gif decode failed".to_string())
        } else {
            Ok(handle)
        }
    }

    pub fn new_iter(animation: *mut c_void) -> *mut c_void {
        let start = timeval(0);
        // SAFETY: animation was returned non-null by load_animation.
        unsafe { gdk_pixbuf_animation_get_iter(animation, &start) }
    }

    pub fn advance_iter(iter: *mut c_void, elapsed_ms: i64) {
        let time = timeval(elapsed_ms);
        // SAFETY: iter is a live GdkPixbufAnimationIter.
        unsafe {
            gdk_pixbuf_animation_iter_advance(iter, &time);
        }
    }

    pub fn iter_delay(iter: *mut c_void) -> i64 {
        // SAFETY: iter is a live GdkPixbufAnimationIter.
        unsafe { i64::from(gdk_pixbuf_animation_iter_get_delay_time(iter)) }
    }

    pub fn pixel_surface(iter: *mut c_void) -> Result<ImageSurface, String> {
        // SAFETY: iter is a live iter; get_pixbuf returns a borrowed pixbuf.
        unsafe {
            let raw = gdk_pixbuf_animation_iter_get_pixbuf(iter);
            if raw.is_null() {
                return Err("gif frame missing".to_string());
            }
            let width = gdk_pixbuf_get_width(raw);
            let height = gdk_pixbuf_get_height(raw);
            if width <= 0 || height <= 0 {
                return Err("empty gif frame".to_string());
            }
            let frame = copy_pixbuf(raw)?;
            crate::thumbs::scale_surface(&frame, crate::gif::FRAME_PX)
                .map(|(surface, _, _)| surface)
                .map_err(|error| error.to_string())
        }
    }

    /// # Safety
    /// `pixbuf` must be a live GdkPixbuf pointer whose pixel buffer stays valid
    /// for the duration of this call.
    // SAFETY: the caller guarantees the pixbuf stays live and valid; all reads
    // are bounds-checked before constructing the pixel slice.
    unsafe fn copy_pixbuf(pixbuf: *mut c_void) -> Result<ImageSurface, String> {
        // SAFETY: accessors only read the live pixbuf passed by the caller.
        let (width, height, stride_in_raw, channels_raw, pixels) = unsafe {
            (
                gdk_pixbuf_get_width(pixbuf),
                gdk_pixbuf_get_height(pixbuf),
                gdk_pixbuf_get_rowstride(pixbuf),
                gdk_pixbuf_get_n_channels(pixbuf),
                gdk_pixbuf_get_pixels(pixbuf),
            )
        };
        if width <= 0 || height <= 0 || pixels.is_null() || stride_in_raw <= 0 || channels_raw < 3 {
            return Err("empty pixbuf".to_string());
        }
        let stride_in = stride_in_raw as usize;
        let channels = channels_raw as usize;
        let row_bytes = (width as usize)
            .checked_mul(channels)
            .ok_or_else(|| "gif frame overflow".to_string())?;
        let source_len = stride_in
            .checked_mul(height as usize)
            .ok_or_else(|| "gif frame overflow".to_string())?;
        if stride_in < row_bytes {
            return Err("gif rowstride too small".to_string());
        }
        let stride = Format::ARgb32
            .stride_for_width(width as u32)
            .map_err(|error| error.to_string())?;
        let mut data = vec![0u8; stride as usize * height as usize];
        // SAFETY: pixels is non-null and the checked source_len spans every row
        // stride of the live pixbuf buffer; row_bytes fits each row stride.
        let source = unsafe { std::slice::from_raw_parts(pixels, source_len) };
        for y in 0..height as usize {
            for x in 0..width as usize {
                let offset = y * stride_in + x * channels;
                let (r, g, b, a) = if channels >= 4 {
                    (
                        source[offset],
                        source[offset + 1],
                        source[offset + 2],
                        source[offset + 3],
                    )
                } else {
                    (source[offset], source[offset + 1], source[offset + 2], 255)
                };
                let premultiply = |value: u8| ((u32::from(value) * u32::from(a) + 127) / 255) as u8;
                let out = y * stride as usize + x * 4;
                if cfg!(target_endian = "little") {
                    data[out] = premultiply(b);
                    data[out + 1] = premultiply(g);
                    data[out + 2] = premultiply(r);
                    data[out + 3] = a;
                } else {
                    data[out] = a;
                    data[out + 1] = premultiply(r);
                    data[out + 2] = premultiply(g);
                    data[out + 3] = premultiply(b);
                }
            }
        }
        ImageSurface::create_for_data(data, Format::ARgb32, width, height, stride)
            .map_err(|error| error.to_string())
    }

    pub fn release(object: *mut c_void) {
        if !object.is_null() {
            // SAFETY: object is a live GObject owned by this module.
            unsafe { g_object_unref(object) };
        }
    }
}

struct GifAnimation {
    ptr: *mut std::ffi::c_void,
}

impl Drop for GifAnimation {
    fn drop(&mut self) {
        ffi::release(self.ptr);
    }
}

/// One GIF entry player: owns its animation iterator and current frame.
pub struct GifPlayer {
    animation: GifAnimation,
    iter: *mut std::ffi::c_void,
    surface: Option<ImageSurface>,
    running: bool,
    frames: u32,
    started_ms: i64,
    due_ms: i64,
}

impl Drop for GifPlayer {
    fn drop(&mut self) {
        ffi::release(self.iter);
    }
}

impl GifPlayer {
    fn load(path: &Path) -> Result<Self, String> {
        let ptr = ffi::load_animation(path)?;
        Ok(Self {
            animation: GifAnimation { ptr },
            iter: std::ptr::null_mut(),
            surface: None,
            running: false,
            frames: 0,
            started_ms: 0,
            due_ms: 0,
        })
    }

    fn paint(&mut self) {
        if self.iter.is_null() {
            return;
        }
        if let Ok(surface) = ffi::pixel_surface(self.iter) {
            self.surface = Some(surface);
            self.frames += 1;
        }
    }

    fn delay(&self) -> i64 {
        if self.iter.is_null() {
            MIN_DELAY_MS
        } else {
            ffi::iter_delay(self.iter).max(MIN_DELAY_MS)
        }
    }

    /// Start the clock from frame zero. Idempotent while running.
    pub fn start(&mut self, now_ms: i64) {
        if self.running {
            return;
        }
        ffi::release(self.iter);
        self.iter = ffi::new_iter(self.animation.ptr);
        if self.iter.is_null() {
            return;
        }
        self.running = true;
        self.started_ms = now_ms;
        self.paint();
        self.due_ms = now_ms + self.delay();
    }

    /// Stop the clock; the last painted frame stays current.
    pub fn stop(&mut self) {
        self.running = false;
    }

    /// Advance one frame when the scheduled delay has elapsed.
    pub fn advance(&mut self, now_ms: i64) -> bool {
        if !self.running || self.iter.is_null() || now_ms < self.due_ms {
            return false;
        }
        let elapsed = now_ms.saturating_sub(self.started_ms);
        ffi::advance_iter(self.iter, elapsed);
        self.paint();
        self.due_ms = now_ms + self.delay();
        true
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn frames(&self) -> u32 {
        self.frames
    }

    pub fn next_due_ms(&self) -> Option<i64> {
        self.running.then_some(self.due_ms)
    }

    pub fn frame(&self) -> Option<&ImageSurface> {
        self.surface.as_ref()
    }
}

/// Metadata row for `clipboard debug`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GifDebug {
    pub id: String,
    pub running: bool,
    pub frames: u32,
}

/// Live GIF players held by one clipboard instance.
#[derive(Default)]
pub struct GifPlayers {
    players: BTreeMap<String, GifPlayer>,
    failed: BTreeSet<String>,
}

impl GifPlayers {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn ensure(&mut self, id: &str, path: &Path) -> bool {
        if self.players.contains_key(id) {
            return true;
        }
        if self.failed.contains(id) {
            return false;
        }
        match GifPlayer::load(path) {
            Ok(player) => {
                self.players.insert(id.to_string(), player);
                true
            }
            Err(_) => {
                self.failed.insert(id.to_string());
                false
            }
        }
    }

    pub fn prune(&mut self, live_ids: &[String]) {
        let live: BTreeSet<&str> = live_ids.iter().map(String::as_str).collect();
        self.players.retain(|id, _| live.contains(id.as_str()));
        self.failed.retain(|id| live.contains(id.as_str()));
    }

    pub fn stop_all(&mut self) {
        for player in self.players.values_mut() {
            player.stop();
        }
    }

    /// Run only `selected`, stopping every other player.
    pub fn sync_selection(&mut self, selected: Option<&str>, now_ms: i64) {
        for (id, player) in &mut self.players {
            if Some(id.as_str()) == selected {
                player.start(now_ms);
            } else {
                player.stop();
            }
        }
    }

    pub fn advance(&mut self, now_ms: i64) -> bool {
        let mut changed = false;
        for player in self.players.values_mut() {
            if player.advance(now_ms) {
                changed = true;
            }
        }
        changed
    }

    pub fn next_due_ms(&self) -> Option<i64> {
        self.players
            .values()
            .filter_map(GifPlayer::next_due_ms)
            .min()
    }

    pub fn current_frame(&self, id: &str) -> Option<&ImageSurface> {
        self.players.get(id).and_then(GifPlayer::frame)
    }

    pub fn debug(&self) -> Vec<GifDebug> {
        self.players
            .iter()
            .map(|(id, player)| GifDebug {
                id: id.clone(),
                running: player.is_running(),
                frames: player.frames(),
            })
            .collect()
    }

    pub fn debug_json(&self) -> Value {
        Value::Array(
            self.debug()
                .into_iter()
                .map(|player| {
                    json!({
                        "id": player.id,
                        "running": player.running,
                        "frames": player.frames,
                    })
                })
                .collect(),
        )
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.players.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.players.is_empty()
    }

    #[cfg(test)]
    pub fn running_count(&self) -> usize {
        self.players.values().filter(|p| p.is_running()).count()
    }
}

#[cfg(test)]
pub(crate) const FIXTURE_GIF: &[u8] = &[
    71, 73, 70, 56, 57, 97, 4, 0, 4, 0, 129, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 33, 255,
    11, 78, 69, 84, 83, 67, 65, 80, 69, 50, 46, 48, 3, 1, 0, 0, 0, 33, 249, 4, 4, 10, 0, 0, 0, 44,
    0, 0, 0, 0, 4, 0, 4, 0, 0, 8, 9, 0, 1, 8, 28, 72, 176, 32, 128, 128, 0, 33, 249, 4, 4, 15, 0,
    0, 0, 44, 0, 0, 0, 0, 4, 0, 4, 0, 129, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 8, 9, 0, 1, 8, 28,
    72, 176, 32, 128, 128, 0, 59,
];

#[cfg(test)]
mod tests {
    use super::*;

    fn write_fixture(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-clipboard-gif-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("fixture.gif");
        std::fs::write(&path, FIXTURE_GIF).unwrap();
        path
    }

    #[test]
    fn player_paints_frames_on_the_gif_delay_and_loops() {
        let path = write_fixture("timing");
        let mut player = GifPlayer::load(&path).unwrap();
        assert_eq!(player.frames(), 0);
        player.start(1_000);
        assert!(player.is_running());
        assert_eq!(player.frames(), 1);
        assert_eq!(player.next_due_ms(), Some(1_100));
        let a = player.surface.as_mut().unwrap().data().unwrap().to_vec();
        assert!(!player.advance(1_099));
        assert_eq!(player.frames(), 1);
        assert!(player.advance(1_100));
        assert_eq!(player.frames(), 2);
        assert_eq!(player.next_due_ms(), Some(1_250));
        let b = player.surface.as_mut().unwrap().data().unwrap().to_vec();
        assert_ne!(a, b);
        assert!(player.advance(1_250));
        assert_eq!(player.frames(), 3);
        let a2 = player.surface.as_mut().unwrap().data().unwrap().to_vec();
        assert!(a2 == a || a2 == b);
        player.stop();
        assert!(!player.is_running());
        assert!(!player.advance(9_999));
        let count = player.frames();
        player.start(10_000);
        assert_eq!(player.frames(), count + 1);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn only_the_selected_player_runs_and_prune_drops_removed_ids() {
        let path = write_fixture("select");
        let mut players = GifPlayers::new();
        assert!(players.ensure("a", &path));
        assert!(players.ensure("b", &path));
        assert_eq!(players.len(), 2);
        players.sync_selection(Some("a"), 1_000);
        players.sync_selection(Some("b"), 1_000);
        assert_eq!(players.running_count(), 1);
        assert!(players.current_frame("a").is_some());
        assert!(players.current_frame("b").is_some());
        players.prune(&["b".to_string()]);
        assert_eq!(players.len(), 1);
        assert!(players.current_frame("a").is_none());
        assert!(players.current_frame("b").is_some());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn corrupt_gif_reports_failure_once_and_prune_clears_it() {
        let dir =
            std::env::temp_dir().join(format!("tinshell-clipboard-gif-{}-bad", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bad.gif");
        std::fs::write(&path, b"not a gif").unwrap();
        let mut players = GifPlayers::new();
        assert!(!players.ensure("bad", &path));
        assert!(!players.ensure("bad", &path));
        assert!(players.debug().is_empty());
        players.prune(&[]);
        let _ = std::fs::remove_dir_all(dir);
    }
}
