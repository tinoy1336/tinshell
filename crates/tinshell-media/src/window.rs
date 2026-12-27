//! Media window kinds, titles, path resolution, rings and per-window state.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use cairo::ImageSurface;
use serde::{Deserialize, Serialize};
use tinshell_ui::card::CardKeys;
use tinshell_ui::{CardKeyBinding, Key, Modifiers};
use tinshell_window::{WindowAppId, WindowIdentity, WindowSizeRules, WindowSpec};

use crate::animated::AnimatedPlayer;
use crate::cache::{FrameKey, FrameSlot, FrameSurfaceCache};
use crate::classify::{MediaKind, is_still_image, media_kind};
use crate::path::{AutofillResult, PathAutofill, expand_path, is_path_shaped};
use crate::pipeline::{Frame, format_time, is_stream_url};
use crate::zoom::{Zoom, ZoomAction, ZoomDirection, fit_scale, stepped_zoom, zoom_label};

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
/// Touchpad smooth scroll step.
pub const SCROLL_SURFACE_STEP: f64 = 0.15;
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

/// Result of committing the filename editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditOutcome {
    Unchanged,
    NoSuchFile,
    Load(String),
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
    pub editing: bool,
    pub edit_text: String,
    pub edit_committed_len: usize,
    pub edit_cursor: usize,
    pub edit_anchor: Option<usize>,
    pub edit_dragging: bool,
    autofill: PathAutofill,
    home: PathBuf,
    pub animation: Option<AnimatedPlayer>,
    frame_cache: RefCell<FrameSurfaceCache>,
    video_serial: u64,
    art_serial: u64,
    pub prompted: bool,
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
            editing: false,
            edit_text: String::new(),
            edit_committed_len: 0,
            edit_cursor: 0,
            edit_anchor: None,
            edit_dragging: false,
            autofill: PathAutofill::new(home.clone()),
            home,
            animation: None,
            frame_cache: RefCell::new(FrameSurfaceCache::default()),
            video_serial: 0,
            art_serial: 0,
            prompted: false,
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
        self.editing = false;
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
    #[allow(clippy::too_many_arguments)]
    pub fn apply_prepared_viewer(
        &mut self,
        path: &str,
        ring: Vec<String>,
        ring_path: Option<String>,
        ring_index: isize,
        animation: Option<AnimatedPlayer>,
        img_w: u32,
        img_h: u32,
    ) {
        self.loading = false;
        self.loading_frame = 0;
        self.ring = ring;
        self.ring_path = ring_path;
        self.ring_index = ring_index;
        self.empty = false;
        self.enter_mode(MediaWindowMode::Viewer);
        self.path = path.to_string();
        self.zoom = Zoom::Fit;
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

    pub fn current_fit_scale(&self) -> Option<f64> {
        let (img_w, img_h) = match self.mode {
            MediaWindowMode::Viewer => (self.img_w, self.img_h),
            MediaWindowMode::Transport => (self.vid_w, self.vid_h),
        };
        fit_scale(
            f64::from(img_w),
            f64::from(img_h),
            self.view_w * self.device_scale,
            self.view_h * self.device_scale,
        )
    }

    /// Apply a zoom action. A step out of fit starts from the scale fit
    /// computed, never from 100%.
    pub fn set_zoom(&mut self, action: ZoomAction) {
        if self.empty || self.loading {
            return;
        }
        self.zoom = match action {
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
    }

    /// Wheel or touchpad scroll over the window steps the zoom.
    pub fn apply_scroll(&mut self, dy: f64, touchpad_unit: bool) -> bool {
        if self.empty || self.loading {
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
            self.set_zoom(ZoomAction::In);
            handled = true;
        }
        while self.scroll_acc <= -step {
            self.scroll_acc += step;
            self.set_zoom(ZoomAction::Out);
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

    fn edit_char_count(&self) -> usize {
        self.edit_text.chars().count()
    }

    fn edit_byte_index(&self, char_index: usize) -> usize {
        self.edit_text
            .char_indices()
            .nth(char_index)
            .map(|(index, _)| index)
            .unwrap_or(self.edit_text.len())
    }

    /// Ordered selection endpoints in character indices.
    pub fn edit_selection(&self) -> Option<(usize, usize)> {
        let anchor = self.edit_anchor?;
        if anchor == self.edit_cursor {
            None
        } else if anchor < self.edit_cursor {
            Some((anchor, self.edit_cursor))
        } else {
            Some((self.edit_cursor, anchor))
        }
    }

    /// Selected filename text in character order.
    pub fn edit_selected_text(&self) -> Option<String> {
        let (start, end) = self.edit_selection()?;
        let text: String = self
            .edit_text
            .chars()
            .skip(start)
            .take(end - start)
            .collect();
        (!text.is_empty()).then_some(text)
    }

    /// Cut the filename selection, returning the removed text.
    pub fn edit_cut_selection(&mut self) -> Option<String> {
        let text = self.edit_selected_text()?;
        if self.edit_delete_selection() {
            self.edit_sync_committed();
            Some(text)
        } else {
            None
        }
    }

    fn edit_delete_selection(&mut self) -> bool {
        let Some((start, end)) = self.edit_selection() else {
            return false;
        };
        let start_byte = self.edit_byte_index(start);
        let end_byte = self.edit_byte_index(end);
        self.edit_text.replace_range(start_byte..end_byte, "");
        self.edit_cursor = start;
        self.edit_anchor = None;
        true
    }

    fn edit_sync_committed(&mut self) {
        self.edit_committed_len = self.edit_char_count();
        let current = self.edit_text.clone();
        self.autofill.on_input(&current);
    }

    pub fn begin_edit(&mut self) -> bool {
        if self.torn || self.loading || self.path.is_empty() {
            return false;
        }
        self.editing = true;
        self.edit_text = self.path.clone();
        self.edit_committed_len = self.edit_char_count();
        self.edit_cursor = self.edit_committed_len;
        // Gtk.Entry select-all on open: the next typed character replaces
        // the whole path.
        self.edit_anchor = Some(0);
        self.edit_dragging = false;
        self.autofill.reset();
        true
    }

    pub fn edit_input(&mut self, text: &str) {
        self.edit_text = text.to_string();
        self.edit_committed_len = self.edit_char_count();
        self.edit_cursor = self.edit_committed_len;
        self.edit_anchor = None;
        self.edit_dragging = false;
        self.autofill.on_input(text);
    }

    fn edit_apply_autofill(&mut self, result: AutofillResult) {
        self.edit_text = result.text;
        self.edit_committed_len = result.committed_len.min(self.edit_char_count());
        self.edit_cursor = self.edit_char_count();
        self.edit_anchor =
            (self.edit_committed_len < self.edit_cursor).then_some(self.edit_committed_len);
        self.edit_dragging = false;
    }

    pub fn edit_select_all(&mut self) {
        if !self.editing {
            return;
        }
        self.edit_anchor = Some(0);
        self.edit_cursor = self.edit_char_count();
        self.edit_committed_len = self.edit_cursor;
    }

    pub fn edit_push(&mut self, text: &str) {
        if !self.editing {
            return;
        }
        self.edit_delete_selection();
        let index = self.edit_byte_index(self.edit_cursor);
        self.edit_text.insert_str(index, text);
        self.edit_cursor += text.chars().count();
        self.edit_anchor = None;
        self.edit_dragging = false;
        self.edit_sync_committed();
    }

    pub fn edit_backspace(&mut self) -> bool {
        if !self.editing {
            return false;
        }
        if self.edit_delete_selection() {
            self.edit_sync_committed();
            return true;
        }
        if self.edit_cursor == 0 {
            return false;
        }
        self.edit_cursor -= 1;
        let index = self.edit_byte_index(self.edit_cursor);
        self.edit_text.remove(index);
        self.edit_anchor = None;
        self.edit_sync_committed();
        true
    }

    pub fn edit_delete(&mut self) -> bool {
        if !self.editing {
            return false;
        }
        if self.edit_delete_selection() {
            self.edit_sync_committed();
            return true;
        }
        if self.edit_cursor >= self.edit_char_count() {
            return false;
        }
        let index = self.edit_byte_index(self.edit_cursor);
        self.edit_text.remove(index);
        self.edit_anchor = None;
        self.edit_sync_committed();
        true
    }

    fn edit_move_to(&mut self, target: usize, extend: bool) {
        let target = target.min(self.edit_char_count());
        if extend {
            self.edit_anchor = Some(self.edit_anchor.unwrap_or(self.edit_cursor));
            self.edit_cursor = target;
        } else {
            self.edit_cursor = target;
            self.edit_anchor = None;
        }
        self.edit_dragging = false;
        self.edit_sync_committed();
    }

    pub fn edit_delete_word_backward(&mut self) -> bool {
        if !self.editing {
            return false;
        }
        if self.edit_delete_selection() {
            self.edit_sync_committed();
            return true;
        }
        let target = tinshell_ui::prev_word_boundary(&self.edit_text, self.edit_cursor);
        if target == self.edit_cursor {
            return false;
        }
        let start = self.edit_byte_index(target);
        let end = self.edit_byte_index(self.edit_cursor);
        self.edit_text.replace_range(start..end, "");
        self.edit_cursor = target;
        self.edit_anchor = None;
        self.edit_dragging = false;
        self.edit_sync_committed();
        true
    }

    pub fn edit_delete_word_forward(&mut self) -> bool {
        if !self.editing {
            return false;
        }
        if self.edit_delete_selection() {
            self.edit_sync_committed();
            return true;
        }
        let target = tinshell_ui::delete_word_forward_boundary(&self.edit_text, self.edit_cursor);
        if target == self.edit_cursor {
            return false;
        }
        let start = self.edit_byte_index(self.edit_cursor);
        let end = self.edit_byte_index(target);
        self.edit_text.replace_range(start..end, "");
        self.edit_anchor = None;
        self.edit_dragging = false;
        self.edit_sync_committed();
        true
    }

    pub fn edit_move_word_left(&mut self, extend: bool) {
        if !self.editing {
            return;
        }
        if !extend && let Some((start, _)) = self.edit_selection() {
            self.edit_move_to(start, false);
            return;
        }
        let target = tinshell_ui::prev_word_boundary(&self.edit_text, self.edit_cursor);
        self.edit_move_to(target, extend);
    }

    pub fn edit_move_word_right(&mut self, extend: bool) {
        if !self.editing {
            return;
        }
        if !extend && let Some((_, end)) = self.edit_selection() {
            self.edit_move_to(end, false);
            return;
        }
        let target = tinshell_ui::next_word_boundary(&self.edit_text, self.edit_cursor);
        self.edit_move_to(target, extend);
    }

    pub fn edit_move_left(&mut self, extend: bool) {
        if !self.editing {
            return;
        }
        if !extend && let Some((start, _)) = self.edit_selection() {
            self.edit_move_to(start, false);
            return;
        }
        let target = self.edit_cursor.saturating_sub(1);
        self.edit_move_to(target, extend);
    }

    pub fn edit_move_right(&mut self, extend: bool) {
        if !self.editing {
            return;
        }
        if !extend && let Some((_, end)) = self.edit_selection() {
            self.edit_move_to(end, false);
            return;
        }
        let target = (self.edit_cursor + 1).min(self.edit_char_count());
        self.edit_move_to(target, extend);
    }

    pub fn edit_move_home(&mut self, extend: bool) {
        if !self.editing {
            return;
        }
        self.edit_move_to(0, extend);
    }

    pub fn edit_move_end(&mut self, extend: bool) {
        if !self.editing {
            return;
        }
        let end = self.edit_char_count();
        self.edit_move_to(end, extend);
    }

    /// Pointer press inside the filename entry: place the cursor and anchor a
    /// new selection drag.
    pub fn edit_pointer_press(&mut self, index: usize) {
        if !self.editing {
            return;
        }
        let index = index.min(self.edit_char_count());
        self.edit_cursor = index;
        self.edit_anchor = Some(index);
        self.edit_dragging = true;
        self.edit_committed_len = self.edit_char_count();
    }

    pub fn edit_pointer_drag(&mut self, index: usize) {
        if !self.editing || !self.edit_dragging {
            return;
        }
        self.edit_cursor = index.min(self.edit_char_count());
    }

    pub fn edit_pointer_release(&mut self) {
        self.edit_dragging = false;
        if self.edit_anchor == Some(self.edit_cursor) {
            self.edit_anchor = None;
        }
    }

    pub fn edit_tab(&mut self, shift: bool) -> Option<AutofillResult> {
        if !is_path_shaped(&self.edit_text) {
            return None;
        }
        let result = self.autofill.on_tab(&self.edit_text, shift)?;
        self.edit_apply_autofill(result.clone());
        Some(result)
    }

    pub fn edit_accept(&mut self) -> Option<AutofillResult> {
        let result = self.autofill.on_accept(&self.edit_text)?;
        self.edit_apply_autofill(result.clone());
        Some(result)
    }

    pub fn end_edit(&mut self, commit: bool) -> EditOutcome {
        if !self.editing {
            return EditOutcome::Unchanged;
        }
        self.editing = false;
        self.edit_dragging = false;
        self.edit_anchor = None;
        let text = self.edit_text.trim().to_string();
        self.autofill.reset();
        if !commit || text.is_empty() || text == self.path {
            return EditOutcome::Unchanged;
        }
        if !Path::new(&text).exists() {
            return EditOutcome::NoSuchFile;
        }
        EditOutcome::Load(text)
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
mod tests {
    use super::*;
    use tinshell_window::WindowKind;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-media-window-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn png_bytes() -> Vec<u8> {
        tinshell_ui::HeadlessSurface::render_png(
            tinshell_ui::RenderTarget::new(4.0, 2.0, 1.0),
            |canvas| {
                canvas.fill_rect(
                    tinshell_draw::Rect::new(0.0, 0.0, 4.0, 2.0),
                    tinshell_draw::Paint::new(1.0, 0.0, 0.0, 1.0),
                );
            },
        )
        .unwrap()
    }

    #[test]
    fn titles_cascade_by_window_index() {
        assert_eq!(window_title(0), "media");
        assert_eq!(window_title(1), "media-2");
        assert_eq!(window_title(4), "media-5");
    }

    #[test]
    fn window_uses_media_app_id_and_pinned_size() {
        let window = MediaWindowSpec::new(0, 670.0, 380.0);
        let spec = window.window_spec(&WindowIdentity::production());
        match spec.kind {
            WindowKind::Xdg {
                app_id,
                title,
                size,
            } => {
                assert_eq!(app_id, "io.Astal.media");
                assert_eq!(title, "media");
                assert_eq!(size.resolve(None, None), (670, 380));
            }
            other => panic!("expected xdg window, got {other:?}"),
        }
    }

    #[test]
    fn resolve_target_refuses_missing_directory_and_non_regular_files() {
        let dir = scratch("resolve");
        fs::write(dir.join("song.mp3"), b"x").unwrap();
        let home = Path::new("/tmp/fake-home");
        assert_eq!(
            resolve_target("~/song.mp3", &dir),
            Target::Resolved(dir.join("song.mp3").to_string_lossy().into_owned())
        );
        assert_eq!(
            resolve_target("https://example.com/a.mp4", home),
            Target::Resolved("https://example.com/a.mp4".into())
        );
        match resolve_target("~/missing.mp3", &dir) {
            Target::Refused(reason) => {
                assert_eq!(
                    reason,
                    format!(
                        "no such file or directory: {}",
                        dir.join("missing.mp3").display()
                    )
                )
            }
            other => panic!("unexpected {other:?}"),
        }
        match resolve_target("~", &dir) {
            Target::Refused(reason) => assert!(reason.starts_with(&format!(
                "is a directory: {} (media plays one file; `media ring <dir>` loads its stills)",
                dir.display()
            ))),
            other => panic!("unexpected {other:?}"),
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn ring_lists_sorted_stills_starting_at_named_entry() {
        let dir = scratch("ring");
        fs::write(dir.join("photo.png"), png_bytes()).unwrap();
        fs::write(dir.join("anim.gif"), b"GIF89a").unwrap();
        fs::write(dir.join("song.mp3"), b"x").unwrap();
        fs::write(dir.join("notes.txt"), b"x").unwrap();
        let load = ring_for(&dir.join("photo.png").to_string_lossy()).unwrap();
        assert_eq!(load.ring.len(), 2);
        assert!(load.ring[0].ends_with("anim.gif"));
        assert!(load.ring[1].ends_with("photo.png"));
        assert_eq!(load.index, 1);
        let dir_load = ring_for(&dir.to_string_lossy()).unwrap();
        assert_eq!(dir_load.index, 0);
        let empty = dir.join("empty");
        fs::create_dir_all(&empty).unwrap();
        assert_eq!(ring_for(&empty.to_string_lossy()), None);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn load_switches_mode_by_kind_and_ring_steps_wrap() {
        let dir = scratch("mode");
        fs::write(dir.join("a.png"), png_bytes()).unwrap();
        fs::write(dir.join("b.png"), png_bytes()).unwrap();
        let mut state = MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), dir.clone());
        assert!(state.empty);
        state.load(&dir.join("a.png").to_string_lossy());
        assert_eq!(state.mode, MediaWindowMode::Viewer);
        assert_eq!((state.img_w, state.img_h), (4, 2));
        assert!(state.footer_visible());
        assert!(!state.has_ring());

        assert!(state.load_ring(&dir.to_string_lossy(), None));
        assert!(state.has_ring());
        assert_eq!(state.ring.len(), 2);
        assert_eq!(state.dims_label(), "4×2 · 1/2");
        state.step(-1);
        assert_eq!(state.dims_label(), "4×2 · 2/2");

        state.load(&dir.join("song.mp3").to_string_lossy());
        assert_eq!(state.mode, MediaWindowMode::Transport);
        assert!(state.placeholder_visible());
        assert!(!state.footer_visible());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn footer_labels_zoom_and_dims_follow_state() {
        let dir = scratch("labels");
        fs::write(dir.join("photo.png"), png_bytes()).unwrap();
        let mut state = MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), dir.clone());
        state.configure(4.0, 2.0, 1.0);
        state.load(&dir.join("photo.png").to_string_lossy());
        assert_eq!(state.name_label(), "photo.png");
        assert_eq!(state.dims_label(), "4×2");
        assert_eq!(state.zoom_label(), "fit 100%");
        state.set_zoom(ZoomAction::Actual);
        assert_eq!(state.zoom, Zoom::Scaled(1.0));
        assert_eq!(state.zoom_label(), "100%");
        state.set_zoom(ZoomAction::In);
        assert_eq!(state.zoom_label(), "125%");
        state.set_zoom(ZoomAction::Fit);
        assert_eq!(state.zoom, Zoom::Fit);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn scroll_steps_zoom_by_wheel_and_touchpad_units() {
        let dir = scratch("scroll");
        fs::write(dir.join("photo.png"), png_bytes()).unwrap();
        let mut state = MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), dir.clone());
        state.configure(4.0, 2.0, 1.0);
        state.load(&dir.join("photo.png").to_string_lossy());
        assert_eq!(state.zoom_label(), "fit 100%");
        assert!(!state.apply_scroll(-10.0, false));
        assert!(state.apply_scroll(-5.0, false));
        assert_eq!(state.zoom_label(), "125%");
        assert!(state.apply_scroll(15.0, false));
        assert_eq!(state.zoom_label(), "100%");
        assert!(!state.apply_scroll(-0.05, true));
        assert!(state.apply_scroll(-0.15, true));
        assert_eq!(state.zoom_label(), "125%");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn controls_fade_in_and_out_on_the_auto_hide_timer() {
        let mut state =
            MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), PathBuf::from("/tmp"));
        state.load("/tmp/song.mp3");
        state.show_controls(1000.0, 3000.0);
        assert!(state.controls.visible);
        assert_eq!(state.controls.opacity, 0.0);
        state.tick_controls(1075.0);
        assert!((state.controls.opacity - 0.5).abs() < 1e-9);
        state.tick_controls(1150.0);
        assert_eq!(state.controls.opacity, 1.0);
        assert!(state.controls.visible);
        state.tick_controls(4000.0);
        assert_eq!(state.controls.hide_deadline_ms, None);
        state.tick_controls(4125.0);
        assert!((state.controls.opacity - 0.5).abs() < 1e-9);
        state.tick_controls(4250.0);
        assert_eq!(state.controls.opacity, 0.0);
        assert!(!state.controls.visible);
        state.show_controls(5000.0, 0.0);
        assert!(state.controls.visible);
        state.tick_controls(6000.0);
        assert!(state.controls.visible);
    }

    #[test]
    fn scrub_math_maps_x_to_position_and_y_to_rate_ramp() {
        let mut state =
            MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), PathBuf::from("/tmp"));
        state.load("/tmp/song.mp3");
        state.apply_position(Some(10.0), Some(100.0));
        state.controls.visible = true;
        let seek = state.begin_scrub(50.0, 100.0, 1.0).unwrap();
        assert!((seek - 50.0).abs() < 1e-9);
        assert_eq!(state.scrub_fraction, 50.0);
        let update = state.update_scrub(75.0, 0.0, 100.0, 20.0, 16.0);
        assert!((update.seek_seconds.unwrap() - 75.0).abs() < 1e-9);
        let expected_rate = 1.0 - 8.0 / 28.0;
        let rate = update.rate.unwrap();
        assert!((rate - expected_rate).abs() < 1e-9);
        assert_eq!(state.end_scrub(), Some(1.0));
        assert!(!state.scrubbing);
    }

    #[test]
    fn keys_gate_on_mode_and_empty_state() {
        let dir = scratch("keys");
        fs::write(dir.join("a.png"), png_bytes()).unwrap();
        let mut state = MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), dir.clone());
        assert_eq!(
            state.handle_key(Key::Character('+'), Modifiers::default()),
            KeyOutcome::Unhandled
        );
        assert_eq!(
            state.handle_key(Key::Character(' '), Modifiers::default()),
            KeyOutcome::Unhandled
        );
        state.load(&dir.join("a.png").to_string_lossy());
        assert_eq!(
            state.handle_key(Key::Character(' '), Modifiers::default()),
            KeyOutcome::Unhandled
        );
        assert_eq!(
            state.handle_key(Key::Character('1'), Modifiers::default()),
            KeyOutcome::Consumed
        );
        assert_eq!(state.zoom, Zoom::Scaled(1.0));
        assert_eq!(
            state.handle_key(Key::Left, Modifiers::default()),
            KeyOutcome::Consumed
        );
        state.load("/tmp/song.mp3");
        assert_eq!(
            state.handle_key(Key::Right, Modifiers::default()),
            KeyOutcome::Unhandled
        );
        assert_eq!(
            state.handle_key(Key::Character(' '), Modifiers::default()),
            KeyOutcome::ToggleTransport
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn filename_editor_commits_existing_paths_only() {
        let dir = scratch("edit");
        fs::write(dir.join("a.png"), png_bytes()).unwrap();
        let mut state = MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), dir.clone());
        state.load(&dir.join("a.png").to_string_lossy());
        assert!(state.begin_edit());
        state.edit_input("/tmp/tinshell-media-no-such-file.png");
        assert_eq!(state.end_edit(true), EditOutcome::NoSuchFile);
        assert!(state.begin_edit());
        state.edit_input("~/missing.png");
        assert_eq!(state.end_edit(false), EditOutcome::Unchanged);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn filename_editor_selection_model_and_autofill_ghost() {
        let dir = scratch("edit-model");
        fs::write(dir.join("alpha.png"), png_bytes()).unwrap();
        fs::write(dir.join("alpine.png"), png_bytes()).unwrap();
        let path = dir.join("alpha.png").to_string_lossy().into_owned();
        let mut state = MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), dir.clone());
        state.load(&path);
        assert!(state.begin_edit());
        let full = state.edit_text.chars().count();
        assert_eq!(state.edit_selection(), Some((0, full)));
        assert_eq!(state.edit_cursor, full);
        state.edit_push("x");
        assert_eq!(state.edit_text, "x");
        assert_eq!(state.edit_cursor, 1);
        assert_eq!(state.edit_selection(), None);
        state.edit_push("yz");
        assert_eq!(state.edit_text, "xyz");
        state.edit_move_left(false);
        assert_eq!(state.edit_cursor, 2);
        state.edit_move_home(true);
        assert_eq!(state.edit_selection(), Some((0, 2)));
        state.edit_push("q");
        assert_eq!(state.edit_text, "qz");
        assert_eq!(state.edit_cursor, 1);
        state.edit_delete();
        assert_eq!(state.edit_text, "q");
        state.edit_input("alpha beta");
        assert!(state.edit_delete_word_backward());
        assert_eq!(state.edit_text, "alpha ");
        state.edit_move_word_left(false);
        assert_eq!(state.edit_cursor, 0);
        state.edit_move_word_right(true);
        assert_eq!(state.edit_selection(), Some((0, 6)));

        let prefix = format!("{}/al", dir.display());
        state.edit_input(&prefix);
        let result = state.edit_tab(false).expect("alpha candidate");
        let chars = state.edit_text.chars().count();
        assert_eq!(state.edit_text, path);
        assert!(result.committed_len < chars);
        assert_eq!(state.edit_selection(), Some((result.committed_len, chars)));
        state.edit_push("x");
        assert_eq!(state.edit_text, format!("{}/alx", dir.display()));
        assert_eq!(state.edit_cursor, state.edit_text.chars().count());
        assert_eq!(state.edit_selection(), None);
        assert!(state.end_edit(false) == EditOutcome::Unchanged);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn animated_still_starts_its_clock_and_reports_painted_frames() {
        let dir = scratch("animated");
        let path = dir.join("loop.gif");
        fs::write(&path, crate::animated::tests::two_frame_gif()).unwrap();
        let mut state = MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), dir.clone());
        state.configure(4.0, 2.0, 1.0);
        state.load(&path.to_string_lossy());
        assert_eq!(state.mode, MediaWindowMode::Viewer);
        assert!(state.animation.is_some());
        assert_eq!(state.animation_frames(), 1);
        state.advance_animation(100);
        assert_eq!(state.animation_frames(), 2);
        state.stop_animation();
        assert_eq!(state.next_tick_deadline_ms(0.0), None);
        state.advance_animation(1000);
        assert_eq!(state.animation_frames(), 2);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn switching_animated_viewer_to_transport_clears_animation_deadline() {
        let dir = scratch("animated-transport");
        let gif = dir.join("loop.gif");
        let song = dir.join("tone.mp3");
        fs::write(&gif, crate::animated::tests::two_frame_gif()).unwrap();
        fs::write(&song, b"x").unwrap();
        let mut state = MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), dir.clone());
        state.load(&gif.to_string_lossy());
        assert!(state.next_tick_deadline_ms(0.0).is_some());
        state.load(&song.to_string_lossy());
        assert_eq!(state.mode, MediaWindowMode::Transport);
        assert!(state.animation.is_none());
        assert_eq!(state.next_tick_deadline_ms(0.0), None);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn animated_webp_still_starts_its_clock_and_reports_painted_frames() {
        let dir = scratch("animated-webp");
        let path = dir.join("loop.webp");
        fs::write(&path, crate::animated::tests::tiny_webp()).unwrap();
        let mut state = MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), dir.clone());
        state.configure(4.0, 2.0, 1.0);
        state.load(&path.to_string_lossy());
        assert_eq!(state.mode, MediaWindowMode::Viewer);
        assert!(state.animation.is_some());
        assert_eq!(state.animation_frames(), 1);
        state.advance_animation(100);
        assert_eq!(state.animation_frames(), 2);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn ease_cubic_in_out_matches_endpoints_and_midpoint() {
        assert_eq!(ease_cubic_in_out(0.0), 0.0);
        assert_eq!(ease_cubic_in_out(0.5), 0.5);
        assert_eq!(ease_cubic_in_out(1.0), 1.0);
    }
}
