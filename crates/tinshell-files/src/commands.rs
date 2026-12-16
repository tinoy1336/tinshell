//! Files command surface.

use tinshell_app::CommandRegistry;
use tinshell_app::commands::ping;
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
    for path in COMMAND_PATHS {
        match *path {
            ["ping"] => registry.register(path, ping),
            ["toggle-hidden"] => registry.register(path, toggle_hidden),
            ["config", "get"] | ["config", "set"] | ["config", "reload"] | ["config", "all"] => {}
            _ => registry.register_stub(path),
        }
    }
}

fn toggle_hidden(app: &mut FilesApp, args: &[String]) -> Reply {
    if !args.is_empty() {
        return Reply::error(ErrorKind::Usage, "usage: files toggle-hidden");
    }
    let next = !app.show_hidden();
    app.state.set_show_hidden(next);
    Reply::text(format!("hidden: {}", if next { "on" } else { "off" }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_app::{AppEnv, AppIdentity};
    use tinshell_ipc::Reply;
    use tinshell_paths::Paths;

    fn app() -> FilesApp {
        let dir = std::env::temp_dir().join(format!("tinshell-files-test-{}", std::process::id()));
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
        FilesApp::mount(
            AppEnv {
                identity: AppIdentity::development("files", "files"),
                paths,
            },
            &[],
        )
        .unwrap()
    }

    #[test]
    fn every_files_route_is_registered_and_basic_commands_work() {
        let mut app = app();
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
                error: ErrorKind::Unavailable,
                ..
            }
        ));
    }
}
