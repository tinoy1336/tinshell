use super::*;
use crate::history::HistoryStatus;

struct Scratch {
    dir: PathBuf,
    paths: Paths,
    store: ConfigStore,
    state: NotesState,
}

fn scratch(name: &str) -> Scratch {
    let dir = std::env::temp_dir().join(format!(
        "tinshell-notes-editor-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let env = tinshell_paths::MapEnv::new()
        .with("HOME", dir.join("home").to_string_lossy())
        .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
        .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
        .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
        .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
        .with("XDG_RUNTIME_DIR", dir.join("runtime").to_string_lossy())
        .with("TINSHELL_DEV", "1")
        .with("TINSHELL_VAR_DIR", dir.join("var").to_string_lossy())
        .with("TINSHELL_RUN_DIR", dir.join("run").to_string_lossy())
        .with(
            "TINSHELL_GREETER_DIR",
            dir.join("greeter").to_string_lossy(),
        )
        .with("TINSHELL_SPLASH_DIR", dir.join("splash").to_string_lossy())
        .with(
            "TINSHELL_CRASH_LOG",
            dir.join("crash.log").to_string_lossy(),
        );
    let paths = Paths::resolve(&env).unwrap();
    let store = crate::config::open(&paths);
    let state = NotesState::for_paths(&paths);
    Scratch {
        dir,
        paths,
        store,
        state,
    }
}

fn editor_at(scratch: &Scratch, name: &str, contents: &str) -> NoteEditor {
    let path = store::storage_dir(&scratch.paths, &scratch.store).join(name);
    NoteEditor::create(
        EditorEnv {
            paths: &scratch.paths,
            store: &scratch.store,
            state: &scratch.state,
            instance: "notes-test",
        },
        &path.to_string_lossy(),
        name,
        contents,
        EditorOptions::default(),
        1000,
    )
}

#[test]
fn title_uses_first_trimmed_line_or_basename_and_slices_to_48() {
    let scratch = scratch("title");
    let mut editor = editor_at(&scratch, "ideas.md", "initial body");
    assert_eq!(editor.base_name(), "ideas");
    assert_eq!(editor.title(), "ideas");
    let ctrl = Modifiers::default();
    editor.handle_key(Key::End, ctrl, 1000);
    editor.handle_key(Key::Character('!'), ctrl, 1000);
    assert_eq!(editor.title(), "initial body!");
    let mut other = editor_at(&scratch, "blank.md", "");
    assert_eq!(other.title(), "blank");
    other.handle_key(Key::Character(' '), Modifiers::default(), 1000);
    other.handle_key(Key::Character('h'), Modifiers::default(), 1000);
    other.handle_key(Key::Character('i'), Modifiers::default(), 1000);
    assert_eq!(other.title(), "hi");
    let long = "a".repeat(60);
    let mut third = editor_at(&scratch, "long.md", &long);
    third.handle_key(Key::Character('x'), Modifiers::default(), 1000);
    assert_eq!(third.title().chars().count(), 48);
    let _ = std::fs::remove_dir_all(scratch.dir);
}

#[test]
fn typing_tracks_history_and_throttled_save_writes_content_and_chain() {
    let mut scratch = scratch("edit");
    let mut editor = editor_at(&scratch, "note.md", "");
    let mods = Modifiers::default();
    assert_eq!(
        editor.handle_key(Key::Character('a'), mods, 1000),
        NoteKeyAction::Handled
    );
    assert_eq!(editor.save_deadline(), Some(1400));
    assert_eq!(
        editor.handle_key(Key::Character('b'), mods, 1100),
        NoteKeyAction::Handled
    );
    assert_eq!(
        editor.save_deadline(),
        Some(1400),
        "throttle timer is not restarted"
    );
    assert_eq!(editor.history().steps.len(), 1, "typing coalesces");
    assert_eq!(editor.history().steps[0].i, "ab");
    assert!(!editor.tick(1399, &mut scratch.state, &scratch.store));
    assert!(editor.tick(1400, &mut scratch.state, &scratch.store));
    let path = PathBuf::from(editor.path());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "ab");
    let history = history_store::history_path_for(&scratch.paths, editor.path());
    assert!(history.exists());
    let raw = std::fs::read_to_string(&history).unwrap();
    let parsed = crate::history::parse_history(&raw).unwrap();
    assert_eq!(parsed.at, 1);
    assert_eq!(parsed.owner.instance, "notes-test");
    assert!(parsed.updated > 0);
    assert!(!editor.tick(2000, &mut scratch.state, &scratch.store));
    let _ = std::fs::remove_dir_all(scratch.dir);
}

#[test]
fn key_chords_undo_redo_save_named_and_reopen() {
    let mut scratch = scratch("chords");
    let mut editor = editor_at(&scratch, "chords.md", "");
    let mods = Modifiers::default();
    editor.handle_key(Key::Character('a'), mods, 1000);
    assert!(editor.tick(1400, &mut scratch.state, &scratch.store));
    editor.handle_key(Key::End, mods, 1500);
    editor.handle_key(Key::Character('b'), mods, 2000);
    assert_eq!(editor.save_deadline(), Some(2400));
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    assert_eq!(
        editor.handle_key(Key::Character('z'), ctrl, 2100),
        NoteKeyAction::Handled
    );
    assert_eq!(editor.text(), "a");
    assert_eq!(editor.save_deadline(), Some(2400));
    assert_eq!(
        editor.handle_key(Key::Character('y'), ctrl, 2200),
        NoteKeyAction::Handled
    );
    assert_eq!(editor.text(), "ab");
    assert_eq!(
        editor.handle_key(Key::Character('z'), ctrl, 2300),
        NoteKeyAction::Handled
    );
    assert_eq!(editor.text(), "a");
    let ctrl_shift = Modifiers {
        ctrl: true,
        shift: true,
        ..Modifiers::default()
    };
    assert_eq!(
        editor.handle_key(Key::Character('Z'), ctrl_shift, 2400),
        NoteKeyAction::Handled
    );
    assert_eq!(editor.text(), "ab");
    let ctrl_shift_t = Modifiers {
        ctrl: true,
        shift: true,
        ..Modifiers::default()
    };
    assert_eq!(
        editor.handle_key(Key::Character('T'), ctrl_shift_t, 2500),
        NoteKeyAction::Reopen
    );
    assert_eq!(
        editor.handle_key(Key::Character('S'), ctrl_shift_t, 2600),
        NoteKeyAction::SaveAs
    );
    assert!(
        !editor.save_named(),
        "Ctrl+S is inert before save-as names a file"
    );
    let named = scratch.dir.join("named.md");
    editor.named_path = Some(named.to_string_lossy().into_owned());
    assert!(editor.handle_key(Key::Character('s'), ctrl, 2700) == NoteKeyAction::Handled);
    assert_eq!(std::fs::read_to_string(&named).unwrap(), "ab");
    editor.teardown(&mut scratch.state, 2800);
    assert!(editor.is_torn());
    assert_eq!(
        editor.handle_key(Key::Character('c'), mods, 2900),
        NoteKeyAction::Ignored
    );
    assert!(!editor.undo(3000));
    assert!(!editor.tick(9999, &mut scratch.state, &scratch.store));
    let _ = std::fs::remove_dir_all(scratch.dir);
}

#[test]
fn teardown_is_idempotent_flushes_and_latches() {
    let mut scratch = scratch("teardown");
    let mut editor = editor_at(&scratch, "close.md", "");
    editor.handle_key(Key::Character('x'), Modifiers::default(), 1000);
    assert_eq!(std::fs::read_to_string(editor.path()).unwrap(), "");
    editor.teardown(&mut scratch.state, 1100);
    assert_eq!(std::fs::read_to_string(editor.path()).unwrap(), "x");
    let history = history_store::history_path_for(&scratch.paths, editor.path());
    let first_mtime = std::fs::metadata(&history).unwrap().modified().unwrap();
    editor.teardown(&mut scratch.state, 1200);
    assert_eq!(
        std::fs::metadata(&history).unwrap().modified().unwrap(),
        first_mtime
    );
    editor.teardown(&mut scratch.state, 1300);
    assert_eq!(std::fs::read_to_string(editor.path()).unwrap(), "x");
    let _ = std::fs::remove_dir_all(scratch.dir);
}

#[test]
fn focus_lost_flushes_pending_edit_and_reconciles_external_change() {
    let mut scratch = scratch("focus");
    let mut editor = editor_at(&scratch, "focus.md", "");
    editor.handle_key(Key::Character('a'), Modifiers::default(), 1000);
    editor.focus_lost(1100, &mut scratch.state, &scratch.store);
    assert_eq!(std::fs::read_to_string(editor.path()).unwrap(), "a");
    assert!(editor.save_deadline().is_none());
    std::fs::write(editor.path(), "outside").unwrap();
    editor.focus_lost(1200, &mut scratch.state, &scratch.store);
    assert_eq!(editor.history().base, "outside");
    assert!(editor.history().steps.is_empty());
    assert_eq!(editor.history().folded, 1);
    assert!(!editor.undo(1500));
    let _ = std::fs::remove_dir_all(scratch.dir);
}

#[test]
fn save_as_cancels_ignores_errors_writes_remembers_and_notifies() {
    struct Fake {
        answer: Option<String>,
        notified: Vec<String>,
    }
    impl NotePrompter for Fake {
        fn ask_input(&mut self, _prompt: &SaveAsPrompt) -> Option<String> {
            self.answer.clone()
        }
        fn notify_saved(&mut self, target: &str) {
            self.notified.push(target.to_string());
        }
    }
    let mut scratch = scratch("saveas");
    let mut editor = editor_at(&scratch, "save.md", "hello");
    let mut fake = Fake {
        answer: None,
        notified: Vec::new(),
    };
    assert_eq!(
        editor.save_as_with(&mut scratch.state, &scratch.store, &mut fake, 1000),
        SaveAsOutcome::Cancelled
    );
    fake.answer = Some("error: cancelled".into());
    assert_eq!(
        editor.save_as_with(&mut scratch.state, &scratch.store, &mut fake, 1000),
        SaveAsOutcome::Cancelled
    );
    let target = scratch.dir.join("export/out.md");
    fake.answer = Some(target.to_string_lossy().into_owned());
    let outcome = editor.save_as_with(&mut scratch.state, &scratch.store, &mut fake, 1000);
    assert_eq!(
        outcome,
        SaveAsOutcome::Saved(target.to_string_lossy().into_owned())
    );
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "hello");
    assert_eq!(fake.notified, vec![target.to_string_lossy().into_owned()]);
    assert_eq!(
        SessionTracker::named_target_for(&scratch.state, editor.path()).as_deref(),
        Some(target.to_string_lossy().as_ref())
    );
    let prompt = editor.save_as_prompt(&scratch.store);
    assert_eq!(prompt.title, "save note as file");
    assert_eq!(prompt.body, "write this note to a markdown file");
    assert_eq!(
        prompt.body,
        tinshell_ui::footer_flash::house_message(prompt.body.clone()),
        "save-as description must already follow the house message convention"
    );
    assert!(!prompt.body.ends_with(['.', '!', '?', ';']));
    assert!(prompt.placeholder.ends_with("home/notes/hello.md"));
    let _ = std::fs::remove_dir_all(scratch.dir);
}

#[test]
fn restore_gate_reveals_with_fade_opacity() {
    let scratch = scratch("gate");
    let path = store::storage_dir(&scratch.paths, &scratch.store).join("gate.md");
    let mut editor = NoteEditor::create(
        EditorEnv {
            paths: &scratch.paths,
            store: &scratch.store,
            state: &scratch.state,
            instance: "notes-test",
        },
        &path.to_string_lossy(),
        "gate.md",
        "x",
        EditorOptions {
            grab_focus: false,
            restoring: true,
        },
        1000,
    );
    assert!(editor.is_restoring());
    assert_eq!(editor.pad_opacity(1000), 0.0);
    assert_eq!(editor.reveal_deadline(1000), None);
    editor.reveal(2000);
    assert!(!editor.is_restoring());
    assert!((editor.pad_opacity(2000) - 0.0).abs() < 1e-9);
    assert_eq!(editor.reveal_deadline(2000), Some(2016));
    let mid = editor.pad_opacity(2075);
    assert!(mid > 0.5 && mid < 1.0);
    assert_eq!(editor.reveal_deadline(2140), Some(2150));
    assert_eq!(editor.pad_opacity(2150), 1.0);
    assert_eq!(editor.reveal_deadline(2150), None);
    let _ = std::fs::remove_dir_all(scratch.dir);
}

#[test]
fn markdown_text_edits_selection_undo_redo_and_save_stay_plain_text() {
    let mut scratch = scratch("markdown");
    let title_line = "# Heading";
    let contents = format!("{title_line}\n\n- item one\n- item two\n");
    let mut editor = editor_at(&scratch, "markdown.md", &contents);
    assert_eq!(
        editor.title(),
        "markdown",
        "initial map title is always the basename"
    );
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    assert_eq!(
        editor.handle_key(Key::Character('a'), ctrl, 1000),
        NoteKeyAction::Handled
    );
    assert_eq!(
        editor.buffer().selection(),
        Some((0, contents.chars().count()))
    );
    assert_eq!(
        editor.handle_key(Key::Character('x'), Modifiers::default(), 1100),
        NoteKeyAction::Handled
    );
    assert_eq!(editor.text(), "x");
    assert_eq!(editor.title(), "x");
    editor.teardown(&mut scratch.state, 1200);
    assert_eq!(std::fs::read_to_string(editor.path()).unwrap(), "x");
    let history = history_store::history_path_for(&scratch.paths, editor.path());
    let chain = crate::history::parse_history(&std::fs::read_to_string(history).unwrap()).unwrap();
    assert_eq!(crate::history::reconstruct(&chain), "x");
    assert_eq!(chain.steps.len(), 1);
    assert_eq!(chain.steps[0].d, contents);
    let _ = std::fs::remove_dir_all(scratch.dir);
}

#[test]
fn multiline_navigation_typing_and_unicode_history_round_trip() {
    let mut scratch = scratch("multiline");
    let mut editor = editor_at(&scratch, "lines.md", "alpha\nbeta");
    let mods = Modifiers::default();
    editor.handle_key(Key::Down, mods, 1000);
    editor.handle_key(Key::End, mods, 1000);
    editor.handle_key(Key::Character('!'), mods, 1000);
    editor.handle_key(Key::Enter, mods, 1000);
    for ch in "caf\u{e9}".chars() {
        editor.handle_key(Key::Character(ch), mods, 1000);
    }
    assert_eq!(editor.text(), "alpha\nbeta!\ncaf\u{e9}");
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    assert!(editor.undo(1100));
    assert_eq!(editor.text(), "alpha\nbeta!");
    assert!(editor.redo(1200));
    assert_eq!(editor.text(), "alpha\nbeta!\ncaf\u{e9}");
    editor.teardown(&mut scratch.state, 1300);
    let history = history_store::history_path_for(&scratch.paths, editor.path());
    let chain = crate::history::parse_history(&std::fs::read_to_string(history).unwrap()).unwrap();
    assert_eq!(
        crate::history::reconstruct(&chain),
        "alpha\nbeta!\ncaf\u{e9}"
    );
    let _ = ctrl;
    let _ = std::fs::remove_dir_all(scratch.dir);
}

#[test]
fn up_on_first_line_moves_caret_to_line_start_and_shift_extends() {
    let mut scratch = scratch("up-first");
    let mut editor = editor_at(&scratch, "lines.md", "alpha\nbeta gamma");
    let style = crate::style::NotesStyle::from_store(&scratch.store);
    editor.buffer_mut().set_cursor(2);
    assert_eq!(
        editor.handle_key_in_view(Key::Up, Modifiers::default(), 1000, &style, 250.0, 250.0),
        NoteKeyAction::Handled
    );
    assert_eq!(editor.buffer().cursor(), 0);
    editor.buffer_mut().set_cursor(2);
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    assert_eq!(
        editor.handle_key_in_view(Key::Up, shift, 1000, &style, 250.0, 250.0),
        NoteKeyAction::Handled
    );
    assert_eq!(editor.buffer().selection(), Some((0, 2)));
    editor.teardown(&mut scratch.state, 1100);
    let _ = std::fs::remove_dir_all(scratch.dir);
}

#[test]
fn down_on_last_line_moves_caret_to_line_end_and_shift_extends() {
    let mut scratch = scratch("down-last");
    let mut editor = editor_at(&scratch, "lines.md", "alpha\nbeta gamma");
    let style = crate::style::NotesStyle::from_store(&scratch.store);
    editor.buffer_mut().set_cursor(7);
    assert_eq!(
        editor.handle_key_in_view(Key::Down, Modifiers::default(), 1000, &style, 250.0, 250.0,),
        NoteKeyAction::Handled
    );
    assert_eq!(editor.buffer().cursor(), 16);
    editor.handle_key_in_view(Key::Down, Modifiers::default(), 1000, &style, 250.0, 250.0);
    assert_eq!(editor.buffer().cursor(), 16);
    editor.buffer_mut().set_cursor(7);
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    assert_eq!(
        editor.handle_key_in_view(Key::Down, shift, 1000, &style, 250.0, 250.0,),
        NoteKeyAction::Handled
    );
    assert_eq!(editor.buffer().selection(), Some((7, 16)));
    editor.buffer_mut().set_cursor(8);
    assert_eq!(
        editor.handle_key_in_view(Key::Home, Modifiers::default(), 1000, &style, 250.0, 250.0,),
        NoteKeyAction::Handled
    );
    assert_eq!(editor.buffer().cursor(), 6);
    assert_eq!(
        editor.handle_key_in_view(Key::End, Modifiers::default(), 1000, &style, 250.0, 250.0,),
        NoteKeyAction::Handled
    );
    assert_eq!(editor.buffer().cursor(), 16);
    editor.teardown(&mut scratch.state, 1100);
    let _ = std::fs::remove_dir_all(scratch.dir);
}

#[test]
fn read_only_foreign_history_is_used_for_undo_but_never_written() {
    let mut scratch = scratch("readonly");
    let path = store::storage_dir(&scratch.paths, &scratch.store).join("shared.md");
    let path_string = path.to_string_lossy().into_owned();
    let owner = HistoryOwner {
        instance: "other".into(),
        pid: 1,
    };
    let mut foreign = NoteHistory {
        v: crate::history::HISTORY_VERSION,
        path: path_string.clone(),
        base: "hello".into(),
        steps: Vec::new(),
        at: 0,
        folded: 0,
        cursor: 0,
        owner,
        updated: 7,
    };
    foreign = crate::history::record(
        &foreign,
        "hello",
        "hello!",
        5,
        6,
        1000,
        crate::history::HistoryOrigin::User,
    );
    let history_path = history_store::history_path_for(&scratch.paths, &path_string);
    std::fs::create_dir_all(history_path.parent().unwrap()).unwrap();
    std::fs::write(&history_path, crate::history::serialize(&foreign)).unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "hello!").unwrap();
    let mut editor = NoteEditor::create(
        EditorEnv {
            paths: &scratch.paths,
            store: &scratch.store,
            state: &scratch.state,
            instance: "notes-test",
        },
        &path_string,
        "shared.md",
        "hello!",
        EditorOptions::default(),
        1000,
    );
    assert!(!editor.history_writable());
    assert!(editor.history_info().read_only);
    assert!(editor.undo(1100));
    assert_eq!(editor.text(), "hello");
    assert!(editor.tick(5000, &mut scratch.state, &scratch.store));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "hello");
    assert_eq!(
        crate::history::parse_history(&std::fs::read_to_string(&history_path).unwrap()),
        Some(foreign)
    );
    let _ = std::fs::remove_dir_all(scratch.dir);
}

#[test]
fn save_as_write_failure_keeps_named_target_and_does_not_notify() {
    struct Fake {
        answer: Option<String>,
        notified: Vec<String>,
    }
    impl NotePrompter for Fake {
        fn ask_input(&mut self, _prompt: &SaveAsPrompt) -> Option<String> {
            self.answer.clone()
        }
        fn notify_saved(&mut self, target: &str) {
            self.notified.push(target.to_string());
        }
    }
    let mut scratch = scratch("saveas-fail");
    let mut editor = editor_at(&scratch, "fail.md", "text");
    let existing_dir = scratch.dir.join("target-dir");
    std::fs::create_dir_all(&existing_dir).unwrap();
    let mut prompt = Fake {
        answer: Some(existing_dir.to_string_lossy().into_owned()),
        notified: Vec::new(),
    };
    let outcome = editor.save_as_with(&mut scratch.state, &scratch.store, &mut prompt, 1000);
    assert_eq!(outcome, SaveAsOutcome::Failed);
    assert!(editor.named_path().is_none());
    assert!(prompt.notified.is_empty());
    assert!(SessionTracker::named_target_for(&scratch.state, editor.path()).is_none());
    let _ = std::fs::remove_dir_all(scratch.dir);
}

#[test]
fn encode_prompt_and_chain_status_helpers_are_consistent() {
    assert_eq!(tinshell_app::base64::encode(b""), "");
    assert_eq!(tinshell_app::base64::encode(b"f"), "Zg==");
    assert_eq!(tinshell_app::base64::encode(b"fo"), "Zm8=");
    assert_eq!(tinshell_app::base64::encode(b"foo"), "Zm9v");
    let _ = HistoryStatus::Loaded;
    assert_eq!(css_ease_out(0.0), 0.0);
    assert_eq!(css_ease_out(1.0), 1.0);
}

fn fixture_png(width: i32, height: i32) -> Vec<u8> {
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, width, height).unwrap();
    let mut bytes = Vec::new();
    surface.write_to_png(&mut bytes).unwrap();
    bytes
}

#[test]
fn image_paste_creates_sidecar_markdown_and_undo_keeps_assets() {
    let scratch = scratch("image-paste");
    let mut editor = editor_at(&scratch, "pic.md", "head");
    editor.buffer_mut().set_cursor(4);
    let image = ClipboardImage {
        bytes: fixture_png(10, 5),
        format: images::ImageFormat::Png,
    };
    assert!(editor.paste_image(&image, 1000));
    let text = editor.text().to_string();
    assert!(text.starts_with("head\n![image](pic.assets/image-"));
    assert!(text.ends_with(".png)\n"));
    let asset = images::assets_dir_for_note(Path::new(editor.path()));
    let count = std::fs::read_dir(&asset).unwrap().count();
    assert_eq!(count, 1);
    assert_eq!(editor.buffer().cursor(), text.chars().count());
    assert_eq!(editor.save_deadline(), Some(1400));

    let selection = editor
        .buffer()
        .text()
        .lines()
        .nth(1)
        .map(|line| {
            let start = 5usize;
            (start, start + line.chars().count())
        })
        .unwrap();
    editor.buffer_mut().select_range(selection.0, selection.1);
    let copied = editor.selected_image_for_copy().unwrap();
    assert_eq!(copied.bytes, image.bytes);
    assert!(editor.delete_selection(1100));
    assert_eq!(editor.text(), "head\n");
    assert!(!images::has_resolved_images(
        Some(Path::new(editor.path())),
        editor.text()
    ));
    assert!(editor.undo(1200));
    assert!(editor.text().contains("![image](pic.assets/image-"));
    assert!(images::has_resolved_images(
        Some(Path::new(editor.path())),
        editor.text()
    ));
    assert_eq!(std::fs::read_dir(&asset).unwrap().count(), 1);

    let bad = ClipboardImage {
        bytes: b"not an image".to_vec(),
        format: images::ImageFormat::Png,
    };
    let before = editor.text().to_string();
    assert!(!editor.paste_image(&bad, 1300));
    assert_eq!(editor.text(), before);
    let _ = std::fs::remove_dir_all(scratch.dir);
}

#[test]
fn image_navigation_skips_token_and_backspace_delete_remove_whole_line() {
    let scratch = scratch("image-keys");
    let mut editor = editor_at(&scratch, "keys.md", "");
    let image = ClipboardImage {
        bytes: fixture_png(8, 4),
        format: images::ImageFormat::Png,
    };
    assert!(editor.paste_image(&image, 1000));
    let text = editor.text().to_string();
    assert!(text.starts_with("![image](keys.assets/"));
    let markdown_len = text.trim_end_matches('\n').chars().count();
    editor.buffer_mut().set_cursor(0);
    let mods = Modifiers::default();
    assert_eq!(
        editor.handle_key(Key::Right, mods, 1100),
        NoteKeyAction::Handled
    );
    assert_eq!(editor.buffer().cursor(), markdown_len);
    assert_eq!(
        editor.handle_key(Key::Left, mods, 1200),
        NoteKeyAction::Handled
    );
    assert_eq!(editor.buffer().cursor(), 0);
    editor.buffer_mut().set_cursor(markdown_len);
    assert_eq!(
        editor.handle_key(Key::Backspace, mods, 1300),
        NoteKeyAction::Handled
    );
    assert_eq!(editor.text(), "");
    assert!(editor.undo(1400));
    assert_eq!(editor.text(), text);
    editor.buffer_mut().set_cursor(0);
    assert_eq!(
        editor.handle_key(Key::Delete, mods, 1500),
        NoteKeyAction::Handled
    );
    assert_eq!(editor.text(), "");
    let _ = std::fs::remove_dir_all(scratch.dir);
}

#[test]
fn image_export_copies_assets_and_rewrites_links_for_save_as_and_ctrl_s() {
    struct Fake {
        answer: Option<String>,
        notified: Vec<String>,
    }
    impl NotePrompter for Fake {
        fn ask_input(&mut self, _prompt: &SaveAsPrompt) -> Option<String> {
            self.answer.clone()
        }
        fn notify_saved(&mut self, target: &str) {
            self.notified.push(target.to_string());
        }
    }
    let mut scratch = scratch("image-export");
    let mut editor = editor_at(&scratch, "work.md", "");
    let first = ClipboardImage {
        bytes: fixture_png(4, 2),
        format: images::ImageFormat::Png,
    };
    assert!(editor.paste_image(&first, 1000));
    let target = scratch.dir.join("out/Exported.md");
    let mut fake = Fake {
        answer: Some(target.to_string_lossy().into_owned()),
        notified: Vec::new(),
    };
    let outcome = editor.save_as_with(&mut scratch.state, &scratch.store, &mut fake, 1100);
    assert_eq!(
        outcome,
        SaveAsOutcome::Saved(target.to_string_lossy().into_owned())
    );
    let exported = std::fs::read_to_string(&target).unwrap();
    assert!(exported.contains("![image](Exported.assets/image-"));
    assert!(!exported.contains("work.assets"));
    let target_assets = images::assets_dir_for_note(&target);
    assert_eq!(std::fs::read_dir(&target_assets).unwrap().count(), 1);

    let second = ClipboardImage {
        bytes: fixture_png(6, 3),
        format: images::ImageFormat::Png,
    };
    assert!(editor.paste_image(&second, 1200));
    assert!(editor.save_named());
    let exported_again = std::fs::read_to_string(&target).unwrap();
    assert_eq!(
        exported_again
            .matches("![image](Exported.assets/image-")
            .count(),
        2
    );
    assert_eq!(std::fs::read_dir(&target_assets).unwrap().count(), 2);
    assert!(
        std::fs::read_to_string(editor.path()).unwrap().is_empty(),
        "working note not flushed yet"
    );
    editor.teardown(&mut scratch.state, 1300);
    let working = std::fs::read_to_string(editor.path()).unwrap();
    assert!(working.contains("![image](work.assets/image-"));
    let _ = std::fs::remove_dir_all(scratch.dir);
}

#[test]
fn large_note_history_uses_bounded_snapshot_without_duplicate_text_copy() {
    let scratch = scratch("large-history");
    let contents = "a".repeat(crate::history::MAX_TEXT_CHARS + 1);
    let mut editor = editor_at(&scratch, "large.md", &contents);
    assert!(!editor.last_text_valid);
    assert!(editor.last_text.is_empty());
    assert!(editor.history_base_deferred);
    assert!(editor.history.base.is_empty());
    assert_eq!(editor.history.steps.len(), 0);
    let revision = editor.text_revision();
    assert!(editor.type_text("b", 2000));
    assert!(editor.text_revision() > revision);
    assert!(!editor.last_text_valid);
    assert!(editor.last_text.is_empty());
    assert!(!editor.history_base_deferred);
    assert_eq!(editor.history.steps.len(), 0);
    assert_eq!(editor.history.base.len(), contents.len() + 1);
    let _ = std::fs::remove_dir_all(scratch.dir);
}

#[test]
fn existing_large_single_line_note_open_skips_rewrite_and_defers_hidden_layout() {
    use std::os::unix::fs::MetadataExt;
    let mut scratch = scratch("open-large-existing");
    let storage = store::storage_dir(&scratch.paths, &scratch.store);
    std::fs::create_dir_all(&storage).unwrap();
    let path = storage.join("huge.md");
    let contents = "a".repeat(300_000);
    let length = contents.len();
    std::fs::write(&path, &contents).unwrap();
    let inode_before = std::fs::metadata(&path).unwrap().ino();
    let path_string = path.to_string_lossy().into_owned();
    let history_path = history_store::history_path_for(&scratch.paths, &path_string);
    let mut entry =
        crate::state::OpenNoteEntry::new(path_string.clone(), 2.0, 10.0, 20.0, 250.0, 250.0);
    entry.cursor = Some(42);
    entry.scroll_offset = Some(12.0);
    scratch.state.set_notes(&[entry]);
    let mut editor = NoteEditor::create(
        EditorEnv {
            paths: &scratch.paths,
            store: &scratch.store,
            state: &scratch.state,
            instance: "notes-test",
        },
        &path_string,
        "huge.md",
        contents,
        EditorOptions {
            grab_focus: false,
            restoring: true,
        },
        1000,
    );
    assert_eq!(std::fs::metadata(&path).unwrap().ino(), inode_before);
    assert!(!history_path.exists());
    assert!(editor.history_base_deferred);
    assert!(editor.history.base.is_empty());
    assert_eq!(editor.text().len(), length);
    assert_eq!(editor.buffer().cursor(), 42);
    assert_eq!(editor.scroll_offset(), 12.0);
    let style = crate::style::NotesStyle::default();
    let target = tinshell_ui::RenderTarget::new(250.0, 250.0, 1.0);
    let hidden_surface =
        crate::render::render_editor_surface(&editor, &style, target, 1000).unwrap();
    let mut hidden_center = (0u8, 0u8, 0u8, 0u8);
    let mut hidden_max_alpha = 0u8;
    let stride = hidden_surface.stride() as usize;
    hidden_surface
        .with_data(|data| {
            let offset = 125 * stride + 125 * 4;
            hidden_center = (
                data[offset + 2],
                data[offset + 1],
                data[offset],
                data[offset + 3],
            );
            for y in 0..250 {
                for x in 0..250 {
                    hidden_max_alpha = hidden_max_alpha.max(data[y * stride + x * 4 + 3]);
                }
            }
        })
        .unwrap();
    assert!(hidden_center.3 >= 126, "first frame missing card fill");
    assert!(hidden_center.0 < 40 && hidden_center.1 < 40 && hidden_center.2 < 40);
    assert!(hidden_max_alpha <= 132, "hidden frame painted content");
    let (hidden_lines, hidden_layouts, hidden_builds, _) =
        editor.layout_cache().borrow().test_stats();
    assert_eq!(hidden_lines, 0);
    assert_eq!(hidden_layouts, 0);
    assert_eq!(hidden_builds, 0);
    editor.reveal(1000);
    let geometry = editor.note_geometry(&style, 250.0, 250.0, 1000);
    assert!(geometry.line_count >= 1);
    assert!(geometry.content_height > 0.0);
    let (lines, layouts, builds, _) = editor.layout_cache().borrow().test_stats();
    assert_eq!(lines, 1);
    assert_eq!(layouts, 0);
    assert_eq!(builds, 0);
    let _ = crate::render::render_editor_surface(&editor, &style, target, 1200).unwrap();
    let (_, layouts, builds, _) = editor.layout_cache().borrow().test_stats();
    assert!(layouts > 0 && layouts < 64);
    assert!(builds > 0);
    let _ = std::fs::remove_dir_all(scratch.dir);
}

#[test]
fn moderate_note_with_assets_open_restores_state_and_renders_image_block() {
    use std::os::unix::fs::MetadataExt;
    let mut scratch = scratch("moderate-assets");
    let storage = store::storage_dir(&scratch.paths, &scratch.store);
    std::fs::create_dir_all(&storage).unwrap();
    let path = storage.join("withpic.md");
    std::fs::write(&path, "").unwrap();
    let asset = images::save_image_asset(&path, &fixture_png(8, 8)).unwrap();
    let markdown = images::image_markdown("pic", &asset.relative_link);
    let contents = format!("intro\n{markdown}\ntail");
    std::fs::write(&path, &contents).unwrap();
    let inode_before = std::fs::metadata(&path).unwrap().ino();
    let path_string = path.to_string_lossy().into_owned();
    let mut entry =
        crate::state::OpenNoteEntry::new(path_string.clone(), 1.0, 0.0, 0.0, 250.0, 250.0);
    entry.cursor = Some(4);
    entry.scroll_offset = Some(4.0);
    scratch.state.set_notes(&[entry]);
    let mut editor = NoteEditor::create(
        EditorEnv {
            paths: &scratch.paths,
            store: &scratch.store,
            state: &scratch.state,
            instance: "notes-test",
        },
        &path_string,
        "withpic.md",
        contents,
        EditorOptions {
            grab_focus: false,
            restoring: true,
        },
        1000,
    );
    assert_eq!(std::fs::metadata(&path).unwrap().ino(), inode_before);
    assert!(asset.path.exists());
    assert!(!editor.history_base_deferred);
    assert_eq!(editor.buffer().cursor(), 4);
    assert_eq!(editor.scroll_offset(), 4.0);
    editor.reveal(1000);
    let style = crate::style::NotesStyle::default();
    let geometry = editor.note_geometry(&style, 250.0, 250.0, 1000);
    assert!(geometry.line_count >= 3);
    let _ = crate::render::render_editor_surface(
        &editor,
        &style,
        tinshell_ui::RenderTarget::new(250.0, 250.0, 1.0),
        1200,
    )
    .unwrap();
    assert!(asset.path.exists());
    let _ = std::fs::remove_dir_all(scratch.dir);
}

#[test]
fn markdown_title_strips_markers_and_copy_cut_keep_raw_markdown() {
    let scratch = scratch("markdown-title-copy");
    let mut editor = editor_at(&scratch, "md.md", "# **Hello** *world*");
    let mods = Modifiers::default();
    editor.handle_key(Key::End, mods, 1000);
    editor.handle_key(Key::Character('!'), mods, 1000);
    assert_eq!(editor.title(), "Hello world!");
    editor.select_all_text();
    assert_eq!(
        editor.selected_text().as_deref(),
        Some("# **Hello** *world*!")
    );
    let cut = editor.cut_selection(1100).unwrap();
    assert_eq!(cut, "# **Hello** *world*!");
    assert_eq!(editor.text(), "");
    assert!(editor.undo(1200));
    assert_eq!(editor.text(), "# **Hello** *world*!");
    editor.select_all_text();
    assert_eq!(
        editor.selected_text().as_deref(),
        Some("# **Hello** *world*!")
    );
    let _ = std::fs::remove_dir_all(scratch.dir);
}

#[test]
fn deleting_closing_markdown_marker_edits_raw_and_exposes_partial_syntax() {
    let scratch = scratch("markdown-delete-marker");
    let mut editor = editor_at(&scratch, "del.md", "**foo**");
    editor.focus_text();
    let style = crate::style::NotesStyle::default();
    let hidden = editor.note_geometry(&style, 250.0, 250.0, 1000);
    assert!(hidden.caret.is_some());
    assert_eq!(
        editor.layout_cache().borrow().test_line_display_text(0),
        Some("foo".to_string())
    );
    editor.buffer_mut().set_cursor(7);
    assert_eq!(
        editor.handle_key(Key::Backspace, Modifiers::default(), 1000),
        NoteKeyAction::Handled
    );
    assert_eq!(editor.text(), "**foo*");
    let broken = editor.note_geometry(&style, 250.0, 250.0, 1100);
    assert!(broken.caret.is_some());
    let display_text = editor
        .layout_cache()
        .borrow()
        .test_line_display_text(0)
        .unwrap();
    assert_eq!(display_text, "*foo");
    assert!(editor.undo(1200));
    assert_eq!(editor.text(), "**foo**");
    let _ = std::fs::remove_dir_all(scratch.dir);
}

#[test]
fn checkbox_toggle_is_an_undoable_raw_character_edit() {
    let mut scratch = scratch("checkbox-toggle");
    let mut editor = editor_at(&scratch, "tasks.md", "- [ ] task");
    assert!(editor.toggle_checkbox_at(3, 1000));
    assert_eq!(editor.text(), "- [x] task");
    assert_eq!(editor.save_deadline(), Some(1400));
    assert!(editor.undo(1100));
    assert_eq!(editor.text(), "- [ ] task");
    assert!(editor.redo(1200));
    assert_eq!(editor.text(), "- [x] task");
    assert!(editor.tick(1400, &mut scratch.state, &scratch.store));
    assert_eq!(
        std::fs::read_to_string(editor.path()).unwrap(),
        "- [x] task"
    );
    let _ = std::fs::remove_dir_all(scratch.dir);
}

#[test]
fn smart_enter_continues_indentation_lists_quotes_and_checkboxes() {
    let scratch = scratch("smart-enter-continue");
    let mods = Modifiers::default();
    let cases: [(&str, &str, &str, usize); 12] = [
        ("indent.md", "  alpha", "  alpha\n  ", 10),
        ("tab-indent.md", "\tcode", "\tcode\n\t", 7),
        ("bullet.md", "  * one", "  * one\n  * ", 12),
        ("plus.md", "+ plus", "+ plus\n+ ", 9),
        ("ordered.md", "9. nine", "9. nine\n10. ", 12),
        ("ordered-paren.md", "3) item", "3) item\n4) ", 11),
        ("quote.md", "> quote", "> quote\n> ", 10),
        ("nested-quote.md", "> > quote", "> > quote\n> > ", 14),
        ("tight-quote.md", ">quote", ">quote\n> ", 9),
        ("checkbox.md", "- [x] done", "- [x] done\n- [ ] ", 17),
        (
            "nested-checkbox.md",
            "  - [ ] task",
            "  - [ ] task\n  - [ ] ",
            21,
        ),
        ("star-checkbox.md", "* [x] done", "* [x] done\n- [ ] ", 17),
    ];
    for (name, before, after, caret) in cases {
        let mut editor = editor_at(&scratch, name, before);
        let end = before.chars().count();
        editor.buffer_mut().set_cursor(end);
        assert_eq!(
            editor.handle_key(Key::Enter, mods, 1000),
            NoteKeyAction::Handled,
            "{name}"
        );
        assert_eq!(editor.text(), after, "{name}");
        assert_eq!(editor.buffer().cursor(), caret, "{name}");
        assert_eq!(editor.history().steps.len(), 1, "{name}");
        assert!(editor.undo(1100), "{name}");
        assert_eq!(editor.text(), before, "{name}");
    }
    let _ = std::fs::remove_dir_all(scratch.dir);
}

#[test]
fn smart_enter_inside_code_fence_and_prefix_keeps_plain_newline() {
    let scratch = scratch("smart-enter-code");
    let mods = Modifiers::default();
    let fenced = "```\n- item\n```";
    let mut editor = editor_at(&scratch, "fence.md", fenced);
    editor.buffer_mut().set_cursor(10);
    assert_eq!(
        editor.handle_key(Key::Enter, mods, 1000),
        NoteKeyAction::Handled
    );
    assert_eq!(editor.text(), "```\n- item\n\n```");
    assert_eq!(editor.buffer().cursor(), 11);

    let mut marker = editor_at(&scratch, "marker.md", "- item");
    marker.buffer_mut().set_cursor(0);
    assert_eq!(
        marker.handle_key(Key::Enter, mods, 1000),
        NoteKeyAction::Handled
    );
    assert_eq!(marker.text(), "\n- item");
    let _ = std::fs::remove_dir_all(scratch.dir);
}

#[test]
fn smart_enter_clears_empty_list_checkbox_and_quote_items() {
    let scratch = scratch("smart-enter-empty");
    let mods = Modifiers::default();
    for (name, before, after, caret) in [
        ("list.md", "- item\n- ", "- item\n", 7),
        ("nested.md", "  - ", "", 0),
        ("checkbox.md", "- [ ] ", "", 0),
        ("quote.md", "> ", "", 0),
        ("nested-quote.md", "> > ", "", 0),
        ("spaces.md", "-   ", "", 0),
    ] {
        let mut editor = editor_at(&scratch, name, before);
        let end = before.chars().count();
        editor.buffer_mut().set_cursor(end);
        assert_eq!(
            editor.handle_key(Key::Enter, mods, 1000),
            NoteKeyAction::Handled,
            "{name}"
        );
        assert_eq!(editor.text(), after, "{name}");
        assert_eq!(editor.buffer().cursor(), caret, "{name}");
        assert_eq!(editor.history().steps.len(), 1, "{name}");
        assert!(editor.undo(1100), "{name}");
        assert_eq!(editor.text(), before, "{name}");
    }
    let _ = std::fs::remove_dir_all(scratch.dir);
}

#[test]
fn tab_and_shift_tab_indent_current_and_selected_lines_as_one_step() {
    let scratch = scratch("tab-indent");
    let mods = Modifiers::default();
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    let mut editor = editor_at(&scratch, "current.md", "one\ntwo");
    editor.buffer_mut().set_cursor(6);
    assert_eq!(
        editor.handle_key(Key::Tab, mods, 1000),
        NoteKeyAction::Handled
    );
    assert_eq!(editor.text(), "one\n  two");
    assert_eq!(editor.buffer().cursor(), 8);
    assert_eq!(editor.history().steps.len(), 1);
    assert_eq!(editor.history().steps[0].ca, 8, "stored caret");
    assert!(editor.undo(1100));
    assert_eq!(editor.text(), "one\ntwo");
    assert!(editor.redo(1200));
    assert_eq!(editor.text(), "one\n  two");
    assert_eq!(editor.buffer().cursor(), 8, "after redo");
    assert_eq!(
        editor.handle_key(Key::Tab, shift, 1300),
        NoteKeyAction::Handled
    );
    assert_eq!(editor.text(), "one\ntwo");
    assert_eq!(editor.buffer().cursor(), 6);

    let mut selection = editor_at(&scratch, "selection.md", "one\ntwo\nthree");
    selection.buffer_mut().select_range(0, 8);
    assert_eq!(
        selection.handle_key(Key::Tab, mods, 1000),
        NoteKeyAction::Handled
    );
    assert_eq!(selection.text(), "  one\n  two\nthree");
    assert_eq!(selection.buffer().selection(), Some((2, 12)));
    assert_eq!(selection.history().steps.len(), 1);
    assert!(selection.undo(1100));
    assert_eq!(selection.text(), "one\ntwo\nthree");
    assert!(selection.redo(1200));
    assert_eq!(selection.text(), "  one\n  two\nthree");
    selection.buffer_mut().select_range(2, 12);
    assert_eq!(
        selection.handle_key(Key::Tab, shift, 1300),
        NoteKeyAction::Handled
    );
    assert_eq!(selection.text(), "one\ntwo\nthree");
    assert_eq!(selection.buffer().selection(), Some((0, 8)));

    let mut empty = editor_at(&scratch, "empty.md", "");
    assert_eq!(
        empty.handle_key(Key::Tab, mods, 1000),
        NoteKeyAction::Handled
    );
    assert_eq!(empty.text(), "  ");
    assert_eq!(empty.buffer().cursor(), 2);
    assert_eq!(
        empty.handle_key(Key::Tab, shift, 1100),
        NoteKeyAction::Handled
    );
    assert_eq!(empty.text(), "");

    let alt = Modifiers {
        alt: true,
        ..Modifiers::default()
    };
    assert_eq!(
        editor.handle_key(Key::Tab, alt, 1400),
        NoteKeyAction::Ignored
    );
    assert_eq!(editor.text(), "one\ntwo");
    let _ = std::fs::remove_dir_all(scratch.dir);
}

#[test]
fn smart_backspace_drops_indent_marker_and_quote_before_join() {
    let scratch = scratch("smart-backspace");
    let mods = Modifiers::default();
    let mut nested = editor_at(&scratch, "nested.md", "  - item");
    nested.buffer_mut().set_cursor(4);
    assert_eq!(
        nested.handle_key(Key::Backspace, mods, 1000),
        NoteKeyAction::Handled
    );
    assert_eq!(nested.text(), "- item");
    assert_eq!(nested.buffer().cursor(), 2);
    assert_eq!(
        nested.handle_key(Key::Backspace, mods, 1010),
        NoteKeyAction::Handled
    );
    assert_eq!(nested.text(), "item");
    assert_eq!(nested.buffer().cursor(), 0);
    assert_eq!(nested.history().steps.len(), 2);
    assert!(nested.undo(1020));
    assert_eq!(nested.text(), "- item");
    assert!(nested.undo(1030));
    assert_eq!(nested.text(), "  - item");

    let mut join = editor_at(&scratch, "join.md", "prev\n  - item");
    join.buffer_mut().set_cursor(5);
    assert_eq!(
        join.handle_key(Key::Backspace, mods, 1000),
        NoteKeyAction::Handled
    );
    assert_eq!(join.text(), "prev\n- item");
    assert_eq!(
        join.handle_key(Key::Backspace, mods, 1010),
        NoteKeyAction::Handled
    );
    assert_eq!(join.text(), "prev\nitem");
    assert_eq!(
        join.handle_key(Key::Backspace, mods, 1020),
        NoteKeyAction::Handled
    );
    assert_eq!(join.text(), "previtem");
    assert_eq!(join.buffer().cursor(), 4);

    let mut quote = editor_at(&scratch, "quote.md", "> > quote");
    quote.buffer_mut().set_cursor(4);
    assert_eq!(
        quote.handle_key(Key::Backspace, mods, 1000),
        NoteKeyAction::Handled
    );
    assert_eq!(quote.text(), "> quote");
    assert_eq!(quote.buffer().cursor(), 2);
    assert_eq!(
        quote.handle_key(Key::Backspace, mods, 1010),
        NoteKeyAction::Handled
    );
    assert_eq!(quote.text(), "quote");
    assert_eq!(quote.buffer().cursor(), 0);

    let mut spaced = editor_at(&scratch, "spaced.md", "    code");
    spaced.buffer_mut().set_cursor(4);
    assert_eq!(
        spaced.handle_key(Key::Backspace, mods, 1000),
        NoteKeyAction::Handled
    );
    assert_eq!(spaced.text(), "  code");
    assert_eq!(
        spaced.handle_key(Key::Backspace, mods, 1010),
        NoteKeyAction::Handled
    );
    assert_eq!(spaced.text(), "code");

    let mut selected = editor_at(&scratch, "selected.md", "- item");
    selected.buffer_mut().select_range(0, 1);
    assert_eq!(
        selected.handle_key(Key::Backspace, mods, 1000),
        NoteKeyAction::Handled
    );
    assert_eq!(selected.text(), " item");

    let mut empty_item = editor_at(&scratch, "empty.md", "- ");
    empty_item.buffer_mut().set_cursor(2);
    assert_eq!(
        empty_item.handle_key(Key::Backspace, mods, 1000),
        NoteKeyAction::Handled
    );
    assert_eq!(empty_item.text(), "");

    let mut code = editor_at(&scratch, "code.md", "```\n- item\n```");
    code.buffer_mut().set_cursor(4);
    assert_eq!(
        code.handle_key(Key::Backspace, mods, 1000),
        NoteKeyAction::Handled
    );
    assert_eq!(code.text(), "```- item\n```");
    let _ = std::fs::remove_dir_all(scratch.dir);
}

#[test]
fn automatic_typing_edits_stay_isolated_undo_steps() {
    let scratch = scratch("typing-undo");
    let mods = Modifiers::default();
    let mut editor = editor_at(&scratch, "enter.md", "- item");
    editor.buffer_mut().set_cursor(6);
    assert_eq!(
        editor.handle_key(Key::Enter, mods, 1000),
        NoteKeyAction::Handled
    );
    assert_eq!(editor.text(), "- item\n- ");
    assert_eq!(
        editor.handle_key(Key::Character('x'), mods, 1000),
        NoteKeyAction::Handled
    );
    assert_eq!(editor.text(), "- item\n- x");
    assert_eq!(editor.history().steps.len(), 2);
    assert!(editor.undo(1010));
    assert_eq!(editor.text(), "- item\n- ");
    assert!(editor.undo(1020));
    assert_eq!(editor.text(), "- item");

    let mut indent = editor_at(&scratch, "indent.md", "- item");
    indent.buffer_mut().set_cursor(6);
    assert_eq!(
        indent.handle_key(Key::Character('a'), mods, 1000),
        NoteKeyAction::Handled
    );
    assert_eq!(
        indent.handle_key(Key::Tab, mods, 1010),
        NoteKeyAction::Handled
    );
    assert_eq!(indent.text(), "  - itema");
    assert_eq!(indent.history().steps.len(), 2);
    assert!(indent.undo(1020));
    assert_eq!(indent.text(), "- itema");
    assert!(indent.undo(1030));
    assert_eq!(indent.text(), "- item");
    let _ = std::fs::remove_dir_all(scratch.dir);
}

#[test]
fn smart_typing_keeps_live_markdown_projection_and_caret_geometry() {
    let scratch = scratch("typing-markdown");
    let style = crate::style::NotesStyle::default();
    let mut editor = editor_at(&scratch, "markdown.md", "- one");
    editor.buffer_mut().set_cursor(5);
    assert_eq!(
        editor.handle_key(Key::Enter, Modifiers::default(), 1000),
        NoteKeyAction::Handled
    );
    for ch in "two".chars() {
        assert_eq!(
            editor.handle_key(Key::Character(ch), Modifiers::default(), 1000),
            NoteKeyAction::Handled
        );
    }
    assert_eq!(editor.text(), "- one\n- two");
    editor.focus_text();
    let geometry = editor.note_geometry(&style, 250.0, 250.0, 1100);
    assert!(geometry.caret.is_some());
    let cache = editor.layout_cache().borrow();
    assert_eq!(cache.test_line_display_text(0).as_deref(), Some("one"));
    assert_eq!(cache.test_line_display_text(1).as_deref(), Some("two"));
    let _ = std::fs::remove_dir_all(scratch.dir);
}
