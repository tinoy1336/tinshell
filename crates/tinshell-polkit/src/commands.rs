//! Polkit commands.

use tinshell_app::CommandRegistry;
use tinshell_ipc::{ErrorKind, Reply};
use tinshell_services::POLKIT_SUBJECT_KIND;

use crate::agent::{AgentError, status_subject};
use crate::app::PolkitApp;

/// Command paths under `polkit`.
pub const COMMAND_PATHS: &[&[&str]] = &[
    &["status"],
    &["register"],
    &["unregister"],
    &["debug", "ping"],
];

pub fn register(registry: &mut CommandRegistry<PolkitApp>) {
    for path in COMMAND_PATHS {
        match *path {
            ["status"] => registry.register(path, status),
            ["register"] => registry.register(path, register_agent),
            ["unregister"] => registry.register(path, unregister_agent),
            ["debug", "ping"] => registry.register(path, tinshell_app::commands::ping),
            _ => registry.register_stub(path),
        }
    }
}

fn status(app: &mut PolkitApp, _args: &[String]) -> Reply {
    let state = app.lock_state();
    if !state.bus_connected {
        return Reply::text("agent disabled (no system bus connection)");
    }
    let active = state
        .active_cookie
        .as_ref()
        .map(|cookie| format!(", prompt open (cookie {cookie})"))
        .unwrap_or_default();
    let subject = status_subject(&state);
    if state.registered {
        let locale = state.locale.clone().unwrap_or_else(|| "C".to_string());
        Reply::text(format!(
            "agent registered (subject={subject}, locale={locale}{active})"
        ))
    } else {
        Reply::text(format!("agent NOT registered (subject={subject}{active})"))
    }
}

fn register_agent(app: &mut PolkitApp, _args: &[String]) -> Reply {
    match app.register_agent() {
        Ok(session_id) => Reply::text(format!(
            "registered (subject={POLKIT_SUBJECT_KIND}:{session_id})"
        )),
        Err(error) => Reply::error(error_kind(&error), error.to_string()),
    }
}

fn unregister_agent(app: &mut PolkitApp, _args: &[String]) -> Reply {
    match app.unregister_agent() {
        Ok(()) => Reply::text("unregistered"),
        Err(error) => Reply::error(error_kind(&error), error.to_string()),
    }
}

fn error_kind(error: &AgentError) -> ErrorKind {
    match error {
        AgentError::NotReady | AgentError::Bus(_) | AgentError::DevelopmentBusDenied => {
            ErrorKind::Unavailable
        }
        AgentError::Authority(message) => {
            let lower = message.to_ascii_lowercase();
            if lower.contains("denied") || lower.contains("not authorized") {
                ErrorKind::Denied
            } else {
                ErrorKind::Unavailable
            }
        }
        AgentError::Service(_) => ErrorKind::Internal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use tinshell_paths::{MapEnv, Paths};
    use tinshell_services::PolkitSubject;

    use crate::agent::{AuthorityClient, AuthorityError};
    use crate::prompt::{PromptClient, PromptError, PromptHandle, PromptRequest};
    use crate::service::AgentBackends;
    use crate::session::{SessionQuery, UserNameResolver};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn temp_dir() -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "tinshell-polkit-command-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    struct FixedSession(Option<&'static str>);

    impl SessionQuery for FixedSession {
        fn own_session(&self) -> Option<String> {
            self.0.map(str::to_string)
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

    struct FakeAuthority {
        failures: Mutex<usize>,
        register_calls: AtomicUsize,
        unregister_calls: AtomicUsize,
    }

    impl FakeAuthority {
        fn new(failures: usize) -> Arc<Self> {
            Arc::new(Self {
                failures: Mutex::new(failures),
                register_calls: AtomicUsize::new(0),
                unregister_calls: AtomicUsize::new(0),
            })
        }
    }

    impl AuthorityClient for FakeAuthority {
        fn register(
            &self,
            _subject: &PolkitSubject,
            _locale: &str,
            _object_path: &str,
        ) -> Result<(), AuthorityError> {
            self.register_calls.fetch_add(1, Ordering::SeqCst);
            let mut failures = self.failures.lock().unwrap();
            if *failures > 0 {
                *failures -= 1;
                return Err(AuthorityError(
                    "org.freedesktop.PolicyKit1.Error.NotAuthorized: denied".to_string(),
                ));
            }
            Ok(())
        }

        fn unregister(
            &self,
            _subject: &PolkitSubject,
            _object_path: &str,
        ) -> Result<(), AuthorityError> {
            self.unregister_calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    fn app_with(dir: &Path, session: Option<&'static str>, locale: &str) -> PolkitApp {
        let env = MapEnv::new()
            .with("HOME", dir.join("home").to_string_lossy())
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
            .with("TINSHELL_DEBUG_LOG_DIR", dir.join("logs").to_string_lossy());
        let paths = Paths::resolve(&env).unwrap();
        let backends = AgentBackends {
            session: Arc::new(FixedSession(session)),
            usernames: Arc::new(NoUsers),
            prompt: Arc::new(NoPrompt),
            helper_socket: dir.join("helper.socket"),
            prompt_timeout: std::time::Duration::from_millis(20),
            helper_timeout: std::time::Duration::from_millis(20),
            locale: locale.to_string(),
        };
        PolkitApp::mount_with_backends(
            tinshell_app::AppEnv {
                identity: tinshell_app::AppIdentity::development("polkit", "polkit"),
                paths,
            },
            &[],
            backends,
        )
        .unwrap()
    }

    fn build_app() -> (PathBuf, PolkitApp) {
        let dir = temp_dir();
        let app = app_with(&dir, Some("7"), "en_CA.UTF-8");
        (dir, app)
    }

    #[test]
    fn registry_routes_and_ping_reply() {
        let (dir, mut app) = build_app();
        let registry = app.register_commands();
        for path in COMMAND_PATHS {
            assert!(registry.has_route("polkit", path), "missing {path:?}");
        }
        assert_eq!(
            registry.invoke(&mut app, &["polkit".into(), "debug".into(), "ping".into()]),
            Reply::text("pong")
        );
        assert!(!registry.has_route("polkit", &["config", "get"]));
        assert!(app.env.paths.config_file("polkit").starts_with(&dir));
        assert!(!app.env.paths.config_file("polkit").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn status_reports_bus_session_locale_cookie_and_unix_session_kind() {
        let (dir, mut app) = build_app();
        let registry = app.register_commands();
        assert_eq!(
            registry.invoke(&mut app, &["polkit".into(), "status".into()]),
            Reply::text("agent disabled (no system bus connection)")
        );
        let authority = FakeAuthority::new(0);
        app.start_with_authority(authority.clone()).unwrap();
        assert_eq!(authority.register_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            registry.invoke(&mut app, &["polkit".into(), "status".into()]),
            Reply::text("agent registered (subject=unix-session:7, locale=en_CA.UTF-8)")
        );
        app.lock_state().active_cookie = Some("cookie-4".to_string());
        assert_eq!(
            registry.invoke(&mut app, &["polkit".into(), "status".into()]),
            Reply::text(
                "agent registered (subject=unix-session:7, locale=en_CA.UTF-8, prompt open (cookie cookie-4))"
            )
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn register_and_unregister_commands_report_unix_session_subject() {
        let (dir, mut app) = build_app();
        let authority = FakeAuthority::new(0);
        app.start_with_authority(authority.clone()).unwrap();
        let registry = app.register_commands();
        assert_eq!(
            registry.invoke(&mut app, &["polkit".into(), "register".into()]),
            Reply::text("registered (subject=unix-session:7)")
        );
        assert_eq!(authority.register_calls.load(Ordering::SeqCst), 2);
        assert_eq!(
            registry.invoke(&mut app, &["polkit".into(), "unregister".into()]),
            Reply::text("unregistered")
        );
        assert_eq!(authority.unregister_calls.load(Ordering::SeqCst), 1);
        assert!(!app.state().registered);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn register_errors_and_missing_session_envelopes() {
        let (dir, mut app) = build_app();
        let authority = FakeAuthority::new(9);
        app.start_with_authority(authority.clone()).unwrap();
        // Startup consumed two attempts (initial plus retry) and failed.
        assert_eq!(authority.register_calls.load(Ordering::SeqCst), 2);
        assert!(!app.state().registered);
        let registry = app.register_commands();
        match registry.invoke(&mut app, &["polkit".into(), "register".into()]) {
            Reply::Error { error, message } => {
                assert_eq!(error, ErrorKind::Denied);
                assert!(message.contains("denied"));
            }
            other => panic!("expected error reply, got {other:?}"),
        }
        assert_eq!(authority.register_calls.load(Ordering::SeqCst), 4);
        let _ = std::fs::remove_dir_all(&dir);

        let dir = temp_dir();
        let mut app = app_with(&dir, None, "en_CA.UTF-8");
        let authority = FakeAuthority::new(0);
        app.start_with_authority(authority).unwrap();
        let registry = app.register_commands();
        assert_eq!(
            registry.invoke(&mut app, &["polkit".into(), "status".into()]),
            Reply::text("agent NOT registered (subject=unix-session:)")
        );
        match registry.invoke(&mut app, &["polkit".into(), "register".into()]) {
            Reply::Error { error, message } => {
                assert_eq!(error, ErrorKind::Unavailable);
                assert_eq!(message, "system bus / subject not ready");
            }
            other => panic!("expected error reply, got {other:?}"),
        }
        assert_eq!(
            registry.invoke(&mut app, &["polkit".into(), "unregister".into()]),
            Reply::text("unregistered")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_commands_and_config_paths_are_rejected() {
        let (dir, mut app) = build_app();
        let registry = app.register_commands();
        match registry.invoke(
            &mut app,
            &[
                "polkit".into(),
                "config".into(),
                "get".into(),
                "anything".into(),
            ],
        ) {
            Reply::Error { error, .. } => assert_eq!(error, ErrorKind::UnknownCommand),
            other => panic!("expected unknown command, got {other:?}"),
        }
        match registry.invoke(
            &mut app,
            &["polkit".into(), "status".into(), "extra".into()],
        ) {
            Reply::Text { .. } => {}
            other => panic!("status ignores extra tokens, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn error_kind_maps_authority_and_service_failures() {
        assert_eq!(error_kind(&AgentError::NotReady), ErrorKind::Unavailable);
        assert_eq!(
            error_kind(&AgentError::Authority("permission denied".to_string())),
            ErrorKind::Denied
        );
        assert_eq!(
            error_kind(&AgentError::Authority("bus failed".to_string())),
            ErrorKind::Unavailable
        );
        assert_eq!(
            error_kind(&AgentError::Service("thread".to_string())),
            ErrorKind::Internal
        );
        assert_eq!(
            error_kind(&AgentError::DevelopmentBusDenied),
            ErrorKind::Unavailable
        );
    }
}
