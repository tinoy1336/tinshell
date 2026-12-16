//! Preview pane state, shared preview preference and selection-following
//! preview content.

use std::fs;
use std::io::Cursor;
use std::path::Path;

use serde_json::Value;
use tinshell_paths::Paths;
use tinshell_state::{StateKey, StateStore};
use tinshell_ui::load_still;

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
pub const PREVIEW_STATE_APP: &str = "media-preview";
/// Minimum pane width and the floor a drag is held to.
pub const PREVIEW_MIN_WIDTH: f64 = 200.0;
/// Drag threshold below which the pane folds shut.
pub const PREVIEW_SNAP_SHUT_WIDTH: f64 = PREVIEW_MIN_WIDTH / 2.0;
/// Default side-slot width.
pub const DEFAULT_PREVIEW_WIDTH: f64 = 260.0;

/// Pane shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewMode {
    Pane,
    Full,
}

impl PreviewMode {
    pub fn as_str(self) -> &'static str {
        match self {
            PreviewMode::Pane => "pane",
            PreviewMode::Full => "full",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "pane" => Some(PreviewMode::Pane),
            "full" => Some(PreviewMode::Full),
            _ => None,
        }
    }
}

/// Effective shared preview preference.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreviewSettings {
    pub enabled: bool,
    pub mode: PreviewMode,
    pub width: f64,
}

impl Default for PreviewSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: PreviewMode::Pane,
            width: DEFAULT_PREVIEW_WIDTH,
        }
    }
}

/// Store wrapper for the shared `media-preview` preference file.
pub struct PreviewStore {
    store: StateStore,
}

impl PreviewStore {
    pub fn for_paths(paths: &Paths) -> Self {
        let keys = vec![
            StateKey::new("enabled", Value::is_boolean),
            StateKey::new("mode", |value| {
                value.as_str().and_then(PreviewMode::parse).is_some()
            }),
            StateKey::new("width", |value| {
                value
                    .as_i64()
                    .is_some_and(|width| width >= PREVIEW_MIN_WIDTH as i64)
            }),
        ];
        Self {
            store: StateStore::for_app(paths, PREVIEW_STATE_APP, "state.json", 1, keys),
        }
    }

    pub fn path(&self) -> &Path {
        self.store.path()
    }

    pub fn settings(&self) -> PreviewSettings {
        let enabled = self
            .store
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mode = self
            .store
            .get("mode")
            .and_then(Value::as_str)
            .and_then(PreviewMode::parse)
            .unwrap_or(PreviewMode::Pane);
        let width = self
            .store
            .get("width")
            .and_then(Value::as_i64)
            .filter(|width| *width >= PREVIEW_MIN_WIDTH as i64)
            .map(|width| width as f64)
            .unwrap_or(DEFAULT_PREVIEW_WIDTH);
        PreviewSettings {
            enabled,
            mode,
            width,
        }
    }

    pub fn set_enabled(&mut self, enabled: bool) -> PreviewSettings {
        self.store.set("enabled", Value::Bool(enabled));
        self.settings()
    }

    pub fn set_mode(&mut self, mode: PreviewMode) -> PreviewSettings {
        self.store
            .set("mode", Value::String(mode.as_str().to_string()));
        self.settings()
    }

    pub fn set_width(&mut self, width: f64) -> PreviewSettings {
        if width.is_finite() && width >= PREVIEW_MIN_WIDTH && width.fract() == 0.0 {
            self.store.set("width", Value::from(width as i64));
        }
        self.settings()
    }

    pub fn reload(&mut self) {
        self.store.reload();
    }
}

/// One browser window's preview switch, seeded from the stored value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviewSession {
    pub enabled: bool,
}

impl Default for PreviewSession {
    fn default() -> Self {
        Self::new()
    }
}

impl PreviewSession {
    pub fn new() -> Self {
        Self { enabled: false }
    }

    pub fn seeded(settings: PreviewSettings) -> Self {
        Self {
            enabled: settings.enabled,
        }
    }

    pub fn toggle(&mut self, store: &mut PreviewStore) {
        self.enabled = !self.enabled;
        store.set_enabled(self.enabled);
    }

    pub fn set_enabled(&mut self, enabled: bool, store: &mut PreviewStore, remember: bool) {
        if self.enabled == enabled {
            return;
        }
        self.enabled = enabled;
        if remember {
            store.set_enabled(enabled);
        }
    }
}

/// Result of one divider drag step.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DividerOutcome {
    pub width: f64,
    pub folded: bool,
}

/// Hold a drag at the pane floor; fold only below half the floor.
pub fn divider_drag(
    asked_width: f64,
    session: &mut PreviewSession,
    store: &mut PreviewStore,
) -> DividerOutcome {
    if asked_width < PREVIEW_SNAP_SHUT_WIDTH {
        session.set_enabled(false, store, false);
        return DividerOutcome {
            width: PREVIEW_MIN_WIDTH,
            folded: true,
        };
    }
    if asked_width < PREVIEW_MIN_WIDTH {
        return DividerOutcome {
            width: PREVIEW_MIN_WIDTH,
            folded: false,
        };
    }
    let width = asked_width.round();
    store.set_width(width);
    DividerOutcome {
        width,
        folded: false,
    }
}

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
    Still {
        png: Vec<u8>,
        width: u32,
        height: u32,
    },
    Placeholder {
        glyph: &'static str,
        note: &'static str,
    },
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
    pub openable: bool,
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
            openable: false,
        }
    }

    /// Apply this window's switch and the shared mode and width.
    pub fn sync_layout(&mut self, session: PreviewSession, settings: PreviewSettings) {
        self.enabled = session.enabled;
        self.mode = settings.mode;
        self.width = settings.width;
        self.full = self.enabled && settings.mode == PreviewMode::Full;
        if !self.enabled {
            self.clear();
        }
    }

    /// Release the decoded still and detail rows.
    pub fn clear(&mut self) {
        self.current = None;
        self.identity.clear();
        self.content = PreviewContent::Empty;
        self.details.clear();
        self.openable = false;
    }

    /// Follow the selected entry. A selection-preserving reload with the same
    /// path, size and modification time keeps the decoded item.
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
        self.identity = next;
        self.current = Some(entry.clone());
        self.details.clear();
        self.openable = true;
        let kind = media_kind(&entry.path);
        if is_still_image(&entry.path) {
            match load_still(Path::new(&entry.path)) {
                Ok(surface) => {
                    let width = surface.width().max(0) as u32;
                    let height = surface.height().max(0) as u32;
                    let mut png = Vec::new();
                    let encoded = surface.write_to_png(&mut Cursor::new(&mut png)).is_ok();
                    if !encoded {
                        self.content = PreviewContent::Placeholder {
                            glyph: PREVIEW_GLYPH_IMAGE,
                            note: "cannot preview",
                        };
                        self.details = file_details(&entry.path, kind, None);
                        return;
                    }
                    self.content = PreviewContent::Still { png, width, height };
                    self.details = file_details(&entry.path, kind, Some((width, height)));
                    return;
                }
                Err(_) => {
                    self.content = PreviewContent::Placeholder {
                        glyph: PREVIEW_GLYPH_IMAGE,
                        note: "cannot preview",
                    };
                    self.details = file_details(&entry.path, kind, None);
                    return;
                }
            }
        }
        let is_dir = fs::metadata(&entry.path).is_ok_and(|meta| meta.is_dir());
        let (glyph, note) = if is_dir {
            (PREVIEW_GLYPH_FOLDER, "folder")
        } else {
            match kind {
                MediaKind::Video => (PREVIEW_GLYPH_VIDEO, "video"),
                MediaKind::Audio => (PREVIEW_GLYPH_AUDIO, "audio"),
                _ => (PREVIEW_GLYPH_FILE, "no preview"),
            }
        };
        self.content = PreviewContent::Placeholder { glyph, note };
        self.details = file_details(&entry.path, kind, None);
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

/// Detail rows for one previewed item.
pub fn file_details(path: &str, kind: MediaKind, still: Option<(u32, u32)>) -> Vec<DetailRow> {
    let mut rows = Vec::new();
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
    use tinshell_paths::MapEnv;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-files-preview-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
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
        assert_eq!(store.set_width(199.0).width, DEFAULT_PREVIEW_WIDTH);
        assert_eq!(store.set_width(300.5).width, DEFAULT_PREVIEW_WIDTH);
        assert_eq!(store.set_width(320.0).width, 320.0);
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
        store.set_width(300.0);
        let folded = divider_drag(80.0, &mut session, &mut store);
        assert_eq!(
            folded,
            DividerOutcome {
                width: PREVIEW_MIN_WIDTH,
                folded: true,
            }
        );
        assert!(!session.enabled);
        assert_eq!(store.settings().width, 300.0);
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
            width: 260.0,
        };
        view.sync_layout(PreviewSession { enabled: true }, settings);
        view.follow(Some(&note));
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
                width: 260.0,
            },
        );
        assert!(view.is_full());
        view.follow(Some(&note));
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
                width: 260.0,
            },
        );
        view.follow(Some(&entry));
        match &view.content {
            PreviewContent::Still { width, height, .. } => {
                assert_eq!((*width, *height), (2, 2));
            }
            other => panic!("expected decoded still, got {other:?}"),
        }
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
        let video = file_details("/tmp/clip.mp4", MediaKind::Video, None);
        assert!(
            video
                .iter()
                .any(|row| row.label == "note" && row.value == "opens in the media app")
        );
        let animated = file_details("/tmp/loop.gif", MediaKind::AnimatedImage, None);
        assert!(
            animated
                .iter()
                .any(|row| row.label == "note" && row.value == "animated — first frame shown")
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
