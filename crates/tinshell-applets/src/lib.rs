//! Dock applet host, applet modules and OS-domain backend.

pub mod applet;
pub mod applets;
pub mod backend;
pub mod commands;
pub mod domains;
pub mod socket;

pub use applet::{Applet, AppletContext, AppletIcon};
pub use applets::from_key;
pub use backend::Backend;
pub use domains::Domain;
