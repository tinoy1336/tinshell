//! Greeter command routes.

use serde_json::json;
use tinshell_app::CommandRegistry;
use tinshell_app::commands::ping;
use tinshell_ipc::Reply;

use crate::app::GreeterApp;

/// Command paths under `greeter`.
pub const COMMAND_PATHS: &[&[&str]] = &[&["ping"], &["debug", "build"], &["status"], &["quit"]];

pub fn register(registry: &mut CommandRegistry<GreeterApp>) {
    registry.register(&["ping"], ping);
    registry.register(&["debug", "build"], debug_build);
    registry.register(&["status"], status);
    registry.register(&["quit"], quit);
}

fn debug_build(app: &mut GreeterApp, _args: &[String]) -> Reply {
    Reply::text(format!("product: {}", app.product_label()))
}

fn status(app: &mut GreeterApp, _args: &[String]) -> Reply {
    Reply::json(json!({
        "product": app.product_label(),
        "lockMode": app.mode.is_lock(),
        "preview": app.mode.is_preview(),
        "busy": app.card.busy,
        "errorState": app.card.error_state,
        "capsLock": app.card.caps_lock,
        "sessionCount": app.card.sessions.len(),
        "selectedSession": app.card.selected_session,
        "dockApplets": app.settings.dock_applets,
        "stripVisible": app.strip.state.visible_names(),
        "stripTransportUp": app.strip.state.transport_up,
        "handoffPending": app.handoff_requested,
        "quitRequested": app.quit_requested,
    }))
}

fn quit(app: &mut GreeterApp, _args: &[String]) -> Reply {
    app.quit_requested = true;
    Reply::text("quitting")
}
