//! Polkit app state, host hooks and mount entry.

use std::sync::Arc;

use cairo::ImageSurface;
use tinshell_app::{
    AppEnv, AppError, CommandRegistry, Service, ServiceError, ServiceHooks, WindowApplication,
    WindowBinding, WindowEvent,
};
use tinshell_paths::Deployment;
use tinshell_services::ServiceNames;

use crate::agent::{AgentError, AgentShared, AgentState, AuthorityClient};
use crate::commands;
use crate::dbus::bus::BusConnection;
use crate::log::AgentLog;
use crate::service::{
    AgentBackends, AgentRuntime, DbusAuthority, prepare_session, register_with_retry,
    unregister_agent,
};

/// Hosts may start this app on first request instead of on mount.
pub const LAZY_START: bool = false;

/// Interval before a failed agent connection is retried.
pub const RETRY_INTERVAL_MS: u64 = 5_000;

/// One polkit agent instance.
pub struct PolkitApp {
    pub env: AppEnv,
    pub names: ServiceNames,
    shared: Arc<AgentShared>,
    backends: AgentBackends,
    authority_override: Option<Arc<dyn AuthorityClient>>,
    runtime: Option<AgentRuntime>,
    started: bool,
    startup_error: Option<String>,
    clock_ms: u64,
    next_retry_ms: Option<u64>,
}

impl PolkitApp {
    /// Mount the polkit app with production backends. No bus or system
    /// command runs until the host attaches the service.
    pub fn mount(env: AppEnv, args: &[String]) -> Result<Self, AppError> {
        let backends = AgentBackends::production(&env);
        Self::mount_with_backends(env, args, backends)
    }

    /// Mount with explicit backends for tests and custom hosts.
    pub fn mount_with_backends(
        env: AppEnv,
        args: &[String],
        backends: AgentBackends,
    ) -> Result<Self, AppError> {
        Self::build(env, args, backends, None)
    }

    /// Mount with an injected authority client, used by tests and hosts that
    /// own the bus connection.
    pub fn mount_with_authority(
        env: AppEnv,
        args: &[String],
        backends: AgentBackends,
        authority: Arc<dyn AuthorityClient>,
    ) -> Result<Self, AppError> {
        Self::build(env, args, backends, Some(authority))
    }

    fn build(
        env: AppEnv,
        args: &[String],
        backends: AgentBackends,
        authority_override: Option<Arc<dyn AuthorityClient>>,
    ) -> Result<Self, AppError> {
        if !args.is_empty() {
            return Err(AppError::Config(format!(
                "polkit accepts no startup arguments: {}",
                args.join(" ")
            )));
        }
        let names = env.identity.service_names().clone();
        let log = AgentLog::file(env.paths.debug_log_path("polkit"));
        let shared = Arc::new(AgentShared::with_log(log));
        Ok(Self {
            env,
            names,
            shared,
            backends,
            authority_override,
            runtime: None,
            started: false,
            startup_error: None,
            clock_ms: 0,
            next_retry_ms: None,
        })
    }

    pub fn register_commands(&mut self) -> CommandRegistry<Self> {
        let mut registry = CommandRegistry::new("polkit");
        commands::register(&mut registry);
        registry
    }

    pub fn state(&self) -> AgentState {
        self.shared.snapshot()
    }

    /// True when the agent has a bus connection or injected authority.
    pub fn is_started(&self) -> bool {
        self.started
    }

    /// Last startup error, cleared on a later successful start.
    pub fn startup_error(&self) -> Option<&str> {
        self.startup_error.as_deref()
    }

    /// Next loop deadline in monotonic milliseconds.
    pub fn next_deadline_ms(&self) -> Option<u64> {
        self.next_retry_ms
    }

    /// Connect the system bus, start the agent loop and register the agent.
    pub fn start_agent(&mut self) -> Result<(), AgentError> {
        if self.started {
            return Ok(());
        }
        if let Some(authority) = self.authority_override.clone() {
            self.install_authority(authority);
            self.started = true;
            self.startup_error = None;
            self.next_retry_ms = None;
            self.finish_startup();
            return Ok(());
        }
        if !system_bus_allowed(self.env.paths.deployment, &|key| std::env::var(key).ok()) {
            self.shared
                .log
                .log("development instance refuses live system bus registration");
            return Err(AgentError::DevelopmentBusDenied);
        }
        let (bus, incoming) = match BusConnection::connect_system() {
            Ok(connection) => connection,
            Err(error) => {
                self.shared
                    .log
                    .log(&format!("system bus failed: {error} - agent disabled"));
                return Err(AgentError::Bus(error.to_string()));
            }
        };
        let bus = Arc::new(bus);
        let runtime = AgentRuntime::start(
            self.shared.clone(),
            self.backends.clone(),
            self.names.clone(),
            bus.clone(),
            incoming,
        )?;
        self.runtime = Some(runtime);
        self.started = true;
        self.startup_error = None;
        self.next_retry_ms = None;
        self.shared
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .bus_connected = true;
        let authority: Arc<dyn AuthorityClient> =
            Arc::new(DbusAuthority::new(bus, self.names.clone()));
        *self
            .shared
            .authority
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(authority);
        self.shared.log.log(&format!(
            "agent object exported at {}",
            self.names.polkit_agent_path
        ));
        self.finish_startup();
        Ok(())
    }

    /// Start with an injected authority client when the caller owns the bus.
    pub fn start_with_authority(
        &mut self,
        authority: Arc<dyn AuthorityClient>,
    ) -> Result<(), AgentError> {
        self.authority_override = Some(authority.clone());
        self.install_authority(authority);
        self.started = true;
        self.startup_error = None;
        self.next_retry_ms = None;
        self.finish_startup();
        Ok(())
    }

    fn install_authority(&mut self, authority: Arc<dyn AuthorityClient>) {
        *self
            .shared
            .authority
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(authority);
        self.shared
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .bus_connected = true;
    }

    fn finish_startup(&mut self) {
        let locale = self.backends.locale.clone();
        match prepare_session(&self.shared, &self.backends) {
            Some(session_id) => {
                let log = self.shared.log.clone();
                match register_with_retry(&self.shared, &self.names, &log) {
                    Ok(_) => log.log(&format!(
                        "registered with polkitd (subject=unix-session:{session_id}, locale={locale})"
                    )),
                    Err(error) => log.log(&format!("registration failed: {error}")),
                }
            }
            None => {
                self.shared
                    .log
                    .log("could not resolve a valid session id - agent NOT registered");
            }
        }
    }

    pub fn register_agent(&self) -> Result<String, AgentError> {
        let log = self.shared.log.clone();
        register_with_retry(&self.shared, &self.names, &log)
    }

    pub fn unregister_agent(&self) -> Result<(), AgentError> {
        unregister_agent(&self.shared, &self.names)
    }

    pub fn stop_agent(&mut self) {
        if let Some(mut runtime) = self.runtime.take() {
            runtime.shutdown();
        }
        self.started = false;
        self.next_retry_ms = None;
    }

    fn try_start(&mut self, now_ms: u64) -> Result<(), AgentError> {
        match self.start_agent() {
            Ok(()) => Ok(()),
            Err(error) => {
                self.startup_error = Some(error.to_string());
                self.next_retry_ms = Some(now_ms + RETRY_INTERVAL_MS);
                Err(error)
            }
        }
    }

    fn poll_lifecycle(&mut self) {
        if !self.started && self.next_retry_ms.is_some_and(|at| self.clock_ms >= at) {
            let _ = self.try_start(self.clock_ms);
        }
    }

    fn tick_service(&mut self, now_ms: u64) {
        self.clock_ms = now_ms;
        if !self.started && self.next_retry_ms.is_none_or(|at| now_ms >= at) {
            let _ = self.try_start(now_ms);
        }
    }

    /// Wrap the app in the shared service loop with agent startup attached.
    pub fn service(mut self) -> Result<Service<Self>, ServiceError> {
        let registry = self.register_commands();
        let mut service = Service::new(self, registry)?;
        let _ = attach_service(&mut service);
        Ok(service)
    }

    pub(crate) fn lock_state(&self) -> std::sync::MutexGuard<'_, AgentState> {
        self.shared
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Attach agent startup and retry scheduling to the shared service loop.
/// Hooks install before the startup attempt so a failed connection retries on
/// the loop deadline.
pub fn attach_service(service: &mut Service<PolkitApp>) -> Result<(), AgentError> {
    let now_ms = service.runtime.now_ms();
    service.state.clock_ms = now_ms;
    let started = service.state.try_start(now_ms);
    service.set_hooks(
        ServiceHooks::new()
            .with_poll(|app: &mut PolkitApp| app.poll_lifecycle())
            .with_deadline(|app: &PolkitApp| app.next_deadline_ms())
            .with_tick(|app: &mut PolkitApp, now_ms| app.tick_service(now_ms)),
    );
    started
}

impl WindowApplication for PolkitApp {
    // Password prompts are promptd's window, selected by the promptd rule.
    fn window_bindings(&self) -> Vec<WindowBinding> {
        Vec::new()
    }

    fn window_event(&mut self, _key: &str, _event: &WindowEvent) {}

    fn render_window(
        &mut self,
        key: &str,
        _width: u32,
        _height: u32,
        _scale: f64,
    ) -> Result<ImageSurface, String> {
        Err(format!("polkit owns no window '{key}'"))
    }
}

impl Drop for PolkitApp {
    fn drop(&mut self) {
        self.stop_agent();
    }
}

/// Production runs may register on the system bus. Development runs refuse it
/// unless the explicit override is set, so a live shell's agent slot stays
/// untouched.
fn system_bus_allowed<F: Fn(&str) -> Option<String>>(deployment: Deployment, lookup: &F) -> bool {
    deployment == Deployment::Production
        || lookup("TINSHELL_POLKIT_ALLOW_SYSTEM_BUS").as_deref() == Some("1")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use tinshell_paths::{MapEnv, Paths};
    use tinshell_services::PolkitSubject;

    use crate::agent::AuthorityError;
    use crate::prompt::{PromptClient, PromptError, PromptHandle, PromptRequest};
    use crate::session::{SessionQuery, UserNameResolver};

    #[test]
    fn development_bus_registration_requires_explicit_override() {
        assert!(!system_bus_allowed(Deployment::Development, &|_| None));
        assert!(!system_bus_allowed(Deployment::Development, &|_| Some(
            "0".to_string()
        )));
        assert!(system_bus_allowed(Deployment::Development, &|key| (key
            == "TINSHELL_POLKIT_ALLOW_SYSTEM_BUS")
            .then(|| "1".to_string())));
        assert!(system_bus_allowed(Deployment::Production, &|_| None));
    }

    #[test]
    fn startup_rules_declare_an_eager_app() {
        let lazy = std::hint::black_box(LAZY_START);
        assert!(!lazy);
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
        ) -> Result<Arc<dyn PromptHandle>, PromptError> {
            Err(PromptError::Unavailable("none".to_string()))
        }

        fn close(&self) {}
    }

    struct RecordingAuthority {
        register_calls: AtomicUsize,
        unregister_calls: Mutex<usize>,
    }

    impl RecordingAuthority {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                register_calls: AtomicUsize::new(0),
                unregister_calls: Mutex::new(0),
            })
        }
    }

    impl AuthorityClient for RecordingAuthority {
        fn register(
            &self,
            _subject: &PolkitSubject,
            _locale: &str,
            _object_path: &str,
        ) -> Result<(), AuthorityError> {
            self.register_calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        fn unregister(
            &self,
            _subject: &PolkitSubject,
            _object_path: &str,
        ) -> Result<(), AuthorityError> {
            *self.unregister_calls.lock().unwrap() += 1;
            Ok(())
        }
    }

    fn dev_env(dir: &Path) -> AppEnv {
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let paths = Paths::resolve(
            &MapEnv::new()
                .with("HOME", home.to_string_lossy())
                .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
                .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
                .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
                .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
                .with("XDG_RUNTIME_DIR", dir.join("runtime").to_string_lossy())
                .with("TINSHELL_DEV", "1")
                .with("TINSHELL_VAR_DIR", dir.join("var").to_string_lossy())
                .with("TINSHELL_RUN_DIR", dir.join("run").to_string_lossy())
                .with(
                    "TINSHELL_GREETER_DIR",
                    dir.join("greeter").to_string_lossy(),
                )
                .with("TINSHELL_SPLASH_DIR", dir.join("splash").to_string_lossy())
                .with(
                    "TINSHELL_CRASH_LOG",
                    dir.join("crash.log").to_string_lossy(),
                )
                .with("TINSHELL_DEBUG_LOG_DIR", dir.join("logs").to_string_lossy()),
        )
        .unwrap();
        AppEnv {
            identity: tinshell_app::AppIdentity::development("polkit", "polkit"),
            paths,
        }
    }

    fn backends(dir: &Path) -> AgentBackends {
        AgentBackends {
            session: Arc::new(FixedSession),
            usernames: Arc::new(NoUsers),
            prompt: Arc::new(NoPrompt),
            helper_socket: dir.join("helper.socket"),
            prompt_timeout: Duration::from_millis(20),
            helper_timeout: Duration::from_millis(20),
            locale: "en_CA.UTF-8".to_string(),
        }
    }

    #[test]
    fn service_attach_starts_agent_once_and_clears_deadline() {
        let dir =
            std::env::temp_dir().join(format!("tinshell-polkit-app-start-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let authority = RecordingAuthority::new();
        let app =
            PolkitApp::mount_with_authority(dev_env(&dir), &[], backends(&dir), authority.clone())
                .unwrap();
        assert!(!app.is_started());
        let mut service = app.service().unwrap();
        assert!(service.state.is_started());
        assert!(service.state.state().registered);
        assert_eq!(authority.register_calls.load(Ordering::SeqCst), 1);
        assert_eq!(service.state.next_deadline_ms(), None);
        let _ = service.poll(Some(Duration::ZERO));
        assert_eq!(authority.register_calls.load(Ordering::SeqCst), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn service_attach_schedules_retry_when_development_bus_is_denied() {
        let dir =
            std::env::temp_dir().join(format!("tinshell-polkit-app-denied-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut app = PolkitApp::mount_with_backends(dev_env(&dir), &[], backends(&dir)).unwrap();
        let registry = app.register_commands();
        let mut service = Service::new(app, registry).unwrap();
        let result = attach_service(&mut service);
        assert!(matches!(result, Err(AgentError::DevelopmentBusDenied)));
        assert!(!service.state.is_started());
        assert!(service.state.startup_error().is_some());
        let deadline = service.state.next_deadline_ms().unwrap();
        // attach_service schedules from the clock value it recorded; sampling
        // runtime.now_ms() again can tick a millisecond and race the assert.
        assert_eq!(deadline, service.state.clock_ms + RETRY_INTERVAL_MS);
        let _ = service.poll(Some(Duration::ZERO));
        assert!(service.state.next_deadline_ms().is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
