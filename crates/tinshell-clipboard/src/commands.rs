//! Clipboard command surface with strict argument validation.

use std::fs;

use serde_json::{Map, Value, json};
use tinshell_app::CommandRegistry;
use tinshell_ipc::{ErrorKind, Reply};

use crate::app::ClipboardApp;
use crate::capture::CaptureClock;
use crate::store::{ClipboardEntry, ClipboardEntryMeta, ImageExt};
use crate::time::{format_iso, now_ms};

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
            ["focus-search"] => registry.register(path, focus_search),
            ["history"] => registry.register(path, history),
            ["entry"] => registry.register(path, entry),
            ["clear"] => registry.register(path, clear),
            ["delete"] => registry.register(path, delete),
            ["pin"] => registry.register(path, pin),
            ["unpin"] => registry.register(path, unpin),
            ["debug"] => registry.register(path, debug),
            ["dump-heap"] => registry.register(path, dump_heap),
            ["config", "get"] | ["config", "set"] | ["config", "reload"] => {}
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
    let store = app.store.clone();
    app.picker.toggle(&store);
    app.refresh_gifs(crate::time::now_ms());
    Reply::text("ok")
}

fn show(app: &mut ClipboardApp, args: &[String]) -> Reply {
    if let Some(reply) = reject_args(args, "clipboard show") {
        return reply;
    }
    let store = app.store.clone();
    app.picker.show(&store);
    app.refresh_gifs(crate::time::now_ms());
    Reply::text("ok")
}

fn hide(app: &mut ClipboardApp, args: &[String]) -> Reply {
    if let Some(reply) = reject_args(args, "clipboard hide") {
        return reply;
    }
    app.picker.hide();
    app.refresh_gifs(crate::time::now_ms());
    Reply::text("ok")
}

fn focus_search(app: &mut ClipboardApp, args: &[String]) -> Reply {
    if let Some(reply) = reject_args(args, "clipboard focus-search") {
        return reply;
    }
    app.picker.focus_search();
    Reply::text("ok")
}

fn meta_line(
    app: &ClipboardApp,
    entry: &ClipboardEntry,
    pinned: &std::collections::BTreeSet<String>,
) -> String {
    ClipboardEntryMeta {
        timestamp: format_iso(entry.ts),
        id: entry.id.clone(),
        mime: entry.mime.as_str().to_string(),
        payload_bytes: app.store.payload_size(entry),
        pinned: pinned.contains(&entry.id),
    }
    .metadata_line()
}

fn history(app: &mut ClipboardApp, args: &[String]) -> Reply {
    let usage = "clipboard history [<limit>]";
    if args.len() > 1 {
        return Reply::error(ErrorKind::Usage, format!("usage: {usage}"));
    }
    let limit = if let Some(raw) = args.first() {
        if raw.is_empty() || !raw.chars().all(|ch| ch.is_ascii_digit()) {
            return Reply::error(ErrorKind::Usage, format!("usage: {usage}"));
        }
        let Ok(limit) = raw.parse::<u64>() else {
            return Reply::error(ErrorKind::Usage, format!("usage: {usage}"));
        };
        if limit == 0 {
            return Reply::error(ErrorKind::Usage, format!("usage: {usage}"));
        }
        limit as usize
    } else {
        20
    };
    let pinned = app.store.pinned();
    let entries = app.store.preview_rows();
    let lines: Vec<String> = entries
        .iter()
        .take(limit)
        .map(|entry| meta_line(app, entry, &pinned))
        .collect();
    if lines.is_empty() {
        Reply::text("(empty)")
    } else {
        Reply::text(lines.join("\n"))
    }
}

fn entry(app: &mut ClipboardApp, args: &[String]) -> Reply {
    let usage = "usage: clipboard entry <id> [--reveal]";
    let Some(id) = args.first() else {
        return Reply::error(ErrorKind::Usage, usage);
    };
    let flag = args.get(1).map(String::as_str);
    if args.len() > 2 || (flag.is_some() && flag != Some("--reveal")) {
        return Reply::error(ErrorKind::Usage, usage);
    }
    let pinned = app.store.pinned();
    let Some(found) = app
        .store
        .preview_rows()
        .into_iter()
        .find(|row| &row.id == id)
    else {
        return Reply::error(ErrorKind::UnknownPath, format!("no such entry: {id}"));
    };
    if flag == Some("--reveal") {
        return match found.mime {
            crate::store::EntryMime::Text | crate::store::EntryMime::Files => {
                Reply::text(found.text.unwrap_or_default())
            }
            crate::store::EntryMime::Image => {
                let ext = found.image_ext.unwrap_or(ImageExt::Png);
                Reply::text(app.store.image_path_for(&found.id, ext).to_string_lossy())
            }
        };
    }
    Reply::text(meta_line(app, &found, &pinned))
}

fn clear(app: &mut ClipboardApp, args: &[String]) -> Reply {
    if let Some(reply) = reject_args(args, "clipboard clear") {
        return reply;
    }
    app.store.clear();
    app.refresh_picker(None);
    Reply::text("ok")
}

fn delete(app: &mut ClipboardApp, args: &[String]) -> Reply {
    if args.len() != 1 {
        return Reply::error(ErrorKind::Usage, "usage: clipboard delete <id>");
    }
    let ok = app.store.remove(&args[0]);
    if ok {
        app.refresh_picker(None);
        Reply::text("ok")
    } else {
        Reply::error(ErrorKind::UnknownPath, "no such entry")
    }
}

fn pin(app: &mut ClipboardApp, args: &[String]) -> Reply {
    if args.len() != 1 {
        return Reply::error(ErrorKind::Usage, "usage: clipboard pin <id>");
    }
    if !app.store.pinned().contains(&args[0]) {
        app.store.toggle_pin(&args[0]);
    }
    app.refresh_picker(None);
    Reply::text("ok")
}

fn unpin(app: &mut ClipboardApp, args: &[String]) -> Reply {
    if args.len() != 1 {
        return Reply::error(ErrorKind::Usage, "usage: clipboard unpin <id>");
    }
    if app.store.pinned().contains(&args[0]) {
        app.store.toggle_pin(&args[0]);
    }
    app.refresh_picker(None);
    Reply::text("ok")
}

fn debug(app: &mut ClipboardApp, args: &[String]) -> Reply {
    if let Some(reply) = reject_args(args, "clipboard debug") {
        return reply;
    }
    let clock = CaptureClock::now();
    let mut state = app.capture_state_json(clock);
    if let Value::Object(map) = &mut state {
        map.insert("entries".to_string(), json!(app.store.entry_count()));
        map.insert("pinned".to_string(), json!(app.store.pinned().len()));
        map.insert("gif".to_string(), app.gif_debug());
        map.insert("selection".to_string(), app.picker.selection_debug());
    }
    Reply::json(state)
}

fn dump_heap(app: &mut ClipboardApp, args: &[String]) -> Reply {
    let usage = "usage: clipboard dump-heap <path>";
    if args.len() != 1 || !args[0].starts_with('/') {
        return Reply::error(ErrorKind::Usage, usage);
    }
    let path = &args[0];
    let clock = CaptureClock::now();
    let mut snapshot = Map::new();
    snapshot.insert("at".to_string(), json!(format_iso(now_ms())));
    snapshot.insert("entries".to_string(), json!(app.store.entry_count()));
    snapshot.insert("pinned".to_string(), json!(app.store.pinned().len()));
    snapshot.insert("capture".to_string(), app.capture_state_json(clock));
    let document = Value::Object(snapshot);
    let text = match serde_json::to_string_pretty(&document) {
        Ok(text) => format!("{text}\n"),
        Err(error) => {
            return Reply::error(ErrorKind::Internal, format!("heap dump failed: {error}"));
        }
    };
    if let Err(error) = fs::write(path, text) {
        return Reply::error(ErrorKind::Internal, format!("heap dump failed: {error}"));
    }
    Reply::text(format!("ok {path}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{ClipboardEntry, ClipboardStore, ImageExt, content_hash};
    use tinshell_paths::{Deployment, MapEnv, Paths};
    use tinshell_ui::input::Key;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-clipboard-cmd-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn app_at(dir: &std::path::Path) -> ClipboardApp {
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

    fn reply(
        app: &mut ClipboardApp,
        registry: &CommandRegistry<ClipboardApp>,
        argv: &[&str],
    ) -> String {
        let args: Vec<String> = argv.iter().map(|part| (*part).to_string()).collect();
        match registry.invoke(app, &args) {
            Reply::Text { text } => text,
            Reply::Json { value } => value.to_string(),
            Reply::Error { message, .. } => format!("error: {message}"),
        }
    }

    #[test]
    fn registry_routes_validate_arguments_strictly() {
        let dir = scratch("routes");
        let mut app = app_at(&dir);
        let registry = app.register_commands();
        for path in COMMAND_PATHS {
            assert!(registry.has_route("clipboard", path), "missing {path:?}");
        }
        assert_eq!(reply(&mut app, &registry, &["clipboard", "toggle"]), "ok");
        assert!(app.picker.visible);
        for bad in ["0", "abc", "5 6", "--reveal", ""] {
            let args: Vec<&str> = if bad.contains(' ') {
                vec!["clipboard", "history", "5", "6"]
            } else {
                vec!["clipboard", "history", bad]
            };
            let out = reply(&mut app, &registry, &args);
            assert_eq!(out, "error: usage: clipboard history [<limit>]");
        }
        assert_eq!(
            reply(&mut app, &registry, &["clipboard", "history"]),
            "(empty)"
        );
        assert_eq!(
            reply(&mut app, &registry, &["clipboard", "toggle", "now"]),
            "error: usage: clipboard toggle"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn metadata_listing_hides_payloads_and_reveal_is_single_entry_only() {
        let dir = scratch("reveal");
        let mut app = app_at(&dir);
        let registry = app.register_commands();
        let text_a = "FIXTURE-ONLY-payload-alpha-7c1d92";
        let text_b = "FIXTURE-ONLY-payload-bravo-4e80af";
        assert!(
            app.store
                .append(ClipboardEntry::text("idA", 1_700_000_000_000, text_a), 50)
                .ok
        );
        assert!(
            app.store
                .append(ClipboardEntry::text("idB", 1_700_000_001_000, text_b), 50)
                .ok
        );
        assert!(app.store.save_image("idImg", b"1234567890", ImageExt::Png));
        assert!(
            app.store
                .append(
                    ClipboardEntry::image(
                        "idImg",
                        1_700_000_002_000,
                        ImageExt::Png,
                        Some(content_hash(b"1234567890"))
                    ),
                    50
                )
                .ok
        );
        app.refresh_picker(None);

        let history = reply(&mut app, &registry, &["clipboard", "history", "50"]);
        assert!(!history.contains(text_a));
        assert!(!history.contains(text_b));
        let lines: Vec<&str> = history.lines().collect();
        assert_eq!(lines.len(), 3);
        let line_a = lines.iter().find(|line| line.contains("idA")).unwrap();
        let cols: Vec<&str> = line_a.split(' ').collect();
        assert_eq!(cols[1], "idA");
        assert_eq!(cols[2], "text");
        assert_eq!(cols[3], text_a.len().to_string());
        assert_eq!(cols[4], "false");
        assert_eq!(cols[0], "2023-11-14T22:13:20.000Z");
        let line_img = lines.iter().find(|line| line.contains("idImg")).unwrap();
        assert_eq!(line_img.split(' ').nth(3), Some("10"));

        // Pinning shows in metadata and writes pinned.json.
        assert_eq!(
            reply(&mut app, &registry, &["clipboard", "pin", "idA"]),
            "ok"
        );
        let pinned_history = reply(&mut app, &registry, &["clipboard", "history", "50"]);
        assert!(
            pinned_history
                .lines()
                .find(|line| line.contains("idA"))
                .unwrap()
                .ends_with("true")
        );
        assert!(app.store.pinned().contains("idA"));

        let entry_a = reply(&mut app, &registry, &["clipboard", "entry", "idA"]);
        assert!(!entry_a.contains(text_a));
        assert!(entry_a.contains("idA"));
        assert_eq!(
            reply(
                &mut app,
                &registry,
                &["clipboard", "entry", "idA", "--reveal"]
            ),
            text_a
        );
        let revealed_b = reply(
            &mut app,
            &registry,
            &["clipboard", "entry", "idB", "--reveal"],
        );
        assert_eq!(revealed_b, text_b);
        assert!(!revealed_b.contains(text_a));
        let image_reveal = reply(
            &mut app,
            &registry,
            &["clipboard", "entry", "idImg", "--reveal"],
        );
        assert_eq!(
            image_reveal,
            app.store
                .image_path_for("idImg", ImageExt::Png)
                .to_string_lossy()
        );
        assert!(!image_reveal.contains("1234567890"));

        assert_eq!(
            reply(
                &mut app,
                &registry,
                &["clipboard", "entry", "idA", "--nope"]
            ),
            "error: usage: clipboard entry <id> [--reveal]"
        );
        assert_eq!(
            reply(
                &mut app,
                &registry,
                &["clipboard", "entry", "idA", "--reveal", "extra"]
            ),
            "error: usage: clipboard entry <id> [--reveal]"
        );
        assert_eq!(
            reply(&mut app, &registry, &["clipboard", "entry"]),
            "error: usage: clipboard entry <id> [--reveal]"
        );
        assert_eq!(
            reply(&mut app, &registry, &["clipboard", "entry", "missing"]),
            "error: no such entry: missing"
        );
        assert_eq!(
            reply(
                &mut app,
                &registry,
                &["clipboard", "entry", "missing", "--reveal"]
            ),
            "error: no such entry: missing"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn giant_history_reveal_is_bounded_and_keeps_metadata_and_pins() {
        use crate::store::TEXT_PREVIEW_MAX_CHARS;
        let dir = scratch("giant-reveal");
        let mut app = app_at(&dir);
        let giant = format!("GIANT-ONLY-prefix-{}tail", "Q".repeat(12 * 1024 * 1024));
        let entries = [
            ClipboardEntry::text("giant", 1_700_000_001_000, &giant),
            ClipboardEntry::text("small", 1_700_000_000_000, "small visible"),
        ];
        std::fs::create_dir_all(app.store.dir()).unwrap();
        std::fs::write(
            app.store.history_path(),
            ClipboardStore::serialize_history(&entries),
        )
        .unwrap();
        let registry = app.register_commands();

        let history = reply(&mut app, &registry, &["clipboard", "history", "10"]);
        assert!(!history.contains("GIANT-ONLY-prefix"));
        let giant_line = history.lines().find(|line| line.contains("giant")).unwrap();
        assert_eq!(
            giant_line
                .split(' ')
                .nth(3)
                .map(|value| value.parse::<u64>().ok()),
            Some(Some(giant.len() as u64))
        );
        assert_eq!(app.store.history_load_count(), 0);

        let meta = reply(&mut app, &registry, &["clipboard", "entry", "giant"]);
        assert!(meta.contains("giant"));
        assert!(meta.contains(&giant.len().to_string()));
        assert!(!meta.contains("GIANT-ONLY-prefix"));

        let revealed = reply(
            &mut app,
            &registry,
            &["clipboard", "entry", "giant", "--reveal"],
        );
        assert!(revealed.starts_with("GIANT-ONLY-prefix"));
        assert!(revealed.ends_with('…'));
        assert!(revealed.chars().count() <= TEXT_PREVIEW_MAX_CHARS);
        assert!(revealed.len() <= crate::store::TEXT_PREVIEW_MAX_BYTES);
        assert_eq!(
            reply(
                &mut app,
                &registry,
                &["clipboard", "entry", "small", "--reveal"]
            ),
            "small visible"
        );
        assert_eq!(app.store.history_load_count(), 0);

        assert_eq!(
            reply(&mut app, &registry, &["clipboard", "pin", "giant"]),
            "ok"
        );
        assert!(app.store.pinned().contains("giant"));
        assert_eq!(app.store.history_load_count(), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn clear_delete_pin_unpin_and_errors_follow_store_rules() {
        let dir = scratch("mutations");
        let mut app = app_at(&dir);
        let registry = app.register_commands();
        assert!(app.store.append(ClipboardEntry::text("a", 1, "one"), 10).ok);
        assert!(app.store.append(ClipboardEntry::text("b", 2, "two"), 10).ok);
        app.refresh_picker(None);

        assert_eq!(
            reply(&mut app, &registry, &["clipboard", "delete", "missing"]),
            "error: no such entry"
        );
        assert_eq!(
            reply(&mut app, &registry, &["clipboard", "delete", "a", "--all"]),
            "error: usage: clipboard delete <id>"
        );
        assert_eq!(
            reply(&mut app, &registry, &["clipboard", "pin", "b", "--force"]),
            "error: usage: clipboard pin <id>"
        );
        assert_eq!(
            reply(
                &mut app,
                &registry,
                &["clipboard", "unpin", "b", "--reveal"]
            ),
            "error: usage: clipboard unpin <id>"
        );
        assert!(!app.store.pinned().contains("b"));

        assert_eq!(reply(&mut app, &registry, &["clipboard", "pin", "b"]), "ok");
        assert!(app.store.pinned().contains("b"));
        assert_eq!(
            reply(&mut app, &registry, &["clipboard", "pin", "unknown"]),
            "ok"
        );
        assert!(app.store.pinned().contains("unknown"));
        assert_eq!(
            reply(&mut app, &registry, &["clipboard", "unpin", "unknown"]),
            "ok"
        );
        assert!(!app.store.pinned().contains("unknown"));
        assert_eq!(
            reply(&mut app, &registry, &["clipboard", "unpin", "b"]),
            "ok"
        );
        assert!(!app.store.pinned().contains("b"));

        assert_eq!(reply(&mut app, &registry, &["clipboard", "clear"]), "ok");
        assert!(app.store.all().is_empty());
        assert_eq!(
            reply(&mut app, &registry, &["clipboard", "clear", "--all"]),
            "error: usage: clipboard clear"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn debug_and_dump_heap_are_metadata_only() {
        let dir = scratch("debug");
        let mut app = app_at(&dir);
        let registry = app.register_commands();
        let secret = "FIXTURE-DEBUG-SECRET";
        assert!(
            app.store
                .append(ClipboardEntry::text("a", 1, secret), 10)
                .ok
        );
        assert!(app.store.toggle_pin("a"));
        assert!(
            app.store
                .append(ClipboardEntry::text("b", 2, "other"), 10)
                .ok
        );
        app.refresh_picker(None);

        let debug_text = reply(&mut app, &registry, &["clipboard", "debug"]);
        assert!(!debug_text.contains(secret));
        let value: Value = serde_json::from_str(&debug_text).unwrap();
        assert_eq!(value["entries"], 2);
        assert_eq!(value["pinned"], 1);
        assert!(value["selection"].is_object());
        assert_eq!(value["captureEnabled"], false);
        assert_eq!(value["captureConfigured"], true);
        assert_eq!(value["captureIsolated"], true);
        assert_eq!(value["captureDisabledReason"], "development-isolation");
        assert_eq!(value["running"], false);
        assert_eq!(
            reply(&mut app, &registry, &["clipboard", "debug", "--reveal"]),
            "error: usage: clipboard debug"
        );

        let snapshot = dir.join("heap-dump.json");
        let snapshot_str = snapshot.to_string_lossy().to_string();
        assert_eq!(
            reply(&mut app, &registry, &["clipboard", "dump-heap"]),
            "error: usage: clipboard dump-heap <path>"
        );
        assert_eq!(
            reply(
                &mut app,
                &registry,
                &["clipboard", "dump-heap", "heap.json"]
            ),
            "error: usage: clipboard dump-heap <path>"
        );
        assert_eq!(
            reply(
                &mut app,
                &registry,
                &["clipboard", "dump-heap", &snapshot_str, "extra"]
            ),
            "error: usage: clipboard dump-heap <path>"
        );
        assert_eq!(
            reply(
                &mut app,
                &registry,
                &["clipboard", "dump-heap", &snapshot_str]
            ),
            format!("ok {snapshot_str}")
        );
        let written = std::fs::read_to_string(&snapshot).unwrap();
        assert!(!written.is_empty());
        assert!(!written.contains(secret));
        let written_value: Value = serde_json::from_str(&written).unwrap();
        assert_eq!(written_value["capture"]["captureEnabled"], false);
        assert_eq!(
            written_value["capture"]["captureDisabledReason"],
            "development-isolation"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn config_commands_read_and_validate_clipboard_config() {
        let dir = scratch("config");
        let mut app = app_at(&dir);
        let registry = app.register_commands();
        assert_eq!(
            reply(
                &mut app,
                &registry,
                &["clipboard", "config", "get", "maxEntries"]
            ),
            "100"
        );
        assert_eq!(
            reply(
                &mut app,
                &registry,
                &["clipboard", "config", "set", "maxEntries", "25"]
            ),
            "ok"
        );
        assert_eq!(
            reply(
                &mut app,
                &registry,
                &["clipboard", "config", "get", "maxEntries"]
            ),
            "25"
        );
        let bad = reply(
            &mut app,
            &registry,
            &["clipboard", "config", "set", "maxEntries", "0"],
        );
        assert!(bad.starts_with("error: "));
        let unknown = reply(
            &mut app,
            &registry,
            &["clipboard", "config", "set", "nope", "1"],
        );
        assert!(unknown.starts_with("error: "));
        assert_eq!(
            reply(&mut app, &registry, &["clipboard", "config", "reload"]),
            "reloaded"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn picker_state_integrates_with_show_focus_and_keyboard() {
        let dir = scratch("picker-commands");
        let mut app = app_at(&dir);
        let registry = app.register_commands();
        assert!(
            app.store
                .append(ClipboardEntry::text("a", 1, "alpha"), 10)
                .ok
        );
        assert_eq!(reply(&mut app, &registry, &["clipboard", "show"]), "ok");
        assert!(app.picker.visible);
        assert_eq!(app.picker.query(), "");
        assert_eq!(
            reply(&mut app, &registry, &["clipboard", "focus-search"]),
            "ok"
        );
        assert!(app.picker.search_focused);
        let mut writer = crate::picker::LiveClipboardWriter::new(Deployment::Development);
        // Typing goes through the picker input and filters rows.
        app.picker.handle_key(
            &Key::Character('a'),
            &Default::default(),
            &app.store,
            &mut writer,
        );
        assert_eq!(app.picker.query(), "a");
        assert_eq!(reply(&mut app, &registry, &["clipboard", "hide"]), "ok");
        assert!(!app.picker.visible);
        let _ = std::fs::remove_dir_all(dir);
    }
}
