//! Deterministic Cairo/Pango drawing for the chooser dialog.

use std::cell::RefCell;
use std::collections::HashMap;

use tinshell_draw::{
    Canvas, CornerRadii, GskShadow, Paint, Point, Rect, TextStyle, TextStyleWeight,
};
use tinshell_theme::{Colour, FONT_FAMILY};
use tinshell_ui::image::{fit_rect, paint_image};
use tinshell_ui::scroll::draw_overlay_scrollbar;
use tinshell_ui::text::{TextAlign, style_text};
use tinshell_ui::{LIVE_INHERITED_FONT_SIZE, UiStyle};

use crate::config::PortalAppearance;
use crate::fs::{SortKey, basename, glyph_for, listing_meta};
use crate::preview::PreviewContent;
pub use crate::preview::{
    GLYPH_PREVIEW_AUDIO, GLYPH_PREVIEW_FILE, GLYPH_PREVIEW_FOLDER, GLYPH_PREVIEW_IMAGE,
    GLYPH_PREVIEW_VIDEO,
};
use crate::window::{ChooserWindow, Modal};

/// Card header height including its bottom hairline.
pub const HEADER_HEIGHT: f64 = 47.0;
/// Status bar height.
pub const STATUS_HEIGHT: f64 = 26.0;
/// Separator and action bar height below the status bar.
pub const ACTION_SEPARATOR_HEIGHT: f64 = 1.0;
pub const ACTION_HEIGHT: f64 = 34.0;
const ACTION_BAR_PAD_Y: f64 = 6.0;
const ACTION_BAR_PAD_X: f64 = 8.0;
const ACTION_BAR_GAP: f64 = 8.0;
const ACTION_BAR_HEIGHT: f64 = ACTION_HEIGHT + 2.0 * ACTION_BAR_PAD_Y;
/// Places rail width.
pub const PLACES_WIDTH: f64 = 150.0;
/// Listing row height.
pub const ROW_HEIGHT: f64 = 46.0;
/// Listing column header height.
pub const COLUMN_HEADER_HEIGHT: f64 = 20.0;
const COLUMN_TITLE_PAD_X: f64 = 6.0;
const COLUMN_TITLE_SPACING: f64 = 9.0;
const HEADER_BUTTON_EXTRA: f64 = 34.0;
const META_CELL_EXTRA: f64 = 13.0;
const SORT_ARROW_WIDTH: f64 = 10.0;
const SORT_ARROW_HEIGHT: f64 = 5.0;
const HEADER_BASELINE_NUDGE: f64 = 0.25;
const ENTRY_FONT_SIZE: f64 = 16.0;
const ENTRY_NATURAL_WIDTH: f64 = 168.0;
const PREVIEW_ACTION_FONT_SIZE: f64 = LIVE_INHERITED_FONT_SIZE;
const PREVIEW_SPACING: f64 = 6.0;
const PREVIEW_DETAILS_COLUMN_SPACING: f64 = 10.0;
const PREVIEW_DETAILS_ROW_SPACING: f64 = 2.0;
const PREVIEW_BUTTON_PAD_X: f64 = 10.0;
const PREVIEW_BUTTON_PAD_Y: f64 = 3.0;
const PREVIEW_BUTTON_MIN_HEIGHT: f64 = 34.0;
const PANED_HANDLE_STRIP: f64 = 9.0;
pub const PLACE_ROW_STRIDE: f64 = 28.0;
pub const PLACE_ROW_HEIGHT: f64 = 26.0;
/// Panel corner radius token.
pub const PANEL_RADIUS: f64 = 14.0;

pub const GLYPH_BACK: &str = "\u{f004d}";
pub const GLYPH_FWD: &str = "\u{f0054}";
pub const GLYPH_UP: &str = "\u{f005d}";
pub const GLYPH_RELOAD: &str = "\u{f0453}";
pub const GLYPH_EYE: &str = "\u{f0208}";
pub const GLYPH_EYE_OFF: &str = "\u{f0209}";
pub const GLYPH_HIDDEN_SHOW: &str = "\u{f178a}";
pub const GLYPH_HIDDEN_HIDE: &str = "\u{f179e}";
pub const GLYPH_HOME: &str = "\u{f02de}";
pub const GLYPH_CHEVRON: &str = "\u{f0142}";

const PRIMARY_INK: Paint = Paint::new(26.0 / 255.0, 26.0 / 255.0, 26.0 / 255.0, 1.0);

/// Hover state supplied by the UI input layer for one frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ChooserHover {
    pub row: Option<usize>,
    pub place: Option<usize>,
    pub back: bool,
    pub forward: bool,
    pub up: bool,
    pub hidden: bool,
    pub reload: bool,
    pub preview: bool,
    pub preview_open: bool,
    pub filter: bool,
    pub filter_open: bool,
    pub filter_option: Option<usize>,
    pub cancel: bool,
    pub accept: bool,
    pub modal_primary: bool,
    pub modal_secondary: bool,
}

/// Derived palette tokens for the chooser.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChooserPalette {
    pub ink: Paint,
    pub text: Paint,
    pub icon: Paint,
    pub muted: Paint,
    pub dim: Paint,
    pub accent: Paint,
    pub selection: Paint,
    pub hover: Paint,
    pub card: Paint,
    pub card_solid: Paint,
    pub hairline: Paint,
    pub surface: Paint,
}

impl ChooserPalette {
    pub fn from_appearance(appearance: &PortalAppearance) -> Self {
        let text = parse_colour(&appearance.text_colour, 1.0);
        Self {
            ink: text,
            text: text.with_alpha(0.65),
            icon: text.with_alpha(0.85),
            muted: text.with_alpha(0.5),
            dim: text.with_alpha(0.4),
            accent: parse_colour(&appearance.accent_colour, 1.0),
            selection: parse_colour(&appearance.selection_colour, 0.35),
            hover: parse_colour(&appearance.hover_colour, 0.08),
            card: parse_colour(&appearance.card_colour, appearance.card_alpha),
            card_solid: parse_colour(&appearance.card_colour, 1.0),
            hairline: Paint::new(1.0, 1.0, 1.0, 0.06),
            surface: Paint::from_rgb8(26, 29, 36, 1.0),
        }
    }
}

/// Parse `#rrggbb` or `rgb()/rgba()` colour strings.
pub fn parse_colour(text: &str, default_alpha: f64) -> Paint {
    let trimmed = text.trim();
    if let Some(hex) = trimmed.strip_prefix('#') {
        if hex.len() == 6 {
            let r = u8::from_str_radix(&hex[0..2], 16).unwrap_or(0);
            let g = u8::from_str_radix(&hex[2..4], 16).unwrap_or(0);
            let b = u8::from_str_radix(&hex[4..6], 16).unwrap_or(0);
            return Paint::from_rgb8(r, g, b, default_alpha);
        }
        if let Ok(colour) = Colour::hex(trimmed) {
            let (r, g, b, _) = colour.channels();
            return Paint::new(r, g, b, default_alpha);
        }
    }
    if let Some(inner) = trimmed
        .strip_prefix("rgba(")
        .or_else(|| trimmed.strip_prefix("rgb("))
        .and_then(|rest| rest.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
        if parts.len() >= 3 {
            let r = parts[0].parse::<f64>().unwrap_or(0.0) / 255.0;
            let g = parts[1].parse::<f64>().unwrap_or(0.0) / 255.0;
            let b = parts[2].parse::<f64>().unwrap_or(0.0) / 255.0;
            let a = if parts.len() >= 4 {
                parts[3].parse::<f64>().unwrap_or(default_alpha)
            } else {
                default_alpha
            };
            return Paint::new(r, g, b, a);
        }
    }
    Paint::new(1.0, 1.0, 1.0, default_alpha)
}

/// Geometry of one rendered chooser frame.
#[derive(Debug, Clone, PartialEq)]
pub struct ChooserLayout {
    pub surface: Rect,
    pub header: Rect,
    pub header_content: Rect,
    pub back_button: Rect,
    pub forward_button: Rect,
    pub up_button: Rect,
    pub path_area: Rect,
    pub hidden_button: Rect,
    pub reload_button: Rect,
    pub body: Rect,
    pub places: Rect,
    pub listing: Rect,
    pub preview: Option<Rect>,
    pub status: Rect,
    pub action_separator_y: f64,
    pub action_bar: Rect,
    pub filter_dropdown: Option<Rect>,
    pub name_entry: Option<Rect>,
    pub preview_toggle: Rect,
    pub cancel_button: Rect,
    pub accept_button: Rect,
    pub columns: ColumnLayout,
}

/// Listing column rectangles.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColumnLayout {
    pub header: Rect,
    pub name_header: Rect,
    pub size_header: Rect,
    pub modified_header: Rect,
    pub name_column: Rect,
    pub size_column: Rect,
    pub modified_column: Rect,
}

impl ColumnLayout {
    /// Full cell rectangle for one column, header included.
    pub fn column(&self, key: SortKey) -> Rect {
        match key {
            SortKey::Name => Rect::new(
                self.name_column.x,
                self.header.y,
                self.name_column.width,
                self.header.height + self.name_column.height,
            ),
            SortKey::Size => Rect::new(
                self.size_column.x,
                self.header.y,
                self.size_column.width,
                self.header.height + self.size_column.height,
            ),
            SortKey::Modified => Rect::new(
                self.modified_column.x,
                self.header.y,
                self.modified_column.width,
                self.header.height + self.modified_column.height,
            ),
        }
    }

    /// Header cell rectangle used for painting clips and header clicks.
    pub fn header_cell(&self, key: SortKey) -> Rect {
        let column = self.column(key);
        Rect::new(column.x, self.header.y, column.width, self.header.height)
    }
}

fn meta_column_widths(rows: &[crate::fs::DirEntry], meta_size: f64) -> (f64, f64, f64) {
    let style = preview_style();
    let header = |title: &str| {
        measure_text_width(
            title,
            &style_text(
                &style,
                HEADER_FONT_SIZE,
                Paint::new(1.0, 1.0, 1.0, 1.0),
                TextStyleWeight::Bold,
            ),
        ) + HEADER_BUTTON_EXTRA
    };
    let name = header("name");
    let meta_style = style_text(
        &style,
        meta_size,
        Paint::new(1.0, 1.0, 1.0, 1.0),
        TextStyleWeight::Normal,
    );
    let mut size_cell = 0.0_f64;
    let mut modified_cell = 0.0_f64;
    for entry in rows {
        let (size_text, date_text) = listing_meta(entry);
        if !size_text.is_empty() {
            size_cell =
                size_cell.max(measure_text_width(&size_text, &meta_style) + META_CELL_EXTRA);
        }
        if !date_text.is_empty() {
            modified_cell =
                modified_cell.max(measure_text_width(&date_text, &meta_style) + META_CELL_EXTRA);
        }
    }
    let size = header("size").max(size_cell);
    let modified = header("modified").max(modified_cell);
    (name, size, modified)
}

impl ChooserLayout {
    /// Compute layout for the current chooser state.
    pub fn compute(window: &ChooserWindow) -> Self {
        let (width, height) = window.surface_size();
        let surface = Rect::new(0.0, 0.0, width, height);
        let header = Rect::new(0.0, 0.0, width, HEADER_HEIGHT);
        let header_content = Rect::new(8.0, 6.0, width - 16.0, 34.0);
        let back_button = Rect::new(7.0, 6.0, 32.0, 34.0);
        let forward_button = Rect::new(41.0, 6.0, 32.0, 34.0);
        let up_button = Rect::new(75.0, 6.0, 32.0, 34.0);
        let hidden_button = Rect::new(width - 75.0, 6.0, 32.0, 34.0);
        let reload_button = Rect::new(width - 41.0, 6.0, 32.0, 34.0);
        let path_area = Rect::new(110.0, 6.0, (width - 186.0).max(0.0), 34.0);
        let action_separator_y = height - ACTION_BAR_HEIGHT - ACTION_SEPARATOR_HEIGHT;
        let action_bar = Rect::new(
            0.0,
            action_separator_y + ACTION_SEPARATOR_HEIGHT,
            width,
            ACTION_BAR_HEIGHT,
        );
        let status = Rect::new(
            0.0,
            action_separator_y - STATUS_HEIGHT,
            width,
            STATUS_HEIGHT,
        );
        let body = Rect::new(
            0.0,
            HEADER_HEIGHT,
            width,
            (status.y - HEADER_HEIGHT).max(0.0),
        );
        let places = Rect::new(
            0.0,
            HEADER_HEIGHT + 1.0,
            PLACES_WIDTH,
            (status.y - 48.0).max(0.0),
        );
        let rail_height = (status.y - 48.0).max(0.0);
        let rows = window.visible_entries();
        let (name_min, size_width, modified_width) =
            meta_column_widths(&rows, window.settings.list_meta_size());
        let list_min = name_min + size_width + modified_width;
        let paned_total = (width - PLACES_WIDTH).max(0.0);
        let (listing, preview) = if window.preview_session.enabled {
            let stored = window.preview_width().max(0.0);
            let min_position = list_min + PANED_HANDLE_STRIP;
            let position = (paned_total - stored - PANED_HANDLE_STRIP)
                .max(min_position)
                .clamp(1.0, (paned_total - 1.0).max(1.0));
            let list_width = (position - PANED_HANDLE_STRIP).max(0.0);
            let listing = Rect::new(PLACES_WIDTH, 48.0, list_width, rail_height);
            let outer_x = PLACES_WIDTH + position;
            let pane = Rect::new(
                outer_x + 1.0,
                48.0,
                (width - (outer_x + 1.0)).max(0.0),
                rail_height,
            );
            (listing, Some(pane))
        } else {
            (
                Rect::new(
                    PLACES_WIDTH,
                    48.0,
                    (width - PLACES_WIDTH - 8.0).max(0.0),
                    rail_height,
                ),
                None,
            )
        };
        let columns = compute_columns(listing, (name_min, size_width, modified_width));
        let action_y = action_bar.y + ACTION_BAR_PAD_Y;
        let accept_label = window.accept_text();
        let accept_width =
            measure_text_width(&accept_label, &action_text_style(TextStyleWeight::SemiBold)) + 20.0;
        let accept_button = Rect::new(
            width - ACTION_BAR_PAD_X - accept_width,
            action_y,
            accept_width,
            ACTION_HEIGHT,
        );
        let cancel_width =
            measure_text_width("Cancel", &action_text_style(TextStyleWeight::Bold)) + 20.0;
        let cancel_button = Rect::new(
            accept_button.x - ACTION_BAR_GAP - cancel_width,
            action_y,
            cancel_width,
            ACTION_HEIGHT,
        );
        let content_left = ACTION_BAR_PAD_X;
        let content_right = width - ACTION_BAR_PAD_X;
        let content_width = (content_right - content_left).max(0.0);
        let preview_width = 32.0;
        let has_filter = window.active_filter_name().is_some();
        let has_name = window.is_save();
        let children = 4 + usize::from(has_filter) + usize::from(has_name);
        let gaps = (children.saturating_sub(1)) as f64 * ACTION_BAR_GAP;
        let fixed = preview_width + cancel_width + accept_width;
        let entry_natural = if has_name { ENTRY_NATURAL_WIDTH } else { 0.0 };
        let filter_natural = window.active_filter_name().map(filter_natural_width);
        let max_filter = if has_filter {
            (content_width - gaps - fixed - entry_natural).max(0.0)
        } else {
            0.0
        };
        let filter_width = filter_natural.map(|natural| natural.min(max_filter));
        let remaining =
            (content_width - gaps - fixed - entry_natural - filter_width.unwrap_or(0.0)).max(0.0);
        let (entry_width, _spacer_width) = if has_name {
            let share = (remaining / 2.0).floor();
            (entry_natural + share, share)
        } else {
            (0.0, remaining)
        };
        let mut cursor_x = content_left;
        let filter_dropdown = filter_width.map(|width| {
            let rect = Rect::new(cursor_x, action_y, width, ACTION_HEIGHT);
            cursor_x = rect.right() + ACTION_BAR_GAP;
            rect
        });
        let name_entry = has_name.then(|| {
            let rect = Rect::new(cursor_x, action_y, entry_width, ACTION_HEIGHT);
            cursor_x = rect.right() + ACTION_BAR_GAP;
            rect
        });
        let preview_toggle = Rect::new(cursor_x, action_y, preview_width, ACTION_HEIGHT);
        Self {
            surface,
            header,
            header_content,
            back_button,
            forward_button,
            up_button,
            path_area,
            hidden_button,
            reload_button,
            body,
            places,
            listing,
            preview,
            status,
            action_separator_y,
            action_bar,
            filter_dropdown,
            name_entry,
            preview_toggle,
            cancel_button,
            accept_button,
            columns,
        }
    }

    /// Row rectangle for one visible row index.
    pub fn row_rect(&self, index: usize, scroll: f64) -> Rect {
        Rect::new(
            self.listing.x + 2.0,
            self.listing.y + COLUMN_HEADER_HEIGHT + index as f64 * ROW_HEIGHT - scroll,
            (self.listing.width - 4.0).max(0.0),
            ROW_HEIGHT,
        )
    }
}

fn compute_columns(listing: Rect, widths: (f64, f64, f64)) -> ColumnLayout {
    let header = Rect::new(listing.x, listing.y, listing.width, COLUMN_HEADER_HEIGHT);
    let (name_min, size_width, modified_width) = widths;
    let name_width = (listing.width - size_width - modified_width).max(name_min);
    let size_column = Rect::new(
        listing.x + name_width,
        listing.y + COLUMN_HEADER_HEIGHT,
        size_width,
        (listing.height - COLUMN_HEADER_HEIGHT).max(0.0),
    );
    let modified_column = Rect::new(
        size_column.right(),
        listing.y + COLUMN_HEADER_HEIGHT,
        modified_width,
        (listing.height - COLUMN_HEADER_HEIGHT).max(0.0),
    );
    let name_column = Rect::new(
        listing.x,
        listing.y + COLUMN_HEADER_HEIGHT,
        name_width,
        (listing.height - COLUMN_HEADER_HEIGHT).max(0.0),
    );
    let title_pad = COLUMN_TITLE_PAD_X;
    let name_header = Rect::new(
        listing.x + title_pad,
        listing.y,
        (name_width - 2.0 * title_pad).max(0.0),
        COLUMN_HEADER_HEIGHT,
    );
    let size_header = Rect::new(
        size_column.x + title_pad,
        listing.y,
        (size_width - 2.0 * title_pad).max(0.0),
        COLUMN_HEADER_HEIGHT,
    );
    let modified_header = Rect::new(
        modified_column.x + title_pad,
        listing.y,
        (modified_width - 2.0 * title_pad).max(0.0),
        COLUMN_HEADER_HEIGHT,
    );
    ColumnLayout {
        header,
        name_header,
        size_header,
        modified_header,
        name_column,
        size_column,
        modified_column,
    }
}

#[derive(Debug, Clone, PartialEq)]
struct TextWidthEntry {
    text: String,
    family: String,
    size_bits: u64,
    weight: u8,
    ellipsize: bool,
    wrap_bits: Option<u64>,
    letter_spacing_bits: u64,
    width: f64,
}

const TEXT_WIDTH_CACHE_CAP: usize = 2048;

#[derive(Default)]
struct TextWidthCache {
    buckets: HashMap<u64, Vec<TextWidthEntry>>,
    count: usize,
}

thread_local! {
    static TEXT_WIDTH_CACHE: RefCell<TextWidthCache> = RefCell::new(TextWidthCache::default());
}

#[cfg(test)]
fn text_width_cache_len() -> usize {
    TEXT_WIDTH_CACHE.with(|cache| cache.borrow().count)
}

fn text_width_hash(text: &str, style: &tinshell_draw::TextStyle, weight: u8) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for byte in bytes {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    feed(text.as_bytes());
    feed(&[0]);
    feed(style.family.as_bytes());
    feed(&style.size_px.to_bits().to_le_bytes());
    feed(&[weight, u8::from(style.ellipsize)]);
    feed(
        &style
            .wrap_width
            .map(f64::to_bits)
            .unwrap_or(0)
            .to_le_bytes(),
    );
    feed(&style.letter_spacing.to_bits().to_le_bytes());
    hash
}

fn measure_text_width(text: &str, style: &tinshell_draw::TextStyle) -> f64 {
    let weight = match style.weight {
        TextStyleWeight::Normal => 0,
        TextStyleWeight::SemiBold => 1,
        TextStyleWeight::Bold => 2,
    };
    let size_bits = style.size_px.to_bits();
    let wrap_bits = style.wrap_width.map(f64::to_bits);
    let letter_spacing_bits = style.letter_spacing.to_bits();
    let hash = text_width_hash(text, style, weight);
    TEXT_WIDTH_CACHE.with(|cache| {
        {
            let cache = cache.borrow();
            if let Some(bucket) = cache.buckets.get(&hash)
                && let Some(entry) = bucket.iter().find(|entry| {
                    entry.text == text
                        && entry.family == style.family
                        && entry.size_bits == size_bits
                        && entry.weight == weight
                        && entry.ellipsize == style.ellipsize
                        && entry.wrap_bits == wrap_bits
                        && entry.letter_spacing_bits == letter_spacing_bits
                })
            {
                return entry.width;
            }
        }
        let (surface, cr) = tinshell_draw::Canvas::new_surface(1, 1).expect("one pixel surface");
        let canvas = tinshell_draw::Canvas::new(&cr);
        let layout = canvas.pango_layout_logical(text, style);
        let width = canvas.layout_metrics(&layout).logical_width.ceil();
        drop(cr);
        drop(surface);
        let mut cache = cache.borrow_mut();
        if cache.count >= TEXT_WIDTH_CACHE_CAP {
            cache.buckets.clear();
            cache.count = 0;
        }
        cache.buckets.entry(hash).or_default().push(TextWidthEntry {
            text: text.to_string(),
            family: style.family.clone(),
            size_bits,
            weight,
            ellipsize: style.ellipsize,
            wrap_bits,
            letter_spacing_bits,
            width,
        });
        cache.count += 1;
        width
    })
}

fn action_text_style(weight: TextStyleWeight) -> tinshell_draw::TextStyle {
    let mut style = UiStyle::builtin();
    style.font_family = FONT_FAMILY.to_string();
    style_text(
        &style,
        DEFAULT_FONT_SIZE,
        Paint::new(1.0, 1.0, 1.0, 1.0),
        weight,
    )
}

/// Dropdown width: natural bold label width plus the control's own padding
/// and arrow slot.
fn filter_natural_width(name: &str) -> f64 {
    measure_text_width(name, &action_text_style(TextStyleWeight::Bold)) + 38.0
}

fn filter_popup_natural_width(name: &str) -> f64 {
    measure_text_width(name, &action_text_style(TextStyleWeight::Normal)) + 28.0
}

/// Dropdown arrow rectangle measured from the control's own right edge.
pub fn filter_arrow_rect(rect: Rect) -> Rect {
    let mid = rect.y + rect.height / 2.0;
    Rect::new(rect.right() - 21.0, mid - 2.0, 10.0, 5.0)
}

/// Full scrollable content height of the places rail.
pub fn places_content_height(count: usize) -> f64 {
    count as f64 * PLACE_ROW_STRIDE
}

/// Maximum vertical scroll offset for the places rail at `rail_height`.
pub fn places_max_scroll(count: usize, rail_height: f64) -> f64 {
    (places_content_height(count) - rail_height.max(0.0)).max(0.0)
}

/// One places row rectangle at the given scroll offset.
pub fn place_row_rect(index: usize, scroll: f64) -> Rect {
    Rect::new(
        4.0,
        49.0 + index as f64 * PLACE_ROW_STRIDE - scroll,
        141.0,
        PLACE_ROW_HEIGHT,
    )
}

const DEFAULT_FONT_SIZE: f64 = LIVE_INHERITED_FONT_SIZE;
const HEADER_FONT_SIZE: f64 = LIVE_INHERITED_FONT_SIZE * 0.9;
const GLYPH_FONT_SIZE: f64 = 14.0;
const PATH_FONT_SIZE: f64 = 13.0;
const STATUS_FONT_SIZE: f64 = 12.0;

fn draw_text(
    canvas: &Canvas,
    rect: Rect,
    text: &str,
    style: &tinshell_draw::TextStyle,
    align: TextAlign,
) -> tinshell_draw::LayoutMetrics {
    let plain = canvas.pango_layout_logical(text, style);
    let plain_metrics = canvas.layout_metrics(&plain);
    let (layout, metrics) = if text.is_empty() || plain_metrics.logical_width <= rect.width.max(0.0)
    {
        (plain, plain_metrics)
    } else {
        let mut fitted = style.clone();
        fitted.wrap_width = Some(rect.width.max(0.0));
        fitted.ellipsize = true;
        let layout = canvas.pango_layout_logical(text, &fitted);
        let metrics = canvas.layout_metrics(&layout);
        (layout, metrics)
    };
    let (pixel_w, pixel_h) = canvas.layout_pixel_size(&layout);
    let pixel_w = f64::from(pixel_w);
    let pixel_h = f64::from(pixel_h);
    let x = match align {
        TextAlign::Left => rect.x,
        TextAlign::Center => rect.x + ((rect.width - pixel_w) / 2.0).floor(),
        TextAlign::Right => rect.x + rect.width - pixel_w,
    };
    let y = rect.y + ((rect.height - pixel_h) / 2.0).floor();
    // Gtk drops the top antialias row at integer label positions.
    if y.fract() == 0.0 {
        let slack = if (rect.height - 30.0).abs() < 0.01 {
            0.25
        } else {
            0.05
        };
        canvas.draw_layout_clipped(
            x,
            y,
            -1000.0,
            y + metrics.ink_y + slack,
            4000.0,
            4000.0,
            &layout,
        );
    } else {
        canvas.draw_layout(x, y, &layout);
    }
    metrics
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

fn draw_list_scrollbar(canvas: &Canvas, list: Rect, rows: usize, scroll: f64) {
    let viewport = (list.height - COLUMN_HEADER_HEIGHT).max(0.0);
    let content = rows as f64 * ROW_HEIGHT;
    if content <= viewport || viewport <= 0.0 {
        return;
    }
    let track = Rect::new(
        list.x + list.width - 2.0,
        list.y + COLUMN_HEADER_HEIGHT,
        2.0,
        viewport,
    );
    let length = (track.height * viewport / content).floor().max(2.0);
    let max_offset = (content - viewport).max(1.0);
    let travel = (track.height - length).max(0.0);
    let offset = scroll.clamp(0.0, max_offset);
    let thumb = Rect::new(
        track.x,
        track.y + ((offset / max_offset) * travel).floor(),
        track.width,
        length.min(track.height),
    );
    draw_overlay_scrollbar(canvas, thumb, false);
}

fn draw_header_text(
    canvas: &Canvas,
    rect: Rect,
    text: &str,
    style: &tinshell_draw::TextStyle,
) -> tinshell_draw::LayoutMetrics {
    let layout = canvas.pango_layout_logical(text, style);
    let metrics = canvas.layout_metrics(&layout);
    let (_, pixel_h) = canvas.layout_pixel_size(&layout);
    let x = rect.x;
    let y = rect.y + ((rect.height - f64::from(pixel_h)) / 2.0).floor() - HEADER_BASELINE_NUDGE;
    let cr = canvas.context();
    let matrix = cr.matrix();
    let ink_right = matrix.xx() * (x + metrics.ink_x + metrics.ink_width) + matrix.x0();
    let clip_right = ink_right.ceil();
    cr.push_group();
    canvas.draw_layout(x, y, &layout);
    let pattern = cr.pop_group().expect("group pattern");
    let _ = cr.save();
    cr.identity_matrix();
    cr.new_path();
    // Gtk clips the top antialias row above the 20 px column header label.
    let clip_top = matrix.yy() * (rect.y + 4.5) + matrix.y0();
    cr.rectangle(0.0, clip_top, clip_right, 2000.0);
    cr.clip();
    cr.set_matrix(matrix);
    let _ = cr.set_source(&pattern);
    let _ = cr.paint();
    let _ = cr.restore();
    metrics
}

fn draw_place_glyph(
    canvas: &Canvas,
    ink_left: f64,
    label_y: f64,
    label_h: f64,
    glyph: &str,
    size: f64,
    colour: Paint,
) {
    let style = style_text(&UiStyle::builtin(), size, colour, TextStyleWeight::Bold);
    let layout = canvas.pango_layout_logical(glyph, &style);
    let metrics = canvas.layout_metrics(&layout);
    let x = (ink_left - metrics.ink_x).round();
    let (_, pixel_h) = canvas.layout_pixel_size(&layout);
    let y = label_y + ((label_h - f64::from(pixel_h)).max(0.0) / 2.0).floor();
    if y.fract() == 0.0 {
        canvas.draw_layout_clipped(
            x,
            y,
            -1000.0,
            y + metrics.ink_y + 0.05,
            4000.0,
            4000.0,
            &layout,
        );
    } else {
        canvas.draw_layout(x, y, &layout);
    }
}

fn draw_centered_glyph(
    canvas: &Canvas,
    cx: f64,
    label_y: f64,
    label_h: f64,
    glyph: &str,
    size: f64,
    colour: Paint,
) {
    let style = style_text(&UiStyle::builtin(), size, colour, TextStyleWeight::Bold);
    let layout = canvas.pango_layout_logical(glyph, &style);
    let metrics = canvas.layout_metrics(&layout);
    let ink_cx = metrics.ink_x + metrics.ink_width / 2.0;
    let logical_cx = metrics.logical_x + metrics.logical_width / 2.0;
    let dx = (ink_cx - logical_cx).round();
    let x = (cx - metrics.logical_width / 2.0 - dx).round();
    let (_, pixel_h) = canvas.layout_pixel_size(&layout);
    let y = label_y + ((label_h - f64::from(pixel_h)).max(0.0) / 2.0).floor();
    // Gtk drops the top antialias row at integer label positions.
    if y.fract() == 0.0 {
        canvas.draw_layout_clipped(
            x,
            y,
            -1000.0,
            y + metrics.ink_y + 0.15,
            4000.0,
            4000.0,
            &layout,
        );
    } else {
        canvas.draw_layout(x, y, &layout);
    }
}

/// Render one chooser frame to an ARGB32 surface at `scale`.
pub fn render_chooser_surface(
    window: &ChooserWindow,
    hover: &ChooserHover,
    scale: f64,
) -> Result<cairo::ImageSurface, tinshell_ui::UiError> {
    let layout = ChooserLayout::compute(window);
    tinshell_ui::HeadlessSurface::render(
        tinshell_ui::RenderTarget::new(layout.surface.width, layout.surface.height, scale),
        |canvas| draw_chooser(canvas, window, hover),
    )
}

/// Draw the whole chooser frame.
pub fn draw_chooser(canvas: &Canvas, window: &ChooserWindow, hover: &ChooserHover) {
    let palette = ChooserPalette::from_appearance(&window.settings.appearance);
    let layout = ChooserLayout::compute(window);
    let mut ui_style = UiStyle::builtin();
    ui_style.font_family = FONT_FAMILY.to_string();
    let list_icon_size = window.settings.list_icon_size();
    let list_meta_size = window.settings.list_meta_size();
    let body_size = window.settings.appearance.font_size;

    canvas.fill_rounded_rect_masked(
        layout.surface,
        CornerRadii::uniform(PANEL_RADIUS),
        palette.card,
    );
    // Header hairline and body top hairline sit on adjacent rows.
    canvas.fill_rect(
        Rect::new(0.0, 46.0, layout.surface.width, 1.0),
        palette.hairline,
    );
    canvas.fill_rect(
        Rect::new(0.0, 47.0, layout.surface.width, 1.0),
        palette.hairline,
    );

    draw_glyph_button(
        canvas,
        &ui_style,
        layout.back_button,
        GLYPH_BACK,
        hover.back,
        !window.can_go_back(),
        palette,
    );
    draw_glyph_button(
        canvas,
        &ui_style,
        layout.forward_button,
        GLYPH_FWD,
        hover.forward,
        !window.can_go_forward(),
        palette,
    );
    draw_glyph_button(
        canvas,
        &ui_style,
        layout.up_button,
        GLYPH_UP,
        hover.up,
        false,
        palette,
    );
    let hidden_glyph = if window.hidden {
        GLYPH_HIDDEN_HIDE
    } else {
        GLYPH_HIDDEN_SHOW
    };
    draw_glyph_button(
        canvas,
        &ui_style,
        layout.hidden_button,
        hidden_glyph,
        hover.hidden,
        false,
        palette,
    );
    draw_glyph_button(
        canvas,
        &ui_style,
        layout.reload_button,
        GLYPH_RELOAD,
        hover.reload,
        false,
        palette,
    );

    draw_path_bar(canvas, window, &layout, &mut ui_style, palette);
    draw_places(canvas, window, &layout, &mut ui_style, palette, hover);
    draw_listing(
        canvas,
        window,
        &layout,
        &mut ui_style,
        palette,
        hover,
        list_icon_size,
        list_meta_size,
        body_size,
    );
    if let Some(pane) = layout.preview {
        draw_preview(
            canvas,
            window,
            pane,
            &mut ui_style,
            palette,
            body_size,
            list_icon_size,
        );
    }
    draw_status(canvas, window, &layout, &mut ui_style, palette);
    canvas.fill_rect(
        Rect::new(0.0, layout.action_separator_y, layout.surface.width, 1.0),
        Paint::new(1.0, 1.0, 1.0, 0.15),
    );
    draw_action_bar(canvas, window, &layout, &mut ui_style, palette, hover);
    draw_filter_popup(canvas, window, &layout, &mut ui_style, palette, hover);
    if let Some(modal) = &window.modal {
        draw_modal(canvas, &layout, modal, &mut ui_style, palette, hover);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_glyph_button(
    canvas: &Canvas,
    style: &UiStyle,
    rect: Rect,
    glyph: &str,
    hovered: bool,
    disabled: bool,
    palette: ChooserPalette,
) {
    if hovered && !disabled {
        canvas.fill_rounded_rect(rect, CornerRadii::uniform(8.0), palette.hover);
    }
    let colour = if disabled { palette.dim } else { palette.ink };
    let draw = |painter: &Canvas| {
        draw_centered_glyph(
            painter,
            rect.x + rect.width / 2.0 + 0.2,
            rect.y + 3.0,
            rect.height - 6.0,
            glyph,
            GLYPH_FONT_SIZE,
            colour,
        );
    };
    if disabled {
        canvas.paint_group(0.5, draw);
    } else {
        draw(canvas);
    }
    let _ = style;
}

enum BreadcrumbKind {
    Home,
    Separator,
    Segment {
        label: String,
        target: String,
        current: bool,
    },
}

struct BreadcrumbPlacement {
    rect: Rect,
    kind: BreadcrumbKind,
}

fn breadcrumb_placements(
    canvas: &Canvas,
    window: &ChooserWindow,
    area: Rect,
    style: &UiStyle,
) -> Vec<BreadcrumbPlacement> {
    let ink = Paint::new(1.0, 1.0, 1.0, 1.0);
    let label_style = style_text(style, PATH_FONT_SIZE, ink, TextStyleWeight::Bold);
    let mut local: Vec<(f64, f64, BreadcrumbKind)> = Vec::new();
    let mut x = 0.0;
    local.push((x, 24.0, BreadcrumbKind::Home));
    x += 24.0;
    let parts: Vec<&str> = window
        .display_path
        .as_deref()
        .unwrap_or(&window.path)
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    let mut prefix = String::new();
    for (index, part) in parts.iter().enumerate() {
        prefix.push('/');
        prefix.push_str(part);
        let sep_x = x + 2.0;
        local.push((sep_x, 7.0, BreadcrumbKind::Separator));
        x = sep_x + 7.0 + 2.0;
        let label = canvas.pango_layout_logical(part, &label_style);
        let width = canvas.layout_metrics(&label).logical_width.ceil();
        let button_w = (width + 16.0).max(24.0);
        local.push((
            x,
            button_w,
            BreadcrumbKind::Segment {
                label: (*part).to_string(),
                target: prefix.clone(),
                current: index + 1 == parts.len(),
            },
        ));
        x += button_w;
    }
    let total = x;
    let offset = (total - area.width).max(0.0);
    let shift = area.x - offset;
    local
        .into_iter()
        .map(|(x, width, kind)| BreadcrumbPlacement {
            rect: Rect::new(shift + x, 6.0, width, 34.0),
            kind,
        })
        .collect()
}

fn entry_text_style(size: f64, colour: Paint) -> TextStyle {
    let mut style = TextStyle::new(size, colour);
    style.family = FONT_FAMILY.to_string();
    style.weight = TextStyleWeight::Normal;
    style
}

fn measure_canvas<R>(draw: impl FnOnce(&Canvas) -> R) -> R {
    let (surface, cr) = Canvas::new_surface(1, 1).expect("one pixel surface");
    let canvas = Canvas::new(&cr);
    let out = draw(&canvas);
    drop(cr);
    drop(surface);
    out
}

/// Painted text box of the header path editor.
pub fn path_edit_inner_rect(layout: &ChooserLayout) -> Rect {
    Rect::new(
        layout.path_area.x + 9.0,
        layout.path_area.y + 3.0,
        (layout.path_area.width - 18.0).max(0.0),
        28.0,
    )
}

/// Painted text box of the save-name entry.
pub fn name_entry_inner_rect(rect: Rect) -> Rect {
    Rect::new(
        rect.x + 9.0,
        rect.y,
        (rect.width - 18.0).max(0.0),
        rect.height,
    )
}

fn path_edit_text_style(window: &ChooserWindow) -> TextStyle {
    let palette = ChooserPalette::from_appearance(&window.settings.appearance);
    entry_text_style(PATH_FONT_SIZE, palette.ink)
}

fn name_entry_text_style(window: &ChooserWindow) -> TextStyle {
    let palette = ChooserPalette::from_appearance(&window.settings.appearance);
    entry_text_style(ENTRY_FONT_SIZE, palette.ink)
}

/// Character boundary under pointer x in the header path editor.
pub fn path_edit_index_at_x(window: &ChooserWindow, layout: &ChooserLayout, x: f64) -> usize {
    let style = path_edit_text_style(window);
    let inner = path_edit_inner_rect(layout);
    measure_canvas(|canvas| window.path_input.index_at_x(canvas, inner, &style, x))
}

/// Place the path editor caret at pointer x and anchor the drag there.
pub fn path_edit_press_at_x(window: &mut ChooserWindow, layout: &ChooserLayout, x: f64) -> usize {
    let style = path_edit_text_style(window);
    let inner = path_edit_inner_rect(layout);
    measure_canvas(|canvas| window.path_input.pointer_press_x(canvas, inner, &style, x))
}

/// Extend the active path editor drag selection to pointer x.
pub fn path_edit_drag_to_x(
    window: &mut ChooserWindow,
    layout: &ChooserLayout,
    x: f64,
    anchor: usize,
) -> usize {
    let style = path_edit_text_style(window);
    let inner = path_edit_inner_rect(layout);
    measure_canvas(|canvas| {
        let index = window.path_input.index_at_x(canvas, inner, &style, x);
        window.path_input.set_selection(anchor, index);
        index
    })
}

/// Surface x of one character boundary in the path editor.
pub fn path_edit_caret_x(window: &ChooserWindow, layout: &ChooserLayout, index: usize) -> f64 {
    let style = path_edit_text_style(window);
    let inner = path_edit_inner_rect(layout);
    measure_canvas(|canvas| window.path_input.char_x(canvas, inner, &style, index))
}

/// Character boundary under pointer x in the save-name entry.
pub fn name_entry_index_at_x(window: &ChooserWindow, layout: &ChooserLayout, x: f64) -> usize {
    let Some(rect) = layout.name_entry else {
        return window.name_input.cursor();
    };
    let style = name_entry_text_style(window);
    let inner = name_entry_inner_rect(rect);
    measure_canvas(|canvas| window.name_input.index_at_x(canvas, inner, &style, x))
}

/// Place the save-name caret at pointer x and anchor the drag there.
pub fn name_entry_press_at_x(window: &mut ChooserWindow, layout: &ChooserLayout, x: f64) -> usize {
    let Some(rect) = layout.name_entry else {
        return window.name_input.cursor();
    };
    let style = name_entry_text_style(window);
    let inner = name_entry_inner_rect(rect);
    measure_canvas(|canvas| window.name_input.pointer_press_x(canvas, inner, &style, x))
}

/// Extend the active save-name drag selection to pointer x.
pub fn name_entry_drag_to_x(
    window: &mut ChooserWindow,
    layout: &ChooserLayout,
    x: f64,
    anchor: usize,
) -> usize {
    let Some(rect) = layout.name_entry else {
        return window.name_input.cursor();
    };
    let style = name_entry_text_style(window);
    let inner = name_entry_inner_rect(rect);
    measure_canvas(|canvas| {
        let index = window.name_input.index_at_x(canvas, inner, &style, x);
        window.name_input.set_selection(anchor, index);
        index
    })
}

/// Surface x of one character boundary in the save-name entry.
pub fn name_entry_caret_x(
    window: &ChooserWindow,
    layout: &ChooserLayout,
    index: usize,
) -> Option<f64> {
    let rect = layout.name_entry?;
    let style = name_entry_text_style(window);
    let inner = name_entry_inner_rect(rect);
    Some(measure_canvas(|canvas| {
        window.name_input.char_x(canvas, inner, &style, index)
    }))
}

fn draw_path_bar(
    canvas: &Canvas,
    window: &ChooserWindow,
    layout: &ChooserLayout,
    style: &mut UiStyle,
    palette: ChooserPalette,
) {
    let area = layout.path_area;
    if window.path_editing {
        canvas.fill_gsk_border(area, CornerRadii::uniform(8.0), 1.0, palette.dim);
        let text_style = style_text(style, PATH_FONT_SIZE, palette.ink, TextStyleWeight::Normal);
        let inner = Rect::new(
            area.x + 9.0,
            area.y + 3.0,
            (area.width - 18.0).max(0.0),
            28.0,
        );
        let text = window.path_input.text();
        let layout_obj = canvas.pango_layout_logical(text, &text_style);
        let metrics = canvas.layout_metrics(&layout_obj);
        let (_, pixel_h) = canvas.layout_pixel_size(&layout_obj);
        let cursor_text: String = text.chars().take(window.path_input.cursor()).collect();
        let cursor_width = canvas
            .layout_metrics(&canvas.pango_layout_logical(&cursor_text, &text_style))
            .logical_width;
        let scroll =
            tinshell_ui::entry_scroll_offset(metrics.logical_width, inner.width, cursor_width);
        let cr = canvas.context();
        let _ = cr.save();
        if scroll > 0.0 {
            cr.rectangle(inner.x, inner.y, inner.width, inner.height);
            cr.clip();
        }
        let y = inner.y + ((inner.height - f64::from(pixel_h)) / 2.0).floor();
        if scroll > 0.0 {
            canvas.draw_layout(inner.x - scroll, y, &layout_obj);
        } else {
            draw_text(canvas, inner, text, &text_style, TextAlign::Left);
        }
        let _ = y;
        tinshell_ui::draw_text_caret_and_selection(
            canvas,
            &tinshell_ui::TextCaretSpec {
                text,
                style: &text_style,
                inner,
                cursor: window.path_input.cursor(),
                selection: window.path_input.selection(),
                scroll,
                focused: window.focus == crate::window::Focus::Path,
                caret_visible: true,
                caret_colour: palette.accent,
                selection_colour: palette.selection,
            },
        );
        let _ = cr.restore();
        return;
    }
    let home_style = style_text(style, PATH_FONT_SIZE, palette.ink, TextStyleWeight::Bold);
    let sep_style = style_text(style, 11.0, palette.dim, TextStyleWeight::Normal);
    let placements = breadcrumb_placements(canvas, window, area, style);
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(area.x, area.y, area.width.max(0.0), area.height.max(0.0));
    cr.clip();
    for placement in placements {
        match placement.kind {
            BreadcrumbKind::Home => {
                let home_layout = canvas.pango_layout_logical(GLYPH_HOME, &home_style);
                let (home_w, _) = canvas.layout_pixel_size(&home_layout);
                let home_label = Rect::new(placement.rect.x + 8.0, 9.0, f64::from(home_w), 28.0);
                draw_text(
                    canvas,
                    home_label,
                    GLYPH_HOME,
                    &home_style,
                    TextAlign::Center,
                );
            }
            BreadcrumbKind::Separator => {
                draw_text(
                    canvas,
                    Rect::new(placement.rect.x, placement.rect.y, 7.0, 34.0),
                    GLYPH_CHEVRON,
                    &sep_style,
                    TextAlign::Center,
                );
            }
            BreadcrumbKind::Segment { label, current, .. } => {
                let colour = if current { palette.accent } else { palette.ink };
                let label_style = style_text(style, PATH_FONT_SIZE, colour, TextStyleWeight::Bold);
                let label_rect = Rect::new(
                    placement.rect.x + 8.0,
                    9.0,
                    (placement.rect.width - 16.0).max(0.0),
                    28.0,
                );
                draw_text(canvas, label_rect, &label, &label_style, TextAlign::Left);
            }
        }
    }
    let _ = cr.restore();
}

fn draw_places(
    canvas: &Canvas,
    window: &ChooserWindow,
    layout: &ChooserLayout,
    style: &mut UiStyle,
    palette: ChooserPalette,
    hover: &ChooserHover,
) {
    let rail = layout.places;
    canvas.fill_rect(Rect::new(149.0, rail.y, 1.0, rail.height), palette.hairline);
    let label_style = style_text(
        style,
        DEFAULT_FONT_SIZE,
        palette.ink,
        TextStyleWeight::Normal,
    );
    let content = places_content_height(window.places.len());
    let max_scroll = places_max_scroll(window.places.len(), rail.height);
    let scroll = window.places_scroll.clamp(0.0, max_scroll);
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(rail.x, rail.y, rail.width.max(0.0), rail.height.max(0.0));
    cr.clip();
    for (index, place) in window.places.iter().enumerate() {
        let row = place_row_rect(index, scroll);
        if row.bottom() < rail.y || row.y > rail.bottom() {
            continue;
        }
        if hover.place == Some(index) {
            canvas.fill_rounded_rect(row, CornerRadii::uniform(8.0), palette.hover);
        }
        draw_place_glyph(
            canvas,
            row.x + 11.0,
            row.y + 4.0,
            18.0,
            &place.glyph,
            DEFAULT_FONT_SIZE,
            palette.icon,
        );
        let label = Rect::new(row.x + 32.0, row.y + 4.0, 103.0, 18.0);
        draw_text(canvas, label, &place.label, &label_style, TextAlign::Left);
    }
    let _ = cr.restore();
    if content > rail.height && max_scroll > 0.0 {
        let track = Rect::new(rail.x + rail.width - 4.0, rail.y, 2.0, rail.height);
        let length = (track.height * rail.height / content).floor().max(2.0);
        let travel = (track.height - length.min(track.height)).max(0.0);
        let offset = ((scroll / max_scroll) * travel).floor();
        let thumb = Rect::new(
            track.x,
            track.y + offset,
            track.width,
            length.min(track.height),
        );
        draw_overlay_scrollbar(canvas, thumb, false);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_listing(
    canvas: &Canvas,
    window: &ChooserWindow,
    layout: &ChooserLayout,
    style: &mut UiStyle,
    palette: ChooserPalette,
    hover: &ChooserHover,
    icon_size: f64,
    meta_size: f64,
    body_size: f64,
) {
    let columns = layout.columns;
    let rows = window.visible_entries();
    if !rows.is_empty() {
        let header_style = style_text(
            style,
            HEADER_FONT_SIZE,
            palette.muted,
            TextStyleWeight::Bold,
        );
        let cr = canvas.context();
        let _ = cr.save();
        cr.rectangle(
            columns.header.x,
            columns.header.y,
            columns.header.width.max(0.0),
            columns.header.height,
        );
        cr.clip();
        for (key, rect, title) in [
            (SortKey::Name, columns.name_header, "name"),
            (SortKey::Size, columns.size_header, "size"),
            (SortKey::Modified, columns.modified_header, "modified"),
        ] {
            let cell = columns.header_cell(key);
            let _ = cr.save();
            cr.rectangle(cell.x, cell.y, cell.width.max(0.0), cell.height);
            cr.clip();
            let metrics = draw_header_text(canvas, rect, title, &header_style);
            if window.sort.key == key {
                let arrow_x = rect.x + metrics.logical_width.ceil() + COLUMN_TITLE_SPACING;
                let arrow_top =
                    (columns.header.y + (columns.header.height - SORT_ARROW_HEIGHT) / 2.0).floor();
                let colour = Paint::new(1.0, 1.0, 1.0, 40.0 / 255.0);
                if window.sort.ascending {
                    fill_triangle(
                        canvas,
                        Point::new(arrow_x, arrow_top + SORT_ARROW_HEIGHT),
                        Point::new(arrow_x + SORT_ARROW_WIDTH, arrow_top + SORT_ARROW_HEIGHT),
                        Point::new(arrow_x + SORT_ARROW_WIDTH / 2.0, arrow_top),
                        colour,
                    );
                } else {
                    fill_triangle(
                        canvas,
                        Point::new(arrow_x, arrow_top),
                        Point::new(arrow_x + SORT_ARROW_WIDTH, arrow_top),
                        Point::new(
                            arrow_x + SORT_ARROW_WIDTH / 2.0,
                            arrow_top + SORT_ARROW_HEIGHT,
                        ),
                        colour,
                    );
                }
            }
            let _ = cr.restore();
        }
        let _ = cr.restore();
    }

    let scroll = window.scroll_offset;
    let viewport = Rect::new(
        layout.listing.x,
        layout.listing.y + COLUMN_HEADER_HEIGHT,
        layout.listing.width,
        (layout.listing.height - COLUMN_HEADER_HEIGHT).max(0.0),
    );
    let cr = canvas.context();
    let _ = cr.save();
    cr.new_path();
    cr.rectangle(viewport.x, viewport.y, viewport.width, viewport.height);
    cr.clip();
    let clip_top = viewport.y;
    let clip_bottom = viewport.bottom();
    for (index, entry) in rows.iter().enumerate() {
        let row = layout.row_rect(index, scroll);
        if row.bottom() < clip_top || row.y > clip_bottom {
            continue;
        }
        let selected = window
            .cursor
            .as_ref()
            .is_some_and(|path| path == &entry.path)
            || window.picked.contains(&entry.path);
        if selected {
            // Cell layer paints the full cell span once, then the rounded row
            // paints a second layer inside its own bounds.
            let cells = Rect::new(
                row.x,
                row.y,
                (layout.listing.right() - row.x).max(0.0),
                row.height,
            );
            canvas.fill_rounded_rect(row, CornerRadii::uniform(8.0), palette.selection);
            canvas.fill_gsk_inset_shadow(
                row,
                CornerRadii::uniform(8.0),
                &GskShadow {
                    offset_x: 3.0,
                    offset_y: 0.0,
                    spread: 0.0,
                    blur_radius: 0.0,
                    colour: palette.accent,
                },
            );
            canvas.fill_rect(cells, palette.selection);
            canvas.fill_rect(Rect::new(row.x, row.y, 3.0, row.height), palette.accent);
            canvas.fill_rect(
                Rect::new(layout.columns.size_column.x + 3.0, row.y, 3.0, row.height),
                palette.accent,
            );
            canvas.fill_rect(
                Rect::new(
                    layout.columns.modified_column.x + 3.0,
                    row.y,
                    3.0,
                    row.height,
                ),
                palette.accent,
            );
        } else if hover.row == Some(index) {
            canvas.fill_rounded_rect(row, CornerRadii::uniform(8.0), palette.hover);
        }
        let ink = if entry.hidden {
            palette.dim
        } else {
            palette.ink
        };
        let icon_rect = Rect::new(row.x + 6.0, row.y + 8.0, 14.0, 30.0);
        let icon_style = style_text(
            style,
            icon_size,
            if entry.hidden {
                palette.dim
            } else {
                palette.icon
            },
            TextStyleWeight::Normal,
        );
        let glyph_layout = canvas.pango_layout_logical(glyph_for(entry), &icon_style);
        let (_, glyph_h) = canvas.layout_pixel_size(&glyph_layout);
        let glyph_y = icon_rect.y + ((icon_rect.height - f64::from(glyph_h)) / 2.0).floor();
        canvas.draw_layout(icon_rect.x, glyph_y, &glyph_layout);
        let name_cell = columns.column(SortKey::Name);
        let name_rect = Rect::new(
            row.x + 30.0,
            row.y + 8.0,
            (columns.name_column.right() - (row.x + 30.0) - 6.0).max(0.0),
            30.0,
        );
        let name_style = style_text(style, body_size, ink, TextStyleWeight::Normal);
        let _ = cr.save();
        cr.rectangle(name_cell.x, row.y, name_cell.width.max(0.0), row.height);
        cr.clip();
        draw_text(
            canvas,
            name_rect,
            &entry.display_name,
            &name_style,
            TextAlign::Left,
        );
        let _ = cr.restore();
        let (size_text, date_text) = listing_meta(entry);
        let meta_style = style_text(style, meta_size, palette.text, TextStyleWeight::Normal);
        let column_name_width = columns.name_column.width;
        let size_cell = columns.column(SortKey::Size);
        let size_rect = Rect::new(
            row.x + column_name_width + 6.0,
            row.y + 8.0,
            (columns.size_column.width - 12.0).max(0.0),
            30.0,
        );
        let _ = cr.save();
        cr.rectangle(size_cell.x, row.y, size_cell.width.max(0.0), row.height);
        cr.clip();
        draw_text(canvas, size_rect, &size_text, &meta_style, TextAlign::Right);
        let _ = cr.restore();
        let modified_cell = columns.column(SortKey::Modified);
        let modified_rect = Rect::new(
            row.x + column_name_width + columns.size_column.width + 7.0,
            row.y + 8.0,
            (columns.modified_column.width - 12.0).max(0.0),
            30.0,
        );
        let _ = cr.save();
        cr.rectangle(
            modified_cell.x,
            row.y,
            modified_cell.width.max(0.0),
            row.height,
        );
        cr.clip();
        draw_text(
            canvas,
            modified_rect,
            &date_text,
            &meta_style,
            TextAlign::Left,
        );
        let _ = cr.restore();
    }
    let _ = cr.restore();
    if scroll > 0.0 {
        draw_undershoot_top(canvas, layout.listing);
        draw_list_scrollbar(canvas, layout.listing, rows.len(), scroll);
    }
    if rows.is_empty() && !window.loading {
        let empty_style = style_text(style, 14.0, palette.muted, TextStyleWeight::Normal);
        let text = window.empty_text();
        let layout_obj = canvas.pango_layout_logical(text, &empty_style);
        let (w, h) = canvas.layout_pixel_size(&layout_obj);
        let w = f64::from(w);
        let h = f64::from(h);
        let area = Rect::new(
            layout.listing.x,
            48.0,
            layout.listing.width,
            layout.status.y - 48.0,
        );
        let x = area.x + ((area.width - w) / 2.0).floor();
        let y = area.y + ((area.height - h) / 2.0).floor();
        let metrics = canvas.layout_metrics(&layout_obj);
        // Gtk drops the top antialias row at integer label positions.
        if y.fract() == 0.0 {
            canvas.draw_layout_clipped(
                x,
                y,
                -1000.0,
                y + metrics.ink_y + 0.25,
                4000.0,
                4000.0,
                &layout_obj,
            );
        } else {
            canvas.draw_layout(x, y, &layout_obj);
        }
    }
}

fn fill_triangle(canvas: &Canvas, a: Point, b: Point, c: Point, colour: Paint) {
    let cr = canvas.context();
    cr.set_source_rgba(colour.r, colour.g, colour.b, colour.a);
    cr.new_path();
    cr.move_to(a.x, a.y);
    cr.line_to(b.x, b.y);
    cr.line_to(c.x, c.y);
    cr.close_path();
    let _ = cr.fill();
}

fn draw_status(
    canvas: &Canvas,
    window: &ChooserWindow,
    layout: &ChooserLayout,
    style: &mut UiStyle,
    palette: ChooserPalette,
) {
    let text_style = style_text(
        style,
        STATUS_FONT_SIZE,
        palette.muted,
        TextStyleWeight::Normal,
    );
    let rect = Rect::new(
        10.0,
        layout.status.y + 4.0,
        (layout.surface.width - 20.0).max(0.0),
        16.0,
    );
    draw_text(
        canvas,
        rect,
        &window.status_text(),
        &text_style,
        TextAlign::Left,
    );
}

fn draw_name_entry(
    canvas: &Canvas,
    window: &ChooserWindow,
    rect: Rect,
    style: &mut UiStyle,
    palette: ChooserPalette,
) {
    canvas.fill_gsk_border(rect, CornerRadii::uniform(8.0), 1.0, palette.dim);
    let inner = Rect::new(
        rect.x + 9.0,
        rect.y,
        (rect.width - 18.0).max(0.0),
        rect.height,
    );
    let text = window.name_input.text();
    let focused = window.focus == crate::window::Focus::Name;
    if text.is_empty() {
        let hint = style_text(
            style,
            ENTRY_FONT_SIZE,
            palette.ink.with_alpha(0.55),
            TextStyleWeight::Normal,
        );
        let hint_layout = canvas.pango_layout_logical("file name", &hint);
        let hint_metrics = canvas.layout_metrics(&hint_layout);
        let y = rect.y + ((rect.height - hint_metrics.logical_height.ceil()) * 0.5).floor();
        if y.fract() == 0.0 {
            canvas.draw_layout_clipped(
                inner.x,
                y,
                -1000.0,
                y + hint_metrics.ink_y + 0.2,
                4000.0,
                4000.0,
                &hint_layout,
            );
        } else {
            canvas.draw_layout(inner.x, y, &hint_layout);
        }
        let _ = y;
        tinshell_ui::draw_text_caret_and_selection(
            canvas,
            &tinshell_ui::TextCaretSpec {
                text: "",
                style: &hint,
                inner,
                cursor: 0,
                selection: None,
                scroll: 0.0,
                focused,
                caret_visible: true,
                caret_colour: palette.accent,
                selection_colour: palette.selection,
            },
        );
        return;
    }
    let ink = style_text(style, ENTRY_FONT_SIZE, palette.ink, TextStyleWeight::Normal);
    let layout_obj = canvas.pango_layout_logical(text, &ink);
    let metrics = canvas.layout_metrics(&layout_obj);
    let cursor = window.name_input.cursor();
    let prefix: String = text.chars().take(cursor).collect();
    let prefix_layout = canvas.pango_layout_logical(&prefix, &ink);
    let cursor_x = canvas.layout_metrics(&prefix_layout).logical_width;
    let total = metrics.logical_width;
    let scroll = tinshell_ui::entry_scroll_offset(total, inner.width, cursor_x);
    let line_height = metrics.logical_height.ceil().max(1.0);
    let y = rect.y + ((rect.height - line_height) * 0.5).floor();
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(inner.x, rect.y, inner.width, rect.height);
    cr.clip();
    if y.fract() == 0.0 {
        canvas.draw_layout_clipped(
            inner.x - scroll,
            y,
            -1000.0,
            y + metrics.ink_y + 0.25,
            4000.0,
            4000.0,
            &layout_obj,
        );
    } else {
        canvas.draw_layout(inner.x - scroll, y, &layout_obj);
    }
    let _ = y;
    tinshell_ui::draw_text_caret_and_selection(
        canvas,
        &tinshell_ui::TextCaretSpec {
            text,
            style: &ink,
            inner,
            cursor: window.name_input.cursor(),
            selection: window.name_input.selection(),
            scroll,
            focused,
            caret_visible: true,
            caret_colour: palette.accent,
            selection_colour: palette.selection,
        },
    );
    let _ = cr.restore();
}

fn draw_action_bar(
    canvas: &Canvas,
    window: &ChooserWindow,
    layout: &ChooserLayout,
    style: &mut UiStyle,
    palette: ChooserPalette,
    hover: &ChooserHover,
) {
    let action_y = layout.action_bar.y + ACTION_BAR_PAD_Y;
    let button_h = ACTION_HEIGHT;
    if let (Some(rect), Some(name)) = (layout.filter_dropdown, window.active_filter_name()) {
        if hover.filter {
            canvas.fill_rounded_rect(rect, CornerRadii::uniform(8.0), palette.hover);
        }
        let text_style = style_text(style, DEFAULT_FONT_SIZE, palette.ink, TextStyleWeight::Bold);
        let label = Rect::new(
            rect.x + 8.0,
            action_y + 4.0,
            (rect.width - 38.0).max(0.0),
            26.0,
        );
        draw_text(canvas, label, name, &text_style, TextAlign::Left);
        let arrow = filter_arrow_rect(rect);
        fill_triangle(
            canvas,
            Point::new(arrow.x, arrow.y),
            Point::new(arrow.right(), arrow.y),
            Point::new(arrow.x + arrow.width / 2.0, arrow.bottom()),
            palette.dim,
        );
    }
    if let Some(rect) = layout.name_entry {
        draw_name_entry(canvas, window, rect, style, palette);
    }
    let preview_glyph = if window.preview_session.enabled {
        GLYPH_EYE
    } else {
        GLYPH_EYE_OFF
    };
    draw_centered_glyph(
        canvas,
        layout.preview_toggle.x + 15.0,
        action_y + 3.0,
        button_h - 6.0,
        preview_glyph,
        GLYPH_FONT_SIZE,
        palette.ink,
    );
    let cancel_rect = layout.cancel_button;
    let cancel_fill = if hover.cancel {
        palette.hover
    } else {
        palette.ink.with_alpha(0.1)
    };
    canvas.fill_rounded_rect_masked(cancel_rect, CornerRadii::uniform(8.0), cancel_fill);
    let cancel_style = style_text(style, DEFAULT_FONT_SIZE, palette.ink, TextStyleWeight::Bold);
    draw_text(
        canvas,
        cancel_rect,
        "Cancel",
        &cancel_style,
        TextAlign::Center,
    );
    let accept_rect = layout.accept_button;
    let enabled = true;
    let fill = if !enabled {
        palette.dim
    } else if hover.accept {
        palette.accent.with_alpha(0.85)
    } else {
        palette.accent
    };
    canvas.fill_rounded_rect_masked(accept_rect, CornerRadii::uniform(8.0), fill);
    let colour = if enabled { PRIMARY_INK } else { palette.muted };
    let accept_style = style_text(style, DEFAULT_FONT_SIZE, colour, TextStyleWeight::SemiBold);
    let label = window.accept_text();
    draw_text(
        canvas,
        accept_rect,
        &label,
        &accept_style,
        TextAlign::Center,
    );
}

/// Geometry of the shared media pane inside the chooser preview slot.
#[derive(Debug, Clone, PartialEq)]
pub struct PreviewLayout {
    pub pane: Rect,
    pub view: Rect,
    pub caption: Option<Rect>,
    pub details: Option<Rect>,
    pub open_button: Option<Rect>,
}

fn preview_style() -> UiStyle {
    let mut style = UiStyle::builtin();
    style.font_family = FONT_FAMILY.to_string();
    style
}

fn preview_text_metrics(
    style: &UiStyle,
    size: f64,
    text: &str,
    weight: TextStyleWeight,
) -> tinshell_draw::LayoutMetrics {
    let (surface, cr) = Canvas::new_surface(1, 1).expect("one pixel surface");
    let canvas = Canvas::new(&cr);
    let text_style = style_text(style, size, Paint::new(1.0, 1.0, 1.0, 1.0), weight);
    let layout = canvas.pango_layout_logical(text, &text_style);
    let metrics = canvas.layout_metrics(&layout);
    drop(cr);
    drop(surface);
    metrics
}

/// Compute media pane child rectangles inside `pane`.
pub fn compute_preview_layout(window: &ChooserWindow, pane: Rect) -> PreviewLayout {
    let style = preview_style();
    let note_size = (window.settings.appearance.font_size - 3.0).max(10.0);
    let row_metrics = preview_text_metrics(&style, note_size, "Ag", TextStyleWeight::Normal);
    let caption_height = row_metrics.logical_height.ceil();
    let details_height = if window.preview.details.is_empty() {
        0.0
    } else {
        let rows = window.preview.details.len() as f64;
        rows * caption_height + (rows - 1.0) * PREVIEW_DETAILS_ROW_SPACING
    };
    let (button_width, button_height) =
        if window.preview.openable && window.preview.current_path.is_some() {
            let metrics = preview_text_metrics(
                &style,
                PREVIEW_ACTION_FONT_SIZE,
                "open",
                TextStyleWeight::SemiBold,
            );
            (
                metrics.logical_width.ceil() + 2.0 * PREVIEW_BUTTON_PAD_X,
                (metrics.logical_height.ceil() + 2.0 * PREVIEW_BUTTON_PAD_Y)
                    .max(PREVIEW_BUTTON_MIN_HEIGHT),
            )
        } else {
            (0.0, 0.0)
        };
    let mut child_heights = vec![0.0];
    if caption_height > 0.0 {
        child_heights.push(caption_height);
    }
    if details_height > 0.0 {
        child_heights.push(details_height);
    }
    if button_height > 0.0 {
        child_heights.push(button_height);
    }
    let gaps = (child_heights.len() as f64 - 1.0).max(0.0) * PREVIEW_SPACING;
    let fixed: f64 = child_heights.iter().sum::<f64>() + gaps;
    let view_height = (pane.height - fixed).max(0.0);
    let view = Rect::new(pane.x, pane.y, pane.width, view_height);
    let mut y = view.bottom();
    if caption_height > 0.0 {
        y += PREVIEW_SPACING;
    }
    let caption = (caption_height > 0.0).then(|| {
        let rect = Rect::new(pane.x, y, pane.width, caption_height);
        y += caption_height;
        rect
    });
    if details_height > 0.0 {
        y += PREVIEW_SPACING;
    }
    let details = (details_height > 0.0).then(|| {
        let rect = Rect::new(pane.x, y, pane.width, details_height);
        y += details_height;
        rect
    });
    if button_height > 0.0 {
        y += PREVIEW_SPACING;
    }
    let open_button = (button_height > 0.0).then(|| {
        Rect::new(
            pane.x + ((pane.width - button_width) / 2.0).floor(),
            y,
            button_width,
            button_height,
        )
    });
    PreviewLayout {
        pane,
        view,
        caption,
        details,
        open_button,
    }
}

/// Open-button hit box inside the preview pane, matching `draw_preview`.
pub fn preview_open_box(window: &ChooserWindow, pane: Rect) -> Option<Rect> {
    window.preview_path.as_ref()?;
    compute_preview_layout(window, pane).open_button
}

/// Popup panel for the open filter list.
pub fn filter_popup_rect(window: &ChooserWindow, layout: &ChooserLayout) -> Option<Rect> {
    let trigger = layout.filter_dropdown?;
    let count = window.options.filters.len();
    if count == 0 {
        return None;
    }
    let width = window
        .options
        .filters
        .iter()
        .map(|filter| filter_popup_natural_width(&filter.name))
        .fold(trigger.width.max(120.0), f64::max);
    let max_available = (layout.surface.right() - 8.0 - trigger.x).max(trigger.width);
    let width = width.min(max_available);
    let height = count as f64 * 30.0 + 8.0;
    let bottom = trigger.y - 4.0;
    let top = (bottom - height).max(layout.header.bottom());
    Some(Rect::new(trigger.x, top, width, bottom - top))
}

/// Filter option hit boxes in popup order.
pub fn filter_option_boxes(window: &ChooserWindow, layout: &ChooserLayout) -> Vec<(Rect, usize)> {
    let Some(panel) = filter_popup_rect(window, layout) else {
        return Vec::new();
    };
    window
        .options
        .filters
        .iter()
        .enumerate()
        .map(|(index, _)| {
            let rect = Rect::new(
                panel.x + 4.0,
                panel.y + 4.0 + index as f64 * 30.0,
                (panel.width - 8.0).max(0.0),
                30.0,
            );
            (rect, index)
        })
        .collect()
}

fn draw_filter_popup(
    canvas: &Canvas,
    window: &ChooserWindow,
    layout: &ChooserLayout,
    style: &mut UiStyle,
    palette: ChooserPalette,
    hover: &ChooserHover,
) {
    if !hover.filter_open {
        return;
    }
    let Some(panel) = filter_popup_rect(window, layout) else {
        return;
    };
    canvas.fill_rounded_rect(panel, CornerRadii::uniform(10.0), palette.card_solid);
    canvas.stroke_rounded_rect(panel, CornerRadii::uniform(10.0), palette.hairline, 1.0);
    for (rect, index) in filter_option_boxes(window, layout) {
        if hover.filter_option == Some(index) {
            canvas.fill_rounded_rect(rect, CornerRadii::uniform(6.0), palette.hover);
        }
        let Some(filter) = window.options.filters.get(index) else {
            continue;
        };
        let weight = if window.active_filter == Some(index) {
            TextStyleWeight::Bold
        } else {
            TextStyleWeight::Normal
        };
        let text_style = style_text(style, DEFAULT_FONT_SIZE, palette.ink, weight);
        let label = Rect::new(
            rect.x + 8.0,
            rect.y + 3.0,
            (rect.width - 16.0).max(0.0),
            24.0,
        );
        draw_text(canvas, label, &filter.name, &text_style, TextAlign::Left);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_preview_placeholder(
    canvas: &Canvas,
    style: &UiStyle,
    palette: ChooserPalette,
    view: Rect,
    glyph: &str,
    note: &str,
    note_size: f64,
    icon_size: f64,
) {
    let glyph_size = icon_size * 2.0;
    let glyph_style = style_text(
        style,
        glyph_size,
        palette.ink.with_alpha(0.4),
        TextStyleWeight::Normal,
    );
    let note_style = style_text(
        style,
        note_size,
        palette.ink.with_alpha(0.5),
        TextStyleWeight::Normal,
    );
    let glyph_metrics = preview_text_metrics(style, glyph_size, glyph, TextStyleWeight::Normal);
    let note_metrics = preview_text_metrics(style, note_size, note, TextStyleWeight::Normal);
    let glyph_h = glyph_metrics.logical_height.ceil();
    let note_h = note_metrics.logical_height.ceil();
    let total = glyph_h + 8.0 + note_h;
    let top = view.y + ((view.height - total) / 2.0).floor();
    draw_text(
        canvas,
        Rect::new(view.x, top, view.width, glyph_h),
        glyph,
        &glyph_style,
        TextAlign::Center,
    );
    draw_text(
        canvas,
        Rect::new(view.x, top + glyph_h + 8.0, view.width, note_h),
        note,
        &note_style,
        TextAlign::Center,
    );
}

fn draw_preview_view(
    canvas: &Canvas,
    window: &ChooserWindow,
    view: Rect,
    style: &UiStyle,
    palette: ChooserPalette,
    note_size: f64,
    icon_size: f64,
) {
    match &window.preview.content {
        PreviewContent::Empty => draw_preview_placeholder(
            canvas,
            style,
            palette,
            view,
            GLYPH_PREVIEW_FILE,
            "nothing selected",
            note_size,
            icon_size,
        ),
        PreviewContent::Placeholder { glyph, note } => draw_preview_placeholder(
            canvas, style, palette, view, glyph, note, note_size, icon_size,
        ),
        PreviewContent::Still {
            surface,
            width,
            height,
        } => {
            if *width > 0 && *height > 0 {
                let fitted = fit_rect(f64::from(*width), f64::from(*height), view);
                let top = Rect::new(
                    fitted.x.floor(),
                    view.y,
                    fitted.width.round().max(1.0),
                    fitted.height.round().min(view.height),
                );
                paint_image(canvas, surface.as_ref(), top, 1.0);
            }
        }
    }
}

fn preview_detail_label_width(
    style: &UiStyle,
    note_size: f64,
    details: &[crate::preview::DetailRow],
) -> f64 {
    let advance = (preview_text_metrics(style, note_size, "000000", TextStyleWeight::Normal)
        .logical_width
        .ceil()
        / 6.0)
        .ceil();
    let cap = advance * 6.0;
    details
        .iter()
        .map(|row| {
            preview_text_metrics(style, note_size, &row.label, TextStyleWeight::Normal)
                .logical_width
                .ceil()
                .min(cap)
        })
        .fold(0.0_f64, f64::max)
}

fn draw_preview(
    canvas: &Canvas,
    window: &ChooserWindow,
    pane: Rect,
    style: &mut UiStyle,
    palette: ChooserPalette,
    body_size: f64,
    icon_size: f64,
) {
    // Gtk.Paned paints its 9 px separator background behind the pane; the
    // pane's left border and handle line layer over it.
    canvas.fill_rect(
        Rect::new(pane.x - 2.0, pane.y, 9.0, pane.height),
        Paint::new(1.0, 1.0, 1.0, 0.08),
    );
    canvas.fill_rect(
        Rect::new(pane.x - 2.0, pane.y, 1.0, pane.height),
        Paint::new(1.0, 1.0, 1.0, 0.15),
    );
    canvas.fill_rect(
        Rect::new(pane.x - 1.0, pane.y, 1.0, pane.height),
        palette.hairline,
    );
    let note_size = (body_size - 3.0).max(10.0);
    let preview = compute_preview_layout(window, pane);
    draw_preview_view(
        canvas,
        window,
        preview.view,
        style,
        palette,
        note_size,
        icon_size,
    );
    if let (Some(caption), Some(path)) = (&preview.caption, &window.preview.current_path) {
        let caption_style = style_text(
            style,
            note_size,
            palette.ink.with_alpha(0.65),
            TextStyleWeight::Normal,
        );
        draw_text(
            canvas,
            Rect::new(caption.x, caption.y, caption.width, caption.height),
            &basename(path),
            &caption_style,
            TextAlign::Left,
        );
    }
    if let Some(details) = &preview.details {
        let row_metrics = preview_text_metrics(style, note_size, "Ag", TextStyleWeight::Normal);
        let row_height = row_metrics.logical_height.ceil();
        let label_width = preview_detail_label_width(style, note_size, &window.preview.details);
        let value_x = details.x + label_width + PREVIEW_DETAILS_COLUMN_SPACING;
        let value_width = (details.right() - value_x).max(0.0);
        let label_style = style_text(
            style,
            note_size,
            palette.ink.with_alpha(0.45),
            TextStyleWeight::Normal,
        );
        let value_style = style_text(
            style,
            note_size,
            palette.ink.with_alpha(0.75),
            TextStyleWeight::Normal,
        );
        for (index, row) in window.preview.details.iter().enumerate() {
            let y = details.y + index as f64 * (row_height + PREVIEW_DETAILS_ROW_SPACING);
            draw_text(
                canvas,
                Rect::new(details.x, y, label_width, row_height),
                &row.label,
                &label_style,
                TextAlign::Left,
            );
            draw_text(
                canvas,
                Rect::new(value_x, y, value_width, row_height),
                &row.value,
                &value_style,
                TextAlign::Left,
            );
        }
    }
    if let Some(button) = preview.open_button {
        canvas.fill_rounded_rect(button, CornerRadii::uniform(8.0), palette.accent);
        let label_style = style_text(
            style,
            PREVIEW_ACTION_FONT_SIZE,
            PRIMARY_INK,
            TextStyleWeight::SemiBold,
        );
        draw_text(canvas, button, "open", &label_style, TextAlign::Center);
    }
}

const MODAL_PAD_X: f64 = 20.0;
const MODAL_PAD_Y: f64 = 18.0;
const MODAL_GAP: f64 = 8.0;
const MODAL_BUTTON_GAP: f64 = 18.0;
const MODAL_BUTTON_HEIGHT: f64 = 32.0;
const MODAL_BUTTON_PAD_X: f64 = 12.0;
const MODAL_BUTTON_MIN_WIDTH: f64 = 64.0;
const MODAL_MIN_WIDTH: f64 = 240.0;
const MODAL_MAX_WIDTH: f64 = 420.0;
const MODAL_MESSAGE_SIZE: f64 = 14.0;
const MODAL_DETAIL_SIZE: f64 = 13.0;
const MODAL_BUTTON_SIZE: f64 = LIVE_INHERITED_FONT_SIZE;

/// Geometry of one alert or overwrite dialog.
#[derive(Debug, Clone, PartialEq)]
pub struct ModalGeometry {
    pub panel: Rect,
    pub message: Rect,
    pub detail: Option<Rect>,
    pub primary: Rect,
    pub secondary: Option<Rect>,
}

fn modal_style(size: f64, weight: TextStyleWeight) -> tinshell_draw::TextStyle {
    let mut style = UiStyle::builtin();
    style.font_family = FONT_FAMILY.to_string();
    style_text(&style, size, Paint::new(1.0, 1.0, 1.0, 1.0), weight)
}

fn modal_text_width(text: &str, size: f64, weight: TextStyleWeight) -> f64 {
    measure_text_width(text, &modal_style(size, weight))
}

fn modal_wrapped_height(text: &str, size: f64, weight: TextStyleWeight, width: f64) -> f64 {
    let (surface, cr) = Canvas::new_surface(1, 1).expect("one pixel surface");
    let canvas = Canvas::new(&cr);
    let mut style = modal_style(size, weight);
    style.wrap_width = Some(width.max(0.0));
    let layout = canvas.pango_layout_logical(text, &style);
    let (_, height) = canvas.layout_pixel_size(&layout);
    drop(cr);
    drop(surface);
    f64::from(height)
}

fn modal_button_width(label: &str, weight: TextStyleWeight) -> f64 {
    (modal_text_width(label, MODAL_BUTTON_SIZE, weight) + 2.0 * MODAL_BUTTON_PAD_X)
        .max(MODAL_BUTTON_MIN_WIDTH)
}

/// Compute the wrapped alert panel and its natural-width buttons.
pub fn modal_geometry(layout: &ChooserLayout, modal: &Modal) -> ModalGeometry {
    let message = modal.message();
    let detail = modal.detail();
    let primary_label = match modal {
        Modal::Alert { .. } => "OK",
        Modal::ConfirmOverwrite { .. } => "Replace",
    };
    let primary_width = modal_button_width(primary_label, TextStyleWeight::SemiBold);
    let secondary = matches!(modal, Modal::ConfirmOverwrite { .. })
        .then(|| modal_button_width("Cancel", TextStyleWeight::Normal));
    let message_natural = modal_text_width(&message, MODAL_MESSAGE_SIZE, TextStyleWeight::SemiBold);
    let detail_natural = detail.map_or(0.0, |line| {
        modal_text_width(line, MODAL_DETAIL_SIZE, TextStyleWeight::Normal)
    });
    let buttons_natural = primary_width + secondary.map_or(0.0, |width| MODAL_BUTTON_GAP + width);
    let content_natural = message_natural.max(detail_natural).max(buttons_natural);
    let max_panel = (layout.surface.width - 40.0).min(MODAL_MAX_WIDTH);
    let panel_width = (content_natural + 2.0 * MODAL_PAD_X)
        .max(MODAL_MIN_WIDTH)
        .min(max_panel);
    let content_width = (panel_width - 2.0 * MODAL_PAD_X).max(0.0);
    let message_height = modal_wrapped_height(
        &message,
        MODAL_MESSAGE_SIZE,
        TextStyleWeight::SemiBold,
        content_width,
    );
    let detail_height = detail.map(|line| {
        modal_wrapped_height(
            line,
            MODAL_DETAIL_SIZE,
            TextStyleWeight::Normal,
            content_width,
        )
    });
    let detail_block = detail_height.map_or(0.0, |height| MODAL_GAP + height);
    let panel_height =
        2.0 * MODAL_PAD_Y + message_height + detail_block + MODAL_BUTTON_GAP + MODAL_BUTTON_HEIGHT;
    let panel = Rect::new(
        layout.surface.x + (layout.surface.width - panel_width) / 2.0,
        layout.surface.y + (layout.surface.height - panel_height) / 2.0,
        panel_width,
        panel_height,
    );
    let message_rect = Rect::new(
        panel.x + MODAL_PAD_X,
        panel.y + MODAL_PAD_Y,
        content_width,
        message_height,
    );
    let detail_rect = detail_height.map(|height| {
        Rect::new(
            panel.x + MODAL_PAD_X,
            message_rect.y + message_height + MODAL_GAP,
            content_width,
            height,
        )
    });
    let button_y = panel.bottom() - MODAL_PAD_Y - MODAL_BUTTON_HEIGHT;
    let primary = Rect::new(
        panel.right() - MODAL_PAD_X - primary_width,
        button_y,
        primary_width,
        MODAL_BUTTON_HEIGHT,
    );
    let secondary = secondary.map(|width| {
        Rect::new(
            primary.x - MODAL_BUTTON_GAP - width,
            button_y,
            width,
            MODAL_BUTTON_HEIGHT,
        )
    });
    ModalGeometry {
        panel,
        message: message_rect,
        detail: detail_rect,
        primary,
        secondary,
    }
}

fn draw_wrapped_text(canvas: &Canvas, rect: Rect, text: &str, style: &tinshell_draw::TextStyle) {
    let mut wrapped = style.clone();
    wrapped.wrap_width = Some(rect.width.max(0.0));
    wrapped.ellipsize = false;
    let layout = canvas.pango_layout_logical(text, &wrapped);
    let (_, pixel_h) = canvas.layout_pixel_size(&layout);
    let y = rect.y + ((rect.height - f64::from(pixel_h)) / 2.0).floor();
    canvas.draw_layout(rect.x, y, &layout);
}

fn draw_modal(
    canvas: &Canvas,
    layout: &ChooserLayout,
    modal: &Modal,
    style: &mut UiStyle,
    palette: ChooserPalette,
    hover: &ChooserHover,
) {
    canvas.fill_rect(layout.surface, Paint::new(0.0, 0.0, 0.0, 0.35));
    let geometry = modal_geometry(layout, modal);
    let panel = geometry.panel;
    canvas.fill_rounded_rect(panel, CornerRadii::uniform(12.0), palette.card_solid);
    canvas.stroke_rounded_rect(panel, CornerRadii::uniform(12.0), palette.hairline, 1.0);
    let message_style = style_text(
        style,
        MODAL_MESSAGE_SIZE,
        palette.ink,
        TextStyleWeight::SemiBold,
    );
    draw_wrapped_text(canvas, geometry.message, &modal.message(), &message_style);
    if let (Some(rect), Some(detail)) = (geometry.detail, modal.detail()) {
        let detail_style = style_text(
            style,
            MODAL_DETAIL_SIZE,
            palette.muted,
            TextStyleWeight::Normal,
        );
        draw_wrapped_text(canvas, rect, detail, &detail_style);
    }
    let primary_label = match modal {
        Modal::Alert { .. } => "OK",
        Modal::ConfirmOverwrite { .. } => "Replace",
    };
    let primary = geometry.primary;
    canvas.fill_rounded_rect(
        primary,
        CornerRadii::uniform(8.0),
        if hover.modal_primary {
            palette.accent.with_alpha(0.85)
        } else {
            palette.accent
        },
    );
    let primary_style = style_text(
        style,
        MODAL_BUTTON_SIZE,
        PRIMARY_INK,
        TextStyleWeight::SemiBold,
    );
    draw_text(
        canvas,
        primary,
        primary_label,
        &primary_style,
        TextAlign::Center,
    );
    if let Some(cancel) = geometry.secondary {
        if hover.modal_secondary {
            canvas.fill_rounded_rect(cancel, CornerRadii::uniform(8.0), palette.hover);
        }
        let cancel_style = style_text(
            style,
            MODAL_BUTTON_SIZE,
            palette.ink,
            TextStyleWeight::Normal,
        );
        draw_text(canvas, cancel, "Cancel", &cancel_style, TextAlign::Center);
    }
}

/// Button rectangles for the active modal, matching `draw_modal` geometry.
pub fn modal_button_boxes(layout: &ChooserLayout, modal: &Modal) -> (Rect, Option<Rect>) {
    let geometry = modal_geometry(layout, modal);
    (geometry.primary, geometry.secondary)
}

/// Breadcrumb hit boxes in the same order and geometry as `draw_path_bar`.
/// Each box carries the path its click navigates to.
pub fn breadcrumb_boxes(window: &ChooserWindow, layout: &ChooserLayout) -> Vec<(Rect, String)> {
    let boxes = std::cell::RefCell::new(Vec::new());
    let area = layout.path_area;
    let _ = tinshell_ui::HeadlessSurface::render(
        tinshell_ui::RenderTarget::new(1.0, 1.0, 1.0),
        |canvas| {
            let mut ui_style = UiStyle::builtin();
            ui_style.font_family = FONT_FAMILY.to_string();
            let result = breadcrumb_placements(canvas, window, area, &ui_style)
                .into_iter()
                .filter_map(|placement| {
                    let target = match placement.kind {
                        BreadcrumbKind::Home => "/".to_string(),
                        BreadcrumbKind::Separator => return None,
                        BreadcrumbKind::Segment { target, .. } => target,
                    };
                    let left = placement.rect.x.max(area.x);
                    let right = placement.rect.right().min(area.right());
                    if right <= left {
                        return None;
                    }
                    Some((
                        Rect::new(left, placement.rect.y, right - left, placement.rect.height),
                        target,
                    ))
                })
                .collect();
            *boxes.borrow_mut() = result;
        },
    );
    boxes.into_inner()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::field_reassign_with_default)]
    use super::*;
    use crate::chooser::{ChooserMode, ChooserOptions, Filter};
    use crate::config::PortalSettings;
    use crate::pointer::{ChooserHit, PortalPointerState, handle_pointer, hit_test};
    use crate::window::{ChooserWindow, Focus, Modal, PendingAccept};
    use tinshell_app::{InputSource, PointerKind, WindowEvent, WindowId};
    use tinshell_paths::{MapEnv, Paths};
    use tinshell_ui::HeadlessSurface;

    fn fixture(name: &str) -> (Paths, std::path::PathBuf, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-portal-render-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        std::fs::create_dir_all(home.join("Documents")).unwrap();
        std::fs::write(home.join("alpha.txt"), b"hello").unwrap();
        std::fs::write(home.join("photo.png"), b"pngdata").unwrap();
        let paths = Paths::resolve(
            &MapEnv::new()
                .with("HOME", home.to_string_lossy())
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
        .unwrap();
        (paths, dir, home)
    }

    fn window_for(paths: &Paths, home: &std::path::Path) -> ChooserWindow {
        let mut options = crate::chooser::ChooserOptions::default();
        options.current_folder = Some(home.to_string_lossy().into_owned());
        options.title = "Pick".to_string();
        ChooserWindow::new(
            ChooserMode::OpenFile,
            options,
            PortalSettings::defaults(),
            paths,
        )
    }

    fn render_pixels(
        window: &ChooserWindow,
        hover: &ChooserHover,
        width: f64,
        height: f64,
    ) -> (usize, Vec<u8>) {
        let surface = HeadlessSurface::render(
            tinshell_ui::RenderTarget::new(width, height, 1.0),
            |canvas| draw_chooser(canvas, window, hover),
        )
        .unwrap();
        let stride = surface.stride() as usize;
        let height_px = surface.height() as usize;
        let mut bytes = Vec::new();
        surface
            .with_data(|data| bytes.extend_from_slice(&data[..stride * height_px]))
            .unwrap();
        (stride, bytes)
    }

    fn pixel(image: &(usize, Vec<u8>), x: usize, y: usize) -> (u8, u8, u8, u8) {
        let (stride, bytes) = image;
        let offset = y * stride + x * 4;
        (
            bytes[offset + 2],
            bytes[offset + 1],
            bytes[offset],
            bytes[offset + 3],
        )
    }

    #[test]
    fn geometry_keeps_body_between_header_status_and_action_bar() {
        let (paths, dir, home) = fixture("geometry");
        let window = window_for(&paths, &home);
        let layout = ChooserLayout::compute(&window);
        assert_eq!(layout.surface, Rect::new(0.0, 0.0, 630.0, 420.0));
        assert_eq!(layout.header.height, 47.0);
        assert_eq!(layout.body.y, 47.0);
        assert_eq!(layout.body.bottom() + 26.0 + 1.0 + 46.0, 420.0);
        assert_eq!(layout.status.height, 26.0);
        assert_eq!(layout.action_bar.height, 46.0);
        assert_eq!(layout.places.width, 150.0);
        assert!(layout.back_button.x < layout.forward_button.x);
        assert!(layout.forward_button.x < layout.up_button.x);
        assert!(layout.hidden_button.x < layout.reload_button.x);
        assert!(layout.cancel_button.right() < layout.accept_button.x);
        assert!(layout.preview.is_none());
        assert_eq!(layout.columns.name_column.width, 317.0);
        assert_eq!(layout.columns.size_column.width, 63.0);
        assert_eq!(layout.columns.modified_column.width, 92.0);
        assert_eq!(layout.columns.size_header.width, 51.0);
        assert_eq!(layout.columns.modified_header.width, 80.0);
        let row = layout.row_rect(0, 0.0);
        assert_eq!(row.y, layout.listing.y + 20.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn wider_columns_expand_and_header_clicks_toggle_the_sort_arrow() {
        let (paths, dir, home) = fixture("wide");
        let mut window = window_for(&paths, &home);
        window.settings.window.default_width = 900.0;
        let layout = ChooserLayout::compute(&window);
        assert_eq!(layout.columns.size_column.width, 63.0);
        assert_eq!(layout.columns.modified_column.width, 92.0);
        assert_eq!(
            layout.columns.name_column.width,
            900.0 - 8.0 - 150.0 - 63.0 - 92.0
        );
        assert_eq!(
            layout.columns.size_column.x,
            layout.listing.x + layout.columns.name_column.width
        );
        assert_eq!(
            layout.columns.modified_column.x,
            layout.columns.size_column.x + 63.0
        );
        let base = render_pixels(&window, &ChooserHover::default(), 900.0, 420.0);
        let header = layout.columns.header_cell(SortKey::Modified);
        let mut pointer = crate::pointer::PortalPointerState::default();
        let click = |window: &mut ChooserWindow,
                     pointer: &mut crate::pointer::PortalPointerState| {
            let event = tinshell_app::WindowEvent::Pointer {
                window: tinshell_app::WindowId(0),
                kind: tinshell_app::PointerKind::Press(0x110),
                source: tinshell_app::InputSource::Pointer,
                x: header.x + header.width / 2.0,
                y: header.y + header.height / 2.0,
                modifiers: Default::default(),
                serial: None,
            };
            crate::pointer::handle_pointer(window, pointer, &event);
        };
        click(&mut window, &mut pointer);
        assert_eq!(window.sort.key, SortKey::Modified);
        assert!(window.sort.ascending);
        let modified = render_pixels(&window, &ChooserHover::default(), 900.0, 420.0);
        assert_ne!(base.1, modified.1, "sort arrow and order change the frame");
        click(&mut window, &mut pointer);
        assert!(!window.sort.ascending);
        let descending = render_pixels(&window, &ChooserHover::default(), 900.0, 420.0);
        assert_ne!(modified.1, descending.1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn preview_pane_takes_listing_space_across_modes_at_409() {
        let (paths, dir, home) = fixture("preview409");
        let png = tinshell_ui::HeadlessSurface::render_png(
            tinshell_ui::RenderTarget::new(120.0, 80.0, 1.0),
            |canvas| {
                canvas.fill_rect(
                    Rect::new(0.0, 0.0, 120.0, 80.0),
                    Paint::new(0.2, 0.5, 0.8, 1.0),
                );
            },
        )
        .unwrap();
        std::fs::write(home.join("photo.png"), png).unwrap();
        let folder = home.to_string_lossy().into_owned();
        let make = |mode: ChooserMode, options: crate::chooser::ChooserOptions| {
            let mut window = ChooserWindow::new(mode, options, PortalSettings::defaults(), &paths);
            window.preview_store.set_width(409);
            window.preview_settings = window.preview_store.settings();
            window.preview_session =
                tinshell_services::media_preview::PreviewSession { enabled: true };
            window
        };
        let base_options = || {
            let mut options = crate::chooser::ChooserOptions::default();
            options.current_folder = Some(folder.clone());
            options
        };
        let index_of = |window: &ChooserWindow, name: &str| {
            window
                .visible_entries()
                .iter()
                .position(|entry| entry.name == name)
                .unwrap()
        };

        let mut open = make(ChooserMode::OpenFile, base_options());
        let photo = index_of(&open, "photo.png");
        open.select_row(photo, false, false);
        assert!(matches!(
            open.preview.content,
            crate::preview::PreviewContent::Still {
                width: 120,
                height: 80,
                ..
            }
        ));
        assert!(!open.preview.openable);
        assert!(
            open.preview
                .details
                .iter()
                .any(|row| row.label == "dimensions" && row.value == "120 × 80")
        );
        assert!(
            open.preview
                .details
                .iter()
                .any(|row| row.label == "modified")
        );
        let layout = ChooserLayout::compute(&open);
        let pane = layout.preview.expect("preview pane visible");
        assert_eq!(pane, Rect::new(378.0, 48.0, 252.0, 299.0));
        assert_eq!(layout.listing.width, 218.0);
        assert_eq!(layout.listing.right(), pane.x - (PANED_HANDLE_STRIP + 1.0));
        assert_eq!(
            preview_detail_label_width(&preview_style(), 13.0, &open.preview.details),
            48.0
        );
        assert!(layout.listing.x + layout.listing.width <= pane.x);
        assert!(layout.columns.name_column.width > 0.0);
        assert!(preview_open_box(&open, pane).is_none());
        let image = render_pixels(&open, &ChooserHover::default(), 630.0, 420.0);
        let row = layout.row_rect(photo, 0.0);
        let pane_x = (pane.x + pane.width - 4.0) as usize;
        assert_eq!(
            pixel(&image, pane_x, (row.y + row.height / 2.0) as usize),
            pixel(&image, pane_x, (pane.y + 4.0) as usize),
            "selection fill stays inside the listing"
        );
        let plain = index_of(&open, "alpha.txt");
        open.select_row(plain, false, false);
        assert!(open.preview.openable);
        assert!(preview_open_box(&open, pane).is_some());
        let folder_index = index_of(&open, "Documents");
        open.select_row(folder_index, false, false);
        assert!(matches!(
            open.preview.content,
            crate::preview::PreviewContent::Placeholder {
                glyph: GLYPH_PREVIEW_FOLDER,
                note: "folder"
            }
        ));
        assert!(open.preview.openable);
        let other = render_pixels(&open, &ChooserHover::default(), 630.0, 420.0);
        assert_ne!(image.1, other.1);

        open.settings.window.default_width = 900.0;
        open.select_row(photo, false, false);
        let wide = ChooserLayout::compute(&open);
        let wide_pane = wide.preview.unwrap();
        assert_eq!(wide_pane.width, 417.0);
        assert_eq!(
            wide.listing.right(),
            wide_pane.x - (PANED_HANDLE_STRIP + 1.0)
        );
        let wide_image = render_pixels(&open, &ChooserHover::default(), 900.0, 420.0);
        assert_eq!(wide_image.1.len(), 900 * 420 * 4);

        let mut save_options = base_options();
        save_options.current_name = Some("photo.png".to_string());
        let mut save = make(ChooserMode::SaveFile, save_options);
        let photo_index = index_of(&save, "photo.png");
        save.select_row(photo_index, false, false);
        assert!(matches!(
            save.preview.content,
            crate::preview::PreviewContent::Still { .. }
        ));
        let save_layout = ChooserLayout::compute(&save);
        assert_eq!(
            save_layout.listing.right(),
            save_layout.preview.unwrap().x - (PANED_HANDLE_STRIP + 1.0)
        );
        let _ = render_pixels(&save, &ChooserHover::default(), 630.0, 420.0);

        let mut save_many_options = base_options();
        save_many_options.current_name = Some("photo.png".to_string());
        save_many_options.input_files = vec!["photo.png".to_string()];
        let mut save_many = make(ChooserMode::SaveFiles, save_many_options);
        let photo_index = index_of(&save_many, "photo.png");
        save_many.select_row(photo_index, false, false);
        assert!(matches!(
            save_many.preview.content,
            crate::preview::PreviewContent::Still { .. }
        ));
        let many_layout = ChooserLayout::compute(&save_many);
        assert_eq!(
            many_layout.listing.right(),
            many_layout.preview.unwrap().x - (PANED_HANDLE_STRIP + 1.0)
        );
        let _ = render_pixels(&save_many, &ChooserHover::default(), 630.0, 420.0);

        let mut multi_options = base_options();
        multi_options.multiple = true;
        let mut multi = make(ChooserMode::OpenFile, multi_options);
        let photo_index = index_of(&multi, "photo.png");
        multi.select_row(photo_index, true, false);
        assert!(matches!(
            multi.preview.content,
            crate::preview::PreviewContent::Still { .. }
        ));
        let multi_layout = ChooserLayout::compute(&multi);
        assert_eq!(
            multi_layout.listing.right(),
            multi_layout.preview.unwrap().x - (PANED_HANDLE_STRIP + 1.0)
        );
        let _ = render_pixels(&multi, &ChooserHover::default(), 630.0, 420.0);

        let mut dir_options = base_options();
        dir_options.directory = true;
        let mut dir_window = make(ChooserMode::OpenFile, dir_options);
        dir_window.select_row(0, false, false);
        assert!(matches!(
            dir_window.preview.content,
            crate::preview::PreviewContent::Empty
        ));
        let dir_layout = ChooserLayout::compute(&dir_window);
        assert_eq!(
            dir_layout.listing.right(),
            dir_layout.preview.unwrap().x - (PANED_HANDLE_STRIP + 1.0)
        );
        let _ = render_pixels(&dir_window, &ChooserHover::default(), 630.0, 420.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn card_tokens_and_selection_land_on_expected_pixels() {
        let (paths, dir, home) = fixture("pixels");
        let mut window = window_for(&paths, &home);
        let layout = ChooserLayout::compute(&window);
        let image = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        // Body interior outside the places rows: card colour at 50% alpha.
        let (_, _, _, alpha) = pixel(&image, 2, 200);
        assert_eq!(alpha, 128, "card alpha 0.5 at scale 1");
        // Action primary button accent fill.
        let accept = layout.accept_button;
        let (r, g, b, _) = pixel(
            &image,
            (accept.x + 4.0) as usize,
            (accept.y + accept.height / 2.0) as usize,
        );
        assert_eq!((r, g, b), (138, 181, 247));
        // Select a row and check the selection fill and accent edge.
        let index = window
            .visible_entries()
            .iter()
            .position(|entry| entry.name == "photo.png")
            .unwrap();
        window.select_row(index, false, false);
        let image = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        let row = layout.row_rect(index, 0.0);
        assert_eq!(row.x, layout.listing.x + 2.0);
        assert_eq!(row.right(), layout.listing.right() - 2.0);
        let (_, _, _, edge_alpha) = pixel(
            &image,
            (row.x + 1.0) as usize,
            (row.y + row.height / 2.0) as usize,
        );
        assert_eq!(edge_alpha, 255, "accent edge is opaque");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn scrolled_listing_clips_rows_and_draws_scrollbar() {
        let (paths, dir, home) = fixture("scrolled");
        for index in 0..20 {
            std::fs::write(home.join(format!("scroll-{index:02}.txt")), b"row").unwrap();
        }
        let mut window = window_for(&paths, &home);
        let layout = ChooserLayout::compute(&window);
        let top = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        window.scroll_offset = 300.0;
        let scrolled = render_pixels(&window, &ChooserHover::default(), 630.0, 360.0);
        let header_x = (layout.listing.x + 40.0) as usize;
        let header_y = (layout.header.y + 15.0) as usize;
        assert_eq!(
            pixel(&scrolled, header_x, header_y),
            pixel(&top, header_x, header_y)
        );
        let status_x = (layout.listing.x + 10.0) as usize;
        let status_y = (layout.status.y + 6.0) as usize;
        assert_eq!(
            pixel(&scrolled, status_x, status_y),
            pixel(&top, status_x, status_y)
        );
        let scrollbar_x = (layout.listing.right() - 1.0) as usize;
        let mut max_alpha = 0;
        for y in (layout.listing.y + 28.0) as usize..layout.listing.bottom() as usize {
            max_alpha = max_alpha.max(pixel(&scrolled, scrollbar_x, y).3);
        }
        assert!(max_alpha > 150, "overlay scrollbar thumb is visible");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn chooser_states_render_deterministically() {
        let (paths, dir, home) = fixture("states");
        let mut window = window_for(&paths, &home);
        let first = HeadlessSurface::render_png(
            tinshell_ui::RenderTarget::new(630.0, 420.0, 1.0),
            |canvas| draw_chooser(canvas, &window, &ChooserHover::default()),
        )
        .unwrap();
        let second = HeadlessSurface::render_png(
            tinshell_ui::RenderTarget::new(630.0, 420.0, 1.0),
            |canvas| draw_chooser(canvas, &window, &ChooserHover::default()),
        )
        .unwrap();
        assert_eq!(first, second);
        assert!(first.starts_with(&[0x89, b'P', b'N', b'G']));

        // Loading state renders blank listing area.
        window.begin_reload();
        let loading = HeadlessSurface::render_png(
            tinshell_ui::RenderTarget::new(630.0, 420.0, 1.0),
            |canvas| draw_chooser(canvas, &window, &ChooserHover::default()),
        )
        .unwrap();
        assert_ne!(first, loading);
        window.finish_reload();

        // Empty folder state.
        let empty_dir = home.join("empty");
        std::fs::create_dir_all(&empty_dir).unwrap();
        window.show_dir(&empty_dir.to_string_lossy());
        assert_eq!(window.visible_entries().len(), 0);
        let empty = HeadlessSurface::render_png(
            tinshell_ui::RenderTarget::new(630.0, 420.0, 1.0),
            |canvas| draw_chooser(canvas, &window, &ChooserHover::default()),
        )
        .unwrap();
        assert_ne!(empty, loading);

        // Error state.
        let missing = home.join("missing");
        window.show_dir(&missing.to_string_lossy());
        assert!(window.error.is_some());
        assert!(window.status_text().starts_with("error: "));
        let error = HeadlessSurface::render_png(
            tinshell_ui::RenderTarget::new(630.0, 420.0, 1.0),
            |canvas| draw_chooser(canvas, &window, &ChooserHover::default()),
        )
        .unwrap();
        assert_ne!(error, empty);

        // Path edit state.
        window.show_dir(&home.to_string_lossy());
        window.begin_path_edit();
        assert_eq!(window.focus, Focus::Path);
        let edit = HeadlessSurface::render_png(
            tinshell_ui::RenderTarget::new(630.0, 420.0, 1.0),
            |canvas| draw_chooser(canvas, &window, &ChooserHover::default()),
        )
        .unwrap();
        assert_ne!(edit, empty);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn path_edit_selects_text_and_fits_the_header_title_slot() {
        let (paths, dir, home) = fixture("path-edit");
        let mut window = window_for(&paths, &home);
        let layout = ChooserLayout::compute(&window);
        assert_eq!(layout.path_area, Rect::new(110.0, 6.0, 444.0, 34.0));
        assert!(layout.path_area.right() < layout.hidden_button.x);
        let base = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        window.begin_path_edit();
        assert_eq!(
            window.path_input.selection(),
            Some((0, window.path_input.char_count()))
        );
        let selected = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        assert_ne!(pixel(&base, 553, 20), pixel(&selected, 553, 20));
        let (red, _, blue, _) = pixel(&selected, 125, 14);
        assert!(blue > red, "selected path text carries the selection fill");
        window.path_input.clear_selection();
        let unselected = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        assert_ne!(selected, unselected);
        assert_ne!(pixel(&selected, 125, 31), pixel(&unselected, 125, 31));
        window.focus = Focus::List;
        let unfocused = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        assert_ne!(unselected, unfocused, "unfocused path editor hides caret");
        window.focus = Focus::Path;
        assert_eq!(
            unselected,
            render_pixels(&window, &ChooserHover::default(), 630.0, 420.0)
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn save_name_entry_paints_focused_caret_and_selection() {
        let (paths, dir, home) = fixture("save-name-caret");
        let mut options = crate::chooser::ChooserOptions::default();
        options.current_folder = Some(home.to_string_lossy().into_owned());
        options.current_name = Some("alpha.txt".to_string());
        let mut window = ChooserWindow::new(
            ChooserMode::SaveFile,
            options,
            PortalSettings::defaults(),
            &paths,
        );
        window.focus = Focus::Name;
        window.name_input.set_cursor(3);
        window.name_input.clear_selection();
        let focused = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        window.focus = Focus::List;
        let unfocused = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        assert_ne!(focused, unfocused, "focused save name paints caret");
        window.focus = Focus::Name;
        window.name_input.set_selection(0, 3);
        let selected = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        assert_ne!(focused, selected, "selection paints in save name");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn hover_filter_preview_and_modal_states_render() {
        let (paths, dir, home) = fixture("hover");
        let mut window = window_for(&paths, &home);
        let base = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        let hovered_row = render_pixels(
            &window,
            &ChooserHover {
                row: Some(0),
                ..ChooserHover::default()
            },
            630.0,
            420.0,
        );
        assert_ne!(
            pixel(&base, 200, 100),
            pixel(&hovered_row, 200, 100),
            "row hover changes the row fill"
        );
        let cancel_hover = render_pixels(
            &window,
            &ChooserHover {
                cancel: true,
                ..ChooserHover::default()
            },
            630.0,
            420.0,
        );
        let layout = ChooserLayout::compute(&window);
        let sample_x = (layout.cancel_button.x + 2.0) as usize;
        let sample_y = (layout.cancel_button.y + 2.0) as usize;
        assert_ne!(
            pixel(&base, sample_x, sample_y),
            pixel(&cancel_hover, sample_x, sample_y)
        );

        // Filter dropdown.
        let mut filter_options = crate::chooser::ChooserOptions::default();
        filter_options.current_folder = Some(home.to_string_lossy().into_owned());
        filter_options.filters = vec![
            crate::chooser::Filter {
                name: "All files".to_string(),
                rules: Vec::new(),
            },
            crate::chooser::Filter {
                name: "PNG".to_string(),
                rules: vec![crate::chooser::FilterRule {
                    kind: crate::chooser::FilterRuleKind::Glob,
                    pattern: "*.png".to_string(),
                }],
            },
        ];
        let mut filtered = ChooserWindow::new(
            ChooserMode::OpenFile,
            filter_options,
            PortalSettings::defaults(),
            &paths,
        );
        let layout = ChooserLayout::compute(&filtered);
        assert!(layout.filter_dropdown.is_some());
        assert_eq!(filtered.visible_entries().len(), 3);
        filtered.set_filter(1);
        assert_eq!(filtered.visible_entries().len(), 2);
        let _ = render_pixels(&filtered, &ChooserHover::default(), 630.0, 420.0);

        // Preview pane displaces the listing.
        window.toggle_preview();
        let layout = ChooserLayout::compute(&window);
        let pane = layout.preview.unwrap();
        assert_eq!(pane.width, 252.0);
        assert!(layout.listing.width < 630.0 - 150.0);
        let _ = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);

        // Save dialog name entry and modal.
        let mut save_options = crate::chooser::ChooserOptions::default();
        save_options.current_folder = Some(home.to_string_lossy().into_owned());
        let mut save = ChooserWindow::new(
            ChooserMode::SaveFile,
            save_options,
            PortalSettings::defaults(),
            &paths,
        );
        let layout = ChooserLayout::compute(&save);
        assert!(layout.name_entry.is_some());
        save.try_accept();
        assert!(save.modal.is_some());
        let modal = render_pixels(&save, &ChooserHover::default(), 630.0, 420.0);
        let (_, _, _, scrim_alpha) = pixel(&modal, 10, 10);
        assert!(scrim_alpha > 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn places_rail_clips_rows_and_scrolls_with_pointer_wheel() {
        let (paths, dir, home) = fixture("places-overflow");
        for name in [
            "Desktop",
            "Downloads",
            "Music",
            "Pictures",
            "Videos",
            "Public",
            "Templates",
        ] {
            std::fs::create_dir_all(home.join(name)).unwrap();
        }
        for index in 0..20 {
            std::fs::write(home.join(format!("entry-{index:02}.txt")), b"row").unwrap();
        }
        let mut window = window_for(&paths, &home);
        window.settings.window.default_height = 360.0;
        assert!(
            window.places.len() >= 6,
            "fixture exposes a long places rail"
        );
        let layout = ChooserLayout::compute(&window);
        let max_scroll = places_max_scroll(window.places.len(), layout.places.height);
        assert!(max_scroll > 0.0);
        let top = render_pixels(&window, &ChooserHover::default(), 630.0, 360.0);
        let saved_places = std::mem::take(&mut window.places);
        let blank = render_pixels(&window, &ChooserHover::default(), 630.0, 360.0);
        window.places = saved_places;
        assert_eq!(
            pixel(&top, 50, (layout.action_bar.y + 8.0) as usize),
            pixel(&blank, 50, (layout.action_bar.y + 8.0) as usize),
            "rail rows never paint over the action bar"
        );
        assert_eq!(
            pixel(&top, 50, (layout.status.y + 8.0) as usize),
            pixel(&blank, 50, (layout.status.y + 8.0) as usize),
            "rail rows never paint over the status line"
        );
        assert!(
            !matches!(
                hit_test(&window, false, 50.0, layout.action_bar.y + 12.0),
                ChooserHit::Place(_)
            ),
            "off-rail rows are not hit targets"
        );

        let mut pointer = PortalPointerState::default();
        let step = max_scroll.min(10.0);
        let event = WindowEvent::Pointer {
            window: WindowId(0),
            kind: PointerKind::Axis { dx: 0.0, dy: step },
            source: InputSource::Pointer,
            x: 40.0,
            y: layout.places.y + 40.0,
            modifiers: Default::default(),
            serial: None,
        };
        assert!(handle_pointer(&mut window, &mut pointer, &event));
        assert_eq!(window.places_scroll, step);
        let event = WindowEvent::Pointer {
            window: WindowId(0),
            kind: PointerKind::Axis { dx: 0.0, dy: 100.0 },
            source: InputSource::Pointer,
            x: 40.0,
            y: layout.places.y + 40.0,
            modifiers: Default::default(),
            serial: None,
        };
        assert!(handle_pointer(&mut window, &mut pointer, &event));
        assert_eq!(window.places_scroll, max_scroll);
        let event = WindowEvent::Pointer {
            window: WindowId(0),
            kind: PointerKind::Axis { dx: 0.0, dy: 10.0 },
            source: InputSource::Pointer,
            x: layout.listing.x + 20.0,
            y: layout.listing.y + 40.0,
            modifiers: Default::default(),
            serial: None,
        };
        assert!(handle_pointer(&mut window, &mut pointer, &event));
        assert_eq!(window.scroll_offset, 10.0);
        let scrolled = render_pixels(&window, &ChooserHover::default(), 630.0, 360.0);
        assert_ne!(top.1, scrolled.1);
        let last = window.places.len() - 1;
        let row = place_row_rect(last, window.places_scroll);
        assert!(row.y >= layout.places.y && row.bottom() <= layout.places.bottom());
        assert_eq!(
            hit_test(&window, false, row.x + 20.0, row.y + 15.0),
            ChooserHit::Place(last)
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn modal_wraps_long_message_and_detail_with_natural_buttons() {
        let (paths, dir, home) = fixture("modal-wrap");
        let mut window = window_for(&paths, &home);
        let layout = ChooserLayout::compute(&window);
        let long_name = format!("{}.txt", "very-long-file-name-".repeat(8));
        let alert = Modal::Alert {
            message: "Please select a file.".to_string(),
        };
        let confirm = Modal::ConfirmOverwrite {
            target: format!("/tmp/{long_name}"),
            detail: "Do you want to replace it?".to_string(),
            pending: PendingAccept::Save,
        };
        let long_detail = Modal::ConfirmOverwrite {
            target: format!("/tmp/{long_name}"),
            detail: "3 of the 4 files already exist because another application wrote them in this folder. Replace them?".to_string(),
            pending: PendingAccept::SaveMany,
        };
        let alert_geo = modal_geometry(&layout, &alert);
        let confirm_geo = modal_geometry(&layout, &confirm);
        let long_geo = modal_geometry(&layout, &long_detail);
        assert!(alert_geo.detail.is_none());
        let detail = confirm_geo
            .detail
            .expect("overwrite detail line is laid out");
        assert!(detail.y > confirm_geo.message.bottom());
        assert!(confirm_geo.message.height > alert_geo.message.height);
        assert!(confirm_geo.panel.height > alert_geo.panel.height);
        assert!(confirm_geo.primary.width > alert_geo.primary.width);
        assert!(
            long_geo.detail.unwrap().height > detail.height,
            "long detail wraps onto extra lines"
        );
        assert!(long_geo.panel.height > confirm_geo.panel.height);
        assert!(long_geo.panel.x >= layout.surface.x);
        assert!(long_geo.panel.right() <= layout.surface.right());
        assert_eq!(
            modal_button_boxes(&layout, &confirm),
            (confirm_geo.primary, confirm_geo.secondary)
        );

        window.modal = Some(confirm.clone());
        let short = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        window.modal = Some(long_detail);
        let wrapped = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        assert_ne!(short.1, wrapped.1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn filter_dropdown_arrow_and_long_labels_stay_inside_the_action_bar() {
        let (paths, dir, home) = fixture("filter-fit");
        let folder = home.to_string_lossy().into_owned();
        let long_name = "All world files with long filter name".to_string();
        let options = |filters: Vec<Filter>, name: Option<&str>| {
            let mut options = ChooserOptions::default();
            options.current_folder = Some(folder.clone());
            options.current_name = name.map(str::to_string);
            options.filters = filters;
            options
        };
        let filter = |name: &str| Filter {
            name: name.to_string(),
            rules: Vec::new(),
        };

        let short = ChooserWindow::new(
            ChooserMode::OpenFile,
            options(vec![filter("PNG"), filter("Text files")], None),
            PortalSettings::defaults(),
            &paths,
        );
        let short_layout = ChooserLayout::compute(&short);
        let short_rect = short_layout.filter_dropdown.unwrap();
        let arrow = filter_arrow_rect(short_rect);
        assert!(arrow.x >= short_rect.x);
        assert!(arrow.right() <= short_rect.right());
        assert!(arrow.x < short_rect.x + 157.0);
        assert!(short_rect.width < filter_natural_width("Text files"));
        let popup = filter_popup_rect(&short, &short_layout).unwrap();
        assert!(popup.width >= short_rect.width);

        let long = ChooserWindow::new(
            ChooserMode::OpenFile,
            options(vec![filter(&long_name), filter("Text files")], None),
            PortalSettings::defaults(),
            &paths,
        );
        let long_layout = ChooserLayout::compute(&long);
        let long_rect = long_layout.filter_dropdown.unwrap();
        assert!(long_rect.right() <= long_layout.cancel_button.x - 8.0 - 32.0);
        assert!(long_layout.preview_toggle.x >= long_rect.right() + 8.0);
        assert!(long_layout.preview_toggle.right() < long_layout.cancel_button.x);
        let long_popup = filter_popup_rect(&long, &long_layout).unwrap();
        assert_eq!(long_rect.width, filter_natural_width(&long_name));
        assert!(long_popup.width >= long_rect.width);
        assert!(long_popup.right() <= long_layout.surface.right() - 8.0 + 0.001);

        let save = ChooserWindow::new(
            ChooserMode::SaveFile,
            options(vec![filter(&long_name)], Some("out.txt")),
            PortalSettings::defaults(),
            &paths,
        );
        let save_layout = ChooserLayout::compute(&save);
        let save_rect = save_layout.filter_dropdown.unwrap();
        let entry = save_layout.name_entry.unwrap();
        assert_eq!(entry.x, save_rect.right() + 8.0);
        assert!(save_layout.preview_toggle.x >= entry.right() + 8.0);
        assert!(save_layout.preview_toggle.right() < save_layout.cancel_button.x);

        let short_px = render_pixels(&short, &ChooserHover::default(), 630.0, 420.0);
        let long_px = render_pixels(&long, &ChooserHover::default(), 630.0, 420.0);
        let save_px = render_pixels(&save, &ChooserHover::default(), 630.0, 420.0);
        assert_ne!(short_px.1, long_px.1);
        assert_ne!(long_px.1, save_px.1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn deep_breadcrumbs_clip_to_path_slot_and_scroll_to_tail() {
        let (paths, dir, home) = fixture("deep-path");
        let deep = home.join("alpha/bravo/charlie/delta/echo/foxtrot/golf");
        std::fs::create_dir_all(&deep).unwrap();
        let deep_text = deep.to_string_lossy().into_owned();
        let mut options = ChooserOptions::default();
        options.current_folder = Some(deep_text.clone());
        let mut window = ChooserWindow::new(
            ChooserMode::OpenFile,
            options,
            PortalSettings::defaults(),
            &paths,
        );
        window.display_path = None;
        let layout = ChooserLayout::compute(&window);
        let boxes = breadcrumb_boxes(&window, &layout);
        assert!(!boxes.is_empty());
        for (rect, _) in &boxes {
            assert!(rect.x >= layout.path_area.x - 0.01);
            assert!(rect.right() <= layout.path_area.right() + 0.01);
        }
        let (last, target) = boxes.last().unwrap();
        assert_eq!(target, &deep_text);
        assert!((last.right() - layout.path_area.right()).abs() < 0.01);
        let deep_px = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);

        window.show_dir(&home.to_string_lossy());
        let short_px = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        assert_ne!(deep_px.1, short_px.1);
        for button in [layout.hidden_button, layout.reload_button] {
            for y in (button.y as usize)..(button.bottom() as usize) {
                for x in (button.x as usize)..(button.right() as usize) {
                    assert_eq!(
                        pixel(&deep_px, x, y),
                        pixel(&short_px, x, y),
                        "breadcrumbs never paint over header buttons at ({x}, {y})"
                    );
                }
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn status_text_uses_the_full_surface_width() {
        let (paths, dir, home) = fixture("status-wide");
        let long_name = format!("{}.txt", "status-wide-selection-".repeat(9));
        std::fs::write(home.join(&long_name), b"x").unwrap();
        let mut options = ChooserOptions::default();
        options.current_folder = Some(home.to_string_lossy().into_owned());
        let mut settings = PortalSettings::defaults();
        settings.window.default_width = 900.0;
        let mut window = ChooserWindow::new(ChooserMode::OpenFile, options, settings, &paths);
        let index = window
            .visible_entries()
            .iter()
            .position(|entry| entry.name == long_name)
            .unwrap();
        window.select_row(index, false, false);
        let selected = render_pixels(&window, &ChooserHover::default(), 900.0, 420.0);
        window.cursor = None;
        window.picked.clear();
        let cleared = render_pixels(&window, &ChooserHover::default(), 900.0, 420.0);
        let layout = ChooserLayout::compute(&window);
        let mut extends_past_610 = false;
        for y in (layout.status.y as usize)..(layout.status.bottom() as usize) {
            for x in 625..890 {
                if pixel(&selected, x, y) != pixel(&cleared, x, y) {
                    extends_past_610 = true;
                    break;
                }
            }
            if extends_past_610 {
                break;
            }
        }
        assert!(extends_past_610, "status text is not clipped at 610 px");
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    fn chooser_text_width_measurements_reuse_cached_entries() {
        TEXT_WIDTH_CACHE.with(|cache| {
            let mut cache = cache.borrow_mut();
            cache.buckets.clear();
            cache.count = 0;
        });
        let style = action_text_style(TextStyleWeight::Bold);
        let first = measure_text_width("Open", &style);
        assert_eq!(text_width_cache_len(), 1);
        let second = measure_text_width("Open", &style);
        assert_eq!(first, second);
        assert_eq!(text_width_cache_len(), 1);
        let other = measure_text_width("Cancel", &style);
        assert!(other > 0.0);
        assert_eq!(text_width_cache_len(), 2);
    }

    #[test]
    fn live_96dpi_places_chrome_and_save_entry_metrics() {
        assert_eq!(DEFAULT_FONT_SIZE, LIVE_INHERITED_FONT_SIZE);
        assert_eq!(HEADER_FONT_SIZE, LIVE_INHERITED_FONT_SIZE * 0.9);
        let (paths, dir, home) = fixture("live-chrome");
        for name in [
            "Desktop",
            "Documents",
            "Downloads",
            "Music",
            "Pictures",
            "Videos",
            "Public",
            "Templates",
        ] {
            std::fs::create_dir_all(home.join(name)).unwrap();
        }
        let bookmark_dir = home.join("BookmarkDir");
        std::fs::create_dir_all(&bookmark_dir).unwrap();
        let bookmarks = paths.config_home.join("gtk-3.0/bookmarks");
        std::fs::create_dir_all(bookmarks.parent().unwrap()).unwrap();
        std::fs::write(
            &bookmarks,
            format!("file://{} Bookmark\n", bookmark_dir.to_string_lossy()),
        )
        .unwrap();
        let open = window_for(&paths, &home);
        assert_eq!(open.places.len(), 10);
        let layout = ChooserLayout::compute(&open);
        assert_eq!(layout.body.y, 47.0);
        assert_eq!(layout.body.height, 300.0);
        assert_eq!(layout.status.height, 26.0);
        assert_eq!(layout.action_bar.height, 46.0);
        assert_eq!(layout.places.height, 299.0);
        assert_eq!(places_content_height(10), 280.0);
        assert_eq!(places_max_scroll(10, layout.places.height), 0.0);
        let last_place = place_row_rect(9, 0.0);
        assert!(last_place.bottom() <= layout.places.bottom());
        assert_eq!(PLACE_ROW_STRIDE, 28.0);
        assert_eq!(PLACE_ROW_HEIGHT, 26.0);
        assert_eq!(layout.columns.header.height, 20.0);
        assert_eq!(layout.row_rect(0, 0.0).y, layout.listing.y + 20.0);
        assert_eq!(
            (layout.accept_button.width, layout.accept_button.height),
            (52.0, 34.0)
        );
        assert_eq!(
            (layout.cancel_button.width, layout.cancel_button.height),
            (68.0, 34.0)
        );
        assert_eq!(layout.preview_toggle.x, 8.0);
        assert_eq!(
            (layout.preview_toggle.width, layout.preview_toggle.height),
            (32.0, 34.0)
        );
        assert_eq!(layout.accept_button.x, 570.0);
        assert_eq!(layout.cancel_button.x, 494.0);

        let mut save_options = crate::chooser::ChooserOptions::default();
        save_options.current_folder = Some(home.to_string_lossy().into_owned());
        save_options.input_files = vec!["fixture-output.txt".into()];
        let save_files = ChooserWindow::new(
            ChooserMode::SaveFiles,
            save_options,
            PortalSettings::defaults(),
            &paths,
        );
        let save_layout = ChooserLayout::compute(&save_files);
        let entry = save_layout.name_entry.unwrap();
        assert_eq!(entry, Rect::new(8.0, 380.0, 299.0, 34.0));
        assert_eq!(save_layout.preview_toggle.x, 315.0);
        assert_eq!(save_layout.cancel_button.x, 494.0);

        let mut name_options = crate::chooser::ChooserOptions::default();
        name_options.current_folder = Some(home.to_string_lossy().into_owned());
        name_options.current_name = Some("new-output-document.txt".into());
        let mut named = ChooserWindow::new(
            ChooserMode::SaveFile,
            name_options,
            PortalSettings::defaults(),
            &paths,
        );
        let name_layout = ChooserLayout::compute(&named);
        let entry = name_layout.name_entry.unwrap();
        assert_eq!(entry, Rect::new(8.0, 380.0, 299.0, 34.0));
        assert_eq!(named.name_input.selection(), Some((0, 23)));
        let selected = render_pixels(&named, &ChooserHover::default(), 630.0, 420.0);
        let mut selected_max = 0u8;
        for x in 20..245 {
            for y in 385..405 {
                selected_max = selected_max.max(pixel(&selected, x, y).0);
            }
        }
        assert!(
            selected_max <= 205,
            "selection tints the selected save name like Gtk ({selected_max})"
        );
        named.name_input.clear_selection();
        let plain = render_pixels(&named, &ChooserHover::default(), 630.0, 420.0);
        let mut plain_max = 0u8;
        for x in 20..245 {
            for y in 385..405 {
                plain_max = plain_max.max(pixel(&plain, x, y).0);
            }
        }
        assert!(plain_max >= 225);
        let _ = std::fs::remove_dir_all(dir);
    }
}
