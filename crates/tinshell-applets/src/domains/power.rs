//! Power actions and sleep inhibit domain.
//!
//! The logind inhibitor fd dies with the backend process, so the `power` state store re-applies the choice at startup; toggling is optimistic and a failed acquisition rolls stored intent back to false.

use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tinshell_ipc::applets::{AppletError, AppletErrorKind};
use tinshell_paths::{Paths, SystemEnv};
use tinshell_state::{StateKey, StateStore};

use super::fs::run_bounded;
use super::{Domain, DomainEvent, unknown};

pub const STORE_APP: &str = "power";
pub const STORE_KEY: &str = "sleepInhibit";
pub const INHIBIT_WHO: &str = "tinshell-applets";
pub const INHIBIT_WHY: &str = "TINSHELL applets backend: sleep inhibit";
pub const SESSION_CMD_TIMEOUT_MS: u64 = 5000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PowerAction {
    Sleep,
    Hibernate,
    Reboot,
    Shutdown,
    Logout,
    Inhibit,
    Lock,
}

impl PowerAction {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "sleep" => Some(Self::Sleep),
            "hibernate" => Some(Self::Hibernate),
            "reboot" => Some(Self::Reboot),
            "shutdown" => Some(Self::Shutdown),
            "logout" => Some(Self::Logout),
            "inhibit" => Some(Self::Inhibit),
            "lock" => Some(Self::Lock),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InhibitLock {
    None,
    Pending,
    Held(u32),
}

/// OS calls behind the power domain.
pub trait PowerProvider: Send {
    /// Acquire an idle inhibitor and return its handle. Dropping the handle
    /// releases it.
    fn acquire_inhibit(&mut self) -> Result<u32, String>;
    fn release_inhibit(&mut self, handle: u32);
    /// Run one session command (`loginctl lock-session` or
    /// `loginctl terminate-user`) and report a non-zero exit as an error.
    fn run_session_command(&mut self, action: PowerAction) -> Result<(), String>;
    /// Start a detached systemctl action.
    fn spawn_action(&mut self, action: PowerAction);
    /// Run one power action and report failure. Providers that can observe
    /// the result override this; the default preserves detached spawning.
    fn run_action(&mut self, action: PowerAction) -> Result<(), String> {
        self.spawn_action(action);
        Ok(())
    }
}

/// Default provider driving `systemd-inhibit`, `systemctl` and `loginctl`.
#[derive(Default)]
pub struct SystemPowerProvider {
    inhibit_child: Option<std::process::Child>,
}

impl Drop for SystemPowerProvider {
    fn drop(&mut self) {
        // A dropped provider must not leave its inhibitor child behind.
        if let Some(mut child) = self.inhibit_child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl PowerProvider for SystemPowerProvider {
    fn acquire_inhibit(&mut self) -> Result<u32, String> {
        // A detached systemd-inhibit child holds the idle lock until killed.
        let child = Command::new("systemd-inhibit")
            .args([
                "--what=idle",
                &format!("--who={INHIBIT_WHO}"),
                &format!("--why={INHIBIT_WHY}"),
                "--mode=block",
                "sleep",
                "infinity",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("Inhibit failed: {error}"))?;
        let pid = child.id();
        self.inhibit_child = Some(child);
        Ok(pid)
    }

    fn release_inhibit(&mut self, _handle: u32) {
        if let Some(mut child) = self.inhibit_child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn run_session_command(&mut self, action: PowerAction) -> Result<(), String> {
        let argv: Vec<String> = match action {
            PowerAction::Logout => {
                let user = std::env::var("USER").unwrap_or_default();
                vec!["terminate-user".to_string(), user]
            }
            PowerAction::Lock => vec!["lock-session".to_string()],
            _ => return Ok(()),
        };
        let mut args: Vec<&str> = Vec::new();
        args.extend(argv.iter().map(String::as_str));
        let joined = format!("loginctl {}", argv.join(" "));
        match run_bounded("loginctl", &args, SESSION_CMD_TIMEOUT_MS) {
            Ok(output) if output.success => Ok(()),
            Ok(output) => {
                let status = output.exit_code.unwrap_or(-1);
                Err(format!(
                    "{joined} exited {status}: {}",
                    output.stderr.trim()
                ))
            }
            Err(error) => Err(format!("{joined} failed: {error}")),
        }
    }

    fn spawn_action(&mut self, action: PowerAction) {
        let verb = match action {
            PowerAction::Sleep => "suspend",
            PowerAction::Hibernate => "hibernate",
            PowerAction::Reboot => "reboot",
            PowerAction::Shutdown => "poweroff",
            _ => return,
        };
        if let Ok(mut child) = Command::new("systemctl")
            .arg(verb)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
    }
}

struct PowerState {
    provider: Box<dyn PowerProvider>,
    store: StateStore,
    lock: InhibitLock,
    generation: u64,
    events: Vec<DomainEvent>,
}

impl PowerState {
    fn persist(&mut self, on: bool) {
        self.store.set(STORE_KEY, Value::Bool(on));
    }

    fn record_inhibit(&mut self, active: bool) {
        self.events
            .push(DomainEvent::new("isInhibitActive", Value::Bool(active)));
    }

    fn begin_inhibit(&mut self, persist: bool) {
        self.lock = InhibitLock::Pending;
        self.generation += 1;
        if persist {
            self.persist(true);
        }
        let generation = self.generation;
        let result = self.provider.acquire_inhibit();
        self.complete_inhibit(generation, result);
    }

    fn complete_inhibit(&mut self, generation: u64, result: Result<u32, String>) {
        if generation != self.generation {
            return;
        }
        match result {
            Ok(handle) => {
                self.lock = InhibitLock::Held(handle);
                self.record_inhibit(true);
            }
            Err(error) => {
                if matches!(self.lock, InhibitLock::Pending) {
                    self.lock = InhibitLock::None;
                    self.persist(false);
                    self.record_inhibit(false);
                    self.events.push(DomainEvent::new(
                        "powerActionResult",
                        serde_json::json!({
                            "ok": false,
                            "action": "inhibit",
                            "inhibit": true,
                            "error": error,
                        }),
                    ));
                }
            }
        }
    }

    fn release(&mut self) {
        let previous = std::mem::replace(&mut self.lock, InhibitLock::None);
        self.generation += 1;
        if let InhibitLock::Held(handle) = previous {
            self.provider.release_inhibit(handle);
        }
        self.persist(false);
        self.record_inhibit(false);
    }

    fn execute(&mut self, action: PowerAction) -> Result<(), String> {
        match action {
            PowerAction::Inhibit => {
                if matches!(self.lock, InhibitLock::None) {
                    self.begin_inhibit(true);
                } else {
                    self.release();
                }
                Ok(())
            }
            PowerAction::Lock | PowerAction::Logout => self.provider.run_session_command(action),
            other => self.provider.run_action(other),
        }
    }

    fn restore_inhibit(&mut self) {
        let inhibited = self.store.get(STORE_KEY).and_then(Value::as_bool) == Some(true);
        if !inhibited || !matches!(self.lock, InhibitLock::None) {
            return;
        }
        self.begin_inhibit(false);
    }
}

/// Power provider that runs logind manager calls synchronously and reports
/// their result. Used by the greeter where there is no session polkit agent
/// and a refused action must not look successful.
#[derive(Default)]
pub struct LogindPowerProvider;

impl PowerProvider for LogindPowerProvider {
    fn acquire_inhibit(&mut self) -> Result<u32, String> {
        Err("sleep inhibit needs the user session".to_string())
    }

    fn release_inhibit(&mut self, _handle: u32) {}

    fn run_session_command(&mut self, _action: PowerAction) -> Result<(), String> {
        Err("session lock and logout need the user session".to_string())
    }

    fn spawn_action(&mut self, _action: PowerAction) {}

    fn run_action(&mut self, action: PowerAction) -> Result<(), String> {
        let method = match action {
            PowerAction::Sleep => "Suspend",
            PowerAction::Hibernate => "Hibernate",
            PowerAction::Reboot => "Reboot",
            PowerAction::Shutdown => "PowerOff",
            _ => return Err("action is not a logind power action".to_string()),
        };
        let args = [
            "--system",
            "call",
            "org.freedesktop.login1",
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
            method,
            "b",
            "true",
        ];
        match run_bounded("busctl", &args, 5000) {
            Ok(output) if output.success => Ok(()),
            Ok(output) => Err(if output.stderr.is_empty() {
                format!("busctl exited {:?}", output.exit_code)
            } else {
                output.stderr.clone()
            }),
            Err(error) => Err(error.to_string()),
        }
    }
}

fn default_store() -> StateStore {
    let path = match Paths::resolve(&SystemEnv) {
        Ok(paths) => paths.state_file(STORE_APP, "state.json"),
        Err(_) => PathBuf::from("state.json"),
    };
    store_at(path)
}

fn store_at(path: PathBuf) -> StateStore {
    StateStore::new(
        path,
        1,
        vec![StateKey::new(STORE_KEY, |value| value.is_boolean())],
    )
}

#[derive(Default)]
pub struct PowerDomain {
    inner: Option<PowerState>,
    wake: Option<super::events::WakeFlag>,
}

#[allow(non_upper_case_globals)]
pub const PowerDomain: PowerDomain = PowerDomain {
    inner: None,
    wake: None,
};

impl PowerDomain {
    fn assembled(provider: Box<dyn PowerProvider>, store_path: PathBuf) -> Self {
        Self {
            wake: None,
            inner: Some(PowerState {
                provider,
                store: store_at(store_path),
                lock: InhibitLock::None,
                generation: 0,
                events: Vec::new(),
            }),
        }
    }

    pub fn with_provider(provider: Box<dyn PowerProvider>, store_path: PathBuf) -> Self {
        Self::assembled(provider, store_path)
    }

    pub fn for_paths(paths: &Paths) -> Self {
        Self::assembled(
            Box::new(SystemPowerProvider::default()),
            paths.state_file(STORE_APP, "state.json"),
        )
    }

    fn state(&mut self) -> &mut PowerState {
        self.inner.get_or_insert_with(|| PowerState {
            provider: Box::new(SystemPowerProvider::default()),
            store: default_store(),
            lock: InhibitLock::None,
            generation: 0,
            events: Vec::new(),
        })
    }
}

fn call_failed(member: &str, message: String) -> AppletError {
    AppletError {
        kind: AppletErrorKind::CallFailed,
        message: format!("power {member}: {message}"),
    }
}

impl Domain for PowerDomain {
    fn name(&self) -> &'static str {
        "power"
    }

    fn members(&self) -> &'static [&'static str] {
        &[
            "executePowerAction",
            "isInhibitActive",
            "restoreInhibitState",
        ]
    }

    fn attach_wake(&mut self, wake: super::events::WakeFlag) {
        self.wake = Some(wake);
    }

    fn needs_poll(&self) -> bool {
        false
    }

    fn take_events(&mut self) -> Vec<DomainEvent> {
        std::mem::take(&mut self.state().events)
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        let before = self.inner.as_ref().map_or(0, |state| state.events.len());
        let result = match member {
            "executePowerAction" => {
                let Some(raw) = args.first().and_then(Value::as_str) else {
                    return Err(AppletError {
                        kind: AppletErrorKind::BadArg,
                        message: "executePowerAction expects an action name".to_string(),
                    });
                };
                let Some(action) = PowerAction::parse(raw) else {
                    return Ok(Value::Null);
                };
                self.state()
                    .execute(action)
                    .map_err(|error| call_failed(member, error))?;
                Ok(Value::Null)
            }
            "isInhibitActive" => {
                let active = !matches!(self.state().lock, InhibitLock::None);
                Ok(Value::Bool(active))
            }
            "restoreInhibitState" => {
                self.state().restore_inhibit();
                Ok(Value::Null)
            }
            other => unknown("power", other),
        };
        if self.inner.as_ref().map_or(0, |state| state.events.len()) != before {
            super::events::notify_wake(&self.wake);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct FakePower {
        acquire_result: Option<Result<u32, String>>,
        log: Arc<Mutex<Vec<String>>>,
        session_error: Option<String>,
    }

    impl PowerProvider for FakePower {
        fn acquire_inhibit(&mut self) -> Result<u32, String> {
            self.log.lock().unwrap().push("acquire".into());
            self.acquire_result.clone().unwrap_or(Ok(42))
        }
        fn release_inhibit(&mut self, handle: u32) {
            self.log.lock().unwrap().push(format!("release={handle}"));
        }
        fn run_session_command(&mut self, action: PowerAction) -> Result<(), String> {
            self.log.lock().unwrap().push(format!("session={action:?}"));
            match &self.session_error {
                Some(error) => Err(error.clone()),
                None => Ok(()),
            }
        }
        fn spawn_action(&mut self, action: PowerAction) {
            self.log.lock().unwrap().push(format!("spawn={action:?}"));
        }
    }

    fn temp_path(tag: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-devon-power-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        (dir, path)
    }

    #[test]
    fn inhibit_toggle_persists_and_releases_handle() {
        let (dir, path) = temp_path("toggle");
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut domain = PowerDomain::with_provider(
            Box::new(FakePower {
                log: Arc::clone(&log),
                ..Default::default()
            }),
            path.clone(),
        );
        assert_eq!(
            domain.call("isInhibitActive", &[]).unwrap(),
            Value::Bool(false)
        );
        domain
            .call("executePowerAction", &[serde_json::json!("inhibit")])
            .unwrap();
        assert_eq!(
            domain.call("isInhibitActive", &[]).unwrap(),
            Value::Bool(true)
        );
        assert_eq!(log.lock().unwrap().as_slice(), &["acquire"]);
        let stored: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(stored["sleepInhibit"], Value::Bool(true));
        domain
            .call("executePowerAction", &[serde_json::json!("inhibit")])
            .unwrap();
        assert_eq!(
            domain.call("isInhibitActive", &[]).unwrap(),
            Value::Bool(false)
        );
        assert_eq!(log.lock().unwrap().as_slice(), &["acquire", "release=42"]);
        let stored: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(stored["sleepInhibit"], Value::Bool(false));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn failed_inhibit_rolls_back_sentinel_and_intent() {
        let (dir, path) = temp_path("fail");
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut domain = PowerDomain::with_provider(
            Box::new(FakePower {
                acquire_result: Some(Err("Inhibit DBus call failed".into())),
                log: Arc::clone(&log),
                ..Default::default()
            }),
            path.clone(),
        );
        domain
            .call("executePowerAction", &[serde_json::json!("inhibit")])
            .unwrap();
        assert_eq!(
            domain.call("isInhibitActive", &[]).unwrap(),
            Value::Bool(false)
        );
        let stored: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(stored["sleepInhibit"], Value::Bool(false));
        let events = domain.take_events();
        assert!(events.iter().any(|event| {
            event.member == "powerActionResult"
                && event.value["ok"] == Value::Bool(false)
                && event.value["inhibit"] == Value::Bool(true)
                && event.value["error"] == Value::String("Inhibit DBus call failed".into())
        }));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn restore_applies_saved_intent_once() {
        let (dir, path) = temp_path("restore");
        std::fs::write(&path, "{\n  \"version\": 1,\n  \"sleepInhibit\": true\n}\n").unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut domain = PowerDomain::with_provider(
            Box::new(FakePower {
                log: Arc::clone(&log),
                ..Default::default()
            }),
            path,
        );
        assert_eq!(
            domain.call("isInhibitActive", &[]).unwrap(),
            Value::Bool(false)
        );
        domain.call("restoreInhibitState", &[]).unwrap();
        assert_eq!(
            domain.call("isInhibitActive", &[]).unwrap(),
            Value::Bool(true)
        );
        assert_eq!(log.lock().unwrap().as_slice(), &["acquire"]);
        domain.call("restoreInhibitState", &[]).unwrap();
        assert_eq!(log.lock().unwrap().as_slice(), &["acquire"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn invalid_saved_inhibit_value_is_ignored_on_restore() {
        let (dir, path) = temp_path("invalid");
        std::fs::write(
            &path,
            "{\n  \"version\": 1,\n  \"sleepInhibit\": \"yes\"\n}\n",
        )
        .unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut domain = PowerDomain::with_provider(
            Box::new(FakePower {
                log: Arc::clone(&log),
                ..Default::default()
            }),
            path,
        );
        domain.call("restoreInhibitState", &[]).unwrap();
        assert_eq!(
            domain.call("isInhibitActive", &[]).unwrap(),
            Value::Bool(false)
        );
        assert!(log.lock().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn restart_restores_both_saved_inhibit_directions() {
        let (dir, path) = temp_path("restart");
        let on_log = Arc::new(Mutex::new(Vec::new()));
        let mut on = PowerDomain::with_provider(
            Box::new(FakePower {
                log: Arc::clone(&on_log),
                ..Default::default()
            }),
            path.clone(),
        );
        on.call("executePowerAction", &[serde_json::json!("inhibit")])
            .unwrap();
        assert_eq!(on_log.lock().unwrap().as_slice(), &["acquire"]);
        drop(on);

        let restored_log = Arc::new(Mutex::new(Vec::new()));
        let mut restored = PowerDomain::with_provider(
            Box::new(FakePower {
                log: Arc::clone(&restored_log),
                ..Default::default()
            }),
            path.clone(),
        );
        restored.call("restoreInhibitState", &[]).unwrap();
        assert_eq!(
            restored.call("isInhibitActive", &[]).unwrap(),
            Value::Bool(true)
        );
        assert_eq!(restored_log.lock().unwrap().as_slice(), &["acquire"]);
        restored
            .call("executePowerAction", &[serde_json::json!("inhibit")])
            .unwrap();
        assert_eq!(
            restored.call("isInhibitActive", &[]).unwrap(),
            Value::Bool(false)
        );
        drop(restored);

        let off_log = Arc::new(Mutex::new(Vec::new()));
        let mut off = PowerDomain::with_provider(
            Box::new(FakePower {
                log: Arc::clone(&off_log),
                ..Default::default()
            }),
            path,
        );
        off.call("restoreInhibitState", &[]).unwrap();
        assert_eq!(
            off.call("isInhibitActive", &[]).unwrap(),
            Value::Bool(false)
        );
        assert!(off_log.lock().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn session_actions_spawn_and_lifecycle_actions_report_failure() {
        let (dir, path) = temp_path("actions");
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut domain = PowerDomain::with_provider(
            Box::new(FakePower {
                log: Arc::clone(&log),
                session_error: Some("loginctl lock-session exited 1: no session".into()),
                ..Default::default()
            }),
            path,
        );
        for action in ["sleep", "hibernate", "reboot", "shutdown"] {
            domain
                .call("executePowerAction", &[serde_json::json!(action)])
                .unwrap();
        }
        assert_eq!(
            log.lock().unwrap().as_slice(),
            &[
                "spawn=Sleep",
                "spawn=Hibernate",
                "spawn=Reboot",
                "spawn=Shutdown"
            ]
        );
        let error = domain
            .call("executePowerAction", &[serde_json::json!("lock")])
            .unwrap_err();
        assert_eq!(error.kind, AppletErrorKind::CallFailed);
        assert_eq!(
            error.message,
            "power executePowerAction: loginctl lock-session exited 1: no session"
        );
        assert_eq!(
            domain
                .call("executePowerAction", &[serde_json::json!("unknown")])
                .unwrap(),
            Value::Null
        );
        assert_eq!(
            domain.call("executePowerAction", &[]).unwrap_err().kind,
            AppletErrorKind::BadArg
        );
        assert_eq!(
            domain.call("nope", &[]).unwrap_err().kind,
            AppletErrorKind::UnknownPath
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stale_inhibit_completion_is_discarded() {
        let (dir, path) = temp_path("stale");
        let domain = PowerDomain::with_provider(Box::new(FakePower::default()), path);
        let mut state = domain.inner.unwrap();
        state.lock = InhibitLock::Pending;
        state.generation = 2;
        let before = state.generation;
        state.complete_inhibit(before - 1, Ok(7));
        assert_eq!(state.lock, InhibitLock::Pending);
        state.complete_inhibit(before, Ok(7));
        assert_eq!(state.lock, InhibitLock::Held(7));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn take_events_reports_inhibit_transitions() {
        let (dir, path) = temp_path("events");
        let mut domain = PowerDomain::with_provider(Box::new(FakePower::default()), path);
        let wake = Arc::new(std::sync::atomic::AtomicBool::new(false));
        domain.attach_wake(crate::domains::events::WakeFlag::from(Arc::clone(&wake)));
        assert!(domain.take_events().is_empty());
        assert!(!domain.needs_poll());
        domain
            .call("executePowerAction", &[serde_json::json!("inhibit")])
            .unwrap();
        assert!(wake.load(std::sync::atomic::Ordering::SeqCst));
        let events = domain.take_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].member, "isInhibitActive");
        assert_eq!(events[0].value, Value::Bool(true));
        domain
            .call("executePowerAction", &[serde_json::json!("inhibit")])
            .unwrap();
        let events = domain.take_events();
        assert_eq!(events[0].value, Value::Bool(false));
        let _ = std::fs::remove_dir_all(dir);
    }
}
