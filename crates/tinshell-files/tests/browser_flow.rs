//! Browser flow tests over generated temporary directory trees.

use std::collections::VecDeque;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tinshell_draw::{Paint, Rect};
use tinshell_files::actions::{ProcessRunner, RowAction, RunResult};
use tinshell_files::app::FilesApp;
use tinshell_files::browser::{BrowserControl, BrowserKeyOutcome, BrowserWindow, ControlOutcome};
use tinshell_files::fs::{DirEntry, EntryKind};
use tinshell_files::preview::{PreviewContent, PreviewMode};
use tinshell_files::render::{compute_layout, render_browser_png};
use tinshell_files::{SortKey, SortOrder};
use tinshell_ui::HeadlessSurface;
use tinshell_ui::input::{Key, Modifiers};

#[derive(Default)]
struct FakeRunner {
    run_results: VecDeque<Result<RunResult, String>>,
    spawn_results: VecDeque<Result<(), String>>,
    runs: Vec<Vec<String>>,
    spawns: Vec<Vec<String>>,
}

impl ProcessRunner for FakeRunner {
    fn run(&mut self, argv: &[String], _timeout_ms: Option<u64>) -> Result<RunResult, String> {
        self.runs.push(argv.to_vec());
        self.run_results.pop_front().unwrap_or(Ok(RunResult {
            exit: 0,
            stdout: String::new(),
        }))
    }

    fn spawn_detached(&mut self, argv: &[String]) -> Result<(), String> {
        self.spawns.push(argv.to_vec());
        self.spawn_results.pop_front().unwrap_or(Ok(()))
    }
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tinshell-files-it-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn make_env(dir: &Path) -> tinshell_paths::Paths {
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let env = tinshell_paths::MapEnv::new()
        .with("HOME", home.to_string_lossy())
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
    tinshell_paths::Paths::resolve(&env).unwrap()
}

fn app_at(dir: &Path, runner: FakeRunner) -> FilesApp {
    let paths = make_env(dir);
    let mut app = FilesApp::mount(
        tinshell_app::AppEnv {
            identity: tinshell_app::AppIdentity::development("files", "files"),
            paths,
        },
        &[],
    )
    .unwrap();
    app.set_runner(Box::new(runner));
    app
}

fn ctrl() -> Modifiers {
    Modifiers {
        ctrl: true,
        ..Modifiers::default()
    }
}

fn alt() -> Modifiers {
    Modifiers {
        alt: true,
        ..Modifiers::default()
    }
}

fn no_mods() -> Modifiers {
    Modifiers::default()
}

fn active_id(app: &FilesApp) -> u64 {
    app.registry.active_id().unwrap()
}

fn png_fixture() -> Vec<u8> {
    HeadlessSurface::render_png(tinshell_ui::RenderTarget::new(2.0, 2.0, 1.0), |canvas| {
        canvas.fill_rect(
            Rect::new(0.0, 0.0, 2.0, 2.0),
            Paint::new(1.0, 0.0, 0.0, 1.0),
        );
    })
    .unwrap()
}

#[test]
fn open_expands_tilde_uses_startup_dir_and_surfaces_existing_window() {
    let dir = scratch("open");
    let paths = make_env(&dir);
    let home = paths.home.clone();
    let docs = home.join("docs");
    let notes = home.join("notes");
    fs::create_dir_all(&docs).unwrap();
    fs::create_dir_all(&notes).unwrap();
    let config_dir = paths.config_file("files").parent().unwrap().to_path_buf();
    fs::create_dir_all(&config_dir).unwrap();
    fs::write(
        paths.config_file("files"),
        r#"{"startup": {"dir": "~/docs"}}"#,
    )
    .unwrap();
    let mut app = FilesApp::mount(
        tinshell_app::AppEnv {
            identity: tinshell_app::AppIdentity::development("files", "files"),
            paths,
        },
        &[],
    )
    .unwrap();
    app.set_runner(Box::new(FakeRunner::default()));

    let registry = app.register_commands();
    let open = |app: &mut FilesApp, args: &[&str]| {
        let mut argv = vec!["files".to_string()];
        argv.extend(args.iter().map(|arg| (*arg).to_string()));
        registry.invoke(app, &argv)
    };
    assert_eq!(open(&mut app, &["open"]), tinshell_ipc::Reply::text("ok"));
    assert!(app.wait_for_listings(Duration::from_secs(2)));
    assert_eq!(app.registry.len(), 1);
    assert_eq!(app.registry.active().unwrap().path, docs.to_string_lossy());

    assert_eq!(
        open(&mut app, &["open", "~/notes"]),
        tinshell_ipc::Reply::text("ok")
    );
    assert!(app.wait_for_listings(Duration::from_secs(2)));
    assert_eq!(app.registry.len(), 1);
    assert_eq!(app.registry.active().unwrap().path, notes.to_string_lossy());

    assert_eq!(open(&mut app, &["new"]), tinshell_ipc::Reply::text("ok"));
    assert_eq!(app.registry.len(), 2);
    let second = active_id(&app);
    assert_eq!(
        app.registry.get(second).unwrap().path,
        docs.to_string_lossy()
    );
    let first = app.registry.windows()[0].id;
    app.registry.focus(first);
    assert_eq!(
        open(&mut app, &["open", "~/docs"]),
        tinshell_ipc::Reply::text("ok")
    );
    assert_eq!(app.registry.len(), 2);
    assert_eq!(app.registry.active_id(), Some(first));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn shortcuts_selection_pointer_actions_and_open_fallbacks_work() {
    let dir = scratch("shortcuts");
    let paths = make_env(&dir);
    let work = dir.join("work");
    let sub = work.join("sub");
    fs::create_dir_all(&sub).unwrap();
    fs::write(work.join("note.txt"), b"hello").unwrap();
    fs::write(work.join(".hidden"), b"secret").unwrap();
    fs::write(work.join("photo.png"), png_fixture()).unwrap();
    fs::write(work.join("bad.png"), b"not-a-png").unwrap();
    symlink(&sub, work.join("link-to-sub")).unwrap();

    let mut app = FilesApp::mount(
        tinshell_app::AppEnv {
            identity: tinshell_app::AppIdentity::development("files", "files"),
            paths,
        },
        &[],
    )
    .unwrap();
    let mut runner = FakeRunner::default();
    runner.run_results.push_back(Ok(RunResult {
        exit: 1,
        stdout: String::new(),
    }));
    app.set_runner(Box::new(runner));
    app.open_path(Some(&work.to_string_lossy()));
    assert!(app.wait_for_listings(Duration::from_secs(2)));
    let id = active_id(&app);
    let names: Vec<String> = app
        .registry
        .active()
        .unwrap()
        .rows
        .iter()
        .map(|entry| entry.name.clone())
        .collect();
    assert!(names.contains(&"note.txt".to_string()));
    assert!(!names.contains(&".hidden".to_string()));

    let outcome = app.handle_key(id, Key::Character('h'), ctrl());
    assert_eq!(outcome, BrowserKeyOutcome::Handled);
    assert!(app.show_hidden());
    assert!(
        app.registry
            .active()
            .unwrap()
            .rows
            .iter()
            .any(|entry| entry.name == ".hidden")
    );

    app.handle_key(id, Key::Down, no_mods());
    let first = app
        .registry
        .active()
        .unwrap()
        .selected()
        .unwrap()
        .name
        .clone();
    app.handle_key(id, Key::Down, no_mods());
    let second = app
        .registry
        .active()
        .unwrap()
        .selected()
        .unwrap()
        .name
        .clone();
    assert_ne!(first, second);
    app.handle_key(id, Key::Up, no_mods());
    assert_eq!(
        app.registry.active().unwrap().selected().unwrap().name,
        first
    );

    let link_index = app
        .registry
        .active()
        .unwrap()
        .rows
        .iter()
        .position(|entry| entry.name == "link-to-sub")
        .unwrap();
    let action = app.activate_row(id, link_index);
    assert_eq!(action, None);
    assert!(app.wait_for_listings(Duration::from_secs(2)));
    assert_eq!(
        app.registry.active().unwrap().path,
        work.join("link-to-sub").to_string_lossy()
    );
    assert_eq!(
        app.handle_key(id, Key::Left, alt()),
        BrowserKeyOutcome::Handled
    );
    assert!(app.wait_for_listings(Duration::from_secs(2)));
    assert_eq!(app.registry.active().unwrap().path, work.to_string_lossy());
    assert_eq!(
        app.handle_key(id, Key::Right, alt()),
        BrowserKeyOutcome::Handled
    );
    assert!(app.wait_for_listings(Duration::from_secs(2)));
    assert_eq!(
        app.registry.active().unwrap().path,
        work.join("link-to-sub").to_string_lossy()
    );
    assert_eq!(
        app.handle_key(id, Key::Backspace, no_mods()),
        BrowserKeyOutcome::Handled
    );
    assert!(app.wait_for_listings(Duration::from_secs(2)));
    assert_eq!(app.registry.active().unwrap().path, work.to_string_lossy());

    let photo_index = app
        .registry
        .active()
        .unwrap()
        .rows
        .iter()
        .position(|entry| entry.name == "photo.png")
        .unwrap();
    let outcome = app.activate_row(id, photo_index);
    assert_eq!(
        outcome,
        Some(RowAction::Media(
            work.join("photo.png").to_string_lossy().into_owned()
        ))
    );

    let bad_index = app
        .registry
        .active()
        .unwrap()
        .rows
        .iter()
        .position(|entry| entry.name == "bad.png")
        .unwrap();
    let outcome = app.activate_row(id, bad_index);
    assert!(matches!(outcome, Some(RowAction::Media(_))));

    let note_index = app
        .registry
        .active()
        .unwrap()
        .rows
        .iter()
        .position(|entry| entry.name == "note.txt")
        .unwrap();
    app.registry.get_mut(id).unwrap().select(Some(note_index));
    app.set_runner(Box::new(FakeRunner::default()));
    let outcome = app.handle_key(id, Key::Enter, no_mods());
    assert!(matches!(
        outcome,
        BrowserKeyOutcome::Open(RowAction::Default(_))
    ));

    let preview_outcome = app.handle_control(id, BrowserControl::Preview);
    assert_eq!(preview_outcome, ControlOutcome::Handled);
    assert!(app.preview_store.settings().enabled);

    let note_path = work.join("note.txt").to_string_lossy().into_owned();
    assert_eq!(
        app.activate_preview_open(id, &note_path),
        Some(RowAction::Default(note_path.clone()))
    );
    assert_eq!(app.activate_preview_open(id, "/elsewhere"), None);

    let hidden = app.show_hidden();
    assert!(hidden);
    let outcome = app.handle_control(id, BrowserControl::Hidden);
    assert_eq!(outcome, ControlOutcome::Handled);
    assert!(!app.show_hidden());

    let outcome = app.handle_key(id, Key::Character('n'), ctrl());
    assert_eq!(outcome, BrowserKeyOutcome::Handled);
    assert_eq!(app.pending_prompts.len(), 1);
    assert_eq!(app.pending_prompts[0].request.window_id(), id);

    let outcome = app.handle_key(
        id,
        Key::Character('N'),
        Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::default()
        },
    );
    assert_eq!(outcome, BrowserKeyOutcome::Handled);
    assert_eq!(app.registry.len(), 2);
    let new_id = active_id(&app);
    assert_eq!(
        app.registry.get(new_id).unwrap().path,
        work.to_string_lossy()
    );

    app.registry.focus(id);
    app.handle_key(id, Key::Character('l'), ctrl());
    assert!(app.registry.get(id).unwrap().path_bar.is_editing());
    app.handle_key(id, Key::Escape, no_mods());
    assert!(!app.registry.get(id).unwrap().path_bar.is_editing());

    app.handle_key(id, Key::Character('l'), ctrl());
    for ch in work.join("sub").to_string_lossy().chars() {
        app.handle_key(id, Key::Character(ch), no_mods());
    }
    app.handle_key(id, Key::Enter, no_mods());
    assert!(!app.registry.get(id).unwrap().path_bar.is_editing());
    assert!(app.wait_for_listings(Duration::from_secs(2)));
    assert_eq!(app.registry.get(id).unwrap().path, sub.to_string_lossy());

    app.handle_key(id, Key::Character('l'), ctrl());
    for ch in "/no/such/dir".chars() {
        app.handle_key(id, Key::Character(ch), no_mods());
    }
    app.handle_key(id, Key::Enter, no_mods());
    assert!(app.registry.get(id).unwrap().path_bar.is_editing());
    assert_eq!(
        app.registry.get(id).unwrap().error.as_deref(),
        Some("no such file or directory")
    );
    app.handle_key(id, Key::Escape, no_mods());

    app.handle_key(id, Key::Backspace, no_mods());
    assert!(app.wait_for_listings(Duration::from_secs(2)));
    let window = app.registry.get_mut(id).unwrap();
    let note_index = window
        .rows
        .iter()
        .position(|entry| entry.name == "note.txt")
        .unwrap();
    window.select(Some(note_index));
    app.config
        .set_live("trash.confirm", serde_json::json!(false));
    app.config
        .set_live("trash.useTrash", serde_json::json!(false));
    app.refresh_all();
    let outcome = app.handle_key(id, Key::Delete, no_mods());
    assert_eq!(outcome, BrowserKeyOutcome::Handled);
    assert!(!work.join("note.txt").exists());
    assert!(app.wait_for_listings(Duration::from_secs(2)));

    assert_eq!(
        app.handle_key(id, Key::Character('r'), ctrl()),
        BrowserKeyOutcome::Handled
    );
    assert!(app.wait_for_listings(Duration::from_secs(2)));

    let segment = app
        .registry
        .get(id)
        .unwrap()
        .path
        .split('/')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    assert!(segment.contains(&"work"));
    let parent = dir.to_string_lossy().into_owned();
    app.click_segment(id, &parent);
    assert!(app.wait_for_listings(Duration::from_secs(2)));
    assert_eq!(app.registry.get(id).unwrap().path, parent);
    assert_eq!(
        app.handle_control(id, BrowserControl::Up),
        ControlOutcome::Handled
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn preview_switch_is_per_window_and_shared_preference_survives_remount() {
    let dir = scratch("preview");
    let paths = make_env(&dir);
    let work = dir.join("work");
    fs::create_dir_all(&work).unwrap();
    fs::write(work.join("photo.png"), png_fixture()).unwrap();
    fs::write(work.join("note.txt"), b"hello").unwrap();
    let mut app = FilesApp::mount(
        tinshell_app::AppEnv {
            identity: tinshell_app::AppIdentity::development("files", "files"),
            paths: paths.clone(),
        },
        &[],
    )
    .unwrap();
    app.set_runner(Box::new(FakeRunner::default()));
    app.open_path(Some(&work.to_string_lossy()));
    assert!(app.wait_for_listings(Duration::from_secs(2)));
    let first = active_id(&app);
    app.new_window(Some(&work.to_string_lossy()));
    assert!(app.wait_for_listings(Duration::from_secs(2)));
    let second = active_id(&app);
    assert_ne!(first, second);

    assert_eq!(
        app.handle_control(first, BrowserControl::Preview),
        ControlOutcome::Handled
    );
    assert!(app.registry.get(first).unwrap().preview_session.enabled);
    assert!(!app.registry.get(second).unwrap().preview_session.enabled);
    assert!(!app.registry.get(second).unwrap().preview.enabled);
    assert!(app.preview_store.settings().enabled);
    assert_eq!(
        app.preview_store.path(),
        paths.state_file("media-preview", "state.json")
    );

    let photo_index = app
        .registry
        .get(first)
        .unwrap()
        .rows
        .iter()
        .position(|entry| entry.name == "photo.png")
        .unwrap();
    app.registry
        .get_mut(first)
        .unwrap()
        .select(Some(photo_index));
    assert!(app.wait_for_previews(Duration::from_secs(2)));
    match &app.registry.get(first).unwrap().preview.content {
        PreviewContent::Still { width, height, .. } => {
            assert_eq!((*width, *height), (2, 2));
        }
        other => panic!("expected decoded still, got {other:?}"),
    }
    assert_eq!(
        app.activate_preview_open(first, &work.join("photo.png").to_string_lossy()),
        Some(RowAction::Media(
            work.join("photo.png").to_string_lossy().into_owned()
        ))
    );

    app.new_window(Some(&work.to_string_lossy()));
    assert!(app.wait_for_listings(Duration::from_secs(2)));
    let third = active_id(&app);
    assert!(app.registry.get(third).unwrap().preview_session.enabled);

    assert_eq!(
        app.handle_control(first, BrowserControl::Preview),
        ControlOutcome::Handled
    );
    assert!(!app.registry.get(first).unwrap().preview_session.enabled);
    assert!(matches!(
        app.registry.get(first).unwrap().preview.content,
        PreviewContent::Empty
    ));
    assert!(!app.preview_store.settings().enabled);

    app.preview_store.set_mode(PreviewMode::Full);
    app.refresh_all();
    assert!(app.registry.get(third).unwrap().preview.is_full());

    let mut remounted = FilesApp::mount(
        tinshell_app::AppEnv {
            identity: tinshell_app::AppIdentity::development("files", "files"),
            paths,
        },
        &[],
    )
    .unwrap();
    remounted.open_path(Some(&work.to_string_lossy()));
    assert!(remounted.wait_for_listings(Duration::from_secs(2)));
    let remounted_id = active_id(&remounted);
    let window = remounted.registry.get(remounted_id).unwrap();
    assert_eq!(window.preview_settings.mode, PreviewMode::Full);
    assert!(!window.preview_session.enabled);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn async_listing_discards_stale_results_and_reports_errors_and_monitor_reloads() {
    let dir = scratch("async");
    let work = dir.join("work");
    let empty = dir.join("empty");
    fs::create_dir_all(&work).unwrap();
    fs::create_dir_all(&empty).unwrap();
    for index in 0..300 {
        fs::write(work.join(format!("file-{index:03}.txt")), b"x").unwrap();
    }
    fs::create_dir_all(work.join("zeta-dir")).unwrap();
    let mut app = app_at(&dir, FakeRunner::default());
    app.open_path(Some(&work.to_string_lossy()));
    assert!(app.wait_for_listings(Duration::from_secs(5)));
    let id = active_id(&app);
    let window = app.registry.get(id).unwrap();
    assert_eq!(window.rows.len(), 301);
    assert_eq!(window.rows[0].name, "zeta-dir");
    assert!(window.rows[1].name < window.rows[2].name);

    let generation_before = window.generation;
    let stale = tinshell_files::listing::ListingMessage {
        window_id: id,
        generation: generation_before.saturating_sub(1),
        dir: work.to_string_lossy().into_owned(),
        result: Ok(vec![DirEntry {
            name: "bogus".into(),
            display_name: "bogus".into(),
            path: "/tmp/bogus".into(),
            kind: EntryKind::File,
            is_dir: false,
            is_symlink: false,
            is_executable: false,
            hidden: false,
            size: 1,
            modified_ms: 1,
        }]),
    };
    app.registry.apply_listing(stale);
    assert!(
        !app.registry
            .get(id)
            .unwrap()
            .rows
            .iter()
            .any(|entry| entry.name == "bogus")
    );
    let cancelled = tinshell_files::listing::ListingMessage {
        window_id: id,
        generation: generation_before,
        dir: work.to_string_lossy().into_owned(),
        result: Err(tinshell_files::fs::ListError::Cancelled),
    };
    app.registry.apply_listing(cancelled);
    assert_eq!(app.registry.get(id).unwrap().rows.len(), 301);

    let window = app.registry.get_mut(id).unwrap();
    window.items.clear();
    window.rerender();
    assert!(window.rows.is_empty());
    assert_eq!(window.empty_text(), "empty folder");
    assert!(window.status_text().starts_with("0 items"));

    window.set_error(Some("No such file or directory".into()));
    assert_eq!(window.status_text(), "error: no such file or directory");
    assert_eq!(window.empty_text(), "cannot read this folder");
    window.set_error(None);

    let layout = compute_layout(window);
    let visible = layout.hit_map(window);
    assert!(visible.regions().len() > 10);
    let png = render_browser_png(window, 1.0).unwrap();
    assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));

    app.open_path(Some(&empty.to_string_lossy()));
    assert!(app.wait_for_listings(Duration::from_secs(2)));
    assert_eq!(app.registry.get(id).unwrap().rows.len(), 0);
    assert!(app.registry.get(id).unwrap().error.is_none());

    let missing = dir.join("missing");
    app.open_path(Some(&missing.to_string_lossy()));
    assert!(app.wait_for_listings(Duration::from_secs(2)));
    let window = app.registry.get(id).unwrap();
    assert_eq!(window.rows.len(), 0);
    let expected: String = format!(
        "error opening directory '{}': no such file or directory",
        missing.to_string_lossy()
    )
    .chars()
    .take(140)
    .collect();
    assert_eq!(window.error.as_deref(), Some(expected.as_str()));
    assert_eq!(window.empty_text(), "cannot read this folder");

    app.open_path(Some(&work.to_string_lossy()));
    assert!(app.wait_for_listings(Duration::from_secs(2)));
    fs::write(work.join("created-later.txt"), b"new").unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    let mut seen = false;
    let mut now = 1000u64;
    while std::time::Instant::now() < deadline {
        app.tick(now);
        app.tick(now + 300);
        now += 1000;
        if let Some(window) = app.registry.get(id)
            && window
                .rows
                .iter()
                .any(|entry| entry.name == "created-later.txt")
        {
            seen = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(seen);

    app.close_all_windows();
    assert!(app.registry.is_empty());
    assert!(app.pending_prompts.is_empty());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn sorting_rows_restore_selection_and_hidden_filter_reproduce_expected_order() {
    let options = tinshell_files::browser::BrowserOptions {
        width: 620.0,
        height: 390.0,
        style: tinshell_files::FilesStyle::default(),
        home: "/tmp/tester".into(),
        data_home: "/tmp/tester/.local/share".into(),
        preview_settings: tinshell_files::preview::PreviewSettings::default(),
        policy: tinshell_files::fs::SortPolicy {
            dirs_first: true,
            show_size: true,
            show_modified: true,
        },
        show_hidden: false,
        trash: tinshell_files::browser::TrashConfig {
            use_trash: true,
            confirm: true,
        },
        reload_debounce_ms: 300,
    };
    let mut window = BrowserWindow::new(1, "/tmp/demo", options);
    let make = |name: &str, is_dir: bool, size: u64, modified_ms: u64| DirEntry {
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
        size,
        modified_ms,
    };
    window.items = vec![
        make("big.bin", false, 900, 100),
        make("small.bin", false, 10, 300),
        make("mid.bin", false, 500, 200),
        make("dir", true, 0, 50),
        make(".secret", false, 1, 400),
    ];
    window.rerender();
    let names: Vec<&str> = window.rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(names, vec!["dir", "big.bin", "mid.bin", "small.bin"]);
    window.select(Some(2));
    window.sort_by_column(SortKey::Size);
    assert_eq!(
        window.order,
        SortOrder {
            key: SortKey::Size,
            ascending: true
        }
    );
    let names: Vec<&str> = window.rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(names, vec!["dir", "small.bin", "mid.bin", "big.bin"]);
    assert_eq!(window.selected().unwrap().name, "mid.bin");
    window.sort_by_column(SortKey::Size);
    assert!(!window.order.ascending);
    let names: Vec<&str> = window.rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(names, vec!["dir", "big.bin", "mid.bin", "small.bin"]);
    window.sort_by_column(SortKey::Modified);
    assert_eq!(window.order.key, SortKey::Modified);
    assert_eq!(window.selected().unwrap().name, "mid.bin");
    window.sort_by_column(SortKey::Size);
    window.policy.show_size = false;
    window.items.push(make("extra.txt", false, 2, 250));
    window.rerender();
    assert_eq!(window.order.key, SortKey::Name);
    assert!(window.order.ascending);
    assert_eq!(window.rows[0].name, "dir");
    assert_eq!(window.rows[1].name, "big.bin");
    assert!(!window.policy.visible_columns().contains(&SortKey::Size));
    window.show_hidden = true;
    window.rerender();
    assert!(window.rows.iter().any(|row| row.name == ".secret"));
    window.set_show_hidden(false);
    assert!(!window.rows.iter().any(|row| row.name == ".secret"));
    let layout = compute_layout(&window);
    assert!(!layout.segments.is_empty());
    let _ = layout.hit_map(&window);
}

#[test]
fn mount_cold_start_args_open_the_requested_directory() {
    let dir = scratch("cold-start");
    let paths = make_env(&dir);
    let target = dir.join("target");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("file.txt"), b"x").unwrap();
    let mut app = FilesApp::mount(
        tinshell_app::AppEnv {
            identity: tinshell_app::AppIdentity::development("files", "files"),
            paths,
        },
        &["open".to_string(), target.to_string_lossy().into_owned()],
    )
    .unwrap();
    assert_eq!(app.registry.len(), 1);
    assert!(app.wait_for_listings(Duration::from_secs(2)));
    assert_eq!(
        app.registry.active().unwrap().path,
        target.to_string_lossy()
    );
    assert_eq!(app.registry.active().unwrap().rows.len(), 1);
    app.unmount_lazy();
    assert!(app.registry.is_empty());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn closing_the_last_window_signals_unload_and_windows_render() {
    use tinshell_app::WindowApplication;

    let dir = scratch("window-app");
    let paths = make_env(&dir);
    let work = dir.join("work");
    fs::create_dir_all(&work).unwrap();
    fs::write(work.join("file.txt"), b"x").unwrap();
    let mut app = FilesApp::mount(
        tinshell_app::AppEnv {
            identity: tinshell_app::AppIdentity::development("files", "files"),
            paths,
        },
        &["open".to_string(), work.to_string_lossy().into_owned()],
    )
    .unwrap();
    assert!(app.wait_for_listings(Duration::from_secs(2)));
    let bindings = app.window_bindings();
    assert_eq!(bindings.len(), 1);
    let key = bindings[0].key.clone();
    let surface = app.render_window(&key, 620, 390, 1.0).unwrap();
    assert_eq!((surface.width(), surface.height()), (620, 390));
    assert!(app.close_active_window());
    assert!(app.take_unload_request());
    assert!(!app.take_unload_request());
    app.unmount_lazy();
    let _ = fs::remove_dir_all(dir);
}
