//! Launcher command routes.

use tinshell_app::{CommandRegistry, CommandResponder, CommandResult};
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
            registry.register_deferred(path, debug_query);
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

fn debug_query(
    app: &mut LauncherApp,
    args: &[String],
    responder: CommandResponder,
) -> CommandResult {
    let query = args.join(" ");
    let query = query.trim();
    if query.is_empty() {
        return CommandResult::Reply(Reply::text("usage: debug query <query>"));
    }
    app.start_debug_query_command(query, responder)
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
mod tests;
