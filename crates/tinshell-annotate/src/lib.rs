//! Annotate app: image editor windows, stroke tools, colour history and
//! command routes.

pub mod app;
pub mod commands;
pub mod config;
pub mod export;
pub mod state;
pub mod style;
pub mod tools;
pub mod window;

pub use app::AnnotateApp;
pub use config::{defaults, open, schema};
pub use export::export_path;
pub use state::{AnnotateState, RECENT_COLOURS_MAX, STATE_APP};
pub use style::AnnotateStyle;
pub use tools::{Stroke, ToolMode, ToolState};
pub use window::AnnotateWindowSpec;
