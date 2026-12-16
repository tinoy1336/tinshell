//! Launcher command surface.

use tinshell_app::CommandRegistry;
use tinshell_ipc::{ErrorKind, Reply};

use crate::app::LauncherApp;

/// Command paths under `launcher`.
pub const COMMAND_PATHS: &[&[&str]] = &[
    &["toggle"],
    &["show"],
    &["hide"],
    &["emoji"],
    &["emoji-insert"],
    &["emoji-debug"],
    &["apps", "reload"],
    &["debug", "activate"],
    &["debug", "entry"],
    &["debug", "preview"],
    &["debug", "query"],
    &["debug", "scroll"],
    &["config", "get"],
    &["config", "set"],
    &["config", "reload"],
    &["config", "all"],
];

pub fn register(registry: &mut CommandRegistry<LauncherApp>) {
    for path in COMMAND_PATHS {
        if *path == ["toggle"] {
            registry.register(path, toggle);
        } else if *path == ["show"] {
            registry.register(path, show);
        } else if *path == ["hide"] {
            registry.register(path, hide);
        } else {
            registry.register_stub(path);
        }
    }
}

fn toggle(app: &mut LauncherApp, _args: &[String]) -> Reply {
    app.visible = !app.visible;
    Reply::text(if app.visible { "shown" } else { "hidden" })
}

fn show(app: &mut LauncherApp, _args: &[String]) -> Reply {
    app.visible = true;
    Reply::text("ok")
}

fn hide(app: &mut LauncherApp, _args: &[String]) -> Reply {
    app.visible = false;
    app.emoji_mode = false;
    Reply::text("ok")
}

/// Error reply helper used by command handlers that reject unsupported
/// arguments during scaffolding.
pub fn usage(message: &str) -> Reply {
    Reply::error(ErrorKind::Usage, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_paths::{MapEnv, Paths};

    fn app() -> LauncherApp {
        let dir =
            std::env::temp_dir().join(format!("tinshell-launcher-test-{}", std::process::id()));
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
        let config = crate::config::open(&paths);
        LauncherApp {
            state: crate::state::LauncherState::open(&paths),
            env: tinshell_app::AppEnv {
                identity: tinshell_app::AppIdentity::development("launcher", "launcher"),
                paths,
            },
            config,
            visible: false,
            emoji_mode: false,
        }
    }

    #[test]
    fn registry_wires_visibility_config_and_stub_routes() {
        let mut app = app();
        let registry = app.register_commands();
        for path in COMMAND_PATHS {
            assert!(registry.has_route("launcher", path), "missing {path:?}");
        }
        assert_eq!(
            registry.invoke(&mut app, &["launcher".into(), "toggle".into()]),
            Reply::text("shown")
        );
        assert!(app.visible);
        assert_eq!(
            registry.invoke(&mut app, &["launcher".into(), "hide".into()]),
            Reply::text("ok")
        );
        assert!(!app.visible);
        assert_eq!(
            registry.invoke(
                &mut app,
                &[
                    "launcher".into(),
                    "config".into(),
                    "get".into(),
                    "listHeight".into()
                ]
            ),
            Reply::Json {
                value: serde_json::json!(5)
            }
        );
    }

    #[test]
    fn emoji_recents_persist_through_state_store() {
        let path = std::env::temp_dir().join(format!(
            "tinshell-launcher-emoji-{}.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let mut state = crate::state::LauncherState::at_path(path.clone());
        assert!(state.recents().is_empty());
        assert!(state.set_recents(vec!["😀".into(), "🚀".into()]));
        assert_eq!(state.recents(), vec!["😀", "🚀"]);
        let _ = std::fs::remove_file(path);
    }
}
