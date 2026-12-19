//! Production agent loop: D-Bus calls, prompts and helper conversations.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use tinshell_app::AppEnv;
use tinshell_services::{PolkitSubject, ServiceNames};

use crate::agent::{
    AgentError, AgentShared, AuthEngine, AuthOutcome, AuthorityClient, AuthorityError,
    BeginInvocation, PromptSession, PromptStep,
};
use crate::dbus::bus::{BusCall, BusConnection, CALL_TIMEOUT, IncomingCall, MethodInvocation};
use crate::helper::{self, HelperError, HelperOutcome};
use crate::log::AgentLog;
use crate::prompt::{IpcPromptClient, PromptClient, PromptHandle, PromptOutcome, PromptRequest};
use crate::protocol::{AGENT_INTROSPECTION_XML, BeginAuthentication, parse_cancel_authentication};
use crate::session::{
    CommandRunner, IdUserNameResolver, LoginctlSessionQuery, SessionQuery, SystemCommandRunner,
    UserNameResolver, resolve_session,
};
use tinshell_services::dbus::{
    DbusValue, HEADER_INTERFACE, HEADER_MEMBER, HEADER_PATH, TYPE_METHOD_CALL,
};

/// Default prompt dialog timeout.
pub const PROMPT_TIMEOUT: Duration = Duration::from_secs(120);
/// Default helper conversation timeout.
pub const HELPER_TIMEOUT: Duration = Duration::from_secs(60);

const DBUS_UNKNOWN_METHOD: &str = "org.freedesktop.DBus.Error.UnknownMethod";
const DBUS_UNKNOWN_OBJECT: &str = "org.freedesktop.DBus.Error.UnknownObject";
const DBUS_INVALID_ARGS: &str = "org.freedesktop.DBus.Error.InvalidArgs";
const DBUS_INTROSPECTABLE: &str = "org.freedesktop.DBus.Introspectable";
const DBUS_PEER: &str = "org.freedesktop.DBus.Peer";

/// Dependencies the agent loop uses to run prompts and authentication.
#[derive(Clone)]
pub struct AgentBackends {
    pub session: Arc<dyn SessionQuery>,
    pub usernames: Arc<dyn UserNameResolver>,
    pub prompt: Arc<dyn PromptClient>,
    pub helper_socket: PathBuf,
    pub prompt_timeout: Duration,
    pub helper_timeout: Duration,
    pub locale: String,
}

impl AgentBackends {
    /// Production backends resolved from the app environment.
    pub fn production(env: &AppEnv) -> Self {
        let runner: Arc<dyn CommandRunner> = Arc::new(SystemCommandRunner);
        let session: Arc<dyn SessionQuery> = Arc::new(LoginctlSessionQuery::new(runner.clone()));
        let usernames: Arc<dyn UserNameResolver> = Arc::new(IdUserNameResolver::new(runner));
        let locale = std::env::var("LANG")
            .ok()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "C".to_string());
        Self {
            session,
            usernames,
            prompt: Arc::new(IpcPromptClient::new_for_instance(
                &env.paths,
                Some(env.identity.instance()),
            )),
            helper_socket: PathBuf::from(&env.identity.service_names().polkit_helper_socket),
            prompt_timeout: PROMPT_TIMEOUT,
            helper_timeout: HELPER_TIMEOUT,
            locale,
        }
    }
}

/// Production Authority client over the system bus connection.
pub struct DbusAuthority {
    bus: Arc<BusConnection>,
    names: ServiceNames,
}

impl DbusAuthority {
    pub fn new(bus: Arc<BusConnection>, names: ServiceNames) -> Self {
        Self { bus, names }
    }

    fn subject_value(subject: &PolkitSubject) -> DbusValue {
        DbusValue::Struct(vec![
            DbusValue::String(subject.kind.clone()),
            DbusValue::Dict(vec![(
                DbusValue::String("session-id".to_string()),
                DbusValue::Variant(
                    "s".to_string(),
                    Box::new(DbusValue::String(subject.id.clone())),
                ),
            )]),
        ])
    }
}

impl AuthorityClient for DbusAuthority {
    fn register(
        &self,
        subject: &PolkitSubject,
        locale: &str,
        object_path: &str,
    ) -> Result<(), AuthorityError> {
        let body = vec![
            Self::subject_value(subject),
            DbusValue::String(locale.to_string()),
            DbusValue::String(object_path.to_string()),
        ];
        self.bus
            .call(
                BusCall {
                    destination: &self.names.polkit_authority_bus,
                    path: &self.names.polkit_authority_path,
                    interface: &self.names.polkit_authority_interface,
                    member: "RegisterAuthenticationAgent",
                    signature: "(sa{sv})ss",
                    body,
                },
                CALL_TIMEOUT,
            )
            .map(|_| ())
            .map_err(|error| AuthorityError(error.to_string()))
    }

    fn unregister(&self, subject: &PolkitSubject, object_path: &str) -> Result<(), AuthorityError> {
        let body = vec![
            Self::subject_value(subject),
            DbusValue::String(object_path.to_string()),
        ];
        self.bus
            .call(
                BusCall {
                    destination: &self.names.polkit_authority_bus,
                    path: &self.names.polkit_authority_path,
                    interface: &self.names.polkit_authority_interface,
                    member: "UnregisterAuthenticationAgent",
                    signature: "(sa{sv})s",
                    body,
                },
                CALL_TIMEOUT,
            )
            .map(|_| ())
            .map_err(|error| AuthorityError(error.to_string()))
    }
}

struct DbusBeginInvocation {
    invocation: MethodInvocation,
}

impl BeginInvocation for DbusBeginInvocation {
    fn respond(&self, outcome: AuthOutcome) {
        match outcome {
            AuthOutcome::Ok => {
                let _ = self.invocation.reply_ok();
            }
            other => {
                let name = other
                    .error_name()
                    .unwrap_or("org.freedesktop.PolicyKit1.Error.Failed");
                let _ = self.invocation.reply_error(name, other.error_message());
            }
        }
    }
}

struct AuthControl {
    helper_cancel: Arc<AtomicBool>,
    prompt: Mutex<Option<Arc<dyn PromptHandle>>>,
}

impl AuthControl {
    fn new() -> Self {
        Self {
            helper_cancel: Arc::new(AtomicBool::new(false)),
            prompt: Mutex::new(None),
        }
    }

    fn set_prompt(&self, handle: Arc<dyn PromptHandle>) {
        *self.prompt.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
    }

    fn kill_prompt(&self) {
        let handle = self.prompt.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(handle) = handle {
            handle.kill();
        }
    }

    fn cancel_helper(&self) {
        self.helper_cancel.store(true, Ordering::SeqCst);
    }
}

enum ServiceEvent {
    Bus(IncomingCall),
    PromptDone {
        cookie: String,
        outcome: PromptOutcome,
    },
    HelperDone {
        cookie: String,
        result: Result<HelperOutcome, HelperError>,
    },
    Stop,
}

struct AgentLoop {
    shared: Arc<AgentShared>,
    backends: AgentBackends,
    names: ServiceNames,
    engine: AuthEngine,
    controls: HashMap<String, Arc<AuthControl>>,
    event_tx: Sender<ServiceEvent>,
}

impl AgentLoop {
    fn handle_event(&mut self, event: ServiceEvent) {
        match event {
            ServiceEvent::Bus(call) => self.handle_bus_call(call),
            ServiceEvent::PromptDone { cookie, outcome } => {
                self.handle_prompt_done(cookie, outcome)
            }
            ServiceEvent::HelperDone { cookie, result } => self.handle_helper_done(cookie, result),
            ServiceEvent::Stop => {}
        }
    }

    fn handle_bus_call(&mut self, call: IncomingCall) {
        let message = &call.message;
        if message.msg_type != TYPE_METHOD_CALL {
            let _ = call
                .invocation
                .reply_error(DBUS_UNKNOWN_METHOD, "unsupported message type");
            return;
        }
        if message.header_string(HEADER_PATH) != Some(self.names.polkit_agent_path.as_str()) {
            let _ = call
                .invocation
                .reply_error(DBUS_UNKNOWN_OBJECT, "unknown authentication agent object");
            return;
        }
        if message.header_string(HEADER_INTERFACE) == Some(DBUS_INTROSPECTABLE)
            && message.header_string(HEADER_MEMBER) == Some("Introspect")
        {
            let _ = call.invocation.reply_return(
                "s",
                vec![DbusValue::String(AGENT_INTROSPECTION_XML.to_string())],
            );
            return;
        }
        if message.header_string(HEADER_INTERFACE) == Some(DBUS_PEER)
            && message.header_string(HEADER_MEMBER) == Some("Ping")
        {
            let _ = call.invocation.reply_ok();
            return;
        }
        if message.header_string(HEADER_INTERFACE)
            != Some(self.names.polkit_agent_interface.as_str())
        {
            let _ = call
                .invocation
                .reply_error(DBUS_UNKNOWN_METHOD, "unknown interface");
            return;
        }
        match message.header_string(HEADER_MEMBER) {
            Some("BeginAuthentication") => match BeginAuthentication::from_message(message) {
                Ok(begin) => self.handle_begin(begin, call.invocation),
                Err(error) => {
                    let _ = call.invocation.reply_error(DBUS_INVALID_ARGS, &error);
                }
            },
            Some("CancelAuthentication") => match parse_cancel_authentication(message) {
                Ok(cookie) => self.handle_cancel(&cookie, call.invocation),
                Err(error) => {
                    let _ = call.invocation.reply_error(DBUS_INVALID_ARGS, &error);
                }
            },
            Some(other) => {
                let _ = call
                    .invocation
                    .reply_error(DBUS_UNKNOWN_METHOD, &format!("Unknown method {other}"));
            }
            None => {
                let _ = call
                    .invocation
                    .reply_error(DBUS_UNKNOWN_METHOD, "missing method member");
            }
        }
    }

    fn handle_begin(&mut self, begin: BeginAuthentication, invocation: MethodInvocation) {
        let cookie = begin.cookie.clone();
        let uid = begin.unix_user_uid();
        let reply: Arc<dyn BeginInvocation> = Arc::new(DbusBeginInvocation { invocation });
        let decision = self.engine.begin(&cookie, uid, reply);
        if let Some(old_cookie) = &decision.superseded_cookie {
            self.shared.log.log(&format!(
                "concurrent BeginAuthentication (cookie {old_cookie}) - failing old prompt"
            ));
            self.cancel_control(old_cookie);
        }
        if decision.superseded_cookie.is_some() || decision.prompt.is_none() {
            self.backends.prompt.close();
        }
        if uid.is_none() {
            let kinds: Vec<&str> = begin.identities.iter().map(|i| i.kind.as_str()).collect();
            self.shared.log.log(&format!(
                "no unix-user identity in BeginAuthentication (kinds: {})",
                kinds.join(",")
            ));
        }
        if let Some(session) = decision.prompt {
            self.start_prompt(&begin, session);
        }
    }

    fn handle_cancel(&mut self, cookie: &str, invocation: MethodInvocation) {
        if let Some(cancelled) = self.engine.cancel(cookie) {
            self.shared
                .log
                .log(&format!("CancelAuthentication (cookie {cancelled})"));
            self.cancel_control(&cancelled);
            self.backends.prompt.close();
        }
        let _ = invocation.reply_ok();
    }

    fn start_prompt(&mut self, begin: &BeginAuthentication, session: PromptSession) {
        let control = Arc::new(AuthControl::new());
        self.controls
            .insert(session.cookie.clone(), control.clone());
        let request =
            PromptRequest::for_password(&begin.action_id, &begin.message, &begin.icon_name);
        match self.backends.prompt.open_input(&request) {
            Ok(handle) => {
                control.set_prompt(handle.clone());
                let cookie = session.cookie.clone();
                let timeout = self.backends.prompt_timeout;
                let tx = self.event_tx.clone();
                let fallback_tx = self.event_tx.clone();
                let spawned = thread::Builder::new()
                    .name(format!("polkit-prompt-{cookie}"))
                    .spawn(move || {
                        let outcome = handle.wait(timeout);
                        let _ = tx.send(ServiceEvent::PromptDone { cookie, outcome });
                    });
                if let Err(error) = spawned {
                    self.shared
                        .log
                        .log(&format!("prompt task failed to start: {error}"));
                    let _ = fallback_tx.send(ServiceEvent::PromptDone {
                        cookie: session.cookie,
                        outcome: PromptOutcome::Dismissed("prompt task unavailable".to_string()),
                    });
                }
            }
            Err(error) => {
                let _ = self.event_tx.send(ServiceEvent::PromptDone {
                    cookie: session.cookie,
                    outcome: PromptOutcome::Dismissed(error.to_string()),
                });
            }
        }
    }

    fn handle_prompt_done(&mut self, cookie: String, outcome: PromptOutcome) {
        let active = self.engine.active_cookie() == Some(cookie.as_str());
        match &outcome {
            PromptOutcome::Password(_) => {
                self.shared
                    .log
                    .log(&format!("prompt answered for cookie {cookie}"));
            }
            PromptOutcome::Dismissed(reason) => {
                self.shared.log.log(&format!(
                    "promptd returned {reason:?} for cookie {cookie} - failing auth"
                ));
            }
            PromptOutcome::TimedOut => {
                self.shared.log.log(&format!(
                    "prompt timed out for cookie {cookie} - failing auth"
                ));
                if active {
                    if let Some(control) = self.controls.get(&cookie) {
                        control.kill_prompt();
                    }
                    self.backends.prompt.close();
                }
            }
        }
        match self.engine.prompt_finished(&cookie, &outcome) {
            PromptStep::Ignore => {}
            PromptStep::StartHelper {
                cookie,
                uid,
                password,
            } => self.start_helper(cookie, uid, password),
        }
    }

    fn start_helper(&mut self, cookie: String, uid: u32, password: String) {
        let control = self
            .controls
            .entry(cookie.clone())
            .or_insert_with(|| Arc::new(AuthControl::new()))
            .clone();
        let cancel = control.helper_cancel.clone();
        let usernames = self.backends.usernames.clone();
        let socket = self.backends.helper_socket.clone();
        let timeout = self.backends.helper_timeout;
        let tx = self.event_tx.clone();
        let fallback_tx = self.event_tx.clone();
        let log = self.shared.log.clone();
        let cookie_thread = cookie.clone();
        let spawned = thread::Builder::new()
            .name(format!("polkit-helper-{cookie}"))
            .spawn(move || {
                let result = resolve_and_converse(
                    usernames.as_ref(),
                    socket.as_path(),
                    uid,
                    &cookie_thread,
                    &password,
                    timeout,
                    &cancel,
                );
                let _ = tx.send(ServiceEvent::HelperDone {
                    cookie: cookie_thread,
                    result,
                });
            });
        if let Err(error) = spawned {
            log.log(&format!("helper task failed to start: {error}"));
            let _ = fallback_tx.send(ServiceEvent::HelperDone {
                cookie,
                result: Err(HelperError::Io("helper task unavailable".to_string())),
            });
        }
    }

    fn handle_helper_done(&mut self, cookie: String, result: Result<HelperOutcome, HelperError>) {
        match &result {
            Ok(HelperOutcome::Success) => self.shared.log.log(&format!(
                "helper conversation done (cookie {cookie}, SUCCESS)"
            )),
            Ok(HelperOutcome::Failure) => self.shared.log.log(&format!(
                "helper conversation done (cookie {cookie}, FAILURE)"
            )),
            Ok(HelperOutcome::Timeout) => self
                .shared
                .log
                .log(&format!("helper conversation timed out (cookie {cookie})")),
            Ok(HelperOutcome::Cancelled) => self.shared.log.log(&format!(
                "helper conversation done (cookie {cookie}, CANCELLED)"
            )),
            Err(error) => self.shared.log.log(&format!(
                "helper conversation failed (cookie {cookie}): {error}"
            )),
        }
        self.controls.remove(&cookie);
        let _ = self.engine.helper_finished(&cookie, &result);
    }

    fn cancel_control(&mut self, cookie: &str) {
        if let Some(control) = self.controls.remove(cookie) {
            control.cancel_helper();
            control.kill_prompt();
        }
    }

    fn cleanup(&mut self) {
        if let Some(cookie) = self.engine.active_cookie().map(str::to_string) {
            let _ = self.engine.cancel(&cookie);
            self.cancel_control(&cookie);
            self.backends.prompt.close();
        }
    }
}

fn resolve_and_converse(
    usernames: &dyn UserNameResolver,
    socket: &Path,
    uid: u32,
    cookie: &str,
    password: &str,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<HelperOutcome, HelperError> {
    if cancel.load(Ordering::SeqCst) {
        return Ok(HelperOutcome::Cancelled);
    }
    let Some(user) = usernames.username_for_uid(uid) else {
        return Err(HelperError::UserUnresolved(uid));
    };
    helper::run_at(socket, &user, cookie, password, timeout, cancel)
}

fn run_agent_loop(
    shared: Arc<AgentShared>,
    backends: AgentBackends,
    names: ServiceNames,
    events: Receiver<ServiceEvent>,
    event_tx: Sender<ServiceEvent>,
) {
    let mut agent = AgentLoop {
        engine: AuthEngine::new(shared.clone()),
        shared,
        backends,
        names,
        controls: HashMap::new(),
        event_tx,
    };
    while let Ok(event) = events.recv() {
        if matches!(event, ServiceEvent::Stop) {
            break;
        }
        agent.handle_event(event);
    }
    agent.cleanup();
}

/// Running agent loop and D-Bus connection.
pub struct AgentRuntime {
    event_tx: Sender<ServiceEvent>,
    bus: Arc<BusConnection>,
    agent: Mutex<Option<JoinHandle<()>>>,
    bridge: Mutex<Option<JoinHandle<()>>>,
}

impl AgentRuntime {
    /// Start the loop that answers incoming agent method calls.
    pub fn start(
        shared: Arc<AgentShared>,
        backends: AgentBackends,
        names: ServiceNames,
        bus: Arc<BusConnection>,
        incoming: Receiver<IncomingCall>,
    ) -> Result<Self, AgentError> {
        let (event_tx, event_rx) = mpsc::channel();
        let loop_tx = event_tx.clone();
        let agent = thread::Builder::new()
            .name("polkit-agent".to_string())
            .spawn(move || run_agent_loop(shared, backends, names, event_rx, loop_tx))
            .map_err(|error| AgentError::Service(format!("agent thread failed: {error}")))?;
        let bridge_tx = event_tx.clone();
        let bridge = thread::Builder::new()
            .name("polkit-bus-dispatch".to_string())
            .spawn(move || {
                for call in incoming {
                    if bridge_tx.send(ServiceEvent::Bus(call)).is_err() {
                        break;
                    }
                }
            });
        let bridge = match bridge {
            Ok(handle) => handle,
            Err(error) => {
                let _ = event_tx.send(ServiceEvent::Stop);
                let _ = agent.join();
                return Err(AgentError::Service(format!(
                    "bus dispatch thread failed: {error}"
                )));
            }
        };
        Ok(Self {
            event_tx,
            bus,
            agent: Mutex::new(Some(agent)),
            bridge: Mutex::new(Some(bridge)),
        })
    }

    /// Stop the agent loop and close the bus connection.
    pub fn shutdown(&mut self) {
        let _ = self.event_tx.send(ServiceEvent::Stop);
        self.bus.shutdown();
        let bridge = self.bridge.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(bridge) = bridge {
            let _ = bridge.join();
        }
        let agent = self.agent.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(agent) = agent {
            let _ = agent.join();
        }
    }
}

impl Drop for AgentRuntime {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Resolve the session subject and register it on the authority with one
/// retry.
pub fn register_with_retry(
    shared: &AgentShared,
    names: &ServiceNames,
    logger: &AgentLog,
) -> Result<String, AgentError> {
    let (authority, subject, locale) = {
        let authority = shared
            .authority
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or(AgentError::NotReady)?;
        let state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        let subject = state.subject.clone().ok_or(AgentError::NotReady)?;
        let locale = state.locale.clone().unwrap_or_else(|| "C".to_string());
        (authority, subject, locale)
    };
    let path = names.polkit_agent_path.as_str();
    if let Err(first) = authority.register(&subject, &locale, path) {
        logger.log(&format!("register failed ({first}) - retrying once"));
        authority
            .register(&subject, &locale, path)
            .map_err(|error| AgentError::Authority(error.to_string()))?;
    }
    let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
    state.registered = true;
    Ok(subject.id)
}

/// Unregister the agent subject from the authority.
pub fn unregister_agent(shared: &AgentShared, names: &ServiceNames) -> Result<(), AgentError> {
    let authority = shared
        .authority
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let Some(authority) = authority else {
        return Ok(());
    };
    let subject = {
        let state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        state.subject.clone()
    };
    let Some(subject) = subject else {
        return Ok(());
    };
    authority
        .unregister(&subject, names.polkit_agent_path.as_str())
        .map_err(|error| AgentError::Authority(error.to_string()))?;
    shared
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .registered = false;
    Ok(())
}

/// Resolve and prepare the subject session from the backends.
pub fn prepare_session(shared: &AgentShared, backends: &AgentBackends) -> Option<String> {
    match resolve_session(backends.session.as_ref()) {
        Some(session_id) => {
            shared
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .prepare(&session_id, &backends.locale);
            Some(session_id)
        }
        None => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;

    struct FakeAuthority {
        failures: StdMutex<usize>,
        calls: StdMutex<Vec<String>>,
    }

    impl FakeAuthority {
        fn new(failures: usize) -> Arc<Self> {
            Arc::new(Self {
                failures: StdMutex::new(failures),
                calls: StdMutex::new(Vec::new()),
            })
        }
    }

    impl AuthorityClient for FakeAuthority {
        fn register(
            &self,
            subject: &PolkitSubject,
            locale: &str,
            object_path: &str,
        ) -> Result<(), AuthorityError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("register:{subject:?}:{locale}:{object_path}"));
            let mut failures = self.failures.lock().unwrap();
            if *failures > 0 {
                *failures -= 1;
                return Err(AuthorityError("authority unavailable".to_string()));
            }
            Ok(())
        }

        fn unregister(
            &self,
            subject: &PolkitSubject,
            object_path: &str,
        ) -> Result<(), AuthorityError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("unregister:{subject:?}:{object_path}"));
            Ok(())
        }
    }

    struct NoSession;

    impl SessionQuery for NoSession {
        fn own_session(&self) -> Option<String> {
            None
        }

        fn current_user(&self) -> Option<String> {
            None
        }

        fn display_session(&self, _user: &str) -> Option<String> {
            None
        }
    }

    struct FixedSession;

    impl SessionQuery for FixedSession {
        fn own_session(&self) -> Option<String> {
            Some("7".to_string())
        }

        fn current_user(&self) -> Option<String> {
            None
        }

        fn display_session(&self, _user: &str) -> Option<String> {
            None
        }
    }

    struct NoUsers;

    impl UserNameResolver for NoUsers {
        fn username_for_uid(&self, _uid: u32) -> Option<String> {
            None
        }
    }

    struct NoPrompt;

    impl PromptClient for NoPrompt {
        fn open_input(
            &self,
            _request: &PromptRequest,
        ) -> Result<Arc<dyn PromptHandle>, crate::prompt::PromptError> {
            Err(crate::prompt::PromptError::Unavailable("none".to_string()))
        }

        fn close(&self) {}
    }

    fn names() -> ServiceNames {
        ServiceNames::production()
    }

    fn backends(session: Arc<dyn SessionQuery>) -> AgentBackends {
        AgentBackends {
            session,
            usernames: Arc::new(NoUsers),
            prompt: Arc::new(NoPrompt),
            helper_socket: PathBuf::from("/tmp/unused-helper.socket"),
            prompt_timeout: Duration::from_millis(50),
            helper_timeout: Duration::from_millis(50),
            locale: "en_CA.UTF-8".to_string(),
        }
    }

    #[test]
    fn register_retries_once_and_updates_state() {
        let shared = AgentShared::new();
        {
            let mut state = shared.state.lock().unwrap();
            state.bus_connected = true;
            state.prepare("7", "en_CA.UTF-8");
        }
        let authority = FakeAuthority::new(1);
        *shared.authority.lock().unwrap() = Some(authority.clone());
        let logger = AgentLog::disabled();
        let id = register_with_retry(&shared, &names(), &logger).unwrap();
        assert_eq!(id, "7");
        assert_eq!(authority.calls.lock().unwrap().len(), 2);
        let state = shared.snapshot();
        assert!(state.registered);
        assert_eq!(state.subject_text().as_deref(), Some("unix-session:7"));
        assert_eq!(state.locale.as_deref(), Some("en_CA.UTF-8"));

        let failing = FakeAuthority::new(5);
        *shared.authority.lock().unwrap() = Some(failing.clone());
        let error = register_with_retry(&shared, &names(), &logger).unwrap_err();
        assert!(matches!(error, AgentError::Authority(_)));
        assert_eq!(failing.calls.lock().unwrap().len(), 2);
    }

    #[test]
    fn register_and_unregister_report_not_ready_without_authority() {
        let shared = AgentShared::new();
        let logger = AgentLog::disabled();
        assert_eq!(
            register_with_retry(&shared, &names(), &logger).unwrap_err(),
            AgentError::NotReady
        );
        unregister_agent(&shared, &names()).unwrap();
        let authority = FakeAuthority::new(0);
        *shared.authority.lock().unwrap() = Some(authority.clone());
        shared.state.lock().unwrap().prepare("9", "C");
        assert_eq!(
            register_with_retry(&shared, &names(), &logger).unwrap(),
            "9"
        );
        unregister_agent(&shared, &names()).unwrap();
        assert!(!shared.snapshot().registered);
    }

    #[test]
    fn prepare_session_sets_subject_from_resolved_session() {
        let shared = AgentShared::new();
        let session = backends(Arc::new(FixedSession));
        assert_eq!(prepare_session(&shared, &session).as_deref(), Some("7"));
        let state = shared.snapshot();
        assert_eq!(state.subject_text().as_deref(), Some("unix-session:7"));
        assert_eq!(state.locale.as_deref(), Some("en_CA.UTF-8"));
        assert!(!state.registered);

        let shared = AgentShared::new();
        let session = backends(Arc::new(NoSession));
        assert_eq!(prepare_session(&shared, &session), None);
        assert!(shared.snapshot().subject.is_none());
    }

    #[test]
    fn subject_value_uses_unix_session_detail() {
        let subject = PolkitSubject::unix_session("12");
        let value = DbusAuthority::subject_value(&subject);
        let DbusValue::Struct(parts) = value else {
            panic!("subject struct");
        };
        assert_eq!(parts[0], DbusValue::String("unix-session".to_string()));
        let DbusValue::Dict(entries) = &parts[1] else {
            panic!("subject details");
        };
        assert_eq!(entries[0].0, DbusValue::String("session-id".to_string()));
        let DbusValue::Variant(_, session) = &entries[0].1 else {
            panic!("subject detail variant");
        };
        assert_eq!(**session, DbusValue::String("12".to_string()));
    }

    struct RecordingInvocation {
        outcomes: StdMutex<Vec<AuthOutcome>>,
    }

    impl RecordingInvocation {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                outcomes: StdMutex::new(Vec::new()),
            })
        }

        fn outcomes(&self) -> Vec<AuthOutcome> {
            self.outcomes.lock().unwrap().clone()
        }
    }

    impl BeginInvocation for RecordingInvocation {
        fn respond(&self, outcome: AuthOutcome) {
            self.outcomes.lock().unwrap().push(outcome);
        }
    }

    struct FixedUser(String);

    impl UserNameResolver for FixedUser {
        fn username_for_uid(&self, _uid: u32) -> Option<String> {
            Some(self.0.clone())
        }
    }

    static SERVICE_COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    fn temp_dir(name: &str) -> PathBuf {
        let n = SERVICE_COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "tinshell-polkit-service-{}-{n}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn loop_with(
        dir: &Path,
        helper_socket: PathBuf,
    ) -> (AgentLoop, Receiver<ServiceEvent>, Arc<AgentShared>) {
        let log = AgentLog::file(dir.join("polkit.log"));
        let shared = Arc::new(AgentShared::with_log(log));
        let backends = AgentBackends {
            session: Arc::new(FixedSession),
            usernames: Arc::new(FixedUser("alice".to_string())),
            prompt: Arc::new(NoPrompt),
            helper_socket,
            prompt_timeout: Duration::from_millis(200),
            helper_timeout: Duration::from_secs(2),
            locale: "en_CA.UTF-8".to_string(),
        };
        let (event_tx, event_rx) = mpsc::channel();
        let agent = AgentLoop {
            engine: AuthEngine::new(shared.clone()),
            shared: shared.clone(),
            backends,
            names: names(),
            controls: HashMap::new(),
            event_tx,
        };
        (agent, event_rx, shared)
    }

    fn helper_server(
        socket: &Path,
        password: &'static str,
        success: bool,
    ) -> thread::JoinHandle<()> {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::os::unix::net::UnixListener::bind(socket).unwrap();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut user = String::new();
            let mut cookie = String::new();
            reader.read_line(&mut user).unwrap();
            reader.read_line(&mut cookie).unwrap();
            stream
                .write_all(b"PAM_PROMPT_ECHO_OFF Password: \n")
                .unwrap();
            let mut answer = String::new();
            reader.read_line(&mut answer).unwrap();
            assert_eq!(answer.trim_end_matches('\n'), password);
            if success {
                stream.write_all(b"SUCCESS\n").unwrap();
            } else {
                stream.write_all(b"FAILURE\n").unwrap();
            }
            let mut remaining = Vec::new();
            let _ = reader.read_to_end(&mut remaining);
        })
    }

    fn drain_helper_event(agent: &mut AgentLoop, events: &Receiver<ServiceEvent>, cookie: &str) {
        let event = events.recv_timeout(Duration::from_secs(3)).unwrap();
        match &event {
            ServiceEvent::HelperDone {
                cookie: event_cookie,
                result,
            } => {
                assert_eq!(event_cookie, cookie);
                assert!(result.is_ok());
            }
            _ => panic!("expected helper event"),
        }
        agent.handle_event(event);
    }

    struct CountingPrompt {
        closes: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl PromptClient for CountingPrompt {
        fn open_input(
            &self,
            _request: &PromptRequest,
        ) -> Result<Arc<dyn PromptHandle>, crate::prompt::PromptError> {
            Err(crate::prompt::PromptError::Unavailable("none".to_string()))
        }

        fn close(&self) {
            self.closes.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn stale_prompt_timeout_does_not_close_the_newer_prompt() {
        let dir = temp_dir("stale-timeout");
        let (mut agent, _events, _shared) = loop_with(&dir, PathBuf::from("/tmp/unused"));
        let closes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        agent.backends.prompt = Arc::new(CountingPrompt {
            closes: closes.clone(),
        });
        let old = RecordingInvocation::new();
        agent.engine.begin("old", Some(1000), old.clone());
        let new = RecordingInvocation::new();
        agent.engine.begin("new", Some(1000), new.clone());
        assert_eq!(old.outcomes(), vec![AuthOutcome::Cancelled]);
        agent.handle_prompt_done("old".to_string(), PromptOutcome::TimedOut);
        assert_eq!(closes.load(Ordering::SeqCst), 0);
        assert_eq!(agent.engine.active_cookie(), Some("new"));
        assert!(new.outcomes().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn agent_loop_runs_helper_and_logs_outcome_without_password() {
        let dir = temp_dir("success");
        let socket = dir.join("helper.socket");
        let server = helper_server(&socket, "s3cret-fixture", true);
        let (mut agent, events, shared) = loop_with(&dir, socket.clone());
        let invocation = RecordingInvocation::new();
        let decision = agent
            .engine
            .begin("cookie-ok", Some(1000), invocation.clone());
        assert!(decision.prompt.is_some());
        agent.handle_prompt_done(
            "cookie-ok".to_string(),
            PromptOutcome::Password("s3cret-fixture".to_string()),
        );
        drain_helper_event(&mut agent, &events, "cookie-ok");
        server.join().unwrap();
        assert_eq!(invocation.outcomes(), vec![AuthOutcome::Ok]);
        assert!(shared.snapshot().active_cookie.is_none());
        let log = std::fs::read_to_string(dir.join("polkit.log")).unwrap();
        assert!(log.contains("cookie-ok"));
        assert!(log.contains("SUCCESS"));
        assert!(!log.contains("s3cret-fixture"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn agent_loop_maps_helper_failure_to_failed_and_hides_password() {
        let dir = temp_dir("failure");
        let socket = dir.join("helper.socket");
        let server = helper_server(&socket, "bad-fixture", false);
        let (mut agent, events, shared) = loop_with(&dir, socket);
        let invocation = RecordingInvocation::new();
        agent
            .engine
            .begin("cookie-fail", Some(1000), invocation.clone());
        agent.handle_prompt_done(
            "cookie-fail".to_string(),
            PromptOutcome::Password("bad-fixture".to_string()),
        );
        drain_helper_event(&mut agent, &events, "cookie-fail");
        server.join().unwrap();
        assert_eq!(invocation.outcomes(), vec![AuthOutcome::Failed]);
        assert!(shared.snapshot().active_cookie.is_none());
        let log = std::fs::read_to_string(dir.join("polkit.log")).unwrap();
        assert!(log.contains("FAILURE"));
        assert!(!log.contains("bad-fixture"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_and_converse_reports_missing_user_and_cancellation() {
        let cancel = AtomicBool::new(false);
        let error = resolve_and_converse(
            &NoUsers,
            Path::new("/tmp/unused-helper.socket"),
            1000,
            "cookie",
            "pw",
            Duration::from_millis(10),
            &cancel,
        )
        .unwrap_err();
        assert_eq!(error, HelperError::UserUnresolved(1000));

        cancel.store(true, Ordering::SeqCst);
        let outcome = resolve_and_converse(
            &NoUsers,
            Path::new("/tmp/unused-helper.socket"),
            1000,
            "cookie",
            "pw",
            Duration::from_millis(10),
            &cancel,
        )
        .unwrap();
        assert_eq!(outcome, HelperOutcome::Cancelled);
    }

    struct PrivateBus {
        child: std::process::Child,
        dir: PathBuf,
        address: String,
    }

    impl PrivateBus {
        fn start(name: &str) -> Self {
            use std::sync::atomic::{AtomicU32, Ordering};
            static COUNTER: AtomicU32 = AtomicU32::new(1);
            let base = std::env::temp_dir().join(format!("tinshell-polkit-{}", std::process::id()));
            let dir = base.join(format!("{}-{name}", COUNTER.fetch_add(1, Ordering::SeqCst)));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let sock = dir.join("bus.sock");
            let address = format!("unix:path={}", sock.display());
            let stderr_path = dir.join("dbus.stderr");
            let stderr = std::fs::File::create(&stderr_path).unwrap();
            let mut child = std::process::Command::new("dbus-daemon")
                .args([
                    "--session",
                    "--nofork",
                    "--print-address=1",
                    "--nopidfile",
                    &format!("--address={address}"),
                ])
                .env_remove("DBUS_SESSION_BUS_ADDRESS")
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::from(stderr))
                .spawn()
                .expect("private dbus-daemon starts");
            let stdout = child.stdout.take().unwrap();
            let (sender, receiver) = mpsc::channel();
            thread::spawn(move || {
                use std::io::{BufRead, BufReader};
                let mut line = String::new();
                let _ = BufReader::new(stdout).read_line(&mut line);
                let _ = sender.send(line.trim().to_string());
            });
            let printed = receiver
                .recv_timeout(Duration::from_secs(15))
                .unwrap_or_default();
            if !printed.starts_with("unix:path=") {
                let _ = child.kill();
                let _ = child.wait();
                let detail = std::fs::read_to_string(&stderr_path).unwrap_or_default();
                let _ = std::fs::remove_dir_all(&dir);
                panic!(
                    "private dbus-daemon did not report an address (stderr: {})",
                    detail.trim()
                );
            }
            Self {
                child,
                dir,
                address: printed,
            }
        }
    }

    impl Drop for PrivateBus {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn authority_registration_round_trips_on_a_private_bus() {
        use tinshell_services::dbus::{
            DbusValue as SharedValue, HEADER_DESTINATION, HEADER_INTERFACE, HEADER_MEMBER,
            HEADER_PATH, HEADER_SENDER, Message as SharedMessage, NameOwner, SessionBus,
            TYPE_METHOD_CALL,
        };

        let bus = PrivateBus::start("authority");
        let quoted_address = bus.address.clone();
        let expected_path = names().polkit_agent_path.clone();
        let server_path = expected_path.clone();
        let (ready_tx, ready_rx) = mpsc::channel();
        let server = thread::spawn(move || {
            let mut session = SessionBus::connect_address(&quoted_address).unwrap();
            assert!(matches!(
                session.request_name(&names().polkit_authority_bus).unwrap(),
                NameOwner::PrimaryOwner | NameOwner::AlreadyOwner
            ));
            ready_tx.send(()).unwrap();
            for expected_member in [
                "RegisterAuthenticationAgent",
                "UnregisterAuthenticationAgent",
            ] {
                let deadline = std::time::Instant::now() + Duration::from_secs(3);
                let call = loop {
                    session.set_read_timeout(Duration::from_millis(100));
                    if let Some(message) = session.read_message().unwrap() {
                        break message;
                    }
                    assert!(std::time::Instant::now() < deadline, "no authority call");
                };
                assert_eq!(call.msg_type, TYPE_METHOD_CALL);
                assert_eq!(call.header_string(HEADER_MEMBER), Some(expected_member));
                assert_eq!(
                    call.header_string(HEADER_INTERFACE),
                    Some(names().polkit_authority_interface.as_str())
                );
                assert_eq!(
                    call.header_string(HEADER_PATH),
                    Some(names().polkit_authority_path.as_str())
                );
                let values = call.body_values().unwrap();
                let SharedValue::Struct(parts) = &values[0] else {
                    panic!("subject struct");
                };
                assert_eq!(parts[0], SharedValue::String("unix-session".into()));
                let SharedValue::Dict(entries) = &parts[1] else {
                    panic!("subject details");
                };
                let SharedValue::Variant(_, session_id) = &entries[0].1 else {
                    panic!("session id variant");
                };
                assert_eq!(**session_id, SharedValue::String("7".into()));
                if expected_member == "RegisterAuthenticationAgent" {
                    assert_eq!(call.body_signature, "(sa{sv})ss");
                    assert_eq!(values[1], SharedValue::String("en_CA.UTF-8".into()));
                    assert_eq!(values[2], SharedValue::String(server_path.clone()));
                } else {
                    assert_eq!(call.body_signature, "(sa{sv})s");
                    assert_eq!(values[1], SharedValue::String(server_path.clone()));
                }
                let mut reply = SharedMessage::method_return(1, call.serial, "", &[]).unwrap();
                if let Some(sender) = call.header_string(HEADER_SENDER) {
                    reply = reply
                        .set_header(HEADER_DESTINATION, SharedValue::String(sender.to_string()));
                }
                session.write_message(&reply).unwrap();
            }
        });
        ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let (connection, _incoming) = BusConnection::connect_address(&bus.address).unwrap();
        let authority = DbusAuthority::new(Arc::new(connection), names());
        let subject = PolkitSubject::unix_session("7");
        authority
            .register(&subject, "en_CA.UTF-8", &expected_path)
            .unwrap();
        authority.unregister(&subject, &expected_path).unwrap();
        server.join().unwrap();
    }

    const FIXTURE_PASSWORD: &str = "fixture-password-not-a-credential";

    struct ImmediatePrompt {
        requests: StdMutex<Vec<PromptRequest>>,
    }

    struct ImmediateHandle;

    impl PromptHandle for ImmediateHandle {
        fn wait(&self, _timeout: Duration) -> PromptOutcome {
            PromptOutcome::Password(FIXTURE_PASSWORD.to_string())
        }

        fn kill(&self) {}
    }

    impl PromptClient for ImmediatePrompt {
        fn open_input(
            &self,
            request: &PromptRequest,
        ) -> Result<Arc<dyn PromptHandle>, crate::prompt::PromptError> {
            self.requests
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(request.clone());
            Ok(Arc::new(ImmediateHandle))
        }

        fn close(&self) {}
    }

    #[test]
    fn private_bus_holds_begin_reply_for_prompt_and_helper_outcomes() {
        use std::io::{BufRead, BufReader, Read, Write};
        use tinshell_services::dbus::{
            DbusValue as SharedValue, HEADER_DESTINATION, HEADER_ERROR_NAME, HEADER_INTERFACE,
            HEADER_MEMBER, HEADER_REPLY_SERIAL, HEADER_SENDER, Message as SharedMessage, NameOwner,
            SessionBus, TYPE_ERROR, TYPE_METHOD_RETURN,
        };

        let bus = PrivateBus::start("held-e2e");
        let address = bus.address.clone();
        let names = names();
        let (ready_tx, ready_rx) = mpsc::channel();
        let (begin_tx, begin_rx) = mpsc::channel::<(String, u32)>();
        let (reply_tx, reply_rx) = mpsc::channel::<(u32, SharedMessage)>();
        let authority_names = names.clone();
        let authority = thread::spawn(move || {
            let mut session = SessionBus::connect_address(&address).unwrap();
            assert!(matches!(
                session
                    .request_name(&authority_names.polkit_authority_bus)
                    .unwrap(),
                NameOwner::PrimaryOwner | NameOwner::AlreadyOwner
            ));
            ready_tx.send(()).unwrap();
            session.set_read_timeout(Duration::from_millis(100));
            let register = loop {
                match session.read_message().unwrap() {
                    Some(message) => break message,
                    None => continue,
                }
            };
            assert_eq!(
                register.header_string(HEADER_MEMBER),
                Some("RegisterAuthenticationAgent")
            );
            assert_eq!(
                register.header_string(HEADER_INTERFACE),
                Some(authority_names.polkit_authority_interface.as_str())
            );
            let sender = register.header_string(HEADER_SENDER).unwrap().to_string();
            let values = register.body_values().unwrap();
            let SharedValue::Struct(parts) = &values[0] else {
                panic!("subject struct");
            };
            assert_eq!(parts[0], SharedValue::String("unix-session".into()));
            let mut serial = 1000u32;
            let mut reply = SharedMessage::method_return(serial, register.serial, "", &[]).unwrap();
            reply = reply.set_header(HEADER_DESTINATION, SharedValue::String(sender.clone()));
            session.write_message(&reply).unwrap();
            loop {
                let (cookie, uid) = loop {
                    match begin_rx.try_recv() {
                        Ok(command) => break command,
                        Err(mpsc::TryRecvError::Empty) => {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(mpsc::TryRecvError::Disconnected) => return,
                    }
                };
                serial += 1;
                let body = vec![
                    SharedValue::String("org.example.action".into()),
                    SharedValue::String("Fixture message".into()),
                    SharedValue::String(String::new()),
                    SharedValue::Dict(Vec::new()),
                    SharedValue::String(cookie),
                    SharedValue::Array(vec![SharedValue::Struct(vec![
                        SharedValue::String("unix-user".into()),
                        SharedValue::Dict(vec![(
                            SharedValue::String("uid".into()),
                            SharedValue::Variant("u".into(), Box::new(SharedValue::UInt32(uid))),
                        )]),
                    ])]),
                ];
                let begin = SharedMessage::method_call(
                    serial,
                    &sender,
                    &authority_names.polkit_agent_path,
                    &authority_names.polkit_agent_interface,
                    "BeginAuthentication",
                    "sssa{ss}sa(sa{sv})",
                    &body,
                )
                .unwrap();
                let begin_serial = begin.serial;
                session.write_message(&begin).unwrap();
                let response = loop {
                    session.set_read_timeout(Duration::from_millis(100));
                    match session.read_message().unwrap() {
                        Some(message)
                            if matches!(message.msg_type, TYPE_METHOD_RETURN | TYPE_ERROR)
                                && message.header_u32(HEADER_REPLY_SERIAL)
                                    == Some(begin_serial) =>
                        {
                            break message;
                        }
                        _ => continue,
                    }
                };
                reply_tx.send((begin_serial, response)).unwrap();
            }
        });
        ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();

        let dir = temp_dir("held-e2e-loop");
        let helper_path = dir.join("helper.socket");
        let helper_listener = std::os::unix::net::UnixListener::bind(&helper_path).unwrap();
        let (helper_tx, helper_rx) = mpsc::channel::<String>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let helper = thread::spawn(move || {
            for (cookie, success) in [("cookie-bus", true), ("cookie-bus-fail", false)] {
                let (mut stream, _) = helper_listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut user = String::new();
                let mut got_cookie = String::new();
                reader.read_line(&mut user).unwrap();
                reader.read_line(&mut got_cookie).unwrap();
                assert_eq!(user.trim_end(), "alice");
                assert_eq!(got_cookie.trim_end(), cookie);
                stream
                    .write_all(b"PAM_PROMPT_ECHO_OFF Password: \n")
                    .unwrap();
                let mut password = String::new();
                reader.read_line(&mut password).unwrap();
                assert_eq!(password.trim_end(), FIXTURE_PASSWORD);
                helper_tx.send(format!("password:{cookie}")).unwrap();
                release_rx.recv_timeout(Duration::from_secs(3)).unwrap();
                let verdict = if success { b"SUCCESS\n" } else { b"FAILURE\n" };
                stream.write_all(verdict).unwrap();
                helper_tx.send(format!("done:{cookie}")).unwrap();
                let mut remaining = Vec::new();
                let _ = reader.read_to_end(&mut remaining);
            }
        });

        let log_path = dir.join("polkit.log");
        let shared = Arc::new(AgentShared::with_log(AgentLog::file(log_path.clone())));
        shared.state.lock().unwrap().prepare("7", "en_CA.UTF-8");
        let (connection, incoming) = BusConnection::connect_address(&bus.address).unwrap();
        let connection = Arc::new(connection);
        *shared.authority.lock().unwrap() = Some(Arc::new(DbusAuthority::new(
            connection.clone(),
            names.clone(),
        )));
        assert_eq!(
            register_with_retry(&shared, &names, &AgentLog::disabled()).unwrap(),
            "7"
        );
        let prompt = Arc::new(ImmediatePrompt {
            requests: StdMutex::new(Vec::new()),
        });
        let backends = AgentBackends {
            session: Arc::new(FixedSession),
            usernames: Arc::new(FixedUser("alice".to_string())),
            prompt: prompt.clone(),
            helper_socket: helper_path,
            prompt_timeout: Duration::from_secs(2),
            helper_timeout: Duration::from_secs(2),
            locale: "en_CA.UTF-8".to_string(),
        };
        let mut runtime = AgentRuntime::start(
            shared.clone(),
            backends,
            names.clone(),
            connection.clone(),
            incoming,
        )
        .unwrap();

        begin_tx.send(("cookie-bus".to_string(), 1000)).unwrap();
        assert_eq!(
            helper_rx.recv_timeout(Duration::from_secs(3)).unwrap(),
            "password:cookie-bus"
        );
        thread::sleep(Duration::from_millis(120));
        assert!(
            reply_rx.try_recv().is_err(),
            "BeginAuthentication replied before PAM outcome"
        );
        let requests = prompt.requests.lock().unwrap().clone();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].mode, "masked");
        assert_eq!(requests[0].title, "Authentication required");
        assert_eq!(requests[0].body, "Fixture message");
        assert_eq!(requests[0].placeholder, "Password");
        release_tx.send(()).unwrap();
        assert_eq!(
            helper_rx.recv_timeout(Duration::from_secs(3)).unwrap(),
            "done:cookie-bus"
        );
        let (serial, response) = reply_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(response.msg_type, TYPE_METHOD_RETURN);
        assert_eq!(response.header_u32(HEADER_REPLY_SERIAL), Some(serial));
        assert_eq!(response.header_string(HEADER_ERROR_NAME), None);

        begin_tx
            .send(("cookie-bus-fail".to_string(), 1000))
            .unwrap();
        assert_eq!(
            helper_rx.recv_timeout(Duration::from_secs(3)).unwrap(),
            "password:cookie-bus-fail"
        );
        thread::sleep(Duration::from_millis(120));
        assert!(
            reply_rx.try_recv().is_err(),
            "BeginAuthentication replied before PAM failure"
        );
        release_tx.send(()).unwrap();
        assert_eq!(
            helper_rx.recv_timeout(Duration::from_secs(3)).unwrap(),
            "done:cookie-bus-fail"
        );
        let (serial, response) = reply_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(response.msg_type, TYPE_ERROR);
        assert_eq!(response.header_u32(HEADER_REPLY_SERIAL), Some(serial));
        assert_eq!(
            response.header_string(HEADER_ERROR_NAME),
            Some("org.freedesktop.PolicyKit1.Error.Failed")
        );

        runtime.shutdown();
        drop(begin_tx);
        drop(connection);
        authority.join().unwrap();
        helper.join().unwrap();
        let log = std::fs::read_to_string(&log_path).unwrap();
        assert!(log.contains("cookie-bus"));
        assert!(log.contains("SUCCESS"));
        assert!(log.contains("FAILURE"));
        assert!(!log.contains(FIXTURE_PASSWORD));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
