//! Files command surface.

use tinshell_app::{CommandRegistry, commands::ping, register_config_commands};
use tinshell_config::Tier;
use tinshell_ipc::{ErrorKind, Reply};

use crate::app::FilesApp;

/// Command paths under `files`.
pub const COMMAND_PATHS: &[&[&str]] = &[
    &["ping"],
    &["open"],
    &["new"],
    &["navigate"],
    &["up"],
    &["back"],
    &["forward"],
    &["reload"],
    &["close"],
    &["toggle-hidden"],
    &["mkdir"],
    &["rename"],
    &["trash"],
    &["reveal"],
    &["config", "get"],
    &["config", "set"],
    &["config", "reload"],
    &["config", "all"],
];

pub fn register(registry: &mut CommandRegistry<FilesApp>) {
    registry.register(&["ping"], ping);
    registry.register(&["open"], open);
    registry.register(&["new"], new);
    registry.register(&["navigate"], navigate);
    registry.register(&["up"], up);
    registry.register(&["back"], back);
    registry.register(&["forward"], forward);
    registry.register(&["reload"], reload);
    registry.register(&["close"], close);
    registry.register(&["toggle-hidden"], toggle_hidden);
    registry.register(&["mkdir"], mkdir);
    registry.register(&["rename"], rename);
    registry.register(&["trash"], trash);
    registry.register(&["reveal"], reveal);
}

fn no_window() -> Reply {
    Reply::error(ErrorKind::Unavailable, "no window")
}

fn open(app: &mut FilesApp, args: &[String]) -> Reply {
    let joined = args.join(" ");
    let path = if joined.is_empty() {
        None
    } else {
        Some(joined)
    };
    app.open_path(path.as_deref());
    Reply::text("ok")
}

fn new(app: &mut FilesApp, args: &[String]) -> Reply {
    let joined = args.join(" ");
    let path = if joined.is_empty() {
        None
    } else {
        Some(joined)
    };
    app.new_window(path.as_deref());
    Reply::text("ok")
}

fn navigate(app: &mut FilesApp, args: &[String]) -> Reply {
    if args.is_empty() {
        return Reply::error(ErrorKind::Usage, "usage: navigate <path>");
    }
    let path = args.join(" ");
    let hub = &app.hub;
    let Some(window) = app.registry.active_mut() else {
        return no_window();
    };
    let target = crate::fs::absolute_path(&path, &window.home);
    window.navigate(&target, hub);
    Reply::text("ok")
}

fn up(app: &mut FilesApp, _args: &[String]) -> Reply {
    let hub = &app.hub;
    let Some(window) = app.registry.active_mut() else {
        return no_window();
    };
    window.up(hub);
    Reply::text("ok")
}

fn back(app: &mut FilesApp, _args: &[String]) -> Reply {
    let hub = &app.hub;
    let Some(window) = app.registry.active_mut() else {
        return no_window();
    };
    window.back(hub);
    Reply::text("ok")
}

fn forward(app: &mut FilesApp, _args: &[String]) -> Reply {
    let hub = &app.hub;
    let Some(window) = app.registry.active_mut() else {
        return no_window();
    };
    window.forward(hub);
    Reply::text("ok")
}

fn reload(app: &mut FilesApp, _args: &[String]) -> Reply {
    let hub = &app.hub;
    let Some(window) = app.registry.active_mut() else {
        return no_window();
    };
    window.reload(hub);
    Reply::text("ok")
}

fn close(app: &mut FilesApp, _args: &[String]) -> Reply {
    if app.close_active_window() {
        Reply::text("ok")
    } else {
        no_window()
    }
}

fn toggle_hidden(app: &mut FilesApp, _args: &[String]) -> Reply {
    let next = app.toggle_hidden();
    Reply::text(format!("hidden: {}", if next { "on" } else { "off" }))
}

fn mkdir(app: &mut FilesApp, args: &[String]) -> Reply {
    if args.is_empty() {
        return Reply::error(ErrorKind::Usage, "usage: mkdir <name>");
    }
    let name = args.join(" ");
    let hub = &app.hub;
    let Some(window) = app.registry.active_mut() else {
        return no_window();
    };
    match window.mkdir(&name, hub) {
        Ok(()) => Reply::text("ok"),
        Err(error) => Reply::error(ErrorKind::InvalidValue, error),
    }
}

fn rename(app: &mut FilesApp, args: &[String]) -> Reply {
    if args.is_empty() {
        return Reply::error(ErrorKind::Usage, "usage: rename <new-name>");
    }
    let name = args.join(" ");
    let hub = &app.hub;
    let Some(window) = app.registry.active_mut() else {
        return no_window();
    };
    match window.rename_selected(&name, hub) {
        Ok(()) => Reply::text("ok"),
        Err(error) => Reply::error(ErrorKind::InvalidValue, error),
    }
}

fn trash(app: &mut FilesApp, _args: &[String]) -> Reply {
    match app.trash_active() {
        Ok(()) => Reply::text("ok"),
        Err(error) => Reply::error(ErrorKind::Unavailable, error),
    }
}

fn reveal(app: &mut FilesApp, args: &[String]) -> Reply {
    if args.is_empty() {
        return Reply::error(ErrorKind::Usage, "usage: reveal <path>");
    }
    let target = args.join(" ");
    let hub = &app.hub;
    let Some(window) = app.registry.active_mut() else {
        return no_window();
    };
    match window.reveal(&target, hub) {
        Ok(()) => Reply::text("ok"),
        Err(error) => Reply::error(ErrorKind::InvalidValue, error),
    }
}

fn shared_config_invoke(app: &mut FilesApp, argv: Vec<String>) -> Reply {
    let mut shared: CommandRegistry<FilesApp> = CommandRegistry::new("files");
    register_config_commands(&mut shared, true);
    shared.invoke(app, &argv)
}

pub fn config_set_with_refresh(app: &mut FilesApp, args: &[String]) -> Reply {
    let mut argv = vec!["files".to_string(), "config".to_string(), "set".to_string()];
    argv.extend(args.iter().cloned());
    let reply = shared_config_invoke(app, argv);
    if matches!(&reply, Reply::Text { text } if text == "ok")
        && let Some(path) = args.first()
        && app.config.tier_of(path) == Tier::Live
    {
        app.refresh_all();
    }
    reply
}

pub fn config_reload_with_refresh(app: &mut FilesApp, args: &[String]) -> Reply {
    let mut argv = vec![
        "files".to_string(),
        "config".to_string(),
        "reload".to_string(),
    ];
    argv.extend(args.iter().cloned());
    let reply = shared_config_invoke(app, argv);
    if matches!(&reply, Reply::Text { text } if text == "reloaded") {
        app.refresh_all();
    }
    reply
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::{ProcessRunner, RunResult};
    use std::collections::VecDeque;
    use std::fs;
    use std::path::PathBuf;

    #[derive(Default)]
    struct FakeRunner {
        results: VecDeque<Result<RunResult, String>>,
        calls: Vec<Vec<String>>,
    }

    impl ProcessRunner for FakeRunner {
        fn run(&mut self, argv: &[String], _timeout_ms: Option<u64>) -> Result<RunResult, String> {
            self.calls.push(argv.to_vec());
            self.results.pop_front().unwrap_or(Ok(RunResult {
                exit: 0,
                stdout: String::new(),
            }))
        }

        fn spawn_detached(&mut self, _argv: &[String]) -> Result<(), String> {
            Ok(())
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tinshell-files-cmd-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn app_at(dir: &std::path::Path, work: &std::path::Path) -> FilesApp {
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
        let paths = tinshell_paths::Paths::resolve(&env).unwrap();
        let mut app = FilesApp::mount(
            tinshell_app::AppEnv {
                identity: tinshell_app::AppIdentity::development("files", "files"),
                paths,
            },
            &[],
        )
        .unwrap();
        app.config.set_live(
            "startup.dir",
            serde_json::json!(work.to_string_lossy().into_owned()),
        );
        app
    }

    fn invoke(app: &mut FilesApp, tokens: &[&str]) -> Reply {
        let registry = app.register_commands();
        let argv: Vec<String> = tokens.iter().map(|token| (*token).to_string()).collect();
        registry.invoke(app, &argv)
    }

    #[test]
    fn every_files_route_is_registered_and_basic_commands_work() {
        let dir = scratch("routes");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("a.txt"), b"one").unwrap();
        let mut app = app_at(&dir, &work);
        let registry = app.register_commands();
        for path in COMMAND_PATHS {
            assert!(registry.has_route("files", path), "missing {path:?}");
        }
        assert_eq!(
            registry.invoke(&mut app, &["files".into(), "ping".into()]),
            Reply::text("pong")
        );
        assert_eq!(
            registry.invoke(&mut app, &["files".into(), "toggle-hidden".into()]),
            Reply::text("hidden: on")
        );
        assert_eq!(
            registry.invoke(&mut app, &["files".into(), "toggle-hidden".into()]),
            Reply::text("hidden: off")
        );
        assert_eq!(
            registry.invoke(
                &mut app,
                &[
                    "files".into(),
                    "config".into(),
                    "get".into(),
                    "window.width".into()
                ]
            ),
            Reply::json(serde_json::json!(620))
        );
        assert!(matches!(
            registry.invoke(&mut app, &["files".into(), "navigate".into()]),
            Reply::Error {
                error: ErrorKind::Usage,
                ..
            }
        ));
        assert!(matches!(
            registry.invoke(
                &mut app,
                &[
                    "files".into(),
                    "navigate".into(),
                    work.to_string_lossy().into()
                ]
            ),
            Reply::Error {
                error: ErrorKind::Unavailable,
                ..
            }
        ));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn open_new_navigation_history_close_and_hidden_toggle_work() {
        let dir = scratch("navigation");
        let work = dir.join("work");
        let sub = work.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(work.join("a.txt"), b"one").unwrap();
        std::fs::write(work.join(".hidden"), b"secret").unwrap();
        std::fs::write(sub.join("nested.txt"), b"nested").unwrap();
        let mut app = app_at(&dir, &work);

        assert_eq!(invoke(&mut app, &["files", "open"]), Reply::text("ok"));
        assert_eq!(app.registry.len(), 1);
        assert!(app.wait_for_listings(std::time::Duration::from_secs(2)));
        let window = app.registry.active().unwrap();
        assert_eq!(window.path, work.to_string_lossy());
        let names: Vec<&str> = window.rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, vec!["sub", "a.txt"]);

        assert_eq!(
            invoke(&mut app, &["files", "toggle-hidden"]),
            Reply::text("hidden: on")
        );
        let window = app.registry.active().unwrap();
        let names: Vec<&str> = window.rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, vec!["sub", ".hidden", "a.txt"]);
        assert!(app.wait_for_listings(std::time::Duration::from_secs(2)));

        let sub_path = sub.to_string_lossy().into_owned();
        assert_eq!(
            invoke(&mut app, &["files", "navigate", &sub_path]),
            Reply::text("ok")
        );
        assert!(app.wait_for_listings(std::time::Duration::from_secs(2)));
        assert_eq!(app.registry.active().unwrap().path, sub_path);
        assert_eq!(invoke(&mut app, &["files", "back"]), Reply::text("ok"));
        assert!(app.wait_for_listings(std::time::Duration::from_secs(2)));
        assert_eq!(app.registry.active().unwrap().path, work.to_string_lossy());
        assert_eq!(invoke(&mut app, &["files", "forward"]), Reply::text("ok"));
        assert!(app.wait_for_listings(std::time::Duration::from_secs(2)));
        assert_eq!(app.registry.active().unwrap().path, sub_path);
        assert_eq!(invoke(&mut app, &["files", "up"]), Reply::text("ok"));
        assert!(app.wait_for_listings(std::time::Duration::from_secs(2)));
        assert_eq!(app.registry.active().unwrap().path, work.to_string_lossy());

        assert_eq!(invoke(&mut app, &["files", "open"]), Reply::text("ok"));
        assert_eq!(app.registry.len(), 1);
        assert_eq!(invoke(&mut app, &["files", "new"]), Reply::text("ok"));
        assert_eq!(app.registry.len(), 2);
        assert_eq!(invoke(&mut app, &["files", "close"]), Reply::text("ok"));
        assert_eq!(app.registry.len(), 1);
        assert!(matches!(
            invoke(&mut app, &["files", "navigate"]),
            Reply::Error {
                error: ErrorKind::Usage,
                ..
            }
        ));
        assert_eq!(invoke(&mut app, &["files", "close"]), Reply::text("ok"));
        assert!(matches!(
            invoke(&mut app, &["files", "close"]),
            Reply::Error {
                error: ErrorKind::Unavailable,
                ..
            }
        ));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn mkdir_rename_trash_and_reveal_operate_on_generated_tree() {
        let dir = scratch("operations");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("draft.txt"), b"one").unwrap();
        let mut app = app_at(&dir, &work);
        app.config
            .set_live("trash.confirm", serde_json::json!(false));
        app.config
            .set_live("trash.useTrash", serde_json::json!(false));
        app.config
            .set_live("view.showSize", serde_json::json!(true));
        assert_eq!(invoke(&mut app, &["files", "open"]), Reply::text("ok"));
        assert!(app.wait_for_listings(std::time::Duration::from_secs(2)));

        assert_eq!(
            invoke(&mut app, &["files", "mkdir", "fresh"]),
            Reply::text("ok")
        );
        assert!(work.join("fresh").is_dir());
        assert!(app.wait_for_listings(std::time::Duration::from_secs(2)));
        assert!(
            app.registry
                .active()
                .unwrap()
                .rows
                .iter()
                .any(|row| row.name == "fresh")
        );

        let window = app.registry.active_mut().unwrap();
        let draft_index = window
            .rows
            .iter()
            .position(|row| row.name == "draft.txt")
            .unwrap();
        window.select(Some(draft_index));
        assert_eq!(
            invoke(&mut app, &["files", "rename", "renamed.txt"]),
            Reply::text("ok")
        );
        assert!(!work.join("draft.txt").exists());
        assert!(work.join("renamed.txt").exists());
        assert!(app.wait_for_listings(std::time::Duration::from_secs(2)));

        let window = app.registry.active_mut().unwrap();
        let renamed_index = window
            .rows
            .iter()
            .position(|row| row.name == "renamed.txt")
            .unwrap();
        window.select(Some(renamed_index));
        assert_eq!(invoke(&mut app, &["files", "trash"]), Reply::text("ok"));
        assert!(!work.join("renamed.txt").exists());
        assert!(app.wait_for_listings(std::time::Duration::from_secs(2)));

        let reveal_target = work.join("fresh");
        let reveal_path = reveal_target.to_string_lossy().into_owned();
        assert_eq!(
            invoke(&mut app, &["files", "reveal", &reveal_path]),
            Reply::text("ok")
        );
        assert!(app.wait_for_listings(std::time::Duration::from_secs(2)));
        assert_eq!(app.registry.active().unwrap().path, work.to_string_lossy());
        assert!(app.registry.active().unwrap().pending_reveal.is_none());
        let selected = app.registry.active().unwrap().selected().unwrap();
        assert_eq!(selected.name, "fresh");

        assert!(matches!(
            invoke(&mut app, &["files", "mkdir"]),
            Reply::Error {
                error: ErrorKind::Usage,
                ..
            }
        ));
        assert!(matches!(
            invoke(&mut app, &["files", "rename"]),
            Reply::Error {
                error: ErrorKind::Usage,
                ..
            }
        ));
        assert!(matches!(
            invoke(&mut app, &["files", "reveal"]),
            Reply::Error {
                error: ErrorKind::Usage,
                ..
            }
        ));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn trash_with_confirm_queues_prompt_and_runs_after_ok() {
        let dir = scratch("trash-prompt");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("draft.txt"), b"one").unwrap();
        let mut app = app_at(&dir, &work);
        app.config
            .set_live("trash.confirm", serde_json::json!(true));
        app.config
            .set_live("trash.useTrash", serde_json::json!(false));
        assert_eq!(invoke(&mut app, &["files", "open"]), Reply::text("ok"));
        assert!(app.wait_for_listings(std::time::Duration::from_secs(2)));
        let window = app.registry.active_mut().unwrap();
        let index = window
            .rows
            .iter()
            .position(|row| row.name == "draft.txt")
            .unwrap();
        window.select(Some(index));
        assert_eq!(invoke(&mut app, &["files", "trash"]), Reply::text("ok"));
        assert!(work.join("draft.txt").exists());
        assert_eq!(app.pending_prompts.len(), 1);
        let prompt_id = app.pending_prompts[0].id;
        let mut runner = FakeRunner::default();
        runner.results.push_back(Ok(RunResult {
            exit: 0,
            stdout: "ok\n".to_string(),
        }));
        app.run_prompt(prompt_id, &mut runner).unwrap();
        assert_eq!(runner.calls.len(), 1);
        assert_eq!(runner.calls[0][1], "promptd");
        assert_eq!(runner.calls[0][2], "confirm");
        assert!(!work.join("draft.txt").exists());
        assert!(app.wait_for_listings(std::time::Duration::from_secs(2)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn live_config_set_refreshes_open_windows_and_unknown_view_key_is_refused() {
        let dir = scratch("config");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("a.txt"), b"1234567890").unwrap();
        let mut app = app_at(&dir, &work);
        assert_eq!(invoke(&mut app, &["files", "open"]), Reply::text("ok"));
        assert!(app.wait_for_listings(std::time::Duration::from_secs(2)));
        assert!(
            app.registry
                .active()
                .unwrap()
                .policy
                .visible_columns()
                .contains(&crate::fs::SortKey::Size)
        );
        assert_eq!(
            invoke(
                &mut app,
                &["files", "config", "set", "view.showSize", "false"]
            ),
            Reply::text("ok")
        );
        assert!(
            !app.registry
                .active()
                .unwrap()
                .policy
                .visible_columns()
                .contains(&crate::fs::SortKey::Size)
        );
        let refused = invoke(
            &mut app,
            &["files", "config", "set", "view.showHidden", "true"],
        );
        assert!(matches!(
            refused,
            Reply::Error {
                error: ErrorKind::InvalidValue,
                ..
            }
        ));
        assert_eq!(
            invoke(&mut app, &["files", "config", "get", "view.showSize"]),
            Reply::json(serde_json::json!(false))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn new_folder_prompt_creates_directory_and_reports_prompt_failure() {
        let dir = scratch("new-folder");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let mut app = app_at(&dir, &work);
        assert_eq!(invoke(&mut app, &["files", "open"]), Reply::text("ok"));
        assert!(app.wait_for_listings(std::time::Duration::from_secs(2)));
        let id = app.registry.active_id().unwrap();
        let outcome = app.handle_key(
            id,
            tinshell_ui::input::Key::Character('n'),
            tinshell_ui::input::Modifiers {
                ctrl: true,
                ..Default::default()
            },
        );
        assert_eq!(outcome, crate::browser::BrowserKeyOutcome::Handled);
        assert_eq!(app.pending_prompts.len(), 1);
        let prompt_id = app.pending_prompts[0].id;
        let mut runner = FakeRunner::default();
        runner.results.push_back(Ok(RunResult {
            exit: 0,
            stdout: "my folder\n".to_string(),
        }));
        app.run_prompt(prompt_id, &mut runner).unwrap();
        assert_eq!(runner.calls[0][2], "input");
        assert!(work.join("my folder").is_dir());
        assert!(app.wait_for_listings(std::time::Duration::from_secs(2)));
        assert!(
            app.registry
                .active()
                .unwrap()
                .rows
                .iter()
                .any(|row| row.name == "my folder")
        );

        app.handle_key(
            id,
            tinshell_ui::input::Key::Character('n'),
            tinshell_ui::input::Modifiers {
                ctrl: true,
                ..Default::default()
            },
        );
        let prompt_id = app.pending_prompts[0].id;
        let mut runner = FakeRunner::default();
        runner.results.push_back(Err("spawn failed".to_string()));
        app.run_prompt(prompt_id, &mut runner).unwrap();
        assert_eq!(
            app.registry.active().unwrap().error.as_deref(),
            Some("cannot create folder: prompt failed")
        );

        app.registry.active_mut().unwrap().set_error(None);
        app.handle_key(
            id,
            tinshell_ui::input::Key::Character('n'),
            tinshell_ui::input::Modifiers {
                ctrl: true,
                ..Default::default()
            },
        );
        let prompt_id = app.pending_prompts[0].id;
        let mut runner = FakeRunner::default();
        runner.results.push_back(Ok(RunResult {
            exit: 0,
            stdout: "error: cancelled".to_string(),
        }));
        app.run_prompt(prompt_id, &mut runner).unwrap();
        assert!(app.registry.active().unwrap().error.is_none());
        assert_eq!(fs::read_dir(&work).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }
}
