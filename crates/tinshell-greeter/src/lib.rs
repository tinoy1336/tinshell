//! Greeter app: login, lock and preview modes, login card state, applet strip,
//! greetd and PAM interfaces, deployment rules and boot splash contract.

pub mod app;
pub mod auth;
pub mod auth_failure;
pub mod boot;
pub mod config;
pub mod deploy;
pub mod lock;
pub mod login;
pub mod mode;
pub mod preview;
pub mod sessions;
pub mod state;
pub mod strip;
pub mod theme;
pub mod window;

pub use app::GreeterApp;
pub use auth_failure::{AuthFailureKind, AuthFailureMessage, describe_auth_failure};
pub use config::{GreeterSettings, defaults, dock_config_view, open, schema};
pub use deploy::{SeedOutcome, seed_config};
pub use lock::{LockSurfacePlan, lock_surface_plan};
pub use login::{LoginCardState, LoginSubmission, StatusKind, StatusMessage};
pub use mode::RunMode;
pub use sessions::{SessionEntry, SessionType};
pub use state::{read_last_user, write_last_user};
pub use theme::GreeterPalette;
