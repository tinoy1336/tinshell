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
#[path = "commands_tests.rs"]
mod tests;
