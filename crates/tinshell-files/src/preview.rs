//! Preview pane state, shared preview preference and selection-following
//! preview content.

use std::fs;
use std::io::Read;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread;

use cairo::{Format, ImageSurface};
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
    generation: u64,
    loading: Option<PreviewLoadJob>,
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
            generation: 0,
            loading: None,
        }
    }

    fn cancel_loading(&mut self) {
        if let Some(job) = self.loading.take() {
            job.cancel.store(true, Ordering::Relaxed);
        }
        self.loading_frame_ms = None;
    }

    fn start_loading(&mut self, entry: &DirEntry) {
        let generation = self.generation;
        let identity = self.identity.clone();
        let (sender, receiver) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let entry = entry.clone();
        let worker_identity = identity.clone();
        let spawned = thread::Builder::new()
            .name("tinshell-files-preview".to_string())
            .spawn(move || {
                if let Some(payload) = load_preview_payload(&entry, &worker_cancel)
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

    /// Next loading animation frame deadline for the host loop.
    pub fn next_deadline_ms(&self) -> Option<u64> {
        if self.is_loading() {
            self.loading_frame_ms
        } else {
            None
        }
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
            let dimensions = still_header_dimensions(&entry.path);
            self.details = file_details(&entry.path, &entry.display_name, kind, dimensions);
        }
        self.content = PreviewContent::Loading { frame: 0 };
        self.start_loading(entry);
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
        let mut all = Vec::with_capacity(64 * 1024);
        all.extend_from_slice(bytes);
        let mut extra = vec![0u8; 256 * 1024];
        let count = file.read(&mut extra).ok()?;
        all.extend_from_slice(&extra[..count]);
        return jpeg_header_dimensions(&all);
    }
    None
}

fn jpeg_header_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut index = 2usize;
    while index + 4 <= bytes.len() {
        if bytes[index] != 0xff {
            index += 1;
            continue;
        }
        let mut marker_index = index + 1;
        while marker_index < bytes.len() && bytes[marker_index] == 0xff {
            marker_index += 1;
        }
        if marker_index >= bytes.len() {
            break;
        }
        let marker = bytes[marker_index];
        index = marker_index + 1;
        match marker {
            0xd8 | 0x01 | 0xd0..=0xd7 => continue,
            0xd9 | 0xda => break,
            _ => {}
        }
        if index + 2 > bytes.len() {
            break;
        }
        let segment_length = usize::from(u16::from_be_bytes([bytes[index], bytes[index + 1]]));
        if segment_length < 2 || index + segment_length > bytes.len() {
            break;
        }
        if matches!(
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
        ) && segment_length >= 7
        {
            let height = u32::from(u16::from_be_bytes([bytes[index + 3], bytes[index + 4]]));
            let width = u32::from(u16::from_be_bytes([bytes[index + 5], bytes[index + 6]]));
            if width > 0 && height > 0 {
                return Some((width, height));
            }
        }
        index += segment_length;
    }
    None
}

fn load_preview_payload(entry: &DirEntry, cancel: &AtomicBool) -> Option<PreviewPayload> {
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    let path = entry.path.as_str();
    let kind = media_kind(path);
    if is_still_image(path) {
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
            value: "animated — first frame shown".to_string(),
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
}
