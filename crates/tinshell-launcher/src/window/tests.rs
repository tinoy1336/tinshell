use super::*;
use crate::combiner::test_support::Fixture;
use crate::sources::applications::{AppIndex, shell_quote};
use crate::types::EmojiEntry;
use tinshell_draw::Point;

fn emoji_row(count: usize) -> LauncherRow {
    let mut row = LauncherRow::new(
        "emoji-section",
        format!("Emoji - {count} recents"),
        RowCategory::Emoji,
    )
    .action(RowAction::Emoji);
    row.emoji_entries = (0..count)
        .map(|index| EmojiEntry {
            glyph: "😀".into(),
            name: format!("smile {index}"),
            keywords: vec![],
        })
        .collect();
    row
}

fn app_row(index: usize) -> LauncherRow {
    let mut row = LauncherRow::new(
        format!("app:{index}"),
        format!("App {index}"),
        RowCategory::App,
    )
    .description("A sample application")
    .icon("applications-development")
    .action(RowAction::Spawn(vec!["app".into()]));
    row.run_prime = Some(Box::new(RowAction::Spawn(vec!["prime".into()])));
    row.run_stack = Some(Box::new(RowAction::Spawn(vec!["stack".into()])));
    row
}

#[test]
fn enter_on_markdown_path_row_launches_default_handler_with_file() {
    let mut fixture = Fixture::new("window-path-md-enter");
    let apps = fixture.dir.join("apps");
    std::fs::write(
        apps.join("tinshell-notes.desktop"),
        "[Desktop Entry]\nType=Application\nName=tinshell Notes\nMimeType=text/markdown;\nExec=/repo/scripts/ensure-notes-open.sh %f\n",
    )
    .unwrap();
    let mimeapps = fixture.dir.join("mimeapps.list");
    std::fs::write(
        &mimeapps,
        "[Default Applications]\ntext/markdown=tinshell-notes.desktop\n",
    )
    .unwrap();
    fixture.apps = AppIndex::from_dir_with_mimeapps(&apps, &[mimeapps]);
    let note = fixture.dir.join("home/handoff.md");
    std::fs::write(&note, "# handoff\n").unwrap();
    let ctx = fixture.context(&[]);
    let mut window = LauncherWindow::new();
    window.show(&ctx);
    window.set_query("~/handoff.md", &ctx);
    assert_eq!(window.results.len(), 1);
    assert_eq!(
        window.results[0].description.as_deref(),
        Some("open with tinshell notes")
    );
    let outcome = window.handle_key(Key::Enter, Modifiers::default(), &ctx);
    let KeyOutcome::Activate(activation) = outcome else {
        panic!("Enter on markdown path row must activate");
    };
    assert!(activation.ran);
    assert!(activation.hide);
    assert_eq!(
        activation.action,
        RowAction::Launch {
            command: format!(
                "{} {}",
                shell_quote("/repo/scripts/ensure-notes-open.sh"),
                shell_quote(note.to_string_lossy().as_ref())
            ),
            desktop_id: "tinshell-notes.desktop".into(),
            float: false,
            prime: false,
        }
    );
}

#[test]
fn layout_centres_card_and_caps_list_height() {
    let fixture = Fixture::new("window-layout");
    let ctx = fixture.context(&[]);
    let mut window = LauncherWindow::new();
    window.show(&ctx);
    let empty = window.layout(620.0, 420.0, &fixture.config);
    assert_eq!(empty.card.width, 620.0);
    assert_eq!(empty.card.x, 0.0);
    assert_eq!(empty.card.height, 48.0);
    assert_eq!(empty.list.height, 0.0);
    assert_eq!(empty.card.y, 0.0);

    window.results = (0..10).map(app_row).collect();
    let layout = window.layout(620.0, 420.0, &fixture.config);
    assert_eq!(layout.row_pitch, 48.0);
    assert!(layout.list_viewport_height > 0.0);
    assert!(layout.list.height > 0.0);
    assert_eq!(layout.card.height, 288.0);
    assert_eq!(layout.card.x, 0.0);
    assert_eq!(layout.card.y, 0.0);
    assert!(layout.rows[0].prime_rect.is_some());
}

#[test]
fn emoji_layout_uses_pitch_and_visible_rows() {
    let fixture = Fixture::new("window-emoji-layout");
    let mut window = LauncherWindow::new();
    window.results = vec![emoji_row(40)];
    window.selected = 0;
    let layout = window.layout(620.0, 420.0, &fixture.config);
    let slot = &layout.rows[0];
    assert_eq!(slot.emoji_cells.len(), 32);
    assert!(slot.grid_rect.unwrap().height > 0.0);
    assert_eq!(window.emoji_grid_rows(&fixture.config), 5);
    window.emoji_scroll_row = 1;
    let scrolled = window.layout(620.0, 420.0, &fixture.config);
    assert_eq!(scrolled.rows[0].emoji_cells.len(), 32);
    assert_eq!(scrolled.rows[0].emoji_cells[0].0, 8);
    assert_eq!(scrolled.rows[0].emoji_cells[0].1.y, slot.emoji_cells[0].1.y);
}

#[test]
fn emoji_visible_rows_follow_the_configured_row_limit_above_five() {
    let mut fixture = Fixture::new("window-emoji-rows");
    let Some(live) = fixture.config.get("grid.visibleRows").cloned() else {
        panic!("configured visible rows present");
    };
    fixture
        .config
        .set("grid.visibleRows", serde_json::json!(6))
        .unwrap();
    let mut window = LauncherWindow::new();
    window.results = vec![emoji_row(64)];
    window.selected = 0;
    let layout = window.layout(620.0, 420.0, &fixture.config);
    assert_eq!(
        layout.rows[0].emoji_cells.len(),
        48,
        "six visible rows of eight columns"
    );
    window.emoji_scroll_row = 2;
    let scrolled = window.layout(620.0, 420.0, &fixture.config);
    assert_eq!(scrolled.rows[0].emoji_cells.len(), 48);
    assert_eq!(scrolled.rows[0].emoji_cells[0].0, 16);
    assert_eq!(live, serde_json::json!(4));
}

#[test]
fn navigation_wraps_and_emoji_grid_moves_by_rows() {
    let fixture = Fixture::new("window-nav");
    let ctx = fixture.context(&[]);
    let mut window = LauncherWindow::new();
    window.show(&ctx);
    window.results = vec![emoji_row(80)];
    window.selected = 0;
    window.move_emoji_selection(-1, &fixture.config);
    assert_eq!(window.emoji_selected, 79);
    window.move_emoji_selection(1, &fixture.config);
    assert_eq!(window.emoji_selected, 0);
    window.move_emoji_selection(40, &fixture.config);
    assert_eq!(window.emoji_selected, 40);
    assert_eq!(window.emoji_scroll_row, 2);
    window.results = (0..3).map(app_row).collect();
    window.selected = 0;
    window.move_selection(-1, &fixture.config);
    assert_eq!(window.selected, 2);
    window.move_selection(1, &fixture.config);
    assert_eq!(window.selected, 0);
}

#[test]
fn shift_enter_buffers_and_plain_enter_commits_emoji() {
    let fixture = Fixture::new("window-emoji-commit");
    let ctx = fixture.context(&[]);
    let mut window = LauncherWindow::new();
    window.show(&ctx);
    window.results = vec![emoji_row(8)];
    window.selected = 0;
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    window.handle_key(Key::Enter, shift, &ctx);
    assert_eq!(window.pending_glyphs, vec!["😀"]);
    assert!(window.visible);
    window.emoji_selected = 1;
    window.handle_key(Key::Enter, Modifiers::default(), &ctx);
    assert_eq!(window.pending_insertion.as_deref(), Some("😀"));
    assert!(!window.visible);
    assert_eq!(window.pending_records.len(), 1);
}

#[test]
fn ctrl_a_and_shift_arrows_drive_entry_selection_and_caret_blink() {
    let fixture = Fixture::new("window-selection");
    let ctx = fixture.context(&[]);
    let mut window = LauncherWindow::new();
    window.show(&ctx);
    window.results.clear();
    window.selected = 0;
    window.input.set_text("term");
    assert_eq!(window.entry_selection(), None);
    window.handle_key(
        Key::Character('a'),
        Modifiers {
            ctrl: true,
            ..Modifiers::default()
        },
        &ctx,
    );
    assert_eq!(window.entry_selection(), Some((0, 4)));
    window.input.set_text("term");
    window.results.clear();
    window.selected = 0;
    window.handle_key(
        Key::Left,
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
        &ctx,
    );
    assert_eq!(window.entry_selection(), Some((3, 4)));
    window.input.set_text("term");
    window.height_anim = None;
    window.scroll_anim = None;
    window.spinner.reset();
    window.focused = true;
    window.show_cursor = true;
    window.anim_clock_ms = 0;
    window.reset_cursor_blink(0);
    assert!(window.cursor_blink_visible());
    assert_eq!(window.next_animation_deadline_ms(0), Some(900));
    window.tick(1050);
    assert!(window.cursor_blink_visible());
    assert!((window.cursor_blink_opacity() - 0.5).abs() < 1e-6);
    assert_eq!(window.next_animation_deadline_ms(1050), Some(1066));
    window.tick(1200);
    assert!(!window.cursor_blink_visible());
    assert_eq!(window.next_animation_deadline_ms(1200), Some(1500));
    window.tick(1500);
    assert_eq!(window.next_animation_deadline_ms(1500), Some(1516));
    window.tick(1800);
    assert!(window.cursor_blink_visible());
    window.tick(10_001);
    assert!(window.cursor_blink_visible());
    assert_eq!(window.next_animation_deadline_ms(10_001), None);
}

#[test]
fn show_after_hide_restores_focused_caret_state() {
    let fixture = Fixture::new("window-caret-reopen");
    let ctx = fixture.context(&[]);
    let mut window = LauncherWindow::new();
    window.show(&ctx);
    window.tick(0);
    assert!(window.focused);
    assert!(window.show_cursor);
    assert!(window.cursor_blink_visible());
    assert_eq!(window.next_animation_deadline_ms(0), Some(900));

    window.hide();
    assert!(!window.focused);
    assert!(!window.show_cursor);
    assert_eq!(window.next_animation_deadline_ms(600), None);

    window.tick(1_000);
    window.show(&ctx);
    window.tick(1_000);
    assert!(window.visible);
    assert!(window.focused);
    assert!(window.show_cursor);
    assert!(window.cursor_blink_visible());
    assert_eq!(window.next_animation_deadline_ms(1_000), Some(1_900));
}

#[test]
fn ctrl_word_editing_and_selection_move_entry() {
    let fixture = Fixture::new("window-word-edit");
    let ctx = fixture.context(&[]);
    let mut window = LauncherWindow::new();
    window.show(&ctx);
    window.results.clear();
    window.input.set_text("alpha beta");
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    window.handle_key(Key::Backspace, ctrl, &ctx);
    assert_eq!(window.input.text(), "alpha ");
    window.input.set_text("alpha beta");
    window.input.set_cursor(0);
    window.results.clear();
    window.handle_key(Key::Right, ctrl, &ctx);
    assert_eq!(window.input.cursor(), 6);
    let ctrl_shift = Modifiers {
        ctrl: true,
        shift: true,
        ..Modifiers::default()
    };
    window.handle_key(Key::Left, ctrl_shift, &ctx);
    assert_eq!(window.entry_selection(), Some((0, 6)));
}

#[test]
fn wheel_scroll_steps_list_selection_and_hands_continuous_to_scroller() {
    let fixture = Fixture::new("window-scroll");
    let ctx = fixture.context(&[]);
    let mut window = LauncherWindow::new();
    window.show(&ctx);
    window.results = (0..10).map(app_row).collect();
    window.selected = 0;
    assert!(window.apply_list_scroll(ScrollUnit::Wheel, 1.0, &fixture.config));
    assert_eq!(window.selected, 1);
    assert!(!window.apply_list_scroll(ScrollUnit::Surface, -40.0, &fixture.config));
    let grid = window.apply_emoji_scroll(ScrollUnit::Wheel, 1.0, &fixture.config);
    assert!(grid);
    assert_eq!(window.emoji_scroll_row, 0);
}

#[test]
fn debug_scroll_reports_list_and_grid_numbers() {
    let fixture = Fixture::new("window-debug-scroll");
    let mut window = LauncherWindow::new();
    window.results = vec![emoji_row(80)];
    window.selected = 0;
    let json: serde_json::Value = serde_json::from_str(&window.debug_scroll(
        "wheel",
        1.0,
        "grid",
        620.0,
        420.0,
        &fixture.config,
    ))
    .unwrap();
    assert_eq!(json["consumed"], true);
    assert_eq!(json["rows"], 10);
    assert_eq!(json["offset"], 1);
    window.results = (0..10).map(app_row).collect();
    window.selected = 0;
    let surface: serde_json::Value = serde_json::from_str(&window.debug_scroll(
        "surface",
        -40.0,
        "list",
        620.0,
        420.0,
        &fixture.config,
    ))
    .unwrap();
    assert_eq!(surface["consumed"], false);
    let list: serde_json::Value = serde_json::from_str(&window.debug_scroll(
        "wheel",
        1.0,
        "list",
        620.0,
        420.0,
        &fixture.config,
    ))
    .unwrap();
    assert_eq!(list["selected"], 1);
    assert_eq!(list["consumed"], true);
}

#[test]
fn escape_closes_and_discards_pending_buffer() {
    let fixture = Fixture::new("window-escape");
    let ctx = fixture.context(&[]);
    let mut window = LauncherWindow::new();
    window.show(&ctx);
    window.results = vec![emoji_row(4)];
    window.selected = 0;
    window.emoji_append_pending(&fixture.config);
    assert!(window.visible);
    let outcome = window.handle_key(Key::Escape, Modifiers::default(), &ctx);
    assert_eq!(outcome, KeyOutcome::Hide);
    assert!(!window.visible);
    assert!(window.pending_glyphs.is_empty());
}

#[test]
fn click_outside_closes_and_row_click_activates() {
    let fixture = Fixture::new("window-click");
    let ctx = fixture.context(&[]);
    let mut window = LauncherWindow::new();
    window.show(&ctx);
    window.results = (0..3).map(app_row).collect();
    window.click(Point::new(1.0, 1.0), false, 620.0, 420.0, &ctx);
    assert!(!window.visible);
    window.show(&ctx);
    window.results = (0..3).map(app_row).collect();
    let layout = window.layout(620.0, 420.0, &fixture.config);
    let centre = Point::new(layout.rows[1].rect.x + 5.0, layout.rows[1].rect.y + 5.0);
    let activation = window.click(centre, false, 620.0, 420.0, &ctx).unwrap();
    assert_eq!(activation.selected, 1);
    assert_eq!(activation.action, RowAction::Spawn(vec!["app".into()]));
    assert!(!window.visible);
}

#[test]
fn repeated_row_click_ignores_double_press_and_expires() {
    let fixture = Fixture::new("window-click-debounce");
    let ctx = fixture.context(&[]);
    let mut window = LauncherWindow::new();
    window.show(&ctx);
    window.results =
        vec![LauncherRow::new("refuse", "Refuse", RowCategory::App).action(RowAction::Refuse)];
    let layout = window.layout(620.0, 420.0, &fixture.config);
    let point = Point::new(layout.rows[0].rect.x + 5.0, layout.rows[0].rect.y + 5.0);
    assert!(window.click(point, false, 620.0, 420.0, &ctx).is_some());
    assert!(window.click(point, false, 620.0, 420.0, &ctx).is_none());
    window.last_click = Some((
        0,
        std::time::Instant::now() - std::time::Duration::from_millis(500),
    ));
    assert!(window.click(point, false, 620.0, 420.0, &ctx).is_some());
}

#[test]
fn tab_autofill_rewrites_bang_argument_with_ghost_selection() {
    let fixture = Fixture::new("window-autofill");
    std::fs::create_dir_all(fixture.dir.join("scripts")).unwrap();
    std::fs::write(fixture.dir.join("scripts/ensure-media-open.sh"), "").unwrap();
    std::fs::create_dir_all(fixture.dir.join("home/bio")).unwrap();
    std::fs::write(fixture.dir.join("home/bio/Chapter 1.pdf"), "x").unwrap();
    let ctx = fixture.context(&[]);
    let mut window = LauncherWindow::new();
    window.show(&ctx);
    window.set_query("!p ~/bio/chap", &ctx);
    let outcome = window.handle_key(Key::Tab, Modifiers::default(), &ctx);
    assert_eq!(outcome, KeyOutcome::Handled);
    assert!(window.input.text().contains("Chapter 1.pdf"));
    assert!(window.selection_start.is_some());
    let debug: serde_json::Value = serde_json::from_str(&window.debug_entry()).unwrap();
    assert!(debug["selectionEnd"].as_i64().unwrap() > 0);
}

#[test]
fn pending_glyph_buffer_retargets_height_and_settles_on_the_animation_deadline() {
    let fixture = Fixture::new("window-pending-height");
    let mut window = LauncherWindow::new();
    window.visible = true;
    window.focused = false;
    window.show_cursor = false;
    window.set_card_width(1208.0);
    window.results = vec![emoji_row(40)];
    window.selected = 0;
    window.retarget_height(&fixture.config);
    let base = window.current_height();
    assert_eq!(
        base,
        crate::v1_render::target_height_for_width(&window, &fixture.config, 1208.0)
    );
    window.anim_clock_ms = 0;
    assert!(window.emoji_append_pending(&fixture.config));
    let target = crate::v1_render::target_height_for_width(&window, &fixture.config, 1208.0);
    assert_eq!(target, base + 22.0);
    assert_eq!(window.current_height(), base);
    assert_eq!(window.next_animation_deadline_ms(0), Some(16));
    let mut now = 0;
    while let Some(deadline) = window.next_animation_deadline_ms(now) {
        now = deadline;
        window.tick(now);
        assert!(now <= 180);
    }
    assert_eq!(now, 180);
    assert_eq!(window.current_height(), target);
}

#[test]
fn animated_height_eases_endpoints_and_stays_monotonic() {
    assert_eq!(animated_height(36.0, 262.0, 0.0), 36.0);
    assert_eq!(animated_height(36.0, 262.0, 1.0), 262.0);
    assert_eq!(animated_height(36.0, 262.0, 0.5), 149.0);
    let mut previous = animated_height(36.0, 262.0, 0.0);
    for step in 1..=10 {
        let next = animated_height(36.0, 262.0, step as f64 / 10.0);
        assert!(next >= previous, "height decreased at step {step}");
        previous = next;
    }
}

#[test]
fn rendered_states_are_deterministic_pngs() {
    let fixture = Fixture::new("window-render");
    let ctx = fixture.context(&[]);
    let mut window = LauncherWindow::new();
    window.show(&ctx);
    let target = RenderTarget::new(620.0, 420.0, 1.0);
    let empty = window.render_png(target, &fixture.config).unwrap();
    assert!(empty.starts_with(&[0x89, b'P', b'N', b'G']));
    assert_eq!(empty, window.render_png(target, &fixture.config).unwrap());

    window.set_query("1 cup to ml", &ctx);
    let results = window.render_png(target, &fixture.config).unwrap();
    assert_ne!(results, empty);
    assert_eq!(results, window.render_png(target, &fixture.config).unwrap());

    window.results = vec![app_row(0).preview()];
    window.results[0].title = "ArchWiki: greetd".into();
    window.results[0].description =
        Some("greetd is a minimal and flexible login manager daemon.".into());
    assert_eq!(
        window.render_png(target, &fixture.config).unwrap(),
        window.render_png(target, &fixture.config).unwrap()
    );

    window.results = vec![emoji_row(40)];
    window.selected = 0;
    window.emoji_scroll_row = 1;
    window.pending_glyphs = vec!["😀".into()];
    let grid = window.render_png(target, &fixture.config).unwrap();
    assert_eq!(grid, window.render_png(target, &fixture.config).unwrap());

    window.results = (0..12).map(app_row).collect();
    window.selected = 8;
    window.follow_selection_with_config(&fixture.config);
    assert!(window.scroll_offset > 0.0);
    let scrolled = window
        .render_png(RenderTarget::new(620.0, 420.0, 2.0), &fixture.config)
        .unwrap();
    assert_eq!(
        scrolled,
        window
            .render_png(RenderTarget::new(620.0, 420.0, 2.0), &fixture.config)
            .unwrap()
    );
}

#[test]
fn list_scroll_offset_shifts_painted_rows_within_the_viewport() {
    let mut fixture = Fixture::new("window-render-scroll");
    fixture
        .config
        .set("listHeight", serde_json::json!(3))
        .unwrap();
    let mut window = LauncherWindow::new();
    window.visible = true;
    window.results = (0..8).map(app_row).collect();
    window.selected = 0;
    window.scroll_offset = 0.0;
    let target = RenderTarget::new(456.0, 180.0, 1.0);
    let top = window.render_png(target, &fixture.config).unwrap();
    window.scroll_offset = 2.0;
    window.selected = 2;
    let scrolled = window.render_png(target, &fixture.config).unwrap();
    assert_ne!(top, scrolled, "scrolled rows must paint at shifted offsets");
    window.scroll_offset = 5.0;
    let bottom = window.render_png(target, &fixture.config).unwrap();
    window.scroll_offset = 99.0;
    assert_eq!(
        bottom,
        window.render_png(target, &fixture.config).unwrap(),
        "scroll offset clamps to the list range"
    );
}

#[test]
fn rendered_history_and_busy_states_are_deterministic() {
    let fixture = Fixture::new("window-render-history");
    let mut window = LauncherWindow::new();
    window.history = vec!["firefox".into(), "1 cup to ml".into()];
    window.results = crate::sources::history::history_rows("fire", &window.history, &fixture.apps);
    window.selected = 0;
    let target = RenderTarget::new(620.0, 420.0, 1.0);
    let history_png = window.render_png(target, &fixture.config).unwrap();
    assert_eq!(
        history_png,
        window.render_png(target, &fixture.config).unwrap()
    );
    window.results = vec![app_row(0)];
    window.busy = false;
    let idle = window.render_png(target, &fixture.config).unwrap();
    window.busy = true;
    let busy = window.render_png(target, &fixture.config).unwrap();
    assert_ne!(idle, busy);
    assert_eq!(busy, window.render_png(target, &fixture.config).unwrap());
}

#[test]
fn recent_query_activation_fills_conversion_and_launches_app() {
    let mut fixture = Fixture::new("window-history-activation");
    std::fs::write(
        fixture.dir.join("apps/annotate.desktop"),
        "[Desktop Entry]\nType=Application\nName=Annotate\nIcon=annotate\nExec=annotate\n",
    )
    .unwrap();
    fixture.apps = crate::sources::applications::AppIndex::from_dir(&fixture.dir.join("apps"));

    let history = vec!["1 cup to ml".to_string(), "annotate".to_string()];
    let ctx = fixture.context(&history);
    let mut window = LauncherWindow::new();
    window.history = history.clone();
    window.visible = true;
    window.set_query("1 c", &ctx);
    let history_index = window
        .results
        .iter()
        .position(|row| row.category == RowCategory::History && row.title == "1 cup to ml")
        .unwrap();
    window.selected = history_index;
    let outcome = window.handle_key(Key::Enter, Modifiers::default(), &ctx);
    assert!(matches!(outcome, KeyOutcome::Handled));
    assert!(window.visible);
    assert_eq!(window.input.text(), "1 cup to ml");
    assert_eq!(window.selected, 0);
    assert_eq!(window.results.len(), 1);
    assert_eq!(window.results[0].id, "unit:1 cup = 250 mL");
    assert_eq!(window.results[0].action, RowAction::Preview);
    assert_eq!(window.history, history);

    let mut window = LauncherWindow::new();
    window.history = history.clone();
    window.visible = true;
    window.set_query("ann", &ctx);
    let app_index = window
        .results
        .iter()
        .position(|row| row.id == "app:annotate.desktop")
        .unwrap();
    assert_eq!(
        window
            .results
            .iter()
            .filter(|row| row.title == "Annotate")
            .count(),
        1
    );
    window.selected = app_index;
    let outcome = window.handle_key(Key::Enter, Modifiers::default(), &ctx);
    let KeyOutcome::Activate(activation) = outcome else {
        panic!("app recent query activation should launch the app");
    };
    assert!(matches!(activation.action, RowAction::Launch { .. }));
    assert!(activation.hide);
    assert!(!window.visible);
}
#[test]
fn auto_commit_classifies_conversions_and_approved_bang_lookups() {
    let row = |id: &str, category: RowCategory| {
        let action = match category {
            RowCategory::Calc | RowCategory::Time => RowAction::Preview,
            _ => RowAction::Copy(id.to_string()),
        };
        LauncherRow::new(id, id, category).action(action)
    };
    for id in [
        "unit:1 cup = 250 mL",
        "calc:qalc",
        "calc:stub",
        "bang:!def:word",
        "bang:!tr:hi",
        "bang:port:22",
        "bang:b64",
        "bang:b64d",
        "bang:enc",
        "bang:dec",
        "bang:json",
        "bang:rgb",
        "bang:cron",
        "bang:jwt",
        "bang:epoch",
        "bang:sha",
        "bang:md5",
        "bang:uuid",
        "bang:wc",
        "bang:cc",
    ] {
        let category = if id.starts_with("bang:") {
            RowCategory::Bang
        } else {
            RowCategory::Calc
        };
        assert!(
            row_auto_commits(&row(id, category)),
            "{id} should auto-save"
        );
    }
    for id in [
        "shape:#ff0000",
        "time",
        "bang:!wiki:word",
        "bang:!g:word",
        "bang:!f:word",
        "bang:!gh:repo",
        "bang:!pac:pkg",
        "bang:!man:ls",
        "bang:py",
        "bang:grab",
        "bang:pick",
        "bang:mixer",
        "bang:kill:x",
        "bang:n:note",
        "bang:p:path",
        "bang:code:path",
        "bang:a:path",
    ] {
        let category = if id == "time" {
            RowCategory::Time
        } else if id.starts_with("shape:") {
            RowCategory::Calc
        } else {
            RowCategory::Bang
        };
        assert!(!row_auto_commits(&row(id, category)), "{id} needs Enter");
    }
    assert!(rows_settle_history(&[row("calc:qalc", RowCategory::Calc)]));
    assert!(rows_settle_history(&[row(
        "unit:1 cup = 250 mL",
        RowCategory::Calc
    )]));
    assert!(!rows_settle_history(&[row(
        "shape:#ff0000",
        RowCategory::Calc
    )]));
    assert!(!rows_settle_history(&[row("time", RowCategory::Time)]));
    assert!(rows_settle_history(&[row("bang:b64", RowCategory::Bang)]));
}

#[test]
fn right_arrow_on_recent_row_fills_query_without_executing() {
    let mut fixture = Fixture::new("window-recent-right");
    std::fs::write(
        fixture.dir.join("apps/annotate.desktop"),
        "[Desktop Entry]\nType=Application\nName=Annotate\nIcon=annotate\nExec=annotate\n",
    )
    .unwrap();
    fixture.apps = crate::sources::applications::AppIndex::from_dir(&fixture.dir.join("apps"));
    let history = vec!["annotate".to_string(), "1 cup to ml".to_string()];
    let ctx = fixture.context(&history);
    let mut window = LauncherWindow::new();
    window.history = history.clone();
    window.show(&ctx);
    let conversion = window
        .results
        .iter()
        .position(|row| row.title == "1 cup to ml")
        .unwrap();
    window.selected = conversion;
    let outcome = window.handle_key(Key::Right, Modifiers::default(), &ctx);
    assert!(matches!(outcome, KeyOutcome::Handled));
    assert!(window.visible);
    assert_eq!(window.input.text(), "1 cup to ml");
    assert_eq!(window.history, history);
    assert!(
        window
            .results
            .iter()
            .any(|row| row.action == RowAction::Preview)
    );
    let before = window.results.clone();
    let outcome = window.handle_key(Key::Enter, Modifiers::default(), &ctx);
    assert!(matches!(outcome, KeyOutcome::Handled));
    assert!(window.visible);
    assert_eq!(window.input.text(), "1 cup to ml");
    assert_eq!(window.results, before);
    assert_eq!(window.history, history);

    let mut window = LauncherWindow::new();
    window.history = history.clone();
    window.show(&ctx);
    let app_row = window
        .results
        .iter()
        .position(|row| row.id == "app:annotate.desktop")
        .unwrap();
    window.selected = app_row;
    let outcome = window.handle_key(Key::Right, Modifiers::default(), &ctx);
    assert!(matches!(outcome, KeyOutcome::Handled));
    assert!(window.visible);
    assert_eq!(window.input.text(), "annotate");
    assert_eq!(window.history, history);
    assert!(
        window
            .results
            .iter()
            .any(|row| row.id == "app:annotate.desktop")
    );
    let outcome = window.handle_key(Key::Enter, Modifiers::default(), &ctx);
    assert!(
        matches!(outcome, KeyOutcome::Activate(activation) if matches!(activation.action, RowAction::Launch { .. }))
    );
    assert!(!window.visible);
}
#[test]
fn empty_query_recent_conversion_and_plain_lookup_fill_and_reevaluate() {
    let fixture = Fixture::new("window-empty-recents-commit");
    let history = vec!["1 cup to ml".to_string(), "plain lookup".to_string()];
    let ctx = fixture.context(&history);
    let mut window = LauncherWindow::new();
    window.history = history.clone();
    window.show(&ctx);
    assert_eq!(window.results[0].title, "1 cup to ml");
    assert_eq!(
        window.results[0].action,
        RowAction::CommitQuery("1 cup to ml".into())
    );
    let outcome = window.handle_key(Key::Enter, Modifiers::default(), &ctx);
    assert!(matches!(outcome, KeyOutcome::Handled));
    assert!(window.visible);
    assert_eq!(window.input.text(), "1 cup to ml");
    assert_eq!(window.selected, 0);
    assert_eq!(window.results.len(), 1);
    assert_eq!(window.results[0].id, "unit:1 cup = 250 mL");
    assert_eq!(window.results[0].action, RowAction::Preview);
    assert_eq!(window.history, history);

    let mut window = LauncherWindow::new();
    window.history = history.clone();
    window.show(&ctx);
    window.selected = 1;
    let outcome = window.handle_key(Key::Enter, Modifiers::default(), &ctx);
    assert!(matches!(outcome, KeyOutcome::Handled));
    assert!(window.visible);
    assert_eq!(window.input.text(), "plain lookup");
    assert_eq!(window.selected, 0);
    assert!(window.results.is_empty());
    assert_eq!(window.history, history);
}
#[test]
fn empty_query_shows_five_recents_and_commit_records_only_final_query() {
    let fixture = Fixture::new("window-empty-recents");
    let history = vec![
        "one".to_string(),
        "two".to_string(),
        "three".to_string(),
        "four".to_string(),
        "five".to_string(),
        "six".to_string(),
    ];
    let ctx = fixture.context(&history);
    let mut window = LauncherWindow::new();
    window.history = history.clone();
    window.show(&ctx);
    assert_eq!(window.results.len(), 5);
    assert_eq!(window.results[0].title, "one");

    window.set_query("50 cup to ml", &ctx);
    window.set_query("500 cup to ml", &ctx);
    assert_eq!(window.history, history);
    let preview_index = window
        .results
        .iter()
        .position(|row| row.action == RowAction::Preview)
        .unwrap();
    let before = window.results.clone();
    window.selected = preview_index;
    let outcome = window.handle_key(Key::Enter, Modifiers::default(), &ctx);
    assert!(matches!(outcome, KeyOutcome::Handled));
    assert!(window.visible);
    assert_eq!(window.results, before);
    assert_eq!(window.history, history);
    window.tick(10_000);
    assert_eq!(window.history[0], "500 cup to ml");
    assert!(!window.history.iter().any(|entry| entry == "50 cup to ml"));
    assert_eq!(
        window
            .history
            .iter()
            .filter(|entry| *entry == "500 cup to ml")
            .count(),
        1
    );
}

#[test]
fn empty_query_recent_app_activation_moves_its_query_to_front() {
    let mut fixture = Fixture::new("window-empty-app-recent");
    std::fs::write(
        fixture.dir.join("apps/annotate.desktop"),
        "[Desktop Entry]\nType=Application\nName=Annotate\nIcon=annotate\nExec=annotate\n",
    )
    .unwrap();
    fixture.apps = crate::sources::applications::AppIndex::from_dir(&fixture.dir.join("apps"));
    let history = vec!["other".to_string(), "annotate".to_string()];
    let ctx = fixture.context(&history);
    let mut window = LauncherWindow::new();
    window.history = history.clone();
    window.show(&ctx);
    let app_index = window
        .results
        .iter()
        .position(|row| row.id == "app:annotate.desktop")
        .unwrap();
    window.selected = app_index;
    let outcome = window.handle_key(Key::Enter, Modifiers::default(), &ctx);
    assert!(
        matches!(outcome, KeyOutcome::Activate(activation) if matches!(activation.action, RowAction::Launch { .. }))
    );
    assert_eq!(window.history[0], "annotate");
    assert_eq!(window.history, vec!["annotate", "other"]);
}

#[test]
fn enter_on_fresh_non_executable_rows_is_handled_without_mutation() {
    let fixture = Fixture::new("window-enter-noop-states");
    let ctx = fixture.context(&[]);
    let mut window = LauncherWindow::new();
    window.visible = true;
    window.set_query("zzzz qqqq", &ctx);
    assert!(window.results.is_empty());
    let outcome = window.handle_key(Key::Enter, Modifiers::default(), &ctx);
    assert!(matches!(outcome, KeyOutcome::Handled));
    assert!(window.visible);
    assert_eq!(window.input.text(), "zzzz qqqq");
    assert_eq!(window.selected, 0);

    window.results = vec![
        LauncherRow::new("refuse", "Nothing to run", RowCategory::Bang).action(RowAction::Refuse),
        LauncherRow::new("calc:qalc", "USD 34.8099", RowCategory::Calc).action(RowAction::Preview),
        LauncherRow::new("set-query", "Fill query", RowCategory::History)
            .action(RowAction::SetQuery("fill me".into())),
    ];
    let rows = window.results.clone();
    for index in 0..3 {
        window.selected = index;
        let outcome = window.handle_key(Key::Enter, Modifiers::default(), &ctx);
        assert!(matches!(outcome, KeyOutcome::Handled));
        assert!(window.visible);
        assert_eq!(window.results, rows);
        assert_eq!(window.selected, index);
        assert_eq!(window.input.text(), "zzzz qqqq");
    }
}
#[test]
fn appearance_selection_colour_lands_in_the_render() {
    let mut fixture = Fixture::new("window-render-appearance");
    let mut window = LauncherWindow::new();
    window.visible = true;
    window.results = vec![emoji_row(8)];
    window.selected = 0;
    let target = RenderTarget::new(400.0, 300.0, 1.0);
    let base = window.render_png(target, &fixture.config).unwrap();
    fixture
        .config
        .set(
            "appearance.selectionColour",
            serde_json::json!("rgba(255, 0, 0, 0.5)"),
        )
        .unwrap();
    let red = window.render_png(target, &fixture.config).unwrap();
    assert_ne!(base, red);
    assert_eq!(red, window.render_png(target, &fixture.config).unwrap());
}
