//! One annotation editor window's state, interactions, edits and persistence.

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::Instant;

use cairo::{Context, ImageSurface};
use serde_json::json;
use tinshell_config::ConfigStore;
use tinshell_paths::Paths;
use tinshell_ui::card::{CardFrame, CardFrameSpec};
use tinshell_ui::chrome as shared_chrome;
use tinshell_ui::scroll::{FlickScroll, ScrollSource};
use tinshell_ui::{Key, Modifiers, TextInput, WidgetId};
use tinshell_window::{WindowAppId, WindowIdentity, WindowSpec};

use crate::animation::{Animation, decode_document_file, encode_gif, surface_from_straight_rgba};
use crate::canvas::{LoadedImage, fit_transform, window_to_image};
use crate::config::AnnotateConfig;
use crate::effects::SideEffects;
use crate::export::{export_path_for, render_composite, write_png};
use crate::layout::{
    CARD_MIN_HEIGHT, CARD_MIN_WIDTH, POPOVER_BORDER, POPOVER_PAD, PopoverLayout,
    hit_map_with_status, layout as compute_layout, layout_popovers, slider_x_for_width,
    width_from_slider_x,
};
use crate::state::{
    AnnotateDocumentSnapshot, AnnotateHistoryEntry, AnnotateState, AnnotateWindowPayload,
};
use crate::tools::{Stroke, ToolMode};

/// How long a transient status flash stays visible.
pub const FLASH_TIMEOUT_MS: u64 = 1500;
/// Hover delay before a header control tooltip appears.
pub const TOOLTIP_DELAY_MS: u64 = 350;
/// Fallback ink when neither state nor config supplies a colour.
pub const FALLBACK_ACCENT: &str = "#8ab5f7";

/// Command effect requested by a key press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyCommand {
    None,
    Save,
    SaveAs,
    Copy,
    Paste,
}

/// Action produced by a control click.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditorAction {
    None,
    Save,
    SaveAs,
    PickFile,
    Copy,
    PickCustomColour,
    ColourSelected(String),
}

/// Result of a save or copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveResult {
    pub ok: bool,
    pub path: Option<PathBuf>,
    pub error: Option<String>,
}

impl SaveResult {
    pub fn ok(path: Option<PathBuf>) -> Self {
        Self {
            ok: true,
            path,
            error: None,
        }
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            path: None,
            error: Some(message.into()),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct DragState {
    last_start: (f64, f64),
}

/// Text placement popover state.
#[derive(Debug, Clone, PartialEq)]
pub struct TextPopover {
    pub anchor: (f64, f64),
    pub img_pos: [f64; 2],
    pub input: TextInput,
}

impl TextPopover {
    pub fn new(anchor: (f64, f64), img_pos: [f64; 2]) -> Self {
        Self {
            anchor,
            img_pos,
            input: TextInput::new(),
        }
    }
}

/// One document state captured inside an image-replacement history step.
#[derive(Clone)]
struct DocumentSnapshot {
    image: Option<LoadedImage>,
    strokes: Vec<Stroke>,
    working_path: Option<PathBuf>,
    source_path: Option<PathBuf>,
    in_memory: bool,
    dirty: bool,
    title_base: String,
}

/// One undoable editing step: a drawn stroke or an image replacement.
#[derive(Clone)]
enum HistoryEntry {
    Stroke(Stroke),
    Image {
        before: Box<DocumentSnapshot>,
        after: Box<DocumentSnapshot>,
    },
}

fn snapshot_to_payload(snapshot: &DocumentSnapshot) -> AnnotateDocumentSnapshot {
    let image_path = if snapshot.in_memory {
        None
    } else {
        snapshot
            .image
            .as_ref()
            .map(|image| image.path.to_string_lossy().into_owned())
    };
    AnnotateDocumentSnapshot {
        image_path,
        source_path: snapshot
            .source_path
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned()),
        working_path: snapshot
            .working_path
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned()),
        in_memory: snapshot.in_memory,
        dirty: snapshot.dirty,
        title_base: snapshot.title_base.clone(),
        strokes: snapshot.strokes.clone(),
    }
}

fn history_entry_to_payload(entry: &HistoryEntry) -> AnnotateHistoryEntry {
    match entry {
        HistoryEntry::Stroke(stroke) => AnnotateHistoryEntry::Stroke {
            stroke: stroke.clone(),
        },
        HistoryEntry::Image { before, after } => AnnotateHistoryEntry::Image {
            before: snapshot_to_payload(before),
            after: snapshot_to_payload(after),
        },
    }
}

fn snapshot_from_payload(snapshot: &AnnotateDocumentSnapshot) -> Option<DocumentSnapshot> {
    if snapshot.in_memory {
        return None;
    }
    let path_text = snapshot
        .image_path
        .as_deref()
        .or(snapshot.source_path.as_deref())?;
    let path = PathBuf::from(path_text);
    let (surface, animation) = decode_document_file(&path).ok()?;
    let source_path = snapshot
        .source_path
        .as_ref()
        .map(PathBuf::from)
        .or_else(|| Some(path.clone()));
    Some(DocumentSnapshot {
        image: Some(LoadedImage {
            path,
            surface,
            animation,
        }),
        strokes: snapshot.strokes.clone(),
        working_path: snapshot.working_path.as_ref().map(PathBuf::from),
        source_path,
        in_memory: false,
        dirty: snapshot.dirty,
        title_base: snapshot.title_base.clone(),
    })
}

fn history_entry_from_payload(entry: &AnnotateHistoryEntry) -> Option<HistoryEntry> {
    match entry {
        AnnotateHistoryEntry::Stroke { stroke } => Some(HistoryEntry::Stroke(stroke.clone())),
        AnnotateHistoryEntry::Image { before, after } => Some(HistoryEntry::Image {
            before: Box::new(snapshot_from_payload(before)?),
            after: Box::new(snapshot_from_payload(after)?),
        }),
    }
}

fn history_from_payload(
    payload: &AnnotateWindowPayload,
) -> Option<(Vec<HistoryEntry>, Vec<HistoryEntry>)> {
    let history = if payload.undo_steps.is_empty() {
        payload
            .strokes
            .iter()
            .cloned()
            .map(HistoryEntry::Stroke)
            .collect()
    } else {
        let mut entries = Vec::with_capacity(payload.undo_steps.len());
        for step in &payload.undo_steps {
            entries.push(history_entry_from_payload(step)?);
        }
        entries
    };
    let redo_stack = if payload.redo_steps.is_empty() {
        payload
            .redo_stack
            .iter()
            .cloned()
            .map(HistoryEntry::Stroke)
            .collect()
    } else {
        let mut entries = Vec::with_capacity(payload.redo_steps.len());
        for step in &payload.redo_steps {
            entries.push(history_entry_from_payload(step)?);
        }
        entries
    };
    Some((history, redo_stack))
}

/// Colour-popover copy retained while its close fade finishes.
pub(crate) struct ClosingColourPopover {
    pub chips: Vec<String>,
    pub fade: tinshell_ui::PopupFade,
}

/// One editor window.
pub struct EditorWindow {
    pub id: u64,
    frame: CardFrame,
    pub image: Option<LoadedImage>,
    pub strokes: Vec<Stroke>,
    history: Vec<HistoryEntry>,
    redo_stack: Vec<HistoryEntry>,
    pub mode: ToolMode,
    pub colour: String,
    pub dirty: bool,
    pub working_path: Option<PathBuf>,
    pub source_path: Option<PathBuf>,
    pub in_memory: bool,
    pub loading: bool,
    pub loading_frame: u8,
    title_base: String,
    pub error: Option<String>,
    pub flash: Option<String>,
    flash_until: Option<Instant>,
    pub last_scale: f64,
    /// Scale shown in the status line at the last status update.
    status_scale: f64,
    drag: Option<DragState>,
    dragged_this_press: bool,
    pub text_popover: Option<TextPopover>,
    pub colour_popover_open: bool,
    pub(crate) colour_popover_fade: tinshell_ui::PopupFade,
    pub(crate) closing_colour_popover: Option<ClosingColourPopover>,
    pub(crate) colour_popover_frost: Option<tinshell_ui::FrostedPopup>,
    pub(crate) clock_ms: u64,
    pub width_popover_open: bool,
    pub width_live: i32,
    width_saved: i32,
    pub recent_chips: Vec<String>,
    pub tools_scroll: f64,
    flick: FlickScroll,
    pub hovered: Option<WidgetId>,
    pub pressed: Option<WidgetId>,
    pub focused: Option<WidgetId>,
    pub(crate) tooltip: Option<WidgetId>,
    pub(crate) tooltip_since: Option<Instant>,
    configured_width: Option<f64>,
    configured_height: Option<f64>,
    torn_down: bool,
    session_revision: u64,
    window_focused: bool,
    animation_frame: usize,
    animation_deadline: Option<u64>,
    animation_surface: Option<(usize, ImageSurface)>,
    pub(crate) canvas_overlay: Option<crate::canvas::StrokeOverlayCache>,
    pub(crate) header_cache: Option<crate::render::ChromeCache>,
    pub(crate) status_cache: Option<crate::render::ChromeCache>,
    #[cfg(test)]
    pub(crate) canvas_overlay_builds: u64,
    #[cfg(test)]
    pub(crate) header_cache_builds: u64,
    #[cfg(test)]
    pub(crate) status_cache_builds: u64,
}

impl EditorWindow {
    /// Create an empty editor window with its initial ink from colour history.
    pub fn new(id: u64, config: &ConfigStore, state: &mut AnnotateState) -> Self {
        let values = AnnotateConfig::from_store(config);
        let recent = state.recent_colours(config);
        let colour = recent
            .first()
            .cloned()
            .or_else(|| values.colours.first().cloned())
            .unwrap_or_else(|| FALLBACK_ACCENT.to_string());
        state.remember_colour(config, &colour);
        let width_live = values.line_width.round().clamp(1.0, 24.0) as i32;
        let frame = CardFrame::new(
            CardFrameSpec::new(
                "annotate",
                "annotate",
                values.default_width,
                values.default_height,
            )
            .min_size(CARD_MIN_WIDTH, CARD_MIN_HEIGHT),
        );
        Self {
            id,
            frame,
            image: None,
            strokes: Vec::new(),
            history: Vec::new(),
            redo_stack: Vec::new(),
            mode: ToolMode::Freehand,
            colour,
            dirty: false,
            working_path: None,
            source_path: None,
            in_memory: false,
            loading: false,
            loading_frame: 0,
            title_base: "annotate".to_string(),
            error: None,
            flash: None,
            flash_until: None,
            last_scale: 1.0,
            status_scale: 1.0,
            drag: None,
            dragged_this_press: false,
            text_popover: None,
            colour_popover_open: false,
            colour_popover_fade: tinshell_ui::PopupFade::open(),
            closing_colour_popover: None,
            colour_popover_frost: None,
            clock_ms: 0,
            width_popover_open: false,
            width_live,
            width_saved: width_live,
            recent_chips: recent,
            tools_scroll: 0.0,
            flick: FlickScroll::new(),
            hovered: None,
            pressed: None,
            focused: None,
            tooltip: None,
            tooltip_since: None,
            configured_width: None,
            configured_height: None,
            torn_down: false,
            session_revision: 0,
            window_focused: false,
            animation_frame: 0,
            animation_deadline: None,
            animation_surface: None,
            canvas_overlay: None,
            header_cache: None,
            status_cache: None,
            #[cfg(test)]
            canvas_overlay_builds: 0,
            #[cfg(test)]
            header_cache_builds: 0,
            #[cfg(test)]
            status_cache_builds: 0,
        }
    }

    /// Refresh the cached stroke overlay for `viewport` when its inputs change.
    pub(crate) fn prepare_canvas_overlay(&mut self, viewport: tinshell_draw::Rect) {
        let Some((width, height)) = self
            .image
            .as_ref()
            .map(|image| (image.width(), image.height()))
        else {
            self.canvas_overlay = None;
            return;
        };
        let rebuilt = crate::canvas::ensure_overlay(
            &mut self.canvas_overlay,
            viewport,
            width,
            height,
            &self.strokes,
        );
        #[cfg(test)]
        if rebuilt {
            self.canvas_overlay_builds += 1;
        }
        #[cfg(not(test))]
        let _ = rebuilt;
    }

    fn touch_session(&mut self) {
        self.session_revision = self.session_revision.wrapping_add(1);
    }

    fn reset_animation(&mut self) {
        self.animation_frame = 0;
        self.animation_deadline = None;
        self.animation_surface = None;
    }

    fn animation_running(&self) -> bool {
        self.window_focused
            && self.is_presented()
            && !self.is_torn_down()
            && !self.loading
            && self
                .image
                .as_ref()
                .and_then(|image| image.animation.as_ref())
                .is_some_and(|animation| animation.frames.len() > 1)
    }

    /// Current displayed GIF frame index.
    pub fn animation_frame_index(&self) -> usize {
        self.animation_frame
    }

    pub fn window_focused(&self) -> bool {
        self.window_focused
    }

    pub fn animation_active(&self) -> bool {
        self.animation_running()
    }

    /// Next animation frame deadline, or `now_ms` to arm an active animation.
    pub(crate) fn animation_deadline_ms(&self, now_ms: u64) -> Option<u64> {
        if !self.animation_running() {
            return None;
        }
        Some(self.animation_deadline.unwrap_or(now_ms))
    }

    /// Pause or resume GIF playback with window focus.
    pub(crate) fn set_window_focused(&mut self, focused: bool, now_ms: u64) {
        self.window_focused = focused;
        if focused {
            self.advance_animation(now_ms);
        } else {
            self.animation_deadline = None;
        }
    }

    /// Advance displayed GIF frames against the window frame deadline.
    pub(crate) fn advance_animation(&mut self, now_ms: u64) {
        if !self.animation_running() {
            self.animation_deadline = None;
            return;
        }
        let (frame_count, frames) = {
            let Some(animation) = self
                .image
                .as_ref()
                .and_then(|image| image.animation.as_ref())
            else {
                self.animation_deadline = None;
                return;
            };
            (
                animation.frames.len(),
                std::sync::Arc::clone(&animation.frames),
            )
        };
        if frame_count <= 1 {
            self.animation_deadline = None;
            return;
        }
        if self.animation_frame >= frame_count {
            self.animation_frame = 0;
            self.animation_surface = None;
        }
        let delay = |index: usize| {
            frames[index]
                .delay_ms
                .max(tinshell_media::animated::MIN_DELAY_MS)
        };
        let Some(mut deadline) = self.animation_deadline else {
            self.animation_deadline = Some(now_ms.saturating_add(delay(self.animation_frame)));
            return;
        };
        if now_ms < deadline {
            return;
        }
        let mut steps = 0usize;
        let mut changed = false;
        while now_ms >= deadline && steps < frame_count {
            self.animation_frame = (self.animation_frame + 1) % frame_count;
            changed = true;
            deadline = deadline.saturating_add(delay(self.animation_frame));
            steps += 1;
        }
        if now_ms >= deadline {
            deadline = now_ms.saturating_add(delay(self.animation_frame));
        }
        if changed {
            self.animation_surface = None;
        }
        self.animation_deadline = Some(deadline);
    }

    /// Premultiplied surface for the current non-first GIF frame, cached by
    /// frame index until the displayed frame changes.
    pub(crate) fn animation_preview_surface(&mut self) -> Option<ImageSurface> {
        let (width, height, frames) = {
            let animation = self.image.as_ref()?.animation.as_ref()?;
            if self.animation_frame == 0 || animation.frames.len() <= 1 {
                return None;
            }
            (
                animation.width,
                animation.height,
                std::sync::Arc::clone(&animation.frames),
            )
        };
        if self
            .animation_surface
            .as_ref()
            .is_none_or(|(index, _)| *index != self.animation_frame)
        {
            let frame = frames.get(self.animation_frame)?;
            let surface = surface_from_straight_rgba(width, height, &frame.rgba).ok()?;
            self.animation_surface = Some((self.animation_frame, surface));
        }
        self.animation_surface
            .as_ref()
            .map(|(_, surface)| surface.clone())
    }

    /// True when this editor produces a persisted window-session record.
    pub(crate) fn has_session_paths(&self) -> bool {
        !self.in_memory
            && (self.image.is_some() || self.source_path.is_some() || self.working_path.is_some())
    }

    /// Hash every field that contributes to the persisted window record.
    pub(crate) fn hash_session_fields(&self, hasher: &mut impl Hasher, width: f64, height: f64) {
        self.id.hash(hasher);
        self.session_revision.hash(hasher);
        self.title().hash(hasher);
        self.title_base.hash(hasher);
        (self.mode as u8).hash(hasher);
        self.colour.hash(hasher);
        self.width_live.hash(hasher);
        self.dirty.hash(hasher);
        self.tools_scroll.to_bits().hash(hasher);
        self.in_memory.hash(hasher);
        self.source_path.hash(hasher);
        self.working_path.hash(hasher);
        self.image
            .as_ref()
            .map(|image| image.path.as_path())
            .hash(hasher);
        self.strokes.len().hash(hasher);
        self.history.len().hash(hasher);
        self.redo_stack.len().hash(hasher);
        width.to_bits().hash(hasher);
        height.to_bits().hash(hasher);
    }

    /// Adopt a compositor configure extent for live rendering and hit testing.
    pub fn configure(&mut self, width: u32, height: u32) {
        if width > 0 {
            self.configured_width = Some(f64::from(width));
        }
        if height > 0 {
            self.configured_height = Some(f64::from(height));
        }
    }

    /// Live window size: the latest compositor configure extent, falling back
    /// to the configured size raised by the content minimum before map.
    pub fn mapped_size(&self, config: &ConfigStore) -> (f64, f64) {
        let values = AnnotateConfig::from_store(config);
        (
            self.configured_width
                .unwrap_or_else(|| values.default_width.max(CARD_MIN_WIDTH)),
            self.configured_height
                .unwrap_or_else(|| values.default_height.max(CARD_MIN_HEIGHT)),
        )
    }

    /// Window descriptor for this editor.
    pub fn window_spec(&self, identity: &WindowIdentity) -> WindowSpec {
        self.frame.window_spec(identity, WindowAppId::Annotate)
    }

    pub fn title(&self) -> &str {
        self.frame.title()
    }

    /// Base title before duplicate disambiguation.
    pub fn base_title(&self) -> &str {
        &self.title_base
    }

    pub fn set_title_base(&mut self, base: impl Into<String>) {
        self.title_base = base.into();
        self.touch_session();
    }

    pub fn set_display_title(&mut self, title: impl Into<String>) {
        self.frame.set_title(title);
        self.touch_session();
    }

    /// Snapshot the editor's persisted fields for the window session.
    pub fn snapshot_payload(&self, config: &ConfigStore) -> AnnotateWindowPayload {
        let (width, height) = self.mapped_size(config);
        let (image_path, source_path, working_path) = if self.in_memory {
            (None, None, None)
        } else {
            let image_path = self.image.as_ref().map(|image| image.path.clone());
            let source_path = self.source_path.clone().or_else(|| image_path.clone());
            (
                image_path,
                source_path,
                self.working_path
                    .as_ref()
                    .map(|path| path.to_string_lossy().into_owned()),
            )
        };
        let undo_steps = self.history.iter().map(history_entry_to_payload).collect();
        let redo_steps = self
            .redo_stack
            .iter()
            .map(history_entry_to_payload)
            .collect();
        let redo_stack = self
            .redo_stack
            .iter()
            .filter_map(|entry| match entry {
                HistoryEntry::Stroke(stroke) => Some(stroke.clone()),
                HistoryEntry::Image { .. } => None,
            })
            .collect();
        AnnotateWindowPayload {
            source_path: source_path.map(|path| path.to_string_lossy().into_owned()),
            image_path: image_path.map(|path| path.to_string_lossy().into_owned()),
            working_path,
            strokes: self.strokes.clone(),
            redo_stack,
            undo_steps,
            redo_steps,
            mode: self.mode.as_str().to_string(),
            colour: self.colour.clone(),
            line_width: f64::from(self.width_live),
            dirty: self.dirty,
            tools_scroll: self.tools_scroll,
            width: Some(width),
            height: Some(height),
            title_base: Some(self.title_base.clone()),
        }
    }

    /// Apply a persisted payload after the source image has loaded.
    pub fn restore_snapshot(&mut self, payload: &AnnotateWindowPayload, width: f64) {
        self.mode = ToolMode::parse(&payload.mode).unwrap_or(ToolMode::Freehand);
        if !payload.colour.is_empty() {
            self.colour = payload.colour.clone();
        }
        let line_width = payload.line_width.round().clamp(1.0, 24.0) as i32;
        self.width_live = line_width;
        self.width_saved = line_width;
        self.strokes = payload.strokes.clone();
        let (history, redo_stack) = history_from_payload(payload).unwrap_or_else(|| {
            (
                payload
                    .strokes
                    .iter()
                    .cloned()
                    .map(HistoryEntry::Stroke)
                    .collect(),
                payload
                    .redo_stack
                    .iter()
                    .cloned()
                    .map(HistoryEntry::Stroke)
                    .collect(),
            )
        });
        self.history = history;
        self.redo_stack = redo_stack;
        self.working_path = payload.working_path.as_ref().map(PathBuf::from);
        let (_, max_scroll) = crate::layout::clamp_tools_scroll(0.0, width);
        self.tools_scroll = if payload.tools_scroll.is_finite() {
            payload.tools_scroll.clamp(0.0, max_scroll)
        } else {
            0.0
        };
        if let Some(base) = &payload.title_base {
            self.title_base = base.clone();
        }
        self.dirty = payload.dirty || (!self.strokes.is_empty() && self.working_path.is_none());
        self.reset_animation();
        self.touch_session();
        self.sync_status();
    }

    pub fn is_presented(&self) -> bool {
        self.frame.is_presented()
    }

    pub fn is_torn_down(&self) -> bool {
        self.torn_down
    }

    pub fn present(&mut self) {
        self.frame.present();
    }

    pub fn close_frame(&mut self) {
        self.frame.close();
        self.frame.destroy();
    }

    pub fn redo_depth(&self) -> usize {
        self.redo_stack.len()
    }

    pub fn can_undo(&self) -> bool {
        !self.history.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Load a new source image, or clear the editor with `None`.
    pub fn load(&mut self, path: Option<&Path>) {
        self.touch_session();
        self.reset_animation();
        self.error = None;
        self.in_memory = false;
        self.loading = false;
        self.loading_frame = 0;
        self.working_path = None;
        let Some(path) = path else {
            self.image = None;
            self.source_path = None;
            self.title_base = "annotate".to_string();
            self.reset_history();
            self.dirty = false;
            self.frame.set_title("annotate");
            self.sync_status();
            return;
        };
        if !path.exists() {
            self.error = Some(format!("file not found: {}", path.display()));
            self.image = None;
            self.source_path = None;
            self.reset_history();
            self.dirty = false;
            self.sync_status();
            return;
        }
        match decode_document_file(path) {
            Ok((surface, animation)) => self.adopt_image(path, surface, animation),
            Err(error) => {
                self.error = Some(format!("cannot load image: {error}"));
                self.image = None;
                self.source_path = None;
                self.reset_history();
                self.dirty = false;
            }
        }
        self.sync_status();
    }

    fn adopt_image(&mut self, path: &Path, surface: ImageSurface, animation: Option<Animation>) {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        self.image = Some(LoadedImage {
            path: path.to_path_buf(),
            surface,
            animation,
        });
        self.source_path = Some(path.to_path_buf());
        self.title_base = name.clone();
        self.frame.set_title(name);
        self.in_memory = false;
        self.loading = false;
        self.loading_frame = 0;
        self.reset_history();
        self.dirty = false;
        self.reset_animation();
        self.touch_session();
        self.sync_status();
    }

    /// Begin lazy loading for `path`; the window maps with the shared loading
    /// placeholder until the worker result is applied.
    pub fn begin_loading(&mut self, path: &Path) {
        self.touch_session();
        self.reset_animation();
        self.clear_tooltip();
        self.hovered = None;
        self.pressed = None;
        self.focused = None;
        self.drag = None;
        self.dragged_this_press = false;
        self.text_popover = None;
        self.discard_colour_popover();
        self.width_popover_open = false;
        self.flick.cancel();
        self.error = None;
        self.in_memory = false;
        self.working_path = None;
        self.source_path = Some(path.to_path_buf());
        self.image = None;
        self.loading = true;
        self.loading_frame = 0;
        self.reset_history();
        self.dirty = false;
        self.sync_status();
    }

    /// Apply a finished background load or surface its failure cleanly.
    pub fn finish_loading(
        &mut self,
        path: &Path,
        result: Result<(ImageSurface, Option<Animation>), String>,
    ) {
        match result {
            Ok((surface, animation)) => self.adopt_image(path, surface, animation),
            Err(error) => {
                self.touch_session();
                self.loading = false;
                self.loading_frame = 0;
                self.error = Some(format!("cannot load image: {error}"));
                self.image = None;
                self.source_path = None;
                self.reset_history();
                self.dirty = false;
                self.reset_animation();
                self.sync_status();
            }
        }
    }

    /// Enter the loading placeholder while keeping the current document and
    /// history intact for rollback on failure (paste and drop loads).
    pub fn begin_transient_loading(&mut self) {
        if self.loading {
            return;
        }
        self.loading = true;
        self.loading_frame = 0;
        self.error = None;
        self.clear_tooltip();
        self.hovered = None;
        self.pressed = None;
        self.focused = None;
        self.drag = None;
        self.dragged_this_press = false;
        self.text_popover = None;
        self.discard_colour_popover();
        self.width_popover_open = false;
        self.flick.cancel();
        self.sync_status();
    }

    /// Leave a transient loading placeholder without replacing the document.
    pub fn finish_transient_loading(&mut self) {
        self.loading = false;
        self.loading_frame = 0;
        self.sync_status();
    }

    /// True while a deferred content load blocks window interaction.
    pub fn is_loading(&self) -> bool {
        self.loading
    }

    /// The file-backed image path a drag-out offers, or `None` for an
    /// in-memory, empty or still-loading document.
    pub fn drag_source_path(&self) -> Option<PathBuf> {
        if self.in_memory || self.loading {
            return None;
        }
        if let Some(path) = &self.working_path {
            return Some(path.clone());
        }
        if let Some(path) = &self.source_path {
            return Some(path.clone());
        }
        self.image.as_ref().map(|image| image.path.clone())
    }

    /// 42x42 drag icon showing the current document image.
    pub fn drag_icon(&self) -> Result<ImageSurface, String> {
        const ICON_SIZE: i32 = 42;
        if self.loading {
            return Err("image is loading".to_string());
        }
        let image = self.image.as_ref().ok_or_else(|| "no image".to_string())?;
        let surface = ImageSurface::create(cairo::Format::ARgb32, ICON_SIZE, ICON_SIZE)
            .map_err(|error| error.to_string())?;
        {
            let cr = Context::new(&surface).map_err(|error| error.to_string())?;
            let scale =
                (f64::from(ICON_SIZE) / image.width()).min(f64::from(ICON_SIZE) / image.height());
            let scaled_w = image.width() * scale;
            let scaled_h = image.height() * scale;
            let offset_x = (f64::from(ICON_SIZE) - scaled_w) / 2.0;
            let offset_y = (f64::from(ICON_SIZE) - scaled_h) / 2.0;
            cr.translate(offset_x, offset_y);
            cr.scale(scale, scale);
            let _ = cr.set_source_surface(&image.surface, 0.0, 0.0);
            let _ = cr.paint();
        }
        surface.flush();
        Ok(surface)
    }

    /// Replace the document with the first decodable image among `paths` as
    /// one undoable history step. Non-image or missing paths change nothing.
    pub fn replace_image_from_paths(&mut self, paths: &[String]) -> Result<(), String> {
        if self.loading {
            return Err("image is loading".to_string());
        }
        if paths.is_empty() {
            return Err("not an image".to_string());
        }
        let mut last_error = String::from("not an image");
        for raw in paths {
            let path = Path::new(raw);
            match self.replace_image_from_path(path) {
                Ok(()) => return Ok(()),
                Err(error) => last_error = error,
            }
        }
        Err(last_error)
    }

    fn replace_image_from_path(&mut self, path: &Path) -> Result<(), String> {
        if !path.is_file() {
            return Err(format!("file not found: {}", path.display()));
        }
        let (surface, animation) =
            decode_document_file(path).map_err(|error| format!("not an image: {error}"))?;
        self.finish_replace_image_from_path(path, surface, animation);
        Ok(())
    }

    /// Apply a completed dropped-image decode as one undoable replacement.
    pub fn finish_replace_image_from_path(
        &mut self,
        path: &Path,
        surface: ImageSurface,
        animation: Option<Animation>,
    ) {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        let before = self.document_snapshot();
        let after = DocumentSnapshot {
            image: Some(LoadedImage {
                path: path.to_path_buf(),
                surface,
                animation,
            }),
            strokes: Vec::new(),
            working_path: None,
            source_path: Some(path.to_path_buf()),
            in_memory: false,
            dirty: false,
            title_base: name,
        };
        self.redo_stack.clear();
        self.restore_document_snapshot(&after);
        self.history.push(HistoryEntry::Image {
            before: Box::new(before),
            after: Box::new(after),
        });
        self.touch_session();
    }

    /// Replace the document with an in-memory pasted image surface.
    pub fn load_pasted_image(&mut self, surface: ImageSurface, name: &str) {
        self.load_pasted_animation(surface, None, name);
    }

    /// Replace the document with an in-memory pasted image and its GIF
    /// animation, when present.
    pub fn load_pasted_animation(
        &mut self,
        surface: ImageSurface,
        animation: Option<Animation>,
        name: &str,
    ) {
        self.error = None;
        self.working_path = None;
        self.source_path = None;
        self.loading = false;
        self.loading_frame = 0;
        self.image = Some(LoadedImage {
            path: PathBuf::from(name),
            surface,
            animation,
        });
        self.title_base = name.to_string();
        self.frame.set_title(name);
        self.in_memory = true;
        self.reset_history();
        self.dirty = false;
        self.reset_animation();
        self.touch_session();
        self.sync_status();
    }

    fn reset_history(&mut self) {
        self.strokes.clear();
        self.history.clear();
        self.redo_stack.clear();
        self.touch_session();
    }

    fn mark_drawn(&mut self) {
        self.redo_stack.clear();
        self.dirty = true;
        self.touch_session();
        self.sync_status();
    }

    fn document_snapshot(&self) -> DocumentSnapshot {
        DocumentSnapshot {
            image: self.image.clone(),
            strokes: self.strokes.clone(),
            working_path: self.working_path.clone(),
            source_path: self.source_path.clone(),
            in_memory: self.in_memory,
            dirty: self.dirty,
            title_base: self.title_base.clone(),
        }
    }

    fn restore_document_snapshot(&mut self, snapshot: &DocumentSnapshot) {
        self.reset_animation();
        self.image = snapshot.image.clone();
        self.strokes = snapshot.strokes.clone();
        self.working_path = snapshot.working_path.clone();
        self.source_path = snapshot.source_path.clone();
        self.in_memory = snapshot.in_memory;
        self.dirty = snapshot.dirty;
        self.title_base = snapshot.title_base.clone();
        self.frame.set_title(snapshot.title_base.clone());
        self.error = None;
        self.loading = false;
        self.loading_frame = 0;
        self.touch_session();
        self.sync_status();
    }

    /// Status bar text for the current state.
    pub fn status_text(&self) -> String {
        if self.loading {
            return "loading".to_string();
        }
        if let Some(error) = &self.error {
            return format!("error: {error}");
        }
        let Some(image) = &self.image else {
            return "no image".to_string();
        };
        let path = self.working_path.as_deref().unwrap_or(&image.path);
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        let mut parts = vec![
            format!("{}%", (self.status_scale * 100.0).round() as i64),
            name,
        ];
        if self.dirty {
            parts.push("unsaved".to_string());
        }
        if let Some(flash) = &self.flash
            && self
                .flash_until
                .is_none_or(|deadline| Instant::now() < deadline)
        {
            parts.push(flash.clone());
        }
        parts.join("  ·  ")
    }

    /// Segments for the shared status bar: the current file name plus
    /// dimensions, zoom, dirty state and any active flash.
    pub fn status_segments(&self) -> (Option<String>, Vec<String>) {
        let file_name = |path: &Path| {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string_lossy().into_owned())
        };
        if let Some(error) = &self.error {
            return (Some(format!("error: {error}")), Vec::new());
        }
        if self.loading {
            return match self.source_path.as_deref() {
                Some(path) => (Some(file_name(path)), vec!["loading".to_string()]),
                None => (Some("loading".to_string()), Vec::new()),
            };
        }
        let Some(image) = &self.image else {
            return (Some("no image".to_string()), Vec::new());
        };
        let path = self.working_path.as_deref().unwrap_or(&image.path);
        let mut details = vec![format!("{}%", (self.status_scale * 100.0).round() as i64)];
        if self.dirty {
            details.push("unsaved".to_string());
        }
        if let Some(flash) = &self.flash
            && self
                .flash_until
                .is_none_or(|deadline| Instant::now() < deadline)
        {
            details.push(flash.clone());
        }
        (Some(file_name(path)), details)
    }

    /// Shared file-picker footer layout for the current editor state: file
    /// name first, then zoom and any dirty/flash state segments.
    pub fn status_bar_layout(
        &self,
        width: f64,
        height: f64,
    ) -> tinshell_ui::file_picker_footer::FilePickerFooterLayout {
        let font_family = tinshell_ui::UiStyle::builtin().font_family;
        let (name, details) = self.status_segments();
        let label = name.unwrap_or_default();
        let detail_pairs: Vec<(String, f64)> = details
            .into_iter()
            .map(|text| {
                let text_width = shared_chrome::measure_status_text_cached(&font_family, &text);
                (text, text_width)
            })
            .collect();
        tinshell_ui::file_picker_footer::layout_file_picker_footer(
            width,
            height,
            &font_family,
            &label,
            &detail_pairs,
        )
    }

    /// Rect of the interactive file-name segment in the status bar.
    pub fn status_name_rect(&self, width: f64, height: f64) -> Option<tinshell_draw::Rect> {
        let layout = self.status_bar_layout(width, height);
        (layout.name.width > 0.0).then_some(layout.name)
    }

    fn sync_status(&mut self) {
        self.status_scale = self.last_scale;
    }

    /// Set a transient status flash. The caller clears it after the timeout.
    pub fn set_flash(&mut self, text: impl Into<String>) {
        self.flash = Some(text.into());
        self.flash_until =
            Some(Instant::now() + std::time::Duration::from_millis(FLASH_TIMEOUT_MS));
        self.sync_status();
    }

    pub fn clear_flash(&mut self) {
        self.flash = None;
        self.flash_until = None;
        self.sync_status();
    }

    pub fn set_mode(&mut self, mode: ToolMode) {
        if self.loading {
            return;
        }
        self.mode = mode;
        self.touch_session();
    }

    /// Clicking the active tool again deselects it into cursor mode.
    fn toggle_tool(&mut self, mode: ToolMode) {
        self.mode = if self.mode == mode {
            ToolMode::Cursor
        } else {
            mode
        };
        self.touch_session();
    }

    pub fn set_colour(&mut self, colour: impl Into<String>) {
        if self.loading {
            return;
        }
        self.colour = colour.into();
        self.touch_session();
    }

    pub fn refresh_recent(&mut self, state: &mut AnnotateState, config: &ConfigStore) {
        self.recent_chips = state.recent_colours(config);
    }

    pub fn undo(&mut self) {
        if self.loading {
            return;
        }
        let Some(entry) = self.history.pop() else {
            return;
        };
        match entry {
            HistoryEntry::Stroke(stroke) => {
                self.strokes.pop();
                self.redo_stack.push(HistoryEntry::Stroke(stroke));
                self.dirty = !self.strokes.is_empty();
            }
            HistoryEntry::Image { before, after } => {
                // Capture the live document so a save made while the step was
                // present survives the redo round trip.
                let current = self.document_snapshot();
                let _ = after;
                self.restore_document_snapshot(&before);
                self.redo_stack.push(HistoryEntry::Image {
                    before,
                    after: Box::new(current),
                });
            }
        }
        self.touch_session();
        self.sync_status();
    }

    pub fn redo(&mut self) {
        if self.loading {
            return;
        }
        let Some(entry) = self.redo_stack.pop() else {
            return;
        };
        match entry {
            HistoryEntry::Stroke(stroke) => {
                self.strokes.push(stroke.clone());
                self.history.push(HistoryEntry::Stroke(stroke));
                self.dirty = true;
            }
            HistoryEntry::Image { before, after } => {
                let current = self.document_snapshot();
                let _ = before;
                self.restore_document_snapshot(&after);
                self.history.push(HistoryEntry::Image {
                    before: Box::new(current),
                    after,
                });
            }
        }
        self.touch_session();
        self.sync_status();
    }

    pub fn clear_all(&mut self) {
        if self.loading || self.strokes.is_empty() {
            return;
        }
        self.reset_history();
        self.dirty = false;
        self.touch_session();
        self.sync_status();
    }

    /// Layout for the current window size and tool-row scroll.
    pub fn layout(&self, width: f64, height: f64) -> crate::layout::EditorLayout {
        compute_layout(width, height, self.tools_scroll)
    }

    fn closing_colour_visible(&self) -> bool {
        self.closing_colour_popover
            .as_ref()
            .is_some_and(|closing| closing.fade.is_visible(self.clock_ms))
    }

    /// Advance popup fade timelines against the app clock.
    pub(crate) fn advance_popups(&mut self, now_ms: u64) {
        self.clock_ms = now_ms;
        self.colour_popover_fade.tick(now_ms);
        if let Some(closing) = &mut self.closing_colour_popover {
            closing.fade.tick(now_ms);
            if closing.fade.phase == tinshell_ui::PopupFadePhase::Closed {
                self.closing_colour_popover = None;
            }
        }
    }

    /// Next colour-popover fade deadline.
    pub(crate) fn popup_deadline_ms(&self, now_ms: u64) -> Option<u64> {
        let opening = self
            .colour_popover_open
            .then(|| self.colour_popover_fade.next_deadline_ms(now_ms))
            .flatten();
        let closing = self
            .closing_colour_popover
            .as_ref()
            .and_then(|closing| closing.fade.next_deadline_ms(now_ms));
        [opening, closing].into_iter().flatten().min()
    }

    /// Quantized popup fade state for render fingerprints.
    pub(crate) fn popup_animation_state(&self) -> (u8, u32, u8, u32) {
        let colour_opacity = if self.colour_popover_open {
            (self.colour_popover_fade.opacity(self.clock_ms) * 1000.0).round() as u32
        } else {
            0
        };
        let closing = self
            .closing_colour_popover
            .as_ref()
            .filter(|closing| closing.fade.is_visible(self.clock_ms));
        let closing_opacity = closing
            .map(|closing| (closing.fade.opacity(self.clock_ms) * 1000.0).round() as u32)
            .unwrap_or(0);
        (
            if self.colour_popover_open { 1 } else { 0 },
            colour_opacity,
            if closing.is_some() { 1 } else { 0 },
            closing_opacity,
        )
    }

    /// Popover chips for the current frame: live chips or the closing copy.
    pub(crate) fn visible_colour_chips(&self) -> &[String] {
        if !self.colour_popover_open
            && let Some(closing) = &self.closing_colour_popover
            && closing.fade.is_visible(self.clock_ms)
        {
            return &closing.chips;
        }
        &self.recent_chips
    }

    /// Lay out any open popovers for the current state.
    pub fn popover_layout(&self, width: f64, height: f64) -> PopoverLayout {
        let colour_visible = self.colour_popover_open || self.closing_colour_visible();
        layout_popovers(
            width,
            height,
            self.tools_scroll,
            colour_visible,
            self.visible_colour_chips()
                .len()
                .min(crate::layout::RECENT_COLOURS_MAX),
            self.width_popover_open,
            self.text_popover
                .as_ref()
                .map(|popover| [popover.anchor.0, popover.anchor.1]),
        )
    }

    /// Hit map for the current frame.
    pub fn hit_map(&self, width: f64, height: f64) -> tinshell_ui::HitMap {
        hit_map_with_status(
            width,
            height,
            self.tools_scroll,
            self.colour_popover_open,
            self.recent_chips.len(),
            self.width_popover_open,
            self.text_popover.is_some(),
            self.text_popover
                .as_ref()
                .map(|popover| [popover.anchor.0, popover.anchor.1]),
            self.status_name_rect(width, height),
        )
    }

    /// Clear any visible or pending header tooltip.
    pub fn clear_tooltip(&mut self) {
        self.tooltip = None;
        self.tooltip_since = None;
    }

    /// Reveal the hovered header control tooltip once the hover delay passes.
    pub fn update_tooltip(&mut self) {
        let Some(id) = self.hovered else {
            self.tooltip = None;
            return;
        };
        if self.pressed.is_some() || crate::layout::tooltip_text(id).is_none() {
            self.tooltip = None;
            return;
        }
        if self.tooltip == Some(id) {
            return;
        }
        if self.tooltip_since.is_some_and(|since| {
            since.elapsed() >= std::time::Duration::from_millis(TOOLTIP_DELAY_MS)
        }) {
            self.tooltip = Some(id);
        }
    }

    /// Next hover-delay deadline while a tooltip is pending.
    pub(crate) fn tooltip_deadline_ms(&self, now_ms: u64) -> Option<u64> {
        let id = self.hovered?;
        if self.pressed.is_some()
            || crate::layout::tooltip_text(id).is_none()
            || self.tooltip == Some(id)
        {
            return None;
        }
        let since = self.tooltip_since?;
        let delay = std::time::Duration::from_millis(TOOLTIP_DELAY_MS);
        let elapsed = since.elapsed();
        if elapsed >= delay {
            return Some(now_ms);
        }
        let remaining = delay - elapsed;
        let remaining_ms = ((remaining.as_micros().saturating_add(999)) / 1000).max(1) as u64;
        Some(now_ms.saturating_add(remaining_ms))
    }

    /// Update hover state from a pointer position.
    pub fn pointer_move(&mut self, x: f64, y: f64, width: f64, height: f64) {
        if self.loading {
            self.hovered = None;
            self.clear_tooltip();
            return;
        }
        if self.pressed == Some(crate::layout::ids::TEXT_ENTRY) {
            self.text_pointer_drag(x, width, height);
        }
        let map = self.hit_map(width, height);
        let hovered = map.hit(tinshell_draw::Point::new(x, y));
        if hovered != self.hovered {
            self.tooltip = None;
            self.tooltip_since = hovered
                .filter(|id| crate::layout::tooltip_text(*id).is_some() && self.pressed.is_none())
                .map(|_| Instant::now());
            self.hovered = hovered;
        }
    }

    fn text_popover_inner(&self, width: f64, height: f64) -> Option<tinshell_draw::Rect> {
        let popover = self.text_popover.as_ref()?;
        let popovers = self.popover_layout(width, height);
        let _ = popover;
        let text = popovers.text?;
        Some(tinshell_draw::Rect::new(
            text.rect.x + POPOVER_BORDER + POPOVER_PAD,
            text.rect.y + POPOVER_BORDER + POPOVER_PAD,
            180.0,
            24.0,
        ))
    }

    fn text_popover_index_at(&self, x: f64, width: f64, height: f64) -> Option<usize> {
        let popover = self.text_popover.as_ref()?;
        let inner = self.text_popover_inner(width, height)?;
        let raw = popover.input.text();
        if raw.is_empty() {
            return Some(0);
        }
        let mut style =
            tinshell_draw::TextStyle::new(13.0, tinshell_draw::Paint::new(1.0, 1.0, 1.0, 1.0));
        style.family = tinshell_ui::UiStyle::builtin().font_family;
        style.weight = tinshell_draw::TextStyleWeight::Normal;
        let (surface, cr) = tinshell_draw::Canvas::new_surface(1, 1).ok()?;
        let canvas = tinshell_draw::Canvas::new(&cr);
        let layout = canvas.pango_layout_logical(raw, &style);
        let metrics = canvas.layout_metrics(&layout);
        let text_width = metrics.logical_width;
        let measure_prefix = |count: usize| -> f64 {
            if count == 0 {
                0.0
            } else {
                let prefix: String = raw.chars().take(count).collect();
                let prefix_layout = canvas.pango_layout_logical(&prefix, &style);
                canvas.layout_metrics(&prefix_layout).logical_width
            }
        };
        let cursor = popover.input.cursor().min(raw.chars().count());
        let caret_offset = measure_prefix(cursor);
        let max_scroll = (text_width + 2.0 - inner.width).max(0.0);
        let scroll = (caret_offset + 2.0 - inner.width).clamp(0.0, max_scroll);
        let target = x - inner.x + scroll;
        let index = tinshell_ui::layout_index_at_x(&layout, raw, target);
        drop(cr);
        drop(surface);
        Some(index)
    }

    /// Place the text popover caret under a pointer press and anchor a drag.
    pub fn text_pointer_press(&mut self, x: f64, width: f64, height: f64) -> bool {
        let Some(index) = self.text_popover_index_at(x, width, height) else {
            return false;
        };
        if let Some(popover) = self.text_popover.as_mut() {
            popover.input.begin_pointer_selection(index);
        }
        true
    }

    /// Extend the text popover selection drag to pointer x.
    pub fn text_pointer_drag(&mut self, x: f64, width: f64, height: f64) -> bool {
        let Some(index) = self.text_popover_index_at(x, width, height) else {
            return false;
        };
        if let Some(popover) = self.text_popover.as_mut() {
            popover.input.extend_pointer_selection(index);
        }
        true
    }

    /// Character boundary under pointer x in the text popover entry.
    pub fn text_popover_index_at_x(&self, x: f64, width: f64, height: f64) -> Option<usize> {
        self.text_popover_index_at(x, width, height)
    }

    /// Surface x of one character boundary in the text popover entry.
    pub fn text_popover_caret_x(&self, width: f64, height: f64, index: usize) -> Option<f64> {
        let popover = self.text_popover.as_ref()?;
        let inner = self.text_popover_inner(width, height)?;
        let raw = popover.input.text();
        if raw.is_empty() {
            return Some(inner.x);
        }
        let mut style =
            tinshell_draw::TextStyle::new(13.0, tinshell_draw::Paint::new(1.0, 1.0, 1.0, 1.0));
        style.family = tinshell_ui::UiStyle::builtin().font_family;
        style.weight = tinshell_draw::TextStyleWeight::Normal;
        let (surface, cr) = tinshell_draw::Canvas::new_surface(1, 1).ok()?;
        let canvas = tinshell_draw::Canvas::new(&cr);
        let layout = canvas.pango_layout_logical(raw, &style);
        let metrics = canvas.layout_metrics(&layout);
        let text_width = metrics.logical_width;
        let measure_prefix = |count: usize| -> f64 {
            if count == 0 {
                0.0
            } else {
                let prefix: String = raw.chars().take(count).collect();
                canvas
                    .layout_metrics(&canvas.pango_layout_logical(&prefix, &style))
                    .logical_width
            }
        };
        let cursor = popover.input.cursor().min(raw.chars().count());
        let caret_offset = measure_prefix(cursor);
        let max_scroll = (text_width + 2.0 - inner.width).max(0.0);
        let scroll = (caret_offset + 2.0 - inner.width).clamp(0.0, max_scroll);
        let result = inner.x - scroll + measure_prefix(index.min(raw.chars().count()));
        drop(cr);
        drop(surface);
        Some(result)
    }

    pub fn pointer_leave(&mut self) {
        self.hovered = None;
        self.clear_tooltip();
    }

    /// Pan the leading tool row by a raw wheel delta in logical pixels.
    pub fn scroll_tools(&mut self, delta_y: f64, window_width: f64) {
        if self.loading {
            return;
        }
        let (_, max) = crate::layout::clamp_tools_scroll(self.tools_scroll, window_width);
        let next = (self.tools_scroll + delta_y).clamp(0.0, max);
        if next != self.tools_scroll {
            self.clear_tooltip();
        }
        self.tools_scroll = next;
    }

    /// Feed one axis input to the tool row. Wheel input stays stepwise while
    /// touchpad input samples velocity for a kinetic glide.
    pub fn flick_scroll_tools(
        &mut self,
        dx: f64,
        dy: f64,
        source: ScrollSource,
        stop: bool,
        timestamp_ms: u64,
        window_width: f64,
    ) -> bool {
        if self.loading {
            return false;
        }
        self.flick.input(dx, dy, source, stop, timestamp_ms);
        if dy != 0.0 {
            self.scroll_tools(dy, window_width);
            true
        } else {
            false
        }
    }

    /// Cancel an active kinetic glide on the tool row.
    pub fn cancel_flick(&mut self) {
        self.flick.cancel();
    }

    /// Advance one kinetic frame against the tool row clamp.
    pub fn advance_flick(&mut self, now_ms: u64, window_width: f64) -> bool {
        if !self.flick.is_active() {
            return false;
        }
        let (_, max) = crate::layout::clamp_tools_scroll(self.tools_scroll, window_width);
        let mut offset = self.tools_scroll.clamp(0.0, max);
        let before = offset;
        let _ = self.flick.advance(now_ms as f64, |_dx, dy| {
            let next = (offset + dy).clamp(0.0, max);
            let applied = next - offset;
            offset = next;
            (0.0, applied)
        });
        if (offset - before).abs() <= f64::EPSILON {
            return false;
        }
        self.clear_tooltip();
        self.tools_scroll = offset;
        true
    }

    /// Next kinetic frame or gesture-release deadline for the tool row.
    pub fn flick_deadline_ms(&self, now_ms: u64) -> Option<u64> {
        self.flick
            .next_deadline_ms(now_ms as f64, 60.0)
            .map(|deadline| deadline.ceil().max(now_ms as f64) as u64)
    }

    /// Press at a window-local point.
    pub fn pointer_down(&mut self, x: f64, y: f64, width: f64, height: f64) -> Option<WidgetId> {
        if self.loading {
            return None;
        }
        self.clear_tooltip();
        let map = self.hit_map(width, height);
        let point = tinshell_draw::Point::new(x, y);
        let target = map.hit(point);
        self.pressed = target;
        self.focused = map.resolve_focus(target);
        if target == Some(crate::layout::ids::TEXT_ENTRY) {
            self.text_pointer_press(x, width, height);
        }
        target
    }

    /// Release at a window-local point; returns the clicked control.
    pub fn pointer_up(&mut self, x: f64, y: f64, width: f64, height: f64) -> Option<WidgetId> {
        if self.loading {
            self.pressed = None;
            return None;
        }
        let map = self.hit_map(width, height);
        let target = map.hit(tinshell_draw::Point::new(x, y));
        let pressed = self.pressed.take();
        match (pressed, target) {
            (Some(pressed), Some(released)) if pressed == released => Some(released),
            _ => None,
        }
    }

    fn popover_open(&self) -> bool {
        self.colour_popover_open || self.width_popover_open || self.text_popover.is_some()
    }

    fn open_colour_popover(&mut self) {
        self.colour_popover_open = true;
        self.closing_colour_popover = None;
        self.colour_popover_fade = tinshell_ui::PopupFade::opening(self.clock_ms);
    }

    fn close_colour_popover(&mut self) {
        if self.colour_popover_open {
            self.colour_popover_open = false;
            self.closing_colour_popover = Some(ClosingColourPopover {
                chips: self.recent_chips.clone(),
                fade: tinshell_ui::PopupFade::closing(self.clock_ms),
            });
        }
    }

    fn discard_colour_popover(&mut self) {
        self.colour_popover_open = false;
        self.colour_popover_fade = tinshell_ui::PopupFade::open();
        self.closing_colour_popover = None;
    }

    fn is_popover_widget(id: WidgetId) -> bool {
        id == crate::layout::ids::POPOVER_BLOCK
            || id == crate::layout::ids::CUSTOM_COLOUR
            || id == crate::layout::ids::WIDTH_SLIDER
            || id == crate::layout::ids::TEXT_ENTRY
            || crate::layout::ids::chip_index(id).is_some()
    }

    /// Close every popover, committing a pending slider width.
    pub fn close_popovers(&mut self, config: &mut ConfigStore) {
        if self.loading {
            self.discard_colour_popover();
            self.width_popover_open = false;
            self.text_popover = None;
            return;
        }
        if self.width_popover_open {
            self.width_popover_open = false;
            let _ = self.commit_width(config);
        }
        self.close_colour_popover();
        self.text_popover = None;
    }

    fn commit_width(&mut self, config: &mut ConfigStore) -> Result<(), String> {
        if self.width_live == self.width_saved {
            return Ok(());
        }
        config
            .set("tools.lineWidth", json!(self.width_live))
            .map_err(|error| error.to_string())?;
        self.width_saved = self.width_live;
        Ok(())
    }

    /// Change the live width while the slider is dragged.
    pub fn set_width_live(&mut self, width: i32, config: &mut ConfigStore) {
        if self.loading {
            return;
        }
        let value = width.clamp(1, 24);
        if value == self.width_live {
            return;
        }
        self.width_live = value;
        self.touch_session();
        config.set_live("tools.lineWidth", json!(value));
    }

    /// Update the slider from a window-local pointer x.
    pub fn drag_width_slider(
        &mut self,
        window_x: f64,
        window_width: f64,
        window_height: f64,
        config: &mut ConfigStore,
    ) {
        if self.loading {
            return;
        }
        let popovers = self.popover_layout(window_width, window_height);
        let Some(width_box) = popovers.width else {
            return;
        };
        let inner_x = width_box.rect.x + crate::layout::POPOVER_BORDER + crate::layout::POPOVER_PAD;
        let scale_width = crate::layout::POPOVER_WIDTH - 30.0;
        let value = width_from_slider_x(inner_x, scale_width, window_x);
        self.set_width_live(value, config);
    }

    /// x position of the slider knob for the current width.
    pub fn slider_x(&self, window_width: f64, window_height: f64) -> Option<f64> {
        let popovers = self.popover_layout(window_width, window_height);
        let width_box = popovers.width?;
        let inner_x = width_box.rect.x + crate::layout::POPOVER_BORDER + crate::layout::POPOVER_PAD;
        Some(slider_x_for_width(
            inner_x,
            crate::layout::POPOVER_WIDTH - 30.0,
            self.width_live,
        ))
    }

    /// Apply a control click. Popover clicks stay inside the editor; header
    /// actions are returned for the app to run.
    pub fn click_control(
        &mut self,
        id: WidgetId,
        config: &mut ConfigStore,
        state: &mut AnnotateState,
    ) -> EditorAction {
        use crate::layout::ids;
        if self.loading {
            return EditorAction::None;
        }
        if self.popover_open() && !Self::is_popover_widget(id) && id != ids::CANVAS {
            self.close_popovers(config);
            return EditorAction::None;
        }
        if id == ids::POPOVER_BLOCK {
            return EditorAction::None;
        }
        if let Some(index) = ids::chip_index(id) {
            if let Some(colour) = self.recent_chips.get(index).cloned() {
                self.set_colour(colour.clone());
                state.remember_colour(config, &colour);
                self.close_colour_popover();
                return EditorAction::ColourSelected(colour);
            }
            return EditorAction::None;
        }
        if id == ids::CUSTOM_COLOUR {
            self.close_colour_popover();
            return EditorAction::PickCustomColour;
        }
        if id == ids::WIDTH_SLIDER {
            return EditorAction::None;
        }
        if id == ids::TEXT_ENTRY {
            self.focused = Some(id);
            return EditorAction::None;
        }
        if self.popover_open()
            && id != ids::COLOUR_WELL
            && id != ids::WIDTH
            && id != ids::SAVE
            && id != ids::SAVE_AS
            && id != ids::COPY
        {
            self.close_popovers(config);
            return EditorAction::None;
        }
        match id {
            ids::FREEHAND => {
                self.close_popovers(config);
                self.toggle_tool(ToolMode::Freehand);
            }
            ids::HIGHLIGHT => {
                self.close_popovers(config);
                self.toggle_tool(ToolMode::Highlight);
            }
            ids::ARROW => {
                self.close_popovers(config);
                self.toggle_tool(ToolMode::Arrow);
            }
            ids::RECT => {
                self.close_popovers(config);
                self.toggle_tool(ToolMode::Rect);
            }
            ids::ELLIPSE => {
                self.close_popovers(config);
                self.toggle_tool(ToolMode::Ellipse);
            }
            ids::TEXT => {
                self.close_popovers(config);
                self.toggle_tool(ToolMode::Text);
            }
            ids::COLOUR_WELL => {
                if self.width_popover_open {
                    self.width_popover_open = false;
                    let _ = self.commit_width(config);
                }
                if self.colour_popover_open {
                    self.close_colour_popover();
                } else {
                    self.open_colour_popover();
                    self.refresh_recent(state, config);
                }
            }
            ids::WIDTH => {
                self.close_colour_popover();
                self.width_popover_open = !self.width_popover_open;
                if self.width_popover_open {
                    let value = AnnotateConfig::from_store(config)
                        .line_width
                        .round()
                        .clamp(1.0, 24.0) as i32;
                    self.width_live = value;
                } else {
                    let _ = self.commit_width(config);
                }
            }
            ids::UNDO => {
                self.close_popovers(config);
                self.undo();
            }
            ids::REDO => {
                self.close_popovers(config);
                self.redo();
            }
            ids::CLEAR => {
                self.close_popovers(config);
                self.clear_all();
            }
            ids::COPY => {
                self.close_popovers(config);
                return EditorAction::Copy;
            }
            ids::SAVE_AS => {
                self.close_popovers(config);
                return EditorAction::SaveAs;
            }
            ids::SAVE => {
                self.close_popovers(config);
                return EditorAction::Save;
            }
            ids::STATUS_NAME => {
                self.close_popovers(config);
                return EditorAction::PickFile;
            }
            ids::STATUS => return EditorAction::None,
            _ => {}
        }
        EditorAction::None
    }

    /// Record a colour picked from the custom dialog.
    pub fn apply_custom_colour(
        &mut self,
        colour: impl Into<String>,
        config: &mut ConfigStore,
        state: &mut AnnotateState,
    ) {
        if self.loading {
            return;
        }
        let colour = colour.into();
        self.set_colour(colour.clone());
        state.remember_colour(config, &colour);
        self.refresh_recent(state, config);
        self.close_colour_popover();
    }

    pub fn is_typing(&self) -> bool {
        self.text_popover.is_some()
    }

    pub(crate) fn push_stroke(&mut self, stroke: Stroke) {
        if self.loading {
            return;
        }
        self.history.push(HistoryEntry::Stroke(stroke.clone()));
        self.strokes.push(stroke);
        self.mark_drawn();
        self.touch_session();
    }

    /// Start a canvas drag gesture.
    pub fn drag_begin(
        &mut self,
        window_x: f64,
        window_y: f64,
        width: f64,
        height: f64,
        config: &ConfigStore,
    ) {
        if self.loading
            || self.image.is_none()
            || matches!(self.mode, ToolMode::Text | ToolMode::Cursor)
        {
            return;
        }
        let body = self.layout(width, height).body;
        let Some(image) = &self.image else {
            return;
        };
        let Some(point) = window_to_image(image.width(), image.height(), body, window_x, window_y)
        else {
            return;
        };
        self.dragged_this_press = true;
        self.drag = Some(DragState {
            last_start: (window_x, window_y),
        });
        let line_width = AnnotateConfig::from_store(config).line_width;
        let stroke = match self.mode {
            ToolMode::Freehand | ToolMode::Highlight => Stroke::Freehand {
                colour: self.colour.clone(),
                width: line_width,
                points: vec![point],
                highlighter: self.mode == ToolMode::Highlight,
            },
            ToolMode::Arrow => Stroke::Arrow {
                colour: self.colour.clone(),
                width: line_width,
                from: point,
                to: point,
            },
            ToolMode::Rect | ToolMode::Ellipse => Stroke::Rect {
                colour: self.colour.clone(),
                width: line_width,
                from: point,
                to: point,
                ellipse: self.mode == ToolMode::Ellipse,
            },
            ToolMode::Text | ToolMode::Cursor => return,
        };
        self.push_stroke(stroke);
    }

    /// Update the active drag stroke to a window-local pointer point.
    pub fn drag_to(&mut self, window_x: f64, window_y: f64, width: f64, height: f64) {
        if self.loading {
            return;
        }
        let Some(drag) = self.drag else {
            return;
        };
        self.drag_update(
            window_x - drag.last_start.0,
            window_y - drag.last_start.1,
            width,
            height,
        );
    }

    /// Update the active drag stroke from the press origin plus offset.
    pub fn drag_update(&mut self, dx: f64, dy: f64, width: f64, height: f64) {
        if self.loading
            || self.image.is_none()
            || matches!(self.mode, ToolMode::Text | ToolMode::Cursor)
        {
            return;
        }
        let Some(drag) = self.drag else {
            return;
        };
        let body = self.layout(width, height).body;
        let Some(image) = &self.image else {
            return;
        };
        let Some(current) = window_to_image(
            image.width(),
            image.height(),
            body,
            drag.last_start.0 + dx,
            drag.last_start.1 + dy,
        ) else {
            return;
        };
        let Some(last) = self.strokes.last_mut() else {
            return;
        };
        match last {
            Stroke::Freehand { points, .. } => {
                points.push(current);
            }
            Stroke::Arrow { to, .. } => {
                *to = current;
            }
            Stroke::Rect { to, .. } => {
                *to = current;
            }
            Stroke::Text { .. } => {}
        }
        if let Some(live) = self.strokes.last().cloned()
            && let Some(HistoryEntry::Stroke(snapshot)) = self.history.last_mut()
        {
            *snapshot = live;
        }
        self.touch_session();
    }

    pub fn drag_end(&mut self) {
        self.drag = None;
    }

    pub fn click_pressed(&mut self) {
        if self.loading {
            return;
        }
        self.dragged_this_press = false;
    }

    /// Finish a canvas click release and place single dots or open text entry.
    pub fn click_released(
        &mut self,
        window_x: f64,
        window_y: f64,
        width: f64,
        height: f64,
        config: &mut ConfigStore,
    ) {
        if self.loading || self.image.is_none() {
            return;
        }
        if self.colour_popover_open || self.width_popover_open {
            self.close_popovers(config);
            return;
        }
        if self.dragged_this_press {
            return;
        }
        let body = self.layout(width, height).body;
        let Some(image) = &self.image else {
            return;
        };
        let Some(point) = window_to_image(image.width(), image.height(), body, window_x, window_y)
        else {
            return;
        };
        match self.mode {
            ToolMode::Text => {
                self.text_popover = Some(TextPopover::new((window_x, window_y), point));
            }
            ToolMode::Freehand | ToolMode::Highlight => {
                let line_width = AnnotateConfig::from_store(config).line_width;
                let stroke = Stroke::Freehand {
                    colour: self.colour.clone(),
                    width: line_width,
                    points: vec![point],
                    highlighter: self.mode == ToolMode::Highlight,
                };
                self.push_stroke(stroke);
            }
            ToolMode::Arrow | ToolMode::Rect | ToolMode::Ellipse | ToolMode::Cursor => {}
        }
    }

    /// Push one character into the open text entry.
    pub fn text_push_char(&mut self, ch: char) {
        if self.loading {
            return;
        }
        if let Some(popover) = &mut self.text_popover {
            popover.input.insert_char(ch);
        }
    }

    /// Push committed multi-character text into the open text entry.
    pub fn text_push_str(&mut self, text: &str) {
        if self.loading {
            return;
        }
        if let Some(popover) = &mut self.text_popover {
            popover.input.insert_text(text);
        }
    }

    /// Remove the last character from the open text entry.
    pub fn text_backspace(&mut self) {
        if self.loading {
            return;
        }
        if let Some(popover) = &mut self.text_popover {
            popover.input.backspace();
        }
    }

    /// Commit the text entry as a text stroke when non-empty.
    pub fn commit_text(&mut self, config: &ConfigStore) {
        if self.loading {
            return;
        }
        let Some(popover) = self.text_popover.take() else {
            return;
        };
        let text = popover.input.text().trim().to_string();
        if text.is_empty() {
            return;
        }
        let values = AnnotateConfig::from_store(config);
        self.push_stroke(Stroke::Text {
            colour: self.colour.clone(),
            width: values.line_width,
            pos: popover.img_pos,
            text,
            font_size: values.font_size,
        });
    }

    /// Dismiss the text popover without adding a stroke.
    pub fn cancel_text(&mut self) {
        self.text_popover = None;
    }

    /// Handle one key press. Returns a save or copy action for the app.
    pub fn key_down(
        &mut self,
        key: Key,
        modifiers: Modifiers,
        config: &mut ConfigStore,
    ) -> KeyCommand {
        if self.loading {
            return KeyCommand::None;
        }
        self.clear_tooltip();
        if self.text_popover.is_some() {
            match key {
                Key::Enter => {
                    self.commit_text(config);
                    return KeyCommand::None;
                }
                Key::Escape => {
                    self.cancel_text();
                    return KeyCommand::None;
                }
                _ => {
                    if let Some(popover) = &mut self.text_popover {
                        let mut clipboard = tinshell_ui::SystemTextClipboard;
                        popover
                            .input
                            .handle_key_with_clipboard(&key, &modifiers, &mut clipboard);
                    }
                    return KeyCommand::None;
                }
            }
        }
        if key == Key::Escape {
            if self.colour_popover_open || self.width_popover_open {
                self.close_popovers(config);
            } else if self.text_popover.is_some() {
                self.cancel_text();
            } else {
                self.mode = ToolMode::Cursor;
            }
            return KeyCommand::None;
        }
        let lower = match key {
            Key::Character(ch) => Some(ch.to_ascii_lowercase()),
            _ => None,
        };
        if modifiers.ctrl && lower.is_some() {
            let letter = lower.unwrap_or('\0');
            match (letter, modifiers.shift) {
                ('z', true) => self.redo(),
                ('z', false) => self.undo(),
                ('s', true) => return KeyCommand::SaveAs,
                ('s', false) => return KeyCommand::Save,
                ('c', false) => return KeyCommand::Copy,
                ('v', false) => return KeyCommand::Paste,
                _ => {}
            }
            return KeyCommand::None;
        }
        if self.text_popover.is_some() {
            return KeyCommand::None;
        }
        if modifiers.ctrl || modifiers.alt || modifiers.shift || modifiers.super_key {
            return KeyCommand::None;
        }
        let mode = match key {
            Key::Character('p') => Some(ToolMode::Freehand),
            Key::Character('h') => Some(ToolMode::Highlight),
            Key::Character('a') => Some(ToolMode::Arrow),
            Key::Character('r') => Some(ToolMode::Rect),
            Key::Character('e') => Some(ToolMode::Ellipse),
            Key::Character('t') => Some(ToolMode::Text),
            _ => None,
        };
        if let Some(mode) = mode {
            self.set_mode(mode);
        }
        KeyCommand::None
    }

    /// Save the newest image and strokes to the working path or derived path.
    pub fn save(&mut self, config: &ConfigStore, effects: &dyn SideEffects) -> SaveResult {
        if self.loading {
            return SaveResult::error("image is loading");
        }
        let Some(image) = &self.image else {
            return SaveResult::error("no image loaded");
        };
        let suffix = AnnotateConfig::from_store(config).suffix;
        let path = self
            .working_path
            .clone()
            .unwrap_or_else(|| export_path_for(&image.path, &suffix, image.animation.is_some()));
        self.write_composite(&path, config, effects)
    }

    /// Save the composite to an explicit destination and adopt it.
    pub fn save_as(
        &mut self,
        path: PathBuf,
        config: &ConfigStore,
        effects: &dyn SideEffects,
    ) -> SaveResult {
        if self.loading {
            return SaveResult::error("image is loading");
        }
        let result = self.write_composite(&path, config, effects);
        if result.ok {
            let title = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            self.title_base = title.clone();
            self.frame.set_title(title);
        }
        result
    }

    fn write_composite(
        &mut self,
        path: &Path,
        config: &ConfigStore,
        effects: &dyn SideEffects,
    ) -> SaveResult {
        let Some(image) = &self.image else {
            return SaveResult::error("no image loaded");
        };
        let is_gif = path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("gif"));
        if is_gif {
            let bytes = match encode_gif(&image.surface, image.animation.as_ref(), &self.strokes) {
                Ok(bytes) => bytes,
                Err(error) => return SaveResult::error(error),
            };
            if let Err(error) = std::fs::write(path, bytes) {
                return SaveResult::error(format!("io failed: {error}"));
            }
        } else {
            let composite = match render_composite(&image.surface, &self.strokes) {
                Ok(surface) => surface,
                Err(error) => return SaveResult::error(error.to_string()),
            };
            if let Err(error) = write_png(&composite, path) {
                return SaveResult::error(error.to_string());
            }
        }
        self.working_path = Some(path.to_path_buf());
        self.dirty = false;
        self.sync_status();
        effects.notify_saved(path);
        if AnnotateConfig::from_store(config).copy_to_clipboard {
            effects.copy_text(&path.to_string_lossy());
        }
        SaveResult::ok(Some(path.to_path_buf()))
    }

    /// Put the annotated image on the clipboard through a scratch file in
    /// its natural format: animated GIF when the document carries frames,
    /// otherwise PNG.
    pub fn copy_image(&mut self, paths: &Paths, effects: &dyn SideEffects) -> SaveResult {
        if self.loading {
            return SaveResult::error("image is loading");
        }
        let Some(image) = &self.image else {
            return SaveResult::error("no image loaded");
        };
        if image.animation.is_some() {
            let bytes = match encode_gif(&image.surface, image.animation.as_ref(), &self.strokes) {
                Ok(bytes) => bytes,
                Err(error) => {
                    self.set_flash("copy failed");
                    return SaveResult::error(error);
                }
            };
            let scratch = paths.runtime_home.join("annotate-copy.gif");
            if let Err(error) = std::fs::write(&scratch, bytes) {
                self.set_flash("copy failed");
                return SaveResult::error(format!("io failed: {error}"));
            }
            effects.copy_image_file_mime(&scratch, "image/gif");
            self.set_flash("copied");
            return SaveResult::ok(None);
        }
        let composite = match render_composite(&image.surface, &self.strokes) {
            Ok(surface) => surface,
            Err(error) => {
                self.set_flash("copy failed");
                return SaveResult::error(error.to_string());
            }
        };
        let scratch = paths.runtime_home.join("annotate-copy.png");
        if let Err(error) = write_png(&composite, &scratch) {
            self.set_flash("copy failed");
            return SaveResult::error(error.to_string());
        }
        effects.copy_image_file_mime(&scratch, "image/png");
        self.set_flash("copied");
        SaveResult::ok(None)
    }

    /// Tear down this window before destroying it. Idempotent.
    pub fn teardown(&mut self, config: &mut ConfigStore) {
        if self.torn_down {
            return;
        }
        self.torn_down = true;
        let _ = self.commit_width(config);
        self.discard_colour_popover();
        self.colour_popover_frost = None;
        self.width_popover_open = false;
        self.text_popover = None;
        self.image = None;
        self.source_path = None;
        self.clear_tooltip();
        self.reset_animation();
        self.canvas_overlay = None;
        self.header_cache = None;
        self.status_cache = None;
        self.loading = false;
        self.loading_frame = 0;
        self.reset_history();
        self.frame.destroy();
    }

    /// Fit scale for the current image and canvas size.
    pub fn fit_scale_for(&self, width: f64, height: f64) -> f64 {
        self.fit_scale_in(self.layout(width, height).body)
    }

    pub(crate) fn fit_scale_in(&self, body: tinshell_draw::Rect) -> f64 {
        let Some(image) = &self.image else {
            return 1.0;
        };
        let transform = fit_transform(image.width(), image.height(), body);
        if transform.scale > 0.0 {
            transform.scale
        } else {
            1.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::SideEffects;
    use crate::state::AnnotateState;
    use std::cell::RefCell;
    use std::rc::Rc;
    use tinshell_ui::{HeadlessSurface, Paint, Rect, RenderTarget};

    #[derive(Default)]
    struct Recorded {
        notified: Vec<PathBuf>,
        copied_images: Vec<PathBuf>,
        copied_mimes: Vec<String>,
        copied_texts: Vec<String>,
    }

    struct FakeEffects(Rc<RefCell<Recorded>>);

    impl SideEffects for FakeEffects {
        fn notify_saved(&self, path: &Path) {
            self.0.borrow_mut().notified.push(path.to_path_buf());
        }

        fn copy_image_file(&self, path: &Path) {
            self.0.borrow_mut().copied_images.push(path.to_path_buf());
        }

        fn copy_image_file_mime(&self, path: &Path, mime: &str) {
            self.0.borrow_mut().copied_mimes.push(mime.to_string());
            self.copy_image_file(path);
        }

        fn copy_text(&self, text: &str) {
            self.0.borrow_mut().copied_texts.push(text.to_string());
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-annotate-editor-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn env_paths(dir: &Path) -> Paths {
        let env = tinshell_paths::MapEnv::new()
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
            );
        std::fs::create_dir_all(dir.join("runtime")).unwrap();
        Paths::resolve(&env).unwrap()
    }

    fn fixture_png(dir: &Path, name: &str, width: f64, height: f64) -> PathBuf {
        let bytes = HeadlessSurface::render_png(RenderTarget::new(width, height, 1.0), |canvas| {
            canvas.fill_rect(
                Rect::new(0.0, 0.0, width, height),
                Paint::from_rgb8(30, 60, 90, 1.0),
            );
        })
        .unwrap();
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn fixture_gif(
        dir: &Path,
        name: &str,
        frames: &[([u8; 4], u32)],
        loop_count: Option<u16>,
    ) -> PathBuf {
        let mut bytes = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
            match loop_count {
                Some(0) => encoder
                    .set_repeat(image::codecs::gif::Repeat::Infinite)
                    .unwrap(),
                Some(count) => encoder
                    .set_repeat(image::codecs::gif::Repeat::Finite(count))
                    .unwrap(),
                None => {}
            }
            for (colour, delay_ms) in frames {
                let image = image::RgbaImage::from_pixel(4, 4, image::Rgba(*colour));
                encoder
                    .encode_frame(image::Frame::from_parts(
                        image,
                        0,
                        0,
                        image::Delay::from_numer_denom_ms(*delay_ms, 1),
                    ))
                    .unwrap();
            }
        }
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn set_up(name: &str) -> (PathBuf, Paths, ConfigStore, AnnotateState) {
        let dir = scratch(name);
        let paths = env_paths(&dir);
        let config = crate::config::open(&paths);
        let state = AnnotateState::for_paths(&paths);
        (dir, paths, config, state)
    }

    #[test]
    fn load_reports_missing_and_corrupt_files_and_clears_on_none() {
        let (dir, _paths, config, mut state) = set_up("load");
        let mut editor = EditorWindow::new(1, &config, &mut state);
        let missing = dir.join("missing.png");
        editor.load(Some(&missing));
        assert_eq!(
            editor.status_text(),
            format!("error: file not found: {}", missing.display())
        );
        assert!(editor.image.is_none());
        let bad = dir.join("bad.png");
        std::fs::write(&bad, b"not a png").unwrap();
        editor.load(Some(&bad));
        assert!(
            editor
                .status_text()
                .starts_with("error: cannot load image:")
        );
        let good = fixture_png(&dir, "shot.png", 40.0, 20.0);
        editor.load(Some(&good));
        assert!(editor.image.is_some());
        assert_eq!(editor.title(), "shot.png");
        assert_eq!(editor.status_text(), "100%  ·  shot.png");
        editor.load(None);
        assert!(editor.image.is_none());
        assert_eq!(editor.title(), "annotate");
        assert_eq!(editor.status_text(), "no image");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn undo_redo_and_clear_follow_stack_semantics() {
        let (dir, _paths, config, mut state) = set_up("undo");
        let image = fixture_png(&dir, "shot.png", 40.0, 20.0);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        editor.load(Some(&image));
        assert!(!editor.can_undo());
        assert!(!editor.can_redo());
        editor.drag_begin(10.0, 60.0, 630.0, 450.0, &config);
        editor.drag_update(10.0, 4.0, 630.0, 450.0);
        editor.drag_end();
        assert_eq!(editor.strokes.len(), 1);
        assert!(editor.dirty);
        editor.undo();
        assert!(editor.strokes.is_empty());
        assert!(editor.redo_depth() == 1);
        assert!(!editor.dirty);
        editor.redo();
        assert_eq!(editor.strokes.len(), 1);
        assert!(editor.dirty);
        assert_eq!(editor.redo_depth(), 0);
        editor.clear_all();
        assert!(editor.strokes.is_empty());
        assert!(!editor.dirty);
        editor.clear_all();
        assert!(editor.strokes.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn drag_builds_each_stroke_type_and_ignores_text_tool() {
        let (dir, _paths, config, mut state) = set_up("drag");
        let image = fixture_png(&dir, "shot.png", 40.0, 20.0);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        editor.load(Some(&image));
        editor.set_mode(ToolMode::Freehand);
        editor.drag_begin(100.0, 100.0, 630.0, 450.0, &config);
        editor.drag_update(20.0, 10.0, 630.0, 450.0);
        editor.drag_end();
        match &editor.strokes[0] {
            Stroke::Freehand { points, .. } => assert_eq!(points.len(), 2),
            other => panic!("expected freehand, got {other:?}"),
        }
        editor.set_mode(ToolMode::Highlight);
        editor.drag_begin(100.0, 100.0, 630.0, 450.0, &config);
        editor.drag_end();
        match &editor.strokes[1] {
            Stroke::Freehand { highlighter, .. } => assert!(*highlighter),
            other => panic!("expected highlighter, got {other:?}"),
        }
        editor.set_mode(ToolMode::Arrow);
        editor.drag_begin(100.0, 100.0, 630.0, 450.0, &config);
        editor.drag_update(30.0, 0.0, 630.0, 450.0);
        editor.drag_end();
        assert!(matches!(editor.strokes[2], Stroke::Arrow { .. }));
        editor.set_mode(ToolMode::Ellipse);
        editor.drag_begin(120.0, 120.0, 630.0, 450.0, &config);
        editor.drag_update(30.0, 20.0, 630.0, 450.0);
        editor.drag_end();
        match &editor.strokes[3] {
            Stroke::Rect { ellipse, .. } => assert!(*ellipse),
            other => panic!("expected ellipse, got {other:?}"),
        }
        editor.set_mode(ToolMode::Text);
        let count = editor.strokes.len();
        editor.drag_begin(120.0, 120.0, 630.0, 450.0, &config);
        editor.drag_update(30.0, 20.0, 630.0, 450.0);
        assert_eq!(editor.strokes.len(), count);
        editor.drag_end();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn click_release_places_dots_and_opens_commits_and_cancels_text() {
        let (dir, _paths, mut config, mut state) = set_up("click");
        let image = fixture_png(&dir, "shot.png", 40.0, 20.0);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        editor.load(Some(&image));
        editor.click_pressed();
        editor.click_released(300.0, 200.0, 630.0, 450.0, &mut config);
        assert_eq!(editor.strokes.len(), 1);
        editor.set_mode(ToolMode::Text);
        editor.click_pressed();
        editor.click_released(300.0, 200.0, 630.0, 450.0, &mut config);
        assert!(editor.text_popover.is_some());
        assert!(editor.is_typing());
        editor.text_push_char('h');
        editor.text_push_char('i');
        editor.text_backspace();
        editor.text_push_char('!');
        editor.key_down(Key::Character('p'), Modifiers::default(), &mut config);
        assert_eq!(editor.mode, ToolMode::Text);
        assert_eq!(editor.text_popover.as_ref().unwrap().input.text(), "h!p");
        editor.key_down(Key::Enter, Modifiers::default(), &mut config);
        assert!(editor.text_popover.is_none());
        match editor.strokes.last().unwrap() {
            Stroke::Text { text, .. } => assert_eq!(text, "h!p"),
            other => panic!("expected text, got {other:?}"),
        }
        editor.click_pressed();
        editor.click_released(300.0, 200.0, 630.0, 450.0, &mut config);
        editor.key_down(Key::Escape, Modifiers::default(), &mut config);
        assert!(editor.text_popover.is_none());
        let count = editor.strokes.len();
        editor.click_pressed();
        editor.click_released(300.0, 200.0, 630.0, 450.0, &mut config);
        editor.text_push_char(' ');
        editor.key_down(Key::Enter, Modifiers::default(), &mut config);
        assert_eq!(editor.strokes.len(), count);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn text_popover_word_editing_and_selection_handle_control_keys() {
        let (dir, _paths, mut config, mut state) = set_up("popover-word-edit");
        let image = fixture_png(&dir, "shot.png", 40.0, 20.0);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        editor.load(Some(&image));
        editor.set_mode(ToolMode::Text);
        editor.click_pressed();
        editor.click_released(300.0, 200.0, 630.0, 450.0, &mut config);
        assert!(editor.text_popover.is_some());
        for ch in "alpha beta".chars() {
            editor.key_down(Key::Character(ch), Modifiers::default(), &mut config);
        }
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        editor.key_down(Key::Backspace, ctrl, &mut config);
        assert_eq!(editor.text_popover.as_ref().unwrap().input.text(), "alpha ");
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        editor.key_down(Key::Left, shift, &mut config);
        assert_eq!(
            editor.text_popover.as_ref().unwrap().input.selection(),
            Some((5, 6))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn key_bindings_run_shortcuts_and_tool_letters_only_without_modifiers() {
        let (dir, _paths, mut config, mut state) = set_up("keys");
        let mut editor = EditorWindow::new(1, &config, &mut state);
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        let ctrl_shift = Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::default()
        };
        let _ = fixture_png(&dir, "shot.png", 40.0, 20.0);
        editor.set_mode(ToolMode::Arrow);
        editor.key_down(Key::Character('p'), Modifiers::default(), &mut config);
        assert_eq!(editor.mode, ToolMode::Freehand);
        editor.key_down(Key::Character('H'), Modifiers::default(), &mut config);
        assert_eq!(editor.mode, ToolMode::Freehand);
        editor.key_down(Key::Character('h'), Modifiers::default(), &mut config);
        assert_eq!(editor.mode, ToolMode::Highlight);
        editor.key_down(Key::Character('e'), Modifiers::default(), &mut config);
        assert_eq!(editor.mode, ToolMode::Ellipse);
        assert_eq!(
            editor.key_down(Key::Character('s'), ctrl, &mut config),
            KeyCommand::Save
        );
        assert_eq!(
            editor.key_down(Key::Character('S'), ctrl_shift, &mut config),
            KeyCommand::SaveAs
        );
        assert_eq!(
            editor.key_down(Key::Character('c'), ctrl, &mut config),
            KeyCommand::Copy
        );
        assert_eq!(
            editor.key_down(Key::Character('v'), ctrl, &mut config),
            KeyCommand::Paste
        );
        editor.push_stroke(Stroke::Arrow {
            colour: "#fff".into(),
            width: 1.0,
            from: [0.0, 0.0],
            to: [1.0, 1.0],
        });
        editor.key_down(Key::Character('z'), ctrl, &mut config);
        assert!(editor.strokes.is_empty());
        editor.key_down(Key::Character('Z'), ctrl_shift, &mut config);
        assert_eq!(editor.strokes.len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pasted_image_surface_replaces_document_and_clears_history() {
        let (dir, _paths, config, mut state) = set_up("paste-memory");
        let image = fixture_png(&dir, "shot.png", 40.0, 20.0);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        editor.load(Some(&image));
        editor.push_stroke(Stroke::Arrow {
            colour: "#fff".into(),
            width: 1.0,
            from: [0.0, 0.0],
            to: [1.0, 1.0],
        });
        let surface = HeadlessSurface::render(RenderTarget::new(12.0, 8.0, 1.0), |canvas| {
            canvas.fill_rect(
                Rect::new(0.0, 0.0, 12.0, 8.0),
                Paint::from_rgb8(20, 40, 60, 1.0),
            );
        })
        .unwrap();
        editor.load_pasted_image(surface, "pasted-image.png");
        assert!(editor.in_memory);
        assert_eq!(editor.title(), "pasted-image.png");
        assert_eq!(editor.image.as_ref().unwrap().width(), 12.0);
        assert_eq!(editor.image.as_ref().unwrap().height(), 8.0);
        assert!(editor.source_path.is_none());
        assert!(editor.working_path.is_none());
        assert!(editor.strokes.is_empty());
        assert!(editor.redo_stack.is_empty());
        assert!(!editor.dirty);
        let payload = editor.snapshot_payload(&config);
        assert!(payload.source_path.is_none());
        assert!(payload.image_path.is_none());
        assert!(payload.working_path.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn text_popover_ctrl_v_stays_in_text_editing_not_image_paste() {
        let (dir, _paths, mut config, mut state) = set_up("paste-popover");
        let image = fixture_png(&dir, "shot.png", 40.0, 20.0);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        editor.load(Some(&image));
        editor.set_mode(ToolMode::Text);
        editor.click_pressed();
        editor.click_released(300.0, 200.0, 630.0, 450.0, &mut config);
        assert!(editor.text_popover.is_some());
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        assert_eq!(
            editor.key_down(Key::Character('v'), ctrl, &mut config),
            KeyCommand::None
        );
        assert!(editor.text_popover.is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn colour_popover_selects_recent_chips_custom_and_records_state() {
        let (dir, _paths, mut config, mut state) = set_up("colour");
        let mut editor = EditorWindow::new(1, &config, &mut state);
        editor.click_control(crate::layout::ids::COLOUR_WELL, &mut config, &mut state);
        assert!(editor.colour_popover_open);
        assert_eq!(editor.recent_chips.len(), 6);
        let action = editor.click_control(crate::layout::ids::chip(1), &mut config, &mut state);
        assert_eq!(action, EditorAction::ColourSelected(editor.colour.clone()));
        assert_eq!(editor.colour, "#ef5350");
        assert!(!editor.colour_popover_open);
        assert_eq!(
            state.stored_colours().first().map(String::as_str),
            Some("#ef5350")
        );
        editor.click_control(crate::layout::ids::COLOUR_WELL, &mut config, &mut state);
        assert_eq!(
            editor.click_control(crate::layout::ids::CUSTOM_COLOUR, &mut config, &mut state),
            EditorAction::PickCustomColour
        );
        assert!(!editor.colour_popover_open);
        editor.apply_custom_colour("#123456", &mut config, &mut state);
        assert_eq!(editor.colour, "#123456");
        assert_eq!(
            state.stored_colours().first().map(String::as_str),
            Some("#123456")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn width_popover_updates_live_config_and_persists_once_on_close() {
        let (dir, _paths, mut config, mut state) = set_up("width");
        let mut editor = EditorWindow::new(1, &config, &mut state);
        assert_eq!(editor.width_live, 9);
        editor.click_control(crate::layout::ids::WIDTH, &mut config, &mut state);
        assert!(editor.width_popover_open);
        editor.set_width_live(16, &mut config);
        assert_eq!(config.get("tools.lineWidth"), Some(&serde_json::json!(16)));
        assert!(!config.path().exists());
        let slider = editor.slider_x(630.0, 450.0).unwrap();
        editor.drag_width_slider(slider, 630.0, 450.0, &mut config);
        assert_eq!(editor.width_live, 16);
        editor.click_control(crate::layout::ids::WIDTH, &mut config, &mut state);
        assert!(!editor.width_popover_open);
        assert_eq!(config.get("tools.lineWidth"), Some(&serde_json::json!(16)));
        editor.set_width_live(20, &mut config);
        editor.teardown(&mut config);
        assert_eq!(config.get("tools.lineWidth"), Some(&serde_json::json!(20)));
        editor.teardown(&mut config);
        assert!(editor.is_torn_down());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn save_writes_png_notifies_and_copies_when_configured() {
        let (dir, paths, mut config, mut state) = set_up("save");
        config.set("export.copyToClipboard", json!(true)).unwrap();
        let image = fixture_png(&dir, "shot.png", 30.0, 20.0);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        editor.load(Some(&image));
        editor.set_mode(ToolMode::Freehand);
        editor.drag_begin(10.0, 60.0, 630.0, 450.0, &config);
        editor.drag_update(20.0, 5.0, 630.0, 450.0);
        editor.drag_end();
        let recorded = Rc::new(RefCell::new(Recorded::default()));
        let effects = FakeEffects(Rc::clone(&recorded));
        let result = editor.save(&config, &effects);
        assert!(result.ok);
        let out = dir.join("shot-annotated.png");
        assert_eq!(result.path.as_deref(), Some(out.as_path()));
        assert!(out.exists());
        assert_eq!(editor.title(), "shot.png");
        assert!(!editor.dirty);
        assert_eq!(recorded.borrow().notified, vec![out.clone()]);
        assert_eq!(
            recorded.borrow().copied_texts,
            vec![out.to_string_lossy().into_owned()]
        );
        let copy = editor.copy_image(&paths, &effects);
        assert!(copy.ok);
        let scratch = paths.runtime_home.join("annotate-copy.png");
        assert!(scratch.exists());
        assert_eq!(recorded.borrow().copied_images, vec![scratch]);
        assert!(editor.status_text().contains("copied"));
        editor.clear_flash();
        assert!(!editor.status_text().contains("copied"));
        let save_as = editor.save_as(dir.join("custom.png"), &config, &effects);
        assert!(save_as.ok);
        assert!(dir.join("custom.png").exists());
        assert_eq!(editor.title(), "custom.png");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn tool_scroll_clamps_and_flash_and_failed_save_keep_state() {
        let (dir, _paths, config, mut state) = set_up("scroll-flash-fail");
        let image = fixture_png(&dir, "shot.png", 30.0, 20.0);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        editor.scroll_tools(15.0, 520.0);
        assert_eq!(editor.tools_scroll, 0.0);
        editor.scroll_tools(15.0, 520.0);
        assert_eq!(editor.tools_scroll, 0.0);
        editor.scroll_tools(-30.0, 520.0);
        assert_eq!(editor.tools_scroll, 0.0);
        editor.scroll_tools(15.0, 630.0);
        assert_eq!(editor.tools_scroll, 0.0);

        editor.load(Some(&image));
        editor.set_flash("copied");
        assert!(editor.status_text().contains("copied"));
        editor.flash_until = Some(Instant::now() - std::time::Duration::from_millis(1));
        assert!(!editor.status_text().contains("copied"));
        editor.clear_flash();

        editor.drag_begin(10.0, 60.0, 630.0, 450.0, &config);
        editor.drag_end();
        assert!(editor.dirty);
        let recorded = Rc::new(RefCell::new(Recorded::default()));
        let effects = FakeEffects(Rc::clone(&recorded));
        let failed = editor.save_as(dir.join("missing/out.png"), &config, &effects);
        assert!(!failed.ok);
        assert!(failed.error.is_some());
        assert!(editor.dirty);
        assert!(editor.working_path.is_none());
        assert!(recorded.borrow().notified.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn save_without_image_and_missing_editor_errors_are_stable() {
        let (dir, paths, config, mut state) = set_up("save-errors");
        let mut editor = EditorWindow::new(1, &config, &mut state);
        let recorded = Rc::new(RefCell::new(Recorded::default()));
        let effects = FakeEffects(recorded);
        let result = editor.save(&config, &effects);
        assert!(!result.ok);
        assert_eq!(result.error.as_deref(), Some("no image loaded"));
        let copy = editor.copy_image(&paths, &effects);
        assert!(!copy.ok);
        assert_eq!(copy.error.as_deref(), Some("no image loaded"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn text_popover_clicks_place_caret_and_drag_selects() {
        let (dir, _paths, mut config, mut state) = set_up("text-click");
        let image = fixture_png(&dir, "shot.png", 40.0, 20.0);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        editor.load(Some(&image));
        editor.set_mode(ToolMode::Text);
        editor.click_released(300.0, 200.0, 630.0, 450.0, &mut config);
        let popover = editor.text_popover.as_mut().unwrap();
        popover.input.set_text("hello world");
        let len = popover.input.char_count();
        for target in [0usize, 4, len] {
            editor
                .text_popover
                .as_mut()
                .unwrap()
                .input
                .set_cursor(target);
            let caret = editor.text_popover_caret_x(630.0, 450.0, target).unwrap();
            let x = if target == 0 {
                caret + 0.5
            } else if target == len {
                caret - 0.5
            } else {
                caret + 0.5
            };
            assert!(editor.text_pointer_press(x, 630.0, 450.0));
            assert_eq!(editor.text_popover.as_ref().unwrap().input.cursor(), target);
        }
        editor.text_popover.as_mut().unwrap().input.set_cursor(0);
        let start = editor.text_popover_caret_x(630.0, 450.0, 1).unwrap() + 0.5;
        let end = editor.text_popover_caret_x(630.0, 450.0, 5).unwrap() + 0.5;
        editor.text_pointer_press(start, 630.0, 450.0);
        editor.text_pointer_drag(end, 630.0, 450.0);
        assert_eq!(
            editor.text_popover.as_ref().unwrap().input.selection(),
            Some((1, 5))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    fn arrow_stroke() -> Stroke {
        Stroke::Arrow {
            colour: "#ffffff".into(),
            width: 2.0,
            from: [0.0, 0.0],
            to: [4.0, 4.0],
        }
    }

    #[test]
    fn image_replace_is_one_undoable_step_restoring_image_strokes_and_dirty() {
        let (dir, _paths, config, mut state) = set_up("drop-history");
        let first = fixture_png(&dir, "first.png", 40.0, 20.0);
        let second = fixture_png(&dir, "second.png", 24.0, 16.0);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        editor.load(Some(&first));
        let saved = dir.join("first-annotated.png");
        editor.working_path = Some(saved.clone());
        editor.push_stroke(arrow_stroke());
        assert!(editor.dirty);
        assert_eq!(editor.strokes.len(), 1);
        assert_eq!(editor.redo_depth(), 0);

        editor
            .replace_image_from_paths(&[second.to_string_lossy().into_owned()])
            .unwrap();
        assert_eq!(editor.source_path.as_deref(), Some(second.as_path()));
        assert_eq!(editor.image.as_ref().unwrap().path, second);
        assert_eq!(editor.image.as_ref().unwrap().width(), 24.0);
        assert!(editor.working_path.is_none());
        assert!(!editor.in_memory);
        assert!(!editor.dirty);
        assert!(editor.strokes.is_empty());
        assert_eq!(editor.title(), "second.png");
        assert!(editor.can_undo());
        assert_eq!(editor.redo_depth(), 0);

        editor.undo();
        assert_eq!(editor.image.as_ref().unwrap().path, first);
        assert_eq!(editor.source_path.as_deref(), Some(first.as_path()));
        assert_eq!(editor.working_path.as_deref(), Some(saved.as_path()));
        assert_eq!(editor.title(), "first.png");
        assert_eq!(editor.strokes.len(), 1);
        assert!(editor.dirty);
        assert_eq!(editor.redo_depth(), 1);

        editor.undo();
        assert!(editor.strokes.is_empty());
        assert!(!editor.dirty);
        assert_eq!(editor.redo_depth(), 2);
        assert!(!editor.can_undo());

        editor.redo();
        assert_eq!(editor.strokes.len(), 1);
        assert!(editor.dirty);
        assert_eq!(editor.image.as_ref().unwrap().path, first);
        editor.redo();
        assert_eq!(editor.image.as_ref().unwrap().path, second);
        assert!(editor.working_path.is_none());
        assert!(editor.strokes.is_empty());
        assert!(!editor.dirty);
        assert_eq!(editor.title(), "second.png");
        assert_eq!(editor.redo_depth(), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn image_replace_undo_restores_an_in_memory_pasted_document() {
        let (dir, _paths, config, mut state) = set_up("drop-from-memory");
        let image = fixture_png(&dir, "dropped.png", 24.0, 16.0);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        let surface = HeadlessSurface::render(RenderTarget::new(12.0, 8.0, 1.0), |canvas| {
            canvas.fill_rect(
                Rect::new(0.0, 0.0, 12.0, 8.0),
                Paint::from_rgb8(20, 40, 60, 1.0),
            );
        })
        .unwrap();
        editor.load_pasted_image(surface, "pasted-image.png");
        editor.push_stroke(arrow_stroke());
        assert!(editor.in_memory);
        assert!(editor.dirty);

        editor
            .replace_image_from_paths(&[image.to_string_lossy().into_owned()])
            .unwrap();
        assert!(!editor.in_memory);
        assert_eq!(editor.source_path.as_deref(), Some(image.as_path()));
        assert!(!editor.dirty);
        assert!(editor.strokes.is_empty());

        editor.undo();
        assert!(editor.in_memory);
        assert!(editor.source_path.is_none());
        assert!(editor.working_path.is_none());
        assert_eq!(editor.title(), "pasted-image.png");
        assert_eq!(editor.strokes.len(), 1);
        assert!(editor.dirty);
        assert_eq!(editor.image.as_ref().unwrap().width(), 12.0);

        editor.redo();
        assert!(!editor.in_memory);
        assert_eq!(editor.source_path.as_deref(), Some(image.as_path()));
        assert!(!editor.dirty);
        assert!(editor.strokes.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn non_image_and_missing_drops_are_refused_without_changing_the_document() {
        let (dir, _paths, config, mut state) = set_up("drop-refused");
        let image = fixture_png(&dir, "shot.png", 40.0, 20.0);
        let text = dir.join("note.txt");
        std::fs::write(&text, b"not an image").unwrap();
        let missing = dir.join("absent.png");
        let mut editor = EditorWindow::new(1, &config, &mut state);
        editor.load(Some(&image));
        editor.push_stroke(arrow_stroke());
        let before_strokes = editor.strokes.len();

        let refused = editor
            .replace_image_from_paths(&[text.to_string_lossy().into_owned()])
            .unwrap_err();
        assert!(refused.contains("not an image"), "{refused}");
        let missing_error = editor
            .replace_image_from_paths(&[missing.to_string_lossy().into_owned()])
            .unwrap_err();
        assert!(missing_error.contains("file not found"), "{missing_error}");
        let empty_error = editor.replace_image_from_paths(&[]).unwrap_err();
        assert!(empty_error.contains("not an image"), "{empty_error}");

        assert_eq!(editor.image.as_ref().unwrap().path, image);
        assert_eq!(editor.source_path.as_deref(), Some(image.as_path()));
        assert_eq!(editor.strokes.len(), before_strokes);
        assert!(editor.dirty);
        assert_eq!(editor.redo_depth(), 0);
        assert!(editor.can_undo());
        assert_eq!(editor.title(), "shot.png");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn drag_source_path_is_offered_only_for_file_backed_documents() {
        let (dir, _paths, config, mut state) = set_up("drag-source-path");
        let image = fixture_png(&dir, "shot.png", 40.0, 20.0);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        assert!(editor.drag_source_path().is_none());
        editor.load(Some(&image));
        assert_eq!(editor.drag_source_path().as_deref(), Some(image.as_path()));
        let working = dir.join("shot-annotated.png");
        editor.working_path = Some(working.clone());
        assert_eq!(
            editor.drag_source_path().as_deref(),
            Some(working.as_path())
        );
        let icon = editor.drag_icon().unwrap();
        assert_eq!((icon.width(), icon.height()), (42, 42));
        let surface = HeadlessSurface::render(RenderTarget::new(10.0, 6.0, 1.0), |_| {}).unwrap();
        editor.load_pasted_image(surface, "pasted.png");
        assert!(editor.drag_source_path().is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn snapshot_payload_roundtrips_image_replacement_history() {
        let (dir, _paths, config, mut state) = set_up("drop-payload");
        let first = fixture_png(&dir, "first.png", 40.0, 20.0);
        let second = fixture_png(&dir, "second.png", 24.0, 16.0);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        editor.load(Some(&first));
        editor.push_stroke(arrow_stroke());
        editor
            .replace_image_from_paths(&[second.to_string_lossy().into_owned()])
            .unwrap();
        let payload = editor.snapshot_payload(&config);
        assert!(
            payload
                .undo_steps
                .iter()
                .any(|step| matches!(step, AnnotateHistoryEntry::Image { .. }))
        );
        let json = serde_json::to_value(payload.to_value()).unwrap();
        let loaded: AnnotateWindowPayload = serde_json::from_value(json).unwrap();
        assert!(loaded.is_valid());
        let mut restored = EditorWindow::new(2, &config, &mut state);
        restored.load(Some(&second));
        restored.restore_snapshot(&loaded, 630.0);
        assert_eq!(restored.strokes.len(), 0);
        assert!(!restored.dirty);
        assert!(restored.can_undo());
        restored.undo();
        assert_eq!(restored.image.as_ref().unwrap().path, first);
        assert_eq!(restored.strokes.len(), 1);
        assert!(restored.dirty);
        restored.redo();
        assert_eq!(restored.image.as_ref().unwrap().path, second);
        assert!(restored.strokes.is_empty());
        assert!(!restored.dirty);
        assert_eq!(restored.redo_depth(), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn clicking_active_tool_and_escape_enter_cursor_mode_after_popovers() {
        use crate::layout::ids;

        let (dir, _paths, mut config, mut state) = set_up("cursor-mode");
        let image = fixture_png(&dir, "shot.png", 40.0, 20.0);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        editor.load(Some(&image));
        assert_eq!(editor.mode, ToolMode::Freehand);

        editor.click_control(ids::FREEHAND, &mut config, &mut state);
        assert_eq!(editor.mode, ToolMode::Cursor);
        editor.click_control(ids::FREEHAND, &mut config, &mut state);
        assert_eq!(editor.mode, ToolMode::Freehand);
        editor.click_control(ids::ARROW, &mut config, &mut state);
        assert_eq!(editor.mode, ToolMode::Arrow);
        editor.click_control(ids::ARROW, &mut config, &mut state);
        assert_eq!(editor.mode, ToolMode::Cursor);
        editor.click_control(ids::TEXT, &mut config, &mut state);
        assert_eq!(editor.mode, ToolMode::Text);
        editor.click_control(ids::TEXT, &mut config, &mut state);
        assert_eq!(editor.mode, ToolMode::Cursor);

        // Escape closes an open popover first and keeps the selected tool.
        editor.set_mode(ToolMode::Arrow);
        editor.click_control(ids::COLOUR_WELL, &mut config, &mut state);
        assert!(editor.colour_popover_open);
        editor.key_down(Key::Escape, Modifiers::default(), &mut config);
        assert!(!editor.colour_popover_open);
        assert_eq!(editor.mode, ToolMode::Arrow);
        editor.key_down(Key::Escape, Modifiers::default(), &mut config);
        assert_eq!(editor.mode, ToolMode::Cursor);

        // A text popover cancels first too; the next Escape enters cursor mode.
        editor.set_mode(ToolMode::Text);
        editor.click_released(300.0, 200.0, 630.0, 450.0, &mut config);
        assert!(editor.text_popover.is_some());
        editor.key_down(Key::Escape, Modifiers::default(), &mut config);
        assert!(editor.text_popover.is_none());
        assert_eq!(editor.mode, ToolMode::Text);
        editor.key_down(Key::Escape, Modifiers::default(), &mut config);
        assert_eq!(editor.mode, ToolMode::Cursor);

        let payload = editor.snapshot_payload(&config);
        assert_eq!(payload.mode, "cursor");
        assert_eq!(ToolMode::parse(&payload.mode), Some(ToolMode::Cursor));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn status_segments_put_the_filename_first_then_zoom_and_state() {
        use crate::layout::ids;

        let (dir, _paths, mut config, mut state) = set_up("status-segments");
        let image = fixture_png(&dir, "shot.png", 40.0, 20.0);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        editor.load(Some(&image));
        let (name, details) = editor.status_segments();
        assert_eq!(name.as_deref(), Some("shot.png"));
        assert_eq!(details, vec!["100%".to_string()]);
        editor.push_stroke(arrow_stroke());
        let (_, details) = editor.status_segments();
        assert_eq!(details, vec!["100%".to_string(), "unsaved".to_string()]);
        editor.set_flash("copied");
        let (_, details) = editor.status_segments();
        assert_eq!(
            details,
            vec![
                "100%".to_string(),
                "unsaved".to_string(),
                "copied".to_string()
            ]
        );
        editor.clear_flash();

        let bar = editor.status_bar_layout(630.0, 450.0);
        let name_span = bar.name;
        assert_eq!(bar.label, "shot.png");
        assert_eq!(
            name_span,
            tinshell_draw::Rect::new(10.0, 428.0, name_span.width, 16.0)
        );
        assert_eq!(bar.separators[0].x, name_span.right());
        assert_eq!(bar.details[0].rect.x, bar.separators[0].right());
        assert_eq!(bar.details[0].text, "100%");

        let name_rect = editor.status_name_rect(630.0, 450.0).unwrap();
        let point = tinshell_draw::Point::new(name_rect.x + 1.0, name_rect.y + 2.0);
        let map = editor.hit_map(630.0, 450.0);
        assert_eq!(map.hit(point), Some(ids::STATUS_NAME));
        let status_point = tinshell_draw::Point::new(620.0, name_rect.y + 2.0);
        assert_eq!(map.hit(status_point), Some(ids::STATUS));
        editor.pointer_move(point.x, point.y, 630.0, 450.0);
        assert_eq!(editor.hovered, Some(ids::STATUS_NAME));
        assert_eq!(
            editor.click_control(ids::STATUS_NAME, &mut config, &mut state),
            EditorAction::PickFile
        );
        assert_eq!(
            editor.click_control(ids::STATUS, &mut config, &mut state),
            EditorAction::None
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cursor_mode_canvas_drag_draws_no_stroke() {
        let (dir, _paths, config, mut state) = set_up("cursor-draw");
        let image = fixture_png(&dir, "shot.png", 40.0, 20.0);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        editor.load(Some(&image));
        editor.set_mode(ToolMode::Cursor);
        editor.drag_begin(300.0, 200.0, 630.0, 450.0, &config);
        editor.drag_update(30.0, 10.0, 630.0, 450.0);
        editor.drag_end();
        assert!(editor.strokes.is_empty());
        assert!(!editor.dirty);
        assert!(!editor.can_undo());
        let _ = std::fs::remove_dir_all(dir);
    }

    fn blue_arrow() -> Stroke {
        Stroke::Arrow {
            colour: "#0000ff".into(),
            width: 20.0,
            from: [0.0, 2.0],
            to: [4.0, 2.0],
        }
    }

    #[test]
    fn gif_document_saves_animated_gif_with_strokes_on_every_frame() {
        let (dir, _paths, config, mut state) = set_up("gif-save");
        let gif = fixture_gif(
            &dir,
            "loop.gif",
            &[([255, 0, 0, 255], 100), ([0, 0, 255, 255], 200)],
            Some(0),
        );
        let mut editor = EditorWindow::new(1, &config, &mut state);
        editor.load(Some(&gif));
        let animation = editor.image.as_ref().unwrap().animation.as_ref().unwrap();
        assert_eq!(animation.frames.len(), 2);
        assert_eq!(animation.loop_count, Some(0));
        assert_eq!(editor.title(), "loop.gif");
        editor.push_stroke(blue_arrow());
        assert!(editor.dirty);

        let recorded = Rc::new(RefCell::new(Recorded::default()));
        let effects = FakeEffects(Rc::clone(&recorded));
        let saved = editor.save(&config, &effects);
        assert!(saved.ok, "{:?}", saved.error);
        let out = dir.join("loop-annotated.gif");
        assert_eq!(saved.path.as_deref(), Some(out.as_path()));
        assert_eq!(editor.working_path.as_deref(), Some(out.as_path()));
        assert!(!editor.dirty);
        let bytes = std::fs::read(&out).unwrap();
        assert!(crate::animation::is_gif_bytes(&bytes));
        let decoded = tinshell_media::animated::decode_gif(&bytes).unwrap();
        assert_eq!(decoded.frames.len(), 2);
        assert_eq!(decoded.loop_count, Some(0));
        assert_eq!(decoded.frames[0].delay_ms, 100);
        assert_eq!(decoded.frames[1].delay_ms, 200);
        for frame in &decoded.frames {
            let [r, g, b, a] = frame.pixel(2, 2);
            assert!(b > 180 && r < 80 && g < 80 && a == 255, "{r},{g},{b},{a}");
        }
        assert_eq!(recorded.borrow().notified, vec![out.clone()]);

        // Save-as .png produces a static first-frame PNG.
        let png_path = dir.join("still.png");
        let saved_png = editor.save_as(png_path.clone(), &config, &effects);
        assert!(saved_png.ok, "{:?}", saved_png.error);
        let png = std::fs::read(&png_path).unwrap();
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));
        assert_eq!(editor.working_path.as_deref(), Some(png_path.as_path()));
        assert_eq!(editor.title(), "still.png");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn gif_copy_writes_an_animated_gif_with_image_gif_mime() {
        let (dir, paths, config, mut state) = set_up("gif-copy");
        let gif = fixture_gif(
            &dir,
            "loop.gif",
            &[([255, 0, 0, 255], 100), ([0, 0, 255, 255], 200)],
            Some(0),
        );
        let mut editor = EditorWindow::new(1, &config, &mut state);
        editor.load(Some(&gif));
        editor.push_stroke(blue_arrow());
        let recorded = Rc::new(RefCell::new(Recorded::default()));
        let effects = FakeEffects(Rc::clone(&recorded));
        let copied = editor.copy_image(&paths, &effects);
        assert!(copied.ok, "{:?}", copied.error);
        let scratch = paths.runtime_home.join("annotate-copy.gif");
        assert_eq!(recorded.borrow().copied_images, vec![scratch.clone()]);
        assert_eq!(recorded.borrow().copied_mimes, vec!["image/gif"]);
        let bytes = std::fs::read(&scratch).unwrap();
        let decoded = tinshell_media::animated::decode_gif(&bytes).unwrap();
        assert_eq!(decoded.frames.len(), 2);
        assert_eq!(decoded.loop_count, Some(0));
        for frame in &decoded.frames {
            let [r, g, b, _] = frame.pixel(2, 2);
            assert!(b > 180 && r < 80 && g < 80, "{r},{g},{b}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn gif_drop_history_undo_redo_keeps_animation_with_the_image() {
        let (dir, _paths, config, mut state) = set_up("gif-drop");
        let png = fixture_png(&dir, "shot.png", 40.0, 20.0);
        let gif = fixture_gif(
            &dir,
            "loop.gif",
            &[([255, 0, 0, 255], 100), ([0, 0, 255, 255], 200)],
            Some(0),
        );
        let mut editor = EditorWindow::new(1, &config, &mut state);
        editor.load(Some(&png));
        editor.push_stroke(arrow_stroke());
        assert!(editor.image.as_ref().unwrap().animation.is_none());
        editor
            .replace_image_from_paths(&[gif.to_string_lossy().into_owned()])
            .unwrap();
        let animation = editor.image.as_ref().unwrap().animation.as_ref().unwrap();
        assert_eq!(animation.frames.len(), 2);
        assert_eq!(animation.loop_count, Some(0));
        editor.undo();
        assert_eq!(editor.image.as_ref().unwrap().path, png);
        assert!(editor.image.as_ref().unwrap().animation.is_none());
        assert_eq!(editor.strokes.len(), 1);
        assert!(editor.dirty);
        editor.redo();
        assert_eq!(editor.image.as_ref().unwrap().path, gif);
        let animation = editor.image.as_ref().unwrap().animation.as_ref().unwrap();
        assert_eq!(animation.frames.len(), 2);
        assert!(editor.strokes.is_empty());
        assert!(!editor.dirty);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn save_as_gif_from_a_still_source_writes_a_valid_single_frame_gif() {
        let (dir, _paths, config, mut state) = set_up("gif-from-png");
        let png = fixture_png(&dir, "shot.png", 40.0, 20.0);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        editor.load(Some(&png));
        editor.push_stroke(arrow_stroke());
        let recorded = Rc::new(RefCell::new(Recorded::default()));
        let effects = FakeEffects(recorded);
        let out = dir.join("converted.gif");
        let saved = editor.save_as(out.clone(), &config, &effects);
        assert!(saved.ok, "{:?}", saved.error);
        let bytes = std::fs::read(&out).unwrap();
        assert!(crate::animation::is_gif_bytes(&bytes));
        let decoded = tinshell_media::animated::decode_gif(&bytes).unwrap();
        assert_eq!(decoded.frames.len(), 1);
        assert_eq!(decoded.loop_count, None);
        assert_eq!((decoded.width, decoded.height), (40, 20));
        let _ = std::fs::remove_dir_all(dir);
    }
}
