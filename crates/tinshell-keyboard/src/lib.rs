//! Keyboard app: startup gate, layout state and on-screen keyboard commands.

pub mod app;
pub mod commands;
pub mod config;
pub mod state;

pub use app::KeyboardApp;
pub use config::{defaults, enabled_default, open, schema};
pub use state::{KeyboardState, Layout};
