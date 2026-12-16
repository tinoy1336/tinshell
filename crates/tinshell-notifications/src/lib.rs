//! Notifications app: daemon state, centre visibility, popup rules and
//! commands.

pub mod app;
pub mod commands;
pub mod config;
pub mod notifd;
pub mod state;

pub use app::NotificationsApp;
pub use config::{defaults, open, schema};
pub use notifd::{NotificationEntry, NotificationStore};
pub use state::NotificationsState;
