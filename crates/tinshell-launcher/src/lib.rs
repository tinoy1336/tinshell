//! Launcher app: query sources, emoji recents, config and commands.

pub mod app;
pub mod commands;
pub mod config;
pub mod sources;
pub mod state;
pub mod types;

pub use app::LauncherApp;
pub use config::{defaults, open, schema};
pub use state::LauncherState;
pub use types::{LauncherRow, LauncherSource};
