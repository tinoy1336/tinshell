//! Clipboard picker state, row filtering, interactions and deterministic
//! Cairo/Pango rendering.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

use serde_json::{Value, json};
use tinshell_app::FileClipboard;
use tinshell_app::clipboard::{SystemFileClipboard, parse_file_list};
use tinshell_draw::{
    Canvas, CornerRadii, LayoutMetrics, Paint, Point, Rect, TextStyle, TextStyleWeight,
};
use tinshell_paths::Deployment;
use tinshell_ui::input::{Key, Modifiers};
use tinshell_ui::pango::Layout;
use tinshell_ui::scroll::{
    FlickScroll, ScrollSource, ScrollState, Scrollbar, ScrollbarHit, ScrollbarLayout, ScrollbarSpec,
};
use tinshell_ui::{HeadlessSurface, RenderTarget, SystemTextClipboard, TextInput, UiError};

use crate::capture::{CaptureBackend, LiveBackend};
use crate::gif::GifPlayers;
use crate::preview::{PreviewHost, annotate_entry, preview_entry};
use crate::store::{ClipboardEntry, ClipboardStore, ImageExt, RESTORE_TEXT_MAX_BYTES};
use crate::style::ClipboardStyle;
use crate::thumbs::ThumbnailStore;
use crate::time::format_picker_ts_with_offset;

pub const PIN_GLYPH: &str = "\u{f4d8}";
pub const DELETE_GLYPH: &str = "\u{f0a7a}";
pub const PAINTBRUSH_GLYPH: &str = "\u{f00e3}";
pub const PREVIEW_GLYPH: &str = "\u{f06d0}";

pub const CARD_PADDING: f64 = 6.0;
pub const ENTRY_PADDING_V: f64 = 6.0;
pub const ENTRY_PADDING_H: f64 = 12.0;
pub const ENTRY_SPACING: f64 = 14.0;
pub const ENTRY_FONT_SIZE: f64 = 16.0;
pub const ENTRY_ICON_SIZE: f64 = 14.0;
pub const ENTRY_HEIGHT: f64 = 34.0;
pub const ROW_PADDING_V: f64 = 6.0;
pub const ROW_PADDING_H: f64 = 12.0;
pub const ROW_MARGIN_TOP: f64 = 6.0;
pub const ROW_SPACING: f64 = 10.0;
pub const CONTROL_SIZE: f64 = 18.0;
pub const PIN_BADGE_MIN_WIDTH: f64 = 16.0;
pub const THUMB_MIN_WIDTH: f64 = 96.0;
pub const THUMB_MIN_HEIGHT: f64 = 64.0;
pub const THUMB_RADIUS: f64 = 8.0;
pub const TIMESTAMP_FONT_SIZE: f64 = 10.0;
pub const PIN_FONT_SIZE: f64 = 11.0;
pub const CONTROL_FONT_SIZE: f64 = 12.0;
pub const MONO_ADVANCE_RATIO: f64 = 0.6;
pub const PICKER_SCROLLBAR_HIT_WIDTH: f64 = 14.0;

#[derive(Debug, Clone, PartialEq)]
struct MeasureEntry {
    text: String,
    family: String,
    size_bits: u64,
    width_bits: u64,
    width_some: bool,
    ellipsize: bool,
    metrics: LayoutMetrics,
}

const MEASURE_CACHE_CAP: usize = 1024;

#[derive(Default)]
struct MeasureCache {
    buckets: HashMap<u64, Vec<MeasureEntry>>,
    count: usize,
}

thread_local! {
    static MEASURE_CACHE: RefCell<MeasureCache> = RefCell::new(MeasureCache::default());
}

fn hash_measure_key(
    text: &str,
    family: &str,
    size_bits: u64,
    width: Option<f64>,
    ellipsize: bool,
) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for byte in bytes {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    feed(text.as_bytes());
    feed(&[0]);
    feed(family.as_bytes());
    feed(&size_bits.to_le_bytes());
    let width_bits = width.map(f64::to_bits).unwrap_or(0);
    feed(&width_bits.to_le_bytes());
    feed(&[u8::from(width.is_some()), u8::from(ellipsize)]);
    hash
}

#[allow(clippy::too_many_arguments)]
fn cached_metrics(
    text: &str,
    family: &str,
    size: f64,
    width: Option<f64>,
    ellipsize: bool,
    compute: impl FnOnce() -> LayoutMetrics,
) -> LayoutMetrics {
    let size_bits = size.to_bits();
    let width_bits = width.map(f64::to_bits).unwrap_or(0);
    let width_some = width.is_some();
    let hash = hash_measure_key(text, family, size_bits, width, ellipsize);
    MEASURE_CACHE.with(|cache| {
        {
            let cache = cache.borrow();
            if let Some(bucket) = cache.buckets.get(&hash)
                && let Some(entry) = bucket.iter().find(|entry| {
                    entry.text == text
                        && entry.family == family
                        && entry.size_bits == size_bits
                        && entry.width_bits == width_bits
                        && entry.width_some == width_some
                        && entry.ellipsize == ellipsize
                })
            {
                return entry.metrics;
            }
        }
        let metrics = compute();
        let mut cache = cache.borrow_mut();
        if cache.count >= MEASURE_CACHE_CAP {
            cache.buckets.clear();
            cache.count = 0;
        }
        cache.buckets.entry(hash).or_default().push(MeasureEntry {
            text: text.to_string(),
            family: family.to_string(),
            size_bits,
            width_bits,
            width_some,
            ellipsize,
            metrics,
        });
        cache.count += 1;
        metrics
    })
}

#[cfg(test)]
fn measure_cache_len() -> usize {
    MEASURE_CACHE.with(|cache| cache.borrow().count)
}

/// Interactive notes-style thin strip anchored to the rows viewport edge.
pub fn picker_scrollbar_spec() -> ScrollbarSpec {
    let mut spec = ScrollbarSpec::notes();
    spec.inset = 0.0;
    spec.margin = 0.0;
    spec.interactive = true;
    spec.hit_width = PICKER_SCROLLBAR_HIT_WIDTH;
    spec
}

/// Row controls that can be hovered, focused or clicked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowControl {
    Delete,
    Annotate,
    Preview,
}

/// Why a picker activation could not write the selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardWriteError {
    DevelopmentIsolation,
    Unavailable,
}

impl std::fmt::Display for ClipboardWriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DevelopmentIsolation => write!(f, "development-isolation"),
            Self::Unavailable => write!(f, "clipboard-unavailable"),
        }
    }
}

/// Clipboard write side used by picker activation.
pub trait ClipboardWriter {
    fn copy_text(&mut self, text: &str) -> Result<(), ClipboardWriteError>;
    fn copy_files(&mut self, paths: &[String]) -> Result<(), ClipboardWriteError>;
    fn copy_image(&mut self, bytes: &[u8], ext: ImageExt) -> Result<(), ClipboardWriteError>;
}

/// Live writer through `wl-copy`. Non-production deployments refuse writes.
#[derive(Debug, Clone, Copy)]
pub struct LiveClipboardWriter {
    deployment: Deployment,
}

impl LiveClipboardWriter {
    pub fn new(deployment: Deployment) -> Self {
        Self { deployment }
    }
}

impl ClipboardWriter for LiveClipboardWriter {
    fn copy_text(&mut self, text: &str) -> Result<(), ClipboardWriteError> {
        if self.deployment != Deployment::Production {
            return Err(ClipboardWriteError::DevelopmentIsolation);
        }
        LiveBackend::new(self.deployment).claim_text(text);
        Ok(())
    }

    fn copy_files(&mut self, paths: &[String]) -> Result<(), ClipboardWriteError> {
        if self.deployment != Deployment::Production {
            return Err(ClipboardWriteError::DevelopmentIsolation);
        }
        SystemFileClipboard::new(self.deployment)
            .publish_files(paths)
            .map_err(|_| ClipboardWriteError::Unavailable)
    }

    fn copy_image(&mut self, bytes: &[u8], ext: ImageExt) -> Result<(), ClipboardWriteError> {
        if self.deployment != Deployment::Production {
            return Err(ClipboardWriteError::DevelopmentIsolation);
        }
        LiveBackend::new(self.deployment).claim_image(bytes, ext);
        Ok(())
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
        let text_match = entry.mime.is_text_like()
            && entry
                .text
                .as_deref()
                .unwrap_or("")
                .to_lowercase()
                .contains(&q);
        image_match || text_match
    };
    let shown: Vec<&ClipboardEntry> = entries.iter().filter(|entry| matches(entry)).collect();
    let mut rows = Vec::with_capacity(shown.len());
    rows.extend(
        shown
            .iter()
            .filter(|entry| pinned.contains(&entry.id))
            .map(|entry| (*entry).clone()),
    );
    rows.extend(
        shown
            .iter()
            .filter(|entry| !pinned.contains(&entry.id))
            .map(|entry| (*entry).clone()),
    );
    rows
}

/// Collapse whitespace and cap a snippet. Reading stops once the cap is
/// exceeded so a giant payload cannot be cloned or joined.
pub fn snippet(text: &str, max: usize) -> String {
    let mut one = String::new();
    let mut chars = 0usize;
    let mut pending_space = false;
    let mut inspected = 0usize;
    let mut truncated = false;
    let limit = max.saturating_add(1).saturating_mul(16).max(256);
    for ch in text.chars() {
        inspected += 1;
        if inspected > limit {
            if chars > 0 {
                truncated = true;
            }
            break;
        }
        if ch.is_whitespace() {
            if chars > 0 {
                pending_space = true;
            }
            continue;
        }
        if pending_space {
            pending_space = false;
            if chars >= max.saturating_add(1) {
                truncated = true;
                break;
            }
            one.push(' ');
            chars += 1;
        }
        if chars >= max.saturating_add(1) {
            truncated = true;
            break;
        }
        one.push(ch);
        chars += 1;
    }
    if chars > max {
        truncated = true;
    }
    if truncated {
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
    pub flick: FlickScroll,
    pub scrollbar: Scrollbar,
    pub hovered_row: Option<usize>,
    pub hovered_control: Option<(usize, RowControl)>,
    pub focused_control: Option<(usize, RowControl)>,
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
            flick: FlickScroll::new(),
            scrollbar: Scrollbar::new(picker_scrollbar_spec()),
            hovered_row: None,
            hovered_control: None,
            focused_control: None,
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
        let all = store.preview_rows();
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

    /// Scroll from user input and wake the retractible scrollbar.
    pub fn scroll_by_at(&mut self, dy: f64, now_ms: i64) -> bool {
        let changed = self.scroll.scroll_by(dy);
        if changed {
            self.note_scrollbar_activity(now_ms);
        }
        changed
    }

    /// Record one axis input and apply its immediate delta. Wheel input stays
    /// stepwise; touchpad input samples velocity for a kinetic glide.
    pub fn flick_input(
        &mut self,
        dx: f64,
        dy: f64,
        source: ScrollSource,
        stop: bool,
        timestamp_ms: u64,
        wall_now_ms: i64,
    ) -> bool {
        self.flick.input(dx, dy, source, stop, timestamp_ms);
        if dy != 0.0 {
            self.scroll_by_at(dy, wall_now_ms)
        } else {
            false
        }
    }

    /// Advance one kinetic frame against the rows viewport bounds.
    pub fn advance_flick(&mut self, now_ms: u64, wall_now_ms: i64) -> bool {
        if !self.flick.is_active() {
            return false;
        }
        let before = self.scroll.offset;
        let _ = self
            .flick
            .advance_scroll_state(&mut self.scroll, now_ms as f64);
        let changed = (self.scroll.offset - before).abs() > f64::EPSILON;
        if changed {
            self.note_scrollbar_activity(wall_now_ms);
        }
        changed
    }

    /// Cancel an active kinetic glide.
    pub fn cancel_flick(&mut self) {
        self.flick.cancel();
    }

    /// Next kinetic frame or gesture-release deadline.
    pub fn flick_deadline_ms(&self, now_ms: u64, framerate: f64) -> Option<u64> {
        self.flick
            .next_deadline_ms(now_ms as f64, framerate)
            .map(|deadline| deadline.ceil().max(now_ms as f64) as u64)
    }

    /// Sync content and viewport bounds from a freshly computed layout.
    pub fn sync_scroll_metrics(&mut self, content: f64, viewport: f64) {
        self.scroll.resize(content, viewport);
    }

    pub fn note_scrollbar_activity(&mut self, now_ms: i64) {
        self.scrollbar.note_activity(now_ms as f64);
        self.scrollbar.tick(now_ms as f64);
    }

    pub fn set_scrollbar_pointer(&mut self, near: bool, hover: bool, now_ms: i64) {
        self.scrollbar.set_pointer(near, hover, now_ms as f64);
        self.scrollbar.tick(now_ms as f64);
    }

    pub fn tick_scrollbar(&mut self, now_ms: i64) {
        self.scrollbar.tick(now_ms as f64);
    }

    pub fn scrollbar_deadline_ms(&self, now_ms: i64, framerate: f64) -> Option<i64> {
        self.scrollbar
            .next_deadline_ms(now_ms as f64, framerate)
            .map(|deadline| deadline.ceil() as i64)
    }

    pub fn scrollbar_hit(&self, layout: &PickerLayout, x: f64, y: f64) -> Option<ScrollbarHit> {
        self.scrollbar
            .hit_test(layout.rows_viewport, &layout.scroll, Point::new(x, y))
    }

    /// Begin a scrollbar press: track clicks jump first, then a thumb drag
    /// tracks the pointer. Returns the thumb grab offset.
    pub fn begin_scrollbar_press(
        &mut self,
        layout: &PickerLayout,
        x: f64,
        y: f64,
        now_ms: i64,
    ) -> Option<f64> {
        self.scroll
            .resize(layout.content_height, layout.rows_viewport.height);
        self.scroll.scroll_to(layout.scroll.offset);
        let point = Point::new(x, y);
        let viewport = layout.rows_viewport;
        let hit = self.scrollbar.hit_test(viewport, &layout.scroll, point)?;
        if hit == ScrollbarHit::Track
            && let Some(offset) = self
                .scrollbar
                .track_click_offset(viewport, &layout.scroll, point)
        {
            self.scroll.scroll_to(offset);
        }
        self.note_scrollbar_activity(now_ms);
        let state = ScrollState {
            offset: self.scroll.offset,
            content: layout.content_height,
            viewport: layout.rows_viewport.height,
        };
        let grab_offset = self
            .scrollbar
            .layout(viewport, &state)
            .map(|scrollbar| point.y - scrollbar.thumb.y)
            .unwrap_or(0.0);
        Some(grab_offset)
    }

    /// Continue a thumb drag against the current layout bounds.
    pub fn drag_scrollbar(
        &mut self,
        layout: &PickerLayout,
        x: f64,
        y: f64,
        grab_offset: f64,
        now_ms: i64,
    ) -> bool {
        self.scroll
            .resize(layout.content_height, layout.rows_viewport.height);
        self.scroll.scroll_to(layout.scroll.offset);
        let state = ScrollState {
            offset: self.scroll.offset,
            content: layout.content_height,
            viewport: layout.rows_viewport.height,
        };
        let changed = self
            .scrollbar
            .drag_offset(layout.rows_viewport, &state, Point::new(x, y), grab_offset)
            .is_some_and(|offset| self.scroll.scroll_to(offset));
        self.note_scrollbar_activity(now_ms);
        changed
    }

    pub fn show(&mut self, store: &ClipboardStore) {
        self.input.clear();
        self.selected = Some(0);
        self.selected_id = None;
        self.hovered_row = None;
        self.hovered_control = None;
        self.scrollbar = Scrollbar::new(picker_scrollbar_spec());
        self.flick.cancel();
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
        self.scrollbar = Scrollbar::new(picker_scrollbar_spec());
        self.flick.cancel();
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

    /// Copy one entry and dismiss the picker. A missing image blob or refused
    /// write leaves the picker open and returns false.
    pub fn activate_entry(
        &mut self,
        entry: &ClipboardEntry,
        store: &ClipboardStore,
        writer: &mut dyn ClipboardWriter,
    ) -> bool {
        match entry.mime {
            crate::store::EntryMime::Text => {
                if entry.text.is_some() {
                    let loaded;
                    let text = if entry.text_truncated {
                        let Some(full) =
                            store.bounded_entry_text(&entry.id, RESTORE_TEXT_MAX_BYTES)
                        else {
                            return false;
                        };
                        loaded = full;
                        loaded.as_str()
                    } else {
                        entry.text.as_deref().unwrap_or("")
                    };
                    if writer.copy_text(text).is_err() {
                        return false;
                    }
                }
            }
            crate::store::EntryMime::Files => {
                let loaded;
                let payload = if entry.text_truncated {
                    let Some(full) = store.bounded_entry_text(&entry.id, RESTORE_TEXT_MAX_BYTES)
                    else {
                        return false;
                    };
                    loaded = full;
                    loaded.as_str()
                } else {
                    entry.text.as_deref().unwrap_or("")
                };
                let paths = parse_file_list(payload);
                if paths.is_empty() || writer.copy_files(&paths).is_err() {
                    return false;
                }
            }
            crate::store::EntryMime::Image => {
                if let Some(image_path) = &entry.image_path {
                    let path: PathBuf = store.dir().join(image_path);
                    let Ok(bytes) = std::fs::read(&path) else {
                        return false;
                    };
                    let ext = entry.image_ext.unwrap_or(ImageExt::Png);
                    if writer.copy_image(&bytes, ext).is_err() {
                        return false;
                    }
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

    /// Open an image row's stored image path in annotate and dismiss the picker.
    pub fn annotate_row(
        &mut self,
        store: &ClipboardStore,
        index: usize,
        host: &mut dyn PreviewHost,
    ) -> Option<Vec<String>> {
        let entry = self.rows.get(index)?.clone();
        let image_path = entry.image_path.as_ref()?;
        let path = store.dir().join(image_path);
        let tokens = annotate_entry(&path.to_string_lossy(), host);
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
                let mut clipboard = SystemTextClipboard;
                let before = self.input.text().to_string();
                let changed = self
                    .input
                    .handle_key_with_clipboard(key, modifiers, &mut clipboard);
                if changed && self.input.text() != before {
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

/// One laid-out row rectangle and its child boxes in surface coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct PickerRowLayout {
    pub index: usize,
    pub rect: Rect,
    pub delete_rect: Rect,
    pub annotate_rect: Option<Rect>,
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
    pub scrollbar: Option<ScrollbarLayout>,
    pub timestamp_labels: Vec<String>,
    pub scale_x: f64,
    pub scale_y: f64,
}

/// Inputs for a deterministic picker frame.
pub struct PickerRenderState<'a> {
    pub style: &'a ClipboardStyle,
    pub entries: &'a [ClipboardEntry],
    pub pinned: &'a BTreeSet<String>,
    pub query: &'a str,
    pub query_cursor: usize,
    pub query_selection: Option<(usize, usize)>,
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
    pub gifs: Option<&'a GifPlayers>,
    pub scrollbar: Option<&'a Scrollbar>,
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
    compute_layout_with_rows(state).0
}

fn compute_layout_with_rows(state: &PickerRenderState<'_>) -> (PickerLayout, Vec<ClipboardEntry>) {
    let rows = compute_rows(state.query, state.entries, state.pinned);
    let width = state.style.card_width(state.monitor_width);
    let max_height = state.style.max_card_height(state.monitor_height);
    let timestamp_labels: Vec<String> = rows
        .iter()
        .map(|row| format_ts(row.ts, state.now_ms, state.tz_offset_seconds))
        .collect();
    let row_heights: Vec<f64> = rows
        .iter()
        .map(|row| approx_row_height(row.mime == crate::store::EntryMime::Image))
        .collect();
    let rows_natural: f64 = if rows.is_empty() {
        // Keep card padding equal above and below the search entry.
        0.0
    } else {
        row_heights
            .iter()
            .map(|height| ROW_MARGIN_TOP + height)
            .sum()
    };
    let target_height = ENTRY_HEIGHT + rows_natural.min(max_height);
    let natural_width = width + CARD_PADDING * 2.0;
    let natural_height = target_height + CARD_PADDING * 2.0;
    let scale_x: f64 = 1.0;
    let scale_y: f64 = 1.0;
    let map = |rect: Rect| rect;
    let natural_entry = Rect::new(CARD_PADDING, CARD_PADDING, width, ENTRY_HEIGHT);
    let viewport_natural_height = (target_height - ENTRY_HEIGHT).max(0.0);
    let natural_viewport = Rect::new(
        CARD_PADDING,
        CARD_PADDING + ENTRY_HEIGHT,
        width,
        viewport_natural_height,
    );
    let content_height: f64 = row_heights
        .iter()
        .map(|height| ROW_MARGIN_TOP + height)
        .sum();
    let mut scroll = ScrollState::new(content_height, viewport_natural_height);
    let clamped = state.scroll_offset.clamp(0.0, scroll.max_offset());
    scroll.offset = clamped;
    let scrollbar = state
        .scrollbar
        .and_then(|scrollbar| scrollbar.layout(natural_viewport, &scroll));
    let scroll_natural = clamped / scale_y.max(f64::EPSILON);

    let mut layout_rows = Vec::with_capacity(rows.len());
    let mut cursor_y = 0.0;
    for (index, row) in rows.iter().enumerate() {
        let row_height = row_heights[index];
        cursor_y += ROW_MARGIN_TOP;
        let natural_rect = Rect::new(
            CARD_PADDING,
            natural_viewport.y + cursor_y - scroll_natural,
            width,
            row_height,
        );
        cursor_y += row_height;
        let image = row.mime == crate::store::EntryMime::Image;
        let inner_top = natural_rect.y + ROW_PADDING_V;
        let inner_height = (natural_rect.height - ROW_PADDING_V * 2.0).max(0.0);
        let control_y = inner_top + (inner_height - CONTROL_SIZE) / 2.0;
        let delete_natural = Rect::new(
            natural_rect.x + ROW_PADDING_H,
            control_y,
            CONTROL_SIZE,
            CONTROL_SIZE,
        );
        let mut left = delete_natural.right() + ROW_SPACING;
        let (annotate_natural, preview_natural) = if image {
            let annotate = Rect::new(left, control_y, CONTROL_SIZE, CONTROL_SIZE);
            left += CONTROL_SIZE + ROW_SPACING;
            let preview = Rect::new(left, control_y, CONTROL_SIZE, CONTROL_SIZE);
            left += CONTROL_SIZE + ROW_SPACING;
            (Some(annotate), Some(preview))
        } else {
            (None, None)
        };
        let pin_natural = if state.pinned.contains(&row.id) {
            let pin = Rect::new(left, inner_top, PIN_BADGE_MIN_WIDTH, inner_height);
            left += PIN_BADGE_MIN_WIDTH + ROW_SPACING;
            Some(pin)
        } else {
            None
        };
        let ts_width = measure_natural(
            &state.style.font_family,
            TIMESTAMP_FONT_SIZE,
            &timestamp_labels[index],
        );
        let timestamp_natural = Rect::new(
            natural_rect.right() - ROW_PADDING_H - ts_width,
            inner_top,
            ts_width,
            inner_height,
        );
        let right = timestamp_natural.x - ROW_SPACING;
        let (thumb_natural, snippet_natural) = if image {
            let thumb_w = THUMB_MIN_WIDTH.min((right - left).max(0.0));
            let thumb_h = THUMB_MIN_HEIGHT.min(inner_height);
            let thumb = Rect::new(
                left,
                inner_top + (inner_height - thumb_h) / 2.0,
                thumb_w,
                thumb_h,
            );
            let snippet_left = thumb.right() + 8.0;
            let snippet = Rect::new(
                snippet_left,
                inner_top,
                (right - snippet_left).max(0.0),
                inner_height,
            );
            (Some(thumb), snippet)
        } else {
            (
                None,
                Rect::new(left, inner_top, (right - left).max(0.0), inner_height),
            )
        };
        let mapped = map(natural_rect);
        let visible =
            mapped.bottom() > map(natural_viewport).y && mapped.y < map(natural_viewport).bottom();
        layout_rows.push(PickerRowLayout {
            index,
            rect: mapped,
            delete_rect: map(delete_natural),
            annotate_rect: annotate_natural.map(&map),
            preview_rect: preview_natural.map(&map),
            pin_rect: pin_natural.map(&map),
            snippet_rect: map(snippet_natural),
            thumb_rect: thumb_natural.map(&map),
            timestamp_rect: map(timestamp_natural),
            visible,
        });
    }
    (
        PickerLayout {
            card: Rect::new(0.0, 0.0, natural_width, natural_height),
            entry_rect: map(natural_entry),
            rows_viewport: map(natural_viewport),
            rows: layout_rows,
            row_heights,
            content_height,
            scroll,
            scrollbar,
            timestamp_labels,
            scale_x,
            scale_y,
        },
        rows,
    )
}

fn measure_natural(family: &str, size: f64, text: &str) -> f64 {
    let metrics = cached_metrics(text, family, size, None, false, || {
        let Ok((_surface, cr)) = Canvas::new_surface(1, 1) else {
            return LayoutMetrics {
                logical_x: 0.0,
                logical_y: 0.0,
                logical_width: text.chars().count() as f64 * size * MONO_ADVANCE_RATIO,
                logical_height: size,
                ink_x: 0.0,
                ink_y: 0.0,
                ink_width: 0.0,
                ink_height: 0.0,
            };
        };
        let canvas = Canvas::new(&cr);
        let mut style = TextStyle::new(size, Paint::from_rgb8(255, 255, 255, 1.0));
        style.family = family.to_string();
        let layout = canvas.pango_layout_logical(text, &style);
        canvas.layout_metrics(&layout)
    });
    metrics.logical_width.ceil()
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
        if let Some(annotate) = row.annotate_rect
            && contains(annotate, x, y)
        {
            return Some(PickerHit {
                row: Some(row.index),
                control: Some(RowControl::Annotate),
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

/// Painted text box of the search entry.
pub fn entry_field_rect(layout: &PickerLayout) -> Rect {
    let entry = layout.entry_rect;
    let icon_box = Rect::new(entry.x + ROW_PADDING_H, entry.y + ROW_PADDING_V, 9.0, 22.0);
    let field_x = icon_box.right() + ENTRY_SPACING;
    Rect::new(
        field_x,
        entry.y + ROW_PADDING_V,
        (entry.right() - ROW_PADDING_H - field_x).max(0.0),
        22.0,
    )
}

/// True when a point lies on the search entry row.
pub fn entry_hit(layout: &PickerLayout, x: f64, y: f64) -> bool {
    contains(layout.entry_rect, x, y)
}

fn entry_text_style(style: &ClipboardStyle) -> TextStyle {
    let mut text_style = TextStyle::new(ENTRY_FONT_SIZE, style.ink);
    text_style.family = style.font_family.clone();
    text_style.weight = TextStyleWeight::Normal;
    text_style
}

fn measure_canvas<R>(draw: impl FnOnce(&Canvas) -> R) -> R {
    let (surface, cr) = Canvas::new_surface(1, 1).expect("one pixel surface");
    let canvas = Canvas::new(&cr);
    let out = draw(&canvas);
    drop(cr);
    drop(surface);
    out
}

/// Character boundary under pointer x in the search entry.
pub fn entry_index_at_x(
    input: &TextInput,
    style: &ClipboardStyle,
    layout: &PickerLayout,
    x: f64,
) -> usize {
    let text_style = entry_text_style(style);
    let field = entry_field_rect(layout);
    measure_canvas(|canvas| input.index_at_x(canvas, field, &text_style, x))
}

/// Place the search caret at pointer x and anchor a selection drag there.
pub fn entry_press_at_x(
    input: &mut TextInput,
    style: &ClipboardStyle,
    layout: &PickerLayout,
    x: f64,
) -> usize {
    let text_style = entry_text_style(style);
    let field = entry_field_rect(layout);
    measure_canvas(|canvas| input.pointer_press_x(canvas, field, &text_style, x))
}

/// Extend an active search drag selection to pointer x.
pub fn entry_drag_to_x(
    input: &mut TextInput,
    style: &ClipboardStyle,
    layout: &PickerLayout,
    x: f64,
) -> usize {
    let text_style = entry_text_style(style);
    let field = entry_field_rect(layout);
    measure_canvas(|canvas| input.pointer_drag_x(canvas, field, &text_style, x))
}

/// Surface x of one character boundary in the search entry.
pub fn entry_caret_x(
    input: &TextInput,
    style: &ClipboardStyle,
    layout: &PickerLayout,
    index: usize,
) -> f64 {
    let text_style = entry_text_style(style);
    let field = entry_field_rect(layout);
    measure_canvas(|canvas| input.char_x(canvas, field, &text_style, index))
}

fn unscale(rect: Rect, sx: f64, sy: f64) -> Rect {
    Rect::new(rect.x / sx, rect.y / sy, rect.width / sx, rect.height / sy)
}

#[allow(clippy::too_many_arguments)]
fn draw_text_layout(
    canvas: &Canvas,
    text: &str,
    size: f64,
    colour: Paint,
    family: &str,
    width: Option<f64>,
    ellipsize: bool,
    x: f64,
    y: f64,
) -> LayoutMetrics {
    let mut style = TextStyle::new(size, colour);
    style.family = family.to_string();
    if ellipsize || width.is_some() {
        style.wrap_width = width;
        style.ellipsize = ellipsize;
    }
    let layout = canvas.pango_layout_logical(text, &style);
    let metrics = canvas.layout_metrics(&layout);
    canvas.draw_layout(x, y, &layout);
    metrics
}

fn measure_layout(
    canvas: &Canvas,
    text: &str,
    size: f64,
    colour: Paint,
    family: &str,
    width: Option<f64>,
    ellipsize: bool,
) -> LayoutMetrics {
    cached_metrics(text, family, size, width, ellipsize, || {
        let mut style = TextStyle::new(size, colour);
        style.family = family.to_string();
        if ellipsize || width.is_some() {
            style.wrap_width = width;
            style.ellipsize = ellipsize;
        }
        let layout = canvas.pango_layout_logical(text, &style);
        canvas.layout_metrics(&layout)
    })
}

fn build_text_layout(
    canvas: &Canvas,
    text: &str,
    size: f64,
    colour: Paint,
    family: &str,
    width: Option<f64>,
    ellipsize: bool,
) -> Layout {
    let mut style = TextStyle::new(size, colour);
    style.family = family.to_string();
    if ellipsize || width.is_some() {
        style.wrap_width = width;
        style.ellipsize = ellipsize;
    }
    canvas.pango_layout_logical(text, &style)
}

fn draw_centered_glyph(
    canvas: &Canvas,
    rect: Rect,
    glyph: &str,
    style: &ClipboardStyle,
    size: f64,
    colour: Paint,
    ink_shift: f64,
) {
    let layout = build_text_layout(canvas, glyph, size, colour, &style.font_family, None, false);
    let metrics = canvas.layout_metrics(&layout);
    let effective_width = (rect.width - ink_shift * 2.0).max(0.0);
    let x = rect.x + ((effective_width - metrics.logical_width.round()) / 2.0).floor();
    let y = rect.y + ((rect.height - metrics.logical_height.round()) / 2.0).floor();
    canvas.draw_layout(x, y, &layout);
}

fn draw_label_at(
    canvas: &Canvas,
    rect: Rect,
    text: &str,
    style: &ClipboardStyle,
    size: f64,
    colour: Paint,
    ellipsize: bool,
) {
    let layout = build_text_layout(
        canvas,
        text,
        size,
        colour,
        &style.font_family,
        Some(rect.width),
        ellipsize,
    );
    let metrics = canvas.layout_metrics(&layout);
    let x = rect.x;
    let y = rect.y + ((rect.height - metrics.logical_height.round()) / 2.0).floor();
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
    cr.rectangle(
        0.0,
        0.0,
        f64::from(surface.width()),
        f64::from(surface.height()),
    );
    cr.clip();
    let pattern = cairo::SurfacePattern::create(surface);
    pattern.set_extend(cairo::Extend::Pad);
    let _ = cr.set_source(&pattern);
    let _ = cr.paint();
    let _ = cr.restore();
}

fn fill_gtk_rounded_rect(canvas: &Canvas, rect: Rect, radii: CornerRadii, colour: Paint) {
    canvas.fill_rounded_rect_masked(rect, radii, colour);
}

fn draw_picker(
    canvas: &Canvas,
    state: &mut PickerRenderState<'_>,
    layout: &PickerLayout,
    rows: &[ClipboardEntry],
) {
    let style = state.style;
    let sx = layout.scale_x;
    let sy = layout.scale_y;
    let cr = canvas.context();
    let _ = cr.save();
    cr.scale(sx, sy);

    let card_natural = Rect::new(0.0, 0.0, layout.card.width / sx, layout.card.height / sy);
    fill_gtk_rounded_rect(
        canvas,
        card_natural,
        CornerRadii::uniform(style.radius),
        style.card,
    );

    let entry_natural = unscale(layout.entry_rect, sx, sy);
    fill_gtk_rounded_rect(
        canvas,
        entry_natural,
        CornerRadii::uniform(style.row_radius),
        style.hover_bg,
    );
    let icon_box = Rect::new(
        entry_natural.x + ROW_PADDING_H,
        entry_natural.y + ROW_PADDING_V,
        9.0,
        22.0,
    );
    let icon_metrics = measure_layout(
        canvas,
        PIN_GLYPH,
        ENTRY_ICON_SIZE,
        style.accent,
        &style.font_family,
        None,
        false,
    );
    let _ = draw_text_layout(
        canvas,
        PIN_GLYPH,
        ENTRY_ICON_SIZE,
        style.accent,
        &style.font_family,
        None,
        false,
        icon_box.x,
        icon_box.y + ((icon_box.height - icon_metrics.logical_height.round()) / 2.0).floor(),
    );
    let field_x = icon_box.right() + ENTRY_SPACING;
    let field = Rect::new(
        field_x,
        entry_natural.y + ROW_PADDING_V,
        (entry_natural.right() - ROW_PADDING_H - field_x).max(0.0),
        22.0,
    );
    let total_metrics = measure_layout(
        canvas,
        state.query,
        ENTRY_FONT_SIZE,
        style.ink,
        &style.font_family,
        None,
        false,
    );
    let prefix: String = state.query.chars().take(state.query_cursor).collect();
    let prefix_metrics = measure_layout(
        canvas,
        &prefix,
        ENTRY_FONT_SIZE,
        style.ink,
        &style.font_family,
        None,
        false,
    );
    let query_scroll = tinshell_ui::entry_scroll_offset(
        total_metrics.logical_width,
        field.width,
        prefix_metrics.logical_width,
    );
    let cr = canvas.context();
    if query_scroll > 0.0 {
        let _ = cr.save();
        cr.rectangle(field.x, field.y, field.width, field.height);
        cr.clip();
    }
    if !state.query.is_empty() {
        let query_metrics = measure_layout(
            canvas,
            state.query,
            ENTRY_FONT_SIZE,
            style.ink,
            &style.font_family,
            if query_scroll > 0.0 {
                None
            } else {
                Some(field.width)
            },
            false,
        );
        let _ = draw_text_layout(
            canvas,
            state.query,
            ENTRY_FONT_SIZE,
            style.ink,
            &style.font_family,
            if query_scroll > 0.0 {
                None
            } else {
                Some(field.width)
            },
            false,
            field.x - query_scroll,
            field.y + ((field.height - query_metrics.logical_height.round()) / 2.0).floor(),
        );
    }
    let mut query_style = TextStyle::new(ENTRY_FONT_SIZE, style.ink);
    query_style.family = style.font_family.clone();
    query_style.weight = TextStyleWeight::Normal;
    tinshell_ui::draw_text_caret_and_selection(
        canvas,
        &tinshell_ui::TextCaretSpec {
            text: state.query,
            style: &query_style,
            inner: field,
            cursor: state.query_cursor,
            selection: state.query_selection,
            scroll: query_scroll,
            focused: state.search_focused,
            caret_visible: true,
            caret_colour: style.accent,
            selection_colour: style.accent.with_alpha(0.3),
        },
    );
    if query_scroll > 0.0 {
        let _ = cr.restore();
    }

    let preview_dx = measure_layout(
        canvas,
        PREVIEW_GLYPH,
        CONTROL_FONT_SIZE,
        style.muted,
        &style.font_family,
        None,
        false,
    )
    .ink_center_offset_x()
    .max(0.0);
    let viewport_natural = unscale(layout.rows_viewport, sx, sy);
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(
        viewport_natural.x,
        viewport_natural.y,
        viewport_natural.width,
        viewport_natural.height,
    );
    cr.clip();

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
        let row_natural = unscale(row_layout.rect, sx, sy);
        fill_gtk_rounded_rect(
            canvas,
            row_natural,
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
        let delete_natural = unscale(row_layout.delete_rect, sx, sy);
        draw_centered_glyph(
            canvas,
            delete_natural,
            DELETE_GLYPH,
            style,
            CONTROL_FONT_SIZE,
            control_colour(RowControl::Delete),
            0.0,
        );
        if let Some(annotate) = row_layout.annotate_rect {
            let annotate_natural = unscale(annotate, sx, sy);
            draw_centered_glyph(
                canvas,
                annotate_natural,
                PAINTBRUSH_GLYPH,
                style,
                CONTROL_FONT_SIZE,
                control_colour(RowControl::Annotate),
                0.0,
            );
        }
        if let Some(preview) = row_layout.preview_rect {
            let preview_natural = unscale(preview, sx, sy);
            draw_centered_glyph(
                canvas,
                preview_natural,
                PREVIEW_GLYPH,
                style,
                CONTROL_FONT_SIZE,
                control_colour(RowControl::Preview),
                preview_dx,
            );
        }
        if let Some(pin) = row_layout.pin_rect {
            let pin_natural = unscale(pin, sx, sy);
            let colour = if selected {
                style.ink_emphasis
            } else {
                style.pin_badge
            };
            draw_centered_glyph(
                canvas,
                pin_natural,
                PIN_GLYPH,
                style,
                PIN_FONT_SIZE,
                colour,
                0.0,
            );
        }
        let snippet_colour = if selected {
            style.ink_emphasis
        } else {
            style.ink
        };
        let snippet_text = match row.mime {
            crate::store::EntryMime::Text | crate::store::EntryMime::Files => {
                snippet(row.text.as_deref().unwrap_or(""), 120)
            }
            crate::store::EntryMime::Image => {
                row.image_path.clone().unwrap_or_else(|| "image".into())
            }
        };
        if let Some(thumb_rect) = row_layout.thumb_rect {
            let gif_frame = state.gifs.and_then(|gifs| gifs.current_frame(&row.id));
            let thumb_surface = gif_frame.or_else(|| {
                state
                    .thumbs
                    .as_deref_mut()
                    .and_then(|thumbs| thumbs.texture(&row.id))
            });
            if let Some(surface) = thumb_surface {
                let thumb_natural = unscale(thumb_rect, sx, sy);
                draw_thumbnail(canvas, thumb_natural, surface, THUMB_RADIUS);
            }
        }
        let snippet_natural = unscale(row_layout.snippet_rect, sx, sy);
        draw_label_at(
            canvas,
            snippet_natural,
            &snippet_text,
            style,
            style.body_size,
            snippet_colour,
            row.mime.is_text_like(),
        );
        let timestamp_colour = if selected {
            style.selected_timestamp
        } else {
            style.timestamp
        };
        let timestamp_natural = unscale(row_layout.timestamp_rect, sx, sy);
        draw_label_at(
            canvas,
            timestamp_natural,
            &layout.timestamp_labels[index],
            style,
            TIMESTAMP_FONT_SIZE,
            timestamp_colour,
            false,
        );
    }
    let _ = cr.restore();

    if let Some(scrollbar) = state.scrollbar {
        let _ = scrollbar.paint(canvas, viewport_natural, &layout.scroll);
    } else {
        let mut fallback = Scrollbar::new(picker_scrollbar_spec());
        fallback.note_activity(state.now_ms as f64);
        let _ = fallback.paint(canvas, viewport_natural, &layout.scroll);
    }
    let _ = cr.restore();
}

/// Render the picker frame as a PNG at `scale`.
pub fn render_picker_png(
    state: &mut PickerRenderState<'_>,
    scale: f64,
) -> Result<Vec<u8>, PickerRenderError> {
    let (layout, rows) = compute_layout_with_rows(state);
    if layout.card.width <= 0.0 || layout.card.height <= 0.0 {
        return Err(PickerRenderError::InvalidSize);
    }
    let target = RenderTarget::new(layout.card.width, layout.card.height, scale);
    Ok(HeadlessSurface::render_png(target, |canvas| {
        draw_picker(canvas, state, &layout, &rows);
    })?)
}

/// Render the picker frame into an ARGB32 surface at `scale`.
pub fn render_picker_surface(
    state: &mut PickerRenderState<'_>,
    scale: f64,
) -> Result<cairo::ImageSurface, PickerRenderError> {
    let (layout, rows) = compute_layout_with_rows(state);
    if layout.card.width <= 0.0 || layout.card.height <= 0.0 {
        return Err(PickerRenderError::InvalidSize);
    }
    let target = RenderTarget::new(layout.card.width, layout.card.height, scale);
    Ok(HeadlessSurface::render(target, |canvas| {
        draw_picker(canvas, state, &layout, &rows);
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
        files: Vec<Vec<String>>,
        images: Vec<(ImageExt, Vec<u8>)>,
        refusal: Option<ClipboardWriteError>,
    }

    impl StubWriter {
        fn new() -> Self {
            Self {
                texts: Vec::new(),
                files: Vec::new(),
                images: Vec::new(),
                refusal: None,
            }
        }

        fn refusing(error: ClipboardWriteError) -> Self {
            Self {
                refusal: Some(error),
                ..Self::new()
            }
        }
    }

    impl ClipboardWriter for StubWriter {
        fn copy_text(&mut self, text: &str) -> Result<(), ClipboardWriteError> {
            if let Some(error) = self.refusal {
                return Err(error);
            }
            self.texts.push(text.to_string());
            Ok(())
        }

        fn copy_files(&mut self, paths: &[String]) -> Result<(), ClipboardWriteError> {
            if let Some(error) = self.refusal {
                return Err(error);
            }
            self.files.push(paths.to_vec());
            Ok(())
        }

        fn copy_image(&mut self, bytes: &[u8], ext: ImageExt) -> Result<(), ClipboardWriteError> {
            if let Some(error) = self.refusal {
                return Err(error);
            }
            self.images.push((ext, bytes.to_vec()));
            Ok(())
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
    fn layout_and_render_measure_cache_reuses_text_metrics() {
        MEASURE_CACHE.with(|cache| {
            let mut cache = cache.borrow_mut();
            cache.buckets.clear();
            cache.count = 0;
        });
        let dir = scratch("measure-cache");
        let p = paths(&dir);
        let store = config::open(&p);
        let style = ClipboardStyle::from_config(&store);
        let entries = entries();
        let pinned = pinned_long();
        let mut state = render_state(&style, &entries, &pinned);
        let _ = compute_layout(&state);
        let after_layout = measure_cache_len();
        assert!(after_layout > 0, "layout measured timestamp labels");
        let _ = compute_layout(&state);
        assert_eq!(
            measure_cache_len(),
            after_layout,
            "repeated layout must reuse cached natural widths"
        );
        let _ = render_picker_surface(&mut state, 1.0).unwrap();
        let after_first = measure_cache_len();
        let _ = render_picker_surface(&mut state, 1.0).unwrap();
        assert_eq!(
            measure_cache_len(),
            after_first,
            "repeated render must reuse cached label and glyph metrics"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn snippet_collapses_whitespace_and_truncates() {
        assert_eq!(snippet("  a\n b\tc  ", 120), "a b c");
        let long = "x".repeat(130);
        let cut = snippet(&long, 120);
        assert_eq!(cut.chars().count(), 120);
        assert!(cut.ends_with('…'));
        assert_eq!(snippet(&"y".repeat(120), 120), "y".repeat(120));
        let giant = "z".repeat(10 * 1024 * 1024);
        let cut = snippet(&giant, 120);
        assert_eq!(cut.chars().count(), 120);
        assert!(cut.ends_with('…'));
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
    fn search_entry_word_editing_deletes_previous_word() {
        let dir = scratch("search-word");
        let store = ClipboardStore::new(dir.join("data/clipboard"));
        store.append(ClipboardEntry::text("a", 1, "alpha beta"), 10);
        let mut picker = PickerState::new();
        picker.show(&store);
        let mut writer = StubWriter::new();
        picker.set_query(&store, "alpha beta");
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        picker.handle_key(&Key::Backspace, &ctrl, &store, &mut writer);
        assert_eq!(picker.query(), "alpha ");
        picker.handle_key(&Key::Left, &ctrl, &store, &mut writer);
        assert_eq!(picker.input.cursor(), 0);
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        picker.handle_key(&Key::Right, &shift, &store, &mut writer);
        assert_eq!(picker.input.selection(), Some((0, 1)));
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
    fn refused_activation_keeps_picker_visible_without_copy() {
        let dir = scratch("refuse");
        let store = ClipboardStore::new(dir.join("data/clipboard"));
        let text = ClipboardEntry::text("t", 1, "hello");
        assert!(store.save_image("i", b"png-bytes", ImageExt::Png));
        store.append(text.clone(), 10);
        store.append(
            ClipboardEntry::image("i", 2, ImageExt::Png, Some(content_hash(b"png-bytes"))),
            10,
        );
        let mut picker = PickerState::new();
        let mut writer = StubWriter::refusing(ClipboardWriteError::DevelopmentIsolation);
        picker.show(&store);
        assert!(!picker.activate_entry(&text, &store, &mut writer));
        assert!(picker.visible);
        assert!(picker.handle_key(&Key::Enter, &Modifiers::default(), &store, &mut writer));
        assert!(picker.visible);
        assert!(picker.selected_entry().is_some());
        let image_index = picker.rows.iter().position(|row| row.id == "i").unwrap();
        picker.select_row(image_index);
        assert!(!picker.activate_selected(&store, &mut writer));
        assert!(picker.visible);
        assert!(writer.texts.is_empty());
        assert!(writer.images.is_empty());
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

    #[test]
    fn annotate_route_uses_exact_stored_image_path_and_hides_picker() {
        let dir = scratch("annotate");
        let store = ClipboardStore::new(dir.join("data/clipboard"));
        assert!(store.save_image("i", b"png-bytes", ImageExt::Png));
        store.append(
            ClipboardEntry::image("i", 2, ImageExt::Png, Some("hash".into())),
            10,
        );
        store.append(ClipboardEntry::text("t", 3, "plain text"), 10);
        let mut picker = PickerState::new();
        picker.show(&store);
        let image_index = picker.rows.iter().position(|row| row.id == "i").unwrap();
        let mut host = StubPreviewHost {
            sent: Vec::new(),
            hides: 0,
            logs: Vec::new(),
        };
        let expected = store.image_path("i").to_string_lossy().into_owned();
        let tokens = picker.annotate_row(&store, image_index, &mut host).unwrap();
        assert_eq!(
            tokens,
            vec!["annotate".to_string(), "open".to_string(), expected.clone()]
        );
        assert_eq!(host.sent, vec![tokens]);
        assert_eq!(host.hides, 1);
        assert!(!picker.visible);

        picker.show(&store);
        let text_index = picker.rows.iter().position(|row| row.id == "t").unwrap();
        assert!(picker.annotate_row(&store, text_index, &mut host).is_none());
        assert_eq!(host.sent.len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn paintbrush_control_is_between_trash_and_eye_for_images_only() {
        let dir = scratch("paintbrush-layout");
        let p = paths(&dir);
        let store = config::open(&p);
        let style = ClipboardStyle::from_config(&store);
        let entries = entries();
        let pinned = pinned_long();
        let state = render_state(&style, &entries, &pinned);
        let layout = compute_layout(&state);
        let short_row = layout.rows.iter().find(|row| row.index == 1).unwrap();
        let image_row = layout.rows.iter().find(|row| row.index == 2).unwrap();
        assert!(short_row.annotate_rect.is_none());
        assert!(short_row.preview_rect.is_none());
        let delete = image_row.delete_rect;
        let annotate = image_row.annotate_rect.expect("image row paintbrush");
        let preview = image_row.preview_rect.expect("image row eye");
        assert!(delete.right() < annotate.x);
        assert!(annotate.right() < preview.x);
        assert_eq!(
            (annotate.width, annotate.height),
            (CONTROL_SIZE, CONTROL_SIZE)
        );
        assert_eq!(
            (preview.width, preview.height),
            (CONTROL_SIZE, CONTROL_SIZE)
        );
        let annotate_center_x = annotate.x + annotate.width / 2.0;
        let annotate_center_y = annotate.y + annotate.height / 2.0;
        assert_eq!(
            hit_test(&layout, annotate_center_x, annotate_center_y),
            Some(PickerHit {
                row: Some(2),
                control: Some(RowControl::Annotate),
            })
        );
        assert_eq!(
            hit_test(
                &layout,
                delete.x + delete.width / 2.0,
                delete.y + delete.height / 2.0
            ),
            Some(PickerHit {
                row: Some(2),
                control: Some(RowControl::Delete),
            })
        );
        assert_eq!(
            hit_test(
                &layout,
                preview.x + preview.width / 2.0,
                preview.y + preview.height / 2.0
            ),
            Some(PickerHit {
                row: Some(2),
                control: Some(RowControl::Preview),
            })
        );
        let short_center_y = short_row.rect.y + short_row.rect.height / 2.0;
        assert_eq!(
            hit_test(&layout, annotate_center_x, short_center_y),
            Some(PickerHit {
                row: Some(1),
                control: None,
            })
        );
        assert_eq!(PAINTBRUSH_GLYPH, "\u{f00e3}");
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
            query_cursor: 0,
            query_selection: None,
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
            gifs: None,
            scrollbar: None,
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
        assert_eq!(layout.card.width, 652.0);
        assert_eq!(layout.scale_x, 1.0);
        assert_eq!(layout.scale_y, 1.0);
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
        let repeated = [entries.clone(), entries.clone(), entries.clone()].concat();
        state.entries = &repeated;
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
    fn live_picker_surface_uses_the_natural_card_size_without_scaling() {
        let dir = scratch("live-size");
        let p = paths(&dir);
        let store = config::open(&p);
        let style = ClipboardStyle::from_config(&store);
        let entries = entries();
        let pinned = BTreeSet::new();
        let mut state = render_state(&style, &entries, &pinned);
        state.monitor_width = 1000.0;
        state.monitor_height = 768.0;
        let layout = compute_layout(&state);
        assert_eq!(layout.scale_x, 1.0);
        assert_eq!(layout.scale_y, 1.0);
        assert_eq!(layout.card, Rect::new(0.0, 0.0, 512.0, 200.0));
        assert_eq!(layout.entry_rect, Rect::new(6.0, 6.0, 500.0, 34.0));
        assert_eq!(
            (layout.rows_viewport.x, layout.rows_viewport.y),
            (6.0, 40.0)
        );
        let png = render_picker_png(&mut state, 2.0).unwrap();
        let surface =
            cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(&png)).unwrap();
        assert_eq!((surface.width(), surface.height()), (1024, 400));
        let row = &layout.rows[0];
        assert_eq!(
            hit_test(
                &layout,
                row.rect.x + row.rect.width / 2.0,
                row.rect.y + row.rect.height / 2.0
            ),
            Some(PickerHit {
                row: Some(0),
                control: None
            })
        );
        let delete = row.delete_rect;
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
        let _ = std::fs::remove_dir_all(dir);
    }

    fn assert_symmetric_search_padding(
        surface: &cairo::ImageSurface,
        layout: &PickerLayout,
        corner: i32,
    ) {
        let top = layout.entry_rect.y - layout.card.y;
        let bottom = layout.card.bottom() - layout.entry_rect.bottom();
        assert_eq!(top, CARD_PADDING);
        assert_eq!(
            top, bottom,
            "search entry padding must match top and bottom"
        );
        assert_eq!(surface.height(), layout.card.height.round() as i32);
        let pad = top.round() as i32;
        // Compare straight padding spans, skipping antialiased edges and corners.
        for y in 1..pad {
            for x in corner..surface.width() - corner {
                let top_pixel = surface_pixel(surface, x, y);
                let bottom_pixel = surface_pixel(surface, x, surface.height() - 1 - y);
                assert_eq!(
                    top_pixel, bottom_pixel,
                    "card padding differs at x={x}, y={y}"
                );
            }
        }
    }

    #[test]
    fn empty_picker_layout_has_symmetric_search_padding() {
        let dir = scratch("empty");
        let p = paths(&dir);
        let store = config::open(&p);
        let style = ClipboardStyle::from_config(&store);
        let entries: Vec<ClipboardEntry> = Vec::new();
        let pinned = BTreeSet::new();
        let mut state = render_state(&style, &entries, &pinned);
        state.selected = None;
        let layout = compute_layout(&state);
        assert!(layout.rows.is_empty());
        assert_eq!(layout.card.width, 652.0);
        assert_eq!(layout.card.height, ENTRY_HEIGHT + 2.0 * CARD_PADDING);
        assert_eq!(layout.rows_viewport.height, 0.0);
        let surface = render_picker_surface(&mut state, 1.0).unwrap();
        assert_symmetric_search_padding(&surface, &layout, style.radius.ceil() as i32);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn empty_search_results_keep_symmetric_padding_and_render_card() {
        let dir = scratch("empty-search-padding");
        let p = paths(&dir);
        let store = config::open(&p);
        let style = ClipboardStyle::from_config(&store);
        let entries = entries();
        let pinned = pinned_long();
        let mut state = render_state(&style, &entries, &pinned);
        state.query = "no-such-entry";
        state.query_cursor = state.query.len();
        state.selected = None;
        let layout = compute_layout(&state);
        assert!(layout.rows.is_empty());
        assert_eq!(layout.rows_viewport.height, 0.0);

        let surface = render_picker_surface(&mut state, 1.0).unwrap();
        assert_eq!(
            (surface.width(), surface.height()),
            (
                layout.card.width.round() as i32,
                layout.card.height.round() as i32
            )
        );
        assert_symmetric_search_padding(&surface, &layout, style.radius.ceil() as i32);
        let cx = surface.width() / 2;
        let pad_y = layout.card.bottom().round() as i32 - 2;
        let pad_pixel = surface_pixel(&surface, cx, pad_y);
        assert!(
            pad_pixel[3] > 0,
            "bottom padding paints card background: {pad_pixel:?}"
        );
        let entry_pixel =
            surface_pixel(&surface, cx, layout.entry_rect.bottom().round() as i32 - 2);
        assert_ne!(pad_pixel, entry_pixel);

        let first = render_picker_png(&mut state, 2.0).unwrap();
        let second = render_picker_png(&mut state, 2.0).unwrap();
        assert_eq!(first, second);
        let png = cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(&first)).unwrap();
        assert_eq!(
            (png.width(), png.height()),
            (
                (layout.card.width * 2.0).round() as i32,
                (layout.card.height * 2.0).round() as i32
            )
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn query_results_keep_list_spacing_below_search_entry() {
        let dir = scratch("query-results-spacing");
        let p = paths(&dir);
        let store = config::open(&p);
        let style = ClipboardStyle::from_config(&store);
        let entries = entries();
        let pinned = pinned_long();
        let mut state = render_state(&style, &entries, &pinned);
        state.query = "fixture";
        state.query_cursor = state.query.len();
        let layout = compute_layout(&state);
        assert!(!layout.rows.is_empty());
        assert_eq!(
            layout.rows[0].rect.y - layout.entry_rect.bottom(),
            ROW_MARGIN_TOP
        );
        assert_eq!(
            layout.card.bottom() - layout.rows.last().unwrap().rect.bottom(),
            CARD_PADDING
        );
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
        let mut hover_annotate = render_state(&style, &entries, &pinned);
        hover_annotate.hovered_control = Some((2, RowControl::Annotate));
        states.push(("hover-annotate", hover_annotate));
        let mut focus_annotate = render_state(&style, &entries, &pinned);
        focus_annotate.focused_control = Some((2, RowControl::Annotate));
        states.push(("focus-annotate", focus_annotate));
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
        assert_eq!(rendered.width(), 652);
        assert!(rendered.height() > 48);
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
    fn transparent_thumbnail_area_shows_row_background_instead_of_black() {
        let dir = scratch("render-transparent-thumb");
        let p = paths(&dir);
        let config_store = config::open(&p);
        let style = ClipboardStyle::from_config(&config_store);
        let data_store = ClipboardStore::new(dir.join("data/clipboard"));
        let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 400, 200).unwrap();
        {
            let cr = cairo::Context::new(&surface).unwrap();
            cr.set_source_rgba(1.0, 0.0, 0.0, 1.0);
            cr.rectangle(0.0, 0.0, 200.0, 200.0);
            cr.fill().unwrap();
        }
        let mut bytes = Vec::new();
        surface.write_to_png(&mut bytes).unwrap();
        assert!(data_store.save_image("img", &bytes, ImageExt::Png));
        let mut thumbs = ThumbnailStore::new(data_store.clone());
        assert!(thumbs.ensure_thumb("img", ImageExt::Png));
        let entries = vec![ClipboardEntry::image(
            "img",
            1_700_000_000_000,
            ImageExt::Png,
            Some("h".into()),
        )];
        let pinned = BTreeSet::new();
        let mut state = render_state(&style, &entries, &pinned);
        let layout = compute_layout(&state);
        let thumb_rect = layout.rows[0].thumb_rect.unwrap();
        state.thumbs = Some(&mut thumbs);
        let png = render_picker_png(&mut state, 1.0).unwrap();
        let rendered =
            cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(&png)).unwrap();
        let plain_png = {
            let mut plain = render_state(&style, &entries, &pinned);
            render_picker_png(&mut plain, 1.0).unwrap()
        };
        let plain =
            cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(&plain_png)).unwrap();
        let y = (thumb_rect.y + thumb_rect.height / 2.0) as i32;
        let opaque_x = (thumb_rect.x + 10.0) as i32;
        let clear_x = (thumb_rect.x + thumb_rect.width - 10.0) as i32;
        let opaque = surface_pixel(&rendered, opaque_x, y);
        assert!(
            opaque[0] > opaque[1] && opaque[0] > opaque[2],
            "fixture left half paints red: {opaque:?}"
        );
        assert_ne!(opaque, surface_pixel(&plain, opaque_x, y));
        assert_eq!(
            surface_pixel(&rendered, clear_x, y),
            surface_pixel(&plain, clear_x, y),
            "transparent thumbnail pixels leave the backdrop untouched"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    fn logical_pixel(surface: &cairo::ImageSurface, x: f64, y: f64, scale: f64) -> [u8; 4] {
        surface_pixel(
            surface,
            (x * scale).floor() as i32,
            (y * scale).floor() as i32,
        )
    }

    #[test]
    fn wide_screenshot_thumbnail_keeps_aspect_and_does_not_pad_edges() {
        let dir = scratch("wide-aspect");
        let p = paths(&dir);
        let config_store = config::open(&p);
        let style = ClipboardStyle::from_config(&config_store);
        let data_store = ClipboardStore::new(dir.join("data/clipboard"));
        let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 978, 92).unwrap();
        {
            let cr = cairo::Context::new(&surface).unwrap();
            cr.set_source_rgb(0.9, 0.15, 0.1);
            cr.rectangle(0.0, 0.0, 800.0, 30.0);
            cr.fill().unwrap();
            cr.set_source_rgb(0.1, 0.8, 0.2);
            cr.rectangle(0.0, 30.0, 800.0, 32.0);
            cr.fill().unwrap();
            cr.set_source_rgb(0.15, 0.25, 0.9);
            cr.rectangle(0.0, 62.0, 800.0, 30.0);
            cr.fill().unwrap();
        }
        let mut bytes = Vec::new();
        surface.write_to_png(&mut bytes).unwrap();
        assert!(data_store.save_image("wide", &bytes, ImageExt::Png));
        let mut thumbs = ThumbnailStore::new(data_store.clone());
        assert!(thumbs.ensure_thumb("wide", ImageExt::Png));
        {
            let texture = thumbs.texture("wide").unwrap();
            assert_eq!((texture.width(), texture.height()), (96, 9));
        }
        let entries = vec![ClipboardEntry::image(
            "wide",
            1_700_000_000_000,
            ImageExt::Png,
            Some("h".into()),
        )];
        let pinned = BTreeSet::new();
        let mut state = render_state(&style, &entries, &pinned);
        let layout = compute_layout(&state);
        let thumb_rect = layout.rows[0].thumb_rect.unwrap();
        let render_scale = 2.0;
        state.thumbs = Some(&mut thumbs);
        let rendered_png = render_picker_png(&mut state, render_scale).unwrap();
        let rendered =
            cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(&rendered_png)).unwrap();
        let plain_png = {
            let mut plain = render_state(&style, &entries, &pinned);
            render_picker_png(&mut plain, render_scale).unwrap()
        };
        let plain =
            cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(&plain_png)).unwrap();
        let sw = 96.0;
        let sh = 9.0;
        let fit = (thumb_rect.width / sw).min(thumb_rect.height / sh);
        let image_w = sw * fit;
        let image_h = sh * fit;
        let image_x = thumb_rect.x + (thumb_rect.width - image_w) / 2.0;
        let image_y = thumb_rect.y + (thumb_rect.height - image_h) / 2.0;
        assert!(
            image_h < thumb_rect.height * 0.25,
            "wide thumbnail occupies a letterboxed strip: {image_h} of {}",
            thumb_rect.height
        );
        let opaque_x = image_x + 10.0;
        let red = logical_pixel(&rendered, opaque_x, image_y + 1.5, render_scale);
        let green = logical_pixel(&rendered, opaque_x, image_y + 4.5, render_scale);
        let blue = logical_pixel(&rendered, opaque_x, image_y + 7.5, render_scale);
        assert!(red[0] > 180 && red[1] < 100, "top band red: {red:?}");
        assert!(
            green[1] > 150 && green[0] < 100,
            "middle band green: {green:?}"
        );
        assert!(blue[2] > 180 && blue[0] < 100, "bottom band blue: {blue:?}");
        for y in [image_y - 5.0, image_y + image_h + 5.0] {
            assert_eq!(
                logical_pixel(&rendered, opaque_x, y, render_scale),
                logical_pixel(&plain, opaque_x, y, render_scale),
                "letterbox row {y} stays transparent to the backdrop"
            );
        }
        let clear_x = image_x + image_w - 4.0;
        assert_eq!(
            logical_pixel(&rendered, clear_x, image_y + image_h / 2.0, render_scale),
            logical_pixel(&plain, clear_x, image_y + image_h / 2.0, render_scale),
            "transparent right part stays see-through"
        );
        let box_x0 = (thumb_rect.x * render_scale).floor() as i32;
        let box_y0 = (thumb_rect.y * render_scale).floor() as i32;
        let box_x1 = (thumb_rect.right() * render_scale).ceil() as i32;
        let box_y1 = (thumb_rect.bottom() * render_scale).ceil() as i32;
        let (mut min_x, mut max_x, mut min_y, mut max_y) = (i32::MAX, -1, i32::MAX, -1);
        for y in box_y0..box_y1 {
            for x in box_x0..box_x1 {
                if surface_pixel(&rendered, x, y) != surface_pixel(&plain, x, y) {
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                    min_y = min_y.min(y);
                    max_y = max_y.max(y);
                }
            }
        }
        assert!(max_y >= 0, "thumbnail changed pixels inside the row box");
        let changed_h = max_y - min_y + 1;
        assert!(
            changed_h <= (image_h * render_scale).ceil() as i32 + 2,
            "changed pixels stay in the fitted strip, got height {changed_h}"
        );
        assert!(
            max_y < (thumb_rect.bottom() * render_scale) as i32 && min_y > box_y0,
            "no edge pixels padded above or below the strip"
        );
        assert!(
            min_x >= (image_x * render_scale).floor() as i32 - 1
                && max_x <= ((image_x + image_w) * render_scale).ceil() as i32,
            "changed pixels stay inside the fitted strip horizontally"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn tall_screenshot_thumbnail_keeps_aspect_and_does_not_pad_edges() {
        let dir = scratch("tall-aspect");
        let p = paths(&dir);
        let config_store = config::open(&p);
        let style = ClipboardStyle::from_config(&config_store);
        let data_store = ClipboardStore::new(dir.join("data/clipboard"));
        let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 462, 1010).unwrap();
        {
            let cr = cairo::Context::new(&surface).unwrap();
            cr.set_source_rgb(0.9, 0.15, 0.1);
            cr.rectangle(0.0, 0.0, 154.0, 1010.0);
            cr.fill().unwrap();
            cr.set_source_rgb(0.1, 0.8, 0.2);
            cr.rectangle(154.0, 0.0, 154.0, 1010.0);
            cr.fill().unwrap();
            cr.set_source_rgb(0.15, 0.25, 0.9);
            cr.rectangle(308.0, 0.0, 154.0, 1010.0);
            cr.fill().unwrap();
        }
        let mut bytes = Vec::new();
        surface.write_to_png(&mut bytes).unwrap();
        assert!(data_store.save_image("tall", &bytes, ImageExt::Png));
        let mut thumbs = ThumbnailStore::new(data_store.clone());
        assert!(thumbs.ensure_thumb("tall", ImageExt::Png));
        {
            let texture = thumbs.texture("tall").unwrap();
            assert_eq!((texture.width(), texture.height()), (44, 96));
        }
        let entries = vec![ClipboardEntry::image(
            "tall",
            1_700_000_000_000,
            ImageExt::Png,
            Some("h".into()),
        )];
        let pinned = BTreeSet::new();
        let mut state = render_state(&style, &entries, &pinned);
        let layout = compute_layout(&state);
        let thumb_rect = layout.rows[0].thumb_rect.unwrap();
        let render_scale = 2.0;
        state.thumbs = Some(&mut thumbs);
        let rendered_png = render_picker_png(&mut state, render_scale).unwrap();
        let rendered =
            cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(&rendered_png)).unwrap();
        let plain_png = {
            let mut plain = render_state(&style, &entries, &pinned);
            render_picker_png(&mut plain, render_scale).unwrap()
        };
        let plain =
            cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(&plain_png)).unwrap();
        let sw = 44.0;
        let sh = 96.0;
        let fit = (thumb_rect.width / sw).min(thumb_rect.height / sh);
        let image_w = sw * fit;
        let image_h = sh * fit;
        let image_x = thumb_rect.x + (thumb_rect.width - image_w) / 2.0;
        let image_y = thumb_rect.y + (thumb_rect.height - image_h) / 2.0;
        assert!(
            image_w < thumb_rect.width * 0.5,
            "tall thumbnail occupies a narrow centred strip: {image_w} of {}",
            thumb_rect.width
        );
        let mid_y = image_y + image_h / 2.0;
        for x in [image_x - 5.0, image_x + image_w + 5.0] {
            assert_eq!(
                logical_pixel(&rendered, x, mid_y, render_scale),
                logical_pixel(&plain, x, mid_y, render_scale),
                "side letterbox column {x} stays transparent to the backdrop"
            );
        }
        let left = logical_pixel(&rendered, image_x + 3.0, mid_y, render_scale);
        let middle = logical_pixel(&rendered, image_x + image_w / 2.0, mid_y, render_scale);
        let right = logical_pixel(&rendered, image_x + image_w - 3.0, mid_y, render_scale);
        assert!(left[0] > 180 && left[1] < 100, "left band red: {left:?}");
        assert!(
            middle[1] > 150 && middle[0] < 100,
            "middle band green: {middle:?}"
        );
        assert!(
            right[2] > 180 && right[0] < 100,
            "right band blue: {right:?}"
        );
        let box_x0 = (thumb_rect.x * render_scale).floor() as i32;
        let box_y0 = (thumb_rect.y * render_scale).floor() as i32;
        let box_x1 = (thumb_rect.right() * render_scale).ceil() as i32;
        let box_y1 = (thumb_rect.bottom() * render_scale).ceil() as i32;
        let (mut min_x, mut max_x) = (i32::MAX, -1);
        for y in box_y0..box_y1 {
            for x in box_x0..box_x1 {
                if surface_pixel(&rendered, x, y) != surface_pixel(&plain, x, y) {
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                }
            }
        }
        assert!(max_x >= 0, "thumbnail changed pixels inside the row box");
        let changed_w = max_x - min_x + 1;
        assert!(
            changed_w <= (image_w * render_scale).ceil() as i32 + 2,
            "changed pixels stay in the fitted strip, got width {changed_w}"
        );
        assert!(
            min_x > box_x0 && max_x < box_x1 - 1,
            "no edge pixels padded left or right of the strip"
        );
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

    fn surface_pixel(surface: &cairo::ImageSurface, x: i32, y: i32) -> [u8; 4] {
        let offset = (y * surface.stride() + x * 4) as usize;
        let mut out = [0u8; 4];
        let _ = surface.with_data(|data| {
            let raw = u32::from_ne_bytes([
                data[offset],
                data[offset + 1],
                data[offset + 2],
                data[offset + 3],
            ]);
            out = [
                ((raw >> 16) & 0xff) as u8,
                ((raw >> 8) & 0xff) as u8,
                (raw & 0xff) as u8,
                ((raw >> 24) & 0xff) as u8,
            ];
        });
        out
    }

    fn surface_bytes(surface: &cairo::ImageSurface) -> Vec<u8> {
        let mut out = Vec::new();
        let _ = surface.with_data(|data| out.extend_from_slice(data));
        out
    }

    fn accent_columns(surface: &cairo::ImageSurface, field: Rect) -> Vec<i32> {
        let mut columns = Vec::new();
        for y in field.y.ceil() as i32..field.bottom().floor() as i32 {
            for x in field.x.ceil() as i32..field.right().floor() as i32 {
                let [r, g, b, a] = surface_pixel(surface, x, y);
                if a > 150
                    && b > 110
                    && i32::from(b) > i32::from(r) + 30
                    && i32::from(g) > i32::from(r) + 10
                {
                    columns.push(x);
                }
            }
        }
        columns.sort_unstable();
        columns.dedup();
        columns
    }

    #[test]
    fn search_entry_paints_caret_at_cursor_hides_unfocused_and_shows_selection() {
        let dir = scratch("search-caret");
        let p = paths(&dir);
        let store = config::open(&p);
        let style = ClipboardStyle::from_config(&store);
        let empty: [ClipboardEntry; 0] = [];
        let pinned = BTreeSet::new();
        let mut state = render_state(&style, &empty, &pinned);
        state.query = "alpha beta";
        state.query_cursor = 5;
        state.search_focused = true;
        let layout = compute_layout(&state);
        let field = entry_field_rect(&layout);
        let focused = render_picker_surface(&mut state, 1.0).unwrap();
        let columns = accent_columns(&focused, field);
        assert!(!columns.is_empty(), "focused search entry paints caret");
        let mut input = TextInput::with_text("alpha beta");
        input.set_cursor(5);
        let expected = entry_caret_x(&input, &style, &layout, 5);
        let mid = (*columns.first().unwrap() + *columns.last().unwrap()) as f64 / 2.0;
        assert!(
            (mid - expected).abs() <= 3.0,
            "caret at {mid}, expected middle {expected}"
        );
        assert!(expected < field.right() - 20.0);
        state.search_focused = false;
        let unfocused = render_picker_surface(&mut state, 1.0).unwrap();
        assert!(accent_columns(&unfocused, field).is_empty());
        state.search_focused = true;
        state.query_selection = Some((0, 5));
        let selected = render_picker_surface(&mut state, 1.0).unwrap();
        let selected_bytes = surface_bytes(&selected);
        assert_ne!(selected_bytes, surface_bytes(&focused));
        let mut selection_diff = 0usize;
        let unfocused_bytes = surface_bytes(&unfocused);
        for y in field.y.ceil() as i32..field.bottom().floor() as i32 {
            for x in field.x.ceil() as i32..field.right().floor() as i32 {
                let offset = (y * selected.stride() + x * 4) as usize;
                if selected_bytes[offset..offset + 4] != unfocused_bytes[offset..offset + 4] {
                    selection_diff += 1;
                }
            }
        }
        assert!(
            selection_diff > 0,
            "selection highlight paints in search field"
        );
        let long = "a very long clipboard search query that scrolls the entry past its viewport";
        state.query = long;
        state.query_cursor = long.chars().count();
        state.query_selection = None;
        let layout = compute_layout(&state);
        let field = entry_field_rect(&layout);
        let scrolled = render_picker_surface(&mut state, 1.0).unwrap();
        let columns = accent_columns(&scrolled, field);
        assert!(!columns.is_empty());
        assert!(*columns.last().unwrap() <= field.right().ceil() as i32);
        assert!(*columns.last().unwrap() >= field.right().floor() as i32 - 4);
        let _ = std::fs::remove_dir_all(dir);
    }
}
