//! Annotate command routes.

use tinshell_app::CommandRegistry;
use tinshell_app::commands::ping;
use tinshell_ipc::{ErrorKind, Reply};

use crate::app::AnnotateApp;
use crate::editor::SaveResult;

/// Command paths under `annotate`.
pub const COMMAND_PATHS: &[&[&str]] = &[
    &["ping"],
    &["open"],
    &["save"],
    &["close"],
    &["reopen-last"],
    &["config", "get"],
    &["config", "set"],
    &["config", "reload"],
    &["config", "all"],
];

pub fn register(registry: &mut CommandRegistry<AnnotateApp>) {
    for path in COMMAND_PATHS {
        match *path {
            ["ping"] => registry.register(path, ping),
            ["open"] => registry.register(path, open),
            ["save"] => registry.register(path, save),
            ["close"] => registry.register(path, close),
            ["reopen-last"] => registry.register(path, reopen_last),
            ["config", "get"] | ["config", "set"] | ["config", "reload"] | ["config", "all"] => {}
            _ => registry.register_stub(path),
        }
    }
}

fn open(app: &mut AnnotateApp, tokens: &[String]) -> Reply {
    let path = tokens.join(" ");
    if path.is_empty() {
        app.open_empty();
        return Reply::text("ok");
    }
    match app.open_editor(Some(&path), None) {
        Ok(_) => Reply::text("ok"),
        Err(reason) => Reply::error(ErrorKind::InvalidValue, reason),
    }
}

fn save(app: &mut AnnotateApp, _args: &[String]) -> Reply {
    let Some(editor) = app.editors.last_mut() else {
        return Reply::error(ErrorKind::InvalidValue, "no editor window");
    };
    let result = editor.save(&app.config, &*app.effects);
    app.mark_session_changed();
    save_reply(result)
}

fn save_reply(result: SaveResult) -> Reply {
    if result.ok {
        match result.path {
            Some(path) => Reply::text(format!("ok: {}", path.display())),
            None => Reply::text("ok"),
        }
    } else {
        Reply::error(
            ErrorKind::InvalidValue,
            result.error.unwrap_or_else(|| "save failed".to_string()),
        )
    }
}

fn close(app: &mut AnnotateApp, _args: &[String]) -> Reply {
    app.close_editors();
    Reply::text("ok")
}

fn reopen_last(app: &mut AnnotateApp, tokens: &[String]) -> Reply {
    if !tokens.is_empty() {
        return Reply::error(ErrorKind::Usage, "usage: annotate reopen-last");
    }
    app.reopen_or_blank();
    Reply::text("ok")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::SideEffects;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use tinshell_app::{AppEnv, AppIdentity, Service};
    use tinshell_ipc::{Call, Request};
    use tinshell_paths::Paths;

    #[derive(Default)]
    struct Recorded {
        notified: Vec<PathBuf>,
        copied_images: Vec<PathBuf>,
        copied_texts: Vec<String>,
    }

    struct FakeEffects(Arc<Mutex<Recorded>>);

    impl SideEffects for FakeEffects {
        fn notify_saved(&self, path: &Path) {
            self.0.lock().unwrap().notified.push(path.to_path_buf());
        }

        fn copy_image_file(&self, path: &Path) {
            self.0
                .lock()
                .unwrap()
                .copied_images
                .push(path.to_path_buf());
        }

        fn copy_text(&self, text: &str) {
            self.0.lock().unwrap().copied_texts.push(text.to_string());
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-annotate-cmd-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn app_at(dir: &Path) -> AnnotateApp {
        std::fs::create_dir_all(dir.join("runtime")).unwrap();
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
        AnnotateApp::mount(
            AppEnv {
                identity: AppIdentity::development("annotate", "annotate"),
                paths,
            },
            &[],
        )
        .unwrap()
    }

    fn fixture(dir: &Path, name: &str) -> PathBuf {
        let bytes = tinshell_ui::HeadlessSurface::render_png(
            tinshell_ui::RenderTarget::new(20.0, 10.0, 1.0),
            |canvas| {
                canvas.fill_rect(
                    tinshell_draw::Rect::new(0.0, 0.0, 20.0, 10.0),
                    tinshell_draw::Paint::from_rgb8(40, 50, 60, 1.0),
                );
            },
        )
        .unwrap();
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn settle_loads(app: &mut AnnotateApp) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut now = 0u64;
        while app.editors.iter().any(|editor| editor.loading) {
            assert!(
                std::time::Instant::now() < deadline,
                "background image load did not finish"
            );
            app.tick(now);
            now = now.saturating_add(20);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    fn invoke(
        app: &mut AnnotateApp,
        registry: &CommandRegistry<AnnotateApp>,
        args: &[&str],
    ) -> Reply {
        let argv: Vec<String> = args.iter().map(|arg| (*arg).to_string()).collect();
        registry.invoke(app, &argv)
    }

    #[test]
    fn every_annotate_route_is_registered_and_basic_commands_work() {
        let dir = scratch("routes");
        let mut app = app_at(&dir);
        let registry = app.register_commands();
        for path in COMMAND_PATHS {
            assert!(registry.has_route("annotate", path), "missing {path:?}");
        }
        assert_eq!(
            invoke(&mut app, &registry, &["annotate", "ping"]),
            Reply::text("pong")
        );
        assert_eq!(
            invoke(
                &mut app,
                &registry,
                &["annotate", "config", "get", "export.suffix"]
            ),
            Reply::json(serde_json::json!("-annotated"))
        );
        assert_eq!(
            invoke(
                &mut app,
                &registry,
                &["annotate", "config", "get", "window.defaultWidth"]
            ),
            Reply::json(serde_json::json!(630))
        );
        assert_eq!(
            invoke(&mut app, &registry, &["annotate", "config", "all"]),
            Reply::json(app.config.all().clone())
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn open_empty_mounts_an_editor_and_refuses_invalid_paths() {
        let dir = scratch("open-refused");
        let mut app = app_at(&dir);
        let registry = app.register_commands();
        assert_eq!(
            invoke(&mut app, &registry, &["annotate", "open"]),
            Reply::text("ok")
        );
        assert_eq!(app.editor_count(), 1);
        assert!(app.newest().unwrap().image.is_none());
        let missing = dir.join("missing.png");
        let reply = invoke(
            &mut app,
            &registry,
            &["annotate", "open", &missing.to_string_lossy()],
        );
        assert_eq!(
            reply,
            Reply::error(
                ErrorKind::InvalidValue,
                format!("no such file or directory: {}", missing.display())
            )
        );
        let folder = dir.join("folder");
        std::fs::create_dir_all(&folder).unwrap();
        let reply = invoke(
            &mut app,
            &registry,
            &["annotate", "open", &folder.to_string_lossy()],
        );
        assert_eq!(
            reply,
            Reply::error(
                ErrorKind::InvalidValue,
                format!("is a directory: {}", folder.display())
            )
        );
        let text = dir.join("notes.txt");
        std::fs::write(&text, "hello").unwrap();
        let reply = invoke(
            &mut app,
            &registry,
            &["annotate", "open", &text.to_string_lossy()],
        );
        assert_eq!(
            reply,
            Reply::error(
                ErrorKind::InvalidValue,
                format!("not a still image: {}", text.display())
            )
        );
        assert_eq!(app.editor_count(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn open_mounts_one_editor_per_call_and_save_and_close_work() {
        let dir = scratch("open-save-close");
        let mut app = app_at(&dir);
        let recorded = Arc::new(Mutex::new(Recorded::default()));
        app.effects = Box::new(FakeEffects(Arc::clone(&recorded)));
        let registry = app.register_commands();
        let image = fixture(&dir, "shot one.png");
        let reply = invoke(
            &mut app,
            &registry,
            &["annotate", "open", &image.to_string_lossy()],
        );
        assert_eq!(reply, Reply::text("ok"));
        assert_eq!(app.editor_count(), 1);
        assert_eq!(app.pending_placements(), 1);
        let reply = invoke(
            &mut app,
            &registry,
            &["annotate", "open", &image.to_string_lossy()],
        );
        assert_eq!(reply, Reply::text("ok"));
        assert_eq!(app.editor_count(), 2);
        assert!(app.editors.iter().all(|editor| editor.loading));
        assert!(app.editors.iter().all(|editor| editor.image.is_none()));
        settle_loads(&mut app);
        assert!(app.editors.iter().all(|editor| editor.image.is_some()));
        let reply = invoke(&mut app, &registry, &["annotate", "save"]);
        let out = dir.join("shot one-annotated.png");
        assert_eq!(reply, Reply::text(format!("ok: {}", out.display())));
        assert!(out.exists());
        assert_eq!(recorded.lock().unwrap().notified, vec![out]);
        let reply = invoke(&mut app, &registry, &["annotate", "close"]);
        assert_eq!(reply, Reply::text("ok"));
        assert_eq!(app.editor_count(), 0);
        let reply = invoke(&mut app, &registry, &["annotate", "save"]);
        assert_eq!(
            reply,
            Reply::error(ErrorKind::InvalidValue, "no editor window")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reopen_last_command_restores_closed_editor_and_blank_falls_back() {
        let dir = scratch("reopen-command");
        let mut app = app_at(&dir);
        app.effects = Box::new(FakeEffects(Arc::new(Mutex::new(Recorded::default()))));
        let registry = app.register_commands();
        let image = fixture(&dir, "shot.png");
        assert_eq!(
            invoke(
                &mut app,
                &registry,
                &["annotate", "open", &image.to_string_lossy()]
            ),
            Reply::text("ok")
        );
        settle_loads(&mut app);
        assert_eq!(
            invoke(&mut app, &registry, &["annotate", "reopen-last", "extra"]),
            Reply::error(ErrorKind::Usage, "usage: annotate reopen-last")
        );
        assert_eq!(
            invoke(&mut app, &registry, &["annotate", "close"]),
            Reply::text("ok")
        );
        assert_eq!(app.editor_count(), 0);
        assert_eq!(app.state.closed().len(), 1);
        assert_eq!(
            invoke(&mut app, &registry, &["annotate", "reopen-last"]),
            Reply::text("ok")
        );
        assert!(app.newest().unwrap().loading);
        settle_loads(&mut app);
        assert_eq!(app.editor_count(), 1);
        assert_eq!(app.newest().unwrap().image.as_ref().unwrap().path, image);
        assert_eq!(
            invoke(&mut app, &registry, &["annotate", "close"]),
            Reply::text("ok")
        );
        std::fs::remove_file(&image).unwrap();
        assert_eq!(
            invoke(&mut app, &registry, &["annotate", "reopen-last"]),
            Reply::text("ok")
        );
        assert_eq!(app.editor_count(), 1);
        assert!(app.newest().unwrap().image.is_none());
        assert!(app.state.closed().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn empty_editor_save_reports_no_image_loaded() {
        let dir = scratch("empty-editor");
        let mut app = app_at(&dir);
        app.effects = Box::new(FakeEffects(Arc::new(Mutex::new(Recorded::default()))));
        let registry = app.register_commands();
        let id = app.open_empty();
        assert_eq!(id, 1);
        let reply = invoke(&mut app, &registry, &["annotate", "save"]);
        assert_eq!(
            reply,
            Reply::error(ErrorKind::InvalidValue, "no image loaded")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn service_envelopes_round_trip_invoke_errors_namespaces_and_quit() {
        let dir = scratch("service");
        let mut app = app_at(&dir);
        app.effects = Box::new(FakeEffects(Arc::new(Mutex::new(Recorded::default()))));
        let registry = app.register_commands();
        let mut service = Service::new(app, registry).unwrap();
        let ping = Request::new(
            1,
            Call::Invoke {
                argv: vec!["annotate".into(), "ping".into()],
            },
        );
        let (response, quit) = service.handle_request(&ping);
        assert!(!quit);
        assert_eq!(response.id, 1);
        assert_eq!(response.reply, Reply::text("pong"));
        let bad = Request::new(
            2,
            Call::Invoke {
                argv: vec!["annotate".into(), "save".into()],
            },
        );
        let (response, _) = service.handle_request(&bad);
        assert!(matches!(
            response.reply,
            Reply::Error {
                error: ErrorKind::InvalidValue,
                ..
            }
        ));
        let unknown = Request::new(
            3,
            Call::Invoke {
                argv: vec!["annotate".into(), "bogus".into()],
            },
        );
        let (response, _) = service.handle_request(&unknown);
        assert!(matches!(
            response.reply,
            Reply::Error {
                error: ErrorKind::UnknownCommand,
                ..
            }
        ));
        let list = service.handle_request(&Request::new(4, Call::ListNamespaces));
        assert_eq!(
            list.0.reply,
            Reply::json(serde_json::json!({"namespaces": ["annotate"]}))
        );
        let quit = service.handle_request(&Request::new(5, Call::Quit));
        assert!(quit.1);
        assert_eq!(quit.0.reply, Reply::text("ok"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cold_start_args_open_the_named_image_or_an_empty_editor() {
        let dir = scratch("cold-start");
        let image = fixture(&dir, "shot.png");
        let base = app_at(&dir);
        let env = base.env.clone();
        let mut opened = AnnotateApp::mount(
            env.clone(),
            &["open".to_string(), image.to_string_lossy().into_owned()],
        )
        .unwrap();
        assert_eq!(opened.editor_count(), 1);
        assert!(opened.newest().unwrap().loading);
        assert!(opened.newest().unwrap().image.is_none());
        settle_loads(&mut opened);
        assert!(opened.newest().unwrap().image.is_some());
        let bare = AnnotateApp::mount(env, &["open".to_string()]).unwrap();
        assert_eq!(bare.editor_count(), 1);
        assert!(bare.newest().unwrap().image.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}
