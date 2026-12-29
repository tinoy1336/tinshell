//! Greetd login conversation handling and failure notice precedence.

use tinshell_services::auth::Authenticator;
use tinshell_services::greetd::{
    AuthMessageType, ErrorType, GreetdSession, GreeterTransport, Response,
};

use crate::auth_failure::{
    AuthFailureKind, AuthFailureMessage, describe_auth_failure, describe_pam_report,
};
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

/// Result of one login or lock submit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthOutcome {
    /// Authentication and session start both succeeded.
    SessionStarted { session: SessionEntry },
    /// The lock screen authenticated the owner; the lock session may unlock.
    Unlocked,
    /// Authentication failed with a card-ready message.
    AuthFailed(AuthFailureMessage),
    /// Credentials were accepted but greetd rejected the session.
    SessionStartFailed { text: String, detail: String },
    /// The conversation was cancelled without a PAM failure line.
    Cancelled { text: String },
    /// The greetd socket or client was unavailable.
    TransportError { message: String },
}

/// Build and submit the lock card through the supplied PAM backend.
pub fn submit_lock_card<A: Authenticator + ?Sized>(
    card: &mut LoginCardState,
    auth: &mut A,
) -> Option<AuthOutcome> {
    let submission = card.submit()?;
    let username = if submission.user.trim().is_empty() {
        crate::login::owner_user_name()
    } else {
        submission.user
    };
    Some(authenticate_lock(
        auth,
        card,
        &username,
        &submission.password,
    ))
}

/// Authenticate the process owner for the lock screen through the supplied
/// PAM backend and update the card on failure.
pub fn authenticate_lock<A: Authenticator + ?Sized>(
    auth: &mut A,
    card: &mut LoginCardState,
    username: &str,
    password: &str,
) -> AuthOutcome {
    card.set_busy(true);
    let report = auth.authenticate(username, password);
    if report.outcome.is_success() {
        return AuthOutcome::Unlocked;
    }
    let failure = describe_pam_report(&report, true);
    card.set_busy(false);
    card.auth_failed(&failure.text, failure.detail.as_deref());
    AuthOutcome::AuthFailed(failure)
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
    /// Each submit refreshes the stored submission so a retry posts the current
    /// password instead of the first attempt's value.
    pub fn submit<T: GreeterTransport>(
        &mut self,
        card: &mut LoginCardState,
        submission: &LoginSubmission,
        transport: &mut T,
    ) -> AuthOutcome {
        self.reset();
        card.set_busy(true);
        card.clear_status();
        let mut session = GreetdSession::new(transport);
        let outcome = self.attempt(card, submission, &mut session);
        if !matches!(outcome, AuthOutcome::SessionStarted { .. }) {
            // greetd 0.10.3 keeps its configuring slot until CancelSession, so
            // a failed attempt would reject every retry without this cleanup.
            let _ = session.cancel_session();
            card.set_busy(false);
        }
        outcome
    }

    fn attempt<T: GreeterTransport>(
        &mut self,
        card: &mut LoginCardState,
        submission: &LoginSubmission,
        session: &mut GreetdSession<T>,
    ) -> AuthOutcome {
        let lock = card.lock_mode;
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
                        Ok(Response::Success) => AuthOutcome::SessionStarted {
                            session: selected.clone(),
                        },
                        Ok(Response::Error { description, .. }) => {
                            let (text, detail) = start_session_failure_message(&description);
                            card.set_status_detail(
                                text.clone(),
                                StatusKind::Error,
                                Some(detail.clone()),
                            );
                            AuthOutcome::SessionStartFailed { text, detail }
                        }
                        Ok(Response::AuthMessage {
                            auth_message_type,
                            auth_message,
                        }) => {
                            let raw = format!("{auth_message_type:?}: {auth_message}");
                            let failure = self.tracker.on_cancelled(&raw, lock);
                            card.auth_failed(&failure.text, failure.detail.as_deref());
                            AuthOutcome::AuthFailed(failure)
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
                        let text = "Authentication cancelled — try again".to_string();
                        card.set_status(text.clone(), StatusKind::Info);
                        return AuthOutcome::Cancelled { text };
                    }
                    let failure = self.tracker.on_cancelled(raw, lock);
                    card.auth_failed(&failure.text, failure.detail.as_deref());
                    return AuthOutcome::AuthFailed(failure);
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

fn transport_error(card: &mut LoginCardState, message: &str) -> AuthOutcome {
    let text = "Login backend unavailable".to_string();
    card.set_status_detail(text, StatusKind::Error, Some(message.to_string()));
    AuthOutcome::TransportError {
        message: message.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_services::greetd::{GreetdError, Request};
    use tinshell_services::pam::PamOutcome;
    use tinshell_test_support::ShortTempDir;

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
            if matches!(request, Request::CancelSession) {
                return Ok(Response::Success);
            }
            if self.fail {
                return Err(GreetdError::MissingSocket);
            }
            if self.responses.is_empty() {
                return Err(GreetdError::MissingSocket);
            }
            Ok(self.responses.remove(0))
        }
    }

    /// Models greetd 0.10.3's single configuring slot: an auth error leaves
    /// the slot occupied until CancelSession arrives.
    struct LatchTransport {
        requests: Vec<Request>,
        configuring: Option<String>,
        awaiting_password: bool,
        password: String,
        reject_create: bool,
    }

    impl LatchTransport {
        fn new(password: &str) -> Self {
            Self {
                requests: Vec::new(),
                configuring: None,
                awaiting_password: false,
                password: password.to_string(),
                reject_create: false,
            }
        }
    }

    impl GreeterTransport for LatchTransport {
        fn request(&mut self, request: &Request) -> Result<Response, GreetdError> {
            self.requests.push(request.clone());
            match request {
                Request::CancelSession => {
                    self.configuring = None;
                    self.awaiting_password = false;
                    Ok(Response::Success)
                }
                Request::CreateSession { username } => {
                    if self.reject_create || self.configuring.is_some() {
                        return Ok(Response::Error {
                            error_type: ErrorType::Error,
                            description: "a session is already being configured".into(),
                        });
                    }
                    self.configuring = Some(username.clone());
                    self.awaiting_password = true;
                    Ok(Response::AuthMessage {
                        auth_message_type: AuthMessageType::Secret,
                        auth_message: "Password:".into(),
                    })
                }
                Request::PostAuthMessageResponse { response } => {
                    if !self.awaiting_password {
                        return Ok(Response::Error {
                            error_type: ErrorType::Error,
                            description: "session has no pending questions".into(),
                        });
                    }
                    self.awaiting_password = false;
                    if response.as_deref() == Some(self.password.as_str()) {
                        Ok(Response::Success)
                    } else {
                        Ok(Response::Error {
                            error_type: ErrorType::AuthError,
                            description: "pam_authenticate: AUTH_ERR".into(),
                        })
                    }
                }
                Request::StartSession { .. } => {
                    if self.configuring.take().is_none() {
                        return Ok(Response::Error {
                            error_type: ErrorType::Error,
                            description: "no session active".into(),
                        });
                    }
                    Ok(Response::Success)
                }
            }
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
        assert!(matches!(outcome, AuthOutcome::SessionStarted { .. }));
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
        assert!(matches!(outcome, AuthOutcome::SessionStarted { .. }));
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
            AuthOutcome::AuthFailed(message) => {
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
            AuthOutcome::AuthFailed(AuthFailureMessage {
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
                Request::CancelSession,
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
        assert!(matches!(outcome, AuthOutcome::SessionStarted { .. }));
        assert_eq!(
            transport.requests[4],
            Request::PostAuthMessageResponse {
                response: Some("new".into())
            }
        );
    }

    #[test]
    fn latch_transport_rejects_retry_until_cancel_then_correct_password_starts() {
        let mut card = card();
        let wrong = LoginSubmission {
            user: "alice".into(),
            password: "old".into(),
            session: Some(sessions()[0].clone()),
        };
        let mut transport = LatchTransport::new("correct");
        let mut flow = LoginFlow::new();
        let outcome = flow.submit(&mut card, &wrong, &mut transport);
        assert!(matches!(outcome, AuthOutcome::AuthFailed(_)));
        assert_eq!(
            transport.requests.last(),
            Some(&Request::CancelSession),
            "auth failure must cancel greetd's configuring slot before returning"
        );
        assert!(transport.configuring.is_none());
        assert!(!card.busy);

        transport.requests.clear();
        let correct = LoginSubmission {
            user: "alice".into(),
            password: "correct".into(),
            session: Some(sessions()[0].clone()),
        };
        let outcome = flow.submit(&mut card, &correct, &mut transport);
        assert!(matches!(outcome, AuthOutcome::SessionStarted { .. }));
        assert_eq!(
            transport.requests,
            vec![
                Request::CreateSession {
                    username: "alice".into()
                },
                Request::PostAuthMessageResponse {
                    response: Some("correct".into())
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
    }

    #[test]
    fn latch_transport_rejects_create_while_configuring_and_create_error_cancels() {
        let mut transport = LatchTransport::new("secret");
        assert!(matches!(
            transport.request(&Request::CreateSession {
                username: "alice".into()
            }),
            Ok(Response::AuthMessage { .. })
        ));
        assert!(matches!(
            transport.request(&Request::CreateSession {
                username: "alice".into()
            }),
            Ok(Response::Error {
                error_type: ErrorType::Error,
                description,
            }) if description == "a session is already being configured"
        ));

        let mut card = card();
        let submission = LoginSubmission {
            user: "alice".into(),
            password: "secret".into(),
            session: Some(sessions()[0].clone()),
        };
        transport.reject_create = true;
        transport.requests.clear();
        let mut flow = LoginFlow::new();
        let outcome = flow.submit(&mut card, &submission, &mut transport);
        assert!(matches!(outcome, AuthOutcome::AuthFailed(_)));
        assert_eq!(
            transport.requests.last(),
            Some(&Request::CancelSession),
            "a create_session error must still clear the configuring slot"
        );
        assert!(!card.busy);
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
            AuthOutcome::SessionStartFailed { text, detail } => {
                assert!(text.contains("login was accepted"));
                assert_eq!(detail, "no such session");
            }
            other => panic!("expected session start failure, got {other:?}"),
        }
        assert_eq!(transport.requests.last(), Some(&Request::CancelSession));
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
            AuthOutcome::Cancelled {
                text: "Authentication cancelled — try again".into()
            }
        );
        assert_eq!(
            cancel_card.status.as_ref().unwrap().text,
            "Authentication cancelled — try again"
        );
        assert!(!cancel_card.error_state);
        assert_eq!(transport.requests.last(), Some(&Request::CancelSession));
        assert!(!cancel_card.busy);

        let mut failed_card = card();
        failed_card.set_busy(true);
        let mut transport = FakeTransport::new(Vec::new());
        transport.fail = true;
        let outcome = flow.submit(&mut failed_card, &submission, &mut transport);
        assert!(matches!(outcome, AuthOutcome::TransportError { .. }));
        assert_eq!(
            transport.requests,
            vec![
                Request::CreateSession {
                    username: "alice".into()
                },
                Request::CancelSession
            ]
        );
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

        let dir = ShortTempDir::new("greetd-flow");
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
        assert!(matches!(outcome, AuthOutcome::SessionStarted { .. }));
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
    }
}
