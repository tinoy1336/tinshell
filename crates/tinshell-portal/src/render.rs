//! Deterministic Cairo/Pango drawing for the chooser dialog.

use tinshell_draw::{Canvas, CornerRadii, Paint, Rect, TextStyleWeight};
use tinshell_theme::{Colour, FONT_FAMILY};
use tinshell_ui::UiStyle;
use tinshell_ui::text::{TextAlign, draw_text, style_text};

use crate::config::PortalAppearance;
use crate::fs::{format_bytes_compact, format_date, glyph_for, listing_meta};
use crate::window::{ChooserWindow, Modal};

/// Card header height including its bottom hairline.
pub const HEADER_HEIGHT: f64 = 47.0;
/// Status bar height.
pub const STATUS_HEIGHT: f64 = 25.0;
/// Separator and action bar height below the status bar.
pub const ACTION_SEPARATOR_HEIGHT: f64 = 1.0;
pub const ACTION_HEIGHT: f64 = 40.0;
/// Places rail width.
pub const PLACES_WIDTH: f64 = 150.0;
/// Listing row height.
pub const ROW_HEIGHT: f64 = 34.0;
/// Listing column header height.
pub const COLUMN_HEADER_HEIGHT: f64 = 32.0;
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
pub const GLYPH_PREVIEW_FILE: &str = "\u{f0214}";
pub const GLYPH_PREVIEW_IMAGE: &str = "\u{f021f}";
pub const GLYPH_PREVIEW_VIDEO: &str = "\u{f022b}";
pub const GLYPH_PREVIEW_AUDIO: &str = "\u{f0223}";
pub const GLYPH_PREVIEW_FOLDER: &str = "\u{f024b}";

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
    pub filter: bool,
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

const HEADER_PAD_X: f64 = 8.0;
const HEADER_PAD_Y: f64 = 6.0;
const GLYPH_BUTTON_WIDTH: f64 = 32.0;
const GLYPH_BUTTON_HEIGHT: f64 = 34.0;
const HEADER_GAP: f64 = 2.0;
const ACTION_PAD_X: f64 = 8.0;
const ACTION_PAD_Y: f64 = 6.0;
const BUTTON_HEIGHT: f64 = 28.0;
const SIZE_COLUMN: f64 = 72.0;
const MODIFIED_COLUMN: f64 = 96.0;

impl ChooserLayout {
    /// Compute layout for the current chooser state.
    pub fn compute(window: &ChooserWindow) -> Self {
        let width = window.settings.window.default_width.max(520.0);
        let height = window.settings.window.default_height.max(360.0);
        let surface = Rect::new(0.0, 0.0, width, height);
        let header = Rect::new(0.0, 0.0, width, HEADER_HEIGHT);
        let header_content = Rect::new(
            HEADER_PAD_X,
            HEADER_PAD_Y,
            width - 2.0 * HEADER_PAD_X,
            GLYPH_BUTTON_HEIGHT,
        );
        let back_button = Rect::new(
            header_content.x,
            header_content.y,
            GLYPH_BUTTON_WIDTH,
            GLYPH_BUTTON_HEIGHT,
        );
        let forward_button = Rect::new(
            back_button.right() + HEADER_GAP,
            header_content.y,
            GLYPH_BUTTON_WIDTH,
            GLYPH_BUTTON_HEIGHT,
        );
        let up_button = Rect::new(
            forward_button.right() + HEADER_GAP,
            header_content.y,
            GLYPH_BUTTON_WIDTH,
            GLYPH_BUTTON_HEIGHT,
        );
        let reload_button = Rect::new(
            header_content.right() - GLYPH_BUTTON_WIDTH,
            header_content.y,
            GLYPH_BUTTON_WIDTH,
            GLYPH_BUTTON_HEIGHT,
        );
        let hidden_button = Rect::new(
            reload_button.x - HEADER_GAP - GLYPH_BUTTON_WIDTH,
            header_content.y,
            GLYPH_BUTTON_WIDTH,
            GLYPH_BUTTON_HEIGHT,
        );
        let path_x = up_button.right() + HEADER_GAP;
        let path_area = Rect::new(
            path_x,
            header_content.y,
            (hidden_button.x - HEADER_GAP - path_x).max(0.0),
            GLYPH_BUTTON_HEIGHT,
        );
        let body_top = header.bottom();
        let body_bottom = height - STATUS_HEIGHT - ACTION_SEPARATOR_HEIGHT - ACTION_HEIGHT;
        let body = Rect::new(0.0, body_top, width, (body_bottom - body_top).max(0.0));
        let places = Rect::new(0.0, body.y, PLACES_WIDTH, body.height);
        let preview = window
            .preview_session
            .enabled
            .then(|| {
                let pane_width = window
                    .preview_width()
                    .min((body.width - PLACES_WIDTH - 120.0).max(0.0));
                Some(Rect::new(
                    body.right() - pane_width,
                    body.y,
                    pane_width,
                    body.height,
                ))
            })
            .flatten();
        let listing_width =
            (body.width - PLACES_WIDTH - preview.map_or(0.0, |pane| pane.width + 1.0)).max(0.0);
        let listing = Rect::new(PLACES_WIDTH, body.y, listing_width, body.height);
        let columns = compute_columns(listing);
        let status = Rect::new(0.0, body.bottom(), width, STATUS_HEIGHT);
        let action_separator_y = status.bottom();
        let action_bar = Rect::new(
            0.0,
            action_separator_y + ACTION_SEPARATOR_HEIGHT,
            width,
            ACTION_HEIGHT,
        );
        let action_y = action_bar.y + ACTION_PAD_Y;
        let accept_label = window.accept_text();
        let accept_width = action_button_width(&accept_label);
        let cancel_width = action_button_width("Cancel");
        let accept_button = Rect::new(
            width - ACTION_PAD_X - accept_width,
            action_y,
            accept_width,
            BUTTON_HEIGHT,
        );
        let cancel_button = Rect::new(
            accept_button.x - 8.0 - cancel_width,
            action_y,
            cancel_width,
            BUTTON_HEIGHT,
        );
        let preview_toggle = Rect::new(
            cancel_button.x - 8.0 - GLYPH_BUTTON_WIDTH,
            action_y,
            GLYPH_BUTTON_WIDTH,
            BUTTON_HEIGHT,
        );
        let mut cursor_x = action_bar.x + ACTION_PAD_X;
        let filter_dropdown = window.active_filter_name().map(|name| {
            let rect = Rect::new(cursor_x, action_y, filter_width(name), BUTTON_HEIGHT);
            cursor_x = rect.right() + 8.0;
            rect
        });
        let name_entry = if window.is_save() {
            let right = preview_toggle.x - 8.0;
            let rect = Rect::new(
                cursor_x,
                action_y,
                (right - cursor_x).max(0.0),
                BUTTON_HEIGHT,
            );
            Some(rect)
        } else {
            None
        };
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
            ROW_HEIGHT - 2.0,
        )
    }
}

fn compute_columns(listing: Rect) -> ColumnLayout {
    let header = Rect::new(listing.x, listing.y, listing.width, COLUMN_HEADER_HEIGHT);
    let modified_column = Rect::new(
        listing.right() - MODIFIED_COLUMN - 6.0,
        listing.y + COLUMN_HEADER_HEIGHT,
        MODIFIED_COLUMN,
        listing.height - COLUMN_HEADER_HEIGHT,
    );
    let size_column = Rect::new(
        modified_column.x - SIZE_COLUMN - 4.0,
        listing.y + COLUMN_HEADER_HEIGHT,
        SIZE_COLUMN,
        listing.height - COLUMN_HEADER_HEIGHT,
    );
    let name_column = Rect::new(
        listing.x,
        listing.y + COLUMN_HEADER_HEIGHT,
        (size_column.x - listing.x).max(0.0),
        listing.height - COLUMN_HEADER_HEIGHT,
    );
    let name_header = Rect::new(
        listing.x + 4.0,
        listing.y + 2.0,
        (size_column.x - listing.x - 4.0).max(0.0),
        COLUMN_HEADER_HEIGHT - 4.0,
    );
    let size_header = Rect::new(
        size_column.x,
        listing.y + 2.0,
        SIZE_COLUMN,
        COLUMN_HEADER_HEIGHT - 4.0,
    );
    let modified_header = Rect::new(
        modified_column.x,
        listing.y + 2.0,
        MODIFIED_COLUMN,
        COLUMN_HEADER_HEIGHT - 4.0,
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

fn action_button_width(label: &str) -> f64 {
    (label.chars().count() as f64 * 8.5 + 20.0).max(48.0)
}

fn filter_width(label: &str) -> f64 {
    (label.chars().count() as f64 * 7.5 + 36.0).max(56.0)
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

    // Card fill rounded at the panel radius.
    canvas.fill_rounded_rect(
        layout.surface,
        CornerRadii::uniform(PANEL_RADIUS),
        palette.card,
    );

    // Header controls.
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
    canvas.fill_rect(
        Rect::new(0.0, HEADER_HEIGHT - 1.0, layout.surface.width, 1.0),
        palette.hairline,
    );
    // The tiny sliver between the header hairline and the body top stays clear.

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
        Rect::new(
            0.0,
            layout.action_separator_y,
            layout.surface.width,
            ACTION_SEPARATOR_HEIGHT,
        ),
        palette.hairline,
    );
    draw_action_bar(canvas, window, &layout, &mut ui_style, palette, hover);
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
    let _ = canvas.draw_glyph(
        rect.x + rect.width / 2.0,
        rect.y + rect.height / 2.0,
        glyph,
        &style.font_family,
        14.0,
        colour,
        TextStyleWeight::Normal,
        None,
    );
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
        canvas.fill_rounded_rect(area, CornerRadii::uniform(8.0), palette.card);
        canvas.stroke_rounded_rect(area, CornerRadii::uniform(8.0), palette.dim, 1.0);
        let text_style = style_text(style, 13.0, palette.ink, TextStyleWeight::Normal);
        let inner = Rect::new(
            area.x + 8.0,
            area.y + 3.0,
            (area.width - 16.0).max(0.0),
            area.height - 6.0,
        );
        draw_text(
            canvas,
            inner,
            window.path_input.text(),
            &text_style,
            TextAlign::Left,
        );
        return;
    }
    let mut x = area.x;
    let home_rect = Rect::new(x, area.y, 28.0, area.height);
    let _ = canvas.draw_glyph(
        home_rect.x + home_rect.width / 2.0,
        home_rect.y + home_rect.height / 2.0,
        GLYPH_HOME,
        &style.font_family,
        13.0,
        palette.ink,
        TextStyleWeight::Normal,
        None,
    );
    x = home_rect.right();
    let parts: Vec<&str> = window
        .path
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    for (index, part) in parts.iter().enumerate() {
        let sep_rect = Rect::new(x, area.y, 14.0, area.height);
        let _ = canvas.draw_glyph(
            sep_rect.x + sep_rect.width / 2.0,
            sep_rect.y + sep_rect.height / 2.0,
            GLYPH_CHEVRON,
            &style.font_family,
            11.0,
            palette.dim,
            TextStyleWeight::Normal,
            None,
        );
        x += sep_rect.width;
        let text = measure_simple(style, 13.0, part);
        let label_rect = Rect::new(x, area.y, (area.right() - x).max(0.0), area.height);
        let colour = if index == parts.len() - 1 {
            palette.accent
        } else {
            palette.ink
        };
        let segment_style = style_text(style, 13.0, colour, TextStyleWeight::Normal);
        draw_text(canvas, label_rect, part, &segment_style, TextAlign::Left);
        x += text + 16.0;
        if x > area.right() {
            break;
        }
    }
}

fn measure_simple(style: &UiStyle, size: f64, text: &str) -> f64 {
    let text_style = style_text(
        style,
        size,
        Paint::new(1.0, 1.0, 1.0, 1.0),
        TextStyleWeight::Normal,
    );
    // Approximate logical width for layout; drawing still uses Pango clipping.
    let _ = text_style;
    text.chars().count() as f64 * size * 0.62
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
    canvas.fill_rect(
        Rect::new(rail.right() - 1.0, rail.y, 1.0, rail.height),
        palette.hairline,
    );
    let row_height = 30.0;
    let label_style = style_text(style, 13.0, palette.ink, TextStyleWeight::Normal);
    for (index, place) in window.places.iter().enumerate() {
        let y = rail.y + 4.0 + index as f64 * row_height;
        let row = Rect::new(rail.x + 4.0, y, rail.width - 9.0, row_height - 2.0);
        if hover.place == Some(index) {
            canvas.fill_rounded_rect(row, CornerRadii::uniform(8.0), palette.hover);
        }
        let _ = canvas.draw_glyph(
            row.x + 14.0,
            row.y + row.height / 2.0,
            &place.glyph,
            &style.font_family,
            16.0,
            palette.icon,
            TextStyleWeight::Normal,
            None,
        );
        let label_rect = Rect::new(row.x + 30.0, row.y, (row.width - 34.0).max(0.0), row.height);
        draw_text(
            canvas,
            label_rect,
            &place.label,
            &label_style,
            TextAlign::Left,
        );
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
    // Column headers.
    let header_style = style_text(style, 12.0, palette.muted, TextStyleWeight::Normal);
    draw_text(
        canvas,
        columns.name_header,
        "name",
        &header_style,
        TextAlign::Left,
    );
    draw_text(
        canvas,
        columns.size_header,
        "size",
        &header_style,
        TextAlign::Right,
    );
    draw_text(
        canvas,
        columns.modified_header,
        "modified",
        &header_style,
        TextAlign::Left,
    );
    let arrow_rect = Rect::new(
        columns.modified_header.right() - 12.0,
        columns.modified_header.y,
        12.0,
        columns.modified_header.height,
    );
    let _ = canvas.draw_glyph(
        arrow_rect.x + arrow_rect.width / 2.0,
        arrow_rect.y + arrow_rect.height / 2.0,
        GLYPH_CHEVRON,
        &style.font_family,
        9.0,
        palette.dim,
        TextStyleWeight::Normal,
        None,
    );

    let rows = window.visible_entries();
    let scroll = window.scroll_offset;
    let clip_top = layout.body.y;
    let clip_bottom = layout.body.bottom();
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
            canvas.fill_rounded_rect(row, CornerRadii::uniform(8.0), palette.selection);
            canvas.fill_rect(Rect::new(row.x, row.y, 3.0, row.height), palette.accent);
        } else if hover.row == Some(index) {
            canvas.fill_rounded_rect(row, CornerRadii::uniform(8.0), palette.hover);
        }
        let ink = if entry.hidden {
            palette.dim
        } else {
            palette.ink
        };
        let _ = canvas.draw_glyph(
            columns.name_column.x + 4.0 + 11.0,
            row.y + row.height / 2.0,
            glyph_for(entry),
            &style.font_family,
            icon_size,
            if entry.hidden {
                palette.dim
            } else {
                palette.icon
            },
            TextStyleWeight::Normal,
            None,
        );
        let name_rect = Rect::new(
            columns.name_column.x + 4.0 + 26.0,
            row.y,
            (columns.name_column.width - 30.0).max(0.0),
            row.height,
        );
        let name_style = style_text(style, body_size, ink, TextStyleWeight::Normal);
        draw_text(
            canvas,
            name_rect,
            &entry.display_name,
            &name_style,
            TextAlign::Left,
        );
        let (size_text, date_text) = listing_meta(entry);
        let meta_style = style_text(style, meta_size, palette.text, TextStyleWeight::Normal);
        draw_text(
            canvas,
            Rect::new(
                columns.size_column.x,
                row.y,
                columns.size_column.width - 4.0,
                row.height,
            ),
            &size_text,
            &meta_style,
            TextAlign::Right,
        );
        draw_text(
            canvas,
            Rect::new(
                columns.modified_column.x,
                row.y,
                columns.modified_column.width - 4.0,
                row.height,
            ),
            &date_text,
            &meta_style,
            TextAlign::Left,
        );
    }
    if rows.is_empty() && !window.loading {
        let empty_style = style_text(style, 14.0, palette.muted, TextStyleWeight::Normal);
        let center_rect = Rect::new(
            layout.listing.x,
            layout.listing.y + COLUMN_HEADER_HEIGHT,
            layout.listing.width,
            (layout.listing.height - COLUMN_HEADER_HEIGHT).max(0.0),
        );
        draw_text(
            canvas,
            center_rect,
            window.empty_text(),
            &empty_style,
            TextAlign::Center,
        );
    }
    // Thin scrollbar when rows overflow the body.
    let content_height = COLUMN_HEADER_HEIGHT + rows.len() as f64 * ROW_HEIGHT;
    if content_height > layout.listing.height && layout.listing.height > 0.0 {
        let scroll_state = tinshell_ui::ScrollState {
            offset: window.scroll_offset,
            content: content_height,
            viewport: layout.listing.height,
        };
        let track = Rect::new(
            layout.listing.right() - 6.0,
            layout.listing.y + COLUMN_HEADER_HEIGHT,
            4.0,
            (layout.listing.height - COLUMN_HEADER_HEIGHT).max(0.0),
        );
        if let Some(thumb) = scroll_state.thumb_rect(track) {
            canvas.fill_rounded_rect(thumb, CornerRadii::uniform(2.0), palette.dim);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_preview(
    canvas: &Canvas,
    window: &ChooserWindow,
    pane: Rect,
    style: &mut UiStyle,
    palette: ChooserPalette,
    body_size: f64,
    icon_size: f64,
) {
    canvas.fill_rect(
        Rect::new(pane.x - 1.0, pane.y, 1.0, pane.height),
        palette.hairline,
    );
    let note_size = (body_size - 3.0).max(10.0);
    let inner = Rect::new(
        pane.x + 10.0,
        pane.y + 8.0,
        (pane.width - 20.0).max(0.0),
        (pane.height - 16.0).max(0.0),
    );
    let preview_height = (inner.height * 0.58).max(0.0);
    let view = Rect::new(inner.x, inner.y, inner.width, preview_height);
    let Some(path) = &window.preview_path else {
        let glyph_style = style_text(style, note_size, palette.dim, TextStyleWeight::Normal);
        let _ = glyph_style;
        let _ = canvas.draw_glyph(
            view.x + view.width / 2.0,
            view.y + view.height / 2.0 - 8.0,
            GLYPH_PREVIEW_FILE,
            &style.font_family,
            icon_size * 2.0,
            palette.dim,
            TextStyleWeight::Normal,
            None,
        );
        let note_style = style_text(style, note_size, palette.muted, TextStyleWeight::Normal);
        draw_text(
            canvas,
            Rect::new(view.x, view.y + view.height / 2.0 + 14.0, view.width, 18.0),
            "nothing selected",
            &note_style,
            TextAlign::Center,
        );
        return;
    };
    let glyph = preview_glyph(path);
    let _ = canvas.draw_glyph(
        view.x + view.width / 2.0,
        view.y + view.height / 2.0,
        glyph,
        &style.font_family,
        icon_size * 2.0,
        palette.dim,
        TextStyleWeight::Normal,
        None,
    );
    let name = crate::fs::basename(path);
    let caption_style = style_text(style, note_size, palette.text, TextStyleWeight::Normal);
    let caption_y = view.bottom() + 4.0;
    draw_text(
        canvas,
        Rect::new(inner.x, caption_y, inner.width, 18.0),
        &name,
        &caption_style,
        TextAlign::Left,
    );
    let mut y = caption_y + 22.0;
    let label_style = style_text(style, note_size, palette.dim, TextStyleWeight::Normal);
    let value_style = style_text(style, note_size, palette.icon, TextStyleWeight::Normal);
    if let Ok(meta) = std::fs::metadata(path) {
        let rows = vec![
            ("size", format_bytes_compact(meta.len())),
            (
                "modified",
                format_date(
                    meta.modified()
                        .ok()
                        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|duration| duration.as_millis() as u64)
                        .unwrap_or(0),
                ),
            ),
            ("type", crate::fs::guess_mime(path)),
        ];
        for (label, value) in rows {
            if y + 16.0 > inner.bottom() {
                break;
            }
            draw_text(
                canvas,
                Rect::new(inner.x, y, 70.0, 16.0),
                label,
                &label_style,
                TextAlign::Left,
            );
            draw_text(
                canvas,
                Rect::new(inner.x + 76.0, y, (inner.width - 76.0).max(0.0), 16.0),
                &value,
                &value_style,
                TextAlign::Left,
            );
            y += 18.0;
        }
    }
}

fn preview_glyph(path: &str) -> &'static str {
    let lower = path.to_ascii_lowercase();
    let ext = lower.rsplit_once('.').map(|(_, ext)| ext);
    match ext {
        Some(
            "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "svg" | "tif" | "tiff" | "ico"
            | "heic" | "avif" | "jxl",
        ) => GLYPH_PREVIEW_IMAGE,
        Some("mp4" | "mkv" | "webm" | "avi" | "mov" | "m4v" | "wmv" | "flv") => GLYPH_PREVIEW_VIDEO,
        Some("mp3" | "flac" | "wav" | "ogg" | "m4a" | "aac" | "opus") => GLYPH_PREVIEW_AUDIO,
        _ if std::path::Path::new(path).is_dir() => GLYPH_PREVIEW_FOLDER,
        _ => GLYPH_PREVIEW_FILE,
    }
}

fn draw_status(
    canvas: &Canvas,
    window: &ChooserWindow,
    layout: &ChooserLayout,
    style: &mut UiStyle,
    palette: ChooserPalette,
) {
    let text_style = style_text(style, 12.0, palette.muted, TextStyleWeight::Normal);
    let rect = Rect::new(
        layout.status.x + 10.0,
        layout.status.y + 4.0,
        (layout.status.width - 20.0).max(0.0),
        (layout.status.height - 10.0).max(0.0),
    );
    draw_text(
        canvas,
        rect,
        &window.status_text(),
        &text_style,
        TextAlign::Left,
    );
}

fn draw_action_bar(
    canvas: &Canvas,
    window: &ChooserWindow,
    layout: &ChooserLayout,
    style: &mut UiStyle,
    palette: ChooserPalette,
    hover: &ChooserHover,
) {
    if let (Some(rect), Some(name)) = (layout.filter_dropdown, window.active_filter_name()) {
        if hover.filter {
            canvas.fill_rounded_rect(rect, CornerRadii::uniform(8.0), palette.hover);
        }
        let text_style = style_text(style, 13.0, palette.ink, TextStyleWeight::Normal);
        draw_text(
            canvas,
            Rect::new(
                rect.x + 8.0,
                rect.y,
                (rect.width - 28.0).max(0.0),
                rect.height,
            ),
            name,
            &text_style,
            TextAlign::Left,
        );
        let _ = canvas.draw_glyph(
            rect.right() - 14.0,
            rect.y + rect.height / 2.0,
            GLYPH_CHEVRON,
            &style.font_family,
            10.0,
            palette.dim,
            TextStyleWeight::Normal,
            None,
        );
    }
    if let Some(rect) = layout.name_entry {
        canvas.fill_rounded_rect(rect, CornerRadii::uniform(8.0), palette.card);
        canvas.stroke_rounded_rect(rect, CornerRadii::uniform(8.0), palette.dim, 1.0);
        let inner = Rect::new(
            rect.x + 8.0,
            rect.y + 3.0,
            (rect.width - 16.0).max(0.0),
            rect.height - 6.0,
        );
        if window.name_input.text().is_empty() {
            let hint = style_text(style, 13.0, palette.dim, TextStyleWeight::Normal);
            draw_text(canvas, inner, "file name", &hint, TextAlign::Left);
        } else {
            let ink = style_text(style, 13.0, palette.ink, TextStyleWeight::Normal);
            draw_text(
                canvas,
                inner,
                window.name_input.text(),
                &ink,
                TextAlign::Left,
            );
        }
    }
    let preview_glyph = if window.preview_session.enabled {
        GLYPH_EYE
    } else {
        GLYPH_EYE_OFF
    };
    draw_glyph_button(
        canvas,
        style,
        layout.preview_toggle,
        preview_glyph,
        hover.preview,
        false,
        palette,
    );
    // Cancel pill.
    let cancel_rect = layout.cancel_button;
    if hover.cancel {
        canvas.fill_rounded_rect(cancel_rect, CornerRadii::uniform(8.0), palette.hover);
    }
    let cancel_style = style_text(style, 13.0, palette.ink, TextStyleWeight::Normal);
    draw_text(
        canvas,
        cancel_rect,
        "Cancel",
        &cancel_style,
        TextAlign::Center,
    );
    // Accept pill.
    let accept_rect = layout.accept_button;
    let fill = if hover.accept {
        palette.accent.with_alpha(0.85)
    } else {
        palette.accent
    };
    canvas.fill_rounded_rect(accept_rect, CornerRadii::uniform(8.0), fill);
    let accept_style = style_text(style, 13.0, PRIMARY_INK, TextStyleWeight::SemiBold);
    let label = window.accept_text();
    draw_text(
        canvas,
        accept_rect,
        &label,
        &accept_style,
        TextAlign::Center,
    );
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
    let width = (layout.surface.width - 60.0).clamp(240.0, 360.0);
    let height = 120.0;
    let panel = Rect::new(
        layout.surface.x + (layout.surface.width - width) / 2.0,
        layout.surface.y + (layout.surface.height - height) / 2.0,
        width,
        height,
    );
    canvas.fill_rounded_rect(panel, CornerRadii::uniform(12.0), palette.card_solid);
    canvas.stroke_rounded_rect(panel, CornerRadii::uniform(12.0), palette.hairline, 1.0);
    let message_style = style_text(style, 13.0, palette.ink, TextStyleWeight::Normal);
    draw_text(
        canvas,
        Rect::new(panel.x + 14.0, panel.y + 14.0, panel.width - 28.0, 52.0),
        &modal.message(),
        &message_style,
        TextAlign::Left,
    );
    let primary_label = match modal {
        Modal::Alert { .. } => "OK",
        Modal::ConfirmOverwrite { .. } => "Replace",
    };
    let primary_width = action_button_width(primary_label);
    let primary = Rect::new(
        panel.right() - 14.0 - primary_width,
        panel.bottom() - 14.0 - 28.0,
        primary_width,
        28.0,
    );
    canvas.fill_rounded_rect(
        primary,
        CornerRadii::uniform(8.0),
        if hover.modal_primary {
            palette.accent.with_alpha(0.85)
        } else {
            palette.accent
        },
    );
    let primary_style = style_text(style, 13.0, PRIMARY_INK, TextStyleWeight::SemiBold);
    draw_text(
        canvas,
        primary,
        primary_label,
        &primary_style,
        TextAlign::Center,
    );
    if matches!(modal, Modal::ConfirmOverwrite { .. }) {
        let cancel = Rect::new(
            primary.x - 8.0 - action_button_width("Cancel"),
            primary.y,
            action_button_width("Cancel"),
            28.0,
        );
        if hover.modal_secondary {
            canvas.fill_rounded_rect(cancel, CornerRadii::uniform(8.0), palette.hover);
        }
        let cancel_style = style_text(style, 13.0, palette.ink, TextStyleWeight::Normal);
        draw_text(canvas, cancel, "Cancel", &cancel_style, TextAlign::Center);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::field_reassign_with_default)]
    use super::*;
    use crate::chooser::ChooserMode;
    use crate::config::PortalSettings;
    use crate::window::{ChooserWindow, Focus};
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
        assert_eq!(layout.body.bottom(), 420.0 - 25.0 - 1.0 - 40.0);
        assert_eq!(layout.status.height, 25.0);
        assert_eq!(layout.action_bar.height, 40.0);
        assert_eq!(layout.places.width, 150.0);
        assert!(layout.back_button.x < layout.forward_button.x);
        assert!(layout.forward_button.x < layout.up_button.x);
        assert!(layout.hidden_button.x < layout.reload_button.x);
        assert!(layout.cancel_button.right() < layout.accept_button.x);
        assert!(layout.preview.is_none());
        assert_eq!(layout.columns.size_header.width, 72.0);
        assert_eq!(layout.columns.modified_header.width, 96.0);
        let row = layout.row_rect(0, 0.0);
        assert_eq!(row.y, layout.listing.y + COLUMN_HEADER_HEIGHT);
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
        let (_, _, _, edge_alpha) = pixel(
            &image,
            (row.x + 1.0) as usize,
            (row.y + row.height / 2.0) as usize,
        );
        assert_eq!(edge_alpha, 255, "accent edge is opaque");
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
        assert_eq!(pane.width, 260.0);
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
}
