//! Deterministic Cairo/Pango drawing for the chooser dialog.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use tinshell_draw::{Canvas, CornerRadii, Paint, Rect, TextStyle, TextStyleWeight};
use tinshell_theme::{Colour, FONT_FAMILY};
use tinshell_ui::chrome::{
    HEADER_HEIGHT as SHARED_HEADER_HEIGHT, HeaderButtonSpec, HeaderButtonState, draw_header_button,
    draw_status_fallback_line, layout_header as shared_header_layout,
};
use tinshell_ui::confirm_popup::{ConfirmAction, ConfirmPopup, ConfirmPopupLayout};
use tinshell_ui::file_browser::draw_places_rail_active;
use tinshell_ui::file_browser::{
    COLUMN_HEADER_HEIGHT, ColumnHeaderCell, ColumnHeaderState, ColumnKey, PlaceRow, PlacesPalette,
    PlacesRailSpec, ROW_HEIGHT, RowGlowSpec, RowHighlight, TextFieldSpec, column_min_widths,
    draw_card_window_chrome, draw_card_window_outline, draw_column_headers, draw_column_separators,
    draw_row_glow, draw_text_field as draw_shared_text_field, draw_undershoot_top, file_row_rect,
    resolve_column_widths,
};
use tinshell_ui::glow::{self, HOVER_GLOW_BLUR, HOVER_GLOW_COLOUR};
use tinshell_ui::image::{fit_rect, paint_image};
use tinshell_ui::path_navigator::{
    self, BreadcrumbPopupLayout, BreadcrumbPopupPaint, BreadcrumbPopupState, BreadcrumbSegment,
    PathNavigatorLayout, PathNavigatorPalette, PathNavigatorState, draw_breadcrumb_popup,
    layout_breadcrumb_popup,
};
use tinshell_ui::popup_surface::{PopupFadePhase, frosted_popup_cache_key};
use tinshell_ui::preview_divider;
use tinshell_ui::scroll::draw_overlay_scrollbar;
use tinshell_ui::text::{TextAlign, measure_canvas, style_text};
use tinshell_ui::tooltip;
use tinshell_ui::{LIVE_INHERITED_FONT_SIZE, UiStyle};

use crate::config::PortalAppearance;
use crate::fs::{basename, glyph_for, listing_meta};
use crate::preview::PreviewContent;
pub use crate::preview::{
    GLYPH_PREVIEW_AUDIO, GLYPH_PREVIEW_FILE, GLYPH_PREVIEW_FOLDER, GLYPH_PREVIEW_IMAGE,
    GLYPH_PREVIEW_VIDEO,
};
use crate::window::{ChooserWindow, Modal};
use tinshell_ui::file_browser::SortKey;

mod layout;
pub use layout::{ChooserLayout, ColumnLayout, preview_max_width};
#[allow(unused_imports)]
pub(crate) use layout::{compute_columns, meta_column_widths};
mod cache;
#[cfg(test)]
pub(crate) use cache::{TEXT_WIDTH_CACHE, text_width_cache_len};
#[allow(unused_imports)]
pub(crate) use cache::{
    TEXT_WIDTH_CACHE_CAP, TextWidthCache, TextWidthEntry, measure_text_width, text_width_hash,
};
mod listing;
#[allow(unused_imports)]
pub(crate) use listing::{
    draw_footer_glyph_button, draw_listing, draw_name_entry, draw_path_bar, draw_places,
    draw_status, fitted_row_layout,
};
mod preview;
pub use preview::{PreviewLayout, compute_preview_layout, preview_open_box};
#[allow(unused_imports)]
pub(crate) use preview::{
    draw_preview, draw_preview_placeholder, draw_preview_view, preview_detail_label_width,
    preview_style, preview_text_metrics,
};
mod modal;
pub use modal::{ModalGeometry, modal_button_boxes, modal_confirm_popup, modal_geometry};
#[allow(unused_imports)]
pub(crate) use modal::{draw_chooser_modal, modal_cache_key};

/// Card header height including its bottom hairline.
pub const HEADER_HEIGHT: f64 = SHARED_HEADER_HEIGHT;
/// Status bar height.
pub const STATUS_HEIGHT: f64 = tinshell_ui::chrome::STATUS_HEIGHT;
/// Places rail width.
pub const PLACES_WIDTH: f64 = 150.0;
const COLUMN_TITLE_PAD_X: f64 = 6.0;
const META_CELL_EXTRA: f64 = 13.0;
/// Save-name entry width leaves room for long names next to the footer glyph
/// actions.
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
            tinshell_draw::Rect::new(-1000.0, y + metrics.ink_y + slack, 4000.0, 4000.0),
            &layout,
        );
    } else {
        canvas.draw_layout(x, y, &layout);
    }
    metrics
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
        listing::ListingTextSizes {
            icon: list_icon_size,
            meta: list_meta_size,
            body: body_size,
        },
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

fn draw_glyph_button(
    canvas: &Canvas,
    style: &UiStyle,
    rect: Rect,
    glyph: &str,
    hovered: bool,
    disabled: bool,
    palette: ChooserPalette,
) {
    draw_header_button(&HeaderButtonSpec {
        canvas,
        font_family: &style.font_family,
        rect,
        glyph,
        ink: palette.ink,
        dim: palette.dim,
        selection: palette.accent,
        state: HeaderButtonState {
            enabled: !disabled,
            hovered: hovered && !disabled,
            ..HeaderButtonState::default()
        },
    });
}

fn entry_text_style(size: f64, colour: Paint) -> TextStyle {
    let mut style = TextStyle::new(size, colour);
    style.family = FONT_FAMILY.to_string();
    style.weight = TextStyleWeight::Normal;
    style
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
            &mut BreadcrumbPopupPaint {
                ink: palette.ink,
                accent: palette.accent,
                menu,
                layout: menu_layout,
                state: BreadcrumbPopupState {
                    hover_row: window.hover_breadcrumb_row,
                    drop_row: None,
                    drop_pulse: 1.0,
                },
                underlay: palette.card,
                key,
                cache: &mut cache,
                opacity,
            },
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
                &mut BreadcrumbPopupPaint {
                    ink: palette.ink,
                    accent: palette.accent,
                    menu: &closing.menu,
                    layout: &closing.layout,
                    state: BreadcrumbPopupState::default(),
                    underlay: palette.card,
                    key,
                    cache: &mut cache,
                    opacity,
                },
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

#[cfg(test)]
mod tests;
