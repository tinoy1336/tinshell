//! Files app: browser windows, listings, preview pane, view state, rendering
//! and command routes.

pub mod actions;
pub mod app;
pub mod browser;
pub mod commands;
pub mod config;
pub mod fs;
pub mod listing;
pub mod preview;
pub mod render;
pub mod session;
pub mod state;
pub mod style;
pub mod window;

#[cfg(test)]
mod test_support;

pub use app::FilesApp;
pub use browser::{BrowserRegistry, BrowserWindow};
pub use config::{defaults, open, schema};
pub use fs::{DirEntry, EntryKind, SortPolicy};
pub use preview::{PreviewPaneState, PreviewSettings};
pub use state::{FilesState, STATE_APP};
pub use style::FilesStyle;
pub use tinshell_ui::file_browser::{SortKey, SortOrder};
pub use window::FilesWindowSpec;
