//! Media window kinds, titles, path resolution, rings and per-window state.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use cairo::ImageSurface;
use serde::{Deserialize, Serialize};
use tinshell_draw::Rect;
use tinshell_ui::card::CardKeys;
use tinshell_ui::{CardKeyBinding, Key, Modifiers};
use tinshell_window::{WindowAppId, WindowIdentity, WindowSizeRules, WindowSpec};

use crate::animated::AnimatedPlayer;
use crate::cache::{FrameKey, FrameSlot, FrameSurfaceCache};
use crate::classify::{MediaKind, is_still_image, media_kind};
use crate::pipeline::{Frame, format_time, is_stream_url};
use crate::zoom::{
    PanOffset, PictureSpace, PinchAnchor, Zoom, ZoomAction, ZoomDirection, fit_scale, pan_limits,
    picture_rect, pinch_transform, stepped_zoom, zoom_label, zoom_pan_for_anchor,
};
use tinshell_ui::path_autofill::expand_path;

/// Mode a media window switches to from the loaded file's kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaWindowMode {
    Viewer,
    Transport,
}

impl MediaWindowMode {
    pub fn as_str(self) -> &'static str {
        match self {
            MediaWindowMode::Viewer => "viewer",
            MediaWindowMode::Transport => "transport",
        }
    }
}

/// Window title stem for the first media window and numbered later ones.
pub const MEDIA_TITLE_STEM: &str = "media";

/// Accumulated scroll delta that advances one zoom step.
pub const SCROLL_WHEEL_STEP: f64 = tinshell_ui::scroll::WHEEL_NOTCH_PX;
/// Touchpad smooth scroll logical pixels per zoom step.
pub const SCROLL_SURFACE_STEP: f64 = tinshell_ui::scroll::WHEEL_NOTCH_PX;
/// Slowest scrub rate.
pub const SCRUB_MIN_RATE: f64 = 0.25;
/// Smallest rate change worth a rate-seek while scrubbing.
pub const SCRUB_RATE_EPSILON: f64 = 0.05;
/// Decoded-still cache pixel budget.
pub const STILL_CACHE_PX: usize = 12_000_000;
/// Decoded-still cache entry cap.
pub const STILL_CACHE_MAX: usize = 4;
/// Delay before the neighbour preload decode.
pub const PRELOAD_DELAY_MS: u64 = 150;
/// Transport controls fade-in duration.
pub const FADE_IN_MS: f64 = 150.0;
/// Transport controls fade-out duration.
pub const FADE_OUT_MS: f64 = 250.0;

/// Window title for a new window when `existing` windows are already open.
/// The first window is `media`; later windows are `media-2`, `media-3`, ...
pub fn window_title(existing: usize) -> String {
    if existing == 0 {
        MEDIA_TITLE_STEM.to_string()
    } else {
        format!("{MEDIA_TITLE_STEM}-{}", existing + 1)
    }
}

/// One media window's index, configured map size and mode.
#[derive(Debug, Clone, PartialEq)]
pub struct MediaWindowSpec {
    pub index: usize,
    pub width: f64,
    pub height: f64,
    pub mode: MediaWindowMode,
    pub path: Option<String>,
}

impl MediaWindowSpec {
    pub fn new(index: usize, width: f64, height: f64) -> Self {
        Self {
            index,
            width,
            height,
            mode: MediaWindowMode::Viewer,
            path: None,
        }
    }

    pub fn title(&self) -> String {
        window_title(self.index)
    }

    pub fn window_spec(&self, identity: &WindowIdentity) -> WindowSpec {
        WindowSpec::xdg(
            identity.app_id(WindowAppId::Media),
            self.title(),
            WindowSizeRules::pinned(
                self.width.round().max(1.0) as u32,
                self.height.round().max(1.0) as u32,
            ),
        )
    }
}

/// Result of resolving a request's path-or-URL argument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Resolved(String),
    Refused(String),
}

/// Resolve the path-or-URL argument of `open`, `new` or `append`. Stream URLs
/// pass through; a local path is expanded and must name a readable regular
/// file.
pub fn resolve_target(target: &str, home: &Path) -> Target {
    let raw = target.trim();
    if is_stream_url(raw) {
        return Target::Resolved(raw.to_string());
    }
    let path = expand_path(raw, home);
    match fs::metadata(&path) {
        Err(error) => {
            if error.kind() == std::io::ErrorKind::NotFound {
                Target::Refused(format!("no such file or directory: {path}"))
            } else {
                Target::Refused(format!("cannot read {path}: {error}"))
            }
        }
        Ok(metadata) if metadata.is_dir() => Target::Refused(format!(
            "is a directory: {path} (media plays one file; `media ring <dir>` loads its stills)"
        )),
        Ok(metadata) if metadata.is_file() => Target::Resolved(path),
        Ok(_) => Target::Refused(format!("not a regular file: {path}")),
    }
}

/// Explicit multi-file load: the folder ring and the entry to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RingLoad {
    pub ring: Vec<String>,
    pub index: usize,
}

/// Stills a ring holds: name-sorted stills of the path's folder, or of the
/// directory itself. None when there are no stills.
pub fn ring_for(target: &str) -> Option<RingLoad> {
    let path = Path::new(target);
    let metadata = fs::metadata(path).ok()?;
    let is_dir = metadata.is_dir();
    let dir = if is_dir {
        path.to_path_buf()
    } else {
        path.parent().map(Path::to_path_buf)?
    };
    let mut names: Vec<String> = Vec::new();
    for entry in fs::read_dir(&dir).ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_file() && is_still_image(&name) {
            names.push(name);
        }
    }
    names.sort();
    if names.is_empty() {
        return None;
    }
    let ring: Vec<String> = names
        .iter()
        .map(|name| dir.join(name).to_string_lossy().into_owned())
        .collect();
    if is_dir {
        return Some(RingLoad { ring, index: 0 });
    }
    let wanted = dir.join(path.file_name()?).to_string_lossy().into_owned();
    let index = ring.iter().position(|entry| *entry == wanted)?;
    Some(RingLoad { ring, index })
}

/// Controls overlay state for the transport scrubber.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ControlsState {
    pub visible: bool,
    pub opacity: f64,
    pub hide_deadline_ms: Option<f64>,
}

impl Default for ControlsState {
    fn default() -> Self {
        Self {
            visible: false,
            opacity: 0.0,
            hide_deadline_ms: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Fade {
    from: f64,
    target: f64,
    start_ms: f64,
    duration_ms: f64,
}

/// Outcome of a key press handled by one media window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyOutcome {
    Unhandled,
    Consumed,
    ToggleTransport,
}

/// Scrub drag update: a new seek target and a new playback rate when either
/// changed enough to act on.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ScrubUpdate {
    pub seek_seconds: Option<f64>,
    pub rate: Option<f64>,
}

/// Background-prepared viewer content applied to a restored window.
pub struct PreparedViewer<'a> {
    pub path: &'a str,
    pub ring: Vec<String>,
    pub ring_path: Option<String>,
    pub ring_index: isize,
    pub animation: Option<AnimatedPlayer>,
    pub animation_frame: Option<u64>,
    pub img_w: u32,
    pub img_h: u32,
}

/// Per-window live state. The pipeline owns transport truth; this state
/// mirrors what the window shows.
#[derive(Debug)]
pub struct MediaWindowState {
    pub spec: MediaWindowSpec,
    pub mode: MediaWindowMode,
    pub empty: bool,
    pub loading: bool,
    pub loading_frame: u8,
    pub path: String,
    pub ring: Vec<String>,
    pub ring_path: Option<String>,
    pub ring_index: isize,
    pub zoom: Zoom,
    pub pan: PanOffset,
    pub img_w: u32,
    pub img_h: u32,
    pub vid_w: u32,
    pub vid_h: u32,
    pub video_frame: Option<Frame>,
    pub art_frame: Option<Frame>,
    pub time_pos: Option<f64>,
    pub duration: Option<f64>,
    pub view_w: f64,
    pub view_h: f64,
    pub device_scale: f64,
    pub controls: ControlsState,
    fade: Option<Fade>,
    pub scrubbing: bool,
    pub scrub_rate: f64,
    pub scrub_start_rate: f64,
    pub scrub_fraction: f64,
    pub scroll_acc: f64,
    home: PathBuf,
    pub animation: Option<AnimatedPlayer>,
    frame_cache: RefCell<FrameSurfaceCache>,
    video_serial: u64,
    art_serial: u64,
    pub torn: bool,
    pub hover_name: bool,
    pub hover_zoom: bool,
}

impl MediaWindowState {
    pub fn new(spec: MediaWindowSpec, home: PathBuf) -> Self {
        Self {
            view_w: spec.width,
            view_h: spec.height,
            spec,
            mode: MediaWindowMode::Transport,
            empty: true,
            loading: false,
            loading_frame: 0,
            path: String::new(),
            ring: Vec::new(),
            ring_path: None,
            ring_index: -1,
            zoom: Zoom::Fit,
            pan: PanOffset::default(),
            img_w: 0,
            img_h: 0,
            vid_w: 0,
            vid_h: 0,
            video_frame: None,
            art_frame: None,
            time_pos: None,
            duration: None,
            device_scale: 1.0,
            controls: ControlsState::default(),
            fade: None,
            scrubbing: false,
            scrub_rate: 1.0,
            scrub_start_rate: 1.0,
            scrub_fraction: 0.0,
            scroll_acc: 0.0,
            home,
            animation: None,
            frame_cache: RefCell::new(FrameSurfaceCache::default()),
            video_serial: 0,
            art_serial: 0,
            torn: false,
            hover_name: false,
            hover_zoom: false,
        }
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    pub(crate) fn frame_serial(&self, slot: FrameSlot) -> u64 {
        match slot {
            FrameSlot::Video => self.video_serial,
            FrameSlot::Art => self.art_serial,
            FrameSlot::Animation => 0,
        }
    }

    pub(crate) fn cached_frame_surface(
        &self,
        slot: FrameSlot,
        key: FrameKey,
        build: impl FnOnce() -> Option<ImageSurface>,
    ) -> Option<Rc<ImageSurface>> {
        self.frame_cache.borrow_mut().surface(slot, key, build)
    }

    pub fn configure(&mut self, width: f64, height: f64, scale: f64) {
        if width > 0.0 {
            self.view_w = width;
        }
        if height > 0.0 {
            self.view_h = height;
        }
        if scale > 0.0 {
            self.device_scale = scale;
        }
        let _ = self.clamp_pan_to_view();
    }

    pub fn stop_animation(&mut self) {
        if let Some(animation) = &mut self.animation {
            animation.stop();
        }
    }

    /// Frames the animation clock has painted, or zero when none runs.
    pub fn animation_frames(&self) -> u64 {
        self.animation.as_ref().map_or(0, |player| player.frames())
    }

    pub fn footer_visible(&self) -> bool {
        !self.loading && self.mode == MediaWindowMode::Viewer && !self.empty
    }

    pub fn placeholder_visible(&self) -> bool {
        !self.loading
            && !self.empty
            && self.mode == MediaWindowMode::Transport
            && self.video_frame.is_none()
            && self.art_frame.is_none()
    }

    /// Enter the uninteractible placeholder phase while content is prepared.
    pub fn begin_loading(&mut self) {
        self.loading = true;
        self.loading_frame = 0;
        self.scrubbing = false;
        self.scrub_fraction = 0.0;
        self.hover_name = false;
        self.hover_zoom = false;
        self.controls.hide_deadline_ms = None;
    }

    pub fn end_loading(&mut self) {
        self.loading = false;
        self.loading_frame = 0;
    }

    pub fn advance_loading_frame(&mut self) {
        if self.loading {
            self.loading_frame = (self.loading_frame + 1) % tinshell_ui::loading::FRAME_COUNT;
        }
    }

    /// Apply a background-prepared viewer still or animation.
    pub fn apply_prepared_viewer(&mut self, prepared: PreparedViewer<'_>) {
        let PreparedViewer {
            path,
            ring,
            ring_path,
            ring_index,
            animation,
            animation_frame,
            img_w,
            img_h,
        } = prepared;
        self.loading = false;
        self.loading_frame = 0;
        self.ring = ring;
        self.ring_path = ring_path;
        self.ring_index = ring_index;
        self.empty = false;
        self.enter_mode(MediaWindowMode::Viewer);
        self.path = path.to_string();
        self.zoom = Zoom::Fit;
        self.pan = PanOffset::default();
        self.scroll_acc = 0.0;
        self.stop_animation();
        self.animation = None;
        self.img_w = 0;
        self.img_h = 0;
        self.video_frame = None;
        self.art_frame = None;
        self.frame_cache.borrow_mut().clear();
        if let Some(mut player) = animation {
            let (width, height) = player.source_size();
            player.start();
            if let Some(index) = animation_frame {
                let _ = player.seek_index(index as usize);
            }
            self.animation = Some(player);
            self.img_w = width;
            self.img_h = height;
        } else {
            self.img_w = img_w;
            self.img_h = img_h;
        }
        self.controls.hide_deadline_ms = None;
    }

    /// Apply a background-prepared transport target before opening its pipeline.
    pub fn apply_prepared_transport(&mut self, target: &str) {
        self.loading = false;
        self.loading_frame = 0;
        self.ring.clear();
        self.ring_path = None;
        self.ring_index = -1;
        self.empty = false;
        self.enter_mode(MediaWindowMode::Transport);
        self.stop_animation();
        self.animation = None;
        self.path = target.to_string();
        self.zoom = Zoom::Fit;
        self.pan = PanOffset::default();
        self.scroll_acc = 0.0;
        self.video_frame = None;
        self.art_frame = None;
        self.frame_cache.borrow_mut().clear();
        self.time_pos = Some(0.0);
        self.duration = None;
    }

    pub fn enter_mode(&mut self, mode: MediaWindowMode) -> bool {
        let switched = mode != self.mode;
        self.mode = mode;
        if switched {
            self.stop_animation();
            self.animation = None;
        }
        switched
    }

    /// Show `target` as this window's still. Decode failures leave a blank
    /// viewer with the filename still shown.
    pub fn show_still(&mut self, target: &str) {
        self.path = target.to_string();
        self.zoom = Zoom::Fit;
        self.pan = PanOffset::default();
        self.scroll_acc = 0.0;
        self.stop_animation();
        self.animation = None;
        self.img_w = 0;
        self.img_h = 0;
        self.video_frame = None;
        self.art_frame = None;
        self.frame_cache.borrow_mut().clear();
        if media_kind(target) == MediaKind::AnimatedImage {
            let max_px = if matches!(self.zoom, Zoom::Scaled(scale) if scale == 1.0) {
                u32::MAX
            } else {
                self.still_cap()
                    .map_or(u32::MAX, |(width, height)| width.max(height))
            };
            if let Ok(mut player) = AnimatedPlayer::open(Path::new(target), max_px) {
                let (width, height) = player.source_size();
                player.start();
                self.animation = Some(player);
                self.img_w = width;
                self.img_h = height;
                self.controls.hide_deadline_ms = None;
                return;
            }
        }
        if let Ok(surface) = tinshell_ui::load_still(Path::new(target)) {
            self.img_w = surface.width().max(0) as u32;
            self.img_h = surface.height().max(0) as u32;
        }
        self.controls.hide_deadline_ms = None;
    }

    /// The display cap for this window's stills in device pixels.
    pub fn still_cap(&self) -> Option<(u32, u32)> {
        let scale = if self.device_scale > 0.0 {
            self.device_scale
        } else {
            1.0
        };
        let mut width = (self.view_w * scale).round() as u32;
        let mut height = (self.view_h * scale).round() as u32;
        if width <= 32 || height <= 32 {
            width = (self.spec.width * scale).round() as u32;
            height = (self.spec.height * scale).round() as u32;
        }
        (width > 32 && height > 32).then_some((width, height))
    }

    /// Load one requested file and switch mode by its kind. No sibling ring
    /// is built behind it; the ring is the explicit `ring` action.
    pub fn load(&mut self, target: &str) {
        let mode = if is_still_image(target) {
            MediaWindowMode::Viewer
        } else {
            MediaWindowMode::Transport
        };
        self.ring.clear();
        self.ring_path = None;
        self.ring_index = -1;
        self.empty = false;
        self.enter_mode(mode);
        if mode == MediaWindowMode::Viewer {
            self.show_still(target);
        } else {
            self.stop_animation();
            self.path = target.to_string();
            self.zoom = Zoom::Fit;
            self.pan = PanOffset::default();
            self.scroll_acc = 0.0;
            self.video_frame = None;
            self.art_frame = None;
            self.frame_cache.borrow_mut().clear();
            self.time_pos = Some(0.0);
            self.duration = None;
        }
    }

    /// Load `target` together with its folder ring, starting at the named
    /// entry (a directory starts at its first still).
    pub fn load_ring(&mut self, target: &str, precomputed: Option<RingLoad>) -> bool {
        let Some(load) = precomputed.or_else(|| ring_for(target)) else {
            return false;
        };
        self.ring = load.ring;
        self.ring_path = (!target.is_empty()).then(|| target.to_string());
        self.ring_index = load.index as isize;
        self.empty = false;
        self.enter_mode(MediaWindowMode::Viewer);
        if let Some(entry) = self.ring.get(load.index).cloned() {
            self.show_still(&entry);
            true
        } else {
            false
        }
    }

    pub fn has_ring(&self) -> bool {
        !self.ring.is_empty()
    }

    /// Step through the folder ring; no-op without a ring.
    pub fn step(&mut self, delta: isize) {
        if self.loading || self.mode != MediaWindowMode::Viewer || self.ring.is_empty() {
            return;
        }
        let len = self.ring.len() as isize;
        self.ring_index = (self.ring_index + delta).rem_euclid(len);
        let target = self.ring[self.ring_index as usize].clone();
        self.show_still(&target);
    }

    /// Next ring entry to preload while idle, if any.
    pub fn preload_target(&self) -> Option<String> {
        if self.ring.is_empty() {
            return None;
        }
        let next = self.ring[(self.ring_index.max(0) as usize + 1) % self.ring.len()].clone();
        (next != self.path).then_some(next)
    }

    fn effective_device_scale(&self) -> f64 {
        if self.device_scale > 0.0 && self.device_scale.is_finite() {
            self.device_scale
        } else {
            1.0
        }
    }

    /// Dimensions of the current picture in source pixels.
    pub fn source_size(&self) -> (f64, f64) {
        let (width, height) = match self.mode {
            MediaWindowMode::Viewer => (self.img_w, self.img_h),
            MediaWindowMode::Transport => (self.vid_w, self.vid_h),
        };
        (f64::from(width), f64::from(height))
    }

    pub fn viewport_rect(&self) -> Rect {
        Rect::new(0.0, 0.0, self.view_w, self.view_h)
    }

    pub fn current_fit_scale(&self) -> Option<f64> {
        let (img_w, img_h) = self.source_size();
        let scale = self.effective_device_scale();
        fit_scale(img_w, img_h, self.view_w * scale, self.view_h * scale)
    }

    /// Bounds on the pan offset for the current zoom and viewport.
    pub fn pan_limits(&self) -> PanOffset {
        if self.empty || self.loading {
            return PanOffset::default();
        }
        let Zoom::Scaled(scale) = self.zoom else {
            return PanOffset::default();
        };
        let (source_w, source_h) = self.source_size();
        if source_w <= 0.0 || source_h <= 0.0 {
            return PanOffset::default();
        }
        let device_scale = self.effective_device_scale();
        pan_limits(
            crate::zoom::zoomed_extent(source_w, scale, device_scale),
            crate::zoom::zoomed_extent(source_h, scale, device_scale),
            self.view_w,
            self.view_h,
        )
    }

    /// True while the zoomed picture overflows the window on either axis.
    pub fn can_pan(&self) -> bool {
        let limits = self.pan_limits();
        limits.x > 0.0 || limits.y > 0.0
    }

    /// Pan by a logical-pixel delta, clamped to the current overflow range.
    pub fn pan_by(&mut self, dx: f64, dy: f64) -> bool {
        if self.empty || self.loading || !dx.is_finite() || !dy.is_finite() {
            return false;
        }
        let limits = self.pan_limits();
        let next = PanOffset {
            x: (self.pan.x + dx).clamp(-limits.x, limits.x),
            y: (self.pan.y + dy).clamp(-limits.y, limits.y),
        };
        if next == self.pan {
            return false;
        }
        self.pan = next;
        true
    }

    /// Re-clamp pan after a viewport, image or zoom change.
    pub fn clamp_pan_to_view(&mut self) -> bool {
        let limits = self.pan_limits();
        let next = PanOffset {
            x: if self.pan.x.is_finite() {
                self.pan.x.clamp(-limits.x, limits.x)
            } else {
                0.0
            },
            y: if self.pan.y.is_finite() {
                self.pan.y.clamp(-limits.y, limits.y)
            } else {
                0.0
            },
        };
        if next == self.pan {
            return false;
        }
        self.pan = next;
        true
    }

    /// Destination rectangle for the current picture in `viewport`.
    pub fn picture_rect_for(&self, source_w: f64, source_h: f64, viewport: Rect) -> Rect {
        picture_rect(
            source_w,
            source_h,
            self.zoom,
            self.device_scale,
            viewport,
            self.pan,
        )
    }

    /// Destination rectangle for the loaded picture in the window viewport.
    pub fn current_picture_rect(&self) -> Option<Rect> {
        let (source_w, source_h) = self.source_size();
        (source_w > 0.0 && source_h > 0.0)
            .then(|| self.picture_rect_for(source_w, source_h, self.viewport_rect()))
    }

    fn zoom_action_at(&mut self, action: ZoomAction, anchor: Option<(f64, f64)>) -> bool {
        if self.empty || self.loading {
            return false;
        }
        let target = match action {
            ZoomAction::Fit => Zoom::Fit,
            ZoomAction::Actual => Zoom::Scaled(1.0),
            ZoomAction::In => stepped_zoom(
                self.zoom,
                if self.zoom == Zoom::Fit {
                    self.current_fit_scale()
                } else {
                    None
                },
                ZoomDirection::In,
            ),
            ZoomAction::Out => stepped_zoom(
                self.zoom,
                if self.zoom == Zoom::Fit {
                    self.current_fit_scale()
                } else {
                    None
                },
                ZoomDirection::Out,
            ),
        };
        let (source_w, source_h) = self.source_size();
        let viewport = self.viewport_rect();
        let anchor = anchor.unwrap_or((
            viewport.x + viewport.width / 2.0,
            viewport.y + viewport.height / 2.0,
        ));
        let space = PictureSpace {
            source_w,
            source_h,
            device_scale: self.device_scale,
            viewport,
        };
        let pan = if matches!(target, Zoom::Scaled(_)) {
            zoom_pan_for_anchor(space, self.zoom, self.pan, target, anchor)
        } else {
            PanOffset::default()
        };
        if target == self.zoom && pan == self.pan {
            return false;
        }
        self.zoom = target;
        self.pan = pan;
        true
    }

    /// Apply a zoom action about the viewport centre. A step out of fit starts
    /// from the computed fit scale, never from 100%.
    pub fn set_zoom(&mut self, action: ZoomAction) {
        self.scroll_acc = 0.0;
        let _ = self.zoom_action_at(action, None);
    }

    /// Apply a zoom action about a surface-local anchor point.
    pub fn zoom_at(&mut self, action: ZoomAction, x: f64, y: f64) -> bool {
        self.zoom_action_at(action, Some((x, y)))
    }

    /// Snapshot the current zoom and pan for a two-finger pinch.
    pub fn pinch_anchor(&self, midpoint: (f64, f64), distance: f64) -> Option<PinchAnchor> {
        if self.empty || self.loading {
            return None;
        }
        let (source_w, source_h) = self.source_size();
        if source_w <= 0.0 || source_h <= 0.0 || !distance.is_finite() || distance <= 0.0 {
            return None;
        }
        Some(PinchAnchor {
            zoom: self.zoom,
            pan: self.pan,
            midpoint,
            distance,
        })
    }

    /// Apply one continuous pinch sample from the gesture start snapshot.
    pub fn apply_pinch(&mut self, start: PinchAnchor, midpoint: (f64, f64), distance: f64) -> bool {
        let (source_w, source_h) = self.source_size();
        let space = PictureSpace {
            source_w,
            source_h,
            device_scale: self.device_scale,
            viewport: self.viewport_rect(),
        };
        let Some((zoom, pan)) = pinch_transform(space, start, midpoint, distance) else {
            return false;
        };
        if zoom == self.zoom && pan == self.pan {
            return false;
        }
        self.zoom = zoom;
        self.pan = pan;
        self.scroll_acc = 0.0;
        true
    }

    pub fn zoom_label(&self) -> String {
        zoom_label(
            self.zoom,
            if self.zoom == Zoom::Fit {
                self.current_fit_scale()
            } else {
                None
            },
        )
        .0
    }

    pub fn name_label(&self) -> String {
        if self.path.is_empty() {
            return String::new();
        }
        Path::new(&self.path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.clone())
    }

    pub fn dims_label(&self) -> String {
        let dims = match self.mode {
            MediaWindowMode::Viewer if self.img_w > 0 => {
                format!("{}×{}", self.img_w, self.img_h)
            }
            MediaWindowMode::Transport if self.vid_w > 0 => {
                format!("{}×{}", self.vid_w, self.vid_h)
            }
            _ => String::new(),
        };
        let pos = if self.ring.len() > 1 {
            format!("{}/{}", self.ring_index.max(0) + 1, self.ring.len())
        } else {
            String::new()
        };
        [dims, pos]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    }

    pub fn time_label(&self) -> String {
        format!(
            "{} / {}",
            format_time(self.time_pos),
            format_time(self.duration)
        )
    }

    /// Seek slider fraction for the current playback position.
    pub fn slider_fraction(&self) -> f64 {
        let duration = self.duration.unwrap_or(0.0);
        match self.time_pos {
            Some(position) if duration > 0.0 => (position / duration * 100.0).clamp(0.0, 100.0),
            _ => 0.0,
        }
    }

    pub fn apply_position(&mut self, time_pos: Option<f64>, duration: Option<f64>) {
        self.time_pos = time_pos;
        self.duration = duration;
    }

    pub fn apply_video_frame(&mut self, frame: Option<Frame>) {
        self.video_serial = self.video_serial.wrapping_add(1);
        self.frame_cache.borrow_mut().clear_slot(FrameSlot::Video);
        match frame {
            Some(frame) if frame.width > 0 && frame.height > 0 => {
                self.vid_w = frame.width;
                self.vid_h = frame.height;
                self.video_frame = Some(frame);
            }
            _ => self.video_frame = None,
        }
        let _ = self.clamp_pan_to_view();
    }

    pub fn apply_art_frame(&mut self, frame: Option<Frame>) {
        self.art_serial = self.art_serial.wrapping_add(1);
        self.frame_cache.borrow_mut().clear_slot(FrameSlot::Art);
        match frame {
            Some(frame) if frame.width > 0 && frame.height > 0 => {
                self.vid_w = frame.width;
                self.vid_h = frame.height;
                self.art_frame = Some(frame);
            }
            _ => self.art_frame = None,
        }
        let _ = self.clamp_pan_to_view();
    }

    /// Clear accumulated scroll delta when a touchpad axis gesture stops.
    pub fn reset_scroll_acc(&mut self) {
        self.scroll_acc = 0.0;
    }

    /// Wheel or touchpad scroll over the window steps the zoom about the
    /// viewport centre.
    pub fn apply_scroll(&mut self, dy: f64, touchpad_unit: bool) -> bool {
        self.apply_scroll_at(dy, touchpad_unit, None)
    }

    /// Wheel or touchpad scroll over the window steps the zoom about an
    /// optional surface-local anchor point.
    pub fn apply_scroll_at(
        &mut self,
        dy: f64,
        touchpad_unit: bool,
        anchor: Option<(f64, f64)>,
    ) -> bool {
        if self.empty || self.loading || !dy.is_finite() || dy == 0.0 {
            return false;
        }
        let step = if touchpad_unit {
            SCROLL_SURFACE_STEP
        } else {
            SCROLL_WHEEL_STEP
        };
        // GDK reports positive deltas as scroll south, so a notch away from
        // the user zooms in.
        self.scroll_acc -= dy;
        let mut handled = false;
        while self.scroll_acc >= step {
            self.scroll_acc -= step;
            let _ = self.zoom_action_at(ZoomAction::In, anchor);
            handled = true;
        }
        while self.scroll_acc <= -step {
            self.scroll_acc += step;
            let _ = self.zoom_action_at(ZoomAction::Out, anchor);
            handled = true;
        }
        handled
    }

    fn key_bindings() -> CardKeys<ZoomAction> {
        CardKeys::new()
            .bind(CardKeyBinding::new(Key::Character('+'), ZoomAction::In))
            .bind(CardKeyBinding::new(Key::Character('='), ZoomAction::In))
            .bind(CardKeyBinding::new(Key::Character('-'), ZoomAction::Out))
            .bind(CardKeyBinding::new(Key::Character('0'), ZoomAction::Fit))
            .bind(CardKeyBinding::new(Key::Character('1'), ZoomAction::Actual))
    }

    /// Handle one window-level key press. Arrows step the viewer ring, zoom
    /// keys work in either mode while a media is loaded, and Space toggles
    /// transport only in transport mode.
    pub fn handle_key(&mut self, key: Key, modifiers: Modifiers) -> KeyOutcome {
        if self.loading {
            return KeyOutcome::Unhandled;
        }
        if key == Key::Right {
            if self.mode != MediaWindowMode::Viewer {
                return KeyOutcome::Unhandled;
            }
            self.step(1);
            return KeyOutcome::Consumed;
        }
        if key == Key::Left {
            if self.mode != MediaWindowMode::Viewer {
                return KeyOutcome::Unhandled;
            }
            self.step(-1);
            return KeyOutcome::Consumed;
        }
        if key == Key::Character(' ') {
            if self.mode != MediaWindowMode::Transport || self.empty {
                return KeyOutcome::Unhandled;
            }
            return KeyOutcome::ToggleTransport;
        }
        let keys = Self::key_bindings();
        if let Some(action) = keys.dispatch(key, modifiers)
            && !self.empty
        {
            let action = *action;
            self.set_zoom(action);
            return KeyOutcome::Consumed;
        }
        KeyOutcome::Unhandled
    }

    /// Show the transport controls and restart the auto-hide timer.
    pub fn show_controls(&mut self, now_ms: f64, auto_hide_ms: f64) {
        if self.empty || self.loading {
            return;
        }
        self.controls.hide_deadline_ms = None;
        if !self.controls.visible {
            self.controls.visible = true;
            self.controls.opacity = 0.0;
        }
        self.fade_to(1.0, FADE_IN_MS, now_ms);
        if auto_hide_ms > 0.0 {
            self.controls.hide_deadline_ms = Some(now_ms + auto_hide_ms);
        }
    }

    pub fn hide_controls(&mut self) {
        self.controls.hide_deadline_ms = None;
        self.fade = None;
        self.controls.visible = false;
        self.controls.opacity = 0.0;
    }

    fn fade_to(&mut self, target: f64, duration_ms: f64, now_ms: f64) {
        let from = self.controls.opacity;
        if from == target {
            self.fade = None;
            return;
        }
        self.fade = Some(Fade {
            from,
            target,
            start_ms: now_ms,
            duration_ms: duration_ms.max(1.0),
        });
    }

    /// Advance fade animation and auto-hide timers to `now_ms`.
    pub fn tick_controls(&mut self, now_ms: f64) {
        if let Some(deadline) = self.controls.hide_deadline_ms
            && now_ms >= deadline
        {
            self.controls.hide_deadline_ms = None;
            self.fade_to(0.0, FADE_OUT_MS, deadline);
        }
        let Some(fade) = self.fade else {
            return;
        };
        let t = ((now_ms - fade.start_ms) / fade.duration_ms).clamp(0.0, 1.0);
        self.controls.opacity = fade.from + (fade.target - fade.from) * ease_cubic_in_out(t);
        if t >= 1.0 {
            self.controls.opacity = fade.target;
            if fade.target == 0.0 {
                self.controls.visible = false;
            }
            self.fade = None;
        }
    }

    /// Pointer motion reveals the transport controls.
    pub fn on_motion(&mut self, now_ms: f64, auto_hide_ms: f64) {
        if self.mode == MediaWindowMode::Transport {
            self.show_controls(now_ms, auto_hide_ms);
        }
    }

    pub fn begin_scrub(&mut self, x: f64, width: f64, current_speed: f64) -> Option<f64> {
        self.scrubbing = true;
        self.scrub_start_rate = if current_speed > 0.0 {
            current_speed
        } else {
            1.0
        };
        self.scrub_rate = self.scrub_start_rate;
        if width > 0.0 {
            self.scrub_seek_to(x / width)
        } else {
            None
        }
    }

    fn scrub_seek_to(&mut self, fraction: f64) -> Option<f64> {
        let pct = (fraction * 100.0).clamp(0.0, 100.0);
        self.scrub_fraction = pct;
        let duration = self.duration?;
        if duration <= 0.0 {
            return None;
        }
        Some(pct / 100.0 * duration)
    }

    /// Rate the vertical position asks for: the window's rate at the scrubber
    /// ramps down to the floor as the pointer rises to the top of the window.
    pub fn scrub_rate_for(&self, y: f64, origin_y: f64, seek_height: f64) -> f64 {
        let centre = origin_y + seek_height / 2.0;
        let rise = centre - (origin_y + y);
        if rise <= 0.0 {
            return self.scrub_start_rate;
        }
        let reach = centre.max(1.0);
        let factor = (rise / reach).min(1.0);
        SCRUB_MIN_RATE.max(self.scrub_start_rate * (1.0 - factor))
    }

    fn apply_scrub_rate(&mut self, rate: f64) -> Option<f64> {
        if (rate - self.scrub_rate).abs() < SCRUB_RATE_EPSILON {
            return None;
        }
        self.scrub_rate = rate;
        Some(rate)
    }

    pub fn update_scrub(
        &mut self,
        x: f64,
        y: f64,
        width: f64,
        origin_y: f64,
        seek_height: f64,
    ) -> ScrubUpdate {
        let seek_seconds = if width > 0.0 {
            self.scrub_seek_to(x / width)
        } else {
            None
        };
        let rate = self.apply_scrub_rate(self.scrub_rate_for(y, origin_y, seek_height));
        ScrubUpdate { seek_seconds, rate }
    }

    pub fn end_scrub(&mut self) -> Option<f64> {
        self.scrubbing = false;
        let start = self.scrub_start_rate;
        self.apply_scrub_rate(start)
    }

    /// Earliest timer that changes this window's rendered frame.
    pub fn next_tick_deadline_ms(&self, now_ms: f64) -> Option<u64> {
        if let Some(animation) = self.animation.as_ref().filter(|player| player.is_running()) {
            return Some(now_ms.max(0.0) as u64 + animation.delay_ms().max(1));
        }
        if self.controls.visible {
            if self.controls.opacity < 1.0 || self.fade.is_some() {
                return Some(now_ms.max(0.0) as u64 + 16);
            }
            return self
                .controls
                .hide_deadline_ms
                .map(|deadline| deadline.max(0.0) as u64);
        }
        None
    }

    /// Advance the viewer's animation clock.
    pub fn advance_animation(&mut self, elapsed_ms: u64) {
        if let Some(animation) = &mut self.animation {
            let _ = animation.tick(elapsed_ms);
        }
    }
}

/// Cubic ease-in-out used by the controls fade.
pub fn ease_cubic_in_out(t: f64) -> f64 {
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

#[cfg(test)]
#[path = "window_tests.rs"]
mod tests;
