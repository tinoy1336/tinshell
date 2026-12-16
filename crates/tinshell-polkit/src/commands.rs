//! Polkit command surface.

use tinshell_app::CommandRegistry;
use tinshell_ipc::Reply;

use crate::app::PolkitApp;

/// Command paths under `polkit`.
pub const COMMAND_PATHS: &[&[&str]] = &[
    &["status"],
    &["register"],
    &["unregister"],
    &["debug", "ping"],
];

pub fn register(registry: &mut CommandRegistry<PolkitApp>) {
    for path in COMMAND_PATHS {
        match *path {
            ["status"] => registry.register(path, status),
            ["debug", "ping"] => registry.register(path, tinshell_app::commands::ping),
            _ => registry.register_stub(path),
        }
    }
}

fn status(app: &mut PolkitApp, _args: &[String]) -> Reply {
    match app.agent.subject_text() {
        Some(subject) => Reply::text(format!("registered=true subject={subject}")),
        None => Reply::text("registered=false subject=none"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_paths::{MapEnv, Paths};

    fn app() -> PolkitApp {
        let dir = std::env::temp_dir().join(format!("tinshell-polkit-test-{}", std::process::id()));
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
        PolkitApp::mount(
            tinshell_app::AppEnv {
                identity: tinshell_app::AppIdentity::development("polkit", "polkit"),
                paths,
            },
            &[],
        )
        .unwrap()
    }

    #[test]
    fn registry_routes_and_agent_subject_contract() {
        let mut app = app();
        let registry = app.register_commands();
        for path in COMMAND_PATHS {
            assert!(registry.has_route("polkit", path), "missing {path:?}");
        }
        assert_eq!(
            registry.invoke(&mut app, &["polkit".into(), "debug".into(), "ping".into()]),
            Reply::text("pong")
        );
        assert_eq!(
            registry.invoke(&mut app, &["polkit".into(), "status".into()]),
            Reply::text("registered=false subject=none")
        );
        app.agent.register("3", "en_CA.UTF-8");
        assert_eq!(
            registry.invoke(&mut app, &["polkit".into(), "status".into()]),
            Reply::text("registered=true subject=unix-session:3")
        );
        assert_eq!(app.names.polkit_agent_bus, "io.Astal.v2dev.polkit.polkit");
    }
}
