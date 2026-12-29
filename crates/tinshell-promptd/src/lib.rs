//! Promptd app: modal prompt payload models, dialog state, rendering,
//! temporary password files, closed config and commands.

pub mod app;
pub mod backend;
pub mod commands;
pub mod config;
pub mod dialog;
pub mod path;
pub mod render;
pub mod state;
pub mod system;
pub mod ui;
pub mod worker;

#[cfg(test)]
mod test_support;

pub use app::{DialogCommandKind, PromptdApp};
pub use backend::{
    BackendStep, LivePromptBackend, PromptAnswer, PromptBackend, UnavailableBackend,
};
pub use config::{defaults, open, schema};
pub use dialog::{
    ApproveCommand, ApprovePayload, ApproveResult, ChoicePayload, ConfirmPayload, FormField,
    FormPayload, InputMode, InputPayload, PromptRequest,
};
pub use state::{
    CacheProbePurpose, DialogController, DialogKind, DialogState, FocusTarget, PromptFailure,
    PromptOutcome, StateStep,
};
pub use system::{
    PamPasswordValidator, PasswordValidator, SudoCommandProbe, SudoProbe, ValidationResult,
    cleanup_stale_password_files, prepare_password_dir, remove_password_file, write_password_file,
};
