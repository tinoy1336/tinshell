//! Dialog frontend interface used by the promptd command layer.

use crate::dialog::{
    ApprovePayload, ApproveResult, ChoicePayload, ConfirmPayload, FormPayload, PromptRequest,
};
use crate::state::PromptFailure;

/// Frontend that presents prompts and returns their finished result.
pub trait PromptBackend {
    fn ask(&mut self, request: PromptRequest) -> Result<String, PromptFailure>;
    fn approve(&mut self, payload: ApprovePayload) -> Result<ApproveResult, PromptFailure>;
    fn confirm(&mut self, payload: ConfirmPayload) -> Result<(), PromptFailure>;
    fn choice(&mut self, payload: ChoicePayload) -> Result<String, PromptFailure>;
    fn form(&mut self, payload: FormPayload) -> Result<Vec<(String, String)>, PromptFailure>;
    fn cancel(&mut self);
}

/// Placeholder frontend used until a dialog window attaches to the service.
#[derive(Debug, Default)]
pub struct UnavailableBackend;

impl PromptBackend for UnavailableBackend {
    fn ask(&mut self, _request: PromptRequest) -> Result<String, PromptFailure> {
        Err(PromptFailure::Unavailable(
            "prompt frontend is not attached".to_string(),
        ))
    }

    fn approve(&mut self, _payload: ApprovePayload) -> Result<ApproveResult, PromptFailure> {
        Err(PromptFailure::Unavailable(
            "prompt frontend is not attached".to_string(),
        ))
    }

    fn confirm(&mut self, _payload: ConfirmPayload) -> Result<(), PromptFailure> {
        Err(PromptFailure::Unavailable(
            "prompt frontend is not attached".to_string(),
        ))
    }

    fn choice(&mut self, _payload: ChoicePayload) -> Result<String, PromptFailure> {
        Err(PromptFailure::Unavailable(
            "prompt frontend is not attached".to_string(),
        ))
    }

    fn form(&mut self, _payload: FormPayload) -> Result<Vec<(String, String)>, PromptFailure> {
        Err(PromptFailure::Unavailable(
            "prompt frontend is not attached".to_string(),
        ))
    }

    fn cancel(&mut self) {}
}
