//! Pointer hit testing and interaction routing for the chooser window.

use std::time::{Duration, Instant};

use tinshell_app::{AxisSource, PointerKind, TouchPhase, WindowEvent};
use tinshell_draw::Rect;
use tinshell_ui::file_browser::{
    COLUMN_HEADER_HEIGHT, ROW_HEIGHT, place_row_rect, places_max_scroll,
};
use tinshell_ui::scroll::ScrollSource;
use tinshell_ui::{CursorRole, Modifiers};

use crate::fs::SortKey;
use crate::render::{
    ChooserHover, ChooserLayout, breadcrumb_boxes, filter_option_boxes, filter_popup_rect,
    modal_button_boxes, name_entry_drag_to_x, name_entry_press_at_x, path_edit_drag_to_x,
    path_edit_press_at_x, preview_open_box,
};
use crate::window::ChooserWindow;

const DOUBLE_CLICK_MS: u64 = 400;

/// One semantic target under a pointer position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChooserHit {
    Back,
    Forward,
    Up,
    Hidden,
    Reload,
    Crumb(String),
    PathBar,
    PathEntry,
    Place(usize),
    Column(SortKey),
    Row(usize),
    ListingEmpty,
    PreviewDivider,
    PreviewPane,
    PreviewOpen,
    Filter,
    FilterPopup,
    FilterOption(usize),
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
    filter_open: bool,
    dragging_preview: bool,
    text_drag: Option<(TextDragField, usize)>,
    last_row_click: Option<(usize, Instant)>,
}

fn inside(rect: Rect, x: f64, y: f64) -> bool {
    x >= rect.x && x < rect.right() && y >= rect.y && y < rect.bottom()
}

/// Resolve the control under a surface-local point.
pub fn hit_test(window: &ChooserWindow, filter_open: bool, x: f64, y: f64) -> ChooserHit {
    let layout = ChooserLayout::compute(window);
    if let Some(modal) = &window.modal {
        let (primary, secondary) = modal_button_boxes(&layout, modal);
        if inside(primary, x, y) {
            return ChooserHit::ModalPrimary;
        }
        if secondary.is_some_and(|rect| inside(rect, x, y)) {
            return ChooserHit::ModalSecondary;
        }
        return ChooserHit::None;
    }
    if filter_open && let Some(panel) = filter_popup_rect(window, &layout) {
        for (rect, index) in filter_option_boxes(window, &layout) {
            if inside(rect, x, y) {
                return ChooserHit::FilterOption(index);
            }
        }
        if inside(panel, x, y) {
            return ChooserHit::FilterPopup;
        }
    }
    for (rect, hit) in [
        (layout.back_button, ChooserHit::Back),
        (layout.forward_button, ChooserHit::Forward),
        (layout.up_button, ChooserHit::Up),
        (layout.hidden_button, ChooserHit::Hidden),
        (layout.reload_button, ChooserHit::Reload),
    ] {
        if inside(rect, x, y) {
            return hit;
        }
    }
    if window.path_editing {
        if inside(layout.path_area, x, y) {
            return ChooserHit::PathEntry;
        }
    } else if inside(layout.path_area, x, y) {
        for (rect, target) in breadcrumb_boxes(window, &layout) {
            if inside(rect, x, y) {
                return ChooserHit::Crumb(target);
            }
        }
        return ChooserHit::PathBar;
    }
    if inside(layout.places, x, y) {
        let max_scroll = places_max_scroll(window.places.len(), layout.places.height);
        let scroll = window.places_scroll.clamp(0.0, max_scroll);
        for index in 0..window.places.len() {
            let row = place_row_rect(layout.places, index, scroll);
            if inside(row, x, y) && y >= layout.places.y && y < layout.places.bottom() {
                return ChooserHit::Place(index);
            }
        }
    }
    if let Some(pane) = layout.preview {
        let divider = Rect::new(pane.x - 4.0, pane.y, 8.0, pane.height);
        if inside(divider, x, y) {
            return ChooserHit::PreviewDivider;
        }
        if inside(pane, x, y) {
            if let Some(button) = preview_open_box(window, pane)
                && inside(button, x, y)
            {
                return ChooserHit::PreviewOpen;
            }
            return ChooserHit::PreviewPane;
        }
    }
    if inside(
        Rect::new(
            layout.listing.x,
            layout.body.y,
            layout.listing.width,
            layout.body.height,
        ),
        x,
        y,
    ) {
        if y < layout.listing.y + COLUMN_HEADER_HEIGHT {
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
        return ChooserHit::ListingEmpty;
    }
    if let Some(rect) = layout.filter_dropdown
        && inside(rect, x, y)
    {
        return ChooserHit::Filter;
    }
    if let Some(rect) = layout.name_entry
        && inside(rect, x, y)
    {
        return ChooserHit::NameEntry;
    }
    for (rect, hit) in [
        (layout.preview_toggle, ChooserHit::PreviewToggle),
        (layout.cancel_button, ChooserHit::Cancel),
        (layout.accept_button, ChooserHit::Accept),
    ] {
        if inside(rect, x, y) {
            return hit;
        }
    }
    ChooserHit::None
}

fn hover_for(hit: &ChooserHit, filter_open: bool) -> ChooserHover {
    let mut hover = ChooserHover {
        filter_open,
        ..ChooserHover::default()
    };
    match hit {
        ChooserHit::Row(index) => hover.row = Some(*index),
        ChooserHit::Place(index) => hover.place = Some(*index),
        ChooserHit::Back => hover.back = true,
        ChooserHit::Forward => hover.forward = true,
        ChooserHit::Up => hover.up = true,
        ChooserHit::Hidden => hover.hidden = true,
        ChooserHit::Reload => hover.reload = true,
        ChooserHit::Filter => hover.filter = true,
        ChooserHit::FilterOption(index) => hover.filter_option = Some(*index),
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

/// Pointer cursor role for the chooser at surface-local `(x, y)`.
pub fn cursor_role(
    window: &ChooserWindow,
    state: &PortalPointerState,
    x: f64,
    y: f64,
) -> CursorRole {
    let hit = hit_test(window, state.filter_open, x, y);
    if state.dragging_preview || matches!(hit, ChooserHit::PreviewDivider) {
        CursorRole::EwResize
    } else if matches!(hit, ChooserHit::PathEntry | ChooserHit::NameEntry) {
        tinshell_ui::text_input_cursor()
    } else {
        CursorRole::Default
    }
}

fn map_axis_source(source: AxisSource) -> ScrollSource {
    match source {
        AxisSource::Wheel => ScrollSource::Wheel,
        AxisSource::Finger => ScrollSource::Finger,
        AxisSource::Continuous => ScrollSource::Continuous,
        AxisSource::Unknown => ScrollSource::Unknown,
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
        PointerKind::Enter | PointerKind::Motion => {
            if state.dragging_preview {
                drag_preview(window, *x);
                let hit = hit_test(window, state.filter_open, *x, *y);
                state.hover = hover_for(&hit, state.filter_open);
                return true;
            }
            if let Some((field, anchor)) = state.text_drag {
                let layout = ChooserLayout::compute(window);
                match field {
                    TextDragField::Path => {
                        path_edit_drag_to_x(window, &layout, *x, anchor);
                    }
                    TextDragField::Name => {
                        name_entry_drag_to_x(window, &layout, *x, anchor);
                    }
                }
                return true;
            }
            let hit = hit_test(window, state.filter_open, *x, *y);
            state.hover = hover_for(&hit, state.filter_open);
            true
        }
        PointerKind::Leave => {
            state.hover = ChooserHover {
                filter_open: state.filter_open,
                ..ChooserHover::default()
            };
            state.dragging_preview = false;
            state.text_drag = None;
            true
        }
        PointerKind::Press(button) if *button == 0x110 => {
            window.cancel_flicks();
            let hit = hit_test(window, state.filter_open, *x, *y);
            begin_press(window, state, hit, now, *x)
        }
        PointerKind::Release(button) if *button == 0x110 => {
            state.dragging_preview = false;
            state.text_drag = None;
            false
        }
        PointerKind::Axis { dy, .. } if *dy != 0.0 => {
            window.cancel_flicks();
            let layout = ChooserLayout::compute(window);
            if inside(layout.places, *x, *y) {
                return window.scroll_places_by(*dy);
            }
            if inside(layout.listing, *x, *y) {
                return window.scroll_by(*dy);
            }
            false
        }
        PointerKind::ScrollAxis {
            dx,
            dy,
            source,
            stop,
            timestamp_ms,
        } => {
            let source = map_axis_source(*source);
            let layout = ChooserLayout::compute(window);
            if inside(layout.places, *x, *y) {
                window
                    .flick_places
                    .input(*dx, *dy, source, *stop, *timestamp_ms);
                if *dy != 0.0 {
                    return window.scroll_places_by(*dy);
                }
                return true;
            }
            if inside(layout.listing, *x, *y) {
                window
                    .flick_listing
                    .input(*dx, *dy, source, *stop, *timestamp_ms);
                if *dy != 0.0 {
                    return window.scroll_by(*dy);
                }
                return true;
            }
            false
        }
        PointerKind::Press(_) | PointerKind::Release(_) | PointerKind::Axis { .. } => false,
    }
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
            let hit = hit_test(window, state.filter_open, *x, *y);
            begin_press(window, state, hit, now, *x)
        }
        TouchPhase::Motion => {
            if state.dragging_preview {
                drag_preview(window, *x)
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
            state.dragging_preview = false;
            state.text_drag = None;
            false
        }
        TouchPhase::Cancel => {
            state.hover = ChooserHover {
                filter_open: state.filter_open,
                ..ChooserHover::default()
            };
            state.dragging_preview = false;
            state.text_drag = None;
            true
        }
    }
}

fn drag_preview(window: &mut ChooserWindow, x: f64) -> bool {
    let layout = ChooserLayout::compute(window);
    let asked = (layout.surface.width - 8.0 - x).max(0.0);
    let _ = window.divider_drag(asked);
    true
}

fn begin_press(
    window: &mut ChooserWindow,
    state: &mut PortalPointerState,
    hit: ChooserHit,
    now: Instant,
    x: f64,
) -> bool {
    if state.filter_open
        && !matches!(
            hit,
            ChooserHit::Filter | ChooserHit::FilterPopup | ChooserHit::FilterOption(_)
        )
    {
        state.filter_open = false;
        state.hover = hover_for(&ChooserHit::None, false);
        return true;
    }
    state.hover = hover_for(&hit, state.filter_open);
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
        ChooserHit::ModalPrimary => {
            window.modal_ok();
            state.last_row_click = None;
            true
        }
        ChooserHit::ModalSecondary => {
            window.modal_cancel();
            true
        }
        ChooserHit::Back => {
            if window.can_go_back() {
                window.back();
                state.last_row_click = None;
            }
            true
        }
        ChooserHit::Forward => {
            if window.can_go_forward() {
                window.forward();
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
        ChooserHit::PathBar => {
            window.begin_path_edit();
            true
        }
        ChooserHit::PathEntry => {
            let layout = ChooserLayout::compute(window);
            let index = path_edit_press_at_x(window, &layout, x);
            state.text_drag = Some((TextDragField::Path, index));
            window.focus = crate::window::Focus::Path;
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
        ChooserHit::Row(index) => {
            let mods = state.modifiers;
            let activate = !mods.ctrl
                && !mods.shift
                && state.last_row_click.is_some_and(|(last, at)| {
                    last == index
                        && now.duration_since(at) <= Duration::from_millis(DOUBLE_CLICK_MS)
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
        ChooserHit::PreviewDivider => {
            state.dragging_preview = true;
            true
        }
        ChooserHit::PreviewPane => false,
        ChooserHit::PreviewOpen => {
            if let Some(path) = window.preview_path.clone() {
                window.preview_open(&path);
                true
            } else {
                false
            }
        }
        ChooserHit::Filter => {
            if window.active_filter_name().is_some() {
                state.filter_open = !state.filter_open;
                state.hover = hover_for(&hit, state.filter_open);
                true
            } else {
                false
            }
        }
        ChooserHit::FilterPopup => true,
        ChooserHit::FilterOption(index) => {
            window.set_filter(index);
            state.filter_open = false;
            state.hover = hover_for(&ChooserHit::None, false);
            true
        }
        ChooserHit::NameEntry => {
            let layout = ChooserLayout::compute(window);
            let index = name_entry_press_at_x(window, &layout, x);
            state.text_drag = Some((TextDragField::Name, index));
            window.focus = crate::window::Focus::Name;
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
        ChooserHit::ListingEmpty | ChooserHit::None => false,
    }
}
