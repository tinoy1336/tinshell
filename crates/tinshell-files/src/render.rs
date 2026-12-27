//! Deterministic Cairo/Pango drawing for the file browser.

use std::cell::{Cell, RefCell};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::OnceLock;

use cairo::ImageSurface;

use tinshell_draw::{
    Canvas, CornerRadii, Frost, GskShadow, LayoutMetrics, Paint, Rect, TextStyle, TextStyleWeight,
};
use tinshell_media::animated::AnimationFrame;
use tinshell_ui::confirm_popup::ConfirmPopupLayout;
use tinshell_ui::glow::{self, HOVER_GLOW_BLUR, HOVER_GLOW_COLOUR};
use tinshell_ui::headless::{HeadlessSurface, RenderTarget, UiError};
use tinshell_ui::image::{fit_rect, paint_image, try_paint_rgba_gpu};
use tinshell_ui::pango::Layout;
use tinshell_ui::popup_surface::{self, PopupFadePhase, PopupSurfaceSpec};
use tinshell_ui::scroll::{
    SCROLLBAR_MIN_THUMB, SCROLLBAR_RIGHT_INSET, SCROLLBAR_THIN_ALPHA, SCROLLBAR_THIN_WIDTH,
    ScrollState, Scrollbar, ScrollbarOrientation, ScrollbarSpec, ScrollbarVisibility,
};
use tinshell_ui::{
    CursorRole, HitMap, HitRegion, LIVE_INHERITED_FONT_SIZE, UiStyle, WidgetId, draw_text_centered,
};

use crate::browser::{
    BreadcrumbMenu, BrowserControl, BrowserWindow, COLUMN_HEADER_HEIGHT, DropHoverTarget,
    HEADER_HEIGHT, ROW_HEIGHT, STATUS_HEIGHT, STATUS_SEPARATOR, SwipeDirection,
};
use crate::fs::{
    DirEntry, ROW_GLYPHS, SortKey, glyph_for, listing_modified_text, listing_size_text,
};
use crate::preview::{PreviewContent, PreviewMode, PreviewView};
use crate::style::FilesStyle;

use tinshell_ui::chrome::{
    CONTROL_GAP, CONTROL_WIDTH, HEADER_CONTENT_HEIGHT, HEADER_PAD_SIDE, HEADER_PAD_TOP,
    HeaderButtonState, STATUS_CONTENT_HEIGHT, STATUS_FONT_SIZE, STATUS_PAD_SIDE, STATUS_PAD_TOP,
    StatusBarLayout, StatusBarState, StatusSpan, draw_header_button, draw_header_hairline,
    draw_status_bar, draw_status_fallback_line, header_absorb_hit, header_control_hit,
    layout_header as shared_header_layout, layout_status, status_bar_hit, status_bar_rect,
    status_name_hit,
};
const PATH_FONT_SIZE: f64 = 13.0;
const PATH_PAD_X: f64 = 8.0;
const PATH_PAD_Y: f64 = 3.0;
const PATH_CONTENT_HEIGHT: f64 = 28.0;
const PATH_EDIT_PAD: f64 = 4.0;
const PATH_INDICATOR_WIDTH: f64 = 1.0;
const PATH_INDICATOR_HEIGHT: f64 = 20.0;
const SEPARATOR_FONT_SIZE: f64 = 13.0;
const ENTRY_PAD_X: f64 = 8.0;
const ENTRY_PAD_Y: f64 = 3.0;
const HEADER_TITLE_FONT_SIZE: f64 = LIVE_INHERITED_FONT_SIZE * 0.9;
const HEADER_BASELINE_NUDGE: f64 = 0.25;
const COLUMN_TITLE_HEIGHT: f64 = 30.0;
const COLUMN_TITLE_PAD_Y: f64 = 3.0;
const COLUMN_TITLE_PAD_X: f64 = 6.0;
const COLUMN_INDICATOR_WIDTH: f64 = 12.0;
const COLUMN_INDICATOR_GAP: f64 = 3.0;
const FILES_CARET_INK: Paint = Paint::new(166.0 / 255.0, 166.0 / 255.0, 166.0 / 255.0, 1.0);
const SORT_CARET_HALF_WIDTH: f64 = 4.0;
const SORT_CARET_HALF_HEIGHT: f64 = 2.5;
const HEADER_BUTTON_EXTRA: f64 = 35.0;
const META_CELL_PAD_LEFT: f64 = 7.0;
const META_CELL_PAD_RIGHT: f64 = 18.0;
const META_CELL_EXTRA: f64 = META_CELL_PAD_LEFT + META_CELL_PAD_RIGHT;
const CELL_PAD_X: f64 = 6.0;
const CELL_PAD_Y: f64 = 8.0;
const CELL_BORDER_LEFT: f64 = 1.0;
const GRAB_RESERVE: f64 = 8.0;
const PANED_HANDLE_STRIP: f64 = 9.0;
const DIVIDER_HIT_WIDTH: f64 = 12.0;
const COLUMN_SEPARATOR_HIT_WIDTH: f64 = 10.0;
const COLUMN_SEPARATOR_INK: Paint = Paint::new(1.0, 1.0, 1.0, 0.12);
const TOOLTIP_FONT_SIZE: f64 = 11.0;
const TOOLTIP_PAD_X: f64 = 6.0;
const TOOLTIP_PAD_Y: f64 = 3.0;
const TOOLTIP_GAP: f64 = 6.0;
const TOOLTIP_FILL: Paint = Paint::new(10.0 / 255.0, 12.0 / 255.0, 17.0 / 255.0, 0.94);
const TOOLTIP_BORDER: Paint = Paint::new(1.0, 1.0, 1.0, 0.14);
pub const BREADCRUMB_MENU_ROW_HEIGHT: f64 = 24.0;
const BREADCRUMB_MENU_FONT_SIZE: f64 = 12.0;
const BREADCRUMB_MENU_PAD_X: f64 = glow::HOVER_GLOW_EXTENT + 4.0;
const BREADCRUMB_MENU_GLOW_PAD_Y: f64 = glow::HOVER_GLOW_EXTENT;
const BREADCRUMB_MENU_OUTER_PAD: f64 = 2.0;
const BREADCRUMB_MENU_GAP: f64 = 4.0;
const BREADCRUMB_MENU_MIN_WIDTH: f64 = 96.0;
pub(crate) const BREADCRUMB_MENU_MAX_WIDTH: f64 = 260.0;
const BREADCRUMB_MENU_MAX_HEIGHT: f64 = 240.0;
pub const HEADER_ABSORB_HIT_ID: u64 = 15;
pub const PATH_SEGMENT_HIT_BASE: u64 = 20_000;
pub const PATH_SEGMENT_HIT_END: u64 = 29_999;
pub const BREADCRUMB_MENU_HIT_ID: u64 = 14;
pub const BREADCRUMB_ROW_HIT_BASE: u64 = 10_000;
const BREADCRUMB_MENU_BLUR_RADIUS: f64 = 20.0;
const BREADCRUMB_H_SCROLLBAR_BAND: f64 = 8.0;
pub(crate) const PATH_BAR_SCROLLBAR_SPEC: ScrollbarSpec = ScrollbarSpec {
    orientation: ScrollbarOrientation::Horizontal,
    visibility: ScrollbarVisibility::OverflowOnly,
    retractible: false,
    interactive: false,
    thin_width: SCROLLBAR_THIN_WIDTH,
    hit_width: 0.0,
    rest_radius: 1.0,
    inset: 1.0,
    margin: 4.0,
    min_thumb_length: SCROLLBAR_MIN_THUMB,
    colour: Paint::new(1.0, 1.0, 1.0, 1.0),
    thin_alpha: SCROLLBAR_THIN_ALPHA,
    transition_ms: 0.0,
    proximity_px: 0.0,
    retract_delay_ms: 0.0,
};
pub(crate) const BREADCRUMB_H_SCROLLBAR_SPEC: ScrollbarSpec = ScrollbarSpec {
    orientation: ScrollbarOrientation::Horizontal,
    visibility: ScrollbarVisibility::OverflowOnly,
    retractible: false,
    interactive: true,
    thin_width: SCROLLBAR_THIN_WIDTH,
    hit_width: 8.0,
    rest_radius: 1.0,
    inset: 4.0,
    margin: 8.0,
    min_thumb_length: SCROLLBAR_MIN_THUMB,
    colour: Paint::new(1.0, 1.0, 1.0, 1.0),
    thin_alpha: SCROLLBAR_THIN_ALPHA,
    transition_ms: 0.0,
    proximity_px: 0.0,
    retract_delay_ms: 0.0,
};
const EMPTY_FONT_SIZE: f64 = 14.0;
const PANE_SPACING: f64 = 6.0;
const PANE_DETAILS_PAD_X: f64 = 10.0;
pub(crate) const PREVIEW_DETAILS_SCROLLBAR_SPEC: ScrollbarSpec = ScrollbarSpec {
    orientation: ScrollbarOrientation::Vertical,
    visibility: ScrollbarVisibility::OverflowOnly,
    retractible: false,
    interactive: true,
    thin_width: SCROLLBAR_THIN_WIDTH,
    hit_width: 10.0,
    rest_radius: 1.0,
    inset: SCROLLBAR_RIGHT_INSET,
    margin: 0.0,
    min_thumb_length: SCROLLBAR_MIN_THUMB,
    colour: Paint::new(1.0, 1.0, 1.0, 1.0),
    thin_alpha: SCROLLBAR_THIN_ALPHA,
    transition_ms: 0.0,
    proximity_px: 0.0,
    retract_delay_ms: 0.0,
};

/// Listing strip spec: notes auto-retractible activity/proximity style, with
/// zero inset so the strip sits flush against the preview divider or window
/// right edge in the listing right gutter.
pub(crate) fn listing_scrollbar_spec() -> ScrollbarSpec {
    let mut spec = ScrollbarSpec::notes();
    spec.inset = 0.0;
    spec.interactive = true;
    spec.hit_width = GRAB_RESERVE + 6.0;
    spec
}
const PANE_DETAILS_COLUMN_SPACING: f64 = 10.0;
const PREVIEW_DETAIL_LABELS: &[&str] = &[
    "name",
    "dimensions",
    "megapixels",
    "size",
    "modified",
    "type",
    "note",
];
const PREVIEW_DETAIL_VALUE_MIN_CHARS: f64 = 16.0;
const PANE_DETAILS_ROW_SPACING: f64 = 2.0;
const PLACEHOLDER_GAP: f64 = 8.0;
const PANE_BUTTON_PAD_X: f64 = 10.0;
const PANE_BUTTON_PAD_Y: f64 = 3.0;
const ACTION_FONT_SIZE: f64 = LIVE_INHERITED_FONT_SIZE;
const PANE_BUTTON_MIN_HEIGHT: f64 = 30.0;
const WINDOW_RADIUS: f64 = 12.0;
const PREVIEW_GLYPH_BACK: &str = "\u{f004d}";
const PREVIEW_GLYPH_FWD: &str = "\u{f0054}";
const PREVIEW_GLYPH_UP: &str = "\u{f005d}";
const PREVIEW_GLYPH_NEW_FOLDER: &str = "\u{f0257}";
const PREVIEW_GLYPH_NEW_WINDOW: &str = "\u{f0334}";
const PREVIEW_GLYPH_HIDDEN_SHOW: &str = "\u{f178a}";
const PREVIEW_GLYPH_HIDDEN_HIDE: &str = "\u{f179e}";
const PREVIEW_GLYPH_EYE: &str = "\u{f0208}";
const PREVIEW_GLYPH_EYE_OFF: &str = "\u{f0209}";
const PREVIEW_GLYPH_RELOAD: &str = "\u{f0453}";
const PREVIEW_GLYPH_CHEVRON: &str = "\u{f0142}";
const PRIMARY_INK: Paint = Paint::new(26.0 / 255.0, 26.0 / 255.0, 26.0 / 255.0, 1.0);
const HEADER_INK: Paint = Paint::new(1.0, 1.0, 1.0, 0.4);

/// One placed header control.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ControlPlacement {
    pub control: BrowserControl,
    pub rect: Rect,
}

/// One placed path bar segment.
#[derive(Debug, Clone, PartialEq)]
pub struct SegmentPlacement {
    pub label: Rc<str>,
    pub target: Rc<str>,
    pub current: bool,
    pub rect: Rect,
}

const TEXT_LAYOUT_CACHE_CAP: usize = 4096;
const ROW_TEXT_CACHE_CAP: usize = 512;

#[derive(Clone, PartialEq, Eq)]
struct TextLayoutKey {
    text: String,
    family: String,
    size_bits: u64,
    weight: u8,
    colour: [u64; 4],
    wrap_bits: Option<u64>,
    ellipsize: bool,
}

impl TextLayoutKey {
    fn hash_value(&self) -> u64 {
        text_layout_hash(
            &self.family,
            &self.text,
            self.size_bits,
            self.weight,
            self.colour,
            self.wrap_bits,
            self.ellipsize,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn matches(
        &self,
        family: &str,
        text: &str,
        size_bits: u64,
        weight: u8,
        colour: [u64; 4],
        wrap_bits: Option<u64>,
        ellipsize: bool,
    ) -> bool {
        self.family == family
            && self.text == text
            && self.size_bits == size_bits
            && self.weight == weight
            && self.colour == colour
            && self.wrap_bits == wrap_bits
            && self.ellipsize == ellipsize
    }
}

#[allow(clippy::too_many_arguments)]
fn text_layout_hash(
    family: &str,
    text: &str,
    size_bits: u64,
    weight: u8,
    colour: [u64; 4],
    wrap_bits: Option<u64>,
    ellipsize: bool,
) -> u64 {
    let mut hasher = DefaultHasher::new();
    family.hash(&mut hasher);
    text.hash(&mut hasher);
    size_bits.hash(&mut hasher);
    weight.hash(&mut hasher);
    colour.hash(&mut hasher);
    wrap_bits.hash(&mut hasher);
    ellipsize.hash(&mut hasher);
    hasher.finish()
}

struct CachedTextLayout {
    layout: Layout,
    metrics: LayoutMetrics,
}

struct TextLayoutCache {
    entries: HashMap<u64, Vec<(TextLayoutKey, Rc<CachedTextLayout>)>>,
    order: VecDeque<TextLayoutKey>,
    len: usize,
}

impl TextLayoutCache {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            len: 0,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn get(
        &self,
        family: &str,
        text: &str,
        size_bits: u64,
        weight: u8,
        colour: [u64; 4],
        wrap_bits: Option<u64>,
        ellipsize: bool,
    ) -> Option<Rc<CachedTextLayout>> {
        let hash = text_layout_hash(
            family, text, size_bits, weight, colour, wrap_bits, ellipsize,
        );
        self.entries.get(&hash).and_then(|bucket| {
            bucket
                .iter()
                .find(|(key, _)| {
                    key.matches(
                        family, text, size_bits, weight, colour, wrap_bits, ellipsize,
                    )
                })
                .map(|(_, value)| Rc::clone(value))
        })
    }

    fn insert(&mut self, key: TextLayoutKey, value: Rc<CachedTextLayout>) {
        if self.len >= TEXT_LAYOUT_CACHE_CAP
            && let Some(oldest) = self.order.pop_front()
        {
            let hash = oldest.hash_value();
            if let Some(bucket) = self.entries.get_mut(&hash) {
                if let Some(position) = bucket.iter().position(|(stored, _)| *stored == oldest) {
                    bucket.remove(position);
                }
                if bucket.is_empty() {
                    self.entries.remove(&hash);
                }
            }
            self.len = self.len.saturating_sub(1);
        }
        let hash = key.hash_value();
        self.order.push_back(key.clone());
        self.entries.entry(hash).or_default().push((key, value));
        self.len += 1;
    }
}

thread_local! {
    static TEXT_LAYOUT_CACHE: RefCell<TextLayoutCache> =
        RefCell::new(TextLayoutCache::new());
    static TEXT_LAYOUT_STATS: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
}

fn weight_bits(weight: TextStyleWeight) -> u8 {
    match weight {
        TextStyleWeight::Normal => 0,
        TextStyleWeight::SemiBold => 1,
        TextStyleWeight::Bold => 2,
    }
}

fn paint_bits(paint: Paint) -> [u64; 4] {
    [
        paint.r.to_bits(),
        paint.g.to_bits(),
        paint.b.to_bits(),
        paint.a.to_bits(),
    ]
}

#[allow(clippy::too_many_arguments)]
fn cached_text_layout(
    family: &str,
    text: &str,
    size: f64,
    colour: Paint,
    weight: TextStyleWeight,
    wrap_width: Option<f64>,
    ellipsize: bool,
    build: impl FnOnce() -> (Layout, LayoutMetrics),
) -> Rc<CachedTextLayout> {
    let size_bits = size.to_bits();
    let weight = weight_bits(weight);
    let colour = paint_bits(colour);
    let wrap_bits = wrap_width.map(f64::to_bits);
    if let Some(hit) = TEXT_LAYOUT_CACHE.with(|cache| {
        cache.borrow().get(
            family, text, size_bits, weight, colour, wrap_bits, ellipsize,
        )
    }) {
        TEXT_LAYOUT_STATS.with(|stats| {
            let (hits, misses) = stats.get();
            stats.set((hits + 1, misses));
        });
        return hit;
    }
    let (layout, metrics) = build();
    let cached = Rc::new(CachedTextLayout { layout, metrics });
    let key = TextLayoutKey {
        text: text.to_string(),
        family: family.to_string(),
        size_bits,
        weight,
        colour,
        wrap_bits,
        ellipsize,
    };
    TEXT_LAYOUT_CACHE.with(|cache| cache.borrow_mut().insert(key, Rc::clone(&cached)));
    TEXT_LAYOUT_STATS.with(|stats| {
        let (hits, misses) = stats.get();
        stats.set((hits, misses + 1));
    });
    cached
}

#[cfg(test)]
pub(crate) fn reset_text_layout_cache_stats() {
    TEXT_LAYOUT_STATS.with(|stats| stats.set((0, 0)));
}

#[cfg(test)]
pub(crate) fn text_layout_cache_stats() -> (u64, u64) {
    TEXT_LAYOUT_STATS.with(|stats| stats.get())
}

#[derive(Clone, PartialEq, Eq)]
struct RowTextIdentity {
    display_name: String,
    kind: u8,
    is_dir: bool,
    is_symlink: bool,
    is_executable: bool,
    hidden: bool,
    size: u64,
    modified_ms: u64,
}

impl RowTextIdentity {
    fn matches(&self, entry: &DirEntry, kind: u8) -> bool {
        self.display_name == entry.display_name
            && self.kind == kind
            && self.is_dir == entry.is_dir
            && self.is_symlink == entry.is_symlink
            && self.is_executable == entry.is_executable
            && self.hidden == entry.hidden
            && self.size == entry.size
            && self.modified_ms == entry.modified_ms
    }

    fn from_entry(entry: &DirEntry, kind: u8) -> Self {
        Self {
            display_name: entry.display_name.clone(),
            kind,
            is_dir: entry.is_dir,
            is_symlink: entry.is_symlink,
            is_executable: entry.is_executable,
            hidden: entry.hidden,
            size: entry.size,
            modified_ms: entry.modified_ms,
        }
    }
}

struct RowTextEntry {
    identity: RowTextIdentity,
    size_text: String,
    modified_text: String,
    last_used: u64,
}

struct MetaWidthsCache {
    rows_revision: u64,
    meta_size_bits: u64,
    show_size: bool,
    show_modified: bool,
    widths: (f64, f64, f64),
}

struct PathSegmentsCache {
    path: String,
    segments: Vec<SegmentPlacement>,
    content_width: f64,
}

struct PreviewFrameCache {
    owner: u64,
    index: usize,
    width: u32,
    height: u32,
    surface: Rc<ImageSurface>,
}

/// Per-window caches for row metadata and measured column widths. Scroll
/// frames reuse the same entries while only newly visible rows render.
#[derive(Default)]
pub(crate) struct BrowserRenderCache {
    meta: Option<MetaWidthsCache>,
    path_segments: Option<PathSegmentsCache>,
    icon_cell: Option<(u64, f64, f64)>,
    icon_bounds: Option<(u64, HashMap<String, IconInkBounds>)>,
    preview_frame: Option<PreviewFrameCache>,
    row_texts: HashMap<String, RowTextEntry>,
    row_clock: u64,
    #[cfg(test)]
    pub(crate) meta_builds: u64,
    #[cfg(test)]
    pub(crate) path_segment_builds: u64,
    #[cfg(test)]
    pub(crate) path_drawn_segments: u64,
    #[cfg(test)]
    pub(crate) row_text_builds: u64,
    #[cfg(test)]
    pub(crate) icon_bounds_builds: u64,
}

impl BrowserRenderCache {
    fn row_texts_mut(&mut self, entry: &DirEntry) -> &RowTextEntry {
        let kind = match entry.kind {
            crate::fs::EntryKind::File => 0u8,
            crate::fs::EntryKind::Directory => 1,
            crate::fs::EntryKind::Symlink => 2,
            crate::fs::EntryKind::Other => 3,
        };
        self.row_clock = self.row_clock.wrapping_add(1);
        let clock = self.row_clock;
        let path = entry.path.as_str();
        if self
            .row_texts
            .get(path)
            .is_some_and(|value| value.identity.matches(entry, kind))
        {
            let value = self
                .row_texts
                .get_mut(path)
                .expect("row text entry checked");
            value.last_used = clock;
            return value;
        }
        if !self.row_texts.contains_key(path)
            && self.row_texts.len() >= ROW_TEXT_CACHE_CAP
            && let Some(oldest) = self
                .row_texts
                .iter()
                .min_by_key(|(_, value)| value.last_used)
                .map(|(key, _)| key.clone())
        {
            self.row_texts.remove(&oldest);
        }
        let size_text = listing_size_text(entry);
        let modified_text = listing_modified_text(entry);
        #[cfg(test)]
        {
            self.row_text_builds += 1;
        }
        self.row_texts.insert(
            entry.path.clone(),
            RowTextEntry {
                identity: RowTextIdentity::from_entry(entry, kind),
                size_text,
                modified_text,
                last_used: clock,
            },
        );
        self.row_texts.get(path).expect("row text entry inserted")
    }
}

/// Visible sibling-directory row in a breadcrumb popup.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BreadcrumbMenuRowLayout {
    pub index: usize,
    pub rect: Rect,
    pub active: bool,
}

/// Geometry of an open breadcrumb sibling-directory popup.
#[derive(Debug, Clone, PartialEq)]
pub struct BreadcrumbMenuLayout {
    pub rect: Rect,
    pub inner: Rect,
    pub content_clip: Rect,
    pub rows: Vec<BreadcrumbMenuRowLayout>,
    pub content_height: f64,
    pub viewport_height: f64,
    pub max_scroll: f64,
    pub scroll_offset: f64,
    pub content_width: f64,
    pub label_viewport_width: f64,
    pub max_horizontal_scroll: f64,
    pub horizontal_scroll_offset: f64,
    pub horizontal_scrollbar: Option<Rect>,
}

/// Listing column rectangles.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColumnLayout {
    pub header: Rect,
    pub name_header: Rect,
    pub size_header: Option<Rect>,
    pub modified_header: Option<Rect>,
    pub name_column: Rect,
    pub size_column: Option<Rect>,
    pub modified_column: Option<Rect>,
    pub name_indicator: Rect,
    pub size_indicator: Option<Rect>,
    pub modified_indicator: Option<Rect>,
}

fn column_indicator_rect(cell: Rect, first: bool, title_width: f64) -> Rect {
    let title_x = column_title_x(cell, first, title_width);
    Rect::new(
        title_x + title_width + COLUMN_INDICATOR_GAP,
        cell.y + COLUMN_TITLE_PAD_Y,
        COLUMN_INDICATOR_WIDTH,
        (COLUMN_TITLE_HEIGHT - 2.0 * COLUMN_TITLE_PAD_Y).max(0.0),
    )
}

pub(crate) fn column_header_title_width(title: &str) -> f64 {
    static WIDTHS: OnceLock<(f64, f64, f64)> = OnceLock::new();
    let widths = WIDTHS.get_or_init(|| {
        let style = UiStyle::builtin();
        (
            text_width(
                &style,
                HEADER_TITLE_FONT_SIZE,
                "name",
                TextStyleWeight::Bold,
            ),
            text_width(
                &style,
                HEADER_TITLE_FONT_SIZE,
                "size",
                TextStyleWeight::Bold,
            ),
            text_width(
                &style,
                HEADER_TITLE_FONT_SIZE,
                "modified",
                TextStyleWeight::Bold,
            ),
        )
    });
    match title {
        "name" => widths.0,
        "size" => widths.1,
        _ => widths.2,
    }
}

pub(crate) fn column_title_x(cell: Rect, first: bool, text_width: f64) -> f64 {
    let border = if first { 0.0 } else { CELL_BORDER_LEFT };
    let min_x = cell.x + border + COLUMN_TITLE_PAD_X;
    let max_x = (cell.right() - COLUMN_TITLE_PAD_X - text_width).max(min_x);
    let centered = (cell.x + (cell.width - text_width) / 2.0).floor();
    centered.clamp(min_x, max_x)
}

/// Preview pane geometry.
#[derive(Debug, Clone, PartialEq)]
pub struct PreviewLayout {
    pub pane: Rect,
    pub inner: Rect,
    pub view: Rect,
    pub details: Option<Rect>,
    pub details_content: Option<Rect>,
    pub details_content_height: f64,
    pub details_scroll_offset: f64,
    pub details_scrollbar: Option<Rect>,
    pub details_row_height: f64,
    pub details_label_width: f64,
    pub details_value_x: f64,
    pub placeholder_glyph_ink: Option<Rect>,
    pub placeholder_label_ink: Option<Rect>,
    pub loading_dots: Option<tinshell_ui::loading::LoadingDots>,
    pub open_button: Option<Rect>,
}

impl PreviewLayout {
    /// Largest useful scroll offset for the details viewport.
    pub fn details_max_scroll(&self) -> f64 {
        let viewport = self.details.map(|rect| rect.height).unwrap_or(0.0);
        (self.details_content_height - viewport).max(0.0)
    }

    /// Label and value rectangles for one detail row in painted coordinates.
    pub fn details_row_geometry(&self, index: usize) -> Option<(Rect, Rect)> {
        let content = self.details_content?;
        if self.details_row_height <= 0.0 {
            return None;
        }
        let step = self.details_row_height + PANE_DETAILS_ROW_SPACING;
        let y = content.y - self.details_scroll_offset + index as f64 * step;
        let label = Rect::new(
            content.x,
            y,
            self.details_label_width,
            self.details_row_height,
        );
        let value_width = (content.right() - self.details_value_x).max(0.0);
        let value = Rect::new(
            self.details_value_x,
            y,
            value_width,
            self.details_row_height,
        );
        Some((label, value))
    }
}

/// Horizontal scrolling geometry for the breadcrumb path strip.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PathScrollLayout {
    pub offset: f64,
    pub max_offset: f64,
    pub content_width: f64,
    pub viewport_width: f64,
    pub left_indicator: Option<Rect>,
    pub right_indicator: Option<Rect>,
    pub horizontal_scrollbar: Option<Rect>,
}

impl PathScrollLayout {
    fn none(path_area: Rect) -> Self {
        Self {
            offset: 0.0,
            max_offset: 0.0,
            content_width: 0.0,
            viewport_width: path_area.width.max(0.0),
            left_indicator: None,
            right_indicator: None,
            horizontal_scrollbar: None,
        }
    }
}

/// Geometry of one rendered browser frame.
#[derive(Debug, Clone, PartialEq)]
pub struct BrowserLayout {
    pub surface: Rect,
    pub header: Rect,
    pub header_content: Rect,
    pub controls: Vec<ControlPlacement>,
    pub path_area: Rect,
    pub path_scroll: PathScrollLayout,
    pub segments: Vec<SegmentPlacement>,
    pub body: Rect,
    pub list: Option<Rect>,
    pub preview: Option<PreviewLayout>,
    pub preview_outer: Option<Rect>,
    pub divider_x: Option<f64>,
    pub columns: Option<ColumnLayout>,
    pub status: Rect,
    pub status_name: Option<Rect>,
    pub status_separator: Option<Rect>,
    pub status_counts: Option<Rect>,
    pub breadcrumb_menu: Option<BreadcrumbMenuLayout>,
    pub listing_scrollbar: Option<Rect>,
    pub confirm_popup: Option<ConfirmPopupLayout>,
}

impl BrowserLayout {
    pub fn control_rect(&self, control: BrowserControl) -> Option<Rect> {
        self.controls
            .iter()
            .find(|placement| placement.control == control)
            .map(|placement| placement.rect)
    }

    /// Hit map for controls, path segments, rows and the list scroll area.
    pub fn hit_map(&self, window: &BrowserWindow) -> HitMap {
        let mut map = HitMap::new();
        if let Some(list) = self.list
            && !window.rows.is_empty()
        {
            map.push(HitRegion::new(WidgetId(10), list).scrollable());
            for index in self.visible_row_range(window) {
                let row = row_rect(list, index, window.scroll.offset);
                map.push(HitRegion::new(WidgetId(1000 + index as u64), row));
            }
        }
        if let Some(preview) = &self.preview
            && let Some(details) = preview.details
            && details.width > 0.0
            && details.height > 0.0
        {
            map.push(HitRegion::new(WidgetId(13), details).scrollable());
        }
        if let Some(divider_x) = self.divider_x {
            let divider = Rect::new(
                divider_x - DIVIDER_HIT_WIDTH / 2.0,
                self.body.y,
                DIVIDER_HIT_WIDTH,
                self.body.height,
            );
            map.push(HitRegion::new(WidgetId(400), divider).cursor(CursorRole::EwResize));
        }
        if let Some(preview) = &self.preview
            && let Some(button) = preview.open_button
        {
            map.push(HitRegion::new(WidgetId(300), button).focusable());
        }
        map.push(status_bar_hit(WidgetId(11), self.status));
        if let Some(name) = self.status_name {
            map.push(status_name_hit(WidgetId(12), name));
        }
        if window.status_rename.is_some() {
            map.push(
                HitRegion::new(WidgetId(11), status_rename_area(self))
                    .cursor(tinshell_ui::text_input_cursor()),
            );
        }

        map.push(header_absorb_hit(
            WidgetId(HEADER_ABSORB_HIT_ID),
            self.surface.width,
        ));
        if let Some(list) = self.list {
            map.push(HitRegion::new(
                WidgetId(HEADER_ABSORB_HIT_ID),
                Rect::new(list.x, list.y, list.width, COLUMN_HEADER_HEIGHT),
            ));
        }

        for placement in &self.controls {
            map.push(header_control_hit(
                WidgetId(placement.control.id()),
                placement.rect,
            ));
        }
        if !window.path_bar.is_editing() {
            let tail_start = self
                .segments
                .iter()
                .rev()
                .find(|segment| !segment.target.is_empty())
                .map(|segment| segment.rect.right())
                .unwrap_or(self.path_area.x)
                .clamp(self.path_area.x, self.path_area.right());
            let tail_width = (self.path_area.right() - tail_start).max(0.0);
            if tail_width > 0.0 {
                map.push(
                    HitRegion::new(
                        WidgetId(9),
                        Rect::new(
                            tail_start,
                            self.path_area.y,
                            tail_width,
                            self.path_area.height,
                        ),
                    )
                    .focusable(),
                );
            }
            let mut content_left = self.path_area.x;
            let mut content_right = self.path_area.right();
            if self.path_scroll.left_indicator.is_some() {
                content_left += PATH_INDICATOR_WIDTH.min(self.path_area.width);
            }
            if self.path_scroll.right_indicator.is_some() {
                content_right = (content_right - PATH_INDICATOR_WIDTH).max(content_left);
            }
            for (index, segment) in self.segments.iter().enumerate() {
                if segment.rect.right() > content_left && segment.rect.x < content_right {
                    let clipped = Rect::new(
                        segment.rect.x.max(content_left),
                        segment.rect.y,
                        (segment.rect.right().min(content_right)
                            - segment.rect.x.max(content_left))
                        .max(0.0),
                        segment.rect.height,
                    );
                    map.push(
                        HitRegion::new(WidgetId(PATH_SEGMENT_HIT_BASE + index as u64), clipped)
                            .focusable(),
                    );
                }
            }
        } else {
            map.push(
                HitRegion::new(WidgetId(9), self.path_area)
                    .focusable()
                    .cursor(tinshell_ui::text_input_cursor()),
            );
        }
        if let Some(columns) = &self.columns {
            if !window.rows.is_empty() {
                for header in [
                    Some(columns.name_header),
                    columns.size_header,
                    columns.modified_header,
                ]
                .into_iter()
                .flatten()
                {
                    map.push(HitRegion::new(WidgetId(200), header).focusable());
                }
            }
            let mut push_separator = |id: u64, x: f64| {
                let top = columns.header.y + 4.0;
                let bottom = columns.header.bottom() + columns.name_column.height - 4.0;
                let rect = Rect::new(
                    x - COLUMN_SEPARATOR_HIT_WIDTH / 2.0,
                    top,
                    COLUMN_SEPARATOR_HIT_WIDTH,
                    (bottom - top).max(COLUMN_HEADER_HEIGHT),
                );
                map.push(HitRegion::new(WidgetId(id), rect).cursor(CursorRole::EwResize));
            };
            match (columns.size_column, columns.modified_column) {
                (Some(size), Some(modified)) => {
                    push_separator(500, size.x);
                    push_separator(501, modified.x);
                }
                (Some(size), None) => push_separator(500, size.x),
                (None, Some(modified)) => push_separator(502, modified.x),
                (None, None) => {}
            }
        }
        if let Some(menu) = &self.breadcrumb_menu
            && window.breadcrumb_menu_interactive()
        {
            map.push(HitRegion::new(WidgetId(BREADCRUMB_MENU_HIT_ID), menu.rect).scrollable());
            for row in &menu.rows {
                let top = row.rect.y.max(menu.inner.y);
                let bottom = row.rect.bottom().min(menu.inner.bottom());
                if bottom > top {
                    map.push(
                        HitRegion::new(
                            WidgetId(BREADCRUMB_ROW_HIT_BASE + row.index as u64),
                            Rect::new(row.rect.x, top, row.rect.width, bottom - top),
                        )
                        .focusable(),
                    );
                }
            }
            if menu.max_horizontal_scroll > 0.0 {
                let state = ScrollState {
                    offset: menu.horizontal_scroll_offset,
                    content: menu.content_width,
                    viewport: menu.label_viewport_width,
                };
                if let Some(hit) =
                    Scrollbar::new(BREADCRUMB_H_SCROLLBAR_SPEC).hit_rect(menu.rect, &state)
                {
                    map.push(HitRegion::new(WidgetId(660), hit).cursor(CursorRole::Grab));
                }
            }
        }
        if let Some(list) = self.list {
            let viewport = listing_scrollbar_viewport(list);
            if let Some(rect) = window.listing_scrollbar.hit_rect(viewport, &window.scroll) {
                map.push(HitRegion::new(WidgetId(650), rect).cursor(CursorRole::Grab));
            }
        }
        if let Some(preview) = &self.preview
            && let Some(details) = preview.details
        {
            let state = ScrollState {
                offset: preview.details_scroll_offset,
                content: preview.details_content_height,
                viewport: details.height,
            };
            if let Some(rect) =
                Scrollbar::new(PREVIEW_DETAILS_SCROLLBAR_SPEC).hit_rect(details, &state)
            {
                map.push(HitRegion::new(WidgetId(651), rect).cursor(CursorRole::Grab));
            }
        }
        if let Some(popup) = self.confirm_popup {
            map.push(HitRegion::new(WidgetId(602), popup.panel));
            map.push(HitRegion::new(WidgetId(600), popup.cancel).focusable());
            map.push(HitRegion::new(WidgetId(601), popup.confirm).focusable());
        }
        map
    }

    pub(crate) fn visible_row_range(&self, window: &BrowserWindow) -> std::ops::Range<usize> {
        let Some(list) = self.list else {
            return 0..0;
        };
        let viewport = (list.height - COLUMN_HEADER_HEIGHT).max(0.0);
        let start =
            ((window.scroll.offset / ROW_HEIGHT).floor().max(0.0) as usize).min(window.rows.len());
        let end = (((window.scroll.offset + viewport) / ROW_HEIGHT)
            .ceil()
            .max(0.0) as usize)
            .min(window.rows.len())
            .max(start);
        start..end
    }
}

/// Viewport handed to the shared listing scrollbar. Translating the rows
/// viewport by the notes spec inset keeps its 8 px margin at the row edges.
pub fn listing_scrollbar_viewport(list: Rect) -> Rect {
    let top = list.y + COLUMN_HEADER_HEIGHT;
    let rows_height = (list.height - COLUMN_HEADER_HEIGHT).max(0.0);
    Rect::new(
        list.x,
        top - SCROLLBAR_RIGHT_INSET,
        (list.width + GRAB_RESERVE).max(0.0),
        rows_height + 2.0 * SCROLLBAR_RIGHT_INSET,
    )
}

/// True when `(x, y)` is in the listing right gutter reserved beside rows.
pub(crate) fn listing_scrollbar_gutter_contains(list: Rect, x: f64, y: f64) -> bool {
    x >= list.right()
        && x <= list.right() + GRAB_RESERVE
        && y >= list.y + COLUMN_HEADER_HEIGHT
        && y <= list.bottom()
}

/// Row rectangle for one visible row index.
pub fn row_rect(list: Rect, index: usize, scroll: f64) -> Rect {
    Rect::new(
        list.x + 2.0,
        list.y + COLUMN_HEADER_HEIGHT + index as f64 * ROW_HEIGHT - scroll,
        (list.width - 4.0).max(0.0),
        ROW_HEIGHT,
    )
}

fn measure_canvas<R>(draw: impl FnOnce(&Canvas) -> R) -> R {
    let (surface, cr) = Canvas::new_surface(1, 1).expect("one pixel surface");
    let canvas = Canvas::new(&cr);
    let out = draw(&canvas);
    drop(cr);
    drop(surface);
    out
}

fn entry_text_style(ui_style: &UiStyle, size: f64, colour: Paint) -> TextStyle {
    let mut text_style = TextStyle::new(size, colour);
    text_style.family = ui_style.font_family.clone();
    text_style.weight = TextStyleWeight::Normal;
    text_style
}

fn text_layout(
    canvas: &Canvas,
    style: &UiStyle,
    size: f64,
    colour: Paint,
    weight: TextStyleWeight,
    text: &str,
) -> (Layout, LayoutMetrics) {
    let cached = cached_text_layout(
        &style.font_family,
        text,
        size,
        colour,
        weight,
        None,
        false,
        || {
            let mut text_style = TextStyle::new(size, colour);
            text_style.family = style.font_family.clone();
            text_style.weight = weight;
            let layout = canvas.pango_layout_logical(text, &text_style);
            let metrics = canvas.layout_metrics(&layout);
            (layout, metrics)
        },
    );
    (cached.layout.clone(), cached.metrics)
}

fn styled_layout(
    canvas: &Canvas,
    style: &UiStyle,
    text: &str,
    spec: LayoutSpec,
) -> (Layout, LayoutMetrics) {
    let cached = cached_text_layout(
        &style.font_family,
        text,
        spec.size,
        spec.colour,
        spec.weight,
        spec.wrap_width,
        spec.ellipsize,
        || {
            let mut text_style = TextStyle::new(spec.size, spec.colour);
            text_style.family = style.font_family.clone();
            text_style.weight = spec.weight;
            text_style.wrap_width = spec.wrap_width;
            text_style.ellipsize = spec.ellipsize;
            let layout = canvas.pango_layout_logical(text, &text_style);
            let metrics = canvas.layout_metrics(&layout);
            (layout, metrics)
        },
    );
    (cached.layout.clone(), cached.metrics)
}

#[derive(Clone, Copy)]
struct LayoutSpec {
    size: f64,
    colour: Paint,
    weight: TextStyleWeight,
    wrap_width: Option<f64>,
    ellipsize: bool,
}

fn natural_width(metrics: &LayoutMetrics) -> f64 {
    metrics.logical_width.ceil()
}

fn natural_height(metrics: &LayoutMetrics) -> f64 {
    metrics.logical_height.ceil()
}

fn draw_layout_at(canvas: &Canvas, x: f64, y: f64, layout: &Layout) {
    draw_layout_hclip(canvas, x, y, layout);
}

/// Single-line text clips horizontally with outward pixel rounding and stays
/// vertically unbounded so glyph ascenders and descenders are never cut.
fn draw_layout_hclip(canvas: &Canvas, x: f64, y: f64, layout: &Layout) {
    let metrics = canvas.layout_metrics(layout);
    let left = (x + metrics.ink_x).floor();
    let right = (x + metrics.ink_x + metrics.ink_width).ceil();
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(left, -10000.0, (right - left).max(0.0), 20000.0);
    cr.clip();
    canvas.draw_layout(x, y, layout);
    let _ = cr.restore();
}

fn aligned_text_xy(rect: Rect, metrics: &LayoutMetrics, xalign: f64, yalign: f64) -> (f64, f64) {
    let pixel_width = metrics.logical_width.ceil();
    let pixel_height = metrics.logical_height.ceil();
    (
        rect.x + ((rect.width - pixel_width) * xalign).floor(),
        rect.y + ((rect.height - pixel_height) * yalign).floor(),
    )
}

fn draw_aligned(
    canvas: &Canvas,
    rect: Rect,
    layout: &Layout,
    metrics: &LayoutMetrics,
    xalign: f64,
    yalign: f64,
) {
    draw_aligned_with_glow(canvas, rect, layout, metrics, xalign, yalign, None);
}

fn draw_aligned_with_glow(
    canvas: &Canvas,
    rect: Rect,
    layout: &Layout,
    metrics: &LayoutMetrics,
    xalign: f64,
    yalign: f64,
    glow: Option<(&Layout, &LayoutMetrics)>,
) {
    let (x, y) = aligned_text_xy(rect, metrics, xalign, yalign);
    if let Some((glow_layout, glow_metrics)) = glow {
        draw_text_shadow(
            canvas,
            glow_layout,
            x,
            y,
            glow_metrics,
            HOVER_GLOW_COLOUR,
            HOVER_GLOW_BLUR,
        );
    }
    draw_layout_at(canvas, x, y, layout);
}

fn draw_text_shadow(
    canvas: &Canvas,
    layout: &Layout,
    x: f64,
    y: f64,
    metrics: &LayoutMetrics,
    shadow: Paint,
    blur: f64,
) -> Option<Rect> {
    glow::draw_text_glow(canvas, layout, x, y, metrics, shadow, blur)
}

fn text_metrics(
    style: &UiStyle,
    size: f64,
    colour: Paint,
    weight: TextStyleWeight,
    text: &str,
) -> LayoutMetrics {
    let cached = cached_text_layout(
        &style.font_family,
        text,
        size,
        colour,
        weight,
        None,
        false,
        || {
            measure_canvas(|canvas| {
                let mut text_style = TextStyle::new(size, colour);
                text_style.family = style.font_family.clone();
                text_style.weight = weight;
                let layout = canvas.pango_layout_logical(text, &text_style);
                let metrics = canvas.layout_metrics(&layout);
                (layout, metrics)
            })
        },
    );
    cached.metrics
}

fn text_width(style: &UiStyle, size: f64, text: &str, weight: TextStyleWeight) -> f64 {
    let colour = Paint::new(1.0, 1.0, 1.0, 1.0);
    let cached = cached_text_layout(
        &style.font_family,
        text,
        size,
        colour,
        weight,
        None,
        false,
        || {
            measure_canvas(|canvas| {
                let mut text_style = TextStyle::new(size, colour);
                text_style.family = style.font_family.clone();
                text_style.weight = weight;
                let layout = canvas.pango_layout_logical(text, &text_style);
                let metrics = canvas.layout_metrics(&layout);
                (layout, metrics)
            })
        },
    );
    natural_width(&cached.metrics)
}

/// Live window width clamped to the card minimum. The configured extent is
/// authoritative so rendered buffers and input geometry stay aligned with the
/// compositor window.
pub fn window_width(window: &BrowserWindow) -> f64 {
    window.width.max(window.frame.spec().min_width)
}

fn header_title_width(style: &UiStyle, title: &str) -> f64 {
    // Live Gtk column header buttons measure 34 px beyond the sorted title
    // and 35 px beyond the unsorted ones.
    let extra = if title == "name" {
        34.0
    } else {
        HEADER_BUTTON_EXTRA
    };
    text_width(style, HEADER_TITLE_FONT_SIZE, title, TextStyleWeight::Bold) + extra
}

/// Minimum widths that still show each column's title.
pub(crate) fn column_title_widths(window: &BrowserWindow) -> (f64, f64, f64) {
    let style = UiStyle::builtin();
    let visible = if window.rows.is_empty() {
        Vec::new()
    } else {
        window.policy.visible_columns()
    };
    let name = header_title_width(&style, "name");
    let size = if visible.contains(&SortKey::Size) {
        header_title_width(&style, "size")
    } else {
        0.0
    };
    let modified = if visible.contains(&SortKey::Modified) {
        header_title_width(&style, "modified")
    } else {
        0.0
    };
    (name, size, modified)
}

fn meta_column_widths(window: &BrowserWindow) -> (f64, f64, f64) {
    let meta_size_bits = window.style.meta_size.to_bits();
    let show_size = window.policy.show_size && !window.rows.is_empty();
    let show_modified = window.policy.show_modified && !window.rows.is_empty();
    {
        let cache = window.render_cache.borrow();
        if let Some(meta) = &cache.meta
            && meta.rows_revision == window.rows_revision
            && meta.meta_size_bits == meta_size_bits
            && meta.show_size == show_size
            && meta.show_modified == show_modified
        {
            return meta.widths;
        }
    }
    let style = UiStyle::builtin();
    let (name, size_header, modified_header) = column_title_widths(window);
    let size = if show_size {
        let cells = window
            .rows
            .iter()
            .map(listing_size_text)
            .filter(|text| !text.is_empty())
            .map(|text| {
                text_width(
                    &style,
                    window.style.meta_size,
                    &text,
                    TextStyleWeight::Normal,
                ) + META_CELL_EXTRA
            })
            .fold(0.0_f64, f64::max);
        size_header.max(cells)
    } else {
        0.0
    };
    let modified = if show_modified {
        let cells = window
            .rows
            .iter()
            .map(listing_modified_text)
            .filter(|text| !text.is_empty())
            .map(|text| {
                text_width(
                    &style,
                    window.style.meta_size,
                    &text,
                    TextStyleWeight::Normal,
                ) + META_CELL_EXTRA
            })
            .fold(0.0_f64, f64::max);
        modified_header.max(cells)
    } else {
        0.0
    };
    let widths = (name, size, modified);
    let mut cache = window.render_cache.borrow_mut();
    cache.meta = Some(MetaWidthsCache {
        rows_revision: window.rows_revision,
        meta_size_bits,
        show_size,
        show_modified,
        widths,
    });
    #[cfg(test)]
    {
        cache.meta_builds += 1;
    }
    widths
}

/// Largest preview width that still leaves the listing columns at their minimum.
pub fn preview_max_width(window: &BrowserWindow) -> f64 {
    let width = window_width(window);
    let (name_min, size_width, modified_width) = meta_column_widths(window);
    let list_min = name_min + size_width + modified_width;
    (width - list_min - 2.0 * PANED_HANDLE_STRIP).max(0.0)
}

fn resolved_column_widths(listing_width: f64, window: &BrowserWindow) -> (f64, f64, f64) {
    let (name_min, size_default, modified_default) = meta_column_widths(window);
    let (_, size_floor, modified_floor) = column_title_widths(window);
    let has_size = size_default > 0.0;
    let has_modified = modified_default > 0.0;
    let size_overridden = has_size && window.column_widths.size.is_some();
    let modified_overridden = has_modified && window.column_widths.modified.is_some();
    let mut size = if has_size {
        window
            .column_widths
            .size
            .map(|width| width.max(size_floor))
            .unwrap_or(size_default)
    } else {
        0.0
    };
    let mut modified = if has_modified {
        window
            .column_widths
            .modified
            .map(|width| width.max(modified_floor))
            .unwrap_or(modified_default)
    } else {
        0.0
    };
    if size_overridden || modified_overridden {
        let available = (listing_width - name_min).max(0.0);
        let mut excess = size + modified - available;
        if excess > 0.0 && modified_overridden {
            let cut = excess.min((modified - modified_floor).max(0.0));
            modified -= cut;
            excess -= cut;
        }
        if excess > 0.0 && size_overridden {
            let cut = excess.min((size - size_floor).max(0.0));
            size -= cut;
        }
    }
    let name = (listing_width - size - modified).max(name_min);
    (name, size, modified)
}

/// Compute frame geometry for one browser window.
pub fn compute_layout(window: &BrowserWindow) -> BrowserLayout {
    let style = UiStyle::builtin();
    let width = window_width(window);
    let height = window.height.max(360.0);
    let surface = Rect::new(0.0, 0.0, width, height);
    let leading = [
        BrowserControl::Back,
        BrowserControl::Forward,
        BrowserControl::Up,
    ];
    let trailing = [
        BrowserControl::NewFolder,
        BrowserControl::NewWindow,
        BrowserControl::Hidden,
        BrowserControl::Preview,
        BrowserControl::Reload,
    ];
    let slots = shared_header_layout(width, leading.len(), trailing.len(), 0.0);
    let header = slots.bar.rect;
    let header_content = slots.bar.content;
    let mut controls: Vec<ControlPlacement> = leading
        .iter()
        .zip(slots.leading.iter())
        .map(|(control, rect)| ControlPlacement {
            control: *control,
            rect: *rect,
        })
        .collect();
    let trailing_placements: Vec<ControlPlacement> = trailing
        .iter()
        .zip(slots.trailing.iter())
        .map(|(control, rect)| ControlPlacement {
            control: *control,
            rect: *rect,
        })
        .collect();
    let path_area = slots.middle;
    controls.extend(trailing_placements);

    let (segments, path_scroll) = if window.path_bar.is_editing() {
        (Vec::new(), PathScrollLayout::none(path_area))
    } else {
        compute_segments(window, path_area, &style)
    };
    let body = Rect::new(
        0.0,
        HEADER_HEIGHT,
        width,
        (height - HEADER_HEIGHT - STATUS_HEIGHT).max(0.0),
    );
    let mut list = Some(Rect::new(
        body.x,
        body.y,
        (body.width - GRAB_RESERVE).max(0.0),
        body.height,
    ));
    let mut preview = None;
    let mut preview_outer = None;
    let mut divider_x = None;
    if window.preview.enabled {
        if window.preview.mode == PreviewMode::Full {
            list = None;
            preview_outer = Some(body);
            preview = Some(compute_preview_layout(
                &window.preview,
                body,
                &style,
                window.style.font_size,
                window.style.icon_size,
            ));
        } else {
            let stored = window.preview.width.max(0.0);
            let (name_min, size_width, modified_width) = meta_column_widths(window);
            let list_min = name_min + size_width + modified_width;
            let min_position = list_min + PANED_HANDLE_STRIP;
            // The divider position follows the live window width one to one so
            // configure resizes and divider drags share one mapping.
            let position = (width - stored - PANED_HANDLE_STRIP).max(min_position);
            let position = position.clamp(1.0, (body.right() - 1.0).max(1.0));
            let outer = Rect::new(
                position,
                body.y,
                (body.right() - position).max(0.0),
                body.height,
            );
            let pane = Rect::new(
                outer.x + 1.0,
                outer.y,
                (outer.width - 1.0).max(0.0),
                outer.height,
            );
            let list_rect = Rect::new(
                body.x,
                body.y,
                (position - PANED_HANDLE_STRIP).max(0.0),
                body.height,
            );
            divider_x = Some(position - 1.0);
            preview_outer = Some(outer);
            list = Some(list_rect);
            preview = Some(compute_preview_layout(
                &window.preview,
                pane,
                &style,
                window.style.font_size,
                window.style.icon_size,
            ));
        }
    }
    let columns = list.map(|rect| compute_columns(rect, window));
    let status = status_bar_rect(width, height);
    let (status_name, status_separator, status_counts) = match window.status_name_label() {
        Some(label) => {
            let name_width = text_width(&style, STATUS_FONT_SIZE, &label, TextStyleWeight::Normal);
            let separator_width = text_width(
                &style,
                STATUS_FONT_SIZE,
                STATUS_SEPARATOR,
                TextStyleWeight::Normal,
            );
            let counts_width = text_width(
                &style,
                STATUS_FONT_SIZE,
                &window.status_counts_text(),
                TextStyleWeight::Normal,
            );
            let details = [(window.status_counts_text(), counts_width)];
            let slots = layout_status(status, Some((label, name_width)), separator_width, &details);
            (
                slots.name.map(|span| span.rect),
                slots.separators.first().copied(),
                slots.details.first().map(|span| span.rect),
            )
        }
        None => (None, None, None),
    };
    let breadcrumb_menu = window.breadcrumb_menu.as_ref().and_then(|menu| {
        let arrow = segments.get(menu.arrow_index)?.rect;
        Some(compute_breadcrumb_menu_layout(menu, arrow, surface, &style))
    });
    let listing_scrollbar = list.and_then(|list| {
        let viewport = listing_scrollbar_viewport(list);
        window
            .listing_scrollbar
            .layout(viewport, &window.scroll)
            .map(|layout| layout.thumb)
    });
    let confirm_popup = window
        .pending_confirmation
        .as_ref()
        .map(|pending| pending.popup.layout(surface));
    BrowserLayout {
        surface,
        header,
        header_content,
        controls,
        path_area,
        path_scroll,
        segments,
        body,
        list,
        preview,
        preview_outer,
        divider_x,
        columns,
        status,
        status_name,
        status_separator,
        status_counts,
        breadcrumb_menu,
        listing_scrollbar,
        confirm_popup,
    }
}

fn compute_breadcrumb_menu_layout(
    menu: &BreadcrumbMenu,
    arrow: Rect,
    surface: Rect,
    style: &UiStyle,
) -> BreadcrumbMenuLayout {
    let max_label_width = menu
        .entries
        .iter()
        .map(|entry| {
            text_width(
                style,
                BREADCRUMB_MENU_FONT_SIZE,
                &entry.label,
                TextStyleWeight::Normal,
            )
        })
        .fold(0.0_f64, f64::max);
    let available_width = (surface.width - 8.0).max(0.0);
    let max_width = BREADCRUMB_MENU_MAX_WIDTH.min(available_width);
    let min_width = BREADCRUMB_MENU_MIN_WIDTH.min(max_width);
    let width = (max_label_width + 2.0 * BREADCRUMB_MENU_PAD_X + 4.0)
        .clamp(min_width, max_width.max(min_width));
    let content_height = menu.entries.len() as f64 * BREADCRUMB_MENU_ROW_HEIGHT;
    let max_inner = (BREADCRUMB_MENU_MAX_HEIGHT
        - 2.0 * BREADCRUMB_MENU_OUTER_PAD
        - 2.0 * BREADCRUMB_MENU_GLOW_PAD_Y)
        .max(BREADCRUMB_MENU_ROW_HEIGHT);
    let viewport_height = content_height
        .min(max_inner)
        .max(if menu.entries.is_empty() {
            0.0
        } else {
            BREADCRUMB_MENU_ROW_HEIGHT
        });
    let inner_width = (width - 2.0 * BREADCRUMB_MENU_OUTER_PAD).max(0.0);
    let label_viewport_width = (inner_width - 2.0 * BREADCRUMB_MENU_PAD_X).max(0.0);
    let content_width = max_label_width.max(0.0);
    let max_horizontal_scroll = (content_width - label_viewport_width).max(0.0);
    let horizontal_scrollbar_band = if max_horizontal_scroll > 0.0 {
        BREADCRUMB_H_SCROLLBAR_BAND
    } else {
        0.0
    };
    let panel_height = viewport_height
        + 2.0 * BREADCRUMB_MENU_OUTER_PAD
        + 2.0 * BREADCRUMB_MENU_GLOW_PAD_Y
        + horizontal_scrollbar_band;
    let mut x = arrow.x.floor();
    let mut y = (arrow.bottom() + BREADCRUMB_MENU_GAP).round();
    if y + panel_height > surface.bottom() - 4.0 {
        y = (surface.bottom() - 4.0 - panel_height).round();
    }
    let max_x = (surface.right() - 4.0 - width).max(4.0);
    let max_y = (surface.bottom() - 4.0 - panel_height).max(4.0);
    x = x.clamp(4.0, max_x);
    y = y.clamp(4.0, max_y);
    let rect = Rect::new(x, y, width, panel_height);
    let content_clip = Rect::new(
        rect.x + BREADCRUMB_MENU_OUTER_PAD,
        rect.y + BREADCRUMB_MENU_OUTER_PAD,
        inner_width,
        viewport_height + 2.0 * BREADCRUMB_MENU_GLOW_PAD_Y,
    );
    let inner = Rect::new(
        rect.x + BREADCRUMB_MENU_OUTER_PAD,
        rect.y + BREADCRUMB_MENU_OUTER_PAD + BREADCRUMB_MENU_GLOW_PAD_Y,
        inner_width,
        viewport_height,
    );
    let max_scroll = (content_height - viewport_height).max(0.0);
    let scroll_offset = menu.scroll_offset.clamp(0.0, max_scroll);
    let horizontal_scroll_offset = menu
        .horizontal_scroll_offset
        .clamp(0.0, max_horizontal_scroll);
    let horizontal_scrollbar = if max_horizontal_scroll > 0.0 {
        Scrollbar::new(BREADCRUMB_H_SCROLLBAR_SPEC)
            .layout(
                rect,
                &ScrollState {
                    offset: horizontal_scroll_offset,
                    content: content_width,
                    viewport: label_viewport_width,
                },
            )
            .map(|layout| layout.thumb)
    } else {
        None
    };
    let start = (scroll_offset / BREADCRUMB_MENU_ROW_HEIGHT)
        .floor()
        .max(0.0) as usize;
    let end = (((scroll_offset + viewport_height) / BREADCRUMB_MENU_ROW_HEIGHT).ceil() as usize)
        .min(menu.entries.len())
        .max(start);
    let mut rows = Vec::new();
    for index in start..end {
        let y = inner.y + index as f64 * BREADCRUMB_MENU_ROW_HEIGHT - scroll_offset;
        rows.push(BreadcrumbMenuRowLayout {
            index,
            rect: Rect::new(inner.x, y, inner.width, BREADCRUMB_MENU_ROW_HEIGHT),
            active: menu.entries[index].current,
        });
    }
    BreadcrumbMenuLayout {
        rect,
        inner,
        content_clip,
        rows,
        content_height,
        viewport_height,
        max_scroll,
        scroll_offset,
        content_width,
        label_viewport_width,
        max_horizontal_scroll,
        horizontal_scroll_offset,
        horizontal_scrollbar,
    }
}

fn ensure_path_segments_cache(window: &BrowserWindow, style: &UiStyle) {
    let fresh = window
        .render_cache
        .borrow()
        .path_segments
        .as_ref()
        .is_some_and(|cache| cache.path == window.path_bar.path());
    if fresh {
        return;
    }
    let items = window.path_bar.items();
    let mut entries: Vec<(Rc<str>, Rc<str>, bool, f64)> = Vec::new();
    for item in items {
        match item {
            tinshell_ui::card::PathBarItem::Segment(segment) => {
                let label = if segment.target == "/" {
                    "/".to_string()
                } else {
                    segment.label
                };
                let width = text_width(style, PATH_FONT_SIZE, &label, TextStyleWeight::Normal)
                    + 2.0 * PATH_PAD_X;
                entries.push((
                    Rc::from(label),
                    Rc::from(segment.target),
                    segment.current,
                    width,
                ));
            }
            tinshell_ui::card::PathBarItem::Separator => {
                let width = text_width(
                    style,
                    SEPARATOR_FONT_SIZE,
                    PREVIEW_GLYPH_CHEVRON,
                    TextStyleWeight::Normal,
                );
                entries.push((Rc::from(PREVIEW_GLYPH_CHEVRON), Rc::from(""), false, width));
            }
        }
    }
    let mut x = 0.0;
    let mut segments = Vec::with_capacity(entries.len());
    for (index, (label, target, current, width)) in entries.into_iter().enumerate() {
        if index > 0 {
            x += 2.0;
        }
        segments.push(SegmentPlacement {
            label,
            target,
            current,
            rect: Rect::new(x, 0.0, width, HEADER_CONTENT_HEIGHT),
        });
        x += width;
    }
    let mut cache = window.render_cache.borrow_mut();
    cache.path_segments = Some(PathSegmentsCache {
        path: window.path_bar.path().to_string(),
        segments,
        content_width: x,
    });
    #[cfg(test)]
    {
        cache.path_segment_builds += 1;
    }
}

fn compute_segments(
    window: &BrowserWindow,
    area: Rect,
    style: &UiStyle,
) -> (Vec<SegmentPlacement>, PathScrollLayout) {
    ensure_path_segments_cache(window, style);
    let cache = window.render_cache.borrow();
    let cached = cache.path_segments.as_ref().expect("path segment cache");
    let content_width = cached.content_width;
    let viewport_width = area.width.max(0.0);
    let max_offset = (content_width - viewport_width).max(0.0);
    let offset = window
        .path_scroll
        .unwrap_or(max_offset)
        .clamp(0.0, max_offset);
    let mut placements = Vec::with_capacity(cached.segments.len());
    for base in &cached.segments {
        let mut placement = base.clone();
        placement.rect.x = area.x - offset + base.rect.x;
        placement.rect.y = area.y;
        placements.push(placement);
    }
    let indicator_width = PATH_INDICATOR_WIDTH.min(viewport_width);
    let indicator_height = PATH_INDICATOR_HEIGHT.min(area.height).max(0.0);
    let indicator_y = area.y + (area.height - indicator_height) / 2.0;
    let left_indicator = (offset > 0.0 && indicator_width > 0.0)
        .then(|| Rect::new(area.x, indicator_y, indicator_width, indicator_height));
    let right_indicator = (offset < max_offset && indicator_width > 0.0).then(|| {
        Rect::new(
            area.right() - indicator_width,
            indicator_y,
            indicator_width,
            indicator_height,
        )
    });
    let horizontal_scrollbar = (max_offset > 0.0)
        .then(|| {
            Scrollbar::new(PATH_BAR_SCROLLBAR_SPEC)
                .layout(
                    area,
                    &ScrollState {
                        offset,
                        content: content_width,
                        viewport: viewport_width,
                    },
                )
                .map(|layout| layout.thumb)
        })
        .flatten();
    (
        placements,
        PathScrollLayout {
            offset,
            max_offset,
            content_width,
            viewport_width,
            left_indicator,
            right_indicator,
            horizontal_scrollbar,
        },
    )
}

fn path_area_rect(width: f64) -> Rect {
    let inner_width = (width - 2.0 * HEADER_PAD_SIDE).max(0.0);
    let leading = 3.0 * (CONTROL_WIDTH + CONTROL_GAP);
    let trailing = 5.0 * CONTROL_WIDTH + 4.0 * CONTROL_GAP;
    Rect::new(
        HEADER_PAD_SIDE + leading,
        HEADER_PAD_TOP,
        (inner_width - leading - trailing - CONTROL_GAP).max(0.0),
        HEADER_CONTENT_HEIGHT,
    )
}

pub fn path_bar_area(window: &BrowserWindow) -> Rect {
    path_area_rect(window_width(window))
}

pub fn path_bar_scroll_bounds(window: &BrowserWindow) -> (Rect, f64, f64) {
    let style = UiStyle::builtin();
    ensure_path_segments_cache(window, &style);
    let area = path_bar_area(window);
    let content_width = window
        .render_cache
        .borrow()
        .path_segments
        .as_ref()
        .map(|cache| cache.content_width)
        .unwrap_or(0.0);
    let viewport_width = area.width.max(0.0);
    let max_offset = (content_width - viewport_width).max(0.0);
    let offset = window
        .path_scroll
        .unwrap_or(max_offset)
        .clamp(0.0, max_offset);
    (area, offset, max_offset)
}

pub fn scroll_path_bar_to(window: &mut BrowserWindow, target: f64) -> f64 {
    let (_, _, max_offset) = path_bar_scroll_bounds(window);
    let offset = target.clamp(0.0, max_offset);
    window.path_scroll = Some(offset);
    offset
}

fn compute_columns(listing: Rect, window: &BrowserWindow) -> ColumnLayout {
    let header = Rect::new(listing.x, listing.y, listing.width, COLUMN_HEADER_HEIGHT);
    let (name_min, size_width, modified_width) = resolved_column_widths(listing.width, window);
    let has_size = size_width > 0.0;
    let has_modified = modified_width > 0.0;
    let name_width = (listing.width - size_width - modified_width).max(name_min);
    let row_top = listing.y + COLUMN_HEADER_HEIGHT;
    let row_height = (listing.height - COLUMN_HEADER_HEIGHT).max(0.0);
    let size_column =
        has_size.then(|| Rect::new(listing.x + name_width, row_top, size_width, row_height));
    let modified_column = has_modified.then(|| {
        Rect::new(
            listing.x + name_width + size_width,
            row_top,
            modified_width,
            row_height,
        )
    });
    let name_column = Rect::new(listing.x, row_top, name_width, row_height);
    let name_header = Rect::new(listing.x, listing.y, name_width, COLUMN_HEADER_HEIGHT);
    let size_header =
        size_column.map(|rect| Rect::new(rect.x, listing.y, size_width, COLUMN_HEADER_HEIGHT));
    let modified_header = modified_column
        .map(|rect| Rect::new(rect.x, listing.y, modified_width, COLUMN_HEADER_HEIGHT));
    ColumnLayout {
        header,
        name_header,
        size_header,
        modified_header,
        name_column,
        size_column,
        modified_column,
        name_indicator: column_indicator_rect(name_header, true, column_header_title_width("name")),
        size_indicator: size_header
            .map(|rect| column_indicator_rect(rect, false, column_header_title_width("size"))),
        modified_indicator: modified_header
            .map(|rect| column_indicator_rect(rect, false, column_header_title_width("modified"))),
    }
}

fn preview_placeholder_content(preview: &PreviewView) -> (&'static str, &'static str) {
    match &preview.content {
        PreviewContent::Placeholder { glyph, note } => (glyph, note),
        PreviewContent::Loading { .. } => (crate::preview::PREVIEW_GLYPH_FILE, "..."),
        _ => (crate::preview::PREVIEW_GLYPH_FILE, "nothing selected"),
    }
}

fn placeholder_layout_metrics(
    style: &UiStyle,
    glyph_size: f64,
    note_size: f64,
    glyph: &str,
    note: &str,
) -> (LayoutMetrics, LayoutMetrics) {
    let white = Paint::new(1.0, 1.0, 1.0, 1.0);
    let glyph_metrics = text_metrics(style, glyph_size, white, TextStyleWeight::Normal, glyph);
    let note_metrics = text_metrics(style, note_size, white, TextStyleWeight::Normal, note);
    (glyph_metrics, note_metrics)
}

fn placeholder_geometry(
    style: &UiStyle,
    glyph_size: f64,
    note_size: f64,
    view: Rect,
    glyph: &str,
    note: &str,
) -> (Rect, Rect) {
    let (glyph_metrics, note_metrics) =
        placeholder_layout_metrics(style, glyph_size, note_size, glyph, note);
    let glyph_width = glyph_metrics.ink_width.max(1.0);
    let glyph_height = glyph_metrics.ink_height.max(1.0);
    let note_width = note_metrics.ink_width.max(1.0);
    let note_height = note_metrics.ink_height.max(1.0);
    let total = glyph_height + PLACEHOLDER_GAP + note_height;
    let top = (view.y + ((view.height - total) / 2.0).floor()).round();
    let glyph_x = (view.x + ((view.width - glyph_width) / 2.0).floor()).round();
    let note_x = (view.x + ((view.width - note_width) / 2.0).floor()).round();
    let glyph_rect = Rect::new(glyph_x, top, glyph_width, glyph_height);
    let note_rect = Rect::new(
        note_x,
        top + glyph_height + PLACEHOLDER_GAP,
        note_width,
        note_height,
    );
    (glyph_rect, note_rect)
}

fn compute_preview_layout(
    preview: &PreviewView,
    pane: Rect,
    style: &UiStyle,
    font_size: f64,
    icon_size: f64,
) -> PreviewLayout {
    let note_size = (font_size - 3.0).max(10.0);
    let note_metrics = text_metrics(
        style,
        note_size,
        Paint::new(1.0, 1.0, 1.0, 1.0),
        TextStyleWeight::Normal,
        "Ag",
    );
    let row_height = natural_height(&note_metrics);
    let natural_details_height = if preview.details.is_empty() {
        0.0
    } else {
        let rows = preview.details.len() as f64;
        rows * row_height + (rows - 1.0) * PANE_DETAILS_ROW_SPACING
    };
    let (button_width, button_height) = if preview.openable && preview.current.is_some() {
        let label_metrics = text_metrics(
            style,
            ACTION_FONT_SIZE,
            PRIMARY_INK,
            TextStyleWeight::SemiBold,
            "open",
        );
        (
            natural_width(&label_metrics) + 2.0 * PANE_BUTTON_PAD_X,
            (natural_height(&label_metrics) + 2.0 * PANE_BUTTON_PAD_Y).max(PANE_BUTTON_MIN_HEIGHT),
        )
    } else {
        (0.0, 0.0)
    };
    let has_details = !preview.details.is_empty();
    let has_button = button_height > 0.0;
    let mut gaps = 0.0;
    if has_details {
        gaps += PANE_SPACING;
    }
    if has_button {
        gaps += PANE_SPACING;
    }
    let glyph_size = icon_size * 2.0;
    let (placeholder_glyph, placeholder_note) = preview_placeholder_content(preview);
    let compact_view = match &preview.content {
        PreviewContent::Still { .. }
        | PreviewContent::Animated { .. }
        | PreviewContent::Loading { .. } => None,
        _ => {
            let (glyph_metrics, note_metrics) = placeholder_layout_metrics(
                style,
                glyph_size,
                note_size,
                placeholder_glyph,
                placeholder_note,
            );
            Some(
                glyph_metrics.ink_height.max(1.0)
                    + PLACEHOLDER_GAP
                    + note_metrics.ink_height.max(1.0),
            )
        }
    };
    let other_fixed = (if has_button { button_height } else { 0.0 }) + gaps;
    let available_details = (pane.height - compact_view.unwrap_or(0.0) - other_fixed).max(0.0);
    let details_height = if has_details {
        natural_details_height.min(available_details)
    } else {
        0.0
    };
    let total_fixed = other_fixed + details_height;
    let view = if let Some(compact) = compact_view {
        let offset = ((pane.height - compact - total_fixed) / 2.0)
            .floor()
            .max(0.0);
        Rect::new(pane.x, pane.y + offset, pane.width, compact)
    } else {
        let view_height = (pane.height - total_fixed).max(0.0);
        Rect::new(pane.x, pane.y, pane.width, view_height)
    };
    let mut y = view.bottom();
    let details = has_details.then(|| {
        y = (y + PANE_SPACING).round();
        let rect = Rect::new(pane.x, y, pane.width, details_height);
        y = rect.bottom();
        rect
    });
    let open_button = has_button.then(|| {
        y = (y + PANE_SPACING).round();
        Rect::new(
            (pane.x + ((pane.width - button_width) / 2.0).floor()).round(),
            y,
            button_width,
            button_height,
        )
    });
    let details_content = details.map(|rect| {
        Rect::new(
            (rect.x + PANE_DETAILS_PAD_X).round(),
            rect.y,
            (rect.width - 2.0 * PANE_DETAILS_PAD_X).max(0.0).round(),
            rect.height,
        )
    });
    let details_max_scroll = (natural_details_height - details_height).max(0.0);
    let details_scroll_offset = preview.details_scroll.offset.clamp(0.0, details_max_scroll);
    let details_scrollbar = details.and_then(|rect| {
        let state = ScrollState {
            offset: details_scroll_offset,
            content: natural_details_height,
            viewport: rect.height,
        };
        Scrollbar::new(PREVIEW_DETAILS_SCROLLBAR_SPEC)
            .layout(rect, &state)
            .map(|layout| layout.thumb)
    });
    let (details_label_width, details_value_x) = match details_content {
        Some(content) => {
            let label_width =
                preview_detail_label_width(style, note_size, &preview.details, content.width)
                    .ceil();
            (
                label_width,
                (content.x + label_width + PANE_DETAILS_COLUMN_SPACING).round(),
            )
        }
        None => (0.0, 0.0),
    };
    let (placeholder_glyph_ink, placeholder_label_ink, loading_dots) = match &preview.content {
        PreviewContent::Loading { frame } => {
            let dots = tinshell_ui::loading::layout(&style.font_family, note_size, view, *frame);
            (None, Some(dots.bounds), Some(dots))
        }
        _ if compact_view.is_some() => {
            let (glyph_rect, note_rect) = placeholder_geometry(
                style,
                glyph_size,
                note_size,
                view,
                placeholder_glyph,
                placeholder_note,
            );
            (Some(glyph_rect), Some(note_rect), None)
        }
        _ => (None, None, None),
    };
    PreviewLayout {
        pane,
        inner: pane,
        view,
        details,
        details_content,
        details_content_height: natural_details_height,
        details_scroll_offset,
        details_scrollbar,
        details_row_height: row_height,
        details_label_width,
        details_value_x,
        placeholder_glyph_ink,
        placeholder_label_ink,
        loading_dots,
        open_button,
    }
}

fn control_glyph(window: &BrowserWindow, control: BrowserControl) -> &'static str {
    match control {
        BrowserControl::Back => PREVIEW_GLYPH_BACK,
        BrowserControl::Forward => PREVIEW_GLYPH_FWD,
        BrowserControl::Up => PREVIEW_GLYPH_UP,
        BrowserControl::NewFolder => PREVIEW_GLYPH_NEW_FOLDER,
        BrowserControl::NewWindow => PREVIEW_GLYPH_NEW_WINDOW,
        BrowserControl::Hidden => {
            if window.show_hidden {
                PREVIEW_GLYPH_HIDDEN_HIDE
            } else {
                PREVIEW_GLYPH_HIDDEN_SHOW
            }
        }
        BrowserControl::Preview => {
            if window.preview_session.enabled {
                PREVIEW_GLYPH_EYE
            } else {
                PREVIEW_GLYPH_EYE_OFF
            }
        }
        BrowserControl::Reload => PREVIEW_GLYPH_RELOAD,
    }
}

fn control_enabled(window: &BrowserWindow, control: BrowserControl) -> bool {
    match control {
        BrowserControl::Back => window.can_go_back(),
        BrowserControl::Forward => window.can_go_forward(),
        BrowserControl::Up => window.can_go_up(),
        _ => true,
    }
}

/// Draw the whole browser frame.
pub fn draw_browser(canvas: &Canvas, window: &BrowserWindow) {
    draw_browser_with_corners(canvas, window, false);
}

/// Draw the whole browser frame with square card corners when `square_corners`
/// is set (the window is the sole tiled window in its workspace).
pub fn draw_browser_with_corners(canvas: &Canvas, window: &BrowserWindow, square_corners: bool) {
    let layout = compute_layout(window);
    let ui_style = UiStyle::builtin();
    draw_window_chrome(canvas, layout.surface, window.style.card, square_corners);
    draw_header(canvas, window, &layout, &ui_style);
    if let Some(list) = layout.list {
        draw_listing(canvas, window, list, &ui_style);
        if window.drop_target == Some(DropHoverTarget::ListingBackground) {
            draw_drop_background_glow(canvas, list, window.drop_pulse_alpha());
        }
    }
    if let (Some(outer), Some(preview)) = (layout.preview_outer, &layout.preview) {
        draw_preview(canvas, window, &layout, outer, preview, &ui_style);
    }
    draw_status(canvas, window, &layout, &ui_style);
    draw_tooltip(canvas, window, &layout, &ui_style);
    draw_breadcrumb_menu(canvas, window, &layout, &ui_style);
    if let (Some(pending), Some(popup_layout)) =
        (&window.pending_confirmation, layout.confirm_popup)
    {
        let (scale_x, scale_y) = canvas
            .context()
            .user_to_device_distance(1.0, 1.0)
            .map(|(sx, sy)| (sx.abs(), sy.abs()))
            .unwrap_or((1.0, 1.0));
        let key = popup_surface_cache_key(
            window,
            &layout,
            popup_layout.panel,
            &ui_style,
            scale_x,
            scale_y,
        );
        let opacity = window
            .confirm_fade
            .as_ref()
            .map(|fade| fade.opacity(window.now_ms))
            .unwrap_or(1.0);
        let mut cache = window.confirm_frost_cache.borrow_mut();
        pending
            .popup
            .paint_frosted(canvas, &popup_layout, key, &mut cache, opacity);
    }
    if let Some(closing) = &window.closing_confirmation {
        let opacity = closing.fade.opacity(window.now_ms);
        if closing.fade.phase != PopupFadePhase::Closed {
            let key =
                popup_surface_cache_key(window, &layout, closing.layout.panel, &ui_style, 1.0, 1.0);
            let mut cache = window.confirm_frost_cache.borrow_mut();
            closing
                .popup
                .paint_frosted(canvas, &closing.layout, key, &mut cache, opacity);
        }
    }
    if let Some(ghost) = &window.drag_ghost {
        draw_drag_ghost(canvas, ghost, &ui_style);
    }
    draw_window_outline(canvas, layout.surface, square_corners);
}

/// Frost fill requested by the breadcrumb sibling-directory popup.
pub fn breadcrumb_menu_frost(style: &UiStyle) -> Frost {
    Frost {
        colour: style.panel,
        radius: BREADCRUMB_MENU_BLUR_RADIUS,
        ignore_alpha: 0.2,
    }
}

/// Shared glass surface tokens used by the breadcrumb popup.
pub fn breadcrumb_menu_surface(style: &UiStyle) -> (Frost, CornerRadii, Paint) {
    (
        breadcrumb_menu_frost(style),
        CornerRadii::uniform(style.panel_radius),
        style.hairline,
    )
}

fn hash_paint(hasher: &mut DefaultHasher, paint: Paint) {
    paint.r.to_bits().hash(hasher);
    paint.g.to_bits().hash(hasher);
    paint.b.to_bits().hash(hasher);
    paint.a.to_bits().hash(hasher);
}

fn popup_surface_cache_key(
    window: &BrowserWindow,
    layout: &BrowserLayout,
    popup_rect: Rect,
    ui_style: &UiStyle,
    scale_x: f64,
    scale_y: f64,
) -> u64 {
    let mut hasher = DefaultHasher::new();
    popup_rect.x.to_bits().hash(&mut hasher);
    popup_rect.y.to_bits().hash(&mut hasher);
    popup_rect.width.to_bits().hash(&mut hasher);
    popup_rect.height.to_bits().hash(&mut hasher);
    layout.surface.width.to_bits().hash(&mut hasher);
    layout.surface.height.to_bits().hash(&mut hasher);
    scale_x.to_bits().hash(&mut hasher);
    scale_y.to_bits().hash(&mut hasher);
    window.id.hash(&mut hasher);
    window.width.to_bits().hash(&mut hasher);
    window.height.to_bits().hash(&mut hasher);
    window.path.hash(&mut hasher);
    window.path_scroll.map(f64::to_bits).hash(&mut hasher);
    window.generation.hash(&mut hasher);
    window.loading.hash(&mut hasher);
    window.error.hash(&mut hasher);
    window.rows.len().hash(&mut hasher);
    window.rows_revision.hash(&mut hasher);
    for row in &window.rows {
        row.name.hash(&mut hasher);
        row.display_name.hash(&mut hasher);
        row.path.hash(&mut hasher);
        row.is_dir.hash(&mut hasher);
        row.is_symlink.hash(&mut hasher);
        row.is_executable.hash(&mut hasher);
        row.hidden.hash(&mut hasher);
        row.size.hash(&mut hasher);
        row.modified_ms.hash(&mut hasher);
    }
    window.selection.hash(&mut hasher);
    window.selection_revision.hash(&mut hasher);
    window.hover_row.hash(&mut hasher);
    window.hover_segment.hash(&mut hasher);
    window.drop_target.hash(&mut hasher);
    window.drop_pulse_phase().to_bits().hash(&mut hasher);
    window
        .hover_column
        .map(|key| match key {
            SortKey::Name => 0u8,
            SortKey::Size => 1,
            SortKey::Modified => 2,
        })
        .hash(&mut hasher);
    window.hover_status_name.hash(&mut hasher);
    window
        .hover_control
        .map(BrowserControl::id)
        .hash(&mut hasher);
    window
        .pressed_control
        .map(BrowserControl::id)
        .hash(&mut hasher);
    window
        .swipe_glow
        .map(|direction| match direction {
            SwipeDirection::Back => 0u8,
            SwipeDirection::Forward => 1,
        })
        .hash(&mut hasher);
    window.show_hidden.hash(&mut hasher);
    window.order.ascending.hash(&mut hasher);
    let order_key = match window.order.key {
        SortKey::Name => 0u8,
        SortKey::Size => 1,
        SortKey::Modified => 2,
    };
    order_key.hash(&mut hasher);
    window.policy.dirs_first.hash(&mut hasher);
    window.policy.show_size.hash(&mut hasher);
    window.policy.show_modified.hash(&mut hasher);
    window.scroll.offset.to_bits().hash(&mut hasher);
    window
        .column_widths
        .size
        .map(f64::to_bits)
        .hash(&mut hasher);
    window
        .column_widths
        .modified
        .map(f64::to_bits)
        .hash(&mut hasher);
    window
        .status_rename
        .as_ref()
        .map(|rename| {
            (
                rename.target_path.as_str(),
                rename.input.text(),
                rename.input.cursor(),
                rename.input.selection(),
            )
        })
        .hash(&mut hasher);
    window
        .free_space
        .map(|space| (space.free, space.total))
        .hash(&mut hasher);
    window.path_bar.is_editing().hash(&mut hasher);
    window.path_scroll.map(f64::to_bits).hash(&mut hasher);
    window.path_bar.input().text().hash(&mut hasher);
    window.path_bar.input().cursor().hash(&mut hasher);
    window.path_bar.input().selection().hash(&mut hasher);
    window.preview.enabled.hash(&mut hasher);
    let preview_mode = match window.preview.mode {
        PreviewMode::Pane => 0u8,
        PreviewMode::Full => 1,
    };
    preview_mode.hash(&mut hasher);
    window.preview.width.to_bits().hash(&mut hasher);
    window
        .preview
        .current
        .as_ref()
        .map(|entry| &entry.path)
        .hash(&mut hasher);
    window.preview.identity.hash(&mut hasher);
    window.preview.openable.hash(&mut hasher);
    match &window.preview.content {
        PreviewContent::Empty => 0u8.hash(&mut hasher),
        PreviewContent::Loading { frame } => {
            1u8.hash(&mut hasher);
            frame.hash(&mut hasher);
        }
        PreviewContent::Still { .. } => 2u8.hash(&mut hasher),
        PreviewContent::Animated { player, .. } => {
            4u8.hash(&mut hasher);
            player.identity().hash(&mut hasher);
            player.current_index().hash(&mut hasher);
        }
        PreviewContent::Placeholder { .. } => 3u8.hash(&mut hasher),
    }
    window.preview.details.len().hash(&mut hasher);
    window
        .preview
        .details_scroll
        .offset
        .to_bits()
        .hash(&mut hasher);
    window.tooltip.map(BrowserControl::id).hash(&mut hasher);
    window.path_tooltip.hash(&mut hasher);
    window.header_state.hovered.map(|id| id.0).hash(&mut hasher);
    window
        .pending_scroll_offset
        .map(f64::to_bits)
        .hash(&mut hasher);
    window.pending_preview_item.hash(&mut hasher);
    if let Some(menu) = &window.breadcrumb_menu {
        menu.arrow_index.hash(&mut hasher);
        menu.parent.hash(&mut hasher);
    }
    hash_paint(&mut hasher, window.style.card);
    hash_paint(&mut hasher, window.style.ink);
    hash_paint(&mut hasher, window.style.text);
    hash_paint(&mut hasher, window.style.icon);
    hash_paint(&mut hasher, window.style.muted);
    hash_paint(&mut hasher, window.style.dim);
    hash_paint(&mut hasher, window.style.accent);
    hash_paint(&mut hasher, window.style.selection);
    hash_paint(&mut hasher, window.style.hover);
    hash_paint(&mut hasher, window.style.hairline);
    window.style.font_size.to_bits().hash(&mut hasher);
    window.style.icon_size.to_bits().hash(&mut hasher);
    window.style.meta_size.to_bits().hash(&mut hasher);
    hash_paint(&mut hasher, ui_style.panel);
    hash_paint(&mut hasher, ui_style.hairline);
    ui_style.panel_radius.to_bits().hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
fn build_backdrop_blur(
    canvas: &Canvas,
    rect: Rect,
    blur: f64,
    fill: Paint,
    underlay: Paint,
) -> Option<(std::rc::Rc<cairo::ImageSurface>, i32, i32)> {
    popup_surface::build_backdrop_blur(canvas, rect, blur, fill, underlay)
}

fn draw_breadcrumb_menu_pane(
    canvas: &Canvas,
    window: &BrowserWindow,
    layout: &BrowserLayout,
    menu: &BreadcrumbMenu,
    menu_layout: &BreadcrumbMenuLayout,
    ui_style: &UiStyle,
    opacity: f64,
) {
    if opacity <= 0.0 {
        return;
    }
    let (frost, _radii, border) = breadcrumb_menu_surface(ui_style);
    let spec = PopupSurfaceSpec {
        fill: frost.colour,
        underlay: window.style.card,
        border,
        radius: ui_style.panel_radius,
        blur: frost.radius,
    };
    let (scale_x, scale_y) = canvas
        .context()
        .user_to_device_distance(1.0, 1.0)
        .map(|(sx, sy)| (sx.abs(), sy.abs()))
        .unwrap_or((1.0, 1.0));
    let key = popup_surface_cache_key(window, layout, menu_layout.rect, ui_style, scale_x, scale_y);
    let hover_row = window.hover_breadcrumb_menu_row;
    let drop_hover_row = match window.drop_target {
        Some(DropHoverTarget::BreadcrumbPopupRow(index)) => Some(index),
        _ => None,
    };
    let drop_pulse = window.drop_pulse_alpha();
    let mut cache = window.menu_frost_cache.borrow_mut();
    let _ = popup_surface::paint_frosted_popup(
        canvas,
        menu_layout.rect,
        &spec,
        key,
        &mut cache,
        opacity,
        |group| {
            let cr = group.context();
            let _ = cr.save();
            cr.rectangle(
                menu_layout.content_clip.x,
                menu_layout.content_clip.y,
                menu_layout.content_clip.width.max(0.0),
                menu_layout.content_clip.height.max(0.0),
            );
            cr.clip();
            for row in &menu_layout.rows {
                let Some(entry) = menu.entries.get(row.index) else {
                    continue;
                };
                let hovered = hover_row == Some(row.index);
                let drop_hovered = drop_hover_row == Some(row.index);
                let glow = row.active || hovered || drop_hovered;
                let glow_alpha = if drop_hovered { drop_pulse } else { 1.0 };
                let colour = if row.active {
                    ui_style.accent
                } else {
                    ui_style.ink
                };
                let label_width = menu_layout.label_viewport_width;
                let horizontal_overflow = menu_layout.max_horizontal_scroll > 0.0;
                let (label_layout, metrics) = styled_layout(
                    group,
                    ui_style,
                    &entry.label,
                    LayoutSpec {
                        size: BREADCRUMB_MENU_FONT_SIZE,
                        colour,
                        weight: TextStyleWeight::Normal,
                        wrap_width: (!horizontal_overflow).then_some(label_width),
                        ellipsize: !horizontal_overflow,
                    },
                );
                let viewport = Rect::new(
                    row.rect.x + BREADCRUMB_MENU_PAD_X,
                    row.rect.y,
                    label_width,
                    row.rect.height,
                );
                let label = Rect::new(
                    viewport.x - menu_layout.horizontal_scroll_offset,
                    row.rect.y,
                    label_width,
                    row.rect.height,
                );
                if glow {
                    let (x, y) = aligned_text_xy(label, &metrics, 0.0, 0.5);
                    let padding = glow::glow_padding(HOVER_GLOW_BLUR);
                    let clip_x = (viewport.x - padding).max(menu_layout.content_clip.x);
                    let clip_right =
                        (viewport.right() + padding).min(menu_layout.content_clip.right());
                    let glow_clip = Rect::new(
                        clip_x,
                        menu_layout.content_clip.y,
                        (clip_right - clip_x).max(0.0),
                        menu_layout.content_clip.height,
                    );
                    let _ = cr.save();
                    cr.rectangle(glow_clip.x, glow_clip.y, glow_clip.width, glow_clip.height);
                    cr.clip();
                    let draw_glow = |target: &Canvas| {
                        draw_text_shadow(
                            target,
                            &label_layout,
                            x,
                            y,
                            &metrics,
                            HOVER_GLOW_COLOUR,
                            HOVER_GLOW_BLUR,
                        );
                    };
                    if glow_alpha < 1.0 {
                        group.paint_group(glow_alpha.clamp(0.0, 1.0), draw_glow);
                    } else {
                        draw_glow(group);
                    }
                    let _ = cr.restore();
                }
                let _ = cr.save();
                cr.rectangle(
                    viewport.x,
                    viewport.y,
                    viewport.width.max(0.0),
                    viewport.height.max(0.0),
                );
                cr.clip();
                draw_aligned(group, label, &label_layout, &metrics, 0.0, 0.5);
                let _ = cr.restore();
            }
            let _ = cr.restore();
            if menu_layout.max_horizontal_scroll > 0.0 {
                let state = ScrollState {
                    offset: menu_layout.horizontal_scroll_offset,
                    content: menu_layout.content_width,
                    viewport: menu_layout.label_viewport_width,
                };
                let _ = Scrollbar::new(BREADCRUMB_H_SCROLLBAR_SPEC).paint(
                    group,
                    menu_layout.rect,
                    &state,
                );
            }
        },
    );
}

fn draw_breadcrumb_menu(
    canvas: &Canvas,
    window: &BrowserWindow,
    layout: &BrowserLayout,
    ui_style: &UiStyle,
) {
    if let (Some(menu_layout), Some(menu)) = (&layout.breadcrumb_menu, &window.breadcrumb_menu) {
        let opacity = window
            .breadcrumb_fade
            .as_ref()
            .map(|fade| fade.opacity(window.now_ms))
            .unwrap_or(1.0);
        draw_breadcrumb_menu_pane(canvas, window, layout, menu, menu_layout, ui_style, opacity);
    }
    if let Some(closing) = &window.closing_breadcrumb_menu {
        let opacity = closing.fade.opacity(window.now_ms);
        if closing.fade.phase != PopupFadePhase::Closed {
            draw_breadcrumb_menu_pane(
                canvas,
                window,
                layout,
                &closing.menu,
                &closing.layout,
                ui_style,
                opacity,
            );
        }
    }
}

fn place_tooltip(anchor: Rect, surface: Rect, width: f64, height: f64) -> Rect {
    let mut x = (anchor.x + (anchor.width - width) / 2.0).floor();
    let mut y = (anchor.bottom() + TOOLTIP_GAP).round();
    if y + height > surface.bottom() - 4.0 {
        y = (anchor.y - TOOLTIP_GAP - height).round();
    }
    let max_x = (surface.right() - 4.0 - width).max(4.0);
    let max_y = (surface.bottom() - 4.0 - height).max(4.0);
    x = x.clamp(4.0, max_x);
    y = y.clamp(4.0, max_y);
    Rect::new(x, y, width, height)
}

fn tooltip_anchor_text(
    window: &BrowserWindow,
    layout: &BrowserLayout,
) -> Option<(Rect, &'static str)> {
    if let Some(control) = window.tooltip {
        return Some((layout.control_rect(control)?, control.tooltip()));
    }
    let index = window.path_tooltip?;
    let segment = layout.segments.get(index)?;
    (segment.target.as_ref() == "/").then_some((segment.rect, "Root"))
}

/// Bounds of the visible header or root-path tooltip, if any.
pub fn header_tooltip_bounds(window: &BrowserWindow, layout: &BrowserLayout) -> Option<Rect> {
    let (anchor, text) = tooltip_anchor_text(window, layout)?;
    let ui_style = UiStyle::builtin();
    let metrics = text_metrics(
        &ui_style,
        TOOLTIP_FONT_SIZE,
        window.style.ink,
        TextStyleWeight::Normal,
        text,
    );
    let (width, height) = (
        natural_width(&metrics) + 2.0 * TOOLTIP_PAD_X,
        natural_height(&metrics) + 2.0 * TOOLTIP_PAD_Y,
    );
    Some(place_tooltip(anchor, layout.surface, width, height))
}

fn draw_tooltip(
    canvas: &Canvas,
    window: &BrowserWindow,
    layout: &BrowserLayout,
    ui_style: &UiStyle,
) {
    let Some((anchor, text)) = tooltip_anchor_text(window, layout) else {
        return;
    };
    let (text_layout, metrics) = text_layout(
        canvas,
        ui_style,
        TOOLTIP_FONT_SIZE,
        window.style.ink,
        TextStyleWeight::Normal,
        text,
    );
    let width = natural_width(&metrics) + 2.0 * TOOLTIP_PAD_X;
    let height = natural_height(&metrics) + 2.0 * TOOLTIP_PAD_Y;
    let rect = place_tooltip(anchor, layout.surface, width, height);
    let radii = CornerRadii::uniform(6.0);
    canvas.fill_rounded_rect_masked(rect, radii, TOOLTIP_FILL);
    canvas.stroke_rounded_rect(rect, radii, TOOLTIP_BORDER, 1.0);
    let label = Rect::new(
        rect.x + TOOLTIP_PAD_X,
        rect.y + TOOLTIP_PAD_Y,
        (rect.width - 2.0 * TOOLTIP_PAD_X).max(0.0),
        (rect.height - 2.0 * TOOLTIP_PAD_Y).max(0.0),
    );
    draw_aligned(canvas, label, &text_layout, &metrics, 0.5, 0.5);
}

fn draw_window_chrome(canvas: &Canvas, rect: Rect, card: Paint, square_corners: bool) {
    if square_corners {
        canvas.fill_rect(rect, card);
        return;
    }
    let radii = CornerRadii::uniform(WINDOW_RADIUS);
    let shadows = [
        GskShadow {
            offset_x: 0.0,
            offset_y: 2.0,
            spread: 2.0,
            blur_radius: 8.0,
            colour: Paint::new(0.0, 0.0, 0.0, 0.13),
        },
        GskShadow {
            offset_x: 0.0,
            offset_y: 3.0,
            spread: 10.0,
            blur_radius: 20.0,
            colour: Paint::new(0.0, 0.0, 0.0, 0.09),
        },
        GskShadow {
            offset_x: 0.0,
            offset_y: 6.0,
            spread: 16.0,
            blur_radius: 32.0,
            colour: Paint::new(0.0, 0.0, 0.0, 0.04),
        },
        GskShadow {
            offset_x: 0.0,
            offset_y: 0.0,
            spread: 1.0,
            blur_radius: 0.0,
            colour: Paint::new(0.0, 0.0, 0.0, 0.05),
        },
    ];
    for shadow in shadows {
        canvas.fill_gsk_outset_shadow(rect, radii, &shadow);
    }
    canvas.fill_rounded_rect_masked(rect, radii, card);
}

fn draw_window_outline(canvas: &Canvas, rect: Rect, square_corners: bool) {
    let radius = if square_corners { 0.0 } else { WINDOW_RADIUS };
    canvas.fill_gsk_border(
        rect,
        CornerRadii::uniform(radius),
        1.0,
        Paint::new(1.0, 1.0, 1.0, 0.07),
    );
}

fn draw_header(
    canvas: &Canvas,
    window: &BrowserWindow,
    layout: &BrowserLayout,
    ui_style: &UiStyle,
) {
    draw_header_hairline(canvas, layout.surface.width, window.style.hairline);
    for placement in &layout.controls {
        let control = placement.control;
        let enabled = control_enabled(window, control);
        let hovered = window.hover_control == Some(control)
            || window.header_state.hovered == Some(WidgetId(control.id()));
        let pressed = window.pressed_control == Some(control)
            || window.header_state.pressed == Some(WidgetId(control.id()));
        let swipe_glow = match control {
            BrowserControl::Back => window.swipe_glow == Some(SwipeDirection::Back),
            BrowserControl::Forward => window.swipe_glow == Some(SwipeDirection::Forward),
            _ => false,
        };
        draw_header_button(
            canvas,
            &ui_style.font_family,
            placement.rect,
            control_glyph(window, control),
            window.style.ink,
            window.style.dim,
            window.style.selection,
            HeaderButtonState {
                enabled,
                hovered: hovered || swipe_glow,
                pressed,
                ..HeaderButtonState::default()
            },
        );
    }
    if window.path_bar.is_editing() {
        draw_path_entry(canvas, window, layout, ui_style);
    } else {
        draw_path_segments(canvas, window, layout, ui_style);
    }
}

fn draw_path_segments(
    canvas: &Canvas,
    window: &BrowserWindow,
    layout: &BrowserLayout,
    ui_style: &UiStyle,
) {
    let cr = canvas.context();
    let _ = cr.save();
    let mut clip_left = layout.path_area.x;
    let mut clip_right = layout.path_area.right();
    if layout.path_scroll.left_indicator.is_some() {
        clip_left += PATH_INDICATOR_WIDTH.min(layout.path_area.width);
    }
    if layout.path_scroll.right_indicator.is_some() {
        clip_right = (clip_right - PATH_INDICATOR_WIDTH).max(clip_left);
    }
    let strip = Rect::new(
        clip_left,
        layout.path_area.y,
        (clip_right - clip_left).max(0.0),
        layout.path_area.height,
    );
    let glow_clip = glow::glow_clip_rect(strip, HOVER_GLOW_BLUR);
    cr.rectangle(
        glow_clip.x,
        glow_clip.y,
        glow_clip.width.max(0.0),
        glow_clip.height.max(0.0),
    );
    cr.clip();
    let drop_segment = match window.drop_target {
        Some(DropHoverTarget::BreadcrumbSegment(index)) => Some(index),
        _ => None,
    };
    let drop_pulse = window.drop_pulse_alpha();
    let draw_text = |label: Rect,
                     layout: &Layout,
                     metrics: &LayoutMetrics,
                     hovered: bool,
                     drop_hovered: bool| {
        if hovered || drop_hovered {
            let (x, y) = aligned_text_xy(label, metrics, 0.0, 0.5);
            let glow_alpha = if drop_hovered { drop_pulse } else { 1.0 };
            let draw_glow = |target: &Canvas| {
                draw_text_shadow(
                    target,
                    layout,
                    x,
                    y,
                    metrics,
                    HOVER_GLOW_COLOUR,
                    HOVER_GLOW_BLUR,
                );
            };
            if glow_alpha < 1.0 {
                canvas.paint_group(glow_alpha.clamp(0.0, 1.0), draw_glow);
            } else {
                draw_glow(canvas);
            }
        }
        let inner = canvas.context();
        let _ = inner.save();
        inner.rectangle(
            strip.x,
            strip.y,
            strip.width.max(0.0),
            strip.height.max(0.0),
        );
        inner.clip();
        draw_aligned(canvas, label, layout, metrics, 0.0, 0.5);
        let _ = inner.restore();
    };
    for (index, segment) in layout.segments.iter().enumerate() {
        if segment.rect.right() <= strip.x || segment.rect.x >= strip.right() {
            continue;
        }
        #[cfg(test)]
        {
            window.render_cache.borrow_mut().path_drawn_segments += 1;
        }
        if segment.target.is_empty() {
            let drop_hovered = drop_segment == Some(index);
            let hovered = window.hover_segment == Some(index) || drop_hovered;
            let colour = if hovered {
                window.style.ink
            } else {
                window.style.dim
            };
            let weight = if hovered {
                TextStyleWeight::Bold
            } else {
                TextStyleWeight::Normal
            };
            let (sep_layout, metrics) = text_layout(
                canvas,
                ui_style,
                SEPARATOR_FONT_SIZE,
                colour,
                weight,
                &segment.label,
            );
            let label = Rect::new(
                segment.rect.x,
                layout.path_area.y,
                segment.rect.width,
                HEADER_CONTENT_HEIGHT,
            );
            draw_text(label, &sep_layout, &metrics, hovered, drop_hovered);
            continue;
        }
        let drop_hovered = drop_segment == Some(index);
        let hovered = window.hover_segment == Some(index) || drop_hovered;
        let colour = if segment.current {
            window.style.accent
        } else {
            window.style.ink
        };
        let (seg_layout, metrics) = text_layout(
            canvas,
            ui_style,
            PATH_FONT_SIZE,
            colour,
            TextStyleWeight::Bold,
            &segment.label,
        );
        let label = Rect::new(
            segment.rect.x + PATH_PAD_X,
            segment.rect.y + PATH_PAD_Y,
            (segment.rect.width - 2.0 * PATH_PAD_X).max(0.0),
            PATH_CONTENT_HEIGHT,
        );
        draw_text(label, &seg_layout, &metrics, hovered, drop_hovered);
    }
    let _ = cr.restore();
    draw_path_edge_indicators(canvas, window, layout);
    if layout.path_scroll.max_offset > 0.0 {
        let state = ScrollState {
            offset: layout.path_scroll.offset,
            content: layout.path_scroll.content_width,
            viewport: layout.path_scroll.viewport_width,
        };
        let _ = Scrollbar::new(PATH_BAR_SCROLLBAR_SPEC).paint(canvas, layout.path_area, &state);
    }
}

fn draw_path_edge_indicators(canvas: &Canvas, window: &BrowserWindow, layout: &BrowserLayout) {
    for rect in [
        layout.path_scroll.left_indicator,
        layout.path_scroll.right_indicator,
    ]
    .into_iter()
    .flatten()
    {
        canvas.fill_rounded_rect_masked(
            rect,
            CornerRadii::uniform(rect.width / 2.0),
            window.style.dim.with_alpha(0.32),
        );
    }
}

fn draw_path_entry(
    canvas: &Canvas,
    window: &BrowserWindow,
    layout: &BrowserLayout,
    ui_style: &UiStyle,
) {
    let outline = path_edit_box_rect(layout);
    canvas.stroke_rounded_rect(
        outline,
        CornerRadii::uniform(6.0),
        window.style.accent.with_alpha(0.55),
        1.0,
    );
    let content = path_edit_text_rect(layout);
    let text = window.path_bar.input().text();
    let (entry_layout, metrics) = text_layout(
        canvas,
        ui_style,
        PATH_FONT_SIZE,
        window.style.ink,
        TextStyleWeight::Normal,
        text,
    );
    let prefix: String = text
        .chars()
        .take(window.path_bar.input().cursor())
        .collect();
    let (_, prefix_metrics) = text_layout(
        canvas,
        ui_style,
        PATH_FONT_SIZE,
        window.style.ink,
        TextStyleWeight::Normal,
        &prefix,
    );
    let scroll = tinshell_ui::entry_scroll_offset(
        metrics.logical_width,
        content.width,
        prefix_metrics.logical_width,
    );
    let text_x = content.x - scroll;
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(content.x, content.y, content.width, content.height);
    cr.clip();
    let y = content.y + ((content.height - metrics.logical_height.ceil()) * 0.5).floor();
    draw_layout_at(canvas, text_x, y, &entry_layout);
    if let Some((start, end)) = window.path_bar.input().selection()
        && end > start
    {
        let bytes: Vec<usize> = text
            .char_indices()
            .map(|(index, _)| index)
            .chain(std::iter::once(text.len()))
            .collect();
        let start_byte = bytes.get(start).copied().unwrap_or(0);
        let end_byte = bytes.get(end).copied().unwrap_or(text.len());
        let scale = f64::from(tinshell_ui::pango::SCALE);
        let start_pos = entry_layout.index_to_pos(start_byte as i32);
        let last_pos = entry_layout.index_to_pos((end_byte.saturating_sub(1)) as i32);
        let x0 = (f64::from(start_pos.x()) / scale).round();
        let x1 = (f64::from(last_pos.x() + last_pos.width()) / scale).round();
        let height = metrics.logical_height.floor();
        let selection_y = content.y + ((content.height - height) * 0.5).floor();
        canvas.fill_rect(
            Rect::new(text_x + x0, selection_y, (x1 - x0).max(0.0), height),
            Paint::new(53.0 / 255.0, 132.0 / 255.0, 228.0 / 255.0, 0.3),
        );
    } else {
        let byte_index = text
            .char_indices()
            .nth(window.path_bar.input().cursor())
            .map(|(index, _)| index)
            .unwrap_or(text.len());
        let pos = entry_layout.index_to_pos(byte_index as i32);
        let scale = f64::from(tinshell_ui::pango::SCALE);
        let caret_x = (text_x + f64::from(pos.x()) / scale).round();
        canvas.fill_rect(
            Rect::new(caret_x, content.y, 1.5, content.height),
            FILES_CARET_INK,
        );
    }
    let _ = cr.restore();
}

fn draw_listing(canvas: &Canvas, window: &BrowserWindow, list: Rect, ui_style: &UiStyle) {
    if window.rows.is_empty() {
        if window.loading {
            return;
        }
        let (empty_layout, metrics) = text_layout(
            canvas,
            ui_style,
            EMPTY_FONT_SIZE,
            window.style.muted,
            TextStyleWeight::Normal,
            window.empty_text(),
        );
        let width = natural_width(&metrics);
        let height = natural_height(&metrics);
        let rect = Rect::new(
            list.x + ((list.width - width) / 2.0).floor(),
            list.y + ((list.height - height) / 2.0).floor(),
            width,
            height,
        );
        draw_layout_at(canvas, rect.x, rect.y, &empty_layout);
        return;
    }
    let columns = compute_columns(list, window);
    draw_column_titles(canvas, window, &columns, ui_style);
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(
        list.x,
        list.y + COLUMN_HEADER_HEIGHT,
        list.width.max(0.0),
        (list.height - COLUMN_HEADER_HEIGHT).max(0.0),
    );
    cr.clip();
    let viewport = (list.height - COLUMN_HEADER_HEIGHT).max(0.0);
    let start = (window.scroll.offset / ROW_HEIGHT).floor().max(0.0) as usize;
    let end = (((window.scroll.offset + viewport) / ROW_HEIGHT).ceil() as usize)
        .min(window.rows.len())
        .max(start);
    for index in start..end {
        let Some(entry) = window.rows.get(index) else {
            continue;
        };
        let row = row_rect(list, index, window.scroll.offset);
        let highlight = if window.drop_target == Some(DropHoverTarget::Row(index)) {
            RowHighlight::DropHover
        } else if window.is_row_selected(index) {
            RowHighlight::Selected
        } else if window.hover_row == Some(index) {
            RowHighlight::Hovered
        } else {
            RowHighlight::None
        };
        draw_row_content(canvas, window, entry, row, &columns, ui_style, highlight);
    }
    let _ = cr.restore();
    draw_column_separators(canvas, &columns);
    if window.scroll.offset > 0.0 {
        draw_undershoot_top(canvas, list);
    }
    let viewport = listing_scrollbar_viewport(list);
    let _ = window
        .listing_scrollbar
        .paint(canvas, viewport, &window.scroll);
}

fn draw_drop_background_glow(canvas: &Canvas, list: Rect, pulse: f64) {
    let peak = glow::HOVER_GLOW_PEAK_ALPHA * pulse.clamp(0.0, 1.0);
    if peak <= 0.0 || list.width <= 0.0 || list.height <= 0.0 {
        return;
    }
    let depth = glow::HOVER_GLOW_EXTENT.min(list.height / 2.0);
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(list.x, list.y, list.width, list.height);
    cr.clip();
    let edges = [
        (
            cairo::LinearGradient::new(list.x, list.y, list.x, list.y + depth),
            Rect::new(list.x, list.y, list.width, depth),
        ),
        (
            cairo::LinearGradient::new(list.x, list.bottom(), list.x, list.bottom() - depth),
            Rect::new(list.x, list.bottom() - depth, list.width, depth),
        ),
        (
            cairo::LinearGradient::new(list.x, list.y, list.x + depth, list.y),
            Rect::new(list.x, list.y, depth, list.height),
        ),
        (
            cairo::LinearGradient::new(list.right(), list.y, list.right() - depth, list.y),
            Rect::new(list.right() - depth, list.y, depth, list.height),
        ),
    ];
    for (gradient, rect) in edges {
        gradient.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, peak);
        gradient.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.0);
        let _ = cr.set_source(&gradient);
        cr.rectangle(rect.x, rect.y, rect.width.max(0.0), rect.height.max(0.0));
        let _ = cr.fill();
    }
    let _ = cr.restore();
}

fn draw_column_separators(canvas: &Canvas, columns: &ColumnLayout) {
    let top = columns.header.y + 4.0;
    let bottom = columns.header.bottom() + columns.name_column.height - 4.0;
    if bottom <= top {
        return;
    }
    let mut boundaries = Vec::new();
    if let Some(size) = columns.size_column {
        boundaries.push(size.x);
    }
    if let Some(modified) = columns.modified_column {
        boundaries.push(modified.x);
    }
    for x in boundaries {
        canvas.fill_rect(
            Rect::new(x.floor(), top, 1.0, bottom - top),
            COLUMN_SEPARATOR_INK,
        );
    }
}

fn draw_column_titles(
    canvas: &Canvas,
    window: &BrowserWindow,
    columns: &ColumnLayout,
    ui_style: &UiStyle,
) {
    let header_cr = canvas.context();
    let _ = header_cr.save();
    let header_clip = glow::glow_clip_rect(columns.header, HOVER_GLOW_BLUR);
    header_cr.rectangle(
        header_clip.x,
        header_clip.y,
        header_clip.width.max(0.0),
        header_clip.height.max(0.0),
    );
    header_cr.clip();
    let draw_title =
        |cell: Rect, indicator: Rect, title: &str, first: bool, sorted: bool, key: SortKey| {
            let border = if first { 0.0 } else { CELL_BORDER_LEFT };
            let label = Rect::new(
                cell.x + border + COLUMN_TITLE_PAD_X,
                cell.y + COLUMN_TITLE_PAD_Y,
                (cell.width - border - 2.0 * COLUMN_TITLE_PAD_X).max(0.0),
                (COLUMN_TITLE_HEIGHT - 2.0 * COLUMN_TITLE_PAD_Y).max(0.0),
            );
            let hovered = window.hover_column == Some(key);
            let colour = if hovered || sorted {
                window.style.ink
            } else {
                HEADER_INK
            };
            let (layout, metrics) = text_layout(
                canvas,
                ui_style,
                HEADER_TITLE_FONT_SIZE,
                colour,
                TextStyleWeight::Bold,
                title,
            );
            let y = label.y + ((label.height - natural_height(&metrics)) * 0.5).floor()
                - HEADER_BASELINE_NUDGE;
            let title_width = column_header_title_width(title);
            let title_x = column_title_x(cell, first, title_width);
            if hovered {
                let (glow_layout, glow_metrics) = text_layout(
                    canvas,
                    ui_style,
                    HEADER_TITLE_FONT_SIZE,
                    HOVER_GLOW_COLOUR,
                    TextStyleWeight::Bold,
                    title,
                );
                draw_text_shadow(
                    canvas,
                    &glow_layout,
                    title_x,
                    y,
                    &glow_metrics,
                    HOVER_GLOW_COLOUR,
                    HOVER_GLOW_BLUR,
                );
            }
            let cr = canvas.context();
            let _ = cr.save();
            cr.rectangle(cell.x, cell.y, cell.width.max(0.0), cell.height.max(0.0));
            cr.clip();
            draw_layout_hclip(canvas, title_x, y, &layout);
            if sorted {
                draw_sort_indicator(canvas, indicator, window.order.ascending);
            }
            let _ = cr.restore();
        };
    draw_title(
        columns.name_header,
        columns.name_indicator,
        "name",
        true,
        window.order.key == SortKey::Name,
        SortKey::Name,
    );
    if let (Some(rect), Some(indicator)) = (columns.size_header, columns.size_indicator) {
        draw_title(
            rect,
            indicator,
            "size",
            false,
            window.order.key == SortKey::Size,
            SortKey::Size,
        );
    }
    if let (Some(rect), Some(indicator)) = (columns.modified_header, columns.modified_indicator) {
        draw_title(
            rect,
            indicator,
            "modified",
            false,
            window.order.key == SortKey::Modified,
            SortKey::Modified,
        );
    }
    let _ = header_cr.restore();
}

fn draw_sort_indicator(canvas: &Canvas, rect: Rect, ascending: bool) {
    let cx = rect.x + rect.width / 2.0;
    let cy = rect.y + rect.height / 2.0 - 0.5;
    let (half_width, half_height) = (SORT_CARET_HALF_WIDTH, SORT_CARET_HALF_HEIGHT);
    let cr = canvas.context();
    let _ = cr.save();
    cr.new_path();
    if ascending {
        cr.move_to(cx, cy - half_height);
        cr.line_to(cx + half_width, cy + half_height);
        cr.line_to(cx - half_width, cy + half_height);
    } else {
        cr.move_to(cx, cy + half_height);
        cr.line_to(cx + half_width, cy - half_height);
        cr.line_to(cx - half_width, cy - half_height);
    }
    cr.close_path();
    FILES_CARET_INK.apply_for_render(cr);
    let _ = cr.fill();
    let _ = cr.restore();
}

trait PaintApply {
    fn apply_for_render(self, cr: &cairo::Context);
}

impl PaintApply for Paint {
    fn apply_for_render(self, cr: &cairo::Context) {
        cr.set_source_rgba(self.r, self.g, self.b, self.a);
    }
}

fn right_aligned_meta_label(
    cell_x: f64,
    cell_width: f64,
    content_y: f64,
    content_height: f64,
    text_width: f64,
) -> Rect {
    let right = cell_x + cell_width - META_CELL_PAD_RIGHT;
    Rect::new(right - text_width, content_y, text_width, content_height)
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct IconInkBounds {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

fn icon_ink_bounds(layout: &Layout) -> IconInkBounds {
    let (ink, _) = layout.extents();
    let scale = f64::from(tinshell_ui::pango::SCALE);
    IconInkBounds {
        x: f64::from(ink.x()) / scale,
        y: f64::from(ink.y()) / scale,
        width: f64::from(ink.width()) / scale,
        height: f64::from(ink.height()) / scale,
    }
}

fn cached_icon_ink_bounds(
    window: &BrowserWindow,
    glyph: &'static str,
    layout: &Layout,
) -> IconInkBounds {
    let key = window.style.icon_size.to_bits();
    {
        let cache = window.render_cache.borrow();
        if let Some((bits, bounds)) = &cache.icon_bounds
            && *bits == key
            && let Some(bounds) = bounds.get(glyph)
        {
            return *bounds;
        }
    }
    let bounds = icon_ink_bounds(layout);
    let mut cache = window.render_cache.borrow_mut();
    let entry = cache
        .icon_bounds
        .get_or_insert_with(|| (key, HashMap::new()));
    if entry.0 != key {
        *entry = (key, HashMap::new());
    }
    entry.1.insert(glyph.to_string(), bounds);
    #[cfg(test)]
    {
        cache.icon_bounds_builds += 1;
    }
    bounds
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct RowIconPlacement {
    x: f64,
    y: f64,
    ink_left: f64,
    ink_right: f64,
    cell: Rect,
    name_ink_left: f64,
    visual_pad: f64,
}

fn row_icon_cell_metrics(
    canvas: &Canvas,
    ui_style: &UiStyle,
    window: &BrowserWindow,
) -> (f64, f64) {
    let key = window.style.icon_size.to_bits();
    if let Some((bits, width, height)) = window.render_cache.borrow().icon_cell
        && bits == key
    {
        return (width, height);
    }
    let mut width = 0.0f64;
    let mut height = 0.0f64;
    for glyph in ROW_GLYPHS {
        let (layout, _) = text_layout(
            canvas,
            ui_style,
            window.style.icon_size,
            window.style.icon,
            TextStyleWeight::Normal,
            glyph,
        );
        let ink = cached_icon_ink_bounds(window, glyph, &layout);
        width = width.max(ink.width);
        height = height.max(ink.height);
    }
    let width = width.ceil().max(1.0);
    let height = height.ceil().max(1.0);
    window.render_cache.borrow_mut().icon_cell = Some((key, width, height));
    (width, height)
}

fn row_icon_placement(
    row: Rect,
    ink: IconInkBounds,
    cell_width: f64,
    cell_height: f64,
) -> RowIconPlacement {
    let visual_pad = ((row.height - cell_height) / 2.0).max(0.0);
    let cell = Rect::new(
        row.x + visual_pad,
        row.y + visual_pad,
        cell_width,
        cell_height,
    );
    let ink_left = cell.x + (cell.width - ink.width) / 2.0;
    let ink_top = cell.y + (cell.height - ink.height) / 2.0;
    let ink_right = ink_left + ink.width;
    RowIconPlacement {
        x: ink_left - ink.x,
        y: ink_top - ink.y,
        ink_left,
        ink_right,
        cell,
        name_ink_left: cell.right() + visual_pad,
        visual_pad,
    }
}

fn row_name_layout(
    canvas: &Canvas,
    ui_style: &UiStyle,
    window: &BrowserWindow,
    entry: &DirEntry,
    icon: &RowIconPlacement,
    colour: Paint,
    name_column_right: f64,
) -> (f64, f64, Layout, LayoutMetrics) {
    let target_ink_left = icon.name_ink_left;
    let mut label_ink_x = 0.0;
    let mut name_x = target_ink_left;
    let mut name_width = 0.0;
    let mut layout = None;
    let mut metrics = None;
    for _ in 0..4 {
        name_x = target_ink_left - label_ink_x;
        name_width = (name_column_right - name_x - CELL_PAD_X).max(0.0);
        let (next_layout, next_metrics) = styled_layout(
            canvas,
            ui_style,
            &entry.display_name,
            LayoutSpec {
                size: window.style.font_size,
                colour,
                weight: TextStyleWeight::Normal,
                // Gtk gives the label a whole-pixel allocation; the half pixel
                // keeps ellipsis fitting on the same glyph it chooses.
                wrap_width: Some(name_width + 0.5),
                ellipsize: true,
            },
        );
        let settled = (next_metrics.ink_x - label_ink_x).abs() < 1e-6;
        label_ink_x = next_metrics.ink_x;
        layout = Some(next_layout);
        metrics = Some(next_metrics);
        if settled {
            break;
        }
    }
    let metrics = metrics.expect("name metrics");
    let wanted_x = target_ink_left - metrics.ink_x;
    if (wanted_x - name_x).abs() > 1e-6 {
        name_x = wanted_x;
        name_width = (name_column_right - name_x - CELL_PAD_X).max(0.0);
    }
    (name_x, name_width, layout.expect("name layout"), metrics)
}

fn row_glow_colour(window: &BrowserWindow, selected: bool) -> Paint {
    if selected {
        let selection = window.style.selection;
        Paint::new(selection.r, selection.g, selection.b, 1.0)
    } else {
        HOVER_GLOW_COLOUR
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowHighlight {
    None,
    Selected,
    Hovered,
    DropHover,
}

impl RowHighlight {
    fn glow_colour(self, window: &BrowserWindow) -> Option<Paint> {
        match self {
            Self::Selected => Some(row_glow_colour(window, true)),
            Self::Hovered | Self::DropHover => Some(row_glow_colour(window, false)),
            Self::None => None,
        }
    }

    fn glow_opacity(self, window: &BrowserWindow) -> f64 {
        match self {
            Self::DropHover => window.drop_pulse_alpha().clamp(0.0, 1.0),
            Self::None | Self::Selected | Self::Hovered => 1.0,
        }
    }

    fn name_colour(self, window: &BrowserWindow) -> Paint {
        match self {
            Self::Selected => row_glow_colour(window, true),
            Self::None | Self::Hovered | Self::DropHover => window.style.ink,
        }
    }

    fn meta_colour(self, window: &BrowserWindow) -> Paint {
        match self {
            Self::Selected => row_glow_colour(window, true),
            Self::None | Self::Hovered | Self::DropHover => window.style.text,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_row_glow(
    canvas: &Canvas,
    row: Rect,
    name_box: Rect,
    name_metrics: &LayoutMetrics,
    name_glow: (&Layout, &LayoutMetrics),
    size_glow: Option<(Rect, &Layout, &LayoutMetrics)>,
    modified_glow: Option<(Rect, &Layout, &LayoutMetrics)>,
    colour: Paint,
) {
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(row.x, row.y, row.width.max(0.0), row.height.max(0.0));
    cr.clip();
    let (glow_layout, glow_metrics) = name_glow;
    let (x, y) = aligned_text_xy(name_box, name_metrics, 0.0, 0.5);
    draw_text_shadow(
        canvas,
        glow_layout,
        x,
        y,
        glow_metrics,
        colour,
        HOVER_GLOW_BLUR,
    );
    for (label, layout, metrics) in [size_glow, modified_glow].into_iter().flatten() {
        let (x, y) = aligned_text_xy(label, metrics, 1.0, 0.5);
        draw_text_shadow(canvas, layout, x, y, metrics, colour, HOVER_GLOW_BLUR);
    }
    let _ = cr.restore();
}

fn draw_row_content(
    canvas: &Canvas,
    window: &BrowserWindow,
    entry: &DirEntry,
    row: Rect,
    columns: &ColumnLayout,
    ui_style: &UiStyle,
    highlight: RowHighlight,
) {
    let content_y = row.y + CELL_PAD_Y;
    let content_height = ROW_HEIGHT - 2.0 * CELL_PAD_Y;
    let opacity = if entry.hidden { 0.5 } else { 1.0 };
    let name_colour = highlight.name_colour(window);
    let meta_colour = highlight.meta_colour(window);
    let icon_glyph = glyph_for(entry);
    let (icon_cell_width, icon_cell_height) = row_icon_cell_metrics(canvas, ui_style, window);
    let (icon_layout, _) = text_layout(
        canvas,
        ui_style,
        window.style.icon_size,
        window.style.icon,
        TextStyleWeight::Normal,
        icon_glyph,
    );
    let icon_ink = cached_icon_ink_bounds(window, icon_glyph, &icon_layout);
    let mut render_cache = window.render_cache.borrow_mut();
    let row_texts = render_cache.row_texts_mut(entry);
    let size_text = row_texts.size_text.as_str();
    let modified_text = row_texts.modified_text.as_str();
    let icon = row_icon_placement(row, icon_ink, icon_cell_width, icon_cell_height);
    let (name_x, name_width, name_layout, name_metrics) = row_name_layout(
        canvas,
        ui_style,
        window,
        entry,
        &icon,
        name_colour,
        columns.name_column.right(),
    );
    let name_draw_width = if name_width < natural_width(&name_metrics) {
        name_width
    } else {
        natural_width(&name_metrics)
    };
    let name_box = Rect::new(name_x, content_y, name_draw_width, content_height);
    let size_render = columns.size_column.and_then(|size_col| {
        if size_text.is_empty() {
            return None;
        }
        let (layout, metrics) = text_layout(
            canvas,
            ui_style,
            window.style.meta_size,
            meta_colour,
            TextStyleWeight::Normal,
            size_text,
        );
        let w = natural_width(&metrics);
        let cell_x = row.x + (size_col.x - columns.name_column.x);
        let label = right_aligned_meta_label(cell_x, size_col.width, content_y, content_height, w);
        Some((size_col, cell_x, label, layout, metrics))
    });
    let modified_render = columns.modified_column.and_then(|modified_col| {
        if modified_text.is_empty() {
            return None;
        }
        let (layout, metrics) = text_layout(
            canvas,
            ui_style,
            window.style.meta_size,
            meta_colour,
            TextStyleWeight::Normal,
            modified_text,
        );
        let w = natural_width(&metrics);
        let cell_x = row.x + (modified_col.x - columns.name_column.x);
        let label =
            right_aligned_meta_label(cell_x, modified_col.width, content_y, content_height, w);
        Some((modified_col, cell_x, label, layout, metrics))
    });
    if let Some(colour) = highlight.glow_colour(window) {
        let name_glow_owned = (name_colour != colour).then(|| {
            styled_layout(
                canvas,
                ui_style,
                &entry.display_name,
                LayoutSpec {
                    size: window.style.font_size,
                    colour,
                    weight: TextStyleWeight::Normal,
                    wrap_width: Some(name_width + 0.5),
                    ellipsize: true,
                },
            )
        });
        let size_glow_owned = (meta_colour != colour).then(|| {
            size_render.as_ref().map(|(_, _, _, _, _)| {
                text_layout(
                    canvas,
                    ui_style,
                    window.style.meta_size,
                    colour,
                    TextStyleWeight::Normal,
                    size_text,
                )
            })
        });
        let modified_glow_owned = (meta_colour != colour).then(|| {
            modified_render.as_ref().map(|(_, _, _, _, _)| {
                text_layout(
                    canvas,
                    ui_style,
                    window.style.meta_size,
                    colour,
                    TextStyleWeight::Normal,
                    modified_text,
                )
            })
        });
        let (name_glow_layout, name_glow_metrics) = match &name_glow_owned {
            Some((layout, metrics)) => (layout, metrics),
            None => (&name_layout, &name_metrics),
        };
        let size_glow = size_render.as_ref().map(|(_, _, label, layout, metrics)| {
            let (layout, metrics) = match &size_glow_owned {
                Some(Some((glow_layout, glow_metrics))) => (glow_layout, glow_metrics),
                _ => (layout, metrics),
            };
            (*label, layout, metrics)
        });
        let modified_glow = modified_render
            .as_ref()
            .map(|(_, _, label, layout, metrics)| {
                let (layout, metrics) = match &modified_glow_owned {
                    Some(Some((glow_layout, glow_metrics))) => (glow_layout, glow_metrics),
                    _ => (layout, metrics),
                };
                (*label, layout, metrics)
            });
        let draw_glow = |target: &Canvas| {
            draw_row_glow(
                target,
                row,
                name_box,
                &name_metrics,
                (name_glow_layout, name_glow_metrics),
                size_glow,
                modified_glow,
                colour,
            );
        };
        if opacity < 1.0 || highlight.glow_opacity(window) < 1.0 {
            let glow_opacity = opacity * highlight.glow_opacity(window);
            canvas.paint_group(glow_opacity, draw_glow);
        } else {
            draw_glow(canvas);
        }
    }
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(
        row.x,
        row.y,
        (columns.name_column.right() - row.x).max(0.0),
        row.height.max(0.0),
    );
    cr.clip();
    if opacity < 1.0 {
        canvas.paint_group(opacity, |group| {
            draw_layout_at(group, icon.x, icon.y, &icon_layout);
        });
    } else {
        draw_layout_at(canvas, icon.x, icon.y, &icon_layout);
    }
    if opacity < 1.0 {
        canvas.paint_group(opacity, |group| {
            draw_aligned(group, name_box, &name_layout, &name_metrics, 0.0, 0.5);
        });
    } else {
        draw_aligned(canvas, name_box, &name_layout, &name_metrics, 0.0, 0.5);
    }
    let _ = cr.restore();
    if let Some((size_col, cell_x, label, layout, metrics)) = &size_render {
        let cr = canvas.context();
        let _ = cr.save();
        cr.rectangle(*cell_x, row.y, size_col.width.max(0.0), row.height.max(0.0));
        cr.clip();
        draw_aligned(canvas, *label, layout, metrics, 1.0, 0.5);
        let _ = cr.restore();
    }
    if let Some((modified_col, cell_x, label, layout, metrics)) = &modified_render {
        let cr = canvas.context();
        let _ = cr.save();
        cr.rectangle(
            *cell_x,
            row.y,
            modified_col.width.max(0.0),
            row.height.max(0.0),
        );
        cr.clip();
        draw_aligned(canvas, *label, layout, metrics, 1.0, 0.5);
        let _ = cr.restore();
    }
}

fn draw_undershoot_top(canvas: &Canvas, list: Rect) {
    let top = list.y + COLUMN_HEADER_HEIGHT;
    let rect = Rect::new(list.x, top, list.width, 4.0);
    let cr = canvas.context();
    let _ = cr.save();
    let gradient = cairo::LinearGradient::new(0.0, top, 0.0, top + 4.0);
    gradient.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.1875);
    gradient.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.0);
    let _ = cr.set_source(&gradient);
    cr.rectangle(rect.x, rect.y, rect.width, rect.height);
    let _ = cr.fill();
    let _ = cr.restore();
    canvas.fill_rect(
        Rect::new(list.x, top, list.width, 1.0),
        Paint::new(0.0, 0.0, 0.0, 0.1875),
    );
}

fn preview_detail_label_width(
    ui_style: &UiStyle,
    note_size: f64,
    _details: &[crate::preview::DetailRow],
    available_width: f64,
) -> f64 {
    let advance = (text_width(ui_style, note_size, "000000", TextStyleWeight::Normal) / 6.0).ceil();
    let min_label = advance * 6.0;
    let natural_label = PREVIEW_DETAIL_LABELS
        .iter()
        .map(|label| text_width(ui_style, note_size, label, TextStyleWeight::Normal).ceil())
        .fold(0.0_f64, f64::max);
    let min_value = advance * PREVIEW_DETAIL_VALUE_MIN_CHARS;
    let available_for_label =
        (available_width - PANE_DETAILS_COLUMN_SPACING - min_value).max(min_label);
    natural_label.min(available_for_label)
}

fn draw_preview(
    canvas: &Canvas,
    window: &BrowserWindow,
    layout: &BrowserLayout,
    outer: Rect,
    preview_layout: &PreviewLayout,
    ui_style: &UiStyle,
) {
    if window.preview.mode == PreviewMode::Pane {
        if let Some(divider) = layout.divider_x {
            canvas.fill_rect(
                Rect::new(divider, outer.y, 1.0, outer.height),
                Paint::new(1.0, 1.0, 1.0, 0.15),
            );
        }
        canvas.fill_rect(
            Rect::new(outer.x, outer.y, 1.0, outer.height),
            window.style.hairline,
        );
    }
    let note_size = (window.style.font_size - 3.0).max(10.0);
    draw_preview_view(canvas, window, preview_layout, note_size, ui_style);
    if let (Some(details), Some(_content)) =
        (preview_layout.details, preview_layout.details_content)
    {
        let cr = canvas.context();
        let _ = cr.save();
        cr.rectangle(details.x, details.y, details.width, details.height);
        cr.clip();
        for (index, row) in window.preview.details.iter().enumerate() {
            let Some((label_rect, value_rect)) = preview_layout.details_row_geometry(index) else {
                break;
            };
            let (label_layout, label_metrics) = styled_layout(
                canvas,
                ui_style,
                &row.label,
                LayoutSpec {
                    size: note_size,
                    colour: window.style.ink.with_alpha(0.45),
                    weight: TextStyleWeight::Normal,
                    wrap_width: Some(label_rect.width),
                    ellipsize: true,
                },
            );
            draw_aligned(canvas, label_rect, &label_layout, &label_metrics, 0.0, 0.5);
            let (value_layout, value_metrics) = styled_layout(
                canvas,
                ui_style,
                &row.value,
                LayoutSpec {
                    size: note_size,
                    colour: window.style.ink.with_alpha(0.75),
                    weight: TextStyleWeight::Normal,
                    wrap_width: Some(value_rect.width),
                    ellipsize: true,
                },
            );
            draw_aligned(canvas, value_rect, &value_layout, &value_metrics, 0.0, 0.5);
        }
        let _ = cr.restore();
    }
    if preview_layout.details_scrollbar.is_some()
        && let Some(details) = preview_layout.details
    {
        let state = ScrollState {
            offset: preview_layout.details_scroll_offset,
            content: preview_layout.details_content_height,
            viewport: details.height,
        };
        let _ = Scrollbar::new(PREVIEW_DETAILS_SCROLLBAR_SPEC).paint(canvas, details, &state);
    }
    if let Some(button) = preview_layout.open_button {
        canvas.fill_rounded_rect_masked(button, CornerRadii::uniform(8.0), window.style.accent);
        let (button_layout, metrics) = text_layout(
            canvas,
            ui_style,
            ACTION_FONT_SIZE,
            PRIMARY_INK,
            TextStyleWeight::SemiBold,
            "open",
        );
        let label = Rect::new(button.x, button.y, button.width, button.height);
        draw_aligned(canvas, label, &button_layout, &metrics, 0.5, 0.5);
    }
}

fn placeholder_text(
    canvas: &Canvas,
    ui_style: &UiStyle,
    glyph: &str,
    note: &str,
    note_size: f64,
    window: &BrowserWindow,
    inks: (Rect, Rect),
) {
    let (glyph_ink, label_ink) = inks;
    let glyph_colour = window.style.ink.with_alpha(0.4);
    let note_colour = window.style.ink.with_alpha(0.5);
    let (glyph_layout, glyph_metrics) = text_layout(
        canvas,
        ui_style,
        window.style.icon_size * 2.0,
        glyph_colour,
        TextStyleWeight::Normal,
        glyph,
    );
    let (note_layout, note_metrics) = text_layout(
        canvas,
        ui_style,
        note_size,
        note_colour,
        TextStyleWeight::Normal,
        note,
    );
    let glyph_x = (glyph_ink.x - glyph_metrics.ink_x).round();
    let glyph_y = (glyph_ink.y - glyph_metrics.ink_y).round();
    draw_layout_at(canvas, glyph_x, glyph_y, &glyph_layout);
    let note_x = (label_ink.x - note_metrics.ink_x).round();
    let note_y = (label_ink.y - note_metrics.ink_y).round();
    draw_layout_at(canvas, note_x, note_y, &note_layout);
}

fn still_preview_dest(source_width: f64, source_height: f64, view: Rect) -> Rect {
    let fitted = fit_rect(source_width, source_height, view);
    if fitted.width <= 0.0 || fitted.height <= 0.0 {
        return fitted;
    }
    let width = fitted.width.round().max(1.0).min(view.width);
    let height = fitted.height.round().max(1.0).min(view.height);
    let x = (view.x + (view.width - width) / 2.0).round();
    let y = (view.y + (view.height - height) / 2.0).round();
    Rect::new(
        x.clamp(view.x, (view.right() - width).max(view.x)),
        y.clamp(view.y, (view.bottom() - height).max(view.y)),
        width,
        height,
    )
}

fn draw_preview_view(
    canvas: &Canvas,
    window: &BrowserWindow,
    preview_layout: &PreviewLayout,
    note_size: f64,
    ui_style: &UiStyle,
) {
    let view = preview_layout.view;
    match &window.preview.content {
        PreviewContent::Empty => {
            if let (Some(glyph_ink), Some(label_ink)) = (
                preview_layout.placeholder_glyph_ink,
                preview_layout.placeholder_label_ink,
            ) {
                placeholder_text(
                    canvas,
                    ui_style,
                    crate::preview::PREVIEW_GLYPH_FILE,
                    "nothing selected",
                    note_size,
                    window,
                    (glyph_ink, label_ink),
                );
            }
        }
        PreviewContent::Loading { .. } => {
            let Some(dots) = preview_layout.loading_dots else {
                return;
            };
            dots.paint(
                canvas,
                &ui_style.font_family,
                note_size,
                window.style.ink.with_alpha(0.45),
                window.style.ink,
            );
        }
        PreviewContent::Placeholder { .. } => {
            let (glyph, note) = preview_placeholder_content(&window.preview);
            if let (Some(glyph_ink), Some(label_ink)) = (
                preview_layout.placeholder_glyph_ink,
                preview_layout.placeholder_label_ink,
            ) {
                placeholder_text(
                    canvas,
                    ui_style,
                    glyph,
                    note,
                    note_size,
                    window,
                    (glyph_ink, label_ink),
                );
            }
        }
        PreviewContent::Still {
            surface,
            width,
            height,
        } => {
            if *width > 0 && *height > 0 {
                let dest = still_preview_dest(f64::from(*width), f64::from(*height), view);
                paint_image(canvas, surface.as_ref(), dest, 1.0);
            }
        }
        PreviewContent::Animated { player, .. } => {
            let frame = player.current();
            if frame.width > 0 && frame.height > 0 {
                let dest =
                    still_preview_dest(f64::from(frame.width), f64::from(frame.height), view);
                paint_animation_preview_frame(
                    canvas,
                    window,
                    player.identity(),
                    player.current_index(),
                    frame,
                    dest,
                );
            }
        }
    }
}

fn premultiplied_preview_surface(width: u32, height: u32, rgba: &[u8]) -> Option<ImageSurface> {
    if width == 0 || height == 0 {
        return None;
    }
    let stride = cairo::Format::ARgb32.stride_for_width(width).ok()?;
    let mut data = vec![0u8; stride as usize * height as usize];
    let pixel_count = (width as usize).saturating_mul(height as usize);
    let little = cfg!(target_endian = "little");
    for (dst, source) in data
        .chunks_exact_mut(4)
        .take(pixel_count)
        .zip(rgba.chunks_exact(4))
    {
        let alpha = source[3];
        if alpha == 0 {
            continue;
        }
        let (red, green, blue) = if alpha == 255 {
            (source[0], source[1], source[2])
        } else {
            let premultiply =
                |channel: u8| ((u32::from(channel) * u32::from(alpha) + 127) / 255) as u8;
            (
                premultiply(source[0]),
                premultiply(source[1]),
                premultiply(source[2]),
            )
        };
        if little {
            dst[0] = blue;
            dst[1] = green;
            dst[2] = red;
            dst[3] = alpha;
        } else {
            dst[0] = alpha;
            dst[1] = red;
            dst[2] = green;
            dst[3] = blue;
        }
    }
    ImageSurface::create_for_data(
        data,
        cairo::Format::ARgb32,
        width as i32,
        height as i32,
        stride,
    )
    .ok()
}

fn paint_animation_preview_frame(
    canvas: &Canvas,
    window: &BrowserWindow,
    owner: u64,
    index: usize,
    frame: &AnimationFrame,
    dest: Rect,
) {
    if try_paint_rgba_gpu(canvas, frame.width, frame.height, &frame.rgba, dest, 1.0) {
        return;
    }
    let surface = {
        let mut cache = window.render_cache.borrow_mut();
        let hit = cache.preview_frame.as_ref().is_some_and(|entry| {
            entry.owner == owner
                && entry.index == index
                && entry.width == frame.width
                && entry.height == frame.height
        });
        if !hit {
            let Some(surface) =
                premultiplied_preview_surface(frame.width, frame.height, &frame.rgba)
            else {
                return;
            };
            cache.preview_frame = Some(PreviewFrameCache {
                owner,
                index,
                width: frame.width,
                height: frame.height,
                surface: Rc::new(surface),
            });
        }
        cache
            .preview_frame
            .as_ref()
            .map(|entry| Rc::clone(&entry.surface))
    };
    if let Some(surface) = surface {
        paint_image(canvas, surface.as_ref(), dest, 1.0);
    }
}

fn draw_status(
    canvas: &Canvas,
    window: &BrowserWindow,
    layout: &BrowserLayout,
    ui_style: &UiStyle,
) {
    if window.status_rename.is_some() {
        draw_status_rename(canvas, window, layout, ui_style);
        return;
    }
    if let (Some(name_rect), Some(separator_rect), Some(counts_rect), Some(name)) = (
        layout.status_name,
        layout.status_separator,
        layout.status_counts,
        window.status_name_label(),
    ) {
        let bar = StatusBarLayout {
            rect: layout.status,
            name: Some(StatusSpan {
                rect: name_rect,
                text: name,
            }),
            separators: vec![separator_rect],
            details: vec![StatusSpan {
                rect: counts_rect,
                text: window.status_counts_text(),
            }],
        };
        draw_status_bar(
            canvas,
            &ui_style.font_family,
            &bar,
            window.style.muted,
            window.style.ink,
            StatusBarState {
                name_hovered: window.hover_status_name,
            },
        );
        return;
    }
    draw_status_fallback_line(
        canvas,
        &ui_style.font_family,
        layout.status,
        &window.status_text(),
        window.style.muted,
    );
}

/// Painted text entry area for the inline status-bar rename.
pub fn status_rename_area(layout: &BrowserLayout) -> Rect {
    Rect::new(
        layout.status.x + STATUS_PAD_SIDE,
        layout.status.y + STATUS_PAD_TOP,
        (layout.status.width - 2.0 * STATUS_PAD_SIDE).max(0.0),
        STATUS_CONTENT_HEIGHT,
    )
}

fn status_rename_text_geometry(
    canvas: &Canvas,
    window: &BrowserWindow,
    layout: &BrowserLayout,
    ui_style: &UiStyle,
) -> Option<(Rect, Layout, LayoutMetrics, f64)> {
    let rename = window.status_rename.as_ref()?;
    let area = status_rename_area(layout);
    let text = rename.input.text();
    let (entry_layout, metrics) = text_layout(
        canvas,
        ui_style,
        STATUS_FONT_SIZE,
        window.style.ink,
        TextStyleWeight::Normal,
        text,
    );
    let prefix: String = text.chars().take(rename.input.cursor()).collect();
    let (_, prefix_metrics) = text_layout(
        canvas,
        ui_style,
        STATUS_FONT_SIZE,
        window.style.ink,
        TextStyleWeight::Normal,
        &prefix,
    );
    let scroll = tinshell_ui::entry_scroll_offset(
        metrics.logical_width,
        area.width,
        prefix_metrics.logical_width,
    );
    Some((area, entry_layout, metrics, area.x - scroll))
}

/// Character boundary index under a pointer x in the inline rename field.
pub fn status_rename_index_at(
    window: &BrowserWindow,
    layout: &BrowserLayout,
    x: f64,
) -> Option<usize> {
    let rename = window.status_rename.as_ref()?;
    let ui_style = UiStyle::builtin();
    let area = status_rename_area(layout);
    let text_style = entry_text_style(&ui_style, STATUS_FONT_SIZE, window.style.ink);
    measure_canvas(|canvas| Some(rename.input.index_at_x(canvas, area, &text_style, x)))
}

/// Place the rename caret at a pointer x and anchor the drag there.
pub fn status_rename_press_at(
    window: &mut BrowserWindow,
    layout: &BrowserLayout,
    x: f64,
) -> Option<usize> {
    let rename = window.status_rename.as_mut()?;
    let ui_style = UiStyle::builtin();
    let area = status_rename_area(layout);
    let text_style = entry_text_style(&ui_style, STATUS_FONT_SIZE, window.style.ink);
    measure_canvas(|canvas| Some(rename.input.pointer_press_x(canvas, area, &text_style, x)))
}

/// Extend the active rename drag selection to a pointer x.
pub fn status_rename_drag_to(
    window: &mut BrowserWindow,
    layout: &BrowserLayout,
    x: f64,
    anchor: usize,
) -> Option<usize> {
    let rename = window.status_rename.as_mut()?;
    let ui_style = UiStyle::builtin();
    let area = status_rename_area(layout);
    let text_style = entry_text_style(&ui_style, STATUS_FONT_SIZE, window.style.ink);
    measure_canvas(|canvas| {
        let index = rename.input.index_at_x(canvas, area, &text_style, x);
        rename.input.set_selection(anchor, index);
        Some(index)
    })
}

/// Logical x coordinate of one character boundary in the rename field.
pub fn status_rename_caret_x(
    window: &BrowserWindow,
    layout: &BrowserLayout,
    index: usize,
) -> Option<f64> {
    let rename = window.status_rename.as_ref()?;
    let ui_style = UiStyle::builtin();
    let area = status_rename_area(layout);
    let text_style = entry_text_style(&ui_style, STATUS_FONT_SIZE, window.style.ink);
    measure_canvas(|canvas| Some(rename.input.char_x(canvas, area, &text_style, index)))
}

/// Painted text box of the header path editor.
pub fn path_edit_box_rect(layout: &BrowserLayout) -> Rect {
    Rect::new(
        layout.path_area.x + ENTRY_PAD_X,
        layout.path_area.y + ENTRY_PAD_Y,
        (layout.path_area.width - 2.0 * ENTRY_PAD_X).max(0.0),
        PATH_CONTENT_HEIGHT,
    )
}

/// Inner painted text rect of the header path editor. The rounded box keeps
/// equal top, bottom, left and right padding around this rect.
pub fn path_edit_text_rect(layout: &BrowserLayout) -> Rect {
    let outline = path_edit_box_rect(layout);
    Rect::new(
        outline.x + PATH_EDIT_PAD,
        outline.y + PATH_EDIT_PAD,
        (outline.width - 2.0 * PATH_EDIT_PAD).max(0.0),
        (outline.height - 2.0 * PATH_EDIT_PAD).max(0.0),
    )
}

/// Character boundary index under a pointer x in the header path editor.
pub fn path_edit_index_at(window: &BrowserWindow, layout: &BrowserLayout, x: f64) -> Option<usize> {
    if !window.path_bar.is_editing() {
        return None;
    }
    let ui_style = UiStyle::builtin();
    let text_style = entry_text_style(&ui_style, PATH_FONT_SIZE, window.style.ink);
    let inner = path_edit_text_rect(layout);
    measure_canvas(|canvas| {
        Some(
            window
                .path_bar
                .input()
                .index_at_x(canvas, inner, &text_style, x),
        )
    })
}

/// Place the path editor caret at a pointer x and anchor the drag there.
pub fn path_edit_press_at(
    window: &mut BrowserWindow,
    layout: &BrowserLayout,
    x: f64,
) -> Option<usize> {
    if !window.path_bar.is_editing() {
        return None;
    }
    let ui_style = UiStyle::builtin();
    let text_style = entry_text_style(&ui_style, PATH_FONT_SIZE, window.style.ink);
    let inner = path_edit_text_rect(layout);
    measure_canvas(|canvas| {
        Some(
            window
                .path_bar
                .input_mut()
                .pointer_press_x(canvas, inner, &text_style, x),
        )
    })
}

/// Extend the active path editor drag selection to a pointer x.
pub fn path_edit_drag_to(
    window: &mut BrowserWindow,
    layout: &BrowserLayout,
    x: f64,
    anchor: usize,
) -> Option<usize> {
    if !window.path_bar.is_editing() {
        return None;
    }
    let ui_style = UiStyle::builtin();
    let text_style = entry_text_style(&ui_style, PATH_FONT_SIZE, window.style.ink);
    let inner = path_edit_text_rect(layout);
    measure_canvas(|canvas| {
        let input = window.path_bar.input_mut();
        let index = input.index_at_x(canvas, inner, &text_style, x);
        input.set_selection(anchor, index);
        Some(index)
    })
}

/// Logical x coordinate of one character boundary in the header path editor.
pub fn path_edit_caret_x(
    window: &BrowserWindow,
    layout: &BrowserLayout,
    index: usize,
) -> Option<f64> {
    if !window.path_bar.is_editing() {
        return None;
    }
    let ui_style = UiStyle::builtin();
    let text_style = entry_text_style(&ui_style, PATH_FONT_SIZE, window.style.ink);
    let inner = path_edit_text_rect(layout);
    measure_canvas(|canvas| {
        Some(
            window
                .path_bar
                .input()
                .char_x(canvas, inner, &text_style, index),
        )
    })
}

fn draw_status_rename(
    canvas: &Canvas,
    window: &BrowserWindow,
    layout: &BrowserLayout,
    ui_style: &UiStyle,
) {
    let Some(rename) = &window.status_rename else {
        return;
    };
    let Some((area, entry_layout, metrics, text_x)) =
        status_rename_text_geometry(canvas, window, layout, ui_style)
    else {
        return;
    };
    let text = rename.input.text();
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(area.x, area.y, area.width, area.height);
    cr.clip();
    let y = area.y + ((area.height - metrics.logical_height.ceil()) * 0.5).floor();
    draw_layout_at(canvas, text_x, y, &entry_layout);
    if let Some((start, end)) = rename.input.selection()
        && end > start
    {
        let bytes: Vec<usize> = text
            .char_indices()
            .map(|(index, _)| index)
            .chain(std::iter::once(text.len()))
            .collect();
        let start_byte = bytes.get(start).copied().unwrap_or(0);
        let end_byte = bytes.get(end).copied().unwrap_or(text.len());
        let scale = f64::from(tinshell_ui::pango::SCALE);
        let start_pos = entry_layout.index_to_pos(start_byte as i32);
        let last_pos = entry_layout.index_to_pos((end_byte.saturating_sub(1)) as i32);
        let x0 = (f64::from(start_pos.x()) / scale).round();
        let x1 = (f64::from(last_pos.x() + last_pos.width()) / scale).round();
        let height = metrics.logical_height.floor();
        let selection_y = area.y + ((area.height - height) * 0.5).floor();
        canvas.fill_rect(
            Rect::new(text_x + x0, selection_y, (x1 - x0).max(0.0), height),
            Paint::new(53.0 / 255.0, 132.0 / 255.0, 228.0 / 255.0, 0.3),
        );
    } else {
        let byte_index = text
            .char_indices()
            .nth(rename.input.cursor())
            .map(|(byte_index, _)| byte_index)
            .unwrap_or(text.len());
        let pos = entry_layout.index_to_pos(byte_index as i32);
        let scale = f64::from(tinshell_ui::pango::SCALE);
        let caret = (text_x + f64::from(pos.x()) / scale).round();
        canvas.fill_rect(Rect::new(caret, area.y, 1.5, area.height), FILES_CARET_INK);
    }
    let _ = cr.restore();
}

fn draw_drag_ghost(canvas: &Canvas, ghost: &crate::browser::DragGhostVisual, ui_style: &UiStyle) {
    let box_rect = Rect::new(ghost.x + 10.0, ghost.y + 10.0, 42.0, 42.0);
    canvas.fill_rounded_rect(
        box_rect,
        CornerRadii::uniform(12.0),
        Paint::new(15.0 / 255.0, 18.0 / 255.0, 24.0 / 255.0, 0.88),
    );
    canvas.stroke_rounded_rect(
        box_rect_inset(box_rect),
        CornerRadii::uniform(11.5),
        Paint::new(1.0, 1.0, 1.0, 0.2),
        1.0,
    );
    let mut style = TextStyle::new(24.0, Paint::new(1.0, 1.0, 1.0, 1.0));
    style.family = ui_style.font_family.clone();
    draw_text_centered(
        canvas,
        box_rect.x + box_rect.width / 2.0,
        box_rect.y + box_rect.height / 2.0,
        ghost.emoji,
        &style,
    );
    if ghost.count > 1 {
        let mut badge = TextStyle::new(11.0, Paint::new(1.0, 1.0, 1.0, 1.0));
        badge.family = ui_style.font_family.clone();
        draw_text_centered(
            canvas,
            box_rect.right() - 7.0,
            box_rect.bottom() - 7.0,
            &ghost.count.to_string(),
            &badge,
        );
    }
}

fn box_rect_inset(rect: Rect) -> Rect {
    Rect::new(
        rect.x + 0.5,
        rect.y + 0.5,
        rect.width - 1.0,
        rect.height - 1.0,
    )
}

/// Render the drag icon surface with the same emoji and optional count badge.
pub fn render_drag_icon(emoji: &'static str, count: usize) -> Result<cairo::ImageSurface, UiError> {
    let ui_style = UiStyle::builtin();
    HeadlessSurface::render(RenderTarget::new(42.0, 42.0, 1.0), |canvas| {
        draw_drag_ghost(
            canvas,
            &crate::browser::DragGhostVisual {
                x: -10.0,
                y: -10.0,
                emoji,
                count,
            },
            &ui_style,
        );
    })
}

/// Render one browser frame into a Cairo surface.
pub fn render_browser_surface(
    window: &BrowserWindow,
    scale: f64,
) -> Result<cairo::ImageSurface, UiError> {
    render_browser_surface_with_corners(window, scale, false)
}

/// Render one browser frame with square corners when the window is the sole
/// tiled window in its workspace.
pub fn render_browser_surface_with_corners(
    window: &BrowserWindow,
    scale: f64,
    square_corners: bool,
) -> Result<cairo::ImageSurface, UiError> {
    HeadlessSurface::render(
        RenderTarget::new(window_width(window), window.height.max(360.0), scale),
        |canvas| draw_browser_with_corners(canvas, window, square_corners),
    )
}

/// Render one browser frame as PNG bytes.
pub fn render_browser_png(window: &BrowserWindow, scale: f64) -> Result<Vec<u8>, UiError> {
    HeadlessSurface::render_png(
        RenderTarget::new(window_width(window), window.height.max(360.0), scale),
        |canvas| draw_browser(canvas, window),
    )
}

#[cfg(test)]
fn render_rgba(window: &BrowserWindow, scale: f64) -> (i32, i32, usize, Vec<u8>) {
    let surface = HeadlessSurface::render(
        RenderTarget::new(window_width(window), window.height.max(360.0), scale),
        |canvas| draw_browser(canvas, window),
    )
    .unwrap();
    let width = surface.width();
    let height = surface.height();
    let stride = surface.stride() as usize;
    let mut bytes = Vec::new();
    surface
        .with_data(|data| bytes.extend_from_slice(&data[..stride * height as usize]))
        .unwrap();
    (width, height, stride, bytes)
}

/// Sample row set for deterministic render tests and previews.
pub fn sample_entries() -> Vec<DirEntry> {
    vec![
        DirEntry {
            name: "alpha".into(),
            display_name: "alpha".into(),
            path: "/tmp/demo/alpha".into(),
            kind: crate::fs::EntryKind::Directory,
            is_dir: true,
            is_symlink: false,
            is_executable: true,
            hidden: false,
            size: 4096,
            modified_ms: 1_735_689_600_000,
        },
        DirEntry {
            name: "notes.txt".into(),
            display_name: "notes.txt".into(),
            path: "/tmp/demo/notes.txt".into(),
            kind: crate::fs::EntryKind::File,
            is_dir: false,
            is_symlink: false,
            is_executable: false,
            hidden: false,
            size: 1536,
            modified_ms: 1_735_689_600_000,
        },
        DirEntry {
            name: "photo.png".into(),
            display_name: "photo.png".into(),
            path: "/tmp/demo/photo.png".into(),
            kind: crate::fs::EntryKind::File,
            is_dir: false,
            is_symlink: false,
            is_executable: false,
            hidden: false,
            size: 1024 * 1024,
            modified_ms: 1_735_689_600_000,
        },
        DirEntry {
            name: ".hidden".into(),
            display_name: ".hidden".into(),
            path: "/tmp/demo/.hidden".into(),
            kind: crate::fs::EntryKind::File,
            is_dir: false,
            is_symlink: false,
            is_executable: false,
            hidden: true,
            size: 12,
            modified_ms: 1_735_689_600_000,
        },
    ]
}

/// Build a deterministic window for render tests.
pub fn sample_window(show_hidden: bool, width: f64, height: f64) -> BrowserWindow {
    let options = crate::browser::BrowserOptions {
        width,
        height,
        style: FilesStyle::default(),
        home: "/tmp/tester".into(),
        data_home: "/tmp/tester/.local/share".into(),
        preview_settings: crate::preview::PreviewSettings::default(),
        policy: crate::fs::SortPolicy {
            dirs_first: true,
            show_size: true,
            show_modified: true,
        },
        show_hidden,
        trash: crate::browser::TrashConfig {
            use_trash: true,
            confirm: true,
        },
        reload_debounce_ms: 300,
    };
    let mut window = BrowserWindow::new(1, "/tmp/demo", options);
    window.items = sample_entries();
    window.free_space = Some(crate::fs::FreeSpace {
        free: 2 * 1024 * 1024 * 1024,
        total: 8 * 1024 * 1024 * 1024,
    });
    window.rerender();
    window
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::BrowserOptions;
    use crate::fs::SortPolicy;
    use crate::preview::{PreviewSession, PreviewSettings};

    fn wait_preview(window: &mut BrowserWindow) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            window.poll_preview();
            if !window.preview.is_loading() {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "preview load timed out"
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    fn still_preview_details() -> Vec<crate::preview::DetailRow> {
        vec![
            crate::preview::DetailRow {
                label: "dimensions".into(),
                value: "40 × 20".into(),
            },
            crate::preview::DetailRow {
                label: "size".into(),
                value: "4.0 KiB".into(),
            },
            crate::preview::DetailRow {
                label: "modified".into(),
                value: "2 Sep 2026 19:31".into(),
            },
            crate::preview::DetailRow {
                label: "type".into(),
                value: "image/png".into(),
            },
        ]
    }

    fn sample_options() -> BrowserOptions {
        BrowserOptions {
            width: 620.0,
            height: 390.0,
            style: FilesStyle::default(),
            home: "/tmp/tester".into(),
            data_home: "/tmp/tester/.local/share".into(),
            preview_settings: PreviewSettings::default(),
            policy: SortPolicy {
                dirs_first: true,
                show_size: true,
                show_modified: true,
            },
            show_hidden: false,
            trash: crate::browser::TrashConfig {
                use_trash: true,
                confirm: true,
            },
            reload_debounce_ms: 300,
        }
    }

    #[test]
    fn square_corners_fill_the_card_corner_pixels() {
        let window = sample_window(false, 620.0, 390.0);
        let rounded = render_browser_surface(&window, 1.0).unwrap();
        let square = render_browser_surface_with_corners(&window, 1.0, true).unwrap();
        let corner_alpha = |surface: &cairo::ImageSurface| {
            let stride = surface.stride() as usize;
            let mut alpha = 0;
            let _ = surface.with_data(|data| {
                alpha = data[3];
                let _ = stride;
            });
            alpha
        };
        assert!(corner_alpha(&square) >= 100, "square corner fills the card");
        assert!(
            corner_alpha(&rounded) < corner_alpha(&square),
            "rounded corner keeps the cut-out"
        );
        let center = |surface: &cairo::ImageSurface| {
            let stride = surface.stride() as usize;
            let mut pixel = [0u8; 4];
            let _ = surface.with_data(|data| {
                let offset = 195 * stride + 310 * 4;
                pixel.copy_from_slice(&data[offset..offset + 4]);
            });
            pixel
        };
        assert_eq!(center(&rounded), center(&square));
    }

    fn pixel(image: &(i32, i32, usize, Vec<u8>), x: i32, y: i32) -> (u8, u8, u8, u8) {
        let (_, _, stride, data) = image;
        let offset = y as usize * stride + x as usize * 4;
        (
            data[offset + 2],
            data[offset + 1],
            data[offset],
            data[offset + 3],
        )
    }

    #[test]
    fn header_and_status_match_shared_chrome_geometry() {
        let window = sample_window(false, 620.0, 390.0);
        let layout = compute_layout(&window);
        let slots = tinshell_ui::chrome::layout_header(620.0, 3, 5, 0.0);
        assert_eq!(layout.header, slots.bar.rect);
        assert_eq!(layout.header_content, slots.bar.content);
        assert_eq!(layout.path_area, slots.middle);
        assert_eq!(layout.controls.len(), 8);
        assert_eq!(layout.controls[0].rect, slots.leading[0]);
        assert_eq!(layout.controls[2].rect, slots.leading[2]);
        assert_eq!(layout.controls[3].rect, slots.trailing[0]);
        assert_eq!(layout.controls[7].rect, slots.trailing[4]);
        let name = layout.status_name.unwrap();
        let separator = layout.status_separator.unwrap();
        let counts = layout.status_counts.unwrap();
        assert_eq!(
            name.x,
            layout.status.x + tinshell_ui::chrome::STATUS_PAD_SIDE
        );
        assert_eq!(
            name.y,
            layout.status.y + tinshell_ui::chrome::STATUS_PAD_TOP
        );
        assert_eq!(name.height, tinshell_ui::chrome::STATUS_CONTENT_HEIGHT);
        assert_eq!(separator.x, name.right());
        assert_eq!(counts.x, separator.right());
    }

    #[test]
    fn browser_layout_has_header_controls_listing_and_status() {
        let window = sample_window(false, 620.0, 390.0);
        let layout = compute_layout(&window);
        assert_eq!(layout.surface, Rect::new(0.0, 0.0, 620.0, 390.0));
        assert_eq!(layout.header, Rect::new(0.0, 0.0, 620.0, HEADER_HEIGHT));
        assert_eq!(
            layout.control_rect(BrowserControl::Back),
            Some(Rect::new(6.0, 6.0, 32.0, 34.0))
        );
        assert_eq!(
            layout.control_rect(BrowserControl::Forward),
            Some(Rect::new(40.0, 6.0, 32.0, 34.0))
        );
        assert_eq!(
            layout.control_rect(BrowserControl::Up),
            Some(Rect::new(74.0, 6.0, 32.0, 34.0))
        );
        assert_eq!(
            layout.control_rect(BrowserControl::Reload),
            Some(Rect::new(582.0, 6.0, 32.0, 34.0))
        );
        assert_eq!(
            layout.control_rect(BrowserControl::Preview),
            Some(Rect::new(548.0, 6.0, 32.0, 34.0))
        );
        assert_eq!(
            layout.control_rect(BrowserControl::Hidden),
            Some(Rect::new(514.0, 6.0, 32.0, 34.0))
        );
        assert_eq!(
            layout.control_rect(BrowserControl::NewWindow),
            Some(Rect::new(480.0, 6.0, 32.0, 34.0))
        );
        assert_eq!(
            layout.control_rect(BrowserControl::NewFolder),
            Some(Rect::new(446.0, 6.0, 32.0, 34.0))
        );
        assert_eq!(layout.path_area.x, 108.0);
        assert_eq!(layout.path_area.width, 336.0);
        assert_eq!(layout.list, Some(Rect::new(0.0, 45.0, 612.0, 319.0)));
        assert_eq!(layout.status, Rect::new(0.0, 364.0, 620.0, 26.0));
        let columns = layout.columns.unwrap();
        assert_eq!(columns.modified_column.unwrap().width, 111.0);
        assert_eq!(columns.size_column.unwrap().width, 80.0);
        assert_eq!(columns.name_column.width, 612.0 - 80.0 - 111.0);
        assert_eq!(
            row_rect(layout.list.unwrap(), 0, 0.0),
            Rect::new(2.0, 75.0, 608.0, 46.0)
        );
        let hits = layout.hit_map(&window);
        assert!(hits.hit(point(20.0, 20.0)).is_some());
        assert!(!layout.segments.is_empty());
    }

    fn point(x: f64, y: f64) -> tinshell_draw::Point {
        tinshell_draw::Point::new(x, y)
    }

    #[test]
    fn browser_draws_card_fill_hairline_selection_and_status_tokens() {
        let mut window = sample_window(true, 620.0, 390.0);
        let plain = render_rgba(&window, 1.0);
        window.selection = Some(1);
        let image = render_rgba(&window, 1.0);
        assert_eq!((image.0, image.1), (620, 390));
        let (r, g, b, a) = pixel(&image, 300, 200);
        assert!((a as i32 - 128).abs() <= 1, "card alpha {a}");
        assert!(r <= 10 && g <= 12 && b <= 17);
        let hairline = pixel(&image, 300, 44);
        assert!(hairline.3 > 128);
        let layout = compute_layout(&window);
        let row = row_rect(layout.list.unwrap(), 1, window.scroll.offset);
        let mut changed = 0usize;
        for y in row.y as i32..row.bottom() as i32 {
            for x in row.x as i32..row.right() as i32 {
                if pixel(&plain, x, y) != pixel(&image, x, y) {
                    changed += 1;
                }
            }
        }
        assert!(changed > 20, "selected row paints glow pixels: {changed}");
        let status = pixel(&image, 12, 370);
        assert!(status.3 > 0);
    }

    fn window_with_code_entry(show_hidden: bool, width: f64, height: f64) -> BrowserWindow {
        let mut window = sample_window(show_hidden, width, height);
        let mut code = window
            .rows
            .iter()
            .find(|entry| !entry.is_dir && !entry.hidden)
            .expect("file row")
            .clone();
        code.name = "app.rs".into();
        code.display_name = "app.rs".into();
        code.path = "/tmp/demo/app.rs".into();
        window.items.push(code);
        window.rerender();
        window
    }

    fn test_row_indices(window: &BrowserWindow) -> [(&'static str, usize); 4] {
        let rows = &window.rows;
        let folder = rows
            .iter()
            .position(|entry| entry.is_dir)
            .expect("folder row");
        let file = rows
            .iter()
            .position(|entry| entry.name == "notes.txt")
            .expect("file row");
        let code = rows
            .iter()
            .position(|entry| entry.name == "app.rs")
            .expect("code row");
        let hidden = rows
            .iter()
            .position(|entry| entry.hidden)
            .expect("hidden file row");
        [
            ("folder", folder),
            ("file", file),
            ("code", code),
            ("hidden", hidden),
        ]
    }

    fn icon_layout_for(
        ui_style: &UiStyle,
        window: &BrowserWindow,
        entry: &DirEntry,
    ) -> (Layout, LayoutMetrics) {
        measure_canvas(|canvas| {
            text_layout(
                canvas,
                ui_style,
                window.style.icon_size,
                window.style.icon,
                TextStyleWeight::Normal,
                glyph_for(entry),
            )
        })
    }

    #[test]
    fn row_icon_cell_centers_glyphs_and_keeps_name_start_fixed() {
        let ui_style = UiStyle::builtin();
        let window = window_with_code_entry(true, 620.0, 390.0);
        let (cell_width, cell_height) =
            measure_canvas(|canvas| row_icon_cell_metrics(canvas, &ui_style, &window));
        let rows = window.rows.clone();
        for (label, index) in test_row_indices(&window) {
            let entry = &rows[index];
            let (icon_layout, _) = icon_layout_for(&ui_style, &window, entry);
            let ink = icon_ink_bounds(&icon_layout);
            for (state, selection, hover) in [
                ("normal", None, None),
                ("hover", None, Some(index)),
                ("selected", Some(index), None),
                ("selected-hover", Some(index), Some(index)),
            ] {
                for width in [620.0, 900.0] {
                    let mut state_window = window_with_code_entry(true, width, 390.0);
                    state_window.selection = selection;
                    state_window.hover_row = hover;
                    let layout = compute_layout(&state_window);
                    let list = layout.list.unwrap();
                    let columns = layout.columns.unwrap();
                    let row = row_rect(list, index, state_window.scroll.offset);
                    let placement = row_icon_placement(row, ink, cell_width, cell_height);
                    let state_entry = &state_window.rows[index];
                    let (name_x, name_width, _, name_metrics) = measure_canvas(|canvas| {
                        row_name_layout(
                            canvas,
                            &ui_style,
                            &state_window,
                            state_entry,
                            &placement,
                            state_window.style.ink,
                            columns.name_column.right(),
                        )
                    });
                    let ink_top = placement.y + ink.y;
                    let cell_center_x = placement.cell.x + placement.cell.width / 2.0;
                    let cell_center_y = placement.cell.y + placement.cell.height / 2.0;
                    let ink_center_x = placement.ink_left + ink.width / 2.0;
                    let ink_center_y = ink_top + ink.height / 2.0;
                    assert!(
                        (ink_center_x - cell_center_x).abs() < 1e-6,
                        "{label} {state} {width} icon ink horizontal centering"
                    );
                    assert!(
                        (ink_center_y - cell_center_y).abs() < 1e-6,
                        "{label} {state} {width} icon ink vertical centering"
                    );
                    assert_eq!(placement.cell.width, cell_width);
                    assert_eq!(placement.cell.height, cell_height);
                    assert_eq!(placement.cell.x, row.x + placement.visual_pad);
                    assert_eq!(placement.cell.y, row.y + placement.visual_pad);
                    assert!(
                        (placement.cell.bottom() - (row.bottom() - placement.visual_pad)).abs()
                            < 1e-6
                    );
                    assert!(
                        placement.visual_pad > CELL_PAD_Y + 2.0,
                        "{label} {state} {width} visual pad {}",
                        placement.visual_pad
                    );
                    let name_ink_left = name_x + name_metrics.ink_x;
                    let fixed_name_left = row.x + 2.0 * placement.visual_pad + placement.cell.width;
                    assert!(
                        (name_ink_left - fixed_name_left).abs() < 1e-6,
                        "{label} {state} {width} name start {name_ink_left} vs fixed {fixed_name_left}"
                    );
                    assert!((name_ink_left - placement.name_ink_left).abs() < 1e-6);
                    assert!(name_width >= 0.0);
                    assert!(
                        name_x + name_width + CELL_PAD_X <= columns.name_column.right() + 1e-6,
                        "{label} {state} {width} name width stays inside name column"
                    );
                }
            }
        }
    }

    fn rendered_row_ink_gaps(
        image: &(i32, i32, usize, Vec<u8>),
        row: Rect,
        scale: f64,
        split_x: f64,
        search_right: f64,
    ) -> (f64, f64, f64, f64, f64) {
        fn ink_pixel(r: u8, g: u8, b: u8) -> bool {
            (r > 150 && g > 150 && b > 150) || (b > 200 && b > r.saturating_add(50) && g > 140)
        }
        let (w, h, stride, data) = image;
        let y0 = (row.y * scale).floor() as i32;
        let y1 = (row.bottom() * scale).ceil() as i32;
        let mut icon_min_x = i32::MAX;
        let mut icon_max_x = i32::MIN;
        let mut icon_min_y = i32::MAX;
        let mut icon_max_y = i32::MIN;
        let icon_x0 = ((row.x + 1.0) * scale).floor() as i32;
        let icon_x1 = (split_x * scale).floor() as i32;
        for y in y0..y1.min(*h) {
            for x in icon_x0..icon_x1.min(*w) {
                let offset = y as usize * *stride + x as usize * 4;
                let (b, g, r) = (data[offset], data[offset + 1], data[offset + 2]);
                if ink_pixel(r, g, b) {
                    icon_min_x = icon_min_x.min(x);
                    icon_max_x = icon_max_x.max(x);
                    icon_min_y = icon_min_y.min(y);
                    icon_max_y = icon_max_y.max(y);
                }
            }
        }
        assert!(
            icon_min_x <= icon_max_x,
            "rendered icon ink pixels were not found"
        );
        let name_x0 = (split_x * scale).ceil() as i32;
        let name_x1 = (search_right * scale).floor() as i32;
        let mut name_min_x = i32::MAX;
        for y in y0..y1.min(*h) {
            for x in name_x0.max(0)..name_x1.min(*w) {
                let offset = y as usize * *stride + x as usize * 4;
                let (b, g, r) = (data[offset], data[offset + 1], data[offset + 2]);
                if ink_pixel(r, g, b) {
                    name_min_x = name_min_x.min(x);
                }
            }
        }
        assert!(
            name_min_x != i32::MAX,
            "rendered name ink pixels were not found"
        );
        (
            icon_min_x as f64 / scale - row.x,
            icon_min_y as f64 / scale - row.y,
            row.bottom() - (icon_max_y + 1) as f64 / scale,
            (icon_max_x + 1) as f64 / scale,
            name_min_x as f64 / scale,
        )
    }

    #[test]
    fn row_icon_painted_ink_gaps_are_square_for_file_and_folder_rows() {
        let ui_style = UiStyle::builtin();
        let template = window_with_code_entry(true, 620.0, 390.0);
        let (cell_width, cell_height) =
            measure_canvas(|canvas| row_icon_cell_metrics(canvas, &ui_style, &template));
        let rows = template.rows.clone();
        for (label, index) in test_row_indices(&template) {
            if label == "hidden" {
                continue;
            }
            let entry = &rows[index];
            let (icon_layout, _) = icon_layout_for(&ui_style, &template, entry);
            let ink = icon_ink_bounds(&icon_layout);
            for (state, selection, hover) in [
                ("normal", None, None),
                ("hover", None, Some(index)),
                ("selected", Some(index), None),
                ("selected-hover", Some(index), Some(index)),
            ] {
                let mut window = window_with_code_entry(true, 620.0, 390.0);
                window.selection = selection;
                window.hover_row = hover;
                let layout = compute_layout(&window);
                let list = layout.list.unwrap();
                let columns = layout.columns.unwrap();
                let row = row_rect(list, index, window.scroll.offset);
                let placement = row_icon_placement(row, ink, cell_width, cell_height);
                let split_x = placement.cell.right() + placement.visual_pad / 2.0;
                let search_right = columns.name_column.right();
                for scale in [1.0, 2.0] {
                    let image = render_rgba(&window, scale);
                    let (left, top, bottom, icon_right, name_left) =
                        rendered_row_ink_gaps(&image, row, scale, split_x, search_right);
                    let painted_center = (row.x + left + icon_right) / 2.0;
                    let expected_center = placement.cell.x + placement.cell.width / 2.0;
                    assert!(
                        (painted_center - expected_center).abs() <= 1.0,
                        "{label} {state} {scale}x icon center {painted_center} vs cell {expected_center}"
                    );
                    assert!(
                        (top - bottom).abs() <= 1.0,
                        "{label} {state} {scale}x top={top} bottom={bottom}"
                    );
                    assert!(
                        left >= placement.visual_pad - 0.01,
                        "{label} {state} {scale}x icon ink left {left} outside cell pad {}",
                        placement.visual_pad
                    );
                    assert!(
                        (name_left - placement.name_ink_left).abs() <= 1.0,
                        "{label} {state} {scale}x painted name {name_left} vs fixed {}",
                        placement.name_ink_left
                    );
                }
            }
        }
    }

    #[test]
    fn name_starts_at_same_x_across_row_icon_glyph_types() {
        let ui_style = UiStyle::builtin();
        let mut window = sample_window(false, 720.0, 480.0);
        let template = window
            .rows
            .iter()
            .find(|entry| !entry.is_dir && !entry.hidden)
            .expect("file row")
            .clone();
        for (name, size) in [
            ("tomato.gif", 1_900_000u64),
            ("test.html", 2_700),
            ("video.mp4", 824_000),
            ("bundle.zip", 4_096),
            ("main.rs", 5_120),
        ] {
            let mut entry = template.clone();
            entry.name = name.into();
            entry.display_name = name.into();
            entry.path = format!("/tmp/demo/{name}");
            entry.size = size;
            window.items.push(entry);
        }
        window.rerender();
        window.select(None);
        window.hover_row = None;
        let layout = compute_layout(&window);
        let list = layout.list.unwrap();
        let columns = layout.columns.unwrap();
        let (cell_width, cell_height) =
            measure_canvas(|canvas| row_icon_cell_metrics(canvas, &ui_style, &window));
        let image = render_rgba(&window, 1.0);
        let image_scaled = render_rgba(&window, 2.0);
        let mut glyphs = std::collections::HashSet::new();
        let mut layout_starts = Vec::new();
        let mut painted_starts = Vec::new();
        for index in 0..window.rows.len() {
            let entry = &window.rows[index];
            let row = row_rect(list, index, window.scroll.offset);
            if row.bottom() > list.bottom() + 0.01 {
                break;
            }
            glyphs.insert(glyph_for(entry));
            let (icon_layout, _) = icon_layout_for(&ui_style, &window, entry);
            let ink = icon_ink_bounds(&icon_layout);
            let placement = row_icon_placement(row, ink, cell_width, cell_height);
            let (name_x, _, _, name_metrics) = measure_canvas(|canvas| {
                row_name_layout(
                    canvas,
                    &ui_style,
                    &window,
                    entry,
                    &placement,
                    window.style.ink,
                    columns.name_column.right(),
                )
            });
            assert!(
                (name_x + name_metrics.ink_x - placement.name_ink_left).abs() < 1e-6,
                "{} layout name start",
                entry.name
            );
            layout_starts.push(placement.name_ink_left);
            for (scale, surface) in [(1.0, &image), (2.0, &image_scaled)] {
                let split_x = placement.cell.right() + placement.visual_pad / 2.0;
                let (w, h, stride, data) = surface;
                let y0 = (row.y * scale).floor() as i32;
                let y1 = (row.bottom() * scale).ceil() as i32;
                let x0 = (split_x * scale).ceil() as i32;
                let x1 = (columns.name_column.right() * scale).floor() as i32;
                let mut first_ink = i32::MAX;
                for y in y0..y1.min(*h) {
                    for x in x0..x1.min(*w) {
                        let offset = y as usize * *stride + x as usize * 4;
                        let (b, g, r) = (data[offset], data[offset + 1], data[offset + 2]);
                        if (r > 150 && g > 150 && b > 150)
                            || (b > 200 && b > r.saturating_add(50) && g > 140)
                        {
                            first_ink = first_ink.min(x);
                        }
                    }
                }
                assert!(
                    first_ink != i32::MAX,
                    "{} name ink painted at {scale}x",
                    entry.name
                );
                let painted = first_ink as f64 / scale;
                assert!(
                    (painted - placement.name_ink_left).abs() <= 1.0,
                    "{} painted name {painted} vs fixed {} at {scale}x",
                    entry.name,
                    placement.name_ink_left
                );
                if scale == 1.0 {
                    painted_starts.push(painted);
                }
            }
        }
        assert!(
            glyphs.len() >= 5,
            "fixture should span multiple icon glyphs: {glyphs:?}"
        );
        for start in &layout_starts {
            assert!(
                (start - layout_starts[0]).abs() < 1e-6,
                "layout name starts stayed equal: {layout_starts:?}"
            );
        }
        let min = painted_starts.iter().copied().fold(f64::INFINITY, f64::min);
        let max = painted_starts
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max);
        assert!(
            max - min <= 1.0,
            "painted name starts stayed equal: {painted_starts:?}"
        );
    }

    #[test]
    fn long_row_name_ellipsizes_inside_name_column_and_keeps_meta_columns() {
        let ui_style = UiStyle::builtin();
        let mut window = window_with_code_entry(true, 620.0, 390.0);
        let base_columns = compute_layout(&window).columns.unwrap();
        let index = test_row_indices(&window)[0].1;
        let long =
            "a-very-long-folder-name-that-must-truncate-with-ellipsis-inside-the-name-column";
        window.rows[index].display_name = long.into();
        let layout = compute_layout(&window);
        let columns = layout.columns.unwrap();
        assert_eq!(columns.name_column.width, base_columns.name_column.width);
        assert_eq!(
            columns.size_column.unwrap().x,
            base_columns.size_column.unwrap().x
        );
        assert_eq!(
            columns.modified_column.unwrap().x,
            base_columns.modified_column.unwrap().x
        );
        let list = layout.list.unwrap();
        let row = row_rect(list, index, window.scroll.offset);
        let entry = &window.rows[index];
        let (cell_width, cell_height) =
            measure_canvas(|canvas| row_icon_cell_metrics(canvas, &ui_style, &window));
        let (icon_layout, _) = icon_layout_for(&ui_style, &window, entry);
        let ink = icon_ink_bounds(&icon_layout);
        let placement = row_icon_placement(row, ink, cell_width, cell_height);
        let (name_x, name_width, _, name_metrics) = measure_canvas(|canvas| {
            row_name_layout(
                canvas,
                &ui_style,
                &window,
                entry,
                &placement,
                window.style.ink,
                columns.name_column.right(),
            )
        });
        let natural = text_width(
            &ui_style,
            window.style.font_size,
            long,
            TextStyleWeight::Normal,
        );
        assert!(
            name_width < natural,
            "long name shrinks available width name_width={name_width} natural={natural}"
        );
        assert!((name_x + name_metrics.ink_x - placement.name_ink_left).abs() < 1e-6);
        assert!(name_metrics.logical_width <= name_width + 1.0);
        assert!((name_x + name_width + CELL_PAD_X - columns.name_column.right()).abs() < 1e-6);
        let image = render_rgba(&window, 1.0);
        let split_x = placement.ink_right + placement.visual_pad / 2.0;
        let mut max_ink = i32::MIN;
        for y in row.y as i32..row.bottom() as i32 {
            for x in (split_x.ceil() as i32)..(columns.size_column.unwrap().x as i32) {
                let px = pixel(&image, x, y);
                if px.0 > 150 && px.1 > 150 && px.2 > 150 {
                    max_ink = max_ink.max(x);
                }
            }
        }
        assert!(
            max_ink as f64 <= columns.name_column.right() - CELL_PAD_X + 1.0,
            "ellipsized name stays inside name column max_ink={max_ink}"
        );
    }

    fn glow_delta_stats(
        plain: &(i32, i32, usize, Vec<u8>),
        lit: &(i32, i32, usize, Vec<u8>),
        rect: Rect,
    ) -> (usize, i64, i64, i64) {
        let mut changed = 0usize;
        let (mut red, mut green, mut blue) = (0i64, 0i64, 0i64);
        for y in rect.y.floor() as i32..rect.bottom().ceil() as i32 {
            for x in rect.x.floor() as i32..rect.right().ceil() as i32 {
                let before = pixel(plain, x, y);
                let after = pixel(lit, x, y);
                let dr = i64::from(after.0) - i64::from(before.0);
                let dg = i64::from(after.1) - i64::from(before.1);
                let db = i64::from(after.2) - i64::from(before.2);
                if dr.abs().max(dg.abs()).max(db.abs()) > 3 {
                    changed += 1;
                    red += dr;
                    green += dg;
                    blue += db;
                }
            }
        }
        (changed, red, green, blue)
    }

    #[test]
    fn focused_and_hovered_rows_glow_text_columns_without_rectangular_fill() {
        let mut plain = sample_window(false, 620.0, 390.0);
        plain.select(None);
        let plain_img = render_rgba(&plain, 1.0);
        let layout = compute_layout(&plain);
        let list = layout.list.unwrap();
        let columns = layout.columns.unwrap();
        let index = 1;
        let row = row_rect(list, index, plain.scroll.offset);
        let size_column = columns.size_column.unwrap();
        let modified_column = columns.modified_column.unwrap();
        let column_rects = [
            (
                "name",
                Rect::new(
                    columns.name_column.x,
                    row.y,
                    columns.name_column.width,
                    row.height,
                ),
            ),
            (
                "size",
                Rect::new(size_column.x, row.y, size_column.width, row.height),
            ),
            (
                "modified",
                Rect::new(modified_column.x, row.y, modified_column.width, row.height),
            ),
        ];
        let mut selected = sample_window(false, 620.0, 390.0);
        selected.select(Some(index));
        let selected_img = render_rgba(&selected, 1.0);
        let mut hovered = sample_window(false, 620.0, 390.0);
        hovered.selection = None;
        hovered.hover_row = Some(index);
        let hovered_img = render_rgba(&hovered, 1.0);

        for (label, rect) in column_rects {
            let (changed, red, green, blue) = glow_delta_stats(&plain_img, &selected_img, rect);
            assert!(
                changed > 20,
                "{label} focused row paints glow pixels: {changed}"
            );
            assert!(
                blue > green && green > red && blue > 0,
                "{label} focused glow is blue: r={red} g={green} b={blue}"
            );
            let (changed, red, green, blue) = glow_delta_stats(&plain_img, &hovered_img, rect);
            assert!(
                changed > 20,
                "{label} hovered row paints glow pixels: {changed}"
            );
            let spread = (red - green)
                .abs()
                .max((green - blue).abs())
                .max((red - blue).abs());
            let total = red.abs() + green.abs() + blue.abs();
            assert!(
                red > 0 && green > 0 && blue > 0 && spread * 4 <= total,
                "{label} hover glow is white: r={red} g={green} b={blue}"
            );
        }

        let mid_y = (row.y + row.height * 0.5) as i32;
        for (x, y) in [
            ((row.x + 1.0) as i32, mid_y),
            ((row.right() - 1.0) as i32, mid_y),
            ((row.x + 3.0) as i32, (row.y + 3.0) as i32),
            ((row.right() - 3.0) as i32, (row.bottom() - 3.0) as i32),
        ] {
            let before = pixel(&plain_img, x, y);
            for (state, image) in [("selected", &selected_img), ("hovered", &hovered_img)] {
                let after = pixel(image, x, y);
                let delta = (i64::from(after.0) - i64::from(before.0))
                    .abs()
                    .max((i64::from(after.1) - i64::from(before.1)).abs())
                    .max((i64::from(after.2) - i64::from(before.2)).abs());
                assert!(
                    delta < 3,
                    "{state} row paints no rectangular fill at ({x},{y}): {before:?} -> {after:?}"
                );
            }
        }

        let mut both = sample_window(false, 620.0, 390.0);
        both.select(Some(index));
        both.hover_row = Some(index);
        let both_img = render_rgba(&both, 1.0);
        assert_eq!(
            both_img.3, selected_img.3,
            "focused selection glow wins over hover glow on the same row"
        );
    }

    #[test]
    fn multi_selection_rows_glow_blue_and_hovered_row_glows_white() {
        let mut plain = sample_window(false, 620.0, 390.0);
        plain.select(None);
        let plain_img = render_rgba(&plain, 1.0);
        let layout = compute_layout(&plain);
        let list = layout.list.unwrap();
        let columns = layout.columns.unwrap();
        let mut multi = sample_window(false, 620.0, 390.0);
        multi.select(Some(1));
        multi.picked = multi.rows[0..2]
            .iter()
            .map(|entry| entry.path.clone())
            .collect();
        multi.hover_row = Some(2);
        let multi_img = render_rgba(&multi, 1.0);
        for index in [0usize, 1] {
            let row = row_rect(list, index, multi.scroll.offset);
            let rect = Rect::new(
                columns.name_column.x,
                row.y,
                columns.name_column.width,
                row.height,
            );
            let (changed, red, green, blue) = glow_delta_stats(&plain_img, &multi_img, rect);
            assert!(changed > 10, "selected row {index} glows: {changed}");
            assert!(
                blue > green && green > red && blue > 0,
                "selected row {index} glow is blue: r={red} g={green} b={blue}"
            );
        }
        let hover_row = row_rect(list, 2, multi.scroll.offset);
        let size = columns.size_column.unwrap();
        let rect = Rect::new(size.x, hover_row.y, size.width, hover_row.height);
        let (changed, red, green, blue) = glow_delta_stats(&plain_img, &multi_img, rect);
        assert!(changed > 10, "hovered row glows: {changed}");
        let spread = (red - green)
            .abs()
            .max((green - blue).abs())
            .max((red - blue).abs());
        let total = red.abs() + green.abs() + blue.abs();
        assert!(
            red > 0 && green > 0 && blue > 0 && spread * 4 <= total,
            "hovered non-selected row glow is white: r={red} g={green} b={blue}"
        );
    }

    #[test]
    fn focused_row_text_paints_selection_blue_and_hover_keeps_ink() {
        let mut plain = sample_window(false, 620.0, 390.0);
        plain.select(None);
        let layout = compute_layout(&plain);
        let list = layout.list.unwrap();
        let columns = layout.columns.unwrap();
        let index = 1;
        let row = row_rect(list, index, plain.scroll.offset);
        let size_column = columns.size_column.unwrap();
        let modified_column = columns.modified_column.unwrap();
        let column_rects = [
            (
                "name",
                Rect::new(
                    columns.name_column.x,
                    row.y,
                    columns.name_column.width,
                    row.height,
                ),
            ),
            (
                "size",
                Rect::new(size_column.x, row.y, size_column.width, row.height),
            ),
            (
                "modified",
                Rect::new(modified_column.x, row.y, modified_column.width, row.height),
            ),
        ];
        let selection = plain.style.selection;
        let expected = (
            (selection.r * 255.0).round() as i32,
            (selection.g * 255.0).round() as i32,
            (selection.b * 255.0).round() as i32,
        );
        assert_eq!(expected, (138, 181, 247));
        let blue_ink = |image: &(i32, i32, usize, Vec<u8>), rect: Rect| -> (usize, usize) {
            let mut bright = 0usize;
            let mut matching = 0usize;
            for y in rect.y.floor() as i32..rect.bottom().ceil() as i32 {
                for x in rect.x.floor() as i32..rect.right().ceil() as i32 {
                    let (r, g, b, a) = pixel(image, x, y);
                    if a == 255
                        && b >= 200
                        && g >= 140
                        && r >= 90
                        && i32::from(b) > i32::from(r) + 40
                    {
                        bright += 1;
                        if (i32::from(r) - expected.0).abs() <= 16
                            && (i32::from(g) - expected.1).abs() <= 16
                            && (i32::from(b) - expected.2).abs() <= 16
                        {
                            matching += 1;
                        }
                    }
                }
            }
            (bright, matching)
        };
        let mut selected = sample_window(false, 620.0, 390.0);
        selected.select(Some(index));
        let selected_img = render_rgba(&selected, 1.0);
        let mut hovered = sample_window(false, 620.0, 390.0);
        hovered.select(None);
        hovered.hover_row = Some(index);
        let hovered_img = render_rgba(&hovered, 1.0);
        for (label, rect) in column_rects {
            let (bright, matching) = blue_ink(&selected_img, rect);
            assert!(bright > 5, "{label} focused text paints blue ink: {bright}");
            assert!(
                matching > 0,
                "{label} focused text uses selection blue {expected:?}: {matching} matching pixels"
            );
            let (hover_bright, _) = blue_ink(&hovered_img, rect);
            assert_eq!(
                hover_bright, 0,
                "{label} hovered row keeps neutral ink under white glow"
            );
        }
    }

    #[test]
    fn browser_render_is_byte_identical_and_scales() {
        let window = sample_window(false, 620.0, 390.0);
        let first = render_browser_png(&window, 2.0).unwrap();
        let second = render_browser_png(&window, 2.0).unwrap();
        assert_eq!(first, second);
        assert!(first.starts_with(&[0x89, b'P', b'N', b'G']));
        let surface = render_rgba(&window, 1.0);
        assert_eq!((surface.0, surface.1), (620, 390));
        let scaled = render_rgba(&window, 2.0);
        assert_eq!((scaled.0, scaled.1), (1240, 780));
    }

    #[test]
    fn browser_empty_error_and_hidden_states_change_the_frame() {
        let mut window = sample_window(false, 620.0, 390.0);
        let mut blank = BrowserWindow::new(2, "/tmp/demo", sample_options());
        blank.set_error(Some("No such file or directory".into()));
        assert_eq!(blank.status_text(), "error: No such file or directory");
        assert_eq!(blank.empty_text(), "cannot read this folder");
        let hidden_window = sample_window(true, 620.0, 390.0);
        let rows = window.rows.len();
        assert_eq!(rows, 3);
        assert_eq!(hidden_window.rows.len(), 4);
        let plain_bytes = render_browser_png(&window, 1.0).unwrap();
        let hidden_bytes = render_browser_png(&hidden_window, 1.0).unwrap();
        assert_ne!(plain_bytes, hidden_bytes);
        let empty_bytes = render_browser_png(&blank, 1.0).unwrap();
        assert_ne!(plain_bytes, empty_bytes);
        window.items.clear();
        window.rerender();
        let cleared = render_browser_png(&window, 1.0).unwrap();
        assert_ne!(cleared, plain_bytes);
    }

    #[test]
    fn browser_preview_side_and_full_modes_change_layout() {
        let mut options = sample_options();
        options.preview_settings = PreviewSettings {
            enabled: true,
            mode: PreviewMode::Pane,
            width: 260,
        };
        let mut pane_window = BrowserWindow::new(3, "/tmp/demo", options);
        pane_window.items = sample_entries();
        pane_window.preview_session = PreviewSession { enabled: true };
        pane_window.rerender();
        let layout = compute_layout(&pane_window);
        assert_eq!(layout.preview.as_ref().unwrap().pane.width, 268.0);
        assert_eq!(layout.list.unwrap().width, 342.0);
        assert_eq!(layout.divider_x, Some(350.0));
        let pane_image = render_rgba(&pane_window, 1.0);
        assert_eq!((pane_image.0, pane_image.1), (620, 390));

        let mut full_options = sample_options();
        full_options.preview_settings = PreviewSettings {
            enabled: true,
            mode: PreviewMode::Full,
            width: 260,
        };
        let mut full_window = BrowserWindow::new(4, "/tmp/demo", full_options);
        full_window.items = sample_entries();
        full_window.preview_session = PreviewSession { enabled: true };
        full_window.rerender();
        assert!(full_window.is_full());
        let full_layout = compute_layout(&full_window);
        assert!(full_layout.list.is_none());
        assert_eq!(full_layout.preview.as_ref().unwrap().pane, full_layout.body);
        let full_image = render_rgba(&full_window, 1.0);
        assert_eq!((full_image.0, full_image.1), (620, 390));
    }

    #[test]
    fn decoded_still_preview_hides_open_row_and_fills_the_viewport() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-files-render-still-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let png = HeadlessSurface::render_png(RenderTarget::new(40.0, 20.0, 1.0), |canvas| {
            canvas.fill_rect(
                Rect::new(0.0, 0.0, 40.0, 20.0),
                Paint::new(0.8, 0.2, 0.2, 1.0),
            );
        })
        .unwrap();
        let image_path = dir.join("shot.png");
        std::fs::write(&image_path, &png).unwrap();
        let note_path = dir.join("note.txt");
        std::fs::write(&note_path, b"hello").unwrap();
        let mut options = sample_options();
        options.preview_settings = PreviewSettings {
            enabled: true,
            mode: PreviewMode::Pane,
            width: 260,
        };
        let mut window = BrowserWindow::new(7, "/tmp/demo", options);
        window.preview_session = PreviewSession { enabled: true };
        let make = |name: &str, path: &std::path::Path, is_dir: bool, size: u64| -> DirEntry {
            DirEntry {
                name: name.into(),
                display_name: name.into(),
                path: path.to_string_lossy().into_owned(),
                kind: if is_dir {
                    crate::fs::EntryKind::Directory
                } else {
                    crate::fs::EntryKind::File
                },
                is_dir,
                is_symlink: false,
                is_executable: false,
                hidden: false,
                size,
                modified_ms: 1_767_268_800_000,
            }
        };
        window.items = vec![make("shot.png", &image_path, false, png.len() as u64)];
        window.rerender();
        wait_preview(&mut window);
        assert!(matches!(
            window.preview.content,
            PreviewContent::Still { .. }
        ));
        let still_layout = compute_layout(&window);
        let still_preview = still_layout.preview.as_ref().unwrap();
        assert!(still_preview.open_button.is_none());
        assert!(!window.preview.openable);
        let still_view_height = still_preview.view.height;

        window.items = vec![make("note.txt", &note_path, false, 5)];
        window.rerender();
        wait_preview(&mut window);
        let plain_layout = compute_layout(&window);
        let plain_preview = plain_layout.preview.as_ref().unwrap();
        assert!(plain_preview.open_button.is_some());
        assert!(plain_preview.view.height < still_view_height);
        let image = render_rgba(&window, 1.0);
        assert_eq!((image.0, image.1), (620, 390));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn loading_listing_is_blank_and_focused_header_draws_no_border() {
        let mut window = sample_window(false, 620.0, 390.0);
        let base = render_rgba(&window, 1.0);
        window.header_state.focused = Some(WidgetId(BrowserControl::Reload.id()));
        let focused = render_rgba(&window, 1.0);
        assert_eq!(base.3, focused.3);

        window.items.clear();
        window.loading = false;
        window.rerender();
        let empty = render_rgba(&window, 1.0);
        window.loading = true;
        let loading = render_rgba(&window, 1.0);
        assert_ne!(empty.3, loading.3);
        let sample = pixel(&loading, 620 / 2, 45 + 319 / 2);
        let background = pixel(&loading, 620 / 2, 45);
        assert_eq!(sample, background);
    }

    #[test]
    fn narrow_preview_columns_keep_a_name_column_and_clip_to_the_list() {
        let mut options = sample_options();
        options.preview_settings = PreviewSettings {
            enabled: true,
            mode: PreviewMode::Pane,
            width: 409,
        };
        let mut narrow = BrowserWindow::new(5, "/tmp/demo", options);
        narrow.items = sample_entries();
        narrow.preview_session = PreviewSession { enabled: true };
        narrow.rerender();
        let layout = compute_layout(&narrow);
        let list = layout.list.unwrap();
        let columns = layout.columns.as_ref().unwrap();
        assert!(columns.name_column.width > 0.0);
        assert!(columns.name_header.width > 0.0);
        assert_eq!(
            list.width,
            columns.name_column.width
                + columns.size_column.unwrap().width
                + columns.modified_column.unwrap().width
        );
        assert_eq!(
            columns.size_column.unwrap().x,
            list.x + columns.name_column.width
        );
        assert_eq!(
            columns.modified_column.unwrap().x,
            list.x + columns.name_column.width + columns.size_column.unwrap().width
        );
        assert_eq!(columns.name_column.right(), columns.size_column.unwrap().x);
        assert_eq!(
            columns.size_column.unwrap().right(),
            columns.modified_column.unwrap().x
        );
        let narrow_image = render_rgba(&narrow, 1.0);
        assert_eq!((narrow_image.0, narrow_image.1), (620, 390));

        let mut min_options = sample_options();
        min_options.width = 520.0;
        min_options.height = 360.0;
        min_options.preview_settings = PreviewSettings {
            enabled: true,
            mode: PreviewMode::Pane,
            width: 260,
        };
        let mut minimum = BrowserWindow::new(6, "/tmp/demo", min_options);
        minimum.items = sample_entries();
        minimum.preview_session = PreviewSession { enabled: true };
        minimum.rerender();
        let min_layout = compute_layout(&minimum);
        assert_eq!(min_layout.surface, Rect::new(0.0, 0.0, 520.0, 360.0));
        assert!(min_layout.list.unwrap().width > 0.0);
        let min_columns = min_layout.columns.as_ref().unwrap();
        assert!(min_columns.name_column.width > 0.0);
        assert_eq!(
            min_columns.name_column.right(),
            min_columns.size_column.unwrap().x
        );
        let min_image = render_rgba(&minimum, 1.0);
        assert_eq!((min_image.0, min_image.1), (520, 360));
        let first = render_browser_png(&narrow, 2.0).unwrap();
        let second = render_browser_png(&narrow, 2.0).unwrap();
        assert_eq!(first, second);
    }

    #[test]
    fn breadcrumb_hover_state_and_tail_hit_region_follow_the_path_slot() {
        let mut window = sample_window(false, 620.0, 390.0);
        window.path = "/tmp/demo".into();
        window.path_bar.set_path("/tmp/demo");
        let layout = compute_layout(&window);
        let index = layout
            .segments
            .iter()
            .position(|segment| segment.target.as_ref() == "/tmp")
            .unwrap();
        let plain = render_browser_png(&window, 2.0).unwrap();
        window.hover_segment = Some(index);
        let hovered = render_browser_png(&window, 2.0).unwrap();
        assert_ne!(plain, hovered, "segment hover changes the painted frame");
        let segment = &layout.segments[index];
        assert!(segment.rect.x >= layout.path_area.x);
        assert!(segment.rect.right() <= layout.path_area.right());

        let tail = Rect::new(
            layout.path_area.right() - 2.0,
            layout.path_area.y,
            2.0,
            layout.path_area.height,
        );
        let hits = layout.hit_map(&window);
        assert_eq!(
            hits.hit(point(tail.x + tail.width / 2.0, tail.y + tail.height / 2.0)),
            Some(WidgetId(9))
        );
        let segment_hit = point(
            segment.rect.x + segment.rect.width / 2.0,
            segment.rect.y + segment.rect.height / 2.0,
        );
        assert_eq!(
            hits.hit(segment_hit),
            Some(WidgetId(PATH_SEGMENT_HIT_BASE + index as u64))
        );

        window.path = "/tmp/demo/a-very-long-folder-name-that-overflows-the-slot".into();
        window.path_bar.set_path(window.path.clone());
        let deep = compute_layout(&window);
        assert!(deep.segments[0].rect.x < deep.path_area.x);
        assert!((deep.segments.last().unwrap().rect.right() - deep.path_area.right()).abs() < 1e-6);
        assert!(deep.path_scroll.max_offset > 0.0);
        assert!(deep.path_scroll.left_indicator.is_some());
        assert!(deep.path_scroll.right_indicator.is_none());
        let deep_hits = deep.hit_map(&window);
        assert_ne!(
            deep_hits.hit(point(deep.path_area.right() - 2.0, deep.path_area.y + 4.0)),
            Some(WidgetId(9)),
            "an overflowing breadcrumb has no empty tail"
        );
    }

    #[test]
    fn browser_layout_segments_track_path_and_edit_mode_replaces_them() {
        let mut window = sample_window(false, 620.0, 390.0);
        window.path = "/tmp/demo".into();
        window.path_bar.set_path("/tmp/demo");
        let layout = compute_layout(&window);
        let labels: Vec<&str> = layout
            .segments
            .iter()
            .filter(|segment| !segment.target.is_empty())
            .map(|segment| segment.label.as_ref())
            .collect();
        assert_eq!(labels.len(), 3);
        assert!(labels.contains(&"tmp"));
        assert!(labels.contains(&"demo"));
        let last = layout
            .segments
            .iter()
            .rfind(|segment| segment.target.as_ref() == "/tmp/demo")
            .unwrap();
        assert!(last.current);
        window.path_bar.begin_edit();
        let edit_layout = compute_layout(&window);
        let hits = edit_layout.hit_map(&window);
        assert_eq!(
            hits.hit(point(edit_layout.path_area.x + 4.0, 20.0)),
            Some(WidgetId(9))
        );
    }
    #[test]
    fn live_96dpi_header_columns_and_preview_caps_match_live_metrics() {
        assert_eq!(HEADER_TITLE_FONT_SIZE, LIVE_INHERITED_FONT_SIZE * 0.9);
        let mut window = sample_window(false, 620.0, 390.0);
        window.items = vec![DirEntry {
            name: "00-photo.png".into(),
            display_name: "00-photo.png".into(),
            path: "/tmp/demo/00-photo.png".into(),
            kind: crate::fs::EntryKind::File,
            is_dir: false,
            is_symlink: false,
            is_executable: false,
            hidden: false,
            size: 10 * 1024,
            modified_ms: 0,
        }];
        window.rerender();
        let layout = compute_layout(&window);
        let columns = layout.columns.unwrap();
        assert_eq!(columns.size_column.unwrap().width, 88.0);
        assert_eq!(columns.modified_column.unwrap().width, 93.0);
        assert_eq!(columns.name_column.width, 612.0 - 88.0 - 93.0);

        let rows = vec![
            crate::preview::DetailRow {
                label: "dimensions".into(),
                value: "1600 × 1000".into(),
            },
            crate::preview::DetailRow {
                label: "modified".into(),
                value: "1 Jan 2026 00:00".into(),
            },
        ];
        let ui_style = UiStyle::builtin();
        let natural_label = PREVIEW_DETAIL_LABELS
            .iter()
            .map(|label| text_width(&ui_style, 13.0, label, TextStyleWeight::Normal).ceil())
            .fold(0.0_f64, f64::max);
        assert_eq!(
            preview_detail_label_width(&ui_style, 13.0, &rows, 500.0),
            natural_label
        );
        let narrow = preview_detail_label_width(&ui_style, 13.0, &rows, 120.0);
        assert!(narrow < natural_label);

        let mut options = sample_options();
        options.preview_settings = PreviewSettings {
            enabled: true,
            mode: PreviewMode::Pane,
            width: 260,
        };
        let mut folder = BrowserWindow::new(9, "/tmp/demo", options);
        folder.items = sample_entries();
        folder.rerender();
        folder.select(Some(0));
        wait_preview(&mut folder);
        let layout = compute_layout(&folder);
        let button = layout.preview.unwrap().open_button.unwrap();
        assert_eq!((button.width, button.height), (52.0, 30.0));
    }

    #[test]
    fn configured_width_clamps_long_status_and_preview_split_matches_live() {
        let mut options = sample_options();
        options.preview_settings = PreviewSettings {
            enabled: true,
            mode: PreviewMode::Pane,
            width: 409,
        };
        let mut window = BrowserWindow::new(8, "/tmp/demo", options);
        let mut items = vec![DirEntry {
            name: "00-photo-landscape-very-long-descriptive-filename-for-preview-testing.png".into(),
            display_name:
                "00-photo-landscape-very-long-descriptive-filename-for-preview-testing.png".into(),
            path: "/tmp/demo/00-photo-landscape-very-long-descriptive-filename-for-preview-testing.png"
                .into(),
            kind: crate::fs::EntryKind::File,
            is_dir: false,
            is_symlink: false,
            is_executable: false,
            hidden: false,
            size: 10 * 1024,
            modified_ms: 0,
        }];
        for index in 1..20 {
            items.push(DirEntry {
                name: format!("file-{index:02}.txt"),
                display_name: format!("file-{index:02}.txt"),
                path: format!("/tmp/demo/file-{index:02}.txt"),
                kind: crate::fs::EntryKind::File,
                is_dir: false,
                is_symlink: false,
                is_executable: false,
                hidden: false,
                size: 1,
                modified_ms: 0,
            });
        }
        window.items = items;
        window.free_space = Some(crate::fs::FreeSpace {
            free: 7_086_000_000,
            total: 8_589_934_592,
        });
        window.rerender();
        window.select(Some(0));
        let status = window.status_text();
        let (_, metrics) = measure_canvas(|canvas| {
            text_layout(
                canvas,
                &UiStyle::builtin(),
                STATUS_FONT_SIZE,
                Paint::new(1.0, 1.0, 1.0, 1.0),
                TextStyleWeight::Normal,
                &status,
            )
        });
        assert!(natural_width(&metrics) + 2.0 * STATUS_PAD_SIDE > 620.0);
        let width = window_width(&window);
        assert_eq!(width, 620.0);
        let layout = compute_layout(&window);
        assert_eq!(layout.surface.width, width);
        let png = render_browser_png(&window, 2.0).unwrap();
        let surface =
            cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(&png)).unwrap();
        assert_eq!(surface.width(), (width * 2.0).round() as i32);

        let base = 620.0;
        let list_min = 63.0 + 88.0 + 93.0;
        let seed = (base - 409.0 - PANED_HANDLE_STRIP).max(list_min + PANED_HANDLE_STRIP);
        let position = (seed * width / base).round();
        assert_eq!(layout.divider_x, Some(position - 1.0));
        assert_eq!(layout.list.unwrap().width, position - PANED_HANDLE_STRIP);
        assert_eq!(layout.preview.as_ref().unwrap().pane.x, position + 1.0);
        assert_eq!(
            layout.preview.as_ref().unwrap().pane.width,
            width - position - 1.0
        );

        let mut errored = sample_window(false, 620.0, 390.0);
        errored.set_error(Some(
            format!(
                "Error opening directory '/tmp/{}/missing-directory-does-not-exist': No such file or directory",
                "example-long-parent-folder/".repeat(3)
            ),
        ));
        assert_eq!(window_width(&errored), 620.0);
        let error_layout = compute_layout(&errored);
        assert_eq!(error_layout.surface.width, 620.0);
    }

    #[test]
    fn overflowing_path_bar_auto_scrolls_to_end_and_indicators_track_offset() {
        let path = "/tmp/tinshell-fixture/dev/tinshell-rs/crates/tinshell-annotate";
        let mut window = sample_window(false, 620.0, 390.0);
        window.path = path.into();
        window.path_bar.set_path(path);
        let auto = compute_layout(&window);
        let scroll = auto.path_scroll;
        assert!(scroll.max_offset > 0.0);
        assert_eq!(scroll.offset, scroll.max_offset);
        assert!(scroll.left_indicator.is_some());
        assert!(scroll.right_indicator.is_none());
        let left_indicator = scroll.left_indicator.unwrap();
        assert_eq!(left_indicator.width, PATH_INDICATOR_WIDTH);
        assert_eq!(left_indicator.height, PATH_INDICATOR_HEIGHT);
        assert!(left_indicator.height < auto.path_area.height - 4.0);
        let top_gap = left_indicator.y - auto.path_area.y;
        let bottom_gap = auto.path_area.bottom() - left_indicator.bottom();
        assert!(top_gap > 0.0);
        assert!(
            (top_gap - bottom_gap).abs() < 1e-6,
            "pipe is vertically centered"
        );
        let auto_thumb = scroll
            .horizontal_scrollbar
            .expect("overflow scrollbar visible");
        assert_eq!(auto_thumb.height, SCROLLBAR_THIN_WIDTH);
        assert!(auto_thumb.y >= auto.path_area.y && auto_thumb.bottom() <= auto.path_area.bottom());
        assert!((auto_thumb.right() - (auto.path_area.right() - 4.0)).abs() <= 0.01);
        let auto_hits = auto.hit_map(&window);
        let indicator = scroll.left_indicator.unwrap();
        assert!(
            auto_hits
                .regions()
                .iter()
                .all(|region| region.rect != indicator),
            "cut-off pipe has no hit region"
        );
        let indicator_point = point(
            indicator.x + indicator.width / 2.0,
            indicator.y + indicator.height / 2.0,
        );
        assert_eq!(
            auto_hits.cursor_at(indicator_point),
            CursorRole::Default,
            "cut-off pipe keeps default cursor"
        );
        let last = auto.segments.last().unwrap();
        assert!(last.current);
        assert!((last.rect.right() - auto.path_area.right()).abs() < 1e-6);
        assert!(auto.segments[0].rect.x < auto.path_area.x);
        let hits = auto.hit_map(&window);
        let mut checked_visible = 0;
        for (index, segment) in auto.segments.iter().enumerate() {
            let x = segment.rect.x + segment.rect.width / 2.0;
            if x > auto.path_area.x + PATH_INDICATOR_WIDTH
                && x < auto.path_area.right() - PATH_INDICATOR_WIDTH
            {
                assert_eq!(
                    hits.hit(point(x, auto.path_area.y + auto.path_area.height / 2.0)),
                    Some(WidgetId(PATH_SEGMENT_HIT_BASE + index as u64))
                );
                checked_visible += 1;
            }
        }
        assert!(checked_visible > 0, "auto right end keeps visible segments");

        window.path_scroll = Some(0.0);
        let left = compute_layout(&window);
        assert_eq!(left.path_scroll.offset, 0.0);
        assert_eq!(left.segments[0].rect.x, left.path_area.x);
        assert!(left.segments.last().unwrap().rect.right() > left.path_area.right());
        assert!(left.path_scroll.left_indicator.is_none());
        assert!(left.path_scroll.right_indicator.is_some());
        let left_thumb = left
            .path_scroll
            .horizontal_scrollbar
            .expect("scrollbar visible at left edge");
        assert!((left_thumb.x - (left.path_area.x + 4.0)).abs() <= 0.01);
        assert!((left_thumb.width - auto_thumb.width).abs() <= 0.01);
        assert!(left_thumb.width < left.path_area.width);

        window.path_scroll = Some(left.path_scroll.max_offset / 2.0);
        let middle = compute_layout(&window);
        assert!(middle.path_scroll.offset > 0.0);
        assert!(middle.path_scroll.offset < middle.path_scroll.max_offset);
        assert!(middle.path_scroll.left_indicator.is_some());
        assert!(middle.path_scroll.right_indicator.is_some());
        let middle_thumb = middle
            .path_scroll
            .horizontal_scrollbar
            .expect("scrollbar visible mid-path");
        assert!(middle_thumb.x > left_thumb.x && middle_thumb.x < auto_thumb.x);
        assert!((middle_thumb.width - left_thumb.width).abs() <= 0.01);

        window.path_scroll = Some(1_000_000.0);
        assert_eq!(
            compute_layout(&window).path_scroll.offset,
            scroll.max_offset
        );
        window.path_scroll = Some(-50.0);
        assert_eq!(compute_layout(&window).path_scroll.offset, 0.0);

        window.path_scroll = Some(scroll.max_offset / 2.0);
        window.width = 520.0;
        let narrowed = compute_layout(&window);
        assert!(narrowed.path_scroll.max_offset > scroll.max_offset);
        assert!(narrowed.path_scroll.offset < narrowed.path_scroll.max_offset);
        assert!(narrowed.path_scroll.left_indicator.is_some());
        assert!(narrowed.path_scroll.right_indicator.is_some());
        let narrow_thumb = narrowed
            .path_scroll
            .horizontal_scrollbar
            .expect("resized scrollbar visible");
        assert!(narrow_thumb.width < auto_thumb.width);
        assert!(narrow_thumb.height == SCROLLBAR_THIN_WIDTH);

        window.path_scroll = None;
        window.width = 1200.0;
        let fitted = compute_layout(&window);
        assert_eq!(fitted.path_scroll.max_offset, 0.0);
        assert_eq!(fitted.path_scroll.offset, 0.0);
        assert!(fitted.path_scroll.left_indicator.is_none());
        assert!(fitted.path_scroll.right_indicator.is_none());
        assert_eq!(fitted.path_scroll.horizontal_scrollbar, None);
    }

    #[test]
    fn deep_path_scroll_reuses_cached_segments_and_draws_only_visible_strip() {
        let mut window = sample_window(false, 620.0, 390.0);
        let mut path = String::new();
        for index in 0..240 {
            path.push_str(&format!("/segment-{index:03}"));
        }
        window.path = path.clone();
        window.path_bar.set_path(path);
        let initial = compute_layout(&window);
        assert!(initial.path_scroll.max_offset > 1_000.0);
        let builds = window.render_cache.borrow().path_segment_builds;
        assert_eq!(builds, 1, "deep path widths build once");
        let meta_builds = window.render_cache.borrow().meta_builds;
        let max = initial.path_scroll.max_offset;
        let mut previous_first_x = f64::INFINITY;
        let mut moved = false;
        for step in 0..320 {
            let offset = max * step as f64 / 319.0;
            window.path_scroll = Some(offset);
            let layout = compute_layout(&window);
            assert_eq!(
                window.render_cache.borrow().path_segment_builds,
                builds,
                "scroll step {step} reuses cached segment width/bounds"
            );
            let first_x = layout.segments[0].rect.x;
            if step > 0 {
                assert!(
                    first_x < previous_first_x,
                    "offset translates cached geometry"
                );
                moved = true;
            }
            previous_first_x = first_x;
        }
        assert!(moved);
        assert_eq!(window.render_cache.borrow().meta_builds, meta_builds);

        window.path_scroll = Some(max / 2.0);
        window.render_cache.borrow_mut().path_drawn_segments = 0;
        let image = render_rgba(&window, 1.0);
        assert_eq!(image.0, 620);
        let drawn = window.render_cache.borrow().path_drawn_segments;
        assert!(
            drawn > 0 && drawn <= 16,
            "deep scroll draws only visible segments: {drawn}"
        );
    }

    #[test]
    fn overflowing_path_bar_paints_thin_scrollbar_at_rest_and_inert_pipes() {
        let mut window = sample_window(false, 620.0, 390.0);
        window.path = "/tmp/a-very-long-folder-name-that-overflows-the-header-path-slot".into();
        window.path_bar.set_path(window.path.clone());
        window.path_scroll = Some(0.0);
        let layout = compute_layout(&window);
        assert_eq!(layout.segments[0].rect.x, layout.path_area.x);
        assert!(layout.segments.last().unwrap().rect.right() > layout.path_area.right());
        let thumb = layout
            .path_scroll
            .horizontal_scrollbar
            .expect("overflow paints horizontal scrollbar at rest");
        assert_eq!(thumb.height, SCROLLBAR_THIN_WIDTH);
        assert!(thumb.y >= layout.path_area.y && thumb.bottom() <= layout.path_area.bottom());
        let image = render_rgba(&window, 1.0);
        let thumb_x = (thumb.x + thumb.width / 2.0).floor() as i32;
        let thumb_y = (thumb.y + thumb.height / 2.0).floor() as i32;
        let background_x = (thumb.x - 4.0).floor() as i32;
        let foreground = pixel(&image, thumb_x, thumb_y);
        let background = pixel(&image, background_x, thumb_y);
        assert_ne!(
            foreground, background,
            "thin horizontal thumb is painted at the bottom of the path strip"
        );
        let right_indicator = layout.path_scroll.right_indicator.unwrap();
        assert_eq!(right_indicator.height, PATH_INDICATOR_HEIGHT);
        let top_gap = right_indicator.y - layout.path_area.y;
        let bottom_gap = layout.path_area.bottom() - right_indicator.bottom();
        assert!(top_gap > 0.0);
        assert!(
            (top_gap - bottom_gap).abs() < 1e-6,
            "pipe is vertically centered"
        );
        let indicator_center = point(
            right_indicator.x + right_indicator.width / 2.0,
            right_indicator.y + right_indicator.height / 2.0,
        );
        let hits = layout.hit_map(&window);
        assert!(
            hits.regions()
                .iter()
                .all(|region| region.rect != right_indicator),
            "inert pipe indicator has no hit region"
        );
        assert_eq!(hits.cursor_at(indicator_center), CursorRole::Default);
        let pipe_pixel_x = (right_indicator.x + right_indicator.width / 2.0).floor() as i32;
        let pipe_y = (layout.path_area.y + layout.path_area.height / 2.0).floor() as i32;
        let plain = render_rgba(&sample_window(false, 620.0, 390.0), 1.0);
        assert_ne!(
            pixel(&image, pipe_pixel_x, pipe_y),
            pixel(&plain, pipe_pixel_x, pipe_y),
            "inert vertical pipe paints at the clipped edge"
        );
        let background_x = (right_indicator.x - 3.0).floor() as i32;
        assert_ne!(
            pixel(&image, pipe_pixel_x, pipe_y),
            pixel(&image, background_x, pipe_y),
            "pipe ink sits inside the shorter indicator band"
        );
        for outside_y in [
            right_indicator.y.floor() as i32 - 2,
            right_indicator.bottom().ceil() as i32 + 2,
        ] {
            assert_eq!(
                pixel(&image, pipe_pixel_x, outside_y),
                pixel(&image, background_x, outside_y),
                "pipe stops short of the path strip edge"
            );
        }
    }

    #[test]
    fn column_header_and_status_filename_hover_paint_glow() {
        let window = sample_window(false, 620.0, 390.0);
        let plain = render_browser_png(&window, 2.0).unwrap();
        let mut header = sample_window(false, 620.0, 390.0);
        header.hover_column = Some(SortKey::Name);
        assert_ne!(render_browser_png(&header, 2.0).unwrap(), plain);
        let mut status = sample_window(false, 620.0, 390.0);
        status.hover_status_name = true;
        assert_ne!(render_browser_png(&status, 2.0).unwrap(), plain);
    }

    #[test]
    fn status_name_and_counts_keep_separator_spacing_across_widths() {
        let ui_style = UiStyle::builtin();
        let long_name = "00-photo-landscape-very-long-descriptive-filename.png";
        for (name, is_dir, width) in [
            ("aur", true, 520.0),
            ("aur", true, 1000.0),
            (long_name, false, 520.0),
            (long_name, false, 1000.0),
        ] {
            let mut window = sample_window(false, width, 390.0);
            let mut items = vec![DirEntry {
                name: name.into(),
                display_name: name.into(),
                path: format!("/tmp/demo/{name}"),
                kind: if is_dir {
                    crate::fs::EntryKind::Directory
                } else {
                    crate::fs::EntryKind::File
                },
                is_dir,
                is_symlink: false,
                is_executable: false,
                hidden: false,
                size: 10 * 1024,
                modified_ms: 0,
            }];
            for index in 1..20 {
                items.push(DirEntry {
                    name: format!("file-{index:02}.txt"),
                    display_name: format!("file-{index:02}.txt"),
                    path: format!("/tmp/demo/file-{index:02}.txt"),
                    kind: crate::fs::EntryKind::File,
                    is_dir: false,
                    is_symlink: false,
                    is_executable: false,
                    hidden: false,
                    size: 1,
                    modified_ms: 0,
                });
            }
            window.items = items;
            window.rerender();
            window.select(Some(0));

            let label = window.status_name_label().unwrap();
            assert_eq!(label, format!("{name}{}", if is_dir { "/" } else { "" }));
            let counts = window.status_counts_text();
            assert!(counts.starts_with("20 items"));
            assert_eq!(
                window.status_text(),
                format!("{label}{STATUS_SEPARATOR}{counts}")
            );

            let layout = compute_layout(&window);
            let name_rect = layout.status_name.unwrap();
            let separator_rect = layout.status_separator.unwrap();
            let counts_rect = layout.status_counts.unwrap();
            assert_eq!(name_rect.x, layout.status.x + STATUS_PAD_SIDE);
            assert_eq!(name_rect.y, layout.status.y + STATUS_PAD_TOP);
            assert_eq!(name_rect.height, STATUS_CONTENT_HEIGHT);
            assert_eq!(separator_rect.x, name_rect.right());
            assert_eq!(counts_rect.x, separator_rect.right());
            assert!(counts_rect.x > name_rect.right());

            let (name_metrics, separator_metrics, counts_metrics) = measure_canvas(|canvas| {
                let measure = |text: &str| {
                    text_layout(
                        canvas,
                        &ui_style,
                        STATUS_FONT_SIZE,
                        Paint::new(1.0, 1.0, 1.0, 1.0),
                        TextStyleWeight::Normal,
                        text,
                    )
                    .1
                };
                (measure(&label), measure(STATUS_SEPARATOR), measure(&counts))
            });
            assert_eq!(name_rect.width, natural_width(&name_metrics));
            assert_eq!(separator_rect.width, natural_width(&separator_metrics));
            assert_eq!(counts_rect.width, natural_width(&counts_metrics));
            assert_eq!(separator_rect.width, counts_rect.x - name_rect.right());

            let name_ink = Rect::new(
                name_rect.x + name_metrics.ink_x,
                name_rect.y,
                name_metrics.ink_width,
                name_metrics.ink_height,
            );
            let separator_ink = Rect::new(
                separator_rect.x + separator_metrics.ink_x,
                separator_rect.y,
                separator_metrics.ink_width,
                separator_metrics.ink_height,
            );
            let counts_ink = Rect::new(
                counts_rect.x + counts_metrics.ink_x,
                counts_rect.y,
                counts_metrics.ink_width,
                counts_metrics.ink_height,
            );
            assert!(separator_metrics.ink_width > 0.0);
            assert!(name_ink.right() < separator_ink.x);
            assert!(separator_ink.right() < counts_ink.x);
            assert!(name_ink.right() < counts_ink.x);

            let hits = layout.hit_map(&window);
            let mid_y = name_rect.y + name_rect.height * 0.5;
            assert_eq!(
                hits.hit(point(name_rect.x + 0.5, mid_y)),
                Some(WidgetId(12))
            );
            assert_eq!(
                hits.hit(point(name_rect.right() - 0.5, mid_y)),
                Some(WidgetId(12))
            );
            assert_eq!(
                hits.hit(point(name_rect.x - 1.0, mid_y)),
                Some(WidgetId(11))
            );
            assert_eq!(
                hits.hit(point(name_rect.right() + 1.0, mid_y)),
                Some(WidgetId(11))
            );
            assert_eq!(
                hits.hit(point(name_rect.x + 0.5, name_rect.y - 1.0)),
                Some(WidgetId(11))
            );
            assert_eq!(
                hits.hit(point(name_rect.x + 0.5, name_rect.bottom() + 1.0)),
                Some(WidgetId(11))
            );
        }
    }

    #[test]
    fn preview_detail_values_share_exact_x_with_single_digit_modified_day() {
        let modified = crate::fs::format_modified_with_offset(1_788_377_460_000, 0).unwrap();
        assert_eq!(modified, "2 Sep 2026 19:31");
        let rows = vec![
            crate::preview::DetailRow {
                label: "dimensions".into(),
                value: "2560 x 1440".into(),
            },
            crate::preview::DetailRow {
                label: "size".into(),
                value: "4.0 KiB".into(),
            },
            crate::preview::DetailRow {
                label: "modified".into(),
                value: modified,
            },
            crate::preview::DetailRow {
                label: "type".into(),
                value: "inode/directory".into(),
            },
            crate::preview::DetailRow {
                label: "note".into(),
                value: "first frame".into(),
            },
            crate::preview::DetailRow {
                label: "kind".into(),
                value: "value".into(),
            },
        ];
        for row in &rows {
            assert!(
                !row.value.starts_with(char::is_whitespace),
                "detail value must not begin with padding: {:?}",
                row.value
            );
        }
        let mut window = sample_window(false, 620.0, 390.0);
        window.preview_session = PreviewSession { enabled: true };
        window.rerender();
        window.preview.details = rows.clone();
        window.preview.openable = true;

        let ui_style = UiStyle::builtin();
        let note_size = (window.style.font_size - 3.0).max(10.0);
        let layout = compute_layout(&window);
        let preview_layout = layout.preview.unwrap();
        let content = preview_layout.details_content.unwrap();
        let row_height = preview_layout.details_row_height;
        let expected_label =
            preview_detail_label_width(&ui_style, note_size, &rows, content.width).ceil();
        assert_eq!(preview_layout.details_label_width, expected_label);
        let expected_value_x = (content.x + expected_label + PANE_DETAILS_COLUMN_SPACING).round();
        assert_eq!(preview_layout.details_value_x, expected_value_x);
        assert_eq!(preview_layout.details_value_x.fract(), 0.0);

        let mut previous_y = None;
        for (index, row) in rows.iter().enumerate() {
            let (label_rect, value_rect) = preview_layout.details_row_geometry(index).unwrap();
            assert_eq!(value_rect.x, preview_layout.details_value_x);
            assert_eq!(value_rect.x, expected_value_x);
            assert_eq!(value_rect.x.fract(), 0.0);
            assert_eq!(label_rect.x, content.x);
            assert_eq!(label_rect.width, preview_layout.details_label_width);
            assert_eq!(
                value_rect.x - label_rect.right(),
                PANE_DETAILS_COLUMN_SPACING
            );
            assert!(
                text_width(&ui_style, note_size, &row.label, TextStyleWeight::Normal,).ceil()
                    <= label_rect.width
            );
            assert_eq!(label_rect.y, value_rect.y);
            assert_eq!(label_rect.height, row_height);
            assert_eq!(value_rect.height, row_height);
            if let Some(previous) = previous_y {
                assert_eq!(
                    label_rect.y - previous,
                    row_height + PANE_DETAILS_ROW_SPACING
                );
            }
            previous_y = Some(label_rect.y);
        }
    }

    #[test]
    fn preview_detail_columns_stay_fixed_across_value_lengths_and_fit_labels() {
        let mut window = sample_window(false, 620.0, 390.0);
        window.preview_session = PreviewSession { enabled: true };
        window.rerender();
        let short_rows = vec![
            crate::preview::DetailRow {
                label: "name".into(),
                value: "a".into(),
            },
            crate::preview::DetailRow {
                label: "dimensions".into(),
                value: "1 × 1".into(),
            },
            crate::preview::DetailRow {
                label: "size".into(),
                value: "1 B".into(),
            },
            crate::preview::DetailRow {
                label: "modified".into(),
                value: "1 Jan 2026 00:00".into(),
            },
            crate::preview::DetailRow {
                label: "type".into(),
                value: "image/png".into(),
            },
        ];
        let long_rows = vec![
            crate::preview::DetailRow {
                label: "name".into(),
                value: "a-very-long-file-name-that-wraps-or-ellipsizes-in-the-value-column.png"
                    .into(),
            },
            crate::preview::DetailRow {
                label: "dimensions".into(),
                value: "12345 × 67890".into(),
            },
            crate::preview::DetailRow {
                label: "size".into(),
                value: "1023.9 GiB".into(),
            },
            crate::preview::DetailRow {
                label: "modified".into(),
                value: "31 Dec 2026 23:59".into(),
            },
            crate::preview::DetailRow {
                label: "type".into(),
                value: "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
                    .into(),
            },
        ];
        window.preview.details = short_rows;
        window.preview.openable = false;
        let short = compute_layout(&window).preview.unwrap();
        window.preview.details = long_rows;
        let long = compute_layout(&window).preview.unwrap();
        assert_eq!(short.details_label_width, long.details_label_width);
        assert_eq!(short.details_value_x, long.details_value_x);
        assert_eq!(
            short.details_row_geometry(0).unwrap().0.x,
            long.details_row_geometry(0).unwrap().0.x
        );
        assert_eq!(
            short.details_row_geometry(0).unwrap().1.x,
            long.details_row_geometry(0).unwrap().1.x
        );
        let ui_style = UiStyle::builtin();
        let note_size = (window.style.font_size - 3.0).max(10.0);
        for label in ["name", "dimensions", "modified"] {
            assert!(
                text_width(&ui_style, note_size, label, TextStyleWeight::Normal).ceil()
                    <= short.details_label_width,
                "fixed label column fits {label} without ellipsis"
            );
        }
    }

    #[test]
    fn loading_placeholder_is_dots_only_centered_on_image_view() {
        for (window_width, window_height, mode, image_width, image_height, rows) in [
            (620.0, 390.0, PreviewMode::Pane, 40, 20, 4usize),
            (520.0, 600.0, PreviewMode::Pane, 20, 40, 4usize),
            (900.0, 360.0, PreviewMode::Full, 120, 30, 4usize),
            (620.0, 700.0, PreviewMode::Full, 30, 120, 12usize),
        ] {
            let mut window = sample_window(false, window_width, window_height);
            window.preview.enabled = true;
            window.preview.mode = mode;
            window.preview.width = 260.0;
            window.preview.current = window.selected().cloned();
            let mut details = still_preview_details();
            while details.len() < rows {
                let index = details.len();
                details.push(crate::preview::DetailRow {
                    label: format!("label-{index}"),
                    value: format!("value-{index}"),
                });
            }
            details.truncate(rows);
            window.preview.details = details;
            window.preview.details_scroll.offset = 40.0;
            window.preview.openable = false;
            window.preview.content = PreviewContent::Loading { frame: 2 };
            let loading_layout = compute_layout(&window);
            let preview_layout = loading_layout.preview.as_ref().unwrap();
            assert!(preview_layout.placeholder_glyph_ink.is_none());
            let label = preview_layout.placeholder_label_ink.unwrap();
            let view = preview_layout.view;
            assert!(label.width > 0.0 && label.height > 0.0);
            assert!(
                (label.x + label.width / 2.0 - (view.x + view.width / 2.0)).abs() <= 0.51,
                "loading dots horizontally centered on image view"
            );
            assert!(
                (label.y + label.height / 2.0 - (view.y + view.height / 2.0)).abs() <= 0.51,
                "loading dots vertically centered on image view"
            );
            let loading = preview_layout.loading_dots.unwrap();
            let dots = loading.rects;
            assert_eq!(loading.glow_dot, 2);
            let min_x = dots.iter().map(|rect| rect.x).fold(f64::INFINITY, f64::min);
            let max_x = dots
                .iter()
                .map(|rect| rect.right())
                .fold(f64::NEG_INFINITY, f64::max);
            let min_y = dots.iter().map(|rect| rect.y).fold(f64::INFINITY, f64::min);
            let max_y = dots
                .iter()
                .map(|rect| rect.bottom())
                .fold(f64::NEG_INFINITY, f64::max);
            assert!(
                ((min_x + max_x) / 2.0 - (view.x + view.width / 2.0)).abs() <= 1.01,
                "three-dot bounds horizontally centered on image view"
            );
            assert!(
                ((min_y + max_y) / 2.0 - (view.y + view.height / 2.0)).abs() <= 1.01,
                "three-dot bounds vertically centered on image view"
            );
            let surface =
                cairo::ImageSurface::create(cairo::Format::ARgb32, image_width, image_height)
                    .unwrap();
            window.preview.content = PreviewContent::Still {
                surface: std::rc::Rc::new(surface),
                width: image_width as u32,
                height: image_height as u32,
            };
            let still_layout = compute_layout(&window);
            let still_preview = still_layout.preview.unwrap();
            assert_eq!(still_preview.view, view);
            assert_eq!(
                still_preview.details_content_height,
                window.preview.details.len() as f64 * still_preview.details_row_height
                    + (window.preview.details.len() as f64 - 1.0) * PANE_DETAILS_ROW_SPACING
            );
            let fitted = still_preview_dest(
                f64::from(image_width),
                f64::from(image_height),
                still_preview.view,
            );
            assert!(
                (label.x + label.width / 2.0 - (fitted.x + fitted.width / 2.0)).abs() <= 1.01,
                "placeholder center equals final image destination center horizontally"
            );
            assert!(
                (label.y + label.height / 2.0 - (fitted.y + fitted.height / 2.0)).abs() <= 1.01,
                "placeholder center equals final image destination center vertically"
            );
        }
    }

    fn dot_pixel_score(image: &(i32, i32, usize, Vec<u8>), rect: Rect) -> u32 {
        let mut best = 0u32;
        for y in rect.y.floor() as i32..=rect.bottom().ceil() as i32 {
            for x in rect.x.floor() as i32..=rect.right().ceil() as i32 {
                let px = pixel(image, x, y);
                let score = u32::from(px.0) + u32::from(px.1) + u32::from(px.2) + u32::from(px.3);
                best = best.max(score);
            }
        }
        best
    }

    #[test]
    fn loading_placeholder_shows_three_dots_with_ping_pong_glow() {
        let mut window = sample_window(false, 620.0, 390.0);
        window.preview.enabled = true;
        window.preview.mode = PreviewMode::Pane;
        window.preview.width = 260.0;
        window.preview.current = window.selected().cloned();
        window.preview.details = still_preview_details();
        window.preview.openable = false;
        let mut first_dots: Option<[Rect; 3]> = None;
        let expected_glow = [0usize, 1, 2, 1, 0, 1];
        for (step, expected_dot) in expected_glow.into_iter().enumerate() {
            window.preview.content = PreviewContent::Loading { frame: step as u8 };
            let layout = compute_layout(&window);
            let preview = layout.preview.as_ref().unwrap();
            let loading = preview.loading_dots.expect("three loading dots");
            let dots = loading.rects;
            assert_eq!(
                loading.glow_dot, expected_dot,
                "glow ping-pongs left-middle-right-middle-left-middle"
            );
            match first_dots {
                None => first_dots = Some(dots),
                Some(first) => assert_eq!(dots, first, "dots stay fixed at every phase"),
            }
            let view = preview.view;
            let image = render_rgba(&window, 1.0);
            let background = pixel(
                &image,
                (view.x + 2.0).floor() as i32,
                (view.y + 2.0).floor() as i32,
            );
            let background_score = u32::from(background.0)
                + u32::from(background.1)
                + u32::from(background.2)
                + u32::from(background.3);
            let scores: Vec<u32> = dots
                .iter()
                .map(|rect| dot_pixel_score(&image, *rect))
                .collect();
            for (index, score) in scores.iter().enumerate() {
                assert!(
                    *score > background_score + 30,
                    "dot {index} stays visible at phase {step}: {score} vs {background_score}"
                );
            }
            let brightest = scores
                .iter()
                .enumerate()
                .max_by_key(|(_, score)| **score)
                .map(|(index, _)| index)
                .unwrap();
            assert_eq!(
                brightest, expected_dot,
                "phase {step} glows the expected dot: scores={scores:?}"
            );
            assert!(
                scores[expected_dot] > scores[(expected_dot + 1) % 3] + 20,
                "active dot is clearly brighter at phase {step}: {scores:?}"
            );
        }
    }

    #[test]
    fn deferred_still_load_reserves_details_for_identical_view_center() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-files-deferred-center-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let png = HeadlessSurface::render_png(RenderTarget::new(40.0, 20.0, 1.0), |canvas| {
            canvas.fill_rect(
                Rect::new(0.0, 0.0, 40.0, 20.0),
                Paint::new(0.8, 0.2, 0.2, 1.0),
            );
        })
        .unwrap();
        let image_path = dir.join("shot.png");
        std::fs::write(&image_path, &png).unwrap();
        let mut options = sample_options();
        options.preview_settings = PreviewSettings {
            enabled: true,
            mode: PreviewMode::Pane,
            width: 260,
        };
        let mut window = BrowserWindow::new(14, dir.to_string_lossy(), options);
        window.preview_session = PreviewSession { enabled: true };
        window.items = vec![DirEntry {
            name: "shot.png".into(),
            display_name: "shot.png".into(),
            path: image_path.to_string_lossy().into_owned(),
            kind: crate::fs::EntryKind::File,
            is_dir: false,
            is_symlink: false,
            is_executable: false,
            hidden: false,
            size: png.len() as u64,
            modified_ms: 1_767_268_800_000,
        }];
        window.rerender();
        assert!(matches!(
            window.preview.content,
            PreviewContent::Loading { .. }
        ));
        assert!(
            window
                .preview
                .details
                .iter()
                .any(|row| row.label == "dimensions" && row.value == "40 × 20")
        );
        let loading_layout = compute_layout(&window);
        let loading_preview = loading_layout.preview.as_ref().unwrap();
        let label = loading_preview.placeholder_label_ink.unwrap();
        let loading_view = loading_preview.view;
        wait_preview(&mut window);
        assert!(matches!(
            window.preview.content,
            PreviewContent::Still { .. }
        ));
        let still_layout = compute_layout(&window);
        let still_preview = still_layout.preview.as_ref().unwrap();
        assert_eq!(still_preview.view, loading_view);
        let dest = still_preview_dest(40.0, 20.0, still_preview.view);
        assert!((label.x + label.width / 2.0 - (dest.x + dest.width / 2.0)).abs() <= 1.01);
        assert!((label.y + label.height / 2.0 - (dest.y + dest.height / 2.0)).abs() <= 1.01);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn still_preview_image_destination_is_centered_in_view() {
        for (window_width, window_height, mode, image_width, image_height) in [
            (620.0, 390.0, PreviewMode::Pane, 40, 20),
            (520.0, 600.0, PreviewMode::Pane, 20, 40),
            (900.0, 360.0, PreviewMode::Full, 120, 30),
            (620.0, 700.0, PreviewMode::Full, 30, 120),
        ] {
            let mut window = sample_window(false, window_width, window_height);
            window.preview.enabled = true;
            window.preview.mode = mode;
            window.preview.width = 260.0;
            window.preview.current = window.selected().cloned();
            window.preview.details = still_preview_details();
            window.preview.openable = false;
            let surface =
                cairo::ImageSurface::create(cairo::Format::ARgb32, image_width, image_height)
                    .unwrap();
            window.preview.content = PreviewContent::Still {
                surface: std::rc::Rc::new(surface),
                width: image_width as u32,
                height: image_height as u32,
            };
            let layout = compute_layout(&window);
            let preview_layout = layout.preview.unwrap();
            let view = preview_layout.view;
            let dest = still_preview_dest(f64::from(image_width), f64::from(image_height), view);
            assert!(dest.x >= view.x && dest.right() <= view.right() + 0.001);
            assert!(dest.y >= view.y && dest.bottom() <= view.bottom() + 0.001);
            assert!(
                (dest.x + dest.width / 2.0 - (view.x + view.width / 2.0)).abs() <= 0.51,
                "image horizontally centered for {window_width}x{window_height} {mode:?}"
            );
            assert!(
                (dest.y + dest.height / 2.0 - (view.y + view.height / 2.0)).abs() <= 0.51,
                "image vertically centered for {window_width}x{window_height} {mode:?}"
            );
        }
    }

    #[test]
    fn drop_target_pulse_schedules_frames_and_clears_to_idle() {
        let mut window = sample_window(false, 620.0, 390.0);
        window.select(None);
        let hub = crate::listing::ListingHub::new();
        assert!(window.set_drop_hover(Some(DropHoverTarget::Row(1)), 1_000));
        assert_eq!(window.drop_target, Some(DropHoverTarget::Row(1)));
        assert_eq!(window.drop_pulse_deadline_ms(), Some(1_016));
        assert_eq!(window.drop_pulse_phase(), 0.0);
        assert!((window.drop_pulse_alpha() - 1.0).abs() < 1e-6);
        window.tick(1_048, &hub);
        assert_eq!(window.drop_pulse_deadline_ms(), Some(1_064));
        assert!((window.drop_pulse_phase() - 48.0 / 1280.0).abs() < 1e-6);
        assert!((0.45..1.0).contains(&window.drop_pulse_alpha()));
        window.tick(1_640, &hub);
        assert!((window.drop_pulse_phase() - 0.5).abs() < 1e-6);
        assert!((window.drop_pulse_alpha() - 0.45).abs() < 1e-6);
        window.clear_drop_hover();
        assert_eq!(window.drop_target, None);
        assert_eq!(window.drop_pulse_deadline_ms(), None);
        window.tick(1_400, &hub);
        assert_eq!(window.drop_pulse_deadline_ms(), None);
    }

    #[test]
    fn drop_target_glow_paints_valid_targets_and_clears() {
        let mut window = sample_window(false, 620.0, 390.0);
        window.select(None);
        let layout = compute_layout(&window);
        let list = layout.list.unwrap();
        let row = row_rect(list, 1, window.scroll.offset);
        let plain = render_rgba(&window, 1.0);
        window.set_drop_hover(Some(DropHoverTarget::Row(1)), 1_000);
        let row_lit = render_rgba(&window, 1.0);
        let mut row_changed = 0usize;
        for y in row.y as i32..row.bottom() as i32 {
            for x in row.x as i32..row.right() as i32 {
                if pixel(&plain, x, y) != pixel(&row_lit, x, y) {
                    row_changed += 1;
                }
            }
        }
        assert!(row_changed > 20, "drop row target glows: {row_changed}");
        window.tick(1_320, &crate::listing::ListingHub::new());
        let row_dim = render_rgba(&window, 1.0);
        assert_ne!(row_lit.3, row_dim.3, "pulse phase changes rendered glow");
        window.clear_drop_hover();
        let cleared = render_rgba(&window, 1.0);
        assert_eq!(
            plain.3, cleared.3,
            "clearing the drop target restores the frame"
        );

        let segment_index = layout
            .segments
            .iter()
            .position(|segment| !segment.target.is_empty())
            .expect("path segment");
        let segment_plain = render_rgba(&window, 1.0);
        window.set_drop_hover(
            Some(DropHoverTarget::BreadcrumbSegment(segment_index)),
            1_000,
        );
        let segment_lit = render_rgba(&window, 1.0);
        assert_ne!(segment_plain.3, segment_lit.3, "breadcrumb segment glows");
        window.clear_drop_hover();

        let background_plain = render_rgba(&window, 1.0);
        window.set_drop_hover(Some(DropHoverTarget::ListingBackground), 1_000);
        let background_lit = render_rgba(&window, 1.0);
        assert_ne!(
            background_plain.3, background_lit.3,
            "listing background glows"
        );
        let edge_x = (list.x + 2.0) as i32;
        let edge_y = (list.bottom() - 2.0) as i32;
        let before = pixel(&background_plain, edge_x, edge_y);
        let after = pixel(&background_lit, edge_x, edge_y);
        assert!(
            after.0 > before.0 || after.1 > before.1 || after.2 > before.2,
            "listing edge glow brightens: {before:?} -> {after:?}"
        );
        window.clear_drop_hover();

        let mut menu_window = sample_window(false, 620.0, 390.0);
        let arrow_index = compute_layout(&menu_window)
            .segments
            .iter()
            .position(|segment| segment.target.is_empty())
            .unwrap();
        menu_window.breadcrumb_menu = Some(BreadcrumbMenu {
            arrow_index,
            parent: "/".into(),
            entries: vec![crate::browser::BreadcrumbEntry {
                label: "alpha".into(),
                path: "/alpha".into(),
                current: false,
            }],
            scroll_offset: 0.0,
            horizontal_scroll_offset: 0.0,
        });
        menu_window.select(None);
        let menu_plain = render_rgba(&menu_window, 1.0);
        menu_window.set_drop_hover(Some(DropHoverTarget::BreadcrumbPopupRow(0)), 1_000);
        let menu_lit = render_rgba(&menu_window, 1.0);
        assert_ne!(menu_plain.3, menu_lit.3, "breadcrumb popup row glows");
        menu_window.clear_drop_hover();
        let menu_cleared = render_rgba(&menu_window, 1.0);
        assert_eq!(menu_plain.3, menu_cleared.3);
    }

    #[test]
    fn animated_preview_paints_current_frame_and_updates_on_tick() {
        use tinshell_media::animated::{AnimatedPlayer, AnimationFrame};
        let frames = vec![
            AnimationFrame {
                delay_ms: 100,
                width: 4,
                height: 2,
                rgba: [255u8, 0, 0, 255].repeat(8),
            },
            AnimationFrame {
                delay_ms: 100,
                width: 4,
                height: 2,
                rgba: [0u8, 0, 255, 255].repeat(8),
            },
        ];
        let mut player = AnimatedPlayer::from_frames(frames, u32::MAX).unwrap();
        player.start();
        let mut window = sample_window(false, 620.0, 390.0);
        window.preview.enabled = true;
        window.preview.mode = PreviewMode::Pane;
        window.preview.width = 260.0;
        window.preview.details = still_preview_details();
        window.preview.openable = false;
        window.preview.content = PreviewContent::Animated {
            player,
            width: 4,
            height: 2,
        };
        let layout = compute_layout(&window);
        let view = layout.preview.unwrap().view;
        let (cx, cy) = (
            (view.x + view.width / 2.0) as i32,
            (view.y + view.height / 2.0) as i32,
        );
        let first = render_rgba(&window, 1.0);
        let first_pixel = pixel(&first, cx, cy);
        assert!(
            first_pixel.0 > 200 && first_pixel.2 < 50,
            "first animated frame paints red: {first_pixel:?}"
        );
        match &mut window.preview.content {
            PreviewContent::Animated { player, .. } => {
                assert!(
                    player.tick(100).is_some(),
                    "animation advances to frame two"
                );
                assert_eq!(player.current_index(), 1);
            }
            other => panic!("expected animated preview, got {other:?}"),
        }
        let second = render_rgba(&window, 1.0);
        let second_pixel = pixel(&second, cx, cy);
        assert!(
            second_pixel.2 > 200 && second_pixel.0 < 50,
            "second animated frame paints blue: {second_pixel:?}"
        );
        assert_ne!(first.3, second.3);
        let repeat = render_rgba(&window, 1.0);
        assert_eq!(second.3, repeat.3, "unchanged frame renders stable bytes");
    }

    #[test]
    fn preview_animation_deadline_pauses_when_unfocused_and_stops_on_teardown() {
        use tinshell_media::animated::{AnimatedPlayer, AnimationFrame};
        let frames = vec![
            AnimationFrame {
                delay_ms: 100,
                width: 2,
                height: 1,
                rgba: [255u8, 0, 0, 255].repeat(2),
            },
            AnimationFrame {
                delay_ms: 100,
                width: 2,
                height: 1,
                rgba: [0u8, 0, 255, 255].repeat(2),
            },
        ];
        let mut player = AnimatedPlayer::from_frames(frames, u32::MAX).unwrap();
        player.start();
        let mut window = sample_window(false, 620.0, 390.0);
        window.preview.enabled = true;
        window.preview.width = 260.0;
        window.preview.content = PreviewContent::Animated {
            player,
            width: 2,
            height: 1,
        };
        let hub = crate::listing::ListingHub::new();
        assert_eq!(window.preview_deadline_ms(), Some(0));
        window.tick(50, &hub);
        assert_eq!(window.preview_deadline_ms(), Some(150));
        window.focused = false;
        assert_eq!(window.preview_deadline_ms(), None);
        window.tick(150, &hub);
        let frame_index = |window: &BrowserWindow| match &window.preview.content {
            PreviewContent::Animated { player, .. } => player.current_index(),
            other => panic!("expected animated preview, got {other:?}"),
        };
        assert_eq!(frame_index(&window), 0, "unfocused preview pauses frames");
        window.focused = true;
        assert_eq!(window.preview_deadline_ms(), Some(0));
        window.tick(200, &hub);
        assert_eq!(window.preview_deadline_ms(), Some(300));
        window.tick(300, &hub);
        assert_eq!(frame_index(&window), 1);
        assert_eq!(window.preview_deadline_ms(), Some(400));
        window.teardown();
        assert_eq!(window.preview_deadline_ms(), None);
        assert!(matches!(window.preview.content, PreviewContent::Empty));
    }

    #[test]
    fn preview_details_pad_align_rows_and_scrollbar_tracks_scroll() {
        let mut window = sample_window(false, 620.0, 390.0);
        window.preview_session = PreviewSession { enabled: true };
        window.rerender();
        let rows: Vec<crate::preview::DetailRow> = (0..14)
            .map(|index| crate::preview::DetailRow {
                label: match index % 3 {
                    0 => "modified".to_string(),
                    1 => "size".to_string(),
                    _ => "type".to_string(),
                },
                value: format!("value-{index}"),
            })
            .collect();
        window.preview.details = rows.clone();
        window.preview.openable = true;

        let ui_style = UiStyle::builtin();
        let note_size = (window.style.font_size - 3.0).max(10.0);
        let layout = compute_layout(&window);
        let preview_layout = layout.preview.clone().unwrap();
        let details = preview_layout.details.unwrap();
        let content = preview_layout.details_content.unwrap();
        assert_eq!(content.x, details.x + PANE_DETAILS_PAD_X);
        assert_eq!(content.right(), details.right() - PANE_DETAILS_PAD_X);
        assert_eq!(content.width, details.width - 2.0 * PANE_DETAILS_PAD_X);
        assert_eq!(content.height, details.height);
        let row_height = preview_layout.details_row_height;
        let natural_height =
            rows.len() as f64 * row_height + (rows.len() as f64 - 1.0) * PANE_DETAILS_ROW_SPACING;
        assert_eq!(preview_layout.details_content_height, natural_height);
        assert!(natural_height > details.height);
        let thumb = preview_layout.details_scrollbar.unwrap();
        assert_eq!(thumb.width, tinshell_ui::scroll::SCROLLBAR_THIN_WIDTH);
        assert_eq!(
            thumb.right(),
            details.right() - tinshell_ui::scroll::SCROLLBAR_RIGHT_INSET
        );
        assert_eq!(thumb.x, content.right());
        let expected_thumb_height =
            (details.height * (details.height / natural_height)).clamp(12.0, details.height);
        assert!((thumb.height - expected_thumb_height).abs() <= 0.01);
        assert_eq!(thumb.y, details.y);
        let expected_label =
            preview_detail_label_width(&ui_style, note_size, &rows, content.width).ceil();
        assert_eq!(preview_layout.details_label_width, expected_label);
        assert_eq!(
            preview_layout.details_value_x,
            (content.x + expected_label + PANE_DETAILS_COLUMN_SPACING).round()
        );

        let mut previous_y = None;
        for index in 0..rows.len() {
            let (label_rect, value_rect) = preview_layout.details_row_geometry(index).unwrap();
            assert_eq!(label_rect.x, content.x);
            assert_eq!(label_rect.width, preview_layout.details_label_width);
            assert_eq!(value_rect.x, preview_layout.details_value_x);
            assert_eq!(value_rect.right(), content.right());
            assert_eq!(label_rect.y, value_rect.y);
            assert_eq!(label_rect.height, row_height);
            assert_eq!(value_rect.height, row_height);
            assert_eq!(value_rect.x.fract(), 0.0);
            assert_eq!(label_rect.x.fract(), 0.0);
            assert_eq!(label_rect.y.fract(), 0.0);
            if let Some(previous) = previous_y {
                assert_eq!(
                    label_rect.y - previous,
                    row_height + PANE_DETAILS_ROW_SPACING
                );
            }
            previous_y = Some(label_rect.y);
        }
        let (first_label, _) = preview_layout.details_row_geometry(0).unwrap();
        assert_eq!(first_label.y, content.y);

        window.preview.details_scroll.offset = 1_000_000.0;
        let scrolled = compute_layout(&window).preview.unwrap();
        assert_eq!(
            scrolled.details_scroll_offset,
            scrolled.details_max_scroll()
        );
        assert!(scrolled.details_max_scroll() > 0.0);
        let scrolled_thumb = scrolled.details_scrollbar.unwrap();
        assert_eq!(scrolled_thumb.width, thumb.width);
        assert_eq!(scrolled_thumb.height, thumb.height);
        assert_eq!(scrolled_thumb.right(), thumb.right());
        assert_eq!(
            scrolled_thumb.bottom(),
            details.bottom(),
            "scrolled thumb reaches the bottom of the details viewport"
        );
        assert!(scrolled_thumb.y > thumb.y);
        assert_eq!(
            scrolled.details_label_width,
            preview_layout.details_label_width
        );
        assert_eq!(scrolled.details_value_x, preview_layout.details_value_x);
        assert_eq!(
            scrolled.details_content, preview_layout.details_content,
            "scrollbar overlays the gutter without changing content padding"
        );
        let (first_scrolled, _) = scrolled.details_row_geometry(0).unwrap();
        let (second_scrolled, _) = scrolled.details_row_geometry(1).unwrap();
        assert_eq!(
            second_scrolled.y - first_scrolled.y,
            row_height + PANE_DETAILS_ROW_SPACING
        );

        window.preview.details.truncate(2);
        window.preview.details_scroll = tinshell_ui::ScrollState::default();
        let compact = compute_layout(&window).preview.unwrap();
        assert_eq!(compact.details_scroll_offset, 0.0);
        let compact_details = compact.details.unwrap();
        assert_eq!(compact_details.height, compact.details_content_height);
        assert!(compact.details_content_height <= compact_details.height);
        assert_eq!(
            compact.details_scrollbar, None,
            "scrollbar hidden when details fit"
        );
    }

    #[test]
    fn listing_scrollbar_hidden_when_rows_fit_and_shows_on_overflow() {
        let mut fit = sample_window(false, 620.0, 390.0);
        assert!(
            compute_layout(&fit).listing_scrollbar.is_none(),
            "listing scrollbar hidden when rows fit"
        );
        fit.note_listing_scrollbar_activity(1_000);
        assert!(
            compute_layout(&fit).listing_scrollbar.is_none(),
            "activity does not paint a scrollbar when rows fit"
        );

        let mut window = generated_large_window(40);
        window.selection = None;
        window.hover_row = None;
        window.policy.show_size = false;
        window.policy.show_modified = false;
        window.rerender();
        let hidden_layout = compute_layout(&window);
        assert_eq!(
            hidden_layout.listing_scrollbar, None,
            "notes-style auto scrollbar starts hidden on overflow"
        );
        let list = hidden_layout.list.unwrap();
        let rows_top = list.y + COLUMN_HEADER_HEIGHT;
        let rows_bottom = list.bottom();
        let rows_height = (list.height - COLUMN_HEADER_HEIGHT).max(0.0);
        let viewport = listing_scrollbar_viewport(list);
        let hover_zone = window.listing_scrollbar.hover_rect(viewport);
        assert_eq!(
            hover_zone.right(),
            list.right() + GRAB_RESERVE,
            "proximity zone ends at the listing right gutter edge"
        );
        let hidden_image = render_rgba(&window, 1.0);

        window.note_listing_scrollbar_activity(1_000);
        assert_eq!(window.listing_scrollbar_deadline_ms(1_000), Some(2_000));
        let shown_layout = compute_layout(&window);
        let thumb = shown_layout.listing_scrollbar.unwrap();
        assert_eq!(thumb.width, SCROLLBAR_THIN_WIDTH);
        assert_eq!(
            thumb.right(),
            list.right() + GRAB_RESERVE,
            "listing strip sits flush against the right gutter/window edge"
        );
        assert!(
            thumb.x >= list.right(),
            "listing strip stays in the right gutter outside the modified column"
        );
        assert!((thumb.y - rows_top).abs() <= 0.01);
        let content = window.scroll.content;
        let state_viewport = window.scroll.viewport;
        let expected_height =
            ((rows_height * (state_viewport / content)).max(12.0)).min(rows_height);
        assert!((thumb.height - expected_height).abs() <= 0.01);
        let shown_image = render_rgba(&window, 1.0);
        let thumb_x = (thumb.x + thumb.width / 2.0).floor() as i32;
        let thumb_y = (thumb.y + thumb.height / 2.0).floor() as i32;
        let shown_pixel = pixel(&shown_image, thumb_x, thumb_y);
        let hidden_pixel = pixel(&hidden_image, thumb_x, thumb_y);
        assert!(
            shown_pixel.3 > hidden_pixel.3.saturating_add(15),
            "visible listing thumb overlays the thin strip: {shown_pixel:?} vs {hidden_pixel:?}"
        );
        let max_channel = shown_pixel.0.max(shown_pixel.1).max(shown_pixel.2);
        let min_channel = shown_pixel.0.min(shown_pixel.1).min(shown_pixel.2);
        assert!(
            max_channel - min_channel <= 8,
            "listing scrollbar thumb uses neutral white ink: {shown_pixel:?}"
        );
        let mut changed = 0usize;
        let (_, _, stride, data) = &shown_image;
        let (_, _, _, before_data) = &hidden_image;
        for y in 0..shown_image.1 {
            for x in 0..shown_image.0 {
                let index = y as usize * *stride + x as usize * 4;
                if before_data[index..index + 4] != data[index..index + 4] {
                    changed += 1;
                    let px = x as f64;
                    let py = y as f64;
                    assert!(
                        px >= thumb.x.floor()
                            && px < thumb.right().ceil()
                            && py >= thumb.y.floor()
                            && py < thumb.bottom().ceil(),
                        "scrollbar paint stays inside the thin strip at ({px}, {py})"
                    );
                }
            }
        }
        assert!(changed > 0);
        assert_eq!(
            pixel(&hidden_image, (thumb.right() + 1.0).floor() as i32, thumb_y),
            pixel(&shown_image, (thumb.right() + 1.0).floor() as i32, thumb_y),
            "no wider scrollbar rectangle or track paints right of the strip"
        );
        assert_eq!(
            pixel(&hidden_image, (thumb.x - 1.0).floor() as i32, thumb_y),
            pixel(&shown_image, (thumb.x - 1.0).floor() as i32, thumb_y),
            "no wider scrollbar rectangle or track paints left of the strip"
        );
        assert!(thumb.bottom() <= rows_bottom + 0.01);

        window.policy.show_size = true;
        window.policy.show_modified = true;
        window.rerender();
        window.note_listing_scrollbar_activity(1_030);
        let full_layout = compute_layout(&window);
        let full_thumb = full_layout.listing_scrollbar.unwrap();
        let modified_right = full_layout
            .columns
            .unwrap()
            .modified_column
            .unwrap()
            .right();
        assert!(
            full_thumb.x >= modified_right,
            "listing strip never overlaps modified column content or header"
        );
        assert!(full_thumb.x > modified_right - 6.0);

        window.listing_scrollbar.set_pointer(false, false, 1_030.0);
        assert_eq!(window.listing_scrollbar_deadline_ms(1_030), Some(2_030));
        window.listing_scrollbar.tick(2_030.0);
        window.listing_scrollbar.tick(2_190.0);
        assert_eq!(
            compute_layout(&window).listing_scrollbar,
            None,
            "auto-retractible listing scrollbar hides after the idle delay"
        );
    }

    #[test]
    fn listing_scrollbar_thumb_tracks_scroll_proportionally() {
        let mut window = generated_large_window(40);
        window.selection = None;
        window.hover_row = None;
        window.note_listing_scrollbar_activity(1_000);
        let layout = compute_layout(&window);
        let list = layout.list.unwrap();
        let rows_top = list.y + COLUMN_HEADER_HEIGHT;
        let rows_bottom = list.bottom();
        let rows_height = (list.height - COLUMN_HEADER_HEIGHT).max(0.0);
        let top = layout.listing_scrollbar.unwrap();
        let max_offset = window.scroll.max_offset();
        assert!(max_offset > 0.0);

        window.scroll.offset = max_offset * 0.5;
        window.note_listing_scrollbar_activity(1_010);
        let middle = compute_layout(&window).listing_scrollbar.unwrap();
        assert_eq!(middle.width, top.width);
        assert!((middle.height - top.height).abs() <= 0.01);
        assert_eq!(middle.right(), top.right());
        let expected_middle_y = rows_top + (rows_height - top.height) * 0.5;
        assert!((middle.y - expected_middle_y).abs() <= 0.01);
        assert!(middle.y > top.y);

        window.scroll.offset = max_offset;
        window.note_listing_scrollbar_activity(1_020);
        let bottom = compute_layout(&window).listing_scrollbar.unwrap();
        assert_eq!(bottom.width, top.width);
        assert!((bottom.height - top.height).abs() <= 0.01);
        assert_eq!(bottom.right(), top.right());
        assert!((bottom.bottom() - rows_bottom).abs() <= 0.01);
        assert!(bottom.y > middle.y);

        window.preview_session = PreviewSession { enabled: true };
        window.rerender();
        window.note_listing_scrollbar_activity(1_030);
        let preview_layout = compute_layout(&window);
        let divider = preview_layout.divider_x.expect("preview divider visible");
        let strip = preview_layout
            .listing_scrollbar
            .expect("overflowing listing strip remains visible with preview");
        assert_eq!(
            strip.right(),
            divider,
            "listing strip sits directly left of the preview divider"
        );
        assert_eq!(strip.width, SCROLLBAR_THIN_WIDTH);
        let modified_right = preview_layout
            .columns
            .unwrap()
            .modified_column
            .unwrap()
            .right();
        assert!(strip.x >= modified_right);
    }

    #[test]
    fn preview_details_scrollbar_paints_neutral_thumb_and_moves_with_scroll() {
        let mut window = sample_window(false, 620.0, 390.0);
        window.preview_session = PreviewSession { enabled: true };
        window.rerender();
        window.preview.details = (0..24)
            .map(|index| crate::preview::DetailRow {
                label: format!("label-{index}"),
                value: format!("value-{index}"),
            })
            .collect();
        let layout = compute_layout(&window);
        let preview_layout = layout.preview.clone().unwrap();
        let thumb = preview_layout.details_scrollbar.unwrap();
        let details = preview_layout.details.unwrap();
        let top_image = render_rgba(&window, 1.0);
        let thumb_x = (thumb.x + thumb.width / 2.0).floor() as i32;
        let thumb_y = (thumb.y + thumb.height / 2.0).floor() as i32;
        let top_pixel = pixel(&top_image, thumb_x, thumb_y);
        let background = pixel(&top_image, (thumb.x - 2.0).floor() as i32, thumb_y);
        assert!(
            top_pixel.3 > background.3.saturating_add(15),
            "thumb overlays neutral thumb ink on the details gutter: {top_pixel:?} vs {background:?}"
        );
        let max_channel = top_pixel.0.max(top_pixel.1).max(top_pixel.2);
        let min_channel = top_pixel.0.min(top_pixel.1).min(top_pixel.2);
        assert!(
            max_channel - min_channel <= 8,
            "scrollbar thumb uses neutral white ink: {top_pixel:?}"
        );
        assert_eq!(thumb.width, SCROLLBAR_THIN_WIDTH);
        let right_gutter = pixel(&top_image, (thumb.right() + 2.0).floor() as i32, thumb_y);
        let far_gutter = pixel(&top_image, (details.right() - 2.0).floor() as i32, thumb_y);
        assert_eq!(
            right_gutter, far_gutter,
            "no wider scrollbar rectangle or track paints outside the thin strip"
        );
        assert_eq!(
            layout.listing_scrollbar, None,
            "listing scrollbar stays hidden when the listing rows fit"
        );

        window.preview.details_scroll.offset = preview_layout.details_max_scroll();
        let scrolled = compute_layout(&window).preview.unwrap();
        let scrolled_thumb = scrolled.details_scrollbar.unwrap();
        let image = render_rgba(&window, 1.0);
        assert!(
            pixel(
                &image,
                thumb_x,
                (scrolled_thumb.y + scrolled_thumb.height / 2.0).floor() as i32
            )
            .3 > background.3.saturating_add(15),
            "thumb moves to the bottom after scrolling"
        );
        assert!(
            scrolled_thumb.y > thumb.y,
            "scrolled thumb sits lower within the details viewport"
        );
        assert!(details.bottom() <= layout.surface.bottom());
    }

    #[test]
    fn folder_preview_groups_icon_and_label_tightly_above_details() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-files-folder-preview-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let folder_path = dir.join("aur");
        std::fs::create_dir_all(&folder_path).unwrap();
        let mut options = sample_options();
        options.preview_settings = PreviewSettings {
            enabled: true,
            mode: PreviewMode::Pane,
            width: 260,
        };
        let mut window = BrowserWindow::new(12, "/tmp", options);
        window.items = vec![DirEntry {
            name: "aur".into(),
            display_name: "aur".into(),
            path: folder_path.to_string_lossy().into_owned(),
            kind: crate::fs::EntryKind::Directory,
            is_dir: true,
            is_symlink: false,
            is_executable: false,
            hidden: false,
            size: 4096,
            modified_ms: 0,
        }];
        window.rerender();
        wait_preview(&mut window);
        assert!(matches!(
            &window.preview.content,
            PreviewContent::Placeholder { glyph, note }
                if *glyph == crate::preview::PREVIEW_GLYPH_FOLDER && *note == "folder"
        ));
        let layout = compute_layout(&window);
        let preview_layout = layout.preview.unwrap();
        let glyph = preview_layout.placeholder_glyph_ink.unwrap();
        let label = preview_layout.placeholder_label_ink.unwrap();
        let view = preview_layout.view;
        assert!(glyph.width > 0.0 && glyph.height > 0.0);
        assert!(label.width > 0.0 && label.height > 0.0);
        assert!((label.y - glyph.bottom() - PLACEHOLDER_GAP).abs() < 0.001);
        assert!(glyph.x >= view.x && glyph.right() <= view.right() + 0.001);
        assert!(label.x >= view.x && label.right() <= view.right() + 0.001);
        assert!(glyph.y >= view.y - 0.001 && label.bottom() <= view.bottom() + 0.001);
        assert!((glyph.y - view.y).abs() <= 1.0);
        assert!((view.bottom() - label.bottom()).abs() <= 1.0);
        let view_center = view.x + view.width / 2.0;
        assert!((glyph.x + glyph.width / 2.0 - view_center).abs() <= 1.0);
        assert!((label.x + label.width / 2.0 - view_center).abs() <= 1.0);
        let details = preview_layout
            .details
            .expect("folder details start below the placeholder");
        assert!(details.y >= label.bottom());
        assert!(details.y - label.bottom() <= PANE_SPACING + 1.0);
        assert_eq!(
            preview_layout.details_row_geometry(0).unwrap().0.y,
            preview_layout.details_content.unwrap().y
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn preview_detail_labels_expand_when_panel_is_wide_and_truncate_when_narrow() {
        let rows = vec![
            crate::preview::DetailRow {
                label: "dimensions".into(),
                value: "2560 x 1440".into(),
            },
            crate::preview::DetailRow {
                label: "modified".into(),
                value: "10 Dec 2026 19:39 extended value".into(),
            },
        ];
        let ui_style = UiStyle::builtin();
        let natural = PREVIEW_DETAIL_LABELS
            .iter()
            .map(|label| text_width(&ui_style, 13.0, label, TextStyleWeight::Normal).ceil())
            .fold(0.0_f64, f64::max);
        let mut window = sample_window(false, 620.0, 390.0);
        window.preview.enabled = true;
        window.preview.mode = PreviewMode::Pane;
        window.preview.details = rows.clone();
        window.preview.width = 200.0;
        let narrow = compute_layout(&window).preview.unwrap().details.unwrap();
        let narrow_label = preview_detail_label_width(&ui_style, 13.0, &rows, narrow.width);
        assert!(narrow_label < natural);
        window.preview.width = 420.0;
        let wide = compute_layout(&window).preview.unwrap().details.unwrap();
        let wide_label = preview_detail_label_width(&ui_style, 13.0, &rows, wide.width);
        assert_eq!(wide_label, natural);
    }

    #[test]
    fn path_bar_and_preview_detail_glyph_tops_paint_unclipped() {
        fn surface_bytes(
            scale: f64,
            text: &str,
            size: f64,
            weight: TextStyleWeight,
            clipped: bool,
        ) -> Vec<u8> {
            let target = RenderTarget::new(300.0, 48.0, scale);
            let surface = HeadlessSurface::render(target, |canvas| {
                let ui_style = UiStyle::builtin();
                let (layout, metrics) = text_layout(
                    canvas,
                    &ui_style,
                    size,
                    Paint::new(1.0, 1.0, 1.0, 1.0),
                    weight,
                    text,
                );
                let rect = Rect::new(10.0, 7.0, 280.0, 32.0);
                if clipped {
                    draw_aligned(canvas, rect, &layout, &metrics, 0.0, 0.5);
                } else {
                    let pixel_height = metrics.logical_height.ceil();
                    let y = rect.y + ((rect.height - pixel_height) * 0.5).floor();
                    canvas.draw_layout(rect.x, y, &layout);
                }
            })
            .unwrap();
            let stride = surface.stride() as usize;
            let height = surface.height() as usize;
            let mut bytes = Vec::new();
            surface
                .with_data(|data| bytes.extend_from_slice(&data[..stride * height]))
                .unwrap();
            bytes
        }

        let note_size = (FilesStyle::default().font_size - 3.0).max(10.0);
        for scale in [1.0, 2.0] {
            for (text, size, weight) in [
                ("wallpapers", PATH_FONT_SIZE, TextStyleWeight::Bold),
                ("3.7 MP", note_size, TextStyleWeight::Normal),
            ] {
                let unclipped = surface_bytes(scale, text, size, weight, false);
                let clipped = surface_bytes(scale, text, size, weight, true);
                assert!(
                    unclipped.chunks_exact(4).any(|pixel| pixel[3] > 0),
                    "{text} at {scale}x paints glyph pixels"
                );
                assert_eq!(clipped, unclipped, "{text} at {scale}x is not clipped");
            }
        }
    }

    #[test]
    fn column_separators_paint_at_draggable_boundaries() {
        let window = sample_window(false, 620.0, 390.0);
        let layout = compute_layout(&window);
        let columns = layout.columns.as_ref().unwrap();
        let size_x = columns.size_column.unwrap().x;
        let modified_x = columns.modified_column.unwrap().x;
        let hits = layout.hit_map(&window);
        for (id, boundary) in [(500u64, size_x), (501u64, modified_x)] {
            let region = hits
                .regions()
                .iter()
                .find(|region| region.id == WidgetId(id))
                .unwrap();
            assert_eq!(region.rect.x + region.rect.width / 2.0, boundary);
        }
        let image = render_rgba(&window, 1.0);
        let header_y = (columns.header.y + 10.0) as i32;
        let row_y = (columns.name_column.y + 23.0) as i32;
        for boundary in [size_x, modified_x] {
            let x = boundary.floor() as i32;
            assert_ne!(
                pixel(&image, x, header_y),
                pixel(&image, x + 2, header_y),
                "header separator paints at {boundary}"
            );
            assert_ne!(
                pixel(&image, x, row_y),
                pixel(&image, x + 2, row_y),
                "listing separator paints at {boundary}"
            );
        }
    }

    #[test]
    fn path_segment_hover_glows_in_its_own_colour() {
        let mut plain_window = sample_window(false, 620.0, 390.0);
        plain_window.path = "/tmp/demo".into();
        plain_window.path_bar.set_path("/tmp/demo");
        let layout = compute_layout(&plain_window);
        let parent_index = layout
            .segments
            .iter()
            .position(|segment| !segment.current && !segment.target.is_empty())
            .unwrap();
        let current_index = layout
            .segments
            .iter()
            .position(|segment| segment.current)
            .unwrap();
        let plain = render_rgba(&plain_window, 1.0);
        let scan = |hover_index: usize| -> (i64, i64, i64) {
            let mut window = sample_window(false, 620.0, 390.0);
            window.path = "/tmp/demo".into();
            window.path_bar.set_path("/tmp/demo");
            window.hover_segment = Some(hover_index);
            let hovered = render_rgba(&window, 1.0);
            let area = layout.path_area;
            let mut sums = (0i64, 0i64, 0i64);
            for y in area.y as i32..area.bottom() as i32 {
                for x in area.x as i32..area.right() as i32 {
                    let before = pixel(&plain, x, y);
                    let after = pixel(&hovered, x, y);
                    sums.0 += (i64::from(after.0) - i64::from(before.0)).max(0);
                    sums.1 += (i64::from(after.1) - i64::from(before.1)).max(0);
                    sums.2 += (i64::from(after.2) - i64::from(before.2)).max(0);
                }
            }
            sums
        };
        let (parent_r, parent_g, parent_b) = scan(parent_index);
        let parent_total = parent_r + parent_g + parent_b;
        assert!(parent_total > 0, "parent segment hover paints glow");
        let parent_max = parent_r.max(parent_g).max(parent_b);
        let parent_min = parent_r.min(parent_g).min(parent_b);
        assert!(
            parent_max - parent_min <= parent_max / 4,
            "parent glow should be neutral white: {parent_r}/{parent_g}/{parent_b}"
        );
        let (current_r, current_g, current_b) = scan(current_index);
        assert!(current_b > 0, "current segment hover paints glow");
        assert!(
            current_b > current_g && current_g > current_r,
            "current glow should use accent blue: {current_r}/{current_g}/{current_b}"
        );
        let arrow_index = layout
            .segments
            .iter()
            .position(|segment| segment.target.is_empty())
            .unwrap();
        let (arrow_r, arrow_g, arrow_b) = scan(arrow_index);
        let arrow_total = arrow_r + arrow_g + arrow_b;
        assert!(arrow_total > 0, "breadcrumb arrow hover paints glow");
        let arrow_max = arrow_r.max(arrow_g).max(arrow_b);
        let arrow_min = arrow_r.min(arrow_g).min(arrow_b);
        assert!(
            arrow_max - arrow_min <= arrow_max / 4,
            "arrow glow should be neutral white: {arrow_r}/{arrow_g}/{arrow_b}"
        );
    }

    #[test]
    fn breadcrumb_caret_glyph_is_larger_and_keeps_hit_and_alignment() {
        let ui_style = UiStyle::builtin();
        let mut window = sample_window(false, 620.0, 390.0);
        window.path = "/tmp/demo".into();
        window.path_bar.set_path("/tmp/demo");
        let layout = compute_layout(&window);
        let arrow_index = layout
            .segments
            .iter()
            .position(|segment| segment.target.is_empty())
            .unwrap();
        let arrow = layout.segments[arrow_index].rect;
        assert_eq!(arrow.height, HEADER_CONTENT_HEIGHT);
        assert_eq!(arrow.y, layout.path_area.y);
        let expected_width = text_width(
            &ui_style,
            SEPARATOR_FONT_SIZE,
            PREVIEW_GLYPH_CHEVRON,
            TextStyleWeight::Normal,
        );
        let previous_width = text_width(
            &ui_style,
            11.0,
            PREVIEW_GLYPH_CHEVRON,
            TextStyleWeight::Normal,
        );
        assert!((arrow.width - expected_width).abs() < 1e-9);
        assert!(expected_width > previous_width);
        let hits = layout.hit_map(&window);
        let center = point(arrow.x + arrow.width / 2.0, arrow.y + arrow.height / 2.0);
        assert_eq!(
            hits.hit(center),
            Some(WidgetId(PATH_SEGMENT_HIT_BASE + arrow_index as u64))
        );
        let label = layout
            .segments
            .iter()
            .find(|segment| segment.current)
            .unwrap();
        assert_eq!(label.rect.y, arrow.y);
        assert_eq!(label.rect.height, arrow.height);
    }

    #[test]
    fn breadcrumb_menu_padding_is_equal_and_frosted() {
        let mut window = sample_window(false, 620.0, 390.0);
        let layout = compute_layout(&window);
        let arrow_index = layout
            .segments
            .iter()
            .position(|segment| segment.target.is_empty())
            .unwrap();
        window.breadcrumb_menu = Some(BreadcrumbMenu {
            arrow_index,
            parent: "/".into(),
            entries: vec![crate::browser::BreadcrumbEntry {
                label: "tinoy".into(),
                path: "/tinoy".into(),
                current: true,
            }],
            scroll_offset: 0.0,
            horizontal_scroll_offset: 0.0,
        });
        let layout = compute_layout(&window);
        let menu = layout.breadcrumb_menu.as_ref().unwrap();
        let row = menu.rows[0];
        let top = menu.inner.y - menu.rect.y;
        let bottom = menu.rect.bottom() - menu.inner.bottom();
        let left = row.rect.x - menu.rect.x;
        let right = menu.rect.right() - row.rect.right();
        assert_eq!(top, BREADCRUMB_MENU_OUTER_PAD + BREADCRUMB_MENU_GLOW_PAD_Y);
        assert_eq!(
            bottom,
            BREADCRUMB_MENU_OUTER_PAD + BREADCRUMB_MENU_GLOW_PAD_Y
        );
        assert_eq!(left, BREADCRUMB_MENU_OUTER_PAD);
        assert_eq!(right, BREADCRUMB_MENU_OUTER_PAD);
        assert_eq!(top, bottom);
        assert_eq!(left, right);
        assert_eq!(menu.content_clip.y, menu.rect.y + BREADCRUMB_MENU_OUTER_PAD);
        assert_eq!(
            menu.content_clip.height,
            BREADCRUMB_MENU_ROW_HEIGHT + 2.0 * BREADCRUMB_MENU_GLOW_PAD_Y
        );
        let text_left = row.rect.x + BREADCRUMB_MENU_PAD_X - menu.rect.x;
        let text_right =
            menu.rect.right() - (row.rect.x + BREADCRUMB_MENU_PAD_X + menu.label_viewport_width);
        assert_eq!(text_left, BREADCRUMB_MENU_OUTER_PAD + BREADCRUMB_MENU_PAD_X);
        assert_eq!(text_left, text_right);
        assert_eq!(menu.rect.height, BREADCRUMB_MENU_ROW_HEIGHT + top + bottom);
        let shared_style = UiStyle::builtin();
        let palette = tinshell_ui::CardPalette::from_style(&shared_style);
        let (frost, radii, border) = breadcrumb_menu_surface(&shared_style);
        assert_eq!(frost.colour, shared_style.panel);
        assert_eq!(frost.colour, palette.card);
        assert_eq!(radii, CornerRadii::uniform(shared_style.panel_radius));
        assert_eq!(border, shared_style.hairline);
        assert_eq!(frost.radius, BREADCRUMB_MENU_BLUR_RADIUS);
        assert_eq!(frost.ignore_alpha, 0.2);
        assert!(frost.colour.a < 0.9);
        assert_eq!(menu.max_horizontal_scroll, 0.0);
        assert_eq!(menu.horizontal_scroll_offset, 0.0);
        let image = render_rgba(&window, 1.0);
        let blank_x = (menu.rect.right() - 6.0) as i32;
        let blank_y = (row.rect.y + row.rect.height / 2.0) as i32;
        let blank = pixel(&image, blank_x, blank_y);
        let glass_alpha = (tinshell_ui::popup_surface::glass_scale(frost.colour, window.style.card)
            * 255.0)
            .round() as u8;
        assert_eq!(
            blank.3, glass_alpha,
            "popup glass paints the shared panel token over the card surface"
        );
        assert!(blank.3 < 255, "popup glass stays translucent");
    }

    #[test]
    fn breadcrumb_frost_surface_uses_shared_fill_and_blurs_underlay() {
        let style = UiStyle::builtin();
        let palette = tinshell_ui::CardPalette::from_style(&style);
        let frost = breadcrumb_menu_frost(&style);
        assert_eq!(frost.colour, style.panel);
        assert_eq!(frost.colour, palette.card);
        let card = Paint::new(10.0 / 255.0, 12.0 / 255.0, 17.0 / 255.0, 0.5);
        let render = |content: bool| {
            let (surface, cr) = Canvas::new_surface(160, 100).unwrap();
            let canvas = Canvas::new(&cr);
            canvas.fill_rect(Rect::new(0.0, 0.0, 160.0, 100.0), card);
            if content {
                canvas.fill_rect(
                    Rect::new(110.0, 20.0, 30.0, 60.0),
                    Paint::new(1.0, 1.0, 1.0, 1.0),
                );
            }
            surface.flush();
            let (blurred, left, top) = build_backdrop_blur(
                &canvas,
                Rect::new(0.0, 0.0, 160.0, 100.0),
                BREADCRUMB_MENU_BLUR_RADIUS,
                frost.colour,
                card,
            )
            .unwrap();
            assert_eq!((left, top), (0, 0));
            let mut bytes = Vec::new();
            blurred
                .with_data(|data| bytes.extend_from_slice(data))
                .unwrap();
            bytes
        };
        let empty = render(false);
        let fill_alpha = frost.colour.a;
        let pass = 1.0 - fill_alpha;
        let glass_alpha =
            (tinshell_ui::popup_surface::glass_scale(frost.colour, card) * 255.0).round() as u8;
        let expected = [
            (frost.colour.b * fill_alpha * 255.0 + card.b * card.a * 255.0 * pass).round() as u8,
            (frost.colour.g * fill_alpha * 255.0 + card.g * card.a * 255.0 * pass).round() as u8,
            (frost.colour.r * fill_alpha * 255.0 + card.r * card.a * 255.0 * pass).round() as u8,
            glass_alpha,
        ];
        assert_eq!(expected, [13, 9, 8, 191]);
        for pixel in empty.chunks_exact(4) {
            assert_eq!(
                pixel, expected,
                "empty underlay keeps shared panel fill over the card surface"
            );
        }
        let with_content = render(true);
        assert_ne!(with_content, empty, "underlay content reaches the frost");
        assert!(
            with_content
                .chunks_exact(4)
                .all(|pixel| pixel[3] == glass_alpha),
            "blurred underlay keeps the uniform glass alpha"
        );
        assert!(
            with_content.chunks_exact(4).all(|pixel| pixel[..3]
                .iter()
                .zip(expected[..3].iter())
                .all(|(channel, base)| channel >= base)),
            "blurred content only adds positive delta over the glass tint"
        );
        assert!(
            with_content
                .chunks_exact(4)
                .any(|pixel| pixel[..3] != expected[..3]),
            "blurred content changes frost colour"
        );
    }

    #[test]
    fn breadcrumb_menu_rows_glow_without_rectangular_fill() {
        let menu_window = |current: bool, hover: Option<usize>| {
            let mut window = sample_window(false, 620.0, 390.0);
            let layout = compute_layout(&window);
            let arrow_index = layout
                .segments
                .iter()
                .position(|segment| segment.target.is_empty())
                .unwrap();
            window.breadcrumb_menu = Some(BreadcrumbMenu {
                arrow_index,
                parent: "/".into(),
                entries: vec![
                    crate::browser::BreadcrumbEntry {
                        label: "alpha".into(),
                        path: "/alpha".into(),
                        current,
                    },
                    crate::browser::BreadcrumbEntry {
                        label: "beta".into(),
                        path: "/beta".into(),
                        current: false,
                    },
                ],
                scroll_offset: 0.0,
                horizontal_scroll_offset: 0.0,
            });
            window.hover_breadcrumb_menu_row = hover;
            window
        };
        let active = menu_window(true, None);
        let plain = menu_window(false, None);
        let layout = compute_layout(&active);
        let menu = layout.breadcrumb_menu.as_ref().unwrap();
        let row = menu.rows[0];
        let active_img = render_rgba(&active, 1.0);
        let plain_img = render_rgba(&plain, 1.0);
        let mut max_delta = 0i64;
        for y in row.rect.y as i32..row.rect.bottom() as i32 {
            for x in row.rect.x as i32..row.rect.right() as i32 {
                let before = pixel(&plain_img, x, y);
                let after = pixel(&active_img, x, y);
                max_delta = max_delta.max(
                    (i64::from(after.0) - i64::from(before.0))
                        .abs()
                        .max((i64::from(after.1) - i64::from(before.1)).abs())
                        .max((i64::from(after.2) - i64::from(before.2)).abs()),
                );
            }
        }
        assert!(max_delta > 20, "active row text glows: {max_delta}");
        let corner_x = (row.rect.right() - 2.0) as i32;
        let corner_y = (row.rect.bottom() - 2.0) as i32;
        let corner_before = pixel(&plain_img, corner_x, corner_y);
        let corner_after = pixel(&active_img, corner_x, corner_y);
        let corner_delta = (i64::from(corner_after.0) - i64::from(corner_before.0))
            .abs()
            .max((i64::from(corner_after.1) - i64::from(corner_before.1)).abs())
            .max((i64::from(corner_after.2) - i64::from(corner_before.2)).abs());
        assert!(
            corner_delta < 5,
            "active row has no rectangular fill: {corner_delta}"
        );
        let hovered = menu_window(false, Some(1));
        let hovered_img = render_rgba(&hovered, 1.0);
        let hover_row = compute_layout(&hovered).breadcrumb_menu.unwrap().rows[1];
        let mut hover_max = 0i64;
        for y in hover_row.rect.y as i32..hover_row.rect.bottom() as i32 {
            for x in hover_row.rect.x as i32..hover_row.rect.right() as i32 {
                let before = pixel(&plain_img, x, y);
                let after = pixel(&hovered_img, x, y);
                hover_max = hover_max.max(
                    (i64::from(after.0) - i64::from(before.0))
                        .abs()
                        .max((i64::from(after.1) - i64::from(before.1)).abs())
                        .max((i64::from(after.2) - i64::from(before.2)).abs()),
                );
            }
        }
        assert!(hover_max > 10, "hovered row text glows: {hover_max}");
    }

    #[test]
    fn breadcrumb_menu_glow_padding_fits_first_widest_and_last_entries() {
        let ui_style = UiStyle::builtin();
        let labels = ["dev", ".vscode-oss-shared", "zeta"];
        let arrow_for = |window: &BrowserWindow| {
            compute_layout(window)
                .segments
                .iter()
                .position(|segment| segment.target.is_empty())
                .unwrap()
        };
        let make_window = |active: Option<usize>, hover: Option<usize>| {
            let mut window = sample_window(false, 620.0, 390.0);
            let arrow_index = arrow_for(&window);
            window.breadcrumb_menu = Some(BreadcrumbMenu {
                arrow_index,
                parent: "/".into(),
                entries: labels
                    .iter()
                    .enumerate()
                    .map(|(index, label)| crate::browser::BreadcrumbEntry {
                        label: (*label).into(),
                        path: format!("/{label}"),
                        current: active == Some(index),
                    })
                    .collect(),
                scroll_offset: 0.0,
                horizontal_scroll_offset: 0.0,
            });
            window.hover_breadcrumb_menu_row = hover;
            window
        };
        let plain = make_window(None, None);
        let plain_image = render_rgba(&plain, 1.0);
        let clip_radius = glow::glow_extent(HOVER_GLOW_BLUR);
        for (case, index) in [("first", 0usize), ("widest", 1usize), ("last", 2usize)] {
            for hovered in [false, true] {
                let window = if hovered {
                    make_window(None, Some(index))
                } else {
                    make_window(Some(index), None)
                };
                let layout = compute_layout(&window);
                let menu = layout.breadcrumb_menu.as_ref().unwrap();
                let row = menu.rows[index];
                let colour = if hovered {
                    ui_style.ink
                } else {
                    ui_style.accent
                };
                let (_, metrics) = measure_canvas(|canvas| {
                    styled_layout(
                        canvas,
                        &ui_style,
                        labels[index],
                        LayoutSpec {
                            size: BREADCRUMB_MENU_FONT_SIZE,
                            colour,
                            weight: TextStyleWeight::Normal,
                            wrap_width: None,
                            ellipsize: false,
                        },
                    )
                });
                let label_rect = Rect::new(
                    row.rect.x + BREADCRUMB_MENU_PAD_X,
                    row.rect.y,
                    menu.label_viewport_width,
                    row.rect.height,
                );
                let (x, y) = aligned_text_xy(label_rect, &metrics, 0.0, 0.5);
                let ink_left = x + metrics.ink_x;
                let ink_right = ink_left + metrics.ink_width;
                let glow_bounds = glow::text_glow_bounds(x, y, &metrics, HOVER_GLOW_BLUR);
                assert_eq!(clip_radius, glow::glow_extent(HOVER_GLOW_BLUR));
                assert!(
                    glow_bounds.x >= menu.content_clip.x - 0.001,
                    "{case} hover={hovered} glow left {} clips {}",
                    glow_bounds.x,
                    menu.content_clip.x
                );
                assert!(
                    glow_bounds.right() <= menu.content_clip.right() + 0.001,
                    "{case} hover={hovered} glow right {} clips {}",
                    glow_bounds.right(),
                    menu.content_clip.right()
                );
                assert!(
                    glow_bounds.y >= menu.content_clip.y - 0.001,
                    "{case} hover={hovered} glow top {} clips {}",
                    glow_bounds.y,
                    menu.content_clip.y
                );
                assert!(
                    glow_bounds.bottom() <= menu.content_clip.bottom() + 0.001,
                    "{case} hover={hovered} glow bottom {} clips {}",
                    glow_bounds.bottom(),
                    menu.content_clip.bottom()
                );
                let active_image = render_rgba(&window, 1.0);
                let max_diff = |x0: i32, x1: i32, y0: i32, y1: i32| -> u32 {
                    let mut out = 0u32;
                    for y in y0.max(0)..y1.max(0) {
                        for x in x0.max(0)..x1.max(0) {
                            let before = pixel(&plain_image, x, y);
                            let after = pixel(&active_image, x, y);
                            out = out.max(u32::from(after.0.abs_diff(before.0)));
                            out = out.max(u32::from(after.1.abs_diff(before.1)));
                            out = out.max(u32::from(after.2.abs_diff(before.2)));
                        }
                    }
                    out
                };
                let clip_left = menu.content_clip.x.floor() as i32;
                let clip_right = menu.content_clip.right().ceil() as i32;
                let clip_top = menu.content_clip.y.floor() as i32;
                let clip_bottom = menu.content_clip.bottom().ceil() as i32;
                let row_top = row.rect.y.floor() as i32;
                let row_bottom = row.rect.bottom().ceil() as i32;
                let left_glow = max_diff(clip_left, ink_left.floor() as i32, row_top, row_bottom);
                let right_glow = max_diff(ink_right.ceil() as i32, clip_right, row_top, row_bottom);
                let top_glow = max_diff(clip_left, clip_right, clip_top, row_top);
                let bottom_glow = max_diff(clip_left, clip_right, row_bottom, clip_bottom);
                assert!(
                    left_glow > 0,
                    "{case} hover={hovered} paints glow in the left padding"
                );
                assert!(
                    right_glow > 0,
                    "{case} hover={hovered} paints glow in the right padding"
                );
                assert!(
                    top_glow > 0,
                    "{case} hover={hovered} paints glow in the top glow padding"
                );
                assert!(
                    bottom_glow > 0,
                    "{case} hover={hovered} paints glow in the bottom glow padding"
                );
            }
        }
    }

    #[test]
    fn breadcrumb_menu_horizontal_scroll_activates_on_overflow_and_clamps_in_window() {
        let make_window = |width: f64, path: &str, label: &str, offset: f64| {
            let mut window = sample_window(false, width, 390.0);
            window.path = path.into();
            window.path_bar.set_path(path);
            let layout = compute_layout(&window);
            let arrow_index = layout
                .segments
                .iter()
                .rposition(|segment| segment.target.is_empty())
                .unwrap();
            window.breadcrumb_menu = Some(BreadcrumbMenu {
                arrow_index,
                parent: "/".into(),
                entries: vec![crate::browser::BreadcrumbEntry {
                    label: label.into(),
                    path: "/x".into(),
                    current: true,
                }],
                scroll_offset: 0.0,
                horizontal_scroll_offset: offset,
            });
            window
        };
        let fit = make_window(620.0, "/tmp/demo", "alpha", 0.0);
        let fit_layout = compute_layout(&fit);
        let fit_menu = fit_layout.breadcrumb_menu.as_ref().unwrap();
        assert_eq!(fit_menu.max_horizontal_scroll, 0.0);
        assert_eq!(fit_menu.horizontal_scroll_offset, 0.0);
        assert_eq!(fit_menu.horizontal_scrollbar, None);
        let mut fit_shifted = make_window(620.0, "/tmp/demo", "alpha", 500.0);
        fit_shifted
            .breadcrumb_menu
            .as_mut()
            .unwrap()
            .horizontal_scroll_offset = 500.0;
        let fit_shifted = compute_layout(&fit_shifted).breadcrumb_menu.unwrap();
        assert_eq!(fit_shifted.horizontal_scroll_offset, 0.0);

        let long_label = "a-very-long-directory-name-that-overflows-the-breadcrumb-popup-width-0123456789abcdefghijklmnopqrstuvwxyz";
        let long_path = "/tmp/one-two-three-four-five-six-seven-eight-nine/demo";
        for width in [520.0, 900.0] {
            let overflow = make_window(width, long_path, long_label, 0.0);
            let layout = compute_layout(&overflow);
            let menu = layout.breadcrumb_menu.as_ref().unwrap();
            assert!(menu.max_horizontal_scroll > 0.0);
            assert!(menu.content_width > menu.label_viewport_width);
            assert!(menu.rect.width <= BREADCRUMB_MENU_MAX_WIDTH);
            assert!(menu.rect.x >= 0.0 && menu.rect.y >= 0.0);
            assert!(menu.rect.right() <= layout.surface.right() + 0.001);
            assert!(menu.rect.bottom() <= layout.surface.bottom() + 0.001);
            let thumb = menu
                .horizontal_scrollbar
                .expect("overflow paints horizontal thumb");
            assert_eq!(thumb.height, SCROLLBAR_THIN_WIDTH);
            assert!((thumb.x - (menu.rect.x + 8.0)).abs() <= 0.01);
            let expected = (((menu.rect.width - 16.0)
                * (menu.label_viewport_width / menu.content_width))
                .max(12.0))
            .min(menu.rect.width - 16.0);
            assert!((thumb.width - expected).abs() <= 0.05);
            assert!(thumb.y > menu.inner.bottom());
            assert!(thumb.bottom() <= menu.rect.bottom());
        }
        let mut high = make_window(520.0, long_path, long_label, 0.0);
        high.breadcrumb_menu
            .as_mut()
            .unwrap()
            .horizontal_scroll_offset = 1_000_000.0;
        let high_layout = compute_layout(&high);
        let high_menu = high_layout.breadcrumb_menu.as_ref().unwrap();
        assert_eq!(
            high_menu.horizontal_scroll_offset,
            high_menu.max_horizontal_scroll
        );
        let high_thumb = high_menu
            .horizontal_scrollbar
            .expect("high scroll keeps horizontal thumb");
        assert!((high_thumb.right() - (high_menu.rect.right() - 8.0)).abs() <= 0.01);
        assert_eq!(high_thumb.height, SCROLLBAR_THIN_WIDTH);
        let mut low = make_window(520.0, long_path, long_label, 0.0);
        low.breadcrumb_menu
            .as_mut()
            .unwrap()
            .horizontal_scroll_offset = -50.0;
        assert_eq!(
            compute_layout(&low)
                .breadcrumb_menu
                .unwrap()
                .horizontal_scroll_offset,
            0.0
        );
    }

    #[test]
    fn breadcrumb_menu_horizontal_scrollbar_paints_at_rest_on_overflow() {
        let long_label = "a-very-long-directory-name-that-overflows-the-breadcrumb-popup-width-0123456789abcdefghijklmnopqrstuvwxyz";
        let mut window = sample_window(false, 620.0, 390.0);
        let arrow_index = compute_layout(&window)
            .segments
            .iter()
            .position(|segment| segment.target.is_empty())
            .unwrap();
        window.breadcrumb_menu = Some(BreadcrumbMenu {
            arrow_index,
            parent: "/".into(),
            entries: vec![crate::browser::BreadcrumbEntry {
                label: long_label.into(),
                path: "/x".into(),
                current: false,
            }],
            scroll_offset: 0.0,
            horizontal_scroll_offset: 0.0,
        });
        let layout = compute_layout(&window);
        let menu = layout.breadcrumb_menu.as_ref().unwrap();
        let thumb = menu
            .horizontal_scrollbar
            .expect("popup overflow paints scrollbar at rest");
        assert_eq!(thumb.height, SCROLLBAR_THIN_WIDTH);
        assert!(thumb.y > menu.inner.bottom() && thumb.bottom() <= menu.rect.bottom());
        let image = render_rgba(&window, 1.0);
        let thumb_x = (thumb.x + thumb.width / 2.0).floor() as i32;
        let thumb_y = (thumb.y + thumb.height / 2.0).floor() as i32;
        let background_x = (thumb.x - 4.0).floor() as i32;
        assert_ne!(
            pixel(&image, thumb_x, thumb_y),
            pixel(&image, background_x, thumb_y),
            "popup horizontal thumb is painted at rest"
        );
        window.breadcrumb_menu.as_mut().unwrap().entries[0].label = "alpha".into();
        let fit = compute_layout(&window);
        assert_eq!(
            fit.breadcrumb_menu.unwrap().horizontal_scrollbar,
            None,
            "fitting popup hides horizontal scrollbar"
        );
    }

    #[test]
    fn root_path_segment_uses_slash_and_root_tooltip() {
        let mut window = sample_window(false, 620.0, 390.0);
        window.path = "/tmp/demo".into();
        window.path_bar.set_path("/tmp/demo");
        let layout = compute_layout(&window);
        let home_index = layout
            .segments
            .iter()
            .position(|segment| segment.target.as_ref() == "/")
            .unwrap();
        let home = &layout.segments[home_index];
        assert_eq!(home.label.as_ref(), "/");
        assert!(!home.label.contains('\u{f02de}'));
        let expected_width = text_width(
            &UiStyle::builtin(),
            PATH_FONT_SIZE,
            "/",
            TextStyleWeight::Normal,
        ) + 2.0 * PATH_PAD_X;
        assert_eq!(home.rect.width, expected_width);
        let hits = layout.hit_map(&window);
        assert_eq!(
            hits.hit(point(home.rect.x + home.rect.width / 2.0, 20.0)),
            Some(WidgetId(PATH_SEGMENT_HIT_BASE + home_index as u64))
        );
        let plain = render_rgba(&window, 1.0);
        window.hover_segment = Some(home_index);
        let hovered = render_rgba(&window, 1.0);
        assert_ne!(plain.3, hovered.3, "home slash keeps hover glow");
        window.path_tooltip = Some(home_index);
        let tooltip_layout = compute_layout(&window);
        let bounds = header_tooltip_bounds(&window, &tooltip_layout).unwrap();
        assert!(bounds.x >= 0.0 && bounds.y >= 0.0);
        assert!(bounds.right() <= tooltip_layout.surface.right() + 0.001);
        assert!(bounds.bottom() <= tooltip_layout.surface.bottom() + 0.001);
        assert!(bounds.y >= home.rect.bottom());
        assert_eq!(
            tooltip_anchor_text(&window, &tooltip_layout),
            Some((home.rect, "Root"))
        );
    }

    #[test]
    fn up_control_is_disabled_at_filesystem_root_and_enabled_below_it() {
        let mut window = sample_window(false, 620.0, 390.0);
        assert!(control_enabled(&window, BrowserControl::Up));
        window.path = "/".into();
        window.path_bar.set_path("/");
        assert!(!control_enabled(&window, BrowserControl::Up));
        assert!(control_enabled(&window, BrowserControl::Reload));
        window.up(&crate::listing::ListingHub::new());
        assert_eq!(window.path, "/");
    }

    #[test]
    fn root_up_control_paints_disabled_colour_matching_back_and_forward() {
        let peak = |image: &(i32, i32, usize, Vec<u8>), rect: Rect| {
            let mut peak = 0u8;
            for y in rect.y as i32..rect.bottom() as i32 {
                for x in rect.x as i32..rect.right() as i32 {
                    let (r, g, b, _) = pixel(image, x, y);
                    peak = peak.max(r).max(g).max(b);
                }
            }
            peak
        };
        for root in ["/", "//", ""] {
            let mut window = sample_window(false, 620.0, 390.0);
            window.path = root.into();
            window.path_bar.set_path(root);
            let layout = compute_layout(&window);
            assert!(!control_enabled(&window, BrowserControl::Back));
            assert!(!control_enabled(&window, BrowserControl::Forward));
            assert!(!control_enabled(&window, BrowserControl::Up));
            let hits = layout.hit_map(&window);
            let up_rect = layout.control_rect(BrowserControl::Up).unwrap();
            assert_eq!(
                hits.hit(point(
                    up_rect.x + up_rect.width / 2.0,
                    up_rect.y + up_rect.height / 2.0
                )),
                Some(WidgetId(BrowserControl::Up.id())),
                "disabled Up stays hittable and visible"
            );
            let image = render_rgba(&window, 1.0);
            let back = peak(&image, layout.control_rect(BrowserControl::Back).unwrap());
            let forward = peak(
                &image,
                layout.control_rect(BrowserControl::Forward).unwrap(),
            );
            let up = peak(&image, up_rect);
            assert_eq!(up, back, "{root:?} up={up} back={back} forward={forward}");
            assert_eq!(up, forward, "{root:?} up={up} forward={forward}");
            let mut hovered = sample_window(false, 620.0, 390.0);
            hovered.path = root.into();
            hovered.path_bar.set_path(root);
            hovered.hover_control = Some(BrowserControl::Up);
            hovered.pressed_control = Some(BrowserControl::Up);
            let pressed = render_rgba(&hovered, 1.0);
            assert_eq!(
                peak(&pressed, up_rect),
                up,
                "{root:?} disabled Up ignores hover and press"
            );
        }
        let enabled = sample_window(false, 620.0, 390.0);
        let layout = compute_layout(&enabled);
        let image = render_rgba(&enabled, 1.0);
        let up = peak(&image, layout.control_rect(BrowserControl::Up).unwrap());
        let disabled = {
            let mut window = sample_window(false, 620.0, 390.0);
            window.path = "/".into();
            window.path_bar.set_path("/");
            let layout = compute_layout(&window);
            peak(
                &render_rgba(&window, 1.0),
                layout.control_rect(BrowserControl::Up).unwrap(),
            )
        };
        assert!(
            up > disabled,
            "enabled Up {up} brighter than disabled {disabled}"
        );
    }

    #[test]
    fn header_button_hover_glows_without_rectangular_fill() {
        let make_window = || {
            let mut window = sample_window(false, 620.0, 390.0);
            window.back_stack.push("/tmp".into());
            window.forward_stack.push("/tmp/other".into());
            window
        };
        let plain_window = make_window();
        let layout = compute_layout(&plain_window);
        let plain = render_rgba(&plain_window, 1.0);
        let mut peak_deltas = Vec::new();
        for control in BrowserControl::ALL {
            let button = layout.control_rect(control).unwrap();
            let mut hovered_window = make_window();
            hovered_window.hover_control = Some(control);
            let hovered = render_rgba(&hovered_window, 1.0);
            let mut changed = 0usize;
            let mut max_delta = 0i64;
            for y in button.y as i32..button.bottom() as i32 {
                for x in button.x as i32..button.right() as i32 {
                    let before = pixel(&plain, x, y);
                    let after = pixel(&hovered, x, y);
                    if before != after {
                        changed += 1;
                    }
                    max_delta = max_delta.max(
                        (i64::from(after.0) - i64::from(before.0))
                            .abs()
                            .max((i64::from(after.1) - i64::from(before.1)).abs())
                            .max((i64::from(after.2) - i64::from(before.2)).abs()),
                    );
                }
            }
            assert!(changed > 0, "{control:?} hover paints glow");
            assert!(
                max_delta > 30,
                "{control:?} glyph glow is visible: {max_delta}"
            );
            peak_deltas.push(max_delta);
            let corner = pixel(&plain, (button.x + 4.0) as i32, (button.y + 4.0) as i32);
            let corner_hover = pixel(&hovered, (button.x + 4.0) as i32, (button.y + 4.0) as i32);
            let corner_delta = (i64::from(corner_hover.0) - i64::from(corner.0))
                .abs()
                .max((i64::from(corner_hover.1) - i64::from(corner.1)).abs())
                .max((i64::from(corner_hover.2) - i64::from(corner.2)).abs());
            assert!(
                corner_delta < 10,
                "{control:?} no rectangular fill at button corner: {corner_delta}"
            );
        }
        let peak_max = peak_deltas.iter().copied().max().unwrap();
        let peak_min = peak_deltas.iter().copied().min().unwrap();
        assert!(
            peak_max - peak_min <= peak_max / 3,
            "all header button glows share one peak strength: {peak_deltas:?}"
        );
    }

    #[test]
    fn swipe_glow_lights_only_corresponding_history_arrow() {
        let make_window = || {
            let mut window = sample_window(false, 620.0, 390.0);
            window.back_stack.push("/tmp".into());
            window.forward_stack.push("/tmp/other".into());
            window
        };
        let plain_window = make_window();
        let layout = compute_layout(&plain_window);
        let plain = render_rgba(&plain_window, 1.0);
        let max_delta = |image: &(i32, i32, usize, Vec<u8>), control: BrowserControl| {
            let button = layout.control_rect(control).unwrap();
            let mut delta = 0i64;
            for y in button.y as i32..button.bottom() as i32 {
                for x in button.x as i32..button.right() as i32 {
                    let before = pixel(&plain, x, y);
                    let after = pixel(image, x, y);
                    delta = delta.max(
                        (i64::from(after.0) - i64::from(before.0))
                            .abs()
                            .max((i64::from(after.1) - i64::from(before.1)).abs())
                            .max((i64::from(after.2) - i64::from(before.2)).abs()),
                    );
                }
            }
            delta
        };
        for (direction, lit, dark) in [
            (
                SwipeDirection::Back,
                BrowserControl::Back,
                BrowserControl::Forward,
            ),
            (
                SwipeDirection::Forward,
                BrowserControl::Forward,
                BrowserControl::Back,
            ),
        ] {
            let mut window = make_window();
            window.swipe_glow = Some(direction);
            let rendered = render_rgba(&window, 1.0);
            assert!(
                max_delta(&rendered, lit) > 30,
                "{direction:?} swipe glows {lit:?}"
            );
            assert!(
                max_delta(&rendered, dark) < 10,
                "{direction:?} swipe leaves {dark:?} unchanged"
            );
        }
        let mut cleared = make_window();
        cleared.swipe_glow = None;
        assert_eq!(render_rgba(&cleared, 1.0), plain);
    }

    #[test]
    fn header_tooltips_are_concise_and_stay_inside_window() {
        let base_window = sample_window(false, 620.0, 390.0);
        let base_layout = compute_layout(&base_window);
        let base_hits = base_layout.hit_map(&base_window);
        for control in BrowserControl::ALL {
            let label = control.tooltip();
            assert!(!label.is_empty());
            assert!(
                label.split_whitespace().count() <= 2,
                "tooltip should be one or two words: {label}"
            );
            let mut window = sample_window(false, 620.0, 390.0);
            window.tooltip = Some(control);
            let layout = compute_layout(&window);
            let rect = header_tooltip_bounds(&window, &layout).unwrap();
            let anchor = layout.control_rect(control).unwrap();
            assert!(rect.x >= 0.0 && rect.y >= 0.0);
            assert!(rect.right() <= layout.surface.right() + 0.001);
            assert!(rect.bottom() <= layout.surface.bottom() + 0.001);
            assert!(rect.y >= anchor.bottom());
            assert_eq!(layout.hit_map(&window), base_hits);
        }
        let mut window = sample_window(false, 620.0, 390.0);
        window.tooltip = Some(BrowserControl::Back);
        let layout = compute_layout(&window);
        let rect = header_tooltip_bounds(&window, &layout).unwrap();
        let plain = render_rgba(&base_window, 1.0);
        let tooltip = render_rgba(&window, 1.0);
        assert_ne!(
            pixel(&plain, (rect.x + 3.0) as i32, (rect.y + 3.0) as i32),
            pixel(&tooltip, (rect.x + 3.0) as i32, (rect.y + 3.0) as i32)
        );
    }

    fn assert_reduced_sort_caret(bounds: (i32, i32, i32, i32)) {
        let width = bounds.2 - bounds.0 + 1;
        let height = bounds.3 - bounds.1 + 1;
        assert_eq!(SORT_CARET_HALF_WIDTH, 4.0);
        assert_eq!(SORT_CARET_HALF_HEIGHT, 2.5);
        assert!(
            (width as f64 - 2.0 * SORT_CARET_HALF_WIDTH).abs() <= 1.0,
            "sort caret painted width {width} matches reduced size {bounds:?}"
        );
        assert!(
            (height as f64 - 2.0 * SORT_CARET_HALF_HEIGHT).abs() <= 1.0,
            "sort caret painted height {height} matches reduced size {bounds:?}"
        );
        assert!(
            width <= 8 && height <= 5,
            "sort caret is reduced: {bounds:?}"
        );
    }

    fn caret_ink_rows(image: &(i32, i32, usize, Vec<u8>), rect: Rect) -> Vec<usize> {
        let bg_alpha = pixel(image, rect.x.floor() as i32, rect.y.floor() as i32).3;
        let mut rows = Vec::new();
        for y in rect.y.floor() as i32..=rect.bottom().ceil() as i32 {
            let count = (rect.x.floor() as i32..=rect.right().ceil() as i32)
                .filter(|x| pixel(image, *x, y).3 > bg_alpha.saturating_add(3))
                .count();
            rows.push(count);
        }
        while rows.first() == Some(&0) {
            rows.remove(0);
        }
        while rows.last() == Some(&0) {
            rows.pop();
        }
        rows
    }

    fn caret_ink_bounds(
        image: &(i32, i32, usize, Vec<u8>),
        rect: Rect,
    ) -> Option<(i32, i32, i32, i32)> {
        let bg_alpha = pixel(image, rect.x.floor() as i32, rect.y.floor() as i32).3;
        let mut bounds: Option<(i32, i32, i32, i32)> = None;
        for y in rect.y.floor() as i32..=rect.bottom().ceil() as i32 {
            for x in rect.x.floor() as i32..=rect.right().ceil() as i32 {
                let px = pixel(image, x, y);
                if px.3 > bg_alpha.saturating_add(3) {
                    bounds = Some(match bounds {
                        Some((min_x, min_y, max_x, max_y)) => {
                            (min_x.min(x), min_y.min(y), max_x.max(x), max_y.max(y))
                        }
                        None => (x, y, x, y),
                    });
                }
            }
        }
        bounds
    }

    #[test]
    fn column_headers_center_titles_and_keep_carets_right_of_titles() {
        let mut window = sample_window(false, 620.0, 390.0);
        let style = UiStyle::builtin();
        let cases = [
            (SortKey::Name, "name", true),
            (SortKey::Size, "size", false),
            (SortKey::Modified, "modified", false),
        ];
        let base = compute_layout(&window).columns.unwrap();
        for (key, title, first) in cases {
            for ascending in [true, false] {
                window.order.key = key;
                window.order.ascending = ascending;
                let layout = compute_layout(&window);
                let columns = layout.columns.as_ref().unwrap();
                let cell = match key {
                    SortKey::Name => columns.name_header,
                    SortKey::Size => columns.size_header.unwrap(),
                    SortKey::Modified => columns.modified_header.unwrap(),
                };
                let title_width =
                    text_width(&style, HEADER_TITLE_FONT_SIZE, title, TextStyleWeight::Bold);
                let x = column_title_x(cell, first, title_width);
                assert!(
                    (x + title_width / 2.0 - (cell.x + cell.width / 2.0)).abs() <= 1.0,
                    "{title} title centered in its column"
                );
                let indicator = match key {
                    SortKey::Name => columns.name_indicator,
                    SortKey::Size => columns.size_indicator.unwrap(),
                    SortKey::Modified => columns.modified_indicator.unwrap(),
                };
                assert!(
                    (indicator.x - (x + title_width + COLUMN_INDICATOR_GAP)).abs() <= 0.01,
                    "{title} caret follows title right edge with fixed gap"
                );
                assert!(indicator.x >= cell.x && indicator.right() <= cell.right());
                assert_eq!(
                    indicator,
                    match key {
                        SortKey::Name => base.name_indicator,
                        SortKey::Size => base.size_indicator.unwrap(),
                        SortKey::Modified => base.modified_indicator.unwrap(),
                    }
                );
            }
        }
        let name_indicator = base.name_indicator;
        let size_indicator = base.size_indicator.unwrap();
        let modified_indicator = base.modified_indicator.unwrap();
        window.order.key = SortKey::Name;
        window.order.ascending = true;
        let name_image = render_rgba(&window, 1.0);
        let name_active = caret_ink_bounds(&name_image, name_indicator).unwrap();
        assert_eq!(caret_ink_bounds(&name_image, size_indicator), None);
        assert_eq!(caret_ink_bounds(&name_image, modified_indicator), None);
        window.order.key = SortKey::Size;
        let size_image = render_rgba(&window, 1.0);
        let size_active = caret_ink_bounds(&size_image, size_indicator).unwrap();
        assert_eq!(caret_ink_bounds(&size_image, name_indicator), None);
        assert_eq!(caret_ink_bounds(&size_image, modified_indicator), None);
        window.order.key = SortKey::Modified;
        let modified_image = render_rgba(&window, 1.0);
        let modified_active = caret_ink_bounds(&modified_image, modified_indicator).unwrap();
        assert_eq!(caret_ink_bounds(&modified_image, name_indicator), None);
        assert_eq!(caret_ink_bounds(&modified_image, size_indicator), None);
        window.order.key = SortKey::Size;
        window.order.ascending = false;
        let size_desc = render_rgba(&window, 1.0);
        assert_ne!(size_image.3, size_desc.3);
        let size_desc_bounds = caret_ink_bounds(&size_desc, size_indicator).unwrap();
        assert_eq!(
            size_desc_bounds, size_active,
            "ascending and descending Size carets have equal painted bounds"
        );
        assert_eq!(caret_ink_bounds(&size_desc, name_indicator), None);
        assert_eq!(caret_ink_bounds(&size_desc, modified_indicator), None);
        for bounds in [name_active, size_active, modified_active, size_desc_bounds] {
            assert_reduced_sort_caret(bounds);
        }
    }

    #[test]
    fn active_column_caret_moves_between_fixed_title_slots() {
        let mut window = sample_window(false, 620.0, 390.0);
        let base = compute_layout(&window).columns.unwrap();
        let slots = [
            base.name_indicator,
            base.size_indicator.unwrap(),
            base.modified_indicator.unwrap(),
        ];
        assert!(slots[0].x < slots[1].x && slots[1].x < slots[2].x);
        let neutral = (
            (FILES_CARET_INK.r * 255.0).round() as u8,
            (FILES_CARET_INK.g * 255.0).round() as u8,
            (FILES_CARET_INK.b * 255.0).round() as u8,
            255,
        );
        let caret_core_shape = |image: &(i32, i32, usize, Vec<u8>), rect: Rect| {
            let mut min_x = i32::MAX;
            let mut max_x = i32::MIN;
            let mut min_y = i32::MAX;
            let mut max_y = i32::MIN;
            let mut count = 0usize;
            for y in rect.y.floor() as i32..=rect.bottom().ceil() as i32 {
                for x in rect.x.floor() as i32..=rect.right().ceil() as i32 {
                    if pixel(image, x, y) == neutral {
                        min_x = min_x.min(x);
                        max_x = max_x.max(x);
                        min_y = min_y.min(y);
                        max_y = max_y.max(y);
                        count += 1;
                    }
                }
            }
            if count == 0 {
                return None;
            }
            Some(((max_x - min_x, max_y - min_y), count))
        };
        let states = [
            (SortKey::Name, true),
            (SortKey::Name, false),
            (SortKey::Size, true),
            (SortKey::Size, false),
            (SortKey::Modified, true),
            (SortKey::Modified, false),
        ];
        let mut slot_centers: [Option<f64>; 3] = [None; 3];
        let mut slot_shapes: [Option<((i32, i32), usize)>; 3] = [None; 3];
        for (key, ascending) in states {
            window.order.key = key;
            window.order.ascending = ascending;
            window.hover_column = None;
            let image = render_rgba(&window, 1.0);
            let active = match key {
                SortKey::Name => 0,
                SortKey::Size => 1,
                SortKey::Modified => 2,
            };
            for (index, slot) in slots.iter().enumerate() {
                let core = caret_core_shape(&image, *slot);
                if index == active {
                    let shape = core
                        .unwrap_or_else(|| panic!("active {key:?} caret painted in slot {index}"));
                    let bounds = caret_ink_bounds(&image, *slot).unwrap();
                    assert_reduced_sort_caret(bounds);
                    let center_x = (bounds.0 + bounds.2) as f64 / 2.0;
                    let slot_center = slot.x + slot.width / 2.0;
                    assert!(
                        (center_x - slot_center).abs() <= 1.5,
                        "active {key:?} caret center {center_x} near slot {slot_center}"
                    );
                    match slot_centers[index] {
                        None => slot_centers[index] = Some(center_x),
                        Some(reference) => assert!(
                            (center_x - reference).abs() <= 1.0,
                            "slot {index} active caret stayed fixed across directions"
                        ),
                    }
                    match slot_shapes[index] {
                        None => slot_shapes[index] = Some(shape),
                        Some(reference) => assert_eq!(
                            shape, reference,
                            "slot {index} caret size stayed fixed for {key:?} ascending={ascending}"
                        ),
                    }
                } else {
                    assert!(
                        core.is_none(),
                        "inactive slot {index} paints no caret for {key:?}"
                    );
                }
            }
        }
        let centers = slot_centers.map(Option::unwrap);
        assert!(centers[0] < centers[1] && centers[1] < centers[2]);
        for hover in [
            Some(SortKey::Name),
            Some(SortKey::Size),
            Some(SortKey::Modified),
        ] {
            window.order.key = SortKey::Name;
            window.order.ascending = true;
            window.hover_column = hover;
            let columns = compute_layout(&window).columns.unwrap();
            assert_eq!(columns.name_indicator, slots[0]);
            assert_eq!(columns.size_indicator.unwrap(), slots[1]);
            assert_eq!(columns.modified_indicator.unwrap(), slots[2]);
            let image = render_rgba(&window, 1.0);
            for (index, slot) in slots.iter().enumerate() {
                let core = caret_core_shape(&image, *slot);
                if index == 0 {
                    assert_eq!(
                        core.unwrap(),
                        slot_shapes[0].unwrap(),
                        "active Name caret keeps its size when hovering {hover:?}"
                    );
                } else {
                    assert!(
                        core.is_none(),
                        "inactive slot {index} paints no caret when hovering {hover:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn sort_clicks_keep_all_caret_rects_fixed() {
        let mut window = sample_window(false, 620.0, 390.0);
        let base = compute_layout(&window).columns.unwrap();
        let slots = [
            base.name_indicator,
            base.size_indicator.unwrap(),
            base.modified_indicator.unwrap(),
        ];
        let assert_titles_centered = |columns: &ColumnLayout| {
            let cases = [
                (columns.name_header, columns.name_indicator, "name", true),
                (
                    columns.size_header.unwrap(),
                    columns.size_indicator.unwrap(),
                    "size",
                    false,
                ),
                (
                    columns.modified_header.unwrap(),
                    columns.modified_indicator.unwrap(),
                    "modified",
                    false,
                ),
            ];
            for (cell, indicator, title, first) in cases {
                let title_width = column_header_title_width(title);
                let title_x = column_title_x(cell, first, title_width);
                assert!(
                    (title_x + title_width / 2.0 - (cell.x + cell.width / 2.0)).abs() <= 1.0,
                    "{title} title stays centered"
                );
                assert!(
                    (indicator.x - (title_x + title_width + COLUMN_INDICATOR_GAP)).abs() <= 0.01,
                    "{title} caret slot stays fixed relative to its centered title"
                );
            }
        };
        assert_titles_centered(&base);
        let neutral = (
            (FILES_CARET_INK.r * 255.0).round() as u8,
            (FILES_CARET_INK.g * 255.0).round() as u8,
            (FILES_CARET_INK.b * 255.0).round() as u8,
            255,
        );
        let caret_core_bounds = |image: &(i32, i32, usize, Vec<u8>),
                                 rect: Rect|
         -> Option<(i32, i32, i32, i32)> {
            let mut bounds: Option<(i32, i32, i32, i32)> = None;
            for y in rect.y.floor() as i32..=rect.bottom().ceil() as i32 {
                for x in rect.x.floor() as i32..=rect.right().ceil() as i32 {
                    if pixel(image, x, y) == neutral {
                        bounds = Some(match bounds {
                            Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
                            None => (x, y, x, y),
                        });
                    }
                }
            }
            bounds
        };
        let initial_image = render_rgba(&window, 1.0);
        let initial_bounds = slots.map(|slot| caret_core_bounds(&initial_image, slot));
        assert!(initial_bounds[0].is_some());
        assert_eq!(initial_bounds[1], None);
        assert_eq!(initial_bounds[2], None);
        let mut ascending_bounds: [Option<(i32, i32, i32, i32)>; 3] = [None; 3];
        let mut descending_bounds: [Option<(i32, i32, i32, i32)>; 3] = [None; 3];
        ascending_bounds[0] = initial_bounds[0];
        let mut previous_bounds = initial_bounds;
        let mut previous_pixels = initial_image.3.clone();
        let clicks = [
            SortKey::Size,
            SortKey::Size,
            SortKey::Modified,
            SortKey::Modified,
            SortKey::Name,
            SortKey::Name,
        ];
        for (click_index, key) in clicks.into_iter().enumerate() {
            window.hover_column = Some(key);
            window.sort_by_column(key);
            let columns = compute_layout(&window).columns.unwrap();
            assert_titles_centered(&columns);
            assert_eq!(
                columns.name_indicator, slots[0],
                "Name caret slot fixed after click {click_index} {key:?}"
            );
            assert_eq!(
                columns.size_indicator.unwrap(),
                slots[1],
                "Size caret slot fixed after click {click_index} {key:?}"
            );
            assert_eq!(
                columns.modified_indicator.unwrap(),
                slots[2],
                "Modified caret slot fixed after click {click_index} {key:?}"
            );
            let active = match key {
                SortKey::Name => 0,
                SortKey::Size => 1,
                SortKey::Modified => 2,
            };
            let image = render_rgba(&window, 1.0);
            assert_ne!(
                image.3, previous_pixels,
                "sort click {click_index} visibly changes the rendered frame"
            );
            let bounds = slots.map(|slot| caret_core_bounds(&image, slot));
            for (index, bound) in bounds.iter().enumerate() {
                if index == active {
                    let bound = bound.unwrap_or_else(|| {
                        panic!("active {key:?} caret painted after click {click_index}")
                    });
                    if window.order.ascending {
                        match ascending_bounds[index] {
                            Some(reference) => assert_eq!(
                                bound, reference,
                                "active {key:?} ascending caret after click {click_index}"
                            ),
                            None => ascending_bounds[index] = Some(bound),
                        }
                    } else {
                        match descending_bounds[index] {
                            Some(reference) => assert_eq!(
                                bound, reference,
                                "active {key:?} descending caret after click {click_index}"
                            ),
                            None => descending_bounds[index] = Some(bound),
                        }
                    }
                } else {
                    assert_eq!(
                        *bound, None,
                        "inactive slot {index} paints no caret after click {click_index} {key:?}"
                    );
                }
            }
            assert_ne!(
                bounds[active], previous_bounds[active],
                "clicked {key:?} column caret moves/toggles visibly after click {click_index}"
            );
            previous_bounds = bounds;
            previous_pixels = image.3.clone();
        }
        for index in 0..3 {
            assert_ne!(
                ascending_bounds[index].unwrap(),
                descending_bounds[index].unwrap(),
                "active ascending and descending caret glyphs differ for slot {index}"
            );
        }
    }

    #[test]
    fn reduced_sort_carets_keep_direction_legible() {
        let mut window = sample_window(false, 620.0, 390.0);
        let slot = compute_layout(&window).columns.unwrap().name_indicator;
        window.order.key = SortKey::Name;
        window.order.ascending = true;
        let ascending = render_rgba(&window, 1.0);
        let ascending_bounds = caret_ink_bounds(&ascending, slot).unwrap();
        assert_reduced_sort_caret(ascending_bounds);
        let ascending_rows = caret_ink_rows(&ascending, slot);
        assert!(ascending_rows.len() >= 4);
        assert!(
            ascending_rows.first() < ascending_rows.last(),
            "ascending triangle widens downward: {ascending_rows:?}"
        );
        window.order.ascending = false;
        let descending = render_rgba(&window, 1.0);
        let descending_bounds = caret_ink_bounds(&descending, slot).unwrap();
        assert_eq!(ascending_bounds, descending_bounds);
        let descending_rows = caret_ink_rows(&descending, slot);
        assert_eq!(ascending_rows.len(), descending_rows.len());
        assert!(
            descending_rows.first() > descending_rows.last(),
            "descending triangle narrows downward: {descending_rows:?}"
        );
        assert_ne!(ascending.3, descending.3);
        let columns = compute_layout(&window).columns.unwrap();
        assert_eq!(
            caret_ink_bounds(&ascending, columns.size_indicator.unwrap()),
            None
        );
        assert_eq!(
            caret_ink_bounds(&descending, columns.size_indicator.unwrap()),
            None
        );
    }

    #[test]
    fn column_carets_use_neutral_ink_without_accent_or_hover_colour() {
        assert!((FILES_CARET_INK.r - FILES_CARET_INK.g).abs() < f64::EPSILON);
        assert!((FILES_CARET_INK.g - FILES_CARET_INK.b).abs() < f64::EPSILON);
        assert!((FILES_CARET_INK.a - 1.0).abs() < f64::EPSILON);
        let expected = (
            (FILES_CARET_INK.r * 255.0).round() as u8,
            (FILES_CARET_INK.g * 255.0).round() as u8,
            (FILES_CARET_INK.b * 255.0).round() as u8,
            255,
        );
        let mut window = sample_window(false, 620.0, 390.0);
        let base_style = window.style;
        let base = compute_layout(&window).columns.unwrap();
        let slots = [
            base.name_indicator,
            base.size_indicator.unwrap(),
            base.modified_indicator.unwrap(),
        ];
        let states = [
            (SortKey::Name, true, None),
            (SortKey::Name, false, None),
            (SortKey::Size, true, None),
            (SortKey::Size, false, None),
            (SortKey::Modified, true, None),
            (SortKey::Modified, false, None),
            (SortKey::Name, true, Some(SortKey::Name)),
            (SortKey::Name, false, Some(SortKey::Name)),
            (SortKey::Size, true, Some(SortKey::Size)),
            (SortKey::Size, false, Some(SortKey::Size)),
            (SortKey::Modified, true, Some(SortKey::Modified)),
            (SortKey::Modified, false, Some(SortKey::Modified)),
        ];
        for (key, ascending, hover) in states {
            window.style = base_style;
            window.order.key = key;
            window.order.ascending = ascending;
            window.hover_column = hover;
            let active = match key {
                SortKey::Name => 0,
                SortKey::Size => 1,
                SortKey::Modified => 2,
            };
            let neutral = render_rgba(&window, 1.0);
            let tint = Paint::from_rgb8(255, 0, 0, 1.0);
            window.style.accent = tint;
            window.style.hover = tint;
            window.style.selection = tint;
            window.style.dim = tint;
            let tinted = render_rgba(&window, 1.0);
            for (index, slot) in slots.iter().enumerate() {
                let mut opaque = 0usize;
                let mut expected_pixels = 0usize;
                for y in slot.y.floor() as i32..=slot.bottom().ceil() as i32 {
                    for x in slot.x.floor() as i32..=slot.right().ceil() as i32 {
                        let neutral_pixel = pixel(&neutral, x, y);
                        let tinted_pixel = pixel(&tinted, x, y);
                        assert_eq!(
                            neutral_pixel, tinted_pixel,
                            "column {index} caret area stays neutral in {key:?} ascending={ascending} hover={hover:?} at ({x}, {y})"
                        );
                        if neutral_pixel == expected {
                            expected_pixels += 1;
                        }
                        if neutral_pixel.3 == 255 {
                            opaque += 1;
                            assert_eq!(
                                neutral_pixel, expected,
                                "column {index} caret colour is constant in {key:?} ascending={ascending} hover={hover:?} at ({x}, {y})"
                            );
                        }
                    }
                }
                if index == active {
                    assert!(
                        opaque > 0 && expected_pixels > 0,
                        "active column {index} paints opaque neutral caret pixels in {key:?} ascending={ascending} hover={hover:?}"
                    );
                } else {
                    assert_eq!(
                        expected_pixels, 0,
                        "inactive column {index} paints no neutral caret pixels in {key:?} ascending={ascending} hover={hover:?}"
                    );
                    assert_eq!(
                        opaque, 0,
                        "inactive column {index} paints no opaque caret pixels in {key:?} ascending={ascending} hover={hover:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn modified_column_values_right_align_like_size() {
        let mut window = sample_window(false, 620.0, 390.0);
        window.selection = None;
        window.hover_row = None;
        window.rows[0].modified_ms = 1_796_126_400_000;
        let layout = compute_layout(&window);
        let list = layout.list.unwrap();
        let columns = layout.columns.unwrap();
        let row = row_rect(list, 0, window.scroll.offset);
        let image = render_rgba(&window, 1.0);
        let text = listing_modified_text(&window.rows[0]);
        let w = text_width(
            &UiStyle::builtin(),
            window.style.meta_size,
            &text,
            TextStyleWeight::Normal,
        );
        let cell_x = row.x + (columns.modified_column.unwrap().x - columns.name_column.x);
        let label = right_aligned_meta_label(
            cell_x,
            columns.modified_column.unwrap().width,
            row.y + CELL_PAD_Y,
            ROW_HEIGHT - 2.0 * CELL_PAD_Y,
            w,
        );
        assert_eq!(
            label.right(),
            cell_x + columns.modified_column.unwrap().width - META_CELL_PAD_RIGHT
        );
        let mut min_ink = i32::MAX;
        let mut max_ink = i32::MIN;
        for y in row.y as i32..row.bottom() as i32 {
            for x in (cell_x + 1.0) as i32
                ..(cell_x + columns.modified_column.unwrap().width - 1.0) as i32
            {
                let px = pixel(&image, x, y);
                if px.3 > 170 {
                    min_ink = min_ink.min(x);
                    max_ink = max_ink.max(x);
                }
            }
        }
        assert!(min_ink <= max_ink);
        assert!(
            max_ink >= (label.right() - 4.0) as i32,
            "modified text reaches the right column edge: max={max_ink}, right={}",
            label.right()
        );
        let modified_column = columns.modified_column.unwrap();
        assert!(
            modified_column.right() - label.right() >= 8.0,
            "modified text keeps a clear right inset from the column edge"
        );
        assert!(
            modified_column.right() - (max_ink + 1) as f64 >= 8.0,
            "modified ink keeps a clear right inset from the column edge"
        );
        assert!(
            min_ink > (cell_x + META_CELL_PAD_LEFT).floor() as i32,
            "modified text is not left-aligned: min={min_ink}"
        );
    }

    #[test]
    fn meta_cells_keep_right_inset_from_columns_and_listing_edges() {
        let mut window = sample_window(false, 620.0, 390.0);
        window.selection = None;
        window.hover_row = None;
        let layout = compute_layout(&window);
        let list = layout.list.unwrap();
        let columns = layout.columns.unwrap();
        let row = row_rect(list, 0, window.scroll.offset);
        let image = render_rgba(&window, 1.0);
        let size_col = columns.size_column.unwrap();
        let modified_col = columns.modified_column.unwrap();
        for (kind, column, text) in [
            ("size", size_col, listing_size_text(&window.rows[0])),
            (
                "modified",
                modified_col,
                listing_modified_text(&window.rows[0]),
            ),
        ] {
            if text.is_empty() {
                continue;
            }
            let w = text_width(
                &UiStyle::builtin(),
                window.style.meta_size,
                &text,
                TextStyleWeight::Normal,
            );
            let cell_x = row.x + (column.x - columns.name_column.x);
            let label = right_aligned_meta_label(
                cell_x,
                column.width,
                row.y + CELL_PAD_Y,
                ROW_HEIGHT - 2.0 * CELL_PAD_Y,
                w,
            );
            assert_eq!(label.right(), cell_x + column.width - META_CELL_PAD_RIGHT);
            assert!(column.right() - label.right() >= 8.0, "{kind} label inset");
            assert!(list.right() - label.right() >= 8.0, "{kind} listing inset");
            let mut max_ink = i32::MIN;
            for y in row.y as i32..row.bottom() as i32 {
                for x in (column.x as i32)..(column.right() as i32) {
                    if pixel(&image, x, y).3 > 170 {
                        max_ink = max_ink.max(x);
                    }
                }
            }
            assert!(max_ink > i32::MIN, "{kind} value paints ink");
            assert!(
                column.right() - (max_ink + 1) as f64 >= 8.0,
                "{kind} ink gap from column edge"
            );
        }
        assert!(modified_col.right() <= list.right() + 0.001);
    }

    #[test]
    fn row_content_left_and_right_padding_are_symmetric_across_states_and_widths() {
        let ui_style = UiStyle::builtin();
        let template = window_with_code_entry(true, 620.0, 390.0);
        let (cell_width, cell_height) =
            measure_canvas(|canvas| row_icon_cell_metrics(canvas, &ui_style, &template));
        let rows = template.rows.clone();
        for (label, index) in test_row_indices(&template) {
            if label == "hidden" {
                continue;
            }
            let entry = &rows[index];
            let (icon_layout, _) = icon_layout_for(&ui_style, &template, entry);
            let ink = icon_ink_bounds(&icon_layout);
            for (state, selection, hover) in [
                ("normal", None, None),
                ("hover", None, Some(index)),
                ("selected", Some(index), None),
                ("selected-hover", Some(index), Some(index)),
            ] {
                for width in [520.0, 900.0] {
                    let mut window = window_with_code_entry(true, width, 390.0);
                    window.selection = selection;
                    window.hover_row = hover;
                    let layout = compute_layout(&window);
                    let list = layout.list.unwrap();
                    let columns = layout.columns.unwrap();
                    let row = row_rect(list, index, window.scroll.offset);
                    let placement = row_icon_placement(row, ink, cell_width, cell_height);
                    let split_x = placement.cell.right() + placement.visual_pad / 2.0;
                    let image = render_rgba(&window, 1.0);
                    let (left, _, _, _, name_left) = rendered_row_ink_gaps(
                        &image,
                        row,
                        1.0,
                        split_x,
                        columns.name_column.right(),
                    );
                    assert!(
                        (left - (placement.ink_left - row.x)).abs() <= 1.0,
                        "{label} {state} {width} painted icon left {left} vs {}",
                        placement.ink_left - row.x
                    );
                    assert!(
                        (name_left - placement.name_ink_left).abs() <= 1.0,
                        "{label} {state} {width} painted name {name_left} vs fixed {}",
                        placement.name_ink_left
                    );
                    let modified_col = columns.modified_column.unwrap();
                    let text = listing_modified_text(&window.rows[index]);
                    let text_w = text_width(
                        &ui_style,
                        window.style.meta_size,
                        &text,
                        TextStyleWeight::Normal,
                    );
                    window.policy.show_size = false;
                    window.policy.show_modified = false;
                    let blank = render_rgba(&window, 1.0);
                    assert_eq!((image.0, image.1, image.2), (blank.0, blank.1, blank.2));
                    let mut max_ink = i32::MIN;
                    for y in row.y as i32..(row.bottom() as i32).min(image.1) {
                        for x in modified_col.x as i32..(row.right() as i32).min(image.0) {
                            let after = pixel(&image, x, y);
                            let before = pixel(&blank, x, y);
                            if after != before && after.0 > 130 && after.1 > 130 && after.2 > 130 {
                                max_ink = max_ink.max(x);
                            }
                        }
                    }
                    assert!(
                        max_ink > i32::MIN,
                        "{label} {state} {width} modified ink painted"
                    );
                    let right = row.right() - (max_ink + 1) as f64;
                    assert!(
                        modified_col.width
                            >= text_w + META_CELL_PAD_LEFT + META_CELL_PAD_RIGHT - 0.01,
                        "{label} {state} {width} modified column fits full date"
                    );
                    assert!(
                        (right - (META_CELL_PAD_RIGHT - 2.0)).abs() <= 1.5,
                        "{label} {state} {width} right inset {right}"
                    );
                }
            }
        }
    }

    #[test]
    fn popup_frost_backdrop_cache_reuses_and_invalidates() {
        let mut window = sample_window(false, 620.0, 390.0);
        let layout = compute_layout(&window);
        let arrow_index = layout
            .segments
            .iter()
            .position(|segment| segment.target.is_empty())
            .unwrap();
        window.breadcrumb_menu = Some(BreadcrumbMenu {
            arrow_index,
            parent: "/".into(),
            entries: vec![crate::browser::BreadcrumbEntry {
                label: "tinoy".into(),
                path: "/tinoy".into(),
                current: true,
            }],
            scroll_offset: 0.0,
            horizontal_scroll_offset: 0.0,
        });
        let _ = render_rgba(&window, 1.0);
        let first = {
            let cache = window.menu_frost_cache.borrow();
            let entry = cache.as_ref().unwrap();
            (entry.key, entry.surface.clone())
        };
        window.hover_breadcrumb_menu_row = Some(0);
        let _ = render_rgba(&window, 1.0);
        let second = {
            let cache = window.menu_frost_cache.borrow();
            let entry = cache.as_ref().unwrap();
            (entry.key, entry.surface.clone())
        };
        assert_eq!(first.0, second.0);
        assert!(std::rc::Rc::ptr_eq(&first.1, &second.1));
        window.selection = Some(1);
        let _ = render_rgba(&window, 1.0);
        let third = {
            let cache = window.menu_frost_cache.borrow();
            let entry = cache.as_ref().unwrap();
            (entry.key, entry.surface.clone())
        };
        assert_ne!(first.0, third.0);
        assert!(!std::rc::Rc::ptr_eq(&first.1, &third.1));
        window.rows[0].name = "renamed".into();
        window.rows[0].display_name = "renamed".into();
        let _ = render_rgba(&window, 1.0);
        let fourth = {
            let cache = window.menu_frost_cache.borrow();
            let entry = cache.as_ref().unwrap();
            (entry.key, entry.surface.clone())
        };
        assert_ne!(third.0, fourth.0);
        assert!(!std::rc::Rc::ptr_eq(&third.1, &fourth.1));
    }

    #[test]
    fn path_edit_draws_visible_focused_caret_and_selection() {
        let expected = (
            (FILES_CARET_INK.r * 255.0).round() as u8,
            (FILES_CARET_INK.g * 255.0).round() as u8,
            (FILES_CARET_INK.b * 255.0).round() as u8,
            255,
        );
        let mut window = sample_window(false, 620.0, 390.0);
        window.path = "/tmp/demo".into();
        window.path_bar.set_path("/tmp/demo");
        window.path_bar.begin_edit();
        window.path_bar.input_mut().set_cursor(4);
        let layout = compute_layout(&window);
        let outline = path_edit_box_rect(&layout);
        let content = path_edit_text_rect(&layout);
        let top = content.y - outline.y;
        let bottom = outline.bottom() - content.bottom();
        let left = content.x - outline.x;
        let right = outline.right() - content.right();
        assert!(top > 0.0);
        assert_eq!(top, bottom, "path input top and bottom padding match");
        assert_eq!(top, left, "path input left padding matches top padding");
        assert_eq!(left, right, "path input right padding matches left padding");
        let metrics = measure_canvas(|canvas| {
            text_layout(
                canvas,
                &UiStyle::builtin(),
                PATH_FONT_SIZE,
                window.style.ink,
                TextStyleWeight::Normal,
                window.path_bar.input().text(),
            )
            .1
        });
        let text_y = content.y + ((content.height - metrics.logical_height.ceil()) * 0.5).floor();
        let centered_y = content.y + (content.height - metrics.logical_height.ceil()) / 2.0;
        assert!(
            (text_y - centered_y).abs() <= 1.0,
            "path input text is vertically centered in its inner rect"
        );
        let caret_x = path_edit_caret_x(&window, &layout, 4).unwrap();
        let image = render_rgba(&window, 1.0);
        let y = (content.y + content.height / 2.0) as i32;
        let x = caret_x.round() as i32;
        let caret = pixel(&image, x, y);
        assert_eq!(caret, expected, "path caret uses constant neutral ink");
        let tint = Paint::from_rgb8(255, 0, 0, 1.0);
        window.style.accent = tint;
        window.style.hover = tint;
        window.style.selection = tint;
        let tinted = render_rgba(&window, 1.0);
        assert_eq!(
            pixel(&tinted, x, y),
            expected,
            "path caret keeps neutral ink when style accent and hover are tinted"
        );
        let end_cursor = window.path_bar.input().text().chars().count();
        window.path_bar.input_mut().set_cursor(end_cursor);
        let layout = compute_layout(&window);
        let end_caret_x =
            path_edit_caret_x(&window, &layout, window.path_bar.input().cursor()).unwrap();
        assert_ne!(end_caret_x, caret_x);
        let image = render_rgba(&window, 1.0);
        let end_caret = pixel(&image, end_caret_x.round() as i32, y);
        assert_eq!(
            end_caret, expected,
            "caret follows the cursor after editing with constant neutral ink"
        );
        assert_eq!(
            layout
                .hit_map(&window)
                .hit(point(layout.path_area.x + 10.0, 20.0)),
            Some(WidgetId(9))
        );
        window.path_bar.input_mut().select_all();
        let selected = render_rgba(&window, 1.0);
        assert_ne!(image.3, selected.3, "selection remains painted");
    }

    #[test]
    fn path_edit_box_has_symmetric_padding_and_centered_text() {
        let mut window = sample_window(false, 620.0, 390.0);
        window.path = "/home/tinoy".into();
        window.path_bar.set_path("/home/tinoy");
        window.path_bar.begin_edit();
        let layout = compute_layout(&window);
        let outline = path_edit_box_rect(&layout);
        let inner = path_edit_text_rect(&layout);
        let top = inner.y - outline.y;
        let bottom = outline.bottom() - inner.bottom();
        let left = inner.x - outline.x;
        let right = outline.right() - inner.right();
        assert!(top > 0.0);
        assert_eq!(top, bottom, "top and bottom padding match");
        assert_eq!(top, left, "left padding matches vertical padding");
        assert_eq!(left, right, "right padding matches left padding");
        let metrics = measure_canvas(|canvas| {
            text_layout(
                canvas,
                &UiStyle::builtin(),
                PATH_FONT_SIZE,
                window.style.ink,
                TextStyleWeight::Normal,
                window.path_bar.input().text(),
            )
            .1
        });
        let pixel_height = metrics.logical_height.ceil();
        let text_y = inner.y + ((inner.height - pixel_height) * 0.5).floor();
        let inner_center = inner.y + inner.height / 2.0;
        let text_center = text_y + pixel_height / 2.0;
        assert!(
            (inner_center - text_center).abs() <= 1.0,
            "text baseline is vertically centered in the inner rect"
        );
        let caret_x = path_edit_caret_x(&window, &layout, 0).unwrap();
        assert!(
            (caret_x - inner.x).abs() <= 0.01,
            "caret starts at the padded inner left edge"
        );
        assert_eq!(
            layout
                .hit_map(&window)
                .hit(point(outline.x + 1.0, outline.y + 1.0)),
            Some(WidgetId(9)),
            "padding stays inside the path input hit region"
        );
    }

    #[test]
    fn status_rename_caret_uses_constant_neutral_ink() {
        let expected = (
            (FILES_CARET_INK.r * 255.0).round() as u8,
            (FILES_CARET_INK.g * 255.0).round() as u8,
            (FILES_CARET_INK.b * 255.0).round() as u8,
            255,
        );
        let mut window = sample_window(false, 620.0, 390.0);
        window.selection = Some(0);
        assert!(window.begin_status_rename());
        window.status_rename.as_mut().unwrap().input.set_cursor(2);
        let layout = compute_layout(&window);
        let area = status_rename_area(&layout);
        let image = render_rgba(&window, 1.0);
        let mut found = 0usize;
        for y in area.y.floor() as i32..=area.bottom().ceil() as i32 {
            for x in area.x.floor() as i32..=area.right().ceil() as i32 {
                if pixel(&image, x, y) == expected {
                    found += 1;
                }
            }
        }
        assert!(found > 0, "rename caret paints constant neutral ink");
        let tint = Paint::from_rgb8(255, 0, 0, 1.0);
        window.style.accent = tint;
        window.style.hover = tint;
        window.style.selection = tint;
        let tinted = render_rgba(&window, 1.0);
        for y in area.y.floor() as i32..=area.bottom().ceil() as i32 {
            for x in area.x.floor() as i32..=area.right().ceil() as i32 {
                assert_eq!(
                    pixel(&image, x, y),
                    pixel(&tinted, x, y),
                    "rename caret keeps neutral ink when style accent and hover are tinted at ({x}, {y})"
                );
            }
        }
    }

    fn generated_large_entries(count: usize) -> Vec<DirEntry> {
        (0..count)
            .map(|index| {
                let is_dir = index % 17 == 0;
                let name = format!(
                    "{}entry-{index:05}-{}.{}",
                    if index % 23 == 0 { "dir_" } else { "file_" },
                    ["alpha", "beta", "gamma", "delta", "epsilon"][index % 5],
                    ["txt", "rs", "png", "json", "md"][index % 5]
                );
                DirEntry {
                    display_name: name.clone(),
                    hidden: index % 31 == 0,
                    path: format!("/tmp/generated-fixture/{name}"),
                    name,
                    kind: if is_dir {
                        crate::fs::EntryKind::Directory
                    } else {
                        crate::fs::EntryKind::File
                    },
                    is_dir,
                    is_symlink: false,
                    is_executable: index % 13 == 0,
                    size: if is_dir {
                        0
                    } else {
                        (index as u64 * 7919) % 9_000_000
                    },
                    modified_ms: 1_700_000_000_000 + index as u64 * 37_000,
                }
            })
            .collect()
    }

    fn generated_large_window(count: usize) -> BrowserWindow {
        let mut options = sample_options();
        options.width = 900.0;
        options.height = 720.0;
        options.show_hidden = true;
        let mut window = BrowserWindow::new(1, "/tmp/generated-fixture", options);
        window.items = generated_large_entries(count);
        window.rerender();
        window
    }

    #[test]
    fn scroll_frames_reuse_meta_widths_and_row_layouts_with_bounded_work() {
        let mut window = generated_large_window(3000);
        let layout = compute_layout(&window);
        let visible = layout.visible_row_range(&window).count();
        assert!(visible > 0 && visible < 40);
        assert_eq!(window.render_cache.borrow().meta_builds, 1);
        reset_text_layout_cache_stats();
        let map = layout.hit_map(&window);
        let row_regions = map
            .regions()
            .iter()
            .filter(|region| region.id.0 >= 1000 && region.id.0 < BREADCRUMB_ROW_HIT_BASE)
            .count();
        assert_eq!(row_regions, visible);

        let initial_bytes = render_rgba(&window, 1.0);
        assert_eq!(window.render_cache.borrow().meta_builds, 1);
        assert_eq!(window.render_cache.borrow().row_text_builds, visible as u64);
        let (_, first_misses) = text_layout_cache_stats();
        assert!(first_misses <= visible as u64 * 5 + 80);

        for _ in 0..20 {
            window.scroll.offset = 1500.0;
            let _ = compute_layout(&window);
        }
        assert_eq!(
            window.render_cache.borrow().meta_builds,
            1,
            "scroll layout reuses measured column widths"
        );

        window.scroll.offset = 0.0;
        let _ = render_rgba(&window, 1.0);
        window.scroll.offset = 4.0 * ROW_HEIGHT;
        let before = window.render_cache.borrow().row_text_builds;
        reset_text_layout_cache_stats();
        let _ = render_rgba(&window, 1.0);
        let after = window.render_cache.borrow().row_text_builds;
        assert_eq!(
            after - before,
            4,
            "scroll by four rows formats only new rows"
        );
        let (_, scroll_misses) = text_layout_cache_stats();
        assert!(
            scroll_misses <= 20,
            "scroll frame lays out only newly exposed rows: {scroll_misses}"
        );
        assert!(scroll_misses < visible as u64 * 4);

        window.scroll.offset = 200.0 * ROW_HEIGHT;
        let before = window.render_cache.borrow().row_text_builds;
        reset_text_layout_cache_stats();
        let _ = render_rgba(&window, 1.0);
        let after = window.render_cache.borrow().row_text_builds;
        assert_eq!(after - before, visible as u64);
        let (_, far_misses) = text_layout_cache_stats();
        assert!(
            far_misses <= visible as u64 * 4 + 20,
            "far scroll lays out visible rows only: {far_misses}"
        );

        window.scroll.offset = 0.0;
        let before = window.render_cache.borrow().row_text_builds;
        reset_text_layout_cache_stats();
        let back_bytes = render_rgba(&window, 1.0);
        let after = window.render_cache.borrow().row_text_builds;
        assert_eq!(after, before, "return scroll reuses cached row metadata");
        let (_, back_misses) = text_layout_cache_stats();
        assert_eq!(back_misses, 0, "return scroll reuses cached layouts");
        assert_eq!(
            initial_bytes.3, back_bytes.3,
            "cached scroll frame pixels stay stable"
        );
        assert!(window.render_cache.borrow().meta_builds == 1);
    }

    #[test]
    fn row_metadata_cache_stays_bounded_and_invalidates_by_identity() {
        let window = generated_large_window(3000);
        let rows = window.rows.clone();
        {
            let mut cache = window.render_cache.borrow_mut();
            for entry in &rows {
                let _ = cache.row_texts_mut(entry);
            }
            assert_eq!(cache.row_texts.len(), ROW_TEXT_CACHE_CAP);
        }
        let entry = rows[0].clone();
        {
            let mut cache = window.render_cache.borrow_mut();
            let _ = cache.row_texts_mut(&entry);
        }
        let before = window.render_cache.borrow().row_text_builds;
        {
            let mut cache = window.render_cache.borrow_mut();
            let changed = DirEntry {
                size: entry.size + 1,
                ..entry.clone()
            };
            let texts = cache.row_texts_mut(&changed);
            assert_eq!(texts.size_text, listing_size_text(&changed));
        }
        assert_eq!(window.render_cache.borrow().row_text_builds, before + 1);
    }

    #[test]
    fn blur_argb32_matches_reference_box_blur() {
        let mut buffer: Vec<u8> = (0..24).map(|index| (index * 37 % 251) as u8).collect();
        let mut reference = buffer.clone();
        let (width, height, radius) = (3usize, 2usize, 1usize);
        let kernel = 2 * radius + 1;
        let stride = width * 4;
        let mut tmp = vec![0u8; stride * height];
        for y in 0..height {
            for x in 0..width {
                let mut sum = [0usize; 4];
                for i in 0..kernel {
                    let sx = (x + i).saturating_sub(radius).min(width - 1);
                    let offset = y * stride + sx * 4;
                    for c in 0..4 {
                        sum[c] += usize::from(reference[offset + c]);
                    }
                }
                for c in 0..4 {
                    tmp[y * stride + x * 4 + c] = (sum[c] / kernel) as u8;
                }
            }
        }
        for x in 0..width {
            for y in 0..height {
                let mut sum = [0usize; 4];
                for i in 0..kernel {
                    let sy = (y + i).saturating_sub(radius).min(height - 1);
                    let offset = sy * stride + x * 4;
                    for c in 0..4 {
                        sum[c] += usize::from(tmp[offset + c]);
                    }
                }
                for c in 0..4 {
                    reference[y * stride + x * 4 + c] = (sum[c] / kernel) as u8;
                }
            }
        }
        glow::blur_argb32(&mut buffer, width, height, radius, 1);
        assert_eq!(buffer, reference);
    }

    #[test]
    fn popup_surface_cache_key_tracks_selection_and_rows_revisions() {
        let mut window = generated_large_window(120);
        let style = UiStyle::builtin();
        let rect = Rect::new(10.0, 10.0, 200.0, 160.0);
        let key = |window: &BrowserWindow| {
            let layout = compute_layout(window);
            popup_surface_cache_key(window, &layout, rect, &style, 1.0, 1.0)
        };
        let base = key(&window);
        assert!(window.select_all());
        let selected = key(&window);
        assert_ne!(selected, base, "selection revision invalidates popup cache");
        assert!(window.toggle_row(1));
        let toggled = key(&window);
        assert_ne!(
            toggled, selected,
            "picked row change invalidates popup cache"
        );
        window.rerender();
        assert_ne!(
            key(&window),
            toggled,
            "rows revision invalidates popup cache"
        );
    }

    #[test]
    fn premultiplied_preview_surface_handles_opaque_translucent_and_transparent_pixels() {
        let rgba = vec![255, 0, 0, 128, 10, 20, 30, 255, 99, 88, 77, 0];
        let surface = premultiplied_preview_surface(3, 1, &rgba).unwrap();
        let stride = surface.stride() as usize;
        let mut bytes = Vec::new();
        surface
            .with_data(|data| bytes.extend_from_slice(&data[..stride]))
            .unwrap();
        let pixel = |x: usize| {
            let offset = x * 4;
            if cfg!(target_endian = "little") {
                (
                    bytes[offset + 2],
                    bytes[offset + 1],
                    bytes[offset],
                    bytes[offset + 3],
                )
            } else {
                (
                    bytes[offset + 1],
                    bytes[offset + 2],
                    bytes[offset + 3],
                    bytes[offset],
                )
            }
        };
        assert_eq!(pixel(0), (128, 0, 0, 128));
        assert_eq!(pixel(1), (10, 20, 30, 255));
        assert_eq!(pixel(2), (0, 0, 0, 0));
    }

    #[test]
    fn drag_icon_surface_renders_emoji_and_count_badge_at_logical_size() {
        let single = render_drag_icon("📄", 1).unwrap();
        assert_eq!((single.width(), single.height()), (42, 42));
        let mut single_bytes = Vec::new();
        single
            .with_data(|data| single_bytes.extend_from_slice(data))
            .unwrap();
        assert_eq!(single_bytes[3], 0, "rounded icon corner stays transparent");
        assert!(
            single_bytes.chunks_exact(4).any(|pixel| pixel[3] > 0),
            "drag icon paints visible content"
        );
        let multi = render_drag_icon("📄", 3).unwrap();
        let mut multi_bytes = Vec::new();
        multi
            .with_data(|data| multi_bytes.extend_from_slice(data))
            .unwrap();
        assert_eq!((multi.width(), multi.height()), (42, 42));
        assert_ne!(single_bytes, multi_bytes, "count badge changes the icon");
    }

    #[test]
    fn idle_advance_flicks_skips_layout_and_text_work() {
        let mut window = generated_large_window(3000);
        reset_text_layout_cache_stats();
        assert!(!window.advance_flicks(1_000));
        assert_eq!(window.render_cache.borrow().meta_builds, 0);
        assert_eq!(text_layout_cache_stats(), (0, 0));
    }

    #[test]
    fn selected_and_hover_glow_frames_reuse_cached_layouts() {
        let mut window = generated_large_window(120);
        window.picked = window.rows[0..8]
            .iter()
            .map(|entry| entry.path.clone())
            .collect();
        window.selection = Some(0);
        window.hover_row = Some(10);
        let first = render_rgba(&window, 1.0);
        let bounds_builds = window.render_cache.borrow().icon_bounds_builds;
        reset_text_layout_cache_stats();
        let second = render_rgba(&window, 1.0);
        let (_, misses) = text_layout_cache_stats();
        assert_eq!(misses, 0, "glow frames must reuse cached text layouts");
        assert_eq!(
            window.render_cache.borrow().icon_bounds_builds,
            bounds_builds,
            "visible rows reuse cached icon ink bounds"
        );
        assert_eq!(first.3, second.3, "reused layouts paint identical pixels");
    }
}
