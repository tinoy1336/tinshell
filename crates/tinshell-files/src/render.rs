//! Deterministic Cairo/Pango drawing for the file browser.

use tinshell_draw::{
    Canvas, CornerRadii, GskShadow, LayoutMetrics, Paint, Rect, TextStyle, TextStyleWeight,
};
use tinshell_ui::headless::{HeadlessSurface, RenderTarget, UiError};
use tinshell_ui::image::{fit_rect, paint_image};
use tinshell_ui::pango::Layout;
use tinshell_ui::{CursorRole, HitMap, HitRegion, LIVE_INHERITED_FONT_SIZE, UiStyle, WidgetId};

use crate::browser::{
    BreadcrumbMenu, BrowserControl, BrowserWindow, COLUMN_HEADER_HEIGHT, HEADER_HEIGHT, ROW_HEIGHT,
    STATUS_HEIGHT, STATUS_SEPARATOR,
};
use crate::fs::{DirEntry, SortKey, glyph_for, listing_modified_text, listing_size_text};
use crate::preview::{PreviewContent, PreviewMode, PreviewView};
use crate::style::FilesStyle;

const HEADER_PAD_SIDE: f64 = 6.0;
const HEADER_PAD_TOP: f64 = 6.0;
const HEADER_CONTENT_HEIGHT: f64 = 34.0;
const CONTROL_WIDTH: f64 = 32.0;
const CONTROL_HEIGHT: f64 = 34.0;
const CONTROL_PAD_X: f64 = 6.0;
const CONTROL_PAD_Y: f64 = 3.0;
const CONTROL_CONTENT_WIDTH: f64 = 20.0;
const CONTROL_CONTENT_HEIGHT: f64 = 28.0;
const CONTROL_GAP: f64 = 2.0;
const CONTROL_GLYPH_SIZE: f64 = 14.0;
const PATH_FONT_SIZE: f64 = 13.0;
const PATH_PAD_X: f64 = 8.0;
const PATH_PAD_Y: f64 = 3.0;
const PATH_CONTENT_HEIGHT: f64 = 28.0;
const SEPARATOR_FONT_SIZE: f64 = 11.0;
const ENTRY_PAD_X: f64 = 8.0;
const ENTRY_PAD_Y: f64 = 3.0;
const HEADER_TITLE_FONT_SIZE: f64 = LIVE_INHERITED_FONT_SIZE * 0.9;
const HEADER_BASELINE_NUDGE: f64 = 0.25;
const COLUMN_TITLE_HEIGHT: f64 = 30.0;
const COLUMN_TITLE_PAD_Y: f64 = 3.0;
const COLUMN_TITLE_PAD_X: f64 = 6.0;
const COLUMN_TITLE_SPACING: f64 = 6.0;
const COLUMN_INDICATOR_WIDTH: f64 = 16.0;
const HEADER_BUTTON_EXTRA: f64 = 35.0;
const META_CELL_EXTRA: f64 = 13.0;
const CELL_PAD_X: f64 = 6.0;
const CELL_PAD_Y: f64 = 8.0;
const CELL_BORDER_LEFT: f64 = 1.0;
const CELL_SPACING: f64 = 10.0;
const GRAB_RESERVE: f64 = 8.0;
const PANED_HANDLE_STRIP: f64 = 9.0;
const DIVIDER_HIT_WIDTH: f64 = 12.0;
const COLUMN_SEPARATOR_HIT_WIDTH: f64 = 10.0;
const HOVER_GLOW_BLUR: f64 = 10.0;
const HOVER_GLOW_COLOUR: Paint = Paint::new(1.0, 1.0, 1.0, 0.9);
const COLUMN_SEPARATOR_INK: Paint = Paint::new(1.0, 1.0, 1.0, 0.12);
const GAUSSIAN_SCALE: f64 = 1.879_971_205_973_250_4;
const STATUS_FONT_SIZE: f64 = 12.0;
const STATUS_PAD_SIDE: f64 = 10.0;
const STATUS_PAD_TOP: f64 = 4.0;
const STATUS_CONTENT_HEIGHT: f64 = 16.0;
const TOOLTIP_FONT_SIZE: f64 = 11.0;
const TOOLTIP_PAD_X: f64 = 6.0;
const TOOLTIP_PAD_Y: f64 = 3.0;
const TOOLTIP_GAP: f64 = 6.0;
const TOOLTIP_FILL: Paint = Paint::new(10.0 / 255.0, 12.0 / 255.0, 17.0 / 255.0, 0.94);
const TOOLTIP_BORDER: Paint = Paint::new(1.0, 1.0, 1.0, 0.14);
pub const BREADCRUMB_MENU_ROW_HEIGHT: f64 = 24.0;
const BREADCRUMB_MENU_FONT_SIZE: f64 = 12.0;
const BREADCRUMB_MENU_PAD_X: f64 = 8.0;
const BREADCRUMB_MENU_PAD_Y: f64 = 4.0;
const BREADCRUMB_MENU_GAP: f64 = 4.0;
const BREADCRUMB_MENU_MIN_WIDTH: f64 = 96.0;
const BREADCRUMB_MENU_MAX_WIDTH: f64 = 260.0;
const BREADCRUMB_MENU_MAX_HEIGHT: f64 = 240.0;
pub const BREADCRUMB_MENU_HIT_ID: u64 = 14;
pub const BREADCRUMB_ROW_HIT_BASE: u64 = 10_000;
const BREADCRUMB_MENU_FILL: Paint = Paint::new(10.0 / 255.0, 12.0 / 255.0, 17.0 / 255.0, 0.96);
const BREADCRUMB_MENU_BORDER: Paint = Paint::new(1.0, 1.0, 1.0, 0.14);
const EMPTY_FONT_SIZE: f64 = 14.0;
const PANE_SPACING: f64 = 6.0;
const PANE_DETAILS_PAD_X: f64 = 10.0;
const PANE_DETAILS_COLUMN_SPACING: f64 = 10.0;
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
    pub label: String,
    pub target: String,
    pub current: bool,
    pub rect: Rect,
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
    pub rows: Vec<BreadcrumbMenuRowLayout>,
    pub content_height: f64,
    pub viewport_height: f64,
    pub max_scroll: f64,
    pub scroll_offset: f64,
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
}

/// Preview pane geometry.
#[derive(Debug, Clone, PartialEq)]
pub struct PreviewLayout {
    pub pane: Rect,
    pub inner: Rect,
    pub view: Rect,
    pub caption: Option<Rect>,
    pub details: Option<Rect>,
    pub details_content: Option<Rect>,
    pub details_content_height: f64,
    pub details_scroll_offset: f64,
    pub details_row_height: f64,
    pub details_label_width: f64,
    pub details_value_x: f64,
    pub placeholder_glyph_ink: Option<Rect>,
    pub placeholder_label_ink: Option<Rect>,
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
        let y = (content.y - self.details_scroll_offset).round() + index as f64 * step;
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
        for placement in &self.controls {
            map.push(HitRegion::new(WidgetId(placement.control.id()), placement.rect).focusable());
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
            for (index, segment) in self.segments.iter().enumerate() {
                if segment.rect.right() > self.path_area.x
                    && segment.rect.x < self.path_area.right()
                {
                    let clipped = Rect::new(
                        segment.rect.x.max(self.path_area.x),
                        segment.rect.y,
                        (segment.rect.right().min(self.path_area.right())
                            - segment.rect.x.max(self.path_area.x))
                        .max(0.0),
                        segment.rect.height,
                    );
                    map.push(HitRegion::new(WidgetId(100 + index as u64), clipped).focusable());
                }
            }
        } else {
            map.push(HitRegion::new(WidgetId(9), self.path_area).focusable());
        }
        if let Some(list) = self.list
            && !window.rows.is_empty()
        {
            map.push(HitRegion::new(WidgetId(10), list).scrollable());
            if let Some(columns) = &self.columns {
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
            for index in self.visible_row_range(window) {
                let row = row_rect(list, index, window.scroll.offset);
                map.push(HitRegion::new(WidgetId(1000 + index as u64), row));
            }
        }
        if let Some(columns) = &self.columns {
            let mut push_separator = |id: u64, x: f64| {
                let rect = Rect::new(
                    x - COLUMN_SEPARATOR_HIT_WIDTH / 2.0,
                    columns.header.y,
                    COLUMN_SEPARATOR_HIT_WIDTH,
                    COLUMN_HEADER_HEIGHT,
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
        map.push(HitRegion::new(WidgetId(11), self.status));
        if let Some(name) = self.status_name {
            map.push(HitRegion::new(WidgetId(12), name).focusable());
        }
        if let Some(menu) = &self.breadcrumb_menu {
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
        }
        map
    }

    fn visible_row_range(&self, window: &BrowserWindow) -> std::ops::Range<usize> {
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

fn text_layout(
    canvas: &Canvas,
    style: &UiStyle,
    size: f64,
    colour: Paint,
    weight: TextStyleWeight,
    text: &str,
) -> (Layout, LayoutMetrics) {
    let mut text_style = TextStyle::new(size, colour);
    text_style.family = style.font_family.clone();
    text_style.weight = weight;
    let layout = canvas.pango_layout_logical(text, &text_style);
    let metrics = canvas.layout_metrics(&layout);
    (layout, metrics)
}

fn styled_layout(
    canvas: &Canvas,
    style: &UiStyle,
    text: &str,
    spec: LayoutSpec,
) -> (Layout, LayoutMetrics) {
    let mut text_style = TextStyle::new(spec.size, spec.colour);
    text_style.family = style.font_family.clone();
    text_style.weight = spec.weight;
    text_style.wrap_width = spec.wrap_width;
    text_style.ellipsize = spec.ellipsize;
    let layout = canvas.pango_layout_logical(text, &text_style);
    let metrics = canvas.layout_metrics(&layout);
    (layout, metrics)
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
    let pixel_width = metrics.logical_width.ceil();
    let pixel_height = metrics.logical_height.ceil();
    let x = rect.x + ((rect.width - pixel_width) * xalign).floor();
    let y = rect.y + ((rect.height - pixel_height) * yalign).floor();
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

/// Gsk draws text shadows as a blurred logical-resolution glyph node.
fn draw_text_shadow(
    canvas: &Canvas,
    layout: &Layout,
    x: f64,
    y: f64,
    metrics: &LayoutMetrics,
    shadow: Paint,
    blur: f64,
) {
    if shadow.a <= 0.0 {
        return;
    }
    let cr = canvas.context();
    let radius = blur as i32;
    let clip_radius = (0.5 * blur * GAUSSIAN_SCALE * 1.5 + 0.5).floor();
    let child_x = x + metrics.ink_x;
    let child_y = y + metrics.ink_y;
    let child_w = metrics.ink_width;
    let child_h = metrics.ink_height;
    let origin_x = child_x - clip_radius;
    let origin_y = child_y - clip_radius;
    let bounds_w = child_w + clip_radius * 2.0;
    let bounds_h = child_h + clip_radius * 2.0;
    let width = bounds_w.ceil().max(1.0) as i32;
    let height = bounds_h.ceil().max(1.0) as i32;
    let mut surface = match cairo::ImageSurface::create(cairo::Format::ARgb32, width, height) {
        Ok(surface) => surface,
        Err(_) => return,
    };
    surface.set_device_offset(-origin_x, -origin_y);
    {
        let Ok(mask_cr) = cairo::Context::new(&surface) else {
            return;
        };
        mask_cr.translate(x, y);
        tinshell_ui::pangocairo::functions::show_layout(&mask_cr, layout);
    }
    surface.flush();
    if radius > 1 {
        let width_px = width as usize;
        let height_px = height as usize;
        let blur_radius = ((0.5 * radius as f64).ceil().max(1.0)) as usize;
        if let Ok(mut data) = surface.data() {
            blur_argb32(&mut data, width_px, height_px, blur_radius, 3);
        }
        surface.mark_dirty();
    }
    let _ = cr.save();
    let _ = cr.set_source_surface(&surface, 0.0, 0.0);
    cr.new_path();
    cr.rectangle(origin_x, origin_y, bounds_w, bounds_h);
    let _ = cr.fill();
    let _ = cr.restore();
}

fn blur_argb32(buffer: &mut [u8], width: usize, height: usize, radius: usize, iterations: usize) {
    if width == 0 || height == 0 {
        return;
    }
    let kernel = 2 * radius + 1;
    let stride = width * 4;
    let mut tmp = vec![0u8; stride * height];
    for _ in 0..iterations {
        for y in 0..height {
            let row = y * stride;
            for x in 0..width {
                let mut sum = [0usize; 4];
                for i in 0..kernel {
                    let sx = (x + i).saturating_sub(radius).min(width - 1);
                    let offset = row + sx * 4;
                    for c in 0..4 {
                        sum[c] += usize::from(buffer[offset + c]);
                    }
                }
                let dest = row + x * 4;
                for c in 0..4 {
                    tmp[dest + c] = (sum[c] / kernel) as u8;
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
                let dest = y * stride + x * 4;
                for c in 0..4 {
                    buffer[dest + c] = (sum[c] / kernel) as u8;
                }
            }
        }
    }
}

fn text_width(style: &UiStyle, size: f64, text: &str, weight: TextStyleWeight) -> f64 {
    measure_canvas(|canvas| {
        let (_, metrics) = text_layout(
            canvas,
            style,
            size,
            Paint::new(1.0, 1.0, 1.0, 1.0),
            weight,
            text,
        );
        natural_width(&metrics)
    })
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
    let style = UiStyle::builtin();
    let visible = if window.rows.is_empty() {
        Vec::new()
    } else {
        window.policy.visible_columns()
    };
    let (name, size_header, modified_header) = column_title_widths(window);
    let size = if visible.contains(&SortKey::Size) {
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
    let modified = if visible.contains(&SortKey::Modified) {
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
    (name, size, modified)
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
    let header = Rect::new(0.0, 0.0, width, HEADER_HEIGHT);
    let header_content = Rect::new(
        HEADER_PAD_SIDE,
        HEADER_PAD_TOP,
        (width - 2.0 * HEADER_PAD_SIDE).max(0.0),
        HEADER_CONTENT_HEIGHT,
    );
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
    let mut controls = Vec::new();
    let mut x = header_content.x;
    for control in leading {
        controls.push(ControlPlacement {
            control,
            rect: Rect::new(x, header_content.y, CONTROL_WIDTH, CONTROL_HEIGHT),
        });
        x += CONTROL_WIDTH + CONTROL_GAP;
    }
    let mut right = header_content.right();
    let mut trailing_placements = Vec::new();
    for control in trailing.iter().rev() {
        let left = right - CONTROL_WIDTH;
        trailing_placements.push(ControlPlacement {
            control: *control,
            rect: Rect::new(left, header_content.y, CONTROL_WIDTH, CONTROL_HEIGHT),
        });
        right = left - CONTROL_GAP;
    }
    trailing_placements.reverse();
    let trailing_start = trailing_placements
        .first()
        .map(|placement| placement.rect.x)
        .unwrap_or(header_content.right());
    let path_area = Rect::new(
        x,
        header_content.y,
        (trailing_start - CONTROL_GAP - x).max(0.0),
        HEADER_CONTENT_HEIGHT,
    );
    controls.extend(trailing_placements);

    let segments = if window.path_bar.is_editing() {
        Vec::new()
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
            let base_width = window.frame.spec().default_width.max(520.0);
            let min_position = list_min + PANED_HANDLE_STRIP;
            let seed = (base_width - stored - PANED_HANDLE_STRIP).max(min_position);
            // Gtk.Paned scales its divider proportionally when the window
            // grows to its natural width after a long status line lands.
            let position = if (width - base_width).abs() > 0.001 && base_width > 0.0 {
                (seed * width / base_width).round()
            } else {
                seed
            };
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
    let status = Rect::new(0.0, height - STATUS_HEIGHT, width, STATUS_HEIGHT);
    let (status_name, status_separator, status_counts) = match window.status_name_label() {
        Some(label) => {
            let name_width = text_width(&style, STATUS_FONT_SIZE, &label, TextStyleWeight::Normal)
                .ceil()
                .max(1.0);
            let separator_width = text_width(
                &style,
                STATUS_FONT_SIZE,
                STATUS_SEPARATOR,
                TextStyleWeight::Normal,
            )
            .ceil()
            .max(1.0);
            let counts_width = text_width(
                &style,
                STATUS_FONT_SIZE,
                &window.status_counts_text(),
                TextStyleWeight::Normal,
            )
            .ceil()
            .max(1.0);
            let y = status.y + STATUS_PAD_TOP;
            let name = Rect::new(
                status.x + STATUS_PAD_SIDE,
                y,
                name_width,
                STATUS_CONTENT_HEIGHT,
            );
            let separator = Rect::new(name.right(), y, separator_width, STATUS_CONTENT_HEIGHT);
            let counts = Rect::new(separator.right(), y, counts_width, STATUS_CONTENT_HEIGHT);
            (Some(name), Some(separator), Some(counts))
        }
        None => (None, None, None),
    };
    let breadcrumb_menu = window.breadcrumb_menu.as_ref().and_then(|menu| {
        let arrow = segments.get(menu.arrow_index)?.rect;
        Some(compute_breadcrumb_menu_layout(menu, arrow, surface, &style))
    });
    BrowserLayout {
        surface,
        header,
        header_content,
        controls,
        path_area,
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
    let width = (max_label_width + 2.0 * BREADCRUMB_MENU_PAD_X + 4.0)
        .clamp(BREADCRUMB_MENU_MIN_WIDTH, BREADCRUMB_MENU_MAX_WIDTH)
        .min((surface.width - 8.0).max(BREADCRUMB_MENU_MIN_WIDTH));
    let content_height = menu.entries.len() as f64 * BREADCRUMB_MENU_ROW_HEIGHT;
    let max_inner =
        (BREADCRUMB_MENU_MAX_HEIGHT - 2.0 * BREADCRUMB_MENU_PAD_Y).max(BREADCRUMB_MENU_ROW_HEIGHT);
    let viewport_height = content_height
        .min(max_inner)
        .max(if menu.entries.is_empty() {
            0.0
        } else {
            BREADCRUMB_MENU_ROW_HEIGHT
        });
    let panel_height = viewport_height + 2.0 * BREADCRUMB_MENU_PAD_Y;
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
    let inner = Rect::new(
        rect.x,
        rect.y + BREADCRUMB_MENU_PAD_Y,
        rect.width,
        viewport_height,
    );
    let max_scroll = (content_height - viewport_height).max(0.0);
    let scroll_offset = menu.scroll_offset.clamp(0.0, max_scroll);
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
            rect: Rect::new(
                rect.x + 2.0,
                y,
                (rect.width - 4.0).max(0.0),
                BREADCRUMB_MENU_ROW_HEIGHT,
            ),
            active: menu.entries[index].current,
        });
    }
    BreadcrumbMenuLayout {
        rect,
        inner,
        rows,
        content_height,
        viewport_height,
        max_scroll,
        scroll_offset,
    }
}

fn compute_segments(window: &BrowserWindow, area: Rect, style: &UiStyle) -> Vec<SegmentPlacement> {
    let items = window.path_bar.items();
    let mut entries: Vec<(String, String, bool, f64)> = Vec::new();
    for item in items {
        match item {
            tinshell_ui::card::PathBarItem::Segment(segment) => {
                let width = text_width(
                    style,
                    PATH_FONT_SIZE,
                    &segment.label,
                    TextStyleWeight::Normal,
                ) + 2.0 * PATH_PAD_X;
                entries.push((segment.label, segment.target, segment.current, width));
            }
            tinshell_ui::card::PathBarItem::Separator => {
                let width = text_width(
                    style,
                    SEPARATOR_FONT_SIZE,
                    PREVIEW_GLYPH_CHEVRON,
                    TextStyleWeight::Normal,
                );
                entries.push((
                    PREVIEW_GLYPH_CHEVRON.to_string(),
                    String::new(),
                    false,
                    width,
                ));
            }
        }
    }
    let mut x = area.x;
    let mut placements = Vec::new();
    for (index, (label, target, current, width)) in entries.into_iter().enumerate() {
        if index > 0 {
            x += 2.0;
        }
        let rect = Rect::new(x, area.y, width, HEADER_CONTENT_HEIGHT);
        placements.push(SegmentPlacement {
            label,
            target,
            current,
            rect,
        });
        x += width;
    }
    placements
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
    }
}

fn preview_placeholder_content(preview: &PreviewView) -> (&'static str, &'static str) {
    match &preview.content {
        PreviewContent::Placeholder { glyph, note } => (glyph, note),
        PreviewContent::Loading { frame } => (
            crate::preview::PREVIEW_GLYPH_FILE,
            match frame % 3 {
                0 => ".",
                1 => "..",
                _ => "...",
            },
        ),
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
    measure_canvas(|canvas| {
        let white = Paint::new(1.0, 1.0, 1.0, 1.0);
        let (_, glyph_metrics) = text_layout(
            canvas,
            style,
            glyph_size,
            white,
            TextStyleWeight::Normal,
            glyph,
        );
        let (_, note_metrics) = text_layout(
            canvas,
            style,
            note_size,
            white,
            TextStyleWeight::Normal,
            note,
        );
        (glyph_metrics, note_metrics)
    })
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
    let (_, note_metrics) = measure_canvas(|canvas| {
        text_layout(
            canvas,
            style,
            note_size,
            Paint::new(1.0, 1.0, 1.0, 1.0),
            TextStyleWeight::Normal,
            "Ag",
        )
    });
    let row_height = natural_height(&note_metrics);
    let natural_details_height = if preview.details.is_empty() {
        0.0
    } else {
        let rows = preview.details.len() as f64;
        rows * row_height + (rows - 1.0) * PANE_DETAILS_ROW_SPACING
    };
    let (button_width, button_height) = if preview.openable && preview.current.is_some() {
        let (_, label_metrics) = measure_canvas(|canvas| {
            text_layout(
                canvas,
                style,
                ACTION_FONT_SIZE,
                PRIMARY_INK,
                TextStyleWeight::SemiBold,
                "open",
            )
        });
        (
            natural_width(&label_metrics) + 2.0 * PANE_BUTTON_PAD_X,
            (natural_height(&label_metrics) + 2.0 * PANE_BUTTON_PAD_Y).max(PANE_BUTTON_MIN_HEIGHT),
        )
    } else {
        (0.0, 0.0)
    };
    let has_caption = preview.current.is_some();
    let has_details = !preview.details.is_empty();
    let has_button = button_height > 0.0;
    let mut gaps = 0.0;
    let mut previous: Option<&str> = Some("view");
    for (present, name) in [
        (has_caption, "caption"),
        (has_details, "details"),
        (has_button, "button"),
    ] {
        if !present {
            continue;
        }
        gaps += if previous == Some("caption") && name == "details" {
            PANE_DETAILS_ROW_SPACING
        } else {
            PANE_SPACING
        };
        previous = Some(name);
    }
    let glyph_size = icon_size * 2.0;
    let (placeholder_glyph, placeholder_note) = preview_placeholder_content(preview);
    let compact_view = match &preview.content {
        PreviewContent::Still { .. } => None,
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
    let other_fixed = (if has_caption { row_height } else { 0.0 })
        + (if has_button { button_height } else { 0.0 })
        + gaps;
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
    let caption = has_caption.then(|| {
        y = (y + PANE_SPACING).round();
        let rect = Rect::new(
            pane.x + PANE_DETAILS_PAD_X,
            y,
            (pane.width - 2.0 * PANE_DETAILS_PAD_X).max(0.0),
            row_height,
        );
        y = rect.bottom();
        rect
    });
    let details = has_details.then(|| {
        y = (y + if has_caption {
            PANE_DETAILS_ROW_SPACING
        } else {
            PANE_SPACING
        })
        .round();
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
    let (placeholder_glyph_ink, placeholder_label_ink) = if compact_view.is_some() {
        let (glyph_rect, note_rect) = placeholder_geometry(
            style,
            glyph_size,
            note_size,
            view,
            placeholder_glyph,
            placeholder_note,
        );
        (Some(glyph_rect), Some(note_rect))
    } else {
        (None, None)
    };
    PreviewLayout {
        pane,
        inner: pane,
        view,
        caption,
        details,
        details_content,
        details_content_height: natural_details_height,
        details_scroll_offset,
        details_row_height: row_height,
        details_label_width,
        details_value_x,
        placeholder_glyph_ink,
        placeholder_label_ink,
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
        _ => true,
    }
}

/// Draw the whole browser frame.
pub fn draw_browser(canvas: &Canvas, window: &BrowserWindow) {
    let layout = compute_layout(window);
    let ui_style = UiStyle::builtin();
    draw_window_chrome(canvas, layout.surface, window.style.card);
    draw_header(canvas, window, &layout, &ui_style);
    if let Some(list) = layout.list {
        draw_listing(canvas, window, list, &ui_style);
    }
    if let (Some(outer), Some(preview)) = (layout.preview_outer, &layout.preview) {
        draw_preview(canvas, window, &layout, outer, preview, &ui_style);
    }
    draw_status(canvas, window, &layout, &ui_style);
    draw_tooltip(canvas, window, &layout, &ui_style);
    draw_breadcrumb_menu(canvas, window, &layout, &ui_style);
    draw_window_outline(canvas, layout.surface);
}

fn draw_breadcrumb_menu(
    canvas: &Canvas,
    window: &BrowserWindow,
    layout: &BrowserLayout,
    ui_style: &UiStyle,
) {
    let (Some(menu_layout), Some(menu)) = (&layout.breadcrumb_menu, &window.breadcrumb_menu) else {
        return;
    };
    let radii = CornerRadii::uniform(8.0);
    canvas.fill_rounded_rect_masked(menu_layout.rect, radii, BREADCRUMB_MENU_FILL);
    canvas.stroke_rounded_rect(menu_layout.rect, radii, BREADCRUMB_MENU_BORDER, 1.0);
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(
        menu_layout.inner.x,
        menu_layout.inner.y,
        menu_layout.inner.width.max(0.0),
        menu_layout.inner.height.max(0.0),
    );
    cr.clip();
    for row in &menu_layout.rows {
        let Some(entry) = menu.entries.get(row.index) else {
            continue;
        };
        if row.active {
            canvas.fill_rounded_rect_masked(
                row.rect,
                CornerRadii::uniform(6.0),
                window.style.selection,
            );
        } else if window.hover_breadcrumb_menu_row == Some(row.index) {
            canvas.fill_rounded_rect_masked(
                row.rect,
                CornerRadii::uniform(6.0),
                window.style.hover,
            );
        }
        let colour = if row.active {
            window.style.accent
        } else {
            window.style.ink
        };
        let label_width = (row.rect.width - 12.0).max(0.0);
        let (label_layout, metrics) = styled_layout(
            canvas,
            ui_style,
            &entry.label,
            LayoutSpec {
                size: BREADCRUMB_MENU_FONT_SIZE,
                colour,
                weight: TextStyleWeight::Normal,
                wrap_width: Some(label_width),
                ellipsize: true,
            },
        );
        let label = Rect::new(row.rect.x + 6.0, row.rect.y, label_width, row.rect.height);
        draw_aligned(canvas, label, &label_layout, &metrics, 0.0, 0.5);
    }
    let _ = cr.restore();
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

/// Bounds of the visible header tooltip, if any.
pub fn header_tooltip_bounds(window: &BrowserWindow, layout: &BrowserLayout) -> Option<Rect> {
    let control = window.tooltip?;
    let anchor = layout.control_rect(control)?;
    let text = control.tooltip();
    let (width, height) = measure_canvas(|canvas| {
        let ui_style = UiStyle::builtin();
        let (_, metrics) = text_layout(
            canvas,
            &ui_style,
            TOOLTIP_FONT_SIZE,
            window.style.ink,
            TextStyleWeight::Normal,
            text,
        );
        (
            natural_width(&metrics) + 2.0 * TOOLTIP_PAD_X,
            natural_height(&metrics) + 2.0 * TOOLTIP_PAD_Y,
        )
    });
    Some(place_tooltip(anchor, layout.surface, width, height))
}

fn draw_tooltip(
    canvas: &Canvas,
    window: &BrowserWindow,
    layout: &BrowserLayout,
    ui_style: &UiStyle,
) {
    let Some(control) = window.tooltip else {
        return;
    };
    let Some(anchor) = layout.control_rect(control) else {
        return;
    };
    let (text_layout, metrics) = text_layout(
        canvas,
        ui_style,
        TOOLTIP_FONT_SIZE,
        window.style.ink,
        TextStyleWeight::Normal,
        control.tooltip(),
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

fn draw_window_chrome(canvas: &Canvas, rect: Rect, card: Paint) {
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

fn draw_window_outline(canvas: &Canvas, rect: Rect) {
    canvas.fill_gsk_border(
        rect,
        CornerRadii::uniform(WINDOW_RADIUS),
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
    canvas.fill_rect(
        Rect::new(0.0, HEADER_HEIGHT - 1.0, layout.surface.width, 1.0),
        window.style.hairline,
    );
    for placement in &layout.controls {
        let control = placement.control;
        let enabled = control_enabled(window, control);
        let hovered = window.hover_control == Some(control)
            || window.header_state.hovered == Some(WidgetId(control.id()));
        let pressed = window.pressed_control == Some(control)
            || window.header_state.pressed == Some(WidgetId(control.id()));
        if pressed && enabled {
            canvas.fill_rounded_rect_masked(
                placement.rect,
                CornerRadii::uniform(8.0),
                window.style.selection,
            );
        }
        let glyph = control_glyph(window, control);
        if enabled {
            draw_control_glyph(
                canvas,
                ui_style,
                placement.rect,
                glyph,
                window.style.ink,
                hovered,
            );
        } else {
            canvas.paint_group(0.5, |group| {
                draw_control_glyph(
                    group,
                    ui_style,
                    placement.rect,
                    glyph,
                    window.style.dim,
                    false,
                );
            });
        }
    }
    if window.path_bar.is_editing() {
        draw_path_entry(canvas, window, layout, ui_style);
    } else {
        draw_path_segments(canvas, window, layout, ui_style);
    }
}

fn draw_control_glyph(
    canvas: &Canvas,
    ui_style: &UiStyle,
    rect: Rect,
    glyph: &str,
    colour: Paint,
    glow: bool,
) {
    let (layout, metrics) = text_layout(
        canvas,
        ui_style,
        CONTROL_GLYPH_SIZE,
        colour,
        TextStyleWeight::Bold,
        glyph,
    );
    let dx = metrics.ink_center_offset_x();
    let margin_end = if dx > 0.0 { dx * 2.0 } else { 0.0 };
    let label = Rect::new(
        rect.x + CONTROL_PAD_X,
        rect.y + CONTROL_PAD_Y,
        (CONTROL_CONTENT_WIDTH - margin_end).max(0.0),
        CONTROL_CONTENT_HEIGHT,
    );
    if glow {
        draw_aligned_with_glow(
            canvas,
            label,
            &layout,
            &metrics,
            0.5,
            0.5,
            Some((&layout, &metrics)),
        );
    } else {
        draw_aligned(canvas, label, &layout, &metrics, 0.5, 0.5);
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
    cr.rectangle(
        layout.path_area.x,
        layout.path_area.y,
        layout.path_area.width.max(0.0),
        layout.path_area.height,
    );
    cr.clip();
    for (index, segment) in layout.segments.iter().enumerate() {
        if segment.target.is_empty() {
            let hovered = window.hover_segment == Some(index);
            let colour = if hovered {
                window.style.ink
            } else {
                window.style.dim
            };
            let (sep_layout, metrics) = text_layout(
                canvas,
                ui_style,
                SEPARATOR_FONT_SIZE,
                colour,
                TextStyleWeight::Normal,
                &segment.label,
            );
            let label = Rect::new(
                segment.rect.x,
                layout.path_area.y,
                segment.rect.width,
                HEADER_CONTENT_HEIGHT,
            );
            if hovered {
                draw_aligned_with_glow(
                    canvas,
                    label,
                    &sep_layout,
                    &metrics,
                    0.0,
                    0.5,
                    Some((&sep_layout, &metrics)),
                );
            } else {
                draw_aligned(canvas, label, &sep_layout, &metrics, 0.0, 0.5);
            }
            continue;
        }
        let hovered = window.hover_segment == Some(index);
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
        if hovered {
            draw_aligned_with_glow(
                canvas,
                label,
                &seg_layout,
                &metrics,
                0.0,
                0.5,
                Some((&seg_layout, &metrics)),
            );
        } else {
            draw_aligned(canvas, label, &seg_layout, &metrics, 0.0, 0.5);
        }
    }
    let _ = cr.restore();
}

fn draw_path_entry(
    canvas: &Canvas,
    window: &BrowserWindow,
    layout: &BrowserLayout,
    ui_style: &UiStyle,
) {
    let content = Rect::new(
        layout.path_area.x + ENTRY_PAD_X,
        layout.path_area.y + ENTRY_PAD_Y,
        (layout.path_area.width - 2.0 * ENTRY_PAD_X).max(0.0),
        PATH_CONTENT_HEIGHT,
    );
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
    if scroll > 0.0 {
        cr.rectangle(content.x, content.y, content.width, content.height);
        cr.clip();
    }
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
        if window.selection == Some(index) {
            let radii = CornerRadii::uniform(8.0);
            canvas.fill_rounded_rect_masked(row, radii, window.style.selection);
            canvas.fill_gsk_inset_shadow(
                row,
                radii,
                &GskShadow {
                    offset_x: 3.0,
                    offset_y: 0.0,
                    spread: 0.0,
                    blur_radius: 0.0,
                    colour: window.style.accent,
                },
            );
        } else if window.hover_row == Some(index) {
            canvas.fill_rounded_rect_masked(row, CornerRadii::uniform(8.0), window.style.hover);
        }
        draw_row_content(canvas, window, entry, row, &columns, ui_style);
    }
    let _ = cr.restore();
    draw_column_separators(canvas, &columns);
    if window.scroll.offset > 0.0 {
        draw_undershoot_top(canvas, list);
    }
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
    header_cr.rectangle(
        columns.header.x,
        columns.header.y,
        columns.header.width.max(0.0),
        columns.header.height,
    );
    header_cr.clip();
    let draw_title = |cell: Rect, title: &str, first: bool, sorted: bool, key: SortKey| {
        let border = if first { 0.0 } else { CELL_BORDER_LEFT };
        let label = Rect::new(
            cell.x + border + COLUMN_TITLE_PAD_X,
            cell.y + COLUMN_TITLE_PAD_Y,
            (cell.width - border - 2.0 * COLUMN_TITLE_PAD_X).max(0.0),
            (COLUMN_TITLE_HEIGHT - 2.0 * COLUMN_TITLE_PAD_Y).max(0.0),
        );
        let cr = canvas.context();
        let _ = cr.save();
        cr.rectangle(cell.x, cell.y, cell.width.max(0.0), cell.height.max(0.0));
        cr.clip();
        let hovered = window.hover_column == Some(key);
        let colour = if hovered {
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
                label.x,
                y,
                &glow_metrics,
                HOVER_GLOW_COLOUR,
                HOVER_GLOW_BLUR,
            );
        }
        draw_layout_hclip(canvas, label.x, y, &layout);
        if sorted {
            let icon_x = label.x + natural_width(&metrics) + COLUMN_TITLE_SPACING;
            draw_sort_indicator(
                canvas,
                Rect::new(icon_x, label.y, COLUMN_INDICATOR_WIDTH, label.height),
                window.order.ascending,
            );
        }
        let _ = cr.restore();
    };
    draw_title(
        columns.name_header,
        "name",
        true,
        window.order.key == SortKey::Name,
        SortKey::Name,
    );
    if let Some(rect) = columns.size_header {
        draw_title(
            rect,
            "size",
            false,
            window.order.key == SortKey::Size,
            SortKey::Size,
        );
    }
    if let Some(rect) = columns.modified_header {
        draw_title(
            rect,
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
    let half_width = 5.0;
    let half_height = 2.5;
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
    Paint::new(1.0, 1.0, 1.0, 0.16).apply_for_render(cr);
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

fn draw_row_content(
    canvas: &Canvas,
    window: &BrowserWindow,
    entry: &DirEntry,
    row: Rect,
    columns: &ColumnLayout,
    ui_style: &UiStyle,
) {
    let content_y = row.y + CELL_PAD_Y;
    let content_height = ROW_HEIGHT - 2.0 * CELL_PAD_Y;
    let first_x = row.x + CELL_PAD_X;
    let opacity = if entry.hidden { 0.5 } else { 1.0 };
    let (icon_layout, icon_metrics) = text_layout(
        canvas,
        ui_style,
        window.style.icon_size,
        window.style.icon,
        TextStyleWeight::Normal,
        glyph_for(entry),
    );
    let icon_rect = Rect::new(
        first_x,
        content_y,
        natural_width(&icon_metrics),
        content_height,
    );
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
            draw_aligned(group, icon_rect, &icon_layout, &icon_metrics, 0.0, 0.5);
        });
    } else {
        draw_aligned(canvas, icon_rect, &icon_layout, &icon_metrics, 0.0, 0.5);
    }
    let name_x = first_x + natural_width(&icon_metrics) + CELL_SPACING;
    let name_width = (columns.name_column.right() - name_x - CELL_PAD_X).max(0.0);
    let (name_layout, name_metrics) = styled_layout(
        canvas,
        ui_style,
        &entry.display_name,
        LayoutSpec {
            size: window.style.font_size,
            colour: window.style.ink,
            weight: TextStyleWeight::Normal,
            // Gtk gives the label a whole-pixel allocation; the half pixel
            // keeps ellipsis fitting on the same glyph it chooses.
            wrap_width: Some(name_width + 0.5),
            ellipsize: true,
        },
    );
    let name_draw_width = if name_width < natural_width(&name_metrics) {
        name_width
    } else {
        natural_width(&name_metrics)
    };
    let name_box = Rect::new(name_x, content_y, name_draw_width, content_height);
    if opacity < 1.0 {
        canvas.paint_group(opacity, |group| {
            draw_aligned(group, name_box, &name_layout, &name_metrics, 0.0, 0.5);
        });
    } else {
        draw_aligned(canvas, name_box, &name_layout, &name_metrics, 0.0, 0.5);
    }
    let _ = cr.restore();
    if let Some(size_col) = columns.size_column {
        let size_text = listing_size_text(entry);
        if !size_text.is_empty() {
            let (layout, metrics) = text_layout(
                canvas,
                ui_style,
                window.style.meta_size,
                window.style.text,
                TextStyleWeight::Normal,
                &size_text,
            );
            let w = natural_width(&metrics);
            let cell_x = row.x + (size_col.x - columns.name_column.x);
            let cell_content_right = cell_x + size_col.width - CELL_PAD_X;
            let label = Rect::new(cell_content_right - w, content_y, w, content_height);
            let cr = canvas.context();
            let _ = cr.save();
            cr.rectangle(cell_x, row.y, size_col.width.max(0.0), row.height.max(0.0));
            cr.clip();
            draw_aligned(canvas, label, &layout, &metrics, 1.0, 0.5);
            let _ = cr.restore();
        }
    }
    if let Some(modified_col) = columns.modified_column {
        let modified_text = listing_modified_text(entry);
        if !modified_text.is_empty() {
            let (layout, metrics) = text_layout(
                canvas,
                ui_style,
                window.style.meta_size,
                window.style.text,
                TextStyleWeight::Normal,
                &modified_text,
            );
            let w = natural_width(&metrics);
            let cell_x = row.x + (modified_col.x - columns.name_column.x);
            let cell_content_x = cell_x + CELL_BORDER_LEFT + CELL_PAD_X;
            let label = Rect::new(cell_content_x, content_y, w, content_height);
            let cr = canvas.context();
            let _ = cr.save();
            cr.rectangle(
                cell_x,
                row.y,
                modified_col.width.max(0.0),
                row.height.max(0.0),
            );
            cr.clip();
            draw_aligned(canvas, label, &layout, &metrics, 0.0, 0.5);
            let _ = cr.restore();
        }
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
    details: &[crate::preview::DetailRow],
    available_width: f64,
) -> f64 {
    let advance = (text_width(ui_style, note_size, "000000", TextStyleWeight::Normal) / 6.0).ceil();
    let min_label = advance * 6.0;
    let natural_label = details
        .iter()
        .map(|row| text_width(ui_style, note_size, &row.label, TextStyleWeight::Normal).ceil())
        .fold(0.0_f64, f64::max);
    let natural_value = details
        .iter()
        .map(|row| text_width(ui_style, note_size, &row.value, TextStyleWeight::Normal).ceil())
        .fold(0.0_f64, f64::max);
    let available_for_label =
        (available_width - PANE_DETAILS_COLUMN_SPACING - natural_value).max(min_label);
    natural_label
        .min(available_for_label)
        .max(natural_label.min(min_label))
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
    if let (Some(caption), Some(entry)) = (&preview_layout.caption, &window.preview.current) {
        let (caption_layout, metrics) = styled_layout(
            canvas,
            ui_style,
            &entry.display_name,
            LayoutSpec {
                size: note_size,
                colour: window.style.ink.with_alpha(0.65),
                weight: TextStyleWeight::Normal,
                wrap_width: Some(caption.width),
                ellipsize: true,
            },
        );
        draw_aligned(canvas, *caption, &caption_layout, &metrics, 0.0, 0.5);
    }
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
        PreviewContent::Loading { .. } | PreviewContent::Placeholder { .. } => {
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
        let colour = if window.hover_status_name {
            window.style.ink
        } else {
            window.style.muted
        };
        let (name_layout, name_metrics) = text_layout(
            canvas,
            ui_style,
            STATUS_FONT_SIZE,
            colour,
            TextStyleWeight::Normal,
            &name,
        );
        let glow = window.hover_status_name.then(|| {
            text_layout(
                canvas,
                ui_style,
                STATUS_FONT_SIZE,
                HOVER_GLOW_COLOUR,
                TextStyleWeight::Normal,
                &name,
            )
        });
        draw_aligned_with_glow(
            canvas,
            name_rect,
            &name_layout,
            &name_metrics,
            0.0,
            0.5,
            glow.as_ref().map(|(layout, metrics)| (layout, metrics)),
        );
        let (separator_layout, separator_metrics) = text_layout(
            canvas,
            ui_style,
            STATUS_FONT_SIZE,
            window.style.muted,
            TextStyleWeight::Normal,
            STATUS_SEPARATOR,
        );
        draw_aligned(
            canvas,
            separator_rect,
            &separator_layout,
            &separator_metrics,
            0.0,
            0.5,
        );
        let counts = window.status_counts_text();
        let (counts_layout, counts_metrics) = text_layout(
            canvas,
            ui_style,
            STATUS_FONT_SIZE,
            window.style.muted,
            TextStyleWeight::Normal,
            &counts,
        );
        draw_aligned(
            canvas,
            counts_rect,
            &counts_layout,
            &counts_metrics,
            0.0,
            0.5,
        );
        return;
    }
    let (status_layout, metrics) = text_layout(
        canvas,
        ui_style,
        STATUS_FONT_SIZE,
        window.style.muted,
        TextStyleWeight::Normal,
        &window.status_text(),
    );
    let label = Rect::new(
        layout.status.x + STATUS_PAD_SIDE,
        layout.status.y + STATUS_PAD_TOP,
        natural_width(&metrics),
        STATUS_CONTENT_HEIGHT,
    );
    draw_aligned(canvas, label, &status_layout, &metrics, 0.0, 0.5);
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
    let text = rename.input.text();
    let ui_style = UiStyle::builtin();
    measure_canvas(|canvas| {
        let (_, entry_layout, _, text_x) =
            status_rename_text_geometry(canvas, window, layout, &ui_style)?;
        let target = x - text_x;
        let scale = f64::from(tinshell_ui::pango::SCALE);
        let mut best_index = 0usize;
        let mut best_distance = f64::INFINITY;
        for (index, (byte_index, _)) in text
            .char_indices()
            .chain(std::iter::once((text.len(), '\0')))
            .enumerate()
        {
            let pos = entry_layout.index_to_pos(byte_index as i32);
            let caret_x = f64::from(pos.x()) / scale;
            let distance = (caret_x - target).abs();
            if distance < best_distance {
                best_distance = distance;
                best_index = index;
            }
        }
        Some(best_index)
    })
}

/// Logical x coordinate of one character boundary in the rename field.
pub fn status_rename_caret_x(
    window: &BrowserWindow,
    layout: &BrowserLayout,
    index: usize,
) -> Option<f64> {
    let rename = window.status_rename.as_ref()?;
    let text = rename.input.text();
    let ui_style = UiStyle::builtin();
    measure_canvas(|canvas| {
        let (_, entry_layout, _, text_x) =
            status_rename_text_geometry(canvas, window, layout, &ui_style)?;
        let byte_index = text
            .char_indices()
            .nth(index)
            .map(|(byte_index, _)| byte_index)
            .unwrap_or(text.len());
        let pos = entry_layout.index_to_pos(byte_index as i32);
        let scale = f64::from(tinshell_ui::pango::SCALE);
        Some(text_x + f64::from(pos.x()) / scale)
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
        canvas.fill_rect(
            Rect::new(caret, area.y, 1.5, area.height),
            window.style.accent,
        );
    }
    let _ = cr.restore();
}

/// Render one browser frame into a Cairo surface.
pub fn render_browser_surface(
    window: &BrowserWindow,
    scale: f64,
) -> Result<cairo::ImageSurface, UiError> {
    HeadlessSurface::render(
        RenderTarget::new(window_width(window), window.height.max(360.0), scale),
        |canvas| draw_browser(canvas, window),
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
        assert_eq!(columns.modified_column.unwrap().width, 99.0);
        assert_eq!(columns.size_column.unwrap().width, 68.0);
        assert_eq!(columns.name_column.width, 612.0 - 68.0 - 99.0);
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
        window.selection = Some(1);
        let image = render_rgba(&window, 1.0);
        assert_eq!((image.0, image.1), (620, 390));
        let (r, g, b, a) = pixel(&image, 300, 200);
        assert!((a as i32 - 128).abs() <= 1, "card alpha {a}");
        assert!(r <= 10 && g <= 12 && b <= 17);
        let hairline = pixel(&image, 300, 44);
        assert!(hairline.3 > 128);
        let selected = pixel(&image, 300, 75 + 46 + 20);
        assert_ne!(selected, pixel(&image, 300, 200));
        let status = pixel(&image, 12, 370);
        assert!(status.3 > 0);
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
            .position(|segment| segment.target == "/tmp")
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
        assert_eq!(hits.hit(segment_hit), Some(WidgetId(100 + index as u64)));

        window.path = "/tmp/demo/a-very-long-folder-name-that-overflows-the-slot".into();
        window.path_bar.set_path(window.path.clone());
        let deep = compute_layout(&window);
        assert_eq!(deep.segments[0].rect.x, deep.path_area.x);
        assert!(deep.segments.last().unwrap().rect.right() > deep.path_area.right());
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
            .map(|segment| segment.label.as_str())
            .collect();
        assert_eq!(labels.len(), 3);
        assert!(labels.contains(&"tmp"));
        assert!(labels.contains(&"demo"));
        let last = layout
            .segments
            .iter()
            .rfind(|segment| segment.target == "/tmp/demo")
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
        assert_eq!(columns.size_column.unwrap().width, 76.0);
        assert_eq!(columns.modified_column.unwrap().width, 93.0);
        assert_eq!(columns.name_column.width, 612.0 - 76.0 - 93.0);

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
        let natural_label = rows
            .iter()
            .map(|row| text_width(&ui_style, 13.0, &row.label, TextStyleWeight::Normal).ceil())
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
        let list_min = 63.0 + 76.0 + 93.0;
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
    fn overflowing_path_bar_keeps_leading_crumbs_and_paints_no_scrollbar() {
        let mut window = sample_window(false, 620.0, 390.0);
        window.path = "/tmp/a-very-long-folder-name-that-overflows-the-header-path-slot".into();
        window.path_bar.set_path(window.path.clone());
        let layout = compute_layout(&window);
        assert_eq!(layout.segments[0].rect.x, layout.path_area.x);
        assert!(layout.segments.last().unwrap().rect.right() > layout.path_area.right());
        let total: f64 = layout
            .segments
            .iter()
            .enumerate()
            .map(|(index, segment)| segment.rect.width + if index > 0 { 2.0 } else { 0.0 })
            .sum();
        let page = layout.path_area.width;
        let length = (page * page / total).floor().max(2.0);
        let max_offset = (total - page).max(1.0);
        let travel = (page - length).max(0.0);
        let offset = (((total - page).max(0.0) / max_offset) * travel).floor();
        let thumb_x = layout.path_area.x + offset + length / 2.0;
        let image = render_rgba(&window, 1.0);
        let track_y = layout.path_area.y + HEADER_CONTENT_HEIGHT - 1.0;
        let card_y = (HEADER_HEIGHT - 2.0).floor();
        assert_eq!(
            pixel(&image, thumb_x.floor() as i32, track_y.floor() as i32),
            pixel(&image, thumb_x.floor() as i32, card_y as i32),
            "no persistent path scrollbar is painted"
        );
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
    fn preview_details_pad_align_rows_and_clamp_scroll_without_scrollbar() {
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
        let expected_label =
            preview_detail_label_width(&ui_style, note_size, &rows, content.width).ceil();
        assert_eq!(preview_layout.details_label_width, expected_label);
        assert_eq!(
            preview_layout.details_value_x,
            (content.x + expected_label + PANE_DETAILS_COLUMN_SPACING).round()
        );

        let caption = preview_layout.caption.unwrap();
        assert_eq!(caption.x, content.x);
        assert_eq!(caption.width, content.width);
        assert_eq!(caption.height, row_height);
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
        assert_eq!(
            first_label.y,
            (caption.bottom() + PANE_DETAILS_ROW_SPACING).round()
        );

        window.preview.details_scroll.offset = 1_000_000.0;
        let scrolled = compute_layout(&window).preview.unwrap();
        assert_eq!(
            scrolled.details_scroll_offset,
            scrolled.details_max_scroll()
        );
        assert!(scrolled.details_max_scroll() > 0.0);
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
        let caption = preview_layout.caption.unwrap();
        assert!(caption.y >= label.bottom());
        assert!(caption.y - label.bottom() <= PANE_SPACING + 1.0);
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
        let natural = rows
            .iter()
            .map(|row| text_width(&ui_style, 13.0, &row.label, TextStyleWeight::Normal).ceil())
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
                max_delta > 10,
                "{control:?} glyph glow is visible: {max_delta}"
            );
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
}
