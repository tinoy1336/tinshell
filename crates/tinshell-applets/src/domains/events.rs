//! Event watchers for domains whose OS source pushes changes.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use serde_json::json;

use super::DomainEvent;
use super::workspaces::event_workspace_id;

/// Live OS watchers stay out of test and isolated development processes.
pub fn watchers_enabled() -> bool {
    !cfg!(test) && std::env::var("TINSHELL_DEV").ok().as_deref() != Some("1")
}

/// One D-Bus signal watcher backed by `gdbus monitor`.
pub struct DbusWatch {
    receiver: Receiver<DomainEvent>,
    stop: Arc<AtomicBool>,
    child: Child,
}

impl DbusWatch {
    pub fn drain(&self) -> Vec<DomainEvent> {
        let mut events = Vec::new();
        while let Ok(event) = self.receiver.try_recv() {
            events.push(event);
        }
        events
    }
}

impl Drop for DbusWatch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn dbus_monitor_command(destination: &str) -> Command {
    let mut command = Command::new("gdbus");
    command.args(["monitor", "--system", "--dest", destination]);
    command
}

/// Watch every system-bus signal from `destination` and emit one event per line.
pub fn spawn_dbus_watch(destination: &str, member: &'static str) -> Option<DbusWatch> {
    if !watchers_enabled() {
        return None;
    }
    spawn_command_watch(dbus_monitor_command(destination), member)
}

fn spawn_command_watch(mut command: Command, member: &'static str) -> Option<DbusWatch> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let (sender, receiver) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = stop.clone();
    std::thread::Builder::new()
        .name(format!("tinshell-{member}-watch"))
        .spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                if thread_stop.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(line) = line else {
                    break;
                };
                if line.trim().is_empty() {
                    continue;
                }
                if sender
                    .send(DomainEvent::new(member, json!({"event": [true]})))
                    .is_err()
                {
                    break;
                }
            }
        })
        .ok()?;
    Some(DbusWatch {
        receiver,
        stop,
        child,
    })
}

#[cfg(test)]
pub(crate) fn spawn_test_watch(script: &str, member: &'static str) -> Option<DbusWatch> {
    let mut command = Command::new("sh");
    command.args(["-c", script]);
    spawn_command_watch(command, member)
}

/// One Hyprland socket2 workspace event watcher.
pub struct WorkspaceWatch {
    receiver: Receiver<DomainEvent>,
    stop: Arc<AtomicBool>,
}

impl WorkspaceWatch {
    pub fn drain(&self) -> Vec<DomainEvent> {
        let mut events = Vec::new();
        while let Ok(event) = self.receiver.try_recv() {
            events.push(event);
        }
        events
    }
}

impl Drop for WorkspaceWatch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn workspace_socket_path() -> Option<std::path::PathBuf> {
    let signature = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?;
    let runtime = std::path::PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    Some(runtime.join("hypr").join(signature).join(".socket2.sock"))
}

/// Parse one socket2 line into a workspace event when it names one.
pub fn workspace_event_from_line(line: &str) -> Option<DomainEvent> {
    let id = event_workspace_id(line)??;
    Some(DomainEvent::new(
        "onWorkspaceEvents",
        json!({"event": [id]}),
    ))
}

/// Watch Hyprland's socket2 stream and reconnect with capped backoff.
pub fn spawn_workspace_watch() -> Option<WorkspaceWatch> {
    if !watchers_enabled() {
        return None;
    }
    let path = workspace_socket_path()?;
    let (sender, receiver) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = stop.clone();
    std::thread::Builder::new()
        .name("tinshell-workspace-watch".to_string())
        .spawn(move || {
            let mut backoff = Duration::from_millis(super::workspaces::RECONNECT_MS);
            while !thread_stop.load(Ordering::SeqCst) {
                let Ok(stream) = std::os::unix::net::UnixStream::connect(&path) else {
                    std::thread::sleep(backoff.min(Duration::from_millis(250)));
                    backoff = (backoff * 2)
                        .min(Duration::from_millis(super::workspaces::RECONNECT_MAX_MS));
                    continue;
                };
                backoff = Duration::from_millis(super::workspaces::RECONNECT_MS);
                let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                while !thread_stop.load(Ordering::SeqCst) {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) => break,
                        Ok(_) => {
                            if let Some(event) = workspace_event_from_line(&line)
                                && sender.send(event).is_err()
                            {
                                return;
                            }
                        }
                        Err(error)
                            if matches!(
                                error.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                            ) =>
                        {
                            continue;
                        }
                        Err(_) => break,
                    }
                }
            }
        })
        .ok()?;
    Some(WorkspaceWatch { receiver, stop })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_event_lines_carry_only_named_workspace_ids() {
        let event = workspace_event_from_line("workspace>>7\n").expect("workspace event");
        assert_eq!(event.member, "onWorkspaceEvents");
        assert_eq!(event.value, json!({"event": [7]}));
        assert!(workspace_event_from_line("workspace>>name").is_none());
        assert!(workspace_event_from_line("activewindow>>kitty").is_none());
    }

    #[test]
    fn dbus_monitor_arguments_target_the_system_bus_destination() {
        let command = dbus_monitor_command("org.freedesktop.NetworkManager");
        let args: Vec<String> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().to_string())
            .collect();
        assert_eq!(
            args,
            vec![
                "monitor".to_string(),
                "--system".to_string(),
                "--dest".to_string(),
                "org.freedesktop.NetworkManager".to_string()
            ]
        );
    }

    #[test]
    fn line_watch_forwards_each_stdout_line_as_a_domain_event() {
        let watch = spawn_test_watch("printf 'first\\nsecond\\n'", "subscribeWifiStatus")
            .expect("fake watch spawns");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut events = Vec::new();
        while events.len() < 2 && std::time::Instant::now() < deadline {
            events.extend(watch.drain());
            if events.len() < 2 {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        assert_eq!(events.len(), 2);
        assert!(
            events
                .iter()
                .all(|event| event.member == "subscribeWifiStatus")
        );
        assert_eq!(events[0].value, json!({"event": [true]}));
    }

    #[test]
    fn watchers_stay_off_in_test_processes() {
        assert!(!watchers_enabled());
        assert!(spawn_dbus_watch("org.bluez", "subscribeBluetoothStatus").is_none());
        assert!(
            spawn_dbus_watch("org.freedesktop.UPower.PowerProfiles", "onProfileChanged").is_none()
        );
        assert!(spawn_workspace_watch().is_none());
    }
}
