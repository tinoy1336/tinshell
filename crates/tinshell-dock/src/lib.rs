//! Dock app: applet row host, dock commands and runtime state.

pub mod app;
pub mod commands;
pub mod config;
pub mod state;

pub use app::DockApp;
pub use config::{defaults, open, schema};
pub use state::{DEFAULT_POSITION, DockState, POSITIONS};
