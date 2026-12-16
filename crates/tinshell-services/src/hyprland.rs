//! Hyprland command socket and event stream protocols.
//!
//! The command socket takes one command string and answers with text. The
//! event socket streams lines; workspace applets listen for `workspace>>`,
//! `focusedmon>>` and `configreload>>` events.

use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tinshell_paths::{Env, SystemEnv};

use crate::ServiceError;

/// Socket timeout for command exchanges.
pub const HYPRLAND_TIMEOUT: Duration = Duration::from_secs(5);

/// Resolved Hyprland socket paths for one compositor instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HyprlandPaths {
    pub command_socket: PathBuf,
    pub event_socket: PathBuf,
}

impl HyprlandPaths {
    /// Resolve socket paths from `HYPRLAND_INSTANCE_SIGNATURE` and
    /// `XDG_RUNTIME_DIR`.
    pub fn from_env(env: &dyn Env) -> Result<Self, ServiceError> {
        let signature = env.get("HYPRLAND_INSTANCE_SIGNATURE").ok_or_else(|| {
            ServiceError::Unavailable(
                "hyprland".to_string(),
                "HYPRLAND_INSTANCE_SIGNATURE is not set".to_string(),
            )
        })?;
        let runtime = env
            .get("XDG_RUNTIME_DIR")
            .filter(|value| value.starts_with('/'))
            .ok_or_else(|| {
                ServiceError::Unavailable(
                    "hyprland".to_string(),
                    "XDG_RUNTIME_DIR is not set".to_string(),
                )
            })?;
        let base = PathBuf::from(runtime).join("hypr").join(signature);
        Ok(Self {
            command_socket: base.join(".socket.sock"),
            event_socket: base.join(".socket2.sock"),
        })
    }
}

/// Client for the Hyprland command socket.
#[derive(Debug, Clone)]
pub struct HyprlandClient {
    paths: HyprlandPaths,
}

impl HyprlandClient {
    pub fn new(paths: HyprlandPaths) -> Self {
        Self { paths }
    }

    /// Resolve paths from the process environment.
    pub fn from_process_env() -> Result<Self, ServiceError> {
        Ok(Self::new(HyprlandPaths::from_env(&SystemEnv)?))
    }

    pub fn paths(&self) -> &HyprlandPaths {
        &self.paths
    }

    /// Send one command string and return the reply text.
    pub fn query(&self, command: &str) -> Result<String, ServiceError> {
        query_socket(&self.paths.command_socket, command)
    }

    /// Dispatch one command, rejecting replies that do not start with `ok`.
    pub fn dispatch(&self, command: &str) -> Result<String, ServiceError> {
        let reply = self.query(&format!("dispatch {command}"))?;
        if reply.trim() == "ok" {
            Ok(reply)
        } else {
            Err(ServiceError::Failed(format!("hyprland: {reply}")))
        }
    }
}

fn query_socket(path: &Path, command: &str) -> Result<String, ServiceError> {
    let mut stream = UnixStream::connect(path)
        .map_err(|error| ServiceError::Unavailable("hyprland".to_string(), error.to_string()))?;
    let _ = stream.set_read_timeout(Some(HYPRLAND_TIMEOUT));
    let _ = stream.set_write_timeout(Some(HYPRLAND_TIMEOUT));
    stream
        .write_all(command.as_bytes())
        .map_err(|error| ServiceError::Failed(error.to_string()))?;
    stream
        .shutdown(Shutdown::Write)
        .map_err(|error| ServiceError::Failed(error.to_string()))?;
    let mut reply = String::new();
    stream
        .read_to_string(&mut reply)
        .map_err(|error| ServiceError::Failed(error.to_string()))?;
    Ok(reply)
}

/// Workspace-relevant event from the event socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkspaceEvent {
    Workspace(Option<i64>),
    FocusedMon(Option<i64>),
    ConfigReload,
}

/// Parse one event-socket line. Returns `None` for unrelated events.
pub fn parse_workspace_event(line: &str) -> Option<WorkspaceEvent> {
    let trimmed = line.trim_end_matches(['\n', '\r']);
    if let Some(rest) = trimmed.strip_prefix("workspace>>") {
        return Some(WorkspaceEvent::Workspace(parse_workspace_id(rest)));
    }
    if let Some(rest) = trimmed.strip_prefix("focusedmon>>") {
        let id = rest
            .rsplit_once(',')
            .and_then(|(_, right)| parse_workspace_id(right));
        return Some(WorkspaceEvent::FocusedMon(id));
    }
    if trimmed.starts_with("configreload>>") {
        return Some(WorkspaceEvent::ConfigReload);
    }
    None
}

/// Parse a positive numeric workspace id.
pub fn parse_workspace_id(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || !trimmed
            .strip_prefix('-')
            .unwrap_or(trimmed)
            .chars()
            .all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let id = trimmed.parse::<i64>().ok()?;
    (id > 0).then_some(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::thread;
    use tinshell_paths::MapEnv;

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn temp_socket() -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!(
            "tinshell-hypr-test-{}-{n}.sock",
            std::process::id()
        ))
    }

    #[test]
    fn resolves_socket_paths_from_environment() {
        let runtime = "/run/user/";
        let root = format!("{runtime}1000");
        let env = MapEnv::new()
            .with("XDG_RUNTIME_DIR", &root)
            .with("HYPRLAND_INSTANCE_SIGNATURE", "abc_123");
        let paths = HyprlandPaths::from_env(&env).unwrap();
        assert_eq!(
            paths.command_socket,
            PathBuf::from(format!("{root}/hypr/abc_123/.socket.sock"))
        );
        assert_eq!(
            paths.event_socket,
            PathBuf::from(format!("{root}/hypr/abc_123/.socket2.sock"))
        );
    }

    #[test]
    fn missing_signature_is_unavailable() {
        let runtime = format!("{}1000", "/run/user/");
        let env = MapEnv::new().with("XDG_RUNTIME_DIR", runtime);
        let error = HyprlandPaths::from_env(&env).unwrap_err();
        assert!(matches!(error, ServiceError::Unavailable(_, _)));
    }

    #[test]
    fn parses_workspace_and_focused_monitor_events() {
        assert_eq!(
            parse_workspace_event("workspace>>2\n"),
            Some(WorkspaceEvent::Workspace(Some(2)))
        );
        assert_eq!(
            parse_workspace_event("workspace>>name"),
            Some(WorkspaceEvent::Workspace(None))
        );
        assert_eq!(
            parse_workspace_event("workspace>>0"),
            Some(WorkspaceEvent::Workspace(None))
        );
        assert_eq!(
            parse_workspace_event("focusedmon>>DP-1,4"),
            Some(WorkspaceEvent::FocusedMon(Some(4)))
        );
        assert_eq!(
            parse_workspace_event("focusedmon>>DP-1"),
            Some(WorkspaceEvent::FocusedMon(None))
        );
        assert_eq!(
            parse_workspace_event("configreload>>"),
            Some(WorkspaceEvent::ConfigReload)
        );
        assert_eq!(parse_workspace_event("activewindow>>kitty"), None);
    }

    #[test]
    fn queries_a_command_socket() {
        let path = temp_socket();
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let server_path = path.clone();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut command = String::new();
            stream.read_to_string(&mut command).unwrap();
            assert_eq!(command, "dispatch workspace 2");
            stream.write_all(b"ok").unwrap();
            let _ = server_path;
        });
        let client = HyprlandClient::new(HyprlandPaths {
            command_socket: path.clone(),
            event_socket: path.with_extension("sock2"),
        });
        let reply = client.dispatch("workspace 2").unwrap();
        handle.join().unwrap();
        assert_eq!(reply, "ok");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn dispatch_rejects_non_ok_reply() {
        let path = temp_socket();
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut command = String::new();
            stream.read_to_string(&mut command).unwrap();
            stream.write_all(b"Invalid dispatcher").unwrap();
        });
        let client = HyprlandClient::new(HyprlandPaths {
            command_socket: path.clone(),
            event_socket: path.with_extension("sock2"),
        });
        let error = client.dispatch("bogus").unwrap_err();
        handle.join().unwrap();
        assert_eq!(
            error,
            ServiceError::Failed("hyprland: Invalid dispatcher".to_string())
        );
        let _ = std::fs::remove_file(&path);
    }
}
