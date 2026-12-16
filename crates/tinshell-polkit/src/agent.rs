//! Agent registration state and the held BeginAuthentication state machine.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tinshell_services::{POLKIT_SUBJECT_KIND, PolkitSubject};

use crate::helper::{HelperError, HelperOutcome};
use crate::log::AgentLog;
use crate::prompt::PromptOutcome;

/// Registration and live prompt state reported by `polkit status`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AgentState {
    pub bus_connected: bool,
    pub registered: bool,
    pub subject: Option<PolkitSubject>,
    pub locale: Option<String>,
    pub active_cookie: Option<String>,
}

impl AgentState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a registration for the given active session id.
    pub fn register(&mut self, session_id: &str, locale: &str) -> PolkitSubject {
        self.prepare(session_id, locale);
        self.registered = true;
        self.subject
            .clone()
            .unwrap_or_else(|| PolkitSubject::unix_session(session_id))
    }

    /// Record the session subject and locale before registration succeeds.
    pub fn prepare(&mut self, session_id: &str, locale: &str) {
        self.subject = Some(PolkitSubject::unix_session(session_id));
        self.locale = Some(locale.to_string());
    }

    pub fn unregister(&mut self) {
        self.registered = false;
    }

    /// Human-readable subject kind and id.
    pub fn subject_text(&self) -> Option<String> {
        self.subject
            .as_ref()
            .map(|subject| format!("{}:{}", subject.kind, subject.id))
    }

    fn set_active_cookie(&mut self, cookie: Option<String>) {
        self.active_cookie = cookie;
    }
}

/// Shared state between commands and the agent loop.
pub struct AgentShared {
    pub state: Mutex<AgentState>,
    pub authority: Mutex<Option<Arc<dyn AuthorityClient>>>,
    pub log: AgentLog,
}

impl AgentShared {
    pub fn new() -> Self {
        Self::with_log(AgentLog::disabled())
    }

    pub fn with_log(log: AgentLog) -> Self {
        Self {
            state: Mutex::new(AgentState::new()),
            authority: Mutex::new(None),
            log,
        }
    }

    pub fn snapshot(&self) -> AgentState {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl Default for AgentShared {
    fn default() -> Self {
        Self::new()
    }
}

/// Error from a PolicyKit1 Authority call.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct AuthorityError(pub String);

/// Agent startup and authority errors.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AgentError {
    #[error("system bus / subject not ready")]
    NotReady,
    #[error("authority call failed: {0}")]
    Authority(String),
    #[error("polkit agent service error: {0}")]
    Service(String),
    #[error("system bus connection failed: {0}")]
    Bus(String),
    #[error(
        "development instance refuses live system bus registration; set TINSHELL_POLKIT_ALLOW_SYSTEM_BUS=1 to override"
    )]
    DevelopmentBusDenied,
}

/// Authority operations used by registration commands.
pub trait AuthorityClient: Send + Sync {
    fn register(
        &self,
        subject: &PolkitSubject,
        locale: &str,
        object_path: &str,
    ) -> Result<(), AuthorityError>;

    fn unregister(&self, subject: &PolkitSubject, object_path: &str) -> Result<(), AuthorityError>;
}

/// Outcome carried by a held BeginAuthentication reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthOutcome {
    Ok,
    Failed,
    Cancelled,
}

impl AuthOutcome {
    pub fn error_name(self) -> Option<&'static str> {
        match self {
            AuthOutcome::Ok => None,
            AuthOutcome::Failed => Some("org.freedesktop.PolicyKit1.Error.Failed"),
            AuthOutcome::Cancelled => Some("org.freedesktop.PolicyKit1.Error.Cancelled"),
        }
    }

    pub fn error_message(self) -> &'static str {
        match self {
            AuthOutcome::Ok => "",
            AuthOutcome::Failed => "authentication failed",
            AuthOutcome::Cancelled => "authentication cancelled",
        }
    }
}

/// Transport-specific reply for one BeginAuthentication invocation.
pub trait BeginInvocation: Send + Sync {
    fn respond(&self, outcome: AuthOutcome);
}

/// Wraps a BeginAuthentication invocation so the reply is sent at most once.
pub struct HeldReply {
    invocation: Arc<dyn BeginInvocation>,
    sent: AtomicBool,
}

impl HeldReply {
    pub fn new(invocation: Arc<dyn BeginInvocation>) -> Self {
        Self {
            invocation,
            sent: AtomicBool::new(false),
        }
    }

    /// Deliver the outcome only once.
    pub fn send(&self, outcome: AuthOutcome) -> bool {
        if self.sent.swap(true, Ordering::SeqCst) {
            return false;
        }
        self.invocation.respond(outcome);
        true
    }
}

/// A cookie whose prompt and helper conversation the loop must run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptSession {
    pub cookie: String,
    pub uid: u32,
}

/// Result of accepting a BeginAuthentication call.
#[derive(Debug, Default)]
pub struct BeginDecision {
    /// Previously open cookie cancelled by this call.
    pub superseded_cookie: Option<String>,
    /// Prompt to open for the new cookie, absent when no unix-user identity
    /// answered the request.
    pub prompt: Option<PromptSession>,
}

/// Step after the prompt dialog answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptStep {
    Ignore,
    StartHelper {
        cookie: String,
        uid: u32,
        password: String,
    },
}

struct ActiveAuth {
    cookie: String,
    uid: u32,
    reply: Arc<HeldReply>,
    dismissed: bool,
}

/// State machine for one in-flight authentication.
///
/// The BeginAuthentication reply stays held until the helper outcome arrives
/// or the request is cancelled. Every path answers exactly once.
pub struct AuthEngine {
    shared: Arc<AgentShared>,
    current: Option<ActiveAuth>,
}

impl AuthEngine {
    pub fn new(shared: Arc<AgentShared>) -> Self {
        Self {
            shared,
            current: None,
        }
    }

    pub fn active_cookie(&self) -> Option<&str> {
        self.current.as_ref().map(|auth| auth.cookie.as_str())
    }

    /// Accept one BeginAuthentication request.
    pub fn begin(
        &mut self,
        cookie: &str,
        uid: Option<u32>,
        invocation: Arc<dyn BeginInvocation>,
    ) -> BeginDecision {
        let mut superseded_cookie = None;
        if let Some(previous) = self.current.take() {
            superseded_cookie = Some(previous.cookie.clone());
            previous.reply.send(AuthOutcome::Cancelled);
            self.set_state_cookie(None);
        }
        let held = Arc::new(HeldReply::new(invocation));
        let Some(uid) = uid else {
            held.send(AuthOutcome::Cancelled);
            return BeginDecision {
                superseded_cookie,
                prompt: None,
            };
        };
        let prompt = PromptSession {
            cookie: cookie.to_string(),
            uid,
        };
        self.current = Some(ActiveAuth {
            cookie: cookie.to_string(),
            uid,
            reply: held,
            dismissed: false,
        });
        self.set_state_cookie(Some(cookie.to_string()));
        BeginDecision {
            superseded_cookie,
            prompt: Some(prompt),
        }
    }

    /// Handle a CancelAuthentication call for a cookie.
    ///
    /// Returns the cancelled cookie when it named the active request.
    pub fn cancel(&mut self, cookie: &str) -> Option<String> {
        let auth = self.current.as_ref()?;
        if auth.cookie != cookie {
            return None;
        }
        let auth = self.current.take()?;
        auth.reply.send(AuthOutcome::Cancelled);
        self.set_state_cookie(None);
        Some(auth.cookie)
    }

    /// Record the prompt outcome and decide whether to start the helper.
    pub fn prompt_finished(&mut self, cookie: &str, outcome: &PromptOutcome) -> PromptStep {
        let Some(auth) = self.current.as_mut() else {
            return PromptStep::Ignore;
        };
        if auth.cookie != cookie {
            return PromptStep::Ignore;
        }
        let password = match outcome {
            PromptOutcome::Password(password) => password.clone(),
            PromptOutcome::Dismissed(_) | PromptOutcome::TimedOut => {
                auth.dismissed = true;
                String::new()
            }
        };
        PromptStep::StartHelper {
            cookie: auth.cookie.clone(),
            uid: auth.uid,
            password,
        }
    }

    /// Finish authentication from the helper conversation result.
    ///
    /// Returns true when the result belonged to the active cookie and the
    /// held reply was answered.
    pub fn helper_finished(
        &mut self,
        cookie: &str,
        result: &Result<HelperOutcome, HelperError>,
    ) -> bool {
        let Some(auth) = self.current.as_ref() else {
            return false;
        };
        if auth.cookie != cookie {
            return false;
        }
        let auth = self.current.take().expect("checked active auth");
        let outcome = match result {
            Ok(HelperOutcome::Success) => AuthOutcome::Ok,
            Ok(HelperOutcome::Failure | HelperOutcome::Timeout | HelperOutcome::Cancelled) => {
                if auth.dismissed {
                    AuthOutcome::Cancelled
                } else {
                    AuthOutcome::Failed
                }
            }
            Err(_) => AuthOutcome::Failed,
        };
        auth.reply.send(outcome);
        self.set_state_cookie(None);
        true
    }

    fn set_state_cookie(&self, cookie: Option<String>) {
        self.shared
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .set_active_cookie(cookie);
    }
}

/// Human-readable subject kind and id for status output.
pub fn status_subject(state: &AgentState) -> String {
    state
        .subject_text()
        .unwrap_or_else(|| format!("{POLKIT_SUBJECT_KIND}:"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    use tinshell_services::POLKIT_SUBJECT_KIND;

    struct RecordingInvocation {
        outcomes: Mutex<Vec<AuthOutcome>>,
        calls: AtomicUsize,
    }

    impl RecordingInvocation {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                outcomes: Mutex::new(Vec::new()),
                calls: AtomicUsize::new(0),
            })
        }

        fn outcomes(&self) -> Vec<AuthOutcome> {
            self.outcomes.lock().unwrap().clone()
        }
    }

    impl BeginInvocation for RecordingInvocation {
        fn respond(&self, outcome: AuthOutcome) {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.outcomes.lock().unwrap().push(outcome);
        }
    }

    fn engine() -> (Arc<AgentShared>, AuthEngine) {
        let shared = Arc::new(AgentShared::new());
        let engine = AuthEngine::new(shared.clone());
        (shared, engine)
    }

    #[test]
    fn register_uses_unix_session_subject_kind() {
        let mut state = AgentState::new();
        let subject = state.register("7", "en_CA.UTF-8");
        assert_eq!(subject.kind, POLKIT_SUBJECT_KIND);
        assert_eq!(subject.session_id(), Some("7"));
        assert_eq!(state.subject_text().as_deref(), Some("unix-session:7"));
        state.unregister();
        assert!(!state.registered);
        assert_eq!(state.subject_text().as_deref(), Some("unix-session:7"));
    }

    #[test]
    fn begin_holds_reply_until_helper_success() {
        let (shared, mut engine) = engine();
        let invocation = RecordingInvocation::new();
        let decision = engine.begin("cookie-ok", Some(1000), invocation.clone());
        assert!(decision.superseded_cookie.is_none());
        let prompt = decision.prompt.unwrap();
        assert_eq!(prompt.cookie, "cookie-ok");
        assert_eq!(prompt.uid, 1000);
        assert!(invocation.outcomes().is_empty());
        assert_eq!(
            shared.snapshot().active_cookie.as_deref(),
            Some("cookie-ok")
        );

        let step = engine.prompt_finished("cookie-ok", &PromptOutcome::Password("pw".to_string()));
        assert_eq!(
            step,
            PromptStep::StartHelper {
                cookie: "cookie-ok".to_string(),
                uid: 1000,
                password: "pw".to_string(),
            }
        );
        assert!(invocation.outcomes().is_empty());

        assert!(engine.helper_finished("cookie-ok", &Ok(HelperOutcome::Success)));
        assert_eq!(invocation.outcomes(), vec![AuthOutcome::Ok]);
        assert!(shared.snapshot().active_cookie.is_none());

        // Late duplicate outcomes must not answer twice.
        assert!(!engine.helper_finished("cookie-ok", &Ok(HelperOutcome::Failure)));
        assert!(!engine.helper_finished("cookie-ok", &Ok(HelperOutcome::Success)));
        assert_eq!(invocation.calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn dismissed_prompt_runs_empty_password_and_maps_failure_to_cancelled() {
        let (_, mut engine) = engine();
        let invocation = RecordingInvocation::new();
        engine.begin("cookie-dismiss", Some(42), invocation.clone());
        let step = engine.prompt_finished(
            "cookie-dismiss",
            &PromptOutcome::Dismissed("error: cancelled".to_string()),
        );
        assert_eq!(
            step,
            PromptStep::StartHelper {
                cookie: "cookie-dismiss".to_string(),
                uid: 42,
                password: String::new(),
            }
        );
        assert!(engine.helper_finished("cookie-dismiss", &Ok(HelperOutcome::Failure)));
        assert_eq!(invocation.outcomes(), vec![AuthOutcome::Cancelled]);
    }

    #[test]
    fn password_failure_answer_is_failed_once() {
        let (_, mut engine) = engine();
        let invocation = RecordingInvocation::new();
        engine.begin("cookie-fail", Some(42), invocation.clone());
        engine.prompt_finished("cookie-fail", &PromptOutcome::Password("wrong".to_string()));
        assert!(engine.helper_finished("cookie-fail", &Ok(HelperOutcome::Failure)));
        assert_eq!(invocation.outcomes(), vec![AuthOutcome::Failed]);
    }

    #[test]
    fn no_identity_answers_cancelled_immediately_once() {
        let (shared, mut engine) = engine();
        let invocation = RecordingInvocation::new();
        let decision = engine.begin("cookie-no-id", None, invocation.clone());
        assert!(decision.prompt.is_none());
        assert_eq!(invocation.outcomes(), vec![AuthOutcome::Cancelled]);
        assert!(shared.snapshot().active_cookie.is_none());
        assert!(engine.cancel("cookie-no-id").is_none());
        assert_eq!(invocation.calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn concurrent_begin_cancels_old_fast_and_holds_new() {
        let (_, mut engine) = engine();
        let old = RecordingInvocation::new();
        engine.begin("old", Some(1), old.clone());
        let new = RecordingInvocation::new();
        let decision = engine.begin("new", Some(2), new.clone());
        assert_eq!(decision.superseded_cookie.as_deref(), Some("old"));
        assert_eq!(decision.prompt.unwrap().cookie, "new");
        assert_eq!(old.outcomes(), vec![AuthOutcome::Cancelled]);
        assert!(new.outcomes().is_empty());
        // Late events for the old cookie are ignored.
        assert_eq!(
            engine.prompt_finished("old", &PromptOutcome::Password("pw".to_string())),
            PromptStep::Ignore
        );
        assert!(!engine.helper_finished("old", &Ok(HelperOutcome::Success)));
        assert!(engine.helper_finished("new", &Ok(HelperOutcome::Success)));
        assert_eq!(new.outcomes(), vec![AuthOutcome::Ok]);
        assert_eq!(old.calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn cancel_answers_matching_cookie_once_and_ignores_others() {
        let (shared, mut engine) = engine();
        let invocation = RecordingInvocation::new();
        engine.begin("live", Some(7), invocation.clone());
        assert!(engine.cancel("other").is_none());
        assert_eq!(engine.cancel("live").as_deref(), Some("live"));
        assert_eq!(invocation.outcomes(), vec![AuthOutcome::Cancelled]);
        assert!(shared.snapshot().active_cookie.is_none());
        assert!(engine.cancel("live").is_none());
        // Late prompt and helper results cannot reply again.
        assert_eq!(
            engine.prompt_finished("live", &PromptOutcome::Password("pw".to_string())),
            PromptStep::Ignore
        );
        assert!(!engine.helper_finished("live", &Ok(HelperOutcome::Success)));
        assert_eq!(invocation.calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn helper_timeout_and_transport_errors_keep_dismissal_mapping() {
        let (_, mut engine) = engine();
        let invocation = RecordingInvocation::new();
        engine.begin("cookie-1", Some(1), invocation.clone());
        engine.prompt_finished("cookie-1", &PromptOutcome::TimedOut);
        assert!(engine.helper_finished("cookie-1", &Ok(HelperOutcome::Timeout)));
        assert_eq!(invocation.outcomes(), vec![AuthOutcome::Cancelled]);

        let invocation = RecordingInvocation::new();
        engine.begin("cookie-2", Some(1), invocation.clone());
        engine.prompt_finished("cookie-2", &PromptOutcome::Password("pw".to_string()));
        assert!(engine.helper_finished(
            "cookie-2",
            &Err(HelperError::Connect("missing".to_string()))
        ));
        assert_eq!(invocation.outcomes(), vec![AuthOutcome::Failed]);
    }

    #[test]
    fn outcome_error_names_match_polkit_errors() {
        assert_eq!(AuthOutcome::Ok.error_name(), None);
        assert_eq!(
            AuthOutcome::Failed.error_name(),
            Some("org.freedesktop.PolicyKit1.Error.Failed")
        );
        assert_eq!(
            AuthOutcome::Cancelled.error_name(),
            Some("org.freedesktop.PolicyKit1.Error.Cancelled")
        );
        let mut state = AgentState::new();
        assert_eq!(status_subject(&state), "unix-session:");
        state.prepare("9", "C");
        assert_eq!(status_subject(&state), "unix-session:9");
    }
}
