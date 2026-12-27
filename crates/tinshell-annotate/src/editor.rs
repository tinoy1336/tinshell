//! One annotation editor window's state, interactions, edits and persistence.

use std::path::{Path, PathBuf};
use std::time::Instant;

use cairo::ImageSurface;
use serde_json::json;
use tinshell_config::ConfigStore;
use tinshell_paths::Paths;
use tinshell_ui::card::{CardFrame, CardFrameSpec};
use tinshell_ui::scroll::{FlickScroll, ScrollSource};
use tinshell_ui::{Key, Modifiers, TextInput, WidgetId};
use tinshell_window::{WindowAppId, WindowIdentity, WindowSpec};

use crate::canvas::{LoadedImage, fit_transform, window_to_image};
use crate::config::AnnotateConfig;
use crate::effects::SideEffects;
use crate::export::{export_path, load_image, render_composite, write_png};
use crate::layout::{
    CARD_MIN_HEIGHT, CARD_MIN_WIDTH, POPOVER_BORDER, POPOVER_PAD, PopoverLayout, hit_map,
    layout as compute_layout, layout_popovers, slider_x_for_width, width_from_slider_x,
};
use crate::state::{AnnotateState, AnnotateWindowPayload};
use crate::tools::{Stroke, ToolMode};

/// How long a transient status flash stays visible.
pub const FLASH_TIMEOUT_MS: u64 = 1500;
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

/// One editor window.
pub struct EditorWindow {
    pub id: u64,
    frame: CardFrame,
    pub image: Option<LoadedImage>,
    pub strokes: Vec<Stroke>,
    redo_stack: Vec<Stroke>,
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
    pub width_popover_open: bool,
    pub width_live: i32,
    width_saved: i32,
    pub recent_chips: Vec<String>,
    pub tools_scroll: f64,
    flick: FlickScroll,
    pub hovered: Option<WidgetId>,
    pub pressed: Option<WidgetId>,
    pub focused: Option<WidgetId>,
    configured_width: Option<f64>,
    configured_height: Option<f64>,
    torn_down: bool,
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
            width_popover_open: false,
            width_live,
            width_saved: width_live,
            recent_chips: recent,
            tools_scroll: 0.0,
            flick: FlickScroll::new(),
            hovered: None,
            pressed: None,
            focused: None,
            configured_width: None,
            configured_height: None,
            torn_down: false,
        }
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
    }

    pub fn set_display_title(&mut self, title: impl Into<String>) {
        self.frame.set_title(title);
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
        AnnotateWindowPayload {
            source_path: source_path.map(|path| path.to_string_lossy().into_owned()),
            image_path: image_path.map(|path| path.to_string_lossy().into_owned()),
            working_path,
            strokes: self.strokes.clone(),
            redo_stack: self.redo_stack.clone(),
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
        self.redo_stack = payload.redo_stack.clone();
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
        !self.strokes.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Load a new source image, or clear the editor with `None`.
    pub fn load(&mut self, path: Option<&Path>) {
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
        match load_image(path) {
            Ok(surface) => self.adopt_image(path, surface),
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

    fn adopt_image(&mut self, path: &Path, surface: ImageSurface) {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        self.image = Some(LoadedImage {
            path: path.to_path_buf(),
            surface,
        });
        self.source_path = Some(path.to_path_buf());
        self.title_base = name.clone();
        self.frame.set_title(name);
        self.in_memory = false;
        self.loading = false;
        self.loading_frame = 0;
        self.reset_history();
        self.dirty = false;
        self.sync_status();
    }

    /// Begin lazy loading for `path`; the window maps with the shared loading
    /// placeholder until the worker result is applied.
    pub fn begin_loading(&mut self, path: &Path) {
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
    pub fn finish_loading(&mut self, path: &Path, result: Result<ImageSurface, String>) {
        match result {
            Ok(surface) => self.adopt_image(path, surface),
            Err(error) => {
                self.loading = false;
                self.loading_frame = 0;
                self.error = Some(format!("cannot load image: {error}"));
                self.image = None;
                self.source_path = None;
                self.reset_history();
                self.dirty = false;
                self.sync_status();
            }
        }
    }

    /// Replace the document with an in-memory pasted image surface.
    pub fn load_pasted_image(&mut self, surface: ImageSurface, name: &str) {
        self.error = None;
        self.working_path = None;
        self.source_path = None;
        self.loading = false;
        self.loading_frame = 0;
        self.image = Some(LoadedImage {
            path: PathBuf::from(name),
            surface,
        });
        self.title_base = name.to_string();
        self.frame.set_title(name);
        self.in_memory = true;
        self.reset_history();
        self.dirty = false;
        self.sync_status();
    }

    fn reset_history(&mut self) {
        self.strokes.clear();
        self.redo_stack.clear();
    }

    fn mark_drawn(&mut self) {
        self.redo_stack.clear();
        self.dirty = true;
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
        self.mode = mode;
    }

    pub fn set_colour(&mut self, colour: impl Into<String>) {
        self.colour = colour.into();
    }

    pub fn refresh_recent(&mut self, state: &mut AnnotateState, config: &ConfigStore) {
        self.recent_chips = state.recent_colours(config);
    }

    pub fn undo(&mut self) {
        let Some(stroke) = self.strokes.pop() else {
            return;
        };
        self.redo_stack.push(stroke);
        self.dirty = !self.strokes.is_empty();
        self.sync_status();
    }

    pub fn redo(&mut self) {
        let Some(stroke) = self.redo_stack.pop() else {
            return;
        };
        self.strokes.push(stroke);
        self.dirty = true;
        self.sync_status();
    }

    pub fn clear_all(&mut self) {
        if self.strokes.is_empty() {
            return;
        }
        self.reset_history();
        self.dirty = false;
        self.sync_status();
    }

    /// Layout for the current window size and tool-row scroll.
    pub fn layout(&self, width: f64, height: f64) -> crate::layout::EditorLayout {
        compute_layout(width, height, self.tools_scroll)
    }

    /// Lay out any open popovers for the current state.
    pub fn popover_layout(&self, width: f64, height: f64) -> PopoverLayout {
        layout_popovers(
            width,
            height,
            self.tools_scroll,
            self.colour_popover_open,
            self.recent_chips.len(),
            self.width_popover_open,
            self.text_popover
                .as_ref()
                .map(|popover| [popover.anchor.0, popover.anchor.1]),
        )
    }

    /// Hit map for the current frame.
    pub fn hit_map(&self, width: f64, height: f64) -> tinshell_ui::HitMap {
        hit_map(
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
        )
    }

    /// Update hover state from a pointer position.
    pub fn pointer_move(&mut self, x: f64, y: f64, width: f64, height: f64) {
        if self.pressed == Some(crate::layout::ids::TEXT_ENTRY) {
            self.text_pointer_drag(x, width, height);
        }
        let map = self.hit_map(width, height);
        self.hovered = map.hit(tinshell_draw::Point::new(x, y));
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
    }

    /// Pan the leading tool row by a raw wheel delta in logical pixels.
    pub fn scroll_tools(&mut self, delta_y: f64, window_width: f64) {
        let (_, max) = crate::layout::clamp_tools_scroll(self.tools_scroll, window_width);
        self.tools_scroll = (self.tools_scroll + delta_y).clamp(0.0, max);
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

    fn is_popover_widget(id: WidgetId) -> bool {
        id == crate::layout::ids::POPOVER_BLOCK
            || id == crate::layout::ids::CUSTOM_COLOUR
            || id == crate::layout::ids::WIDTH_SLIDER
            || id == crate::layout::ids::TEXT_ENTRY
            || crate::layout::ids::chip_index(id).is_some()
    }

    /// Close every popover, committing a pending slider width.
    pub fn close_popovers(&mut self, config: &mut ConfigStore) {
        if self.width_popover_open {
            self.width_popover_open = false;
            let _ = self.commit_width(config);
        }
        self.colour_popover_open = false;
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
        let value = width.clamp(1, 24);
        if value == self.width_live {
            return;
        }
        self.width_live = value;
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
                self.colour_popover_open = false;
                return EditorAction::ColourSelected(colour);
            }
            return EditorAction::None;
        }
        if id == ids::CUSTOM_COLOUR {
            self.colour_popover_open = false;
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
                self.set_mode(ToolMode::Freehand);
            }
            ids::HIGHLIGHT => {
                self.close_popovers(config);
                self.set_mode(ToolMode::Highlight);
            }
            ids::ARROW => {
                self.close_popovers(config);
                self.set_mode(ToolMode::Arrow);
            }
            ids::RECT => {
                self.close_popovers(config);
                self.set_mode(ToolMode::Rect);
            }
            ids::ELLIPSE => {
                self.close_popovers(config);
                self.set_mode(ToolMode::Ellipse);
            }
            ids::TEXT => {
                self.close_popovers(config);
                self.set_mode(ToolMode::Text);
            }
            ids::COLOUR_WELL => {
                if self.width_popover_open {
                    self.width_popover_open = false;
                    let _ = self.commit_width(config);
                }
                self.colour_popover_open = !self.colour_popover_open;
                if self.colour_popover_open {
                    self.refresh_recent(state, config);
                }
            }
            ids::WIDTH => {
                self.colour_popover_open = false;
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
        let colour = colour.into();
        self.set_colour(colour.clone());
        state.remember_colour(config, &colour);
        self.refresh_recent(state, config);
        self.colour_popover_open = false;
    }

    pub fn is_typing(&self) -> bool {
        self.text_popover.is_some()
    }

    fn push_stroke(&mut self, stroke: Stroke) {
        self.strokes.push(stroke);
        self.mark_drawn();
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
        if self.image.is_none() || self.mode == ToolMode::Text {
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
            ToolMode::Text => return,
        };
        self.push_stroke(stroke);
    }

    /// Update the active drag stroke to a window-local pointer point.
    pub fn drag_to(&mut self, window_x: f64, window_y: f64, width: f64, height: f64) {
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
        if self.image.is_none() || self.mode == ToolMode::Text {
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
    }

    pub fn drag_end(&mut self) {
        self.drag = None;
    }

    pub fn click_pressed(&mut self) {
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
        if self.image.is_none() {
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
            ToolMode::Arrow | ToolMode::Rect | ToolMode::Ellipse => {}
        }
    }

    /// Push one character into the open text entry.
    pub fn text_push_char(&mut self, ch: char) {
        if let Some(popover) = &mut self.text_popover {
            popover.input.insert_char(ch);
        }
    }

    /// Push committed multi-character text into the open text entry.
    pub fn text_push_str(&mut self, text: &str) {
        if let Some(popover) = &mut self.text_popover {
            popover.input.insert_text(text);
        }
    }

    /// Remove the last character from the open text entry.
    pub fn text_backspace(&mut self) {
        if let Some(popover) = &mut self.text_popover {
            popover.input.backspace();
        }
    }

    /// Commit the text entry as a text stroke when non-empty.
    pub fn commit_text(&mut self, config: &ConfigStore) {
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
        let Some(image) = &self.image else {
            return SaveResult::error("no image loaded");
        };
        let path = self.working_path.clone().unwrap_or_else(|| {
            export_path(&image.path, &AnnotateConfig::from_store(config).suffix)
        });
        self.write_composite(&path, config, effects)
    }

    /// Save the composite to an explicit destination and adopt it.
    pub fn save_as(
        &mut self,
        path: PathBuf,
        config: &ConfigStore,
        effects: &dyn SideEffects,
    ) -> SaveResult {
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
        let composite = match render_composite(&image.surface, &self.strokes) {
            Ok(surface) => surface,
            Err(error) => return SaveResult::error(error.to_string()),
        };
        if let Err(error) = write_png(&composite, path) {
            return SaveResult::error(error.to_string());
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

    /// Put the annotated image on the clipboard through a scratch PNG.
    pub fn copy_image(&mut self, paths: &Paths, effects: &dyn SideEffects) -> SaveResult {
        let Some(image) = &self.image else {
            return SaveResult::error("no image loaded");
        };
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
        effects.copy_image_file(&scratch);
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
        self.colour_popover_open = false;
        self.width_popover_open = false;
        self.text_popover = None;
        self.image = None;
        self.source_path = None;
        self.loading = false;
        self.loading_frame = 0;
        self.reset_history();
        self.frame.destroy();
    }

    /// Fit scale for the current image and canvas size.
    pub fn fit_scale_for(&self, width: f64, height: f64) -> f64 {
        let Some(image) = &self.image else {
            return 1.0;
        };
        let body = self.layout(width, height).body;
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
        editor.strokes.push(Stroke::Arrow {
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
        editor.strokes.push(Stroke::Arrow {
            colour: "#fff".into(),
            width: 1.0,
            from: [0.0, 0.0],
            to: [1.0, 1.0],
        });
        editor.dirty = true;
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
        assert_eq!(editor.tools_scroll, 15.0);
        editor.scroll_tools(15.0, 520.0);
        assert_eq!(editor.tools_scroll, 19.0);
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
}
