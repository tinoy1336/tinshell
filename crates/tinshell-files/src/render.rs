//! Deterministic Cairo/Pango drawing for the file browser.

use tinshell_draw::{
    Canvas, CornerRadii, GskShadow, LayoutMetrics, Paint, Rect, TextStyle, TextStyleWeight,
};
use tinshell_ui::headless::{HeadlessSurface, RenderTarget, UiError};
use tinshell_ui::image::{decode_still, fit_rect, paint_image};
use tinshell_ui::pango::Layout;
use tinshell_ui::scroll::draw_overlay_scrollbar;
use tinshell_ui::{HitMap, HitRegion, LIVE_INHERITED_FONT_SIZE, UiStyle, WidgetId};

use crate::browser::{
    BrowserControl, BrowserWindow, COLUMN_HEADER_HEIGHT, HEADER_HEIGHT, ROW_HEIGHT, STATUS_HEIGHT,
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
const STATUS_FONT_SIZE: f64 = 12.0;
const STATUS_PAD_SIDE: f64 = 10.0;
const STATUS_PAD_TOP: f64 = 4.0;
const STATUS_CONTENT_HEIGHT: f64 = 16.0;
const EMPTY_FONT_SIZE: f64 = 14.0;
const PANE_SPACING: f64 = 6.0;
const PANE_DETAILS_COLUMN_SPACING: f64 = 10.0;
const PANE_DETAILS_ROW_SPACING: f64 = 2.0;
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
    pub open_button: Option<Rect>,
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
        if let Some(divider_x) = self.divider_x {
            let divider = Rect::new(divider_x - 4.0, self.body.y, 9.0, self.body.height);
            map.push(HitRegion::new(WidgetId(400), divider));
        }
        if let Some(preview) = &self.preview
            && let Some(button) = preview.open_button
        {
            map.push(HitRegion::new(WidgetId(300), button).focusable());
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
    let metrics = canvas.layout_metrics(layout);
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(
        x + metrics.ink_x,
        y + metrics.ink_y,
        metrics.ink_width.max(0.0),
        metrics.ink_height.max(0.0),
    );
    cr.clip();
    canvas.draw_layout(x, y, layout);
    let _ = cr.restore();
}

fn draw_layout_hclip(canvas: &Canvas, x: f64, y: f64, layout: &Layout) {
    let metrics = canvas.layout_metrics(layout);
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(
        x + metrics.ink_x,
        -10000.0,
        metrics.ink_width.max(0.0),
        20000.0,
    );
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
    let pixel_width = metrics.logical_width.ceil();
    let pixel_height = metrics.logical_height.ceil();
    let x = rect.x + ((rect.width - pixel_width) * xalign).floor();
    let y = rect.y + ((rect.height - pixel_height) * yalign).floor();
    draw_layout_at(canvas, x, y, layout);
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

/// Natural window width: the configured size grows to fit the unellipsized
/// status line, matching GtkWindow's natural minimum at live font metrics.
pub fn window_width(window: &BrowserWindow) -> f64 {
    let style = UiStyle::builtin();
    let (_, metrics) = measure_canvas(|canvas| {
        text_layout(
            canvas,
            &style,
            STATUS_FONT_SIZE,
            Paint::new(1.0, 1.0, 1.0, 1.0),
            TextStyleWeight::Normal,
            &window.status_text(),
        )
    });
    let status = natural_width(&metrics) + 2.0 * STATUS_PAD_SIDE;
    let configured = window
        .width
        .max(window.frame.spec().default_width)
        .max(520.0);
    configured.max(status)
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

fn meta_column_widths(window: &BrowserWindow) -> (f64, f64, f64) {
    let style = UiStyle::builtin();
    let visible = if window.rows.is_empty() {
        Vec::new()
    } else {
        window.policy.visible_columns()
    };
    let name = header_title_width(&style, "name");
    let size = if visible.contains(&SortKey::Size) {
        let header = header_title_width(&style, "size");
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
        header.max(cells)
    } else {
        0.0
    };
    let modified = if visible.contains(&SortKey::Modified) {
        let header = header_title_width(&style, "modified");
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
        header.max(cells)
    } else {
        0.0
    };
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
            ));
        }
    }
    let columns = list.map(|rect| compute_columns(rect, window));
    let status = Rect::new(0.0, height - STATUS_HEIGHT, width, STATUS_HEIGHT);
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
    let (name_min, size_width, modified_width) = meta_column_widths(window);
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

fn compute_preview_layout(
    preview: &PreviewView,
    pane: Rect,
    style: &UiStyle,
    font_size: f64,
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
    let caption_height = natural_height(&note_metrics);
    let details_height = if preview.details.is_empty() {
        0.0
    } else {
        let rows = preview.details.len() as f64;
        rows * caption_height + (rows - 1.0) * PANE_DETAILS_ROW_SPACING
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
    let mut child_heights = vec![0.0; 0];
    child_heights.push(0.0); // view placeholder slot, expands
    if caption_height > 0.0 {
        child_heights.push(caption_height);
    }
    if details_height > 0.0 {
        child_heights.push(details_height);
    }
    if button_height > 0.0 {
        child_heights.push(button_height);
    }
    let gaps = (child_heights.len() as f64 - 1.0).max(0.0) * PANE_SPACING;
    let fixed: f64 = child_heights.iter().sum::<f64>() + gaps;
    let view_height = (pane.height - fixed).max(0.0);
    let view = Rect::new(pane.x, pane.y, pane.width, view_height);
    let mut y = view.bottom();
    if caption_height > 0.0 {
        y += PANE_SPACING;
    }
    let caption = (caption_height > 0.0).then(|| {
        let rect = Rect::new(pane.x, y, pane.width, caption_height);
        y += caption_height;
        rect
    });
    if details_height > 0.0 {
        y += PANE_SPACING;
    }
    let details = (details_height > 0.0).then(|| {
        let rect = Rect::new(pane.x, y, pane.width, details_height);
        y += details_height;
        rect
    });
    if button_height > 0.0 {
        y += PANE_SPACING;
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
        inner: pane,
        view,
        caption,
        details,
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
    draw_window_outline(canvas, layout.surface);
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
        let fill = if pressed && enabled {
            Some(window.style.selection)
        } else if hovered && enabled {
            Some(window.style.hover)
        } else {
            None
        };
        if let Some(fill) = fill {
            canvas.fill_rounded_rect_masked(placement.rect, CornerRadii::uniform(8.0), fill);
        }
        let glyph = control_glyph(window, control);
        if enabled {
            draw_control_glyph(canvas, ui_style, placement.rect, glyph, window.style.ink);
        } else {
            canvas.paint_group(0.5, |group| {
                draw_control_glyph(group, ui_style, placement.rect, glyph, window.style.dim);
            });
        }
    }
    if window.path_bar.is_editing() {
        draw_path_entry(canvas, window, layout, ui_style);
    } else {
        draw_path_segments(canvas, window, layout, ui_style);
    }
}

fn draw_control_glyph(canvas: &Canvas, ui_style: &UiStyle, rect: Rect, glyph: &str, colour: Paint) {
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
    draw_aligned(canvas, label, &layout, &metrics, 0.5, 0.5);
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
            let (sep_layout, metrics) = text_layout(
                canvas,
                ui_style,
                SEPARATOR_FONT_SIZE,
                window.style.dim,
                TextStyleWeight::Normal,
                &segment.label,
            );
            let label = Rect::new(
                segment.rect.x,
                layout.path_area.y,
                segment.rect.width,
                HEADER_CONTENT_HEIGHT,
            );
            draw_aligned(canvas, label, &sep_layout, &metrics, 0.0, 0.5);
            continue;
        }
        let hovered = window.hover_segment == Some(index);
        if hovered {
            canvas.fill_rounded_rect_masked(
                segment.rect,
                CornerRadii::uniform(8.0),
                window.style.hover,
            );
        }
        let colour = if hovered || segment.current {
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
        draw_aligned(canvas, label, &seg_layout, &metrics, 0.0, 0.5);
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
    if window.scroll.offset > 0.0 {
        draw_undershoot_top(canvas, list);
        draw_list_scrollbar(canvas, window, list);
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
    let draw_title = |cell: Rect, title: &str, first: bool, sorted: bool, _icon: &str| {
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
        let (layout, metrics) = text_layout(
            canvas,
            ui_style,
            HEADER_TITLE_FONT_SIZE,
            HEADER_INK,
            TextStyleWeight::Bold,
            title,
        );
        let y = label.y + ((label.height - natural_height(&metrics)) * 0.5).floor()
            - HEADER_BASELINE_NUDGE;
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
        "ascending",
    );
    if let Some(rect) = columns.size_header {
        draw_title(
            rect,
            "size",
            false,
            window.order.key == SortKey::Size,
            "unsorted",
        );
    }
    if let Some(rect) = columns.modified_header {
        draw_title(
            rect,
            "modified",
            false,
            window.order.key == SortKey::Modified,
            "unsorted",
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

fn draw_list_scrollbar(canvas: &Canvas, window: &BrowserWindow, list: Rect) {
    let viewport = (list.height - COLUMN_HEADER_HEIGHT).max(0.0);
    let content = window.rows.len() as f64 * ROW_HEIGHT;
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
    let offset = ((window.scroll.offset.clamp(0.0, max_offset) / max_offset) * travel).floor();
    let thumb = Rect::new(
        track.x,
        track.y + offset,
        track.width,
        length.min(track.height),
    );
    draw_overlay_scrollbar(canvas, thumb, false);
}

fn preview_detail_label_width(
    ui_style: &UiStyle,
    note_size: f64,
    details: &[crate::preview::DetailRow],
) -> f64 {
    let advance = (text_width(ui_style, note_size, "000000", TextStyleWeight::Normal) / 6.0).ceil();
    let cap = advance * 6.0;
    details
        .iter()
        .map(|row| text_width(ui_style, note_size, &row.label, TextStyleWeight::Normal).min(cap))
        .fold(0.0_f64, f64::max)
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
    let view = preview_layout.view;
    draw_preview_view(canvas, window, view, note_size, ui_style);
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
        let rect = Rect::new(caption.x, caption.y, caption.width, caption.height);
        draw_aligned(canvas, rect, &caption_layout, &metrics, 0.0, 0.5);
    }
    if let Some(details) = &preview_layout.details {
        let (_, row_metrics) = measure_canvas(|canvas| {
            text_layout(
                canvas,
                ui_style,
                note_size,
                window.style.dim,
                TextStyleWeight::Normal,
                "Ag",
            )
        });
        let row_height = natural_height(&row_metrics);
        let label_width = preview_detail_label_width(ui_style, note_size, &window.preview.details);
        let value_x = details.x + label_width + PANE_DETAILS_COLUMN_SPACING;
        let value_width = (details.right() - value_x).max(0.0);
        for (index, row) in window.preview.details.iter().enumerate() {
            let y = details.y + index as f64 * (row_height + PANE_DETAILS_ROW_SPACING);
            let label_rect = Rect::new(details.x, y, label_width, row_height);
            let (label_layout, label_metrics) = styled_layout(
                canvas,
                ui_style,
                &row.label,
                LayoutSpec {
                    size: note_size,
                    colour: window.style.ink.with_alpha(0.45),
                    weight: TextStyleWeight::Normal,
                    wrap_width: Some(label_width),
                    ellipsize: true,
                },
            );
            draw_aligned(canvas, label_rect, &label_layout, &label_metrics, 0.0, 0.5);
            let value_rect = Rect::new(value_x, y, value_width, row_height);
            let (value_layout, value_metrics) = styled_layout(
                canvas,
                ui_style,
                &row.value,
                LayoutSpec {
                    size: note_size,
                    colour: window.style.ink.with_alpha(0.75),
                    weight: TextStyleWeight::Normal,
                    wrap_width: Some(value_width),
                    ellipsize: true,
                },
            );
            draw_aligned(canvas, value_rect, &value_layout, &value_metrics, 0.0, 0.5);
        }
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
    view: Rect,
    glyph: &str,
    note: &str,
    note_size: f64,
    window: &BrowserWindow,
) {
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
    let glyph_w = natural_width(&glyph_metrics);
    let glyph_h = natural_height(&glyph_metrics);
    let note_w = natural_width(&note_metrics);
    let note_h = natural_height(&note_metrics);
    let total = glyph_h + 8.0 + note_h;
    let top = view.y + ((view.height - total) / 2.0).floor();
    let glyph_rect = Rect::new(
        view.x + ((view.width - glyph_w) / 2.0).floor(),
        top,
        glyph_w,
        glyph_h,
    );
    draw_aligned(canvas, glyph_rect, &glyph_layout, &glyph_metrics, 0.5, 0.5);
    let note_rect = Rect::new(
        view.x + ((view.width - note_w) / 2.0).floor(),
        top + glyph_h + 8.0,
        note_w,
        note_h,
    );
    draw_aligned(canvas, note_rect, &note_layout, &note_metrics, 0.5, 0.5);
}

fn draw_preview_view(
    canvas: &Canvas,
    window: &BrowserWindow,
    view: Rect,
    note_size: f64,
    ui_style: &UiStyle,
) {
    match &window.preview.content {
        PreviewContent::Empty => {
            placeholder_text(
                canvas,
                ui_style,
                view,
                crate::preview::PREVIEW_GLYPH_FILE,
                "nothing selected",
                note_size,
                window,
            );
        }
        PreviewContent::Placeholder { glyph, note } => {
            placeholder_text(canvas, ui_style, view, glyph, note, note_size, window);
        }
        PreviewContent::Still { png, width, height } => {
            if *width > 0
                && *height > 0
                && let Ok(surface) = decode_still(png)
            {
                let fitted = fit_rect(f64::from(*width), f64::from(*height), view);
                let top = Rect::new(
                    fitted.x.floor(),
                    view.y,
                    fitted.width.round().max(1.0),
                    fitted.height.round().min(view.height),
                );
                paint_image(canvas, &surface, top, 1.0);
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
        assert_eq!(
            preview_detail_label_width(&UiStyle::builtin(), 13.0, &rows),
            48.0
        );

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
        let layout = compute_layout(&folder);
        let button = layout.preview.unwrap().open_button.unwrap();
        assert_eq!((button.width, button.height), (52.0, 30.0));
    }

    #[test]
    fn window_expands_for_long_status_and_preview_split_matches_live() {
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
        let width = window_width(&window);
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
        assert_eq!(width, natural_width(&metrics) + 2.0 * STATUS_PAD_SIDE);
        assert!(width > 620.0, "long selection grows the natural window");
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
        assert!(window_width(&errored) > 620.0);
        let error_layout = compute_layout(&errored);
        assert_eq!(error_layout.surface.width, window_width(&errored));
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
}
