//! Portal command surface.

use tinshell_app::CommandRegistry;
use tinshell_ipc::Reply;

use crate::app::PortalApp;

/// Command paths under `portal`.
pub const COMMAND_PATHS: &[&[&str]] = &[
    &["ping"],
    &["config", "get"],
    &["config", "set"],
    &["config", "reload"],
];

pub fn register(registry: &mut CommandRegistry<PortalApp>) {
    for path in COMMAND_PATHS {
        if *path == ["ping"] {
            registry.register(path, ping);
        } else {
            registry.register_stub(path);
        }
    }
}

fn ping(app: &mut PortalApp, _args: &[String]) -> Reply {
    Reply::text(format!("pong (impl name {})", app.impl_name()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_paths::{MapEnv, Paths};

    fn app() -> PortalApp {
        let dir = std::env::temp_dir().join(format!("tinshell-portal-test-{}", std::process::id()));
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
        PortalApp::mount(
            tinshell_app::AppEnv {
                identity: tinshell_app::AppIdentity::development("portal", "portal"),
                paths,
            },
            &[],
        )
        .unwrap()
    }

    #[test]
    fn ping_names_impl_bus_and_config_defaults_load() {
        let mut app = app();
        let registry = app.register_commands();
        for path in COMMAND_PATHS {
            assert!(registry.has_route("portal", path), "missing {path:?}");
        }
        assert_eq!(
            registry.invoke(&mut app, &["portal".into(), "ping".into()]),
            Reply::text("pong (impl name org.tinshell.v2dev.portal.portal)")
        );
        assert_eq!(
            registry.invoke(
                &mut app,
                &[
                    "portal".into(),
                    "config".into(),
                    "get".into(),
                    "window.defaultWidth".into()
                ]
            ),
            Reply::Json {
                value: serde_json::json!(630)
            }
        );
    }
}
