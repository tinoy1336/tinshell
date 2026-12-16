//! Greetd response interpretation and login failure notice precedence.

use tinshell_services::greetd::{AuthMessageType, ErrorType, Response};

use crate::auth_failure::{AuthFailureKind, AuthFailureMessage, describe_auth_failure};

/// One step produced by a greetd response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginStep {
    Message {
        kind: AuthMessageType,
        text: String,
    },
    Authenticated,
    Failed {
        kind: ErrorType,
        description: String,
    },
}

/// Turn a greetd response into the event the login card handles.
pub fn interpret_response(response: &Response) -> LoginStep {
    match response {
        Response::Success => LoginStep::Authenticated,
        Response::Error {
            error_type,
            description,
        } => LoginStep::Failed {
            kind: *error_type,
            description: description.clone(),
        },
        Response::AuthMessage {
            auth_message_type,
            auth_message,
        } => LoginStep::Message {
            kind: *auth_message_type,
            text: auth_message.clone(),
        },
    }
}

/// Tracks a specific PAM notice so a following generic credential line does
/// not overwrite it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoginFailureTracker {
    notice: Option<AuthFailureMessage>,
}

impl LoginFailureTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.notice = None;
    }

    /// Handle an error-typed conversation message from PAM.
    pub fn on_message(&mut self, raw: &str, lock: bool) -> AuthFailureMessage {
        let failure = describe_auth_failure(raw, lock);
        if matches!(
            failure.kind,
            AuthFailureKind::Locked | AuthFailureKind::Expired
        ) {
            self.notice = Some(failure.clone());
        }
        failure
    }

    /// Handle a cancelled request or AUTH_ERR line.
    pub fn on_cancelled(&mut self, raw: &str, lock: bool) -> AuthFailureMessage {
        let failure = describe_auth_failure(raw, lock);
        let shown = match &self.notice {
            Some(notice) if failure.kind == AuthFailureKind::Credentials => notice.clone(),
            _ => failure,
        };
        self.notice = None;
        shown
    }
}

/// Status line when authentication succeeded but the session failed to start.
pub fn start_session_failure_message(error: &str) -> (String, String) {
    (
        "Your login was accepted, but the session could not start. Pick another session."
            .to_string(),
        error.to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_services::greetd::Response;

    #[test]
    fn responses_map_to_card_steps() {
        assert_eq!(
            interpret_response(&Response::Success),
            LoginStep::Authenticated
        );
        assert_eq!(
            interpret_response(&Response::AuthMessage {
                auth_message_type: AuthMessageType::Secret,
                auth_message: "Password:".into(),
            }),
            LoginStep::Message {
                kind: AuthMessageType::Secret,
                text: "Password:".into(),
            }
        );
        assert_eq!(
            interpret_response(&Response::Error {
                error_type: ErrorType::AuthError,
                description: "pam_authenticate: AUTH_ERR".into(),
            }),
            LoginStep::Failed {
                kind: ErrorType::AuthError,
                description: "pam_authenticate: AUTH_ERR".into(),
            }
        );
    }

    #[test]
    fn specific_pam_notice_survives_the_following_credential_line() {
        let mut tracker = LoginFailureTracker::new();
        let notice = tracker.on_message("The account is locked due to 9 failed logins.", false);
        assert_eq!(notice.kind, AuthFailureKind::Locked);
        let shown = tracker.on_cancelled("pam_authenticate: AUTH_ERR", false);
        assert_eq!(shown.text, "The account is locked due to 9 failed logins.");
        let next = tracker.on_cancelled("pam_authenticate: AUTH_ERR", false);
        assert_eq!(next.text, "Wrong username or password. Try again.");
        assert_eq!(
            start_session_failure_message("no such session"),
            (
                "Your login was accepted, but the session could not start. Pick another session."
                    .to_string(),
                "no such session".to_string()
            )
        );
    }
}
