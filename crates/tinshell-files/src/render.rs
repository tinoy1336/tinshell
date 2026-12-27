//! Deterministic Cairo/Pango drawing for the file browser.

use std::cell::{Cell, RefCell};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use cairo::ImageSurface;

use tinshell_draw::{
    Canvas, CornerRadii, Frost, LayoutMetrics, Paint, Rect, TextStyle, TextStyleWeight,
};
use tinshell_media::animated::AnimationFrame;
use tinshell_ui::confirm_popup::ConfirmPopupLayout;
use tinshell_ui::file_browser::{
    ColumnHeaderCell, ColumnHeaderState, ColumnKey, column_header_title_width,
    column_indicator_rect, column_min_widths, column_separator_hits, draw_card_window_chrome,
    draw_card_window_outline, draw_column_headers, draw_column_separators, draw_row_glow,
    draw_text_field, resolve_column_widths,
};
use tinshell_ui::glow::{self, HOVER_GLOW_BLUR, HOVER_GLOW_COLOUR};
use tinshell_ui::headless::{HeadlessSurface, RenderTarget, UiError};
use tinshell_ui::image::{fit_rect, paint_image, try_paint_rgba_gpu};
use tinshell_ui::pango::Layout;
use tinshell_ui::path_navigator::{
    self, BreadcrumbBase, BreadcrumbSegment, PATH_FONT_SIZE, PathNavigatorPalette,
    PathNavigatorState, PathScrollLayout,
};
#[cfg(test)]
use tinshell_ui::path_navigator::{
    PATH_INDICATOR_HEIGHT, PATH_INDICATOR_WIDTH, PATH_PAD_X, SEPARATOR_FONT_SIZE,
};
use tinshell_ui::popup_surface::{self, PopupFadePhase};
use tinshell_ui::preview_divider::{self, DIVIDER_HIT_WIDTH, PANED_HANDLE_STRIP};
use tinshell_ui::scroll::{
    SCROLLBAR_MIN_THUMB, SCROLLBAR_RIGHT_INSET, SCROLLBAR_THIN_ALPHA, SCROLLBAR_THIN_WIDTH,
    ScrollState, Scrollbar, ScrollbarOrientation, ScrollbarSpec, ScrollbarVisibility,
};
use tinshell_ui::tooltip;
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
const PATH_CONTENT_HEIGHT: f64 = 28.0;
const PATH_EDIT_PAD: f64 = 4.0;
const ENTRY_PAD_X: f64 = 8.0;
const ENTRY_PAD_Y: f64 = 3.0;
#[cfg(test)]
const HEADER_TITLE_FONT_SIZE: f64 = LIVE_INHERITED_FONT_SIZE * 0.9;
const FILES_CARET_INK: Paint = Paint::new(166.0 / 255.0, 166.0 / 255.0, 166.0 / 255.0, 1.0);
const META_CELL_PAD_LEFT: f64 = 7.0;
const META_CELL_PAD_RIGHT: f64 = 18.0;
const META_CELL_EXTRA: f64 = META_CELL_PAD_LEFT + META_CELL_PAD_RIGHT;
const CELL_PAD_X: f64 = 6.0;
const CELL_PAD_Y: f64 = 8.0;
const GRAB_RESERVE: f64 = 8.0;
pub const BREADCRUMB_MENU_ROW_HEIGHT: f64 = path_navigator::BREADCRUMB_MENU_ROW_HEIGHT;
pub const BREADCRUMB_MENU_FONT_SIZE: f64 = path_navigator::BREADCRUMB_MENU_FONT_SIZE;
pub const BREADCRUMB_MENU_PAD_X: f64 = path_navigator::BREADCRUMB_MENU_PAD_X;
pub const BREADCRUMB_MENU_GLOW_PAD_Y: f64 = path_navigator::BREADCRUMB_MENU_GLOW_PAD_Y;
pub const BREADCRUMB_MENU_OUTER_PAD: f64 = path_navigator::BREADCRUMB_MENU_OUTER_PAD;
pub const BREADCRUMB_MENU_MAX_WIDTH: f64 = path_navigator::BREADCRUMB_MENU_MAX_WIDTH;
pub const HEADER_ABSORB_HIT_ID: u64 = 15;
pub const PATH_SEGMENT_HIT_BASE: u64 = 20_000;
pub const PATH_SEGMENT_HIT_END: u64 = 29_999;
pub const BREADCRUMB_MENU_HIT_ID: u64 = 14;
pub const BREADCRUMB_ROW_HIT_BASE: u64 = 10_000;
#[cfg(test)]
const BREADCRUMB_MENU_BLUR_RADIUS: f64 = popup_surface::POPUP_MENU_BLUR_RADIUS;
pub(crate) const BREADCRUMB_H_SCROLLBAR_SPEC: ScrollbarSpec =
    path_navigator::BREADCRUMB_H_SCROLLBAR_SPEC;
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
const PREVIEW_GLYPH_HIDDEN_HIDE: &str = "\u{f179e}";
const PREVIEW_GLYPH_EYE_OFF: &str = "\u{f0209}";
#[cfg(test)]
const PREVIEW_GLYPH_CHEVRON: &str = tinshell_ui::path_navigator::PATH_CHEVRON;
const PRIMARY_INK: Paint = Paint::new(26.0 / 255.0, 26.0 / 255.0, 26.0 / 255.0, 1.0);
const HEADER_INK: Paint = Paint::new(1.0, 1.0, 1.0, 0.4);

/// One placed header control.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ControlPlacement {
    pub control: BrowserControl,
    pub rect: Rect,
}

/// One placed path bar segment.
pub type SegmentPlacement = BreadcrumbSegment;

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
    bases: Vec<BreadcrumbBase>,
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

/// Geometry of an open breadcrumb sibling-directory popup.
pub use tinshell_ui::path_navigator::BreadcrumbPopupLayout as BreadcrumbMenuLayout;
/// Visible sibling-directory row in a breadcrumb popup.
pub use tinshell_ui::path_navigator::BreadcrumbPopupRowLayout as BreadcrumbMenuRowLayout;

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
            let nav = path_navigator::PathNavigatorLayout {
                area: self.path_area,
                segments: self.segments.clone(),
                path_scroll: self.path_scroll,
            };
            for (clipped, index) in path_navigator::breadcrumb_hit_boxes(&nav) {
                map.push(
                    HitRegion::new(WidgetId(PATH_SEGMENT_HIT_BASE + index as u64), clipped)
                        .focusable(),
                );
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
            for (id, _, rect) in column_separator_hits(
                columns.header,
                columns.name_column.height,
                columns.size_column.map(|column| column.x),
                columns.modified_column.map(|column| column.x),
            ) {
                map.push(HitRegion::new(WidgetId(id), rect).cursor(CursorRole::EwResize));
            }
        }
        if let Some(menu) = &self.breadcrumb_menu
            && window.breadcrumb_menu_interactive()
        {
            map.push(HitRegion::new(WidgetId(BREADCRUMB_MENU_HIT_ID), menu.rect).scrollable());
            for (rect, index) in path_navigator::breadcrumb_popup_hit_rows(menu) {
                map.push(
                    HitRegion::new(WidgetId(BREADCRUMB_ROW_HIT_BASE + index as u64), rect)
                        .focusable(),
                );
            }
            if let Some(hit) = path_navigator::breadcrumb_popup_scrollbar_hit(menu) {
                map.push(HitRegion::new(WidgetId(660), hit).cursor(CursorRole::Grab));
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

/// Minimum widths that still show each column's title.
pub(crate) fn column_title_widths(window: &BrowserWindow) -> (f64, f64, f64) {
    let visible = if window.rows.is_empty() {
        Vec::new()
    } else {
        window.policy.visible_columns()
    };
    column_min_widths(
        visible.contains(&SortKey::Size),
        visible.contains(&SortKey::Modified),
    )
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
    resolve_column_widths(
        listing_width,
        meta_column_widths(window),
        column_title_widths(window),
        window.column_widths,
    )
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
            let split = preview_divider::layout_preview_divider(body, stored, list_min);
            divider_x = Some(split.divider_x);
            preview_outer = Some(split.outer);
            list = Some(split.list);
            preview = Some(compute_preview_layout(
                &window.preview,
                split.pane,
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
        Some(path_navigator::layout_breadcrumb_popup(
            menu, arrow, surface, &style,
        ))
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
    let bases = path_navigator::breadcrumb_bases(style, &items);
    let content_width = path_navigator::breadcrumb_content_width(&bases);
    let mut cache = window.render_cache.borrow_mut();
    cache.path_segments = Some(PathSegmentsCache {
        path: window.path_bar.path().to_string(),
        bases,
        content_width,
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
    let layout = path_navigator::layout_path_navigator(area, window.path_scroll, &cached.bases);
    (layout.segments, layout.path_scroll)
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
        BrowserControl::Hidden if window.show_hidden => PREVIEW_GLYPH_HIDDEN_HIDE,
        BrowserControl::Preview if !window.preview_session.enabled => PREVIEW_GLYPH_EYE_OFF,
        _ => control.glyph(),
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
    draw_card_window_chrome(canvas, layout.surface, window.style.card, square_corners);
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
    draw_card_window_outline(canvas, layout.surface, square_corners);
}

/// Frost fill requested by the breadcrumb sibling-directory popup.
pub fn breadcrumb_menu_frost(style: &UiStyle) -> Frost {
    Frost {
        colour: style.panel,
        radius: popup_surface::POPUP_MENU_BLUR_RADIUS,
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
    let (scale_x, scale_y) = canvas
        .context()
        .user_to_device_distance(1.0, 1.0)
        .map(|(sx, sy)| (sx.abs(), sy.abs()))
        .unwrap_or((1.0, 1.0));
    let key = popup_surface_cache_key(window, layout, menu_layout.rect, ui_style, scale_x, scale_y);
    let drop_hover_row = match window.drop_target {
        Some(DropHoverTarget::BreadcrumbPopupRow(index)) => Some(index),
        _ => None,
    };
    let mut cache = window.menu_frost_cache.borrow_mut();
    let _ = path_navigator::draw_breadcrumb_popup(
        canvas,
        ui_style,
        ui_style.ink,
        ui_style.accent,
        menu,
        menu_layout,
        path_navigator::BreadcrumbPopupState {
            hover_row: window.hover_breadcrumb_menu_row,
            drop_row: drop_hover_row,
            drop_pulse: window.drop_pulse_alpha(),
        },
        window.style.card,
        key,
        &mut cache,
        opacity,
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
    Some(tooltip::tooltip_rect(
        &ui_style.font_family,
        anchor,
        layout.surface,
        text,
        window.style.ink,
    ))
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
    let _ = tooltip::draw_tooltip(
        canvas,
        &ui_style.font_family,
        anchor,
        layout.surface,
        text,
        window.style.ink,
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
    let drop_segment = match window.drop_target {
        Some(DropHoverTarget::BreadcrumbSegment(index)) => Some(index),
        _ => None,
    };
    let drawn = path_navigator::draw_path_navigator(
        canvas,
        ui_style,
        &path_navigator::PathNavigatorLayout {
            area: layout.path_area,
            segments: layout.segments.clone(),
            path_scroll: layout.path_scroll,
        },
        PathNavigatorPalette {
            ink: window.style.ink,
            dim: window.style.dim,
            accent: window.style.accent,
        },
        PathNavigatorState {
            hovered: window.hover_segment,
            drop_target: drop_segment,
            drop_pulse: window.drop_pulse_alpha(),
        },
    );
    let _ = drawn;
    #[cfg(test)]
    {
        window.render_cache.borrow_mut().path_drawn_segments += drawn as u64;
    }
}

fn draw_path_entry(
    canvas: &Canvas,
    window: &BrowserWindow,
    layout: &BrowserLayout,
    ui_style: &UiStyle,
) {
    let content = path_edit_text_rect(layout);
    let text_style = entry_text_style(ui_style, PATH_FONT_SIZE, window.style.ink);
    let _ = draw_text_field(
        canvas,
        content,
        window.path_bar.input(),
        &text_style,
        None,
        true,
        window.caret_pulse.opacity(window.now_ms),
        FILES_CARET_INK,
        Paint::new(53.0 / 255.0, 132.0 / 255.0, 228.0 / 255.0, 0.3),
    );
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
    let mut headers = vec![ColumnHeaderCell {
        key: ColumnKey::Name,
        title: "name",
        cell: columns.name_header,
        first: true,
    }];
    if let Some(cell) = columns.size_header {
        headers.push(ColumnHeaderCell {
            key: ColumnKey::Size,
            title: "size",
            cell,
            first: false,
        });
    }
    if let Some(cell) = columns.modified_header {
        headers.push(ColumnHeaderCell {
            key: ColumnKey::Modified,
            title: "modified",
            cell,
            first: false,
        });
    }
    let sort_key = |key: SortKey| match key {
        SortKey::Name => ColumnKey::Name,
        SortKey::Size => ColumnKey::Size,
        SortKey::Modified => ColumnKey::Modified,
    };
    draw_column_headers(
        canvas,
        ui_style,
        &headers,
        ColumnHeaderState {
            sorted: Some(sort_key(window.order.key)),
            ascending: window.order.ascending,
            hovered: window.hover_column.map(sort_key),
        },
        HEADER_INK,
        window.style.ink,
    );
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
    let mut boundaries = Vec::new();
    if let Some(size) = columns.size_column {
        boundaries.push(size.x);
    }
    if let Some(modified) = columns.modified_column {
        boundaries.push(modified.x);
    }
    draw_column_separators(
        canvas,
        columns.header,
        columns.name_column.height,
        &boundaries,
    );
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
    if window.preview.mode == PreviewMode::Pane
        && let Some(divider) = layout.divider_x
    {
        preview_divider::draw_preview_divider_line(canvas, outer, divider, window.style.hairline);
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
    window.caret_pulse.touch(window.now_ms);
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
    window.caret_pulse.touch(window.now_ms);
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
    let area = status_rename_area(layout);
    let text_style = entry_text_style(ui_style, STATUS_FONT_SIZE, window.style.ink);
    let _ = draw_text_field(
        canvas,
        area,
        &rename.input,
        &text_style,
        None,
        true,
        window.caret_pulse.opacity(window.now_ms),
        FILES_CARET_INK,
        Paint::new(53.0 / 255.0, 132.0 / 255.0, 228.0 / 255.0, 0.3),
    );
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
mod tests;
