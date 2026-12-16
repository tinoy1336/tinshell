//! Clipboard app: history store paths, capture gate and picker commands.

pub mod app;
pub mod commands;
pub mod config;
pub mod store;

pub use app::ClipboardApp;
pub use config::{defaults, open, schema};
pub use store::{ClipboardEntryMeta, ClipboardStore};
