use super::*;
use crate::config::DockConfig;

fn row(config: DockConfig, position: &str, mode: OverflowMode) -> DockRow {
    DockRow::new(config, position, mode, 1440.0, 900.0)
}

fn ease_out_cubic(t: f64) -> f64 {
    1.0 - (1.0 - t).powi(3)
}

fn ease_cubic_in(t: f64) -> f64 {
    t * t * t
}

fn ease_out_quartic(t: f64) -> f64 {
    1.0 - (1.0 - t).powi(4)
}

fn assert_close(actual: f64, expected: f64, label: &str) {
    assert!(
        (actual - expected).abs() <= 1e-6,
        "{label}: {actual} != {expected}"
    );
}

fn fixture_row() -> DockRow {
    let config = DockConfig::default();
    let mut row = DockRow::with_applets(
        config,
        vec![
            "performance".into(),
            "battery".into(),
            "media".into(),
            "volume".into(),
            "brightness".into(),
            "screengrab".into(),
            "wifi".into(),
            "bluetooth".into(),
            "workspaces".into(),
            "keyboard".into(),
            "lockSession".into(),
            "power".into(),
        ],
        "bottom-middle",
        OverflowMode::Auto,
        1440.0,
        900.0,
    );
    row.initial_layout();
    row
}

#[test]
fn reveal_and_collapse_share_single_applet_animation_timeline() {
    let mut row = fixture_row();
    row.tick(1_000.0);
    let geometry = row.geometry().clone();
    let revealed_offsets = row.compute_offsets_for(&geometry, true);
    let parked_offsets = row.compute_offsets_for(&geometry, false);
    let start_slot = row.entry("volume").unwrap().slot;
    let target = revealed_offsets["volume"];
    assert!((target - start_slot).abs() >= 0.5);
    assert!(row.begin_reveal(1_000.0));
    assert_eq!(row.entry("volume").unwrap().appear, 0.0);
    row.tick(1_150.0);
    let entry = row.entry("volume").unwrap();
    assert_close(
        entry.slot,
        start_slot + (target - start_slot) * ease_out_cubic(0.5),
        "reveal slot",
    );
    assert_close(entry.appear, ease_cubic_in(0.5), "reveal appear");
    row.tick(1_300.0);
    row.complete_session(1_300.0);
    assert!(row.entry("volume").unwrap().appear >= 0.999);
    row.collapse(2_000.0);
    assert!(row.is_revealing());
    let fan_slot = row.entry("volume").unwrap().slot;
    let park = parked_offsets["volume"];
    assert!((fan_slot - park).abs() >= 0.5);
    row.tick(2_150.0);
    let entry = row.entry("volume").unwrap();
    assert_close(
        entry.slot,
        fan_slot + (park - fan_slot) * ease_out_cubic(0.5),
        "collapse slot",
    );
    assert_close(entry.appear, 1.0 - ease_cubic_in(0.5), "collapse appear");
    assert_eq!(row.tick(2_300.0), RowAction::Collapse);
    let entry = row.entry("volume").unwrap();
    assert!(entry.hidden);
    assert!(!entry.suppressed);
    assert_eq!(entry.appear, 0.0);
    assert_eq!(entry.slot, park);
    assert!(!row.is_revealing());
    assert!(row.next_deadline_ms(2_300.0).is_none());
}

#[test]
fn auto_status_visibility_uses_overflow_applet_animation_both_directions() {
    let mut row = fixture_row();
    let config = row.config().timing.clone();
    row.tick(1_000.0);
    let geometry = row.geometry().clone();
    let wifi_start = row.entry("wifi").unwrap().slot;
    row.set_applet_hidden("wifi", true);
    let park = row.compute_offsets_for(&geometry, false)["wifi"];
    assert!(row.is_animating());
    assert!((wifi_start - park).abs() >= 0.5);
    let entry = row.entry("wifi").unwrap();
    assert!(!entry.hidden);
    assert!(entry.suppressed);
    row.tick(1_000.0 + config.pill_anim / 2.0);
    let entry = row.entry("wifi").unwrap();
    assert_close(
        entry.slot,
        wifi_start + (park - wifi_start) * ease_out_cubic(0.5),
        "hide slot",
    );
    assert_close(entry.appear, 1.0 - ease_cubic_in(0.5), "hide appear");
    row.tick(1_000.0 + config.pill_anim);
    let entry = row.entry("wifi").unwrap();
    assert!(entry.hidden);
    assert!(!entry.suppressed);
    assert_eq!(entry.appear, 0.0);
    assert_eq!(entry.slot, park);
    assert!(!row.is_animating());
    assert!(row.next_deadline_ms(1_000.0 + config.pill_anim).is_none());

    row.tick(2_000.0);
    row.set_applet_hidden("wifi", false);
    let target = row.compute_offsets_for(&geometry, false)["wifi"];
    assert!(row.is_animating());
    let entry = row.entry("wifi").unwrap();
    assert!(!entry.hidden);
    assert!(!entry.suppressed);
    assert_eq!(entry.appear, 0.0);
    assert_eq!(entry.slot, park);
    row.tick(2_000.0 + config.pill_anim / 2.0);
    let entry = row.entry("wifi").unwrap();
    assert_close(
        entry.slot,
        park + (target - park) * ease_out_cubic(0.5),
        "unhide slot",
    );
    assert_close(entry.appear, ease_cubic_in(0.5), "unhide appear");
    row.tick(2_000.0 + config.pill_anim);
    let entry = row.entry("wifi").unwrap();
    assert!(!entry.hidden);
    assert!(!entry.suppressed);
    assert_eq!(entry.appear, 1.0);
    assert_eq!(entry.slot, target);
    assert!(!row.is_animating());
    assert!(!row.has_collapse_deadline());
    assert!(row.next_deadline_ms(2_000.0 + config.pill_anim).is_none());
}

#[test]
fn auto_mode_parks_status_and_dial_applets_then_reveals() {
    let mut row = fixture_row();
    assert!(row.effective_hidden("battery"));
    assert!(row.effective_hidden("volume"));
    assert!(row.effective_hidden("brightness"));
    assert!(!row.effective_hidden("wifi"));
    row.set_applet_hidden("wifi", true);
    assert!(row.effective_hidden("wifi"));
    let hidden_before = row.hidden_names();
    assert!(hidden_before.contains(&"wifi".to_string()));
    let overflow_slot = row.entry("overflow").unwrap().slot;
    assert_eq!(row.entry("volume").unwrap().slot, overflow_slot);
    assert!(row.begin_reveal(0.0));
    assert!(row.is_revealed());
    assert!(row.is_revealing());
    assert!(!row.entry("volume").unwrap().hidden);
    row.tick(300.0);
    assert!(row.entry("volume").unwrap().slot > row.entry("overflow").unwrap().slot);
    row.complete_session(300.0);
    assert!(!row.is_revealing());
    assert!(row.has_collapse_deadline());
}

#[test]
fn reveal_idle_collapses_only_when_no_keeper_remains() {
    let mut row = fixture_row();
    row.begin_reveal(0.0);
    row.complete_session(0.0);
    let idle = row.config().timing.overflow_idle;
    assert_eq!(row.tick(idle - 1.0), RowAction::None);
    assert!(row.is_revealed());
    row.cursor_enter("volume", 100.0);
    assert_eq!(row.tick(idle + 50.0), RowAction::None);
    row.cursor_leave("volume", idle + 60.0);
    let deadline = row.collapse_deadline_ms.unwrap();
    assert_eq!(row.tick(deadline), RowAction::None);
    assert!(!row.is_revealed());
    assert!(row.is_revealing());
    assert_eq!(row.tick(deadline + 600.0), RowAction::Collapse);
    row.complete_session(deadline + 600.0);
    assert!(row.entry("volume").unwrap().hidden);
    assert_eq!(
        row.entry("volume").unwrap().slot,
        row.entry("overflow").unwrap().slot
    );
}

#[test]
fn auto_mode_parks_dial_applets_at_every_position_and_show_mode_never_reveals() {
    let config = DockConfig::default();
    let applets: Vec<String> = ["battery", "volume", "brightness", "wifi"]
        .into_iter()
        .map(String::from)
        .collect();
    for position in crate::layout::POSITIONS {
        let mut auto = DockRow::with_applets(
            config.clone(),
            applets.clone(),
            position,
            OverflowMode::Auto,
            1440.0,
            900.0,
        );
        auto.initial_layout();
        for name in ["battery", "volume", "brightness"] {
            assert!(auto.effective_hidden(name), "{position} auto hides {name}");
        }
        assert!(!auto.effective_hidden("wifi"), "{position} auto keeps wifi");
        assert!(auto.begin_reveal(0.0), "{position} auto reveals");

        let mut show = DockRow::with_applets(
            config.clone(),
            applets.clone(),
            position,
            OverflowMode::Show,
            1440.0,
            900.0,
        );
        show.initial_layout();
        assert!(
            show.hidden_names().is_empty(),
            "{position} show parks nothing"
        );
        assert!(show.entries().iter().all(|entry| !entry.hidden));
        assert!(!show.begin_reveal(0.0), "{position} show has no reveal");
        assert!(!show.is_revealed());
    }
}

#[test]
fn show_mode_orders_applets_before_overflow_on_every_position() {
    let config = DockConfig::default();
    for (screen_w, screen_h) in [(1440.0, 900.0), (900.0, 1440.0)] {
        for position in crate::layout::POSITIONS {
            let mut row = DockRow::new(
                config.clone(),
                position,
                OverflowMode::Show,
                screen_w,
                screen_h,
            );
            row.initial_layout();
            row.settle_animations();
            let geometry = row.geometry().clone();
            let mut expected: Vec<String> = config.applets.clone();
            expected.push("overflow".to_string());
            let slots = row_offsets(
                &geometry,
                expected.len(),
                screen_w,
                screen_h,
                &config.layout,
            );
            let offsets = row.compute_offsets_for(&geometry, false);
            for (name, slot) in expected.iter().zip(slots.iter()) {
                assert_eq!(
                    offsets[name], *slot,
                    "{position} {screen_w}x{screen_h} {name} slot"
                );
                let entry = row.entry(name).unwrap();
                assert!(!entry.hidden, "{position} {name} visible in show");
                assert_eq!(entry.slot, *slot, "{position} {name} entry slot");
            }
            let mut painted: Vec<(f64, String)> = expected
                .iter()
                .map(|name| (offsets[name], name.clone()))
                .collect();
            painted.sort_by(|a, b| a.0.total_cmp(&b.0));
            let order: Vec<String> = painted.into_iter().map(|(_, name)| name).collect();
            assert_eq!(
                order, expected,
                "{position} {screen_w}x{screen_h} show order"
            );
            assert_eq!(offsets["overflow"], *slots.last().unwrap());
        }
    }
}

#[test]
fn show_mode_keeps_deactivated_applets_parked_with_ordered_visible_applets() {
    let config = DockConfig::default();
    for position in crate::layout::POSITIONS {
        let mut row = DockRow::new(config.clone(), position, OverflowMode::Show, 1440.0, 900.0);
        row.initial_layout();
        row.set_applet_deactivated("workspaces", true);
        row.set_applet_deactivated("keyboard", true);
        row.settle_animations();
        let geometry = row.geometry().clone();
        let visible: Vec<String> = config
            .applets
            .iter()
            .filter(|name| *name != "workspaces" && *name != "keyboard")
            .cloned()
            .collect();
        let mut expected: Vec<String> = visible.clone();
        expected.push("overflow".to_string());
        let slots = row_offsets(&geometry, expected.len(), 1440.0, 900.0, &config.layout);
        let offsets = row.compute_offsets_for(&geometry, false);
        let overflow_slot = offsets["overflow"];
        for name in ["workspaces", "keyboard"] {
            assert_eq!(
                offsets[name], overflow_slot,
                "{position} {name} parks at overflow"
            );
            let entry = row.entry(name).unwrap();
            assert!(entry.hidden, "{position} {name} stays hidden");
            assert_eq!(entry.slot, overflow_slot);
        }
        for (name, slot) in expected.iter().zip(slots.iter()) {
            assert_eq!(
                offsets[name], *slot,
                "{position} {name} visible slot with deactivated hidden"
            );
            assert!(!row.entry(name).unwrap().hidden);
        }
        let mut painted: Vec<(f64, String)> = expected
            .iter()
            .map(|name| (offsets[name], name.clone()))
            .collect();
        painted.sort_by(|a, b| a.0.total_cmp(&b.0));
        let order: Vec<String> = painted.into_iter().map(|(_, name)| name).collect();
        assert_eq!(order, expected, "{position} hidden show order");
    }
}

#[test]
fn auto_and_hide_modes_keep_overflow_anchor_and_fan_direction_parity() {
    let config = DockConfig::default();
    let applets: Vec<String> = ["performance", "battery", "wifi"]
        .into_iter()
        .map(String::from)
        .collect();
    let icon = config.layout.icon_size;
    let spacing = config.layout.spacing;
    let step = icon + spacing;
    for position in crate::layout::POSITIONS {
        let mut auto = DockRow::with_applets(
            config.clone(),
            applets.clone(),
            position,
            OverflowMode::Auto,
            1440.0,
            900.0,
        );
        auto.initial_layout();
        auto.settle_animations();
        let geometry = auto.geometry().clone();
        let end = geometry.row_align == RowAlign::End;
        let collapsed = auto.compute_offsets_for(&geometry, false);
        if end {
            assert_eq!(collapsed["performance"], collapsed["overflow"] + step);
            assert_eq!(collapsed["wifi"], collapsed["overflow"] + 2.0 * step);
        } else {
            assert_eq!(collapsed["overflow"], collapsed["wifi"] + step);
        }
        assert_eq!(collapsed["battery"], collapsed["overflow"]);
        assert!(auto.begin_reveal(0.0));
        auto.complete_session(0.0);
        let revealed = auto.compute_offsets_for(&geometry, true);
        if end {
            assert_eq!(revealed["battery"], revealed["overflow"] - step);
            assert!(revealed["battery"] < revealed["overflow"]);
            assert!(revealed["overflow"] < revealed["performance"]);
            assert!(revealed["performance"] < revealed["wifi"]);
        } else {
            assert_eq!(revealed["battery"], revealed["overflow"] + step);
            assert!(revealed["performance"] < revealed["wifi"]);
            assert!(revealed["wifi"] < revealed["overflow"]);
            assert!(revealed["overflow"] < revealed["battery"]);
        }

        let mut hide = DockRow::with_applets(
            config.clone(),
            applets.clone(),
            position,
            OverflowMode::Hide,
            1440.0,
            900.0,
        );
        hide.initial_layout();
        hide.settle_animations();
        let collapsed = hide.compute_offsets_for(&geometry, false);
        for name in ["performance", "battery", "wifi"] {
            assert_eq!(collapsed[name], collapsed["overflow"]);
        }
        assert!(hide.begin_reveal(0.0));
        hide.complete_session(0.0);
        let revealed = hide.compute_offsets_for(&geometry, true);
        for (index, name) in ["performance", "battery", "wifi"].into_iter().enumerate() {
            let expected = if end {
                revealed["overflow"] - step * (index as f64 + 1.0)
            } else {
                revealed["overflow"] + step * (index as f64 + 1.0)
            };
            assert_eq!(
                revealed[name], expected,
                "{position} hide reveal fan for {name}"
            );
        }
        if end {
            assert!(revealed["wifi"] < revealed["battery"]);
            assert!(revealed["battery"] < revealed["performance"]);
            assert!(revealed["performance"] < revealed["overflow"]);
        } else {
            assert!(revealed["overflow"] < revealed["performance"]);
            assert!(revealed["performance"] < revealed["battery"]);
            assert!(revealed["battery"] < revealed["wifi"]);
        }
    }
}

#[test]
fn show_mode_transitions_settle_in_expected_order_across_positions() {
    let config = DockConfig::default();
    for position in crate::layout::POSITIONS {
        for from in [OverflowMode::Auto, OverflowMode::Hide] {
            let mut row = DockRow::new(config.clone(), position, from, 1440.0, 900.0);
            row.initial_layout();
            row.settle_animations();
            if row.begin_reveal(0.0) {
                row.complete_session(0.0);
            }
            if from == OverflowMode::Hide {
                row.end_reveal(0.0);
                let mut collapse_t = 0.0;
                while row.is_animating() || row.is_revealed() {
                    row.tick(collapse_t);
                    if !row.is_animating() && !row.is_revealed() {
                        break;
                    }
                    collapse_t = row
                        .next_deadline_ms(collapse_t)
                        .or(row.collapse_deadline_ms)
                        .expect("reveal collapse deadline");
                }
            }
            row.set_mode(OverflowMode::Show, 100.0);
            let mut t = 100.0;
            let hide_show_ms =
                config.timing.pill_anim * crate::row::HIDE_SHOW_EVAL_SPEED_FACTOR * 2.0;
            let mode_switch_ms =
                config.timing.appear_out_anim + config.timing.pill_anim + config.timing.appear_anim;
            let max_frames = (hide_show_ms.max(mode_switch_ms) / 1000.0 * config.timing.framerate)
                .ceil() as usize
                + 10;
            for _ in 0..max_frames {
                row.tick(t);
                if !row.is_animating() && !row.is_revealing() {
                    break;
                }
                let next = row.next_deadline_ms(t).expect("transition frame deadline");
                assert!(next > t, "stalled transition {position} {from:?}");
                t = next;
            }
            assert!(!row.is_animating(), "{position} {from:?}->show settled");
            let geometry = row.geometry().clone();
            let offsets = row.compute_offsets_for(&geometry, row.revealed);
            let expected: Vec<String> = config
                .applets
                .iter()
                .cloned()
                .chain(["overflow".to_string()])
                .collect();
            let mut painted: Vec<(f64, String)> = expected
                .iter()
                .map(|name| (offsets[name], name.clone()))
                .collect();
            painted.sort_by(|a, b| a.0.total_cmp(&b.0));
            let order: Vec<String> = painted.into_iter().map(|(_, name)| name).collect();
            assert_eq!(order, expected, "{position} {from:?}->show order");
            for name in &expected {
                let entry = row.entry(name).unwrap();
                assert!(!entry.hidden, "{position} {from:?}->show {name} visible");
                assert_eq!(entry.slot, offsets[name]);
                assert_eq!(entry.appear, 1.0);
            }
        }
    }
}

#[test]
fn mode_switches_override_rules_and_save_handled_by_host() {
    let mut row = fixture_row();
    row.set_mode(OverflowMode::Show, 0.0);
    assert!(!row.effective_hidden("volume"));
    assert!(!row.effective_hidden("wifi"));
    assert!(!row.entry("wifi").unwrap().hidden);
    row.set_mode(OverflowMode::Hide, 0.0);
    row.settle_animations();
    assert!(row.effective_hidden("wifi"));
    assert!(row.entry("wifi").unwrap().hidden);
    row.set_applet_deactivated("wifi", true);
    row.set_mode(OverflowMode::Show, 0.0);
    row.settle_animations();
    assert!(row.effective_hidden("wifi"));
}

#[test]
fn mode_change_animates_hidden_and_added_applets_to_final_layout() {
    let mut row = fixture_row();
    let icon = row.config().layout.icon_size;
    let volume_start = row.entry("volume").unwrap().slot;
    let wifi_start = row.entry("wifi").unwrap().slot;
    let overflow_start = row.entry("overflow").unwrap().slot;
    row.set_mode(OverflowMode::Show, 100.0);
    let show_targets = row.compute_offsets_for(&row.geometry.clone(), false);
    assert!(row.is_animating());
    assert!(row.next_deadline_ms(100.0).is_some());
    let volume = row.entry("volume").unwrap();
    assert!(!volume.hidden);
    assert!(!volume.suppressed);
    assert_eq!(volume.appear, 0.0);
    assert_eq!(volume.slot, show_targets["volume"]);

    row.tick(250.0);
    let volume = row.entry("volume").unwrap();
    assert_eq!(volume.appear, 0.0);
    assert_eq!(volume.slot, show_targets["volume"]);
    let wifi = row.entry("wifi").unwrap();
    let wifi_target = show_targets["wifi"];
    assert!(
        wifi.slot > wifi_start.min(wifi_target) && wifi.slot < wifi_start.max(wifi_target),
        "staying entry glides while added entries wait: slot={} start={} target={}",
        wifi.slot,
        wifi_start,
        wifi_target
    );

    row.tick(550.0);
    let volume = row.entry("volume").unwrap();
    assert!(volume.appear > 0.0 && volume.appear < 1.0);
    assert_eq!(volume.slot, show_targets["volume"]);

    row.tick(800.0);
    let volume = row.entry("volume").unwrap();
    assert!(!row.is_animating());
    assert!(!volume.suppressed);
    assert_eq!(volume.appear, 1.0);
    assert_eq!(volume.slot, show_targets["volume"]);
    assert!(row.next_deadline_ms(800.0).is_none());

    row.set_mode(OverflowMode::Hide, 1_000.0);
    let hide_targets = row.compute_offsets_for(&row.geometry.clone(), false);
    assert!(row.is_animating());
    let wifi = row.entry("wifi").unwrap();
    assert!(!wifi.hidden);
    assert!(wifi.suppressed);
    assert_eq!(wifi.appear, 1.0);
    assert_eq!(wifi.slot, show_targets["wifi"]);
    assert_eq!(
        row.entry("overflow").unwrap().slot,
        show_targets["overflow"]
    );
    row.tick(1_300.0);
    let wifi = row.entry("wifi").unwrap();
    assert!(wifi.appear > 0.0 && wifi.appear < 1.0);
    assert_eq!(wifi.slot, show_targets["wifi"]);
    assert_eq!(
        row.entry("overflow").unwrap().slot,
        show_targets["overflow"]
    );
    row.tick(1_750.0);
    assert!(row.entry("wifi").unwrap().hidden);
    let overflow = row.entry("overflow").unwrap();
    assert!(overflow.slot < show_targets["overflow"]);
    assert!(overflow.slot > hide_targets["overflow"]);
    row.tick(2_000.0);
    assert!(!row.is_animating());
    for name in ["performance", "battery", "volume", "wifi"] {
        let entry = row.entry(name).unwrap();
        assert!(entry.hidden, "{name} must park after fade out");
        assert_eq!(entry.appear, 0.0);
        assert_eq!(entry.slot, hide_targets[name]);
    }
    let overflow = row.entry("overflow").unwrap();
    assert!(!overflow.hidden);
    assert_eq!(overflow.appear, 1.0);
    assert!(row.next_deadline_ms(2_000.0).is_none());
    assert_eq!(
        row.target_band(icon).unwrap().1 - row.target_band(icon).unwrap().0,
        icon
    );

    row.set_mode(OverflowMode::Auto, 2_200.0);
    assert!(row.is_animating());
    assert!(row.entry("volume").unwrap().hidden);
    assert!(!row.entry("wifi").unwrap().hidden);
    assert!(!row.entry("wifi").unwrap().suppressed);
    assert_eq!(row.entry("wifi").unwrap().appear, 0.0);
    let auto_target = row.compute_offsets_for(&row.geometry.clone(), false)["wifi"];
    assert_eq!(row.entry("wifi").unwrap().slot, auto_target);
    row.tick(2_350.0);
    assert!(row.is_animating());
    assert!(row.entry("wifi").unwrap().appear == 0.0);
    row.tick(2_700.0);
    assert!(row.is_animating());
    let appear = row.entry("wifi").unwrap().appear;
    assert!(appear > 0.0 && appear < 1.0);
    row.tick(2_900.0);
    assert!(!row.is_animating());
    assert!(row.entry("volume").unwrap().hidden);
    assert!(!row.entry("wifi").unwrap().hidden);
    assert!(!row.entry("wifi").unwrap().suppressed);
    assert_eq!(row.entry("wifi").unwrap().appear, 1.0);
    let _ = (volume_start, overflow_start);
}

#[test]
fn mode_transitions_keep_painted_boxes_disjoint_and_match_settled_render() {
    let config = DockConfig::default();
    let icon = config.layout.icon_size;
    let hide_show_ms = config.timing.pill_anim * crate::row::HIDE_SHOW_EVAL_SPEED_FACTOR * 2.0;
    let mode_switch_ms =
        config.timing.appear_out_anim + config.timing.pill_anim + config.timing.appear_anim;
    let settle_limit_ms = hide_show_ms.max(mode_switch_ms) + 500.0;
    let modes = [OverflowMode::Show, OverflowMode::Hide, OverflowMode::Auto];
    for position in crate::layout::POSITIONS {
        for from in modes {
            for to in modes {
                let mut row = DockRow::with_applets(
                    config.clone(),
                    config.applets.clone(),
                    position,
                    from,
                    1440.0,
                    900.0,
                );
                row.initial_layout();
                row.settle_animations();
                row.set_mode(to, 0.0);
                let mut t = 0.0_f64;
                loop {
                    row.tick(t);
                    let occluder = row.hide_show_occluder_slot();
                    if let Some(slot) = occluder {
                        assert_eq!(
                            slot,
                            row.entry("overflow").unwrap().slot,
                            "{position} {from:?}->{to:?} t={t}: occluder tracks overflow"
                        );
                    }
                    let mut painted: Vec<(String, f64)> = row
                        .entries()
                        .iter()
                        .filter(|entry| !entry.hidden && entry.appear > 0.001)
                        .map(|entry| (entry.name.clone(), entry.slot))
                        .collect();
                    painted.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
                    for pair in painted.windows(2) {
                        if pair[1].1 < pair[0].1 + icon - 0.5 {
                            let overflow_pair = pair[0].0 == "overflow" || pair[1].0 == "overflow";
                            assert!(
                                overflow_pair && occluder.is_some(),
                                "{position} {from:?}->{to:?} t={t}: {} at {} overlaps {} at {} without crescent occlusion",
                                pair[0].0,
                                pair[0].1,
                                pair[1].0,
                                pair[1].1
                            );
                        }
                    }
                    let done = !row.is_animating();
                    if done {
                        break;
                    }
                    let deadline = row
                        .next_deadline_ms(t)
                        .expect("animating transition exposes a frame deadline");
                    assert!(deadline > t, "transition deadline must advance");
                    t = deadline;
                    assert!(t <= settle_limit_ms, "transition did not settle");
                }
                let settled = row.entries().to_vec();
                let final_offsets = row.compute_offsets_for(row.geometry(), row.revealed);
                let hidden = row.hidden_names();
                for entry in &settled {
                    assert_eq!(entry.slot, final_offsets[&entry.name]);
                    if entry.name != "overflow" && hidden.contains(&entry.name) {
                        assert!(entry.hidden);
                        assert_eq!(entry.appear, 0.0);
                    } else {
                        assert!(!entry.hidden);
                        assert_eq!(entry.appear, 1.0);
                        assert!(!entry.suppressed);
                    }
                }
            }
        }
    }
}

#[test]
fn mode_switch_during_reveal_settles_disjoint_without_crossing() {
    let config = DockConfig::default();
    let icon = config.layout.icon_size;
    let modes = [OverflowMode::Show, OverflowMode::Hide, OverflowMode::Auto];
    for position in crate::layout::POSITIONS {
        for from in modes {
            for to in modes {
                if from == to {
                    continue;
                }
                let mut row = DockRow::with_applets(
                    config.clone(),
                    config.applets.clone(),
                    position,
                    from,
                    1440.0,
                    900.0,
                );
                row.initial_layout();
                row.settle_animations();
                if row.begin_reveal(0.0) {
                    row.complete_session(0.0);
                }
                row.set_mode(to, 100.0);
                let mut t = 100.0_f64;
                loop {
                    row.tick(t);
                    let occluder = row.hide_show_occluder_slot();
                    if let Some(slot) = occluder {
                        assert_eq!(
                            slot,
                            row.entry("overflow").unwrap().slot,
                            "{position} {from:?}->{to:?} t={t}: occluder tracks overflow"
                        );
                    }
                    let mut painted: Vec<(String, f64)> = row
                        .entries()
                        .iter()
                        .filter(|entry| !entry.hidden && !entry.suppressed && entry.appear > 0.001)
                        .map(|entry| (entry.name.clone(), entry.slot))
                        .collect();
                    painted.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
                    for pair in painted.windows(2) {
                        if pair[1].1 < pair[0].1 + icon - 0.5 {
                            let overflow_pair = pair[0].0 == "overflow" || pair[1].0 == "overflow";
                            assert!(
                                overflow_pair && occluder.is_some(),
                                "{position} {from:?}->{to:?} t={t}: {} ({}) overlaps {} ({}) without crescent occlusion",
                                pair[0].0,
                                pair[0].1,
                                pair[1].0,
                                pair[1].1
                            );
                        }
                    }
                    if !row.is_animating()
                        && !row.is_revealing()
                        && row.collapse_deadline_ms.is_none()
                    {
                        break;
                    }
                    let next = row.next_deadline_ms(t).or(row.collapse_deadline_ms);
                    let Some(next) = next else { break };
                    assert!(next > t || t > 5_000.0, "stalled at {t}");
                    t = next;
                    assert!(t <= 5_000.0, "transition did not settle");
                }
                let offsets = row.compute_offsets_for(row.geometry(), row.revealed);
                let hidden = row.hidden_names();
                for entry in row.entries() {
                    assert!(
                        (entry.slot - offsets[&entry.name]).abs() < 0.5,
                        "{position} {from:?}->{to:?}: {} at {} expected {}",
                        entry.name,
                        entry.slot,
                        offsets[&entry.name]
                    );
                    if entry.name != "overflow" && hidden.contains(&entry.name) {
                        assert!(
                            entry.hidden,
                            "{position} {from:?}->{to:?}: {} not hidden",
                            entry.name
                        );
                    } else {
                        assert!(
                            !entry.hidden,
                            "{position} {from:?}->{to:?}: {} hidden",
                            entry.name
                        );
                        assert_eq!(entry.appear, 1.0);
                    }
                }
            }
        }
    }
}

#[test]
fn show_mode_during_reveal_ends_the_session_and_rehomes_fanout() {
    let mut row = fixture_row();
    row.begin_reveal(0.0);
    row.complete_session(0.0);
    assert!(row.is_revealed());
    let slot = row.entry("volume").unwrap().slot;
    row.set_mode(OverflowMode::Show, 100.0);
    assert!(!row.is_revealed());
    assert!(row.is_animating());
    assert!(row.pending_visible.is_empty());
    assert!(!row.entry("volume").unwrap().hidden);
    assert_eq!(row.entry("volume").unwrap().slot, slot);
    row.settle_animations();
    let offsets = row.compute_offsets_for(row.geometry(), row.revealed);
    assert_eq!(row.entry("volume").unwrap().slot, offsets["volume"]);
    assert_eq!(row.entry("overflow").unwrap().slot, offsets["overflow"]);
    assert_eq!(row.entry("volume").unwrap().appear, 1.0);
}

#[test]
fn deactivated_applets_never_fan_out_in_reveal() {
    let mut row = fixture_row();
    row.set_applet_deactivated("volume", true);
    row.begin_reveal(0.0);
    assert!(
        !row.hidden_names().contains(&"volume".to_string())
            || row.entry("volume").unwrap().slot == row.entry("overflow").unwrap().slot
    );
    assert!(row.entry("volume").unwrap().hidden);
}

#[test]
fn move_mode_drag_touch_uses_increments_and_pointer_uses_absolute() {
    let config = DockConfig::default();
    let mut row = row(config, "bottom-middle", OverflowMode::Auto);
    row.initial_layout();
    row.enter_move_mode(0.0);
    assert!(row.is_move_mode());
    assert!(row.entry("volume").is_none() || row.entry("volume").unwrap().hidden);
    assert!(!row.entry("overflow").unwrap().hidden);
    let start = row.free_margins();
    row.begin_move_drag(true, 0.0);
    row.update_move_drag(2.0, 1.0);
    assert!(!row.is_moving_drag());
    row.update_move_drag(20.0, 10.0);
    assert!(row.is_moving_drag());
    let after_touch = row.free_margins();
    assert_eq!(after_touch.0, start.0 + 20.0);
    assert_eq!(after_touch.1, start.1 - 10.0);
    row.update_move_drag(200.0, 10.0);
    let clamped = row.free_margins();
    assert_eq!(clamped.0, after_touch.0 + 64.0);

    let mut pointer = row;
    pointer.exit_move_mode();
    pointer.enter_move_mode(0.0);
    let base = pointer.free_margins();
    pointer.begin_move_drag(false, 0.0);
    pointer.update_move_drag(30.0, 20.0);
    let after = pointer.free_margins();
    assert_eq!(after.0, base.0 + 30.0);
    assert_eq!(after.1, base.1 - 20.0);
    pointer.update_move_drag(0.0, 0.0);
    assert_eq!(pointer.free_margins(), after);
}

#[test]
fn move_release_snaps_nearest_and_commit_reports_rebuild() {
    let config = DockConfig::default();
    let mut row = row(config, "bottom-middle", OverflowMode::Auto);
    row.initial_layout();
    row.enter_move_mode(0.0);
    let (start_x, start_y) = row.free_margins();
    row.begin_move_drag(false, 0.0);
    row.update_move_drag(0.0, -800.0);
    assert!(row.end_move_drag(0.0));
    let snapped = row.move_snap_pos().unwrap().to_string();
    assert_eq!(snapped, "top-middle");
    assert_eq!(row.free_margins().0, start_x);
    assert!(row.free_margins().1 > start_y);
    assert_eq!(row.commit_move(), RowAction::RebuildDock);
    assert!(!row.is_move_mode());
}

#[test]
fn move_timeout_exits_and_rebuild_reports_on_changed_position() {
    let config = DockConfig::default();
    let mut row = row(config, "bottom-middle", OverflowMode::Auto);
    row.initial_layout();
    row.enter_move_mode(0.0);
    let timeout = row.config().timing.move_mode_timeout;
    assert_eq!(row.tick(timeout - 1.0), RowAction::None);
    assert_eq!(row.tick(timeout), RowAction::ExitMoveMode);
    assert!(!row.is_move_mode());
}

#[test]
fn dock_visibility_ghosts_and_restores_effective_row() {
    let mut row = fixture_row();
    row.set_dock_visible(false, 0.0);
    assert!(row.is_ghosted());
    assert!(row.displayed_entries().is_empty());
    row.set_dock_visible(true, 100.0);
    assert!(!row.is_ghosted());
    assert!(!row.displayed_entries().is_empty());
    assert!(row.entry("volume").unwrap().hidden);
    assert!(!row.entry("wifi").unwrap().hidden);
}

#[test]
fn right_corner_dock_places_overflow_first_and_fans_inboard() {
    let config = DockConfig::default();
    let mut row = DockRow::with_applets(
        config,
        vec!["wifi".into(), "volume".into()],
        "bottom-right",
        OverflowMode::Auto,
        1440.0,
        900.0,
    );
    row.initial_layout();
    let visible = row.visible_names();
    assert_eq!(visible, vec!["wifi"]);
    let offsets = row.compute_offsets_for(row.geometry(), false);
    assert!(offsets["overflow"] < offsets["wifi"]);
    row.begin_reveal(0.0);
    let revealed = row.compute_offsets_for(row.geometry(), true);
    assert!(revealed["volume"] < revealed["overflow"]);
    assert!(revealed["wifi"] > revealed["overflow"]);
}

#[test]
fn move_mode_margin_resets_to_current_placement_after_screen_size_change() {
    let config = DockConfig::default();
    let mut row = DockRow::with_applets(
        config.clone(),
        vec!["volume".into(), "wifi".into()],
        "top-right",
        OverflowMode::Show,
        1440.0,
        900.0,
    );
    row.initial_layout();
    row.enter_move_mode(0.0);
    row.set_free_margins(200.0, 100.0);
    assert_eq!(row.free_margins(), (200.0, 100.0));
    row.set_screen_size(900.0, 1440.0);
    assert!(row.is_move_mode());
    assert_eq!(
        row.geometry().position,
        "top-right",
        "position stays user-set"
    );
    let geometry = row.geometry().clone();
    let centre = row.overflow_disc_centre_for(&geometry);
    let expected = row.free_margins_for_disc_centre(centre.0, centre.1);
    assert_eq!(row.free_margins(), expected);
    assert_ne!(
        row.free_margins(),
        (200.0, 100.0),
        "stale drag offset dropped"
    );
    row.exit_move_mode();
    let offsets = row.compute_offsets_for(&row.geometry().clone(), false);
    assert_eq!(row.entry("wifi").unwrap().slot, offsets["wifi"]);
    assert!(row.entry("wifi").unwrap().slot < 900.0);
}

#[test]
fn panel_open_defers_hide_until_close() {
    let mut row = fixture_row();
    row.set_panel_open("wifi", true);
    row.set_applet_hidden("wifi", true);
    assert!(!row.entry("wifi").unwrap().hidden);
    row.set_panel_open("wifi", false);
    assert!(row.entry("wifi").unwrap().hidden);
}

fn hide_show_row(applets: &[&str], position: &str) -> DockRow {
    let config = DockConfig::default();
    let mut row = DockRow::with_applets(
        config,
        applets.iter().map(|name| (*name).to_string()).collect(),
        position,
        OverflowMode::Hide,
        1440.0,
        900.0,
    );
    row.initial_layout();
    row.settle_animations();
    row.tick(1_000.0);
    row
}

fn show_final_offsets(
    applets: &[&str],
    position: &str,
    width: f64,
    height: f64,
) -> BTreeMap<String, f64> {
    let config = DockConfig::default();
    let mut fresh = DockRow::with_applets(
        config,
        applets.iter().map(|name| (*name).to_string()).collect(),
        position,
        OverflowMode::Show,
        width,
        height,
    );
    fresh.initial_layout();
    fresh.settle_animations();
    fresh.compute_offsets_for(fresh.geometry(), false)
}

#[test]
fn hide_to_show_grows_pill_a_then_sweeps_overflow_b_with_crescent_occlusion() {
    let config = DockConfig::default();
    let icon = config.layout.icon_size;
    let duration = config.timing.pill_anim * HIDE_SHOW_EVAL_SPEED_FACTOR;
    let applets = ["volume", "brightness", "workspaces", "wifi"];
    let mut row = hide_show_row(&applets, "bottom-middle");
    let hide_slot = row.entry("overflow").unwrap().slot;
    let hide_b_edge = hide_slot + icon;
    let finals = show_final_offsets(&applets, "bottom-middle", 1440.0, 900.0);
    let a_to = finals[applets[0]];
    let final_overflow = finals["overflow"];
    let final_b_edge = final_overflow + icon;
    assert!(a_to < hide_slot, "center hide pill grows toward a");

    row.set_mode(OverflowMode::Show, 1_000.0);
    assert_eq!(row.mode(), OverflowMode::Show);
    assert!(row.blocks_interaction());
    assert!(row.is_animating());
    assert!(row.hide_show_occluder_slot().is_none());
    assert_eq!(row.entry("overflow").unwrap().slot, hide_slot);
    assert_eq!(row.hide_show_pill_span(), Some((hide_slot, hide_b_edge)));
    for name in applets {
        assert!(
            row.entry(name).unwrap().hidden,
            "{name} hidden in grow phase"
        );
        assert_eq!(row.entry(name).unwrap().appear, 0.0);
    }

    row.tick(1_000.0 + duration / 2.0);
    let a_mid = hide_slot + (a_to - hide_slot) * ease_out_cubic(0.5);
    assert_close(row.entry("overflow").unwrap().slot, a_mid, "grow a slot");
    assert!(row.hide_show_occluder_slot().is_none());
    assert_eq!(
        row.hide_show_pill_span(),
        Some((a_mid, hide_b_edge)),
        "grow pill span keeps b-edge fixed"
    );
    for name in applets {
        assert!(row.entry(name).unwrap().hidden);
    }

    row.tick(1_000.0 + duration);
    let a_to_slot = row.entry("overflow").unwrap().slot;
    assert_eq!(a_to_slot, a_to);
    assert_eq!(row.hide_show_occluder_slot(), Some(a_to_slot));
    assert_eq!(row.hide_show_pill_span(), Some((a_to, hide_b_edge)));
    for name in applets {
        assert!(row.entry(name).unwrap().hidden);
    }

    row.tick(1_000.0 + duration + duration / 2.0);
    let s_mid = a_to + (final_overflow - a_to) * ease_out_quartic(0.5);
    assert_close(row.entry("overflow").unwrap().slot, s_mid, "sweep b slot");
    let overflow_slot = row.entry("overflow").unwrap().slot;
    assert_eq!(row.hide_show_occluder_slot(), Some(overflow_slot));
    let b_mid = (s_mid + icon).max(hide_b_edge).min(final_b_edge);
    assert_eq!(row.hide_show_pill_span(), Some((a_to, b_mid)));
    let mut revealed = Vec::new();
    for name in applets {
        let entry = row.entry(name).unwrap();
        if s_mid > finals[name] + 1e-9 {
            assert!(!entry.hidden, "{name} revealed as the disc passes");
            assert!(s_mid > entry.slot + 1e-9);
            assert_eq!(entry.appear, 1.0, "{name} reveals without fade");
            assert_eq!(entry.slot, finals[name], "{name} frozen at final slot");
            revealed.push(name.to_string());
        } else {
            assert!(entry.hidden, "{name} still hidden ahead of the disc");
        }
        assert!(
            entry.appear == 0.0 || entry.appear == 1.0,
            "{name} never fades during transition"
        );
    }
    assert!(!revealed.is_empty(), "mid sweep reveals passed applets");

    let mut t = 1_000.0 + duration + duration / 2.0;
    while row.is_animating() {
        let next = row.next_deadline_ms(t).expect("sweep frame deadline");
        assert!(next > t);
        t = next;
        row.tick(t);
    }
    assert!(!row.blocks_interaction());
    assert!(!row.is_hide_show_transitioning());
    assert_eq!(row.hide_show_occluder_slot(), None);
    assert_eq!(row.hide_show_pill_span(), None);
    assert_eq!(row.entry("overflow").unwrap().slot, final_overflow);
    for name in applets {
        let entry = row.entry(name).unwrap();
        assert!(!entry.hidden);
        assert_eq!(entry.appear, 1.0);
        assert_eq!(entry.slot, finals[name]);
    }
    assert!(row.next_deadline_ms(t).is_none());
}

#[test]
fn hide_to_show_zero_distance_phase_skip_and_start_end_alignment() {
    let config = DockConfig::default();
    let icon = config.layout.icon_size;
    let duration = config.timing.pill_anim * HIDE_SHOW_EVAL_SPEED_FACTOR;
    let applets = ["volume", "wifi"];

    // Start-aligned: hide pill already starts at a-edge-final, so phase 1 is skipped.
    let mut start = hide_show_row(&applets, "bottom-left");
    let hide_slot = start.entry("overflow").unwrap().slot;
    let finals = show_final_offsets(&applets, "bottom-left", 1440.0, 900.0);
    assert_eq!(
        hide_slot, finals[applets[0]],
        "start-aligned hide sits at a-edge"
    );
    start.set_mode(OverflowMode::Show, 1_000.0);
    assert_eq!(start.entry("overflow").unwrap().slot, hide_slot);
    assert_eq!(
        start.hide_show_pill_span(),
        Some((hide_slot, hide_slot + icon)),
        "start-aligned sweep starts at hide pill span"
    );
    start.tick(1_000.0 + duration / 2.0);
    let final_overflow = finals["overflow"];
    let expected = hide_slot + (final_overflow - hide_slot) * ease_out_quartic(0.5);
    assert_close(
        start.entry("overflow").unwrap().slot,
        expected,
        "start sweep mid",
    );
    start.tick(1_000.0 + duration);
    assert!(!start.is_animating());
    assert_eq!(start.entry("overflow").unwrap().slot, final_overflow);

    // End-aligned: literal fixed a/b sides make overflow traverse to a then back to b.
    let mut end = hide_show_row(&applets, "bottom-right");
    let hide_slot = end.entry("overflow").unwrap().slot;
    let finals = show_final_offsets(&applets, "bottom-right", 1440.0, 900.0);
    let a_to = finals[applets[0]];
    let final_overflow = finals["overflow"];
    let final_b = final_overflow + icon;
    assert_eq!(
        hide_slot, final_overflow,
        "end-aligned hide sits at final overflow slot"
    );
    assert!(a_to < hide_slot);
    end.set_mode(OverflowMode::Show, 1_000.0);
    assert_eq!(
        end.hide_show_pill_span(),
        Some((hide_slot, hide_slot + icon))
    );
    end.tick(1_000.0 + duration / 2.0);
    let a_mid = hide_slot + (a_to - hide_slot) * ease_out_cubic(0.5);
    assert_close(end.entry("overflow").unwrap().slot, a_mid, "end grow mid");
    assert_eq!(
        end.hide_show_pill_span(),
        Some((a_mid, final_b)),
        "end grow extends pill toward a"
    );
    end.tick(1_000.0 + duration);
    assert_eq!(end.entry("overflow").unwrap().slot, a_to);
    assert_eq!(end.hide_show_pill_span(), Some((a_to, final_b)));
    end.tick(1_000.0 + duration + duration / 2.0);
    let s_mid = a_to + (final_overflow - a_to) * ease_out_quartic(0.5);
    assert_close(end.entry("overflow").unwrap().slot, s_mid, "end sweep mid");
    assert_eq!(end.hide_show_pill_span(), Some((a_to, final_b)));
    end.tick(1_000.0 + 2.0 * duration);
    assert!(!end.is_animating());
    assert_eq!(end.entry("overflow").unwrap().slot, final_overflow);

    // All applets deactivated: no distance, transition settles immediately and unblocks.
    let mut empty = DockRow::with_applets(
        config,
        vec!["volume".into()],
        "bottom-middle",
        OverflowMode::Hide,
        1440.0,
        900.0,
    );
    empty.initial_layout();
    empty.settle_animations();
    empty.tick(1_000.0);
    empty.set_applet_deactivated("volume", true);
    empty.set_mode(OverflowMode::Show, 1_000.0);
    assert_eq!(empty.mode(), OverflowMode::Show);
    assert!(!empty.is_hide_show_transitioning());
    assert!(!empty.blocks_interaction());
    assert!(!empty.is_animating());
    assert_eq!(empty.hide_show_pill_span(), None);
    assert!(empty.next_deadline_ms(1_000.0).is_none());
}

#[test]
fn hide_to_show_reveals_in_order_under_occluding_disc_and_catches_up_b_edge() {
    let config = DockConfig::default();
    let icon = config.layout.icon_size;
    let applets: Vec<String> = config.applets.clone();
    let applet_refs: Vec<&str> = applets.iter().map(String::as_str).collect();
    let mut row = hide_show_row(&applet_refs, "bottom-middle");
    let hide_slot = row.entry("overflow").unwrap().slot;
    let hide_b_edge = hide_slot + icon;
    let finals = show_final_offsets(&applet_refs, "bottom-middle", 1440.0, 900.0);
    let final_b_edge = finals["overflow"] + icon;
    row.set_mode(OverflowMode::Show, 1_000.0);
    let mut t = 1_000.0;
    let mut seen: Vec<String> = Vec::new();
    let mut saw_fixed_b_edge = false;
    let mut saw_tracking_b_edge = false;
    let mut saw_blocked = row.blocks_interaction();
    let mut saw_occluder = false;
    loop {
        for entry in row.entries() {
            assert!(
                entry.appear == 0.0 || entry.appear == 1.0,
                "{} must not fade during hide->show: {}",
                entry.name,
                entry.appear
            );
        }
        let overflow = row.entry("overflow").unwrap();
        let occluder = row.hide_show_occluder_slot();
        if let Some(slot) = occluder {
            saw_occluder = true;
            assert_eq!(slot, overflow.slot, "occluder tracks overflow disc");
        }
        for name in &applets {
            let entry = row.entry(name).unwrap();
            if !entry.hidden && !seen.contains(name) {
                seen.push(name.clone());
            }
            if !entry.hidden {
                assert_eq!(entry.appear, 1.0);
                assert_eq!(entry.slot, finals[name]);
                if occluder.is_some() {
                    assert!(
                        overflow.slot > entry.slot + 1e-9,
                        "{} reveals only as the disc passes it",
                        entry.name
                    );
                }
            }
        }
        if let Some((a_edge, b_edge)) = row.hide_show_pill_span() {
            let expected_b = (overflow.slot + icon).max(hide_b_edge).min(final_b_edge);
            assert_close(b_edge, expected_b, "catch-up b-edge flush with overflow");
            assert!(a_edge <= b_edge);
            if b_edge == hide_b_edge && overflow.slot + icon < hide_b_edge {
                saw_fixed_b_edge = true;
            }
            if b_edge == overflow.slot + icon && b_edge > hide_b_edge {
                saw_tracking_b_edge = true;
            }
            let mut painted: Vec<(String, f64)> = row
                .entries()
                .iter()
                .filter(|entry| !entry.hidden && entry.appear > 0.001)
                .map(|entry| (entry.name.clone(), entry.slot))
                .collect();
            painted.sort_by(|left, right| left.1.total_cmp(&right.1).then(left.0.cmp(&right.0)));
            for pair in painted.windows(2) {
                if pair[1].1 < pair[0].1 + icon - 0.5 {
                    let overflow_pair = pair[0].0 == "overflow" || pair[1].0 == "overflow";
                    assert!(
                        overflow_pair && occluder.is_some(),
                        "{} overlaps {} at t={t} without crescent occlusion",
                        pair[0].0,
                        pair[1].0
                    );
                }
            }
        }
        if !row.is_animating() {
            break;
        }
        assert!(row.blocks_interaction(), "blocked during transition");
        saw_blocked = true;
        let next = row.next_deadline_ms(t).expect("transition frame deadline");
        assert!(next > t);
        t = next;
        row.tick(t);
    }
    assert!(saw_blocked);
    assert!(saw_occluder, "sweep exposes the crescent occluder");
    assert_eq!(row.hide_show_occluder_slot(), None);
    assert!(!row.blocks_interaction(), "unblocked on final flush frame");
    assert!(saw_fixed_b_edge, "b-edge stays fixed before catch-up");
    assert!(saw_tracking_b_edge, "b-edge tracks overflow after catch-up");
    assert_eq!(seen, applets, "reveals follow settled show order");
    assert_eq!(row.entry("overflow").unwrap().slot, finals["overflow"]);
    assert_eq!(final_b_edge, row.entry("overflow").unwrap().slot + icon);
}

#[test]
fn hide_to_show_excludes_deactivated_and_shows_auto_hidden_in_order() {
    let applets = ["volume", "wifi", "workspaces", "keyboard"];
    let mut row = hide_show_row(&applets, "bottom-middle");
    row.set_applet_deactivated("workspaces", true);
    row.set_applet_deactivated("keyboard", true);
    row.set_applet_hidden("wifi", true);
    row.settle_animations();
    row.tick(1_000.0);
    row.set_mode(OverflowMode::Show, 1_000.0);
    let mut t = 1_000.0;
    let mut seen = Vec::new();
    loop {
        for name in applets {
            let entry = row.entry(name).unwrap();
            if !entry.hidden && !seen.contains(&name.to_string()) {
                seen.push(name.to_string());
            }
        }
        if !row.is_animating() {
            break;
        }
        t = row.next_deadline_ms(t).expect("deadline");
        row.tick(t);
    }
    assert_eq!(seen, vec!["volume".to_string(), "wifi".to_string()]);
    for name in ["workspaces", "keyboard"] {
        assert!(row.entry(name).unwrap().hidden, "{name} stays deactivated");
        assert_eq!(row.entry(name).unwrap().appear, 0.0);
    }
    assert!(
        !row.entry("wifi").unwrap().hidden,
        "show overrides auto hidden"
    );
    assert_eq!(row.entry("wifi").unwrap().appear, 1.0);
}

#[test]
fn hide_to_show_blocks_hits_and_handles_orientation_and_interruptions() {
    let config = DockConfig::default();
    let icon = config.layout.icon_size;
    for position in crate::layout::POSITIONS {
        let applets = ["volume", "wifi", "workspaces"];
        let mut row = hide_show_row(&applets, position);
        let expected = show_final_offsets(&applets, position, 1440.0, 900.0);
        row.set_mode(OverflowMode::Show, 1_000.0);
        let mut t = 1_000.0;
        while row.is_animating() {
            let next = row.next_deadline_ms(t).expect("position deadline");
            t = next;
            row.tick(t);
        }
        for name in applets.iter().chain(["overflow"].iter()) {
            let name = *name;
            let entry = row.entry(name).unwrap();
            assert!(!entry.hidden, "{position} {name} visible");
            assert_eq!(entry.slot, expected[name], "{position} {name} final slot");
            assert_eq!(entry.appear, 1.0);
        }
        assert!(!row.blocks_interaction(), "{position} unblocked");
    }

    // Hit testing is suppressed throughout the transition and restored at the end.
    let mut row = hide_show_row(&["volume", "wifi"], "bottom-middle");
    row.set_mode(OverflowMode::Show, 1_000.0);
    let axes = crate::region::CaptureAxes::from_geometry(row.geometry());
    let mut router = crate::input::SurfaceRouter::new(axes);
    router.attach(&row, &config, 1_000.0);
    let overflow = row.entry("overflow").unwrap().clone();
    let point = |row_coord: f64| -> (f64, f64) {
        let grow_coord = if row.geometry().grow_axis == Axis::Y {
            if row.geometry().grow_dir < 0 {
                config.layout.pill_height - config.layout.icon_size / 2.0
            } else {
                config.layout.icon_size / 2.0
            }
        } else if row.geometry().grow_dir < 0 {
            config.layout.pill_height - config.layout.icon_size / 2.0
        } else {
            config.layout.icon_size / 2.0
        };
        match row.geometry().row_axis {
            Axis::X => (row_coord + icon / 2.0 - router.band_start, grow_coord),
            Axis::Y => (grow_coord, row_coord + icon / 2.0 - router.band_start),
        }
    };
    let (ox, oy) = point(overflow.slot);
    assert!(router.hit(&row, &config, ox, oy).is_none());
    let region = router.input_region(&row, &config);
    assert!(
        !region.is_empty(),
        "blocked pill absorbs input over painted span"
    );

    // Rotation/output resize interruption settles Show immediately and clears the block.
    row.tick(1_150.0);
    assert!(row.blocks_interaction());
    row.set_screen_size(900.0, 1440.0);
    assert!(!row.blocks_interaction());
    assert!(!row.is_hide_show_transitioning());
    assert_eq!(row.mode(), OverflowMode::Show);
    let expected = show_final_offsets(&["volume", "wifi"], "bottom-middle", 900.0, 1440.0);
    for name in ["volume", "wifi", "overflow"] {
        assert_eq!(row.entry(name).unwrap().slot, expected[name]);
        assert!(!row.entry(name).unwrap().hidden);
    }
    assert!(row.next_deadline_ms(1_150.0).is_none());

    // Deactivation and dock visibility interruptions also settle Show and clear the block.
    let mut row = hide_show_row(&["volume", "wifi"], "bottom-middle");
    row.set_mode(OverflowMode::Show, 1_000.0);
    row.tick(1_150.0);
    row.set_applet_deactivated("wifi", true);
    assert!(!row.blocks_interaction());
    assert_eq!(row.mode(), OverflowMode::Show);
    let mut t = 1_150.0;
    while row.is_animating() {
        t = row
            .next_deadline_ms(t)
            .expect("deactivation animation deadline");
        row.tick(t);
    }
    assert!(row.entry("wifi").unwrap().hidden);
    let mut row = hide_show_row(&["volume", "wifi"], "bottom-middle");
    row.set_mode(OverflowMode::Show, 1_000.0);
    row.tick(1_150.0);
    row.set_dock_visible(false, 1_150.0);
    assert!(!row.blocks_interaction());
    assert!(!row.is_hide_show_transitioning());
    assert_eq!(row.mode(), OverflowMode::Show);
    row.set_dock_visible(true, 1_200.0);
    assert!(!row.entry("volume").unwrap().hidden);
    let expected = show_final_offsets(&["volume", "wifi"], "bottom-middle", 1440.0, 900.0);
    assert_eq!(row.entry("overflow").unwrap().slot, expected["overflow"]);
}

#[test]
fn hide_to_show_waits_for_reveal_fan_settle_without_force_close() {
    let applets = ["volume", "wifi"];
    let mut row = hide_show_row(&applets, "bottom-middle");
    let hide_slot = row.entry("overflow").unwrap().slot;
    assert!(row.begin_reveal(1_000.0));
    row.complete_session(1_000.0);
    assert!(row.is_revealed());
    let fan_volume = row.entry("volume").unwrap().slot;
    assert_ne!(fan_volume, hide_slot);

    // Selecting Show while the reveal fan is open does not force it closed or block input.
    row.set_mode(OverflowMode::Show, 1_100.0);
    assert_eq!(row.mode(), OverflowMode::Hide);
    assert!(!row.blocks_interaction());
    assert!(!row.is_hide_show_transitioning());
    assert!(row.is_revealed());
    assert_eq!(row.entry("overflow").unwrap().slot, hide_slot);
    assert!(!row.entry("volume").unwrap().suppressed);

    // The normal overflow close path arms the idle collapse, then collapse settles.
    row.end_reveal(1_100.0);
    assert!(row.has_collapse_deadline());
    let collapse_start = row.next_deadline_ms(1_100.0).expect("collapse deadline");
    row.tick(collapse_start);
    assert!(row.is_animating(), "fan collapses normally");
    let mut t = collapse_start;
    while row.is_animating() {
        t = row.next_deadline_ms(t).expect("collapse frame deadline");
        row.tick(t);
    }
    assert!(!row.is_revealed());
    assert!(!row.is_revealing());

    // Once closed and settled, the transition starts and blocks input.
    let start = t + 1.0;
    row.set_mode(OverflowMode::Show, start);
    assert_eq!(row.mode(), OverflowMode::Show);
    assert!(row.blocks_interaction());
    assert!(row.is_hide_show_transitioning());
    let mut saw_growth = false;
    while row.is_animating() {
        t = row.next_deadline_ms(t).expect("hide->show frame deadline");
        row.tick(t);
        if row.hide_show_pill_span().is_some()
            && row.mode() == OverflowMode::Show
            && row.entry("volume").unwrap().hidden
        {
            saw_growth = true;
        }
        assert!(
            !(row.entry("volume").unwrap().suppressed && row.hide_show_pill_span().is_some()),
            "movement runs from the settled hide layout"
        );
    }
    assert!(saw_growth, "growth begins after normal collapse settles");
    assert!(!row.blocks_interaction());
    assert!(!row.entry("volume").unwrap().hidden);
    assert_eq!(row.entry("volume").unwrap().appear, 1.0);
}
