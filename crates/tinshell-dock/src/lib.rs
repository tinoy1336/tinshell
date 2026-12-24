//! Dock app: applet row host, dock commands, rendering and runtime state.

pub mod app;
pub mod applet_live;
pub mod clock;
pub mod commands;
pub mod config;
pub mod fade;
pub mod fixture;
pub mod host;
pub mod input;
pub mod layout;
pub mod live;
pub mod live_draw;
pub mod menu;
pub mod panels;
pub mod parity;
pub mod region;
pub mod render;
pub mod row;
pub mod runner;
pub mod state;
pub mod surface;

pub use app::DockApp;
pub use config::{DockConfig, defaults, open, schema};
pub use state::{DEFAULT_POSITION, DockState, OverflowMode, POSITIONS};
