//! Vertical slice for tinshell v2: dock pill with clock, dock menu and a card.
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
