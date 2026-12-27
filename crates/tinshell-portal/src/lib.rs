//! Portal FileChooser backend: D-Bus protocol, chooser state and rendering.

pub mod app;
pub mod chooser;
pub mod commands;
pub mod config;
pub mod dbus;
pub mod fs;
pub mod pointer;
pub mod preview;
pub mod render;
pub mod request;
pub mod state;
pub mod window;

#[cfg(test)]
mod test_support;

pub use app::{LAZY_START, PortalApp, attach_service};
pub use chooser::{ChooserMode, ChooserOptions, Filter, FilterRule, FilterRuleKind};
pub use config::{PortalAppearance, PortalSettings, PortalWindowConfig, defaults, open, schema};
pub use dbus::{DbusConnection, DbusError, DbusValue, PortalDbus};
pub use request::{PortalBackend, QueuedReply};
pub use window::{ChooserWindow, Modal};
