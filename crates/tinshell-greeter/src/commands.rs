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
    let artifact = std::env::current_exe()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|_| "unknown".to_string());
    let stamp_path = build_stamp_path(app);
    let stamp = std::fs::read_to_string(&stamp_path)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|value| {
            value
                .get("fingerprint")
                .and_then(|item| item.as_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| "missing".to_string());
    Reply::text(format!(
        "product: {}\nartifact: {artifact}\nstamp: {stamp}\nstampPath: {}",
        app.product_label(),
        stamp_path.display()
    ))
}

fn build_stamp_path(app: &GreeterApp) -> std::path::PathBuf {
    if let Ok(value) = std::env::var("TINSHELL_BUILD_STAMP")
        && !value.is_empty()
    {
        return std::path::PathBuf::from(value);
    }
    if let Ok(exe) = std::env::current_exe() {
        let sidecar = std::path::PathBuf::from(format!("{}.stamp.json", exe.display()));
        if sidecar.is_file() {
            return sidecar;
        }
    }
    app.env
        .paths
        .cache_home
        .join("tinshell-v2/build-stamp.json")
}

fn status(app: &mut GreeterApp, _args: &[String]) -> Reply {
    let card = app.status_card();
    Reply::json(json!({
        "product": app.product_label(),
        "lockMode": app.mode.is_lock(),
        "preview": app.mode.is_preview(),
        "busy": card.busy,
        "errorState": card.error_state,
        "capsLock": card.caps_lock,
        "sessionCount": card.sessions.len(),
        "selectedSession": card.selected_session,
        "dockApplets": app.settings.dock_applets,
        "stripApplets": app.strip.applets,
        "stripVisible": app.strip.visible_names(),
        "stripTransportUp": app.strip.transport_up(),
        "stripPanel": app.strip.panel_name(),
        "stripError": app.strip.last_error(),
        "handoffPending": app.handoff_requested,
        "quitRequested": app.quit_requested,
    }))
}

fn quit(app: &mut GreeterApp, _args: &[String]) -> Reply {
    app.quit_requested = true;
    Reply::text("quitting")
}
