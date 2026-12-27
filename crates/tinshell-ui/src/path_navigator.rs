//! Shared breadcrumb path navigator used by Files and the portal chooser.
//!
//! The layout, horizontal scrolling, edge indicators, thin overflow scrollbar,
//! hover glow and hit boxes match the Files header path strip.

use std::rc::Rc;

use tinshell_draw::{Canvas, CornerRadii, Paint, Rect, TextStyle, TextStyleWeight};

use crate::card::{PathBarItem, path_bar_items};
use crate::glow::{self, HOVER_GLOW_BLUR, HOVER_GLOW_COLOUR};
use crate::pango::Layout;
use crate::popup_surface::{self, PopupFade, PopupSurfaceCache, frosted_menu_spec};
use crate::scroll::{
    SCROLLBAR_MIN_THUMB, SCROLLBAR_THIN_ALPHA, SCROLLBAR_THIN_WIDTH, ScrollState, Scrollbar,
    ScrollbarOrientation, ScrollbarSpec, ScrollbarVisibility,
};
use crate::style::UiStyle;
use crate::text::{aligned_text_xy, draw_layout_hclip};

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

/// Breadcrumb sibling popup row height.
pub const BREADCRUMB_MENU_ROW_HEIGHT: f64 = 24.0;
/// Breadcrumb sibling popup label font size.
pub const BREADCRUMB_MENU_FONT_SIZE: f64 = 12.0;
/// Horizontal label padding inside the sibling popup.
pub const BREADCRUMB_MENU_PAD_X: f64 = glow::HOVER_GLOW_EXTENT + 4.0;
/// Vertical glow padding around sibling popup rows.
pub const BREADCRUMB_MENU_GLOW_PAD_Y: f64 = glow::HOVER_GLOW_EXTENT;
pub const BREADCRUMB_MENU_OUTER_PAD: f64 = 2.0;
pub const BREADCRUMB_MENU_GAP: f64 = 4.0;
pub const BREADCRUMB_MENU_MIN_WIDTH: f64 = 96.0;
pub const BREADCRUMB_MENU_MAX_WIDTH: f64 = 260.0;
pub const BREADCRUMB_MENU_MAX_HEIGHT: f64 = 240.0;
const BREADCRUMB_H_SCROLLBAR_BAND: f64 = 8.0;
/// Interactive horizontal scrollbar for overflow sibling names.
pub const BREADCRUMB_H_SCROLLBAR_SPEC: ScrollbarSpec = ScrollbarSpec {
    orientation: ScrollbarOrientation::Horizontal,
    visibility: ScrollbarVisibility::OverflowOnly,
    retractible: false,
    interactive: true,
    thin_width: SCROLLBAR_THIN_WIDTH,
    hit_width: 8.0,
    rest_radius: 1.0,
    inset: 4.0,
    margin: 8.0,
    min_thumb_length: SCROLLBAR_MIN_THUMB,
    colour: Paint::new(1.0, 1.0, 1.0, 1.0),
    thin_alpha: SCROLLBAR_THIN_ALPHA,
    transition_ms: 0.0,
    proximity_px: 0.0,
    retract_delay_ms: 0.0,
};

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

impl BreadcrumbSegment {
    /// True for a chevron separator between clickable path entries.
    pub fn is_separator(&self) -> bool {
        self.target.is_empty()
    }
}

/// Index of the breadcrumb entry or separator chevron at `(x, y)`.
pub fn breadcrumb_segment_at(layout: &PathNavigatorLayout, x: f64, y: f64) -> Option<usize> {
    breadcrumb_hit_boxes(layout)
        .into_iter()
        .find_map(|(rect, index)| {
            (x >= rect.x && x < rect.right() && y >= rect.y && y < rect.bottom()).then_some(index)
        })
}

/// Index of the separator chevron at `(x, y)`, when the point hits one.
pub fn breadcrumb_arrow_at(layout: &PathNavigatorLayout, x: f64, y: f64) -> Option<usize> {
    let index = breadcrumb_segment_at(layout, x, y)?;
    layout
        .segments
        .get(index)
        .filter(|segment| segment.is_separator())?;
    Some(index)
}

/// Painted rectangle of one separator chevron in `layout`.
pub fn breadcrumb_separator_rect(layout: &PathNavigatorLayout, index: usize) -> Option<Rect> {
    layout
        .segments
        .get(index)
        .filter(|segment| segment.is_separator())
        .map(|segment| segment.rect)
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
                draw_path_segment_text(
                    canvas,
                    strip,
                    label,
                    text_layout,
                    metrics,
                    hovered,
                    drop_hovered.then_some(state.drop_pulse),
                );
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

#[allow(clippy::too_many_arguments)]
fn draw_path_segment_text(
    canvas: &Canvas,
    strip: Rect,
    label: Rect,
    text_layout: &Layout,
    metrics: &tinshell_draw::LayoutMetrics,
    hovered: bool,
    drop_pulse: Option<f64>,
) {
    if hovered {
        let (x, y) = aligned_text_xy(label, metrics, 0.0, 0.5);
        let glow_alpha = drop_pulse.unwrap_or(1.0);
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
    let (x, y) = aligned_text_xy(label, metrics, 0.0, 0.5);
    draw_layout_hclip(canvas, x, y, text_layout);
    let _ = inner.restore();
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

mod popup;
pub use popup::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breadcrumb_segment_lookup_includes_separator_chevrons() {
        let style = UiStyle::builtin();
        let bases = breadcrumb_bases_for_path(&style, "/srv/docs");
        let area = Rect::new(20.0, 4.0, 700.0, 34.0);
        let layout = layout_path_navigator(area, None, &bases);
        let separator = layout
            .segments
            .iter()
            .position(|segment| segment.is_separator())
            .expect("separator chevron");
        let rect = breadcrumb_separator_rect(&layout, separator).expect("separator rect");
        let center = (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
        assert_eq!(
            breadcrumb_segment_at(&layout, center.0, center.1),
            Some(separator)
        );
        assert_eq!(
            breadcrumb_arrow_at(&layout, center.0, center.1),
            Some(separator)
        );
        let target = layout
            .segments
            .iter()
            .position(|segment| !segment.is_separator())
            .expect("path target");
        let rect = layout.segments[target].rect;
        let center = (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
        assert_eq!(
            breadcrumb_segment_at(&layout, center.0, center.1),
            Some(target)
        );
        assert_eq!(breadcrumb_arrow_at(&layout, center.0, center.1), None);
        assert_eq!(breadcrumb_separator_rect(&layout, target), None);
        assert_eq!(breadcrumb_segment_at(&layout, -10.0, -10.0), None);
    }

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
    fn temp_popup_root(name: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!(
            "tinshell-ui-path-nav-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("work")).unwrap();
        root
    }

    #[test]
    fn sibling_popup_lists_sorted_directories_and_marks_current() {
        let root = temp_popup_root("siblings");
        for name in ["zeta", "Alpha", "beta"] {
            std::fs::create_dir_all(root.join(name)).unwrap();
        }
        std::fs::write(root.join("file.txt"), b"x").unwrap();
        let work = root.join("work").to_string_lossy().into_owned();
        let items = path_bar_items(&work);
        let arrow = items
            .iter()
            .enumerate()
            .find_map(|(index, item)| match item {
                PathBarItem::Segment(segment) if segment.target == work => index.checked_sub(1),
                _ => None,
            })
            .unwrap();
        let menu = open_breadcrumb_popup(&items, arrow).unwrap();
        assert_eq!(menu.parent, root.to_string_lossy());
        let labels: Vec<&str> = menu
            .entries
            .iter()
            .map(|entry| entry.label.as_str())
            .collect();
        assert_eq!(labels, vec!["Alpha", "beta", "work", "zeta"]);
        assert_eq!(menu.entries.iter().filter(|entry| entry.current).count(), 1);
        assert!(
            menu.entries
                .iter()
                .any(|entry| entry.label == "work" && entry.current)
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn sibling_popup_layout_rows_containment_scroll_and_key_routing() {
        let root = temp_popup_root("layout");
        for index in 0..40 {
            std::fs::create_dir_all(root.join(format!("dir-{index:02}"))).unwrap();
        }
        let work = root.join("work").to_string_lossy().into_owned();
        let items = path_bar_items(&work);
        let arrow_index = items
            .iter()
            .enumerate()
            .find_map(|(index, item)| match item {
                PathBarItem::Segment(segment) if segment.target == work => index.checked_sub(1),
                _ => None,
            })
            .unwrap();
        let mut menu = open_breadcrumb_popup(&items, arrow_index).unwrap();
        let style = UiStyle::builtin();
        let layout = layout_breadcrumb_popup(
            &menu,
            Rect::new(40.0, 6.0, 16.0, 34.0),
            Rect::new(0.0, 0.0, 520.0, 360.0),
            &style,
        );
        assert!(layout.max_scroll > 0.0);
        assert!(!layout.rows.is_empty());
        let (first_rect, first_index) = breadcrumb_popup_hit_rows(&layout)[0];
        assert_eq!(first_index, 0);
        assert_eq!(
            breadcrumb_popup_row_at(&layout, first_rect.x + 2.0, first_rect.y + 2.0),
            Some(0)
        );
        assert!(breadcrumb_popup_contains(
            &layout,
            layout.rect.x + 1.0,
            layout.rect.y + 1.0
        ));
        assert!(!breadcrumb_popup_contains(&layout, 0.0, 359.0));
        let changed = scroll_breadcrumb_popup(&mut menu, &layout, 0.0, 60.0);
        assert!(changed);
        assert_eq!(menu.scroll_offset, 60.0);
        let mut hover = None;
        let outcome = route_breadcrumb_popup_key(
            crate::Key::Down,
            crate::Modifiers::default(),
            &mut menu,
            &layout,
            &mut hover,
        );
        assert_eq!(outcome, BreadcrumbPopupKeyOutcome::None);
        assert!(hover.is_some());
        let hovered_index = hover.unwrap();
        let outcome = route_breadcrumb_popup_key(
            crate::Key::Enter,
            crate::Modifiers::default(),
            &mut menu,
            &layout,
            &mut hover,
        );
        assert_eq!(outcome, BreadcrumbPopupKeyOutcome::Activate(hovered_index));
        let outcome = route_breadcrumb_popup_key(
            crate::Key::Escape,
            crate::Modifiers::default(),
            &mut menu,
            &layout,
            &mut hover,
        );
        assert_eq!(outcome, BreadcrumbPopupKeyOutcome::Close);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn sibling_popup_fade_ticks_open_and_dismiss_closing_copy() {
        let style = UiStyle::builtin();
        let menu = BreadcrumbPopupMenu {
            arrow_index: 0,
            parent: "/".into(),
            entries: vec![BreadcrumbSiblingEntry {
                label: "alpha".into(),
                path: "/alpha".into(),
                current: true,
            }],
            scroll_offset: 0.0,
            horizontal_scroll_offset: 0.0,
        };
        let layout = layout_breadcrumb_popup(
            &menu,
            Rect::new(20.0, 6.0, 16.0, 34.0),
            Rect::new(0.0, 0.0, 400.0, 320.0),
            &style,
        );
        let mut fade = Some(PopupFade::opening(100));
        let mut closing = Some(closing_breadcrumb_popup(menu, layout, 100));
        assert!(tick_breadcrumb_popup_fade(
            &mut fade,
            &mut closing,
            100 + 140
        ));
        assert_eq!(fade.unwrap().phase, popup_surface::PopupFadePhase::Open);
        assert!(closing.is_none());
    }
}
