//! Greetd login conversation handling and failure notice precedence.

use tinshell_services::greetd::{
    AuthMessageType, ErrorType, GreetdSession, GreeterTransport, Response,
};

use crate::auth_failure::{AuthFailureKind, AuthFailureMessage, describe_auth_failure};
use crate::login::{LoginCardState, LoginSubmission, StatusKind};
use crate::sessions::SessionEntry;

/// Maximum conversation exchanges accepted from greetd for one submit.
pub const MAX_AUTH_EXCHANGES: usize = 16;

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

    pub fn notice(&self) -> Option<&AuthFailureMessage> {
        self.notice.as_ref()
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

/// Result of one login submit against a greetd transport.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginOutcome {
    /// Authentication and session start both succeeded.
    SessionStarted { session: SessionEntry },
    /// Authentication failed with a card-ready message.
    AuthFailed(AuthFailureMessage),
    /// Credentials were accepted but greetd rejected the session.
    SessionStartFailed { text: String, detail: String },
    /// The conversation was cancelled without a PAM failure line.
    Cancelled { text: String },
    /// The greetd socket or client was unavailable.
    TransportError { message: String },
}

/// One stateless-per-attempt greetd conversation driver.
#[derive(Debug, Clone, Default)]
pub struct LoginFlow {
    tracker: LoginFailureTracker,
}

impl LoginFlow {
    pub fn new() -> Self {
        Self::default()
    }

    /// Refresh failure state before a new submit.
    pub fn reset(&mut self) {
        self.tracker.reset();
    }

    /// Run one submission to completion, updating the card as responses land.
    ///
    /// Each submit refreshes the stored submission, so a retry posts the
    /// current password instead of the first attempt's value.
    pub fn submit<T: GreeterTransport>(
        &mut self,
        card: &mut LoginCardState,
        submission: &LoginSubmission,
        transport: &mut T,
    ) -> LoginOutcome {
        self.reset();
        card.set_busy(true);
        card.clear_status();
        let lock = card.lock_mode;
        let mut session = GreetdSession::new(transport);
        let mut response = match session.create_session(&submission.user) {
            Ok(response) => response,
            Err(error) => return transport_error(card, &error.to_string()),
        };
        let mut exchanges = 0usize;
        loop {
            exchanges += 1;
            if exchanges > MAX_AUTH_EXCHANGES {
                return transport_error(card, "greetd conversation exceeded the exchange limit");
            }
            match response {
                Response::Success => {
                    let Some(selected) = submission.session.as_ref() else {
                        return transport_error(card, "no session selected");
                    };
                    let start = session.start_session(&selected.exec, &selected.env);
                    return match start {
                        Ok(Response::Success) => LoginOutcome::SessionStarted {
                            session: selected.clone(),
                        },
                        Ok(Response::Error { description, .. }) => {
                            let (text, detail) = start_session_failure_message(&description);
                            card.set_busy(false);
                            card.set_status_detail(
                                text.clone(),
                                StatusKind::Error,
                                Some(detail.clone()),
                            );
                            LoginOutcome::SessionStartFailed { text, detail }
                        }
                        Ok(Response::AuthMessage {
                            auth_message_type,
                            auth_message,
                        }) => {
                            let raw = format!("{auth_message_type:?}: {auth_message}");
                            let failure = self.tracker.on_cancelled(&raw, lock);
                            card.set_busy(false);
                            card.auth_failed(&failure.text, failure.detail.as_deref());
                            LoginOutcome::AuthFailed(failure)
                        }
                        Err(error) => transport_error(card, &error.to_string()),
                    };
                }
                Response::Error {
                    description,
                    error_type: _,
                } => {
                    let raw = description.trim();
                    if raw.is_empty() {
                        card.set_busy(false);
                        let text = "Authentication cancelled — try again".to_string();
                        card.set_status(text.clone(), StatusKind::Info);
                        return LoginOutcome::Cancelled { text };
                    }
                    let failure = self.tracker.on_cancelled(raw, lock);
                    card.set_busy(false);
                    card.auth_failed(&failure.text, failure.detail.as_deref());
                    return LoginOutcome::AuthFailed(failure);
                }
                Response::AuthMessage {
                    auth_message_type,
                    auth_message,
                } => {
                    let reply = match auth_message_type {
                        AuthMessageType::Visible => Some(submission.user.clone()),
                        AuthMessageType::Secret => Some(submission.password.clone()),
                        AuthMessageType::Info => {
                            card.set_status(auth_message.trim(), StatusKind::Info);
                            None
                        }
                        AuthMessageType::Error => {
                            let failure = self.tracker.on_message(&auth_message, lock);
                            card.set_busy(false);
                            card.auth_failed(&failure.text, failure.detail.as_deref());
                            None
                        }
                    };
                    response = match session.post_auth(reply.as_deref()) {
                        Ok(response) => response,
                        Err(error) => return transport_error(card, &error.to_string()),
                    };
                }
            }
        }
    }
}

fn transport_error(card: &mut LoginCardState, message: &str) -> LoginOutcome {
    card.set_busy(false);
    let text = "Login backend unavailable".to_string();
    card.set_status_detail(text, StatusKind::Error, Some(message.to_string()));
    LoginOutcome::TransportError {
        message: message.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_services::greetd::{GreetdError, Request};
    use tinshell_services::pam::PamOutcome;

    use crate::sessions::{SessionEntry, SessionType};

    struct FakeTransport {
        responses: Vec<Response>,
        requests: Vec<Request>,
        fail: bool,
    }

    impl FakeTransport {
        fn new(responses: Vec<Response>) -> Self {
            Self {
                responses,
                requests: Vec::new(),
                fail: false,
            }
        }
    }

    impl GreeterTransport for FakeTransport {
        fn request(&mut self, request: &Request) -> Result<Response, GreetdError> {
            self.requests.push(request.clone());
            if self.fail {
                return Err(GreetdError::MissingSocket);
            }
            if self.responses.is_empty() {
                return Err(GreetdError::MissingSocket);
            }
            Ok(self.responses.remove(0))
        }
    }

    fn sessions() -> Vec<SessionEntry> {
        vec![SessionEntry::new(
            "hyprland.desktop",
            "Hyprland",
            vec!["Hyprland".into()],
            "Hyprland",
            SessionType::Wayland,
        )]
    }

    fn card() -> LoginCardState {
        LoginCardState::new(false, "", "alice", sessions(), Some(0))
    }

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

    #[test]
    fn secret_prompt_posts_password_and_success_starts_session() {
        let mut card = card();
        let submission = LoginSubmission {
            user: "alice".into(),
            password: "secret".into(),
            session: Some(sessions()[0].clone()),
        };
        let mut transport = FakeTransport::new(vec![
            Response::AuthMessage {
                auth_message_type: AuthMessageType::Secret,
                auth_message: "Password:".into(),
            },
            Response::Success,
            Response::Success,
        ]);
        let mut flow = LoginFlow::new();
        let outcome = flow.submit(&mut card, &submission, &mut transport);
        assert!(matches!(outcome, LoginOutcome::SessionStarted { .. }));
        assert_eq!(
            transport.requests,
            vec![
                Request::CreateSession {
                    username: "alice".into()
                },
                Request::PostAuthMessageResponse {
                    response: Some("secret".into())
                },
                Request::StartSession {
                    cmd: vec!["Hyprland".into()],
                    env: vec![
                        "XDG_SESSION_TYPE=wayland".into(),
                        "XDG_SESSION_DESKTOP=Hyprland".into(),
                        "XDG_CURRENT_DESKTOP=Hyprland".into(),
                    ],
                },
            ]
        );
        assert!(card.busy);
        assert!(card.status.is_none());
    }

    #[test]
    fn visible_and_info_messages_use_username_and_null_reply() {
        let mut card = card();
        let submission = LoginSubmission {
            user: "alice".into(),
            password: "secret".into(),
            session: Some(sessions()[0].clone()),
        };
        let mut transport = FakeTransport::new(vec![
            Response::AuthMessage {
                auth_message_type: AuthMessageType::Visible,
                auth_message: "login:".into(),
            },
            Response::AuthMessage {
                auth_message_type: AuthMessageType::Info,
                auth_message: "Welcome".into(),
            },
            Response::Success,
            Response::Success,
        ]);
        let mut flow = LoginFlow::new();
        let outcome = flow.submit(&mut card, &submission, &mut transport);
        assert!(matches!(outcome, LoginOutcome::SessionStarted { .. }));
        assert_eq!(
            transport.requests[1],
            Request::PostAuthMessageResponse {
                response: Some("alice".into())
            }
        );
        assert_eq!(
            transport.requests[2],
            Request::PostAuthMessageResponse { response: None }
        );
        assert_eq!(
            card.status.as_ref().map(|status| status.text.as_str()),
            Some("Welcome")
        );
    }

    #[test]
    fn error_message_keeps_a_locked_notice_over_the_following_auth_error() {
        let mut card = card();
        let submission = LoginSubmission {
            user: "alice".into(),
            password: "wrong".into(),
            session: Some(sessions()[0].clone()),
        };
        let mut transport = FakeTransport::new(vec![
            Response::AuthMessage {
                auth_message_type: AuthMessageType::Secret,
                auth_message: "Password:".into(),
            },
            Response::AuthMessage {
                auth_message_type: AuthMessageType::Error,
                auth_message: "The account is locked due to 9 failed logins.".into(),
            },
            Response::Error {
                error_type: ErrorType::AuthError,
                description: "pam_authenticate: AUTH_ERR".into(),
            },
        ]);
        let mut flow = LoginFlow::new();
        let outcome = flow.submit(&mut card, &submission, &mut transport);
        match outcome {
            LoginOutcome::AuthFailed(message) => {
                assert_eq!(message.kind, AuthFailureKind::Locked);
            }
            other => panic!("expected auth failure, got {other:?}"),
        }
        assert!(!card.busy);
        assert!(card.error_state);
        assert_eq!(
            card.status.as_ref().map(|status| status.text.as_str()),
            Some("The account is locked due to 9 failed logins.")
        );
    }

    #[test]
    fn retry_is_a_new_submit_with_current_credentials_and_no_auto_retry() {
        let mut card = card();
        let first = LoginSubmission {
            user: "alice".into(),
            password: "old".into(),
            session: Some(sessions()[0].clone()),
        };
        let mut transport = FakeTransport::new(vec![
            Response::AuthMessage {
                auth_message_type: AuthMessageType::Secret,
                auth_message: "Password:".into(),
            },
            Response::Error {
                error_type: ErrorType::AuthError,
                description: "pam_authenticate: AUTH_ERR".into(),
            },
        ]);
        let mut flow = LoginFlow::new();
        let outcome = flow.submit(&mut card, &first, &mut transport);
        assert_eq!(
            outcome,
            LoginOutcome::AuthFailed(AuthFailureMessage {
                kind: AuthFailureKind::Credentials,
                text: "Wrong username or password. Try again.".into(),
                detail: None,
            })
        );
        assert_eq!(
            transport.requests,
            vec![
                Request::CreateSession {
                    username: "alice".into()
                },
                Request::PostAuthMessageResponse {
                    response: Some("old".into())
                },
            ]
        );
        assert_eq!(transport.responses.len(), 0);
        let second = LoginSubmission {
            user: "alice".into(),
            password: "new".into(),
            session: Some(sessions()[0].clone()),
        };
        transport.responses.push(Response::AuthMessage {
            auth_message_type: AuthMessageType::Secret,
            auth_message: "Password:".into(),
        });
        transport.responses.push(Response::Success);
        transport.responses.push(Response::Success);
        let outcome = flow.submit(&mut card, &second, &mut transport);
        assert!(matches!(outcome, LoginOutcome::SessionStarted { .. }));
        assert_eq!(
            transport.requests[3],
            Request::PostAuthMessageResponse {
                response: Some("new".into())
            }
        );
    }

    #[test]
    fn start_session_failure_keeps_credentials_accepted_wording() {
        let mut card = card();
        let submission = LoginSubmission {
            user: "alice".into(),
            password: "secret".into(),
            session: Some(sessions()[0].clone()),
        };
        let mut transport = FakeTransport::new(vec![
            Response::AuthMessage {
                auth_message_type: AuthMessageType::Secret,
                auth_message: "Password:".into(),
            },
            Response::Success,
            Response::Error {
                error_type: ErrorType::Error,
                description: "no such session".into(),
            },
        ]);
        let mut flow = LoginFlow::new();
        let outcome = flow.submit(&mut card, &submission, &mut transport);
        match outcome {
            LoginOutcome::SessionStartFailed { text, detail } => {
                assert!(text.contains("login was accepted"));
                assert_eq!(detail, "no such session");
            }
            other => panic!("expected session start failure, got {other:?}"),
        }
        assert!(!card.busy);
        let status = card.status.as_ref().unwrap();
        assert_eq!(status.kind, StatusKind::Error);
        assert_eq!(status.detail.as_deref(), Some("no such session"));
    }

    #[test]
    fn empty_cancel_and_transport_errors_update_the_card() {
        let mut cancel_card = card();
        let submission = LoginSubmission {
            user: "alice".into(),
            password: "secret".into(),
            session: Some(sessions()[0].clone()),
        };
        let mut transport = FakeTransport::new(vec![Response::Error {
            error_type: ErrorType::Error,
            description: String::new(),
        }]);
        let mut flow = LoginFlow::new();
        let outcome = flow.submit(&mut cancel_card, &submission, &mut transport);
        assert_eq!(
            outcome,
            LoginOutcome::Cancelled {
                text: "Authentication cancelled — try again".into()
            }
        );
        assert_eq!(
            cancel_card.status.as_ref().unwrap().text,
            "Authentication cancelled — try again"
        );
        assert!(!cancel_card.error_state);

        let mut failed_card = card();
        failed_card.set_busy(true);
        let mut transport = FakeTransport::new(Vec::new());
        transport.fail = true;
        let outcome = flow.submit(&mut failed_card, &submission, &mut transport);
        assert!(matches!(outcome, LoginOutcome::TransportError { .. }));
        assert_eq!(
            failed_card.status.as_ref().unwrap().text,
            "Login backend unavailable"
        );
        assert!(!failed_card.busy);
        let _ = PamOutcome::Success;
    }

    #[test]
    fn real_greetd_socket_flow_starts_the_selected_session() {
        use std::os::unix::net::UnixListener;
        use std::time::Duration;

        use tinshell_services::greetd::{GreetdClient, read_request, write_response};

        let dir = std::env::temp_dir().join(format!(
            "tinshell-greeter-greetd-flow-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("greetd.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for response in [
                Response::AuthMessage {
                    auth_message_type: AuthMessageType::Secret,
                    auth_message: "Password:".into(),
                },
                Response::Success,
                Response::Success,
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let request = read_request(&mut stream).unwrap();
                seen.push(request);
                write_response(&mut stream, &response).unwrap();
            }
            seen
        });
        let submission = LoginSubmission {
            user: "alice".into(),
            password: "secret".into(),
            session: Some(sessions()[0].clone()),
        };
        let mut card = card();
        let mut client = GreetdClient::new(&socket).with_timeout(Duration::from_secs(2));
        let mut flow = LoginFlow::new();
        let outcome = flow.submit(&mut card, &submission, &mut client);
        assert!(matches!(outcome, LoginOutcome::SessionStarted { .. }));
        let seen = server.join().unwrap();
        assert_eq!(
            seen,
            vec![
                Request::CreateSession {
                    username: "alice".into()
                },
                Request::PostAuthMessageResponse {
                    response: Some("secret".into())
                },
                Request::StartSession {
                    cmd: vec!["Hyprland".into()],
                    env: vec![
                        "XDG_SESSION_TYPE=wayland".into(),
                        "XDG_SESSION_DESKTOP=Hyprland".into(),
                        "XDG_CURRENT_DESKTOP=Hyprland".into(),
                    ],
                },
            ]
        );
        assert!(card.busy);
        let _ = std::fs::remove_dir_all(dir);
    }
}
