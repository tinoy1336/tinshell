//! Vertical slice for tinshell v2.
//!
//! The slice proves the dock pill with the clock applet, the dock menu and a
//! floating card window on the shared drawing, theme, path and window crates.
//! Deterministic PNG rendering and an isolated Wayland host entry live here.

pub mod card;
pub mod clock;
pub mod config;
pub mod dock;
pub mod entry;
pub mod host;
pub mod menu;
pub mod render;

#[cfg(test)]
mod test_support;
