//! Deterministic Cairo/Pango drawing for the file browser.

use std::cell::{Cell, RefCell};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use cairo::ImageSurface;

use tinshell_draw::{
    Canvas, CornerRadii, Frost, LayoutMetrics, Paint, Rect, TextStyle, TextStyleWeight, hash_paint,
};
use tinshell_media::animated::AnimationFrame;
use tinshell_ui::confirm_popup::ConfirmPopupLayout;
use tinshell_ui::file_browser::{
    ColumnHeaderCell, ColumnHeaderState, ColumnKey, ROW_GLYPHS, RowGlowSpec, TextFieldSpec,
    column_header_title_width, column_indicator_rect, column_min_widths, column_separator_hits,
    draw_card_window_chrome, draw_card_window_outline, draw_column_headers, draw_column_separators,
    draw_row_glow, draw_text_field, draw_undershoot_top, resolve_column_widths,
};
use tinshell_ui::glow::{self, HOVER_GLOW_COLOUR};
use tinshell_ui::headless::{HeadlessSurface, RenderTarget, UiError};
use tinshell_ui::image::{fit_rect, paint_image, try_paint_rgba_gpu};
use tinshell_ui::pango::Layout;
use tinshell_ui::path_navigator::{
    self, BreadcrumbBase, BreadcrumbSegment, PATH_FONT_SIZE, PathNavigatorPalette,
    PathNavigatorState, PathScrollLayout,
};
#[cfg(test)]
use tinshell_ui::path_navigator::{
    PATH_INDICATOR_HEIGHT, PATH_INDICATOR_WIDTH, PATH_PAD_X, SEPARATOR_FONT_SIZE,
};
use tinshell_ui::popup_surface::{self, PopupFadePhase};
use tinshell_ui::preview_divider::{self, DIVIDER_HIT_WIDTH, PANED_HANDLE_STRIP};
use tinshell_ui::scroll::{
    SCROLLBAR_MIN_THUMB, SCROLLBAR_RIGHT_INSET, SCROLLBAR_THIN_ALPHA, SCROLLBAR_THIN_WIDTH,
    ScrollState, Scrollbar, ScrollbarOrientation, ScrollbarSpec, ScrollbarVisibility,
};
use tinshell_ui::text::{draw_aligned, draw_layout_hclip, measure_canvas};
use tinshell_ui::tooltip;
use tinshell_ui::{
    CursorRole, HitMap, HitRegion, LIVE_INHERITED_FONT_SIZE, UiStyle, WidgetId, draw_text_centered,
};

use crate::browser::{
    BreadcrumbMenu, BrowserControl, BrowserWindow, COLUMN_HEADER_HEIGHT, DropHoverTarget,
    HEADER_HEIGHT, ROW_HEIGHT, STATUS_HEIGHT, STATUS_SEPARATOR, SwipeDirection,
};
use crate::fs::{DirEntry, SortKey, glyph_for, listing_modified_text, listing_size_text};
use crate::preview::{PreviewContent, PreviewMode, PreviewView};
use crate::style::FilesStyle;

use tinshell_ui::chrome::{
    CONTROL_GAP, CONTROL_WIDTH, HEADER_CONTENT_HEIGHT, HEADER_PAD_SIDE, HEADER_PAD_TOP,
    HeaderButtonSpec, HeaderButtonState, STATUS_CONTENT_HEIGHT, STATUS_FONT_SIZE, STATUS_PAD_SIDE,
    STATUS_PAD_TOP, StatusBarLayout, StatusBarState, StatusSpan, draw_header_button,
    draw_header_hairline, draw_status_bar, draw_status_fallback_line, header_absorb_hit,
    header_control_hit, layout_header as shared_header_layout, layout_status, status_bar_hit,
    status_bar_rect, status_name_hit,
};
mod cache;
mod layout;
mod preview;

pub(crate) use cache::*;
pub(crate) use layout::*;
pub use layout::{
    BrowserLayout, ColumnLayout, PreviewLayout, compute_layout, listing_scrollbar_viewport,
    path_bar_area, path_bar_scroll_bounds, preview_max_width, row_rect, scroll_path_bar_to,
    window_width,
};
pub(crate) use preview::*;

const PATH_CONTENT_HEIGHT: f64 = 28.0;
const PATH_EDIT_PAD: f64 = 4.0;
const ENTRY_PAD_X: f64 = 8.0;
const ENTRY_PAD_Y: f64 = 3.0;
#[cfg(test)]
const HEADER_TITLE_FONT_SIZE: f64 = LIVE_INHERITED_FONT_SIZE * 0.9;
const FILES_CARET_INK: Paint = Paint::new(166.0 / 255.0, 166.0 / 255.0, 166.0 / 255.0, 1.0);
const META_CELL_PAD_LEFT: f64 = 7.0;
const META_CELL_PAD_RIGHT: f64 = 18.0;
const META_CELL_EXTRA: f64 = META_CELL_PAD_LEFT + META_CELL_PAD_RIGHT;
const CELL_PAD_X: f64 = 6.0;
const CELL_PAD_Y: f64 = 8.0;
const GRAB_RESERVE: f64 = 8.0;
pub const BREADCRUMB_MENU_ROW_HEIGHT: f64 = path_navigator::BREADCRUMB_MENU_ROW_HEIGHT;
pub const BREADCRUMB_MENU_FONT_SIZE: f64 = path_navigator::BREADCRUMB_MENU_FONT_SIZE;
pub const BREADCRUMB_MENU_PAD_X: f64 = path_navigator::BREADCRUMB_MENU_PAD_X;
pub const BREADCRUMB_MENU_GLOW_PAD_Y: f64 = path_navigator::BREADCRUMB_MENU_GLOW_PAD_Y;
pub const BREADCRUMB_MENU_OUTER_PAD: f64 = path_navigator::BREADCRUMB_MENU_OUTER_PAD;
pub const BREADCRUMB_MENU_MAX_WIDTH: f64 = path_navigator::BREADCRUMB_MENU_MAX_WIDTH;
pub const HEADER_ABSORB_HIT_ID: u64 = 15;
pub const PATH_SEGMENT_HIT_BASE: u64 = 20_000;
pub const PATH_SEGMENT_HIT_END: u64 = 29_999;
pub const BREADCRUMB_MENU_HIT_ID: u64 = 14;
pub const BREADCRUMB_ROW_HIT_BASE: u64 = 10_000;
#[cfg(test)]
const BREADCRUMB_MENU_BLUR_RADIUS: f64 = popup_surface::POPUP_MENU_BLUR_RADIUS;
pub(crate) const BREADCRUMB_H_SCROLLBAR_SPEC: ScrollbarSpec =
    path_navigator::BREADCRUMB_H_SCROLLBAR_SPEC;
const EMPTY_FONT_SIZE: f64 = 14.0;
const PANE_SPACING: f64 = 6.0;
const PANE_DETAILS_PAD_X: f64 = 10.0;
pub(crate) const PREVIEW_DETAILS_SCROLLBAR_SPEC: ScrollbarSpec = ScrollbarSpec {
    orientation: ScrollbarOrientation::Vertical,
    visibility: ScrollbarVisibility::OverflowOnly,
    retractible: false,
    interactive: true,
    thin_width: SCROLLBAR_THIN_WIDTH,
    hit_width: 10.0,
    rest_radius: 1.0,
    inset: SCROLLBAR_RIGHT_INSET,
    margin: 0.0,
    min_thumb_length: SCROLLBAR_MIN_THUMB,
    colour: Paint::new(1.0, 1.0, 1.0, 1.0),
    thin_alpha: SCROLLBAR_THIN_ALPHA,
    transition_ms: 0.0,
    proximity_px: 0.0,
    retract_delay_ms: 0.0,
};

/// Listing strip spec: notes auto-retractible activity/proximity style, with
/// zero inset so the strip sits flush against the preview divider or window
/// right edge in the listing right gutter.
pub(crate) fn listing_scrollbar_spec() -> ScrollbarSpec {
    let mut spec = ScrollbarSpec::notes();
    spec.inset = 0.0;
    spec.interactive = true;
    spec.hit_width = GRAB_RESERVE + 6.0;
    spec
}
const PANE_DETAILS_COLUMN_SPACING: f64 = 10.0;
const PREVIEW_DETAIL_LABELS: &[&str] = &[
    "name",
    "dimensions",
    "megapixels",
    "size",
    "modified",
    "type",
    "note",
];
const PREVIEW_DETAIL_VALUE_MIN_CHARS: f64 = 16.0;
const PANE_DETAILS_ROW_SPACING: f64 = 2.0;
const PLACEHOLDER_GAP: f64 = 8.0;
const PANE_BUTTON_PAD_X: f64 = 10.0;
const PANE_BUTTON_PAD_Y: f64 = 3.0;
const ACTION_FONT_SIZE: f64 = LIVE_INHERITED_FONT_SIZE;
const PANE_BUTTON_MIN_HEIGHT: f64 = 30.0;
const PREVIEW_GLYPH_HIDDEN_HIDE: &str = "\u{f179e}";
const PREVIEW_GLYPH_EYE_OFF: &str = "\u{f0209}";
#[cfg(test)]
const PREVIEW_GLYPH_CHEVRON: &str = tinshell_ui::path_navigator::PATH_CHEVRON;
const PRIMARY_INK: Paint = Paint::new(26.0 / 255.0, 26.0 / 255.0, 26.0 / 255.0, 1.0);
const HEADER_INK: Paint = Paint::new(1.0, 1.0, 1.0, 0.4);

/// One placed header control.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ControlPlacement {
    pub control: BrowserControl,
    pub rect: Rect,
}

/// One placed path bar segment.
pub type SegmentPlacement = BreadcrumbSegment;

/// Geometry of an open breadcrumb sibling-directory popup.
pub use tinshell_ui::path_navigator::BreadcrumbPopupLayout as BreadcrumbMenuLayout;
/// Visible sibling-directory row in a breadcrumb popup.
pub use tinshell_ui::path_navigator::BreadcrumbPopupRowLayout as BreadcrumbMenuRowLayout;

/// Draw the whole browser frame.
pub fn draw_browser(canvas: &Canvas, window: &BrowserWindow) {
    draw_browser_with_corners(canvas, window, false);
}

/// Draw the whole browser frame with square card corners when `square_corners`
/// is set (the window is the sole tiled window in its workspace).
pub fn draw_browser_with_corners(canvas: &Canvas, window: &BrowserWindow, square_corners: bool) {
    let layout = compute_layout(window);
    let ui_style = UiStyle::builtin();
    draw_card_window_chrome(canvas, layout.surface, window.style.card, square_corners);
    draw_header(canvas, window, &layout, &ui_style);
    if let Some(list) = layout.list {
        draw_listing(canvas, window, list, &ui_style);
        if window.drop_target == Some(DropHoverTarget::ListingBackground) {
            draw_drop_background_glow(canvas, list, window.drop_pulse_alpha());
        }
    }
    if let (Some(outer), Some(preview)) = (layout.preview_outer, &layout.preview) {
        draw_preview(canvas, window, &layout, outer, preview, &ui_style);
    }
    draw_status(canvas, window, &layout, &ui_style);
    draw_tooltip(canvas, window, &layout, &ui_style);
    draw_breadcrumb_menu(canvas, window, &layout, &ui_style);
    if let (Some(pending), Some(popup_layout)) =
        (&window.pending_confirmation, layout.confirm_popup)
    {
        let (scale_x, scale_y) = canvas
            .context()
            .user_to_device_distance(1.0, 1.0)
            .map(|(sx, sy)| (sx.abs(), sy.abs()))
            .unwrap_or((1.0, 1.0));
        let key = popup_surface_cache_key(
            window,
            &layout,
            popup_layout.panel,
            &ui_style,
            scale_x,
            scale_y,
        );
        let opacity = window
            .confirm_fade
            .as_ref()
            .map(|fade| fade.opacity(window.now_ms))
            .unwrap_or(1.0);
        let mut cache = window.confirm_frost_cache.borrow_mut();
        pending
            .popup
            .paint_frosted(canvas, &popup_layout, key, &mut cache, opacity);
    }
    if let Some(closing) = &window.closing_confirmation {
        let opacity = closing.fade.opacity(window.now_ms);
        if closing.fade.phase != PopupFadePhase::Closed {
            let key =
                popup_surface_cache_key(window, &layout, closing.layout.panel, &ui_style, 1.0, 1.0);
            let mut cache = window.confirm_frost_cache.borrow_mut();
            closing
                .popup
                .paint_frosted(canvas, &closing.layout, key, &mut cache, opacity);
        }
    }
    if let Some(ghost) = &window.drag_ghost {
        draw_drag_ghost(canvas, ghost, &ui_style);
    }
    draw_card_window_outline(canvas, layout.surface, square_corners);
}

/// Frost fill requested by the breadcrumb sibling-directory popup.
pub fn breadcrumb_menu_frost(style: &UiStyle) -> Frost {
    Frost {
        colour: style.panel,
        radius: popup_surface::POPUP_MENU_BLUR_RADIUS,
        ignore_alpha: 0.2,
    }
}

/// Shared glass surface tokens used by the breadcrumb popup.
pub fn breadcrumb_menu_surface(style: &UiStyle) -> (Frost, CornerRadii, Paint) {
    (
        breadcrumb_menu_frost(style),
        CornerRadii::uniform(style.panel_radius),
        style.hairline,
    )
}

fn popup_surface_cache_key(
    window: &BrowserWindow,
    layout: &BrowserLayout,
    popup_rect: Rect,
    ui_style: &UiStyle,
    scale_x: f64,
    scale_y: f64,
) -> u64 {
    let mut hasher = DefaultHasher::new();
    popup_rect.x.to_bits().hash(&mut hasher);
    popup_rect.y.to_bits().hash(&mut hasher);
    popup_rect.width.to_bits().hash(&mut hasher);
    popup_rect.height.to_bits().hash(&mut hasher);
    layout.surface.width.to_bits().hash(&mut hasher);
    layout.surface.height.to_bits().hash(&mut hasher);
    scale_x.to_bits().hash(&mut hasher);
    scale_y.to_bits().hash(&mut hasher);
    popup_window_key(window, &mut hasher);
    popup_preview_key(window, &mut hasher);
    popup_style_key(window, ui_style, &mut hasher);
    hasher.finish()
}

fn popup_window_key(window: &BrowserWindow, hasher: &mut DefaultHasher) {
    window.id.hash(hasher);
    window.width.to_bits().hash(hasher);
    window.height.to_bits().hash(hasher);
    window.path.hash(hasher);
    window.path_scroll.map(f64::to_bits).hash(hasher);
    window.generation.hash(hasher);
    window.loading.hash(hasher);
    window.error.hash(hasher);
    window.rows.len().hash(hasher);
    window.rows_revision.hash(hasher);
    for row in &window.rows {
        row.name.hash(hasher);
        row.display_name.hash(hasher);
        row.path.hash(hasher);
        row.is_dir.hash(hasher);
        row.is_symlink.hash(hasher);
        row.is_executable.hash(hasher);
        row.hidden.hash(hasher);
        row.size.hash(hasher);
        row.modified_ms.hash(hasher);
    }
    window.selection.hash(hasher);
    window.selection_revision.hash(hasher);
    window.hover_row.hash(hasher);
    window.hover_segment.hash(hasher);
    window.drop_target.hash(hasher);
    window.drop_pulse_phase().to_bits().hash(hasher);
    window
        .hover_column
        .map(|key| match key {
            SortKey::Name => 0u8,
            SortKey::Size => 1,
            SortKey::Modified => 2,
        })
        .hash(hasher);
    window.hover_status_name.hash(hasher);
    window.hover_control.map(BrowserControl::id).hash(hasher);
    window.pressed_control.map(BrowserControl::id).hash(hasher);
    window
        .swipe_glow
        .map(|direction| match direction {
            SwipeDirection::Back => 0u8,
            SwipeDirection::Forward => 1,
        })
        .hash(hasher);
    window.show_hidden.hash(hasher);
    window.order.ascending.hash(hasher);
    let order_key = match window.order.key {
        SortKey::Name => 0u8,
        SortKey::Size => 1,
        SortKey::Modified => 2,
    };
    order_key.hash(hasher);
    window.policy.dirs_first.hash(hasher);
    window.policy.show_size.hash(hasher);
    window.policy.show_modified.hash(hasher);
    window.scroll.offset.to_bits().hash(hasher);
    window.column_widths.size.map(f64::to_bits).hash(hasher);
    window.column_widths.modified.map(f64::to_bits).hash(hasher);
    window
        .status_rename
        .as_ref()
        .map(|rename| {
            (
                rename.target_path.as_str(),
                rename.input.text(),
                rename.input.cursor(),
                rename.input.selection(),
            )
        })
        .hash(hasher);
    window
        .free_space
        .map(|space| (space.free, space.total))
        .hash(hasher);
    window.path_bar.is_editing().hash(hasher);
    window.path_scroll.map(f64::to_bits).hash(hasher);
    window.path_bar.input().text().hash(hasher);
    window.path_bar.input().cursor().hash(hasher);
    window.path_bar.input().selection().hash(hasher);
}

fn popup_preview_key(window: &BrowserWindow, hasher: &mut DefaultHasher) {
    window.preview.enabled.hash(hasher);
    let preview_mode = match window.preview.mode {
        PreviewMode::Pane => 0u8,
        PreviewMode::Full => 1,
    };
    preview_mode.hash(hasher);
    window.preview.width.to_bits().hash(hasher);
    window
        .preview
        .current
        .as_ref()
        .map(|entry| &entry.path)
        .hash(hasher);
    window.preview.identity.hash(hasher);
    window.preview.openable.hash(hasher);
    match &window.preview.content {
        PreviewContent::Empty => 0u8.hash(hasher),
        PreviewContent::Loading { frame } => {
            1u8.hash(hasher);
            frame.hash(hasher);
        }
        PreviewContent::Still { .. } => 2u8.hash(hasher),
        PreviewContent::Animated { player, .. } => {
            4u8.hash(hasher);
            player.identity().hash(hasher);
            player.current_index().hash(hasher);
        }
        PreviewContent::Placeholder { .. } => 3u8.hash(hasher),
    }
    window.preview.details.len().hash(hasher);
    window.preview.details_scroll.offset.to_bits().hash(hasher);
    window.tooltip.map(BrowserControl::id).hash(hasher);
    window.path_tooltip.hash(hasher);
    window.header_state.hovered.map(|id| id.0).hash(hasher);
    window.pending_scroll_offset.map(f64::to_bits).hash(hasher);
    window.pending_preview_item.hash(hasher);
    if let Some(menu) = &window.breadcrumb_menu {
        menu.arrow_index.hash(hasher);
        menu.parent.hash(hasher);
    }
}

fn popup_style_key(window: &BrowserWindow, ui_style: &UiStyle, hasher: &mut DefaultHasher) {
    hash_paint(hasher, window.style.card);
    hash_paint(hasher, window.style.ink);
    hash_paint(hasher, window.style.text);
    hash_paint(hasher, window.style.icon);
    hash_paint(hasher, window.style.muted);
    hash_paint(hasher, window.style.dim);
    hash_paint(hasher, window.style.accent);
    hash_paint(hasher, window.style.selection);
    hash_paint(hasher, window.style.hover);
    hash_paint(hasher, window.style.hairline);
    window.style.font_size.to_bits().hash(hasher);
    window.style.icon_size.to_bits().hash(hasher);
    window.style.meta_size.to_bits().hash(hasher);
    hash_paint(hasher, ui_style.panel);
    hash_paint(hasher, ui_style.hairline);
    ui_style.panel_radius.to_bits().hash(hasher);
}

#[cfg(test)]
fn build_backdrop_blur(
    canvas: &Canvas,
    rect: Rect,
    blur: f64,
    fill: Paint,
    underlay: Paint,
) -> Option<(std::rc::Rc<cairo::ImageSurface>, i32, i32)> {
    popup_surface::build_backdrop_blur(canvas, rect, blur, fill, underlay)
}

fn draw_breadcrumb_menu_pane(
    canvas: &Canvas,
    window: &BrowserWindow,
    layout: &BrowserLayout,
    menu: &BreadcrumbMenu,
    menu_layout: &BreadcrumbMenuLayout,
    ui_style: &UiStyle,
    opacity: f64,
) {
    if opacity <= 0.0 {
        return;
    }
    let (scale_x, scale_y) = canvas
        .context()
        .user_to_device_distance(1.0, 1.0)
        .map(|(sx, sy)| (sx.abs(), sy.abs()))
        .unwrap_or((1.0, 1.0));
    let key = popup_surface_cache_key(window, layout, menu_layout.rect, ui_style, scale_x, scale_y);
    let drop_hover_row = match window.drop_target {
        Some(DropHoverTarget::BreadcrumbPopupRow(index)) => Some(index),
        _ => None,
    };
    let mut cache = window.menu_frost_cache.borrow_mut();
    let _ = path_navigator::draw_breadcrumb_popup(
        canvas,
        ui_style,
        &mut path_navigator::BreadcrumbPopupPaint {
            ink: ui_style.ink,
            accent: ui_style.accent,
            menu,
            layout: menu_layout,
            state: path_navigator::BreadcrumbPopupState {
                hover_row: window.hover_breadcrumb_menu_row,
                drop_row: drop_hover_row,
                drop_pulse: window.drop_pulse_alpha(),
            },
            underlay: window.style.card,
            key,
            cache: &mut cache,
            opacity,
        },
    );
}

fn draw_breadcrumb_menu(
    canvas: &Canvas,
    window: &BrowserWindow,
    layout: &BrowserLayout,
    ui_style: &UiStyle,
) {
    if let (Some(menu_layout), Some(menu)) = (&layout.breadcrumb_menu, &window.breadcrumb_menu) {
        let opacity = window
            .breadcrumb_fade
            .as_ref()
            .map(|fade| fade.opacity(window.now_ms))
            .unwrap_or(1.0);
        draw_breadcrumb_menu_pane(canvas, window, layout, menu, menu_layout, ui_style, opacity);
    }
    if let Some(closing) = &window.closing_breadcrumb_menu {
        let opacity = closing.fade.opacity(window.now_ms);
        if closing.fade.phase != PopupFadePhase::Closed {
            draw_breadcrumb_menu_pane(
                canvas,
                window,
                layout,
                &closing.menu,
                &closing.layout,
                ui_style,
                opacity,
            );
        }
    }
}

fn tooltip_anchor_text(
    window: &BrowserWindow,
    layout: &BrowserLayout,
) -> Option<(Rect, &'static str)> {
    if let Some(control) = window.tooltip {
        return Some((layout.control_rect(control)?, control.tooltip()));
    }
    let index = window.path_tooltip?;
    let segment = layout.segments.get(index)?;
    (segment.target.as_ref() == "/").then_some((segment.rect, "Root"))
}

/// Bounds of the visible header or root-path tooltip, if any.
pub fn header_tooltip_bounds(window: &BrowserWindow, layout: &BrowserLayout) -> Option<Rect> {
    let (anchor, text) = tooltip_anchor_text(window, layout)?;
    let ui_style = UiStyle::builtin();
    Some(tooltip::tooltip_rect(
        &ui_style.font_family,
        anchor,
        layout.surface,
        text,
        window.style.ink,
    ))
}

fn draw_tooltip(
    canvas: &Canvas,
    window: &BrowserWindow,
    layout: &BrowserLayout,
    ui_style: &UiStyle,
) {
    let Some((anchor, text)) = tooltip_anchor_text(window, layout) else {
        return;
    };
    let _ = tooltip::draw_tooltip(
        canvas,
        &ui_style.font_family,
        anchor,
        layout.surface,
        text,
        window.style.ink,
    );
}

fn draw_header(
    canvas: &Canvas,
    window: &BrowserWindow,
    layout: &BrowserLayout,
    ui_style: &UiStyle,
) {
    draw_header_hairline(canvas, layout.surface.width, window.style.hairline);
    for placement in &layout.controls {
        let control = placement.control;
        let enabled = control_enabled(window, control);
        let hovered = window.hover_control == Some(control)
            || window.header_state.hovered == Some(WidgetId(control.id()));
        let pressed = window.pressed_control == Some(control)
            || window.header_state.pressed == Some(WidgetId(control.id()));
        let swipe_glow = match control {
            BrowserControl::Back => window.swipe_glow == Some(SwipeDirection::Back),
            BrowserControl::Forward => window.swipe_glow == Some(SwipeDirection::Forward),
            _ => false,
        };
        draw_header_button(&HeaderButtonSpec {
            canvas,
            font_family: &ui_style.font_family,
            rect: placement.rect,
            glyph: control_glyph(window, control),
            ink: window.style.ink,
            dim: window.style.dim,
            selection: window.style.selection,
            state: HeaderButtonState {
                enabled,
                hovered: hovered || swipe_glow,
                pressed,
                ..HeaderButtonState::default()
            },
        });
    }
    if window.path_bar.is_editing() {
        draw_path_entry(canvas, window, layout, ui_style);
    } else {
        draw_path_segments(canvas, window, layout, ui_style);
    }
}

fn draw_path_segments(
    canvas: &Canvas,
    window: &BrowserWindow,
    layout: &BrowserLayout,
    ui_style: &UiStyle,
) {
    let drop_segment = match window.drop_target {
        Some(DropHoverTarget::BreadcrumbSegment(index)) => Some(index),
        _ => None,
    };
    let drawn = path_navigator::draw_path_navigator(
        canvas,
        ui_style,
        &path_navigator::PathNavigatorLayout {
            area: layout.path_area,
            segments: layout.segments.clone(),
            path_scroll: layout.path_scroll,
        },
        PathNavigatorPalette {
            ink: window.style.ink,
            dim: window.style.dim,
            accent: window.style.accent,
        },
        PathNavigatorState {
            hovered: window.hover_segment,
            drop_target: drop_segment,
            drop_pulse: window.drop_pulse_alpha(),
        },
    );
    let _ = drawn;
    #[cfg(test)]
    {
        window.render_cache.borrow_mut().path_drawn_segments += drawn as u64;
    }
}

fn draw_path_entry(
    canvas: &Canvas,
    window: &BrowserWindow,
    layout: &BrowserLayout,
    ui_style: &UiStyle,
) {
    let content = path_edit_text_rect(layout);
    let text_style = entry_text_style(ui_style, PATH_FONT_SIZE, window.style.ink);
    let _ = draw_text_field(
        canvas,
        window.path_bar.input(),
        &TextFieldSpec {
            rect: content,
            text_style: &text_style,
            placeholder: None,
            focused: true,
            caret_opacity: window.caret_pulse.opacity(window.now_ms),
            caret_colour: FILES_CARET_INK,
            selection_colour: Paint::new(53.0 / 255.0, 132.0 / 255.0, 228.0 / 255.0, 0.3),
        },
    );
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
        draw_layout_hclip(canvas, rect.x, rect.y, &empty_layout);
        return;
    }
    let columns = compute_columns(list, window);
    let mut headers = vec![ColumnHeaderCell {
        key: ColumnKey::Name,
        title: "name",
        cell: columns.name_header,
        first: true,
    }];
    if let Some(cell) = columns.size_header {
        headers.push(ColumnHeaderCell {
            key: ColumnKey::Size,
            title: "size",
            cell,
            first: false,
        });
    }
    if let Some(cell) = columns.modified_header {
        headers.push(ColumnHeaderCell {
            key: ColumnKey::Modified,
            title: "modified",
            cell,
            first: false,
        });
    }
    let sort_key = |key: SortKey| match key {
        SortKey::Name => ColumnKey::Name,
        SortKey::Size => ColumnKey::Size,
        SortKey::Modified => ColumnKey::Modified,
    };
    draw_column_headers(
        canvas,
        ui_style,
        &headers,
        ColumnHeaderState {
            sorted: Some(sort_key(window.order.key)),
            ascending: window.order.ascending,
            hovered: window.hover_column.map(sort_key),
        },
        HEADER_INK,
        window.style.ink,
    );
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
        let highlight = if window.drop_target == Some(DropHoverTarget::Row(index)) {
            RowHighlight::DropHover
        } else if window.is_row_selected(index) {
            RowHighlight::Selected
        } else if window.hover_row == Some(index) {
            RowHighlight::Hovered
        } else {
            RowHighlight::None
        };
        draw_row_content(canvas, window, entry, row, &columns, ui_style, highlight);
    }
    let _ = cr.restore();
    let mut boundaries = Vec::new();
    if let Some(size) = columns.size_column {
        boundaries.push(size.x);
    }
    if let Some(modified) = columns.modified_column {
        boundaries.push(modified.x);
    }
    draw_column_separators(
        canvas,
        columns.header,
        columns.name_column.height,
        &boundaries,
    );
    if window.scroll.offset > 0.0 {
        draw_undershoot_top(canvas, list);
    }
    let viewport = listing_scrollbar_viewport(list);
    let _ = window
        .listing_scrollbar
        .paint(canvas, viewport, &window.scroll);
}

fn draw_drop_background_glow(canvas: &Canvas, list: Rect, pulse: f64) {
    let peak = glow::HOVER_GLOW_PEAK_ALPHA * pulse.clamp(0.0, 1.0);
    if peak <= 0.0 || list.width <= 0.0 || list.height <= 0.0 {
        return;
    }
    let depth = glow::HOVER_GLOW_EXTENT.min(list.height / 2.0);
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(list.x, list.y, list.width, list.height);
    cr.clip();
    let edges = [
        (
            cairo::LinearGradient::new(list.x, list.y, list.x, list.y + depth),
            Rect::new(list.x, list.y, list.width, depth),
        ),
        (
            cairo::LinearGradient::new(list.x, list.bottom(), list.x, list.bottom() - depth),
            Rect::new(list.x, list.bottom() - depth, list.width, depth),
        ),
        (
            cairo::LinearGradient::new(list.x, list.y, list.x + depth, list.y),
            Rect::new(list.x, list.y, depth, list.height),
        ),
        (
            cairo::LinearGradient::new(list.right(), list.y, list.right() - depth, list.y),
            Rect::new(list.right() - depth, list.y, depth, list.height),
        ),
    ];
    for (gradient, rect) in edges {
        gradient.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, peak);
        gradient.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.0);
        let _ = cr.set_source(&gradient);
        cr.rectangle(rect.x, rect.y, rect.width.max(0.0), rect.height.max(0.0));
        let _ = cr.fill();
    }
    let _ = cr.restore();
}

fn right_aligned_meta_label(
    cell_x: f64,
    cell_width: f64,
    content_y: f64,
    content_height: f64,
    text_width: f64,
) -> Rect {
    let right = cell_x + cell_width - META_CELL_PAD_RIGHT;
    Rect::new(right - text_width, content_y, text_width, content_height)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct IconInkBounds {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

fn icon_ink_bounds(layout: &Layout) -> IconInkBounds {
    let (ink, _) = layout.extents();
    let scale = f64::from(tinshell_ui::pango::SCALE);
    IconInkBounds {
        x: f64::from(ink.x()) / scale,
        y: f64::from(ink.y()) / scale,
        width: f64::from(ink.width()) / scale,
        height: f64::from(ink.height()) / scale,
    }
}

fn cached_icon_ink_bounds(
    window: &BrowserWindow,
    glyph: &'static str,
    layout: &Layout,
) -> IconInkBounds {
    let key = window.style.icon_size.to_bits();
    {
        let cache = window.render_cache.borrow();
        if let Some((bits, bounds)) = &cache.icon_bounds
            && *bits == key
            && let Some(bounds) = bounds.get(glyph)
        {
            return *bounds;
        }
    }
    let bounds = icon_ink_bounds(layout);
    let mut cache = window.render_cache.borrow_mut();
    let entry = cache
        .icon_bounds
        .get_or_insert_with(|| (key, HashMap::new()));
    if entry.0 != key {
        *entry = (key, HashMap::new());
    }
    entry.1.insert(glyph.to_string(), bounds);
    #[cfg(test)]
    {
        cache.icon_bounds_builds += 1;
    }
    bounds
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct RowIconPlacement {
    x: f64,
    y: f64,
    ink_left: f64,
    ink_right: f64,
    cell: Rect,
    name_ink_left: f64,
    visual_pad: f64,
}

fn row_icon_cell_metrics(
    canvas: &Canvas,
    ui_style: &UiStyle,
    window: &BrowserWindow,
) -> (f64, f64) {
    let key = window.style.icon_size.to_bits();
    if let Some((bits, width, height)) = window.render_cache.borrow().icon_cell
        && bits == key
    {
        return (width, height);
    }
    let mut width = 0.0f64;
    let mut height = 0.0f64;
    for glyph in ROW_GLYPHS {
        let (layout, _) = text_layout(
            canvas,
            ui_style,
            window.style.icon_size,
            window.style.icon,
            TextStyleWeight::Normal,
            glyph,
        );
        let ink = cached_icon_ink_bounds(window, glyph, &layout);
        width = width.max(ink.width);
        height = height.max(ink.height);
    }
    let width = width.ceil().max(1.0);
    let height = height.ceil().max(1.0);
    window.render_cache.borrow_mut().icon_cell = Some((key, width, height));
    (width, height)
}

fn row_icon_placement(
    row: Rect,
    ink: IconInkBounds,
    cell_width: f64,
    cell_height: f64,
) -> RowIconPlacement {
    let visual_pad = ((row.height - cell_height) / 2.0).max(0.0);
    let cell = Rect::new(
        row.x + visual_pad,
        row.y + visual_pad,
        cell_width,
        cell_height,
    );
    let ink_left = cell.x + (cell.width - ink.width) / 2.0;
    let ink_top = cell.y + (cell.height - ink.height) / 2.0;
    let ink_right = ink_left + ink.width;
    RowIconPlacement {
        x: ink_left - ink.x,
        y: ink_top - ink.y,
        ink_left,
        ink_right,
        cell,
        name_ink_left: cell.right() + visual_pad,
        visual_pad,
    }
}

fn row_name_layout(
    canvas: &Canvas,
    ui_style: &UiStyle,
    window: &BrowserWindow,
    entry: &DirEntry,
    icon: &RowIconPlacement,
    colour: Paint,
    name_column_right: f64,
) -> (f64, f64, Layout, LayoutMetrics) {
    let target_ink_left = icon.name_ink_left;
    let mut label_ink_x = 0.0;
    let mut name_x = target_ink_left;
    let mut name_width = 0.0;
    let mut layout = None;
    let mut metrics = None;
    for _ in 0..4 {
        name_x = target_ink_left - label_ink_x;
        name_width = (name_column_right - name_x - CELL_PAD_X).max(0.0);
        let (next_layout, next_metrics) = styled_layout(
            canvas,
            ui_style,
            &entry.display_name,
            LayoutSpec {
                size: window.style.font_size,
                colour,
                weight: TextStyleWeight::Normal,
                // Gtk gives the label a whole-pixel allocation; the half pixel
                // keeps ellipsis fitting on the same glyph it chooses.
                wrap_width: Some(name_width + 0.5),
                ellipsize: true,
            },
        );
        let settled = (next_metrics.ink_x - label_ink_x).abs() < 1e-6;
        label_ink_x = next_metrics.ink_x;
        layout = Some(next_layout);
        metrics = Some(next_metrics);
        if settled {
            break;
        }
    }
    let metrics = metrics.expect("name metrics");
    let wanted_x = target_ink_left - metrics.ink_x;
    if (wanted_x - name_x).abs() > 1e-6 {
        name_x = wanted_x;
        name_width = (name_column_right - name_x - CELL_PAD_X).max(0.0);
    }
    (name_x, name_width, layout.expect("name layout"), metrics)
}

fn row_glow_colour(window: &BrowserWindow, selected: bool) -> Paint {
    if selected {
        let selection = window.style.selection;
        Paint::new(selection.r, selection.g, selection.b, 1.0)
    } else {
        HOVER_GLOW_COLOUR
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowHighlight {
    None,
    Selected,
    Hovered,
    DropHover,
}

impl RowHighlight {
    fn glow_colour(self, window: &BrowserWindow) -> Option<Paint> {
        match self {
            Self::Selected => Some(row_glow_colour(window, true)),
            Self::Hovered | Self::DropHover => Some(row_glow_colour(window, false)),
            Self::None => None,
        }
    }

    fn glow_opacity(self, window: &BrowserWindow) -> f64 {
        match self {
            Self::DropHover => window.drop_pulse_alpha().clamp(0.0, 1.0),
            Self::None | Self::Selected | Self::Hovered => 1.0,
        }
    }

    fn name_colour(self, window: &BrowserWindow) -> Paint {
        match self {
            Self::Selected => row_glow_colour(window, true),
            Self::None | Self::Hovered | Self::DropHover => window.style.ink,
        }
    }

    fn meta_colour(self, window: &BrowserWindow) -> Paint {
        match self {
            Self::Selected => row_glow_colour(window, true),
            Self::None | Self::Hovered | Self::DropHover => window.style.text,
        }
    }
}

type MetaRender = (Rect, f64, Rect, Layout, LayoutMetrics);

struct MetaColumnSpec<'a> {
    row_x: f64,
    name_column_x: f64,
    content_y: f64,
    content_height: f64,
    colour: Paint,
    text: &'a str,
}

fn meta_column_render(
    canvas: &Canvas,
    window: &BrowserWindow,
    ui_style: &UiStyle,
    column: Option<Rect>,
    spec: MetaColumnSpec<'_>,
) -> Option<MetaRender> {
    let col = column?;
    if spec.text.is_empty() {
        return None;
    }
    let (layout, metrics) = text_layout(
        canvas,
        ui_style,
        window.style.meta_size,
        spec.colour,
        TextStyleWeight::Normal,
        spec.text,
    );
    let w = natural_width(&metrics);
    let cell_x = spec.row_x + (col.x - spec.name_column_x);
    let label = right_aligned_meta_label(cell_x, col.width, spec.content_y, spec.content_height, w);
    Some((col, cell_x, label, layout, metrics))
}

struct RowGlowRequest<'a> {
    canvas: &'a Canvas<'a>,
    window: &'a BrowserWindow,
    ui_style: &'a UiStyle,
    entry: &'a DirEntry,
    row: Rect,
    name_box: Rect,
    name_colour: Paint,
    meta_colour: Paint,
    name_width: f64,
    name_layout: &'a Layout,
    name_metrics: &'a LayoutMetrics,
    size_text: &'a str,
    modified_text: &'a str,
    size_render: &'a Option<MetaRender>,
    modified_render: &'a Option<MetaRender>,
    highlight: RowHighlight,
    opacity: f64,
}

fn draw_row_highlight_glow(req: RowGlowRequest<'_>) {
    let Some(colour) = req.highlight.glow_colour(req.window) else {
        return;
    };
    let name_glow_owned = (req.name_colour != colour).then(|| {
        styled_layout(
            req.canvas,
            req.ui_style,
            &req.entry.display_name,
            LayoutSpec {
                size: req.window.style.font_size,
                colour,
                weight: TextStyleWeight::Normal,
                wrap_width: Some(req.name_width + 0.5),
                ellipsize: true,
            },
        )
    });
    let size_glow_owned = (req.meta_colour != colour).then(|| {
        req.size_render.as_ref().map(|(_, _, _, _, _)| {
            text_layout(
                req.canvas,
                req.ui_style,
                req.window.style.meta_size,
                colour,
                TextStyleWeight::Normal,
                req.size_text,
            )
        })
    });
    let modified_glow_owned = (req.meta_colour != colour).then(|| {
        req.modified_render.as_ref().map(|(_, _, _, _, _)| {
            text_layout(
                req.canvas,
                req.ui_style,
                req.window.style.meta_size,
                colour,
                TextStyleWeight::Normal,
                req.modified_text,
            )
        })
    });
    let (name_glow_layout, name_glow_metrics) = match &name_glow_owned {
        Some((layout, metrics)) => (layout, metrics),
        None => (req.name_layout, req.name_metrics),
    };
    let size_glow = req
        .size_render
        .as_ref()
        .map(|(_, _, label, layout, metrics)| {
            let (layout, metrics) = match &size_glow_owned {
                Some(Some((glow_layout, glow_metrics))) => (glow_layout, glow_metrics),
                _ => (layout, metrics),
            };
            (*label, layout, metrics)
        });
    let modified_glow = req
        .modified_render
        .as_ref()
        .map(|(_, _, label, layout, metrics)| {
            let (layout, metrics) = match &modified_glow_owned {
                Some(Some((glow_layout, glow_metrics))) => (glow_layout, glow_metrics),
                _ => (layout, metrics),
            };
            (*label, layout, metrics)
        });
    let draw_glow = |target: &Canvas| {
        draw_row_glow(
            target,
            &RowGlowSpec {
                row: req.row,
                name_box: req.name_box,
                name_metrics: req.name_metrics,
                name_glow: (name_glow_layout, name_glow_metrics),
                size_glow,
                modified_glow,
                colour,
            },
        );
    };
    if req.opacity < 1.0 || req.highlight.glow_opacity(req.window) < 1.0 {
        let glow_opacity = req.opacity * req.highlight.glow_opacity(req.window);
        req.canvas.paint_group(glow_opacity, draw_glow);
    } else {
        draw_glow(req.canvas);
    }
}

fn draw_row_content(
    canvas: &Canvas,
    window: &BrowserWindow,
    entry: &DirEntry,
    row: Rect,
    columns: &ColumnLayout,
    ui_style: &UiStyle,
    highlight: RowHighlight,
) {
    let content_y = row.y + CELL_PAD_Y;
    let content_height = ROW_HEIGHT - 2.0 * CELL_PAD_Y;
    let opacity = if entry.hidden { 0.5 } else { 1.0 };
    let name_colour = highlight.name_colour(window);
    let meta_colour = highlight.meta_colour(window);
    let icon_glyph = glyph_for(entry);
    let (icon_cell_width, icon_cell_height) = row_icon_cell_metrics(canvas, ui_style, window);
    let (icon_layout, _) = text_layout(
        canvas,
        ui_style,
        window.style.icon_size,
        window.style.icon,
        TextStyleWeight::Normal,
        icon_glyph,
    );
    let icon_ink = cached_icon_ink_bounds(window, icon_glyph, &icon_layout);
    let mut render_cache = window.render_cache.borrow_mut();
    let row_texts = render_cache.row_texts_mut(entry);
    let size_text = row_texts.size_text.as_str();
    let modified_text = row_texts.modified_text.as_str();
    let icon = row_icon_placement(row, icon_ink, icon_cell_width, icon_cell_height);
    let (name_x, name_width, name_layout, name_metrics) = row_name_layout(
        canvas,
        ui_style,
        window,
        entry,
        &icon,
        name_colour,
        columns.name_column.right(),
    );
    let name_draw_width = if name_width < natural_width(&name_metrics) {
        name_width
    } else {
        natural_width(&name_metrics)
    };
    let name_box = Rect::new(name_x, content_y, name_draw_width, content_height);
    let size_render = meta_column_render(
        canvas,
        window,
        ui_style,
        columns.size_column,
        MetaColumnSpec {
            row_x: row.x,
            name_column_x: columns.name_column.x,
            content_y,
            content_height,
            colour: meta_colour,
            text: size_text,
        },
    );
    let modified_render = meta_column_render(
        canvas,
        window,
        ui_style,
        columns.modified_column,
        MetaColumnSpec {
            row_x: row.x,
            name_column_x: columns.name_column.x,
            content_y,
            content_height,
            colour: meta_colour,
            text: modified_text,
        },
    );
    draw_row_highlight_glow(RowGlowRequest {
        canvas,
        window,
        ui_style,
        entry,
        row,
        name_box,
        name_colour,
        meta_colour,
        name_width,
        name_layout: &name_layout,
        name_metrics: &name_metrics,
        size_text,
        modified_text,
        size_render: &size_render,
        modified_render: &modified_render,
        highlight,
        opacity,
    });
    draw_row_icon_and_name(
        canvas,
        columns,
        RowIconAndName {
            row,
            opacity,
            icon_x: icon.x,
            icon_y: icon.y,
            icon_layout: &icon_layout,
            name_box,
            name_layout: &name_layout,
            name_metrics: &name_metrics,
        },
    );
    if let Some((size_col, cell_x, label, layout, metrics)) = &size_render {
        draw_clipped_meta(canvas, row, *size_col, *cell_x, *label, layout, metrics);
    }
    if let Some((modified_col, cell_x, label, layout, metrics)) = &modified_render {
        draw_clipped_meta(canvas, row, *modified_col, *cell_x, *label, layout, metrics);
    }
}

struct RowIconAndName<'a> {
    row: Rect,
    opacity: f64,
    icon_x: f64,
    icon_y: f64,
    icon_layout: &'a Layout,
    name_box: Rect,
    name_layout: &'a Layout,
    name_metrics: &'a LayoutMetrics,
}

fn draw_row_icon_and_name(canvas: &Canvas, columns: &ColumnLayout, item: RowIconAndName<'_>) {
    let RowIconAndName {
        row,
        opacity,
        icon_x,
        icon_y,
        icon_layout,
        name_box,
        name_layout,
        name_metrics,
    } = item;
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
            draw_layout_hclip(group, icon_x, icon_y, icon_layout);
        });
    } else {
        draw_layout_hclip(canvas, icon_x, icon_y, icon_layout);
    }
    if opacity < 1.0 {
        canvas.paint_group(opacity, |group| {
            draw_aligned(group, name_box, name_layout, name_metrics, 0.0, 0.5);
        });
    } else {
        draw_aligned(canvas, name_box, name_layout, name_metrics, 0.0, 0.5);
    }
    let _ = cr.restore();
}

fn draw_clipped_meta(
    canvas: &Canvas,
    row: Rect,
    column: Rect,
    cell_x: f64,
    label: Rect,
    layout: &Layout,
    metrics: &LayoutMetrics,
) {
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(cell_x, row.y, column.width.max(0.0), row.height.max(0.0));
    cr.clip();
    draw_aligned(canvas, label, layout, metrics, 1.0, 0.5);
    let _ = cr.restore();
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
        let bar = StatusBarLayout {
            rect: layout.status,
            name: Some(StatusSpan {
                rect: name_rect,
                text: name,
            }),
            separators: vec![separator_rect],
            details: vec![StatusSpan {
                rect: counts_rect,
                text: window.status_counts_text(),
            }],
        };
        draw_status_bar(
            canvas,
            &ui_style.font_family,
            &bar,
            window.style.muted,
            window.style.ink,
            StatusBarState {
                name_hovered: window.hover_status_name,
            },
        );
        return;
    }
    draw_status_fallback_line(
        canvas,
        &ui_style.font_family,
        layout.status,
        &window.status_text(),
        window.style.muted,
    );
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

/// Character boundary index under a pointer x in the inline rename field.
pub fn status_rename_index_at(
    window: &BrowserWindow,
    layout: &BrowserLayout,
    x: f64,
) -> Option<usize> {
    let rename = window.status_rename.as_ref()?;
    let ui_style = UiStyle::builtin();
    let area = status_rename_area(layout);
    let text_style = entry_text_style(&ui_style, STATUS_FONT_SIZE, window.style.ink);
    measure_canvas(|canvas| Some(rename.input.index_at_x(canvas, area, &text_style, x)))
}

/// Place the rename caret at a pointer x and anchor the drag there.
pub fn status_rename_press_at(
    window: &mut BrowserWindow,
    layout: &BrowserLayout,
    x: f64,
) -> Option<usize> {
    window.caret_pulse.touch(window.now_ms);
    let rename = window.status_rename.as_mut()?;
    let ui_style = UiStyle::builtin();
    let area = status_rename_area(layout);
    let text_style = entry_text_style(&ui_style, STATUS_FONT_SIZE, window.style.ink);
    measure_canvas(|canvas| Some(rename.input.pointer_press_x(canvas, area, &text_style, x)))
}

/// Extend the active rename drag selection to a pointer x.
pub fn status_rename_drag_to(
    window: &mut BrowserWindow,
    layout: &BrowserLayout,
    x: f64,
    anchor: usize,
) -> Option<usize> {
    let rename = window.status_rename.as_mut()?;
    let ui_style = UiStyle::builtin();
    let area = status_rename_area(layout);
    let text_style = entry_text_style(&ui_style, STATUS_FONT_SIZE, window.style.ink);
    measure_canvas(|canvas| {
        let index = rename.input.index_at_x(canvas, area, &text_style, x);
        rename.input.set_selection(anchor, index);
        Some(index)
    })
}

/// Logical x coordinate of one character boundary in the rename field.
pub fn status_rename_caret_x(
    window: &BrowserWindow,
    layout: &BrowserLayout,
    index: usize,
) -> Option<f64> {
    let rename = window.status_rename.as_ref()?;
    let ui_style = UiStyle::builtin();
    let area = status_rename_area(layout);
    let text_style = entry_text_style(&ui_style, STATUS_FONT_SIZE, window.style.ink);
    measure_canvas(|canvas| Some(rename.input.char_x(canvas, area, &text_style, index)))
}

/// Painted text box of the header path editor.
pub fn path_edit_box_rect(layout: &BrowserLayout) -> Rect {
    Rect::new(
        layout.path_area.x + ENTRY_PAD_X,
        layout.path_area.y + ENTRY_PAD_Y,
        (layout.path_area.width - 2.0 * ENTRY_PAD_X).max(0.0),
        PATH_CONTENT_HEIGHT,
    )
}

/// Inner painted text rect of the header path editor. The rounded box keeps
/// equal top, bottom, left and right padding around this rect.
pub fn path_edit_text_rect(layout: &BrowserLayout) -> Rect {
    let outline = path_edit_box_rect(layout);
    Rect::new(
        outline.x + PATH_EDIT_PAD,
        outline.y + PATH_EDIT_PAD,
        (outline.width - 2.0 * PATH_EDIT_PAD).max(0.0),
        (outline.height - 2.0 * PATH_EDIT_PAD).max(0.0),
    )
}

/// Character boundary index under a pointer x in the header path editor.
pub fn path_edit_index_at(window: &BrowserWindow, layout: &BrowserLayout, x: f64) -> Option<usize> {
    if !window.path_bar.is_editing() {
        return None;
    }
    let ui_style = UiStyle::builtin();
    let text_style = entry_text_style(&ui_style, PATH_FONT_SIZE, window.style.ink);
    let inner = path_edit_text_rect(layout);
    measure_canvas(|canvas| {
        Some(
            window
                .path_bar
                .input()
                .index_at_x(canvas, inner, &text_style, x),
        )
    })
}

/// Place the path editor caret at a pointer x and anchor the drag there.
pub fn path_edit_press_at(
    window: &mut BrowserWindow,
    layout: &BrowserLayout,
    x: f64,
) -> Option<usize> {
    if !window.path_bar.is_editing() {
        return None;
    }
    window.caret_pulse.touch(window.now_ms);
    let ui_style = UiStyle::builtin();
    let text_style = entry_text_style(&ui_style, PATH_FONT_SIZE, window.style.ink);
    let inner = path_edit_text_rect(layout);
    measure_canvas(|canvas| {
        Some(
            window
                .path_bar
                .input_mut()
                .pointer_press_x(canvas, inner, &text_style, x),
        )
    })
}

/// Extend the active path editor drag selection to a pointer x.
pub fn path_edit_drag_to(
    window: &mut BrowserWindow,
    layout: &BrowserLayout,
    x: f64,
    anchor: usize,
) -> Option<usize> {
    if !window.path_bar.is_editing() {
        return None;
    }
    let ui_style = UiStyle::builtin();
    let text_style = entry_text_style(&ui_style, PATH_FONT_SIZE, window.style.ink);
    let inner = path_edit_text_rect(layout);
    measure_canvas(|canvas| {
        let input = window.path_bar.input_mut();
        let index = input.index_at_x(canvas, inner, &text_style, x);
        input.set_selection(anchor, index);
        Some(index)
    })
}

/// Logical x coordinate of one character boundary in the header path editor.
pub fn path_edit_caret_x(
    window: &BrowserWindow,
    layout: &BrowserLayout,
    index: usize,
) -> Option<f64> {
    if !window.path_bar.is_editing() {
        return None;
    }
    let ui_style = UiStyle::builtin();
    let text_style = entry_text_style(&ui_style, PATH_FONT_SIZE, window.style.ink);
    let inner = path_edit_text_rect(layout);
    measure_canvas(|canvas| {
        Some(
            window
                .path_bar
                .input()
                .char_x(canvas, inner, &text_style, index),
        )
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
    let area = status_rename_area(layout);
    let text_style = entry_text_style(ui_style, STATUS_FONT_SIZE, window.style.ink);
    let _ = draw_text_field(
        canvas,
        &rename.input,
        &TextFieldSpec {
            rect: area,
            text_style: &text_style,
            placeholder: None,
            focused: true,
            caret_opacity: window.caret_pulse.opacity(window.now_ms),
            caret_colour: FILES_CARET_INK,
            selection_colour: Paint::new(53.0 / 255.0, 132.0 / 255.0, 228.0 / 255.0, 0.3),
        },
    );
}

fn draw_drag_ghost(canvas: &Canvas, ghost: &crate::browser::DragGhostVisual, ui_style: &UiStyle) {
    let box_rect = Rect::new(ghost.x + 10.0, ghost.y + 10.0, 42.0, 42.0);
    canvas.fill_rounded_rect(
        box_rect,
        CornerRadii::uniform(12.0),
        Paint::new(15.0 / 255.0, 18.0 / 255.0, 24.0 / 255.0, 0.88),
    );
    canvas.stroke_rounded_rect(
        box_rect_inset(box_rect),
        CornerRadii::uniform(11.5),
        Paint::new(1.0, 1.0, 1.0, 0.2),
        1.0,
    );
    let mut style = TextStyle::new(24.0, Paint::new(1.0, 1.0, 1.0, 1.0));
    style.family = ui_style.font_family.clone();
    draw_text_centered(
        canvas,
        box_rect.x + box_rect.width / 2.0,
        box_rect.y + box_rect.height / 2.0,
        ghost.emoji,
        &style,
    );
    if ghost.count > 1 {
        let mut badge = TextStyle::new(11.0, Paint::new(1.0, 1.0, 1.0, 1.0));
        badge.family = ui_style.font_family.clone();
        draw_text_centered(
            canvas,
            box_rect.right() - 7.0,
            box_rect.bottom() - 7.0,
            &ghost.count.to_string(),
            &badge,
        );
    }
}

fn box_rect_inset(rect: Rect) -> Rect {
    Rect::new(
        rect.x + 0.5,
        rect.y + 0.5,
        rect.width - 1.0,
        rect.height - 1.0,
    )
}

/// Render the drag icon surface with the same emoji and optional count badge.
pub fn render_drag_icon(emoji: &'static str, count: usize) -> Result<cairo::ImageSurface, UiError> {
    let ui_style = UiStyle::builtin();
    HeadlessSurface::render(RenderTarget::new(42.0, 42.0, 1.0), |canvas| {
        draw_drag_ghost(
            canvas,
            &crate::browser::DragGhostVisual {
                x: -10.0,
                y: -10.0,
                emoji,
                count,
            },
            &ui_style,
        );
    })
}

/// Render one browser frame into a Cairo surface.
pub fn render_browser_surface(
    window: &BrowserWindow,
    scale: f64,
) -> Result<cairo::ImageSurface, UiError> {
    render_browser_surface_with_corners(window, scale, false)
}

/// Render one browser frame with square corners when the window is the sole
/// tiled window in its workspace.
pub fn render_browser_surface_with_corners(
    window: &BrowserWindow,
    scale: f64,
    square_corners: bool,
) -> Result<cairo::ImageSurface, UiError> {
    HeadlessSurface::render(
        RenderTarget::new(window_width(window), window.height.max(360.0), scale),
        |canvas| draw_browser_with_corners(canvas, window, square_corners),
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
mod tests;
