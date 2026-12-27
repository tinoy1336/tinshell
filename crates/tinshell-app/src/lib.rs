//! Shared app runtime, command dispatch and Wayland window hosting for
//! tinshell v2 apps.
//!
//! Every app exposes a [`CommandRegistry`] over the IPC protocol, receives
//! timers, service events, window events and IPC requests through [`Runtime`],
//! and resolves paths and names through [`AppIdentity`]. Headless tests drive
//! [`TimerQueue`] and command dispatch without a compositor connection.

pub mod bridge;
pub mod clipboard;
pub mod commands;
pub mod config_commands;
pub mod detach;
pub mod event;
pub mod frame_log;
pub mod hooks;
pub mod host;
pub mod identity;
pub mod ipc;
pub mod lazy;
pub mod localtime;
pub mod runtime;
pub mod service;
pub mod session;
pub mod timers;

#[cfg(test)]
mod test_support;

pub use bridge::{
    BridgeError, DragStartRequest, WindowApplication, WindowBinding, WindowBridge, WindowPresenter,
    event_window,
};
pub use clipboard::{
    ClipboardTransport, FileClipboard, GNOME_COPIED_FILES_MIME, KDE_CUT_SELECTION_MIME,
    MAX_FILE_LIST_BYTES, SystemClipboardTransport, SystemFileClipboard, TEXT_PLAIN_UTF8_MIME,
    URI_LIST_MIME, file_uri, gnome_copied_files_payload, parse_file_list, publish_files_with,
    read_files_with, uri_list_payload,
};
pub use commands::{CommandFn, CommandRegistry, CommandResult, DeferredCommandFn};
pub use config_commands::{ConfigApp, register_config_commands};
pub use detach::{scoped_spawn_argv, spawn_detached};
pub use event::{
    AxisSource, CommandResponder, DragAction, InputSource, IpcRequest, KeyModifiers, OutputEvent,
    OutputId, OutputInfo, OutputTransform, PointerKind, RuntimeEvent, ServiceEvent, TouchPhase,
    WindowEvent, WindowId,
};
pub use hooks::ServiceHooks;
pub use host::HostError;
pub use identity::{AppEnv, AppError, AppIdentity, AppPaths};
pub use ipc::{serve_one, spawn_connection};
pub use lazy::{
    DEFAULT_GRACE_MS, LazyAppSpec, LazyHost, LazyMount, LazyRestoreIf, LazyUnmount, LoadedMemory,
    LoadedMemoryRead, RestoreClaim, RestoreReport, read_restore_claim, release_restore_claim,
    take_restore_claim,
};
pub use runtime::{
    Runtime, RuntimeControl, RuntimeError, RuntimeFdWatch, RuntimeHandle, RuntimeWake,
};
pub use service::{Service, ServiceError};
pub use session::{
    CloseMode, CommandOutput, HYPR_COMMAND_TIMEOUT, HyprClient, HyprWorkspace, HyprlandBridge,
    PlacementConfig, PlacementContext, PlacementOutput, PlacementTick, PlacementTracker,
    PlacementWindow, PlacementWorkspace, RESTORE_FAILSAFE_MS, ResolvedPlacement, SystemHyprland,
    WindowGeometry, WindowRecord, WindowSession, apply_close, client_is_sole_tiled,
    geometry_dispatches, map_rule_code, map_rule_code_named, parse_active_workspace_json,
    parse_placement_monitors_json, parse_placement_workspaces_json, placement_debug_json,
    resolve_placement, run_bounded, unique_restore_rule_name, valid_window_session_value,
    window_session_state_key,
};
pub use timers::{MAX_TIMER_MS, TimerId, TimerQueue};
