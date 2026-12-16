//! Media command surface.

use tinshell_app::CommandRegistry;
use tinshell_app::commands::ping;

use crate::app::MediaApp;

/// Command paths under `media`.
pub const COMMAND_PATHS: &[&[&str]] = &[
    &["ping"],
    &["open"],
    &["new"],
    &["ring"],
    &["close"],
    &["toggle"],
    &["play"],
    &["pause"],
    &["seek"],
    &["volume"],
    &["mute"],
    &["next"],
    &["prev"],
    &["zoom"],
    &["playlist"],
    &["remove"],
    &["clear"],
    &["shuffle"],
    &["speed"],
    &["status"],
    &["preview"],
    &["debug", "viewer"],
    &["debug-unload"],
    &["config", "get"],
    &["config", "set"],
    &["config", "reload"],
    &["config", "all"],
];

pub fn register(registry: &mut CommandRegistry<MediaApp>) {
    for path in COMMAND_PATHS {
        match *path {
            ["ping"] => registry.register(path, ping),
            ["config", "get"] | ["config", "set"] | ["config", "reload"] | ["config", "all"] => {}
            _ => registry.register_stub(path),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_app::{AppEnv, AppIdentity};
    use tinshell_ipc::ErrorKind;
    use tinshell_ipc::Reply;
    use tinshell_paths::Paths;

    fn app() -> MediaApp {
        let dir = std::env::temp_dir().join(format!("tinshell-media-test-{}", std::process::id()));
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
        MediaApp::mount(
            AppEnv {
                identity: AppIdentity::development("media", "media"),
                paths,
            },
            &[],
        )
        .unwrap()
    }

    #[test]
    fn every_media_route_is_registered_and_basic_commands_work() {
        let mut app = app();
        let registry = app.register_commands();
        for path in COMMAND_PATHS {
            assert!(registry.has_route("media", path), "missing {path:?}");
        }
        assert_eq!(
            registry.invoke(&mut app, &["media".into(), "ping".into()]),
            Reply::text("pong")
        );
        assert_eq!(
            registry.invoke(
                &mut app,
                &[
                    "media".into(),
                    "config".into(),
                    "get".into(),
                    "window.width".into()
                ]
            ),
            Reply::json(serde_json::json!(670))
        );
        assert!(matches!(
            registry.invoke(&mut app, &["media".into(), "status".into()]),
            Reply::Error {
                error: ErrorKind::Unavailable,
                ..
            }
        ));
    }
}
