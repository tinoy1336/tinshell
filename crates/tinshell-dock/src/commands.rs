//! Dock command surface and applet backend namespace registration.

use tinshell_app::CommandRegistry;
use tinshell_app::commands::{ok_stub, ping};
use tinshell_ipc::Reply;

use crate::app::DockApp;

/// Command paths under `dock`.
pub const COMMAND_PATHS: &[&[&str]] = &[
    &["ping"],
    &["config", "get"],
    &["config", "set"],
    &["config", "reload"],
    &["config", "update"],
    &["debug", "geo"],
    &["debug", "gc"],
    &["debug", "windows"],
    &["debug", "toplevels"],
    &["debug", "state"],
    &["debug", "redraw"],
    &["debug", "menu"],
    &["debug", "wifi"],
    &["debug", "screengrab"],
    &["debug", "overflow"],
    &["debug", "region"],
    &["debug", "focus"],
    &["menu", "wifi"],
    &["menu", "bluetooth"],
    &["menu", "close"],
    &["menu", "screengrab-capture"],
    &["menu", "screengrab-settings"],
    &["screengrab", "capture"],
    &["tablet", "get"],
    &["tablet", "set"],
    &["quit"],
];

/// Register every `dock` route and the `applets` backend namespace.
pub fn register(registry: &mut CommandRegistry<DockApp>) {
    for path in COMMAND_PATHS {
        if *path == ["ping"] {
            registry.register(path, ping);
        } else if *path == ["quit"] {
            registry.register(path, ok_stub);
        } else {
            registry.register_stub(path);
        }
    }
    registry.register_namespace("applets");
    registry.register_in("applets", &[], handle_applets);
}

fn handle_applets(app: &mut DockApp, args: &[String]) -> Reply {
    tinshell_applets::commands::dispatch(&mut app.backend, args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tinshell_paths::{MapEnv, Paths};

    fn app() -> DockApp {
        let dir = std::env::temp_dir().join(format!("tinshell-dock-test-{}", std::process::id()));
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
        DockApp {
            env: tinshell_app::AppEnv {
                identity: tinshell_app::AppIdentity::development("dock", "dock"),
                paths: paths.clone(),
            },
            config,
            state: crate::state::DockState::open(&paths),
            backend: tinshell_applets::Backend::new(),
        }
    }

    #[test]
    fn registry_registers_every_dock_and_applets_route() {
        let mut app = app();
        let registry = app.register_commands();
        assert!(registry.has_route("dock", &["ping"]));
        for path in COMMAND_PATHS {
            assert!(registry.has_route("dock", path), "missing route {path:?}");
        }
        assert!(registry.has_route("applets", &[]));
        assert_eq!(
            registry.invoke(&mut app, &["dock".into(), "ping".into()]),
            Reply::text("pong")
        );
        let config = registry.invoke(
            &mut app,
            &[
                "dock".into(),
                "config".into(),
                "get".into(),
                "applets".into(),
            ],
        );
        match config {
            Reply::Json { value } => {
                assert_eq!(value.as_array().map(Vec::len), Some(12));
            }
            other => panic!("expected applets array, got {other:?}"),
        }
        let applets = registry.invoke(
            &mut app,
            &["applets".into(), "volume".into(), "volumeState".into()],
        );
        match applets {
            Reply::Json { value } => assert_eq!(
                value,
                json!({"ok": false, "error": {"kind": "call-failed", "message": "applets backend member not implemented: volume.volumeState"}})
            ),
            other => panic!("expected envelope, got {other:?}"),
        }
    }

    #[test]
    fn dock_state_defaults_and_persists_valid_values() {
        let path =
            std::env::temp_dir().join(format!("tinshell-dock-state-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut state = crate::state::DockState::at_path(path.clone());
        assert_eq!(state.position(), crate::state::DEFAULT_POSITION);
        assert_eq!(state.overflow_mode(), "auto");
        assert!(state.set_position("bottom-middle"));
        assert_eq!(state.position(), "bottom-middle");
        assert!(!state.set_position("nowhere"));
        assert!(!state.set_overflow_mode("sometimes"));
        assert!(state.set_overflow_mode("show"));
        let _ = std::fs::remove_file(path);
    }
}
