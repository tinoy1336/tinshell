//! Keyboard command surface.

use tinshell_app::CommandRegistry;
use tinshell_app::commands::ping;
use tinshell_ipc::{ErrorKind, Reply};

use crate::app::KeyboardApp;
use crate::state::Layout;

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
            ["status"] => registry.register(path, status),
            ["layout", "get"] => registry.register(path, layout_get),
            ["layout", "set"] => registry.register(path, layout_set),
            ["layout", "next"] => registry.register(path, layout_next),
            ["show-mode", "get"] => registry.register(path, show_mode_get),
            ["show-mode", "set"] => registry.register(path, show_mode_set),
            _ => registry.register_stub(path),
        }
    }
}

fn status(app: &mut KeyboardApp, _args: &[String]) -> Reply {
    Reply::text(format!(
        "layout={} showMode={} visible={} shift={} caps={}",
        app.state.layout().as_str(),
        app.show_mode(),
        app.visible,
        app.shift,
        app.caps
    ))
}

fn layout_get(app: &mut KeyboardApp, _args: &[String]) -> Reply {
    Reply::text(app.state.layout().as_str())
}

fn layout_set(app: &mut KeyboardApp, args: &[String]) -> Reply {
    let Some(layout) = args.first().and_then(|raw| Layout::parse(raw)) else {
        return Reply::error(ErrorKind::Usage, "usage: layout set standard|thumbs");
    };
    if app.state.set_layout(layout) {
        Reply::text("ok")
    } else {
        Reply::error(ErrorKind::InvalidValue, "layout state write failed")
    }
}

fn layout_next(app: &mut KeyboardApp, _args: &[String]) -> Reply {
    let next = app.state.next_layout();
    Reply::text(next.as_str())
}

fn show_mode_get(app: &mut KeyboardApp, _args: &[String]) -> Reply {
    Reply::text(app.show_mode())
}

fn show_mode_set(app: &mut KeyboardApp, args: &[String]) -> Reply {
    let Some(mode) = args.first().map(String::as_str) else {
        return Reply::error(ErrorKind::Usage, "usage: show-mode set auto|show|hide");
    };
    if !matches!(mode, "auto" | "show" | "hide") {
        return Reply::error(ErrorKind::Usage, "usage: show-mode set auto|show|hide");
    }
    match app.config.set("showMode", serde_json::Value::from(mode)) {
        Ok(()) => Reply::text("ok"),
        Err(error) => Reply::error(ErrorKind::InvalidValue, error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_paths::{MapEnv, Paths};

    fn app(config_override: Option<&str>) -> KeyboardApp {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-keyboard-test-{}-{}",
            std::process::id(),
            config_override.is_some()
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
        if let Some(contents) = config_override {
            std::fs::create_dir_all(&paths.config_dir).unwrap();
            std::fs::write(paths.config_file("keyboard"), contents).unwrap();
        }
        KeyboardApp::mount(
            tinshell_app::AppEnv {
                identity: tinshell_app::AppIdentity::development("keyboard", "keyboard"),
                paths,
            },
            &[],
        )
        .unwrap()
    }

    #[test]
    fn default_gate_is_disabled_and_serves_only_stub_reply() {
        let mut app = app(None);
        assert!(!app.enabled);
        assert!(!crate::config::enabled_default());
        let registry = app.register_commands();
        assert!(!registry.has_route("keyboard", &["layout", "get"]));
        assert_eq!(
            registry.invoke(&mut app, &["keyboard".into(), "status".into()]),
            Reply::text("keyboard: disabled (keyboard.enabled=false)")
        );
        assert_eq!(
            registry.invoke(&mut app, &["keyboard".into(), "ping".into()]),
            Reply::text("keyboard: disabled (keyboard.enabled=false)")
        );
    }

    #[test]
    fn enabled_registry_wires_layout_show_mode_and_status() {
        let mut app = app(Some(r#"{"enabled": true}"#));
        assert!(app.enabled);
        let registry = app.register_commands();
        for path in COMMAND_PATHS {
            assert!(registry.has_route("keyboard", path), "missing {path:?}");
        }
        assert_eq!(
            registry.invoke(&mut app, &["keyboard".into(), "ping".into()]),
            Reply::text("pong")
        );
        assert_eq!(
            registry.invoke(
                &mut app,
                &[
                    "keyboard".into(),
                    "layout".into(),
                    "set".into(),
                    "thumbs".into()
                ]
            ),
            Reply::text("ok")
        );
        assert_eq!(app.state.layout(), Layout::Thumbs);
        assert_eq!(
            registry.invoke(
                &mut app,
                &["keyboard".into(), "layout".into(), "next".into()]
            ),
            Reply::text("standard")
        );
        assert_eq!(
            registry.invoke(
                &mut app,
                &[
                    "keyboard".into(),
                    "show-mode".into(),
                    "set".into(),
                    "show".into()
                ]
            ),
            Reply::text("ok")
        );
        assert_eq!(app.show_mode(), "show");
        assert_eq!(
            registry.invoke(&mut app, &["keyboard".into(), "status".into()]),
            Reply::text("layout=standard showMode=show visible=false shift=false caps=false")
        );
    }
}
