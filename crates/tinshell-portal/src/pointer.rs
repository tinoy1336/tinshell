//! Pointer hit testing and interaction routing for the chooser window.

use std::time::{Duration, Instant};
use tinshell_ui::DOUBLE_CLICK_MS;

use tinshell_app::{AxisSource, PointerKind, TouchPhase, WindowEvent};
use tinshell_draw::{Point, Rect};
use tinshell_ui::file_browser::{
    COLUMN_HEADER_HEIGHT, ColumnResize, ColumnResizeBoundary, ROW_HEIGHT, column_min_widths,
    column_separator_hits, place_row_rect, places_max_scroll,
};
use tinshell_ui::path_navigator::{
    breadcrumb_popup_contains, breadcrumb_popup_row_at, breadcrumb_popup_scrollbar_hit,
    breadcrumb_segment_at, drag_breadcrumb_popup_scrollbar, scroll_breadcrumb_popup,
};
use tinshell_ui::preview_divider::{DIVIDER_HIT_WIDTH, PreviewDividerDrag};
use tinshell_ui::{CursorRole, Modifiers};

use crate::render::{
    ChooserHover, ChooserLayout, TOOLTIP_ACCEPT, TOOLTIP_BACK, TOOLTIP_CANCEL, TOOLTIP_FORWARD,
    TOOLTIP_HIDDEN, TOOLTIP_PREVIEW, TOOLTIP_RELOAD, TOOLTIP_UP, modal_button_boxes,
    name_entry_drag_to_x, name_entry_press_at_x, path_edit_drag_to_x, path_edit_press_at_x,
    preview_max_width, preview_open_box, tooltip_place_id, tooltip_segment_id,
};
use crate::window::ChooserWindow;
use tinshell_ui::file_browser::SortKey;

/// One semantic target under a pointer position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChooserHit {
    Back,
    Forward,
    Up,
    Hidden,
    Reload,
    Crumb(String),
    CrumbArrow(usize),
    PathBar,
    PathEntry,
    Place(usize),
    Column(SortKey),
    ColumnSeparator(ColumnResizeBoundary),
    Row(usize),
    ListingEmpty,
    PreviewDivider,
    PreviewPane,
    PreviewOpen,
    NameEntry,
    PreviewToggle,
    Cancel,
    Accept,
    ModalPrimary,
    ModalSecondary,
    None,
}

/// Text field with an active pointer selection drag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextDragField {
    Path,
    Name,
}

/// Per-window pointer state kept between events.
#[derive(Debug, Clone, Default)]
pub struct PortalPointerState {
    pub hover: ChooserHover,
    pub modifiers: Modifiers,
    preview_drag: Option<PreviewDividerDrag>,
    breadcrumb_scroll_drag: Option<f64>,
    text_drag: Option<(TextDragField, usize)>,
    pub column_resize: Option<ColumnResize>,
    last_row_click: Option<(usize, Instant)>,
    epoch: Option<Instant>,
}

fn inside(rect: Rect, x: f64, y: f64) -> bool {
    x >= rect.x && x < rect.right() && y >= rect.y && y < rect.bottom()
}

/// Resolve the control under a surface-local point.
pub fn hit_test(window: &ChooserWindow, _filter_open: bool, x: f64, y: f64) -> ChooserHit {
    let layout = ChooserLayout::compute(window);
    if let Some(modal) = &window.modal {
        return hit_modal(&layout, modal, x, y);
    }
    if let Some(hit) = hit_header_buttons(&layout, x, y) {
        return hit;
    }
    if let Some(hit) = hit_path_or_places(window, &layout, x, y) {
        return hit;
    }
    if let Some(hit) = hit_preview_pane(window, &layout, x, y) {
        return hit;
    }
    if inside(listing_hit_area(&layout), x, y) {
        return hit_listing(window, &layout, x, y);
    }
    if let Some(rect) = layout.name_entry
        && inside(rect, x, y)
    {
        return ChooserHit::NameEntry;
    }
    hit_footer_buttons(&layout, x, y).unwrap_or(ChooserHit::None)
}

fn hit_modal(layout: &ChooserLayout, modal: &crate::window::Modal, x: f64, y: f64) -> ChooserHit {
    let (primary, secondary) = modal_button_boxes(layout, modal);
    if inside(primary, x, y) {
        return ChooserHit::ModalPrimary;
    }
    if secondary.is_some_and(|rect| inside(rect, x, y)) {
        return ChooserHit::ModalSecondary;
    }
    ChooserHit::None
}

fn hit_header_buttons(layout: &ChooserLayout, x: f64, y: f64) -> Option<ChooserHit> {
    for (rect, hit) in [
        (layout.back_button, ChooserHit::Back),
        (layout.forward_button, ChooserHit::Forward),
        (layout.up_button, ChooserHit::Up),
        (layout.hidden_button, ChooserHit::Hidden),
        (layout.preview_toggle, ChooserHit::PreviewToggle),
        (layout.reload_button, ChooserHit::Reload),
    ] {
        if inside(rect, x, y) {
            return Some(hit);
        }
    }
    None
}

fn hit_footer_buttons(layout: &ChooserLayout, x: f64, y: f64) -> Option<ChooserHit> {
    for (rect, hit) in [
        (layout.cancel_button, ChooserHit::Cancel),
        (layout.accept_button, ChooserHit::Accept),
    ] {
        if inside(rect, x, y) {
            return Some(hit);
        }
    }
    None
}

fn hit_path_or_places(
    window: &ChooserWindow,
    layout: &ChooserLayout,
    x: f64,
    y: f64,
) -> Option<ChooserHit> {
    if inside(layout.path_area, x, y) {
        if window.path_editing {
            return Some(ChooserHit::PathEntry);
        }
        return Some(hit_path_bar(layout, x, y));
    }
    if inside(layout.places, x, y) {
        let max_scroll = places_max_scroll(window.places.len(), layout.places.height);
        let scroll = window.places_scroll.clamp(0.0, max_scroll);
        for index in 0..window.places.len() {
            let row = place_row_rect(layout.places, index, scroll);
            if inside(row, x, y) && y >= layout.places.y && y < layout.places.bottom() {
                return Some(ChooserHit::Place(index));
            }
        }
    }
    None
}

fn hit_preview_pane(
    window: &ChooserWindow,
    layout: &ChooserLayout,
    x: f64,
    y: f64,
) -> Option<ChooserHit> {
    let pane = layout.preview?;
    let divider = Rect::new(
        pane.x - 2.0 - DIVIDER_HIT_WIDTH / 2.0,
        pane.y,
        DIVIDER_HIT_WIDTH,
        pane.height,
    );
    if inside(divider, x, y) {
        return Some(ChooserHit::PreviewDivider);
    }
    if inside(pane, x, y) {
        if let Some(button) = preview_open_box(window, pane)
            && inside(button, x, y)
        {
            return Some(ChooserHit::PreviewOpen);
        }
        return Some(ChooserHit::PreviewPane);
    }
    None
}

fn hit_path_bar(layout: &ChooserLayout, x: f64, y: f64) -> ChooserHit {
    if let Some(index) = breadcrumb_segment_at(&layout.path_nav, x, y)
        && let Some(segment) = layout.path_nav.segments.get(index)
    {
        if segment.is_separator() {
            return ChooserHit::CrumbArrow(index);
        }
        return ChooserHit::Crumb(segment.target.to_string());
    }
    ChooserHit::PathBar
}

fn listing_hit_area(layout: &ChooserLayout) -> Rect {
    Rect::new(
        layout.listing.x,
        layout.body.y,
        layout.listing.width,
        layout.body.height,
    )
}

fn hit_listing(window: &ChooserWindow, layout: &ChooserLayout, x: f64, y: f64) -> ChooserHit {
    if y < layout.listing.y + COLUMN_HEADER_HEIGHT {
        for (_, boundary, rect) in column_separator_hits(
            layout.columns.header,
            layout.columns.name_column.height,
            (layout.columns.size_column.width > 0.0).then_some(layout.columns.size_column.x),
            (layout.columns.modified_column.width > 0.0)
                .then_some(layout.columns.modified_column.x),
        ) {
            if inside(rect, x, y) {
                return ChooserHit::ColumnSeparator(boundary);
            }
        }
        for key in [SortKey::Name, SortKey::Size, SortKey::Modified] {
            if inside(layout.columns.header_cell(key), x, y) {
                return ChooserHit::Column(key);
            }
        }
    }
    if y >= layout.listing.y + COLUMN_HEADER_HEIGHT {
        let offset = y - (layout.listing.y + COLUMN_HEADER_HEIGHT) + window.scroll_offset;
        let index = (offset / ROW_HEIGHT).floor();
        if index >= 0.0 {
            let index = index as usize;
            let row = layout.row_rect(index, window.scroll_offset);
            if inside(row, x, y)
                && y >= layout.body.y
                && y < layout.body.bottom()
                && index < window.visible_entries().len()
            {
                return ChooserHit::Row(index);
            }
        }
    }
    ChooserHit::ListingEmpty
}

fn hover_for(hit: &ChooserHit) -> ChooserHover {
    let mut hover = ChooserHover::default();
    match hit {
        ChooserHit::Row(index) => hover.row = Some(*index),
        ChooserHit::Place(index) => hover.place = Some(*index),
        ChooserHit::Back => hover.back = true,
        ChooserHit::Forward => hover.forward = true,
        ChooserHit::Up => hover.up = true,
        ChooserHit::Hidden => hover.hidden = true,
        ChooserHit::Reload => hover.reload = true,
        ChooserHit::PreviewToggle => hover.preview = true,
        ChooserHit::PreviewOpen => hover.preview_open = true,
        ChooserHit::Cancel => hover.cancel = true,
        ChooserHit::Accept => hover.accept = true,
        ChooserHit::ModalPrimary => hover.modal_primary = true,
        ChooserHit::ModalSecondary => hover.modal_secondary = true,
        _ => {}
    }
    hover
}

fn tooltip_target(
    hit: &ChooserHit,
    layout: &ChooserLayout,
    window: &ChooserWindow,
    x: f64,
    y: f64,
) -> Option<u64> {
    match hit {
        ChooserHit::Back => Some(TOOLTIP_BACK),
        ChooserHit::Forward => Some(TOOLTIP_FORWARD),
        ChooserHit::Up => Some(TOOLTIP_UP),
        ChooserHit::Hidden => Some(TOOLTIP_HIDDEN),
        ChooserHit::PreviewToggle => Some(TOOLTIP_PREVIEW),
        ChooserHit::Reload => Some(TOOLTIP_RELOAD),
        ChooserHit::Cancel => Some(TOOLTIP_CANCEL),
        ChooserHit::Accept => Some(TOOLTIP_ACCEPT),
        ChooserHit::Place(index) => Some(tooltip_place_id(*index)),
        _ if !window.path_editing && inside(layout.path_area, x, y) => {
            breadcrumb_segment_at(&layout.path_nav, x, y)
                .filter(|index| {
                    layout
                        .path_nav
                        .segments
                        .get(*index)
                        .is_some_and(|segment| !segment.target.is_empty())
                })
                .map(tooltip_segment_id)
        }
        _ => None,
    }
}

fn update_hover(
    window: &mut ChooserWindow,
    state: &mut PortalPointerState,
    hit: ChooserHit,
    x: f64,
    y: f64,
) {
    let layout = ChooserLayout::compute(window);
    if window.breadcrumb_popup_interactive() {
        window.hover_breadcrumb_row = layout
            .breadcrumb_popup
            .as_ref()
            .and_then(|popup| breadcrumb_popup_row_at(popup, x, y));
        state.hover = ChooserHover::default();
        window.hover_segment = None;
        window.tooltip_state.clear();
        return;
    }
    state.hover = hover_for(&hit);
    window.hover_breadcrumb_row = None;
    window.hover_segment = if !window.path_editing && inside(layout.path_area, x, y) {
        breadcrumb_segment_at(&layout.path_nav, x, y)
    } else {
        None
    };
    let target = tooltip_target(&hit, &layout, window, x, y);
    let now = Instant::now();
    let epoch = *state.epoch.get_or_insert(now);
    let now_ms = now.duration_since(epoch).as_millis() as u64;
    window.tooltip_state.hover(target, now_ms);
}

/// Pointer cursor role for the chooser at surface-local `(x, y)`.
pub fn cursor_role(
    window: &ChooserWindow,
    state: &PortalPointerState,
    x: f64,
    y: f64,
) -> CursorRole {
    let layout = ChooserLayout::compute(window);
    if let Some(popup) = layout.breadcrumb_popup.as_ref()
        && window.breadcrumb_popup_interactive()
    {
        if state.breadcrumb_scroll_drag.is_some()
            || breadcrumb_popup_scrollbar_hit(popup).is_some_and(|rect| inside(rect, x, y))
        {
            return CursorRole::Grab;
        }
        if breadcrumb_popup_contains(popup, x, y) {
            return CursorRole::Default;
        }
    }
    let hit = hit_test(window, false, x, y);
    if state.preview_drag.is_some()
        || state.column_resize.is_some()
        || matches!(
            hit,
            ChooserHit::PreviewDivider | ChooserHit::ColumnSeparator(_)
        )
    {
        CursorRole::EwResize
    } else if matches!(hit, ChooserHit::PathEntry | ChooserHit::NameEntry) {
        tinshell_ui::text_input_cursor()
    } else {
        CursorRole::Default
    }
}

/// Apply one pointer event to a chooser window. Returns true when the event
/// changed app state.
pub fn handle_pointer(
    window: &mut ChooserWindow,
    state: &mut PortalPointerState,
    event: &WindowEvent,
) -> bool {
    let WindowEvent::Pointer { kind, x, y, .. } = event else {
        return false;
    };
    let now = Instant::now();
    match kind {
        PointerKind::Enter | PointerKind::Motion => handle_pointer_motion(window, state, *x, *y),
        PointerKind::Leave => handle_pointer_leave(window, state),
        PointerKind::Press(button) if *button == 0x110 => {
            window.cancel_flicks();
            window.tooltip_state.clear();
            let hit = hit_test(window, false, *x, *y);
            begin_press(window, state, hit, now, *x, *y)
        }
        PointerKind::Release(button) if *button == 0x110 => {
            finish_pointer_drag(window, state, *x);
            false
        }
        PointerKind::Axis { dx, dy, .. } if *dy != 0.0 || *dx != 0.0 => {
            handle_pointer_axis(window, state, *x, *y, *dx, *dy)
        }
        PointerKind::ScrollAxis {
            dx,
            dy,
            source,
            stop,
            timestamp_ms,
        } => handle_pointer_scroll_axis(
            window,
            state,
            PointerAxisSample {
                x: *x,
                y: *y,
                dx: *dx,
                dy: *dy,
                source: *source,
                stop: *stop,
                timestamp_ms: *timestamp_ms,
            },
        ),
        PointerKind::Press(_) | PointerKind::Release(_) | PointerKind::Axis { .. } => false,
    }
}

fn handle_pointer_motion(
    window: &mut ChooserWindow,
    state: &mut PortalPointerState,
    x: f64,
    y: f64,
) -> bool {
    if state.breadcrumb_scroll_drag.is_some() {
        return drag_breadcrumb_scrollbar(window, state, x, y);
    }
    if state.preview_drag.is_some() {
        drag_preview(window, state, x);
        return true;
    }
    if state.column_resize.is_some() {
        drag_column_resize(window, state, x);
        return true;
    }
    if state.text_drag.is_some() {
        drag_text_selection(window, state, x);
        return true;
    }
    let hit = hit_test(window, false, x, y);
    update_hover(window, state, hit, x, y);
    true
}

fn handle_pointer_leave(window: &mut ChooserWindow, state: &mut PortalPointerState) -> bool {
    state.hover = ChooserHover::default();
    state.preview_drag = None;
    state.breadcrumb_scroll_drag = None;
    state.column_resize = None;
    state.text_drag = None;
    window.hover_segment = None;
    window.hover_breadcrumb_row = None;
    window.tooltip_state.clear();
    true
}

fn drag_text_selection(window: &mut ChooserWindow, state: &PortalPointerState, x: f64) {
    let Some((field, anchor)) = state.text_drag else {
        return;
    };
    let layout = ChooserLayout::compute(window);
    match field {
        TextDragField::Path => {
            path_edit_drag_to_x(window, &layout, x, anchor);
        }
        TextDragField::Name => {
            name_entry_drag_to_x(window, &layout, x, anchor);
        }
    }
}

fn finish_pointer_drag(window: &mut ChooserWindow, state: &mut PortalPointerState, x: f64) {
    if state.preview_drag.is_some() {
        drag_preview(window, state, x);
    }
    if state.column_resize.is_some() {
        drag_column_resize(window, state, x);
    }
    state.preview_drag = None;
    state.breadcrumb_scroll_drag = None;
    state.column_resize = None;
    state.text_drag = None;
}

fn handle_pointer_axis(
    window: &mut ChooserWindow,
    state: &mut PortalPointerState,
    x: f64,
    y: f64,
    dx: f64,
    dy: f64,
) -> bool {
    let _ = state;
    window.cancel_flicks();
    let layout = ChooserLayout::compute(window);
    if window.breadcrumb_popup_interactive()
        && let Some(popup_layout) = layout.breadcrumb_popup.as_ref()
        && breadcrumb_popup_contains(popup_layout, x, y)
    {
        if let Some(menu) = window.breadcrumb_popup.as_mut() {
            scroll_breadcrumb_popup(menu, popup_layout, dx, dy);
        }
        return true;
    }
    if inside(layout.path_area, x, y) {
        let delta = if dx != 0.0 { dx } else { dy };
        return window.scroll_path_by(delta);
    }
    if inside(layout.places, x, y) {
        return window.scroll_places_by(dy);
    }
    if inside(layout.listing, x, y) {
        return window.scroll_by(dy);
    }
    false
}

struct PointerAxisSample {
    x: f64,
    y: f64,
    dx: f64,
    dy: f64,
    source: AxisSource,
    stop: bool,
    timestamp_ms: u64,
}

fn handle_pointer_scroll_axis(
    window: &mut ChooserWindow,
    _state: &mut PortalPointerState,
    sample: PointerAxisSample,
) -> bool {
    let PointerAxisSample {
        x,
        y,
        dx,
        dy,
        source,
        stop,
        timestamp_ms,
    } = sample;
    let source = tinshell_ui::scroll::ScrollSource::from(source);
    let layout = ChooserLayout::compute(window);
    if window.breadcrumb_popup_interactive()
        && let Some(popup_layout) = layout.breadcrumb_popup.as_ref()
        && breadcrumb_popup_contains(popup_layout, x, y)
    {
        if let Some(menu) = window.breadcrumb_popup.as_mut() {
            scroll_breadcrumb_popup(menu, popup_layout, dx, dy);
        }
        return true;
    }
    if inside(layout.path_area, x, y) {
        let delta = if dx != 0.0 { dx } else { dy };
        return window.scroll_path_by(delta);
    }
    if inside(layout.places, x, y) {
        window
            .flick_places
            .input(dx, dy, source, stop, timestamp_ms);
        if dy != 0.0 {
            return window.scroll_places_by(dy);
        }
        return true;
    }
    if inside(layout.listing, x, y) {
        window
            .flick_listing
            .input(dx, dy, source, stop, timestamp_ms);
        if dy != 0.0 {
            return window.scroll_by(dy);
        }
        return true;
    }
    false
}

/// Apply one touch event to a chooser window. Touch motion updates a divider
/// drag without updating hover.
pub fn handle_touch(
    window: &mut ChooserWindow,
    state: &mut PortalPointerState,
    event: &WindowEvent,
) -> bool {
    let WindowEvent::Touch { phase, x, y, .. } = event else {
        return false;
    };
    let now = Instant::now();
    match phase {
        TouchPhase::Down => {
            window.cancel_flicks();
            window.tooltip_state.clear();
            let hit = hit_test(window, false, *x, *y);
            begin_press(window, state, hit, now, *x, *y)
        }
        TouchPhase::Motion => {
            if state.breadcrumb_scroll_drag.is_some() {
                drag_breadcrumb_scrollbar(window, state, *x, *y)
            } else if state.preview_drag.is_some() {
                drag_preview(window, state, *x)
            } else if state.column_resize.is_some() {
                drag_column_resize(window, state, *x)
            } else if let Some((field, anchor)) = state.text_drag {
                let layout = ChooserLayout::compute(window);
                match field {
                    TextDragField::Path => {
                        path_edit_drag_to_x(window, &layout, *x, anchor);
                    }
                    TextDragField::Name => {
                        name_entry_drag_to_x(window, &layout, *x, anchor);
                    }
                }
                true
            } else {
                false
            }
        }
        TouchPhase::Up => {
            if state.preview_drag.is_some() {
                drag_preview(window, state, *x);
            }
            if state.column_resize.is_some() {
                drag_column_resize(window, state, *x);
            }
            state.preview_drag = None;
            state.breadcrumb_scroll_drag = None;
            state.column_resize = None;
            state.text_drag = None;
            false
        }
        TouchPhase::Cancel => {
            state.hover = ChooserHover::default();
            state.preview_drag = None;
            state.breadcrumb_scroll_drag = None;
            state.column_resize = None;
            state.text_drag = None;
            window.hover_segment = None;
            window.hover_breadcrumb_row = None;
            window.tooltip_state.clear();
            true
        }
    }
}

fn drag_column_resize(window: &mut ChooserWindow, state: &mut PortalPointerState, x: f64) -> bool {
    let Some(resize) = state.column_resize else {
        return false;
    };
    resize.update(x, &mut window.column_widths)
}

fn drag_preview(window: &mut ChooserWindow, state: &mut PortalPointerState, x: f64) -> bool {
    let Some(mut drag) = state.preview_drag else {
        return false;
    };
    let max = preview_max_width(window);
    let asked = drag.asked_width(x, max);
    if drag.reenable(asked) {
        window.reenable_preview();
    }
    let outcome = window.divider_drag_outcome(asked);
    drag.snapped = outcome.folded;
    state.preview_drag = Some(drag);
    true
}

fn drag_breadcrumb_scrollbar(
    window: &mut ChooserWindow,
    state: &mut PortalPointerState,
    x: f64,
    y: f64,
) -> bool {
    let Some(grab) = state.breadcrumb_scroll_drag else {
        return false;
    };
    let layout = ChooserLayout::compute(window);
    let Some(popup_layout) = layout.breadcrumb_popup.as_ref() else {
        return false;
    };
    let offset = drag_breadcrumb_popup_scrollbar(popup_layout, Point::new(x, y), grab);
    let Some(menu) = window.breadcrumb_popup.as_mut() else {
        return false;
    };
    if let Some(offset) = offset {
        menu.horizontal_scroll_offset = offset;
    }
    true
}

fn begin_press(
    window: &mut ChooserWindow,
    state: &mut PortalPointerState,
    hit: ChooserHit,
    now: Instant,
    x: f64,
    y: f64,
) -> bool {
    if window.breadcrumb_popup_interactive() {
        let layout = ChooserLayout::compute(window);
        if let Some(popup_layout) = layout.breadcrumb_popup.as_ref() {
            if let Some(hit_rect) = breadcrumb_popup_scrollbar_hit(popup_layout)
                && inside(hit_rect, x, y)
            {
                let grab = popup_layout
                    .horizontal_scrollbar
                    .map(|thumb| x - thumb.x)
                    .unwrap_or(0.0);
                state.breadcrumb_scroll_drag = Some(grab);
                state.hover = ChooserHover::default();
                return true;
            }
            if let Some(row) = breadcrumb_popup_row_at(popup_layout, x, y) {
                let target = window
                    .breadcrumb_popup
                    .as_ref()
                    .and_then(|menu| menu.entries.get(row))
                    .map(|entry| entry.path.clone());
                window.close_breadcrumb_popup();
                if let Some(target) = target {
                    window.navigate(&target, true);
                }
                state.hover = ChooserHover::default();
                state.last_row_click = None;
                return true;
            }
            if breadcrumb_popup_contains(popup_layout, x, y) {
                return true;
            }
            if let ChooserHit::CrumbArrow(index) = hit {
                let same = window
                    .breadcrumb_popup
                    .as_ref()
                    .is_some_and(|menu| menu.arrow_index == index);
                window.close_breadcrumb_popup();
                if !same {
                    window.open_breadcrumb_popup(index);
                }
            } else {
                window.close_breadcrumb_popup();
            }
            state.hover = ChooserHover::default();
            return true;
        }
    }
    state.hover = hover_for(&hit);
    press(window, state, hit, now, x)
}

fn press(
    window: &mut ChooserWindow,
    state: &mut PortalPointerState,
    hit: ChooserHit,
    now: Instant,
    x: f64,
) -> bool {
    match hit {
        ChooserHit::ModalPrimary | ChooserHit::ModalSecondary => press_modal(window, state, hit),
        ChooserHit::PathEntry | ChooserHit::NameEntry => press_text_field(window, state, hit, x),
        ChooserHit::PreviewPane
        | ChooserHit::PreviewOpen
        | ChooserHit::PreviewToggle
        | ChooserHit::Cancel
        | ChooserHit::Accept
        | ChooserHit::ListingEmpty
        | ChooserHit::None => press_action(window, hit),
        _ => press_browse(window, state, hit, now, x),
    }
}

fn press_text_field(
    window: &mut ChooserWindow,
    state: &mut PortalPointerState,
    hit: ChooserHit,
    x: f64,
) -> bool {
    let layout = ChooserLayout::compute(window);
    if hit == ChooserHit::PathEntry {
        let index = path_edit_press_at_x(window, &layout, x);
        state.text_drag = Some((TextDragField::Path, index));
        window.focus = crate::window::Focus::Path;
    } else {
        let index = name_entry_press_at_x(window, &layout, x);
        state.text_drag = Some((TextDragField::Name, index));
        window.focus = crate::window::Focus::Name;
    }
    window.caret_pulse.touch(window.now_ms);
    true
}

fn press_action(window: &mut ChooserWindow, hit: ChooserHit) -> bool {
    match hit {
        ChooserHit::PreviewPane | ChooserHit::ListingEmpty | ChooserHit::None => false,
        ChooserHit::PreviewOpen => {
            let Some(path) = window.preview_path.clone() else {
                return false;
            };
            window.preview_open(&path);
            true
        }
        ChooserHit::PreviewToggle => {
            window.toggle_preview();
            true
        }
        ChooserHit::Cancel => {
            window.close();
            true
        }
        ChooserHit::Accept => {
            let _ = window.try_accept();
            true
        }
        _ => false,
    }
}

fn press_browse(
    window: &mut ChooserWindow,
    state: &mut PortalPointerState,
    hit: ChooserHit,
    now: Instant,
    x: f64,
) -> bool {
    match hit {
        ChooserHit::Back | ChooserHit::Forward => {
            let can_move = if hit == ChooserHit::Back {
                window.can_go_back()
            } else {
                window.can_go_forward()
            };
            if can_move {
                if hit == ChooserHit::Back {
                    window.back();
                } else {
                    window.forward();
                }
                state.last_row_click = None;
            }
            true
        }
        ChooserHit::Up => {
            window.up();
            state.last_row_click = None;
            true
        }
        ChooserHit::Hidden => {
            window.toggle_hidden();
            true
        }
        ChooserHit::Reload => {
            window.reload_now();
            true
        }
        ChooserHit::Crumb(target) => {
            window.navigate(&target, true);
            state.last_row_click = None;
            true
        }
        ChooserHit::CrumbArrow(index) => {
            window.open_breadcrumb_popup(index);
            state.last_row_click = None;
            true
        }
        ChooserHit::PathBar => {
            window.begin_path_edit();
            true
        }
        ChooserHit::Place(index) => {
            if let Some(place) = window.places.get(index).cloned() {
                window.navigate(&place.path, true);
                state.last_row_click = None;
            }
            true
        }
        ChooserHit::Column(key) => {
            window.set_sort(key);
            state.last_row_click = None;
            true
        }
        ChooserHit::ColumnSeparator(boundary) => {
            press_column_separator(window, state, boundary, x);
            true
        }
        ChooserHit::Row(index) => press_row(window, state, index, now),
        ChooserHit::PreviewDivider => {
            let start_width = window.preview_width().min(preview_max_width(window));
            state.preview_drag = Some(PreviewDividerDrag::begin(x, start_width));
            true
        }
        _ => false,
    }
}

fn press_modal(
    window: &mut ChooserWindow,
    state: &mut PortalPointerState,
    hit: ChooserHit,
) -> bool {
    if hit == ChooserHit::ModalPrimary {
        window.modal_ok();
        state.last_row_click = None;
    } else {
        window.modal_cancel();
    }
    true
}

fn press_column_separator(
    window: &ChooserWindow,
    state: &mut PortalPointerState,
    boundary: ColumnResizeBoundary,
    x: f64,
) {
    let layout = ChooserLayout::compute(window);
    let mins = column_min_widths(true, true);
    state.column_resize = ColumnResize::begin(
        boundary,
        x,
        layout.columns.name_column.width,
        layout.columns.size_column.width,
        layout.columns.modified_column.width,
        mins,
    );
    state.last_row_click = None;
}

fn press_row(
    window: &mut ChooserWindow,
    state: &mut PortalPointerState,
    index: usize,
    now: Instant,
) -> bool {
    let mods = state.modifiers;
    let activate = !mods.ctrl
        && !mods.shift
        && state.last_row_click.is_some_and(|(last, at)| {
            last == index && now.duration_since(at) <= Duration::from_millis(DOUBLE_CLICK_MS)
        });
    if activate {
        state.last_row_click = None;
        window.activate_row(index);
    } else if mods.ctrl || mods.shift {
        state.last_row_click = None;
        window.select_row(index, mods.ctrl, mods.shift);
    } else {
        state.last_row_click = Some((index, now));
        window.select_row(index, false, false);
    }
    true
}
