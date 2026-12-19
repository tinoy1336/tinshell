//! Launcher app: query sources, combiner, emoji state, window model, rendering
//! and command routes.

pub mod app;
pub mod bang_token;
pub mod combiner;
pub mod commands;
pub mod config;
pub mod exec_fields;
pub mod fixture;
pub mod host;
pub mod insert;
pub mod parity;
pub mod path_util;
pub mod row_caps;
pub mod scroll;
pub mod sources;
pub mod state;
mod svg_icon;
pub mod text;
pub mod text_tools;
pub mod time;
pub mod time_util;
pub mod types;
pub mod units;
pub mod v1_render;
pub mod window;
pub mod zones;

pub use app::LauncherApp;
pub use combiner::{AsyncOutcome, AsyncWork, Combiner, ResultBatch, SourceContext};
pub use config::{defaults, open, schema};
pub use state::LauncherState;
pub use types::{EmojiEntry, LauncherRow, LauncherSource, RowAction, RowCategory};
