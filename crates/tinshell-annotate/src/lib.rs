//! Annotate app: image editor windows, stroke tools, colour history, export
//! and command routes.

pub mod animation;
pub mod app;
pub mod canvas;
pub mod clipboard;
pub mod commands;
pub mod config;
pub mod dialogs;
pub mod editor;
pub mod effects;
pub mod export;
pub mod hypr;
pub mod layout;
pub mod load;
pub mod render;
pub mod state;
pub mod style;
pub mod tools;
pub mod window;

#[cfg(test)]
mod test_support;

pub use animation::Animation;
pub use app::AnnotateApp;
pub use canvas::{FitTransform, LoadedImage, fit_transform, render_canvas, window_to_image};
pub use clipboard::{ImageClipboard, PastedImage, SystemClipboard};
pub use config::{AnnotateConfig, defaults, open, schema};
pub use editor::{EditorAction, EditorWindow, KeyCommand, SaveResult};
pub use effects::{SideEffects, SystemEffects};
pub use export::{export_path, export_path_for, render_composite, write_composite, write_png};
pub use layout::{EditorLayout, HeaderLayout, layout as editor_layout, layout_header};
pub use state::{
    AnnotateState, AnnotateWindowPayload, RECENT_COLOURS_MAX, STATE_APP,
    valid_annotate_windows_value, windows_state_key,
};
pub use style::AnnotateStyle;
pub use tools::{Stroke, ToolMode, ToolState, render_stroke};
pub use window::{AnnotateWindowSpec, expand_path, resolve_target};
