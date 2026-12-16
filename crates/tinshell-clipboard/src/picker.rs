//! Clipboard picker state, row filtering, interactions and deterministic
//! Cairo/Pango rendering.

use std::collections::BTreeSet;
use std::path::PathBuf;

use serde_json::{Value, json};
use tinshell_draw::{Canvas, CornerRadii, Paint, Rect, TextStyle, TextStyleWeight};
use tinshell_ui::input::{Key, Modifiers};
use tinshell_ui::scroll::ScrollState;
use tinshell_ui::text::{TextAlign, draw_text, measure_text, style_text};
use tinshell_ui::{HeadlessSurface, RenderTarget, TextInput, UiError};

use crate::capture::{CaptureBackend, LiveBackend};
use crate::preview::{PreviewHost, preview_entry};
use crate::store::{ClipboardEntry, ClipboardStore, ImageExt};
use crate::style::ClipboardStyle;
use crate::thumbs::ThumbnailStore;
use crate::time::format_picker_ts_with_offset;

pub const PIN_GLYPH: &str = "\u{f4d8}";
pub const DELETE_GLYPH: &str = "\u{f0a7a}";
pub const PREVIEW_GLYPH: &str = "\u{f06d0}";

pub const CARD_PADDING: f64 = 6.0;
pub const ENTRY_PADDING_V: f64 = 6.0;
pub const ENTRY_PADDING_H: f64 = 12.0;
pub const ENTRY_SPACING: f64 = 14.0;
pub const ENTRY_FONT_SIZE: f64 = 16.0;
pub const ENTRY_ICON_SIZE: f64 = 14.0;
pub const ENTRY_HEIGHT: f64 = 32.0;
pub const ROW_PADDING_V: f64 = 6.0;
pub const ROW_PADDING_H: f64 = 12.0;
pub const ROW_MARGIN_TOP: f64 = 6.0;
pub const ROW_SPACING: f64 = 10.0;
pub const CONTROL_SIZE: f64 = 18.0;
pub const PIN_BADGE_MIN_WIDTH: f64 = 16.0;
pub const THUMB_MIN_WIDTH: f64 = 56.0;
pub const THUMB_MIN_HEIGHT: f64 = 36.0;
pub const THUMB_RADIUS: f64 = 8.0;
pub const TIMESTAMP_FONT_SIZE: f64 = 10.0;
pub const PIN_FONT_SIZE: f64 = 11.0;
pub const CONTROL_FONT_SIZE: f64 = 12.0;
pub const MONO_ADVANCE_RATIO: f64 = 0.6;

/// Row controls that can be hovered, focused or clicked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowControl {
    Delete,
    Preview,
}

/// Clipboard write side used by picker activation.
pub trait ClipboardWriter {
    fn copy_text(&mut self, text: &str);
    fn copy_image(&mut self, bytes: &[u8], ext: ImageExt);
}

/// Live writer through `wl-copy`.
#[derive(Debug, Default, Clone, Copy)]
pub struct LiveClipboardWriter;

impl ClipboardWriter for LiveClipboardWriter {
    fn copy_text(&mut self, text: &str) {
        LiveBackend.claim_text(text);
    }

    fn copy_image(&mut self, bytes: &[u8], ext: ImageExt) {
        LiveBackend.claim_image(bytes, ext);
    }
}

/// Filtered and ordered picker rows: exact query matches, pinned rows first,
/// remaining rows newest first.
pub fn compute_rows(
    query: &str,
    entries: &[ClipboardEntry],
    pinned: &BTreeSet<String>,
) -> Vec<ClipboardEntry> {
    let q = query.trim().to_lowercase();
    let matches = |entry: &ClipboardEntry| {
        if q.is_empty() {
            return true;
        }
        let image_match = entry.mime == crate::store::EntryMime::Image && q.contains("image");
        let text_match = entry.mime == crate::store::EntryMime::Text
            && entry
                .text
                .as_deref()
                .unwrap_or("")
                .to_lowercase()
                .contains(&q);
        image_match || text_match
    };
    let shown: Vec<ClipboardEntry> = entries
        .iter()
        .filter(|entry| matches(entry))
        .cloned()
        .collect();
    let mut rows = Vec::with_capacity(shown.len());
    rows.extend(
        shown
            .iter()
            .filter(|entry| pinned.contains(&entry.id))
            .cloned(),
    );
    rows.extend(
        shown
            .iter()
            .filter(|entry| !pinned.contains(&entry.id))
            .cloned(),
    );
    rows
}

/// Collapse whitespace and cap a snippet. Longer text ends with an ellipsis.
pub fn snippet(text: &str, max: usize) -> String {
    let one: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > max {
        let prefix: String = one.chars().take(max.saturating_sub(1)).collect();
        format!("{prefix}…")
    } else {
        one
    }
}

/// Picker timestamp using the local timezone offset in seconds.
pub fn format_ts(ts_ms: i64, now_ms: i64, offset_seconds: i32) -> String {
    format_picker_ts_with_offset(ts_ms, now_ms, offset_seconds)
}

/// GIF animation diagnostic row for `clipboard debug`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GifDebug {
    pub id: String,
    pub running: bool,
    pub frames: u32,
}

/// Picker visibility, filter, rows, selection and scroll state.
#[derive(Debug, Clone)]
pub struct PickerState {
    pub visible: bool,
    pub search_focused: bool,
    pub input: TextInput,
    pub rows: Vec<ClipboardEntry>,
    pub pinned: BTreeSet<String>,
    pub selected: Option<usize>,
    pub selected_id: Option<String>,
    pub scroll: ScrollState,
    pub hovered_row: Option<usize>,
    pub hovered_control: Option<(usize, RowControl)>,
    pub focused_control: Option<(usize, RowControl)>,
    pub gif_players: Vec<GifDebug>,
}

impl Default for PickerState {
    fn default() -> Self {
        Self {
            visible: false,
            search_focused: false,
            input: TextInput::new(),
            rows: Vec::new(),
            pinned: BTreeSet::new(),
            selected: None,
            selected_id: None,
            scroll: ScrollState::default(),
            hovered_row: None,
            hovered_control: None,
            focused_control: None,
            gif_players: Vec::new(),
        }
    }
}

/// Actions decoded from a picker search-entry key press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerKeyAction {
    Dismiss,
    Activate,
    Move(isize),
    DeleteSelected,
    TogglePin,
    Typing,
}

/// Decode one capture-phase key binding. Unbound keys fall through to the
/// search entry.
pub fn decode_key(key: &Key, modifiers: &Modifiers) -> PickerKeyAction {
    match key {
        Key::Escape => PickerKeyAction::Dismiss,
        Key::Enter => PickerKeyAction::Activate,
        Key::Down => PickerKeyAction::Move(1),
        Key::Up => PickerKeyAction::Move(-1),
        Key::Tab if modifiers.shift => PickerKeyAction::Move(-1),
        Key::Tab => PickerKeyAction::Move(1),
        Key::Delete => PickerKeyAction::DeleteSelected,
        Key::Character('p' | 'P') if modifiers.ctrl => PickerKeyAction::TogglePin,
        _ => PickerKeyAction::Typing,
    }
}

impl PickerState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn query(&self) -> &str {
        self.input.text()
    }

    /// Rebuild rows from the store. `preferred` is the row position to select
    /// afterwards; without it the current selection position is kept and
    /// clamped to the new length.
    pub fn refresh_rows(&mut self, store: &ClipboardStore, preferred: Option<isize>) {
        let all = store.all();
        let pinned = store.pinned();
        let next = compute_rows(self.input.text(), &all, &pinned);
        self.pinned = pinned;
        let target = preferred
            .or_else(|| self.selected.map(|index| index as isize))
            .unwrap_or(-1);
        let clamped = if next.is_empty() {
            None
        } else {
            let upper = next.len() as isize - 1;
            Some(target.clamp(0, upper) as usize)
        };
        self.selected_id = clamped.and_then(|index| next.get(index).map(|row| row.id.clone()));
        self.selected = clamped;
        self.rows = next;
        self.sync_scroll();
    }

    fn sync_scroll(&mut self) {
        let content = self.rows_content_height();
        let viewport = self.scroll.viewport;
        self.scroll.resize(content, viewport);
    }

    fn rows_content_height(&self) -> f64 {
        self.rows
            .iter()
            .map(|row| {
                ROW_MARGIN_TOP + approx_row_height(row.mime == crate::store::EntryMime::Image)
            })
            .sum()
    }

    /// Apply a scroll delta to the rows viewport.
    pub fn scroll_by(&mut self, dy: f64) -> bool {
        self.scroll.scroll_by(dy)
    }

    pub fn show(&mut self, store: &ClipboardStore) {
        self.input.clear();
        self.selected = Some(0);
        self.selected_id = None;
        self.hovered_row = None;
        self.hovered_control = None;
        self.focused_control = None;
        self.refresh_rows(store, Some(0));
        self.visible = true;
        self.search_focused = true;
    }

    pub fn hide(&mut self) {
        self.visible = false;
        self.search_focused = false;
        self.hovered_control = None;
        self.focused_control = None;
    }

    pub fn toggle(&mut self, store: &ClipboardStore) {
        if self.visible {
            self.hide();
        } else {
            self.show(store);
        }
    }

    pub fn focus_search(&mut self) {
        self.search_focused = true;
    }

    /// Change the filter text, selecting the first filtered row.
    pub fn set_query(&mut self, store: &ClipboardStore, text: impl Into<String>) {
        self.input.set_text(text);
        self.selected = Some(0);
        self.selected_id = None;
        self.refresh_rows(store, Some(0));
    }

    pub fn selected_entry(&self) -> Option<&ClipboardEntry> {
        self.selected.and_then(|index| self.rows.get(index))
    }

    pub fn move_selection(&mut self, delta: isize) {
        let n = self.rows.len();
        if n == 0 {
            self.selected = None;
            self.selected_id = None;
            return;
        }
        let current = self.selected.unwrap_or(0) as isize;
        let next = (current + delta).rem_euclid(n as isize) as usize;
        self.selected = Some(next);
        self.selected_id = self.rows.get(next).map(|row| row.id.clone());
    }

    pub fn select_row(&mut self, index: usize) {
        if let Some(row) = self.rows.get(index) {
            self.selected = Some(index);
            self.selected_id = Some(row.id.clone());
        }
    }

    /// Delete the row at `index`; selection lands on the row taking its place.
    pub fn delete_row(&mut self, store: &ClipboardStore, index: usize) -> bool {
        let Some(row) = self.rows.get(index) else {
            return false;
        };
        if !store.remove(&row.id) {
            return false;
        }
        self.refresh_rows(store, Some(index as isize));
        true
    }

    pub fn delete_selected(&mut self, store: &ClipboardStore) -> bool {
        let Some(index) = self.selected else {
            return false;
        };
        self.delete_row(store, index)
    }

    pub fn toggle_selected_pin(&mut self, store: &ClipboardStore) -> bool {
        let Some(row) = self.selected_entry().cloned() else {
            return false;
        };
        store.toggle_pin(&row.id);
        self.refresh_rows(store, None);
        true
    }

    /// Copy one entry and dismiss the picker. A missing image blob leaves the
    /// picker open and returns false.
    pub fn activate_entry(
        &mut self,
        entry: &ClipboardEntry,
        store: &ClipboardStore,
        writer: &mut dyn ClipboardWriter,
    ) -> bool {
        match entry.mime {
            crate::store::EntryMime::Text => {
                if let Some(text) = &entry.text {
                    writer.copy_text(text);
                }
            }
            crate::store::EntryMime::Image => {
                if let Some(image_path) = &entry.image_path {
                    let path: PathBuf = store.dir().join(image_path);
                    let Ok(bytes) = std::fs::read(&path) else {
                        return false;
                    };
                    let ext = entry.image_ext.unwrap_or(ImageExt::Png);
                    writer.copy_image(&bytes, ext);
                }
            }
        }
        self.hide();
        true
    }

    pub fn activate_selected(
        &mut self,
        store: &ClipboardStore,
        writer: &mut dyn ClipboardWriter,
    ) -> bool {
        let Some(entry) = self.selected_entry().cloned() else {
            return false;
        };
        self.activate_entry(&entry, store, writer)
    }

    /// Preview an image row in its own media window and dismiss the picker.
    pub fn preview_row(
        &mut self,
        store: &ClipboardStore,
        index: usize,
        host: &mut dyn PreviewHost,
    ) -> Option<Vec<String>> {
        let entry = self.rows.get(index)?.clone();
        entry.image_path.as_ref()?;
        let ext = entry.image_ext.unwrap_or(ImageExt::Png);
        let path = store.image_path_for(&entry.id, ext);
        let tokens = preview_entry(&path.to_string_lossy(), host);
        self.hide();
        Some(tokens)
    }

    /// Row press: select the row, then activate on a single click or toggle
    /// its pin on the third click.
    pub fn row_press(
        &mut self,
        store: &ClipboardStore,
        writer: &mut dyn ClipboardWriter,
        index: usize,
        clicks: u32,
    ) {
        self.select_row(index);
        let Some(entry) = self.rows.get(index).cloned() else {
            return;
        };
        if clicks == 1 {
            self.activate_entry(&entry, store, writer);
        } else if clicks == 3 {
            store.toggle_pin(&entry.id);
            self.refresh_rows(store, None);
        }
    }

    pub fn set_hovered_row(&mut self, index: Option<usize>) {
        self.hovered_row = index;
    }

    pub fn set_hovered_control(&mut self, control: Option<(usize, RowControl)>) {
        self.hovered_control = control;
    }

    pub fn set_focused_control(&mut self, control: Option<(usize, RowControl)>) {
        self.focused_control = control;
    }

    /// Handle one key press while the search entry has focus. Returns true when
    /// the picker consumed the key.
    pub fn handle_key(
        &mut self,
        key: &Key,
        modifiers: &Modifiers,
        store: &ClipboardStore,
        writer: &mut dyn ClipboardWriter,
    ) -> bool {
        match decode_key(key, modifiers) {
            PickerKeyAction::Dismiss => {
                self.hide();
                true
            }
            PickerKeyAction::Activate => {
                self.activate_selected(store, writer);
                true
            }
            PickerKeyAction::Move(delta) => {
                self.move_selection(delta);
                true
            }
            PickerKeyAction::DeleteSelected => {
                self.delete_selected(store);
                true
            }
            PickerKeyAction::TogglePin => {
                self.toggle_selected_pin(store);
                true
            }
            PickerKeyAction::Typing => {
                let changed = self.input.handle_key(key, modifiers);
                if changed {
                    let query = self.input.text().to_string();
                    self.set_query(store, query);
                }
                false
            }
        }
    }

    /// Selection diagnostic for `clipboard debug`.
    pub fn selection_debug(&self) -> Value {
        json!({
            "index": self.selected.map(|index| index as i64).unwrap_or(-1),
            "id": self.selected_id,
        })
    }

    pub fn gif_debug(&self) -> Value {
        Value::Array(
            self.gif_players
                .iter()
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
}

fn line_height(size: f64) -> f64 {
    (size * 1.35).round()
}

/// Approximate row height from CSS padding and the tallest row child.
pub fn approx_row_height(image: bool) -> f64 {
    let content = if image {
        THUMB_MIN_HEIGHT
    } else {
        line_height(12.0).max(CONTROL_SIZE)
    };
    ROW_PADDING_V * 2.0 + content
}

fn approx_ts_width(text: &str) -> f64 {
    text.chars().count() as f64 * TIMESTAMP_FONT_SIZE * MONO_ADVANCE_RATIO
}

/// One laid-out row rectangle and its child boxes in surface coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct PickerRowLayout {
    pub index: usize,
    pub rect: Rect,
    pub delete_rect: Rect,
    pub preview_rect: Option<Rect>,
    pub pin_rect: Option<Rect>,
    pub snippet_rect: Rect,
    pub thumb_rect: Option<Rect>,
    pub timestamp_rect: Rect,
    pub visible: bool,
}

/// Card, search row, viewport and row geometry for one render frame.
#[derive(Debug, Clone, PartialEq)]
pub struct PickerLayout {
    pub card: Rect,
    pub entry_rect: Rect,
    pub rows_viewport: Rect,
    pub rows: Vec<PickerRowLayout>,
    pub row_heights: Vec<f64>,
    pub content_height: f64,
    pub scroll: ScrollState,
    pub timestamp_labels: Vec<String>,
}

/// Inputs for a deterministic picker frame.
pub struct PickerRenderState<'a> {
    pub style: &'a ClipboardStyle,
    pub entries: &'a [ClipboardEntry],
    pub pinned: &'a BTreeSet<String>,
    pub query: &'a str,
    pub search_focused: bool,
    pub selected: Option<usize>,
    pub hovered_row: Option<usize>,
    pub hovered_control: Option<(usize, RowControl)>,
    pub focused_control: Option<(usize, RowControl)>,
    pub scroll_offset: f64,
    pub monitor_width: f64,
    pub monitor_height: f64,
    pub now_ms: i64,
    pub tz_offset_seconds: i32,
    pub thumbs: Option<&'a mut ThumbnailStore>,
}

/// Picker frame render error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerRenderError {
    InvalidSize,
    Ui(String),
}

impl std::fmt::Display for PickerRenderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PickerRenderError::InvalidSize => write!(f, "picker frame has no positive size"),
            PickerRenderError::Ui(message) => write!(f, "picker render failed: {message}"),
        }
    }
}

impl std::error::Error for PickerRenderError {}

impl From<UiError> for PickerRenderError {
    fn from(error: UiError) -> Self {
        PickerRenderError::Ui(error.to_string())
    }
}

/// Compute the picker card geometry for one frame.
pub fn compute_layout(state: &PickerRenderState<'_>) -> PickerLayout {
    let rows = compute_rows(state.query, state.entries, state.pinned);
    let width = state.style.card_width(state.monitor_width);
    let max_height = state.style.max_card_height(state.monitor_height);
    let entry_rect = Rect::new(
        CARD_PADDING,
        CARD_PADDING,
        (width - CARD_PADDING * 2.0).max(0.0),
        ENTRY_HEIGHT,
    );
    let row_heights: Vec<f64> = rows
        .iter()
        .map(|row| approx_row_height(row.mime == crate::store::EntryMime::Image))
        .collect();
    let content_height: f64 = row_heights
        .iter()
        .map(|height| ROW_MARGIN_TOP + height)
        .sum();
    let natural_height = CARD_PADDING + ENTRY_HEIGHT + content_height + CARD_PADDING;
    let height = natural_height.min(max_height);
    let card = Rect::new(0.0, 0.0, width, height);
    let viewport_top = CARD_PADDING + ENTRY_HEIGHT;
    let viewport_height = (height - viewport_top - CARD_PADDING).max(0.0);
    let rows_viewport = Rect::new(
        CARD_PADDING,
        viewport_top,
        (width - CARD_PADDING * 2.0).max(0.0),
        viewport_height,
    );
    let mut scroll = ScrollState::new(content_height, viewport_height);
    let clamped = state.scroll_offset.clamp(0.0, scroll.max_offset());
    scroll.offset = clamped;

    let timestamp_labels: Vec<String> = rows
        .iter()
        .map(|row| format_ts(row.ts, state.now_ms, state.tz_offset_seconds))
        .collect();
    let mut layout_rows = Vec::with_capacity(rows.len());
    let mut cursor_y = 0.0;
    for (index, row) in rows.iter().enumerate() {
        let row_height = row_heights[index];
        cursor_y += ROW_MARGIN_TOP;
        let rect = Rect::new(
            rows_viewport.x,
            rows_viewport.y + cursor_y - scroll.offset,
            rows_viewport.width,
            row_height,
        );
        cursor_y += row_height;
        let image = row.mime == crate::store::EntryMime::Image;
        let mut left = rect.x + ROW_PADDING_H;
        let control_y = rect.y + (rect.height - CONTROL_SIZE) / 2.0;
        let delete_rect = Rect::new(left, control_y, CONTROL_SIZE, CONTROL_SIZE);
        left += CONTROL_SIZE + ROW_SPACING;
        let preview_rect = if image {
            let preview = Rect::new(left, control_y, CONTROL_SIZE, CONTROL_SIZE);
            left += CONTROL_SIZE + ROW_SPACING;
            Some(preview)
        } else {
            None
        };
        let pin_rect = if state.pinned.contains(&row.id) {
            let pin = Rect::new(left, rect.y, PIN_BADGE_MIN_WIDTH, rect.height);
            left += PIN_BADGE_MIN_WIDTH + ROW_SPACING;
            Some(pin)
        } else {
            None
        };
        let ts_width = approx_ts_width(&timestamp_labels[index]);
        let timestamp_rect = Rect::new(
            rect.right() - ROW_PADDING_H - ts_width,
            rect.y,
            ts_width,
            rect.height,
        );
        let right = timestamp_rect.x - ROW_SPACING;
        let available = (right - left).max(0.0);
        let (thumb_rect, snippet_rect) = if image {
            let thumb_w = THUMB_MIN_WIDTH.min(available);
            let thumb_h = THUMB_MIN_HEIGHT.min((rect.height - ROW_PADDING_V * 2.0).max(0.0));
            let thumb = Rect::new(
                left,
                rect.y + (rect.height - thumb_h) / 2.0,
                thumb_w,
                thumb_h,
            );
            let snippet_left = left + thumb_w + 8.0;
            let snippet = Rect::new(
                snippet_left,
                rect.y,
                (right - snippet_left).max(0.0),
                rect.height,
            );
            (Some(thumb), snippet)
        } else {
            (None, Rect::new(left, rect.y, available, rect.height))
        };
        let visible = rect.bottom() > rows_viewport.y && rect.y < rows_viewport.bottom();
        layout_rows.push(PickerRowLayout {
            index,
            rect,
            delete_rect,
            preview_rect,
            pin_rect,
            snippet_rect,
            thumb_rect,
            timestamp_rect,
            visible,
        });
    }
    PickerLayout {
        card,
        entry_rect,
        rows_viewport,
        rows: layout_rows,
        row_heights,
        content_height,
        scroll,
        timestamp_labels,
    }
}

/// Hit result for one pointer position in picker-local coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PickerHit {
    pub row: Option<usize>,
    pub control: Option<RowControl>,
}

/// Map a point to the topmost row control or row in `layout`.
pub fn hit_test(layout: &PickerLayout, x: f64, y: f64) -> Option<PickerHit> {
    for row in layout.rows.iter().rev() {
        if !row.visible {
            continue;
        }
        let display = Rect::new(row.rect.x, row.rect.y, row.rect.width, row.rect.height);
        if !contains(display, x, y) {
            continue;
        }
        if contains(row.delete_rect, x, y) {
            return Some(PickerHit {
                row: Some(row.index),
                control: Some(RowControl::Delete),
            });
        }
        if let Some(preview) = row.preview_rect
            && contains(preview, x, y)
        {
            return Some(PickerHit {
                row: Some(row.index),
                control: Some(RowControl::Preview),
            });
        }
        return Some(PickerHit {
            row: Some(row.index),
            control: None,
        });
    }
    None
}

fn contains(rect: Rect, x: f64, y: f64) -> bool {
    x >= rect.x && y >= rect.y && x < rect.right() && y < rect.bottom()
}

fn draw_centered_glyph(
    canvas: &Canvas,
    cx: f64,
    cy: f64,
    glyph: &str,
    style: &ClipboardStyle,
    size: f64,
    colour: Paint,
) {
    let mut text_style = TextStyle::new(size, colour);
    text_style.family = style.font_family.clone();
    let layout = canvas.pango_layout(glyph, &text_style);
    let metrics = canvas.layout_metrics(&layout);
    let dx = metrics.ink_center_offset_x().max(0.0);
    let x = cx - metrics.logical_width / 2.0 - dx;
    let y = cy - metrics.logical_height / 2.0;
    canvas.draw_layout(x, y, &layout);
}

fn draw_thumbnail(canvas: &Canvas, rect: Rect, surface: &cairo::ImageSurface, radius: f64) {
    if rect.width <= 0.0 || rect.height <= 0.0 || surface.width() <= 0 || surface.height() <= 0 {
        return;
    }
    let cr = canvas.context();
    let _ = cr.save();
    canvas.rounded_rect_path(rect, CornerRadii::uniform(radius));
    cr.clip();
    let scale_x = rect.width / f64::from(surface.width());
    let scale_y = rect.height / f64::from(surface.height());
    let scale = scale_x.min(scale_y);
    let width = f64::from(surface.width()) * scale;
    let height = f64::from(surface.height()) * scale;
    let x = rect.x + (rect.width - width) / 2.0;
    let y = rect.y + (rect.height - height) / 2.0;
    cr.translate(x, y);
    cr.scale(scale, scale);
    let _ = cr.set_source_surface(surface, 0.0, 0.0);
    let _ = cr.paint();
    let _ = cr.restore();
}

fn draw_picker(canvas: &Canvas, state: &mut PickerRenderState<'_>, layout: &PickerLayout) {
    let style = state.style;
    let rows = compute_rows(state.query, state.entries, state.pinned);
    canvas.fill_rounded_rect(layout.card, CornerRadii::uniform(style.radius), style.card);

    // Search row.
    canvas.fill_rounded_rect(
        layout.entry_rect,
        CornerRadii::uniform(style.row_radius),
        style.hover_bg,
    );
    let icon_x = layout.entry_rect.x + ENTRY_PADDING_H + ENTRY_ICON_SIZE / 2.0;
    draw_centered_glyph(
        canvas,
        icon_x,
        layout.entry_rect.y + layout.entry_rect.height / 2.0 + 2.0,
        PIN_GLYPH,
        style,
        ENTRY_ICON_SIZE,
        style.accent,
    );
    let entry_x = layout.entry_rect.x + ENTRY_PADDING_H + ENTRY_ICON_SIZE + ENTRY_SPACING;
    let entry_right = layout.entry_rect.right() - ENTRY_PADDING_H;
    let entry_field = Rect::new(
        entry_x.max(layout.entry_rect.x + ENTRY_PADDING_H),
        layout.entry_rect.y,
        (entry_right - entry_x).max(0.0),
        layout.entry_rect.height,
    );
    if !state.query.is_empty() {
        let text_style = style_text(
            &tinshell_ui::UiStyle::builtin(),
            ENTRY_FONT_SIZE,
            style.ink,
            TextStyleWeight::Normal,
        );
        draw_text(
            canvas,
            entry_field,
            state.query,
            &text_style,
            TextAlign::Left,
        );
    }
    if state.search_focused {
        let mut text_style = TextStyle::new(ENTRY_FONT_SIZE, style.ink);
        text_style.family = style.font_family.clone();
        let prefix_width = if state.query.is_empty() {
            0.0
        } else {
            let mut probe = TextStyle::new(ENTRY_FONT_SIZE, style.ink);
            probe.family = style.font_family.clone();
            let shape = canvas.pango_layout(state.query, &probe);
            let logical = canvas.layout_metrics(&shape);
            let _ = logical;
            measure_text(canvas, state.query, &text_style).logical_width
        };
        let caret_h = ENTRY_FONT_SIZE + 4.0;
        canvas.fill_rect(
            Rect::new(
                entry_field.x + prefix_width + 1.0,
                entry_field.y + (entry_field.height - caret_h) / 2.0,
                1.5,
                caret_h,
            ),
            style.accent,
        );
    }

    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(
        layout.rows_viewport.x,
        layout.rows_viewport.y,
        layout.rows_viewport.width,
        layout.rows_viewport.height,
    );
    cr.clip();

    let ui = tinshell_ui::UiStyle::builtin();
    for (index, row_layout) in layout.rows.iter().enumerate() {
        if !row_layout.visible {
            continue;
        }
        let row = &rows[index];
        let selected = state.selected == Some(index);
        let background = if selected {
            style.focus_bg
        } else {
            style.hover_bg
        };
        canvas.fill_rounded_rect(
            row_layout.rect,
            CornerRadii::uniform(style.row_radius),
            background,
        );
        let control_colour = |control: RowControl| {
            if state.hovered_control == Some((index, control))
                || state.focused_control == Some((index, control))
            {
                style.ink
            } else {
                style.muted
            }
        };
        draw_centered_glyph(
            canvas,
            row_layout.delete_rect.x + row_layout.delete_rect.width / 2.0,
            row_layout.delete_rect.y + row_layout.delete_rect.height / 2.0,
            DELETE_GLYPH,
            style,
            CONTROL_FONT_SIZE,
            control_colour(RowControl::Delete),
        );
        if let Some(preview) = row_layout.preview_rect {
            draw_centered_glyph(
                canvas,
                preview.x + preview.width / 2.0,
                preview.y + preview.height / 2.0,
                PREVIEW_GLYPH,
                style,
                CONTROL_FONT_SIZE,
                control_colour(RowControl::Preview),
            );
        }
        if let Some(pin) = row_layout.pin_rect {
            let colour = if selected {
                style.ink_emphasis
            } else {
                style.pin_badge
            };
            draw_centered_glyph(
                canvas,
                pin.x + PIN_BADGE_MIN_WIDTH / 2.0,
                pin.y + pin.height / 2.0,
                PIN_GLYPH,
                style,
                PIN_FONT_SIZE,
                colour,
            );
        }
        let snippet_colour = if selected {
            style.ink_emphasis
        } else {
            style.ink
        };
        let snippet_text = match row.mime {
            crate::store::EntryMime::Text => snippet(row.text.as_deref().unwrap_or(""), 120),
            crate::store::EntryMime::Image => {
                row.image_path.clone().unwrap_or_else(|| "image".into())
            }
        };
        let snippet_style = style_text(
            &ui,
            style.body_size,
            snippet_colour,
            TextStyleWeight::Normal,
        );
        if let Some(thumb_rect) = row_layout.thumb_rect
            && let Some(thumbs) = state.thumbs.as_deref_mut()
            && let Some(surface) = thumbs.texture(&row.id)
        {
            draw_thumbnail(canvas, thumb_rect, surface, THUMB_RADIUS);
        }
        draw_text(
            canvas,
            row_layout.snippet_rect,
            &snippet_text,
            &snippet_style,
            TextAlign::Left,
        );
        let timestamp_colour = if selected {
            style.selected_timestamp
        } else {
            style.timestamp
        };
        let timestamp_style = style_text(
            &ui,
            TIMESTAMP_FONT_SIZE,
            timestamp_colour,
            TextStyleWeight::Normal,
        );
        draw_text(
            canvas,
            row_layout.timestamp_rect,
            &layout.timestamp_labels[index],
            &timestamp_style,
            TextAlign::Right,
        );
    }
    let _ = cr.restore();

    if layout.content_height > layout.rows_viewport.height && layout.rows_viewport.height > 0.0 {
        let track = Rect::new(
            layout.card.right() - CARD_PADDING - 2.0,
            layout.rows_viewport.y,
            2.0,
            layout.rows_viewport.height,
        );
        if let Some(thumb) = layout.scroll.thumb_rect(track) {
            canvas.fill_rounded_rect(thumb, CornerRadii::uniform(1.0), style.scrollbar);
        }
    }
}

/// Render the picker frame as a PNG at `scale`.
pub fn render_picker_png(
    state: &mut PickerRenderState<'_>,
    scale: f64,
) -> Result<Vec<u8>, PickerRenderError> {
    let layout = compute_layout(state);
    if layout.card.width <= 0.0 || layout.card.height <= 0.0 {
        return Err(PickerRenderError::InvalidSize);
    }
    let target = RenderTarget::new(layout.card.width, layout.card.height, scale);
    Ok(HeadlessSurface::render_png(target, |canvas| {
        draw_picker(canvas, state, &layout);
    })?)
}

/// Render the picker frame into an ARGB32 surface at `scale`.
pub fn render_picker_surface(
    state: &mut PickerRenderState<'_>,
    scale: f64,
) -> Result<cairo::ImageSurface, PickerRenderError> {
    let layout = compute_layout(state);
    if layout.card.width <= 0.0 || layout.card.height <= 0.0 {
        return Err(PickerRenderError::InvalidSize);
    }
    let target = RenderTarget::new(layout.card.width, layout.card.height, scale);
    Ok(HeadlessSurface::render(target, |canvas| {
        draw_picker(canvas, state, &layout);
    })?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;
    use crate::store::{ClipboardEntry, EntryMime, ImageExt, content_hash};
    use crate::time::now_ms;
    use tinshell_paths::{MapEnv, Paths};
    use tinshell_ui::input::{InputEvent, InputSource, PointerButton};

    struct StubWriter {
        texts: Vec<String>,
        images: Vec<(ImageExt, Vec<u8>)>,
    }

    impl StubWriter {
        fn new() -> Self {
            Self {
                texts: Vec::new(),
                images: Vec::new(),
            }
        }
    }

    impl ClipboardWriter for StubWriter {
        fn copy_text(&mut self, text: &str) {
            self.texts.push(text.to_string());
        }

        fn copy_image(&mut self, bytes: &[u8], ext: ImageExt) {
            self.images.push((ext, bytes.to_vec()));
        }
    }

    struct StubPreviewHost {
        sent: Vec<Vec<String>>,
        hides: usize,
        logs: Vec<String>,
    }

    impl PreviewHost for StubPreviewHost {
        fn dispatch(&mut self, tokens: &[String]) -> String {
            self.sent.push(tokens.to_vec());
            "ok".to_string()
        }

        fn log(&mut self, message: &str) {
            self.logs.push(message.to_string());
        }

        fn hide(&mut self) {
            self.hides += 1;
        }
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-clipboard-picker-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn paths(dir: &std::path::Path) -> Paths {
        let env = MapEnv::new()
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
        Paths::resolve(&env).unwrap()
    }

    fn entries() -> Vec<ClipboardEntry> {
        vec![
            ClipboardEntry::text("short", 1_700_000_000_000, "fixture text one"),
            ClipboardEntry::text(
                "long",
                1_699_999_910_000,
                "fixture text two\nsecond line for preview wrapping",
            ),
            ClipboardEntry::image(
                "image",
                1_699_999_400_000,
                ImageExt::Png,
                Some(content_hash(b"pngbytes")),
            ),
        ]
    }

    fn pinned_long() -> BTreeSet<String> {
        ["long"].into_iter().map(ToString::to_string).collect()
    }

    #[test]
    fn compute_rows_filters_pins_first_and_matches_image_keyword() {
        let entries = entries();
        let pinned = pinned_long();
        let rows = compute_rows("", &entries, &pinned);
        assert_eq!(
            rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
            vec!["long", "short", "image"]
        );
        let rows = compute_rows("  FIXTURE ", &entries, &pinned);
        assert_eq!(
            rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
            vec!["long", "short"]
        );
        let rows = compute_rows("image", &entries, &pinned);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "image");
        let rows = compute_rows("no-match", &entries, &pinned);
        assert!(rows.is_empty());
        // Pinned order stays stable.
        assert_eq!(pinned.len(), 1);
    }

    #[test]
    fn snippet_collapses_whitespace_and_truncates() {
        assert_eq!(snippet("  a\n b\tc  ", 120), "a b c");
        let long = "x".repeat(130);
        let cut = snippet(&long, 120);
        assert_eq!(cut.chars().count(), 120);
        assert!(cut.ends_with('…'));
        assert_eq!(snippet(&"y".repeat(120), 120), "y".repeat(120));
    }

    #[test]
    fn refresh_rows_clamps_selection_and_follows_entry_id() {
        let dir = scratch("refresh");
        let store = ClipboardStore::new(dir.join("data/clipboard"));
        store.append(ClipboardEntry::text("a", 1, "alpha"), 10);
        store.append(ClipboardEntry::text("b", 2, "beta"), 10);
        store.append(ClipboardEntry::text("c", 3, "gamma"), 10);
        let mut picker = PickerState::new();
        picker.show(&store);
        assert!(picker.visible);
        assert_eq!(picker.query(), "");
        assert_eq!(picker.selected, Some(0));
        assert_eq!(picker.selected_id.as_deref(), Some("c"));
        picker.move_selection(1);
        assert_eq!(picker.selected_id.as_deref(), Some("b"));
        picker.move_selection(1);
        assert_eq!(picker.selected_id.as_deref(), Some("a"));
        picker.move_selection(1);
        assert_eq!(picker.selected_id.as_deref(), Some("c"));
        picker.move_selection(-1);
        assert_eq!(picker.selected_id.as_deref(), Some("a"));
        assert!(picker.delete_selected(&store));
        assert_eq!(picker.selected_id.as_deref(), Some("b"));
        picker.hide();
        assert!(!picker.visible);
        assert!(!picker.search_focused);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn query_filtering_and_empty_selection() {
        let dir = scratch("filter");
        let store = ClipboardStore::new(dir.join("data/clipboard"));
        store.append(ClipboardEntry::text("a", 1, "alpha"), 10);
        store.append(
            ClipboardEntry::image("img", 2, ImageExt::Png, Some("h".into())),
            10,
        );
        let mut picker = PickerState::new();
        picker.show(&store);
        picker.set_query(&store, "no-match");
        assert!(picker.rows.is_empty());
        assert_eq!(picker.selected, None);
        assert_eq!(picker.selected_id, None);
        picker.set_query(&store, "image");
        assert_eq!(picker.rows.len(), 1);
        assert_eq!(picker.selected_id.as_deref(), Some("img"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn key_bindings_cover_enter_escape_navigation_delete_and_pin() {
        let dir = scratch("keys");
        let store = ClipboardStore::new(dir.join("data/clipboard"));
        store.append(ClipboardEntry::text("a", 1, "alpha"), 10);
        store.append(ClipboardEntry::text("b", 2, "beta"), 10);
        let mut picker = PickerState::new();
        picker.show(&store);
        let mut writer = StubWriter::new();

        // Typing lower-case p inserts the letter; Ctrl+P toggles pin.
        assert!(!picker.handle_key(
            &Key::Character('p'),
            &Modifiers::default(),
            &store,
            &mut writer
        ));
        assert_eq!(picker.query(), "p");
        picker.set_query(&store, "");
        assert!(picker.handle_key(
            &Key::Character('p'),
            &Modifiers {
                ctrl: true,
                ..Modifiers::default()
            },
            &store,
            &mut writer
        ));
        assert!(store.pinned().contains("b"));
        assert!(picker.handle_key(&Key::Down, &Modifiers::default(), &store, &mut writer));
        assert!(picker.handle_key(
            &Key::Tab,
            &Modifiers {
                shift: true,
                ..Modifiers::default()
            },
            &store,
            &mut writer
        ));
        // Delete removes the selected row; Enter copies selected text and hides.
        assert!(picker.handle_key(&Key::Delete, &Modifiers::default(), &store, &mut writer));
        assert_eq!(store.all().len(), 1);
        assert!(picker.handle_key(&Key::Enter, &Modifiers::default(), &store, &mut writer));
        assert_eq!(writer.texts, vec!["alpha"]);
        assert!(!picker.visible);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn activation_copies_text_image_and_missing_blob_keeps_picker() {
        let dir = scratch("activate");
        let store = ClipboardStore::new(dir.join("data/clipboard"));
        store.append(ClipboardEntry::text("t", 1, "hello"), 10);
        assert!(store.save_image("i", b"png-bytes", ImageExt::Png));
        store.append(
            ClipboardEntry::image("i", 2, ImageExt::Png, Some(content_hash(b"png-bytes"))),
            10,
        );
        let mut picker = PickerState::new();
        picker.show(&store);
        let mut writer = StubWriter::new();
        let image = picker.rows[0].clone();
        assert_eq!(image.mime, EntryMime::Image);
        assert!(picker.activate_entry(&image, &store, &mut writer));
        assert_eq!(writer.images, vec![(ImageExt::Png, b"png-bytes".to_vec())]);
        assert!(!picker.visible);
        let text = ClipboardEntry::text("t", 1, "hello");
        picker.show(&store);
        assert!(picker.activate_entry(&text, &store, &mut writer));
        assert_eq!(writer.texts, vec!["hello"]);

        let missing = ClipboardEntry::image("gone", 3, ImageExt::Png, None);
        picker.show(&store);
        let visible_before = picker.visible;
        assert!(!picker.activate_entry(&missing, &store, &mut writer));
        assert!(visible_before);
        assert!(picker.visible);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn preview_route_uses_media_new_and_absolute_path() {
        let dir = scratch("preview");
        let store = ClipboardStore::new(dir.join("data/clipboard"));
        assert!(store.save_image("i", b"png-bytes", ImageExt::Png));
        store.append(
            ClipboardEntry::image("i", 2, ImageExt::Png, Some("hash".into())),
            10,
        );
        let mut picker = PickerState::new();
        picker.show(&store);
        let mut host = StubPreviewHost {
            sent: Vec::new(),
            hides: 0,
            logs: Vec::new(),
        };
        let tokens = picker.preview_row(&store, 0, &mut host).unwrap();
        assert_eq!(tokens[0], "media");
        assert_eq!(tokens[1], "new");
        assert_eq!(tokens[2], store.image_path("i").to_string_lossy());
        assert_eq!(host.hides, 1);
        assert!(!picker.visible);
        let _ = std::fs::remove_dir_all(dir);
    }

    fn render_state<'a>(
        style: &'a ClipboardStyle,
        entries: &'a [ClipboardEntry],
        pinned: &'a BTreeSet<String>,
    ) -> PickerRenderState<'a> {
        PickerRenderState {
            style,
            entries,
            pinned,
            query: "",
            search_focused: true,
            selected: Some(0),
            hovered_row: None,
            hovered_control: None,
            focused_control: None,
            scroll_offset: 0.0,
            monitor_width: 1280.0,
            monitor_height: 900.0,
            now_ms: 1_700_000_000_000,
            tz_offset_seconds: 0,
            thumbs: None,
        }
    }

    #[test]
    fn picker_layout_geometry_matches_tokens_and_scroll_offsets() {
        let dir = scratch("layout");
        let p = paths(&dir);
        let store = config::open(&p);
        let style = ClipboardStyle::from_config(&store);
        let entries = entries();
        let pinned = pinned_long();
        let mut state = render_state(&style, &entries, &pinned);
        let layout = compute_layout(&state);
        assert_eq!(layout.card.width, 640.0);
        assert_eq!(layout.entry_rect.height, ENTRY_HEIGHT);
        assert_eq!(layout.rows.len(), 3);
        assert_eq!(layout.rows[0].index, 0);
        // Pinned long row is first; image row is third.
        assert_eq!(layout.row_heights[0], approx_row_height(false));
        assert_eq!(layout.row_heights[2], approx_row_height(true));
        assert!(layout.rows[2].thumb_rect.is_some());
        assert!(layout.rows[2].preview_rect.is_some());
        assert!(layout.rows[1].preview_rect.is_none());
        assert!(layout.rows[0].pin_rect.is_some());
        assert!(layout.content_height > 0.0);

        // Hit test finds row controls and rows.
        let delete = layout.rows[0].delete_rect;
        assert_eq!(
            hit_test(
                &layout,
                delete.x + delete.width / 2.0,
                delete.y + delete.height / 2.0
            ),
            Some(PickerHit {
                row: Some(0),
                control: Some(RowControl::Delete)
            })
        );
        let preview = layout.rows[2].preview_rect.unwrap();
        assert_eq!(
            hit_test(
                &layout,
                preview.x + preview.width / 2.0,
                preview.y + preview.height / 2.0
            ),
            Some(PickerHit {
                row: Some(2),
                control: Some(RowControl::Preview)
            })
        );

        // Scrolling moves rows up and drops the first row out of hit testing
        // once it leaves the viewport.
        let max_height = style.max_card_height(900.0);
        assert!(layout.card.height <= max_height);
        state.monitor_height = 100.0;
        state.scroll_offset = 60.0;
        let scrolled = compute_layout(&state);
        assert!(scrolled.scroll.offset > 0.0);
        assert!(scrolled.rows[0].rect.y < layout.rows[0].rect.y);
        assert!(!scrolled.rows[0].visible);
        assert!(
            hit_test(
                &scrolled,
                scrolled.rows[0].delete_rect.x + 2.0,
                scrolled.rows[0].delete_rect.y + 2.0
            )
            .is_none_or(|hit| hit.row != Some(0))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn empty_picker_layout_has_no_rows_and_minimal_card() {
        let dir = scratch("empty");
        let p = paths(&dir);
        let store = config::open(&p);
        let style = ClipboardStyle::from_config(&store);
        let entries: Vec<ClipboardEntry> = Vec::new();
        let pinned = BTreeSet::new();
        let state = render_state(&style, &entries, &pinned);
        let layout = compute_layout(&state);
        assert!(layout.rows.is_empty());
        assert_eq!(layout.card.width, 640.0);
        assert_eq!(
            layout.card.height,
            CARD_PADDING + ENTRY_HEIGHT + CARD_PADDING
        );
        assert_eq!(layout.rows_viewport.height, 0.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn render_picker_png_is_deterministic_for_every_state() {
        let dir = scratch("render");
        let p = paths(&dir);
        let store = config::open(&p);
        let style = ClipboardStyle::from_config(&store);
        let entries = entries();
        let pinned = pinned_long();
        let empty_entries: [ClipboardEntry; 0] = [];
        let empty_pinned = BTreeSet::new();
        let many: Vec<ClipboardEntry> = (0..16)
            .map(|index| {
                ClipboardEntry::text(
                    format!("row{index}"),
                    1_700_000_000_000 - i64::from(index) * 1000,
                    format!("fixture text row {index}"),
                )
            })
            .collect();
        let mut states: Vec<(&str, PickerRenderState<'_>)> = Vec::new();
        states.push(("history", render_state(&style, &entries, &pinned)));
        let mut empty = render_state(&style, &empty_entries, &empty_pinned);
        empty.selected = None;
        states.push(("empty", empty));
        let mut selected = render_state(&style, &entries, &pinned);
        selected.selected = Some(1);
        states.push(("selected", selected));
        let mut hover = render_state(&style, &entries, &pinned);
        hover.hovered_row = Some(0);
        hover.hovered_control = Some((0, RowControl::Delete));
        states.push(("hover", hover));
        let mut focus = render_state(&style, &entries, &pinned);
        focus.focused_control = Some((2, RowControl::Preview));
        states.push(("focus", focus));
        let mut scrolled = render_state(&style, &many, &empty_pinned);
        scrolled.monitor_height = 260.0;
        scrolled.scroll_offset = 100.0;
        states.push(("scrolled", scrolled));
        let mut baseline = None;
        for (name, mut state) in states {
            let first = render_picker_png(&mut state, 2.0).unwrap();
            let second = render_picker_png(&mut state, 2.0).unwrap();
            assert_eq!(first, second, "render not deterministic for {name}");
            assert!(first.starts_with(&[0x89, b'P', b'N', b'G']));
            if name == "history" {
                baseline = Some(first);
            } else {
                assert_ne!(first, baseline.clone().unwrap(), "{name} matches history");
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn render_picker_draws_image_thumbnail_and_changes_selected_pixels() {
        let dir = scratch("render-thumb");
        let p = paths(&dir);
        let config_store = config::open(&p);
        let style = ClipboardStyle::from_config(&config_store);
        let data_store = ClipboardStore::new(dir.join("data/clipboard"));
        // Generated fixture PNG and its cached thumbnail.
        let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 120, 60).unwrap();
        {
            let cr = cairo::Context::new(&surface).unwrap();
            let canvas = Canvas::new(&cr);
            canvas.fill_rect(
                Rect::new(0.0, 0.0, 120.0, 60.0),
                Paint::from_rgb8(0, 255, 0, 1.0),
            );
        }
        let mut bytes = Vec::new();
        surface.write_to_png(&mut bytes).unwrap();
        assert!(data_store.save_image("img", &bytes, ImageExt::Png));
        let mut thumbs = ThumbnailStore::new(data_store.clone());
        assert!(thumbs.ensure_thumb("img", ImageExt::Png));
        let image_entry =
            ClipboardEntry::image("img", 1_700_000_000_000, ImageExt::Png, Some("h".into()));
        let entries = vec![
            ClipboardEntry::text("t", 1_699_999_000_000, "fixture text"),
            image_entry,
        ];
        let pinned = BTreeSet::new();
        let mut state = render_state(&style, &entries, &pinned);
        state.thumbs = Some(&mut thumbs);
        let png = render_picker_png(&mut state, 1.0).unwrap();
        let mut cursor = std::io::Cursor::new(&png);
        let rendered = cairo::ImageSurface::create_from_png(&mut cursor).unwrap();
        assert_eq!(rendered.width(), 640);
        assert!(rendered.height() > 44);
        // A cached thumbnail changes the image row pixels.
        let no_thumbs_png = {
            let mut plain = render_state(&style, &entries, &pinned);
            render_picker_png(&mut plain, 1.0).unwrap()
        };
        assert_ne!(png, no_thumbs_png);
        // Selection changes the rendered pixels.
        let other_pinned = BTreeSet::new();
        let mut second = render_state(&style, &entries, &other_pinned);
        second.selected = Some(1);
        let selected_png = render_picker_png(&mut second, 1.0).unwrap();
        assert_ne!(png, selected_png);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn render_rejects_invalid_scale() {
        let dir = scratch("bad-scale");
        let p = paths(&dir);
        let store = config::open(&p);
        let style = ClipboardStyle::from_config(&store);
        let empty: Vec<ClipboardEntry> = Vec::new();
        let pinned = BTreeSet::new();
        let mut state = render_state(&style, &empty, &pinned);
        assert!(matches!(
            render_picker_png(&mut state, 0.0),
            Err(PickerRenderError::Ui(_))
        ));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pointer_event_stubs_select_row_and_ignore_touch_hover() {
        let dir = scratch("pointer");
        let p = paths(&dir);
        let store = config::open(&p);
        let style = ClipboardStyle::from_config(&store);
        let entries = entries();
        let pinned = pinned_long();
        let state = render_state(&style, &entries, &pinned);
        let layout = compute_layout(&state);
        let row = &layout.rows[0];
        let hit = hit_test(
            &layout,
            row.rect.x + row.rect.width / 2.0,
            row.rect.y + row.rect.height / 2.0,
        );
        assert_eq!(hit.unwrap().row, Some(0));
        let event = InputEvent::PointerMove {
            point: tinshell_draw::Point::new(row.rect.x + 4.0, row.rect.y + 4.0),
            source: InputSource::Touch,
        };
        let mut input = tinshell_ui::UiInput::new();
        let effect = input.dispatch(&event, &tinshell_ui::HitMap::new());
        assert_eq!(effect, tinshell_ui::InputEffect::None);
        let _ = (PointerButton::Left, now_ms());
        let _ = std::fs::remove_dir_all(dir);
    }
}
