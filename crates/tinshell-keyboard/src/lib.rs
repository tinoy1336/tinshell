//! Keyboard app: gate, layouts, key handling, repeat, tablet watcher, styling
//! and deterministic rendering.

pub mod app;
pub mod backend;
pub mod commands;
pub mod config;
pub mod evdev;
pub mod geometry;
pub mod input;
pub mod layout;
pub mod render;
pub mod repeat;
pub mod state;
pub mod style;
pub mod tablet;
pub mod window;

#[cfg(test)]
mod reference_tests;

pub use app::{ActiveWindowInfo, HyprctlProbe, KeyboardApp, MonitorInfo, WindowProbe};
pub use backend::{KeyBackend, YdotoolBackend};
pub use config::{ShowMode, defaults, enabled_default, open, schema};
pub use input::{KeyboardInput, KeyboardInputEvent};
pub use layout::{
    KeyAction, KeyAlign, KeyDef, LayoutDef, LayoutLayer, RowDef, get_layout, layout_names,
};
pub use render::{KeyboardView, draw_keyboard, render_png, render_surface};
pub use repeat::{RepeatPhase, RepeatState};
pub use state::{KeyboardState, Layout};
pub use style::{KeyVisualState, KeyboardStyle};
pub use tablet::{TabletFallback, TabletOverride, TabletWatchdog};
