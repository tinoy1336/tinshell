//! Promptd command surface.

use tinshell_app::CommandRegistry;
use tinshell_ipc::{ErrorKind, Reply};

use crate::app::PromptdApp;

/// Command paths under `promptd`.
pub const COMMAND_PATHS: &[&[&str]] = &[
    &["ping"],
    &["askpass"],
    &["approve"],
    &["input"],
    &["confirm"],
    &["choice"],
    &["form"],
    &["close"],
    &["config", "get"],
    &["config", "set"],
    &["config", "reload"],
    &["config", "all"],
];

pub fn register(registry: &mut CommandRegistry<PromptdApp>) {
    for path in COMMAND_PATHS {
        if *path == ["ping"] {
            registry.register(path, tinshell_app::commands::ping);
        } else if *path == ["close"] {
            registry.register(path, close);
        } else {
            registry.register_stub(path);
        }
    }
}

fn close(app: &mut PromptdApp, _args: &[String]) -> Reply {
    if !app.open {
        return Reply::error(ErrorKind::Unavailable, "no prompt is open");
    }
    app.open = false;
    app.prompt = None;
    Reply::text("ok")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_paths::{MapEnv, Paths};

    fn app() -> PromptdApp {
        let dir =
            std::env::temp_dir().join(format!("tinshell-promptd-test-{}", std::process::id()));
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
        PromptdApp::mount(
            tinshell_app::AppEnv {
                identity: tinshell_app::AppIdentity::development("promptd", "promptd"),
                paths,
            },
            &[],
        )
        .unwrap()
    }

    #[test]
    fn registry_routes_and_closed_schema_reject_every_write() {
        let mut app = app();
        let registry = app.register_commands();
        for path in COMMAND_PATHS {
            assert!(registry.has_route("promptd", path), "missing {path:?}");
        }
        assert_eq!(
            registry.invoke(&mut app, &["promptd".into(), "ping".into()]),
            Reply::text("pong")
        );
        let reply = registry.invoke(
            &mut app,
            &[
                "promptd".into(),
                "config".into(),
                "set".into(),
                "anything".into(),
                "1".into(),
            ],
        );
        assert!(matches!(
            reply,
            Reply::Error {
                error: ErrorKind::InvalidValue,
                ..
            }
        ));
        assert_eq!(
            registry.invoke(
                &mut app,
                &[
                    "promptd".into(),
                    "config".into(),
                    "get".into(),
                    "anything".into()
                ]
            ),
            Reply::Error {
                error: ErrorKind::UnknownPath,
                message: "unknown path: anything".into()
            }
        );
    }
}
