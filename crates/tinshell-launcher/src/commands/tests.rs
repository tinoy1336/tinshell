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

fn invoke(app: &mut LauncherApp, registry: &CommandRegistry<LauncherApp>, args: &[&str]) -> Reply {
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
    let debug: serde_json::Value = serde_json::from_str(&app.debug_query("1 cup to ml")).unwrap();
    assert_eq!(debug["rows"][0]["title"], "1 cup = 250 mL");
    assert_eq!(debug["listHeight"], 5);
    let empty: serde_json::Value = serde_json::from_str(&app.debug_query(" ")).unwrap();
    assert_eq!(empty["error"], "empty query");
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
    assert!(!app.window.visible);
}

#[test]
fn debug_query_settles_python_bang_and_refuses_when_open() {
    let mut app = app();
    app.show();
    let open: serde_json::Value = serde_json::from_str(&app.debug_query("1+1")).unwrap();
    assert_eq!(open["error"], "launcher is open");
    app.hide();
    let available = std::process::Command::new("python3")
        .arg("--version")
        .output()
        .is_ok();
    if available {
        let settled: serde_json::Value = serde_json::from_str(&app.debug_query("!py 2+2")).unwrap();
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
