//! Shared card header bar geometry, glyph controls, glow painting and hit
//! regions used by Files and Annotate.

use std::cell::RefCell;
use std::collections::HashMap;

use tinshell_draw::{Canvas, CornerRadii, LayoutMetrics, Paint, Rect, TextStyle, TextStyleWeight};

use crate::glow::{self, HOVER_GLOW_BLUR, HOVER_GLOW_COLOUR};
use crate::headless::{HeadlessSurface, RenderTarget};
use crate::hit::{HitRegion, WidgetId};
use crate::pango::Layout;

/// Header side padding in logical pixels.
pub const HEADER_PAD_SIDE: f64 = 6.0;
/// Header top padding in logical pixels.
pub const HEADER_PAD_TOP: f64 = 6.0;
/// Header content height in logical pixels.
pub const HEADER_CONTENT_HEIGHT: f64 = 34.0;
/// Header bottom padding before the hairline.
pub const HEADER_PAD_BOTTOM: f64 = 4.0;
/// Header height including the bottom hairline.
pub const HEADER_HEIGHT: f64 = HEADER_PAD_TOP + HEADER_CONTENT_HEIGHT + HEADER_PAD_BOTTOM + 1.0;
/// One header glyph control width.
pub const CONTROL_WIDTH: f64 = 32.0;
/// One header glyph control height.
pub const CONTROL_HEIGHT: f64 = 34.0;
/// Horizontal inner padding of one control.
pub const CONTROL_PAD_X: f64 = 6.0;
/// Vertical inner padding of one control.
pub const CONTROL_PAD_Y: f64 = 3.0;
/// Control content width derived from the button width and padding.
pub const CONTROL_CONTENT_WIDTH: f64 = CONTROL_WIDTH - 2.0 * CONTROL_PAD_X;
/// Control content height derived from the button height and padding.
pub const CONTROL_CONTENT_HEIGHT: f64 = CONTROL_HEIGHT - 2.0 * CONTROL_PAD_Y;
/// Gap between adjacent header controls.
pub const CONTROL_GAP: f64 = 2.0;
/// Glyph font size in header controls.
pub const CONTROL_GLYPH_SIZE: f64 = 14.0;
/// Rounded selection fill radius for pressed or active controls.
pub const CONTROL_RADIUS: f64 = 8.0;

/// Header bar geometry in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeaderBarGeometry {
    pub rect: Rect,
    pub hairline_y: f64,
    pub content: Rect,
}

/// Header bar rect, hairline and padded content area for `width`.
pub fn header_bar(width: f64) -> HeaderBarGeometry {
    let rect = Rect::new(0.0, 0.0, width, HEADER_HEIGHT);
    let content = Rect::new(
        HEADER_PAD_SIDE,
        HEADER_PAD_TOP,
        (width - 2.0 * HEADER_PAD_SIDE).max(0.0),
        HEADER_CONTENT_HEIGHT,
    );
    HeaderBarGeometry {
        rect,
        hairline_y: HEADER_HEIGHT - 1.0,
        content,
    }
}

/// Header slot placements: leading and trailing controls plus the middle
/// path/title area.
#[derive(Debug, Clone, PartialEq)]
pub struct HeaderSlots {
    pub bar: HeaderBarGeometry,
    pub leading: Vec<Rect>,
    pub trailing: Vec<Rect>,
    pub middle: Rect,
    pub leading_viewport: Rect,
    pub leading_width: f64,
    pub scroll: f64,
    pub scroll_max: f64,
}

/// Clamp a leading-control row scroll offset to its overflow range.
pub fn clamp_header_scroll(scroll: f64, width: f64, leading: usize, trailing: usize) -> (f64, f64) {
    let bar = header_bar(width);
    let leading_width = if leading == 0 {
        0.0
    } else {
        leading as f64 * CONTROL_WIDTH + (leading - 1) as f64 * CONTROL_GAP
    };
    let trailing_width = if trailing == 0 {
        0.0
    } else {
        trailing as f64 * CONTROL_WIDTH + (trailing - 1) as f64 * CONTROL_GAP
    };
    let trailing_start = width - HEADER_PAD_SIDE - trailing_width;
    let viewport_width = (trailing_start - CONTROL_GAP - bar.content.x).max(0.0);
    let max = (leading_width - viewport_width).max(0.0);
    (scroll.clamp(0.0, max), max)
}

/// Place leading controls from the left, trailing controls from the right and
/// the middle path/title area between them. `scroll` shifts the leading row.
pub fn layout_header(width: f64, leading: usize, trailing: usize, scroll: f64) -> HeaderSlots {
    let bar = header_bar(width);
    let (scroll, scroll_max) = clamp_header_scroll(scroll, width, leading, trailing);
    let content = bar.content;

    let mut x = content.x;
    for _ in 0..leading {
        x += CONTROL_WIDTH + CONTROL_GAP;
    }
    let leading_end = x;
    let mut trailing_rev = Vec::with_capacity(trailing);
    let mut right = content.right();
    for _ in 0..trailing {
        let left = right - CONTROL_WIDTH;
        trailing_rev.push(Rect::new(left, content.y, CONTROL_WIDTH, CONTROL_HEIGHT));
        right = left - CONTROL_GAP;
    }
    trailing_rev.reverse();
    let trailing_start = trailing_rev
        .first()
        .map(|rect| rect.x)
        .unwrap_or(content.right());
    let leading_width = if leading == 0 {
        0.0
    } else {
        leading as f64 * CONTROL_WIDTH + (leading - 1) as f64 * CONTROL_GAP
    };
    let leading_viewport = Rect::new(
        content.x,
        content.y,
        (trailing_start - CONTROL_GAP - content.x).max(0.0),
        HEADER_CONTENT_HEIGHT,
    );

    let mut placed_leading = Vec::with_capacity(leading);
    for index in 0..leading {
        let rect_x = content.x + index as f64 * (CONTROL_WIDTH + CONTROL_GAP) - scroll;
        placed_leading.push(Rect::new(rect_x, content.y, CONTROL_WIDTH, CONTROL_HEIGHT));
    }
    let middle = Rect::new(
        leading_end,
        content.y,
        (trailing_start - CONTROL_GAP - leading_end).max(0.0),
        HEADER_CONTENT_HEIGHT,
    );

    HeaderSlots {
        bar,
        leading: placed_leading,
        trailing: trailing_rev,
        middle,
        leading_viewport,
        leading_width,
        scroll,
        scroll_max,
    }
}

/// Focusable hit region for one header control.
pub fn header_control_hit(id: WidgetId, rect: Rect) -> HitRegion {
    HitRegion::new(id, rect).focusable()
}

/// Pointer-absorbing region covering the header bar.
pub fn header_absorb_hit(id: WidgetId, width: f64) -> HitRegion {
    HitRegion::new(id, Rect::new(0.0, 0.0, width, HEADER_HEIGHT))
}

/// Per-frame visual and interaction state of one header control.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct HeaderButtonState {
    pub enabled: bool,
    pub hovered: bool,
    pub pressed: bool,
    pub active: bool,
    pub focused: bool,
}

impl HeaderButtonState {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            ..Self::default()
        }
    }
}

/// Paint the header hairline across `width`.
pub fn draw_header_hairline(canvas: &Canvas, width: f64, hairline: Paint) {
    canvas.fill_rect(Rect::new(0.0, HEADER_HEIGHT - 1.0, width, 1.0), hairline);
}

/// Paint the rounded selection background of a pressed, non-active control.
/// Active controls paint their glyph in the selection colour with a glow
/// instead of a rectangular fill.
pub fn draw_header_button_background(
    canvas: &Canvas,
    rect: Rect,
    selection: Paint,
    state: HeaderButtonState,
) {
    if state.enabled && state.pressed && !state.active {
        canvas.fill_rounded_rect_masked(rect, CornerRadii::uniform(CONTROL_RADIUS), selection);
    }
}

/// Paint one header glyph with optical centring and optional hover glow,
/// matching the Files header controls.
pub fn draw_header_glyph(
    canvas: &Canvas,
    font_family: &str,
    rect: Rect,
    glyph: &str,
    colour: Paint,
    glow: bool,
) {
    draw_header_glyph_coloured(
        canvas,
        font_family,
        rect,
        glyph,
        colour,
        glow.then_some(HOVER_GLOW_COLOUR),
    );
}

fn draw_header_glyph_coloured(
    canvas: &Canvas,
    font_family: &str,
    rect: Rect,
    glyph: &str,
    colour: Paint,
    glow: Option<Paint>,
) {
    let mut text_style = TextStyle::new(CONTROL_GLYPH_SIZE, colour);
    text_style.family = font_family.to_string();
    text_style.weight = TextStyleWeight::Bold;
    let layout = canvas.pango_layout_logical(glyph, &text_style);
    let metrics = canvas.layout_metrics(&layout);
    let dx = metrics.ink_center_offset_x();
    let margin_end = if dx > 0.0 { dx * 2.0 } else { 0.0 };
    let label = Rect::new(
        rect.x + CONTROL_PAD_X,
        rect.y + CONTROL_PAD_Y,
        (CONTROL_CONTENT_WIDTH - margin_end).max(0.0),
        CONTROL_CONTENT_HEIGHT,
    );
    if let Some(glow_colour) = glow {
        draw_aligned_with_glow_colour(
            canvas,
            label,
            &layout,
            &metrics,
            0.5,
            0.5,
            Some((&layout, &metrics)),
            glow_colour,
        );
    } else {
        draw_aligned(canvas, label, &layout, &metrics, 0.5, 0.5);
    }
}

/// Paint one complete header glyph button: pressed selection fill, active
/// selection-colour glyph and glow, hover glyph glow, disabled group dimming
/// and glyph alignment.
#[allow(clippy::too_many_arguments)]
pub fn draw_header_button(
    canvas: &Canvas,
    font_family: &str,
    rect: Rect,
    glyph: &str,
    ink: Paint,
    dim: Paint,
    selection: Paint,
    state: HeaderButtonState,
) {
    draw_header_button_impl(
        canvas,
        font_family,
        rect,
        glyph,
        ink,
        dim,
        selection,
        state,
        false,
    );
}

/// Paint a glyph-only header button that never paints a rectangular fill:
/// pressed states keep only the glyph and optional hover glow, while active
/// controls keep the selection-colour glyph and glow.
#[allow(clippy::too_many_arguments)]
pub fn draw_header_button_flat(
    canvas: &Canvas,
    font_family: &str,
    rect: Rect,
    glyph: &str,
    ink: Paint,
    dim: Paint,
    selection: Paint,
    state: HeaderButtonState,
) {
    draw_header_button_impl(
        canvas,
        font_family,
        rect,
        glyph,
        ink,
        dim,
        selection,
        state,
        true,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_header_button_impl(
    canvas: &Canvas,
    font_family: &str,
    rect: Rect,
    glyph: &str,
    ink: Paint,
    dim: Paint,
    selection: Paint,
    state: HeaderButtonState,
    flat: bool,
) {
    let active = state.enabled && state.active;
    if !flat && !active {
        draw_header_button_background(canvas, rect, selection, state);
    }
    if state.enabled {
        if active {
            let selected = Paint::new(selection.r, selection.g, selection.b, 1.0);
            draw_header_glyph_coloured(canvas, font_family, rect, glyph, selected, Some(selected));
        } else {
            draw_header_glyph_coloured(
                canvas,
                font_family,
                rect,
                glyph,
                ink,
                (state.hovered || state.focused).then_some(HOVER_GLOW_COLOUR),
            );
        }
    } else {
        canvas.paint_group(0.5, |group| {
            draw_header_glyph(group, font_family, rect, glyph, dim, false);
        });
    }
}

fn aligned_text_xy(rect: Rect, metrics: &LayoutMetrics, xalign: f64, yalign: f64) -> (f64, f64) {
    let pixel_width = metrics.logical_width.ceil();
    let pixel_height = metrics.logical_height.ceil();
    (
        rect.x + ((rect.width - pixel_width) * xalign).floor(),
        rect.y + ((rect.height - pixel_height) * yalign).floor(),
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
    draw_aligned_with_glow_colour(
        canvas,
        rect,
        layout,
        metrics,
        xalign,
        yalign,
        glow,
        HOVER_GLOW_COLOUR,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_aligned_with_glow_colour(
    canvas: &Canvas,
    rect: Rect,
    layout: &Layout,
    metrics: &LayoutMetrics,
    xalign: f64,
    yalign: f64,
    glow: Option<(&Layout, &LayoutMetrics)>,
    glow_colour: Paint,
) {
    let (x, y) = aligned_text_xy(rect, metrics, xalign, yalign);
    if let Some((glow_layout, glow_metrics)) = glow {
        glow::draw_text_glow(
            canvas,
            glow_layout,
            x,
            y,
            glow_metrics,
            glow_colour,
            HOVER_GLOW_BLUR,
        );
    }
    draw_layout_hclip(canvas, x, y, layout);
}

/// Status bar height in logical pixels.
pub const STATUS_HEIGHT: f64 = 26.0;
/// Status bar side padding.
pub const STATUS_PAD_SIDE: f64 = 10.0;
/// Status bar top padding.
pub const STATUS_PAD_TOP: f64 = 4.0;
/// Status bar content height.
pub const STATUS_CONTENT_HEIGHT: f64 = 16.0;
/// Status bar font size.
pub const STATUS_FONT_SIZE: f64 = 12.0;
/// Separator between status bar segments.
pub const STATUS_SEPARATOR: &str = "  ·  ";

/// One placed status bar text segment.
#[derive(Debug, Clone, PartialEq)]
pub struct StatusSpan {
    pub rect: Rect,
    pub text: String,
}

/// Status bar geometry: full bar rect, an optional hoverable name span,
/// separators between spans and zero or more optional detail spans.
#[derive(Debug, Clone, PartialEq)]
pub struct StatusBarLayout {
    pub rect: Rect,
    pub name: Option<StatusSpan>,
    pub separators: Vec<Rect>,
    pub details: Vec<StatusSpan>,
}

/// Status bar rect at the bottom of a window.
pub fn status_bar_rect(width: f64, height: f64) -> Rect {
    Rect::new(0.0, height - STATUS_HEIGHT, width, STATUS_HEIGHT)
}

/// Measure one status bar text segment with the shared status font.
pub fn measure_status_text(canvas: &Canvas, font_family: &str, text: &str) -> f64 {
    let layout_text = status_text_layout(canvas, font_family, text, Paint::new(0.0, 0.0, 0.0, 1.0));
    layout_text.1.logical_width.ceil().max(1.0)
}

thread_local! {
    static STATUS_TEXT_WIDTHS: RefCell<HashMap<(String, String), f64>> = RefCell::new(HashMap::new());
}

/// Cached status text width for layout callers that do not own a canvas.
pub fn measure_status_text_cached(font_family: &str, text: &str) -> f64 {
    let key = (font_family.to_string(), text.to_string());
    if let Some(width) = STATUS_TEXT_WIDTHS.with(|cache| cache.borrow().get(&key).copied()) {
        return width;
    }
    let mut width = 0.0;
    let _ = HeadlessSurface::render(RenderTarget::new(1.0, 1.0, 1.0), |canvas| {
        width = measure_status_text(canvas, font_family, text);
    });
    STATUS_TEXT_WIDTHS.with(|cache| {
        cache.borrow_mut().insert(key, width);
    });
    width
}

/// True when `(x, y)` lies over the status bar name span.
pub fn status_name_at(layout: &StatusBarLayout, x: f64, y: f64) -> bool {
    layout.name.as_ref().is_some_and(|span| {
        x >= span.rect.x && x < span.rect.right() && y >= span.rect.y && y < span.rect.bottom()
    })
}

/// Place the optional name span and optional detail spans from the left using
/// measured text widths, inserting the shared separator between spans.
pub fn layout_status(
    status: Rect,
    name: Option<(String, f64)>,
    separator_width: f64,
    details: &[(String, f64)],
) -> StatusBarLayout {
    let Some((name_text, name_width)) = name else {
        return StatusBarLayout {
            rect: status,
            name: None,
            separators: Vec::new(),
            details: Vec::new(),
        };
    };
    let y = status.y + STATUS_PAD_TOP;
    let name_rect = Rect::new(
        status.x + STATUS_PAD_SIDE,
        y,
        name_width.ceil().max(1.0),
        STATUS_CONTENT_HEIGHT,
    );
    let name = StatusSpan {
        rect: name_rect,
        text: name_text,
    };
    let separator_width = separator_width.ceil().max(1.0);
    let mut separators = Vec::with_capacity(details.len());
    let mut placed_details = Vec::with_capacity(details.len());
    let mut x = name_rect.right();
    for (text, width) in details {
        let separator = Rect::new(x, y, separator_width, STATUS_CONTENT_HEIGHT);
        x = separator.right();
        separators.push(separator);
        let rect = Rect::new(x, y, width.ceil().max(1.0), STATUS_CONTENT_HEIGHT);
        x = rect.right();
        placed_details.push(StatusSpan {
            rect,
            text: text.clone(),
        });
    }
    StatusBarLayout {
        rect: status,
        name: Some(name),
        separators,
        details: placed_details,
    }
}

/// Interaction state of the shared status bar.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct StatusBarState {
    pub name_hovered: bool,
}

/// Paint the shared status bar segments. The name span is hoverable; details
/// are muted and separated by the shared separator.
pub fn draw_status_bar(
    canvas: &Canvas,
    font_family: &str,
    layout: &StatusBarLayout,
    muted: Paint,
    ink: Paint,
    state: StatusBarState,
) {
    if let Some(span) = &layout.name {
        let colour = if state.name_hovered { ink } else { muted };
        let layout_text = status_text_layout(canvas, font_family, &span.text, colour);
        let glow = state
            .name_hovered
            .then(|| status_text_layout(canvas, font_family, &span.text, HOVER_GLOW_COLOUR));
        draw_aligned_with_glow(
            canvas,
            span.rect,
            &layout_text.0,
            &layout_text.1,
            0.0,
            0.5,
            glow.as_ref().map(|(layout, metrics)| (layout, metrics)),
        );
    }
    for (index, span) in layout.details.iter().enumerate() {
        if let Some(separator_rect) = layout.separators.get(index) {
            let layout_text = status_text_layout(canvas, font_family, STATUS_SEPARATOR, muted);
            draw_aligned(
                canvas,
                *separator_rect,
                &layout_text.0,
                &layout_text.1,
                0.0,
                0.5,
            );
        }
        let layout_text = status_text_layout(canvas, font_family, &span.text, muted);
        draw_aligned(canvas, span.rect, &layout_text.0, &layout_text.1, 0.0, 0.5);
    }
}

/// Hit region for the whole status bar.
pub fn status_bar_hit(id: WidgetId, rect: Rect) -> HitRegion {
    HitRegion::new(id, rect)
}

/// Focusable hit region for the status bar name span.
pub fn status_name_hit(id: WidgetId, rect: Rect) -> HitRegion {
    HitRegion::new(id, rect).focusable()
}

/// Paint one plain muted status line in the fallback rect, for error or
/// loading states that replace the segments.
pub fn draw_status_fallback_line(
    canvas: &Canvas,
    font_family: &str,
    status: Rect,
    text: &str,
    muted: Paint,
) {
    let (layout_text, metrics) = status_text_layout(canvas, font_family, text, muted);
    let label = Rect::new(
        status.x + STATUS_PAD_SIDE,
        status.y + STATUS_PAD_TOP,
        metrics.logical_width.ceil(),
        STATUS_CONTENT_HEIGHT,
    );
    draw_aligned(canvas, label, &layout_text, &metrics, 0.0, 0.5);
}

fn status_text_layout(
    canvas: &Canvas,
    font_family: &str,
    text: &str,
    colour: Paint,
) -> (Layout, LayoutMetrics) {
    let mut text_style = TextStyle::new(STATUS_FONT_SIZE, colour);
    text_style.family = font_family.to_string();
    text_style.weight = TextStyleWeight::Normal;
    let layout = canvas.pango_layout_logical(text, &text_style);
    let metrics = canvas.layout_metrics(&layout);
    (layout, metrics)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_slots_match_the_shared_files_geometry() {
        let slots = layout_header(620.0, 3, 5, 0.0);
        assert_eq!(slots.bar.rect, Rect::new(0.0, 0.0, 620.0, 45.0));
        assert_eq!(slots.bar.hairline_y, 44.0);
        assert_eq!(slots.bar.content, Rect::new(6.0, 6.0, 608.0, 34.0));
        assert_eq!(
            slots.leading,
            vec![
                Rect::new(6.0, 6.0, 32.0, 34.0),
                Rect::new(40.0, 6.0, 32.0, 34.0),
                Rect::new(74.0, 6.0, 32.0, 34.0),
            ]
        );
        assert_eq!(
            slots.trailing,
            vec![
                Rect::new(446.0, 6.0, 32.0, 34.0),
                Rect::new(480.0, 6.0, 32.0, 34.0),
                Rect::new(514.0, 6.0, 32.0, 34.0),
                Rect::new(548.0, 6.0, 32.0, 34.0),
                Rect::new(582.0, 6.0, 32.0, 34.0),
            ]
        );
        assert_eq!(slots.middle, Rect::new(108.0, 6.0, 336.0, 34.0));
        assert_eq!(slots.scroll_max, 0.0);
    }

    #[test]
    fn header_scroll_clamps_leading_controls_and_positions_hit_regions() {
        let (scroll, max) = clamp_header_scroll(999.0, 520.0, 11, 3);
        assert_eq!(max, 0.0);
        assert_eq!(scroll, 0.0);
        let slots = layout_header(520.0, 11, 3, 0.0);
        assert_eq!(slots.leading.len(), 11);
        assert_eq!(slots.trailing.len(), 3);
        assert_eq!(
            slots.leading[10],
            Rect::new(6.0 + 10.0 * 34.0, 6.0, 32.0, 34.0)
        );
        assert_eq!(slots.trailing[0].x, 414.0);
        let hit = header_control_hit(WidgetId(7), slots.leading[0]);
        assert_eq!(hit.id, WidgetId(7));
        assert_eq!(hit.rect, slots.leading[0]);
        let absorb = header_absorb_hit(WidgetId(15), 520.0);
        assert_eq!(absorb.rect, Rect::new(0.0, 0.0, 520.0, 45.0));
        let bar_hit = status_bar_hit(WidgetId(140), Rect::new(0.0, 424.0, 520.0, 26.0));
        assert_eq!(bar_hit.rect, Rect::new(0.0, 424.0, 520.0, 26.0));
        let name_hit = status_name_hit(WidgetId(141), Rect::new(10.0, 428.0, 40.0, 16.0));
        assert!(name_hit.focusable);
    }

    #[test]
    fn status_segments_place_optional_name_and_pluggable_details() {
        let status = status_bar_rect(620.0, 390.0);
        assert_eq!(status, Rect::new(0.0, 364.0, 620.0, 26.0));
        let files = layout_status(
            status,
            Some(("duck.png".into(), 40.0)),
            12.0,
            &[("5 items  ·  138 GiB free".into(), 90.0)],
        );
        assert_eq!(
            files.name.as_ref().unwrap().rect,
            Rect::new(10.0, 368.0, 40.0, 16.0)
        );
        assert_eq!(files.separators, vec![Rect::new(50.0, 368.0, 12.0, 16.0)]);
        assert_eq!(files.details[0].rect, Rect::new(62.0, 368.0, 90.0, 16.0));

        let annotate = layout_status(
            status,
            Some(("loop.gif".into(), 30.0)),
            12.0,
            &[
                ("24 × 12".into(), 20.0),
                ("100%".into(), 15.0),
                ("unsaved".into(), 25.0),
            ],
        );
        assert_eq!(annotate.separators.len(), 3);
        assert_eq!(annotate.details.len(), 3);
        assert_eq!(annotate.details[2].text, "unsaved");
        let only_name = layout_status(status, Some(("loop.gif".into(), 30.0)), 12.0, &[]);
        assert!(only_name.separators.is_empty());
        assert!(only_name.details.is_empty());
        let none = layout_status(status, None, 12.0, &[]);
        assert!(none.name.is_none());
        assert!(status_name_at(&annotate, 12.0, 370.0));
        assert!(!status_name_at(&annotate, 12.0, 360.0));
    }

    #[test]
    fn active_header_control_paints_blue_glyph_and_glow_without_a_fill() {
        let rect = Rect::new(8.0, 7.0, CONTROL_WIDTH, CONTROL_HEIGHT);
        let selection = Paint::new(138.0 / 255.0, 181.0 / 255.0, 247.0 / 255.0, 0.35);
        let selected_ink = Paint::new(selection.r, selection.g, selection.b, 1.0);
        let target = RenderTarget::new(48.0, 48.0, 1.0);
        let active = HeadlessSurface::render(target, |canvas| {
            draw_header_button(
                canvas,
                "Sans",
                rect,
                "A",
                Paint::new(1.0, 1.0, 1.0, 1.0),
                Paint::new(1.0, 1.0, 1.0, 0.4),
                selection,
                HeaderButtonState {
                    enabled: true,
                    active: true,
                    ..HeaderButtonState::default()
                },
            );
        })
        .unwrap();
        let glyph_only = HeadlessSurface::render(target, |canvas| {
            draw_header_glyph(canvas, "Sans", rect, "A", selected_ink, false);
        })
        .unwrap();
        let read = |surface: &cairo::ImageSurface, x: i32, y: i32| {
            let stride = surface.stride() as usize;
            let mut out = [0u8; 4];
            let _ = surface.with_data(|data| {
                let offset = y as usize * stride + x as usize * 4;
                out.copy_from_slice(&data[offset..offset + 4]);
            });
            out
        };
        // Far corner has no pressed/active rectangular selection fill.
        assert_eq!(read(&active, 10, 9)[3], 0);
        let mut glow_pixels = 0;
        let mut blue_glyph = 0;
        for y in 0..48 {
            for x in 0..48 {
                let a = read(&active, x, y);
                let g = read(&glyph_only, x, y);
                if a[3] > 0 && g[3] == 0 && a[0] > a[2] && a[0] > a[1] {
                    // BGRA little-endian: byte 0 is blue, byte 2 is red.
                    glow_pixels += 1;
                }
                if g[3] > 200 && a[0] > a[2] + 20 {
                    blue_glyph += 1;
                }
            }
        }
        assert!(glow_pixels > 0, "active control needs a blue glow halo");
        assert!(blue_glyph > 0, "active glyph uses the selection blue");

        let pressed = HeadlessSurface::render(target, |canvas| {
            draw_header_button(
                canvas,
                "Sans",
                rect,
                "A",
                Paint::new(1.0, 1.0, 1.0, 1.0),
                Paint::new(1.0, 1.0, 1.0, 0.4),
                selection,
                HeaderButtonState {
                    enabled: true,
                    pressed: true,
                    ..HeaderButtonState::default()
                },
            );
        })
        .unwrap();
        assert_ne!(
            read(&pressed, 10, 9)[3],
            0,
            "pressed non-active controls keep the selection fill"
        );

        let flat = HeadlessSurface::render(target, |canvas| {
            draw_header_button_flat(
                canvas,
                "Sans",
                rect,
                "A",
                Paint::new(1.0, 1.0, 1.0, 1.0),
                Paint::new(1.0, 1.0, 1.0, 0.4),
                selection,
                HeaderButtonState {
                    enabled: true,
                    pressed: true,
                    ..HeaderButtonState::default()
                },
            );
        })
        .unwrap();
        assert_eq!(
            read(&flat, 10, 9)[3],
            0,
            "flat controls paint no pressed selection fill"
        );
        let mut flat_ink = 0;
        for y in 0..48 {
            for x in 0..48 {
                if read(&flat, x, y)[3] > 0 {
                    flat_ink += 1;
                }
            }
        }
        assert!(flat_ink > 0, "flat pressed control still paints its glyph");
    }

    #[test]
    fn header_control_rows_keep_every_slot_when_the_row_is_narrow() {
        let slots = layout_header(100.0, 3, 5, 0.0);
        assert_eq!(slots.leading.len(), 3);
        assert_eq!(slots.trailing.len(), 5);
        assert_eq!(slots.middle.width, 0.0);
    }
}
