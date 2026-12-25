//! Notifications app: daemon interface, popup overlay, control centre, card
//! layout, persistence and command routes.

#[macro_use]
mod paint;

pub mod app;
pub mod card;
pub mod centre;
pub mod commands;
pub mod config;
pub mod daemon;
pub mod fixture;
pub mod identity;
mod image_cache;
pub mod notifd;
pub mod parity;
pub mod persistence;
pub mod popups;
mod shadow;
pub mod state;
pub mod style;
mod svg_icon;
#[cfg(test)]
mod test_support;
pub mod v1_render;

pub use app::{NotificationsApp, NotifyAction, NotifyWithAction, SimpleNotification};
pub use config::{defaults, open, schema};
pub use notifd::{
    AcceptedNotification, ClosedReason, DaemonSignal, HintValue, InvokeOutcome, NotificationEntry,
    NotificationInput, NotificationStore,
};
pub use persistence::{GsettingsPersistence, MemoryPersistence, NotificationPersistence};
pub use state::NotificationsState;
