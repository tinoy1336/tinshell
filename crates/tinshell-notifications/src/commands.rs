//! Notifications command routes.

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
    registry.register(&["ping"], tinshell_app::commands::ping);
    registry.register(&["toggle-centre"], toggle_centre);
    registry.register(&["show-centre"], show_centre);
    registry.register(&["hide-centre"], hide_centre);
    registry.register(&["dnd", "get"], dnd_get);
    registry.register(&["dnd", "set"], dnd_set);
    registry.register(&["dismiss"], dismiss);
    registry.register(&["forget"], forget);
    registry.register(&["close-all"], close_all);
    registry.register(&["invoke"], invoke);
    registry.register(&["history"], history);
    registry.register(&["inhibitor", "add"], inhibitor_add);
    registry.register(&["inhibitor", "remove"], inhibitor_remove);
    registry.register(&["inhibitor", "clear"], inhibitor_clear);
    registry.register(&["inhibitor", "get"], inhibitor_get);
    registry.register(&["debug", "centre"], debug_centre);
    registry.register(&["debug", "dump"], debug_dump);
}

fn toggle_centre(app: &mut NotificationsApp, _args: &[String]) -> Reply {
    app.toggle_centre();
    Reply::text("ok")
}

fn show_centre(app: &mut NotificationsApp, _args: &[String]) -> Reply {
    app.show_centre();
    Reply::text("ok")
}

fn hide_centre(app: &mut NotificationsApp, _args: &[String]) -> Reply {
    app.hide_centre();
    Reply::text("ok")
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
            app.set_dnd(!app.dnd());
            Reply::text(if app.dnd() {
                "ok (dnd on)"
            } else {
                "ok (dnd off)"
            })
        }
        _ => Reply::text("usage: dnd set on|off|toggle"),
    }
}

fn close_all(app: &mut NotificationsApp, _args: &[String]) -> Reply {
    app.close_all();
    Reply::text("ok")
}

fn parse_id(args: &[String]) -> Option<u32> {
    let raw = args.first()?;
    let value: f64 = raw.parse().ok()?;
    if !value.is_finite() || value.fract() != 0.0 || value < 0.0 || value > f64::from(u32::MAX) {
        return None;
    }
    Some(value as u32)
}

fn dismiss(app: &mut NotificationsApp, args: &[String]) -> Reply {
    let Some(id) = parse_id(args) else {
        return Reply::text("usage: dismiss <id>");
    };
    app.dismiss(id);
    Reply::text("ok")
}

fn forget(app: &mut NotificationsApp, args: &[String]) -> Reply {
    let Some(id) = parse_id(args) else {
        return Reply::text("usage: forget <id>");
    };
    app.forget(id);
    Reply::text("ok")
}

fn invoke(app: &mut NotificationsApp, args: &[String]) -> Reply {
    let Some(id) = parse_id(args) else {
        return Reply::text("usage: invoke <id> [action-id]");
    };
    if app.store.live_entry(id).is_none() {
        return Reply::error(ErrorKind::UnknownPath, "no such notification");
    }
    let action = args.get(1..).map(|rest| rest.join(" ")).unwrap_or_default();
    if action.is_empty() {
        app.invoke(id, None);
    } else {
        app.invoke(id, Some(&action));
    }
    Reply::text("ok")
}

fn history(app: &mut NotificationsApp, _args: &[String]) -> Reply {
    let lines: Vec<String> = app
        .store
        .history()
        .into_iter()
        .map(|entry| {
            format!(
                "[{}] {} {} — {}",
                entry.id,
                if entry.live { "live" } else { "gone" },
                entry.summary,
                entry.app_name
            )
        })
        .collect();
    Reply::text(lines.join("\n"))
}

fn inhibitor_add(app: &mut NotificationsApp, args: &[String]) -> Reply {
    let id = args.join(" ");
    if id.is_empty() {
        return Reply::text("usage: inhibitor add <app-id>");
    }
    if app.store.add_inhibitor(id) {
        app.sync_centre(tinshell_app::localtime::now_ms());
        Reply::text("ok")
    } else {
        Reply::error(ErrorKind::InvalidValue, "already present")
    }
}

fn inhibitor_remove(app: &mut NotificationsApp, args: &[String]) -> Reply {
    let id = args.join(" ");
    if id.is_empty() {
        return Reply::text("usage: inhibitor remove <app-id>");
    }
    if app.store.remove_inhibitor(&id) {
        app.sync_centre(tinshell_app::localtime::now_ms());
        Reply::text("ok")
    } else {
        Reply::error(ErrorKind::InvalidValue, "not present")
    }
}

fn inhibitor_clear(app: &mut NotificationsApp, _args: &[String]) -> Reply {
    app.store.clear_inhibitors();
    app.sync_centre(tinshell_app::localtime::now_ms());
    Reply::text("ok")
}

fn inhibitor_get(app: &mut NotificationsApp, _args: &[String]) -> Reply {
    Reply::text(app.store.inhibitors().join("\n"))
}

fn debug_centre(app: &mut NotificationsApp, _args: &[String]) -> Reply {
    Reply::text(app.centre_debug())
}

fn debug_dump(app: &mut NotificationsApp, args: &[String]) -> Reply {
    let Some(id) = parse_id(args) else {
        return Reply::text("usage: debug dump <id>");
    };
    match app.debug_dump(id) {
        Some(text) => Reply::text(text),
        None => Reply::error(ErrorKind::UnknownPath, "no such notification"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_paths::{MapEnv, Paths};
    use tinshell_services::{NotificationAction, Urgency};

    fn app(name: &str) -> (NotificationsApp, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-notifications-test-{}-{name}",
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
        let app_env = tinshell_app::AppEnv {
            identity: tinshell_app::AppIdentity::development("notifications", "notifications"),
            paths,
        };
        let app = NotificationsApp::mount_with(
            app_env,
            &[],
            Box::new(crate::persistence::MemoryPersistence::default()),
            1_000,
        )
        .unwrap();
        (app, dir)
    }

    fn invoke(
        app: &mut NotificationsApp,
        registry: &CommandRegistry<NotificationsApp>,
        args: &[&str],
    ) -> Reply {
        let mut argv = vec!["notifications".to_string()];
        argv.extend(args.iter().map(|arg| (*arg).to_string()));
        registry.invoke(app, &argv)
    }

    #[test]
    fn defaults_include_timeouts_and_registry_routes() {
        let (mut app, dir) = app("routes");
        let registry = app.register_commands();
        for path in COMMAND_PATHS {
            assert!(
                registry.has_route("notifications", path),
                "missing {path:?}"
            );
        }
        assert_eq!(
            invoke(&mut app, &registry, &["config", "get", "popup.timeout"]),
            Reply::Json {
                value: serde_json::json!(15)
            }
        );
        assert_eq!(
            invoke(&mut app, &registry, &["config", "get", "popup.timeoutLow"]),
            Reply::Json {
                value: serde_json::json!(8)
            }
        );
        assert_eq!(
            invoke(&mut app, &registry, &["config", "get", "centre.width"]),
            Reply::Json {
                value: serde_json::json!(500)
            }
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dnd_commands_round_trip_and_persist() {
        let (mut app, dir) = app("dnd");
        let registry = app.register_commands();
        assert_eq!(
            invoke(&mut app, &registry, &["dnd", "get"]),
            Reply::text("off")
        );
        assert_eq!(
            invoke(&mut app, &registry, &["dnd", "set", "on"]),
            Reply::text("ok (dnd on)")
        );
        assert!(app.dnd());
        assert_eq!(
            invoke(&mut app, &registry, &["dnd", "get"]),
            Reply::text("on")
        );
        assert_eq!(
            invoke(&mut app, &registry, &["dnd", "set", "toggle"]),
            Reply::text("ok (dnd off)")
        );
        assert_eq!(
            invoke(&mut app, &registry, &["dnd", "set", "maybe"]),
            Reply::text("usage: dnd set on|off|toggle")
        );
        let state = std::fs::read_to_string(app.state.store.path()).unwrap();
        assert!(state.contains("\"dndEnabled\": false"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn config_set_rejects_legacy_dnd_key_and_unknown_paths() {
        let (mut app, dir) = app("config");
        let registry = app.register_commands();
        let reply = invoke(
            &mut app,
            &registry,
            &["config", "set", "dnd.enabled", "true"],
        );
        assert!(matches!(reply, Reply::Error { .. }));
        assert_eq!(
            invoke(
                &mut app,
                &registry,
                &["config", "set", "popup.timeout", "20"]
            ),
            Reply::text("ok")
        );
        assert_eq!(
            invoke(&mut app, &registry, &["config", "get", "popup.timeout"]),
            Reply::Json {
                value: serde_json::json!(20)
            }
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn centre_visibility_commands_set_and_clear_state() {
        let (mut app, dir) = app("centre");
        let registry = app.register_commands();
        assert_eq!(
            invoke(&mut app, &registry, &["show-centre"]),
            Reply::text("ok")
        );
        assert!(app.centre_visible);
        assert_eq!(
            invoke(&mut app, &registry, &["toggle-centre"]),
            Reply::text("ok")
        );
        assert!(!app.centre_visible);
        assert_eq!(
            invoke(&mut app, &registry, &["toggle-centre"]),
            Reply::text("ok")
        );
        assert_eq!(
            invoke(&mut app, &registry, &["hide-centre"]),
            Reply::text("ok")
        );
        assert!(!app.centre_visible);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dismiss_forget_invoke_and_history_commands_match_replies() {
        let (mut app, dir) = app("history");
        let registry = app.register_commands();
        let mut input = crate::notifd::NotificationInput::new("chat", "hello", "body");
        input.actions.push(NotificationAction {
            id: "open".into(),
            label: "Open".into(),
        });
        let accepted = app.accept_notification(input, 1_000);
        assert_eq!(
            invoke(&mut app, &registry, &["history"]),
            Reply::text(format!("[{}] live hello — chat", accepted.id))
        );
        assert_eq!(
            invoke(&mut app, &registry, &["dismiss", "nope"]),
            Reply::text("usage: dismiss <id>")
        );
        assert_eq!(
            invoke(&mut app, &registry, &["dismiss", "1"]),
            Reply::text("ok")
        );
        assert_eq!(
            invoke(&mut app, &registry, &["history"]),
            Reply::text("[1] gone hello — chat")
        );
        assert_eq!(
            invoke(&mut app, &registry, &["forget", "1"]),
            Reply::text("ok")
        );
        assert_eq!(invoke(&mut app, &registry, &["history"]), Reply::text(""));
        let accepted = app.accept_notification(
            crate::notifd::NotificationInput::new("chat", "two", "body"),
            2_000,
        );
        let reply = invoke(
            &mut app,
            &registry,
            &["invoke", &accepted.id.to_string(), "missing"],
        );
        assert_eq!(reply, Reply::text("ok"));
        let missing = invoke(&mut app, &registry, &["invoke", "99"]);
        assert!(matches!(
            missing,
            Reply::Error {
                error: ErrorKind::UnknownPath,
                ..
            }
        ));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn inhibitor_commands_report_ok_errors_and_lines() {
        let (mut app, dir) = app("inhibitors");
        let registry = app.register_commands();
        assert_eq!(
            invoke(&mut app, &registry, &["inhibitor", "add", "chat"]),
            Reply::text("ok")
        );
        assert!(matches!(
            invoke(&mut app, &registry, &["inhibitor", "add", "chat"]),
            Reply::Error { .. }
        ));
        assert_eq!(
            invoke(&mut app, &registry, &["inhibitor", "get"]),
            Reply::text("chat")
        );
        assert_eq!(
            invoke(&mut app, &registry, &["inhibitor", "remove", "chat"]),
            Reply::text("ok")
        );
        assert!(matches!(
            invoke(&mut app, &registry, &["inhibitor", "remove", "chat"]),
            Reply::Error { .. }
        ));
        assert_eq!(
            invoke(&mut app, &registry, &["inhibitor", "clear"]),
            Reply::text("ok")
        );
        assert_eq!(
            invoke(&mut app, &registry, &["inhibitor", "add"]),
            Reply::text("usage: inhibitor add <app-id>")
        );
        assert_eq!(
            invoke(&mut app, &registry, &["inhibitor", "remove"]),
            Reply::text("usage: inhibitor remove <app-id>")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn close_all_clears_live_entries_and_history() {
        let (mut app, dir) = app("closeall");
        let registry = app.register_commands();
        app.accept_notification(
            crate::notifd::NotificationInput::new("chat", "one", "body"),
            1_000,
        );
        app.accept_notification(
            crate::notifd::NotificationInput::new("chat", "two", "body"),
            2_000,
        );
        assert_eq!(
            invoke(&mut app, &registry, &["close-all"]),
            Reply::text("ok")
        );
        assert!(app.store.history().is_empty());
        assert!(app.store.popup_ids().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn debug_centre_and_dump_commands_answer_and_validate_ids() {
        let (mut app, dir) = app("debug");
        let registry = app.register_commands();
        let mut input = crate::notifd::NotificationInput::new("chat", "hello", "body");
        input.hints.insert(
            "urgency".into(),
            crate::notifd::HintValue::Byte(Urgency::Critical.hint_byte()),
        );
        input.hints.insert(
            "image_data".into(),
            crate::notifd::HintValue::Bytes(vec![1, 2, 3]),
        );
        app.accept_notification(input, 1_000);
        let centre = invoke(&mut app, &registry, &["debug", "centre"]);
        match centre {
            Reply::Text { text } => assert!(text.contains("centre visible=false")),
            other => panic!("unexpected {other:?}"),
        }
        let dump = invoke(&mut app, &registry, &["debug", "dump", "1"]);
        match dump {
            Reply::Text { text } => {
                let value: serde_json::Value = serde_json::from_str(&text).unwrap();
                assert_eq!(value["id"], 1);
                assert_eq!(value["app_name"], "chat");
                assert_eq!(value["hints"]["image_data"], "<3 bytes>");
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(
            invoke(&mut app, &registry, &["debug", "dump", "x"]),
            Reply::text("usage: debug dump <id>")
        );
        assert!(matches!(
            invoke(&mut app, &registry, &["debug", "dump", "99"]),
            Reply::Error { .. }
        ));
        let _ = std::fs::remove_dir_all(dir);
    }
}
