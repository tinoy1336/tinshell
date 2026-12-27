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
mod tests {
    #![allow(clippy::field_reassign_with_default)]
    use super::*;
    use crate::chooser::{ChooserMode, ChooserOptions};
    use crate::config::PortalSettings;
    use crate::pointer::{ChooserHit, PortalPointerState, handle_pointer, hit_test};
    use crate::window::{ChooserWindow, Focus, Modal, PendingAccept};
    use tinshell_app::{InputSource, PointerKind, WindowEvent, WindowId};
    use tinshell_paths::{MapEnv, Paths};
    use tinshell_ui::HeadlessSurface;
    use tinshell_ui::file_browser::{place_row_rect, places_content_height, places_max_scroll};
    use tinshell_ui::path_navigator::breadcrumb_hit_boxes;
    use tinshell_ui::preview_divider::{PANED_HANDLE_STRIP, PREVIEW_MIN_WIDTH};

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
    fn geometry_keeps_body_between_header_and_thin_status_footer() {
        let (paths, dir, home) = fixture("geometry");
        let window = window_for(&paths, &home);
        let layout = ChooserLayout::compute(&window);
        assert_eq!(layout.surface, Rect::new(0.0, 0.0, 630.0, 420.0));
        assert_eq!(layout.header.height, 45.0);
        assert_eq!(layout.body.y, 45.0);
        assert_eq!(layout.body.bottom() + 26.0, 420.0);
        assert_eq!(layout.status.height, 26.0);
        assert_eq!(layout.places.width, 150.0);
        assert!(layout.back_button.x < layout.forward_button.x);
        assert!(layout.forward_button.x < layout.up_button.x);
        assert!(layout.hidden_button.x < layout.preview_toggle.x);
        assert!(layout.preview_toggle.x < layout.reload_button.x);
        assert!(layout.cancel_button.right() < layout.accept_button.x);
        assert_eq!(layout.cancel_button.y, layout.status.y);
        assert_eq!(layout.accept_button.y, layout.status.y);
        assert!(layout.preview.is_none());
        assert_eq!(layout.columns.name_column.width, 315.0);
        assert_eq!(layout.columns.size_column.width, 64.0);
        assert_eq!(layout.columns.modified_column.width, 93.0);
        assert_eq!(layout.columns.size_header.width, 52.0);
        assert_eq!(layout.columns.modified_header.width, 81.0);
        let row = layout.row_rect(0, 0.0);
        assert_eq!(row.y, layout.listing.y + COLUMN_HEADER_HEIGHT);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn wider_columns_expand_and_header_clicks_toggle_the_sort_arrow() {
        let (paths, dir, home) = fixture("wide");
        let mut window = window_for(&paths, &home);
        window.settings.window.default_width = 900.0;
        let layout = ChooserLayout::compute(&window);
        assert_eq!(layout.columns.size_column.width, 64.0);
        assert_eq!(layout.columns.modified_column.width, 93.0);
        assert_eq!(
            layout.columns.name_column.width,
            900.0 - 8.0 - 150.0 - 64.0 - 93.0
        );
        assert_eq!(
            layout.columns.size_column.x,
            layout.listing.x + layout.columns.name_column.width
        );
        assert_eq!(
            layout.columns.modified_column.x,
            layout.columns.size_column.x + 64.0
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
        assert_eq!(pane, Rect::new(380.0, 46.0, 250.0, 348.0));
        assert_eq!(layout.listing.width, 220.0);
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
        // Glyph-only accept action paints the selection-colour checkmark on
        // the thin footer strip with no rectangular fill.
        let accept = layout.accept_button;
        let (_, _, _, corner_alpha) =
            pixel(&image, (accept.x + 1.0) as usize, (accept.y + 1.0) as usize);
        assert_eq!(corner_alpha, 128, "accept action stays glyph-only");
        let mut accent_pixels = 0usize;
        for y in accept.y as usize..accept.bottom() as usize {
            for x in accept.x as usize..accept.right() as usize {
                let (r, g, b, _) = pixel(&image, x, y);
                if b > r.saturating_add(30) && b > g.saturating_add(10) {
                    accent_pixels += 1;
                }
            }
        }
        assert!(accent_pixels > 0, "accept checkmark uses the accent ink");
        // Select a row and check the shared Files-style blue text glow
        // replaces the old rectangular selection fill and accent edge.
        let index = window
            .visible_entries()
            .iter()
            .position(|entry| entry.name == "photo.png")
            .unwrap();
        window.select_row(index, false, false);
        let selected = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        let row = layout.row_rect(index, 0.0);
        assert_eq!(row.x, layout.listing.x + 2.0);
        assert_eq!(row.right(), layout.listing.right() - 2.0);
        let (_, _, _, edge_alpha) = pixel(
            &selected,
            (row.x + 1.0) as usize,
            (row.y + row.height / 2.0) as usize,
        );
        assert_eq!(edge_alpha, 128, "no rectangular selection fill");
        let mut changed = 0usize;
        let mut blue = 0usize;
        for y in row.y as usize..row.bottom() as usize {
            for x in row.x as usize..row.right() as usize {
                if pixel(&image, x, y) != pixel(&selected, x, y) {
                    changed += 1;
                }
                let (r, g, b, _) = pixel(&selected, x, y);
                if b > r.saturating_add(30) && b > g.saturating_add(10) {
                    blue += 1;
                }
            }
        }
        assert!(changed > 0, "selected row paints blue text glow");
        assert!(blue > 0, "selected row uses Files selection blue ink");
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
        let scrolled = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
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
        assert_eq!(layout.path_area, Rect::new(108.0, 6.0, 414.0, 34.0));
        assert!(layout.path_area.right() < layout.hidden_button.x);
        let base = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        window.begin_path_edit();
        assert_eq!(
            window.path_input.selection(),
            Some((0, window.path_input.char_count()))
        );
        let selected = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        let mut path_changed = false;
        for y in (layout.path_area.y as usize)..(layout.path_area.bottom() as usize) {
            for x in (layout.path_area.x as usize)..(layout.path_area.right() as usize) {
                if pixel(&base, x, y) != pixel(&selected, x, y) {
                    path_changed = true;
                    break;
                }
            }
        }
        assert!(path_changed, "path editor replaces the breadcrumb strip");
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
        assert!(layout.name_entry.is_none());
        assert!(layout.preview.is_none());
        assert_eq!(filtered.visible_entries().len(), 3);
        filtered.set_filter(1);
        assert_eq!(filtered.visible_entries().len(), 2);
        let _ = render_pixels(&filtered, &ChooserHover::default(), 630.0, 420.0);

        // Preview pane displaces the listing.
        window.toggle_preview();
        let layout = ChooserLayout::compute(&window);
        let pane = layout.preview.unwrap();
        assert_eq!(pane.width, 250.0);
        assert!(layout.listing.width < 630.0 - 150.0);
        let _ = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);

        // Save dialog name entry and overwrite modal.
        std::fs::write(home.join("exists.txt"), b"old").unwrap();
        let mut save_options = crate::chooser::ChooserOptions::default();
        save_options.current_folder = Some(home.to_string_lossy().into_owned());
        save_options.current_name = Some("exists.txt".to_string());
        let mut save = ChooserWindow::new(
            ChooserMode::SaveFile,
            save_options,
            PortalSettings::defaults(),
            &paths,
        );
        let layout = ChooserLayout::compute(&save);
        assert!(layout.name_entry.is_some());
        assert!(save.try_accept());
        assert!(save.modal.is_some());
        save.advance_flicks(140);
        let modal = render_pixels(&save, &ChooserHover::default(), 630.0, 420.0);
        let (_, _, _, corner_alpha) = pixel(&modal, 10, 10);
        assert_eq!(corner_alpha, 128, "no dark modal scrim; shared popup only");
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
        let bookmarks = paths.config_home.join("gtk-3.0/bookmarks");
        std::fs::create_dir_all(bookmarks.parent().unwrap()).unwrap();
        let mut bookmark_body = String::new();
        for index in 0..8 {
            let dir = home.join(format!("Bookmark{index}"));
            std::fs::create_dir_all(&dir).unwrap();
            bookmark_body.push_str(&format!(
                "file://{} Bookmark{index}\n",
                dir.to_string_lossy()
            ));
        }
        std::fs::write(&bookmarks, bookmark_body).unwrap();
        let mut window = window_for(&paths, &home);
        window.settings.window.default_height = 360.0;
        assert!(
            window.places.len() >= 12,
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
            pixel(&top, 50, (layout.status.y + 8.0) as usize),
            pixel(&blank, 50, (layout.status.y + 8.0) as usize),
            "rail rows never paint over the status line"
        );
        assert!(
            !matches!(
                hit_test(&window, false, 50.0, layout.status.y + 12.0),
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
            kind: PointerKind::Axis {
                dx: 0.0,
                dy: max_scroll * 2.0,
            },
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
        let row = place_row_rect(layout.places, last, window.places_scroll);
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
        let confirm = Modal::ConfirmOverwrite {
            target: format!("/tmp/{long_name}"),
            detail: "do you want to replace it".to_string(),
            pending: PendingAccept::Save,
        };
        let long_detail = Modal::ConfirmOverwrite {
            target: format!("/tmp/{long_name}"),
            detail: "3 of the 4 files already exist because another application wrote them in this folder. Replace them?".to_string(),
            pending: PendingAccept::SaveMany,
        };
        let confirm_geo = modal_geometry(&layout, &confirm);
        let long_geo = modal_geometry(&layout, &long_detail);
        assert!(confirm_geo.secondary.is_some(), "house glyph cancel action");
        let detail = confirm_geo
            .detail
            .expect("overwrite detail line is laid out");
        assert!(detail.y > confirm_geo.message.bottom());
        assert_eq!(
            (confirm_geo.primary.width, confirm_geo.primary.height),
            (24.0, 24.0),
            "shared glyph action boxes keep the house size"
        );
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
        let boxes = breadcrumb_hit_boxes(&layout.path_nav);
        assert!(!boxes.is_empty());
        for (rect, _) in &boxes {
            assert!(rect.x >= layout.path_area.x - 0.01);
            assert!(rect.right() <= layout.path_area.right() + 0.01);
        }
        let (last, last_index) = boxes.last().unwrap();
        assert_eq!(
            layout.path_nav.segments[*last_index].target.as_ref(),
            deep_text.as_str()
        );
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
        let mut plain = UiStyle::builtin();
        plain.font_family = FONT_FAMILY.to_string();
        let style = style_text(
            &plain,
            DEFAULT_FONT_SIZE,
            Paint::new(1.0, 1.0, 1.0, 1.0),
            TextStyleWeight::Bold,
        );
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
        assert_eq!(layout.body.y, 45.0);
        assert_eq!(layout.body.height, 349.0);
        assert_eq!(layout.status.height, 26.0);
        assert_eq!(layout.places.height, 348.0);
        assert_eq!(places_content_height(10), 280.0);
        assert_eq!(places_max_scroll(10, layout.places.height), 0.0);
        let last_place = place_row_rect(layout.places, 9, 0.0);
        assert!(last_place.bottom() <= layout.places.bottom());
        assert_eq!(PLACE_ROW_STRIDE, 28.0);
        assert_eq!(PLACE_ROW_HEIGHT, 26.0);
        assert_eq!(layout.columns.header.height, COLUMN_HEADER_HEIGHT);
        assert_eq!(
            layout.row_rect(0, 0.0).y,
            layout.listing.y + COLUMN_HEADER_HEIGHT
        );
        assert_eq!(
            (layout.accept_button.width, layout.accept_button.height),
            (28.0, 26.0)
        );
        assert_eq!(
            (layout.cancel_button.width, layout.cancel_button.height),
            (28.0, 26.0)
        );
        assert_eq!(layout.preview_toggle.x, 558.0);
        assert_eq!(
            (layout.preview_toggle.width, layout.preview_toggle.height),
            (32.0, 34.0)
        );
        assert_eq!(layout.accept_button.x, 598.0);
        assert_eq!(layout.cancel_button.x, 568.0);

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
        assert_eq!(entry, Rect::new(224.0, 395.0, 336.0, 24.0));
        assert_eq!(save_layout.preview_toggle.x, 558.0);
        assert_eq!(save_layout.cancel_button.x, 568.0);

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
        assert_eq!(entry, Rect::new(224.0, 395.0, 336.0, 24.0));
        assert_eq!(named.name_input.selection(), Some((0, 23)));
        let selected = render_pixels(&named, &ChooserHover::default(), 630.0, 420.0);
        let mut selected_max = 0u8;
        for x in 400..550 {
            for y in 398..414 {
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
        for x in 400..550 {
            for y in 398..414 {
                plain_max = plain_max.max(pixel(&plain, x, y).0);
            }
        }
        assert!(plain_max >= 225);
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    fn thin_footer_replaces_bottom_action_bar_and_places_glyph_actions_at_right() {
        let (paths, _dir, home) = fixture("thin-footer");
        let window = window_for(&paths, &home);
        let layout = ChooserLayout::compute(&window);
        assert_eq!(layout.header.height, 45.0);
        assert_eq!(layout.status.height, 26.0);
        assert_eq!(layout.status.bottom(), 420.0);
        assert_eq!(layout.cancel_button.y, layout.status.y);
        assert_eq!(layout.accept_button.y, layout.status.y);
        assert_eq!(layout.accept_button.right(), 630.0 - 4.0);
        assert_eq!(layout.cancel_button.right(), layout.accept_button.x - 2.0);
        assert!(layout.preview_toggle.y < layout.header.bottom());
        assert!(layout.preview_toggle.x > layout.hidden_button.x);
        assert!(layout.preview_toggle.right() < layout.reload_button.x);
        let image = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        let accept = layout.accept_button;
        let (_, _, _, alpha) = pixel(&image, (accept.x + 1.0) as usize, (accept.y + 1.0) as usize);
        assert_eq!(alpha, 128, "footer actions are glyph-only with no fill");
        let mut accent = 0usize;
        for y in accept.y as usize..accept.bottom() as usize {
            for x in accept.x as usize..accept.right() as usize {
                let (r, g, b, _) = pixel(&image, x, y);
                if b > r.saturating_add(30) && b > g.saturating_add(10) {
                    accent += 1;
                }
            }
        }
        assert!(accent > 0, "accept checkmark uses accent ink");
        let hovered = render_pixels(
            &window,
            &ChooserHover {
                accept: true,
                cancel: true,
                preview: true,
                ..ChooserHover::default()
            },
            630.0,
            420.0,
        );
        assert_ne!(image.1, hovered.1);
    }

    #[test]
    fn portal_navigator_scrolls_clicks_edits_and_glows_like_files() {
        let (paths, dir, home) = fixture("nav-shared");
        let deep = home.join("alpha/bravo/charlie/delta/echo/foxtrot/golf");
        std::fs::create_dir_all(&deep).unwrap();
        let mut options = ChooserOptions::default();
        options.current_folder = Some(deep.to_string_lossy().into_owned());
        let mut window = ChooserWindow::new(
            ChooserMode::OpenFile,
            options,
            PortalSettings::defaults(),
            &paths,
        );
        let layout = ChooserLayout::compute(&window);
        assert!(layout.path_nav.path_scroll.max_offset > 0.0);
        assert_eq!(
            layout.path_nav.path_scroll.offset,
            layout.path_nav.path_scroll.max_offset
        );
        assert!(layout.path_nav.path_scroll.left_indicator.is_some());
        let last = layout.path_nav.segments.last().unwrap();
        assert!((last.rect.right() - layout.path_area.right()).abs() < 0.01);
        let boxes = breadcrumb_hit_boxes(&layout.path_nav);
        assert!(!boxes.is_empty());
        let (rect, index) = boxes
            .iter()
            .find(|(_, index)| !layout.path_nav.segments[*index].target.is_empty())
            .copied()
            .unwrap();
        let target = layout.path_nav.segments[index].target.to_string();
        let mut pointer = PortalPointerState::default();
        let motion = WindowEvent::Pointer {
            window: WindowId(0),
            kind: PointerKind::Motion,
            source: InputSource::Pointer,
            x: rect.x + 4.0,
            y: rect.y + rect.height / 2.0,
            modifiers: Default::default(),
            serial: None,
        };
        assert!(handle_pointer(&mut window, &mut pointer, &motion));
        assert!(window.hover_segment.is_some());
        let hovered = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        window.hover_segment = None;
        let plain = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        assert_ne!(hovered.1, plain.1, "hovered breadcrumb paints glow");
        let press = WindowEvent::Pointer {
            window: WindowId(0),
            kind: PointerKind::Press(0x110),
            source: InputSource::Pointer,
            x: rect.x + 4.0,
            y: rect.y + rect.height / 2.0,
            modifiers: Default::default(),
            serial: None,
        };
        assert!(handle_pointer(&mut window, &mut pointer, &press));
        assert_eq!(window.path, target);
        window.navigate("/", true);
        let layout = ChooserLayout::compute(&window);
        let tail = tinshell_ui::path_navigator::breadcrumb_tail_rect(&layout.path_nav)
            .expect("short path leaves tail space");
        let tail_press = WindowEvent::Pointer {
            window: WindowId(0),
            kind: PointerKind::Press(0x110),
            source: InputSource::Pointer,
            x: tail.x + 4.0,
            y: tail.y + tail.height / 2.0,
            modifiers: Default::default(),
            serial: None,
        };
        assert!(handle_pointer(&mut window, &mut pointer, &tail_press));
        assert!(window.path_editing, "tail click opens the path editor");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn places_rail_active_entry_is_blue_and_hover_glows_without_fill() {
        let (paths, dir, home) = fixture("places-glow");
        std::fs::create_dir_all(home.join("Downloads")).unwrap();
        let mut window = window_for(&paths, &home);
        let documents = home.join("Documents");
        window.show_dir(&documents.to_string_lossy());
        let layout = ChooserLayout::compute(&window);
        let active_index = window
            .places
            .iter()
            .position(|place| place.path == documents.to_string_lossy())
            .expect("documents place");
        let hover_index = window
            .places
            .iter()
            .position(|place| place.label == "downloads")
            .expect("downloads place");
        let active_row = place_row_rect(layout.places, active_index, 0.0);
        let hover_row = place_row_rect(layout.places, hover_index, 0.0);
        let base = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        let hovered = render_pixels(
            &window,
            &ChooserHover {
                place: Some(hover_index),
                ..ChooserHover::default()
            },
            630.0,
            420.0,
        );
        let mut active_blue = 0usize;
        for y in active_row.y as usize..active_row.bottom() as usize {
            for x in active_row.x as usize..active_row.right() as usize {
                let (r, g, b, _) = pixel(&base, x, y);
                if b > r.saturating_add(30) && b > g.saturating_add(10) {
                    active_blue += 1;
                }
            }
        }
        assert!(
            active_blue > 0,
            "current place uses selection blue ink/glow"
        );
        let (_, _, _, base_corner) = pixel(
            &base,
            (active_row.x + 2.0) as usize,
            (active_row.y + 2.0) as usize,
        );
        assert!(
            (128..=130).contains(&base_corner),
            "active place paints no rectangular fill: {base_corner}"
        );
        let (_, _, _, hover_corner) = pixel(
            &hovered,
            (hover_row.x + 2.0) as usize,
            (hover_row.y + 2.0) as usize,
        );
        let (_, _, _, plain_hover_corner) = pixel(
            &base,
            (hover_row.x + 2.0) as usize,
            (hover_row.y + 2.0) as usize,
        );
        assert_eq!(hover_corner, plain_hover_corner, "hover paints no fill");
        let mut changed = 0usize;
        for y in hover_row.y as usize..hover_row.bottom() as usize {
            for x in hover_row.x as usize..hover_row.right() as usize {
                if pixel(&base, x, y) != pixel(&hovered, x, y) {
                    changed += 1;
                }
            }
        }
        assert!(changed > 0, "hovered place paints white glow");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn tooltips_render_lowercase_from_shared_delay_state() {
        let (paths, dir, home) = fixture("tooltips");
        let mut window = window_for(&paths, &home);
        let base = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        window.tooltip_state.hover(Some(TOOLTIP_BACK), 0);
        assert_eq!(window.tooltip_state.visible(), None);
        window.tooltip_state.tick(350);
        assert_eq!(window.tooltip_state.visible(), Some(TOOLTIP_BACK));
        let control_tip = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        assert_ne!(base.1, control_tip.1);
        window.tooltip_state.clear();
        window.tooltip_state.hover(Some(tooltip_place_id(0)), 0);
        window.tooltip_state.tick(350);
        let place_tip = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        assert_ne!(base.1, place_tip.1);
        window.tooltip_state.clear();
        window.tooltip_state.hover(Some(TOOLTIP_ACCEPT), 0);
        window.tooltip_state.tick(350);
        let accept_tip = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        assert_ne!(base.1, accept_tip.1);
        assert_eq!(
            tinshell_ui::tooltip::tooltip_label(&window.accept_text()),
            window.accept_text().to_lowercase()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn shared_divider_width_folds_and_reopens_while_held() {
        let (paths, dir, home) = fixture("divider-fold");
        let mut window = window_for(&paths, &home);
        window.preview_session.enabled = true;
        let layout = ChooserLayout::compute(&window);
        let pane = layout.preview.expect("preview pane");
        let divider_x = pane.x - 2.0;
        let y = pane.y + pane.height / 2.0;
        let start_width = window.preview_width().min(preview_max_width(&window));
        let mut pointer = PortalPointerState::default();
        let event = |kind| WindowEvent::Pointer {
            window: WindowId(0),
            kind,
            source: InputSource::Pointer,
            x: divider_x,
            y,
            modifiers: Default::default(),
            serial: None,
        };
        assert!(handle_pointer(
            &mut window,
            &mut pointer,
            &event(PointerKind::Press(0x110))
        ));
        let fold_x = divider_x + start_width - 40.0;
        let fold = WindowEvent::Pointer {
            window: WindowId(0),
            kind: PointerKind::Motion,
            source: InputSource::Pointer,
            x: fold_x,
            y,
            modifiers: Default::default(),
            serial: None,
        };
        assert!(handle_pointer(&mut window, &mut pointer, &fold));
        assert!(
            !window.preview_session.enabled,
            "dragging back folds pane shut"
        );
        let reopen_x = divider_x + start_width - (PREVIEW_MIN_WIDTH + 40.0);
        let reopen = WindowEvent::Pointer {
            window: WindowId(0),
            kind: PointerKind::Motion,
            source: InputSource::Pointer,
            x: reopen_x,
            y,
            modifiers: Default::default(),
            serial: None,
        };
        assert!(handle_pointer(&mut window, &mut pointer, &reopen));
        assert!(
            window.preview_session.enabled,
            "dragging back across the threshold reopens the pane"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
    fn popup_arrow_index(window: &ChooserWindow, target: &str) -> (usize, Rect) {
        let layout = ChooserLayout::compute(window);
        layout
            .path_nav
            .segments
            .iter()
            .enumerate()
            .find_map(|(index, segment)| {
                (segment.target.is_empty()
                    && layout
                        .path_nav
                        .segments
                        .get(index + 1)
                        .is_some_and(|next| next.target.as_ref() == target))
                .then_some((index, segment.rect))
            })
            .expect("separator arrow before target")
    }

    fn pointer_press(x: f64, y: f64) -> WindowEvent {
        WindowEvent::Pointer {
            window: WindowId(0),
            kind: PointerKind::Press(0x110),
            source: InputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        }
    }

    fn pointer_motion(x: f64, y: f64) -> WindowEvent {
        WindowEvent::Pointer {
            window: WindowId(0),
            kind: PointerKind::Motion,
            source: InputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        }
    }

    fn popup_fixture(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!("ts-pp-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let work = root.join("work");
        std::fs::create_dir_all(&work).unwrap();
        for sibling in ["alpha", "beta", "zeta"] {
            std::fs::create_dir_all(root.join(sibling)).unwrap();
        }
        (root, work)
    }

    #[test]
    fn portal_breadcrumb_separator_hover_glows_white_without_rectangular_fill() {
        let (paths, dir, _home) = fixture("separator-hover");
        let (root, work) = popup_fixture("separator-hover");
        let work_text = work.to_string_lossy().into_owned();
        let mut options = ChooserOptions::default();
        options.current_folder = Some(work_text.clone());
        let mut window = ChooserWindow::new(
            ChooserMode::OpenFile,
            options,
            PortalSettings::defaults(),
            &paths,
        );
        window.settings.window.default_width = 1200.0;
        let (arrow_index, arrow_rect) = popup_arrow_index(&window, &work_text);
        let layout = ChooserLayout::compute(&window);
        let center_x = arrow_rect.x + arrow_rect.width / 2.0;
        let center_y = arrow_rect.y + arrow_rect.height / 2.0;
        assert_eq!(
            hit_test(&window, false, center_x, center_y),
            ChooserHit::CrumbArrow(arrow_index)
        );
        let base = render_pixels(&window, &ChooserHover::default(), 1200.0, 440.0);
        let mut pointer = PortalPointerState::default();
        assert!(handle_pointer(
            &mut window,
            &mut pointer,
            &pointer_motion(center_x, center_y)
        ));
        assert_eq!(window.hover_segment, Some(arrow_index));
        let hovered = render_pixels(&window, &ChooserHover::default(), 1200.0, 440.0);
        let area = layout.path_area;
        let mut sums = (0i64, 0i64, 0i64);
        for y in area.y as usize..area.bottom() as usize {
            for x in area.x as usize..area.right() as usize {
                let before = pixel(&base, x, y);
                let after = pixel(&hovered, x, y);
                sums.0 += (i64::from(after.0) - i64::from(before.0)).max(0);
                sums.1 += (i64::from(after.1) - i64::from(before.1)).max(0);
                sums.2 += (i64::from(after.2) - i64::from(before.2)).max(0);
            }
        }
        let total = sums.0 + sums.1 + sums.2;
        assert!(total > 0, "separator hover paints glow");
        let max = sums.0.max(sums.1).max(sums.2);
        let min = sums.0.min(sums.1).min(sums.2);
        assert!(max - min <= max / 4, "separator glow is neutral white");
        let corner = ((arrow_rect.x + 1.0) as usize, (arrow_rect.y + 1.0) as usize);
        assert_eq!(
            pixel(&hovered, corner.0, corner.1),
            pixel(&base, corner.0, corner.1),
            "separator hover paints no rectangular fill"
        );
        assert!(handle_pointer(
            &mut window,
            &mut pointer,
            &pointer_motion(2.0, 400.0)
        ));
        assert_eq!(window.hover_segment, None);
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn portal_breadcrumb_arrow_opens_sibling_popup_glows_and_selects() {
        let (paths, dir, _home) = fixture("popup-select");
        let (root, work) = popup_fixture("select");
        let work_text = work.to_string_lossy().into_owned();
        let mut options = ChooserOptions::default();
        options.current_folder = Some(work_text.clone());
        let mut window = ChooserWindow::new(
            ChooserMode::OpenFile,
            options,
            PortalSettings::defaults(),
            &paths,
        );
        window.settings.window.default_width = 1200.0;
        let base = render_pixels(&window, &ChooserHover::default(), 1200.0, 440.0);
        let (arrow_index, arrow_rect) = popup_arrow_index(&window, &work_text);
        let mut pointer = PortalPointerState::default();
        assert!(handle_pointer(
            &mut window,
            &mut pointer,
            &pointer_press(arrow_rect.x + 4.0, arrow_rect.y + arrow_rect.height / 2.0)
        ));
        let menu = window.breadcrumb_popup.as_ref().expect("popup opened");
        assert_eq!(menu.arrow_index, arrow_index);
        assert_eq!(menu.parent, root.to_string_lossy());
        let labels: Vec<&str> = menu
            .entries
            .iter()
            .map(|entry| entry.label.as_str())
            .collect();
        assert_eq!(labels, vec!["alpha", "beta", "work", "zeta"]);
        assert!(
            menu.entries
                .iter()
                .any(|entry| entry.label == "work" && entry.current)
        );
        assert!(window.breadcrumb_fade.is_some());
        window.advance_flicks(140);
        let full = render_pixels(&window, &ChooserHover::default(), 1200.0, 440.0);
        assert_ne!(base.1, full.1, "open popup paints over the chooser");

        let layout = ChooserLayout::compute(&window);
        let popup = layout.breadcrumb_popup.as_ref().expect("popup layout");
        let alpha_row = popup
            .rows
            .iter()
            .find(|row| {
                window.breadcrumb_popup.as_ref().unwrap().entries[row.index].label == "alpha"
            })
            .copied()
            .expect("alpha row visible");
        assert!(handle_pointer(
            &mut window,
            &mut pointer,
            &pointer_motion(alpha_row.rect.x + 4.0, alpha_row.rect.y + 8.0)
        ));
        assert_eq!(window.hover_breadcrumb_row, Some(alpha_row.index));
        let hovered = render_pixels(&window, &ChooserHover::default(), 1200.0, 440.0);
        assert_ne!(full.1, hovered.1, "hover glow repaints the row");

        assert!(handle_pointer(
            &mut window,
            &mut pointer,
            &pointer_press(alpha_row.rect.x + 4.0, alpha_row.rect.y + 8.0)
        ));
        assert!(window.breadcrumb_popup.is_none());
        assert_eq!(window.path, root.join("alpha").to_string_lossy());
        assert!(window.closing_breadcrumb_popup.is_some());
        window.advance_flicks(280);
        assert!(window.closing_breadcrumb_popup.is_none());
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn portal_breadcrumb_popup_closes_on_escape_outside_and_navigation() {
        let (paths, dir, _home) = fixture("popup-close");
        let (root, work) = popup_fixture("close");
        let work_text = work.to_string_lossy().into_owned();
        let mut options = ChooserOptions::default();
        options.current_folder = Some(work_text.clone());
        let mut window = ChooserWindow::new(
            ChooserMode::OpenFile,
            options,
            PortalSettings::defaults(),
            &paths,
        );
        window.settings.window.default_width = 1200.0;
        let (_arrow_index, arrow_rect) = popup_arrow_index(&window, &work_text);
        let mut pointer = PortalPointerState::default();
        let open = |window: &mut ChooserWindow, pointer: &mut PortalPointerState| {
            assert!(handle_pointer(
                window,
                pointer,
                &pointer_press(arrow_rect.x + 4.0, arrow_rect.y + arrow_rect.height / 2.0)
            ));
            assert!(window.breadcrumb_popup.is_some());
            window.advance_flicks(140);
        };

        open(&mut window, &mut pointer);
        assert!(matches!(
            window.handle_key(tinshell_ui::Key::Escape, tinshell_ui::Modifiers::default()),
            crate::window::KeyOutcome::Handled
        ));
        assert!(window.breadcrumb_popup.is_none());
        assert!(window.closing_breadcrumb_popup.is_some());

        window.advance_flicks(140);
        open(&mut window, &mut pointer);
        let layout = ChooserLayout::compute(&window);
        let outside_x = layout.listing.x + 20.0;
        let outside_y = layout.listing.y + 80.0;
        assert!(handle_pointer(
            &mut window,
            &mut pointer,
            &pointer_press(outside_x, outside_y)
        ));
        assert!(window.breadcrumb_popup.is_none());

        open(&mut window, &mut pointer);
        window.navigate(&root.to_string_lossy(), true);
        assert!(window.breadcrumb_popup.is_none());

        window.navigate(&work_text, true);
        let (_arrow_index2, arrow_rect2) = popup_arrow_index(&window, &work_text);
        assert!(handle_pointer(
            &mut window,
            &mut pointer,
            &pointer_press(
                arrow_rect2.x + 4.0,
                arrow_rect2.y + arrow_rect2.height / 2.0
            )
        ));
        window.advance_flicks(140);
        assert!(window.breadcrumb_popup.is_some());
        assert_eq!(
            window.handle_key(tinshell_ui::Key::Down, tinshell_ui::Modifiers::default()),
            crate::window::KeyOutcome::Handled
        );
        let hovered = window.hover_breadcrumb_row.expect("Down hovers a row");
        let target = window
            .breadcrumb_popup
            .as_ref()
            .unwrap()
            .entries
            .get(hovered)
            .map(|entry| entry.path.clone())
            .unwrap();
        assert_eq!(
            window.handle_key(tinshell_ui::Key::Enter, tinshell_ui::Modifiers::default()),
            crate::window::KeyOutcome::Handled
        );
        assert!(window.breadcrumb_popup.is_none());
        assert_eq!(window.path, target);
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn portal_breadcrumb_popup_wheel_routes_to_shared_vertical_and_horizontal_scroll() {
        let (paths, dir, _home) = fixture("popup-wheel");
        let (root, work) = popup_fixture("wheel");
        for index in 0..20 {
            std::fs::create_dir_all(root.join(format!("dir-{index:02}"))).unwrap();
        }
        std::fs::create_dir_all(root.join(
            "a-very-long-sibling-directory-name-that-overflows-the-breadcrumb-popup-width-0123456789abcdefghijklmnopqrstuvwxyz",
        ))
        .unwrap();
        let work_text = work.to_string_lossy().into_owned();
        let mut options = ChooserOptions::default();
        options.current_folder = Some(work_text.clone());
        let mut window = ChooserWindow::new(
            ChooserMode::OpenFile,
            options,
            PortalSettings::defaults(),
            &paths,
        );
        window.settings.window.default_width = 1200.0;
        let (_, arrow_rect) = popup_arrow_index(&window, &work_text);
        let mut pointer = PortalPointerState::default();
        assert!(handle_pointer(
            &mut window,
            &mut pointer,
            &pointer_press(arrow_rect.x + 4.0, arrow_rect.y + arrow_rect.height / 2.0)
        ));
        window.advance_flicks(140);
        let layout = ChooserLayout::compute(&window);
        let popup = layout.breadcrumb_popup.as_ref().unwrap();
        assert!(popup.max_scroll > 0.0);
        assert!(popup.max_horizontal_scroll > 0.0);
        let x = popup.rect.x + 20.0;
        let y = popup.rect.y + 20.0;
        let axis = |dx: f64, dy: f64| WindowEvent::Pointer {
            window: WindowId(0),
            kind: PointerKind::Axis { dx, dy },
            source: InputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        };
        let initial_scroll = window.breadcrumb_popup.as_ref().unwrap().scroll_offset;
        assert!(initial_scroll > 0.0, "current row revealed on open");
        assert!(handle_pointer(&mut window, &mut pointer, &axis(10.0, 0.0)));
        let menu = window.breadcrumb_popup.as_ref().unwrap();
        assert!(menu.horizontal_scroll_offset > 0.0);
        assert_eq!(menu.scroll_offset, initial_scroll);
        assert!(handle_pointer(&mut window, &mut pointer, &axis(0.0, -20.0)));
        assert!(window.breadcrumb_popup.as_ref().unwrap().scroll_offset < initial_scroll);
        assert!(handle_pointer(
            &mut window,
            &mut pointer,
            &axis(10_000.0, 10_000.0)
        ));
        let menu = window.breadcrumb_popup.as_ref().unwrap();
        assert_eq!(menu.horizontal_scroll_offset, popup.max_horizontal_scroll);
        assert_eq!(menu.scroll_offset, popup.max_scroll);
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(root);
    }
    #[test]
    fn portal_modal_uses_shared_frosted_confirm_popup_with_glyphs_and_fade() {
        let (paths, dir, home) = fixture("modal-house");
        std::fs::write(home.join("exists.txt"), b"old").unwrap();
        let mut options = crate::chooser::ChooserOptions::default();
        options.current_folder = Some(home.to_string_lossy().into_owned());
        options.current_name = Some("exists.txt".to_string());
        let mut window = ChooserWindow::new(
            ChooserMode::SaveFile,
            options,
            PortalSettings::defaults(),
            &paths,
        );
        let base = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        assert!(window.try_accept());
        assert!(window.modal.is_some(), "overwrite confirmation stays modal");
        assert!(window.modal_fade.is_some());
        window.advance_flicks(140);
        let layout = ChooserLayout::compute(&window);
        let popup = layout.modal_popup.expect("shared modal layout");
        assert_eq!(
            (popup.confirm.width, popup.confirm.height),
            (24.0, 24.0),
            "modal actions use the shared glyph boxes"
        );
        assert_eq!((popup.cancel.width, popup.cancel.height), (24.0, 24.0));
        let shown = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        assert_ne!(base.1, shown.1, "modal paints the frosted confirm popup");
        let (_, _, _, corner_alpha) = pixel(
            &shown,
            (popup.panel.x + 2.0) as usize,
            (popup.panel.y + 2.0) as usize,
        );
        assert!(corner_alpha < 255, "popup glass stays translucent");
        let glyph = render_pixels(
            &window,
            &ChooserHover {
                modal_primary: true,
                ..ChooserHover::default()
            },
            630.0,
            420.0,
        );
        assert_ne!(shown.1, glyph.1, "confirm glyph glows on hover");
        window.modal_cancel();
        assert!(window.modal.is_none());
        assert!(window.closing_modal.is_some());
        window.advance_flicks(280);
        assert!(window.closing_modal.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn save_name_entry_owns_up_down_and_keeps_footer_semantics() {
        use tinshell_ui::{Key, Modifiers};
        let (paths, dir, home) = fixture("save-name-keys");
        let mut options = crate::chooser::ChooserOptions::default();
        options.current_folder = Some(home.to_string_lossy().into_owned());
        let mut window = ChooserWindow::new(
            ChooserMode::SaveFile,
            options,
            PortalSettings::defaults(),
            &paths,
        );
        assert_eq!(window.focus, Focus::Name);
        let layout = ChooserLayout::compute(&window);
        let entry = layout.name_entry.expect("save name field");
        assert_eq!(entry.width, 336.0, "double the earlier 168 px field");
        assert_eq!(entry.right() + 8.0, layout.cancel_button.x);
        assert!(entry.y >= layout.status.y);
        window.name_input.set_text("long file name.txt");
        window.name_input.set_cursor(4);
        window.cursor = Some(home.join("alpha.txt").to_string_lossy().into_owned());
        let listed_cursor = window.cursor.clone();
        assert_eq!(
            window.handle_key(Key::Down, Modifiers::default()),
            crate::window::KeyOutcome::Handled
        );
        assert_eq!(
            window.name_input.cursor(),
            window.name_input.char_count(),
            "Down moves the shared input caret to the end"
        );
        assert_eq!(
            window.cursor, listed_cursor,
            "listing selection does not move"
        );
        assert_eq!(
            window.handle_key(Key::Up, Modifiers::default()),
            crate::window::KeyOutcome::Handled
        );
        assert_eq!(window.name_input.cursor(), 0, "Up moves caret to start");
        assert_eq!(window.cursor, listed_cursor);
        assert_eq!(
            window.handle_key(Key::Tab, Modifiers::default()),
            crate::window::KeyOutcome::Handled
        );
        let name = window.name_input.text().to_string();
        window.name_input.set_text("fresh.txt");
        assert_eq!(
            window.handle_key(Key::Enter, Modifiers::default()),
            crate::window::KeyOutcome::Handled
        );
        assert!(window.response().is_some(), "Enter accepts the save name");
        assert_ne!(name, "fresh.txt");
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    fn portal_validation_errors_show_in_footer_without_a_modal() {
        let (paths, dir, home) = fixture("footer-error");
        let mut window = window_for(&paths, &home);
        let base = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        assert!(!window.try_accept());
        assert!(window.modal.is_none());
        assert!(window.footer_flash.message(window.now_ms).is_some());
        assert!(window.status_text().contains("please select a file"));
        let layout = ChooserLayout::compute(&window);
        assert!(layout.modal_popup.is_none());
        let shown = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        assert_ne!(base.1, shown.1, "footer flash repaints the status strip");
        window.advance_flicks(1500);
        assert!(window.footer_flash.message(window.now_ms).is_none());
        let cleared = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        assert_eq!(base.1, cleared.1, "flash clears after its deadline");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn portal_overwrite_modal_closes_when_trigger_dies_or_window_closes() {
        let (paths, dir, home) = fixture("modal-cause");
        let target = home.join("exists.txt");
        std::fs::write(&target, b"old").unwrap();
        let mut options = crate::chooser::ChooserOptions::default();
        options.current_folder = Some(home.to_string_lossy().into_owned());
        options.current_name = Some("exists.txt".to_string());
        let mut window = ChooserWindow::new(
            ChooserMode::SaveFile,
            options,
            PortalSettings::defaults(),
            &paths,
        );
        assert!(window.try_accept());
        window.advance_flicks(140);
        assert!(window.modal.is_some());
        assert_eq!(window.flick_deadline_ms(140), Some(240));
        std::fs::remove_file(&target).unwrap();
        window.advance_flicks(141);
        assert!(
            window.modal.is_none(),
            "modal closes when target disappears"
        );
        assert!(window.closing_modal.is_some());
        window.advance_flicks(281);
        assert!(window.closing_modal.is_none());

        std::fs::write(&target, b"old").unwrap();
        window.advance_flicks(300);
        assert!(window.try_accept());
        assert!(window.modal.is_some());
        window.close();
        assert!(window.modal.is_none(), "chooser close clears its modal");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn portal_save_name_is_borderless_and_caret_pulses_with_shared_state() {
        use tinshell_ui::TextCaretPulse;
        let (paths, dir, home) = fixture("save-borderless");
        let mut options = crate::chooser::ChooserOptions::default();
        options.current_folder = Some(home.to_string_lossy().into_owned());
        options.current_name = Some("alpha.txt".to_string());
        let mut window = ChooserWindow::new(
            ChooserMode::SaveFile,
            options,
            PortalSettings::defaults(),
            &paths,
        );
        window.name_input.clear_selection();
        window.name_input.set_cursor(3);
        window.caret_pulse.touch(0);
        window.now_ms = 0;
        let focused = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        let layout = ChooserLayout::compute(&window);
        let entry = layout.name_entry.unwrap();
        let inside = pixel(&focused, entry.x as usize + 1, entry.y as usize + 1);
        let outside = pixel(&focused, entry.x as usize - 2, entry.y as usize + 1);
        assert_eq!(inside.3, outside.3, "save name has no boxed outline");
        window.now_ms = 1050;
        let pulse_half = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        assert_ne!(focused.1, pulse_half.1, "shared caret fades at midpoint");
        window.now_ms = 1200;
        let pulse_off = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        assert_ne!(focused.1, pulse_off.1, "shared caret pulses to zero");
        window.now_ms = 1800;
        let pulse_back = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        assert_eq!(
            focused.1, pulse_back.1,
            "caret returns after the blink cycle"
        );
        window.focus = Focus::List;
        let unfocused = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        assert_eq!(pulse_off.1, unfocused.1, "zero pulse hides the caret");
        let mut pulse = TextCaretPulse::default();
        pulse.touch(0);
        assert_eq!(pulse.opacity(0), 1.0);
        assert_eq!(pulse.opacity(1050), 0.5);
        assert_eq!(pulse.opacity(1200), 0.0);
        assert_eq!(pulse.opacity(1800), 1.0);
        assert_eq!(pulse.next_deadline_ms(0), Some(900));
        assert_eq!(pulse.next_deadline_ms(900), Some(916));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn portal_save_name_clicks_hit_rendered_glyph_boundaries_at_both_scales() {
        use tinshell_app::{InputSource, PointerKind, WindowEvent, WindowId};
        use tinshell_draw::{Paint, TextStyle, TextStyleWeight};
        use tinshell_ui::text_input::layout_caret_x;
        let (paths, dir, home) = fixture("save-click-rendered");
        let mut options = crate::chooser::ChooserOptions::default();
        options.current_folder = Some(home.to_string_lossy().into_owned());
        options.current_name =
            Some("a-very-long-save-as-filename-that-scrolls-past-the-entry-width.png".to_string());
        let mut window = ChooserWindow::new(
            ChooserMode::SaveFile,
            options,
            PortalSettings::defaults(),
            &paths,
        );
        window.name_input.clear_selection();
        window.name_input.set_cursor(window.name_input.char_count());
        window.caret_pulse.touch(0);
        window.now_ms = 0;
        let layout = ChooserLayout::compute(&window);
        let inner = name_entry_inner_rect(layout.name_entry.unwrap());
        let mut draw_style = TextStyle::new(DEFAULT_FONT_SIZE, Paint::new(1.0, 1.0, 1.0, 1.0));
        draw_style.family = FONT_FAMILY.to_string();
        draw_style.weight = TextStyleWeight::Normal;
        let style = name_entry_text_style(&window);
        assert_eq!(style.size_px, draw_style.size_px);
        assert_eq!(style.family, draw_style.family);
        let display = window.name_input.visible_text();
        let (scroll, boundaries) = measure_canvas(|canvas| {
            let text_layout = canvas.pango_layout_logical(&display, &draw_style);
            let scroll = window
                .name_input
                .scroll_offset(canvas, inner.width, &draw_style);
            let boundaries: Vec<f64> = (0..=display.chars().count())
                .map(|index| inner.x + layout_caret_x(&text_layout, &display, index) - scroll)
                .collect();
            (scroll, boundaries)
        });
        assert!(scroll > 0.0, "long save name scrolls to its tail");
        let len = window.name_input.char_count();
        let visible: Vec<usize> = (0..=len)
            .filter(|index| {
                let x = boundaries[*index];
                x >= inner.x && x <= inner.right() - 1.0
            })
            .collect();
        assert!(visible.len() > 8);
        let mut pointer = crate::pointer::PortalPointerState::default();
        let y_points = [
            inner.y + 2.0,
            inner.y + inner.height / 2.0,
            inner.bottom() - 2.0,
        ];
        for (slot, &target) in visible.iter().take(6).enumerate() {
            let boundary = boundaries[target];
            let x = if target == len {
                boundary - 0.5
            } else {
                boundary + 0.5
            };
            let y = y_points[slot % y_points.len()];
            let press = WindowEvent::Pointer {
                window: WindowId(0),
                kind: PointerKind::Press(0x110),
                source: InputSource::Pointer,
                x,
                y,
                modifiers: Default::default(),
                serial: None,
            };
            assert!(crate::pointer::handle_pointer(
                &mut window,
                &mut pointer,
                &press
            ));
            assert_eq!(window.name_input.cursor(), target, "click at {x},{y}");
            assert!(window.name_input.selection().is_none());
            assert!(
                (name_entry_caret_x(&window, &layout, target).unwrap() - boundary).abs() < 0.01,
                "caret helper matches rendered draw metrics"
            );
            let release = WindowEvent::Pointer {
                window: WindowId(0),
                kind: PointerKind::Release(0x110),
                source: InputSource::Pointer,
                x,
                y,
                modifiers: Default::default(),
                serial: None,
            };
            crate::pointer::handle_pointer(&mut window, &mut pointer, &release);
            for scale in [1.0, 2.0] {
                let surface = render_chooser_surface(&window, &ChooserHover::default(), scale)
                    .expect("chooser renders");
                surface.flush();
                let stride = surface.stride() as usize;
                let width_px = surface.width() as usize;
                let height_px = surface.height() as usize;
                let mut bytes = Vec::new();
                surface
                    .with_data(|data| bytes.extend_from_slice(&data[..stride * height_px]))
                    .unwrap();
                let image = (stride, bytes);
                let mut min_accent = usize::MAX;
                for py in ((inner.y * scale) as usize)..((inner.bottom() * scale).ceil() as usize) {
                    for px in
                        ((inner.x * scale) as usize)..((inner.right() * scale).ceil() as usize)
                    {
                        if px >= width_px || py >= height_px {
                            continue;
                        }
                        let (r, g, b, a) = pixel(&image, px, py);
                        if b > 180 && r > 80 && g > 100 && b > r.saturating_add(30) && a > 120 {
                            min_accent = min_accent.min(px);
                        }
                    }
                }
                assert!(
                    min_accent != usize::MAX,
                    "rendered caret paints at {scale}x"
                );
                let expected = boundary * scale;
                assert!(
                    (min_accent as f64 - expected).abs() <= 2.0 * scale + 2.0,
                    "{scale}x click {x} caret at {min_accent} expected {expected}"
                );
            }
        }
        let start = visible[1];
        let end = visible[4];
        let start_x = boundaries[start] + 0.5;
        let end_x = boundaries[end] + 0.5;
        let y = inner.y + inner.height / 2.0;
        let event = |kind, x: f64| WindowEvent::Pointer {
            window: WindowId(0),
            kind,
            source: InputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        };
        crate::pointer::handle_pointer(
            &mut window,
            &mut pointer,
            &event(PointerKind::Press(0x110), start_x),
        );
        crate::pointer::handle_pointer(
            &mut window,
            &mut pointer,
            &event(PointerKind::Motion, end_x),
        );
        assert_eq!(window.name_input.selection(), Some((start, end)));
        assert_eq!(window.name_input.cursor(), end);
        crate::pointer::handle_pointer(
            &mut window,
            &mut pointer,
            &event(PointerKind::Release(0x110), end_x),
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn portal_column_separators_drag_with_ew_cursor_and_shared_minimums() {
        use tinshell_app::{InputSource, PointerKind, WindowEvent, WindowId};
        use tinshell_ui::CursorRole;
        use tinshell_ui::file_browser::{column_min_widths, column_separator_hits};
        let (paths, dir, home) = fixture("column-resize");
        std::fs::write(home.join("alpha.txt"), b"a").unwrap();
        let mut window = window_for(&paths, &home);
        let layout = ChooserLayout::compute(&window);
        let size_x = layout.columns.size_column.x;
        let y = layout.columns.header.y + 12.0;
        let mut pointer = crate::pointer::PortalPointerState::default();
        assert_eq!(
            crate::pointer::cursor_role(&window, &pointer, size_x, y),
            CursorRole::EwResize
        );
        assert_eq!(
            crate::pointer::hit_test(&window, false, size_x, y),
            crate::pointer::ChooserHit::ColumnSeparator(
                tinshell_ui::file_browser::ColumnResizeBoundary::NameSize
            )
        );
        let event = |kind, x: f64| WindowEvent::Pointer {
            window: WindowId(0),
            kind,
            source: InputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        };
        assert!(crate::pointer::handle_pointer(
            &mut window,
            &mut pointer,
            &event(PointerKind::Press(0x110), size_x)
        ));
        assert!(crate::pointer::handle_pointer(
            &mut window,
            &mut pointer,
            &event(PointerKind::Motion, size_x - 40.0)
        ));
        let resized = window.column_widths.size.expect("size width saved");
        assert!((resized - (layout.columns.size_column.width + 40.0)).abs() < 0.01);
        crate::pointer::handle_pointer(
            &mut window,
            &mut pointer,
            &event(PointerKind::Release(0x110), size_x - 40.0),
        );
        assert!(pointer.column_resize.is_none());
        let moved = ChooserLayout::compute(&window);
        assert_eq!(moved.columns.size_column.width, resized);
        let hits = column_separator_hits(
            moved.columns.header,
            moved.columns.name_column.height,
            Some(moved.columns.size_column.x),
            Some(moved.columns.modified_column.x),
        );
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].0, 500);

        let layout = ChooserLayout::compute(&window);
        let size_x = layout.columns.size_column.x;
        assert!(crate::pointer::handle_pointer(
            &mut window,
            &mut pointer,
            &event(PointerKind::Press(0x110), size_x)
        ));
        crate::pointer::handle_pointer(
            &mut window,
            &mut pointer,
            &event(PointerKind::Motion, size_x + 2000.0),
        );
        crate::pointer::handle_pointer(
            &mut window,
            &mut pointer,
            &event(PointerKind::Release(0x110), size_x + 2000.0),
        );
        let min_size = column_min_widths(true, true).1;
        assert!(window.column_widths.size.unwrap() >= min_size - 0.01);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn portal_path_editor_is_borderless_like_the_save_name_entry() {
        let (paths, dir, home) = fixture("path-borderless");
        let mut window = window_for(&paths, &home);
        window.begin_path_edit();
        let layout = ChooserLayout::compute(&window);
        let area = layout.path_area;
        let image = render_pixels(&window, &ChooserHover::default(), 630.0, 420.0);
        let inside_top = pixel(&image, (area.x + 20.0) as usize, (area.y + 1.0) as usize);
        let outside_top = pixel(&image, (area.x + 20.0) as usize, (area.y - 2.0) as usize);
        assert_eq!(
            inside_top.3, outside_top.3,
            "path edit has no boxed outline"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
