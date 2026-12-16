//! Deterministic Cairo/Pango drawing for the file browser.

use tinshell_draw::{Canvas, CornerRadii, Paint, Rect, TextStyle, TextStyleWeight};
use tinshell_ui::headless::{HeadlessSurface, RenderTarget, UiError};
use tinshell_ui::image::{decode_still, fit_rect, paint_image};
use tinshell_ui::text::{TextAlign, draw_text, style_text};
use tinshell_ui::{HitMap, HitRegion, ScrollState, UiStyle, WidgetId};

use crate::browser::{
    BrowserControl, BrowserWindow, COLUMN_HEADER_HEIGHT, HEADER_HEIGHT, ROW_HEIGHT, STATUS_HEIGHT,
};
use crate::fs::{DirEntry, SortKey, glyph_for, listing_modified_text, listing_size_text};
use crate::preview::{PREVIEW_MIN_WIDTH, PreviewContent, PreviewMode, PreviewView};
use crate::style::FilesStyle;

const HEADER_PAD_SIDE: f64 = 6.0;
const HEADER_PAD_TOP: f64 = 6.0;
const HEADER_CONTENT_HEIGHT: f64 = 34.0;
const CONTROL_WIDTH: f64 = 32.0;
const CONTROL_HEIGHT: f64 = 34.0;
const CONTROL_GAP: f64 = 2.0;
const SIZE_COLUMN: f64 = 72.0;
const MODIFIED_COLUMN: f64 = 96.0;
const PANE_PAD_X: f64 = 10.0;
const PANE_PAD_Y: f64 = 8.0;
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
        if let Some(list) = self.list {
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
        let state = ScrollState {
            offset: window.scroll.offset,
            content: window.rows.len() as f64 * ROW_HEIGHT,
            viewport,
        };
        let (start, end) = state.visible_range(ROW_HEIGHT);
        let start = start.min(window.rows.len());
        let end = end.min(window.rows.len());
        start..end
    }
}

/// Row rectangle for one visible row index.
pub fn row_rect(list: Rect, index: usize, scroll: f64) -> Rect {
    Rect::new(
        list.x + 2.0,
        list.y + COLUMN_HEADER_HEIGHT + index as f64 * ROW_HEIGHT - scroll,
        (list.width - 4.0).max(0.0),
        ROW_HEIGHT - 2.0,
    )
}

fn text_width(style: &UiStyle, size: f64, text: &str) -> f64 {
    let (surface, cr) = Canvas::new_surface(1, 1).expect("one pixel surface");
    let canvas = Canvas::new(&cr);
    drop(surface);
    let text_style = style_text(
        style,
        size,
        Paint::new(1.0, 1.0, 1.0, 1.0),
        TextStyleWeight::Normal,
    );
    let layout = canvas.pango_layout_logical(text, &text_style);
    canvas.layout_metrics(&layout).logical_width
}

fn text_metrics(style: &UiStyle, size: f64, text: &str, weight: TextStyleWeight) -> (f64, f64) {
    let (_surface, cr) = Canvas::new_surface(1, 1).expect("one pixel surface");
    let canvas = Canvas::new(&cr);
    let mut text_style = TextStyle::new(size, Paint::new(1.0, 1.0, 1.0, 1.0));
    text_style.family = style.font_family.clone();
    text_style.weight = weight;
    let layout = canvas.pango_layout_logical(text, &text_style);
    let metrics = canvas.layout_metrics(&layout);
    (metrics.logical_width, metrics.logical_height)
}

/// Compute frame geometry for one browser window.
pub fn compute_layout(window: &BrowserWindow) -> BrowserLayout {
    let style = UiStyle::builtin();
    let width = window.width.max(520.0);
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

    let segments = compute_segments(window, path_area, &style);
    let body = Rect::new(
        0.0,
        HEADER_HEIGHT,
        width,
        (height - HEADER_HEIGHT - STATUS_HEIGHT).max(0.0),
    );
    let mut list = Some(body);
    let mut preview = None;
    let mut divider_x = None;
    if window.preview.enabled {
        if window.preview.mode == PreviewMode::Full {
            list = None;
            preview = Some(compute_preview_layout(&window.preview, body, &style));
        } else {
            let pane_width = window
                .preview
                .width
                .max(PREVIEW_MIN_WIDTH)
                .min(body.width.max(0.0));
            let pane = Rect::new(body.right() - pane_width, body.y, pane_width, body.height);
            let list_rect = Rect::new(
                body.x,
                body.y,
                (pane.x - body.x - 1.0).max(0.0),
                body.height,
            );
            divider_x = Some(pane.x - 1.0);
            list = Some(list_rect);
            preview = Some(compute_preview_layout(&window.preview, pane, &style));
        }
    }
    let columns = list.map(|rect| compute_columns(rect, window.policy.visible_columns()));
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
                let width = text_width(style, 13.0, &segment.label) + 16.0;
                entries.push((segment.label, segment.target, segment.current, width));
            }
            tinshell_ui::card::PathBarItem::Separator => {
                entries.push((
                    PREVIEW_GLYPH_CHEVRON.to_string(),
                    String::new(),
                    false,
                    12.0,
                ));
            }
        }
    }
    let total: f64 = entries.iter().map(|entry| entry.3).sum();
    let mut x = if total > area.width {
        area.right() - total
    } else {
        area.x
    };
    let mut placements = Vec::new();
    for (label, target, current, width) in entries {
        let rect = Rect::new(x, area.y, width, area.height);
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

fn compute_columns(listing: Rect, visible: Vec<SortKey>) -> ColumnLayout {
    let header = Rect::new(listing.x, listing.y, listing.width, COLUMN_HEADER_HEIGHT);
    let has_modified = visible.contains(&SortKey::Modified);
    let has_size = visible.contains(&SortKey::Size);
    let modified_column = has_modified.then(|| {
        Rect::new(
            listing.right() - MODIFIED_COLUMN - 6.0,
            listing.y + COLUMN_HEADER_HEIGHT,
            MODIFIED_COLUMN,
            (listing.height - COLUMN_HEADER_HEIGHT).max(0.0),
        )
    });
    let size_right = modified_column
        .map(|rect| rect.x - 4.0)
        .unwrap_or(listing.right());
    let size_column = has_size.then(|| {
        Rect::new(
            size_right - SIZE_COLUMN,
            listing.y + COLUMN_HEADER_HEIGHT,
            SIZE_COLUMN,
            (listing.height - COLUMN_HEADER_HEIGHT).max(0.0),
        )
    });
    let name_right = size_column
        .map(|rect| rect.x)
        .or_else(|| modified_column.map(|rect| rect.x))
        .unwrap_or(listing.right());
    let name_column = Rect::new(
        listing.x,
        listing.y + COLUMN_HEADER_HEIGHT,
        (name_right - listing.x).max(0.0),
        (listing.height - COLUMN_HEADER_HEIGHT).max(0.0),
    );
    let name_header = Rect::new(
        listing.x + 4.0,
        listing.y + 2.0,
        (name_right - listing.x - 4.0).max(0.0),
        COLUMN_HEADER_HEIGHT - 4.0,
    );
    let size_header = size_column.map(|rect| {
        Rect::new(
            rect.x,
            listing.y + 2.0,
            SIZE_COLUMN,
            COLUMN_HEADER_HEIGHT - 4.0,
        )
    });
    let modified_header = modified_column.map(|rect| {
        Rect::new(
            rect.x,
            listing.y + 2.0,
            MODIFIED_COLUMN,
            COLUMN_HEADER_HEIGHT - 4.0,
        )
    });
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

fn compute_preview_layout(preview: &PreviewView, pane: Rect, style: &UiStyle) -> PreviewLayout {
    let inner = Rect::new(
        pane.x + PANE_PAD_X,
        pane.y + PANE_PAD_Y,
        (pane.width - 2.0 * PANE_PAD_X).max(0.0),
        (pane.height - 2.0 * PANE_PAD_Y).max(0.0),
    );
    let caption_height = if preview
        .current
        .as_ref()
        .is_some_and(|entry| !entry.display_name.is_empty())
    {
        18.0
    } else {
        0.0
    };
    let details_height = if preview.details.is_empty() {
        0.0
    } else {
        preview.details.len() as f64 * 18.0 - 2.0
    };
    let (button_width, button_height) = if preview.openable && preview.current.is_some() {
        let (width, height) = text_metrics(
            style,
            tinshell_ui::card::CARD_ACTION_FONT_SIZE,
            "open",
            TextStyleWeight::SemiBold,
        );
        (width + 20.0, height + 6.0)
    } else {
        (0.0, 0.0)
    };
    let mut child_heights = Vec::new();
    if caption_height > 0.0 {
        child_heights.push(caption_height);
    }
    if details_height > 0.0 {
        child_heights.push(details_height);
    }
    if button_height > 0.0 {
        child_heights.push(button_height);
    }
    let gaps = child_heights.len() as f64 * 6.0;
    let fixed: f64 = child_heights.iter().sum::<f64>() + gaps;
    let view_height = (inner.height - fixed).max(0.0);
    let view = Rect::new(inner.x, inner.y, inner.width, view_height);
    let mut y = view.bottom() + if child_heights.is_empty() { 0.0 } else { 6.0 };
    let caption = (caption_height > 0.0).then(|| {
        let rect = Rect::new(inner.x, y, inner.width, caption_height);
        y += caption_height + 6.0;
        rect
    });
    let details = (details_height > 0.0).then(|| {
        let rect = Rect::new(inner.x, y, inner.width, details_height);
        y += details_height + 6.0;
        rect
    });
    let open_button = (button_height > 0.0).then(|| {
        Rect::new(
            inner.x + ((inner.width - button_width) / 2.0).floor(),
            y,
            button_width,
            button_height,
        )
    });
    PreviewLayout {
        pane,
        inner,
        view,
        caption,
        details,
        open_button,
    }
}

fn palette(style: &FilesStyle) -> tinshell_ui::card::CardPalette {
    tinshell_ui::card::CardPalette {
        card: style.card,
        ink: style.ink,
        ink_text: style.text,
        ink_icon: style.icon,
        ink_muted: style.muted,
        ink_dim: style.dim,
        accent: style.accent,
        accent_hover: style.accent.with_alpha(0.85),
        hover: style.hover,
        selection: style.selection,
        hairline: style.hairline,
        primary_ink: PRIMARY_INK,
        danger: Paint::from_rgb8(230, 77, 77, 0.95),
        font_size: style.font_size,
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
    let card = palette(&window.style);
    canvas.fill_rect(layout.surface, window.style.card);
    draw_header(canvas, window, &layout, &ui_style, &card);
    if let Some(list) = layout.list {
        draw_listing(canvas, window, &layout, list, &ui_style, &card);
    }
    if let Some(preview) = &layout.preview {
        draw_preview(canvas, window, &layout, preview, &ui_style, &card);
    }
    draw_status(canvas, window, &layout, &ui_style);
}

fn draw_header(
    canvas: &Canvas,
    window: &BrowserWindow,
    layout: &BrowserLayout,
    ui_style: &UiStyle,
    card: &tinshell_ui::card::CardPalette,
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
        let focused = window.header_state.focused == Some(WidgetId(control.id()));
        let fill = if pressed && enabled {
            Some(window.style.selection)
        } else if hovered && enabled {
            Some(window.style.hover)
        } else {
            None
        };
        if let Some(fill) = fill {
            canvas.fill_rounded_rect(placement.rect, CornerRadii::uniform(8.0), fill);
        }
        if focused && enabled {
            canvas.stroke_rounded_rect(
                placement.rect,
                CornerRadii::uniform(8.0),
                window.style.accent,
                1.5,
            );
        }
        let colour = if enabled { card.ink } else { card.ink_dim };
        draw_browser_glyph_button(
            canvas,
            ui_style,
            placement.rect,
            control_glyph(window, control),
            colour,
        );
    }
    if window.path_bar.is_editing() {
        let inner = Rect::new(
            layout.path_area.x + 8.0,
            layout.path_area.y + 3.0,
            (layout.path_area.width - 16.0).max(0.0),
            layout.path_area.height - 6.0,
        );
        let input_style = style_text(ui_style, 13.0, card.ink, TextStyleWeight::Normal);
        draw_text(
            canvas,
            inner,
            window.path_bar.input().text(),
            &input_style,
            TextAlign::Left,
        );
    } else {
        let cr = canvas.context();
        let _ = cr.save();
        cr.rectangle(
            layout.path_area.x,
            layout.path_area.y,
            layout.path_area.width.max(0.0),
            layout.path_area.height,
        );
        cr.clip();
        for segment in &layout.segments {
            if segment.target.is_empty() {
                let colour = window.style.dim;
                let _ = canvas.draw_glyph(
                    segment.rect.x + segment.rect.width / 2.0,
                    segment.rect.y + segment.rect.height / 2.0,
                    &segment.label,
                    &ui_style.font_family,
                    11.0,
                    colour,
                    TextStyleWeight::Normal,
                    None,
                );
                continue;
            }
            let colour = if segment.current {
                window.style.accent
            } else {
                card.ink
            };
            let segment_style = style_text(ui_style, 13.0, colour, TextStyleWeight::Normal);
            let text_rect = Rect::new(
                segment.rect.x + 8.0,
                segment.rect.y,
                (segment.rect.width - 16.0).max(0.0),
                segment.rect.height,
            );
            draw_text(
                canvas,
                text_rect,
                &segment.label,
                &segment_style,
                TextAlign::Left,
            );
        }
        let _ = cr.restore();
    }
}

fn draw_browser_glyph_button(
    canvas: &Canvas,
    ui_style: &UiStyle,
    rect: Rect,
    glyph: &str,
    colour: Paint,
) {
    let mut text_style = TextStyle::new(14.0, colour).bold();
    text_style.family = ui_style.font_family.clone();
    let layout = canvas.pango_layout_logical(glyph, &text_style);
    let metrics = canvas.layout_metrics(&layout);
    let dx = ((metrics.ink_x + metrics.ink_width / 2.0)
        - (metrics.logical_x + metrics.logical_width / 2.0))
        .round();
    let margin_end = if dx > 0.0 { dx * 2.0 } else { 0.0 };
    let content = Rect::new(
        rect.x + 6.0,
        rect.y + 3.0,
        (rect.width - 12.0).max(0.0),
        (rect.height - 6.0).max(0.0),
    );
    let label = Rect::new(
        content.x,
        content.y,
        (content.width - margin_end).max(0.0),
        content.height,
    );
    let x = label.x + ((label.width - metrics.logical_width) / 2.0).floor();
    let y = label.y + ((label.height - metrics.logical_height) / 2.0).floor();
    canvas.draw_layout(x, y, &layout);
}

fn draw_listing(
    canvas: &Canvas,
    window: &BrowserWindow,
    layout: &BrowserLayout,
    list: Rect,
    ui_style: &UiStyle,
    card: &tinshell_ui::card::CardPalette,
) {
    if window.rows.is_empty() {
        let empty_style = style_text(
            ui_style,
            window.style.empty_size,
            window.style.muted,
            TextStyleWeight::Normal,
        );
        draw_text(
            canvas,
            list,
            window.empty_text(),
            &empty_style,
            TextAlign::Center,
        );
        return;
    }
    let Some(columns) = &layout.columns else {
        return;
    };
    let header_style = style_text(ui_style, 12.0, window.style.muted, TextStyleWeight::Normal);
    draw_text(
        canvas,
        columns.name_header,
        "name",
        &header_style,
        TextAlign::Left,
    );
    if let Some(rect) = columns.size_header {
        draw_text(canvas, rect, "size", &header_style, TextAlign::Right);
    }
    if let Some(rect) = columns.modified_header {
        draw_text(canvas, rect, "modified", &header_style, TextAlign::Left);
    }
    let sorted_header = match window.order.key {
        SortKey::Name => Some(columns.name_header),
        SortKey::Size => columns.size_header,
        SortKey::Modified => columns.modified_header,
    };
    if let Some(rect) = sorted_header {
        let _ = canvas.draw_glyph(
            rect.right() - 6.0,
            rect.y + rect.height / 2.0,
            PREVIEW_GLYPH_CHEVRON,
            &ui_style.font_family,
            9.0,
            window.style.dim,
            TextStyleWeight::Normal,
            None,
        );
    }
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(list.x, list.y, list.width.max(0.0), list.height.max(0.0));
    cr.clip();
    let visible = layout.visible_row_range(window);
    let start = visible.start;
    let end = visible.end;
    let name_style = style_text(
        ui_style,
        window.style.font_size,
        card.ink,
        TextStyleWeight::Normal,
    );
    let meta_style = style_text(
        ui_style,
        window.style.meta_size,
        window.style.text,
        TextStyleWeight::Normal,
    );
    for index in start..end {
        let Some(entry) = window.rows.get(index) else {
            continue;
        };
        let row = row_rect(list, index, window.scroll.offset);
        let selected = window.selection == Some(index);
        if selected {
            canvas.fill_rounded_rect(row, CornerRadii::uniform(8.0), window.style.selection);
            canvas.fill_rect(
                Rect::new(row.x, row.y, 3.0, row.height),
                window.style.accent,
            );
        } else if window.hover_row == Some(index) {
            canvas.fill_rounded_rect(row, CornerRadii::uniform(8.0), window.style.hover);
        }
        draw_row_content(
            canvas,
            window,
            entry,
            row,
            columns,
            ui_style,
            &name_style,
            &meta_style,
        );
    }
    let _ = cr.restore();
    let viewport = (list.height - COLUMN_HEADER_HEIGHT).max(0.0);
    let content_height = COLUMN_HEADER_HEIGHT + window.rows.len() as f64 * ROW_HEIGHT;
    if content_height > list.height && list.height > 0.0 {
        let scroll_state = ScrollState {
            offset: window.scroll.offset,
            content: content_height,
            viewport: list.height,
        };
        let track = Rect::new(
            list.right() - 6.0,
            list.y + COLUMN_HEADER_HEIGHT,
            4.0,
            viewport,
        );
        if let Some(thumb) = scroll_state.thumb_rect(track) {
            canvas.fill_rounded_rect(thumb, CornerRadii::uniform(2.0), window.style.dim);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_row_content(
    canvas: &Canvas,
    window: &BrowserWindow,
    entry: &DirEntry,
    row: Rect,
    columns: &ColumnLayout,
    ui_style: &UiStyle,
    name_style: &TextStyle,
    meta_style: &TextStyle,
) {
    let hidden_alpha = if entry.hidden { 0.5 } else { 1.0 };
    let icon_colour = window
        .style
        .icon
        .with_alpha(window.style.icon.a * hidden_alpha);
    let glyph_center_x = columns.name_column.x + 4.0 + window.style.icon_size / 2.0;
    let _ = canvas.draw_glyph(
        glyph_center_x,
        row.y + row.height / 2.0,
        glyph_for(entry),
        &ui_style.font_family,
        window.style.icon_size,
        icon_colour,
        TextStyleWeight::Normal,
        None,
    );
    let name_x = columns.name_column.x + 4.0 + window.style.icon_size + 4.0;
    let name_rect = Rect::new(
        name_x,
        row.y,
        (columns.name_column.right() - name_x - 4.0).max(0.0),
        row.height,
    );
    let mut row_name_style = name_style.clone();
    row_name_style.colour = name_style
        .colour
        .with_alpha(name_style.colour.a * hidden_alpha);
    draw_text(
        canvas,
        name_rect,
        &entry.display_name,
        &row_name_style,
        TextAlign::Left,
    );
    if let Some(size_column) = columns.size_column {
        let size_text = listing_size_text(entry);
        draw_text(
            canvas,
            Rect::new(
                size_column.x,
                row.y,
                (size_column.width - 4.0).max(0.0),
                row.height,
            ),
            &size_text,
            meta_style,
            TextAlign::Right,
        );
    }
    if let Some(modified_column) = columns.modified_column {
        let modified_text = listing_modified_text(entry);
        draw_text(
            canvas,
            Rect::new(
                modified_column.x,
                row.y,
                (modified_column.width - 4.0).max(0.0),
                row.height,
            ),
            &modified_text,
            meta_style,
            TextAlign::Left,
        );
    }
}

fn draw_preview(
    canvas: &Canvas,
    window: &BrowserWindow,
    layout: &BrowserLayout,
    preview_layout: &PreviewLayout,
    ui_style: &UiStyle,
    card: &tinshell_ui::card::CardPalette,
) {
    if window.preview.mode != PreviewMode::Full
        && let Some(divider) = layout.divider_x
    {
        canvas.fill_rect(
            Rect::new(
                divider,
                preview_layout.pane.y,
                1.0,
                preview_layout.pane.height,
            ),
            window.style.hairline,
        );
    }
    let note_size = window.style.meta_size;
    let view = preview_layout.view;
    match &window.preview.content {
        PreviewContent::Empty => {
            let _ = canvas.draw_glyph(
                view.x + view.width / 2.0,
                view.y + view.height / 2.0 - 8.0,
                crate::preview::PREVIEW_GLYPH_FILE,
                &ui_style.font_family,
                window.style.icon_size * 2.0,
                window.style.dim,
                TextStyleWeight::Normal,
                None,
            );
            let note_style = style_text(
                ui_style,
                note_size,
                window.style.muted,
                TextStyleWeight::Normal,
            );
            draw_text(
                canvas,
                Rect::new(view.x, view.y + view.height / 2.0 + 14.0, view.width, 18.0),
                "nothing selected",
                &note_style,
                TextAlign::Center,
            );
        }
        PreviewContent::Placeholder { glyph, note } => {
            let _ = canvas.draw_glyph(
                view.x + view.width / 2.0,
                view.y + view.height / 2.0 - 8.0,
                glyph,
                &ui_style.font_family,
                window.style.icon_size * 2.0,
                window.style.dim,
                TextStyleWeight::Normal,
                None,
            );
            let note_style = style_text(
                ui_style,
                note_size,
                window.style.muted,
                TextStyleWeight::Normal,
            );
            draw_text(
                canvas,
                Rect::new(view.x, view.y + view.height / 2.0 + 14.0, view.width, 18.0),
                note,
                &note_style,
                TextAlign::Center,
            );
        }
        PreviewContent::Still { png, width, height } => {
            if *width > 0
                && *height > 0
                && let Ok(surface) = decode_still(png)
            {
                let fitted = fit_rect(f64::from(*width), f64::from(*height), view);
                let top = Rect::new(
                    fitted.x,
                    view.y,
                    fitted.width,
                    fitted.height.min(view.height),
                );
                paint_image(canvas, &surface, top, 1.0);
            }
        }
    }
    if let (Some(caption), Some(entry)) = (&preview_layout.caption, &window.preview.current) {
        let caption_style = style_text(
            ui_style,
            note_size,
            window.style.text,
            TextStyleWeight::Normal,
        );
        draw_text(
            canvas,
            *caption,
            &entry.display_name,
            &caption_style,
            TextAlign::Left,
        );
    }
    if let Some(details) = &preview_layout.details {
        let label_style = style_text(
            ui_style,
            note_size,
            window.style.dim,
            TextStyleWeight::Normal,
        );
        let value_style = style_text(
            ui_style,
            note_size,
            window.style.icon,
            TextStyleWeight::Normal,
        );
        let mut y = details.y;
        for row in &window.preview.details {
            if y + 16.0 > details.bottom() + 0.5 {
                break;
            }
            draw_text(
                canvas,
                Rect::new(details.x, y, 70.0, 16.0),
                &row.label,
                &label_style,
                TextAlign::Left,
            );
            draw_text(
                canvas,
                Rect::new(details.x + 76.0, y, (details.width - 76.0).max(0.0), 16.0),
                &row.value,
                &value_style,
                TextAlign::Left,
            );
            y += 18.0;
        }
    }
    if let Some(button) = preview_layout.open_button {
        canvas.fill_rounded_rect(button, CornerRadii::uniform(8.0), window.style.accent);
        let button_style = style_text(
            ui_style,
            tinshell_ui::card::CARD_ACTION_FONT_SIZE,
            PRIMARY_INK,
            TextStyleWeight::SemiBold,
        );
        draw_text(canvas, button, "open", &button_style, TextAlign::Center);
    }
    let _ = card;
}

fn draw_status(
    canvas: &Canvas,
    window: &BrowserWindow,
    layout: &BrowserLayout,
    ui_style: &UiStyle,
) {
    let text_style = style_text(ui_style, 12.0, window.style.muted, TextStyleWeight::Normal);
    let rect = Rect::new(
        layout.status.x + 10.0,
        layout.status.y + 4.0,
        (layout.status.width - 20.0).max(0.0),
        (layout.status.height - 10.0).max(0.0),
    );
    draw_text(
        canvas,
        rect,
        &window.status.text,
        &text_style,
        TextAlign::Left,
    );
}

/// Render one browser frame into a Cairo surface.
pub fn render_browser_surface(
    window: &BrowserWindow,
    scale: f64,
) -> Result<cairo::ImageSurface, UiError> {
    HeadlessSurface::render(
        RenderTarget::new(window.width.max(520.0), window.height.max(360.0), scale),
        |canvas| draw_browser(canvas, window),
    )
}

/// Render one browser frame as PNG bytes.
pub fn render_browser_png(window: &BrowserWindow, scale: f64) -> Result<Vec<u8>, UiError> {
    HeadlessSurface::render_png(
        RenderTarget::new(window.width.max(520.0), window.height.max(360.0), scale),
        |canvas| draw_browser(canvas, window),
    )
}

#[cfg(test)]
fn render_rgba(window: &BrowserWindow, scale: f64) -> (i32, i32, usize, Vec<u8>) {
    let surface = HeadlessSurface::render(
        RenderTarget::new(window.width.max(520.0), window.height.max(360.0), scale),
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
        assert_eq!(layout.list, Some(Rect::new(0.0, 45.0, 620.0, 319.0)));
        assert_eq!(layout.status, Rect::new(0.0, 364.0, 620.0, 26.0));
        let columns = layout.columns.unwrap();
        assert_eq!(columns.modified_column.unwrap().width, 96.0);
        assert_eq!(columns.size_column.unwrap().width, 72.0);
        assert_eq!(
            row_rect(layout.list.unwrap(), 0, 0.0),
            Rect::new(2.0, 77.0, 616.0, 32.0)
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
        let selected = pixel(&image, 300, 77 + 34 + 16);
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
        let window = sample_window(false, 620.0, 390.0);
        let mut options = sample_options();
        options.preview_settings = PreviewSettings {
            enabled: true,
            mode: PreviewMode::Pane,
            width: 260,
        };
        let mut pane_window = BrowserWindow::new(3, "/tmp/demo", options);
        pane_window.items = sample_entries();
        pane_window.rerender();
        let layout = compute_layout(&pane_window);
        assert_eq!(layout.preview.as_ref().unwrap().pane.width, 260.0);
        assert_eq!(layout.list.unwrap().width, 620.0 - 260.0 - 1.0);
        assert_eq!(layout.divider_x, Some(359.0));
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
        let _ = window.scroll.offset;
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
}
