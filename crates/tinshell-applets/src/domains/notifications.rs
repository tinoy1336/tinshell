//! Notifications control-centre command relay inside the applets backend.

use std::os::unix::fs::FileTypeExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::Value;
use tinshell_ipc::applets::{AppletError, AppletErrorKind};
use tinshell_ipc::{Call, Reply, Request};
use tinshell_paths::{Deployment, Paths};
use tinshell_state::{StateKey, StateStore};

use super::events::{WakeFlag, notify_wake};
use super::{Domain, DomainEvent, unknown};

const DND_KEY: &str = "dndEnabled";

fn socket_prefix(deployment: Deployment) -> &'static str {
    match deployment {
        Deployment::Production => "instance-",
        Deployment::Development => "v2-instance-",
    }
}

fn live_socket_paths(paths: &Paths) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(&paths.runtime_dir) else {
        return Vec::new();
    };
    let prefix = socket_prefix(paths.deployment);
    let mut names: Vec<PathBuf> = entries
        .flatten()
        .filter_map(|entry| {
            let file_name = entry.file_name();
            let text = file_name.to_str()?;
            if !text.starts_with(prefix) || !text.ends_with(".sock") {
                return None;
            }
            let file_type = entry.file_type().ok()?;
            file_type.is_socket().then_some(entry.path())
        })
        .collect();
    names.sort();
    names
}

fn dispatch_at(paths: &Paths, argv: &[String]) -> bool {
    for socket in live_socket_paths(paths) {
        let request = Request::new(
            1,
            Call::Invoke {
                argv: argv.to_vec(),
            },
        );
        let Ok(response) = tinshell_ipc::send_request(&socket, &request) else {
            continue;
        };
        if !matches!(response.reply, Reply::Error { .. }) {
            return true;
        }
    }
    false
}

/// Send the notifications toggle command to the first live instance that
/// accepts it. Returns false when no live instance serves notifications.
pub fn toggle_centre_at(paths: &Paths) -> bool {
    dispatch_at(
        paths,
        &["notifications".to_string(), "toggle-centre".to_string()],
    )
}

fn dnd_store(paths: &Paths) -> StateStore {
    StateStore::new(
        paths.state_file("notifications", "state.json"),
        1,
        vec![StateKey::new(DND_KEY, Value::is_boolean)],
    )
}

/// Read the persisted notifications DND state. Missing or invalid state is
/// notifications allowed (`false`).
pub fn dnd_enabled_at(paths: &Paths) -> bool {
    dnd_store(paths)
        .get(DND_KEY)
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn write_dnd_enabled_at(paths: &Paths, enabled: bool) -> bool {
    let mut store = dnd_store(paths);
    store.set(DND_KEY, Value::Bool(enabled))
}

fn dnd_argv(enabled: bool) -> Vec<String> {
    vec![
        "notifications".to_string(),
        "dnd".to_string(),
        "set".to_string(),
        if enabled { "on" } else { "off" }.to_string(),
    ]
}

/// Send the notifications DND command to a live instance, falling back to the
/// persisted state file when no instance is serving notifications.
pub fn set_dnd_at(paths: &Paths, enabled: bool) -> bool {
    if dispatch_at(paths, &dnd_argv(enabled)) {
        return true;
    }
    write_dnd_enabled_at(paths, enabled)
}

struct NotifyJob {
    paths: Option<Paths>,
    argv: Vec<String>,
}

pub struct NotificationsDomain {
    paths: Option<Paths>,
    events: Arc<Mutex<Vec<DomainEvent>>>,
    wake: Option<WakeFlag>,
    worker: Option<std::sync::mpsc::Sender<NotifyJob>>,
}

impl Default for NotificationsDomain {
    fn default() -> Self {
        Self {
            paths: None,
            events: Arc::new(Mutex::new(Vec::new())),
            wake: None,
            worker: None,
        }
    }
}

impl NotificationsDomain {
    pub fn for_paths(paths: &Paths) -> Self {
        Self {
            paths: Some(paths.clone()),
            ..Self::default()
        }
    }

    fn resolve_paths(&self) -> Option<Paths> {
        self.paths.clone().or_else(|| Paths::from_env().ok())
    }

    fn enqueue(&mut self, paths: Option<Paths>, argv: Vec<String>) {
        if self.worker.is_none() {
            let (sender, receiver) = std::sync::mpsc::channel::<NotifyJob>();
            std::thread::spawn(move || {
                while let Ok(job) = receiver.recv() {
                    let paths = job.paths.or_else(|| Paths::from_env().ok());
                    if let Some(paths) = paths {
                        let _ = dispatch_at(&paths, &job.argv);
                    }
                }
            });
            self.worker = Some(sender);
        }
        if let Some(sender) = &self.worker {
            let _ = sender.send(NotifyJob { paths, argv });
        }
    }

    fn queue_dnd(&self, enabled: bool) {
        self.events
            .lock()
            .expect("notifications events lock")
            .push(DomainEvent::new("dndEnabled", Value::Bool(enabled)));
        notify_wake(&self.wake);
    }

    fn reject_args(&self, member: &str, args: &[Value]) -> Result<(), AppletError> {
        if args.first().is_some_and(|value| !value.is_null()) {
            return Err(AppletError {
                kind: AppletErrorKind::BadArg,
                message: format!("{member} takes no arguments"),
            });
        }
        Ok(())
    }
}

impl Domain for NotificationsDomain {
    fn name(&self) -> &'static str {
        "notifications"
    }

    fn members(&self) -> &'static [&'static str] {
        &["toggleCentre", "isDndEnabled", "setDnd"]
    }

    fn needs_poll(&self) -> bool {
        false
    }

    fn take_events(&mut self) -> Vec<DomainEvent> {
        std::mem::take(&mut *self.events.lock().expect("notifications events lock"))
    }

    fn attach_wake(&mut self, wake: WakeFlag) {
        self.wake = Some(wake);
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("notifications", member);
        }
        match member {
            "toggleCentre" => {
                self.reject_args(member, args)?;
                let paths = self.resolve_paths();
                self.enqueue(
                    paths,
                    vec!["notifications".to_string(), "toggle-centre".to_string()],
                );
                Ok(Value::Null)
            }
            "isDndEnabled" => {
                self.reject_args(member, args)?;
                let enabled = self
                    .resolve_paths()
                    .is_some_and(|paths| dnd_enabled_at(&paths));
                Ok(Value::Bool(enabled))
            }
            "setDnd" => {
                let paths = self.resolve_paths();
                let desired = match args.first() {
                    Some(Value::Bool(value)) => *value,
                    Some(Value::String(value)) if value == "on" || value == "true" => true,
                    Some(Value::String(value)) if value == "off" || value == "false" => false,
                    Some(Value::String(value)) if value == "toggle" => {
                        !paths.as_ref().is_some_and(dnd_enabled_at)
                    }
                    _ => {
                        return Err(AppletError {
                            kind: AppletErrorKind::BadArg,
                            message: "setDnd takes a boolean or on|off|toggle".to_string(),
                        });
                    }
                };
                if let Some(paths) = paths {
                    let _ = write_dnd_enabled_at(&paths, desired);
                    let argv = dnd_argv(desired);
                    self.enqueue(Some(paths), argv);
                }
                self.queue_dnd(desired);
                Ok(Value::Bool(desired))
            }
            _ => unknown("notifications", member),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::net::UnixListener;
    use std::sync::mpsc;
    use tinshell_ipc::{MAX_FRAME_BYTES, Response, read_frame, write_frame};
    use tinshell_paths::MapEnv;
    use tinshell_test_support::ShortTempDir;

    fn test_paths(name: &str) -> (Paths, ShortTempDir) {
        let dir = ShortTempDir::new(name);
        let env = MapEnv::new()
            .with("HOME", dir.join("home").to_string_lossy())
            .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
            .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
            .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
            .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
            .with(
                "XDG_RUNTIME_DIR",
                dir.join("runtime-home").to_string_lossy(),
            )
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
            );
        let paths = Paths::resolve(&env).unwrap();
        std::fs::create_dir_all(&paths.runtime_dir).unwrap();
        (paths, dir)
    }

    #[test]
    fn toggle_centre_at_dispatches_to_a_live_instance_socket() {
        let (paths, dir) = test_paths("dispatch");
        let socket = paths.instance_socket_path("shell");
        let listener = UnixListener::bind(&socket).unwrap();
        let (sent, received) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let request: Request = read_frame(&mut stream, MAX_FRAME_BYTES).unwrap();
            sent.send(request.call.clone()).unwrap();
            let response = Response::new(request.id, Reply::text("ok"));
            write_frame(&mut stream, &response, MAX_FRAME_BYTES).unwrap();
        });
        assert!(toggle_centre_at(&paths));
        server.join().unwrap();
        assert_eq!(
            received.recv().unwrap(),
            Call::Invoke {
                argv: vec!["notifications".to_string(), "toggle-centre".to_string()],
            }
        );
        drop(dir);
    }

    #[test]
    fn set_dnd_at_dispatches_to_a_live_instance_socket() {
        let (paths, dir) = test_paths("dnd-dispatch");
        let socket = paths.instance_socket_path("shell");
        let listener = UnixListener::bind(&socket).unwrap();
        let (sent, received) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let request: Request = read_frame(&mut stream, MAX_FRAME_BYTES).unwrap();
            sent.send(request.call.clone()).unwrap();
            let response = Response::new(request.id, Reply::text("ok"));
            write_frame(&mut stream, &response, MAX_FRAME_BYTES).unwrap();
        });
        assert!(set_dnd_at(&paths, true));
        server.join().unwrap();
        assert_eq!(
            received.recv().unwrap(),
            Call::Invoke {
                argv: vec![
                    "notifications".to_string(),
                    "dnd".to_string(),
                    "set".to_string(),
                    "on".to_string(),
                ],
            }
        );
        drop(dir);
    }

    #[test]
    fn set_dnd_at_persists_to_the_state_file_without_a_live_instance() {
        let (paths, dir) = test_paths("dnd-state");
        assert!(!dnd_enabled_at(&paths));
        assert!(set_dnd_at(&paths, true));
        assert!(dnd_enabled_at(&paths));
        assert!(set_dnd_at(&paths, false));
        assert!(!dnd_enabled_at(&paths));
        drop(dir);
    }

    #[test]
    fn domain_reads_and_updates_dnd_state_with_events() {
        let (paths, dir) = test_paths("dnd-domain");
        let wake = WakeFlag::new();
        let mut domain = NotificationsDomain::for_paths(&paths);
        domain.attach_wake(wake.clone());
        assert_eq!(domain.call("isDndEnabled", &[]).unwrap(), json!(false));
        assert_eq!(domain.call("setDnd", &[json!(true)]).unwrap(), json!(true));
        assert!(wake.load(std::sync::atomic::Ordering::SeqCst));
        assert!(dnd_enabled_at(&paths));
        let events = domain.take_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].member, "dndEnabled");
        assert_eq!(events[0].value, json!(true));
        write_dnd_enabled_at(&paths, false);
        assert_eq!(domain.call("isDndEnabled", &[]).unwrap(), json!(false));
        write_dnd_enabled_at(&paths, true);
        assert_eq!(
            domain.call("setDnd", &[json!("toggle")]).unwrap(),
            json!(false)
        );
        assert!(!dnd_enabled_at(&paths));
        drop(dir);
    }

    #[test]
    fn domain_rejects_unknown_members_and_arguments() {
        let mut domain = NotificationsDomain::default();
        assert_eq!(
            domain.call("nope", &[]).unwrap_err().kind,
            AppletErrorKind::UnknownPath
        );
        assert_eq!(
            domain.call("toggleCentre", &[json!(1)]).unwrap_err().kind,
            AppletErrorKind::BadArg
        );
        assert_eq!(
            domain.call("setDnd", &[]).unwrap_err().kind,
            AppletErrorKind::BadArg
        );
    }
}
