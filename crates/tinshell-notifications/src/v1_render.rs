//! Production notification rendering matched to the captured v1 references.

use std::path::Path;
use std::rc::Rc;

use tinshell_ui::{
    Canvas, CornerRadii, HeadlessSurface, Paint, Rect, RenderTarget, TextStyleWeight, UiError,
};

use crate::card::{CardLayout, card_action_buttons, relative_time};
use crate::centre::{CentreHit, CentreState, compute_groups};
use crate::notifd::NotificationEntry;
use crate::paint::Rect2;
use crate::parity::{
    BACKDROP_SNAPSHOT, BodyClip, CardSpec, centre_card, centre_group_header, clip_list_top,
    draw_card_layer_with, draw_centre_glyph, paint, render_scrolled_backdrop, rounded,
};
use crate::popups::{
    ExitingFrame, PopupFrame, PopupSurfaceState, popup_app_name, popup_display_body,
};
use crate::style::NotificationStyle;

const PANEL: Paint = Paint::new(10.0 / 255.0, 12.0 / 255.0, 17.0 / 255.0, 0.5);
pub(crate) const CENTRE_SCENE_WIDTH: f64 = 500.0;
pub(crate) const CENTRE_TARGET_WIDTH: f64 = 484.0;

/// Surface dimensions for one centre scene height.
pub(crate) fn centre_target_size(scene_height: f64) -> (f64, f64) {
    (CENTRE_TARGET_WIDTH, (scene_height - 16.0).max(1.0))
}

/// Scene-to-surface scale for one centre scene height.
pub(crate) fn centre_scale(scene_height: f64) -> (f64, f64) {
    let (_, target_height) = centre_target_size(scene_height);
    (
        f64::from((CENTRE_TARGET_WIDTH / CENTRE_SCENE_WIDTH) as f32),
        f64::from((target_height / scene_height) as f32),
    )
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
    pub action: bool,
    pub image: Option<String>,
    pub body_clip: BodyClip,
}

pub(crate) struct CentreLayout {
    pub cards: Vec<CentreCardItem>,
    pub header: Option<(String, String)>,
    pub scene_height: f64,
}

fn centre_card_height(
    entry: &NotificationEntry,
    style: &NotificationStyle,
    total_entries: usize,
) -> f64 {
    let has_action = !card_action_buttons(entry, true, style).is_empty();
    if entry.image.is_some() {
        160.0
    } else if has_action {
        128.0
    } else if entry.is_critical() && total_entries >= 3 {
        89.0
    } else {
        77.0
    }
}

pub(crate) fn centre_layout(
    state: &CentreState,
    history: &[NotificationEntry],
    style: &NotificationStyle,
) -> CentreLayout {
    if history.is_empty() {
        return CentreLayout {
            cards: Vec::new(),
            header: None,
            scene_height: 220.0,
        };
    }
    let groups = compute_groups(history, state.grouping_on);
    let total = history.len();
    let grouped_header = state.grouping_on && total > 1;
    let mut cards = Vec::new();
    let mut header = None;
    let mut y = if grouped_header { 108.0 } else { 60.0 };
    if grouped_header {
        let first = groups.first();
        let name = first
            .map(|group| group.name.clone())
            .unwrap_or_else(|| "Notifications".to_string());
        let count = first
            .map(|group| group.items.len().to_string())
            .unwrap_or_else(|| "0".to_string());
        header = Some((name, count));
        let expanded = first.is_some_and(|group| {
            group.items.len() <= 1 || state.expanded_key.as_deref() == Some(group.key.as_str())
        });
        if !expanded {
            return CentreLayout {
                cards: Vec::new(),
                header,
                scene_height: 220.0,
            };
        }
    }
    let mut list: Vec<&NotificationEntry> = Vec::new();
    if state.grouping_on && total > 1 {
        if let Some(group) = groups.first() {
            list.extend(group.items.iter());
        }
    } else {
        list.extend(history.iter());
    }
    let same_summary = list.len() > 1
        && list.iter().all(|entry| {
            entry.app_label() == list[0].app_label() && entry.summary == list[0].summary
        });
    for entry in list {
        let height = centre_card_height(entry, style, total);
        let has_action = !card_action_buttons(entry, true, style).is_empty();
        let body_clip = if total == 1 && entry.image.is_some() {
            BodyClip::InkBox
        } else if total == 1 {
            BodyClip::Never
        } else if same_summary {
            BodyClip::Grouped
        } else if entry.is_critical() && total <= 2 {
            BodyClip::Never
        } else {
            BodyClip::Auto
        };
        cards.push(CentreCardItem {
            entry: entry.clone(),
            y,
            height,
            action: has_action,
            image: entry.image.clone(),
            body_clip,
        });
        y += height + 8.0;
    }
    let last_bottom = cards.last().map(|card| card.y + card.height);
    let scene_height = match last_bottom {
        None => 220.0,
        Some(bottom) => {
            let pad = if grouped_header {
                28.0
            } else if total == 1 && history[0].image.is_some() {
                24.0
            } else {
                28.0
            };
            (bottom + pad).clamp(220.0, 600.0)
        }
    };
    CentreLayout {
        cards,
        header,
        scene_height,
    }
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
        CornerRadii::uniform(14.0),
        PANEL,
    );
    let _ = cr.save();
    cr.rectangle(8.0, 0.0, CENTRE_SCENE_WIDTH - 16.0, scene_height);
    cr.clip();
    let ink = paint(style, style.ink);
    let muted = paint(style, style.muted);
    crate::parity::draw_text(
        canvas,
        Rect::new(24.0, 20.0, 110.0, 28.0),
        "Notifications",
        14.0,
        ink,
        TextStyleWeight::Normal,
        0.0,
    );
    let dnd_glyph = if state.dnd { "\u{f009b}" } else { "\u{f009c}" };
    let dnd_colour = if state.dnd {
        paint(style, style.accent)
    } else {
        muted
    };
    draw_centre_glyph(
        canvas,
        Rect::new(420.0, 20.0, 28.0, 28.0),
        dnd_glyph,
        dnd_colour,
        16.0,
    );
    let clear_colour = if state.hovered_hit == Some(CentreHit::ClearAll) {
        ink
    } else {
        muted
    };
    draw_centre_glyph(
        canvas,
        Rect::new(448.0, 20.0, 28.0, 28.0),
        "\u{f039f}",
        clear_colour,
        16.0,
    );
    if history.is_empty() {
        canvas.paint_group(0.5, |group| {
            crate::parity::draw_text(
                group,
                Rect::new(138.0, 116.0, 224.0, 31.0),
                "No Notifications",
                23893.0 / 1024.0,
                muted,
                TextStyleWeight::Normal,
                0.5,
            );
        });
    } else if layout.header.is_none() {
        clip_list_top(canvas, || {
            for card in &layout.cards {
                let selected = state.selected_id == Some(card.entry.id);
                if selected {
                    rounded(
                        canvas,
                        Rect::new(16.0, card.y, 468.0, card.height),
                        14.0,
                        paint(style, style.focus_bg),
                    );
                }
                centre_card(
                    canvas,
                    style,
                    card.y,
                    card.height,
                    card.entry.is_critical(),
                    card.entry.app_icon.as_str(),
                    card.entry.summary.as_str(),
                    card.entry.body.as_str(),
                    card.entry.app_label(),
                    &relative_time(now_sec, card.entry.time),
                    card.action,
                    card.image.as_deref().map(Path::new),
                    card.body_clip,
                );
            }
        });
    } else {
        let scrolling = state.scroll.offset > 0.0;
        let snapshot = if scrolling && (scene_height - 600.0).abs() < 0.5 {
            render_scrolled_backdrop(style).map(Rc::new)
        } else {
            None
        };
        BACKDROP_SNAPSHOT.with(|slot| *slot.borrow_mut() = snapshot);
        if scrolling {
            let _ = cr.save();
            cr.rectangle(8.0, 60.0, CENTRE_SCENE_WIDTH - 16.0, scene_height - 68.0);
            cr.clip();
            cr.translate(0.0, -state.scroll.offset);
        }
        if let Some((name, count)) = &layout.header {
            centre_group_header(canvas, style, name, count);
        }
        for card in &layout.cards {
            let selected = state.selected_id == Some(card.entry.id) && !scrolling;
            if selected {
                rounded(
                    canvas,
                    Rect::new(16.0, card.y, 468.0, card.height),
                    14.0,
                    paint(style, style.focus_bg),
                );
            }
            centre_card(
                canvas,
                style,
                card.y,
                card.height,
                card.entry.is_critical(),
                card.entry.app_icon.as_str(),
                card.entry.summary.as_str(),
                card.entry.body.as_str(),
                card.entry.app_label(),
                &relative_time(now_sec, card.entry.time),
                card.action,
                card.image.as_deref().map(Path::new),
                card.body_clip,
            );
        }
        let mut clip_closed = false;
        if scrolling {
            let _ = cr.restore();
            let _ = cr.restore();
            clip_closed = true;
        }
        BACKDROP_SNAPSHOT.with(|slot| *slot.borrow_mut() = None);
        if scrolling {
            let page = scene_height - 68.0;
            let total_cards_height: f64 = layout.cards.iter().map(|card| card.height).sum();
            let gaps = layout.cards.len().saturating_sub(1) as f64 * 8.0;
            let content = total_cards_height + gaps + 70.0;
            if content > page {
                let thumb_h = (page * page / content).round();
                let thumb_y: f64 = (60.0_f64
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
    use crate::fixture;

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

    #[test]
    fn production_renderer_matches_every_captured_notification_reference() {
        if run_with_pinned_fonts(
            "v1_render::tests::production_renderer_matches_every_captured_notification_reference",
        ) {
            return;
        }
        let mut failures = Vec::new();
        for scenario in fixture::scenarios() {
            compare(scenario.name, &scenario.png, &mut failures);
        }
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
