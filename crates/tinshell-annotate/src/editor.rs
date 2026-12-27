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
#[path = "editor_tests.rs"]
mod tests;
