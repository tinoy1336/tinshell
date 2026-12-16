//! Notifications command surface.

use tinshell_app::CommandRegistry;
use tinshell_ipc::{ErrorKind, Reply};

use crate::app::NotificationsApp;

/// Command paths under `notifications`.
pub const COMMAND_PATHS: &[&[&str]] = &[
    &["ping"],
    &["toggle-centre"],
    &["show-centre"],
    &["hide-centre"],
    &["dnd", "get"],
    &["dnd", "set"],
    &["dismiss"],
    &["forget"],
    &["close-all"],
    &["invoke"],
    &["history"],
    &["inhibitor", "add"],
    &["inhibitor", "remove"],
    &["inhibitor", "clear"],
    &["inhibitor", "get"],
    &["debug", "centre"],
    &["debug", "dump"],
    &["config", "get"],
    &["config", "set"],
    &["config", "reload"],
    &["config", "all"],
];

pub fn register(registry: &mut CommandRegistry<NotificationsApp>) {
    for path in COMMAND_PATHS {
        if *path == ["ping"] {
            registry.register(path, tinshell_app::commands::ping);
        } else if *path == ["dnd", "get"] {
            registry.register(path, dnd_get);
        } else if *path == ["dnd", "set"] {
            registry.register(path, dnd_set);
        } else if *path == ["history"] {
            registry.register(path, history);
        } else if *path == ["inhibitor", "get"] {
            registry.register(path, inhibitor_get);
        } else {
            registry.register_stub(path);
        }
    }
}

fn dnd_get(app: &mut NotificationsApp, _args: &[String]) -> Reply {
    Reply::text(if app.dnd() { "on" } else { "off" })
}

fn dnd_set(app: &mut NotificationsApp, args: &[String]) -> Reply {
    match args.first().map(String::as_str) {
        Some("on") => {
            app.set_dnd(true);
            Reply::text("ok (dnd on)")
        }
        Some("off") => {
            app.set_dnd(false);
            Reply::text("ok (dnd off)")
        }
        Some("toggle") => {
            let next = !app.dnd();
            app.set_dnd(next);
            Reply::text(if next { "ok (dnd on)" } else { "ok (dnd off)" })
        }
        _ => Reply::error(ErrorKind::Usage, "usage: dnd set on|off|toggle"),
    }
}

fn history(app: &mut NotificationsApp, _args: &[String]) -> Reply {
    let lines: Vec<String> = app
        .store
        .history()
        .into_iter()
        .map(|entry| {
            format!(
                "{} {} {} {}",
                entry.id,
                entry.urgency.hint_byte(),
                if entry.live { "live" } else { "gone" },
                entry.summary
            )
        })
        .collect();
    Reply::text(lines.join("\n"))
}

fn inhibitor_get(app: &mut NotificationsApp, _args: &[String]) -> Reply {
    Reply::text(app.store.inhibitors().join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_paths::{MapEnv, Paths};
    use tinshell_services::Urgency;

    fn app() -> NotificationsApp {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-notifications-test-{}",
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
        let config = crate::config::open(&paths);
        NotificationsApp {
            state: crate::state::NotificationsState::open(&paths),
            env: tinshell_app::AppEnv {
                identity: tinshell_app::AppIdentity::development("notifications", "notifications"),
                paths,
            },
            config,
            store: crate::notifd::NotificationStore::new(),
            centre_visible: false,
        }
    }

    #[test]
    fn defaults_include_approved_timeouts_and_registry_routes() {
        let mut app = app();
        let registry = app.register_commands();
        for path in COMMAND_PATHS {
            assert!(
                registry.has_route("notifications", path),
                "missing {path:?}"
            );
        }
        assert_eq!(
            registry.invoke(
                &mut app,
                &[
                    "notifications".into(),
                    "config".into(),
                    "get".into(),
                    "popup.timeout".into()
                ]
            ),
            Reply::Json {
                value: serde_json::json!(15)
            }
        );
        assert_eq!(
            registry.invoke(
                &mut app,
                &[
                    "notifications".into(),
                    "config".into(),
                    "get".into(),
                    "popup.timeoutLow".into()
                ]
            ),
            Reply::Json {
                value: serde_json::json!(8)
            }
        );
    }

    #[test]
    fn dnd_commands_and_history_round_trip() {
        let mut app = app();
        let registry = app.register_commands();
        let id = app.store.push("chat", "hello", "body", Urgency::Normal);
        app.store.dismiss(id);
        assert_eq!(
            registry.invoke(
                &mut app,
                &[
                    "notifications".into(),
                    "dnd".into(),
                    "set".into(),
                    "on".into()
                ]
            ),
            Reply::text("ok (dnd on)")
        );
        assert!(app.dnd());
        assert_eq!(
            registry.invoke(
                &mut app,
                &["notifications".into(), "dnd".into(), "get".into()]
            ),
            Reply::text("on")
        );
        assert_eq!(
            registry.invoke(&mut app, &["notifications".into(), "history".into()]),
            Reply::text(format!("{id} 1 gone hello"))
        );
    }
}
