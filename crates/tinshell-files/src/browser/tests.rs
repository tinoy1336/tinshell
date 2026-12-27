use super::*;
use crate::fs::{EntryKind, SortPolicy};
use tinshell_ui::input::Key;

fn options() -> BrowserOptions {
    BrowserOptions {
        width: 620.0,
        height: 390.0,
        style: FilesStyle::default(),
        home: "/tmp/tester".into(),
        data_home: "/tmp/tester/.local/share".into(),
        preview_settings: PreviewSettings::default(),
        policy: SortPolicy {
            dirs_first: true,
            show_size: true,
            show_modified: true,
        },
        show_hidden: false,
        trash: TrashConfig {
            use_trash: true,
            confirm: true,
        },
        reload_debounce_ms: 300,
    }
}

fn entry(name: &str, is_dir: bool) -> DirEntry {
    DirEntry {
        name: name.into(),
        display_name: name.into(),
        path: format!("/tmp/demo/{name}"),
        kind: if is_dir {
            EntryKind::Directory
        } else {
            EntryKind::File
        },
        is_dir,
        is_symlink: false,
        is_executable: false,
        hidden: name.starts_with('.'),
        size: 1,
        modified_ms: 10,
    }
}

#[test]
fn up_is_unavailable_at_filesystem_root() {
    let hub = ListingHub::new();
    for root in ["/", "//", ""] {
        let mut window = BrowserWindow::new(1, root, options());
        assert!(!window.can_go_up(), "{root:?} is root");
        window.up(&hub);
        assert_eq!(window.path, root);
    }
    let mut window = BrowserWindow::new(1, "/", options());
    window.set_path("/tmp/demo", &hub);
    assert!(window.can_go_up());
    window.up(&hub);
    assert_eq!(window.path, "/tmp");
}

#[test]
fn keyboard_selection_collects_multiple_entries_for_copy() {
    let hub = ListingHub::new();
    let mut window = BrowserWindow::new(1, "/tmp/demo", options());
    window.items = vec![
        entry("alpha", true),
        entry("beta.txt", false),
        entry("gamma.txt", false),
    ];
    window.rerender();
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    assert_eq!(
        window.handle_key(Key::Character('a'), ctrl, &hub),
        BrowserKeyOutcome::Handled
    );
    assert_eq!(window.selected_entries().len(), 3);
    assert_eq!(window.status_name_label().as_deref(), Some("3 selected"));
    window.select(Some(0));
    assert_eq!(window.selected_entries().len(), 1);
    assert_eq!(
        window.handle_key(Key::Down, shift, &hub),
        BrowserKeyOutcome::Handled
    );
    assert_eq!(window.selected_entries().len(), 2);
    assert!(window.is_row_selected(0));
    assert!(window.is_row_selected(1));
    assert!(!window.is_row_selected(2));
    assert_eq!(
        window.handle_key(Key::Character('c'), ctrl, &hub),
        BrowserKeyOutcome::CopySelected
    );
    let copied = window.copy_selected().unwrap();
    assert_eq!(copied.len(), 2);
    assert_eq!(
        window.handle_key(Key::Character('v'), ctrl, &hub),
        BrowserKeyOutcome::PasteClipboard
    );
}

#[test]
fn paste_conflict_waits_for_confirmation_before_overwriting() {
    let dir = std::env::temp_dir().join(format!(
        "tinshell-files-paste-confirm-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let source_dir = dir.join("source");
    let dest_dir = dir.join("dest");
    std::fs::create_dir_all(&source_dir).unwrap();
    std::fs::create_dir_all(&dest_dir).unwrap();
    let source = source_dir.join("draft.txt");
    std::fs::write(&source, b"new").unwrap();
    std::fs::write(dest_dir.join("draft.txt"), b"old").unwrap();
    let hub = ListingHub::new();
    let mut window = BrowserWindow::new(1, dest_dir.to_string_lossy(), options());
    window
        .paste_from_clipboard(&[source.to_string_lossy().into_owned()], &hub)
        .unwrap();
    assert!(window.pending_confirmation.is_some());
    assert_eq!(std::fs::read(dest_dir.join("draft.txt")).unwrap(), b"old");
    window.cancel_pending_confirmation();
    assert_eq!(std::fs::read(dest_dir.join("draft.txt")).unwrap(), b"old");
    window
        .paste_from_clipboard(&[source.to_string_lossy().into_owned()], &hub)
        .unwrap();
    window.confirm_pending_confirmation(&hub).unwrap();
    assert_eq!(std::fs::read(dest_dir.join("draft.txt")).unwrap(), b"new");
    assert_eq!(
        window.pending_reveal.as_deref(),
        Some(dest_dir.join("draft.txt").to_string_lossy().as_ref())
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn breadcrumb_menu_close_fades_out_then_dismisses_and_releases_input() {
    use tinshell_draw::Point;
    use tinshell_ui::WidgetId;
    use tinshell_ui::popup_surface::{POPUP_FADE_MS, PopupFadePhase};

    let dir = std::env::temp_dir().join(format!(
        "tinshell-files-breadcrumb-fade-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let root = dir.join("root");
    let beta = root.join("beta");
    std::fs::create_dir_all(root.join("alpha")).unwrap();
    std::fs::create_dir_all(&beta).unwrap();
    let hub = ListingHub::new();
    let mut window = BrowserWindow::new(1, beta.to_string_lossy(), options());
    window.tick(1_000, &hub);
    let arrow_index = window.path_bar.items().len() - 2;
    window.open_breadcrumb_menu(arrow_index);
    window.tick(1_000 + POPUP_FADE_MS, &hub);
    assert_eq!(window.breadcrumb_fade.unwrap().phase, PopupFadePhase::Open);
    let layout = crate::render::compute_layout(&window);
    let menu = layout.breadcrumb_menu.as_ref().unwrap();
    let row = menu.rows[0];
    let point = Point::new(row.rect.x + 4.0, row.rect.y + row.rect.height / 2.0);
    assert_eq!(
        layout.hit_map(&window).hit(point),
        Some(WidgetId(
            crate::render::BREADCRUMB_ROW_HIT_BASE + row.index as u64
        ))
    );

    let close_at = 1_000 + POPUP_FADE_MS;
    window.close_breadcrumb_menu();
    assert!(window.breadcrumb_menu.is_none());
    assert!(!window.breadcrumb_menu_interactive());
    let closing = window.closing_breadcrumb_menu.as_ref().unwrap();
    assert_eq!(closing.fade.phase, PopupFadePhase::Closing);
    assert_eq!(closing.fade.opacity(close_at), 1.0);
    assert_eq!(
        window.popup_deadline_ms(close_at),
        Some(close_at + POPUP_FADE_MS)
    );
    let closed_layout = crate::render::compute_layout(&window);
    assert!(closed_layout.breadcrumb_menu.is_none());
    let hit = closed_layout.hit_map(&window).hit(point);
    assert_ne!(hit, Some(WidgetId(crate::render::BREADCRUMB_MENU_HIT_ID)));
    assert_ne!(
        hit,
        Some(WidgetId(
            crate::render::BREADCRUMB_ROW_HIT_BASE + row.index as u64
        ))
    );

    let start_render = crate::render::render_browser_png(&window, 1.0).unwrap();
    let mid = close_at + POPUP_FADE_MS / 2;
    let opacity = window
        .closing_breadcrumb_menu
        .as_ref()
        .unwrap()
        .fade
        .opacity(mid);
    assert!(opacity > 0.0 && opacity < 1.0, "mid fade opacity {opacity}");
    window.tick(mid, &hub);
    assert!(window.closing_breadcrumb_menu.is_some());
    let mid_render = crate::render::render_browser_png(&window, 1.0).unwrap();
    assert_ne!(
        start_render, mid_render,
        "closing menu fades rendered pixels"
    );
    assert_eq!(
        window.popup_deadline_ms(mid),
        Some(close_at + POPUP_FADE_MS)
    );
    let end = close_at + POPUP_FADE_MS;
    assert_eq!(
        window
            .closing_breadcrumb_menu
            .as_ref()
            .unwrap()
            .fade
            .opacity(end),
        0.0
    );
    window.tick(end, &hub);
    assert!(window.closing_breadcrumb_menu.is_none());
    assert_eq!(window.popup_deadline_ms(end), None);
    let end_render = crate::render::render_browser_png(&window, 1.0).unwrap();
    assert_ne!(mid_render, end_render, "dismissed menu leaves the frame");
    assert!(!window.path_bar.is_editing());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn confirmation_popup_cancel_and_confirm_fade_out_then_dismiss() {
    use tinshell_draw::Point;
    use tinshell_ui::WidgetId;
    use tinshell_ui::popup_surface::{POPUP_FADE_MS, PopupFadePhase};

    let dir = std::env::temp_dir().join(format!(
        "tinshell-files-confirm-fade-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let source_dir = dir.join("source");
    let dest_dir = dir.join("dest");
    std::fs::create_dir_all(&source_dir).unwrap();
    std::fs::create_dir_all(&dest_dir).unwrap();
    let source = source_dir.join("draft.txt");
    std::fs::write(&source, b"new").unwrap();
    std::fs::write(dest_dir.join("draft.txt"), b"old").unwrap();
    let hub = ListingHub::new();
    let mut window = BrowserWindow::new(1, dest_dir.to_string_lossy(), options());
    window.tick(1_000, &hub);
    window
        .paste_from_clipboard(&[source.to_string_lossy().into_owned()], &hub)
        .unwrap();
    window.tick(1_000 + POPUP_FADE_MS, &hub);
    let layout = crate::render::compute_layout(&window);
    let popup = layout.confirm_popup.as_ref().unwrap();
    let point = Point::new(
        popup.confirm.x + popup.confirm.width / 2.0,
        popup.confirm.y + popup.confirm.height / 2.0,
    );
    assert_eq!(layout.hit_map(&window).hit(point), Some(WidgetId(601)));

    let close_at = 1_000 + POPUP_FADE_MS;
    window.cancel_pending_confirmation();
    assert!(window.pending_confirmation.is_none());
    assert!(!window.confirmation_interactive());
    let closing = window.closing_confirmation.as_ref().unwrap();
    assert_eq!(closing.fade.phase, PopupFadePhase::Closing);
    assert_eq!(closing.fade.opacity(close_at), 1.0);
    assert_eq!(
        window.popup_deadline_ms(close_at),
        Some(close_at + POPUP_FADE_MS)
    );
    let closed_layout = crate::render::compute_layout(&window);
    assert!(closed_layout.confirm_popup.is_none());
    let hit = closed_layout.hit_map(&window).hit(point);
    assert!(!matches!(hit, Some(WidgetId(600..=602))));
    let start_render = crate::render::render_browser_png(&window, 1.0).unwrap();
    let mid = close_at + POPUP_FADE_MS / 2;
    let opacity = window
        .closing_confirmation
        .as_ref()
        .unwrap()
        .fade
        .opacity(mid);
    assert!(opacity > 0.0 && opacity < 1.0, "mid fade opacity {opacity}");
    window.tick(mid, &hub);
    assert!(window.closing_confirmation.is_some());
    let mid_render = crate::render::render_browser_png(&window, 1.0).unwrap();
    assert_ne!(
        start_render, mid_render,
        "closing confirmation fades rendered pixels"
    );
    let end = close_at + POPUP_FADE_MS;
    assert_eq!(
        window
            .closing_confirmation
            .as_ref()
            .unwrap()
            .fade
            .opacity(end),
        0.0
    );
    window.tick(end, &hub);
    assert!(window.closing_confirmation.is_none());
    assert_eq!(window.popup_deadline_ms(end), None);
    let end_render = crate::render::render_browser_png(&window, 1.0).unwrap();
    assert_ne!(
        mid_render, end_render,
        "dismissed confirmation leaves the frame"
    );
    assert_eq!(std::fs::read(dest_dir.join("draft.txt")).unwrap(), b"old");

    window
        .paste_from_clipboard(&[source.to_string_lossy().into_owned()], &hub)
        .unwrap();
    window.confirm_pending_confirmation(&hub).unwrap();
    assert!(window.pending_confirmation.is_none());
    assert_eq!(
        window.closing_confirmation.as_ref().unwrap().fade.phase,
        PopupFadePhase::Closing
    );
    window.tick(end + POPUP_FADE_MS, &hub);
    assert!(window.closing_confirmation.is_none());
    assert_eq!(std::fs::read(dest_dir.join("draft.txt")).unwrap(), b"new");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn teardown_releases_rows_preview_and_frame_state() {
    let mut window = BrowserWindow::new(1, "/tmp/demo", options());
    window.items = vec![entry("alpha", true), entry("note.txt", false)];
    window.rerender();
    window.select(Some(1));
    window.policy.show_size = false;
    assert_eq!(window.rows.len(), 2);
    window.teardown();
    assert!(window.destroyed);
    assert!(window.rows.is_empty());
    assert!(window.items.is_empty());
    assert!(window.preview.current.is_none());
    assert!(matches!(
        window.preview.content,
        crate::preview::PreviewContent::Empty
    ));
    assert!(window.frame.is_destroyed());
    assert_eq!(window.monitor.path(), None);
    window.teardown();
}

#[test]
fn key_map_covers_shortcuts_path_edit_and_selection() {
    let hub = ListingHub::new();
    let mut window = BrowserWindow::new(1, "/tmp/demo", options());
    window.items = vec![entry("alpha", true), entry("note.txt", false)];
    window.rerender();
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    let ctrl_shift = Modifiers {
        ctrl: true,
        shift: true,
        ..Modifiers::default()
    };
    assert_eq!(
        window.handle_key(Key::Character('h'), ctrl, &hub),
        BrowserKeyOutcome::ToggleHidden
    );
    assert_eq!(
        window.handle_key(Key::Character('n'), ctrl, &hub),
        BrowserKeyOutcome::NewFolderPrompt
    );
    assert_eq!(
        window.handle_key(Key::Character('N'), ctrl_shift, &hub),
        BrowserKeyOutcome::NewWindow("/tmp/demo".to_string())
    );
    assert_eq!(
        window.handle_key(Key::Down, Modifiers::default(), &hub),
        BrowserKeyOutcome::Handled
    );
    assert_eq!(window.selected().unwrap().name, "note.txt");
    assert_eq!(
        window.handle_key(Key::Up, Modifiers::default(), &hub),
        BrowserKeyOutcome::Handled
    );
    assert_eq!(window.selected().unwrap().name, "alpha");
    assert!(window.step_selection(-1));
    assert_eq!(window.selected().unwrap().name, "alpha");
    assert_eq!(
        window.handle_key(Key::Character('l'), ctrl, &hub),
        BrowserKeyOutcome::Handled
    );
    assert!(window.path_bar.is_editing());
    assert_eq!(
        window.handle_key(Key::Character('x'), Modifiers::default(), &hub),
        BrowserKeyOutcome::Handled
    );
    assert!(window.path_bar.input().text().ends_with('x'));
    assert_eq!(
        window.handle_key(Key::Escape, Modifiers::default(), &hub),
        BrowserKeyOutcome::Handled
    );
    assert!(!window.path_bar.is_editing());
    window.set_error(Some("boom".into()));
    assert_eq!(window.status_text(), "error: boom");
    window.set_error(None);
    assert!(window.status_text().contains("2 items"));
}

#[test]
fn large_multi_selection_status_label_uses_selection_count() {
    let hub = ListingHub::new();
    let mut window = BrowserWindow::new(1, "/tmp/demo", options());
    window.items = (0..2500)
        .map(|index| entry(&format!("file-{index:04}.txt"), false))
        .collect();
    window.rerender();
    window.select_all();
    assert_eq!(window.selected_count(), 2500);
    assert_eq!(window.status_name_label().as_deref(), Some("2500 selected"));
    assert_eq!(window.selected_entries().len(), 2500);
    window.select(Some(17));
    assert_eq!(window.selected_count(), 1);
    assert_eq!(window.status_name_label().as_deref(), Some("file-0017.txt"));
    let _ = hub;
}
