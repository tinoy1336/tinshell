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

mod actions;
mod animation;
mod document;
mod pointer;
mod popup;
mod toolbar;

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
}

#[cfg(test)]
#[path = "editor_tests.rs"]
mod tests;
