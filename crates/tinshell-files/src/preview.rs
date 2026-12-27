//! Preview pane state, shared preview preference and selection-following
//! preview content.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread;

use cairo::{Format, ImageSurface};
use tinshell_media::animated::{AnimatedPlayer, AnimationFrame, decode_animation};
use tinshell_media::{CoverArt, load_cover_art};
use tinshell_ui::{ScrollState, load_still};

use crate::fs::{
    DirEntry, MediaKind, format_details_bytes, format_modified, glyph_for, guess_mime,
    is_still_image, media_kind,
};

/// Toggle and selection state for one browser window's preview pane.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PreviewPaneState {
    pub enabled: bool,
    pub item: Option<String>,
}

impl PreviewPaneState {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            item: None,
        }
    }

    pub fn toggle(&mut self) {
        self.enabled = !self.enabled;
        if !self.enabled {
            self.item = None;
        }
    }

    pub fn select(&mut self, path: Option<String>) {
        self.item = path;
    }
}

/// State-store app id for the shared preview preference.
pub const PREVIEW_STATE_APP: &str = tinshell_services::media_preview::STATE_APP;
/// Minimum pane width and the floor a drag is held to.
pub const PREVIEW_MIN_WIDTH: f64 = tinshell_services::media_preview::PREVIEW_MIN_WIDTH as f64;
/// Drag threshold below which the pane folds shut.
pub const PREVIEW_SNAP_SHUT_WIDTH: f64 = tinshell_services::media_preview::PREVIEW_SNAP_SHUT_WIDTH;
/// Default side-slot width.
pub const DEFAULT_PREVIEW_WIDTH: f64 = tinshell_services::media_preview::DEFAULT_WIDTH as f64;

pub use tinshell_services::media_preview::{
    DividerOutcome, PreviewMode, PreviewSession, PreviewSettings, PreviewStore, divider_drag,
};

pub const PREVIEW_ANIMATION_MAX_BYTES: u64 = 32 * 1024 * 1024;
pub const PREVIEW_ANIMATION_MAX_DIMENSION: u32 = 4096;
pub const PREVIEW_ANIMATION_MAX_PIXELS: u64 = 16_000_000;
pub const PREVIEW_ANIMATION_MAX_FRAMES: usize = 600;
pub const PREVIEW_ANIMATION_MAX_DECODED_BYTES: u64 = 512 * 1024 * 1024;
const ANIMATED_FALLBACK_NOTE: &str = "animated — first frame shown";
const ANIMATED_LIVE_NOTE: &str = "animated";

/// One label/value row under the preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetailRow {
    pub label: String,
    pub value: String,
}

/// What the preview pane draws in its view area.
#[derive(Debug)]
pub enum PreviewContent {
    Empty,
    Loading {
        frame: u8,
    },
    Still {
        surface: Rc<ImageSurface>,
        width: u32,
        height: u32,
    },
    Animated {
        player: AnimatedPlayer,
        width: u32,
        height: u32,
    },
    Placeholder {
        glyph: &'static str,
        note: &'static str,
    },
}

enum PreviewPayloadContent {
    Still {
        width: i32,
        height: i32,
        stride: i32,
        data: Vec<u8>,
    },
    Animated {
        width: u32,
        height: u32,
        frames: Vec<AnimationFrame>,
    },
    Placeholder {
        glyph: &'static str,
        note: &'static str,
    },
}

struct PreviewPayload {
    content: PreviewPayloadContent,
    details: Vec<DetailRow>,
    openable: bool,
}

struct PreviewLoadMessage {
    generation: u64,
    identity: String,
    payload: PreviewPayload,
}

struct PreviewLoadJob {
    generation: u64,
    identity: String,
    cancel: Arc<AtomicBool>,
    receiver: Receiver<PreviewLoadMessage>,
}

type CoverKey = (String, u64, u64);

#[derive(Debug, Clone)]
struct CoverPayload {
    width: i32,
    height: i32,
    stride: i32,
    data: Vec<u8>,
}

pub const PREVIEW_GLYPH_FILE: &str = "\u{f0214}";
pub const PREVIEW_GLYPH_IMAGE: &str = "\u{f021f}";
pub const PREVIEW_GLYPH_VIDEO: &str = "\u{f022b}";
pub const PREVIEW_GLYPH_AUDIO: &str = "\u{f0223}";
pub const PREVIEW_GLYPH_FOLDER: &str = "\u{f024b}";

/// One window's preview pane content and layout state.
pub struct PreviewView {
    pub enabled: bool,
    pub mode: PreviewMode,
    pub width: f64,
    pub full: bool,
    pub current: Option<DirEntry>,
    pub identity: String,
    pub content: PreviewContent,
    pub details: Vec<DetailRow>,
    pub details_scroll: ScrollState,
    pub openable: bool,
    pub loading_frame_ms: Option<u64>,
    animation_deadline_ms: Option<u64>,
    animation_last_tick_ms: Option<u64>,
    generation: u64,
    loading: Option<PreviewLoadJob>,
    cover_cache: Arc<Mutex<HashMap<CoverKey, Option<CoverPayload>>>>,
    cover_loads: Arc<AtomicU64>,
    header_info: HeaderInfoCache,
    #[cfg(test)]
    pub(crate) header_reads: u64,
}

const HEADER_INFO_CACHE_CAP: usize = 64;

type HeaderKey = (String, u64, u64);

#[derive(Default)]
struct HeaderInfoCache {
    entries: HashMap<HeaderKey, Option<(u32, u32)>>,
    order: VecDeque<HeaderKey>,
}

impl HeaderInfoCache {
    fn get(&self, key: &HeaderKey) -> Option<Option<(u32, u32)>> {
        self.entries.get(key).copied()
    }

    fn insert(&mut self, key: HeaderKey, dimensions: Option<(u32, u32)>) {
        if self.entries.len() >= HEADER_INFO_CACHE_CAP
            && let Some(oldest) = self.order.pop_front()
        {
            self.entries.remove(&oldest);
        }
        self.order.push_back(key.clone());
        self.entries.insert(key, dimensions);
    }
}

impl Default for PreviewView {
    fn default() -> Self {
        Self::new()
    }
}

impl PreviewView {
    pub fn new() -> Self {
        Self {
            enabled: false,
            mode: PreviewMode::Pane,
            width: DEFAULT_PREVIEW_WIDTH,
            full: false,
            current: None,
            identity: String::new(),
            content: PreviewContent::Empty,
            details: Vec::new(),
            details_scroll: ScrollState::default(),
            openable: false,
            loading_frame_ms: None,
            animation_deadline_ms: None,
            animation_last_tick_ms: None,
            generation: 0,
            loading: None,
            cover_cache: Arc::new(Mutex::new(HashMap::new())),
            cover_loads: Arc::new(AtomicU64::new(0)),
            header_info: HeaderInfoCache::default(),
            #[cfg(test)]
            header_reads: 0,
        }
    }

    fn cancel_loading(&mut self) {
        if let Some(job) = self.loading.take() {
            job.cancel.store(true, Ordering::Relaxed);
        }
        self.loading_frame_ms = None;
        self.animation_deadline_ms = None;
        self.animation_last_tick_ms = None;
    }

    fn start_loading(&mut self, entry: &DirEntry) {
        let generation = self.generation;
        let identity = self.identity.clone();
        let (sender, receiver) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let entry = entry.clone();
        let worker_identity = identity.clone();
        let cover_cache = Arc::clone(&self.cover_cache);
        let cover_loads = Arc::clone(&self.cover_loads);
        let spawned = thread::Builder::new()
            .name("tinshell-files-preview".to_string())
            .spawn(move || {
                if let Some(payload) =
                    load_preview_payload(&entry, &worker_cancel, &cover_cache, &cover_loads)
                    && !worker_cancel.load(Ordering::Relaxed)
                {
                    let _ = sender.send(PreviewLoadMessage {
                        generation,
                        identity: worker_identity,
                        payload,
                    });
                }
            });
        if spawned.is_ok() {
            self.loading = Some(PreviewLoadJob {
                generation,
                identity,
                cancel,
                receiver,
            });
            self.loading_frame_ms = Some(0);
        } else {
            self.loading = None;
            self.loading_frame_ms = None;
            self.content = PreviewContent::Placeholder {
                glyph: PREVIEW_GLYPH_FILE,
                note: "cannot preview",
            };
            self.openable = true;
        }
    }

    /// True while the selected preview is still loading off-thread.
    pub fn is_loading(&self) -> bool {
        matches!(self.content, PreviewContent::Loading { .. })
    }

    /// Next loading or animation frame deadline for the host loop.
    pub fn next_deadline_ms(&self) -> Option<u64> {
        self.next_deadline_ms_for(true)
    }

    /// Next deadline while the window's preview is visible and focused; a
    /// hidden or unfocused window only keeps the loading ellipsis clock.
    pub fn next_deadline_ms_for(&self, animation_visible: bool) -> Option<u64> {
        if self.is_loading() {
            return self.loading_frame_ms;
        }
        if animation_visible && matches!(self.content, PreviewContent::Animated { .. }) {
            return Some(self.animation_deadline_ms.unwrap_or(0));
        }
        None
    }

    /// True while the preview holds a decoded animation.
    pub fn is_animated(&self) -> bool {
        matches!(self.content, PreviewContent::Animated { .. })
    }

    /// Advance the loading ellipsis animation on a host tick.
    pub fn tick_loading(&mut self, now_ms: u64) -> bool {
        if !self.is_loading() {
            return false;
        }
        if self.loading_frame_ms.is_none_or(|next| now_ms >= next) {
            if let PreviewContent::Loading { frame } = &mut self.content {
                *frame = (*frame + 1) % tinshell_ui::loading::FRAME_COUNT;
            }
            self.loading_frame_ms = Some(now_ms.saturating_add(tinshell_ui::loading::FRAME_MS));
            return true;
        }
        false
    }

    /// Advance the active animation clock on a host tick. Hidden or unfocused
    /// windows pause without scheduling animation deadlines.
    pub fn tick_animation(&mut self, now_ms: u64, animation_visible: bool) -> bool {
        let PreviewContent::Animated { player, .. } = &mut self.content else {
            self.animation_deadline_ms = None;
            self.animation_last_tick_ms = None;
            return false;
        };
        if !animation_visible || !player.is_running() {
            self.animation_deadline_ms = None;
            self.animation_last_tick_ms = None;
            return false;
        }
        match self.animation_last_tick_ms {
            None => {
                self.animation_last_tick_ms = Some(now_ms);
                self.animation_deadline_ms = Some(now_ms.saturating_add(player.delay_ms().max(1)));
                false
            }
            Some(last) => {
                let elapsed = now_ms.saturating_sub(last);
                self.animation_last_tick_ms = Some(now_ms);
                let changed = player.tick(elapsed).is_some();
                if changed
                    || self
                        .animation_deadline_ms
                        .is_none_or(|deadline| now_ms >= deadline)
                {
                    self.animation_deadline_ms =
                        Some(now_ms.saturating_add(player.delay_ms().max(1)));
                }
                changed
            }
        }
    }

    /// Poll the background preview worker and apply its result when current.
    pub fn poll_loading(&mut self) -> bool {
        let Some(job) = self.loading.as_ref() else {
            return false;
        };
        let generation = job.generation;
        let identity = job.identity.clone();
        let message = match job.receiver.try_recv() {
            Ok(message) => message,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => {
                self.loading = None;
                self.loading_frame_ms = None;
                if matches!(self.content, PreviewContent::Loading { .. }) {
                    self.content = PreviewContent::Placeholder {
                        glyph: PREVIEW_GLYPH_FILE,
                        note: "cannot preview",
                    };
                    self.details.clear();
                    self.openable = true;
                    return true;
                }
                return false;
            }
        };
        if message.generation != generation || message.identity != identity {
            self.loading = None;
            self.loading_frame_ms = None;
            return false;
        }
        self.apply_loaded_message(message.generation, &message.identity, message.payload)
    }

    fn apply_loaded_message(
        &mut self,
        generation: u64,
        identity: &str,
        payload: PreviewPayload,
    ) -> bool {
        if generation != self.generation
            || identity != self.identity
            || !matches!(self.content, PreviewContent::Loading { .. })
        {
            return false;
        }
        self.animation_deadline_ms = None;
        self.animation_last_tick_ms = None;
        match payload.content {
            PreviewPayloadContent::Still {
                width,
                height,
                stride,
                data,
            } => match ImageSurface::create_for_data(data, Format::ARgb32, width, height, stride) {
                Ok(surface) => {
                    self.content = PreviewContent::Still {
                        surface: Rc::new(surface),
                        width: width.max(0) as u32,
                        height: height.max(0) as u32,
                    };
                }
                Err(_) => {
                    self.content = PreviewContent::Placeholder {
                        glyph: PREVIEW_GLYPH_IMAGE,
                        note: "cannot preview",
                    };
                }
            },
            PreviewPayloadContent::Animated {
                width,
                height,
                frames,
            } => match AnimatedPlayer::from_frames(frames, u32::MAX) {
                Ok(mut player) => {
                    player.start();
                    self.content = PreviewContent::Animated {
                        player,
                        width,
                        height,
                    };
                }
                Err(_) => {
                    self.content = PreviewContent::Placeholder {
                        glyph: PREVIEW_GLYPH_IMAGE,
                        note: "cannot preview",
                    };
                }
            },
            PreviewPayloadContent::Placeholder { glyph, note } => {
                self.content = PreviewContent::Placeholder { glyph, note };
            }
        }
        self.details = payload.details;
        self.openable = payload.openable;
        self.loading = None;
        self.loading_frame_ms = None;
        true
    }

    /// Apply this window's switch and the shared mode and width.
    pub fn sync_layout(&mut self, session: PreviewSession, settings: PreviewSettings) {
        self.enabled = session.enabled;
        self.mode = settings.mode;
        self.width = settings.width as f64;
        self.full = self.enabled && settings.mode == PreviewMode::Full;
        if !self.enabled {
            self.clear();
        }
    }

    /// Release the decoded still and detail rows and cancel any load.
    pub fn clear(&mut self) {
        self.cancel_loading();
        self.generation = self.generation.wrapping_add(1);
        self.current = None;
        self.identity.clear();
        self.content = PreviewContent::Empty;
        self.details.clear();
        self.details_scroll = ScrollState::default();
        self.openable = false;
    }

    /// Follow the selected entry. A selection-preserving reload with the same
    /// path, size and modification time keeps the decoded item. New selections
    /// clear the old preview and show the loading placeholder until the
    /// background worker completes.
    pub fn follow(&mut self, entry: Option<&DirEntry>) {
        if !self.enabled {
            self.clear();
            return;
        }
        let Some(entry) = entry else {
            self.clear();
            return;
        };
        let next = format!("{}\0{}\0{}", entry.path, entry.size, entry.modified_ms);
        if next == self.identity {
            return;
        }
        self.cancel_loading();
        self.generation = self.generation.wrapping_add(1);
        self.identity = next;
        self.current = Some(entry.clone());
        self.details.clear();
        self.details_scroll = ScrollState::default();
        self.openable = false;
        if is_still_image(&entry.path) {
            let kind = media_kind(&entry.path);
            let dimensions = self.header_dimensions_for(entry);
            self.details = file_details(&entry.path, &entry.display_name, kind, dimensions);
        }
        self.content = PreviewContent::Loading { frame: 0 };
        self.start_loading(entry);
    }

    fn header_dimensions_for(&mut self, entry: &DirEntry) -> Option<(u32, u32)> {
        let key = (entry.path.clone(), entry.size, entry.modified_ms);
        if let Some(hit) = self.header_info.get(&key) {
            return hit;
        }
        let dimensions = still_header_dimensions(&entry.path);
        #[cfg(test)]
        {
            self.header_reads += 1;
        }
        self.header_info.insert(key, dimensions);
        dimensions
    }

    /// The entry the pane's open action targets, checked against the path the
    /// pane currently holds.
    pub fn open_target(&self, path: &str) -> Option<DirEntry> {
        let current = self.current.as_ref()?;
        (current.path == path).then(|| current.clone())
    }

    pub fn is_full(&self) -> bool {
        self.full
    }
}

impl Drop for PreviewView {
    fn drop(&mut self) {
        self.cancel_loading();
    }
}

/// Read image dimensions from the PNG, GIF or JPEG header without decoding.
fn still_header_dimensions(path: &str) -> Option<(u32, u32)> {
    let mut file = fs::File::open(path).ok()?;
    let mut head = [0u8; 32];
    let read = file.read(&mut head).ok()?;
    let bytes = &head[..read];
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) && read >= 24 {
        let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        if width > 0 && height > 0 {
            return Some((width, height));
        }
        return None;
    }
    if (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) && read >= 10 {
        let width = u32::from(u16::from_le_bytes([bytes[6], bytes[7]]));
        let height = u32::from(u16::from_le_bytes([bytes[8], bytes[9]]));
        if width > 0 && height > 0 {
            return Some((width, height));
        }
        return None;
    }
    if bytes.starts_with(&[0xff, 0xd8]) {
        let mut reader = BufReader::with_capacity(4096, file);
        reader.seek(SeekFrom::Start(2)).ok()?;
        return jpeg_header_dimensions(&mut reader);
    }
    None
}

fn jpeg_header_dimensions<R: Read + Seek>(reader: &mut R) -> Option<(u32, u32)> {
    let mut byte = [0u8; 1];
    loop {
        loop {
            reader.read_exact(&mut byte).ok()?;
            if byte[0] == 0xff {
                break;
            }
        }
        let marker = loop {
            reader.read_exact(&mut byte).ok()?;
            if byte[0] != 0xff {
                break byte[0];
            }
        };
        match marker {
            0xd8 | 0x01 | 0xd0..=0xd7 => continue,
            0xd9 | 0xda => return None,
            _ => {}
        }
        let mut length = [0u8; 2];
        reader.read_exact(&mut length).ok()?;
        let segment_length = usize::from(u16::from_be_bytes(length));
        if segment_length < 2 {
            return None;
        }
        let start_of_frame = matches!(
            marker,
            0xc0 | 0xc1
                | 0xc2
                | 0xc3
                | 0xc5
                | 0xc6
                | 0xc7
                | 0xc9
                | 0xca
                | 0xcb
                | 0xcd
                | 0xce
                | 0xcf
        );
        if start_of_frame && segment_length >= 7 {
            let mut fields = [0u8; 5];
            reader.read_exact(&mut fields).ok()?;
            let height = u32::from(u16::from_be_bytes([fields[1], fields[2]]));
            let width = u32::from(u16::from_be_bytes([fields[3], fields[4]]));
            if width > 0 && height > 0 {
                return Some((width, height));
            }
            let skip = (segment_length - 7) as i64;
            if skip > 0 {
                reader.seek(SeekFrom::Current(skip)).ok()?;
            }
        } else {
            let skip = (segment_length - 2) as i64;
            if skip > 0 {
                reader.seek(SeekFrom::Current(skip)).ok()?;
            }
        }
    }
}

fn cover_art_payload(art: CoverArt) -> Option<CoverPayload> {
    if art.width == 0 || art.height == 0 {
        return None;
    }
    let stride = art.width.checked_mul(4)?;
    let expected = (stride as usize).checked_mul(art.height as usize)?;
    if art.rgba.len() < expected {
        return None;
    }
    let mut data = vec![0u8; expected];
    for index in 0..(art.width * art.height) as usize {
        let source = index * 4;
        let a = u32::from(art.rgba[source + 3]);
        let premultiply = |channel: u8| ((u32::from(channel) * a + 127) / 255) as u8;
        let (r, g, b) = (
            premultiply(art.rgba[source]),
            premultiply(art.rgba[source + 1]),
            premultiply(art.rgba[source + 2]),
        );
        let offset = index * 4;
        if cfg!(target_endian = "little") {
            data[offset] = b;
            data[offset + 1] = g;
            data[offset + 2] = r;
            data[offset + 3] = a as u8;
        } else {
            data[offset] = a as u8;
            data[offset + 1] = r;
            data[offset + 2] = g;
            data[offset + 3] = b;
        }
    }
    Some(CoverPayload {
        width: art.width as i32,
        height: art.height as i32,
        stride: stride as i32,
        data,
    })
}

fn load_audio_cover_payload(
    path: &str,
    entry: &DirEntry,
    cache: &Arc<Mutex<HashMap<CoverKey, Option<CoverPayload>>>>,
    loads: &Arc<AtomicU64>,
) -> Option<CoverPayload> {
    let key = (entry.path.clone(), entry.size, entry.modified_ms);
    if let Ok(cache) = cache.lock()
        && let Some(cached) = cache.get(&key)
    {
        return cached.clone();
    }
    loads.fetch_add(1, Ordering::Relaxed);
    let payload = load_cover_art(Path::new(path)).and_then(cover_art_payload);
    if let Ok(mut cache) = cache.lock() {
        if cache.len() >= 32 {
            cache.clear();
        }
        cache.insert(key, payload.clone());
    }
    payload
}

fn load_preview_payload(
    entry: &DirEntry,
    cancel: &AtomicBool,
    cover_cache: &Arc<Mutex<HashMap<CoverKey, Option<CoverPayload>>>>,
    cover_loads: &Arc<AtomicU64>,
) -> Option<PreviewPayload> {
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    let path = entry.path.as_str();
    let kind = media_kind(path);
    if is_still_image(path) {
        if kind == MediaKind::AnimatedImage {
            match load_animated_preview(path) {
                Ok(Some((width, height, frames))) => {
                    if cancel.load(Ordering::Relaxed) {
                        return None;
                    }
                    let mut details =
                        file_details(path, &entry.display_name, kind, Some((width, height)));
                    replace_animated_note(&mut details, ANIMATED_LIVE_NOTE);
                    return Some(PreviewPayload {
                        content: PreviewPayloadContent::Animated {
                            width,
                            height,
                            frames,
                        },
                        details,
                        openable: false,
                    });
                }
                Ok(None) => {}
                Err(_) => {
                    if cancel.load(Ordering::Relaxed) {
                        return None;
                    }
                    return Some(PreviewPayload {
                        content: PreviewPayloadContent::Placeholder {
                            glyph: PREVIEW_GLYPH_IMAGE,
                            note: "cannot preview",
                        },
                        details: file_details(path, &entry.display_name, kind, None),
                        openable: true,
                    });
                }
            }
        }
        match load_still(Path::new(path)) {
            Ok(surface) => {
                if cancel.load(Ordering::Relaxed) {
                    return None;
                }
                surface.flush();
                let width = surface.width();
                let height = surface.height();
                let stride = surface.stride();
                if width > 0 && height > 0 && stride > 0 {
                    let mut data = Vec::new();
                    if surface
                        .with_data(|bytes| {
                            data.extend_from_slice(&bytes[..stride as usize * height as usize]);
                        })
                        .is_ok()
                    {
                        return Some(PreviewPayload {
                            content: PreviewPayloadContent::Still {
                                width,
                                height,
                                stride,
                                data,
                            },
                            details: file_details(
                                path,
                                &entry.display_name,
                                kind,
                                Some((width as u32, height as u32)),
                            ),
                            openable: false,
                        });
                    }
                }
                Some(PreviewPayload {
                    content: PreviewPayloadContent::Placeholder {
                        glyph: PREVIEW_GLYPH_IMAGE,
                        note: "cannot preview",
                    },
                    details: file_details(path, &entry.display_name, kind, None),
                    openable: true,
                })
            }
            Err(_) => {
                if cancel.load(Ordering::Relaxed) {
                    return None;
                }
                Some(PreviewPayload {
                    content: PreviewPayloadContent::Placeholder {
                        glyph: PREVIEW_GLYPH_IMAGE,
                        note: "cannot preview",
                    },
                    details: file_details(path, &entry.display_name, kind, None),
                    openable: true,
                })
            }
        }
    } else {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        if kind == MediaKind::Audio
            && let Some(cover) = load_audio_cover_payload(path, entry, cover_cache, cover_loads)
        {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            return Some(PreviewPayload {
                content: PreviewPayloadContent::Still {
                    width: cover.width,
                    height: cover.height,
                    stride: cover.stride,
                    data: cover.data,
                },
                details: file_details(path, &entry.display_name, kind, None),
                openable: true,
            });
        }
        let is_dir = fs::metadata(path).is_ok_and(|meta| meta.is_dir());
        let (glyph, note) = if is_dir {
            (PREVIEW_GLYPH_FOLDER, "folder")
        } else {
            match kind {
                MediaKind::Video => (PREVIEW_GLYPH_VIDEO, "video"),
                MediaKind::Audio => (PREVIEW_GLYPH_AUDIO, "audio"),
                _ => (PREVIEW_GLYPH_FILE, "no preview"),
            }
        };
        Some(PreviewPayload {
            content: PreviewPayloadContent::Placeholder { glyph, note },
            details: file_details(path, &entry.display_name, kind, None),
            openable: true,
        })
    }
}

fn load_animated_preview(path: &str) -> Result<Option<(u32, u32, Vec<AnimationFrame>)>, String> {
    let metadata = fs::metadata(path).map_err(|error| error.to_string())?;
    if metadata.len() > PREVIEW_ANIMATION_MAX_BYTES {
        return Err("animated image exceeds preview size limit".to_string());
    }
    if let Some((width, height)) = still_header_dimensions(path) {
        let pixels = u64::from(width) * u64::from(height);
        if width > PREVIEW_ANIMATION_MAX_DIMENSION
            || height > PREVIEW_ANIMATION_MAX_DIMENSION
            || pixels > PREVIEW_ANIMATION_MAX_PIXELS
        {
            return Err("animated image dimensions exceed preview limit".to_string());
        }
    }
    let bytes = fs::read(path).map_err(|error| error.to_string())?;
    if bytes.len() as u64 > PREVIEW_ANIMATION_MAX_BYTES {
        return Err("animated image exceeds preview size limit".to_string());
    }
    let decoded = decode_animation(&bytes)?;
    if decoded.frames.len() <= 1 {
        return Ok(None);
    }
    let width = decoded.width;
    let height = decoded.height;
    let pixels = u64::from(width) * u64::from(height);
    if width == 0
        || height == 0
        || width > PREVIEW_ANIMATION_MAX_DIMENSION
        || height > PREVIEW_ANIMATION_MAX_DIMENSION
        || pixels > PREVIEW_ANIMATION_MAX_PIXELS
    {
        return Err("animated image dimensions exceed preview limit".to_string());
    }
    if decoded.frames.len() > PREVIEW_ANIMATION_MAX_FRAMES {
        return Err("animated image has too many frames".to_string());
    }
    let decoded_bytes = pixels
        .saturating_mul(4)
        .saturating_mul(decoded.frames.len() as u64);
    if decoded_bytes > PREVIEW_ANIMATION_MAX_DECODED_BYTES {
        return Err("animated image decode exceeds preview limit".to_string());
    }
    Ok(Some((width, height, decoded.frames)))
}

fn replace_animated_note(details: &mut [DetailRow], value: &str) {
    if let Some(row) = details
        .iter_mut()
        .find(|row| row.label == "note" && row.value == ANIMATED_FALLBACK_NOTE)
    {
        row.value = value.to_string();
    }
}

/// Detail rows for one previewed item.
pub fn file_details(
    path: &str,
    display_name: &str,
    kind: MediaKind,
    still: Option<(u32, u32)>,
) -> Vec<DetailRow> {
    let name = if display_name.is_empty() {
        crate::fs::basename(path)
    } else {
        display_name.to_string()
    };
    let mut rows = vec![DetailRow {
        label: "name".to_string(),
        value: name,
    }];
    if let Some((width, height)) = still
        && width > 0
        && height > 0
    {
        rows.push(DetailRow {
            label: "dimensions".to_string(),
            value: format!("{width} × {height}"),
        });
        let megapixels = f64::from(width) * f64::from(height) / 1_000_000.0;
        if megapixels >= 1.0 {
            rows.push(DetailRow {
                label: "megapixels".to_string(),
                value: format!("{megapixels:.1} MP"),
            });
        }
    }
    if let Ok(meta) = fs::metadata(path) {
        if meta.len() > 0 {
            rows.push(DetailRow {
                label: "size".to_string(),
                value: format_details_bytes(meta.len()),
            });
        }
        let modified_ms = meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_secs().saturating_mul(1000))
            .unwrap_or(0);
        if let Some(modified) = format_modified(modified_ms) {
            rows.push(DetailRow {
                label: "modified".to_string(),
                value: modified,
            });
        }
        let content_type = if meta.is_dir() {
            "inode/directory".to_string()
        } else {
            guess_mime(path)
        };
        rows.push(DetailRow {
            label: "type".to_string(),
            value: content_type,
        });
    }
    match kind {
        MediaKind::AnimatedImage => rows.push(DetailRow {
            label: "note".to_string(),
            value: ANIMATED_FALLBACK_NOTE.to_string(),
        }),
        MediaKind::Video | MediaKind::Audio => rows.push(DetailRow {
            label: "note".to_string(),
            value: "opens in the media app".to_string(),
        }),
        _ => {}
    }
    rows
}

/// Glyph used by the pane for one entry kind.
pub fn preview_glyph_for(entry: &DirEntry) -> &'static str {
    if entry.is_dir {
        PREVIEW_GLYPH_FOLDER
    } else {
        glyph_for(entry)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_paths::{MapEnv, Paths};

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-files-preview-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn wait_loaded(view: &mut PreviewView) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            view.poll_loading();
            if !view.is_loading() {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "preview load timed out"
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    fn paths_at(dir: &std::path::Path) -> Paths {
        Paths::resolve(
            &MapEnv::new()
                .with("HOME", dir.join("home").to_string_lossy())
                .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
                .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
                .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
                .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
                .with("XDG_RUNTIME_DIR", dir.join("runtime").to_string_lossy())
                .with("TINSHELL_DEV", "1")
                .with("TINSHELL_VAR_DIR", dir.join("var").to_string_lossy())
                .with("TINSHELL_RUN_DIR", dir.join("run").to_string_lossy())
                .with(
                    "TINSHELL_GREETER_DIR",
                    dir.join("greeter").to_string_lossy(),
                )
                .with("TINSHELL_SPLASH_DIR", dir.join("splash").to_string_lossy())
                .with(
                    "TINSHELL_CRASH_LOG",
                    dir.join("crash.log").to_string_lossy(),
                ),
        )
        .unwrap()
    }

    #[test]
    fn toggling_off_clears_the_previewed_item() {
        let mut preview = PreviewPaneState::new(false);
        preview.toggle();
        assert!(preview.enabled);
        preview.select(Some("/tmp/a.txt".into()));
        assert_eq!(preview.item.as_deref(), Some("/tmp/a.txt"));
        preview.toggle();
        assert!(!preview.enabled);
        assert_eq!(preview.item, None);
    }

    #[test]
    fn preview_store_defaults_and_width_bounds_match_shared_schema() {
        let dir = scratch("store");
        let paths = paths_at(&dir);
        let store = PreviewStore::for_paths(&paths);
        assert_eq!(store.settings(), PreviewSettings::default());
        assert_eq!(
            store.path(),
            paths.state_file("media-preview", "state.json")
        );
        let mut store = PreviewStore::for_paths(&paths);
        assert_eq!(store.settings().width, 260);
        assert_eq!(store.set_width(199).width, 260);
        assert_eq!(store.set_width(320).width, 320);
        assert_eq!(store.set_mode(PreviewMode::Full).mode, PreviewMode::Full);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn session_toggle_persists_and_divider_holds_floor_then_folds() {
        let dir = scratch("session");
        let paths = paths_at(&dir);
        let mut store = PreviewStore::for_paths(&paths);
        let mut session = PreviewSession::seeded(store.settings());
        assert!(!session.enabled);
        session.toggle(&mut store);
        assert!(session.enabled);
        assert!(store.settings().enabled);
        assert!(PreviewSession::seeded(store.settings()).enabled);

        let mut other = PreviewSession::seeded(store.settings());
        other.set_enabled(false, &mut store, false);
        assert!(!other.enabled);
        assert!(store.settings().enabled);

        let held = divider_drag(150.0, &mut session, &mut store);
        assert_eq!(
            held,
            DividerOutcome {
                width: PREVIEW_MIN_WIDTH,
                folded: false,
            }
        );
        assert!(session.enabled);
        store.set_width(300);
        let folded = divider_drag(80.0, &mut session, &mut store);
        assert_eq!(
            folded,
            DividerOutcome {
                width: PREVIEW_MIN_WIDTH,
                folded: true,
            }
        );
        assert!(!session.enabled);
        assert_eq!(store.settings().width, 300);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn preview_follows_selection_and_keeps_identity_across_same_metadata() {
        let dir = scratch("follow");
        let note_path = dir.join("note.txt");
        std::fs::write(&note_path, b"hello").unwrap();
        let note = DirEntry {
            name: "note.txt".into(),
            display_name: "note.txt".into(),
            path: note_path.to_string_lossy().into_owned(),
            kind: crate::fs::EntryKind::File,
            is_dir: false,
            is_symlink: false,
            is_executable: false,
            hidden: false,
            size: 5,
            modified_ms: 1000,
        };
        let mut view = PreviewView::new();
        let settings = PreviewSettings {
            enabled: true,
            mode: PreviewMode::Pane,
            width: 260,
        };
        view.sync_layout(PreviewSession { enabled: true }, settings);
        view.follow(Some(&note));
        assert!(matches!(view.content, PreviewContent::Loading { .. }));
        wait_loaded(&mut view);
        assert!(matches!(
            view.content,
            PreviewContent::Placeholder {
                glyph: PREVIEW_GLYPH_FILE,
                note: "no preview"
            }
        ));
        let identity = view.identity.clone();
        view.follow(Some(&note));
        assert_eq!(view.identity, identity);
        assert!(view.details.iter().any(|row| row.label == "size"));
        view.sync_layout(
            PreviewSession { enabled: false },
            PreviewSettings {
                enabled: false,
                ..settings
            },
        );
        assert!(matches!(view.content, PreviewContent::Empty));
        assert!(view.current.is_none());
        assert_eq!(view.open_target(&note.path), None);
        view.sync_layout(
            PreviewSession { enabled: true },
            PreviewSettings {
                enabled: true,
                mode: PreviewMode::Full,
                width: 260,
            },
        );
        assert!(view.is_full());
        view.follow(Some(&note));
        wait_loaded(&mut view);
        assert!(view.open_target(&note.path).is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn details_cover_still_media_and_unknown_kinds() {
        let dir = scratch("details");
        let image_path = dir.join("shot.png");
        let bytes = tinshell_ui::HeadlessSurface::render_png(
            tinshell_ui::RenderTarget::new(2.0, 2.0, 1.0),
            |canvas| {
                canvas.fill_rect(
                    tinshell_draw::Rect::new(0.0, 0.0, 2.0, 2.0),
                    tinshell_draw::Paint::new(1.0, 0.0, 0.0, 1.0),
                );
            },
        )
        .unwrap();
        std::fs::write(&image_path, bytes).unwrap();
        let entry = DirEntry {
            name: "shot.png".into(),
            display_name: "shot.png".into(),
            path: image_path.to_string_lossy().into_owned(),
            kind: crate::fs::EntryKind::File,
            is_dir: false,
            is_symlink: false,
            is_executable: false,
            hidden: false,
            size: 10,
            modified_ms: 1000,
        };
        let mut view = PreviewView::new();
        view.sync_layout(
            PreviewSession { enabled: true },
            PreviewSettings {
                enabled: true,
                mode: PreviewMode::Pane,
                width: 260,
            },
        );
        view.follow(Some(&entry));
        assert!(matches!(view.content, PreviewContent::Loading { .. }));
        wait_loaded(&mut view);
        assert!(!view.is_loading());
        assert_eq!(view.next_deadline_ms(), None);
        match &view.content {
            PreviewContent::Still { width, height, .. } => {
                assert_eq!((*width, *height), (2, 2));
            }
            other => panic!("expected decoded still, got {other:?}"),
        }
        assert_eq!(view.details[0].label, "name");
        assert_eq!(view.details[0].value, "shot.png");
        assert_eq!(
            view.details
                .iter()
                .map(|row| row.label.as_str())
                .collect::<Vec<_>>(),
            vec!["name", "dimensions", "size", "modified", "type"]
        );
        assert!(
            view.details
                .iter()
                .any(|row| row.label == "dimensions" && row.value == "2 × 2")
        );
        assert!(
            view.details
                .iter()
                .any(|row| row.label == "type" && row.value == "image/png")
        );
        assert!(!view.openable, "decoded stills hide the open action");
        let plain = DirEntry {
            name: "note.txt".into(),
            display_name: "note.txt".into(),
            path: dir.join("note.txt").to_string_lossy().into_owned(),
            kind: crate::fs::EntryKind::File,
            is_dir: false,
            is_symlink: false,
            is_executable: false,
            hidden: false,
            size: 5,
            modified_ms: 1000,
        };
        std::fs::write(&plain.path, b"hello").unwrap();
        view.follow(Some(&plain));
        assert!(matches!(view.content, PreviewContent::Loading { .. }));
        wait_loaded(&mut view);
        assert!(view.openable, "plain files keep the open action");
        let video = file_details("/tmp/clip.mp4", "clip.mp4", MediaKind::Video, None);
        assert_eq!(video[0].label, "name");
        assert_eq!(video[0].value, "clip.mp4");
        assert!(
            video
                .iter()
                .any(|row| row.label == "note" && row.value == "opens in the media app")
        );
        assert_eq!(
            video.last().unwrap().label,
            "note",
            "note stays after existing rows"
        );
        let animated = file_details("/tmp/loop.gif", "loop.gif", MediaKind::AnimatedImage, None);
        assert_eq!(animated[0].label, "name");
        assert_eq!(animated[0].value, "loop.gif");
        assert!(
            animated
                .iter()
                .any(|row| row.label == "note" && row.value == "animated — first frame shown")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn still_preview_reuses_decoded_surface_and_evicts_previous_selection() {
        let dir = scratch("cache");
        let sample_png = |width: f64, height: f64| {
            tinshell_ui::HeadlessSurface::render_png(
                tinshell_ui::RenderTarget::new(width, height, 1.0),
                |canvas| {
                    canvas.fill_rect(
                        tinshell_draw::Rect::new(0.0, 0.0, width, height),
                        tinshell_draw::Paint::new(0.3, 0.6, 0.9, 1.0),
                    );
                },
            )
            .unwrap()
        };
        let entry_for = |name: &str, bytes: &[u8], modified_ms: u64| {
            let path = dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            DirEntry {
                name: name.into(),
                display_name: name.into(),
                path: path.to_string_lossy().into_owned(),
                kind: crate::fs::EntryKind::File,
                is_dir: false,
                is_symlink: false,
                is_executable: false,
                hidden: false,
                size: bytes.len() as u64,
                modified_ms,
            }
        };
        let first_entry = entry_for("first.png", &sample_png(3.0, 2.0), 1000);
        let second_entry = entry_for("second.png", &sample_png(5.0, 4.0), 1000);
        let mut view = PreviewView::new();
        view.sync_layout(
            PreviewSession { enabled: true },
            PreviewSettings {
                enabled: true,
                mode: PreviewMode::Pane,
                width: 260,
            },
        );
        view.follow(Some(&first_entry));
        wait_loaded(&mut view);
        let first_surface = match &view.content {
            PreviewContent::Still {
                surface,
                width,
                height,
            } => {
                assert_eq!((*width, *height), (3, 2));
                surface.clone()
            }
            other => panic!("expected decoded still, got {other:?}"),
        };
        let first_weak = Rc::downgrade(&first_surface);
        view.follow(Some(&first_entry));
        match &view.content {
            PreviewContent::Still { surface, .. } => {
                assert!(
                    Rc::ptr_eq(surface, &first_surface),
                    "same identity keeps the decoded surface"
                );
            }
            other => panic!("expected decoded still, got {other:?}"),
        }
        drop(first_surface);
        view.follow(Some(&second_entry));
        wait_loaded(&mut view);
        let second_weak = match &view.content {
            PreviewContent::Still {
                surface,
                width,
                height,
            } => {
                assert_eq!((*width, *height), (5, 4));
                assert!(
                    first_weak.upgrade().is_none(),
                    "selection change releases the old surface"
                );
                Rc::downgrade(surface)
            }
            other => panic!("expected decoded still, got {other:?}"),
        };
        view.clear();
        assert!(second_weak.upgrade().is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn loading_placeholder_animates_and_stale_results_are_ignored() {
        let dir = scratch("loading");
        let sample_png = |width: f64, height: f64| {
            tinshell_ui::HeadlessSurface::render_png(
                tinshell_ui::RenderTarget::new(width, height, 1.0),
                |canvas| {
                    canvas.fill_rect(
                        tinshell_draw::Rect::new(0.0, 0.0, width, height),
                        tinshell_draw::Paint::new(0.3, 0.6, 0.9, 1.0),
                    );
                },
            )
            .unwrap()
        };
        let entry_for = |name: &str, bytes: &[u8]| {
            let path = dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            DirEntry {
                name: name.into(),
                display_name: name.into(),
                path: path.to_string_lossy().into_owned(),
                kind: crate::fs::EntryKind::File,
                is_dir: false,
                is_symlink: false,
                is_executable: false,
                hidden: false,
                size: bytes.len() as u64,
                modified_ms: 1000,
            }
        };
        let first = entry_for("first.png", &sample_png(2.0, 2.0));
        let second = entry_for("second.png", &sample_png(4.0, 3.0));
        let mut view = PreviewView::new();
        let settings = PreviewSettings {
            enabled: true,
            mode: PreviewMode::Pane,
            width: 260,
        };
        view.sync_layout(PreviewSession { enabled: true }, settings);
        view.follow(Some(&first));
        assert!(matches!(view.content, PreviewContent::Loading { frame: 0 }));
        assert_eq!(view.next_deadline_ms(), Some(0));
        assert_eq!(tinshell_ui::loading::glow_dot_index(0), 0);
        assert!(view.tick_loading(0));
        assert!(matches!(view.content, PreviewContent::Loading { frame: 1 }));
        assert_eq!(view.next_deadline_ms(), Some(140));
        assert_eq!(tinshell_ui::loading::glow_dot_index(1), 1);
        assert!(!view.tick_loading(100));
        assert!(view.tick_loading(140));
        assert!(matches!(view.content, PreviewContent::Loading { frame: 2 }));
        assert_eq!(view.next_deadline_ms(), Some(280));
        assert_eq!(tinshell_ui::loading::glow_dot_index(2), 2);
        assert!(view.tick_loading(280));
        assert!(matches!(view.content, PreviewContent::Loading { frame: 3 }));
        assert_eq!(view.next_deadline_ms(), Some(420));
        assert_eq!(tinshell_ui::loading::glow_dot_index(3), 1);
        assert!(view.tick_loading(420));
        assert!(matches!(view.content, PreviewContent::Loading { frame: 0 }));
        assert_eq!(view.next_deadline_ms(), Some(560));
        assert_eq!(tinshell_ui::loading::glow_dot_index(0), 0);
        assert_eq!(
            [0u8, 1, 2, 3, 4, 5].map(tinshell_ui::loading::glow_dot_index),
            [0, 1, 2, 1, 0, 1],
            "glow ping-pongs left-middle-right-middle-left-middle"
        );

        let stale_generation = view.generation;
        let stale_identity = view.identity.clone();
        view.follow(Some(&second));
        assert!(matches!(view.content, PreviewContent::Loading { frame: 0 }));
        assert_ne!(view.generation, stale_generation);
        let stale = PreviewPayload {
            content: PreviewPayloadContent::Placeholder {
                glyph: PREVIEW_GLYPH_FILE,
                note: "stale",
            },
            details: Vec::new(),
            openable: true,
        };
        assert!(!view.apply_loaded_message(stale_generation, &stale_identity, stale));
        assert!(matches!(view.content, PreviewContent::Loading { frame: 0 }));
        wait_loaded(&mut view);
        match &view.content {
            PreviewContent::Still { width, height, .. } => {
                assert_eq!((*width, *height), (4, 3));
            }
            other => panic!("expected second still, got {other:?}"),
        }

        view.follow(Some(&first));
        assert!(view.is_loading());
        view.sync_layout(
            PreviewSession { enabled: false },
            PreviewSettings {
                enabled: false,
                ..settings
            },
        );
        assert!(matches!(view.content, PreviewContent::Empty));
        assert!(!view.is_loading());
        assert!(view.next_deadline_ms().is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    fn two_frame_gif() -> Vec<u8> {
        let mut gif = Vec::new();
        gif.extend_from_slice(b"GIF89a");
        gif.extend_from_slice(&2u16.to_le_bytes());
        gif.extend_from_slice(&1u16.to_le_bytes());
        gif.push(0x80);
        gif.push(0);
        gif.push(0);
        gif.extend_from_slice(&[255, 0, 0, 0, 0, 255]);
        gif.extend_from_slice(&[0x21, 0xf9, 0x04, 0x00, 10, 0, 0, 0]);
        gif.extend_from_slice(&[0x2c, 0, 0, 0, 0, 2, 0, 1, 0, 0]);
        gif.push(2);
        let data1 = gif_lzw_stream(&[0, 0], 2);
        gif.push(data1.len() as u8);
        gif.extend_from_slice(&data1);
        gif.push(0);
        gif.extend_from_slice(&[0x21, 0xf9, 0x04, 0x00, 20, 0, 0, 0]);
        gif.extend_from_slice(&[0x2c, 0, 0, 0, 0, 2, 0, 1, 0, 0]);
        gif.push(2);
        let data2 = gif_lzw_stream(&[1, 1], 2);
        gif.push(data2.len() as u8);
        gif.extend_from_slice(&data2);
        gif.push(0);
        gif.push(0x3b);
        gif
    }

    fn gif_lzw_stream(indices: &[u8], min_code_size: u8) -> Vec<u8> {
        let clear = 1u16 << min_code_size;
        let end = clear + 1;
        let code_size = min_code_size + 1;
        let mut bits = Vec::new();
        let emit = |code: u16, bits: &mut Vec<u8>| {
            for bit in 0..code_size {
                bits.push(((code >> bit) & 1) as u8);
            }
        };
        for index in indices {
            emit(clear, &mut bits);
            emit(u16::from(*index), &mut bits);
        }
        emit(clear, &mut bits);
        emit(end, &mut bits);
        let mut out = Vec::new();
        for chunk in bits.chunks(8) {
            let mut byte = 0u8;
            for (bit, value) in chunk.iter().enumerate() {
                byte |= value << bit;
            }
            out.push(byte);
        }
        out
    }

    fn gif_entry(path: &Path, bytes: &[u8]) -> DirEntry {
        DirEntry {
            name: path.file_name().unwrap().to_string_lossy().into_owned(),
            display_name: path.file_name().unwrap().to_string_lossy().into_owned(),
            path: path.to_string_lossy().into_owned(),
            kind: crate::fs::EntryKind::File,
            is_dir: false,
            is_symlink: false,
            is_executable: false,
            hidden: false,
            size: bytes.len() as u64,
            modified_ms: 1000,
        }
    }

    fn animated_preview_view() -> PreviewView {
        let mut view = PreviewView::new();
        view.sync_layout(
            PreviewSession { enabled: true },
            PreviewSettings {
                enabled: true,
                mode: PreviewMode::Pane,
                width: 260,
            },
        );
        view
    }

    #[test]
    fn animated_gif_preview_advances_on_deadlines_and_pauses_when_hidden() {
        let dir = scratch("animated-gif");
        let bytes = two_frame_gif();
        let path = dir.join("loop.gif");
        std::fs::write(&path, &bytes).unwrap();
        let entry = gif_entry(&path, &bytes);
        let mut view = animated_preview_view();
        view.follow(Some(&entry));
        wait_loaded(&mut view);
        assert!(!view.is_loading());
        assert!(view.is_animated());
        assert!(
            view.details
                .iter()
                .all(|row| row.value != "animated — first frame shown"),
            "live animation drops the first-frame note"
        );
        assert!(
            view.details
                .iter()
                .any(|row| row.label == "note" && row.value == "animated")
        );
        {
            let PreviewContent::Animated {
                player,
                width,
                height,
            } = &view.content
            else {
                panic!("expected animated preview");
            };
            assert_eq!((*width, *height), (2, 1));
            assert_eq!(player.current_index(), 0);
            assert_eq!(player.current().pixel(0, 0), [255, 0, 0, 255]);
        }
        assert_eq!(view.next_deadline_ms(), Some(0));
        assert!(!view.tick_animation(50, true));
        assert_eq!(view.next_deadline_ms(), Some(150));
        assert!(!view.tick_animation(100, true));
        assert_eq!(view.next_deadline_ms(), Some(150));
        assert!(view.tick_animation(150, true));
        {
            let PreviewContent::Animated { player, .. } = &view.content else {
                panic!("expected animated preview");
            };
            assert_eq!(player.current_index(), 1);
            assert_eq!(player.current().pixel(1, 0), [0, 0, 255, 255]);
        }
        assert_eq!(view.next_deadline_ms(), Some(350));

        assert_eq!(view.next_deadline_ms_for(false), None);
        assert!(!view.tick_animation(350, false));
        assert_eq!(view.next_deadline_ms_for(false), None);
        {
            let PreviewContent::Animated { player, .. } = &view.content else {
                panic!("expected animated preview");
            };
            assert_eq!(player.current_index(), 1, "hidden preview pauses frames");
        }
        assert_eq!(view.next_deadline_ms_for(true), Some(0));
        assert!(!view.tick_animation(500, true));
        assert_eq!(view.next_deadline_ms_for(true), Some(700));
        assert!(view.tick_animation(700, true));
        {
            let PreviewContent::Animated { player, .. } = &view.content else {
                panic!("expected animated preview");
            };
            assert_eq!(player.current_index(), 0);
        }
        assert_eq!(view.next_deadline_ms_for(true), Some(800));

        view.clear();
        assert!(!view.is_animated());
        assert!(matches!(view.content, PreviewContent::Empty));
        assert_eq!(view.next_deadline_ms(), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn corrupt_and_oversized_gif_previews_fall_back_to_placeholder_note() {
        let dir = scratch("animated-fallback");
        let mut view = animated_preview_view();

        let corrupt_path = dir.join("broken.gif");
        let corrupt = b"GIF89a\x02\x00\x01\x00\x80\x00\x00broken";
        std::fs::write(&corrupt_path, corrupt).unwrap();
        view.follow(Some(&gif_entry(&corrupt_path, corrupt)));
        wait_loaded(&mut view);
        assert!(matches!(
            view.content,
            PreviewContent::Placeholder {
                glyph: PREVIEW_GLYPH_IMAGE,
                note: "cannot preview"
            }
        ));
        assert!(!view.is_animated());
        assert_eq!(view.next_deadline_ms(), None);
        assert!(
            view.details
                .iter()
                .any(|row| row.label == "note" && row.value == "animated — first frame shown")
        );

        let huge_dimensions = {
            let mut gif = Vec::new();
            gif.extend_from_slice(b"GIF89a");
            gif.extend_from_slice(&5000u16.to_le_bytes());
            gif.extend_from_slice(&10u16.to_le_bytes());
            gif.push(0x80);
            gif.extend_from_slice(&[0, 0, 0]);
            gif
        };
        let huge_path = dir.join("huge.gif");
        std::fs::write(&huge_path, &huge_dimensions).unwrap();
        view.follow(Some(&gif_entry(&huge_path, &huge_dimensions)));
        wait_loaded(&mut view);
        assert!(matches!(
            view.content,
            PreviewContent::Placeholder {
                glyph: PREVIEW_GLYPH_IMAGE,
                note: "cannot preview"
            }
        ));
        assert!(!view.is_animated());
        assert_eq!(view.next_deadline_ms(), None);

        let huge_file_path = dir.join("huge-file.gif");
        {
            use std::io::Write;
            let mut file = std::fs::File::create(&huge_file_path).unwrap();
            file.write_all(&huge_dimensions).unwrap();
            file.set_len(PREVIEW_ANIMATION_MAX_BYTES + 1).unwrap();
        }
        let huge_entry = gif_entry(&huge_file_path, &huge_dimensions);
        view.follow(Some(&huge_entry));
        wait_loaded(&mut view);
        assert!(matches!(
            view.content,
            PreviewContent::Placeholder {
                glyph: PREVIEW_GLYPH_IMAGE,
                note: "cannot preview"
            }
        ));
        assert!(!view.is_animated());
        assert_eq!(view.next_deadline_ms(), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn header_dimensions_cache_reuses_and_invalidates_by_identity() {
        let dir = scratch("header-cache");
        let png = |width: f64, height: f64| {
            tinshell_ui::HeadlessSurface::render_png(
                tinshell_ui::RenderTarget::new(width, height, 1.0),
                |canvas| {
                    canvas.fill_rect(
                        tinshell_draw::Rect::new(0.0, 0.0, width, height),
                        tinshell_draw::Paint::new(0.2, 0.4, 0.6, 1.0),
                    );
                },
            )
            .unwrap()
        };
        let first_path = dir.join("first.png");
        let second_path = dir.join("second.png");
        let first_bytes = png(3.0, 2.0);
        let second_bytes = png(5.0, 4.0);
        std::fs::write(&first_path, &first_bytes).unwrap();
        std::fs::write(&second_path, &second_bytes).unwrap();
        let entry_for = |path: &Path, bytes: &[u8], modified_ms: u64| DirEntry {
            name: path.file_name().unwrap().to_string_lossy().into_owned(),
            display_name: path.file_name().unwrap().to_string_lossy().into_owned(),
            path: path.to_string_lossy().into_owned(),
            kind: crate::fs::EntryKind::File,
            is_dir: false,
            is_symlink: false,
            is_executable: false,
            hidden: false,
            size: bytes.len() as u64,
            modified_ms,
        };
        let first = entry_for(&first_path, &first_bytes, 1000);
        let second = entry_for(&second_path, &second_bytes, 1000);
        let mut view = animated_preview_view();
        view.follow(Some(&first));
        wait_loaded(&mut view);
        assert_eq!(view.header_reads, 1);
        assert!(
            view.details
                .iter()
                .any(|row| row.label == "dimensions" && row.value == "3 × 2")
        );
        view.follow(Some(&second));
        wait_loaded(&mut view);
        assert_eq!(view.header_reads, 2);
        view.follow(Some(&first));
        wait_loaded(&mut view);
        assert_eq!(
            view.header_reads, 2,
            "same path, size and modified reuses header"
        );
        assert!(
            view.details
                .iter()
                .any(|row| row.label == "dimensions" && row.value == "3 × 2")
        );
        let changed = entry_for(&first_path, &first_bytes, 1001);
        view.follow(Some(&changed));
        wait_loaded(&mut view);
        assert_eq!(
            view.header_reads, 3,
            "changed modified time invalidates header"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn jpeg_header_skips_large_app_segments_without_buffering_them() {
        let dir = scratch("jpeg-header");
        let path = dir.join("large.jpg");
        let mut bytes = vec![0xff, 0xd8];
        for _ in 0..5 {
            bytes.extend_from_slice(&[0xff, 0xe1, 0xff, 0xff]);
            bytes.resize(bytes.len() + 65_533, 0);
        }
        bytes.extend_from_slice(&[
            0xff, 0xc0, 0x00, 0x11, 0x08, 0x00, 0x20, 0x00, 0x30, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ]);
        std::fs::write(&path, &bytes).unwrap();
        assert!(bytes.len() > 288 * 1024);
        assert_eq!(
            still_header_dimensions(path.to_string_lossy().as_ref()),
            Some((48, 32))
        );
        let _ = std::fs::remove_dir_all(dir);
    }
    fn syncsafe_bytes(mut value: usize) -> [u8; 4] {
        let mut out = [0u8; 4];
        for index in (0..4).rev() {
            out[index] = (value & 0x7f) as u8;
            value >>= 7;
        }
        out
    }

    fn id3_cover_fixture(png: &[u8]) -> Vec<u8> {
        let mut frame = Vec::new();
        frame.extend_from_slice(b"APIC");
        frame.extend_from_slice(&syncsafe_bytes(png.len() + 13));
        frame.extend_from_slice(&[0, 0]);
        frame.push(0);
        frame.extend_from_slice(b"image/png\0");
        frame.push(3);
        frame.push(0);
        frame.extend_from_slice(png);
        let mut data = b"ID3\x04\x00\x00".to_vec();
        data.extend_from_slice(&syncsafe_bytes(frame.len()));
        data.extend_from_slice(&frame);
        data.extend_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
        data
    }

    #[test]
    fn audio_preview_shows_shared_cover_art_and_caches_by_identity() {
        let dir = scratch("audio-cover");
        let png = tinshell_ui::HeadlessSurface::render_png(
            tinshell_ui::RenderTarget::new(6.0, 4.0, 1.0),
            |canvas| {
                canvas.fill_rect(
                    tinshell_ui::Rect::new(0.0, 0.0, 6.0, 4.0),
                    tinshell_ui::Paint::new(0.8, 0.2, 0.1, 1.0),
                );
            },
        )
        .unwrap();
        let audio_bytes = id3_cover_fixture(&png);
        let audio_path = dir.join("track.mp3");
        std::fs::write(&audio_path, &audio_bytes).unwrap();
        let image_path = dir.join("plain.png");
        std::fs::write(&image_path, &png).unwrap();
        let entry = |name: &str, path: &std::path::Path, size: u64, modified_ms: u64| DirEntry {
            name: name.to_string(),
            display_name: name.to_string(),
            path: path.to_string_lossy().into_owned(),
            kind: crate::fs::EntryKind::File,
            is_dir: false,
            is_symlink: false,
            is_executable: false,
            hidden: false,
            size,
            modified_ms,
        };
        let audio = entry("track.mp3", &audio_path, audio_bytes.len() as u64, 1000);
        let image = entry("plain.png", &image_path, png.len() as u64, 1000);
        let mut view = PreviewView::new();
        view.sync_layout(
            PreviewSession { enabled: true },
            PreviewSettings {
                enabled: true,
                mode: PreviewMode::Pane,
                width: 260,
            },
        );
        view.follow(Some(&audio));
        wait_loaded(&mut view);
        match &view.content {
            PreviewContent::Still {
                width,
                height,
                surface,
            } => {
                assert_eq!((*width, *height), (6, 4));
                assert_eq!((surface.width(), surface.height()), (6, 4));
            }
            other => panic!("expected cover art still, got {other:?}"),
        }
        assert!(
            view.openable,
            "audio cover still still opens in the media app"
        );
        assert!(
            view.details
                .iter()
                .any(|row| row.label == "note" && row.value == "opens in the media app")
        );
        assert_eq!(view.cover_loads.load(Ordering::Relaxed), 1);
        view.follow(Some(&image));
        wait_loaded(&mut view);
        view.follow(Some(&audio));
        wait_loaded(&mut view);
        assert!(matches!(
            view.content,
            PreviewContent::Still {
                width: 6,
                height: 4,
                ..
            }
        ));
        assert_eq!(
            view.cover_loads.load(Ordering::Relaxed),
            1,
            "cover art cache keyed by path/size/mtime avoids re-extraction"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
