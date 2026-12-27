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
use crate::{LIVE_INHERITED_FONT_SIZE, TextFieldPaint, TextInput, draw_text_input};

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
pub const COLUMN_SEPARATOR_HIT_WIDTH: f64 = 10.0;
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

/// One draggable separator between file-browser columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColumnResizeBoundary {
    NameSize,
    SizeModified,
    NameModified,
}

impl ColumnResizeBoundary {
    pub fn hit_id(self) -> u64 {
        match self {
            Self::NameSize => 500,
            Self::SizeModified => 501,
            Self::NameModified => 502,
        }
    }

    pub fn from_hit_id(id: u64) -> Option<Self> {
        match id {
            500 => Some(Self::NameSize),
            501 => Some(Self::SizeModified),
            502 => Some(Self::NameModified),
            _ => None,
        }
    }
}

/// Explicit widths for the resizable listing columns. The name column takes
/// whatever remains after the size and modified columns.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ColumnWidths {
    pub size: Option<f64>,
    pub modified: Option<f64>,
}

/// Active column-separator drag shared by Files and Portal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColumnResize {
    boundary: ColumnResizeBoundary,
    start_x: f64,
    start_name: f64,
    start_size: f64,
    start_modified: f64,
    min_name: f64,
    min_size: f64,
    min_modified: f64,
}

impl ColumnResize {
    #[allow(clippy::too_many_arguments)]
    pub fn begin(
        boundary: ColumnResizeBoundary,
        start_x: f64,
        name: f64,
        size: f64,
        modified: f64,
        mins: (f64, f64, f64),
    ) -> Option<Self> {
        let valid = match boundary {
            ColumnResizeBoundary::NameSize => size > 0.0,
            ColumnResizeBoundary::SizeModified => size > 0.0 && modified > 0.0,
            ColumnResizeBoundary::NameModified => size == 0.0 && modified > 0.0,
        };
        valid.then_some(Self {
            boundary,
            start_x,
            start_name: name,
            start_size: size,
            start_modified: modified,
            min_name: mins.0,
            min_size: mins.1,
            min_modified: mins.2,
        })
    }

    pub fn boundary(&self) -> ColumnResizeBoundary {
        self.boundary
    }

    /// Apply drag position `x` to `widths`, keeping both sides at their
    /// column-title minimums.
    pub fn update(&self, x: f64, widths: &mut ColumnWidths) -> bool {
        let split = |left: f64, right: f64, min_left: f64, min_right: f64| {
            let sum = left + right;
            let lower = min_left.min(sum);
            let upper = (sum - min_right).max(lower);
            let new_left = (left + (x - self.start_x)).clamp(lower, upper);
            (new_left, (sum - new_left).max(0.0))
        };
        match self.boundary {
            ColumnResizeBoundary::NameSize => {
                let (_, new_size) = split(
                    self.start_name,
                    self.start_size,
                    self.min_name,
                    self.min_size,
                );
                let changed = widths.size != Some(new_size);
                widths.size = Some(new_size);
                changed
            }
            ColumnResizeBoundary::SizeModified => {
                let (new_size, new_modified) = split(
                    self.start_size,
                    self.start_modified,
                    self.min_size,
                    self.min_modified,
                );
                let changed =
                    widths.size != Some(new_size) || widths.modified != Some(new_modified);
                widths.size = Some(new_size);
                widths.modified = Some(new_modified);
                changed
            }
            ColumnResizeBoundary::NameModified => {
                let (_, new_modified) = split(
                    self.start_name,
                    self.start_modified,
                    self.min_name,
                    self.min_modified,
                );
                let changed = widths.modified != Some(new_modified);
                widths.modified = Some(new_modified);
                changed
            }
        }
    }
}

/// Minimum widths that still show each visible column's title and sort caret.
pub fn column_min_widths(show_size: bool, show_modified: bool) -> (f64, f64, f64) {
    let name = column_header_title_width("name") + 34.0;
    let size = if show_size {
        column_header_title_width("size") + 35.0
    } else {
        0.0
    };
    let modified = if show_modified {
        column_header_title_width("modified") + 35.0
    } else {
        0.0
    };
    (name, size, modified)
}

/// Resolve listing column widths from measured defaults, minimums and saved
/// overrides, shrinking overridden fixed columns to keep the name minimum.
pub fn resolve_column_widths(
    listing_width: f64,
    defaults: (f64, f64, f64),
    mins: (f64, f64, f64),
    widths: ColumnWidths,
) -> (f64, f64, f64) {
    let (name_min, size_default, modified_default) = defaults;
    let (_, size_floor, modified_floor) = mins;
    let has_size = size_default > 0.0;
    let has_modified = modified_default > 0.0;
    let size_overridden = has_size && widths.size.is_some();
    let modified_overridden = has_modified && widths.modified.is_some();
    let mut size = if has_size {
        widths
            .size
            .map(|width| width.max(size_floor))
            .unwrap_or(size_default)
    } else {
        0.0
    };
    let mut modified = if has_modified {
        widths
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

/// Shared pointer hit rectangle for one column separator.
pub fn column_separator_hit_rect(header: Rect, body_height: f64, x: f64) -> Rect {
    let top = header.y + 4.0;
    let bottom = header.bottom() + body_height - 4.0;
    Rect::new(
        x - COLUMN_SEPARATOR_HIT_WIDTH / 2.0,
        top,
        COLUMN_SEPARATOR_HIT_WIDTH,
        (bottom - top).max(COLUMN_HEADER_HEIGHT),
    )
}

/// Shared separator hit regions in topmost-last order.
pub fn column_separator_hits(
    header: Rect,
    body_height: f64,
    size_x: Option<f64>,
    modified_x: Option<f64>,
) -> Vec<(u64, ColumnResizeBoundary, Rect)> {
    let mut out = Vec::new();
    let mut push = |boundary: ColumnResizeBoundary, x: f64| {
        out.push((
            boundary.hit_id(),
            boundary,
            column_separator_hit_rect(header, body_height, x),
        ));
    };
    match (size_x, modified_x) {
        (Some(size), Some(modified)) => {
            push(ColumnResizeBoundary::NameSize, size);
            push(ColumnResizeBoundary::SizeModified, modified);
        }
        (Some(size), None) => push(ColumnResizeBoundary::NameSize, size),
        (None, Some(modified)) => push(ColumnResizeBoundary::NameModified, modified),
        (None, None) => {}
    }
    out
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
    pub selection: Paint,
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
    draw_gtk_text_glow_with_colour(canvas, rect, text, style, align, None).0
}

fn draw_gtk_text_glow_with_colour(
    canvas: &Canvas,
    rect: Rect,
    text: &str,
    style: &TextStyle,
    align: TextAlign,
    glow: Option<Paint>,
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
    draw_places_rail_active(canvas, style, rail, places, scroll, hovered, None, palette)
}

/// Paint a scrollable places rail with an optional current/active row rendered
/// in selection-colour ink and glow, matching Files focused-row conventions.
#[allow(clippy::too_many_arguments)]
pub fn draw_places_rail_active(
    canvas: &Canvas,
    style: &UiStyle,
    rail: Rect,
    places: &[PlaceRow],
    scroll: f64,
    hovered: Option<usize>,
    active: Option<usize>,
    palette: PlacesPalette,
) -> Vec<(Rect, usize)> {
    let max_scroll = places_max_scroll(places.len(), rail.height);
    let scroll = scroll.clamp(0.0, max_scroll);
    let mut hits = Vec::new();
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(rail.x, rail.y, rail.width.max(0.0), rail.height.max(0.0));
    cr.clip();
    for (index, place) in places.iter().enumerate() {
        let row = place_row_rect(rail, index, scroll);
        if row.bottom() < rail.y || row.y > rail.bottom() {
            continue;
        }
        let is_active = active == Some(index);
        let is_hovered = hovered == Some(index);
        let ink = if is_active {
            palette.selection
        } else {
            palette.ink
        };
        let icon = if is_active {
            palette.selection
        } else {
            palette.icon
        };
        let glow_colour = if is_active {
            Some(palette.selection)
        } else if is_hovered {
            Some(HOVER_GLOW_COLOUR)
        } else {
            None
        };
        if let Some(glow_colour) = glow_colour {
            let glyph_style =
                style_text(style, palette.font_size, glow_colour, TextStyleWeight::Bold);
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
                glow_colour,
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
            icon,
        );
        let label = Rect::new(row.x + 32.0, row.y + 4.0, 103.0, 18.0);
        let label_style = style_text(style, palette.font_size, ink, TextStyleWeight::Normal);
        let _ = draw_gtk_text_glow_with_colour(
            canvas,
            label,
            &place.label,
            &label_style,
            TextAlign::Left,
            glow_colour,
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

/// Shared borderless single-line text field used by Files and Portal path
/// edits, inline file renames and Save As name entries.
#[allow(clippy::too_many_arguments)]
pub fn draw_text_field(
    canvas: &Canvas,
    rect: Rect,
    input: &TextInput,
    text_style: &TextStyle,
    placeholder: Option<&str>,
    focused: bool,
    caret_opacity: f64,
    caret_colour: Paint,
    selection_colour: Paint,
) -> f64 {
    draw_text_input(
        canvas,
        input,
        &TextFieldPaint {
            text_style,
            inner: rect,
            placeholder,
            placeholder_colour: text_style.colour.with_alpha(0.55),
            focused,
            caret_visible: true,
            caret_opacity,
            caret_colour,
            selection_colour,
        },
    )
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
