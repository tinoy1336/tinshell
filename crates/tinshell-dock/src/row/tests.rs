use super::*;
use crate::config::DockConfig;

fn row(config: DockConfig, position: &str, mode: OverflowMode) -> DockRow {
    DockRow::new(config, position, mode, 1440.0, 900.0)
}

fn ease_out_cubic(t: f64) -> f64 {
    1.0 - (1.0 - t).powi(3)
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
    assert_eq!(OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR, 2.0);
    let mut row = fixture_row();
    let pill_duration = row.config().timing.pill_anim;
    assert_eq!(pill_duration, 300.0);
    let duration = pill_duration * OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR;
    assert_eq!(duration, 600.0);
    row.tick(1_000.0);
    let geometry = row.geometry().clone();
    let revealed_offsets = row.compute_offsets_for(&geometry, true);
    let parked_offsets = row.compute_offsets_for(&geometry, false);
    let start_slot = row.entry("volume").unwrap().slot;
    let target = revealed_offsets["volume"];
    assert!((target - start_slot).abs() >= 0.5);
    assert!(row.begin_reveal(1_000.0));
    let volume = row.entry("volume").unwrap();
    assert!(!volume.hidden);
    assert_eq!(volume.slot, start_slot);
    assert!(row.transition_occluder_slot().is_some());
    row.tick(1_000.0 + duration / 2.0);
    let entry = row.entry("volume").unwrap();
    assert_close(
        entry.slot,
        start_slot + (target - start_slot) * ease_out_cubic(0.5),
        "reveal slot",
    );
    assert!(!entry.hidden);
    assert!(row.transition_occluder_slot().is_some());
    assert!(row.is_revealing());
    row.tick(1_000.0 + duration - 1.0);
    assert!(
        row.is_revealing(),
        "reveal ended before the slowed phase duration"
    );
    row.tick(1_000.0 + duration);
    assert!(!row.is_revealing());
    let volume = row.entry("volume").unwrap();
    assert!(!volume.hidden);
    assert_close(volume.slot, target, "reveal settled slot");
    let collapse_start = 10_000.0;
    row.collapse(collapse_start);
    assert!(row.is_revealing());
    let fan_slot = row.entry("volume").unwrap().slot;
    let park = parked_offsets["volume"];
    assert!((fan_slot - park).abs() >= 0.5);
    row.tick(collapse_start + duration / 2.0);
    let entry = row.entry("volume").unwrap();
    assert_close(
        entry.slot,
        fan_slot + (park - fan_slot) * ease_out_cubic(0.5),
        "collapse slot",
    );
    assert!(!entry.hidden);
    assert!(entry.suppressed);
    assert!(row.transition_occluder_slot().is_some());
    assert!(row.is_revealing());
    row.tick(collapse_start + duration - 1.0);
    assert!(
        row.is_revealing(),
        "collapse ended before the slowed phase duration"
    );
    assert_eq!(row.tick(collapse_start + duration), RowAction::Collapse);
    let entry = row.entry("volume").unwrap();
    assert!(entry.hidden);
    assert!(!entry.suppressed);
    assert_eq!(entry.slot, park);
    assert!(!row.is_revealing());
    assert!(row.next_deadline_ms(collapse_start + duration).is_none());
}

#[test]
fn auto_status_visibility_uses_overflow_applet_animation_both_directions() {
    let mut row = fixture_row();
    let duration = row.config().timing.pill_anim * OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR;
    row.tick(1_000.0);
    let geometry = row.geometry().clone();
    let before = row.compute_offsets_for(&geometry, false);
    let wifi_start = before["wifi"];
    let overflow_before = before["overflow"];
    row.set_applet_hidden("wifi", true);
    let after = row.compute_offsets_for(&geometry, false);
    let park = after["wifi"];
    let overflow_after = after["overflow"];
    assert!(row.is_overflow_transitioning());
    assert!(row.blocks_interaction());
    assert!(row.is_animating());
    assert!(!row.entry("wifi").unwrap().hidden);
    let stay = row
        .entries()
        .iter()
        .map(|entry| entry.name.clone())
        .find(|name| {
            name != "wifi"
                && name != "overflow"
                && before.contains_key(name)
                && !row.hidden_names().contains(name)
                && !row.entry(name).unwrap().hidden
                && (before[name] - after[name]).abs() >= 0.5
        })
        .expect("one staying applet migrates");

    // Returning to overflow runs the reverse sweep: the disc hides wifi as it
    // passes, then the pill shrinks and staying applets migrate together.
    row.tick(1_000.0 + duration / 2.0);
    let reverse_sweep = wifi_start + (overflow_before - wifi_start) * ease_out_cubic(0.5);
    assert_close(
        row.entry("overflow").unwrap().slot,
        reverse_sweep,
        "hide sweep",
    );
    assert_eq!(
        row.transition_occluder_slot(),
        Some(row.entry("overflow").unwrap().slot)
    );
    assert!(!row.entry("wifi").unwrap().hidden);
    row.tick(1_000.0 + duration);
    assert_close(
        row.entry("overflow").unwrap().slot,
        wifi_start,
        "hide sweep end",
    );
    assert!(row.entry("wifi").unwrap().hidden);
    row.tick(1_000.0 + duration + duration / 2.0);
    let ease = ease_out_quartic(0.5);
    assert_close(
        row.entry(&stay).unwrap().slot,
        after[&stay] + (before[&stay] - after[&stay]) * ease,
        "hide migration",
    );
    assert_close(
        row.entry("overflow").unwrap().slot,
        overflow_after + (wifi_start - overflow_after) * ease,
        "hide overflow return",
    );
    row.tick(1_000.0 + 2.0 * duration);
    assert!(!row.is_overflow_transitioning());
    assert!(!row.is_animating());
    assert!(!row.blocks_interaction());
    assert!(row.entry("wifi").unwrap().hidden);
    assert_eq!(row.entry("wifi").unwrap().slot, park);
    assert!(row.next_deadline_ms(1_000.0 + 2.0 * duration).is_none());

    // Leaving overflow runs the forward growth and cubic reveal sweep.
    let t0 = 1_000.0 + 2.0 * duration + 1_000.0;
    row.tick(t0);
    row.set_applet_hidden("wifi", false);
    assert!(row.is_overflow_transitioning());
    assert!(row.blocks_interaction());
    assert!(row.is_animating());
    assert!(row.entry("wifi").unwrap().hidden);
    row.tick(t0 + duration / 2.0);
    assert_close(
        row.entry(&stay).unwrap().slot,
        after[&stay] + (before[&stay] - after[&stay]) * ease,
        "unhide migration",
    );
    assert_close(
        row.entry("overflow").unwrap().slot,
        overflow_after + (wifi_start - overflow_after) * ease,
        "unhide overflow a move",
    );
    assert!(row.entry("wifi").unwrap().hidden);
    row.tick(t0 + duration);
    assert_close(
        row.entry("overflow").unwrap().slot,
        wifi_start,
        "unhide reaches empty slot",
    );
    assert!(row.entry("wifi").unwrap().hidden);
    row.tick(t0 + duration + duration / 2.0);
    let swept = wifi_start + (overflow_before - wifi_start) * ease_out_cubic(0.5);
    assert_close(row.entry("overflow").unwrap().slot, swept, "unhide sweep");
    assert_eq!(
        row.transition_occluder_slot(),
        Some(row.entry("overflow").unwrap().slot)
    );
    let wifi = row.entry("wifi").unwrap();
    assert!(!wifi.hidden);
    assert_eq!(wifi.slot, wifi_start);
    row.tick(t0 + 2.0 * duration);
    assert!(!row.is_overflow_transitioning());
    assert!(!row.blocks_interaction());
    assert!(!row.is_animating());
    assert_eq!(row.entry("wifi").unwrap().slot, wifi_start);
    assert!(!row.entry("wifi").unwrap().hidden);
    assert!(!row.has_collapse_deadline());
    assert!(row.next_deadline_ms(t0 + 2.0 * duration).is_none());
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
    let collapse_ms = overflow_eval_duration_ms(row.config().timing.appear_anim);
    assert_eq!(row.tick(deadline + collapse_ms), RowAction::Collapse);
    row.complete_session(deadline + collapse_ms);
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
                config.timing.pill_anim * crate::row::OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR * 2.0;
            let mode_switch_ms =
                config.timing.appear_out_anim + config.timing.pill_anim + config.timing.appear_anim;
            let max_frames = (hide_show_ms.max(mode_switch_ms) / 1000.0 * config.timing.framerate)
                .ceil() as usize
                + 40;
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
    let duration = row.config().timing.pill_anim * OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR;
    let wifi_start = row.entry("wifi").unwrap().slot;
    let overflow_start = row.entry("overflow").unwrap().slot;
    row.set_mode(OverflowMode::Show, 100.0);
    let show_targets = row.compute_offsets_for(&row.geometry.clone(), false);
    assert!(row.is_overflow_transitioning());
    assert!(row.blocks_interaction());
    assert!(row.next_deadline_ms(100.0).is_some());
    let volume = row.entry("volume").unwrap();
    assert!(volume.hidden);
    assert_eq!(volume.slot, show_targets["volume"]);

    let sweep_from = show_targets["battery"];
    row.tick(100.0 + duration / 2.0);
    let eased = ease_out_quartic(0.5);
    assert_close(
        row.entry("wifi").unwrap().slot,
        wifi_start + (show_targets["wifi"] - wifi_start) * eased,
        "migrating applet slot",
    );
    assert_close(
        row.entry("overflow").unwrap().slot,
        overflow_start + (sweep_from - overflow_start) * eased,
        "overflow a move",
    );
    assert!(row.entry("volume").unwrap().hidden);
    row.tick(100.0 + duration);
    assert_close(
        row.entry("overflow").unwrap().slot,
        sweep_from,
        "overflow reaches a-most empty slot",
    );
    assert!(row.entry("volume").unwrap().hidden);
    row.tick(100.0 + duration + duration / 2.0);
    let swept = sweep_from + (show_targets["overflow"] - sweep_from) * ease_out_cubic(0.5);
    assert_close(
        row.entry("overflow").unwrap().slot,
        swept,
        "overflow cubic b sweep",
    );
    assert_eq!(
        row.transition_occluder_slot(),
        Some(row.entry("overflow").unwrap().slot)
    );
    row.tick(100.0 + 2.0 * duration);
    assert!(!row.is_animating());
    assert!(!row.is_overflow_transitioning());
    assert!(!row.blocks_interaction());
    for name in &row.config().applets.clone() {
        let entry = row.entry(name).unwrap();
        assert!(!entry.hidden, "{name} visible in show");
        assert_eq!(entry.slot, show_targets[name]);
    }
    assert_eq!(
        row.entry("overflow").unwrap().slot,
        show_targets["overflow"]
    );
    assert!(row.next_deadline_ms(100.0 + 2.0 * duration).is_none());

    let hide_start = 100.0 + 2.0 * duration + 100.0;
    row.set_mode(OverflowMode::Hide, hide_start);
    let hide_targets = row.compute_offsets_for(&row.geometry.clone(), false);
    assert!(row.is_animating());
    assert!(row.is_overflow_transitioning());
    let wifi = row.entry("wifi").unwrap();
    assert!(!wifi.hidden);
    assert!(!wifi.suppressed);
    assert_eq!(wifi.slot, show_targets["wifi"]);
    assert_eq!(
        row.entry("overflow").unwrap().slot,
        show_targets["overflow"]
    );
    assert_eq!(
        row.transition_occluder_slot(),
        None,
        "settled target frame starts unmasked"
    );

    // Reverse sweep moves applets back toward overflow while the disc sweeps.
    let sweep_from = show_targets[&row.config().applets[0]];
    row.tick(hide_start + duration / 2.0);
    let reverse_sweep = sweep_from + (show_targets["overflow"] - sweep_from) * ease_out_cubic(0.5);
    assert_close(
        row.entry("overflow").unwrap().slot,
        reverse_sweep,
        "reverse sweep slot",
    );
    assert_eq!(
        row.transition_occluder_slot(),
        Some(row.entry("overflow").unwrap().slot)
    );
    row.tick(hide_start + duration);
    assert_close(
        row.entry("overflow").unwrap().slot,
        sweep_from,
        "reverse sweep boundary",
    );
    for name in &row.config().applets.clone() {
        assert!(row.entry(name).unwrap().hidden, "{name} hidden after sweep");
    }
    row.tick(hide_start + duration + duration / 2.0);
    let grow_mid =
        hide_targets["overflow"] + (sweep_from - hide_targets["overflow"]) * ease_out_quartic(0.5);
    assert_close(
        row.entry("overflow").unwrap().slot,
        grow_mid,
        "reverse grow slot",
    );
    assert_eq!(
        row.transition_pill_span(),
        Some((grow_mid, hide_targets["overflow"] + icon))
    );
    row.tick(hide_start + 2.0 * duration);
    assert!(!row.is_animating());
    assert!(!row.is_overflow_transitioning());
    for name in ["performance", "battery", "volume", "wifi"] {
        let entry = row.entry(name).unwrap();
        assert!(entry.hidden, "{name} must park in hide");
        assert_eq!(entry.slot, hide_targets[name]);
    }
    let overflow = row.entry("overflow").unwrap();
    assert!(!overflow.hidden);
    assert!(row.next_deadline_ms(hide_start + 2.0 * duration).is_none());

    // Hide -> Auto reveals only the auto-visible subset with swapped curves.
    let auto_start = hide_start + 2.0 * duration + 100.0;
    row.set_mode(OverflowMode::Auto, auto_start);
    assert!(row.is_animating());
    assert!(row.is_overflow_transitioning());
    assert!(row.entry("volume").unwrap().hidden);
    assert!(row.entry("wifi").unwrap().hidden);
    let auto_targets = row.compute_offsets_for(&row.geometry.clone(), false);
    let auto_visible = row.visible_names();
    assert!(!auto_visible.contains(&"volume".to_string()));
    let a_to = auto_targets[&auto_visible[0]];
    row.tick(auto_start + duration / 2.0);
    let grow_a =
        hide_targets["overflow"] + (a_to - hide_targets["overflow"]) * ease_out_quartic(0.5);
    assert_close(
        row.entry("overflow").unwrap().slot,
        grow_a,
        "hide->auto grow slot",
    );
    row.tick(auto_start + duration);
    assert_eq!(row.entry("overflow").unwrap().slot, a_to);
    assert!(row.entry("wifi").unwrap().hidden);
    row.tick(auto_start + duration + duration / 2.0);
    let auto_sweep = a_to + (auto_targets["overflow"] - a_to) * ease_out_cubic(0.5);
    assert_close(
        row.entry("overflow").unwrap().slot,
        auto_sweep,
        "hide->auto sweep slot",
    );
    assert_eq!(
        row.transition_occluder_slot(),
        Some(row.entry("overflow").unwrap().slot)
    );
    assert!(row.entry("volume").unwrap().hidden);
    row.tick(auto_start + 2.0 * duration);
    assert!(!row.is_animating());
    assert!(!row.is_overflow_transitioning());
    assert!(row.entry("volume").unwrap().hidden);
    for name in &auto_visible {
        let entry = row.entry(name).unwrap();
        assert!(!entry.hidden, "{name} visible in auto");
        assert_eq!(entry.slot, auto_targets[name]);
    }
}

#[test]
fn mode_transitions_keep_overflow_occlusion_and_match_settled_render() {
    let config = DockConfig::default();
    let icon = config.layout.icon_size;
    let hide_show_ms =
        config.timing.pill_anim * crate::row::OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR * 2.0;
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
                    let occluder = row.transition_occluder_slot();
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
                        .filter(|entry| !entry.hidden)
                        .map(|entry| (entry.name.clone(), entry.slot))
                        .collect();
                    painted.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
                    for pair in painted.windows(2) {
                        if pair[1].1 < pair[0].1 + icon - 0.5 {
                            let overflow_pair = pair[0].0 == "overflow" || pair[1].0 == "overflow";
                            assert!(
                                !overflow_pair || occluder.is_some(),
                                "{position} {from:?}->{to:?} t={t}: {} at {} overlaps overflow {} at {} without crescent occlusion",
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
                    } else {
                        assert!(!entry.hidden);
                        assert!(!entry.suppressed);
                    }
                }
            }
        }
    }
}

#[test]
fn mode_switch_during_reveal_settles_with_overflow_occlusion() {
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
                let mut t = 100.0_f64;
                if row.is_revealed() {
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
                    t = collapse_t + 100.0;
                }
                row.set_mode(to, t);
                let settle_limit_ms = t
                    + config.timing.pill_anim
                        * crate::row::OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR
                        * 2.0
                    + 1_000.0;
                loop {
                    row.tick(t);
                    let occluder = row.transition_occluder_slot();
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
                        .filter(|entry| !entry.hidden && !entry.suppressed)
                        .map(|entry| (entry.name.clone(), entry.slot))
                        .collect();
                    painted.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
                    for pair in painted.windows(2) {
                        if pair[1].1 < pair[0].1 + icon - 0.5 {
                            let overflow_pair = pair[0].0 == "overflow" || pair[1].0 == "overflow";
                            assert!(
                                !overflow_pair || occluder.is_some(),
                                "{position} {from:?}->{to:?} t={t}: {} ({}) overlaps overflow {} ({}) without crescent occlusion",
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
                    assert!(next > t || t > settle_limit_ms, "stalled at {t}");
                    t = next;
                    assert!(t <= settle_limit_ms, "transition did not settle");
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
                    }
                }
            }
        }
    }
}

#[test]
fn show_mode_during_reveal_waits_for_overflow_close_before_transition() {
    let mut row = fixture_row();
    row.begin_reveal(0.0);
    row.complete_session(0.0);
    assert!(row.is_revealed());
    let slot = row.entry("volume").unwrap().slot;
    row.set_mode(OverflowMode::Show, 100.0);
    assert_eq!(row.mode(), OverflowMode::Auto);
    assert!(row.is_revealed());
    assert!(!row.is_animating());
    assert!(!row.blocks_interaction());
    assert!(!row.is_overflow_transitioning());
    assert!(!row.entry("volume").unwrap().hidden);
    assert_eq!(row.entry("volume").unwrap().slot, slot);

    row.end_reveal(100.0);
    let mut t = 100.0;
    while row.is_animating() || row.is_revealed() {
        t = row
            .next_deadline_ms(t)
            .or(row.collapse_deadline_ms)
            .expect("collapse deadline");
        row.tick(t);
    }
    let start = t + 10.0;
    row.set_mode(OverflowMode::Show, start);
    assert_eq!(row.mode(), OverflowMode::Show);
    assert!(row.is_overflow_transitioning());
    assert!(row.blocks_interaction());
    let duration = row.config().timing.pill_anim * OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR;
    row.tick(start + 2.0 * duration);
    assert!(!row.is_overflow_transitioning());
    assert!(!row.blocks_interaction());
    let offsets = row.compute_offsets_for(row.geometry(), row.revealed);
    assert!(!row.entry("volume").unwrap().hidden);
    assert_eq!(row.entry("volume").unwrap().slot, offsets["volume"]);
    assert_eq!(row.entry("overflow").unwrap().slot, offsets["overflow"]);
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
fn move_mode_disc_centres_follow_each_dock_anchor() {
    let config = DockConfig::default();
    let expected = [
        ("bottom-middle", (720.0, 875.0)),
        ("bottom-left", (25.0, 875.0)),
        ("bottom-right", (1415.0, 875.0)),
        ("top-middle", (720.0, 25.0)),
        ("top-left", (25.0, 25.0)),
        ("top-right", (1415.0, 25.0)),
        ("left-middle", (25.0, 450.0)),
        ("left-top", (25.0, 25.0)),
        ("left-bottom", (25.0, 875.0)),
        ("right-middle", (1415.0, 450.0)),
        ("right-top", (1415.0, 25.0)),
        ("right-bottom", (1415.0, 875.0)),
    ];
    for mode in [OverflowMode::Hide, OverflowMode::Show, OverflowMode::Auto] {
        for (position, centre) in expected {
            let mut row = DockRow::new(config.clone(), position, mode, 1440.0, 900.0);
            row.initial_layout();
            row.enter_move_mode(0.0);
            assert_eq!(
                row.overflow_disc_centre_live(),
                centre,
                "{position} in {mode:?}"
            );
        }
    }
}

#[test]
fn move_mode_same_corner_toggles_dock_orientation() {
    let config = DockConfig::default();
    let mut row = DockRow::new(
        config.clone(),
        "top-right",
        OverflowMode::Show,
        1440.0,
        900.0,
    );
    row.initial_layout();
    row.enter_move_mode(0.0);
    assert_eq!(row.nearest_dock_point(1415.0, 25.0).0, "right-top");
    assert_eq!(row.commit_move(), RowAction::RebuildDock);
    assert_eq!(row.move_snap_pos(), Some("right-top"));

    let mut row = DockRow::new(
        config.clone(),
        "right-top",
        OverflowMode::Show,
        1440.0,
        900.0,
    );
    row.initial_layout();
    row.enter_move_mode(0.0);
    assert_eq!(row.nearest_dock_point(1415.0, 25.0).0, "top-right");
    assert_eq!(row.commit_move(), RowAction::RebuildDock);
    assert_eq!(row.move_snap_pos(), Some("top-right"));

    let mut row = DockRow::new(config, "bottom-middle", OverflowMode::Show, 1440.0, 900.0);
    row.initial_layout();
    row.enter_move_mode(0.0);
    assert_eq!(row.nearest_dock_point(1415.0, 25.0).0, "top-right");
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
    let duration = config.timing.pill_anim * OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR;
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
    assert!(row.transition_occluder_slot().is_none());
    assert_eq!(row.entry("overflow").unwrap().slot, hide_slot);
    assert_eq!(row.transition_pill_span(), Some((hide_slot, hide_b_edge)));
    for name in applets {
        assert!(
            row.entry(name).unwrap().hidden,
            "{name} hidden in grow phase"
        );
    }

    row.tick(1_000.0 + duration / 2.0);
    let a_mid = hide_slot + (a_to - hide_slot) * ease_out_quartic(0.5);
    assert_close(row.entry("overflow").unwrap().slot, a_mid, "grow a slot");
    assert!(row.transition_occluder_slot().is_none());
    assert_eq!(
        row.transition_pill_span(),
        Some((a_mid, hide_b_edge)),
        "grow pill span keeps b-edge fixed"
    );
    for name in applets {
        assert!(row.entry(name).unwrap().hidden);
    }

    row.tick(1_000.0 + duration);
    let a_to_slot = row.entry("overflow").unwrap().slot;
    assert_eq!(a_to_slot, a_to);
    assert_eq!(row.transition_occluder_slot(), Some(a_to_slot));
    assert_eq!(row.transition_pill_span(), Some((a_to, hide_b_edge)));
    for name in applets {
        assert!(row.entry(name).unwrap().hidden);
    }

    row.tick(1_000.0 + duration + duration / 2.0);
    let s_mid = a_to + (final_overflow - a_to) * ease_out_cubic(0.5);
    assert_close(row.entry("overflow").unwrap().slot, s_mid, "sweep b slot");
    let overflow_slot = row.entry("overflow").unwrap().slot;
    assert_eq!(row.transition_occluder_slot(), Some(overflow_slot));
    let b_mid = (s_mid + icon).max(hide_b_edge).min(final_b_edge);
    assert_eq!(row.transition_pill_span(), Some((a_to, b_mid)));
    for name in applets {
        let entry = row.entry(name).unwrap();
        assert_eq!(entry.slot, finals[name], "{name} stays at its final slot");
        let revealed = s_mid > finals[name] + 1e-9;
        assert_eq!(entry.hidden, !revealed, "{name} eclipse reveal state");
    }

    let mut t = 1_000.0 + duration + duration / 2.0;
    while row.is_animating() {
        let next = row.next_deadline_ms(t).expect("sweep frame deadline");
        assert!(next > t);
        t = next;
        row.tick(t);
    }
    assert!(!row.blocks_interaction());
    assert!(!row.is_overflow_transitioning());
    assert_eq!(row.transition_occluder_slot(), None);
    assert_eq!(row.transition_pill_span(), None);
    assert_eq!(row.entry("overflow").unwrap().slot, final_overflow);
    for name in applets {
        let entry = row.entry(name).unwrap();
        assert!(!entry.hidden);
        assert_eq!(entry.slot, finals[name]);
    }
    assert!(row.next_deadline_ms(t).is_none());
}

#[test]
fn hide_to_show_zero_distance_phase_skip_and_start_end_alignment() {
    let config = DockConfig::default();
    let icon = config.layout.icon_size;
    let duration = config.timing.pill_anim * OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR;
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
        start.transition_pill_span(),
        Some((hide_slot, hide_slot + icon)),
        "start-aligned sweep starts at hide pill span"
    );
    start.tick(1_000.0 + duration / 2.0);
    let final_overflow = finals["overflow"];
    let expected = hide_slot + (final_overflow - hide_slot) * ease_out_cubic(0.5);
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
        end.transition_pill_span(),
        Some((hide_slot, hide_slot + icon))
    );
    end.tick(1_000.0 + duration / 2.0);
    let a_mid = hide_slot + (a_to - hide_slot) * ease_out_quartic(0.5);
    assert_close(end.entry("overflow").unwrap().slot, a_mid, "end grow mid");
    assert_eq!(
        end.transition_pill_span(),
        Some((a_mid, final_b)),
        "end grow extends pill toward a"
    );
    end.tick(1_000.0 + duration);
    assert_eq!(end.entry("overflow").unwrap().slot, a_to);
    assert_eq!(end.transition_pill_span(), Some((a_to, final_b)));
    end.tick(1_000.0 + duration + duration / 2.0);
    let s_mid = a_to + (final_overflow - a_to) * ease_out_cubic(0.5);
    assert_close(end.entry("overflow").unwrap().slot, s_mid, "end sweep mid");
    assert_eq!(end.transition_pill_span(), Some((a_to, final_b)));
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
    assert!(!empty.is_overflow_transitioning());
    assert!(!empty.blocks_interaction());
    assert!(!empty.is_animating());
    assert_eq!(empty.transition_pill_span(), None);
    assert!(empty.next_deadline_ms(1_000.0).is_none());
}

#[test]
fn hide_to_show_reveals_stationary_applets_under_occluding_disc_and_catches_up_b_edge() {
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
    let mut saw_expansion = false;
    let mut saw_partial_reveal = false;
    let mut saw_fixed_b_edge = false;
    let mut saw_tracking_b_edge = false;
    let mut saw_blocked = row.blocks_interaction();
    let mut saw_occluder = false;
    loop {
        let overflow = row.entry("overflow").unwrap();
        let occluder = row.transition_occluder_slot();
        if let Some(slot) = occluder {
            saw_occluder = true;
            assert_eq!(slot, overflow.slot, "occluder tracks overflow disc");
        }
        let visible: Vec<&String> = applets
            .iter()
            .filter(|name| !row.entry(name).unwrap().hidden)
            .collect();
        for name in &applets {
            let entry = row.entry(name).unwrap();
            assert_eq!(
                entry.slot, finals[name],
                "{} stays still at its final slot",
                entry.name
            );
            if let Some(disc) = occluder {
                let revealed = disc > finals[name] + 1e-9;
                assert_eq!(
                    entry.hidden, !revealed,
                    "{} is revealed once the disc passes it",
                    entry.name
                );
            } else if row.is_overflow_transitioning() {
                assert!(
                    entry.hidden,
                    "{} stays parked during the grow phase",
                    entry.name
                );
            } else {
                assert!(!entry.hidden, "{} settled visible", entry.name);
            }
        }
        if !visible.is_empty() {
            saw_expansion = true;
        }
        if !visible.is_empty() && visible.len() < applets.len() {
            saw_partial_reveal = true;
        }
        if let Some((a_edge, b_edge)) = row.transition_pill_span() {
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
                .filter(|entry| !entry.hidden)
                .map(|entry| (entry.name.clone(), entry.slot))
                .collect();
            painted.sort_by(|left, right| left.1.total_cmp(&right.1).then(left.0.cmp(&right.0)));
            for pair in painted.windows(2) {
                if pair[1].1 < pair[0].1 + icon - 0.5 {
                    let overflow_pair = pair[0].0 == "overflow" || pair[1].0 == "overflow";
                    assert!(
                        !overflow_pair || occluder.is_some(),
                        "{} overlaps overflow {} at t={t} without crescent occlusion",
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
    assert_eq!(row.transition_occluder_slot(), None);
    assert!(!row.blocks_interaction(), "unblocked on final flush frame");
    assert!(saw_fixed_b_edge, "b-edge stays fixed before catch-up");
    assert!(saw_tracking_b_edge, "b-edge tracks overflow after catch-up");
    assert!(saw_expansion, "overflowed applets reveal during the sweep");
    assert!(
        saw_partial_reveal,
        "stationary applets reveal one by one as the disc passes"
    );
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
    }
    assert!(
        !row.entry("wifi").unwrap().hidden,
        "show overrides auto hidden"
    );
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
    assert!(!row.is_overflow_transitioning());
    assert_eq!(row.mode(), OverflowMode::Show);
    let expected = show_final_offsets(&["volume", "wifi"], "bottom-middle", 900.0, 1440.0);
    for name in ["volume", "wifi", "overflow"] {
        assert_eq!(row.entry(name).unwrap().slot, expected[name]);
        assert!(!row.entry(name).unwrap().hidden);
    }
    assert!(row.next_deadline_ms(1_150.0).is_none());

    // Deactivation settles Show before starting the applet's hide transition.
    let mut row = hide_show_row(&["volume", "wifi"], "bottom-middle");
    row.set_mode(OverflowMode::Show, 1_000.0);
    row.tick(1_150.0);
    row.set_applet_deactivated("wifi", true);
    assert_eq!(row.mode(), OverflowMode::Show);
    assert!(row.is_overflow_transitioning());
    assert!(row.blocks_interaction());
    let mut t = 1_150.0;
    while row.is_animating() {
        t = row
            .next_deadline_ms(t)
            .expect("deactivation animation deadline");
        row.tick(t);
    }
    assert!(!row.blocks_interaction());
    assert!(row.entry("wifi").unwrap().hidden);
    let mut row = hide_show_row(&["volume", "wifi"], "bottom-middle");
    row.set_mode(OverflowMode::Show, 1_000.0);
    row.tick(1_150.0);
    row.set_dock_visible(false, 1_150.0);
    assert!(!row.blocks_interaction());
    assert!(!row.is_overflow_transitioning());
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
    assert!(!row.is_overflow_transitioning());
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
    assert!(row.is_overflow_transitioning());
    let mut saw_growth = false;
    while row.is_animating() {
        t = row.next_deadline_ms(t).expect("hide->show frame deadline");
        row.tick(t);
        if row.transition_pill_span().is_some()
            && row.mode() == OverflowMode::Show
            && row.entry("volume").unwrap().hidden
        {
            saw_growth = true;
        }
        assert!(
            !(row.entry("volume").unwrap().suppressed && row.transition_pill_span().is_some()),
            "movement runs from the settled hide layout"
        );
    }
    assert!(saw_growth, "growth begins after normal collapse settles");
    assert!(!row.blocks_interaction());
    assert!(!row.entry("volume").unwrap().hidden);
}

fn auto_subset_row(position: &str, mode: OverflowMode) -> DockRow {
    let config = DockConfig::default();
    let applets = [
        "performance",
        "volume",
        "wifi",
        "workspaces",
        "media",
        "battery",
    ];
    let mut row = DockRow::with_applets(
        config,
        applets.iter().map(|name| (*name).to_string()).collect(),
        position,
        mode,
        1440.0,
        900.0,
    );
    row.set_applet_hidden("wifi", true);
    row.set_applet_deactivated("media", true);
    row.initial_layout();
    row.settle_animations();
    row.tick(1_000.0);
    row
}

#[test]
fn hide_to_auto_reveals_only_auto_subset_with_swapped_curves() {
    let icon = DockConfig::default().layout.icon_size;
    let duration = DockConfig::default().timing.pill_anim * OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR;
    for position in ["bottom-middle", "bottom-left", "right-middle"] {
        let mut row = auto_subset_row(position, OverflowMode::Hide);
        let hide_slot = row.entry("overflow").unwrap().slot;
        let hide_b_edge = hide_slot + icon;
        row.set_mode(OverflowMode::Auto, 1_000.0);
        assert_eq!(row.mode(), OverflowMode::Auto);
        assert!(
            row.is_overflow_transitioning(),
            "{position}: transition runs"
        );
        let visible = row.visible_names();
        assert_eq!(
            visible,
            vec!["performance".to_string(), "workspaces".to_string()],
            "{position}: auto subset excludes dial, auto-hidden and deactivated applets"
        );
        let target = row.compute_offsets_for(row.geometry(), false);
        let final_overflow = target["overflow"];
        let final_a = visible
            .iter()
            .map(|name| target[name])
            .fold(final_overflow, f64::min);
        let final_b = visible
            .iter()
            .map(|name| target[name] + icon)
            .fold(final_overflow + icon, f64::max);
        let a_to = final_a;
        let sweep_from = if final_overflow < target[&visible[0]] && !visible.is_empty() {
            final_b - icon
        } else {
            final_a
        };
        let grow_dur = if (a_to - hide_slot).abs() >= 0.5 {
            duration
        } else {
            0.0
        };
        let sweep_dur = if (final_overflow - sweep_from).abs() >= 0.5 {
            duration
        } else {
            0.0
        };
        assert!(sweep_dur > 0.0, "{position}: sweep has motion");
        for excluded in ["volume", "wifi", "media", "battery"] {
            let entry = row.entry(excluded).unwrap();
            assert!(entry.hidden, "{position}: {excluded} hidden at start");
        }
        if grow_dur > 0.0 {
            row.tick(1_000.0 + duration / 2.0);
            let ease = ease_out_quartic(0.5);
            let a_mid = hide_slot + (a_to - hide_slot) * ease;
            let overflow_mid = hide_slot + (sweep_from - hide_slot) * ease;
            assert_close(
                row.entry("overflow").unwrap().slot,
                overflow_mid,
                &format!("{position}: grow overflow"),
            );
            assert_eq!(
                row.transition_pill_span(),
                Some((a_mid, hide_b_edge)),
                "{position}: grow pill span"
            );
            assert_eq!(row.transition_occluder_slot(), None);
            for name in &visible {
                assert!(
                    row.entry(name).unwrap().hidden,
                    "{position}: {name} hidden in grow"
                );
            }
            row.tick(1_000.0 + duration);
        }
        let sweep_start = 1_000.0 + grow_dur;
        row.tick(sweep_start + duration / 2.0);
        let swept = sweep_from + (final_overflow - sweep_from) * ease_out_cubic(0.5);
        assert_close(
            row.entry("overflow").unwrap().slot,
            swept,
            &format!("{position}: sweep overflow"),
        );
        assert_eq!(
            row.transition_occluder_slot(),
            Some(swept),
            "{position}: eclipse occluder tracks overflow"
        );
        let b_edge = (swept + icon).max(hide_b_edge).min(final_b);
        assert_eq!(
            row.transition_pill_span(),
            Some((a_to, b_edge)),
            "{position}: sweep pill span"
        );
        for name in &visible {
            let entry = row.entry(name).unwrap();
            let expected = if final_overflow < target[&visible[0]] {
                swept < target[name] - 1e-9
            } else {
                swept > target[name] + 1e-9
            };
            assert_eq!(
                !entry.hidden, expected,
                "{position}: {name} reveal follows the disc"
            );
        }
        for excluded in ["volume", "wifi", "media", "battery"] {
            let entry = row.entry(excluded).unwrap();
            assert!(entry.hidden, "{position}: {excluded} stays hidden");
        }
        row.tick(1_000.0 + grow_dur + sweep_dur);
        assert!(!row.blocks_interaction());
        assert!(!row.is_overflow_transitioning());
        assert!(!row.is_animating());
        assert_eq!(row.transition_occluder_slot(), None);
        assert_eq!(row.transition_pill_span(), None);
        assert!(
            row.next_deadline_ms(1_000.0 + grow_dur + sweep_dur)
                .is_none()
        );
        for name in &visible {
            let entry = row.entry(name).unwrap();
            assert!(!entry.hidden, "{position}: {name} settled visible");
            assert_eq!(entry.slot, target[name]);
        }
        for excluded in ["volume", "wifi", "media", "battery"] {
            let entry = row.entry(excluded).unwrap();
            assert!(entry.hidden, "{position}: {excluded} settled hidden");
        }
    }
}

fn assert_transition_state_matches(left: &DockRow, right: &DockRow, label: &str) {
    assert_eq!(
        left.entries().len(),
        right.entries().len(),
        "{label}: entries"
    );
    for (a, b) in left.entries().iter().zip(right.entries()) {
        assert_eq!(a.name, b.name, "{label}: name order");
        assert!(
            (a.slot - b.slot).abs() <= 1e-6,
            "{label}: {} slot {} != {}",
            a.name,
            a.slot,
            b.slot
        );
        assert_eq!(a.hidden, b.hidden, "{label}: {} hidden", a.name);
        assert_eq!(a.suppressed, b.suppressed, "{label}: {} suppressed", a.name);
    }
    match (left.transition_pill_span(), right.transition_pill_span()) {
        (Some((la, lb)), Some((ra, rb))) => {
            assert!(
                (la - ra).abs() <= 1e-6 && (lb - rb).abs() <= 1e-6,
                "{label}: pill span"
            );
        }
        (None, None) => {}
        (a, b) => panic!("{label}: pill span mismatch {a:?} vs {b:?}"),
    }
    match (
        left.transition_occluder_slot(),
        right.transition_occluder_slot(),
    ) {
        (Some(l), Some(r)) => {
            assert!((l - r).abs() <= 1e-6, "{label}: occluder {l} != {r}");
        }
        (None, None) => {}
        (a, b) => panic!("{label}: occluder mismatch {a:?} vs {b:?}"),
    }
}

#[test]
fn reverse_transitions_match_forward_frames_with_swapped_curves() {
    let duration = DockConfig::default().timing.pill_anim * OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR;
    let total = 2.0 * duration;
    let fractions = [0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875];
    for target_mode in [OverflowMode::Show, OverflowMode::Auto] {
        for position in ["bottom-middle", "right-middle"] {
            let mut saw_occluder = false;
            let mut saw_visible = false;
            let mut saw_hidden = false;
            for fraction in fractions {
                let elapsed = total * fraction;
                let mut forward = auto_subset_row(position, OverflowMode::Hide);
                forward.set_mode(target_mode, 1_000.0);
                forward.tick(1_000.0 + (total - elapsed));
                let mut reverse = auto_subset_row(position, target_mode);
                reverse.set_mode(OverflowMode::Hide, 1_000.0);
                reverse.tick(1_000.0 + elapsed);
                let label = format!("{target_mode:?} {position} fraction={fraction}");
                assert_transition_state_matches(&forward, &reverse, &label);
                assert_eq!(
                    reverse.mode(),
                    OverflowMode::Hide,
                    "{label}: reverse reports hide mode"
                );
                if forward.transition_occluder_slot().is_some() {
                    saw_occluder = true;
                }
                for entry in forward.entries() {
                    if entry.name == "overflow" {
                        continue;
                    }
                    if !entry.hidden {
                        saw_visible = true;
                    } else if entry.name != "volume"
                        && entry.name != "battery"
                        && entry.name != "wifi"
                        && entry.name != "media"
                    {
                        saw_hidden = true;
                    }
                }
            }
            assert!(saw_occluder, "{target_mode:?} {position}: sweep occluder");
            assert!(saw_visible, "{target_mode:?} {position}: revealed applet");
            assert!(
                saw_hidden,
                "{target_mode:?} {position}: hidden applet in sweep"
            );

            let mut forward = auto_subset_row(position, OverflowMode::Hide);
            forward.set_mode(target_mode, 1_000.0);
            forward.tick(1_000.0 + total);
            assert!(
                !forward.is_animating(),
                "{target_mode:?} {position}: forward settled"
            );
            assert!(!forward.blocks_interaction());
            assert_eq!(forward.transition_occluder_slot(), None);
            assert_eq!(forward.transition_pill_span(), None);
            assert!(forward.next_deadline_ms(1_000.0 + total).is_none());
            assert_eq!(forward.mode(), target_mode);

            let mut reverse = auto_subset_row(position, target_mode);
            reverse.set_mode(OverflowMode::Hide, 1_000.0);
            reverse.tick(1_000.0 + total);
            assert!(
                !reverse.is_animating(),
                "{target_mode:?} {position}: reverse settled"
            );
            assert!(!reverse.blocks_interaction());
            assert_eq!(reverse.transition_occluder_slot(), None);
            assert_eq!(reverse.transition_pill_span(), None);
            assert!(reverse.next_deadline_ms(1_000.0 + total).is_none());
            assert_eq!(reverse.mode(), OverflowMode::Hide);
            let offsets = reverse.compute_offsets_for(reverse.geometry(), false);
            for entry in reverse.entries() {
                assert_eq!(entry.slot, offsets[&entry.name]);
                if entry.name == "overflow" {
                    assert!(!entry.hidden);
                } else {
                    assert!(entry.hidden, "{} hidden in hide", entry.name);
                }
            }
        }
    }
}

#[test]
fn end_aligned_auto_hide_sweep_keeps_pill_edge_flush_with_overflow() {
    let icon = DockConfig::default().layout.icon_size;
    let probe = auto_subset_row("bottom-right", OverflowMode::Auto);
    let visible = probe.visible_names();
    let auto_targets = probe.compute_offsets_for(probe.geometry(), false);
    let auto_overflow = auto_targets["overflow"];
    let auto_b = visible
        .iter()
        .map(|name| auto_targets[name] + icon)
        .fold(auto_overflow + icon, f64::max);
    let hide_slot = auto_subset_row("bottom-right", OverflowMode::Hide)
        .entry("overflow")
        .unwrap()
        .slot;
    assert_close(hide_slot, auto_b - icon, "hide slot at auto b-edge");
    assert!(
        auto_overflow < hide_slot,
        "end-aligned auto places overflow at the leading edge"
    );

    let mut reverse = auto_subset_row("bottom-right", OverflowMode::Auto);
    reverse.set_mode(OverflowMode::Hide, 1_000.0);
    let mut t = 1_000.0;
    loop {
        if !reverse.is_animating() {
            assert_eq!(reverse.transition_pill_span(), None);
            break;
        }
        let span = reverse.transition_pill_span().expect("reverse sweep span");
        let disc = reverse.entry("overflow").unwrap().slot;
        assert_close(span.0, disc, "reverse pill edge flush with overflow");
        assert_close(span.1, auto_b, "reverse pill b-edge fixed");
        t = reverse.next_deadline_ms(t).expect("reverse frame");
        reverse.tick(t);
    }
    assert_eq!(reverse.entry("overflow").unwrap().slot, hide_slot);
    for name in &visible {
        assert!(reverse.entry(name).unwrap().hidden);
    }

    let mut forward = auto_subset_row("bottom-right", OverflowMode::Hide);
    forward.set_mode(OverflowMode::Auto, 1_000.0);
    let mut t = 1_000.0;
    let mut saw_revealed = false;
    loop {
        if !forward.is_animating() {
            assert_eq!(forward.transition_pill_span(), None);
            break;
        }
        let span = forward.transition_pill_span().expect("forward sweep span");
        let disc = forward.entry("overflow").unwrap().slot;
        assert_close(span.0, disc, "forward pill edge flush with overflow");
        assert_close(span.1, auto_b, "forward pill b-edge fixed");
        if visible
            .iter()
            .any(|name| !forward.entry(name).unwrap().hidden)
        {
            saw_revealed = true;
        }
        t = forward.next_deadline_ms(t).expect("forward frame");
        forward.tick(t);
    }
    assert!(saw_revealed, "forward sweep reveals applets under the disc");
    assert_eq!(forward.entry("overflow").unwrap().slot, auto_overflow);
    for name in &visible {
        let entry = forward.entry(name).unwrap();
        assert!(!entry.hidden);
        assert_eq!(entry.slot, auto_targets[name]);
    }
}

fn pill_edges(offsets: &BTreeMap<String, f64>, icon: f64) -> (f64, f64) {
    let start = offsets.values().copied().fold(f64::INFINITY, f64::min);
    let end = offsets
        .values()
        .map(|slot| *slot + icon)
        .fold(f64::NEG_INFINITY, f64::max);
    (start, end)
}

#[test]
fn auto_to_show_grows_both_edges_symmetrically_and_eases_cubic_sweep() {
    let config = DockConfig::default();
    let icon = config.layout.icon_size;
    let duration = config.timing.pill_anim * OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR;
    let row_setup = auto_subset_row("bottom-middle", OverflowMode::Auto);
    let before = row_setup.compute_offsets_for(row_setup.geometry(), false);
    let show_probe = auto_subset_row("bottom-middle", OverflowMode::Show);
    let after = show_probe.compute_offsets_for(show_probe.geometry(), false);
    let (start_a, start_b) = pill_edges(&before, icon);
    let (final_a, final_b) = pill_edges(&after, icon);
    let step = icon + config.layout.spacing;
    assert_close(start_a - final_a, 1.5 * step, "a-edge growth");
    assert_close(final_b - start_b, 1.5 * step, "b-edge growth");
    assert_close((start_a - final_a) - (final_b - start_b), 0.0, "symmetry");
    let hidden_active: Vec<String> = ["volume", "wifi", "battery"]
        .iter()
        .map(|name| (*name).to_string())
        .collect();
    let visible_before: Vec<String> = row_setup.visible_names();
    let visible_after: Vec<String> = show_probe.visible_names();
    let sweep_from = hidden_active
        .iter()
        .map(|name| after[name])
        .min_by(|a, b| a.total_cmp(b))
        .expect("a-most empty slot");
    assert_eq!(sweep_from, after["volume"], "a-most empty slot");
    let overflow_from = before["overflow"];
    let final_overflow = after["overflow"];
    assert!(
        sweep_from < overflow_from,
        "overflow travels in the a-direction"
    );
    assert!(
        final_overflow > sweep_from,
        "sweep travels in the b-direction"
    );

    let mut row = row_setup;
    row.tick(1_000.0);
    row.set_mode(OverflowMode::Show, 1_000.0);
    assert!(row.is_overflow_transitioning());
    assert!(row.blocks_interaction());
    assert_eq!(row.mode(), OverflowMode::Show);
    assert_eq!(row.transition_pill_span(), Some((start_a, start_b)));
    for name in &hidden_active {
        assert!(row.entry(name).unwrap().hidden, "{name} starts hidden");
    }
    let mut previous: BTreeMap<String, f64> = before.clone();
    let mut previous_edges = (start_a, start_b);
    for fraction in [0.125, 0.25, 0.5, 0.75, 0.875] {
        row.tick(1_000.0 + duration * fraction);
        let eased = ease_out_quartic(fraction);
        let a_edge = start_a + (final_a - start_a) * eased;
        let b_edge = start_b + (final_b - start_b) * eased;
        assert_eq!(row.transition_pill_span(), Some((a_edge, b_edge)));
        assert_close(
            row.entry("overflow").unwrap().slot,
            overflow_from + (sweep_from - overflow_from) * eased,
            "overflow a move",
        );
        for name in &visible_before {
            let entry = row.entry(name).unwrap();
            assert!(!entry.hidden, "{name} stays visible");
            let expected = before[name] + (after[name] - before[name]) * eased;
            assert_close(entry.slot, expected, "migrating slot");
            assert!(
                entry.slot >= a_edge - 1e-6 && entry.slot + icon <= b_edge + 1e-6,
                "{name} stays inside expanding pill"
            );
        }
        let max_move = visible_before
            .iter()
            .map(|name| (row.entry(name).unwrap().slot - previous[name]).abs())
            .fold(0.0_f64, f64::max);
        let edge_move = (a_edge - previous_edges.0)
            .abs()
            .max((b_edge - previous_edges.1).abs());
        assert!(
            max_move <= edge_move + 1e-6,
            "applets must not outpace expansion: move={max_move} edge={edge_move}"
        );
        for name in &hidden_active {
            let entry = row.entry(name).unwrap();
            assert!(entry.hidden);
            assert_eq!(entry.slot, after[name], "{name} waits at its final slot");
        }
        previous = row
            .entries()
            .iter()
            .map(|entry| (entry.name.clone(), entry.slot))
            .collect();
        previous_edges = (a_edge, b_edge);
    }
    row.tick(1_000.0 + duration);
    assert_eq!(row.transition_pill_span(), Some((final_a, final_b)));
    assert_eq!(row.entry("overflow").unwrap().slot, sweep_from);
    for name in &visible_before {
        assert_close(
            row.entry(name).unwrap().slot,
            after[name],
            "grow settles with pill",
        );
    }
    for name in &hidden_active {
        assert!(row.entry(name).unwrap().hidden);
    }
    assert_eq!(row.transition_occluder_slot(), Some(sweep_from));

    for fraction in [0.05, 0.15, 0.3, 0.5, 0.7, 0.9, 0.99] {
        row.tick(1_000.0 + duration + duration * fraction);
        let eased = ease_out_cubic(fraction);
        let s = sweep_from + (final_overflow - sweep_from) * eased;
        assert_close(row.entry("overflow").unwrap().slot, s, "cubic sweep");
        assert_eq!(row.transition_occluder_slot(), Some(s));
        assert_eq!(row.transition_pill_span(), Some((final_a, final_b)));
        for name in &hidden_active {
            let entry = row.entry(name).unwrap();
            assert_eq!(
                entry.slot, after[name],
                "{name} stays still at its final slot at {fraction}"
            );
            let revealed = s > after[name] + 1e-9;
            assert_eq!(entry.hidden, !revealed, "{name} reveal state at {fraction}");
        }
        for name in &visible_before {
            let entry = row.entry(name).unwrap();
            assert!(!entry.hidden);
            assert_eq!(entry.slot, after[name]);
        }
    }
    row.tick(1_000.0 + 2.0 * duration);
    assert!(!row.is_animating());
    assert!(!row.blocks_interaction());
    assert_eq!(row.transition_occluder_slot(), None);
    assert_eq!(row.transition_pill_span(), None);
    assert!(row.next_deadline_ms(1_000.0 + 2.0 * duration).is_none());
    for name in visible_after {
        let entry = row.entry(&name).unwrap();
        assert!(!entry.hidden, "{name} settled visible");
        assert_eq!(entry.slot, after[&name]);
    }
    assert!(row.entry("media").unwrap().hidden);
}

#[test]
fn auto_to_show_expands_empty_edges_away_from_staying_applet() {
    let config = DockConfig::default();
    let icon = config.layout.icon_size;
    let step = icon + config.layout.spacing;
    let duration = config.timing.pill_anim * OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR;
    let applets = ["battery", "wifi", "volume"];
    let mut row = DockRow::with_applets(
        config,
        applets.iter().map(|name| (*name).to_string()).collect(),
        "bottom-middle",
        OverflowMode::Auto,
        1440.0,
        900.0,
    );
    row.initial_layout();
    row.settle_animations();
    row.tick(1_000.0);
    let wifi_auto = row.entry("wifi").unwrap().slot;
    let mut show = DockRow::with_applets(
        DockConfig::default(),
        applets.iter().map(|name| (*name).to_string()).collect(),
        "bottom-middle",
        OverflowMode::Show,
        1440.0,
        900.0,
    );
    show.initial_layout();
    let target = show.compute_offsets_for(show.geometry(), false);
    assert_close(target["wifi"], wifi_auto, "staying applet keeps its slot");
    row.set_mode(OverflowMode::Show, 1_000.0);
    row.tick(1_000.0 + duration / 2.0);
    let (a_edge, b_edge) = row.transition_pill_span().expect("growing span");
    assert!(a_edge < wifi_auto - icon * 0.9, "a-edge expands empty");
    assert!(
        b_edge > wifi_auto + icon + icon * 0.9,
        "b-edge expands empty"
    );
    assert_eq!(row.entry("wifi").unwrap().slot, wifi_auto);
    assert!(row.entry("battery").unwrap().hidden);
    assert!(row.entry("volume").unwrap().hidden);
    row.tick(1_000.0 + duration);
    assert_close(
        row.transition_pill_span().unwrap().0,
        target["battery"],
        "a-edge targets hidden slot",
    );
    assert_close(
        row.entry("overflow").unwrap().slot,
        target["battery"],
        "overflow stops at a-most empty slot",
    );
    assert_close(
        row.transition_pill_span().unwrap().0 + step,
        wifi_auto,
        "slot0 reserved for battery",
    );
    row.tick(1_000.0 + 2.0 * duration);
    assert!(!row.entry("battery").unwrap().hidden);
    assert!(!row.entry("volume").unwrap().hidden);
    assert_eq!(row.entry("battery").unwrap().slot, target["battery"]);
    assert_eq!(row.entry("volume").unwrap().slot, target["volume"]);
    assert_eq!(row.entry("overflow").unwrap().slot, target["overflow"]);
    let (final_a, final_b) = pill_edges(&target, icon);
    assert!(!row.is_animating());
    assert_eq!(final_a, target["battery"]);
    assert_eq!(final_b, target["overflow"] + icon);
}

#[test]
fn auto_show_reverse_frames_match_forward_across_positions_and_rotation() {
    let config = DockConfig::default();
    let duration = config.timing.pill_anim * OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR;
    let total = 2.0 * duration;
    let fractions = [0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875];
    for position in crate::layout::POSITIONS {
        for fraction in fractions {
            let elapsed = total * fraction;
            let mut forward = auto_subset_row(position, OverflowMode::Auto);
            forward.set_mode(OverflowMode::Show, 1_000.0);
            forward.tick(1_000.0 + (total - elapsed));
            let mut reverse = auto_subset_row(position, OverflowMode::Show);
            reverse.set_mode(OverflowMode::Auto, 1_000.0);
            reverse.tick(1_000.0 + elapsed);
            let label = format!("{position} fraction={fraction}");
            assert_transition_state_matches(&forward, &reverse, &label);
            assert_eq!(reverse.mode(), OverflowMode::Auto);
        }
        let mut forward = auto_subset_row(position, OverflowMode::Auto);
        let target = auto_subset_row(position, OverflowMode::Show);
        let target_offsets = target.compute_offsets_for(target.geometry(), false);
        forward.set_mode(OverflowMode::Show, 1_000.0);
        let mut t = 1_000.0;
        while forward.is_animating() {
            t = forward.next_deadline_ms(t).expect("deadline");
            forward.tick(t);
            assert!(t < 1_000.0 + total + 1_000.0);
        }
        assert!(!forward.blocks_interaction());
        assert_eq!(forward.transition_pill_span(), None);
        assert_eq!(forward.transition_occluder_slot(), None);
        assert!(forward.next_deadline_ms(t).is_none());
        for entry in forward.entries() {
            assert_eq!(entry.slot, target_offsets[&entry.name]);
            if entry.name == "media" {
                assert!(entry.hidden);
            } else {
                assert!(!entry.hidden);
            }
        }
    }

    // A runtime screen rotation interrupts and settles to the target layout.
    let mut rotated = auto_subset_row("bottom-middle", OverflowMode::Auto);
    rotated.set_mode(OverflowMode::Show, 1_000.0);
    rotated.tick(1_000.0 + duration / 4.0);
    assert!(rotated.blocks_interaction());
    rotated.set_screen_size(900.0, 1440.0);
    assert!(!rotated.is_animating());
    assert!(!rotated.blocks_interaction());
    assert_eq!(rotated.mode(), OverflowMode::Show);
    let offsets = rotated.compute_offsets_for(rotated.geometry(), false);
    for entry in rotated.entries() {
        assert_eq!(entry.slot, offsets[&entry.name]);
        if entry.name == "media" {
            assert!(entry.hidden);
        } else {
            assert!(!entry.hidden);
        }
    }
    assert!(rotated.next_deadline_ms(1_000.0 + duration / 4.0).is_none());
}

#[test]
fn multiple_auto_applet_leaves_and_returns_stay_still_under_eclipse() {
    let mut row = fixture_row();
    let duration = row.config().timing.pill_anim * OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR;
    row.tick(1_000.0);
    let geometry = row.geometry().clone();
    let before = row.compute_offsets_for(&geometry, false);
    let removed = ["wifi", "bluetooth"];
    let removed_slots: Vec<(String, f64)> = removed
        .iter()
        .map(|name| ((*name).to_string(), before[*name]))
        .collect();
    for name in removed {
        assert!(!row.entry(name).unwrap().hidden);
    }
    row.set_applet_hidden("wifi", true);
    row.set_applet_hidden("bluetooth", true);
    let after = row.compute_offsets_for(&geometry, false);
    assert!(row.is_overflow_transitioning());
    assert!(row.blocks_interaction());
    assert_eq!(row.mode(), OverflowMode::Auto);
    let mut t = 1_000.0;
    let mut saw_occluder = false;
    let mut saw_partial_hide = false;
    while row.is_animating() {
        t = row.next_deadline_ms(t).expect("leave deadline");
        row.tick(t);
        if row.transition_occluder_slot().is_some() {
            saw_occluder = true;
        }
        if !row.is_overflow_transitioning() {
            for name in removed {
                assert!(row.entry(name).unwrap().hidden);
            }
            continue;
        }
        if !row.transition_sweep_active() {
            for name in removed {
                assert!(
                    row.entry(name).unwrap().hidden,
                    "{name} stays hidden during the shrink phase"
                );
            }
            continue;
        }
        let overflow_slot = row
            .transition_occluder_slot()
            .unwrap_or_else(|| row.entry("overflow").unwrap().slot);
        let mut visible_count = 0;
        for (name, slot) in &removed_slots {
            let entry = row.entry(name).unwrap();
            assert_close(
                entry.slot,
                *slot,
                &format!("{name} stays still at its visible slot while leaving"),
            );
            let revealed = overflow_slot > *slot + 1e-9;
            assert_eq!(entry.hidden, !revealed, "{name} hides as disc passes");
            if revealed {
                visible_count += 1;
            }
        }
        if visible_count > 0 && visible_count < removed.len() {
            saw_partial_hide = true;
        }
    }
    assert!(saw_occluder, "leave sweep uses eclipse occluder");
    assert!(
        saw_partial_hide,
        "multiple leaving applets vanish one by one, never bunched"
    );
    assert!(!row.blocks_interaction());
    for name in removed {
        assert!(row.entry(name).unwrap().hidden);
        assert_eq!(row.entry(name).unwrap().slot, after[name]);
    }
    assert!(row.next_deadline_ms(t).is_none());

    let t0 = t + 1_000.0;
    row.tick(t0);
    row.set_applet_hidden("wifi", false);
    row.set_applet_hidden("bluetooth", false);
    assert!(row.is_overflow_transitioning());
    assert!(row.blocks_interaction());
    for name in removed {
        assert!(row.entry(name).unwrap().hidden);
        assert_eq!(
            row.entry(name).unwrap().slot,
            before[name],
            "{name} waits stationary at its final slot"
        );
    }
    let mut seen = BTreeSet::new();
    let mut t = t0;
    let mut saw_occluder = false;
    let mut saw_partial_reveal = false;
    while row.is_animating() {
        t = row.next_deadline_ms(t).expect("return deadline");
        row.tick(t);
        if row.transition_occluder_slot().is_some() {
            saw_occluder = true;
        }
        if !row.is_overflow_transitioning() {
            for (name, slot) in &removed_slots {
                let entry = row.entry(name).unwrap();
                assert_close(entry.slot, *slot, "settled applet slot");
                assert!(!entry.hidden);
            }
            continue;
        }
        if !row.transition_sweep_active() {
            for (name, slot) in &removed_slots {
                let entry = row.entry(name).unwrap();
                assert_close(
                    entry.slot,
                    *slot,
                    &format!("{name} stays still during the grow phase"),
                );
                assert!(entry.hidden);
            }
            continue;
        }
        let overflow_slot = row
            .transition_occluder_slot()
            .unwrap_or_else(|| row.entry("overflow").unwrap().slot);
        let mut visible_count = 0;
        for (name, slot) in &removed_slots {
            let entry = row.entry(name).unwrap();
            assert_close(
                entry.slot,
                *slot,
                &format!("{name} stays still at its final slot while returning"),
            );
            let revealed = overflow_slot > *slot + 1e-9;
            assert_eq!(entry.hidden, !revealed, "{name} reveals as disc passes");
            if revealed {
                seen.insert(name.to_string());
                visible_count += 1;
            }
        }
        if visible_count > 0 && visible_count < removed.len() {
            saw_partial_reveal = true;
        }
        for pair in removed_slots.windows(2) {
            assert!(
                (pair[0].1 - pair[1].1).abs() > 0.5,
                "returning applets never share a bunch slot"
            );
        }
    }
    assert!(saw_occluder, "return sweep uses eclipse occluder");
    assert!(
        saw_partial_reveal,
        "multiple returning applets emerge one by one, never bunched"
    );
    assert_eq!(seen.len(), 2, "both applets reveal under the disc");
    assert!(!row.is_overflow_transitioning());
    assert!(!row.blocks_interaction());
    assert_eq!(row.entry("wifi").unwrap().slot, before["wifi"]);
    assert_eq!(row.entry("bluetooth").unwrap().slot, before["bluetooth"]);
    assert!(!row.entry("wifi").unwrap().hidden);
    assert!(!row.entry("bluetooth").unwrap().hidden);
    assert!(row.next_deadline_ms(t0 + 2.0 * duration).is_none());
}

#[test]
fn tablet_applet_activation_and_deactivation_use_shared_transition_in_auto_and_show() {
    let config = DockConfig::default();
    let applets = ["performance", "wifi", "workspaces", "media", "keyboard"];
    let duration = config.timing.pill_anim * OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR;
    for mode in [OverflowMode::Auto, OverflowMode::Show] {
        let mut row = DockRow::with_applets(
            config.clone(),
            applets.iter().map(|name| (*name).to_string()).collect(),
            "bottom-middle",
            mode,
            1440.0,
            900.0,
        );
        row.set_applet_deactivated("workspaces", true);
        row.set_applet_deactivated("keyboard", true);
        row.initial_layout();
        row.settle_animations();
        row.tick(1_000.0);
        row.set_applet_deactivated("workspaces", false);
        row.set_applet_deactivated("keyboard", false);
        let after = row.compute_offsets_for(row.geometry(), false);
        assert!(
            row.is_overflow_transitioning(),
            "{mode:?}: activation transitions"
        );
        assert!(
            row.blocks_interaction(),
            "{mode:?}: tablet transition blocks input"
        );
        assert!(row.entry("workspaces").unwrap().hidden);
        assert!(row.entry("keyboard").unwrap().hidden);
        let mut t = 1_000.0;
        let mut saw_occluder = false;
        let mut seen = BTreeSet::new();
        let mut saw_partial = false;
        while row.is_animating() {
            t = row.next_deadline_ms(t).expect("activation deadline");
            row.tick(t);
            if row.transition_occluder_slot().is_some() {
                saw_occluder = true;
            }
            if !row.is_overflow_transitioning() {
                continue;
            }
            if !row.transition_sweep_active() {
                for name in ["workspaces", "keyboard"] {
                    let entry = row.entry(name).unwrap();
                    assert_eq!(entry.slot, after[name], "{mode:?}: {name} stays still");
                    assert!(entry.hidden, "{mode:?}: {name} parked during grow");
                }
                continue;
            }
            let overflow_slot = row
                .transition_occluder_slot()
                .unwrap_or_else(|| row.entry("overflow").unwrap().slot);
            let mut visible = 0;
            for name in ["workspaces", "keyboard"] {
                let entry = row.entry(name).unwrap();
                assert_eq!(entry.slot, after[name], "{mode:?}: {name} stays still");
                let revealed = overflow_slot > after[name] + 1e-9;
                assert_eq!(entry.hidden, !revealed, "{mode:?}: {name} eclipse state");
                if revealed {
                    seen.insert(name.to_string());
                    visible += 1;
                }
            }
            if visible == 1 {
                saw_partial = true;
            }
            assert!(t < 1_000.0 + 2.0 * duration + 1_000.0);
        }
        assert!(saw_occluder, "{mode:?}: activation uses eclipse occluder");
        assert_eq!(seen.len(), 2, "{mode:?}: both tablet applets reveal");
        assert!(
            saw_partial,
            "{mode:?}: stationary tablet applets reveal one by one"
        );
        assert!(!row.is_animating());
        assert!(!row.blocks_interaction());
        assert!(row.next_deadline_ms(t).is_none());
        for name in ["workspaces", "keyboard"] {
            assert!(!row.entry(name).unwrap().hidden);
            assert_eq!(row.entry(name).unwrap().slot, after[name]);
        }

        let t0 = t + 1_000.0;
        row.tick(t0);
        let visible_before = row.compute_offsets_for(row.geometry(), false);
        row.set_applet_deactivated("workspaces", true);
        row.set_applet_deactivated("keyboard", true);
        let hidden_after = row.compute_offsets_for(row.geometry(), false);
        assert!(visible_before["workspaces"] != hidden_after["workspaces"]);
        assert!(
            row.is_overflow_transitioning(),
            "{mode:?}: deactivation transitions"
        );
        assert!(
            row.blocks_interaction(),
            "{mode:?}: deactivation blocks input"
        );
        let mut t = t0;
        let mut saw_occluder = false;
        let mut saw_partial_hide = false;
        let mut seen_hidden = BTreeSet::new();
        while row.is_animating() {
            t = row.next_deadline_ms(t).expect("deactivation deadline");
            row.tick(t);
            if row.transition_occluder_slot().is_some() {
                saw_occluder = true;
            }
            if row.is_overflow_transitioning() {
                if !row.transition_sweep_active() {
                    for name in ["workspaces", "keyboard"] {
                        let entry = row.entry(name).unwrap();
                        assert_eq!(entry.slot, after[name], "{mode:?}: {name} stays still");
                        assert!(
                            entry.hidden,
                            "{mode:?}: {name} stays hidden while shrinking"
                        );
                    }
                    continue;
                }
                let overflow_slot = row
                    .transition_occluder_slot()
                    .unwrap_or_else(|| row.entry("overflow").unwrap().slot);
                let mut hidden = 0;
                for name in ["workspaces", "keyboard"] {
                    let entry = row.entry(name).unwrap();
                    assert_eq!(entry.slot, after[name], "{mode:?}: {name} stays still");
                    let visible = overflow_slot > after[name] + 1e-9;
                    assert_eq!(
                        entry.hidden, !visible,
                        "{mode:?}: {name} hides as disc passes"
                    );
                    if !visible {
                        seen_hidden.insert(name.to_string());
                        hidden += 1;
                    }
                }
                if hidden == 1 {
                    saw_partial_hide = true;
                }
            }
            assert!(t < t0 + 2.0 * duration + 1_000.0);
        }
        assert!(saw_occluder, "{mode:?}: deactivation uses eclipse sweep");
        assert_eq!(seen_hidden.len(), 2, "{mode:?}: both tablet applets hide");
        assert!(
            saw_partial_hide,
            "{mode:?}: stationary tablet applets hide one by one"
        );
        for name in ["workspaces", "keyboard"] {
            assert!(
                row.entry(name).unwrap().hidden,
                "{mode:?}: {name} returns to overflow"
            );
            assert_eq!(row.entry(name).unwrap().slot, hidden_after[name]);
        }
        assert!(!row.blocks_interaction());
        assert!(row.next_deadline_ms(t).is_none());
    }
}

#[test]
fn free_applet_movement_waits_for_overflow_panel_close_and_contraction() {
    let mut row = fixture_row();
    row.tick(1_000.0);
    let start_slots: BTreeMap<String, f64> = row
        .entries()
        .iter()
        .map(|entry| (entry.name.clone(), entry.slot))
        .collect();
    assert!(!row.entry("wifi").unwrap().hidden);
    assert!(!row.entry("workspaces").unwrap().hidden);
    row.set_overflow_panel_open(true, 1_000.0);
    assert!(row.begin_reveal(1_000.0));
    row.complete_session(1_000.0);
    assert!(row.is_revealed());

    row.set_applet_hidden("wifi", true);
    row.set_applet_deactivated("workspaces", true);
    assert!(row.has_deferred_movement());
    assert!(!row.is_overflow_transitioning());
    assert!(!row.is_animating());
    for name in ["wifi", "workspaces"] {
        let entry = row.entry(name).expect(name);
        assert!(!entry.hidden, "{name} moved while overflow open");
        assert!(!entry.suppressed);
        assert_close(entry.slot, start_slots[name], "{name} slot moved");
    }

    // Reverting one deferred trigger keeps the other queued.
    row.set_applet_hidden("wifi", false);
    assert!(row.has_deferred_movement());
    assert!(!row.entry("wifi").unwrap().hidden);
    row.set_applet_hidden("wifi", true);
    assert!(row.has_deferred_movement());

    row.set_overflow_panel_open(false, 1_000.0);
    row.end_reveal(1_000.0);
    let mut t = 1_000.0;
    let mut collapsed = false;
    for _ in 0..2_000 {
        let Some(deadline) = row.next_deadline_ms(t) else {
            break;
        };
        t = deadline;
        assert!(!row.is_overflow_transitioning());
        for name in ["wifi", "workspaces"] {
            let entry = row.entry(name).expect(name);
            assert!(!entry.hidden, "{name} left before overflow contracted");
            assert!(!entry.suppressed);
            assert_close(
                entry.slot,
                start_slots[name],
                "{name} moved during collapse",
            );
        }
        if row.tick(t) == RowAction::Collapse {
            collapsed = true;
            break;
        }
    }
    assert!(collapsed, "overflow did not finish contracting");
    row.complete_session(t);
    assert!(
        row.is_overflow_transitioning(),
        "deferred movement did not start after contraction"
    );
    assert!(row.blocks_interaction());
    for name in ["wifi", "workspaces"] {
        let entry = row.entry(name).expect(name);
        assert!(!entry.hidden, "{name} moved before deferred flush");
        assert_close(entry.slot, start_slots[name], "{name} moved on finalize");
    }
    let mut saw_eclipse = false;
    while row.is_overflow_transitioning() {
        if row.transition_occluder_slot().is_some() {
            saw_eclipse = true;
        }
        for name in ["wifi", "workspaces"] {
            let entry = row.entry(name).expect(name);
            assert_close(entry.slot, start_slots[name], "{name} moved while hiding");
        }
        let Some(deadline) = row.next_deadline_ms(t) else {
            break;
        };
        t = deadline;
        row.tick(t);
        assert!(t < 60_000.0, "deferred movement did not settle");
    }
    assert!(saw_eclipse, "deferred movement used the eclipse sweep");
    assert!(!row.blocks_interaction());
    assert!(!row.has_deferred_movement());
    for name in ["wifi", "workspaces"] {
        assert!(row.entry(name).unwrap().hidden, "{name} stayed visible");
    }
    assert!(row.next_deadline_ms(t).is_none());
}

#[test]
fn visibility_trigger_during_active_movement_defers_and_interruption_clears_it() {
    let mut row = fixture_row();
    row.tick(1_000.0);
    row.set_applet_hidden("wifi", true);
    assert!(row.is_overflow_transitioning());
    assert!(row.blocks_interaction());
    let mut t = 1_000.0;
    let Some(deadline) = row.next_deadline_ms(t) else {
        panic!("transition frame deadline");
    };
    t = deadline;
    row.tick(t);
    assert!(row.is_overflow_transitioning());
    row.set_applet_hidden("bluetooth", true);
    assert!(row.has_deferred_movement());
    while row.is_overflow_transitioning() {
        let Some(deadline) = row.next_deadline_ms(t) else {
            break;
        };
        t = deadline;
        row.tick(t);
        assert!(t < 60_000.0, "first movement did not settle");
    }
    assert!(row.entry("wifi").unwrap().hidden);
    assert!(row.has_deferred_movement());
    assert!(row.flush_deferred_visibility_movement(t));
    assert!(row.is_overflow_transitioning());
    assert!(row.blocks_interaction());
    assert!(!row.entry("bluetooth").unwrap().hidden);
    row.set_screen_size(900.0, 1440.0);
    assert!(!row.is_overflow_transitioning());
    assert!(!row.blocks_interaction());
    assert!(!row.has_deferred_movement());
    assert!(row.entry("wifi").unwrap().hidden);
    assert!(row.entry("bluetooth").unwrap().hidden);
}

fn activity_row(config: DockConfig, position: &str, mode: OverflowMode) -> DockRow {
    let applets = [
        "performance",
        "volume",
        "battery",
        "brightness",
        "wifi",
        "bluetooth",
        "workspaces",
        "media",
        "keyboard",
    ];
    let mut row = DockRow::with_applets(
        config,
        applets.iter().map(|name| (*name).to_string()).collect(),
        position,
        mode,
        1440.0,
        900.0,
    );
    row.set_applet_hidden("wifi", true);
    row.set_applet_hidden("bluetooth", true);
    row.initial_layout();
    row.settle_animations();
    row.tick(1_000.0);
    row
}

fn playing_media_update() -> serde_json::Value {
    serde_json::json!({"event": [{
        "playing": true,
        "noPlayer": false,
        "positionUs": 0,
        "lengthUs": 180_000_000,
        "player": "chromium",
        "title": "Song",
        "artist": "Artist",
        "sampledAtUs": 1_000_000
    }]})
}

fn sync_activity_and_tick(
    row: &DockRow,
    models: &mut crate::applet_live::LiveModels,
    backend: &mut tinshell_applets::Backend,
    config: &DockConfig,
    now_ms: f64,
) -> BTreeMap<String, bool> {
    models.sync_activity_visibility(row);
    let mut states = BTreeMap::new();
    for key in row.applets() {
        let visible = row.applet_activity_visible(key);
        assert_eq!(
            models.applet_visible(key),
            visible,
            "activity visibility for {key} at {now_ms}"
        );
        states.insert(key.clone(), visible);
    }
    models.tick(backend, config, now_ms.max(0.0).round() as u64);
    let media_active = row.applet_activity_visible("media") && models.media.playing;
    assert_eq!(
        models.media.progress_next_ms.is_some(),
        media_active,
        "media progress activity at {now_ms}"
    );
    if media_active {
        assert!(
            models.next_deadline_ms(now_ms, config).is_some(),
            "visible media arms deadlines at {now_ms}"
        );
    } else {
        assert!(models.media.progress_next_ms.is_none());
    }
    states
}

#[test]
fn transition_activity_follows_visibility_for_mode_paths() {
    let config = DockConfig::default();
    let pairs = [
        (OverflowMode::Hide, OverflowMode::Show),
        (OverflowMode::Show, OverflowMode::Hide),
        (OverflowMode::Hide, OverflowMode::Auto),
        (OverflowMode::Auto, OverflowMode::Hide),
        (OverflowMode::Auto, OverflowMode::Show),
        (OverflowMode::Show, OverflowMode::Auto),
    ];
    for (from, to) in pairs {
        for position in ["bottom-middle", "right-middle"] {
            let label = format!("{from:?}->{to:?} {position}");
            let mut row = activity_row(config.clone(), position, from);
            let mut models = crate::applet_live::LiveModels::new();
            models.wifi.hidden = false;
            models.bluetooth.hidden = false;
            models.apply_media_update(&playing_media_update(), &config, 1_000.0);
            let mut backend = tinshell_applets::Backend::empty();
            let initial = sync_activity_and_tick(&row, &mut models, &mut backend, &config, 1_000.0);
            row.set_mode(to, 1_000.0);
            let started = sync_activity_and_tick(&row, &mut models, &mut backend, &config, 1_000.0);
            let mut appeared = BTreeSet::new();
            let mut disappeared = BTreeSet::new();
            let mut last = started.clone();
            let mut t = 1_000.0;
            while row.is_animating() {
                t = row.next_deadline_ms(t).expect("transition deadline");
                row.tick(t);
                let states = sync_activity_and_tick(&row, &mut models, &mut backend, &config, t);
                for key in row.applets() {
                    assert_eq!(started[key], initial[key], "{label}: {key} start state");
                    if states[key] && !started[key] {
                        appeared.insert(key.clone());
                    }
                    if !states[key] && started[key] {
                        disappeared.insert(key.clone());
                    }
                }
                last = states;
            }
            let final_visible: BTreeSet<String> = row.visible_names().into_iter().collect();
            for key in row.applets() {
                let expected = final_visible.contains(key);
                assert_eq!(last[key], expected, "{label}: {key} final activity");
                assert_eq!(
                    row.applet_activity_visible(key),
                    expected,
                    "{label}: {key} painted visibility"
                );
                if initial[key] && !expected {
                    assert!(started[key], "{label}: {key} stays active while hiding");
                    assert!(
                        disappeared.contains(key),
                        "{label}: {key} disappears only after its switch point"
                    );
                }
                if !initial[key] && expected {
                    assert!(!started[key], "{label}: {key} stays paused while hidden");
                    assert!(
                        appeared.contains(key),
                        "{label}: {key} resumes when painted"
                    );
                }
            }
            if to == OverflowMode::Hide {
                assert!(
                    models.next_deadline_ms(t, &config).is_none(),
                    "{label}: fully hidden settle arms no model deadlines"
                );
            }
        }
    }
}

#[test]
fn transition_activity_follows_visibility_for_applet_moves_and_tablet() {
    let config = DockConfig::default();
    let mut row = activity_row(config.clone(), "bottom-middle", OverflowMode::Auto);
    let mut models = crate::applet_live::LiveModels::new();
    models.wifi.hidden = false;
    models.bluetooth.hidden = false;
    models.apply_media_update(&playing_media_update(), &config, 1_000.0);
    let mut backend = tinshell_applets::Backend::empty();
    let initial = sync_activity_and_tick(&row, &mut models, &mut backend, &config, 1_000.0);
    assert!(initial["media"]);
    assert!(!initial["wifi"], "auto-hidden wifi starts paused");

    row.set_applet_hidden("media", true);
    let started = sync_activity_and_tick(&row, &mut models, &mut backend, &config, 1_000.0);
    assert!(
        started["media"],
        "hiding media stays active at transition start"
    );
    let mut t = 1_000.0;
    let mut saw_hidden = false;
    while row.is_animating() {
        t = row.next_deadline_ms(t).expect("hide deadline");
        row.tick(t);
        let states = sync_activity_and_tick(&row, &mut models, &mut backend, &config, t);
        if !states["media"] {
            saw_hidden = true;
        }
    }
    assert!(saw_hidden);
    assert!(!row.applet_activity_visible("media"));
    assert!(!models.applet_visible("media"));
    assert!(models.media.progress_next_ms.is_none());
    assert!(models.next_deadline_ms(t, &config).is_none());

    t += 1_000.0;
    row.tick(t);
    row.set_applet_hidden("media", false);
    let started = sync_activity_and_tick(&row, &mut models, &mut backend, &config, t);
    assert!(
        !started["media"],
        "returning media stays paused while hidden"
    );
    assert!(models.media.progress_next_ms.is_none());
    let mut saw_visible = false;
    while row.is_animating() {
        t = row.next_deadline_ms(t).expect("return deadline");
        row.tick(t);
        let states = sync_activity_and_tick(&row, &mut models, &mut backend, &config, t);
        if states["media"] {
            saw_visible = true;
        }
    }
    assert!(saw_visible);
    assert!(row.applet_activity_visible("media"));
    assert!(models.applet_visible("media"));
    assert!(models.media.progress_next_ms.is_some());
    assert!(models.next_deadline_ms(t, &config).is_some());

    t += 1_000.0;
    row.tick(t);
    row.set_applet_hidden("media", true);
    row.set_applet_hidden("workspaces", true);
    let started = sync_activity_and_tick(&row, &mut models, &mut backend, &config, t);
    assert!(started["media"] && started["workspaces"]);
    while row.is_animating() {
        t = row.next_deadline_ms(t).expect("multiple hide deadline");
        row.tick(t);
        let states = sync_activity_and_tick(&row, &mut models, &mut backend, &config, t);
        assert_eq!(states["media"], row.applet_activity_visible("media"));
        assert_eq!(
            states["workspaces"],
            row.applet_activity_visible("workspaces")
        );
    }
    assert!(!row.applet_activity_visible("media"));
    assert!(!row.applet_activity_visible("workspaces"));
    assert!(models.media.progress_next_ms.is_none());
    assert!(models.next_deadline_ms(t, &config).is_none());

    t += 1_000.0;
    row.tick(t);
    row.set_applet_hidden("media", false);
    row.set_applet_hidden("workspaces", false);
    let started = sync_activity_and_tick(&row, &mut models, &mut backend, &config, t);
    assert!(!started["media"] && !started["workspaces"]);
    while row.is_animating() {
        t = row.next_deadline_ms(t).expect("multiple return deadline");
        row.tick(t);
        sync_activity_and_tick(&row, &mut models, &mut backend, &config, t);
    }
    assert!(row.applet_activity_visible("media"));
    assert!(row.applet_activity_visible("workspaces"));
    assert!(models.media.progress_next_ms.is_some());

    t += 1_000.0;
    row.tick(t);
    row.set_applet_hidden("wifi", false);
    row.set_applet_hidden("bluetooth", false);
    let started = sync_activity_and_tick(&row, &mut models, &mut backend, &config, t);
    assert!(!started["wifi"] && !started["bluetooth"]);
    while row.is_animating() {
        t = row
            .next_deadline_ms(t)
            .expect("auto-hidden return deadline");
        row.tick(t);
        sync_activity_and_tick(&row, &mut models, &mut backend, &config, t);
    }
    assert!(row.applet_activity_visible("wifi"));
    assert!(row.applet_activity_visible("bluetooth"));
    assert!(models.applet_visible("wifi"));
    assert!(models.applet_visible("bluetooth"));

    let mut tablet_row = DockRow::with_applets(
        config.clone(),
        ["performance", "workspaces", "media", "keyboard"]
            .iter()
            .map(|name| (*name).to_string())
            .collect(),
        "bottom-middle",
        OverflowMode::Show,
        1440.0,
        900.0,
    );
    tablet_row.set_applet_deactivated("workspaces", true);
    tablet_row.set_applet_deactivated("keyboard", true);
    tablet_row.initial_layout();
    tablet_row.settle_animations();
    tablet_row.tick(1_000.0);
    let mut tablet_models = crate::applet_live::LiveModels::new();
    tablet_models.apply_media_update(&playing_media_update(), &config, 1_000.0);
    let initial = sync_activity_and_tick(
        &tablet_row,
        &mut tablet_models,
        &mut backend,
        &config,
        1_000.0,
    );
    assert!(!initial["workspaces"] && !initial["keyboard"]);
    tablet_row.set_applet_deactivated("workspaces", false);
    tablet_row.set_applet_deactivated("keyboard", false);
    let started = sync_activity_and_tick(
        &tablet_row,
        &mut tablet_models,
        &mut backend,
        &config,
        1_000.0,
    );
    assert!(!started["workspaces"] && !started["keyboard"]);
    let mut t = 1_000.0;
    let mut saw_tablet_visible = false;
    while tablet_row.is_animating() {
        t = tablet_row
            .next_deadline_ms(t)
            .expect("tablet activation deadline");
        tablet_row.tick(t);
        let states =
            sync_activity_and_tick(&tablet_row, &mut tablet_models, &mut backend, &config, t);
        if states["workspaces"] && states["keyboard"] {
            saw_tablet_visible = true;
        }
    }
    assert!(saw_tablet_visible);
    assert!(tablet_row.applet_activity_visible("workspaces"));
    assert!(tablet_row.applet_activity_visible("keyboard"));

    t += 1_000.0;
    tablet_row.tick(t);
    tablet_row.set_applet_deactivated("workspaces", true);
    tablet_row.set_applet_deactivated("keyboard", true);
    let started = sync_activity_and_tick(&tablet_row, &mut tablet_models, &mut backend, &config, t);
    assert!(started["workspaces"] && started["keyboard"]);
    while tablet_row.is_animating() {
        t = tablet_row
            .next_deadline_ms(t)
            .expect("tablet deactivation deadline");
        tablet_row.tick(t);
        sync_activity_and_tick(&tablet_row, &mut tablet_models, &mut backend, &config, t);
    }
    assert!(!tablet_row.applet_activity_visible("workspaces"));
    assert!(!tablet_row.applet_activity_visible("keyboard"));
    assert!(!tablet_models.applet_visible("workspaces"));
    assert!(!tablet_models.applet_visible("keyboard"));
}

fn settled_transition_row(applets: &[&str], position: &str, mode: OverflowMode) -> DockRow {
    let config = DockConfig::default();
    let mut row = DockRow::with_applets(
        config,
        applets.iter().map(|name| (*name).to_string()).collect(),
        position,
        mode,
        1440.0,
        900.0,
    );
    row.initial_layout();
    row.settle_animations();
    row.tick(1_000.0);
    row
}

#[test]
fn overflow_contraction_hides_stationary_applets_as_the_disc_passes() {
    let config = DockConfig::default();
    let duration = config.timing.pill_anim * OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR;
    let applets = ["volume", "brightness", "workspaces", "wifi"];
    for position in ["bottom-middle", "right-middle"] {
        let mut row = settled_transition_row(&applets, position, OverflowMode::Show);
        let finals = row.compute_offsets_for(row.geometry(), false);
        let sweep_from = applets
            .iter()
            .map(|name| finals[*name])
            .fold(f64::INFINITY, f64::min);
        let final_overflow = finals["overflow"];
        let hidden_targets = {
            let mut fresh = settled_transition_row(&applets, position, OverflowMode::Hide);
            fresh.tick(1_001.0);
            fresh.compute_offsets_for(fresh.geometry(), false)
        };
        row.set_mode(OverflowMode::Hide, 1_000.0);
        assert!(row.is_overflow_transitioning());
        assert!(row.blocks_interaction());
        let mut saw_full = false;
        let mut saw_hidden = false;
        for fraction in [0.125_f64, 0.25, 0.5, 0.75, 0.875] {
            row.tick(1_000.0 + duration * fraction);
            let t = 1.0 - fraction;
            let eased = ease_out_cubic(t);
            let overflow_slot = row.entry("overflow").unwrap().slot;
            assert_close(
                overflow_slot,
                sweep_from + (final_overflow - sweep_from) * eased,
                &format!("{position} contraction overflow cubic at {fraction}"),
            );
            assert_eq!(row.transition_occluder_slot(), Some(overflow_slot));
            let mut visible_count = 0;
            for name in applets {
                let entry = row.entry(name).unwrap();
                assert_close(
                    entry.slot,
                    finals[name],
                    &format!("{position} {name} stays still while contracting"),
                );
                let visible = overflow_slot > finals[name] + 1e-9;
                assert_eq!(
                    entry.hidden, !visible,
                    "{position} {name} eclipse state at {fraction}"
                );
                if visible {
                    visible_count += 1;
                }
            }
            if visible_count == applets.len() {
                saw_full = true;
            }
            if visible_count == 0 {
                saw_hidden = true;
            }
            assert!(
                visible_count <= applets.len(),
                "contraction never adds visible applets"
            );
        }
        row.tick(1_000.0 + duration);
        assert!(saw_full, "{position}: applets start painted");
        let _ = saw_hidden;
        for name in applets {
            let entry = row.entry(name).unwrap();
            assert!(entry.hidden, "{position} {name} hidden after sweep");
            assert_close(entry.slot, finals[name], "{position} {name} stays still");
        }
        let mut t = 1_000.0 + duration;
        while row.is_animating() {
            t = row.next_deadline_ms(t).expect("contraction grow deadline");
            row.tick(t);
        }
        assert!(!row.blocks_interaction());
        assert_eq!(row.transition_occluder_slot(), None);
        assert_eq!(row.transition_pill_span(), None);
        assert!(row.next_deadline_ms(t).is_none());
        assert_eq!(row.mode(), OverflowMode::Hide);
        assert_eq!(
            row.entry("overflow").unwrap().slot,
            hidden_targets["overflow"]
        );
        for name in applets {
            assert_eq!(
                row.entry(name).unwrap().slot,
                hidden_targets[name],
                "{position} {name} parks in overflow after contraction"
            );
        }
    }
}

#[test]
fn overflow_expansion_matches_reverse_frames_with_stationary_applets() {
    let config = DockConfig::default();
    let duration = config.timing.pill_anim * OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR;
    let total = 2.0 * duration;
    let applets = ["volume", "brightness", "workspaces", "wifi"];
    let fractions = [0.125_f64, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875];
    for position in ["bottom-middle", "bottom-right", "right-middle"] {
        let mut forward = settled_transition_row(&applets, position, OverflowMode::Hide);
        forward.set_mode(OverflowMode::Show, 1_000.0);
        let mut reverse = settled_transition_row(&applets, position, OverflowMode::Show);
        reverse.set_mode(OverflowMode::Hide, 1_000.0);
        let finals = show_final_offsets(&applets, position, 1440.0, 900.0);
        let mut saw_overflow_motion = false;
        for fraction in fractions {
            let elapsed = total * fraction;
            forward.tick(1_000.0 + (total - elapsed));
            reverse.tick(1_000.0 + elapsed);
            let label = format!("{position} fraction={fraction}");
            assert_transition_state_matches(&forward, &reverse, &label);
            for name in applets {
                let entry = forward.entry(name).unwrap();
                assert_close(
                    entry.slot,
                    finals[name],
                    &format!("{position} {name} stays still during reverse frames"),
                );
                if !entry.hidden {}
            }
            let overflow = forward.entry("overflow").unwrap();
            if fraction > 0.25
                && fraction < 0.75
                && (overflow.slot - finals["overflow"]).abs() > 0.5
            {
                saw_overflow_motion = true;
            }
        }
        assert!(
            saw_overflow_motion,
            "{position}: overflow disc moves during reverse frames"
        );
        let t = 1_000.0 + total;
        forward.tick(t);
        reverse.tick(t);
        assert!(!forward.is_animating());
        assert!(!reverse.is_animating());
        assert_eq!(forward.mode(), OverflowMode::Show);
        assert_eq!(reverse.mode(), OverflowMode::Hide);
        assert!(forward.next_deadline_ms(t).is_none());
        assert!(reverse.next_deadline_ms(t).is_none());
        assert_eq!(reverse.transition_occluder_slot(), None);
        assert_eq!(reverse.transition_pill_span(), None);
        for name in applets {
            let entry = reverse.entry(name).unwrap();
            assert!(entry.hidden);
        }
    }
}

#[test]
fn overflow_transition_activity_stays_active_until_contracted_and_resumes_on_expansion() {
    let config = DockConfig::default();
    let applets = ["performance", "media", "workspaces", "volume"];
    let mut row = settled_transition_row(&applets, "bottom-middle", OverflowMode::Show);
    let mut models = crate::applet_live::LiveModels::new();
    models.apply_media_update(&playing_media_update(), &config, 1_000.0);
    let mut backend = tinshell_applets::Backend::empty();
    let initial = sync_activity_and_tick(&row, &mut models, &mut backend, &config, 1_000.0);
    assert!(initial["media"]);

    row.set_mode(OverflowMode::Hide, 1_000.0);
    let started = sync_activity_and_tick(&row, &mut models, &mut backend, &config, 1_000.0);
    assert!(started["media"], "media stays active at contraction start");
    let mut t = 1_000.0;
    let mut saw_hidden = false;
    while row.is_animating() {
        t = row.next_deadline_ms(t).expect("contraction deadline");
        row.tick(t);
        let states = sync_activity_and_tick(&row, &mut models, &mut backend, &config, t);
        let visible = row.applet_activity_visible("media");
        assert_eq!(
            states["media"], visible,
            "media activity follows painted visibility at {t}"
        );
        if !visible {
            saw_hidden = true;
        }
    }
    assert!(saw_hidden, "contraction hides media before settling");
    assert!(models.media.progress_next_ms.is_none());

    let t0 = t + 1_000.0;
    row.tick(t0);
    row.set_mode(OverflowMode::Show, t0);
    let started = sync_activity_and_tick(&row, &mut models, &mut backend, &config, t0);
    assert!(
        !started["media"],
        "media paused while hidden at expansion start"
    );
    let mut saw_visible = false;
    let mut t = t0;
    while row.is_animating() {
        t = row.next_deadline_ms(t).expect("expansion deadline");
        row.tick(t);
        let states = sync_activity_and_tick(&row, &mut models, &mut backend, &config, t);
        let visible = row.applet_activity_visible("media");
        assert_eq!(
            states["media"], visible,
            "media activity resumes when painted at {t}"
        );
        if visible {
            saw_visible = true;
        }
    }
    assert!(saw_visible, "expansion resumes media activity");
    assert!(row.applet_activity_visible("media"));
    assert!(models.media.progress_next_ms.is_some());
}

#[test]
fn overflow_transitions_settle_idle_across_positions() {
    let config = DockConfig::default();
    let applets = ["volume", "brightness", "workspaces", "wifi"];
    let limit = config.timing.pill_anim * OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR * 2.0 + 1_000.0;
    for position in crate::layout::POSITIONS {
        for (from, to) in [
            (OverflowMode::Hide, OverflowMode::Show),
            (OverflowMode::Show, OverflowMode::Hide),
            (OverflowMode::Auto, OverflowMode::Show),
            (OverflowMode::Show, OverflowMode::Auto),
        ] {
            let mut row = settled_transition_row(&applets, position, from);
            row.set_mode(to, 1_000.0);
            let mut t = 1_000.0;
            while row.is_animating() {
                t = row.next_deadline_ms(t).expect("transition deadline");
                assert!(t <= 1_000.0 + limit, "{position} {from:?}->{to:?}");
                row.tick(t);
            }
            assert_eq!(row.mode(), to);
            assert!(!row.is_overflow_transitioning());
            assert!(!row.blocks_interaction());
            assert_eq!(row.transition_occluder_slot(), None);
            assert_eq!(row.transition_pill_span(), None);
            assert!(row.next_deadline_ms(t).is_none());
            let offsets = row.compute_offsets_for(row.geometry(), false);
            let hidden = row.hidden_names();
            for entry in row.entries() {
                assert_eq!(entry.slot, offsets[&entry.name]);
                if entry.name != "overflow" && hidden.contains(&entry.name) {
                    assert!(entry.hidden);
                } else {
                    assert!(!entry.hidden);
                }
            }
        }
    }
}
