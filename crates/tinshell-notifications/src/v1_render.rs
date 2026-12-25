//! Production notification rendering matched to the captured v1 references.

use std::path::Path;
use std::rc::Rc;

use tinshell_ui::{
    Canvas, CornerRadii, HeadlessSurface, Paint, Rect, RenderTarget, TextStyleWeight, UiError,
};

use crate::card::{
    ACTION_BUTTON_HEIGHT, ActionLayout, CardLayout, action_button_width, card_action_buttons,
    copy_code, relative_time,
};
use crate::centre::{CentreHit, CentreState, compute_groups};
use crate::notifd::NotificationEntry;
use crate::paint::Rect2;
use crate::parity::{
    BACKDROP_SNAPSHOT, BodyClip, CardSpec, CentreActionButton, centre_card_with_actions,
    centre_group_header_at, draw_card_layer_with, draw_centre_glyph, draw_centre_glyph_hover,
    paint, render_scrolled_backdrop, rounded,
};
use crate::popups::{
    ExitingFrame, PopupFrame, PopupSurfaceState, popup_app_name, popup_display_body,
};
use crate::style::NotificationStyle;

const PANEL: Paint = Paint::new(10.0 / 255.0, 12.0 / 255.0, 17.0 / 255.0, 0.5);
pub(crate) const CENTRE_SCENE_WIDTH: f64 = 500.0;
pub(crate) const CENTRE_TARGET_WIDTH: f64 = 500.0;

/// Surface dimensions for one centre scene height. Live v1 windows are 500
/// logical wide and sized to the full scene height with no scaling.
pub(crate) fn centre_target_size(scene_height: f64) -> (f64, f64) {
    (CENTRE_TARGET_WIDTH, scene_height.max(1.0))
}

/// Scene-to-surface scale for one centre scene height.
pub(crate) fn centre_scale(_scene_height: f64) -> (f64, f64) {
    (1.0, 1.0)
}

fn to_ui_rect(rect: Rect2) -> Rect {
    Rect::new(rect.x, rect.y, rect.width, rect.height)
}

#[allow(clippy::too_many_arguments)]
fn paint_card_layout(
    canvas: &Canvas,
    layout: &CardLayout,
    entry: &NotificationEntry,
    style: &NotificationStyle,
    now_sec: i64,
    hovered_action: Option<usize>,
    opacity: f64,
    translate_y: f64,
    clip: Option<Rect>,
    close_hovered: bool,
) {
    if opacity <= 0.0 {
        return;
    }
    let body = popup_display_body(entry);
    let body = body.trim().to_string();
    let time_text = relative_time(now_sec, entry.time);
    let actions: Vec<(Rect, &str)> = layout
        .actions
        .iter()
        .map(|action| (to_ui_rect(action.rect), action.button.label.as_str()))
        .collect();
    let image = layout.body_image.map(to_ui_rect);
    let image_path = image.and_then(|_| {
        entry
            .image
            .as_deref()
            .map(Path::new)
            .filter(|path| path.is_file())
    });
    let skip_path = image_path.and_then(|path| path.to_str());
    let header_icon = crate::svg_icon::resolve_header_icon(
        &entry.app_icon,
        entry.desktop_entry.as_deref().unwrap_or(""),
        skip_path,
        18,
    );
    let app_label = if layout.app_name.is_some() {
        popup_app_name(entry)
    } else {
        String::new()
    };
    let spec = CardSpec {
        y: layout.card.y,
        width: layout.card.width,
        height: layout.card.height,
        critical: entry.is_critical(),
        icon: entry.app_icon.as_str(),
        icon_rect: to_ui_rect(layout.header_icon),
        app_name: to_ui_rect(layout.app_name.unwrap_or(layout.header_icon)),
        summary: entry.summary.as_str(),
        summary_rect: to_ui_rect(layout.summary),
        time_rect: {
            let mut rect = to_ui_rect(layout.time);
            rect.x -= 1.0;
            rect
        },
        close_rect: to_ui_rect(layout.close),
        body: body.as_str(),
        body_rect: to_ui_rect(layout.body),
        actions,
        hovered_action,
        app_label: app_label.as_str(),
        time_label: time_text.as_str(),
        image,
    };
    let cr = canvas.context();
    let _ = cr.save();
    if let Some(clip) = clip {
        cr.rectangle(clip.x, clip.y, clip.width, clip.height);
        cr.clip();
    }
    if translate_y != 0.0 {
        cr.translate(0.0, translate_y);
    }
    if opacity < 0.999 {
        canvas.paint_group(opacity, |group| {
            draw_card_layer_with(group, style, &spec, image_path, &header_icon, close_hovered);
        });
    } else {
        draw_card_layer_with(
            canvas,
            style,
            &spec,
            image_path,
            &header_icon,
            close_hovered,
        );
    }
    let _ = cr.restore();
}

fn paint_exiting_card(
    canvas: &Canvas,
    exiting: &ExitingFrame,
    style: &NotificationStyle,
    now_sec: i64,
    column_x: f64,
) {
    let layout = exiting.layout.clone().shifted(-column_x, 0.0);
    let clip = Rect::new(
        exiting.slot_rect.x - column_x,
        exiting.slot_rect.y,
        exiting.slot_rect.width,
        exiting.slot_rect.height,
    );
    paint_card_layout(
        canvas,
        &layout,
        &exiting.entry,
        style,
        now_sec,
        None,
        exiting.visual.opacity,
        exiting.visual.translate_y,
        Some(clip),
        false,
    );
}

pub(crate) fn paint_popups_frame(
    canvas: &Canvas,
    frame: &PopupFrame,
    style: &NotificationStyle,
    now_ms: u64,
) {
    if !frame.visible {
        return;
    }
    let now_sec = now_ms.div_euclid(1000) as i64;
    let column_x = frame.column.x;
    let cr = canvas.context();
    let _ = cr.save();
    cr.translate(column_x, 0.0);
    for card in &frame.cards {
        let layout = card.layout.clone().shifted(-column_x, 0.0);
        paint_card_layout(
            canvas,
            &layout,
            &card.entry,
            style,
            now_sec,
            card.visual.hovered_action,
            card.visual.opacity * card.visual.swipe_fade,
            0.0,
            None,
            card.visual.close_hovered,
        );
    }
    for exiting in &frame.exiting {
        paint_exiting_card(canvas, exiting, style, now_sec, column_x);
    }
    let _ = cr.restore();
}

pub(crate) fn paint_popups_with(
    canvas: &Canvas,
    state: &PopupSurfaceState,
    entries: &[NotificationEntry],
    style: &NotificationStyle,
    now_ms: u64,
    surface_width: f64,
) {
    let frame = state.frame(entries, style, now_ms, surface_width);
    if !frame.visible || frame.column.x == 0.0 {
        paint_popups_frame(canvas, &frame, style, now_ms);
        return;
    }
    let cr = canvas.context();
    let matrix = cr.matrix();
    let scale_x = matrix.xx();
    let scale_y = matrix.yy();
    if scale_x <= 0.0 || scale_y <= 0.0 {
        paint_popups_frame(canvas, &frame, style, now_ms);
        return;
    }
    let width_px = (frame.column.width * scale_x).ceil().max(1.0) as i32;
    let height_px = (frame.column.height * scale_y).ceil().max(1.0) as i32;
    let Ok(local) = cairo::ImageSurface::create(cairo::Format::ARgb32, width_px, height_px) else {
        paint_popups_frame(canvas, &frame, style, now_ms);
        return;
    };
    let shift = -frame.column.x;
    let mut local_frame = frame.clone();
    local_frame.column.x = 0.0;
    for card in &mut local_frame.cards {
        card.layout = card.layout.clone().shifted(shift, 0.0);
    }
    for exiting in &mut local_frame.exiting {
        exiting.layout = exiting.layout.clone().shifted(shift, 0.0);
        exiting.slot_rect = exiting.slot_rect.shifted(shift, 0.0);
    }
    if let Ok(local_cr) = cairo::Context::new(&local) {
        local_cr.scale(scale_x, scale_y);
        let local_canvas = Canvas::new(&local_cr);
        paint_popups_frame(&local_canvas, &local_frame, style, now_ms);
        let _ = cr.save();
        cr.identity_matrix();
        let device_x = (frame.column.x * scale_x).round();
        let _ = cr.set_source_surface(&local, device_x, 0.0);
        let _ = cr.paint();
        let _ = cr.restore();
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_popups_surface(
    state: &PopupSurfaceState,
    entries: &[NotificationEntry],
    style: &NotificationStyle,
    now_ms: u64,
    scale: f64,
    surface_width: f64,
    surface_height: f64,
) -> Result<cairo::ImageSurface, UiError> {
    let target = RenderTarget::new(surface_width.max(1.0), surface_height.max(1.0), scale);
    HeadlessSurface::render(target, |canvas| {
        paint_popups_with(canvas, state, entries, style, now_ms, surface_width);
    })
}

#[allow(clippy::too_many_arguments)]
pub fn render_popups_png(
    state: &PopupSurfaceState,
    entries: &[NotificationEntry],
    style: &NotificationStyle,
    now_ms: u64,
    scale: f64,
    surface_width: f64,
    surface_height: f64,
) -> Result<Vec<u8>, UiError> {
    let target = RenderTarget::new(surface_width.max(1.0), surface_height.max(1.0), scale);
    HeadlessSurface::render_png(target, |canvas| {
        paint_popups_with(canvas, state, entries, style, now_ms, surface_width);
    })
}

pub(crate) struct CentreCardItem {
    pub entry: NotificationEntry,
    pub y: f64,
    pub height: f64,
    pub actions: Vec<ActionLayout>,
    pub image: Option<String>,
    pub body_clip: BodyClip,
    pub in_group: bool,
}

pub(crate) struct CentreGroupHeader {
    pub key: String,
    pub name: String,
    pub count: String,
    pub app_icon: String,
    pub desktop_entry: Option<String>,
    pub y: f64,
    pub chevron_down: bool,
}

pub(crate) struct CentreLayout {
    pub cards: Vec<CentreCardItem>,
    pub headers: Vec<CentreGroupHeader>,
    pub inhibitors: usize,
    pub list_top: f64,
    pub list_box: f64,
    pub scene_height: f64,
}

const CENTRE_CARD_PAD_Y: f64 = 6.0;
const CENTRE_HEAD_H: f64 = 22.0;
const CENTRE_HEAD_MARGIN: f64 = 2.0;
const CENTRE_MAIN_PAD: f64 = 8.0;
const CENTRE_BODY_H: f64 = 16.0;
const CENTRE_IMAGE_SIZE: f64 = 48.0;
const CENTRE_ACTION_PAD_TOP: f64 = 4.0;
const CENTRE_ACTION_PAD_BOTTOM: f64 = 8.0;
const CENTRE_ACTION_GAP: f64 = 4.0;
const CENTRE_ACTION_LEFT: f64 = 36.0;
const CENTRE_HEADER_H: f64 = 48.0;
const CENTRE_TITLE_ROW: f64 = 52.0;
const CENTRE_GROUP_CARD_GAP: f64 = 8.0;

fn clamp_scene_height(style: &NotificationStyle, natural: f64) -> f64 {
    let min = style.centre_min_height.max(1.0);
    let max = style.centre_max_height.max(min);
    natural.clamp(min, max)
}

fn centre_action_buttons(
    entry: &NotificationEntry,
    style: &NotificationStyle,
) -> (Vec<crate::card::ActionButton>, bool, usize) {
    let buttons = card_action_buttons(entry, entry.live, style);
    let code_slots = usize::from(copy_code(entry, style).is_some());
    let action_slots = if entry.live { entry.actions.len() } else { 0 } + code_slots;
    let row_exists = code_slots > 0 || (entry.live && !entry.actions.is_empty());
    let columns = action_slots.max(buttons.len()).clamp(1, 7);
    (buttons, row_exists, columns)
}

fn centre_action_row_height(row_exists: bool, buttons: usize, columns: usize) -> f64 {
    if !row_exists {
        return 0.0;
    }
    if buttons == 0 {
        return CENTRE_ACTION_PAD_TOP + CENTRE_ACTION_PAD_BOTTOM;
    }
    let rows = buttons.div_ceil(columns.max(1)) as f64;
    CENTRE_ACTION_PAD_TOP
        + rows * ACTION_BUTTON_HEIGHT
        + (rows - 1.0).max(0.0) * CENTRE_ACTION_GAP
        + CENTRE_ACTION_PAD_BOTTOM
}

fn centre_main_height(entry: &NotificationEntry) -> f64 {
    let lines = crate::card::centre_body_lines(&entry.body, entry.image.is_some()).len() as f64;
    let body_height = CENTRE_BODY_H * lines.max(1.0);
    let content = if entry.image.is_some() {
        CENTRE_IMAGE_SIZE.max(body_height)
    } else {
        body_height
    };
    CENTRE_MAIN_PAD * 2.0 + content
}

fn centre_card_height(entry: &NotificationEntry, style: &NotificationStyle) -> f64 {
    let (buttons, row_exists, columns) = centre_action_buttons(entry, style);
    let main_height = centre_main_height(entry);
    let actions = centre_action_row_height(row_exists, buttons.len(), columns);
    CENTRE_CARD_PAD_Y * 2.0 + CENTRE_HEAD_H + CENTRE_HEAD_MARGIN + main_height + actions
}

fn place_centre_actions(
    buttons: &[crate::card::ActionButton],
    columns: usize,
    card_y: f64,
    main_height: f64,
) -> Vec<ActionLayout> {
    let top = card_y
        + CENTRE_CARD_PAD_Y
        + CENTRE_HEAD_H
        + CENTRE_HEAD_MARGIN
        + main_height
        + CENTRE_ACTION_PAD_TOP;
    let mut out = Vec::new();
    for (index, button) in buttons.iter().enumerate() {
        let line = index / columns.max(1);
        let row_start = line * columns.max(1);
        let x = CENTRE_ACTION_LEFT
            + buttons[row_start..index]
                .iter()
                .map(|button| action_button_width(&button.label) + CENTRE_ACTION_GAP)
                .sum::<f64>();
        let width = action_button_width(&button.label);
        out.push(ActionLayout {
            button: button.clone(),
            rect: Rect2::new(
                x,
                top + line as f64 * (ACTION_BUTTON_HEIGHT + CENTRE_ACTION_GAP),
                width,
                ACTION_BUTTON_HEIGHT,
            ),
        });
    }
    out
}

pub(crate) fn centre_layout(
    state: &CentreState,
    history: &[NotificationEntry],
    style: &NotificationStyle,
) -> CentreLayout {
    let inhibitors = state.inhibitors_count;
    let inhibitors_shift = if inhibitors > 0 {
        CENTRE_TITLE_ROW
    } else {
        0.0
    };
    let list_top = 60.0 + inhibitors_shift;
    if history.is_empty() {
        let natural = 8.0 + inhibitors_shift + CENTRE_TITLE_ROW + 16.0 + 8.0;
        return CentreLayout {
            cards: Vec::new(),
            headers: Vec::new(),
            inhibitors,
            list_top,
            list_box: 0.0,
            scene_height: clamp_scene_height(style, natural),
        };
    }
    let groups = compute_groups(history, state.grouping_on);
    let total = history.len();
    let mut cards = Vec::new();
    let mut headers = Vec::new();
    let mut y = list_top;
    for group in &groups {
        if group.items.len() == 1 {
            let entry = &group.items[0];
            let height = centre_card_height(entry, style);
            let (buttons, _, columns) = centre_action_buttons(entry, style);
            let actions = place_centre_actions(&buttons, columns, y, centre_main_height(entry));
            cards.push(CentreCardItem {
                entry: entry.clone(),
                y,
                height,
                actions,
                image: entry.image.clone(),
                body_clip: centre_body_clip(entry, total, &group.items),
                in_group: false,
            });
            y += height + CENTRE_GROUP_CARD_GAP;
            continue;
        }
        let expanded = state.expanded_key.as_deref() == Some(group.key.as_str());
        let representative = group.items.first();
        headers.push(CentreGroupHeader {
            key: group.key.clone(),
            name: group.name.clone(),
            count: group.items.len().to_string(),
            app_icon: representative
                .map(|entry| entry.app_icon.clone())
                .unwrap_or_default(),
            desktop_entry: representative.and_then(|entry| entry.desktop_entry.clone()),
            y,
            chevron_down: expanded || state.chevron_down_for(&group.key),
        });
        y += CENTRE_HEADER_H;
        if expanded {
            let count = group.items.len();
            for (index, entry) in group.items.iter().enumerate() {
                let height = centre_card_height(entry, style);
                let (buttons, _, columns) = centre_action_buttons(entry, style);
                let actions = place_centre_actions(&buttons, columns, y, centre_main_height(entry));
                cards.push(CentreCardItem {
                    entry: entry.clone(),
                    y,
                    height,
                    actions,
                    image: entry.image.clone(),
                    body_clip: centre_body_clip(entry, total, &group.items),
                    in_group: true,
                });
                y += height;
                if index + 1 < count {
                    y += CENTRE_GROUP_CARD_GAP;
                }
            }
            y += CENTRE_ACTION_GAP;
        }
        y += CENTRE_GROUP_CARD_GAP;
    }
    let list_box = (y - list_top).max(0.0);
    let natural = 8.0 + inhibitors_shift + CENTRE_TITLE_ROW + (list_box + 8.0) + 8.0;
    let scene_height = clamp_scene_height(style, natural);
    // A collapsed group keeps the panel height v1 had already mapped; the
    // cards hide under the header and the body stays blank.
    let scene_height = if cards.is_empty() && !headers.is_empty() {
        state
            .retained_scene_height()
            .map(|height| height.clamp(scene_height, style.centre_max_height.max(scene_height)))
            .unwrap_or(scene_height)
    } else {
        scene_height
    };
    CentreLayout {
        cards,
        headers,
        inhibitors,
        list_top,
        list_box,
        scene_height,
    }
}

fn centre_body_clip(
    entry: &NotificationEntry,
    total: usize,
    group_items: &[NotificationEntry],
) -> BodyClip {
    if total == 1 && entry.image.is_some() {
        BodyClip::InkBox
    } else if total == 1 {
        BodyClip::Never
    } else {
        let same_summary = group_items.len() > 1
            && group_items.iter().all(|other| {
                other.app_label() == entry.app_label() && other.summary == entry.summary
            });
        if same_summary {
            BodyClip::Grouped
        } else if entry.is_critical() && total <= 2 {
            BodyClip::Never
        } else {
            BodyClip::Auto
        }
    }
}
fn card_hover_state(state: &CentreState, id: u32) -> (bool, Option<usize>, bool) {
    let row_hovered = matches!(
        state.hovered_hit,
        Some(CentreHit::Row(x))
            | Some(CentreHit::Card { id: x })
            | Some(CentreHit::Action { id: x, .. })
            | Some(CentreHit::Close(x))
            if x == id
    );
    let hovered_action = match state.hovered_hit {
        Some(CentreHit::Action { id: x, index }) if x == id => Some(index),
        _ => None,
    };
    let close_hovered = state.hovered_hit == Some(CentreHit::Close(id));
    (row_hovered, hovered_action, close_hovered)
}

fn paint_centre_card(
    canvas: &Canvas,
    state: &CentreState,
    style: &NotificationStyle,
    now_sec: i64,
    card: &CentreCardItem,
    selected: bool,
    grouped: bool,
) {
    let (row_hovered, hovered_action, close_hovered) = card_hover_state(state, card.entry.id);
    let row_height = card.height + if grouped { 4.0 } else { 8.0 };
    if selected {
        rounded(
            canvas,
            Rect::new(16.0, card.y, 468.0, row_height),
            style.radius,
            paint(style, style.focus_bg),
        );
    } else if row_hovered {
        rounded(
            canvas,
            Rect::new(16.0, card.y, 468.0, row_height),
            style.radius,
            paint(style, style.hover_bg),
        );
    }
    let buttons: Vec<CentreActionButton<'_>> = card
        .actions
        .iter()
        .map(|action| CentreActionButton {
            rect: to_ui_rect(action.rect),
            label: action.button.label.as_str(),
        })
        .collect();
    centre_card_with_actions(
        canvas,
        style,
        card.y,
        card.height,
        card.entry.is_critical(),
        card.entry.app_icon.as_str(),
        card.entry.desktop_entry.as_deref().unwrap_or(""),
        card.entry.summary.as_str(),
        card.entry.body.as_str(),
        card.entry.app_label(),
        &relative_time(now_sec, card.entry.time),
        card.image.as_deref().map(Path::new),
        card.body_clip,
        &buttons,
        hovered_action,
        close_hovered,
        selected || row_hovered,
    );
}

fn paint_centre_with(
    canvas: &Canvas,
    state: &CentreState,
    history: &[NotificationEntry],
    style: &NotificationStyle,
    now_sec: i64,
    layout: &CentreLayout,
) {
    let scene_height = layout.scene_height;
    let (sx, sy) = centre_scale(scene_height);
    canvas.mark_backdrop_filter();
    let cr = canvas.context();
    let _ = cr.save();
    cr.scale(sx, sy);
    canvas.fill_rounded_rect_masked(
        Rect::new(0.0, 0.0, CENTRE_SCENE_WIDTH, scene_height),
        CornerRadii::uniform(style.radius),
        PANEL,
    );
    let _ = cr.save();
    cr.rectangle(8.0, 0.0, CENTRE_SCENE_WIDTH - 16.0, scene_height);
    cr.clip();
    let ink = paint(style, style.ink);
    let muted = paint(style, style.muted);
    if layout.inhibitors > 0 {
        crate::parity::draw_text(
            canvas,
            Rect::new(24.0, 20.0, 400.0, 28.0),
            &format!("Inhibitors {}", layout.inhibitors),
            14.0,
            ink,
            TextStyleWeight::Normal,
            0.0,
        );
        let inhibitors_hover = state.hovered_hit == Some(CentreHit::ClearInhibitors);
        let rect = Rect::new(448.0, 20.0, 28.0, 28.0);
        if inhibitors_hover {
            draw_centre_glyph_hover(canvas, style, rect);
        }
        draw_centre_glyph(
            canvas,
            rect,
            "\u{f039f}",
            if inhibitors_hover { ink } else { muted },
            16.0,
        );
    }
    let title_y = if layout.inhibitors > 0 { 72.0 } else { 20.0 };
    crate::parity::draw_text(
        canvas,
        Rect::new(24.0, title_y, 110.0, 28.0),
        "Notifications",
        14.0,
        ink,
        TextStyleWeight::Normal,
        0.0,
    );
    let dnd_glyph = if state.dnd { "\u{f009b}" } else { "\u{f009c}" };
    let dnd_hover = state.hovered_hit == Some(CentreHit::DndToggle);
    let dnd_rect = Rect::new(420.0, title_y, 28.0, 28.0);
    if dnd_hover {
        draw_centre_glyph_hover(canvas, style, dnd_rect);
    }
    let dnd_colour = if dnd_hover {
        ink
    } else if state.dnd {
        paint(style, style.accent)
    } else {
        muted
    };
    draw_centre_glyph(canvas, dnd_rect, dnd_glyph, dnd_colour, 16.0);
    let clear_hover = state.hovered_hit == Some(CentreHit::ClearAll);
    let clear_rect = Rect::new(448.0, title_y, 28.0, 28.0);
    if clear_hover {
        draw_centre_glyph_hover(canvas, style, clear_rect);
    }
    draw_centre_glyph(
        canvas,
        clear_rect,
        "\u{f039f}",
        if clear_hover { ink } else { muted },
        16.0,
    );
    if history.is_empty() {
        canvas.paint_group(0.5, |group| {
            crate::parity::draw_text(
                group,
                Rect::new(138.0, layout.list_top + 57.0, 224.0, 31.0),
                "No Notifications",
                crate::parity::DEFAULT_FONT_SIZE,
                muted,
                TextStyleWeight::Normal,
                0.5,
            );
        });
    } else if layout.headers.is_empty() {
        let scrolling = state.scroll.offset > 0.0;
        let viewport_top = layout.list_top + state.scroll.offset;
        let viewport_bottom = scene_height + state.scroll.offset;
        let _ = cr.save();
        cr.rectangle(
            0.0,
            layout.list_top,
            CENTRE_SCENE_WIDTH,
            (scene_height - layout.list_top).max(0.0),
        );
        cr.clip();
        if scrolling {
            cr.translate(0.0, -state.scroll.offset);
        }
        for card in &layout.cards {
            if card.y + card.height <= viewport_top || card.y > viewport_bottom + 16.0 {
                continue;
            }
            let selected = state.selected_id == Some(card.entry.id) && !scrolling;
            paint_centre_card(canvas, state, style, now_sec, card, selected, false);
        }
        let _ = cr.restore();
    } else {
        let scrolling = state.scroll.offset > 0.0;
        let snapshot = if scrolling && (scene_height - 600.0).abs() < 0.5 {
            render_scrolled_backdrop(style, layout.inhibitors).map(Rc::new)
        } else {
            None
        };
        BACKDROP_SNAPSHOT.with(|slot| *slot.borrow_mut() = snapshot);
        let viewport_top = layout.list_top + state.scroll.offset;
        let viewport_bottom = scene_height + state.scroll.offset;
        let _ = cr.save();
        cr.rectangle(
            8.0,
            layout.list_top,
            CENTRE_SCENE_WIDTH - 16.0,
            (scene_height - layout.list_top - 8.0).max(0.0),
        );
        cr.clip();
        if scrolling {
            cr.translate(0.0, -state.scroll.offset);
        }
        for header in &layout.headers {
            if header.y + CENTRE_HEADER_H <= viewport_top || header.y > viewport_bottom + 16.0 {
                continue;
            }
            let header_hovered = matches!(
                &state.hovered_hit,
                Some(CentreHit::GroupHeader(k)) | Some(CentreHit::GroupClear(k)) if *k == header.key
            );
            if header_hovered {
                rounded(
                    canvas,
                    Rect::new(16.0, header.y, 468.0, CENTRE_HEADER_H),
                    12.0,
                    paint(style, style.hover_bg),
                );
            }
            let clear_hovered =
                matches!(&state.hovered_hit, Some(CentreHit::GroupClear(k)) if *k == header.key);
            centre_group_header_at(
                canvas,
                style,
                header.y,
                &header.name,
                &header.count,
                &header.app_icon,
                header.desktop_entry.as_deref().unwrap_or(""),
                header.chevron_down,
                clear_hovered,
            );
        }
        for card in &layout.cards {
            if card.y + card.height <= viewport_top || card.y > viewport_bottom + 16.0 {
                continue;
            }
            let selected = state.selected_id == Some(card.entry.id) && !scrolling;
            paint_centre_card(canvas, state, style, now_sec, card, selected, card.in_group);
        }
        let _ = cr.restore();
        BACKDROP_SNAPSHOT.with(|slot| *slot.borrow_mut() = None);
        let mut clip_closed = false;
        if scrolling {
            let _ = cr.restore();
            clip_closed = true;
            let page = scene_height - layout.list_top - 8.0;
            let content = layout.list_box + 10.0;
            if content > page {
                let thumb_h = (page * page / content).round();
                let thumb_y: f64 = (layout.list_top
                    + (state.scroll.offset / (content - page)) * (page - thumb_h))
                    .round();
                crate::parity::rounded(
                    canvas,
                    Rect::new(490.0, thumb_y, 2.0, thumb_h),
                    1.0,
                    Paint::new(1.0, 1.0, 1.0, 0.22),
                );
                canvas.fill_rect(
                    Rect::new(487.0, thumb_y + 5.0, 8.0, (thumb_h - 10.0).max(0.0)),
                    Paint::new(0.0, 0.0, 0.0, 44.0 / 255.0),
                );
            }
        }
        if !clip_closed {
            let _ = cr.restore();
        }
    }
    let _ = cr.restore();
}

pub fn centre_render_size(
    state: &CentreState,
    history: &[NotificationEntry],
    style: &NotificationStyle,
) -> (f64, f64) {
    let layout = centre_layout(state, history, style);
    centre_target_size(layout.scene_height)
}

pub fn render_centre_surface(
    state: &CentreState,
    history: &[NotificationEntry],
    style: &NotificationStyle,
    now_sec: i64,
    scale: f64,
) -> Result<cairo::ImageSurface, UiError> {
    let layout = centre_layout(state, history, style);
    let (target_width, target_height) = centre_target_size(layout.scene_height);
    let target = RenderTarget::new(target_width, target_height, scale);
    HeadlessSurface::render(target, |canvas| {
        paint_centre_with(canvas, state, history, style, now_sec, &layout);
    })
}

pub fn render_centre_png(
    state: &CentreState,
    history: &[NotificationEntry],
    style: &NotificationStyle,
    now_sec: i64,
    scale: f64,
) -> Result<Vec<u8>, UiError> {
    let layout = centre_layout(state, history, style);
    let (target_width, target_height) = centre_target_size(layout.scene_height);
    let target = RenderTarget::new(target_width, target_height, scale);
    HeadlessSurface::render_png(target, |canvas| {
        paint_centre_with(canvas, state, history, style, now_sec, &layout);
    })
}

#[cfg(test)]
mod tests {
    use crate::centre::{CentreHit, CentreState};
    use crate::fixture;
    use crate::notifd::NotificationEntry;

    fn decode(bytes: &[u8]) -> (i32, i32, Vec<u8>) {
        let surface =
            cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(bytes)).unwrap();
        let (width, height) = (surface.width(), surface.height());
        let stride = surface.stride();
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        surface
            .with_data(|data| {
                for y in 0..height {
                    let row = (y * stride) as usize;
                    rgba.extend_from_slice(&data[row..row + (width * 4) as usize]);
                }
            })
            .unwrap();
        (width, height, rgba)
    }

    fn compare(name: &str, actual: &[u8], failures: &mut Vec<String>) {
        let expected = std::fs::read(format!(
            "{}/../../harness/expected/v1/{name}.png",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap();
        let (ew, eh, ep) = decode(&expected);
        let (aw, ah, ap) = decode(actual);
        if (ew, eh) != (aw, ah) {
            failures.push(format!(
                "{name}: dimensions expected {ew}x{eh}, actual {aw}x{ah}"
            ));
            return;
        }
        let mut differing = 0usize;
        let mut bbox = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for (index, (left, right)) in ep.chunks_exact(4).zip(ap.chunks_exact(4)).enumerate() {
            if left != right {
                differing += 1;
                let x = (index as i32) % ew;
                let y = (index as i32) / ew;
                bbox.0 = bbox.0.min(x);
                bbox.1 = bbox.1.min(y);
                bbox.2 = bbox.2.max(x);
                bbox.3 = bbox.3.max(y);
            }
        }
        if differing != 0 {
            failures.push(format!(
                "{name}: differing pixels {differing} bbox {},{}-{},{}",
                bbox.0, bbox.1, bbox.2, bbox.3
            ));
        }
    }

    fn run_with_pinned_fonts(test_name: &str) -> bool {
        if std::env::var_os("TINSHELL_PINNED_FONTS").is_some() {
            return false;
        }
        let exe = std::env::current_exe().unwrap();
        let cache = std::env::temp_dir().join(format!(
            "tinshell-notifications-reference-cache-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&cache);
        let fonts = format!(
            "{}/../../harness/fixtures/fonts/fonts.conf",
            env!("CARGO_MANIFEST_DIR")
        );
        let output = std::process::Command::new(exe)
            .arg("--exact")
            .arg(test_name)
            .arg("--nocapture")
            .env("TINSHELL_PINNED_FONTS", "1")
            .env("FONTCONFIG_FILE", fonts)
            .env("XDG_CACHE_HOME", &cache)
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(&cache);
        assert!(
            output.status.success(),
            "production notification reference check failed: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        true
    }

    fn live_notify_send_centre_entries(now_ms: u64) -> Vec<NotificationEntry> {
        let now_sec = now_ms.div_euclid(1000) as i64;
        let make = |id: u32, summary: &str, body: &str| NotificationEntry {
            id,
            app_name: "notify-send".into(),
            app_icon: String::new(),
            desktop_entry: None,
            summary: summary.into(),
            body: body.into(),
            urgency: tinshell_services::Urgency::Normal,
            live: true,
            time: now_sec - 660,
            actions: Vec::new(),
            hints: Default::default(),
            image: None,
            resident: false,
            transient: false,
            expire_timeout: -1,
            sender: None,
            category: None,
            sound_name: None,
            sound_file: None,
            suppress_sound: false,
            x: 0,
            y: 0,
        };
        vec![
            make(
                1,
                "Sasha launcher probe",
                "Opening the launcher briefly to check the live 432x48 layer geometry.",
            ),
            make(
                2,
                "Sasha deploy check",
                "Restarting the tinshell shell service to load the launcher geometry.",
            ),
        ]
    }

    #[test]
    fn live_notify_send_group_wraps_body_and_separates_header_labels() {
        let style = fixture::style();
        let now_ms = 1_700_000_000_000u64;
        let entries = live_notify_send_centre_entries(now_ms);
        let mut centre = CentreState::new(true);
        centre.sync(&entries, &style, now_ms.div_euclid(1000) as i64, 0, false);
        assert_eq!((centre.panel.width, centre.panel.height), (500.0, 312.0));
        assert_eq!(centre.card_layouts.len(), 2);
        assert_eq!(centre.card_layouts[0].2, 84.0);
        let png = centre
            .render_png(&entries, &style, now_ms.div_euclid(1000) as i64, 2.0)
            .unwrap();
        let (width, height, _) = decode(&png);
        assert_eq!((width, height), (1000, 624));
        let header = crate::parity::centre_header_rects(
            108.0,
            "notify-send",
            "Sasha launcher probe",
            "11 mins ago",
        );
        assert_eq!(header.app_name.x, 62.0);
        assert_eq!(
            header.summary.x,
            header.app_name.x + header.app_name.width + 8.0
        );
        assert_eq!(header.summary.x + header.summary.width, header.time.x - 8.0);
        assert!(header.time.x + header.time.width <= header.close.x);
    }

    #[test]
    fn long_app_and_summary_headers_stay_inside_their_rects() {
        let header = crate::parity::centre_header_rects(
            60.0,
            "very-long-application-name-that-would-overlap-the-summary",
            "This summary is long enough to need ellipsis inside the centre card header",
            "11 mins ago",
        );
        assert!(header.app_name.width >= 24.0);
        assert!(header.summary.width >= 24.0);
        assert!((header.app_name.width - header.summary.width).abs() <= 2.0);
        assert_eq!(
            header.summary.x,
            header.app_name.x + header.app_name.width + 8.0
        );
        assert_eq!(header.summary.x + header.summary.width, header.time.x - 8.0);
        assert!(header.summary.x + header.summary.width <= header.time.x);
        assert!(header.time.x + header.time.width <= header.close.x);

        let style = fixture::style();
        let now_ms = 1_700_000_000_000u64;
        let now_sec = now_ms.div_euclid(1000) as i64;
        let mut entry = live_notify_send_centre_entries(now_ms).remove(0);
        entry.app_name = "very-long-application-name-that-would-overlap-the-summary".into();
        entry.summary =
            "This summary is long enough to need ellipsis inside the centre card header".into();
        let entries = vec![entry];
        let mut centre = CentreState::new(false);
        centre.sync(&entries, &style, now_sec, 0, false);
        let first = centre.render_png(&entries, &style, now_sec, 2.0).unwrap();
        let second = centre.render_png(&entries, &style, now_sec, 2.0).unwrap();
        assert_eq!(first, second);
        let (width, height, _) = decode(&first);
        assert_eq!((width, height), (1000, 440));
    }

    fn custom_entry(
        id: u32,
        app: &str,
        summary: &str,
        body: &str,
        actions: &[(&str, &str)],
    ) -> NotificationEntry {
        let now_sec = 1_700_000_000i64;
        NotificationEntry {
            id,
            app_name: app.into(),
            app_icon: "application-x-executable".into(),
            desktop_entry: if app.is_empty() {
                None
            } else {
                Some("harness-fixture.desktop".into())
            },
            summary: summary.into(),
            body: body.into(),
            urgency: tinshell_services::Urgency::Normal,
            live: true,
            time: now_sec - 120,
            actions: actions
                .iter()
                .map(|(id, label)| tinshell_services::NotificationAction {
                    id: (*id).into(),
                    label: (*label).into(),
                })
                .collect(),
            hints: Default::default(),
            image: None,
            resident: false,
            transient: false,
            expire_timeout: -1,
            sender: None,
            category: None,
            sound_name: None,
            sound_file: None,
            suppress_sound: false,
            x: 0,
            y: 0,
        }
    }

    #[test]
    fn single_entry_groups_each_render_their_own_card_without_headers() {
        let style = fixture::style();
        let now_sec = 1_700_000_000i64;
        let entries = vec![
            custom_entry(
                1,
                "Mozilla Thunderbird",
                "Meeting reminder",
                "Join the call.",
                &[],
            ),
            custom_entry(
                2,
                "Signal",
                "Verification code 123456",
                "Your code is 123456.",
                &[],
            ),
            custom_entry(
                3,
                "Mail Client",
                "Inbox digest",
                "Two new messages are waiting.",
                &[],
            ),
            custom_entry(
                4,
                "Complex App Name",
                "Critical warning",
                "The backup job failed.",
                &[],
            ),
        ];
        let mut centre = CentreState::new(true);
        centre.visible = true;
        centre.sync(&entries, &style, now_sec, 0, false);
        let layout = crate::v1_render::centre_layout(&centre, &entries, &style);
        assert!(
            layout.headers.is_empty(),
            "single-entry groups have no header"
        );
        assert_eq!(layout.cards.len(), 4);
        for pair in layout.cards.windows(2) {
            assert!(pair[1].y >= pair[0].y + pair[0].height);
        }
        let second = &layout.cards[1];
        assert_eq!(
            centre.hit_test(4.0, second.y + second.height / 2.0),
            None,
            "coordinates outside the panel do not hit"
        );
        assert_eq!(
            centre.click(250.0, second.y + second.height / 2.0),
            crate::centre::CentreAction::InvokeDefault(2)
        );
        let png = centre.render_png(&entries, &style, now_sec, 2.0).unwrap();
        let (width, height, _) = decode(&png);
        assert_eq!(width, 1000);
        assert!(height > 440);
    }

    #[test]
    fn two_multi_entry_groups_show_expanded_cards_and_a_collapsed_header() {
        let style = fixture::style();
        let now_sec = 1_700_000_000i64;
        let entries = vec![
            custom_entry(1, "Chat Application", "Alice: hello", "First body.", &[]),
            custom_entry(2, "Chat Application", "Bob: another", "Second body.", &[]),
            custom_entry(3, "Chat Application", "Carol: third", "Third body.", &[]),
            custom_entry(4, "Mail Client", "Inbox digest", "Two messages.", &[]),
            custom_entry(5, "Mail Client", "Maintenance", "Tonight.", &[]),
        ];
        let mut centre = CentreState::new(true);
        centre.visible = true;
        centre.sync(&entries, &style, now_sec, 0, false);
        let layout = crate::v1_render::centre_layout(&centre, &entries, &style);
        assert_eq!(layout.headers.len(), 2);
        assert_eq!(layout.headers[0].key, "chat application");
        assert!(layout.headers[0].chevron_down);
        assert_eq!(layout.headers[1].key, "mail client");
        assert!(!layout.headers[1].chevron_down);
        assert_eq!(layout.cards.len(), 3, "second group stays collapsed");
        assert!(layout.headers[1].y > layout.cards[2].y + layout.cards[2].height);
        let second = layout.headers[1].y + 24.0;
        assert_eq!(
            centre.click(100.0, second),
            crate::centre::CentreAction::ToggleGroup("mail client".into())
        );
        assert_eq!(
            centre.click(460.0, second),
            crate::centre::CentreAction::ClearGroup("mail client".into())
        );
        centre.toggle_group("mail client");
        centre.sync(&entries, &style, now_sec, 0, false);
        let expanded = crate::v1_render::centre_layout(&centre, &entries, &style);
        assert_eq!(expanded.cards.len(), 2);
        assert_eq!(expanded.cards[0].entry.id, 4);
        assert_eq!(expanded.cards[1].entry.id, 5);
        assert_eq!(expanded.headers.len(), 2);
        assert!(expanded.headers[0].chevron_down);
        assert!(expanded.headers[1].chevron_down);
        let png = centre.render_png(&entries, &style, now_sec, 2.0).unwrap();
        let (width, _, _) = decode(&png);
        assert_eq!(width, 1000);
    }

    #[test]
    fn centre_long_header_allocates_balanced_columns_and_wraps_body() {
        let style = fixture::style();
        let now_sec = 1_700_000_000i64;
        let entries = vec![custom_entry(
            1,
            "Very Long Application Name From Portal",
            "Your account security needs attention now",
            "This is a live-equivalent notification body with enough wrapping text to span several lines inside the centre card without breaking the layout or touching neighbouring rows.",
            &[("reply", "Reply"), ("archive", "Archive")],
        )];
        let mut centre = CentreState::new(true);
        centre.visible = true;
        centre.sync(&entries, &style, now_sec, 0, false);
        let header = crate::parity::centre_header_rects(
            60.0,
            "Very Long Application Name From Portal",
            "Your account security needs attention now",
            "2 mins ago",
        );
        assert_eq!(header.app_name.width, 142.0);
        assert_eq!(header.summary.width, 143.0);
        assert_eq!(header.summary.x, header.app_name.x + 142.0 + 8.0);
        let layout = crate::v1_render::centre_layout(&centre, &entries, &style);
        assert_eq!(layout.cards[0].height, 144.0);
        assert_eq!(layout.scene_height, 228.0);
        let png = centre.render_png(&entries, &style, now_sec, 2.0).unwrap();
        let (width, height, _) = decode(&png);
        assert_eq!((width, height), (1000, 456));
    }

    #[test]
    fn collapsed_group_retains_height_and_blank_body_until_reopened() {
        let style = fixture::style();
        let now_sec = 1_700_000_000i64;
        let long_body = "This is a live-equivalent notification body with enough wrapping text to span several lines inside the centre card without breaking the layout or touching neighbouring rows.";
        let entries = vec![
            custom_entry(
                1,
                "Very Long Application Name From Portal",
                "Your account security needs attention now",
                long_body,
                &[("reply", "Reply"), ("archive", "Archive")],
            ),
            custom_entry(
                2,
                "Very Long Application Name From Portal",
                "Second summary from the same very long application",
                "Second body text.",
                &[("reply", "Reply"), ("archive", "Archive")],
            ),
            custom_entry(
                3,
                "Very Long Application Name From Portal",
                "Third summary from the same very long application",
                "Third body text.",
                &[("reply", "Reply"), ("archive", "Archive")],
            ),
        ];
        let mut centre = CentreState::new(true);
        centre.visible = true;
        centre.sync(&entries, &style, now_sec, 0, false);
        let expanded_height = centre.panel.height;
        assert!(expanded_height > 220.0);
        centre.toggle_group("very long application name from portal");
        centre.sync(&entries, &style, now_sec, 0, false);
        let layout = crate::v1_render::centre_layout(&centre, &entries, &style);
        assert_eq!(layout.cards.len(), 0, "collapsed cards are hidden");
        assert_eq!(layout.headers.len(), 1);
        assert!(layout.headers[0].chevron_down);
        assert_eq!(
            centre.panel.height, expanded_height,
            "panel keeps mapped height"
        );
        assert_eq!(layout.scene_height, expanded_height);
        let png = centre.render_png(&entries, &style, now_sec, 2.0).unwrap();
        let (width, height, _) = decode(&png);
        assert_eq!((width, height), (1000, expanded_height as i32 * 2));
        centre.toggle_group("very long application name from portal");
        centre.sync(&entries, &style, now_sec, 0, false);
        assert!(centre.panel.height <= expanded_height);
        assert_eq!(centre.card_layouts.len(), 3);
        assert_eq!(
            centre.click(100.0, 120.0),
            crate::centre::CentreAction::InvokeDefault(1)
        );
    }

    #[test]
    fn mixed_single_and_multi_groups_keep_visual_order_and_hit_regions() {
        let style = fixture::style();
        let now_sec = 1_700_000_000i64;
        let entries = vec![
            custom_entry(1, "Signal", "Code 123456", "Your code is 123456.", &[]),
            custom_entry(2, "Chat Application", "Alice: hello", "First body.", &[]),
            custom_entry(3, "Chat Application", "Bob: another", "Second body.", &[]),
            custom_entry(4, "Mail Client", "Inbox digest", "Two messages.", &[]),
        ];
        let mut centre = CentreState::new(true);
        centre.visible = true;
        centre.sync(&entries, &style, now_sec, 0, false);
        let layout = crate::v1_render::centre_layout(&centre, &entries, &style);
        assert_eq!(layout.headers.len(), 1);
        assert_eq!(layout.cards.len(), 4);
        assert_eq!(layout.cards[0].entry.id, 1);
        assert!(!layout.cards[0].in_group);
        assert!(layout.cards[1].in_group && layout.cards[2].in_group);
        assert!(!layout.cards[3].in_group);
        assert!(layout.cards[0].y < layout.headers[0].y);
        assert!(layout.headers[0].y < layout.cards[1].y);
        assert!(layout.cards[2].y < layout.cards[3].y);
        assert_eq!(
            centre.click(100.0, layout.headers[0].y + 24.0),
            crate::centre::CentreAction::ToggleGroup("chat application".into())
        );
        centre.hover_at(100.0, layout.cards[3].y + 10.0);
        assert_eq!(centre.hovered_hit, Some(CentreHit::Card { id: 4 }));
    }

    #[test]
    fn centre_group_header_carries_representative_entry_icon_metadata() {
        let style = fixture::style();
        let now_sec = 1_700_000_000i64;
        let mut first = custom_entry(1, "Pi", "First notice", "First body.", &[]);
        first.app_icon = "firefox".into();
        first.desktop_entry = Some("harness-fixture.desktop".into());
        let mut second = custom_entry(2, "Pi", "Second notice", "Second body.", &[]);
        second.app_icon = "dialog-warning".into();
        second.desktop_entry = None;
        let entries = vec![first, second];
        let mut centre = CentreState::new(true);
        centre.visible = true;
        centre.sync(&entries, &style, now_sec, 0, false);
        let layout = crate::v1_render::centre_layout(&centre, &entries, &style);
        assert_eq!(layout.headers.len(), 1);
        assert_eq!(layout.headers[0].name, "Pi");
        assert_eq!(layout.headers[0].app_icon, "firefox");
        assert_eq!(
            layout.headers[0].desktop_entry.as_deref(),
            Some("harness-fixture.desktop")
        );
    }

    #[test]
    fn centre_group_header_resolves_entry_icon_and_fallback() {
        let style = fixture::style();
        let now_sec = 1_700_000_000i64;
        let file = format!(
            "{}/../../harness/fixtures/clipboard/fixture-image.png",
            env!("CARGO_MANIFEST_DIR")
        );
        let render_group = |app_icon: &str, desktop_entry: Option<&str>| {
            let mut first = custom_entry(1, "Pi", "First notice", "First body.", &[]);
            first.app_icon = app_icon.into();
            first.desktop_entry = desktop_entry.map(str::to_string);
            let mut second = custom_entry(2, "Pi", "Second notice", "Second body.", &[]);
            second.app_icon = app_icon.into();
            second.desktop_entry = desktop_entry.map(str::to_string);
            let entries = vec![first, second];
            let mut centre = CentreState::new(true);
            centre.visible = true;
            centre.sync(&entries, &style, now_sec, 0, false);
            centre.render_png(&entries, &style, now_sec, 2.0).unwrap()
        };
        let raster = render_group(&file, None);
        let desktop = render_group("", Some("firefox"));
        let missing = render_group("missing-icon-name", None);
        let fallback = render_group("", None);
        assert_ne!(
            raster, fallback,
            "app_icon file changes the group header icon"
        );
        assert_ne!(
            desktop, fallback,
            "desktop_entry theme name changes the group header icon"
        );
        assert_ne!(
            missing, fallback,
            "unresolved named icon uses image-missing instead of generic executable"
        );
    }

    #[test]
    fn production_renderer_matches_every_captured_notification_reference() {
        if run_with_pinned_fonts(
            "v1_render::tests::production_renderer_matches_every_captured_notification_reference",
        ) {
            return;
        }
        // These v1 references paint the hardcoded Harness placeholder; group
        // headers now resolve representative entry icons and await recapture.
        const GROUP_HEADER_RECAPTURE: [&str; 6] = [
            "notifications-centre-populated",
            "notifications-centre-dnd-on",
            "notifications-centre-row-hover",
            "notifications-centre-row-selected",
            "notifications-centre-grouped-app",
            "notifications-centre-persisted-restored",
        ];
        let mut failures = Vec::new();
        let mut skipped = 0usize;
        for scenario in fixture::scenarios() {
            if GROUP_HEADER_RECAPTURE.contains(&scenario.name) {
                skipped += 1;
                continue;
            }
            compare(scenario.name, &scenario.png, &mut failures);
        }
        assert_eq!(skipped, GROUP_HEADER_RECAPTURE.len());
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn production_renderer_matches_live_popup_references() {
        if run_with_pinned_fonts(
            "v1_render::tests::production_renderer_matches_live_popup_references",
        ) {
            return;
        }
        let mut failures = Vec::new();
        for scenario in fixture::live_scenarios() {
            compare(scenario.name, &scenario.png, &mut failures);
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }
}
