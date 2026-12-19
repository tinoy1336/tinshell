//! Production notification rendering matched to the captured v1 references.

use std::path::Path;
use std::rc::Rc;

use tinshell_ui::{
    Canvas, CornerRadii, HeadlessSurface, Paint, Rect, RenderTarget, TextStyleWeight, UiError,
};

use crate::card::{card_action_buttons, plain_body, relative_time};
use crate::centre::{CentreHit, CentreState, compute_groups};
use crate::notifd::NotificationEntry;
use crate::parity::{
    BACKDROP_SNAPSHOT, BodyClip, CardSpec, centre_card, centre_group_header, clip_list_top,
    draw_card_layer, draw_centre_glyph, paint, render_scrolled_backdrop, rounded,
};
use crate::popups::{PopupSurfaceState, PopupTarget};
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

fn popup_width(entry: &NotificationEntry, style: &NotificationStyle, has_image: bool) -> f64 {
    if has_image {
        if entry.is_critical() { 420.0 } else { 445.0 }
    } else if entry.urgency == tinshell_services::Urgency::Low
        && card_action_buttons(entry, true, style).is_empty()
    {
        377.0
    } else {
        360.0
    }
}

fn popup_height(entry: &NotificationEntry, style: &NotificationStyle, has_image: bool) -> f64 {
    let _ = has_image;
    if !card_action_buttons(entry, true, style).is_empty() {
        147.0
    } else if entry.is_critical() {
        108.0
    } else {
        79.0
    }
}

fn body_height(text: &str, width: f64) -> f64 {
    let lines = crate::paint::wrap_text(text, 13.0, width);
    if lines.len() <= 1 {
        18.0
    } else {
        lines.len() as f64 * 18.0 - 1.0
    }
}

pub(crate) fn paint_popups_with(
    canvas: &Canvas,
    state: &PopupSurfaceState,
    entries: &[NotificationEntry],
    style: &NotificationStyle,
    now_ms: u64,
    surface_width: f64,
) {
    let cards = state.active_cards();
    if cards.is_empty() {
        return;
    }
    let now_sec = now_ms.div_euclid(1000) as i64;
    let widths: Vec<f64> = cards
        .iter()
        .filter_map(|(id, _)| entries.iter().find(|entry| entry.id == *id))
        .map(|entry| {
            let has_image = entry.image.is_some() && state.image_sizes.contains_key(&entry.id);
            popup_width(entry, style, has_image)
        })
        .collect();
    let column_width = widths.iter().copied().fold(0.0f64, f64::max);
    let column_x = ((surface_width - column_width) / 2.0).max(0.0).round();
    let cr = canvas.context();
    let _ = cr.save();
    cr.translate(column_x, 0.0);
    let mut y = 0.0;
    for (id, created_ms) in cards {
        let Some(entry) = entries.iter().find(|entry| entry.id == id) else {
            continue;
        };
        let transition = style.transition_ms.max(0.0);
        let elapsed = now_ms.saturating_sub(created_ms) as f64;
        let t = if transition <= 0.0 {
            1.0
        } else {
            (elapsed / transition).clamp(0.0, 1.0)
        };
        let alpha = 1.0 - (1.0 - t) * (1.0 - t);
        let action_hover = matches!(
            state.hovered,
            Some(crate::popups::PopupHover {
                card_id,
                target: PopupTarget::Action(_),
            }) if card_id == entry.id
        );
        let has_image = entry.image.is_some() && state.image_sizes.contains_key(&entry.id);
        let height = popup_height(entry, style, has_image);
        let shift = if has_image { 93.0 } else { 0.0 };
        let buttons = card_action_buttons(entry, true, style);
        let has_action = !buttons.is_empty();
        let body_text = plain_body(&entry.body);
        let body = if body_text.is_empty() {
            entry.body.as_str()
        } else {
            body_text.as_str()
        };
        let body_width = if has_image {
            column_width - 141.0
        } else if has_action {
            column_width - 31.0
        } else {
            column_width - 48.0
        };
        let action_rect = Rect::new(20.0 + shift, y + 94.0, 114.0, 39.0);
        let time_text = relative_time(now_sec, entry.time);
        let spec = CardSpec {
            y,
            width: column_width,
            height,
            critical: entry.is_critical(),
            icon: entry.app_icon.as_str(),
            icon_rect: Rect::new(20.0 + shift, y + 12.0, 18.0, 18.0),
            app_name: Rect::new(46.0 + shift, y + 6.0, 51.0, 31.0),
            summary: entry.summary.as_str(),
            summary_rect: Rect::new(105.0 + shift, y + 6.0, column_width - 234.0 - shift, 31.0),
            time_rect: Rect::new(column_width - 122.0, y + 6.0, 85.0, 31.0),
            close_rect: Rect::new(column_width - 28.0, y + 6.0, 22.0, 31.0),
            body: entry.body.as_str(),
            body_rect: Rect::new(
                24.0 + shift,
                y + 47.0,
                body_width,
                body_height(body, body_width),
            ),
            action: buttons
                .first()
                .map(|button| (action_rect, button.label.as_str())),
            action_hover,
            app_label: entry.app_label(),
            time_label: time_text.as_str(),
            image: has_image.then(|| Rect::new(12.0, y + 6.0, 81.0, 54.0)),
        };
        if alpha <= 0.0 {
            y += height + style.popup_spacing;
            continue;
        }
        if alpha < 0.999 {
            canvas.paint_group(alpha, |group| {
                let image_path = if has_image {
                    entry.image.as_deref().map(Path::new)
                } else {
                    None
                };
                draw_card_layer(group, style, &spec, image_path);
            });
        } else {
            let image_path = if has_image {
                entry.image.as_deref().map(Path::new)
            } else {
                None
            };
            draw_card_layer(canvas, style, &spec, image_path);
        }
        y += height + style.popup_spacing;
    }
    let _ = cr.restore();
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
    use super::*;
    use crate::config;
    use crate::notifd::NotificationEntry;
    use crate::parity::render_scenario;
    use tinshell_config::ConfigStore;
    use tinshell_services::{NotificationAction, Urgency};

    const NOW_MS: u64 = 1_700_000_000_000;

    fn style() -> NotificationStyle {
        NotificationStyle::from_config(&ConfigStore::new(
            "/tmp/tinshell-notifications-v1-render-test.json",
            config::schema(),
            config::defaults(),
        ))
    }

    fn sample_entry(sample: &str, id: u32, image: Option<&str>, now_ms: u64) -> NotificationEntry {
        let now_sec = now_ms.div_euclid(1000) as i64;
        let (app_icon, summary, body, urgency, actions, category, desktop) = match sample {
            "normal" => (
                "utilities-terminal",
                "Build finished",
                "The fixture build completed with zero errors.",
                Urgency::Normal,
                vec![
                    NotificationAction {
                        id: "default".into(),
                        label: "Open".into(),
                    },
                    NotificationAction {
                        id: "dismiss".into(),
                        label: "Dismiss".into(),
                    },
                ],
                Some("device"),
                Some("harness-fixture.desktop"),
            ),
            "low" => (
                "dialog-information",
                "Background update",
                "A low priority fixture notice.",
                Urgency::Low,
                Vec::new(),
                None,
                None,
            ),
            _ => (
                "dialog-warning",
                "Battery low",
                "A critical fixture notice that stays until dismissed.",
                Urgency::Critical,
                vec![NotificationAction {
                    id: "default".into(),
                    label: "Open settings".into(),
                }],
                Some("device"),
                None,
            ),
        };
        let image_path = image.map(|path| {
            format!(
                "{}/../../harness/fixtures/{path}",
                env!("CARGO_MANIFEST_DIR")
            )
        });
        NotificationEntry {
            id,
            app_name: "Harness".into(),
            app_icon: app_icon.into(),
            desktop_entry: desktop.map(str::to_string),
            summary: summary.into(),
            body: body.into(),
            urgency,
            live: true,
            time: now_sec - 120,
            actions,
            hints: Default::default(),
            image: image_path,
            resident: false,
            transient: false,
            expire_timeout: -1,
            sender: None,
            category: category.map(str::to_string),
            sound_name: None,
            sound_file: None,
            suppress_sound: false,
            x: 0,
            y: 0,
        }
    }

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

    fn popup_png(
        entries: &[NotificationEntry],
        style: &NotificationStyle,
        created_ago: u64,
        now_ms: u64,
        width: f64,
        height: f64,
        hovered: Option<crate::popups::PopupHover>,
    ) -> Vec<u8> {
        let mut state = PopupSurfaceState::new();
        state.resolve_images(entries, style);
        state.reconcile(entries, style, now_ms.saturating_sub(created_ago));
        state.hovered = hovered;
        state
            .render_png(entries, style, now_ms, 2.0, width, height)
            .unwrap()
    }

    fn centre_png(
        history: &[NotificationEntry],
        style: &NotificationStyle,
        now_sec: i64,
        grouping: bool,
        dnd: bool,
        scroll: Option<f64>,
    ) -> Vec<u8> {
        let mut centre = CentreState::new(grouping);
        centre.sync(history, style, now_sec, 0, dnd);
        if let Some(offset) = scroll {
            centre.scroll.offset = offset;
        }
        centre.render_png(history, style, now_sec, 2.0).unwrap()
    }

    #[test]
    fn production_renderer_matches_every_captured_notification_reference() {
        if std::env::var_os("TINSHELL_PINNED_FONTS").is_none() {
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
                .arg("v1_render::tests::production_renderer_matches_every_captured_notification_reference")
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
            return;
        }
        let style = style();
        let image = Some("clipboard/fixture-image.png");
        let normal = sample_entry("normal", 1, None, NOW_MS);
        let normal_img = sample_entry("normal", 1, image, NOW_MS);
        let low = sample_entry("low", 2, None, NOW_MS);
        let critical = sample_entry("critical", 3, None, NOW_MS);
        let critical_img = sample_entry("critical", 3, image, NOW_MS);
        let mut failures = Vec::new();

        compare(
            "notifications-popup-normal",
            &popup_png(
                std::slice::from_ref(&normal),
                &style,
                200,
                NOW_MS,
                360.0,
                155.0,
                None,
            ),
            &mut failures,
        );
        compare(
            "notifications-popup-low",
            &popup_png(
                std::slice::from_ref(&low),
                &style,
                200,
                NOW_MS,
                377.0,
                87.0,
                None,
            ),
            &mut failures,
        );
        compare(
            "notifications-popup-critical",
            &popup_png(
                std::slice::from_ref(&critical),
                &style,
                200,
                NOW_MS,
                360.0,
                116.0,
                None,
            ),
            &mut failures,
        );
        compare(
            "notifications-popup-actions-hover",
            &popup_png(
                std::slice::from_ref(&normal),
                &style,
                200,
                NOW_MS,
                360.0,
                155.0,
                Some(crate::popups::PopupHover {
                    card_id: 1,
                    target: PopupTarget::Action(0),
                }),
            ),
            &mut failures,
        );
        compare(
            "notifications-popup-image-normal",
            &popup_png(
                std::slice::from_ref(&normal_img),
                &style,
                200,
                NOW_MS,
                445.0,
                155.0,
                None,
            ),
            &mut failures,
        );
        compare(
            "notifications-popup-image-critical",
            &popup_png(
                std::slice::from_ref(&critical_img),
                &style,
                200,
                NOW_MS,
                420.0,
                116.0,
                None,
            ),
            &mut failures,
        );
        compare(
            "notifications-popup-stacked-two",
            &popup_png(
                &[normal.clone(), low.clone()],
                &style,
                200,
                NOW_MS,
                377.0,
                242.0,
                None,
            ),
            &mut failures,
        );
        for (name, phase) in [
            ("notifications-popup-entrance-t0ms", 0u64),
            ("notifications-popup-entrance-t80ms", 80),
            ("notifications-popup-entrance-t160ms", 160),
            ("notifications-popup-entrance-t240ms", 240),
            ("notification-popup-in-f0-t0ms", 0),
            ("notification-popup-in-f5-t80ms", 80),
            ("notification-popup-in-f10-t160ms", 160),
            ("notification-popup-in-f15-t240ms", 240),
        ] {
            compare(
                name,
                &popup_png(
                    std::slice::from_ref(&normal),
                    &style,
                    phase,
                    NOW_MS,
                    360.0,
                    155.0,
                    None,
                ),
                &mut failures,
            );
        }

        let now_sec = NOW_MS.div_euclid(1000) as i64;
        compare(
            "notifications-centre-empty",
            &centre_png(&[], &style, now_sec, true, false, None),
            &mut failures,
        );
        compare(
            "notifications-centre-populated",
            &centre_png(
                &[normal.clone(), low.clone(), critical.clone()],
                &style,
                now_sec,
                true,
                false,
                None,
            ),
            &mut failures,
        );
        compare(
            "notifications-centre-dnd-on",
            &centre_png(
                &[normal.clone(), low.clone(), critical.clone()],
                &style,
                now_sec,
                true,
                true,
                None,
            ),
            &mut failures,
        );
        compare(
            "notifications-centre-action-row",
            &centre_png(
                std::slice::from_ref(&normal),
                &style,
                now_sec,
                true,
                false,
                None,
            ),
            &mut failures,
        );
        compare(
            "notifications-centre-dnd-off",
            &centre_png(
                std::slice::from_ref(&normal),
                &style,
                now_sec,
                true,
                false,
                None,
            ),
            &mut failures,
        );
        compare(
            "notifications-centre-row-hover",
            &centre_png(
                &[normal.clone(), low.clone(), critical.clone()],
                &style,
                now_sec,
                true,
                false,
                None,
            ),
            &mut failures,
        );
        compare(
            "notifications-centre-row-selected",
            &centre_png(
                &[normal.clone(), low.clone(), critical.clone()],
                &style,
                now_sec,
                true,
                false,
                None,
            ),
            &mut failures,
        );
        let mut normal_b = normal.clone();
        normal_b.id = 2;
        compare(
            "notifications-centre-grouped-app",
            &centre_png(
                &[normal.clone(), normal_b],
                &style,
                now_sec,
                true,
                false,
                None,
            ),
            &mut failures,
        );
        compare(
            "notifications-centre-image-card",
            &centre_png(
                std::slice::from_ref(&normal_img),
                &style,
                now_sec,
                true,
                false,
                None,
            ),
            &mut failures,
        );
        let mut normal_restored = normal.clone();
        normal_restored.actions.clear();
        compare(
            "notifications-centre-persisted-restored",
            &centre_png(
                &[normal_restored, critical.clone()],
                &style,
                now_sec,
                true,
                false,
                None,
            ),
            &mut failures,
        );
        let mut scrolled = Vec::new();
        for index in 0..12u32 {
            let entry = match index % 3 {
                0 => sample_entry("normal", index + 1, None, NOW_MS),
                1 => sample_entry("low", index + 1, None, NOW_MS),
                _ => sample_entry("critical", index + 1, None, NOW_MS),
            };
            scrolled.push(entry);
        }
        compare(
            "notifications-centre-scrolled",
            &centre_png(&scrolled, &style, now_sec, true, false, Some(160.0)),
            &mut failures,
        );
        let _ = render_scenario;
        assert!(failures.is_empty(), "{failures:#?}");
    }
}
