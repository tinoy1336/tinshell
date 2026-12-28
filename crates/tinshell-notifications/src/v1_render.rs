//! Production notification popup and centre rendering.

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
    BACKDROP_SNAPSHOT, BodyClip, CardSpec, CentreActionButton, CentreCardSpec, GroupHeaderSpec,
    centre_card_with_actions, centre_group_header_at, draw_card_layer_with, draw_centre_glyph,
    draw_centre_glyph_hover, paint, render_scrolled_backdrop, rounded,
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

struct CardPaintSpec<'a, 'b> {
    canvas: &'a Canvas<'b>,
    layout: &'a CardLayout,
    entry: &'a NotificationEntry,
    style: &'a NotificationStyle,
    now_sec: i64,
    hovered_action: Option<usize>,
    opacity: f64,
    translate_y: f64,
    clip: Option<Rect>,
    close_hovered: bool,
}

fn paint_card_layout(spec: CardPaintSpec<'_, '_>) {
    let CardPaintSpec {
        canvas,
        layout,
        entry,
        style,
        now_sec,
        hovered_action,
        opacity,
        translate_y,
        clip,
        close_hovered,
    } = spec;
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
    paint_card_layout(CardPaintSpec {
        canvas,
        layout: &layout,
        entry: &exiting.entry,
        style,
        now_sec,
        hovered_action: None,
        opacity: exiting.visual.opacity,
        translate_y: exiting.visual.translate_y,
        clip: Some(clip),
        close_hovered: false,
    });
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
        paint_card_layout(CardPaintSpec {
            canvas,
            layout: &layout,
            entry: &card.entry,
            style,
            now_sec,
            hovered_action: card.visual.hovered_action,
            opacity: card.visual.opacity * card.visual.swipe_fade,
            translate_y: 0.0,
            clip: None,
            close_hovered: card.visual.close_hovered,
        });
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
    let mut out = Vec::with_capacity(buttons.len());
    let columns = columns.max(1);
    let mut line = 0usize;
    let mut placed = 0usize;
    let mut x = CENTRE_ACTION_LEFT;
    for button in buttons {
        if placed >= columns {
            line += 1;
            placed = 0;
            x = CENTRE_ACTION_LEFT;
        }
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
        x += width + CENTRE_ACTION_GAP;
        placed += 1;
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
    centre_card_with_actions(CentreCardSpec {
        canvas,
        style,
        y: card.y,
        height: card.height,
        critical: card.entry.is_critical(),
        icon: card.entry.app_icon.as_str(),
        desktop_entry: card.entry.desktop_entry.as_deref().unwrap_or(""),
        summary: card.entry.summary.as_str(),
        body: card.entry.body.as_str(),
        app_name: card.entry.app_label(),
        time_label: &relative_time(now_sec, card.entry.time),
        image: card.image.as_deref().map(Path::new),
        body_clip: card.body_clip,
        actions: &buttons,
        hovered_action,
        close_hovered,
        seam: selected || row_hovered,
    });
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
    paint_centre_chrome(canvas, state, style, layout, ink, muted);
    if history.is_empty() {
        paint_centre_empty(canvas, layout, muted);
    } else if layout.headers.is_empty() {
        paint_centre_plain_list(cr, canvas, state, style, now_sec, layout, scene_height);
    } else {
        paint_centre_grouped_list(cr, canvas, state, style, now_sec, layout, scene_height);
    }
    let _ = cr.restore();
}

fn paint_centre_empty(canvas: &Canvas, layout: &CentreLayout, muted: Paint) {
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
}

fn paint_centre_chrome(
    canvas: &Canvas,
    state: &CentreState,
    style: &NotificationStyle,
    layout: &CentreLayout,
    ink: Paint,
    muted: Paint,
) {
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
}

fn paint_centre_plain_list(
    cr: &cairo::Context,
    canvas: &Canvas,
    state: &CentreState,
    style: &NotificationStyle,
    now_sec: i64,
    layout: &CentreLayout,
    scene_height: f64,
) {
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
}

fn paint_centre_grouped_list(
    cr: &cairo::Context,
    canvas: &Canvas,
    state: &CentreState,
    style: &NotificationStyle,
    now_sec: i64,
    layout: &CentreLayout,
    scene_height: f64,
) {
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
        centre_group_header_at(GroupHeaderSpec {
            canvas,
            style,
            y: header.y,
            name: &header.name,
            count: &header.count,
            app_icon: &header.app_icon,
            desktop_entry: header.desktop_entry.as_deref().unwrap_or(""),
            chevron_down: header.chevron_down,
            clear_hovered,
        });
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
        paint_centre_scrollbar(canvas, state, layout, scene_height);
    }
    if !clip_closed {
        let _ = cr.restore();
    }
}

fn paint_centre_scrollbar(
    canvas: &Canvas,
    state: &CentreState,
    layout: &CentreLayout,
    scene_height: f64,
) {
    let page = scene_height - layout.list_top - 8.0;
    let content = layout.list_box + 10.0;
    if content <= page {
        return;
    }
    let thumb_h = (page * page / content).round();
    let thumb_y: f64 =
        (layout.list_top + (state.scroll.offset / (content - page)) * (page - thumb_h)).round();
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
#[path = "v1_render_tests.rs"]
mod tests;
