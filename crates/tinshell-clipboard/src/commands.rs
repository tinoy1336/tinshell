//! Clipboard command surface with strict argument validation.

use tinshell_app::CommandRegistry;
use tinshell_ipc::{ErrorKind, Reply};

use crate::app::ClipboardApp;

/// Command paths under `clipboard`.
pub const COMMAND_PATHS: &[&[&str]] = &[
    &["toggle"],
    &["show"],
    &["hide"],
    &["focus-search"],
    &["history"],
    &["entry"],
    &["clear"],
    &["delete"],
    &["pin"],
    &["unpin"],
    &["debug"],
    &["dump-heap"],
    &["config", "get"],
    &["config", "set"],
    &["config", "reload"],
];

pub fn register(registry: &mut CommandRegistry<ClipboardApp>) {
    for path in COMMAND_PATHS {
        match *path {
            ["toggle"] => registry.register(path, toggle),
            ["show"] => registry.register(path, show),
            ["hide"] => registry.register(path, hide),
            ["history"] => registry.register(path, history),
            _ => registry.register_stub(path),
        }
    }
}

fn reject_args(args: &[String], usage: &str) -> Option<Reply> {
    if args.is_empty() {
        None
    } else {
        Some(Reply::error(ErrorKind::Usage, format!("usage: {usage}")))
    }
}

fn toggle(app: &mut ClipboardApp, args: &[String]) -> Reply {
    if let Some(reply) = reject_args(args, "clipboard toggle") {
        return reply;
    }
    app.visible = !app.visible;
    Reply::text("ok")
}

fn show(app: &mut ClipboardApp, args: &[String]) -> Reply {
    if let Some(reply) = reject_args(args, "clipboard show") {
        return reply;
    }
    app.visible = true;
    Reply::text("ok")
}

fn hide(app: &mut ClipboardApp, args: &[String]) -> Reply {
    if let Some(reply) = reject_args(args, "clipboard hide") {
        return reply;
    }
    app.visible = false;
    Reply::text("ok")
}

fn history(_app: &mut ClipboardApp, args: &[String]) -> Reply {
    let usage = "clipboard history [<limit>]";
    if args.len() > 1 {
        return Reply::error(ErrorKind::Usage, format!("usage: {usage}"));
    }
    if let Some(raw) = args.first() {
        if !raw.chars().all(|ch| ch.is_ascii_digit()) {
            return Reply::error(ErrorKind::Usage, format!("usage: {usage}"));
        }
        let Ok(limit) = raw.parse::<u32>() else {
            return Reply::error(ErrorKind::Usage, format!("usage: {usage}"));
        };
        if limit == 0 {
            return Reply::error(ErrorKind::Usage, format!("usage: {usage}"));
        }
    }
    Reply::text("(empty)")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_paths::{MapEnv, Paths};

    fn app() -> ClipboardApp {
        let dir =
            std::env::temp_dir().join(format!("tinshell-clipboard-test-{}", std::process::id()));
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
        ClipboardApp::mount(
            tinshell_app::AppEnv {
                identity: tinshell_app::AppIdentity::development("clipboard", "clipboard"),
                paths,
            },
            &[],
        )
        .unwrap()
    }

    #[test]
    fn registry_routes_validate_arguments_strictly() {
        let mut app = app();
        let registry = app.register_commands();
        for path in COMMAND_PATHS {
            assert!(registry.has_route("clipboard", path), "missing {path:?}");
        }
        assert_eq!(
            registry.invoke(&mut app, &["clipboard".into(), "toggle".into()]),
            Reply::text("ok")
        );
        assert!(app.visible);
        for bad in ["0", "abc"] {
            let reply = registry.invoke(
                &mut app,
                &["clipboard".into(), "history".into(), bad.into()],
            );
            assert!(matches!(
                reply,
                Reply::Error {
                    error: ErrorKind::Usage,
                    ..
                }
            ));
        }
        assert_eq!(
            registry.invoke(&mut app, &["clipboard".into(), "history".into()]),
            Reply::text("(empty)")
        );
        assert_eq!(
            registry.invoke(
                &mut app,
                &[
                    "clipboard".into(),
                    "config".into(),
                    "get".into(),
                    "capture".into()
                ]
            ),
            Reply::Json {
                value: serde_json::json!(true)
            }
        );
    }
}
