//! Polkit authentication agent.

pub mod agent;
pub mod app;
pub mod commands;
pub mod dbus;
pub mod helper;
pub mod log;
pub mod prompt;
pub mod protocol;
pub mod service;
pub mod session;

#[cfg(test)]
mod test_support;

pub use agent::{AgentError, AgentState, AuthOutcome, AuthorityClient};
pub use app::{LAZY_START, PolkitApp, attach_service};
