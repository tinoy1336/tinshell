//! Notifications control-centre command relay inside the applets backend.

use std::os::unix::fs::FileTypeExt;
use std::path::PathBuf;

use serde_json::Value;
use tinshell_ipc::applets::{AppletError, AppletErrorKind};
use tinshell_ipc::{Call, Reply, Request};
use tinshell_paths::{Deployment, Paths};

use super::{Domain, unknown};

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

/// Send the notifications toggle command to the first live instance that
/// accepts it. Returns false when no live instance serves notifications.
pub fn toggle_centre_at(paths: &Paths) -> bool {
    let argv = vec!["notifications".to_string(), "toggle-centre".to_string()];
    for socket in live_socket_paths(paths) {
        let request = Request::new(1, Call::Invoke { argv: argv.clone() });
        let Ok(response) = tinshell_ipc::send_request(&socket, &request) else {
            continue;
        };
        if !matches!(response.reply, Reply::Error { .. }) {
            return true;
        }
    }
    false
}

pub struct NotificationsDomain;

impl Domain for NotificationsDomain {
    fn name(&self) -> &'static str {
        "notifications"
    }

    fn members(&self) -> &'static [&'static str] {
        &["toggleCentre"]
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("notifications", member);
        }
        if args.first().is_some_and(|value| !value.is_null()) {
            return Err(AppletError {
                kind: AppletErrorKind::BadArg,
                message: "toggleCentre takes no arguments".to_string(),
            });
        }
        std::thread::spawn(|| {
            if let Ok(paths) = Paths::from_env() {
                let _ = toggle_centre_at(&paths);
            }
        });
        Ok(Value::Null)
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

    fn test_paths(name: &str) -> Paths {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-notifications-domain-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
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
        paths
    }

    #[test]
    fn toggle_centre_at_dispatches_to_a_live_instance_socket() {
        let paths = test_paths("dispatch");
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
        let _ = std::fs::remove_dir_all(paths.runtime_dir.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn domain_rejects_unknown_members_and_arguments() {
        let mut domain = NotificationsDomain;
        assert_eq!(
            domain.call("nope", &[]).unwrap_err().kind,
            AppletErrorKind::UnknownPath
        );
        assert_eq!(
            domain.call("toggleCentre", &[json!(1)]).unwrap_err().kind,
            AppletErrorKind::BadArg
        );
    }
}
