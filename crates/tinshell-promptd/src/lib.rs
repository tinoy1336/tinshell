//! Promptd app: modal prompt payload models, closed config and commands.

pub mod app;
pub mod commands;
pub mod config;
pub mod dialog;

pub use app::PromptdApp;
pub use config::{defaults, open, schema};
pub use dialog::{
    ApproveCommand, ApprovePayload, ChoicePayload, ConfirmPayload, FormField, FormPayload,
    InputMode, InputPayload,
};
