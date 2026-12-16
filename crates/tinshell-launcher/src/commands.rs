//! Launcher command routes.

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
        } else if *path == ["emoji"] {
            registry.register(path, emoji);
        } else if *path == ["emoji-insert"] {
            registry.register(path, emoji_insert);
        } else if *path == ["emoji-debug"] {
            registry.register(path, emoji_debug);
        } else if *path == ["apps", "reload"] {
            registry.register(path, apps_reload);
        } else if *path == ["debug", "activate"] {
            registry.register(path, debug_activate);
        } else if *path == ["debug", "entry"] {
            registry.register(path, debug_entry);
        } else if *path == ["debug", "preview"] {
            registry.register(path, debug_preview);
        } else if *path == ["debug", "query"] {
            registry.register(path, debug_query);
        } else if *path == ["debug", "scroll"] {
            registry.register(path, debug_scroll);
        }
    }
}

/// Error reply helper for command handlers.
pub fn usage(message: &str) -> Reply {
    Reply::error(ErrorKind::Usage, message)
}

fn toggle(app: &mut LauncherApp, _args: &[String]) -> Reply {
    app.toggle();
    Reply::text("ok")
}

fn show(app: &mut LauncherApp, _args: &[String]) -> Reply {
    app.show();
    Reply::text("ok")
}

fn hide(app: &mut LauncherApp, _args: &[String]) -> Reply {
    app.hide();
    Reply::text("ok")
}

fn emoji(app: &mut LauncherApp, _args: &[String]) -> Reply {
    app.emoji_mode();
    Reply::text("ok")
}

fn emoji_insert(app: &mut LauncherApp, args: &[String]) -> Reply {
    let glyph = args.join(" ").trim().to_string();
    if glyph.is_empty() {
        return Reply::text("usage: emoji-insert <glyph>");
    }
    app.emoji_insert(&glyph);
    Reply::text("ok")
}

fn emoji_debug(app: &mut LauncherApp, _args: &[String]) -> Reply {
    Reply::text(app.emoji_debug())
}

fn apps_reload(app: &mut LauncherApp, _args: &[String]) -> Reply {
    app.reload_apps();
    Reply::text("ok")
}

fn debug_activate(app: &mut LauncherApp, _args: &[String]) -> Reply {
    let activation = app.activate_selected();
    Reply::text(
        serde_json::json!({
            "selected": activation.selected,
            "count": activation.count,
            "ran": activation.ran,
        })
        .to_string(),
    )
}

fn debug_entry(app: &mut LauncherApp, _args: &[String]) -> Reply {
    Reply::text(app.debug_entry())
}

fn debug_preview(app: &mut LauncherApp, _args: &[String]) -> Reply {
    Reply::text(app.debug_preview())
}

fn debug_query(app: &mut LauncherApp, args: &[String]) -> Reply {
    let query = args.join(" ");
    let query = query.trim();
    if query.is_empty() {
        return Reply::text("usage: debug query <query>");
    }
    Reply::text(app.debug_query(query))
}

fn debug_scroll(app: &mut LauncherApp, args: &[String]) -> Reply {
    let target = if args.iter().any(|token| token == "grid") {
        "grid"
    } else {
        "list"
    };
    let unit = args.first().map(String::as_str).unwrap_or("surface");
    let dy = if unit == "status" {
        0.0
    } else {
        match args.get(1).and_then(|token| token.parse::<f64>().ok()) {
            Some(value) if value.is_finite() => value,
            _ => {
                return Reply::text(
                    "usage: debug scroll <wheel|surface|status> <delta> [list|grid]",
                );
            }
        }
    };
    Reply::text(app.debug_scroll(unit, dy, target))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{LauncherExecutor, insert_settings};
    use crate::config as launcher_config;
    use crate::insert::{InsertSettings, TargetInfo};
    use crate::sources::applications::AppIndex;
    use crate::state::LauncherState;
    use crate::text_tools::parse_services;
    use tinshell_app::{AppEnv, AppIdentity};
    use tinshell_paths::{MapEnv, Paths};
    use tinshell_ui::input::{Key, Modifiers};

    #[derive(Default)]
    struct StubExecutor {
        copies: Vec<String>,
        opens: Vec<String>,
        launches: Vec<(String, String, bool, bool)>,
        spawns: Vec<Vec<String>>,
        inserts: Vec<(String, Option<TargetInfo>)>,
        active: Option<TargetInfo>,
    }

    impl LauncherExecutor for StubExecutor {
        fn copy(&mut self, text: &str) -> Result<(), String> {
            self.copies.push(text.to_string());
            Ok(())
        }
        fn open(&mut self, target: &str) -> Result<(), String> {
            self.opens.push(target.to_string());
            Ok(())
        }
        fn launch(
            &mut self,
            command: &str,
            desktop_id: &str,
            float: bool,
            prime: bool,
        ) -> Result<(), String> {
            self.launches
                .push((command.to_string(), desktop_id.to_string(), float, prime));
            Ok(())
        }
        fn spawn(&mut self, argv: &[String]) -> Result<(), String> {
            self.spawns.push(argv.to_vec());
            Ok(())
        }
        fn create_open(&mut self, path: &str, _directory: bool) -> Result<(), String> {
            self.opens.push(path.to_string());
            Ok(())
        }
        fn active_window(&mut self) -> Option<TargetInfo> {
            self.active.clone()
        }
        fn insert(
            &mut self,
            glyphs: &str,
            _settings: &InsertSettings,
            target_before: Option<TargetInfo>,
        ) {
            self.inserts.push((glyphs.to_string(), target_before));
        }
    }

    fn app() -> LauncherApp {
        use std::sync::atomic::{AtomicU32, Ordering};
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "tinshell-launcher-commands-{}-{n}",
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
        let app_env = AppEnv {
            identity: AppIdentity::development("launcher", "launcher"),
            paths,
        };
        let config = launcher_config::open(&app_env.paths);
        let state = LauncherState::open(&app_env.paths);
        let stub = StubExecutor {
            active: Some(TargetInfo {
                address: "0xabc".into(),
                class: "kitty".into(),
            }),
            ..StubExecutor::default()
        };
        let mut app = LauncherApp::with_parts(
            app_env,
            config,
            state,
            AppIndex::from_dir(std::path::Path::new("/nonexistent")),
            parse_services("ssh 22/tcp\n"),
            Box::new(stub),
        );
        app.now_ms = Some(1_700_000_000_000);
        app.tree_root = Some(dir);
        app
    }

    fn invoke(
        app: &mut LauncherApp,
        registry: &CommandRegistry<LauncherApp>,
        args: &[&str],
    ) -> Reply {
        let mut argv: Vec<String> = vec!["launcher".into()];
        argv.extend(args.iter().map(|arg| arg.to_string()));
        registry.invoke(app, &argv)
    }

    #[test]
    fn registry_wires_all_commands_and_visibility_contracts() {
        let mut app = app();
        let registry = app.register_commands();
        for path in COMMAND_PATHS {
            assert!(registry.has_route("launcher", path), "missing {path:?}");
        }
        assert_eq!(invoke(&mut app, &registry, &["toggle"]), Reply::text("ok"));
        assert!(app.window.visible);
        assert_eq!(invoke(&mut app, &registry, &["toggle"]), Reply::text("ok"));
        assert!(!app.window.visible);
        assert_eq!(invoke(&mut app, &registry, &["show"]), Reply::text("ok"));
        assert!(app.window.visible);
        assert_eq!(invoke(&mut app, &registry, &["hide"]), Reply::text("ok"));
        assert!(!app.window.visible);
        assert_eq!(
            invoke(&mut app, &registry, &["config", "get", "listHeight"]),
            Reply::Json {
                value: serde_json::json!(5)
            }
        );
        assert_eq!(
            invoke(
                &mut app,
                &registry,
                &["config", "set", "insert.mode", "type"]
            ),
            Reply::text("ok")
        );
        assert_eq!(
            invoke(&mut app, &registry, &["config", "get", "insert.mode"]),
            Reply::Json {
                value: serde_json::json!("type")
            }
        );
        assert_eq!(
            invoke(&mut app, &registry, &["config", "reload"]),
            Reply::text("reloaded")
        );
        assert!(matches!(
            invoke(&mut app, &registry, &["config", "all"]),
            Reply::Json { .. }
        ));
        let _ = std::fs::remove_dir_all(app.env.paths.home.parent().unwrap());
    }

    #[test]
    fn emoji_keybind_contract_opens_closes_and_switches() {
        let mut app = app();
        let registry = app.register_commands();
        assert_eq!(invoke(&mut app, &registry, &["emoji"]), Reply::text("ok"));
        assert!(app.window.visible);
        assert!(app.window.combiner.is_emoji_mode());
        assert_eq!(invoke(&mut app, &registry, &["emoji"]), Reply::text("ok"));
        assert!(!app.window.visible);
        assert_eq!(invoke(&mut app, &registry, &["show"]), Reply::text("ok"));
        assert_eq!(invoke(&mut app, &registry, &["emoji"]), Reply::text("ok"));
        assert!(app.window.visible);
        assert!(app.window.combiner.is_emoji_mode());
    }

    #[test]
    fn emoji_insert_and_debug_commands_answer_expected_json() {
        let mut app = app();
        let registry = app.register_commands();
        assert_eq!(
            invoke(&mut app, &registry, &["emoji-insert"]),
            Reply::text("usage: emoji-insert <glyph>")
        );
        assert_eq!(
            invoke(&mut app, &registry, &["emoji-insert", "😀"]),
            Reply::text("ok")
        );
        let debug: serde_json::Value =
            serde_json::from_str(&match invoke(&mut app, &registry, &["emoji-debug"]) {
                Reply::Text { text } => text,
                other => panic!("unexpected {other:?}"),
            })
            .unwrap();
        assert_eq!(debug["mode"], "paste");
        assert_eq!(debug["typer"], "wtype");
        assert_eq!(debug["columns"], 8);
        assert_eq!(debug["visibleRows"], 4);
        assert_eq!(debug["gridHeight"], 184.0);
        assert_eq!(debug["recentsLimit"], 16);
        assert!(debug["table"].as_u64().unwrap() > 500);
        let _ = insert_settings(&app.config);
    }

    #[test]
    fn debug_query_entry_preview_and_scroll_contracts() {
        let mut app = app();
        let registry = app.register_commands();
        let debug: serde_json::Value = serde_json::from_str(&match invoke(
            &mut app,
            &registry,
            &["debug", "query", "1", "cup", "to", "ml"],
        ) {
            Reply::Text { text } => text,
            other => panic!("unexpected {other:?}"),
        })
        .unwrap();
        assert_eq!(debug["rows"][0]["title"], "1 cup = 250 mL");
        assert_eq!(debug["listHeight"], 5);
        assert_eq!(
            invoke(&mut app, &registry, &["debug", "query"]),
            Reply::text("usage: debug query <query>")
        );
        assert_eq!(
            invoke(&mut app, &registry, &["debug", "scroll", "wheel"]),
            Reply::text("usage: debug scroll <wheel|surface|status> <delta> [list|grid]")
        );
        let scroll: serde_json::Value = serde_json::from_str(&match invoke(
            &mut app,
            &registry,
            &["debug", "scroll", "surface", "-40"],
        ) {
            Reply::Text { text } => text,
            other => panic!("unexpected {other:?}"),
        })
        .unwrap();
        assert_eq!(scroll["consumed"], false);
        let entry: serde_json::Value =
            serde_json::from_str(&match invoke(&mut app, &registry, &["debug", "entry"]) {
                Reply::Text { text } => text,
                other => panic!("unexpected {other:?}"),
            })
            .unwrap();
        assert_eq!(entry["cursor"], 0);
        let preview: serde_json::Value =
            serde_json::from_str(&match invoke(&mut app, &registry, &["debug", "preview"]) {
                Reply::Text { text } => text,
                other => panic!("unexpected {other:?}"),
            })
            .unwrap();
        assert!(preview["recent"].is_array());
    }

    #[test]
    fn debug_activate_runs_selected_action_through_executor() {
        let mut app = app();
        let registry = app.register_commands();
        app.window.results = vec![
            crate::types::LauncherRow::new("app:demo", "Demo", crate::types::RowCategory::App)
                .action(crate::types::RowAction::Copy("hello".into())),
        ];
        app.window.visible = true;
        let result: serde_json::Value =
            serde_json::from_str(&match invoke(&mut app, &registry, &["debug", "activate"]) {
                Reply::Text { text } => text,
                other => panic!("unexpected {other:?}"),
            })
            .unwrap();
        assert_eq!(result["selected"], 0);
        assert_eq!(result["count"], 1);
        assert_eq!(result["ran"], true);
        assert_eq!(app.window.pending_clipboard, None);
    }

    #[test]
    fn debug_query_settles_python_bang_and_refuses_when_open() {
        let mut app = app();
        let registry = app.register_commands();
        app.show();
        let open: serde_json::Value =
            serde_json::from_str(
                &match invoke(&mut app, &registry, &["debug", "query", "1+1"]) {
                    Reply::Text { text } => text,
                    other => panic!("unexpected {other:?}"),
                },
            )
            .unwrap();
        assert_eq!(open["error"], "launcher is open");
        app.hide();
        let available = std::process::Command::new("python3")
            .arg("--version")
            .output()
            .is_ok();
        if available {
            let settled: serde_json::Value = serde_json::from_str(&match invoke(
                &mut app,
                &registry,
                &["debug", "query", "!py", "2+2"],
            ) {
                Reply::Text { text } => text,
                other => panic!("unexpected {other:?}"),
            })
            .unwrap();
            assert_eq!(settled["rows"][0]["title"], "4");
            assert_eq!(settled["rows"][0]["description"], "python: 2+2");
        }
    }

    #[test]
    fn emoji_pick_updates_recents_state_and_inserts() {
        let mut app = app();
        app.window.visible = true;
        let mut row = crate::types::LauncherRow::new(
            "emoji-section",
            "Emoji - 1 recent",
            crate::types::RowCategory::Emoji,
        )
        .action(crate::types::RowAction::Emoji);
        row.emoji_entries = vec![crate::types::EmojiEntry {
            glyph: "😀".into(),
            name: "grinning face".into(),
            keywords: vec![],
        }];
        app.window.results = vec![row];
        app.window.selected = 0;
        app.activate_selected();
        assert_eq!(app.state.recent_glyphs(4), vec!["😀"]);
        let _ = (Key::Enter, Modifiers::default());
    }
}
