//! Dock applet host, applet modules and OS-domain backend.

pub mod applet;
pub mod applets;
pub mod backend;
pub mod commands;
pub mod domains;
pub mod remote;
pub mod ring_spinner;
pub mod socket;

#[cfg(test)]
mod test_support;

pub use applet::{Applet, AppletContext, AppletIcon};
pub use applets::{DEFAULT_APPLETS, from_key};
pub use backend::{Backend, BackendUpdate};
pub use domains::{Domain, DomainEvent, MemberResolution, resolve_member};
