//! Files app: browser windows, listings, preview pane, view state and command
//! routes.

pub mod app;
pub mod commands;
pub mod config;
pub mod fs;
pub mod preview;
pub mod state;
pub mod style;
pub mod window;

pub use app::FilesApp;
pub use config::{defaults, open, schema};
pub use fs::{DirEntry, EntryKind, SortPolicy};
pub use preview::PreviewPaneState;
pub use state::{FilesState, STATE_APP};
pub use style::FilesStyle;
pub use window::FilesWindowSpec;
