//! Shared breadcrumb path navigator used by Files and the portal chooser.
//!
//! The layout, horizontal scrolling, edge indicators, thin overflow scrollbar,
//! hover glow and hit boxes match the Files header path strip.

use std::rc::Rc;

use tinshell_draw::{Canvas, CornerRadii, Paint, Rect, TextStyle, TextStyleWeight};

use crate::card::{PathBarItem, path_bar_items};
use crate::glow::{self, HOVER_GLOW_BLUR, HOVER_GLOW_COLOUR};
use crate::pango::Layout;
use crate::scroll::{
    SCROLLBAR_MIN_THUMB, SCROLLBAR_THIN_ALPHA, SCROLLBAR_THIN_WIDTH, ScrollState, Scrollbar,
    ScrollbarOrientation, ScrollbarSpec, ScrollbarVisibility,
};
use crate::style::UiStyle;

/// Path label font size.
pub const PATH_FONT_SIZE: f64 = 13.0;
/// Horizontal inner padding of one path segment.
pub const PATH_PAD_X: f64 = 8.0;
/// Vertical inner padding of one path segment.
pub const PATH_PAD_Y: f64 = 3.0;
/// Inner label height of one path segment.
pub const PATH_CONTENT_HEIGHT: f64 = 28.0;
/// Path header strip height.
pub const PATH_BAR_HEIGHT: f64 = 34.0;
/// Cut-off overflow indicator width.
pub const PATH_INDICATOR_WIDTH: f64 = 1.0;
/// Cut-off overflow indicator height.
pub const PATH_INDICATOR_HEIGHT: f64 = 20.0;
/// Separator chevron font size.
pub const SEPARATOR_FONT_SIZE: f64 = 13.0;
/// Gap between adjacent breadcrumb entries.
pub const PATH_SEGMENT_GAP: f64 = 2.0;
/// Chevron glyph between path segments.
pub const PATH_CHEVRON: &str = "\u{f0142}";

/// Non-interactive thin overflow scrollbar painted under the path strips.
pub const PATH_BAR_SCROLLBAR_SPEC: ScrollbarSpec = ScrollbarSpec {
    orientation: ScrollbarOrientation::Horizontal,
    visibility: ScrollbarVisibility::OverflowOnly,
    retractible: false,
    interactive: false,
    thin_width: SCROLLBAR_THIN_WIDTH,
    hit_width: 0.0,
    rest_radius: 1.0,
    inset: 1.0,
    margin: 4.0,
    min_thumb_length: SCROLLBAR_MIN_THUMB,
    colour: Paint::new(1.0, 1.0, 1.0, 1.0),
    thin_alpha: SCROLLBAR_THIN_ALPHA,
    transition_ms: 0.0,
    proximity_px: 0.0,
    retract_delay_ms: 0.0,
};

/// Measured breadcrumb entry before horizontal placement.
#[derive(Debug, Clone, PartialEq)]
pub struct BreadcrumbBase {
    pub label: Rc<str>,
    pub target: Rc<str>,
    pub current: bool,
    pub width: f64,
}

/// One placed breadcrumb entry in painted coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct BreadcrumbSegment {
    pub label: Rc<str>,
    pub target: Rc<str>,
    pub current: bool,
    pub rect: Rect,
}

/// Horizontal scrolling geometry for the breadcrumb path strip.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PathScrollLayout {
    pub offset: f64,
    pub max_offset: f64,
    pub content_width: f64,
    pub viewport_width: f64,
    pub left_indicator: Option<Rect>,
    pub right_indicator: Option<Rect>,
    pub horizontal_scrollbar: Option<Rect>,
}

impl PathScrollLayout {
    pub fn none(area: Rect) -> Self {
        Self {
            offset: 0.0,
            max_offset: 0.0,
            content_width: 0.0,
            viewport_width: area.width.max(0.0),
            left_indicator: None,
            right_indicator: None,
            horizontal_scrollbar: None,
        }
    }
}

/// Placed breadcrumb strip and its scroll geometry.
#[derive(Debug, Clone, PartialEq)]
pub struct PathNavigatorLayout {
    pub area: Rect,
    pub segments: Vec<BreadcrumbSegment>,
    pub path_scroll: PathScrollLayout,
}

/// Palette for the shared path navigator.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PathNavigatorPalette {
    pub ink: Paint,
    pub dim: Paint,
    pub accent: Paint,
}

/// Hover and drop-hover state for one drawn path strip.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PathNavigatorState {
    pub hovered: Option<usize>,
    pub drop_target: Option<usize>,
    pub drop_pulse: f64,
}

fn text_style(font_family: &str, size: f64, colour: Paint, weight: TextStyleWeight) -> TextStyle {
    let mut style = TextStyle::new(size, colour);
    style.family = font_family.to_string();
    style.weight = weight;
    style
}

thread_local! {
    static PATH_TEXT_WIDTHS: std::cell::RefCell<std::collections::HashMap<String, f64>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

fn measure_text(font_family: &str, text: &str, size: f64, weight: TextStyleWeight) -> f64 {
    let weight_tag = match weight {
        TextStyleWeight::Normal => 0u8,
        TextStyleWeight::SemiBold => 1,
        TextStyleWeight::Bold => 2,
    };
    let key = format!("{font_family}|{text}|{}|{weight_tag}", size.to_bits());
    if let Some(width) = PATH_TEXT_WIDTHS.with(|cache| cache.borrow().get(&key).copied()) {
        return width;
    }
    let mut width = 0.0;
    let _ = crate::HeadlessSurface::render(crate::RenderTarget::new(1.0, 1.0, 1.0), |canvas| {
        let style = text_style(font_family, size, Paint::new(1.0, 1.0, 1.0, 1.0), weight);
        let layout = canvas.pango_layout_logical(text, &style);
        width = canvas.layout_metrics(&layout).logical_width.ceil();
    });
    PATH_TEXT_WIDTHS.with(|cache| {
        cache.borrow_mut().insert(key, width);
    });
    width
}

/// Measure path bar items into breadcrumb bases with Files' widths.
pub fn breadcrumb_bases(style: &UiStyle, items: &[PathBarItem]) -> Vec<BreadcrumbBase> {
    let mut bases = Vec::new();
    for item in items {
        match item {
            PathBarItem::Segment(segment) => {
                let label = if segment.target == "/" {
                    "/".to_string()
                } else {
                    segment.label.clone()
                };
                let width = measure_text(
                    &style.font_family,
                    &label,
                    PATH_FONT_SIZE,
                    TextStyleWeight::Normal,
                ) + 2.0 * PATH_PAD_X;
                bases.push(BreadcrumbBase {
                    label: Rc::from(label),
                    target: Rc::from(segment.target.as_str()),
                    current: segment.current,
                    width,
                });
            }
            PathBarItem::Separator => {
                let width = measure_text(
                    &style.font_family,
                    PATH_CHEVRON,
                    SEPARATOR_FONT_SIZE,
                    TextStyleWeight::Normal,
                );
                bases.push(BreadcrumbBase {
                    label: Rc::from(PATH_CHEVRON),
                    target: Rc::from(""),
                    current: false,
                    width,
                });
            }
        }
    }
    bases
}

/// Breadcrumb bases directly from an absolute path string.
pub fn breadcrumb_bases_for_path(style: &UiStyle, path: &str) -> Vec<BreadcrumbBase> {
    breadcrumb_bases(style, &path_bar_items(path))
}

/// Total width of placed breadcrumb bases including inter-entry gaps.
pub fn breadcrumb_content_width(bases: &[BreadcrumbBase]) -> f64 {
    bases.iter().map(|base| base.width).sum::<f64>()
        + bases.len().saturating_sub(1) as f64 * PATH_SEGMENT_GAP
}

/// Lay out the breadcrumb strip in `area`, translating cached base widths by
/// the clamped scroll offset. `scroll = None` follows the path tail.
pub fn layout_path_navigator(
    area: Rect,
    scroll: Option<f64>,
    bases: &[BreadcrumbBase],
) -> PathNavigatorLayout {
    let content_width = breadcrumb_content_width(bases);
    let viewport_width = area.width.max(0.0);
    let max_offset = (content_width - viewport_width).max(0.0);
    let offset = scroll.unwrap_or(max_offset).clamp(0.0, max_offset);
    let mut placements = Vec::with_capacity(bases.len());
    let mut x = 0.0;
    for (index, base) in bases.iter().enumerate() {
        if index > 0 {
            x += PATH_SEGMENT_GAP;
        }
        placements.push(BreadcrumbSegment {
            label: base.label.clone(),
            target: base.target.clone(),
            current: base.current,
            rect: Rect::new(area.x - offset + x, area.y, base.width, PATH_BAR_HEIGHT),
        });
        x += base.width;
    }
    let indicator_width = PATH_INDICATOR_WIDTH.min(viewport_width);
    let indicator_height = PATH_INDICATOR_HEIGHT.min(area.height).max(0.0);
    let indicator_y = area.y + (area.height - indicator_height) / 2.0;
    let left_indicator = (offset > 0.0 && indicator_width > 0.0)
        .then(|| Rect::new(area.x, indicator_y, indicator_width, indicator_height));
    let right_indicator = (offset < max_offset && indicator_width > 0.0).then(|| {
        Rect::new(
            area.right() - indicator_width,
            indicator_y,
            indicator_width,
            indicator_height,
        )
    });
    let horizontal_scrollbar = (max_offset > 0.0)
        .then(|| {
            Scrollbar::new(PATH_BAR_SCROLLBAR_SPEC)
                .layout(
                    area,
                    &ScrollState {
                        offset,
                        content: content_width,
                        viewport: viewport_width,
                    },
                )
                .map(|layout| layout.thumb)
        })
        .flatten();
    PathNavigatorLayout {
        area,
        segments: placements,
        path_scroll: PathScrollLayout {
            offset,
            max_offset,
            content_width,
            viewport_width,
            left_indicator,
            right_indicator,
            horizontal_scrollbar,
        },
    }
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

fn aligned_xy(
    rect: Rect,
    metrics: &tinshell_draw::LayoutMetrics,
    xalign: f64,
    yalign: f64,
) -> (f64, f64) {
    let pixel_width = metrics.logical_width.ceil();
    let pixel_height = metrics.logical_height.ceil();
    (
        rect.x + ((rect.width - pixel_width) * xalign).floor(),
        rect.y + ((rect.height - pixel_height) * yalign).floor(),
    )
}

/// Paint the breadcrumb strip, edge indicators and overflow scrollbar. Returns
/// the number of visible segments drawn so callers can keep cache statistics.
pub fn draw_path_navigator(
    canvas: &Canvas,
    style: &UiStyle,
    layout: &PathNavigatorLayout,
    palette: PathNavigatorPalette,
    state: PathNavigatorState,
) -> usize {
    let area = layout.area;
    let cr = canvas.context();
    let _ = cr.save();
    let mut clip_left = area.x;
    let mut clip_right = area.right();
    if layout.path_scroll.left_indicator.is_some() {
        clip_left += PATH_INDICATOR_WIDTH.min(area.width);
    }
    if layout.path_scroll.right_indicator.is_some() {
        clip_right = (clip_right - PATH_INDICATOR_WIDTH).max(clip_left);
    }
    let strip = Rect::new(
        clip_left,
        area.y,
        (clip_right - clip_left).max(0.0),
        area.height,
    );
    let glow_clip = glow::glow_clip_rect(strip, HOVER_GLOW_BLUR);
    cr.rectangle(
        glow_clip.x,
        glow_clip.y,
        glow_clip.width.max(0.0),
        glow_clip.height.max(0.0),
    );
    cr.clip();
    let mut drawn = 0;
    for (index, segment) in layout.segments.iter().enumerate() {
        if segment.rect.right() <= strip.x || segment.rect.x >= strip.right() {
            continue;
        }
        drawn += 1;
        let drop_hovered = state.drop_target == Some(index);
        let hovered = state.hovered == Some(index) || drop_hovered;
        let draw_text =
            |label: Rect, text_layout: &Layout, metrics: &tinshell_draw::LayoutMetrics| {
                if hovered {
                    let (x, y) = aligned_xy(label, metrics, 0.0, 0.5);
                    let glow_alpha = if drop_hovered { state.drop_pulse } else { 1.0 };
                    let draw_glow = |target: &Canvas| {
                        glow::draw_text_glow(
                            target,
                            text_layout,
                            x,
                            y,
                            metrics,
                            HOVER_GLOW_COLOUR,
                            HOVER_GLOW_BLUR,
                        );
                    };
                    if glow_alpha < 1.0 {
                        canvas.paint_group(glow_alpha.clamp(0.0, 1.0), draw_glow);
                    } else {
                        draw_glow(canvas);
                    }
                }
                let inner = canvas.context();
                let _ = inner.save();
                inner.rectangle(
                    strip.x,
                    strip.y,
                    strip.width.max(0.0),
                    strip.height.max(0.0),
                );
                inner.clip();
                let (x, y) = aligned_xy(label, metrics, 0.0, 0.5);
                draw_layout_hclip(canvas, x, y, text_layout);
                let _ = inner.restore();
            };
        if segment.target.is_empty() {
            let colour = if hovered { palette.ink } else { palette.dim };
            let weight = if hovered {
                TextStyleWeight::Bold
            } else {
                TextStyleWeight::Normal
            };
            let text_style = text_style(&style.font_family, SEPARATOR_FONT_SIZE, colour, weight);
            let text_layout = canvas.pango_layout_logical(&segment.label, &text_style);
            let metrics = canvas.layout_metrics(&text_layout);
            let label = Rect::new(segment.rect.x, area.y, segment.rect.width, PATH_BAR_HEIGHT);
            draw_text(label, &text_layout, &metrics);
            continue;
        }
        let colour = if segment.current {
            palette.accent
        } else {
            palette.ink
        };
        let text_style = text_style(
            &style.font_family,
            PATH_FONT_SIZE,
            colour,
            TextStyleWeight::Bold,
        );
        let text_layout = canvas.pango_layout_logical(&segment.label, &text_style);
        let metrics = canvas.layout_metrics(&text_layout);
        let label = Rect::new(
            segment.rect.x + PATH_PAD_X,
            segment.rect.y + PATH_PAD_Y,
            (segment.rect.width - 2.0 * PATH_PAD_X).max(0.0),
            PATH_CONTENT_HEIGHT,
        );
        draw_text(label, &text_layout, &metrics);
    }
    let _ = cr.restore();
    for rect in [
        layout.path_scroll.left_indicator,
        layout.path_scroll.right_indicator,
    ]
    .into_iter()
    .flatten()
    {
        canvas.fill_rounded_rect_masked(
            rect,
            CornerRadii::uniform(rect.width / 2.0),
            palette.dim.with_alpha(0.32),
        );
    }
    if layout.path_scroll.max_offset > 0.0 {
        let scroll_state = ScrollState {
            offset: layout.path_scroll.offset,
            content: layout.path_scroll.content_width,
            viewport: layout.path_scroll.viewport_width,
        };
        let _ = Scrollbar::new(PATH_BAR_SCROLLBAR_SPEC).paint(canvas, area, &scroll_state);
    }
    drawn
}

/// Clipped clickable segment boxes in the same order as `layout.segments`.
pub fn breadcrumb_hit_boxes(layout: &PathNavigatorLayout) -> Vec<(Rect, usize)> {
    let area = layout.area;
    let mut content_left = area.x;
    let mut content_right = area.right();
    if layout.path_scroll.left_indicator.is_some() {
        content_left += PATH_INDICATOR_WIDTH.min(area.width);
    }
    if layout.path_scroll.right_indicator.is_some() {
        content_right = (content_right - PATH_INDICATOR_WIDTH).max(content_left);
    }
    let mut hits = Vec::new();
    for (index, segment) in layout.segments.iter().enumerate() {
        if segment.rect.right() <= content_left || segment.rect.x >= content_right {
            continue;
        }
        let left = segment.rect.x.max(content_left);
        let right = segment.rect.right().min(content_right);
        if right > left {
            hits.push((
                Rect::new(left, segment.rect.y, right - left, segment.rect.height),
                index,
            ));
        }
    }
    hits
}

/// Trailing empty path strip rectangle after the last segment; clicking it
/// opens the path editor as in Files.
pub fn breadcrumb_tail_rect(layout: &PathNavigatorLayout) -> Option<Rect> {
    let area = layout.area;
    let tail_start = layout
        .segments
        .iter()
        .rev()
        .find(|segment| !segment.target.is_empty())
        .map(|segment| segment.rect.right())
        .unwrap_or(area.x)
        .clamp(area.x, area.right());
    let width = (area.right() - tail_start).max(0.0);
    (width > 0.0).then(|| Rect::new(tail_start, area.y, width, area.height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_navigator_reuses_base_widths_and_scrolls_to_the_tail() {
        let style = UiStyle::builtin();
        let bases =
            breadcrumb_bases_for_path(&style, "/tmp/tinshell-fixture/dev/tinshell-rs/crates");
        let area = Rect::new(110.0, 6.0, 200.0, 34.0);
        let auto = layout_path_navigator(area, None, &bases);
        assert_eq!(auto.segments[0].label.as_ref(), "/");
        assert!(auto.path_scroll.max_offset > 0.0);
        assert_eq!(auto.path_scroll.offset, auto.path_scroll.max_offset);
        assert!(auto.path_scroll.left_indicator.is_some());
        assert!(auto.path_scroll.right_indicator.is_none());
        let last = auto.segments.last().unwrap();
        assert!((last.rect.right() - area.right()).abs() < 1e-6);
        assert!(auto.path_scroll.horizontal_scrollbar.is_some());
        let hits = breadcrumb_hit_boxes(&auto);
        assert!(hits.len() < auto.segments.len());
        assert!(breadcrumb_tail_rect(&auto).is_none());
        let short = breadcrumb_bases_for_path(&style, "/home");
        let fitted = layout_path_navigator(area, None, &short);
        let tail = breadcrumb_tail_rect(&fitted).unwrap();
        assert!((tail.x - fitted.segments.last().unwrap().rect.right()).abs() < 1e-6);
    }
}
