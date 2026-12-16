//! Shared app runtime, command dispatch and Wayland window hosting for
//! tinshell v2 apps.
//!
//! Every app exposes a [`CommandRegistry`] over the new IPC protocol, receives
//! timers, service events, window events and IPC requests through [`Runtime`],
//! and resolves paths and names through [`AppIdentity`]. Headless tests drive
//! [`TimerQueue`] and command dispatch without a compositor connection.

pub mod commands;
pub mod config_commands;
pub mod event;
pub mod hooks;
pub mod host;
pub mod identity;
pub mod ipc;
pub mod runtime;
pub mod service;
pub mod timers;

pub use commands::{CommandFn, CommandRegistry, CommandResult, DeferredCommandFn};
pub use config_commands::{ConfigApp, register_config_commands};
pub use event::{
    CommandResponder, InputSource, IpcRequest, KeyModifiers, OutputEvent, OutputId, OutputInfo,
    OutputTransform, PointerKind, RuntimeEvent, ServiceEvent, TouchPhase, WindowEvent, WindowId,
};
pub use hooks::ServiceHooks;
pub use host::HostError;
pub use identity::{AppEnv, AppError, AppIdentity, AppPaths};
pub use ipc::{serve_one, spawn_connection};
pub use runtime::{Runtime, RuntimeError, RuntimeHandle};
pub use service::{Service, ServiceError};
pub use timers::{MAX_TIMER_MS, TimerId, TimerQueue};
