use super::*;
use crate::config;
use crate::test_support::style;
use tinshell_config::ConfigStore;
use tinshell_services::{NotificationAction, Urgency};

fn entry(id: u32, app: &str, time: i64) -> NotificationEntry {
    NotificationEntry {
        id,
        app_name: app.into(),
        app_icon: String::new(),
        desktop_entry: None,
        summary: format!("summary-{id}"),
        body: format!("body-{id}"),
        urgency: Urgency::Normal,
        live: true,
        time,
        actions: vec![NotificationAction {
            id: "open".into(),
            label: "Open".into(),
        }],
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
fn grouping_on_builds_app_groups_and_off_flattens_entries() {
    let history = vec![
        entry(3, "Chat", 3_000),
        entry(2, "Mail", 2_000),
        entry(1, "Chat", 1_000),
    ];
    let grouped = compute_groups(&history, true);
    assert_eq!(grouped.len(), 2);
    assert_eq!(grouped[0].name, "Chat");
    assert_eq!(grouped[0].items.len(), 2);
    assert_eq!(grouped[1].name, "Mail");
    let flat = compute_groups(&history, false);
    assert_eq!(flat.len(), 3);
    assert_eq!(flat[0].key, "n:3");
    assert_eq!(flat[1].key, "n:2");
    assert_eq!(flat[2].key, "n:1");
}

#[test]
fn centre_geometry_follows_the_v1_scene_and_surface_bounds() {
    let style = style();
    let mut centre = CentreState::new(true);
    let empty: Vec<NotificationEntry> = vec![];
    centre.sync(&empty, &style, 4_000, 0, false);
    assert_eq!(centre.panel.width, 500.0);
    assert_eq!(centre.panel.height, 220.0);
    assert_eq!(centre.scene_height, 220.0);
    assert!(centre.groups.is_empty());
    assert_eq!(centre.hit_test(242.0, 100.0), None);
    let one = vec![entry(1, "Chat", 1_000)];
    centre.sync(&one, &style, 4_000, 0, false);
    assert!((220.0..=600.0).contains(&centre.panel.height));
    let many: Vec<NotificationEntry> = (1..=20)
        .map(|id| entry(id, "Chat", 1_000 + i64::from(id)))
        .collect();
    centre.sync(&many, &style, 4_000, 0, false);
    assert_eq!(centre.panel.height, 600.0);
    assert_eq!(centre.scene_height, 600.0);
    assert!(centre.list_natural > centre.viewport.height);
    assert!(centre.scroll.max_offset() > 0.0);
}

#[test]
fn group_auto_expands_when_new_entries_arrive() {
    let style = style();
    let mut centre = CentreState::new(true);
    let first = vec![entry(1, "Chat", 1_000)];
    centre.sync(&first, &style, 2_000, 0, false);
    assert!(centre.expanded_key.is_none());
    let second = vec![entry(2, "Chat", 2_000), entry(1, "Chat", 1_000)];
    centre.sync(&second, &style, 3_000, 0, false);
    assert_eq!(centre.expanded_key.as_deref(), Some("chat"));
    assert_eq!(centre.visible_ids(), vec![2, 1]);
    centre.toggle_group("chat");
    assert!(centre.expanded_key.is_none());
    assert!(centre.visible_ids().is_empty());
    centre.toggle_group("chat");
    assert_eq!(centre.visible_ids(), vec![2, 1]);
}

#[test]
fn collapsed_group_height_updates_when_children_change() {
    let style = style();
    let mut centre = CentreState::new(true);
    let entries: Vec<NotificationEntry> = (1..=3)
        .map(|id| entry(id, "Chat", 1_000 + i64::from(id)))
        .collect();
    centre.sync(&entries, &style, 4_000, 0, false);
    let expanded_height = centre.panel.height;
    assert!(expanded_height > 220.0);
    centre.toggle_group("chat");
    centre.sync(&entries, &style, 4_000, 0, false);
    assert_eq!(centre.panel.height, expanded_height);

    let remaining = entries[..2].to_vec();
    centre.sync(&remaining, &style, 4_000, 0, false);
    assert_eq!(centre.visible_ids().len(), 0, "group stays collapsed");
    assert_eq!(centre.panel.height, 220.0);
    assert!(centre.retained_scene_height().is_none());

    centre.toggle_group("chat");
    centre.sync(&remaining, &style, 4_000, 0, false);
    assert_eq!(centre.visible_ids(), vec![1, 2]);
    let reopened = centre.panel.height;
    centre.toggle_group("chat");
    centre.sync(&remaining, &style, 4_000, 0, false);
    assert_eq!(centre.panel.height, reopened);
    let changed = vec![entry(2, "Chat", 2_000), entry(1, "Chat", 9_999)];
    let longer = with_longer_summary(changed);
    centre.sync(&longer, &style, 4_000, 0, false);
    assert_eq!(centre.visible_ids().len(), 0, "group stays collapsed");
    assert_eq!(centre.panel.height, 220.0);
    assert!(centre.retained_scene_height().is_none());
}

fn with_longer_summary(entries: Vec<NotificationEntry>) -> Vec<NotificationEntry> {
    entries
        .into_iter()
        .map(|mut entry| {
            entry.summary = "A much longer group summary that changes the child layout".into();
            entry
        })
        .collect()
}

#[test]
fn scroll_clamps_and_keyboard_navigation_wraps() {
    let style = style();
    let mut centre = CentreState::new(false);
    let history = vec![
        entry(3, "Chat", 3_000),
        entry(2, "Mail", 2_000),
        entry(1, "Chat", 1_000),
    ];
    centre.sync(&history, &style, 4_000, 0, false);
    centre.move_selection(1);
    assert_eq!(centre.selected_id, Some(3));
    centre.move_selection(1);
    assert_eq!(centre.selected_id, Some(2));
    centre.move_selection(-1);
    assert_eq!(centre.selected_id, Some(3));
    centre.move_selection(-1);
    assert_eq!(centre.selected_id, Some(1));
    centre.jump_to(false);
    assert_eq!(centre.selected_id, Some(1));
    centre.jump_to(true);
    assert_eq!(centre.selected_id, Some(3));
    assert!(!centre.scroll_by(-10.0));
    assert!(!centre.scroll_by(0.0));
}

#[test]
fn keys_map_to_hide_actions_and_modifiers() {
    let style = style();
    let mut centre = CentreState::new(false);
    let history = vec![entry(1, "Chat", 1_000)];
    centre.sync(&history, &style, 2_000, 0, false);
    centre.selected_id = Some(1);
    assert_eq!(
        centre.apply_key(Key::Escape, Modifiers::default()),
        CentreKeyAction::Hide
    );
    assert_eq!(
        centre.apply_key(Key::Enter, Modifiers::default()),
        CentreKeyAction::InvokeDefault(1)
    );
    assert_eq!(
        centre.apply_key(Key::Delete, Modifiers::default()),
        CentreKeyAction::Forget(1)
    );
    assert_eq!(
        centre.apply_key(
            Key::Character('c'),
            Modifiers {
                shift: true,
                ..Modifiers::default()
            }
        ),
        CentreKeyAction::CloseAll
    );
    assert_eq!(
        centre.apply_key(
            Key::Character('d'),
            Modifiers {
                shift: true,
                ..Modifiers::default()
            }
        ),
        CentreKeyAction::ToggleDnd
    );
    assert_eq!(
        centre.handle_key(Key::Character('2'), Modifiers::default()),
        CentreKeyAction::None
    );
    assert_eq!(
        centre.handle_key(Key::Character('1'), Modifiers::default()),
        CentreKeyAction::Action {
            id: 1,
            action_id: "open".into()
        }
    );
    assert_eq!(
        centre.handle_key(Key::Function(1), Modifiers::default()),
        CentreKeyAction::None
    );
}

fn click_scene(centre: &mut CentreState, map: impl Fn(&CentreState) -> (f64, f64)) -> CentreAction {
    let (x, y) = map(centre);
    centre.click(x, y)
}

#[test]
fn clicks_hit_controls_groups_and_cards() {
    let style = style();
    let mut centre = CentreState::new(true);
    let history = vec![
        entry(2, "Chat", 2_000),
        entry(1, "Chat", 1_000),
        entry(3, "Mail", 1_500),
    ];
    centre.sync(&history, &style, 3_000, 2, false);
    let close = centre
        .content_hits
        .iter()
        .find(|region| matches!(region.hit, CentreHit::Close(2)))
        .unwrap();
    assert_eq!(
        (
            close.rect.x,
            close.rect.y,
            close.rect.width,
            close.rect.height
        ),
        (456.0, 166.0, 22.0, 22.0)
    );
    let rect = centre.inhibitors_rect.unwrap();
    let (rx, ry) = centre.scene_point(448.0, 20.0);
    assert_eq!((rect.x, rect.y), (rx, ry));
    assert_eq!(
        (rect.width, rect.height),
        (28.0 * rect.x / 448.0, 28.0 * rect.y / 20.0)
    );
    assert_eq!(
        click_scene(&mut centre, |c| c.scene_point(462.0, 34.0)),
        CentreAction::ClearInhibitors
    );
    assert_eq!(
        click_scene(&mut centre, |c| c.scene_point(434.0, 86.0)),
        CentreAction::ToggleDnd
    );
    assert_eq!(
        click_scene(&mut centre, |c| c.scene_point(462.0, 86.0)),
        CentreAction::ClearAll
    );
    assert_eq!(
        click_scene(&mut centre, |c| c.scene_point(100.0, 130.0)),
        CentreAction::ToggleGroup("chat".into())
    );
    assert_eq!(
        click_scene(&mut centre, |c| c.scene_point(458.0, 130.0)),
        CentreAction::ClearGroup("chat".into())
    );
    // Inhibitors and title occupy 112; cards start below the 48px header.
    assert_eq!(
        click_scene(&mut centre, |c| c.scene_point(100.0, 210.0)),
        CentreAction::InvokeDefault(2)
    );
    assert_eq!(
        click_scene(&mut centre, |c| c.scene_point(50.0, 240.0)),
        CentreAction::Action { id: 2, index: 0 }
    );
    assert_eq!(
        click_scene(&mut centre, |c| c.scene_point(467.0, 182.0)),
        CentreAction::Forget(2)
    );
    let (x, y) = centre.scene_point(434.0, 86.0);
    centre.hover_at(x, y);
    assert_eq!(centre.hovered_hit, Some(CentreHit::DndToggle));
    let (x, y) = centre.scene_point(100.0, 210.0);
    centre.hover_at(x, y);
    assert_eq!(centre.hovered_hit, Some(CentreHit::Card { id: 2 }));
}

#[test]
fn hit_regions_match_painted_geometry_for_image_empty_and_scrolled_states() {
    let style = style();
    let mut centre = CentreState::new(false);
    let mut with_image = entry(1, "Chat", 1_000);
    with_image.image = Some("/tmp/fixture.png".into());
    centre.sync(&[with_image.clone()], &style, 2_000, 0, false);
    // Image cards are 160 tall at y 60; action sits below the image.
    assert_eq!(
        click_scene(&mut centre, |c| c.scene_point(80.0, 185.0)),
        CentreAction::Action { id: 1, index: 0 }
    );
    assert_eq!(
        click_scene(&mut centre, |c| c.scene_point(467.0, 72.0)),
        CentreAction::Forget(1)
    );
    assert_eq!(
        click_scene(&mut centre, |c| c.scene_point(100.0, 70.0)),
        CentreAction::InvokeDefault(1)
    );
    // Empty state has controls only.
    let mut empty = CentreState::new(true);
    empty.sync(&[], &style, 2_000, 0, false);
    assert_eq!(
        empty.click(
            empty.scene_point(434.0, 34.0).0,
            empty.scene_point(434.0, 34.0).1
        ),
        CentreAction::ToggleDnd
    );
    assert_eq!(empty.click(200.0, 100.0), CentreAction::None);
    // Scrolled group: painted content is shifted by the scroll offset.
    let history: Vec<NotificationEntry> = (1..=12)
        .map(|id| entry(id, "Chat", 1_000 + i64::from(id)))
        .collect();
    let mut scrolled = CentreState::new(true);
    scrolled.sync(&history, &style, 4_000, 0, false);
    scrolled.scroll.offset = 160.0;
    let (_, card_y, _) = scrolled
        .card_layouts
        .iter()
        .find(|(id, _, _)| *id == 2)
        .copied()
        .unwrap();
    assert!(card_y > 160.0);
    let (x, y) = scrolled.scene_point(100.0, card_y - 160.0 + 20.0);
    assert_eq!(scrolled.click(x, y), CentreAction::InvokeDefault(2));
    // The header is scrolled off the top and no longer clickable.
    let (hx, hy) = scrolled.scene_point(100.0, 80.0);
    assert_ne!(
        scrolled.click(hx, hy),
        CentreAction::ToggleGroup("chat".into())
    );
}

#[test]
fn wrapped_body_cards_grow_height_and_keep_actions_inside_the_card() {
    let style = style();
    let mut one_line = entry(1, "notify-send", 1_000);
    one_line.body = "Short body".into();
    let mut wrapped = entry(1, "notify-send", 1_000);
    wrapped.body = "Opening the launcher briefly to check the live 432x48 layer geometry.".into();
    let mut centre = CentreState::new(false);
    centre.sync(&[one_line], &style, 2_000, 0, false);
    let short_height = centre.card_layouts[0].2;
    centre.sync(&[wrapped], &style, 2_000, 0, false);
    let tall_height = centre.card_layouts[0].2;
    assert_eq!(tall_height - short_height, 16.0);
    let card_y = centre.card_layouts[0].1;
    let action = centre
        .content_hits
        .iter()
        .find(|region| matches!(region.hit, CentreHit::Action { index: 0, .. }))
        .unwrap();
    assert!(action.rect.bottom() <= card_y + tall_height);
}

#[test]
fn debug_summary_reports_the_v1_surface_and_list_geometry() {
    let style = style();
    let mut centre = CentreState::new(true);
    let history = vec![entry(1, "Chat", 1_000)];
    centre.sync(&history, &style, 2_000, 0, false);
    let text = centre.debug(&history, &style, true);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 6);
    assert!(lines[0].starts_with("centre visible=false size=500x"));
    assert!(lines[0].contains("scene=500x"));
    assert!(lines[1].starts_with("panel min=220 max=600 applied="));
    assert!(lines[2].contains("maxContent=600"));
    assert!(lines[3].contains("natural="));
    assert!(lines[4].contains("selected=none visibleIds=1"));
    assert_eq!(
        lines[5],
        "entries=1 live=1 visible=1 groups=1 grouping=true dnd=true"
    );
}

#[test]
fn centre_render_png_is_deterministic_and_tracks_states() {
    let style = style();
    let mut centre = CentreState::new(false);
    let history = vec![entry(2, "Chat", 2_000), entry(1, "Chat", 1_000)];
    centre.sync(&history, &style, 3_000, 1, false);
    let first = centre.render_png(&history, &style, 3_000, 1.0).unwrap();
    let again = centre.render_png(&history, &style, 3_000, 1.0).unwrap();
    assert_eq!(first, again);
    assert!(first.starts_with(&[0x89, b'P', b'N', b'G']));
    centre.selected_id = Some(2);
    let selected = centre.render_png(&history, &style, 3_000, 1.0).unwrap();
    assert_ne!(first, selected);
    let (clear_x, clear_y) = centre.scene_point(462.0, 34.0);
    centre.hover_at(clear_x, clear_y);
    let hovered = centre.render_png(&history, &style, 3_000, 1.0).unwrap();
    assert_ne!(selected, hovered);
}

#[test]
fn grouped_render_covers_collapsed_and_expanded_states() {
    let style = style();
    let mut centre = CentreState::new(true);
    let history = vec![entry(2, "Chat", 2_000), entry(1, "Chat", 1_000)];
    centre.sync(&history, &style, 3_000, 0, false);
    let expanded = centre.render_png(&history, &style, 3_000, 1.0).unwrap();
    let expanded_height = centre.panel.height;
    centre.toggle_group("chat");
    let history_clone = history.clone();
    centre.sync(&history_clone, &style, 3_000, 0, false);
    let collapsed = centre.render_png(&history, &style, 3_000, 1.0).unwrap();
    assert_ne!(expanded, collapsed);
    assert!(centre.panel.height <= expanded_height);
    // Scrolled content renders deterministically at an offset.
    let many: Vec<NotificationEntry> = (1..=12)
        .map(|id| entry(id, "Mail", 1_000 + i64::from(id)))
        .collect();
    let mut flat = CentreState::new(false);
    flat.sync(&many, &style, 4_000, 0, false);
    flat.scroll_by(120.0);
    let scrolled = flat.render_png(&many, &style, 4_000, 1.0).unwrap();
    assert_eq!(
        scrolled,
        flat.render_png(&many, &style, 4_000, 1.0).unwrap()
    );
    assert!(flat.scroll.offset > 0.0);
}

#[test]
fn inhibitors_row_shifts_title_and_list_and_exposes_clear_control() {
    let style = style();
    let history = vec![entry(2, "Chat", 2_000), entry(1, "Chat", 1_000)];
    let mut plain = CentreState::new(true);
    plain.sync(&history, &style, 3_000, 0, false);
    let mut inhibited = CentreState::new(true);
    inhibited.sync(&history, &style, 3_000, 2, false);
    assert_eq!(plain.inhibitors_height, 0.0);
    assert_eq!(inhibited.inhibitors_height, 52.0);
    assert_eq!(inhibited.scene_height, plain.scene_height + 52.0);
    let rect = inhibited.inhibitors_rect.unwrap();
    let (rx, ry) = inhibited.scene_point(448.0, 20.0);
    assert!((rect.x - rx).abs() < 1e-9 && (rect.y - ry).abs() < 1e-9);
    assert!((rect.width - 28.0 * rx / 448.0).abs() < 1e-6);
    assert!((rect.height - 28.0 * ry / 20.0).abs() < 1e-6);
    let (x, y) = inhibited.scene_point(462.0, 34.0);
    assert_eq!(inhibited.click(x, y), CentreAction::ClearInhibitors);
    let (x, y) = inhibited.scene_point(434.0, 86.0);
    assert_eq!(inhibited.click(x, y), CentreAction::ToggleDnd);
    let (x, y) = inhibited.scene_point(100.0, 130.0);
    assert_eq!(
        inhibited.click(x, y),
        CentreAction::ToggleGroup("chat".into())
    );
    assert_ne!(
        inhibited.render_png(&history, &style, 3_000, 1.0).unwrap(),
        plain.render_png(&history, &style, 3_000, 1.0).unwrap()
    );
}

#[test]
fn centre_cards_render_sender_actions_copy_code_and_wrapped_rows() {
    let style = style();
    let mut multi = entry(1, "Chat", 2_000);
    multi.actions = vec![
        NotificationAction {
            id: "default".into(),
            label: "Open".into(),
        },
        NotificationAction {
            id: "reply".into(),
            label: "Reply".into(),
        },
        NotificationAction {
            id: "archive".into(),
            label: "Archive".into(),
        },
    ];
    let mut centre = CentreState::new(false);
    centre.sync(&[multi.clone()], &style, 3_000, 0, false);
    assert_eq!(centre.scene_height, 220.0);
    let layout = crate::v1_render::centre_layout(&centre, &[multi.clone()], &style);
    let card = &layout.cards[0];
    assert_eq!(card.height, 112.0);
    let labels: Vec<&str> = card
        .actions
        .iter()
        .map(|a| a.button.label.as_str())
        .collect();
    assert_eq!(labels, vec!["Reply", "Archive"]);
    assert_eq!(card.actions[0].rect.x, 36.0);
    assert_eq!(
        card.actions[0].rect.width,
        crate::card::action_button_width("Reply")
    );
    assert_eq!(
        card.actions[1].rect.x,
        card.actions[0].rect.right() + crate::card::ACTION_GAP
    );
    assert_eq!(
        card.actions[1].rect.width,
        crate::card::action_button_width("Archive")
    );
    let reply = centre.scene_point(card.actions[0].rect.x + 10.0, card.actions[0].rect.y + 10.0);
    assert_eq!(
        centre.click(reply.0, reply.1),
        CentreAction::Action { id: 1, index: 0 }
    );
    let archive = centre.scene_point(card.actions[1].rect.x + 10.0, card.actions[1].rect.y + 10.0);
    assert_eq!(
        centre.click(archive.0, archive.1),
        CentreAction::Action { id: 1, index: 1 }
    );
    assert_ne!(
        centre
            .render_png(&[multi.clone()], &style, 3_000, 1.0)
            .unwrap(),
        CentreState::new(false)
            .render_png(&[entry(1, "Chat", 2_000)], &style, 3_000, 1.0)
            .unwrap()
    );

    let mut code = entry(1, "Chat", 2_000);
    code.app_name = "Firefox".into();
    code.summary = "Sign-in code".into();
    code.body = "Your code is 123456. Do not share it.".into();
    code.actions = vec![NotificationAction {
        id: "default".into(),
        label: "Open".into(),
    }];
    centre.sync(&[code.clone()], &style, 3_000, 0, false);
    let layout = crate::v1_render::centre_layout(&centre, &[code], &style);
    assert_eq!(layout.cards[0].actions.len(), 1);
    assert_eq!(layout.cards[0].actions[0].button.label, "COPY \"123456\"");
    assert_eq!(layout.cards[0].height, 112.0);

    let mut nine = entry(1, "Chat", 2_000);
    nine.actions = (1..=9)
        .map(|i| NotificationAction {
            id: format!("a{i}"),
            label: format!("Action {i}"),
        })
        .collect();
    centre.sync(&[nine.clone()], &style, 3_000, 0, false);
    let layout = crate::v1_render::centre_layout(&centre, &[nine.clone()], &style);
    let card = &layout.cards[0];
    assert_eq!(card.actions.len(), 9);
    assert_eq!(card.height, 148.0);
    assert_eq!(card.actions[7].rect.x, 36.0);
    assert_eq!(card.actions[7].rect.y, card.actions[0].rect.y + 32.0 + 4.0);
    let wrapped = centre.scene_point(card.actions[7].rect.x + 10.0, card.actions[7].rect.y + 10.0);
    assert_eq!(
        centre.click(wrapped.0, wrapped.1),
        CentreAction::Action { id: 1, index: 7 }
    );
}

#[test]
fn centre_hover_targets_change_the_rendered_pixels() {
    let style = style();
    let history = vec![entry(2, "Chat", 2_000), entry(1, "Chat", 1_000)];
    let mut centre = CentreState::new(true);
    centre.sync(&history, &style, 3_000, 2, false);
    let base = centre.render_png(&history, &style, 3_000, 1.0).unwrap();
    let targets = [
        CentreHit::DndToggle,
        CentreHit::ClearAll,
        CentreHit::ClearInhibitors,
        CentreHit::GroupHeader("chat".into()),
        CentreHit::GroupClear("chat".into()),
        CentreHit::Row(2),
        CentreHit::Action { id: 2, index: 0 },
        CentreHit::Close(2),
    ];
    for target in targets {
        centre.hovered_hit = Some(target.clone());
        let hovered = centre.render_png(&history, &style, 3_000, 1.0).unwrap();
        assert_ne!(hovered, base, "hover {target:?} changes pixels");
    }
}

#[test]
fn configured_radius_rounds_centre_panel_and_cards() {
    let base = style();
    let mut defaults = config::defaults();
    defaults["appearance"]["radius"] = serde_json::json!(18);
    let rounded = NotificationStyle::from_config(&ConfigStore::new(
        "/tmp/tinshell-centre-radius-test-never-written.json",
        config::schema(),
        defaults,
    ));
    assert_eq!(rounded.radius, 18.0);
    let history = vec![entry(1, "Chat", 1_000)];
    let mut centre = CentreState::new(false);
    centre.sync(&history, &base, 2_000, 0, false);
    let default_png = centre.render_png(&history, &base, 2_000, 1.0).unwrap();
    let rounded_png = centre.render_png(&history, &rounded, 2_000, 1.0).unwrap();
    assert_ne!(rounded_png, default_png);
}
