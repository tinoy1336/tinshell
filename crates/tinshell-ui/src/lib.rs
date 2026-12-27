//! Shared Cairo/Pango widget toolkit and deterministic headless rendering for
//! tinshell v2 apps.
//!
//! Widgets lay out in logical pixels and paint through [`tinshell_draw`].
//! [`input::UiInput`] and [`hit::HitMap`] implement hover, focus, press,
//! release, scroll and key routing without a toolkit dependency. Headless
//! rendering multiplies logical sizes by the scale factor and produces stable
//! ARGB32 PNG bytes for deterministic headless rendering.

pub mod button;
pub mod card;
pub mod chrome;
pub mod confirm_popup;
pub mod file_browser;
pub mod file_picker_footer;
pub mod footer_flash;
pub mod geometry;
pub mod glow;
mod gpu_image;
pub mod headless;
pub mod hit;
pub mod icon;
pub mod image;
pub mod input;
pub mod layout;
pub mod loading;
pub mod menu;
pub mod path_autofill;
pub mod path_navigator;
pub mod popup;
pub mod popup_surface;
pub mod preview_divider;
pub mod row;
pub mod scroll;
pub mod style;
pub mod text;
pub mod text_buffer;
pub mod text_edit_menu;
pub mod text_input;
pub mod tooltip;

#[cfg(test)]
pub(crate) mod test_support;

pub use button::{Button, ButtonState};
pub use card::{
    CardAction, CardActionBarLayout, CardActionBarState, CardFrame, CardFrameSpec, CardGeometry,
    CardHeaderLayout, CardHeaderSpec, CardHeaderState, CardKeyBinding, CardKeys, CardPalette,
    CardStatusBar, GlyphButtonState, HeaderControl, PathBarItem, PathBarState, PathSegment,
};
pub use chrome::{
    HeaderBarGeometry, HeaderButtonState, HeaderSlots, header_bar, layout_header as header_slots,
};
pub use file_picker_footer::{
    EMPTY_FOOTER_LABEL, FilePickerFooterLayout, draw_file_picker_footer,
    file_picker_footer_clicked, file_picker_footer_hit, file_picker_footer_label,
    layout_file_picker_footer,
};
pub use footer_flash::{FOOTER_FLASH_DURATION_MS, FooterFlash, FooterMessageKind};
pub use geometry::{Insets, Size};
pub use headless::{HeadlessSurface, RenderTarget, UiError};
pub use hit::{CursorRole, HitMap, HitRegion, WidgetId};
pub use icon::{draw_icon, find_icon, find_icon_in};
pub use image::{
    ImageError, decode_still, fit_rect, load_still, paint_image, paint_image_region,
    paint_image_with_matrix, try_paint_rgba_gpu,
};
pub use input::{
    FocusCycle, InputEffect, InputEvent, InputSource, Key, KeyEvent, Modifiers, PointerButton,
    UiInput,
};
pub use layout::{Column, Row};
pub use loading::{LoadingDots, call_site_size};
pub use menu::{Menu, MenuItem};
pub use pango;
pub use pangocairo;
pub use path_navigator::{
    BREADCRUMB_H_SCROLLBAR_SPEC, BREADCRUMB_MENU_FONT_SIZE, BREADCRUMB_MENU_GAP,
    BREADCRUMB_MENU_GLOW_PAD_Y, BREADCRUMB_MENU_MAX_HEIGHT, BREADCRUMB_MENU_MAX_WIDTH,
    BREADCRUMB_MENU_MIN_WIDTH, BREADCRUMB_MENU_OUTER_PAD, BREADCRUMB_MENU_PAD_X,
    BREADCRUMB_MENU_ROW_HEIGHT, BreadcrumbBase, BreadcrumbPopupKeyOutcome, BreadcrumbPopupLayout,
    BreadcrumbPopupMenu, BreadcrumbPopupRowLayout, BreadcrumbPopupState, BreadcrumbSegment,
    BreadcrumbSiblingEntry, ClosingBreadcrumbPopup, PATH_BAR_HEIGHT, PATH_BAR_SCROLLBAR_SPEC,
    PATH_CHEVRON, PATH_FONT_SIZE, PATH_INDICATOR_HEIGHT, PATH_INDICATOR_WIDTH, PATH_PAD_X,
    PATH_PAD_Y, PathNavigatorLayout, PathNavigatorPalette, PathNavigatorState, PathScrollLayout,
    breadcrumb_arrow_at, breadcrumb_bases, breadcrumb_bases_for_path, breadcrumb_content_width,
    breadcrumb_hit_boxes, breadcrumb_popup_contains, breadcrumb_popup_deadline_ms,
    breadcrumb_popup_hit_rows, breadcrumb_popup_interactive, breadcrumb_popup_row_at,
    breadcrumb_popup_scrollbar_hit, breadcrumb_segment_at, breadcrumb_separator_rect,
    breadcrumb_tail_rect, closing_breadcrumb_popup, drag_breadcrumb_popup_scrollbar,
    draw_breadcrumb_popup, draw_path_navigator, layout_breadcrumb_popup, layout_path_navigator,
    open_breadcrumb_popup, open_breadcrumb_popup_for_path, reveal_breadcrumb_popup_current,
    route_breadcrumb_popup_key, scroll_breadcrumb_popup, tick_breadcrumb_popup_fade,
};
pub use popup::{PopupPlacement, PopupSide};
pub use popup_surface::{
    FrostedPopup, POPUP_FADE_MS, POPUP_MENU_BLUR_RADIUS, PopupFade, PopupFadePhase,
    PopupSurfaceCache, PopupSurfaceSpec, frosted_menu_spec, frosted_popup_cache_key,
    frosted_popup_spec, paint_frosted_menu, paint_frosted_popup, place_popup_panel,
};
pub use preview_divider::{
    DEFAULT_PREVIEW_WIDTH, DIVIDER_HIT_WIDTH, PANED_HANDLE_STRIP, PREVIEW_MIN_WIDTH,
    PREVIEW_SNAP_SHUT_WIDTH, PreviewDividerDrag, PreviewDividerLayout, draw_preview_divider,
    draw_preview_divider_line, layout_preview_divider, preview_max_width,
};
pub use row::RowItem;
pub use scroll::{FlickScroll, ScrollSource, ScrollState};
pub use style::{LIVE_INHERITED_FONT_SIZE, UiStyle};
pub use text::{TextAlign, draw_text, draw_text_centered, measure_text};
pub use text_buffer::TextBuffer;
pub use text_edit_menu::{
    PRIMARY_POINTER_BUTTON, SECONDARY_POINTER_BUTTON, SystemTextClipboard, TextClipboard,
    TextEditArrow, TextEditCapabilities, TextEditCommand, TextEditMenu, TextEditMenuState,
    TextEditMenuTheme, TextEditRow, TextEditRowKind, is_secondary, is_secondary_button,
};
pub use text_input::{
    ENTRY_CARET_WIDTH, TextCaretPulse, TextCaretSpec, TextFieldPaint, TextInput,
    delete_word_forward_boundary, draw_text_caret_and_selection,
    draw_text_caret_and_selection_with_opacity, draw_text_input, entry_scroll_offset,
    layout_caret_x, layout_index_at_x, next_word_boundary, prev_word_boundary, text_input_cursor,
    text_input_cursor_at, word_range_at,
};
pub use tinshell_draw::{
    Canvas, CornerRadii, Frost, GlyphExtents, GradientStop, GskShadow, LayoutMetrics, LineCapStyle,
    OverlapRing, Paint, Point, Rect, RingGroup, RingSpec, TextStyle, TextStyleWeight, blend_screen,
    clamp01, overlap_ring_groups, ring_angles,
};
pub use tooltip::{
    TOOLTIP_BORDER, TOOLTIP_DELAY_MS, TOOLTIP_FILL, TOOLTIP_GAP, TOOLTIP_PAD_X, TOOLTIP_PAD_Y,
    TOOLTIP_RADIUS, TooltipState, draw_tooltip, tooltip_label, tooltip_rect,
};
