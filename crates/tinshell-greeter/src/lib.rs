//! Greeter app: login, lock and preview modes, card model and rendering,
//! greetd and PAM flows, session scanning, applet strip, deployment helpers
//! and boot splash contract.

pub mod app;
pub mod auth;
pub mod auth_failure;
pub mod boot;
pub mod clock;
pub mod commands;
pub mod config;
pub mod deploy;
mod image_cache;
pub mod lock;
pub mod login;
pub mod mode;
pub mod preview;
pub mod render;
pub mod sessions;
pub mod state;
pub mod strip;
pub mod theme;
pub mod wallpaper;
pub mod window;

#[cfg(test)]
mod test_support;

pub use app::GreeterApp;
pub use auth::{
    AuthOutcome, LoginFlow, LoginStep, authenticate_lock, interpret_response, submit_lock_card,
};
pub use auth_failure::{
    AuthFailureKind, AuthFailureMessage, describe_auth_failure, describe_pam_report,
};
pub use config::{GreeterSettings, defaults, dock_config_view, open, schema};
pub use deploy::{PayloadOutcome, SeedOutcome, seed_config};
pub use lock::{LockController, LockEffect, LockSurfacePlan, lock_surface_plan};
pub use login::{
    CardAction, CardFocus, LoginCardState, LoginSubmission, StatusKind, StatusMessage,
};
pub use mode::RunMode;
pub use render::{CardScene, ScreenScene, StripRenderScene, render_screen_png, render_strip_png};
pub use sessions::{SessionEntry, SessionType};
pub use state::{read_last_user, write_last_user};
pub use strip::{StripHost, greeter_applets, greeter_backend};
pub use theme::GreeterPalette;
