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
use tinshell_ui::text::measure_canvas;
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

struct TextMetricSpec<'a> {
    text: &'a str,
    family: &'a str,
    size: f64,
    width: Option<f64>,
    ellipsize: bool,
}

fn cached_metrics(
    spec: TextMetricSpec<'_>,
    compute: impl FnOnce() -> LayoutMetrics,
) -> LayoutMetrics {
    let TextMetricSpec {
        text,
        family,
        size,
        width,
        ellipsize,
    } = spec;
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
        let layout_row = layout_picker_row(PickerRowSpec {
            state,
            index,
            row,
            natural_rect,
            timestamp_label: &timestamp_labels[index],
            natural_viewport,
        });
        layout_rows.push(layout_row);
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

struct PickerRowSpec<'a> {
    state: &'a PickerRenderState<'a>,
    index: usize,
    row: &'a ClipboardEntry,
    natural_rect: Rect,
    timestamp_label: &'a str,
    natural_viewport: Rect,
}

fn layout_picker_row(spec: PickerRowSpec<'_>) -> PickerRowLayout {
    let PickerRowSpec {
        state,
        index,
        row,
        natural_rect,
        timestamp_label,
        natural_viewport,
    } = spec;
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
        timestamp_label,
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
    let map = |rect: Rect| rect;
    let mapped = map(natural_rect);
    let visible = mapped.bottom() > natural_viewport.y && mapped.y < natural_viewport.bottom();
    PickerRowLayout {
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
    }
}

fn measure_natural(family: &str, size: f64, text: &str) -> f64 {
    let metrics = cached_metrics(
        TextMetricSpec {
            text,
            family,
            size,
            width: None,
            ellipsize: false,
        },
        || {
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
        },
    );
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

mod draw;
pub use draw::{render_picker_png, render_picker_surface};

#[cfg(test)]
#[path = "picker_tests.rs"]
mod tests;
