//! Shared file-browser chrome, column header, place-rail and row-glow
//! components used by Files and the portal chooser.

use std::sync::OnceLock;

use tinshell_draw::{
    Canvas, CornerRadii, GskShadow, LayoutMetrics, Paint, Rect, TextStyle, TextStyleWeight,
};

use crate::glow::{self, HOVER_GLOW_BLUR, HOVER_GLOW_COLOUR};
use crate::pango::Layout;
use crate::style::UiStyle;
use crate::text::{TextAlign, style_text};
use crate::{LIVE_INHERITED_FONT_SIZE, TextCaretSpec, TextInput, draw_text_caret_and_selection};

/// Listing row height in logical pixels.
pub const ROW_HEIGHT: f64 = 46.0;
/// Column header height in logical pixels.
pub const COLUMN_HEADER_HEIGHT: f64 = 30.0;
pub const COLUMN_TITLE_HEIGHT: f64 = 30.0;
pub const COLUMN_TITLE_PAD_Y: f64 = 3.0;
pub const COLUMN_TITLE_PAD_X: f64 = 6.0;
pub const COLUMN_INDICATOR_WIDTH: f64 = 12.0;
pub const COLUMN_INDICATOR_GAP: f64 = 3.0;
pub const CELL_PAD_X: f64 = 6.0;
pub const CELL_PAD_Y: f64 = 8.0;
pub const CELL_BORDER_LEFT: f64 = 1.0;
pub const GRAB_RESERVE: f64 = 8.0;
pub const PANED_HANDLE_STRIP: f64 = 9.0;
pub const COLUMN_SEPARATOR_INK: Paint = Paint::new(1.0, 1.0, 1.0, 0.12);
pub const SORT_CARET_INK: Paint = Paint::new(166.0 / 255.0, 166.0 / 255.0, 166.0 / 255.0, 1.0);
pub const SORT_CARET_HALF_WIDTH: f64 = 4.0;
pub const SORT_CARET_HALF_HEIGHT: f64 = 2.5;
pub const WINDOW_RADIUS: f64 = 12.0;
pub const PLACE_ROW_STRIDE: f64 = 28.0;
pub const PLACE_ROW_HEIGHT: f64 = 26.0;
pub const HEADER_TITLE_FONT_SIZE: f64 = LIVE_INHERITED_FONT_SIZE * 0.9;
pub const HEADER_BASELINE_NUDGE: f64 = 0.25;

/// Sortable file-browser column identity shared by Files and Portal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColumnKey {
    Name,
    Size,
    Modified,
}

/// One column header cell in the shared header painter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColumnHeaderCell {
    pub key: ColumnKey,
    pub title: &'static str,
    pub cell: Rect,
    pub first: bool,
}

/// Active sort state and hovered column for shared header painting.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ColumnHeaderState {
    pub sorted: Option<ColumnKey>,
    pub ascending: bool,
    pub hovered: Option<ColumnKey>,
}

/// Row listing highlight state shared by Files and Portal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowHighlight {
    None,
    Selected,
    Hovered,
    DropHover,
}

impl RowHighlight {
    pub fn glow_colour(self, selection: Paint) -> Option<Paint> {
        match self {
            Self::Selected => Some(Paint::new(selection.r, selection.g, selection.b, 1.0)),
            Self::Hovered | Self::DropHover => Some(HOVER_GLOW_COLOUR),
            Self::None => None,
        }
    }

    pub fn glow_opacity(self, drop_pulse_alpha: f64) -> f64 {
        match self {
            Self::DropHover => drop_pulse_alpha.clamp(0.0, 1.0),
            Self::None | Self::Selected | Self::Hovered => 1.0,
        }
    }

    pub fn name_colour(self, ink: Paint, selection: Paint) -> Paint {
        match self {
            Self::Selected => Paint::new(selection.r, selection.g, selection.b, 1.0),
            Self::None | Self::Hovered | Self::DropHover => ink,
        }
    }

    pub fn meta_colour(self, text: Paint, selection: Paint) -> Paint {
        match self {
            Self::Selected => Paint::new(selection.r, selection.g, selection.b, 1.0),
            Self::None | Self::Hovered | Self::DropHover => text,
        }
    }
}

/// One place row in a file-browser rail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaceRow {
    pub label: String,
    pub glyph: String,
}

/// Colours for a shared places rail.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlacesPalette {
    pub ink: Paint,
    pub icon: Paint,
    pub hover: Paint,
    pub hairline: Paint,
    pub font_size: f64,
}

/// Paint the shared card window shadow, card fill and rounded corners.
pub fn draw_card_window_chrome(canvas: &Canvas, rect: Rect, card: Paint, square_corners: bool) {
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

/// Paint the shared card outline border.
pub fn draw_card_window_outline(canvas: &Canvas, rect: Rect, square_corners: bool) {
    let radius = if square_corners { 0.0 } else { WINDOW_RADIUS };
    canvas.fill_gsk_border(
        rect,
        CornerRadii::uniform(radius),
        1.0,
        Paint::new(1.0, 1.0, 1.0, 0.07),
    );
}

/// Row rectangle for one visible file index.
pub fn file_row_rect(listing: Rect, index: usize, scroll: f64) -> Rect {
    Rect::new(
        listing.x + 2.0,
        listing.y + COLUMN_HEADER_HEIGHT + index as f64 * ROW_HEIGHT - scroll,
        (listing.width - 4.0).max(0.0),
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

fn text_layout_for(
    canvas: &Canvas,
    style: &UiStyle,
    size: f64,
    colour: Paint,
    weight: TextStyleWeight,
    text: &str,
) -> (Layout, LayoutMetrics) {
    let mut text_style = style_text(style, size, colour, weight);
    text_style.family = style.font_family.clone();
    let layout = canvas.pango_layout_logical(text, &text_style);
    let metrics = canvas.layout_metrics(&layout);
    (layout, metrics)
}

fn text_width_for(style: &UiStyle, size: f64, text: &str, weight: TextStyleWeight) -> f64 {
    measure_canvas(|canvas| {
        let (_, metrics) = text_layout_for(
            canvas,
            style,
            size,
            Paint::new(1.0, 1.0, 1.0, 1.0),
            weight,
            text,
        );
        metrics.logical_width.ceil()
    })
}

/// Shared bold header title width with a one-time cache.
pub fn column_header_title_width(title: &str) -> f64 {
    static WIDTHS: OnceLock<(f64, f64, f64)> = OnceLock::new();
    let style = UiStyle::builtin();
    let widths = WIDTHS.get_or_init(|| {
        (
            text_width_for(
                &style,
                HEADER_TITLE_FONT_SIZE,
                "name",
                TextStyleWeight::Bold,
            ),
            text_width_for(
                &style,
                HEADER_TITLE_FONT_SIZE,
                "size",
                TextStyleWeight::Bold,
            ),
            text_width_for(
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

/// Centred column title x clamped to the cell padding.
pub fn column_title_x(cell: Rect, first: bool, text_width: f64) -> f64 {
    let border = if first { 0.0 } else { CELL_BORDER_LEFT };
    let min_x = cell.x + border + COLUMN_TITLE_PAD_X;
    let max_x = (cell.right() - COLUMN_TITLE_PAD_X - text_width).max(min_x);
    let centered = (cell.x + (cell.width - text_width) / 2.0).floor();
    centered.clamp(min_x, max_x)
}

/// Sort caret rectangle beside the active column title.
pub fn column_indicator_rect(cell: Rect, first: bool, title_width: f64) -> Rect {
    let title_x = column_title_x(cell, first, title_width);
    Rect::new(
        title_x + title_width + COLUMN_INDICATOR_GAP,
        cell.y + COLUMN_TITLE_PAD_Y,
        COLUMN_INDICATOR_WIDTH,
        (COLUMN_TITLE_HEIGHT - 2.0 * COLUMN_TITLE_PAD_Y).max(0.0),
    )
}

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
    cr.set_source_rgba(
        SORT_CARET_INK.r,
        SORT_CARET_INK.g,
        SORT_CARET_INK.b,
        SORT_CARET_INK.a,
    );
    let _ = cr.fill();
    let _ = cr.restore();
}

/// Paint the shared file column headers with hover glow and sort caret.
pub fn draw_column_headers(
    canvas: &Canvas,
    style: &UiStyle,
    cells: &[ColumnHeaderCell],
    state: ColumnHeaderState,
    header_ink: Paint,
    ink: Paint,
) {
    let Some(first) = cells.first() else {
        return;
    };
    let mut header_rect = first.cell;
    for cell in cells.iter().skip(1) {
        header_rect.x = header_rect.x.min(cell.cell.x);
        header_rect.y = header_rect.y.min(cell.cell.y);
        let right = header_rect.right().max(cell.cell.right());
        let bottom = header_rect.bottom().max(cell.cell.bottom());
        header_rect.width = right - header_rect.x;
        header_rect.height = bottom - header_rect.y;
    }
    let cr = canvas.context();
    let _ = cr.save();
    let header_clip = glow::glow_clip_rect(header_rect, HOVER_GLOW_BLUR);
    cr.rectangle(
        header_clip.x,
        header_clip.y,
        header_clip.width.max(0.0),
        header_clip.height.max(0.0),
    );
    cr.clip();
    for cell in cells {
        let indicator =
            column_indicator_rect(cell.cell, cell.first, column_header_title_width(cell.title));
        let border = if cell.first { 0.0 } else { CELL_BORDER_LEFT };
        let label = Rect::new(
            cell.cell.x + border + COLUMN_TITLE_PAD_X,
            cell.cell.y + COLUMN_TITLE_PAD_Y,
            (cell.cell.width - border - 2.0 * COLUMN_TITLE_PAD_X).max(0.0),
            (COLUMN_TITLE_HEIGHT - 2.0 * COLUMN_TITLE_PAD_Y).max(0.0),
        );
        let hovered = state.hovered == Some(cell.key);
        let sorted = state.sorted == Some(cell.key);
        let colour = if hovered || sorted { ink } else { header_ink };
        let (layout, metrics) = text_layout_for(
            canvas,
            style,
            HEADER_TITLE_FONT_SIZE,
            colour,
            TextStyleWeight::Bold,
            cell.title,
        );
        let y = label.y + ((label.height - metrics.logical_height.ceil()) * 0.5).floor()
            - HEADER_BASELINE_NUDGE;
        let title_width = column_header_title_width(cell.title);
        let title_x = column_title_x(cell.cell, cell.first, title_width);
        if hovered {
            let (glow_layout, glow_metrics) = text_layout_for(
                canvas,
                style,
                HEADER_TITLE_FONT_SIZE,
                HOVER_GLOW_COLOUR,
                TextStyleWeight::Bold,
                cell.title,
            );
            glow::draw_text_glow(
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
        cr.rectangle(
            cell.cell.x,
            cell.cell.y,
            cell.cell.width.max(0.0),
            cell.cell.height.max(0.0),
        );
        cr.clip();
        draw_layout_hclip(canvas, title_x, y, &layout);
        if sorted {
            draw_sort_indicator(canvas, indicator, state.ascending);
        }
        let _ = cr.restore();
    }
    let _ = cr.restore();
}

/// Paint vertical separators between file columns.
pub fn draw_column_separators(canvas: &Canvas, header: Rect, body_height: f64, boundaries: &[f64]) {
    let top = header.y + 4.0;
    let bottom = header.bottom() + body_height - 4.0;
    if bottom <= top {
        return;
    }
    for x in boundaries {
        canvas.fill_rect(
            Rect::new(x.floor(), top, 1.0, bottom - top),
            COLUMN_SEPARATOR_INK,
        );
    }
}

/// Paint the glow behind selected and hovered row text.
#[allow(clippy::too_many_arguments)]
pub fn draw_row_glow(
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
    glow::draw_text_glow(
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
        glow::draw_text_glow(canvas, layout, x, y, metrics, colour, HOVER_GLOW_BLUR);
    }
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

/// Place row rectangle in a places rail.
pub fn place_row_rect(rail: Rect, index: usize, scroll: f64) -> Rect {
    Rect::new(
        rail.x + 4.0,
        rail.y + 1.0 + index as f64 * PLACE_ROW_STRIDE - scroll,
        (rail.width - 9.0).max(0.0),
        PLACE_ROW_HEIGHT,
    )
}

pub fn places_content_height(count: usize) -> f64 {
    count as f64 * PLACE_ROW_STRIDE
}

pub fn places_max_scroll(count: usize, rail_height: f64) -> f64 {
    (places_content_height(count) - rail_height.max(0.0)).max(0.0)
}

fn draw_gtk_text(
    canvas: &Canvas,
    rect: Rect,
    text: &str,
    style: &TextStyle,
    align: TextAlign,
) -> LayoutMetrics {
    draw_gtk_text_glow(canvas, rect, text, style, align, false).0
}

fn draw_gtk_text_glow(
    canvas: &Canvas,
    rect: Rect,
    text: &str,
    style: &TextStyle,
    align: TextAlign,
    glow: bool,
) -> (LayoutMetrics, Layout) {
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
    if glow {
        glow::draw_text_glow(
            canvas,
            &layout,
            x,
            y,
            &metrics,
            HOVER_GLOW_COLOUR,
            HOVER_GLOW_BLUR,
        );
    }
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
    (metrics, layout)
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

/// Paint a scrollable places rail and return visible row hit rectangles.
pub fn draw_places_rail(
    canvas: &Canvas,
    style: &UiStyle,
    rail: Rect,
    places: &[PlaceRow],
    scroll: f64,
    hovered: Option<usize>,
    palette: PlacesPalette,
) -> Vec<(Rect, usize)> {
    let max_scroll = places_max_scroll(places.len(), rail.height);
    let scroll = scroll.clamp(0.0, max_scroll);
    let mut hits = Vec::new();
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(rail.x, rail.y, rail.width.max(0.0), rail.height.max(0.0));
    cr.clip();
    let label_style = style_text(
        style,
        palette.font_size,
        palette.ink,
        TextStyleWeight::Normal,
    );
    for (index, place) in places.iter().enumerate() {
        let row = place_row_rect(rail, index, scroll);
        if row.bottom() < rail.y || row.y > rail.bottom() {
            continue;
        }
        let is_hovered = hovered == Some(index);
        if is_hovered {
            let glyph_style = style_text(
                style,
                palette.font_size,
                HOVER_GLOW_COLOUR,
                TextStyleWeight::Bold,
            );
            let glyph_layout = canvas.pango_layout_logical(&place.glyph, &glyph_style);
            let glyph_metrics = canvas.layout_metrics(&glyph_layout);
            let glyph_x = ((row.x + 11.0) - glyph_metrics.ink_x).round();
            let (_, pixel_h) = canvas.layout_pixel_size(&glyph_layout);
            let glyph_y = row.y + 4.0 + ((18.0 - f64::from(pixel_h)).max(0.0) / 2.0).floor();
            glow::draw_text_glow(
                canvas,
                &glyph_layout,
                glyph_x,
                glyph_y,
                &glyph_metrics,
                HOVER_GLOW_COLOUR,
                HOVER_GLOW_BLUR,
            );
        }
        draw_place_glyph(
            canvas,
            row.x + 11.0,
            row.y + 4.0,
            18.0,
            &place.glyph,
            palette.font_size,
            palette.icon,
        );
        let label = Rect::new(row.x + 32.0, row.y + 4.0, 103.0, 18.0);
        let _ = draw_gtk_text_glow(
            canvas,
            label,
            &place.label,
            &label_style,
            TextAlign::Left,
            is_hovered,
        );
        hits.push((row, index));
    }
    let _ = cr.restore();
    if places_content_height(places.len()) > rail.height && max_scroll > 0.0 {
        let track = Rect::new(rail.x + rail.width - 4.0, rail.y, 2.0, rail.height);
        let length = (track.height * rail.height / places_content_height(places.len()))
            .floor()
            .max(2.0)
            .min(track.height);
        let travel = (track.height - length).max(0.0);
        let offset = ((scroll / max_scroll) * travel).floor();
        crate::scroll::draw_overlay_scrollbar(
            canvas,
            Rect::new(track.x, track.y + offset, track.width, length),
            false,
        );
    }
    hits
}

/// Shared rounded action button used by chooser Cancel/Confirm/Open/Save.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActionButtonPalette {
    pub ink: Paint,
    pub muted: Paint,
    pub accent: Paint,
    pub hover: Paint,
    pub primary_ink: Paint,
    pub font_size: f64,
}

#[allow(clippy::too_many_arguments)]
pub fn draw_action_button(
    canvas: &Canvas,
    style: &UiStyle,
    rect: Rect,
    label: &str,
    primary: bool,
    hovered: bool,
    enabled: bool,
    palette: ActionButtonPalette,
) {
    let fill = if primary {
        if !enabled {
            palette.muted
        } else if hovered {
            palette.accent.with_alpha(0.85)
        } else {
            palette.accent
        }
    } else if hovered {
        palette.hover
    } else {
        palette.ink.with_alpha(0.1)
    };
    canvas.fill_rounded_rect_masked(rect, CornerRadii::uniform(8.0), fill);
    let colour = if primary {
        if enabled {
            palette.primary_ink
        } else {
            palette.muted
        }
    } else {
        palette.ink
    };
    let weight = if primary {
        TextStyleWeight::SemiBold
    } else {
        TextStyleWeight::Bold
    };
    let label_style = style_text(style, palette.font_size, colour, weight);
    draw_gtk_text(canvas, rect, label, &label_style, TextAlign::Center);
}

/// Shared single-line text field used by chooser path and save-name entries.
#[allow(clippy::too_many_arguments)]
pub fn draw_text_field(
    canvas: &Canvas,
    style: &UiStyle,
    rect: Rect,
    input: &TextInput,
    placeholder: Option<&str>,
    focused: bool,
    border: Paint,
    ink: Paint,
    accent: Paint,
    selection_colour: Paint,
    font_size: f64,
    radius: f64,
) {
    canvas.fill_gsk_border(rect, CornerRadii::uniform(radius), 1.0, border);
    let inner = Rect::new(
        rect.x + 9.0,
        rect.y,
        (rect.width - 18.0).max(0.0),
        rect.height,
    );
    let text = input.text();
    let text_style = style_text(style, font_size, ink, TextStyleWeight::Normal);
    if text.is_empty() {
        if let Some(hint) = placeholder {
            let hint_style = style_text(
                style,
                font_size,
                ink.with_alpha(0.55),
                TextStyleWeight::Normal,
            );
            let hint_layout = canvas.pango_layout_logical(hint, &hint_style);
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
        }
        draw_text_caret_and_selection(
            canvas,
            &TextCaretSpec {
                text: "",
                style: &text_style,
                inner,
                cursor: 0,
                selection: None,
                scroll: 0.0,
                focused,
                caret_visible: true,
                caret_colour: accent,
                selection_colour,
            },
        );
        return;
    }
    let layout = canvas.pango_layout_logical(text, &text_style);
    let metrics = canvas.layout_metrics(&layout);
    let cursor = input.cursor();
    let prefix: String = text.chars().take(cursor).collect();
    let prefix_layout = canvas.pango_layout_logical(&prefix, &text_style);
    let cursor_x = canvas.layout_metrics(&prefix_layout).logical_width;
    let scroll = crate::entry_scroll_offset(metrics.logical_width, inner.width, cursor_x);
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
            &layout,
        );
    } else {
        canvas.draw_layout(inner.x - scroll, y, &layout);
    }
    draw_text_caret_and_selection(
        canvas,
        &TextCaretSpec {
            text,
            style: &text_style,
            inner,
            cursor,
            selection: input.selection(),
            scroll,
            focused,
            caret_visible: true,
            caret_colour: accent,
            selection_colour,
        },
    );
    let _ = cr.restore();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_row_highlight_uses_selection_blue_and_white_hover_glow() {
        let selection = Paint::from_rgb8(138, 181, 247, 0.35);
        let ink = Paint::from_rgb8(230, 230, 230, 1.0);
        let text = ink.with_alpha(0.65);
        assert_eq!(
            RowHighlight::Selected.name_colour(ink, selection),
            Paint::new(selection.r, selection.g, selection.b, 1.0)
        );
        assert_eq!(
            RowHighlight::Selected.meta_colour(text, selection),
            Paint::new(selection.r, selection.g, selection.b, 1.0)
        );
        assert_eq!(RowHighlight::Hovered.name_colour(ink, selection), ink);
        assert_eq!(
            RowHighlight::Hovered.glow_colour(selection),
            Some(HOVER_GLOW_COLOUR)
        );
        assert_eq!(RowHighlight::DropHover.glow_opacity(0.4), 0.4);
    }

    #[test]
    fn shared_places_and_column_geometry_match_file_browser_rows() {
        let rail = Rect::new(0.0, 48.0, 150.0, 200.0);
        let first = place_row_rect(rail, 0, 0.0);
        assert_eq!(first, Rect::new(4.0, 49.0, 141.0, PLACE_ROW_HEIGHT));
        assert_eq!(places_content_height(10), 280.0);
        assert_eq!(places_max_scroll(10, 200.0), 80.0);
        let listing = Rect::new(0.0, 40.0, 300.0, 200.0);
        assert_eq!(file_row_rect(listing, 2, 10.0).y, 40.0 + 30.0 + 92.0 - 10.0);
        let cell = Rect::new(10.0, 20.0, 120.0, 30.0);
        let title_width = column_header_title_width("name");
        assert!(column_title_x(cell, true, title_width) >= cell.x + COLUMN_TITLE_PAD_X);
        assert!(column_indicator_rect(cell, true, title_width).x >= cell.x);
    }
}
