//! Deterministic Cairo/Pango drawing for the chooser dialog.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use tinshell_draw::{Canvas, CornerRadii, Paint, Rect, TextStyle, TextStyleWeight};
use tinshell_theme::{Colour, FONT_FAMILY};
use tinshell_ui::chrome::{
    HEADER_HEIGHT as SHARED_HEADER_HEIGHT, HeaderButtonState, draw_header_button,
    draw_status_fallback_line, layout_header as shared_header_layout,
};
use tinshell_ui::confirm_popup::{ConfirmAction, ConfirmPopup, ConfirmPopupLayout};
use tinshell_ui::file_browser::draw_places_rail_active;
use tinshell_ui::file_browser::{
    COLUMN_HEADER_HEIGHT, ColumnHeaderCell, ColumnHeaderState, ColumnKey, PlaceRow, PlacesPalette,
    ROW_HEIGHT, RowHighlight, column_min_widths, draw_card_window_chrome, draw_card_window_outline,
    draw_column_headers, draw_column_separators, draw_row_glow,
    draw_text_field as draw_shared_text_field, file_row_rect, resolve_column_widths,
};
use tinshell_ui::glow::{self, HOVER_GLOW_BLUR, HOVER_GLOW_COLOUR};
use tinshell_ui::image::{fit_rect, paint_image};
use tinshell_ui::path_navigator::{
    self, BreadcrumbPopupLayout, BreadcrumbPopupState, BreadcrumbSegment, PathNavigatorLayout,
    PathNavigatorPalette, PathNavigatorState, draw_breadcrumb_popup, layout_breadcrumb_popup,
};
use tinshell_ui::popup_surface::{PopupFadePhase, frosted_popup_cache_key};
use tinshell_ui::preview_divider;
use tinshell_ui::scroll::draw_overlay_scrollbar;
use tinshell_ui::text::{TextAlign, style_text};
use tinshell_ui::tooltip;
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
pub const HEADER_HEIGHT: f64 = SHARED_HEADER_HEIGHT;
/// Status bar height.
pub const STATUS_HEIGHT: f64 = tinshell_ui::chrome::STATUS_HEIGHT;
/// Places rail width.
pub const PLACES_WIDTH: f64 = 150.0;
const COLUMN_TITLE_PAD_X: f64 = 6.0;
const META_CELL_EXTRA: f64 = 13.0;
/// Save-name entry width is double the earlier 168 px slot so longer names
/// stay visible next to the footer glyph actions.
const ENTRY_NATURAL_WIDTH: f64 = 336.0;
const PREVIEW_ACTION_FONT_SIZE: f64 = LIVE_INHERITED_FONT_SIZE;
const PREVIEW_SPACING: f64 = 6.0;
const PREVIEW_DETAILS_COLUMN_SPACING: f64 = 10.0;
const PREVIEW_DETAILS_ROW_SPACING: f64 = 2.0;
const PREVIEW_BUTTON_PAD_X: f64 = 10.0;
const PREVIEW_BUTTON_PAD_Y: f64 = 3.0;
const PREVIEW_BUTTON_MIN_HEIGHT: f64 = 34.0;
const FOOTER_ACTION_WIDTH: f64 = 28.0;
const FOOTER_ACTION_GAP: f64 = 2.0;
const FOOTER_ACTION_PAD: f64 = 4.0;
const FOOTER_GLYPH_SIZE: f64 = 14.0;
pub const GLYPH_CANCEL: &str = "\u{f00d}";
pub const GLYPH_ACCEPT: &str = "\u{f00c}";
pub const PLACE_ROW_STRIDE: f64 = tinshell_ui::file_browser::PLACE_ROW_STRIDE;
pub const PLACE_ROW_HEIGHT: f64 = tinshell_ui::file_browser::PLACE_ROW_HEIGHT;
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
    pub path_nav: PathNavigatorLayout,
    pub breadcrumb_popup: Option<BreadcrumbPopupLayout>,
    pub hidden_button: Rect,
    pub preview_toggle: Rect,
    pub reload_button: Rect,
    pub body: Rect,
    pub places: Rect,
    pub listing: Rect,
    pub preview: Option<Rect>,
    pub status: Rect,
    pub modal_popup: Option<ConfirmPopupLayout>,
    pub name_entry: Option<Rect>,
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
    let mins = column_min_widths(true, true);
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
    (mins.0, mins.1.max(size_cell), mins.2.max(modified_cell))
}

impl ChooserLayout {
    /// Compute layout for the current chooser state.
    pub fn compute(window: &ChooserWindow) -> Self {
        let (width, height) = window.surface_size();
        let surface = Rect::new(0.0, 0.0, width, height);
        let slots = shared_header_layout(width, 3, 3, 0.0);
        let header = slots.bar.rect;
        let header_content = slots.bar.content;
        let back_button = slots.leading[0];
        let forward_button = slots.leading[1];
        let up_button = slots.leading[2];
        let hidden_button = slots.trailing[0];
        let preview_toggle = slots.trailing[1];
        let reload_button = slots.trailing[2];
        let path_area = slots.middle;
        let style = UiStyle::builtin();
        let display = window.display_path.as_deref().unwrap_or(&window.path);
        let bases = path_navigator::breadcrumb_bases_for_path(&style, display);
        let path_nav = path_navigator::layout_path_navigator(path_area, window.path_scroll, &bases);
        let breadcrumb_popup = window.breadcrumb_popup.as_ref().and_then(|menu| {
            let arrow = path_nav.segments.get(menu.arrow_index)?.rect;
            Some(layout_breadcrumb_popup(menu, arrow, surface, &style))
        });
        let modal_popup = window
            .modal
            .as_ref()
            .map(|modal| modal_confirm_popup(modal).layout(surface));
        let status = tinshell_ui::chrome::status_bar_rect(width, height);
        let body = Rect::new(
            0.0,
            HEADER_HEIGHT,
            width,
            (status.y - HEADER_HEIGHT).max(0.0),
        );
        let rail_y = HEADER_HEIGHT + 1.0;
        let rail_height = (status.y - rail_y).max(0.0);
        let places = Rect::new(0.0, rail_y, PLACES_WIDTH, rail_height);
        let rows = window.visible_entries();
        let (name_min, size_width, modified_width) =
            meta_column_widths(&rows, window.settings.list_meta_size());
        let list_min = name_min + size_width + modified_width;
        let pane_area = Rect::new(
            PLACES_WIDTH,
            rail_y,
            (width - PLACES_WIDTH).max(0.0),
            rail_height,
        );
        let (listing, preview) = if window.preview_session.enabled {
            let split = preview_divider::layout_preview_divider(
                pane_area,
                window.preview_width(),
                list_min,
            );
            (split.list, Some(split.pane))
        } else {
            (
                Rect::new(
                    PLACES_WIDTH,
                    rail_y,
                    (width - PLACES_WIDTH - 8.0).max(0.0),
                    rail_height,
                ),
                None,
            )
        };
        let (resolved_name, resolved_size, resolved_modified) = resolve_column_widths(
            listing.width,
            (name_min, size_width, modified_width),
            column_min_widths(true, true),
            window.column_widths,
        );
        let columns = compute_columns(listing, (resolved_name, resolved_size, resolved_modified));
        let accept_button = Rect::new(
            width - FOOTER_ACTION_PAD - FOOTER_ACTION_WIDTH,
            status.y,
            FOOTER_ACTION_WIDTH,
            STATUS_HEIGHT,
        );
        let cancel_button = Rect::new(
            accept_button.x - FOOTER_ACTION_GAP - FOOTER_ACTION_WIDTH,
            status.y,
            FOOTER_ACTION_WIDTH,
            STATUS_HEIGHT,
        );
        let name_entry = window.is_save().then(|| {
            let available = (cancel_button.x - 8.0 - 8.0).max(80.0);
            let entry_width = ENTRY_NATURAL_WIDTH.min(available);
            Rect::new(
                cancel_button.x - 8.0 - entry_width,
                status.y + 1.0,
                entry_width,
                (STATUS_HEIGHT - 2.0).max(0.0),
            )
        });
        Self {
            surface,
            header,
            header_content,
            back_button,
            forward_button,
            up_button,
            path_area,
            path_nav,
            breadcrumb_popup,
            hidden_button,
            preview_toggle,
            reload_button,
            body,
            places,
            listing,
            preview,
            status,
            modal_popup,
            name_entry,
            cancel_button,
            accept_button,
            columns,
        }
    }

    /// Row rectangle for one visible row index.
    pub fn row_rect(&self, index: usize, scroll: f64) -> Rect {
        file_row_rect(self.listing, index, scroll)
    }
}

/// Largest preview width that still leaves the listing columns at their floor.
pub fn preview_max_width(window: &ChooserWindow) -> f64 {
    let (width, _) = window.surface_size();
    let rows = window.visible_entries();
    let (name_min, size_width, modified_width) =
        meta_column_widths(&rows, window.settings.list_meta_size());
    let list_min = name_min + size_width + modified_width;
    preview_divider::preview_max_width((width - PLACES_WIDTH).max(0.0), list_min)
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

const DEFAULT_FONT_SIZE: f64 = LIVE_INHERITED_FONT_SIZE;
#[cfg(test)]
const HEADER_FONT_SIZE: f64 = LIVE_INHERITED_FONT_SIZE * 0.9;
const PATH_FONT_SIZE: f64 = 13.0;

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

    draw_card_window_chrome(canvas, layout.surface, palette.card, false);
    canvas.fill_rect(
        Rect::new(0.0, HEADER_HEIGHT - 1.0, layout.surface.width, 1.0),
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
    let preview_glyph = if window.preview_session.enabled {
        GLYPH_EYE
    } else {
        GLYPH_EYE_OFF
    };
    draw_glyph_button(
        canvas,
        &ui_style,
        layout.preview_toggle,
        preview_glyph,
        hover.preview,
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
    draw_status(canvas, window, &layout, &mut ui_style, palette, hover);
    draw_chooser_tooltip(canvas, window, &layout, &ui_style);
    draw_chooser_breadcrumb_popup(canvas, window, &layout, &ui_style, palette);
    draw_chooser_modal(canvas, window, &layout, &ui_style, palette, hover);
    draw_card_window_outline(canvas, layout.surface, false);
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
    draw_header_button(
        canvas,
        &style.font_family,
        rect,
        glyph,
        palette.ink,
        palette.dim,
        palette.accent,
        HeaderButtonState {
            enabled: !disabled,
            hovered: hovered && !disabled,
            ..HeaderButtonState::default()
        },
    );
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
    rect
}

fn path_edit_text_style(window: &ChooserWindow) -> TextStyle {
    let palette = ChooserPalette::from_appearance(&window.settings.appearance);
    entry_text_style(PATH_FONT_SIZE, palette.ink)
}

/// Text style used by both the painted save-name entry and pointer hit math.
pub(crate) fn name_entry_text_style(window: &ChooserWindow) -> TextStyle {
    let palette = ChooserPalette::from_appearance(&window.settings.appearance);
    entry_text_style(DEFAULT_FONT_SIZE, palette.ink)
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
    if window.path_editing {
        let inner = path_edit_inner_rect(layout);
        let text_style = entry_text_style(PATH_FONT_SIZE, palette.ink);
        let _ = draw_shared_text_field(
            canvas,
            inner,
            &window.path_input,
            &text_style,
            None,
            window.focus == crate::window::Focus::Path,
            window.caret_pulse.opacity(window.now_ms),
            palette.accent,
            palette.selection,
        );
        return;
    }
    let _ = path_navigator::draw_path_navigator(
        canvas,
        style,
        &layout.path_nav,
        PathNavigatorPalette {
            ink: palette.ink,
            dim: palette.dim,
            accent: palette.accent,
        },
        PathNavigatorState {
            hovered: window.hover_segment,
            drop_target: None,
            drop_pulse: 1.0,
        },
    );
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
    let places: Vec<PlaceRow> = window
        .places
        .iter()
        .map(|place| PlaceRow {
            label: place.label.clone(),
            glyph: place.glyph.clone(),
        })
        .collect();
    let active = window.places.iter().position(|place| {
        let place_path = place.path.trim_end_matches('/');
        let current_path = window.path.trim_end_matches('/');
        place_path == current_path || (place_path == "/" && current_path.is_empty())
    });
    let _ = draw_places_rail_active(
        canvas,
        style,
        rail,
        &places,
        window.places_scroll,
        hover.place,
        active,
        PlacesPalette {
            ink: palette.ink,
            icon: palette.icon,
            hover: palette.hover,
            selection: palette.accent,
            hairline: palette.hairline,
            font_size: DEFAULT_FONT_SIZE,
        },
    );
}

fn fitted_row_layout(
    canvas: &Canvas,
    style: &UiStyle,
    size: f64,
    colour: Paint,
    text: &str,
    width: f64,
) -> (tinshell_ui::pango::Layout, tinshell_draw::LayoutMetrics) {
    let plain_style = style_text(style, size, colour, TextStyleWeight::Normal);
    let plain = canvas.pango_layout_logical(text, &plain_style);
    let plain_metrics = canvas.layout_metrics(&plain);
    if text.is_empty() || plain_metrics.logical_width <= width.max(0.0) {
        return (plain, plain_metrics);
    }
    let mut fitted = plain_style;
    fitted.wrap_width = Some(width.max(0.0));
    fitted.ellipsize = true;
    let layout = canvas.pango_layout_logical(text, &fitted);
    let metrics = canvas.layout_metrics(&layout);
    (layout, metrics)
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
        let headers = [
            ColumnHeaderCell {
                key: ColumnKey::Name,
                title: "name",
                cell: Rect::new(
                    columns.name_column.x,
                    columns.header.y,
                    columns.name_column.width,
                    COLUMN_HEADER_HEIGHT,
                ),
                first: true,
            },
            ColumnHeaderCell {
                key: ColumnKey::Size,
                title: "size",
                cell: Rect::new(
                    columns.size_column.x,
                    columns.header.y,
                    columns.size_column.width,
                    COLUMN_HEADER_HEIGHT,
                ),
                first: false,
            },
            ColumnHeaderCell {
                key: ColumnKey::Modified,
                title: "modified",
                cell: Rect::new(
                    columns.modified_column.x,
                    columns.header.y,
                    columns.modified_column.width,
                    COLUMN_HEADER_HEIGHT,
                ),
                first: false,
            },
        ];
        let sort_key = |key: SortKey| match key {
            SortKey::Name => ColumnKey::Name,
            SortKey::Size => ColumnKey::Size,
            SortKey::Modified => ColumnKey::Modified,
        };
        draw_column_headers(
            canvas,
            style,
            &headers,
            ColumnHeaderState {
                sorted: Some(sort_key(window.sort.key)),
                ascending: window.sort.ascending,
                hovered: None,
            },
            palette.muted,
            palette.ink,
        );
        draw_column_separators(
            canvas,
            columns.header,
            columns.name_column.height,
            &[columns.size_column.x, columns.modified_column.x],
        );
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
        let highlight = if selected {
            RowHighlight::Selected
        } else if hover.row == Some(index) {
            RowHighlight::Hovered
        } else {
            RowHighlight::None
        };
        let ink = if entry.hidden {
            palette.dim
        } else {
            palette.ink
        };
        let name_ink = highlight.name_colour(ink, palette.selection);
        let meta_ink = highlight.meta_colour(
            if entry.hidden {
                palette.dim
            } else {
                palette.text
            },
            palette.selection,
        );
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
        let (size_text, date_text) = listing_meta(entry);
        let column_name_width = columns.name_column.width;
        let size_rect = Rect::new(
            row.x + column_name_width + 6.0,
            row.y + 8.0,
            (columns.size_column.width - 12.0).max(0.0),
            30.0,
        );
        let modified_rect = Rect::new(
            row.x + column_name_width + columns.size_column.width + 7.0,
            row.y + 8.0,
            (columns.modified_column.width - 12.0).max(0.0),
            30.0,
        );
        if let Some(colour) = highlight.glow_colour(palette.selection) {
            let (name_layout, name_metrics) = fitted_row_layout(
                canvas,
                style,
                body_size,
                name_ink,
                &entry.display_name,
                name_rect.width,
            );
            let (size_layout, size_metrics) = fitted_row_layout(
                canvas,
                style,
                meta_size,
                meta_ink,
                &size_text,
                size_rect.width,
            );
            let (modified_layout, modified_metrics) = fitted_row_layout(
                canvas,
                style,
                meta_size,
                meta_ink,
                &date_text,
                modified_rect.width,
            );
            if colour.a >= 1.0 && highlight.glow_opacity(1.0) >= 1.0 {
                draw_row_glow(
                    canvas,
                    row,
                    name_rect,
                    &name_metrics,
                    (&name_layout, &name_metrics),
                    Some((size_rect, &size_layout, &size_metrics)),
                    Some((modified_rect, &modified_layout, &modified_metrics)),
                    colour,
                );
            } else {
                canvas.paint_group(colour.a * highlight.glow_opacity(1.0), |group| {
                    draw_row_glow(
                        group,
                        row,
                        name_rect,
                        &name_metrics,
                        (&name_layout, &name_metrics),
                        Some((size_rect, &size_layout, &size_metrics)),
                        Some((modified_rect, &modified_layout, &modified_metrics)),
                        colour,
                    );
                });
            }
        }
        let name_style = style_text(style, body_size, name_ink, TextStyleWeight::Normal);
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
        let meta_style = style_text(style, meta_size, meta_ink, TextStyleWeight::Normal);
        let size_cell = columns.column(SortKey::Size);
        let _ = cr.save();
        cr.rectangle(size_cell.x, row.y, size_cell.width.max(0.0), row.height);
        cr.clip();
        draw_text(canvas, size_rect, &size_text, &meta_style, TextAlign::Right);
        let _ = cr.restore();
        let modified_cell = columns.column(SortKey::Modified);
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
            TextAlign::Right,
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

fn draw_status(
    canvas: &Canvas,
    window: &ChooserWindow,
    layout: &ChooserLayout,
    style: &mut UiStyle,
    palette: ChooserPalette,
    hover: &ChooserHover,
) {
    let status_right = layout
        .name_entry
        .map(|rect| rect.x - 8.0)
        .unwrap_or(layout.cancel_button.x - 8.0)
        .min(layout.status.right());
    let status_rect = Rect::new(
        layout.status.x,
        layout.status.y,
        (status_right - layout.status.x).max(0.0),
        layout.status.height,
    );
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(
        status_rect.x,
        status_rect.y,
        status_rect.width,
        status_rect.height,
    );
    cr.clip();
    draw_status_fallback_line(
        canvas,
        &UiStyle::builtin().font_family,
        status_rect,
        &window.status_text(),
        palette.muted,
    );
    let _ = cr.restore();
    if let Some(rect) = layout.name_entry {
        draw_name_entry(canvas, window, rect, palette);
    }
    draw_footer_glyph_button(
        canvas,
        style,
        layout.cancel_button,
        GLYPH_CANCEL,
        palette.ink,
        hover.cancel,
        false,
        palette,
    );
    draw_footer_glyph_button(
        canvas,
        style,
        layout.accept_button,
        GLYPH_ACCEPT,
        palette.accent,
        hover.accept,
        true,
        palette,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_footer_glyph_button(
    canvas: &Canvas,
    style: &UiStyle,
    rect: Rect,
    glyph: &str,
    colour: Paint,
    hovered: bool,
    active: bool,
    palette: ChooserPalette,
) {
    let draw_colour = if active { palette.accent } else { colour };
    let text_style = style_text(style, FOOTER_GLYPH_SIZE, draw_colour, TextStyleWeight::Bold);
    let layout = canvas.pango_layout_logical(glyph, &text_style);
    let metrics = canvas.layout_metrics(&layout);
    let x = rect.x + ((rect.width - metrics.logical_width.ceil()) * 0.5).floor();
    let y = rect.y + ((rect.height - metrics.logical_height.ceil()) * 0.5).floor();
    let glow = if active || hovered {
        Some(if active {
            palette.accent
        } else {
            HOVER_GLOW_COLOUR
        })
    } else {
        None
    };
    if let Some(glow_colour) = glow {
        glow::draw_text_glow(
            canvas,
            &layout,
            x,
            y,
            &metrics,
            glow_colour,
            HOVER_GLOW_BLUR,
        );
    }
    canvas.draw_layout(x, y, &layout);
}

fn draw_name_entry(canvas: &Canvas, window: &ChooserWindow, rect: Rect, palette: ChooserPalette) {
    let inner = name_entry_inner_rect(rect);
    let text_style = name_entry_text_style(window);
    let _ = draw_shared_text_field(
        canvas,
        inner,
        &window.name_input,
        &text_style,
        Some("file name"),
        window.focus == crate::window::Focus::Name,
        window.caret_pulse.opacity(window.now_ms),
        palette.accent,
        palette.selection,
    );
}

pub(crate) const TOOLTIP_BACK: u64 = 1;
pub(crate) const TOOLTIP_FORWARD: u64 = 2;
pub(crate) const TOOLTIP_UP: u64 = 3;
pub(crate) const TOOLTIP_HIDDEN: u64 = 4;
pub(crate) const TOOLTIP_PREVIEW: u64 = 5;
pub(crate) const TOOLTIP_RELOAD: u64 = 6;
pub(crate) const TOOLTIP_CANCEL: u64 = 7;
pub(crate) const TOOLTIP_ACCEPT: u64 = 8;
const TOOLTIP_PLACE_BASE: u64 = 100;
const TOOLTIP_SEGMENT_BASE: u64 = 1000;

/// Tooltip target id for a place row.
pub fn tooltip_place_id(index: usize) -> u64 {
    TOOLTIP_PLACE_BASE + index as u64
}

/// Tooltip target id for one breadcrumb segment.
pub fn tooltip_segment_id(index: usize) -> u64 {
    TOOLTIP_SEGMENT_BASE + index as u64
}

fn tooltip_anchor(
    window: &ChooserWindow,
    layout: &ChooserLayout,
    target: u64,
) -> Option<(Rect, String)> {
    match target {
        TOOLTIP_BACK => Some((layout.back_button, "back".to_string())),
        TOOLTIP_FORWARD => Some((layout.forward_button, "forward".to_string())),
        TOOLTIP_UP => Some((layout.up_button, "up".to_string())),
        TOOLTIP_HIDDEN => Some((layout.hidden_button, "hidden files".to_string())),
        TOOLTIP_PREVIEW => Some((layout.preview_toggle, "preview".to_string())),
        TOOLTIP_RELOAD => Some((layout.reload_button, "reload".to_string())),
        TOOLTIP_CANCEL => Some((layout.cancel_button, "cancel".to_string())),
        TOOLTIP_ACCEPT => Some((layout.accept_button, window.accept_text())),
        id if (TOOLTIP_PLACE_BASE..TOOLTIP_SEGMENT_BASE).contains(&id) => {
            let index = (id - TOOLTIP_PLACE_BASE) as usize;
            let place = window.places.get(index)?;
            Some((
                tinshell_ui::file_browser::place_row_rect(
                    layout.places,
                    index,
                    window.places_scroll,
                ),
                place.label.clone(),
            ))
        }
        id if id >= TOOLTIP_SEGMENT_BASE => {
            let index = (id - TOOLTIP_SEGMENT_BASE) as usize;
            let segment: &BreadcrumbSegment = layout.path_nav.segments.get(index)?;
            let label = if segment.target.as_ref() == "/" {
                "root".to_string()
            } else {
                segment.label.to_string()
            };
            Some((segment.rect, label))
        }
        _ => None,
    }
}

fn breadcrumb_popup_cache_key(
    window: &ChooserWindow,
    layout: &ChooserLayout,
    popup_rect: Rect,
    scale_x: f64,
    scale_y: f64,
) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    window.path.hash(&mut hasher);
    window.display_path.hash(&mut hasher);
    window.hidden.hash(&mut hasher);
    window.entries.len().hash(&mut hasher);
    for entry in &window.entries {
        entry.name.hash(&mut hasher);
        entry.path.hash(&mut hasher);
        entry.hidden.hash(&mut hasher);
    }
    window.scroll_offset.to_bits().hash(&mut hasher);
    window.places_scroll.to_bits().hash(&mut hasher);
    window
        .breadcrumb_popup
        .as_ref()
        .map(|menu| menu.arrow_index)
        .hash(&mut hasher);
    frosted_popup_cache_key(
        popup_rect,
        layout.surface,
        scale_x,
        scale_y,
        hasher.finish(),
    )
}

fn draw_chooser_breadcrumb_popup(
    canvas: &Canvas,
    window: &ChooserWindow,
    layout: &ChooserLayout,
    ui_style: &UiStyle,
    palette: ChooserPalette,
) {
    let (scale_x, scale_y) = canvas
        .context()
        .user_to_device_distance(1.0, 1.0)
        .map(|(sx, sy)| (sx.abs(), sy.abs()))
        .unwrap_or((1.0, 1.0));
    if let (Some(menu), Some(menu_layout)) = (&window.breadcrumb_popup, &layout.breadcrumb_popup) {
        let opacity = window
            .breadcrumb_fade
            .as_ref()
            .map(|fade| fade.opacity(window.now_ms))
            .unwrap_or(1.0);
        let key = breadcrumb_popup_cache_key(window, layout, menu_layout.rect, scale_x, scale_y);
        let mut cache = window.menu_frost_cache.borrow_mut();
        let _ = draw_breadcrumb_popup(
            canvas,
            ui_style,
            palette.ink,
            palette.accent,
            menu,
            menu_layout,
            BreadcrumbPopupState {
                hover_row: window.hover_breadcrumb_row,
                drop_row: None,
                drop_pulse: 1.0,
            },
            palette.card,
            key,
            &mut cache,
            opacity,
        );
    }
    if let Some(closing) = &window.closing_breadcrumb_popup {
        let opacity = closing.fade.opacity(window.now_ms);
        if closing.fade.phase != PopupFadePhase::Closed {
            let key =
                breadcrumb_popup_cache_key(window, layout, closing.layout.rect, scale_x, scale_y);
            let mut cache = window.menu_frost_cache.borrow_mut();
            let _ = draw_breadcrumb_popup(
                canvas,
                ui_style,
                palette.ink,
                palette.accent,
                &closing.menu,
                &closing.layout,
                BreadcrumbPopupState::default(),
                palette.card,
                key,
                &mut cache,
                opacity,
            );
        }
    }
}

fn draw_chooser_tooltip(
    canvas: &Canvas,
    window: &ChooserWindow,
    layout: &ChooserLayout,
    style: &UiStyle,
) {
    let Some(target) = window.tooltip_state.visible() else {
        return;
    };
    let Some((anchor, text)) = tooltip_anchor(window, layout, target) else {
        return;
    };
    let palette = ChooserPalette::from_appearance(&window.settings.appearance);
    let _ = tooltip::draw_tooltip(
        canvas,
        &style.font_family,
        anchor,
        layout.surface,
        &text,
        palette.ink,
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
    let outer = Rect::new(pane.x - 1.0, pane.y, pane.width + 1.0, pane.height);
    preview_divider::draw_preview_divider_line(canvas, outer, pane.x - 2.0, palette.hairline);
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

/// Geometry of one alert or overwrite dialog, derived from the shared
/// confirmation popup layout.
#[derive(Debug, Clone, PartialEq)]
pub struct ModalGeometry {
    pub panel: Rect,
    pub message: Rect,
    pub detail: Option<Rect>,
    pub primary: Rect,
    pub secondary: Option<Rect>,
}

/// Build the shared house confirmation popup for one portal modal.
pub fn modal_confirm_popup(modal: &Modal) -> ConfirmPopup {
    ConfirmPopup::new(modal.message(), modal.detail().map(str::to_string))
}

/// Compute the shared content-sized alert/confirm panel geometry.
pub fn modal_geometry(layout: &ChooserLayout, modal: &Modal) -> ModalGeometry {
    let popup = modal_confirm_popup(modal).layout(layout.surface);
    ModalGeometry {
        panel: popup.panel,
        message: popup.title,
        detail: popup.body,
        primary: popup.confirm,
        secondary: Some(popup.cancel),
    }
}

fn modal_cache_key(
    modal: &Modal,
    layout: &ChooserLayout,
    popup_layout: &ConfirmPopupLayout,
    scale_x: f64,
    scale_y: f64,
) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    modal.message().hash(&mut hasher);
    modal.detail().hash(&mut hasher);
    frosted_popup_cache_key(
        popup_layout.panel,
        layout.surface,
        scale_x,
        scale_y,
        hasher.finish(),
    )
}

fn draw_chooser_modal(
    canvas: &Canvas,
    window: &ChooserWindow,
    layout: &ChooserLayout,
    _style: &UiStyle,
    _palette: ChooserPalette,
    hover: &ChooserHover,
) {
    let (scale_x, scale_y) = canvas
        .context()
        .user_to_device_distance(1.0, 1.0)
        .map(|(sx, sy)| (sx.abs(), sy.abs()))
        .unwrap_or((1.0, 1.0));
    if let (Some(modal), Some(popup_layout)) = (&window.modal, &layout.modal_popup) {
        let mut popup = modal_confirm_popup(modal);
        popup.set_hover(if hover.modal_primary {
            Some(ConfirmAction::Confirm)
        } else if hover.modal_secondary {
            Some(ConfirmAction::Cancel)
        } else {
            window.modal_hover
        });
        let opacity = window
            .modal_fade
            .as_ref()
            .map(|fade| fade.opacity(window.now_ms))
            .unwrap_or(1.0);
        let key = modal_cache_key(modal, layout, popup_layout, scale_x, scale_y);
        let mut cache = window.modal_frost_cache.borrow_mut();
        popup.paint_frosted(canvas, popup_layout, key, &mut cache, opacity);
    }
    if let Some(closing) = &window.closing_modal {
        let opacity = closing.fade.opacity(window.now_ms);
        if closing.fade.phase != PopupFadePhase::Closed {
            let popup = modal_confirm_popup(&closing.modal);
            let key = modal_cache_key(&closing.modal, layout, &closing.layout, scale_x, scale_y);
            let mut cache = window.modal_frost_cache.borrow_mut();
            popup.paint_frosted(canvas, &closing.layout, key, &mut cache, opacity);
        }
    }
}

/// Button rectangles for the active modal, matching the shared popup.
pub fn modal_button_boxes(layout: &ChooserLayout, modal: &Modal) -> (Rect, Option<Rect>) {
    let geometry = modal_geometry(layout, modal);
    (geometry.primary, geometry.secondary)
}

#[cfg(test)]
mod tests;
