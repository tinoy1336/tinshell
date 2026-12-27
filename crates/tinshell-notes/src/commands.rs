//! Notes command routes.

use tinshell_app::CommandRegistry;
use tinshell_app::commands::ping;
use tinshell_ipc::{ErrorKind, Reply};

use crate::app::NotesApp;

/// Command paths under `notes`.
pub const COMMAND_PATHS: &[&[&str]] = &[
    &["ping"],
    &["fresh"],
    &["new"],
    &["open"],
    &["close"],
    &["list"],
    &["session"],
    &["history"],
    &["config", "get"],
    &["config", "set"],
    &["config", "reload"],
    &["config", "all"],
];

pub fn register(registry: &mut CommandRegistry<NotesApp>) {
    for path in COMMAND_PATHS {
        match *path {
            ["ping"] => registry.register(path, ping),
            ["fresh"] => registry.register(path, fresh),
            ["new"] => registry.register(path, new_note),
            ["open"] => registry.register(path, open),
            ["close"] => registry.register(path, close),
            ["list"] => registry.register(path, list),
            ["session"] => registry.register(path, session),
            ["history"] => registry.register(path, history),
            ["config", "get"] | ["config", "set"] | ["config", "reload"] | ["config", "all"] => {}
            _ => registry.register_stub(path),
        }
    }
}

fn fresh(app: &mut NotesApp, args: &[String]) -> Reply {
    if !args.is_empty() {
        return Reply::error(ErrorKind::Usage, "usage: notes fresh");
    }
    let now = app.now_ms();
    app.open_fresh_note(now);
    Reply::text("ok")
}

fn new_note(app: &mut NotesApp, args: &[String]) -> Reply {
    if !args.is_empty() {
        return Reply::error(ErrorKind::Usage, "usage: notes new");
    }
    let now = app.now_ms();
    app.reopen_or_blank_note(now);
    Reply::text("ok")
}

fn open(app: &mut NotesApp, args: &[String]) -> Reply {
    if args.is_empty() {
        return Reply::error(ErrorKind::Usage, "usage: open <note-name-or-path>");
    }
    let now = app.now_ms();
    match app.open_note_by_name(&args.join(" "), now) {
        Ok(()) => Reply::text("ok"),
        Err(error) => Reply::error(ErrorKind::InvalidValue, error),
    }
}

fn close(app: &mut NotesApp, args: &[String]) -> Reply {
    if args.is_empty() {
        return Reply::error(ErrorKind::Usage, "usage: close <note-name-or-path>");
    }
    let now = app.now_ms();
    match app.close_note(&args.join(" "), now) {
        Ok(()) => Reply::text("ok"),
        Err(error) => Reply::error(ErrorKind::InvalidValue, error),
    }
}

fn list(app: &mut NotesApp, args: &[String]) -> Reply {
    if !args.is_empty() {
        return Reply::error(ErrorKind::Usage, "usage: notes list");
    }
    let names = app.note_names();
    if names.is_empty() {
        Reply::text("no notes yet")
    } else {
        Reply::text(names.join("\n"))
    }
}

fn session(app: &mut NotesApp, args: &[String]) -> Reply {
    if !args.is_empty() {
        return Reply::error(ErrorKind::Usage, "usage: notes session");
    }
    Reply::text(app.session_debug_state())
}

fn history(app: &mut NotesApp, args: &[String]) -> Reply {
    if !args.is_empty() {
        return Reply::error(ErrorKind::Usage, "usage: notes history");
    }
    Reply::text(app.history_dump())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NoteKeyAction;

    fn settle_note_loads(app: &mut crate::app::NotesApp) {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            app.poll_loads();
            if !app.windows.iter().any(|window| window.editor.is_loading()) {
                break;
            }
            assert!(Instant::now() < deadline, "note load timed out");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    use crate::app::CloseMode;
    use crate::editor::{NotePrompter, SaveAsPrompt};
    use crate::session::{
        HyprClient, HyprWorkspace, HyprlandBridge, MapPlacement, SessionTracker, map_rule_code,
    };
    use crate::state::{ClosedNote, NoteGeometry, NotesState, OpenNoteEntry};
    use crate::{store, window};
    use std::cell::RefCell;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};
    use tinshell_app::{AppEnv, AppIdentity, LazyAppSpec, LazyHost, RestoreClaim, Service};
    use tinshell_ipc::{Call, ErrorKind, Reply, Request};
    use tinshell_paths::Paths;
    use tinshell_ui::{Key, Modifiers};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    #[derive(Default)]
    struct HyprLog {
        clients: Vec<HyprClient>,
        eval: Vec<String>,
        dispatches: Vec<String>,
        eval_error: bool,
    }

    struct FakeHypr {
        log: Rc<RefCell<HyprLog>>,
    }

    impl FakeHypr {
        fn new(clients: Vec<HyprClient>) -> (Self, Rc<RefCell<HyprLog>>) {
            let log = Rc::new(RefCell::new(HyprLog {
                clients,
                ..HyprLog::default()
            }));
            (
                Self {
                    log: Rc::clone(&log),
                },
                log,
            )
        }
    }

    impl HyprlandBridge for FakeHypr {
        fn eval(&mut self, code: &str) -> Result<(), String> {
            let mut log = self.log.borrow_mut();
            log.eval.push(code.to_string());
            if log.eval_error {
                Err("rejected".to_string())
            } else {
                Ok(())
            }
        }

        fn clients(&mut self) -> Result<Vec<HyprClient>, String> {
            Ok(self.log.borrow().clients.clone())
        }

        fn dispatch(&mut self, lua: &str) -> Result<(), String> {
            self.log.borrow_mut().dispatches.push(lua.to_string());
            Ok(())
        }
    }

    struct PromptLog {
        answer: Option<String>,
        prompts: Vec<SaveAsPrompt>,
        saved: Vec<String>,
    }

    struct FakePrompter {
        log: Rc<RefCell<PromptLog>>,
    }

    impl FakePrompter {
        fn new(answer: Option<String>) -> (Self, Rc<RefCell<PromptLog>>) {
            let log = Rc::new(RefCell::new(PromptLog {
                answer,
                prompts: Vec::new(),
                saved: Vec::new(),
            }));
            (
                Self {
                    log: Rc::clone(&log),
                },
                log,
            )
        }
    }

    impl NotePrompter for FakePrompter {
        fn ask_input(&mut self, prompt: &SaveAsPrompt) -> Option<String> {
            let mut log = self.log.borrow_mut();
            log.prompts.push(prompt.clone());
            log.answer.clone()
        }

        fn notify_saved(&mut self, target: &str) {
            self.log.borrow_mut().saved.push(target.to_string());
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let count = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "tinshell-notes-cmd-{}-{count}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn paths_at(dir: &Path) -> Paths {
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
        Paths::resolve(&env).unwrap()
    }

    fn app_at(dir: &Path, args: &[&str]) -> NotesApp {
        let args: Vec<String> = args.iter().map(|value| value.to_string()).collect();
        NotesApp::mount(
            AppEnv {
                identity: AppIdentity::development("notes", "notes"),
                paths: paths_at(dir),
            },
            &args,
        )
        .unwrap()
    }

    fn client(address: &str, title: &str) -> HyprClient {
        HyprClient {
            address: address.to_string(),
            class: "io.Astal.notes.v2dev.notes".to_string(),
            title: title.to_string(),
            at: vec![10.0, 20.0],
            size: vec![250.0, 250.0],
            workspace: Some(HyprWorkspace {
                id: Some(2.0),
                name: None,
            }),
            floating: true,
        }
    }

    fn invoke(app: &mut NotesApp, argv: &[&str]) -> Reply {
        let registry = app.register_commands();
        let argv: Vec<String> = argv.iter().map(|value| value.to_string()).collect();
        registry.invoke(app, &argv)
    }

    fn write_note_fixture(app: &NotesApp, name: &str, contents: &str) -> String {
        let storage = store::storage_dir(&app.env.paths, &app.config);
        std::fs::create_dir_all(&storage).unwrap();
        let path = storage.join(name);
        std::fs::write(&path, contents).unwrap();
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn every_notes_route_is_registered_and_ping_config_work() {
        let dir = scratch("routes");
        let mut app = app_at(&dir, &[]);
        let registry = app.register_commands();
        for path in COMMAND_PATHS {
            assert!(registry.has_route("notes", path), "missing {path:?}");
        }
        assert_eq!(
            registry.invoke(&mut app, &["notes".into(), "ping".into()]),
            Reply::text("pong")
        );
        assert_eq!(
            registry.invoke(
                &mut app,
                &[
                    "notes".into(),
                    "config".into(),
                    "get".into(),
                    "timing.saveDebounceMs".into()
                ]
            ),
            Reply::json(serde_json::json!(400))
        );
        assert_eq!(
            registry.invoke(
                &mut app,
                &[
                    "notes".into(),
                    "config".into(),
                    "set".into(),
                    "storage.maxFiles".into(),
                    "0".into()
                ]
            ),
            Reply::error(
                ErrorKind::InvalidValue,
                "storage.maxFiles: expected >= 1, got 0"
            )
        );
        assert_eq!(
            registry.invoke(&mut app, &["notes".into(), "config".into(), "all".into()]),
            Reply::json(crate::config::defaults())
        );
        assert_eq!(
            registry.invoke(
                &mut app,
                &["notes".into(), "config".into(), "reload".into()]
            ),
            Reply::text("reloaded")
        );
        assert_eq!(
            registry.invoke(
                &mut app,
                &[
                    "notes".into(),
                    "config".into(),
                    "get".into(),
                    "missing".into()
                ]
            ),
            Reply::error(ErrorKind::UnknownPath, "unknown path: missing")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn fresh_new_open_close_list_and_history_commands_cover_the_request_routes() {
        let dir = scratch("surface");
        let mut app = app_at(&dir, &[]);
        let (hypr, _log) = FakeHypr::new(Vec::new());
        app.set_hyprland(Box::new(hypr));
        assert_eq!(
            invoke(&mut app, &["notes", "list"]),
            Reply::text("no notes yet")
        );
        assert_eq!(
            invoke(&mut app, &["notes", "history"]),
            Reply::text("no open notes")
        );
        assert_eq!(invoke(&mut app, &["notes", "session"]), Reply::text("[]"));
        assert_eq!(
            invoke(&mut app, &["notes", "open"]),
            Reply::error(ErrorKind::Usage, "usage: open <note-name-or-path>")
        );
        assert_eq!(
            invoke(&mut app, &["notes", "close"]),
            Reply::error(ErrorKind::Usage, "usage: close <note-name-or-path>")
        );
        assert_eq!(
            invoke(&mut app, &["notes", "fresh", "extra"]),
            Reply::error(ErrorKind::Usage, "usage: notes fresh")
        );
        assert_eq!(
            invoke(&mut app, &["notes", "new", "extra"]),
            Reply::error(ErrorKind::Usage, "usage: notes new")
        );
        assert_eq!(
            invoke(&mut app, &["notes", "list", "extra"]),
            Reply::error(ErrorKind::Usage, "usage: notes list")
        );
        assert_eq!(
            invoke(&mut app, &["notes", "session", "extra"]),
            Reply::error(ErrorKind::Usage, "usage: notes session")
        );
        assert_eq!(
            invoke(&mut app, &["notes", "history", "extra"]),
            Reply::error(ErrorKind::Usage, "usage: notes history")
        );
        assert_eq!(
            invoke(&mut app, &["notes", "open", "ideas"]),
            Reply::text("ok")
        );
        settle_note_loads(&mut app);
        let storage = store::storage_dir(&app.env.paths, &app.config);
        let path = storage.join("ideas.md");
        assert!(path.exists());
        assert_eq!(app.windows.len(), 1);
        assert!(app.windows[0].editor.is_focused());
        assert_eq!(
            invoke(&mut app, &["notes", "open", "ideas"]),
            Reply::text("ok")
        );
        assert_eq!(
            app.windows.len(),
            1,
            "already-open note is focused, not duplicated"
        );
        assert_eq!(
            invoke(&mut app, &["notes", "list"]),
            Reply::text("ideas.md")
        );
        let history = invoke(&mut app, &["notes", "history"]);
        let value: serde_json::Value =
            serde_json::from_str(history.stdout().unwrap().trim()).unwrap();
        assert_eq!(value[0]["path"], path.to_string_lossy().as_ref());
        assert_eq!(value[0]["steps"], 0);
        assert_eq!(value[0]["at"], 0);
        assert_eq!(value[0]["folded"], 0);
        assert_eq!(value[0]["readOnly"], false);

        assert_eq!(invoke(&mut app, &["notes", "fresh"]), Reply::text("ok"));
        assert_eq!(app.windows.len(), 2);
        assert!(app.windows[1].editor.text().is_empty());
        assert_ne!(app.windows[1].path, app.windows[0].path);
        assert_eq!(
            invoke(&mut app, &["notes", "close", "ideas"]),
            Reply::text("ok")
        );
        assert_eq!(app.windows.len(), 1);
        assert!(path.exists(), "closing a note keeps its file");
        let closed = app.state.closed();
        assert_eq!(closed.len(), 1);
        assert_eq!(closed[0].path(), path.to_string_lossy());
        assert_eq!(
            invoke(&mut app, &["notes", "close", "ideas"]),
            Reply::error(ErrorKind::InvalidValue, "not open: ideas")
        );
        assert_eq!(invoke(&mut app, &["notes", "new"]), Reply::text("ok"));
        assert_eq!(app.windows.len(), 2);
        assert!(
            app.windows
                .iter()
                .any(|window| window.path == path.to_string_lossy())
        );
        assert!(app.windows[1].editor.is_focused());
        assert_eq!(invoke(&mut app, &["notes", "new"]), Reply::text("ok"));
        assert_eq!(
            app.windows.len(),
            3,
            "empty closed stack falls back to a blank note"
        );
        assert_eq!(
            invoke(&mut app, &["notes", "open", "   "]),
            Reply::error(ErrorKind::InvalidValue, "empty note name")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn new_command_reopens_closed_note_on_saved_workspace_and_focuses_it() {
        let dir = scratch("reopen-workspace");
        let mut app = app_at(&dir, &[]);
        let mut fake_client = client("0x5", "ideas");
        fake_client.class = app.app_id();
        fake_client.workspace = Some(HyprWorkspace {
            id: Some(4.0),
            name: Some("4".into()),
        });
        let (hypr, log) = FakeHypr::new(vec![fake_client]);
        app.set_hyprland(Box::new(hypr));
        assert_eq!(
            invoke(&mut app, &["notes", "open", "ideas"]),
            Reply::text("ok")
        );
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        app.set_now_ms(250);
        app.tick(250);
        app.set_now_ms(500);
        app.close_window(&path, CloseMode::User, 500);
        let closed = app.state.closed();
        assert_eq!(
            closed[0].geometry().and_then(|geometry| geometry.ws),
            Some(4.0)
        );
        {
            let mut captured = log.borrow_mut();
            captured.eval.clear();
            captured.dispatches.clear();
        }
        app.set_now_ms(600);
        assert_eq!(invoke(&mut app, &["notes", "new"]), Reply::text("ok"));
        assert_eq!(app.windows.len(), 1);
        assert_eq!(app.windows[0].path, path);
        assert!(app.windows[0].editor.is_focused());
        let captured = log.borrow();
        assert_eq!(captured.eval.len(), 1);
        assert!(captured.eval[0].contains("workspace = \"4 silent\""));
        assert_eq!(captured.dispatches, vec!["hl.dsp.focus({ workspace = 4 })"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn path_override_open_keeps_external_path_and_stays_out_of_storage_list() {
        let dir = scratch("path");
        let mut app = app_at(&dir, &[]);
        let external = dir.join("outside/draft.md");
        let external_string = external.to_string_lossy().into_owned();
        assert_eq!(
            invoke(&mut app, &["notes", "open", &external_string]),
            Reply::text("ok")
        );
        settle_note_loads(&mut app);
        assert_eq!(std::fs::read_to_string(&external).unwrap(), "");
        assert_eq!(
            invoke(&mut app, &["notes", "list"]),
            Reply::text("no notes yet")
        );
        app.editor_for_mut(&external_string).unwrap().handle_key(
            Key::Character('d'),
            Modifiers::default(),
            0,
        );
        assert_eq!(
            invoke(&mut app, &["notes", "close", &external_string]),
            Reply::text("ok")
        );
        assert_eq!(std::fs::read_to_string(&external).unwrap(), "d");
        assert_eq!(
            invoke(&mut app, &["notes", "open", "~/notes/tilde"]),
            Reply::text("ok")
        );
        settle_note_loads(&mut app);
        assert!(dir.join("home/notes/tilde").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn startup_open_argument_opens_named_note_and_empty_start_arms_cold_default() {
        let dir = scratch("args");
        let app = app_at(&dir, &["open", "fromcli"]);
        assert_eq!(app.windows.len(), 1);
        assert!(app.windows[0].path.ends_with("fromcli.md"));
        assert!(app.cold_start.is_resolved());
        assert_eq!(
            app.cold_start.deadline(),
            None,
            "window-opening action resolves cold default"
        );

        let dir2 = scratch("cold");
        let mut cold = app_at(&dir2, &[]);
        assert_eq!(cold.cold_start.deadline(), Some(1500));
        assert!(cold.windows.is_empty());
        cold.set_now_ms(1500);
        cold.tick(1500);
        assert_eq!(cold.windows.len(), 1);
        assert!(cold.windows[0].editor.is_focused());

        let dir3 = scratch("args-unknown");
        let mut unknown = app_at(&dir3, &["nonsense"]);
        assert_eq!(unknown.cold_start.deadline(), Some(1500));
        unknown.open_fresh_note(0);
        settle_note_loads(&mut unknown);
        assert!(unknown.cold_start.is_resolved());
        assert_eq!(unknown.cold_start.deadline(), None);
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(dir2);
        let _ = std::fs::remove_dir_all(dir3);
    }

    #[test]
    fn restore_applies_saved_cursor_selection_and_scroll_and_unmount_persists_view() {
        let dir = scratch("view-restore");
        let mut app = app_at(&dir, &[]);
        let content = "first line\nsecond line\nthird line\nfourth line";
        let path = write_note_fixture(&app, "view.md", content);
        let mut entry = OpenNoteEntry::new(path.clone(), 2.0, 10.0, 20.0, 320.0, 260.0);
        entry.cursor = Some(8);
        entry.selection = Some((2, 8));
        entry.scroll_offset = Some(48.0);
        app.state.set_notes(&[entry]);
        app.state.set_active(Some(&path));
        let (hypr, _) = FakeHypr::new(Vec::new());
        app.set_hyprland(Box::new(hypr));
        assert!(app.restore_signal());
        app.mount_lazy().unwrap();
        settle_note_loads(&mut app);
        assert_eq!(app.windows.len(), 1);
        let editor = &app.windows[0].editor;
        assert_eq!(editor.buffer().cursor(), 8);
        assert_eq!(editor.buffer().selection(), Some((2, 8)));
        assert_eq!(editor.scroll_offset(), 48.0);
        assert_eq!(app.session.active(), Some(path.as_str()));

        app.editor_for_mut(&path)
            .unwrap()
            .buffer_mut()
            .set_cursor(15);
        app.editor_for_mut(&path).unwrap().set_scroll_offset(96.0);
        app.unmount_lazy();
        let mut reloaded = NotesState::for_paths(&app.env.paths);
        reloaded.reload();
        let saved = reloaded
            .notes()
            .into_iter()
            .find(|entry| entry.path == path)
            .expect("note record preserved");
        assert_eq!(saved.cursor, Some(15));
        assert_eq!(saved.selection, None);
        assert_eq!(saved.scroll_offset, Some(96.0));
        assert_eq!(reloaded.active().as_deref(), Some(path.as_str()));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn close_teardown_flushes_before_destroy_and_unmount_keeps_session_entry() {
        let dir = scratch("teardown");
        let mut app = app_at(&dir, &[]);
        let (hypr, log) = FakeHypr::new(vec![client("0x1", "a")]);
        app.set_hyprland(Box::new(hypr));
        app.set_now_ms(1000);
        app.open_fresh_note(1000);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        app.handle_note_key(&path, Key::Character('a'), Modifiers::default(), 1000);
        app.close_window(&path, CloseMode::User, 1100);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "a");
        assert_eq!(app.windows.len(), 0);
        assert!(app.take_unload_request());
        assert!(app.notes.is_empty());
        assert_eq!(app.state.closed().len(), 1);
        assert_eq!(app.session.get(&path), None);
        assert_eq!(log.borrow().eval.len(), 0);

        let dir2 = scratch("unmount");
        let mut app2 = app_at(&dir2, &[]);
        let mut fake_client = client("0x7", "z");
        fake_client.class = app2.app_id();
        let (hypr, _log) = FakeHypr::new(vec![fake_client]);
        app2.set_hyprland(Box::new(hypr));
        app2.open_note_by_name("keep", 0).unwrap();
        settle_note_loads(&mut app2);
        let keep_path = app2.windows[0].path.clone();
        app2.handle_note_key(&keep_path, Key::Character('z'), Modifiers::default(), 0);
        app2.tick(250);
        app2.unmount_lazy();
        assert!(app2.windows.is_empty());
        assert!(
            app2.state
                .notes()
                .iter()
                .any(|entry| entry.path == keep_path)
        );
        assert_eq!(std::fs::read_to_string(&keep_path).unwrap(), "z");
        assert!(!app2.take_unload_request());
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(dir2);
    }

    #[test]
    fn restore_opens_silent_notes_registers_rules_before_poll_and_reveals() {
        let dir = scratch("restore");
        let mut app = app_at(&dir, &[]);
        let path = write_note_fixture(&app, "restored.md", "hello");
        app.state.set_notes(&[OpenNoteEntry {
            path: path.clone(),
            ws: 4.0,
            x: 30.0,
            y: 40.0,
            w: 320.0,
            h: 260.0,
            ..OpenNoteEntry::default()
        }]);
        let mut fake_client = client("0x5", "restored");
        fake_client.class = app.app_id();
        let (hypr, log) = FakeHypr::new(vec![fake_client]);
        app.set_hyprland(Box::new(hypr));
        assert!(app.restore_signal());
        app.mount_lazy().unwrap();
        settle_note_loads(&mut app);
        {
            let captured = log.borrow();
            assert_eq!(captured.eval.len(), 1);
            assert!(captured.eval[0].contains("match = { class = \"^io"));
            assert!(captured.eval[0].contains("title = \"^restored$\" }"));
            assert!(captured.eval[0].contains("workspace = \"4 silent\""));
            assert!(captured.eval[0].contains("move = { 30, 40 }, size = { 320, 260 }"));
        }
        assert_eq!(app.windows.len(), 1);
        assert!(app.windows[0].editor.is_restoring());
        assert!(!app.windows[0].editor.is_focused());
        assert_eq!(app.session.rule_seq(), 1);
        app.tick(250);
        assert!(!app.windows[0].editor.is_restoring());
        let captured = log.borrow();
        assert_eq!(captured.dispatches.len(), 3);
        assert_eq!(
            captured.dispatches[0],
            "hl.dsp.window.move({ workspace = 4, follow = false, window = 'address:0x5' })"
        );
        assert_eq!(
            captured.dispatches[1],
            "hl.dsp.window.resize({ x = 320, y = 260, window = 'address:0x5' })"
        );
        assert_eq!(
            captured.dispatches[2],
            "hl.dsp.window.move({ x = 30, y = 40, window = 'address:0x5' })"
        );
        let debug = app.session_debug_state();
        assert!(debug.contains("\"addr\":\"0x5\""));
        assert!(debug.contains("\"applied\":true"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn restore_survives_rule_rejection_failsafe_reveals_and_skips_disabled_or_stale() {
        let dir = scratch("restore-error");
        let mut app = app_at(&dir, &[]);
        let path = write_note_fixture(&app, "kept.md", "x");
        app.state.set_notes(&[OpenNoteEntry {
            path: path.clone(),
            ws: 1.0,
            x: 1.0,
            y: 2.0,
            w: 3.0,
            h: 4.0,
            ..OpenNoteEntry::default()
        }]);
        let (hypr, log) = FakeHypr::new(Vec::new());
        log.borrow_mut().eval_error = true;
        app.set_hyprland(Box::new(hypr));
        app.mount_lazy().unwrap();
        settle_note_loads(&mut app);
        assert_eq!(log.borrow().eval.len(), 1);
        assert_eq!(app.windows.len(), 1);
        assert!(app.windows[0].editor.is_restoring());
        app.tick(3000);
        assert!(app.session.rule_seq() == 1);
        assert!(!app.windows[0].editor.is_restoring(), "failsafe reveals");

        let dir2 = scratch("restore-stale");
        let mut stale = app_at(&dir2, &[]);
        let (hypr, _) = FakeHypr::new(Vec::new());
        stale.set_hyprland(Box::new(hypr));
        stale.state.set_notes(&[OpenNoteEntry {
            path: dir2.join("missing.md").to_string_lossy().into_owned(),
            ws: 1.0,
            x: 0.0,
            y: 0.0,
            w: 250.0,
            h: 250.0,
            ..OpenNoteEntry::default()
        }]);
        assert!(!stale.restore_signal());
        stale.mount_lazy().unwrap();
        settle_note_loads(&mut stale);
        assert!(stale.windows.is_empty());
        assert!(stale.state.notes().is_empty());

        let dir3 = scratch("restore-disabled");
        let mut disabled = app_at(&dir3, &[]);
        let path3 = write_note_fixture(&disabled, "kept.md", "x");
        disabled
            .config
            .set("session.enabled", serde_json::json!(false))
            .unwrap();
        disabled.state.set_notes(&[OpenNoteEntry {
            path: path3,
            ws: 1.0,
            x: 0.0,
            y: 0.0,
            w: 250.0,
            h: 250.0,
            ..OpenNoteEntry::default()
        }]);
        disabled.mount_lazy().unwrap();
        settle_note_loads(&mut disabled);
        assert!(disabled.windows.is_empty());
        assert_eq!(disabled.state.notes().len(), 1);
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(dir2);
        let _ = std::fs::remove_dir_all(dir3);
    }

    #[test]
    fn restore_large_single_line_note_reveals_at_first_poll_without_rewrite() {
        use std::os::unix::fs::MetadataExt;
        let dir = scratch("restore-large");
        let mut app = app_at(&dir, &[]);
        let contents = "a".repeat(300_000);
        let path = write_note_fixture(&app, "huge.md", &contents);
        let inode_before = std::fs::metadata(&path).unwrap().ino();
        let history_path = crate::history_store::history_path_for(&app.env.paths, &path);
        assert!(!history_path.exists());
        let mut entry = OpenNoteEntry::new(path.clone(), 2.0, 10.0, 20.0, 250.0, 250.0);
        entry.cursor = Some(42);
        entry.scroll_offset = Some(12.0);
        app.state.set_notes(&[entry]);
        let (hypr, log) = FakeHypr::new(vec![client("0x1", "huge")]);
        app.set_hyprland(Box::new(hypr));
        app.mount_lazy().unwrap();
        settle_note_loads(&mut app);
        assert_eq!(app.windows.len(), 1);
        assert!(app.windows[0].editor.is_restoring());
        assert_eq!(app.windows[0].editor.buffer().cursor(), 42);
        assert_eq!(app.windows[0].editor.scroll_offset(), 12.0);
        assert_eq!(std::fs::metadata(&path).unwrap().ino(), inode_before);
        assert!(!history_path.exists());
        assert!(app.windows[0].editor.history().base.is_empty());
        let style = crate::style::NotesStyle::default();
        let target = tinshell_ui::RenderTarget::new(250.0, 250.0, 1.0);
        let hidden =
            crate::render::render_editor_surface(&app.windows[0].editor, &style, target, 0)
                .unwrap();
        assert!(hidden.width() > 0);
        let hidden_stride = hidden.stride() as usize;
        let mut hidden_center = (0u8, 0u8, 0u8, 0u8);
        let mut hidden_max_alpha = 0u8;
        hidden
            .with_data(|data| {
                let offset = 125 * hidden_stride + 125 * 4;
                hidden_center = (
                    data[offset + 2],
                    data[offset + 1],
                    data[offset],
                    data[offset + 3],
                );
                for y in 0..250 {
                    for x in 0..250 {
                        hidden_max_alpha =
                            hidden_max_alpha.max(data[y * hidden_stride + x * 4 + 3]);
                    }
                }
            })
            .unwrap();
        assert!(hidden_center.3 >= 126, "first frame lacks dark card fill");
        assert!(hidden_max_alpha <= 132, "hidden frame painted content");
        assert_eq!(
            app.windows[0].editor.layout_cache().borrow().test_stats().0,
            0
        );
        app.tick(250);
        assert!(
            !app.windows[0].editor.is_restoring(),
            "window waited for failsafe instead of first poll"
        );
        assert_eq!(log.borrow().eval.len(), 1);
        assert_eq!(app.windows[0].editor.reveal_deadline(250), Some(266));
        assert_eq!(app.next_deadline(), Some(266));
        let geometry = app.windows[0]
            .editor
            .note_geometry(&style, 250.0, 250.0, 250);
        assert!(geometry.line_count >= 1);
        assert!(geometry.content_height > 0.0);
        let mut now = 250u64;
        for _ in 0..16 {
            let Some(deadline) = app.next_deadline() else {
                break;
            };
            now = deadline;
            app.tick(now);
            if app.windows[0].editor.pad_opacity(now) >= 0.999 {
                break;
            }
        }
        assert!(
            app.windows[0].editor.pad_opacity(now) >= 0.999,
            "restore fade did not finish on frame deadlines"
        );
        let loaded =
            crate::render::render_editor_surface(&app.windows[0].editor, &style, target, now)
                .unwrap();
        let mut loaded_max_alpha = 0u8;
        let loaded_stride = loaded.stride() as usize;
        loaded
            .with_data(|data| {
                for y in 0..250 {
                    for x in 0..250 {
                        loaded_max_alpha =
                            loaded_max_alpha.max(data[y * loaded_stride + x * 4 + 3]);
                    }
                }
            })
            .unwrap();
        assert!(
            loaded_max_alpha > 140,
            "restored content missing after fade"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn lazy_host_restore_signal_and_claim_release_at_the_crate_boundary() {
        let dir = scratch("lazy");
        let paths = paths_at(&dir);
        let mut app = NotesApp::mount(
            AppEnv {
                identity: AppIdentity::development("notes", "notes"),
                paths: paths.clone(),
            },
            &[],
        )
        .unwrap();
        let (hypr, _log) = FakeHypr::new(Vec::new());
        app.set_hyprland(Box::new(hypr));
        let note = write_note_fixture(&app, "lazy.md", "x");
        app.state.set_notes(&[OpenNoteEntry {
            path: note,
            ws: 1.0,
            x: 1.0,
            y: 2.0,
            w: 3.0,
            h: 4.0,
            ..OpenNoteEntry::default()
        }]);
        let mut host: LazyHost<NotesApp> =
            LazyHost::with_restore(paths.clone(), "notes", 4242, false);
        host.register(
            LazyAppSpec::new(
                "notes",
                |app: &mut NotesApp| app.mount_lazy(),
                |app: &mut NotesApp| app.unmount_lazy(),
            )
            .restore_if(|app: &NotesApp| app.restore_signal()),
        );
        let report = host.restore(&mut app);
        assert_eq!(report.loaded, vec!["notes".to_string()]);
        assert!(paths.restore_claim_path("notes").exists());
        assert_eq!(app.windows.len(), 1);
        let claim = tinshell_app::read_restore_claim(&paths.restore_claim_path("notes"));
        assert_eq!(
            claim,
            Some(RestoreClaim {
                instance: "notes".into(),
                pid: 4242
            })
        );
        assert!(host.unload_now(&mut app, "notes", true));
        assert!(!paths.restore_claim_path("notes").exists());
        assert!(app.windows.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn save_as_and_key_chords_route_through_app() {
        let dir = scratch("saveas");
        let mut app = app_at(&dir, &[]);
        let (hypr, _) = FakeHypr::new(Vec::new());
        app.set_hyprland(Box::new(hypr));
        let target = dir.join("out/my note.md");
        let (prompter, log) = FakePrompter::new(Some(target.to_string_lossy().into_owned()));
        app.set_prompter(Box::new(prompter));
        app.open_note_by_name("saveme", 0).unwrap();
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        let ctrl_shift = Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::default()
        };
        assert_eq!(
            app.handle_note_key(&path, Key::Character('S'), ctrl_shift, 0),
            NoteKeyAction::SaveAs
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "");
        assert_eq!(
            SessionTracker::named_target_for(&app.state, &path).as_deref(),
            Some(target.to_string_lossy().as_ref())
        );
        assert_eq!(log.borrow().prompts.len(), 1);
        assert_eq!(log.borrow().prompts[0].title, "save note as file");
        assert_eq!(
            log.borrow().saved,
            vec![target.to_string_lossy().into_owned()]
        );
        app.handle_note_key(&path, Key::Character('a'), Modifiers::default(), 0);
        app.handle_note_key(
            &path,
            Key::Character('s'),
            Modifiers {
                ctrl: true,
                ..Modifiers::default()
            },
            0,
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "a");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
        assert_eq!(
            app.handle_note_key(&path, Key::Character('T'), ctrl_shift, 0),
            NoteKeyAction::Reopen
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn history_and_session_commands_report_open_state() {
        let dir = scratch("debug");
        let mut app = app_at(&dir, &[]);
        let mut fake_client = client("0x4", "a");
        fake_client.class = app.app_id();
        let (hypr, _log) = FakeHypr::new(vec![fake_client]);
        app.set_hyprland(Box::new(hypr));
        app.open_note_by_name("note", 0).unwrap();
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        app.handle_note_key(&path, Key::Character('a'), Modifiers::default(), 0);
        app.tick(250);
        let history = invoke(&mut app, &["notes", "history"]);
        let value: serde_json::Value =
            serde_json::from_str(history.stdout().unwrap().trim()).unwrap();
        assert_eq!(value[0]["steps"], 1);
        assert_eq!(value[0]["at"], 1);
        let session = invoke(&mut app, &["notes", "session"]);
        let text = session.stdout().unwrap();
        assert!(text.contains("\"path\":"));
        assert!(text.contains("\"addr\":\"0x4\""));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn service_dispatch_uses_shared_ipc_reply_envelopes() {
        let dir = scratch("service");
        let mut app = app_at(&dir, &[]);
        let registry = app.register_commands();
        let mut service = Service::new(app, registry).unwrap();
        let (open, quit) = service.handle_request(&Request::new(
            1,
            Call::Invoke {
                argv: vec!["notes".into(), "open".into(), "svc".into()],
            },
        ));
        assert!(!quit);
        assert_eq!(open.reply, Reply::text("ok"));
        let (missing, _) = service.handle_request(&Request::new(
            2,
            Call::Invoke {
                argv: vec!["notes".into(), "open".into()],
            },
        ));
        assert!(matches!(
            missing.reply,
            Reply::Error {
                error: ErrorKind::Usage,
                ..
            }
        ));
        let (ping, _) = service.handle_request(&Request::new(3, Call::Ping));
        assert_eq!(ping.reply, Reply::text("pong"));
        let (quit_reply, should_quit) = service.handle_request(&Request::new(4, Call::Quit));
        assert!(should_quit);
        assert_eq!(quit_reply.reply, Reply::text("ok"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn session_tracker_geometry_helpers_and_window_descriptor_match_old_contract() {
        let dir = scratch("window");
        let app = app_at(&dir, &[]);
        let spec = window::NoteWindowSpec::new("/tmp/example.md", 250.0, 250.0)
            .window_spec(app.env.identity.window_identity());
        match spec.kind {
            tinshell_window::WindowKind::Xdg {
                app_id,
                title,
                size,
            } => {
                assert_eq!(app_id, app.app_id());
                assert_eq!(title, "example");
                assert_eq!(size.resolve(None, None), (250, 250));
            }
            other => panic!("expected xdg window, got {other:?}"),
        }
        assert_eq!(
            map_rule_code(
                1,
                &MapPlacement {
                    path: "/tmp/a.md".into(),
                    x: 10.0,
                    y: 20.0,
                    w: 250.0,
                    h: 250.0,
                    ws: None,
                }
            ),
            "hl.window_rule({ name = \"notes-restore-1\", match = { class = \"^io\\\\.Astal\\\\.notes$\", title = \"^a$\" }, float = true, move = { 10, 20 }, size = { 250, 250 } })"
        );
        assert_eq!(
            ClosedNote::Entry {
                path: "/tmp/a.md".into(),
                geometry: Some(NoteGeometry {
                    x: 1.0,
                    y: 2.0,
                    w: 3.0,
                    h: 4.0,
                    ..NoteGeometry::default()
                })
            }
            .path(),
            "/tmp/a.md"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn save_as_runs_the_route_fixture_off_the_service_loop() {
        struct FixturePrompter {
            inner: crate::editor::RoutePrompter,
            saved: Rc<RefCell<Vec<String>>>,
        }
        impl NotePrompter for FixturePrompter {
            fn ask_input(&mut self, prompt: &SaveAsPrompt) -> Option<String> {
                self.inner.ask_input(prompt)
            }

            fn notify_saved(&mut self, target: &str) {
                self.saved.borrow_mut().push(target.to_string());
            }

            fn ask_input_async(
                &mut self,
                prompt: &SaveAsPrompt,
            ) -> std::sync::mpsc::Receiver<Option<String>> {
                self.inner.ask_input_async(prompt)
            }
        }
        let dir = scratch("saveas-async");
        let target = dir.join("export/async note.md");
        let route_log = dir.join("route.log");
        let home = dir.join("home");
        let script = home.join(".local/bin/tinshell-route");
        std::fs::create_dir_all(script.parent().unwrap()).unwrap();
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nsleep 0.4\nprintf '%s\\n' '{}'\n",
                route_log.display(),
                target.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut app = app_at(&dir, &[]);
        let (hypr, _) = FakeHypr::new(Vec::new());
        app.set_hyprland(Box::new(hypr));
        let saved = Rc::new(RefCell::new(Vec::new()));
        app.set_prompter(Box::new(FixturePrompter {
            inner: crate::editor::RoutePrompter::new(home),
            saved: Rc::clone(&saved),
        }));
        app.open_note_by_name("asyncnote", 0).unwrap();
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        app.type_note_text(&path, "asynchronous body", 0);
        let mut service = app.service().unwrap();
        let ctrl_shift = Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::default()
        };
        let started = Instant::now();
        assert_eq!(
            service
                .state
                .handle_note_key(&path, Key::Character('S'), ctrl_shift, 0),
            NoteKeyAction::SaveAs
        );
        assert!(started.elapsed() < Duration::from_millis(250));
        assert!(!target.exists());
        assert!(service.state.editor_for(&path).unwrap().is_saving());
        assert!(service.state.next_deadline().is_some());
        assert_eq!(
            service
                .state
                .handle_note_key(&path, Key::Character('S'), ctrl_shift, 0),
            NoteKeyAction::SaveAs
        );
        let deadline = Instant::now() + Duration::from_secs(4);
        while !target.exists() && Instant::now() < deadline {
            let _ = service.poll(Some(Duration::from_millis(5))).unwrap();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(target.exists(), "save-as target was never written");
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "asynchronous body"
        );
        assert!(!service.state.editor_for(&path).unwrap().is_saving());
        assert_eq!(
            service.state.editor_for(&path).unwrap().named_path(),
            Some(target.to_string_lossy().as_ref())
        );
        assert_eq!(
            SessionTracker::named_target_for(&service.state.state, &path).as_deref(),
            Some(target.to_string_lossy().as_ref())
        );
        assert_eq!(
            saved.borrow().as_slice(),
            &[target.to_string_lossy().into_owned()]
        );
        let log = std::fs::read_to_string(&route_log).unwrap();
        assert_eq!(log.lines().count(), 1);
        assert!(log.contains("promptd input "));
        let _ = std::fs::remove_dir_all(dir);
    }
}
