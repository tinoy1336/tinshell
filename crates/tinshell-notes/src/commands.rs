//! Notes command routes.

use tinshell_app::CommandRegistry;
use tinshell_app::commands::ping;
use tinshell_ipc::{ErrorKind, Reply};

use crate::app::NotesApp;

/// Command paths under `notes`.
pub const COMMAND_PATHS: &[&[&str]] = &[
    &["ping"],
    &["fresh"],
    &["new"],
    &["open"],
    &["close"],
    &["list"],
    &["session"],
    &["history"],
    &["config", "get"],
    &["config", "set"],
    &["config", "reload"],
    &["config", "all"],
];

pub fn register(registry: &mut CommandRegistry<NotesApp>) {
    for path in COMMAND_PATHS {
        match *path {
            ["ping"] => registry.register(path, ping),
            ["fresh"] => registry.register(path, fresh),
            ["new"] => registry.register(path, new_note),
            ["open"] => registry.register(path, open),
            ["close"] => registry.register(path, close),
            ["list"] => registry.register(path, list),
            ["session"] => registry.register(path, session),
            ["history"] => registry.register(path, history),
            ["config", "get"] | ["config", "set"] | ["config", "reload"] | ["config", "all"] => {}
            _ => registry.register_stub(path),
        }
    }
}

fn fresh(app: &mut NotesApp, args: &[String]) -> Reply {
    if !args.is_empty() {
        return Reply::error(ErrorKind::Usage, "usage: notes fresh");
    }
    let now = app.now_ms();
    app.open_fresh_note(now);
    Reply::text("ok")
}

fn new_note(app: &mut NotesApp, args: &[String]) -> Reply {
    if !args.is_empty() {
        return Reply::error(ErrorKind::Usage, "usage: notes new");
    }
    let now = app.now_ms();
    app.reopen_or_blank_note(now);
    Reply::text("ok")
}

fn open(app: &mut NotesApp, args: &[String]) -> Reply {
    if args.is_empty() {
        return Reply::error(ErrorKind::Usage, "usage: open <note-name-or-path>");
    }
    let now = app.now_ms();
    match app.open_note_by_name(&args.join(" "), now) {
        Ok(()) => Reply::text("ok"),
        Err(error) => Reply::error(ErrorKind::InvalidValue, error),
    }
}

fn close(app: &mut NotesApp, args: &[String]) -> Reply {
    if args.is_empty() {
        return Reply::error(ErrorKind::Usage, "usage: close <note-name-or-path>");
    }
    let now = app.now_ms();
    match app.close_note(&args.join(" "), now) {
        Ok(()) => Reply::text("ok"),
        Err(error) => Reply::error(ErrorKind::InvalidValue, error),
    }
}

fn list(app: &mut NotesApp, args: &[String]) -> Reply {
    if !args.is_empty() {
        return Reply::error(ErrorKind::Usage, "usage: notes list");
    }
    let names = app.note_names();
    if names.is_empty() {
        Reply::text("no notes yet")
    } else {
        Reply::text(names.join("\n"))
    }
}

fn session(app: &mut NotesApp, args: &[String]) -> Reply {
    if !args.is_empty() {
        return Reply::error(ErrorKind::Usage, "usage: notes session");
    }
    Reply::text(app.session_debug_state())
}

fn history(app: &mut NotesApp, args: &[String]) -> Reply {
    if !args.is_empty() {
        return Reply::error(ErrorKind::Usage, "usage: notes history");
    }
    Reply::text(app.history_dump())
}

#[cfg(test)]
#[path = "commands_tests.rs"]
mod tests;
