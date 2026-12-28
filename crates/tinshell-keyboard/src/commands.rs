//! Keyboard command routes.

use tinshell_app::CommandRegistry;
use tinshell_app::commands::ping;
use tinshell_ipc::{ErrorKind, Reply};

use crate::app::KeyboardApp;

/// Command paths under `keyboard`.
pub const COMMAND_PATHS: &[&[&str]] = &[
    &["toggle"],
    &["show"],
    &["hide"],
    &["ping"],
    &["rebuild"],
    &["status"],
    &["key"],
    &["repeat", "get"],
    &["layout", "get"],
    &["layout", "set"],
    &["layout", "next"],
    &["show-mode", "get"],
    &["show-mode", "set"],
    &["tablet", "get"],
    &["tablet", "set"],
    &["debug", "css"],
    &["debug", "tree"],
    &["config", "get"],
    &["config", "set"],
    &["config", "reload"],
    &["config", "all"],
];

pub fn register(registry: &mut CommandRegistry<KeyboardApp>) {
    for path in COMMAND_PATHS {
        match *path {
            ["ping"] => registry.register(path, ping),
            ["toggle"] => registry.register(path, toggle),
            ["show"] => registry.register(path, show),
            ["hide"] => registry.register(path, hide),
            ["rebuild"] => registry.register(path, rebuild),
            ["status"] => registry.register(path, status),
            ["key"] => registry.register(path, key),
            ["repeat", "get"] => registry.register(path, repeat_get),
            ["layout", "get"] => registry.register(path, layout_get),
            ["layout", "set"] => registry.register(path, layout_set),
            ["layout", "next"] => registry.register(path, layout_next),
            ["show-mode", "get"] => registry.register(path, show_mode_get),
            ["show-mode", "set"] => registry.register(path, show_mode_set),
            ["tablet", "get"] => registry.register(path, tablet_get),
            ["tablet", "set"] => registry.register(path, tablet_set),
            ["debug", "css"] => registry.register(path, debug_css),
            ["debug", "tree"] => registry.register(path, debug_tree),
            _ => {}
        }
    }
}

fn toggle(app: &mut KeyboardApp, _args: &[String]) -> Reply {
    app.toggle();
    Reply::text("ok")
}

fn show(app: &mut KeyboardApp, _args: &[String]) -> Reply {
    app.show_keyboard();
    Reply::text("ok")
}

fn hide(app: &mut KeyboardApp, _args: &[String]) -> Reply {
    app.hide_keyboard();
    Reply::text("ok")
}

fn rebuild(app: &mut KeyboardApp, _args: &[String]) -> Reply {
    app.refresh_monitor_width();
    Reply::text("ok")
}

fn status(app: &mut KeyboardApp, _args: &[String]) -> Reply {
    Reply::text(app.status())
}

fn key(app: &mut KeyboardApp, args: &[String]) -> Reply {
    let Some(keysym) = args.first().filter(|value| !value.is_empty()) else {
        return Reply::error(ErrorKind::Usage, "usage key <keysym>");
    };
    if app.send_key_checked(keysym) {
        Reply::text(format!("sent {keysym}"))
    } else {
        Reply::error(
            ErrorKind::Unavailable,
            format!("ydotool failed for '{keysym}'"),
        )
    }
}

fn repeat_get(app: &mut KeyboardApp, _args: &[String]) -> Reply {
    Reply::text(app.repeat_info())
}

fn layout_get(app: &mut KeyboardApp, _args: &[String]) -> Reply {
    Reply::text(app.get_layout())
}

fn layout_set(app: &mut KeyboardApp, args: &[String]) -> Reply {
    let Some(name) = args.first().filter(|value| !value.is_empty()) else {
        return Reply::error(ErrorKind::Usage, "usage layout set <standard|thumbs>");
    };
    match app.set_layout(name) {
        Ok(reply) => Reply::text(reply),
        Err(message) => Reply::error(ErrorKind::InvalidValue, message),
    }
}

fn layout_next(app: &mut KeyboardApp, _args: &[String]) -> Reply {
    Reply::text(app.next_layout())
}

fn show_mode_get(app: &mut KeyboardApp, _args: &[String]) -> Reply {
    Reply::text(app.show_mode())
}

fn show_mode_set(app: &mut KeyboardApp, args: &[String]) -> Reply {
    let Some(mode) = args.first().filter(|value| !value.is_empty()) else {
        return Reply::error(ErrorKind::Usage, "usage show-mode set <auto|show|hide>");
    };
    if !matches!(mode.as_str(), "auto" | "show" | "hide") {
        return Reply::error(ErrorKind::Usage, "usage show-mode set <auto|show|hide>");
    }
    match app.set_show_mode(mode) {
        Ok(reply) => Reply::text(reply),
        Err(message) => Reply::error(ErrorKind::InvalidValue, message),
    }
}

fn tablet_get(app: &mut KeyboardApp, _args: &[String]) -> Reply {
    Reply::text(app.tablet_info())
}

fn tablet_set(app: &mut KeyboardApp, args: &[String]) -> Reply {
    let Some(mode) = args.first().filter(|value| !value.is_empty()) else {
        return Reply::error(ErrorKind::Usage, "usage tablet set <on|off|auto>");
    };
    if !matches!(mode.as_str(), "on" | "off" | "auto") {
        return Reply::error(ErrorKind::Usage, "usage tablet set <on|off|auto>");
    }
    match app.set_tablet_override(mode) {
        Ok(()) => Reply::text("ok"),
        Err(message) => Reply::error(ErrorKind::InvalidValue, message),
    }
}

fn debug_css(app: &mut KeyboardApp, _args: &[String]) -> Reply {
    Reply::text(app.debug_css())
}

fn debug_tree(app: &mut KeyboardApp, _args: &[String]) -> Reply {
    Reply::text(app.debug_tree())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::KeyBackend;
    use crate::state::Layout;
    use std::cell::RefCell;
    use std::rc::Rc;
    use tinshell_app::AppEnv;
    use tinshell_paths::{MapEnv, Paths};

    type SentLog = Rc<RefCell<Vec<String>>>;

    struct RecordingBackend {
        log: SentLog,
        checked_ok: bool,
        daemon_started: Rc<RefCell<bool>>,
    }

    impl RecordingBackend {
        fn new(log: SentLog) -> Self {
            Self {
                log,
                checked_ok: true,
                daemon_started: Rc::new(RefCell::new(false)),
            }
        }
    }

    impl KeyBackend for RecordingBackend {
        fn ensure_daemon(&mut self) {
            *self.daemon_started.borrow_mut() = true;
        }

        fn send_key(&mut self, keysym: &str) {
            self.log.borrow_mut().push(format!("key:{keysym}"));
        }

        fn send_text(&mut self, text: &str) {
            self.log.borrow_mut().push(format!("text:{text}"));
        }

        fn send_key_checked(&mut self, keysym: &str) -> bool {
            self.log.borrow_mut().push(format!("checked:{keysym}"));
            self.checked_ok
        }
    }

    struct StubProbe;

    impl crate::app::WindowProbe for StubProbe {
        fn monitors(&mut self) -> Vec<crate::app::MonitorInfo> {
            Vec::new()
        }

        fn active_window(&mut self) -> Option<crate::app::ActiveWindowInfo> {
            None
        }
    }

    fn test_env(name: &str) -> (std::path::PathBuf, AppEnv) {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-keyboard-cmd-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let env = MapEnv::new()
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
        (
            dir.clone(),
            AppEnv {
                identity: tinshell_app::AppIdentity::development("keyboard", "keyboard"),
                paths,
            },
        )
    }

    fn app_with_config(
        name: &str,
        config_override: Option<&str>,
    ) -> (std::path::PathBuf, KeyboardApp, SentLog) {
        let (dir, env) = test_env(name);
        if let Some(contents) = config_override {
            std::fs::create_dir_all(&env.paths.config_dir).unwrap();
            std::fs::write(env.paths.config_file("keyboard"), contents).unwrap();
        }
        let log = Rc::new(RefCell::new(Vec::new()));
        let backend = RecordingBackend::new(Rc::clone(&log));
        let app =
            KeyboardApp::mount_with(env, &[], Box::new(backend), Box::new(StubProbe)).unwrap();
        (dir, app, log)
    }

    fn invoke(
        app: &mut KeyboardApp,
        registry: &CommandRegistry<KeyboardApp>,
        argv: &[&str],
    ) -> Reply {
        let argv: Vec<String> = argv.iter().map(|s| s.to_string()).collect();
        registry.invoke(app, &argv)
    }

    #[test]
    fn default_gate_is_disabled_and_serves_only_stub_reply() {
        let (dir, mut app, _log) = app_with_config("disabled", None);
        assert!(!app.enabled);
        assert!(!crate::config::enabled_default());
        let registry = app.register_commands();
        assert!(!registry.has_route("keyboard", &["layout", "get"]));
        assert_eq!(
            invoke(&mut app, &registry, &["keyboard", "status"]),
            Reply::text("keyboard: disabled (keyboard.enabled=false)")
        );
        assert_eq!(
            invoke(&mut app, &registry, &["keyboard", "ping"]),
            Reply::text("keyboard: disabled (keyboard.enabled=false)")
        );
        assert_eq!(
            invoke(
                &mut app,
                &registry,
                &["keyboard", "config", "get", "enabled"]
            ),
            Reply::text("keyboard: disabled (keyboard.enabled=false)")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn enabled_registry_wires_every_command_path() {
        let (dir, mut app, _log) = app_with_config("routes", Some(r#"{"enabled":true}"#));
        let registry = app.register_commands();
        for path in COMMAND_PATHS {
            assert!(registry.has_route("keyboard", path), "missing {path:?}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn visibility_layout_show_mode_and_status_replies() {
        let (dir, mut app, _log) =
            app_with_config("replies", Some(r#"{"enabled":true,"showMode":"hide"}"#));
        let registry = app.register_commands();
        assert_eq!(
            invoke(&mut app, &registry, &["keyboard", "ping"]),
            Reply::text("pong")
        );
        assert_eq!(
            invoke(&mut app, &registry, &["keyboard", "layout", "get"]),
            Reply::text("standard")
        );
        assert_eq!(
            invoke(
                &mut app,
                &registry,
                &["keyboard", "layout", "set", "thumbs"]
            ),
            Reply::text("layout=thumbs")
        );
        assert_eq!(app.state.layout(), Layout::Thumbs);
        assert_eq!(
            invoke(&mut app, &registry, &["keyboard", "layout", "next"]),
            Reply::text("layout=standard")
        );
        assert_eq!(
            invoke(&mut app, &registry, &["keyboard", "show-mode", "get"]),
            Reply::text("hide")
        );
        assert_eq!(
            invoke(
                &mut app,
                &registry,
                &["keyboard", "show-mode", "set", "show"]
            ),
            Reply::text("showMode=show")
        );
        assert_eq!(app.state.show_mode(), crate::state::ShowMode::Show);
        assert!(app.visible);
        assert_eq!(
            invoke(&mut app, &registry, &["keyboard", "status"]),
            Reply::text(
                "layout=standard showMode=show visible=true shift=false caps=false symbols=false"
            )
        );
        assert_eq!(
            invoke(&mut app, &registry, &["keyboard", "hide"]),
            Reply::text("ok")
        );
        assert!(!app.visible);
        assert_eq!(
            invoke(&mut app, &registry, &["keyboard", "show"]),
            Reply::text("ok")
        );
        assert!(app.visible);
        assert_eq!(
            invoke(&mut app, &registry, &["keyboard", "toggle"]),
            Reply::text("ok")
        );
        assert!(!app.visible);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn command_errors_use_usage_and_invalid_value_messages() {
        let (dir, mut app, _log) = app_with_config("errors", Some(r#"{"enabled":true}"#));
        let registry = app.register_commands();
        assert_eq!(
            invoke(&mut app, &registry, &["keyboard", "layout", "set"]),
            Reply::error(ErrorKind::Usage, "usage layout set <standard|thumbs>")
        );
        assert_eq!(
            invoke(
                &mut app,
                &registry,
                &["keyboard", "layout", "set", "colemak"]
            ),
            Reply::error(
                ErrorKind::InvalidValue,
                "unknown layout 'colemak' (standard|thumbs)"
            )
        );
        assert_eq!(
            invoke(&mut app, &registry, &["keyboard", "show-mode", "set"]),
            Reply::error(ErrorKind::Usage, "usage show-mode set <auto|show|hide>")
        );
        assert_eq!(
            invoke(
                &mut app,
                &registry,
                &["keyboard", "show-mode", "set", "bogus"]
            ),
            Reply::error(ErrorKind::Usage, "usage show-mode set <auto|show|hide>")
        );
        assert_eq!(
            invoke(&mut app, &registry, &["keyboard", "tablet", "set"]),
            Reply::error(ErrorKind::Usage, "usage tablet set <on|off|auto>")
        );
        assert_eq!(
            invoke(&mut app, &registry, &["keyboard", "tablet", "set", "maybe"]),
            Reply::error(ErrorKind::Usage, "usage tablet set <on|off|auto>")
        );
        assert_eq!(
            invoke(&mut app, &registry, &["keyboard", "key"]),
            Reply::error(ErrorKind::Usage, "usage key <keysym>")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn key_repeat_tablet_debug_and_config_commands_answer() {
        let (dir, mut app, log) = app_with_config("introspect", Some(r#"{"enabled":true}"#));
        let registry = app.register_commands();
        assert_eq!(
            invoke(&mut app, &registry, &["keyboard", "key", "a"]),
            Reply::text("sent a")
        );
        assert_eq!(log.borrow().as_slice(), ["checked:a"]);
        assert_eq!(
            invoke(&mut app, &registry, &["keyboard", "repeat", "get"]),
            Reply::text("phase=none keysym=none delayMs=400 rateHz=30")
        );
        assert_eq!(
            invoke(&mut app, &registry, &["keyboard", "tablet", "get"]),
            Reply::text("override=auto switch=false tilted=false tablet=no")
        );
        assert_eq!(
            invoke(&mut app, &registry, &["keyboard", "tablet", "set", "on"]),
            Reply::text("ok")
        );
        assert_eq!(
            invoke(&mut app, &registry, &["keyboard", "tablet", "get"]),
            Reply::text("override=on switch=false tilted=false tablet=yes")
        );
        let css = invoke(&mut app, &registry, &["keyboard", "debug", "css"]);
        assert!(
            css.stdout()
                .unwrap()
                .contains("window.keyboard-main .keycap")
        );
        let tree = invoke(&mut app, &registry, &["keyboard", "debug", "tree"]);
        assert!(tree.stdout().unwrap().contains("root children=5"));
        assert_eq!(
            invoke(
                &mut app,
                &registry,
                &["keyboard", "config", "get", "enabled"]
            ),
            Reply::json(serde_json::json!(true))
        );
        assert_eq!(
            invoke(
                &mut app,
                &registry,
                &["keyboard", "config", "get", "showMode"]
            ),
            Reply::error(ErrorKind::UnknownPath, "unknown path: showMode")
        );
        assert_eq!(
            invoke(
                &mut app,
                &registry,
                &["keyboard", "config", "set", "showMode", "auto"]
            ),
            Reply::error(ErrorKind::InvalidValue, "showMode: unknown config path")
        );
        assert_eq!(app.show_mode(), "hide");
        let all = invoke(&mut app, &registry, &["keyboard", "config", "all"]);
        assert!(all.stdout().unwrap().contains("\"enabled\":true"));
        assert!(!all.stdout().unwrap().contains("showMode"));
        assert_eq!(
            invoke(&mut app, &registry, &["keyboard", "config", "reload"]),
            Reply::text("reloaded")
        );
        assert_eq!(
            invoke(&mut app, &registry, &["keyboard", "rebuild"]),
            Reply::text("ok")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn failed_checked_key_reports_the_ydotool_error() {
        let (dir, env) = test_env("failedkey");
        std::fs::create_dir_all(&env.paths.config_dir).unwrap();
        std::fs::write(env.paths.config_file("keyboard"), r#"{"enabled":true}"#).unwrap();
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut backend = RecordingBackend::new(Rc::clone(&log));
        backend.checked_ok = false;
        let mut app =
            KeyboardApp::mount_with(env, &[], Box::new(backend), Box::new(StubProbe)).unwrap();
        let registry = app.register_commands();
        assert_eq!(
            invoke(&mut app, &registry, &["keyboard", "key", "a"]),
            Reply::error(ErrorKind::Unavailable, "ydotool failed for 'a'")
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
