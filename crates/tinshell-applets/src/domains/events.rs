//! Event watchers for domains whose OS source pushes changes.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tinshell_services::fs_watch::PathWatch;

use super::DomainEvent;
use super::workspaces::event_workspace_id;

/// Notifier callback that wakes the host event loop.
pub type WakeNotifier = Arc<dyn Fn() + Send + Sync>;

/// Shared wake flag with an optional eventfd notifier for queued work.
#[derive(Clone)]
pub struct WakeFlag {
    flag: Arc<AtomicBool>,
    notifier: Arc<Mutex<Option<WakeNotifier>>>,
}

impl WakeFlag {
    pub fn new() -> Self {
        Self::from(Arc::new(AtomicBool::new(false)))
    }

    pub fn signal(&self) {
        self.flag.store(true, Ordering::SeqCst);
        let notifier = self.notifier.lock().expect("wake notifier lock").clone();
        if let Some(notifier) = notifier {
            notifier();
        }
    }

    pub fn attach_notifier(&self, notifier: WakeNotifier) {
        *self.notifier.lock().expect("wake notifier lock") = Some(notifier);
    }

    pub fn load(&self, order: Ordering) -> bool {
        self.flag.load(order)
    }

    pub fn swap(&self, value: bool, order: Ordering) -> bool {
        self.flag.swap(value, order)
    }
}

impl From<Arc<AtomicBool>> for WakeFlag {
    fn from(flag: Arc<AtomicBool>) -> Self {
        Self {
            flag,
            notifier: Arc::new(Mutex::new(None)),
        }
    }
}

impl Default for WakeFlag {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) fn notify_wake(wake: &Option<WakeFlag>) {
    if let Some(flag) = wake {
        flag.signal();
    }
}

/// Live OS watchers stay out of test and isolated development processes.
pub fn watchers_enabled() -> bool {
    !cfg!(test) && std::env::var("TINSHELL_DEV").ok().as_deref() != Some("1")
}

/// One line-oriented OS watcher delivering parsed domain events.
pub struct DbusWatch {
    receiver: Receiver<DomainEvent>,
    stop: Arc<AtomicBool>,
    child: Option<Child>,
    join: Option<std::thread::JoinHandle<()>>,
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
        if let Some(child) = self.child.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn dbus_monitor_command(destination: &str) -> Command {
    let mut command = Command::new("gdbus");
    command.args(["monitor", "--system", "--dest", destination]);
    command
}

/// Watch every system-bus signal from `destination` and emit one event per line.
pub fn spawn_dbus_watch(
    destination: &str,
    member: &'static str,
    wake: Option<WakeFlag>,
) -> Option<DbusWatch> {
    if !watchers_enabled() {
        return None;
    }
    spawn_command_watch(
        dbus_monitor_command(destination),
        member,
        |_| Some(json!({"event": [true]})),
        wake,
    )
}

/// Watch `pactl subscribe` events and forward parsed lines.
pub fn spawn_pactl_watch(
    member: &'static str,
    parser: impl FnMut(&str) -> Option<Value> + Send + 'static,
    wake: Option<WakeFlag>,
) -> Option<DbusWatch> {
    if !watchers_enabled() {
        return None;
    }
    let mut command = Command::new("pactl");
    command.arg("subscribe");
    spawn_command_watch(command, member, parser, wake)
}

/// Watch kernel backlight uevents and forward parsed lines.
pub fn spawn_udev_backlight_watch(
    member: &'static str,
    parser: impl FnMut(&str) -> Option<Value> + Send + 'static,
    wake: Option<WakeFlag>,
) -> Option<DbusWatch> {
    if !watchers_enabled() {
        return None;
    }
    let mut command = Command::new("udevadm");
    command.args(["monitor", "--kernel", "--subsystem-match=backlight"]);
    spawn_command_watch(command, member, parser, wake)
}

/// Watch session-bus signals matching `rules` with `dbus-monitor`.
pub fn spawn_session_dbus_watch(
    rules: &[String],
    member: &'static str,
    parser: impl FnMut(&str) -> Option<Value> + Send + 'static,
    wake: Option<WakeFlag>,
) -> Option<DbusWatch> {
    if !watchers_enabled() {
        return None;
    }
    let mut command = Command::new("dbus-monitor");
    command.arg("--session");
    for rule in rules {
        command.arg(rule);
    }
    spawn_command_watch(command, member, parser, wake)
}

/// Watch one file for settled changes: after the signature stops changing for
/// `settle`, `reader` runs and its value is forwarded.
pub fn spawn_file_watch(
    path: std::path::PathBuf,
    member: &'static str,
    settle: Duration,
    reader: impl Fn(&std::path::Path) -> Value + Send + 'static,
    wake: Option<WakeFlag>,
) -> Option<DbusWatch> {
    if !watchers_enabled() {
        return None;
    }
    spawn_file_watch_inner(path, member, settle, reader, wake)
}

type FileSignature = (u64, i64, i64);
type PendingFileWrite = (Option<FileSignature>, std::time::Instant);

fn file_signature(path: &std::path::Path) -> Option<FileSignature> {
    use std::os::unix::fs::MetadataExt;
    let metadata = std::fs::metadata(path).ok()?;
    Some((metadata.len(), metadata.mtime(), metadata.mtime_nsec()))
}

const FILE_WATCH_SAFETY_POLL: Duration = Duration::from_millis(500);
const FILE_WATCH_FALLBACK_POLL: Duration = Duration::from_millis(100);
const FILE_WATCH_STOP_SLICE: Duration = Duration::from_millis(200);

fn spawn_file_watch_inner(
    path: std::path::PathBuf,
    member: &'static str,
    settle: Duration,
    reader: impl Fn(&std::path::Path) -> Value + Send + 'static,
    wake: Option<WakeFlag>,
) -> Option<DbusWatch> {
    let (sender, receiver) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = stop.clone();
    let join = std::thread::Builder::new()
        .name(format!("tinshell-{member}-watch"))
        .spawn(move || {
            let mut settled = file_signature(&path);
            let mut pending: Option<PendingFileWrite> = None;
            let mut watch = PathWatch::new(&path);
            let mut next_retry = std::time::Instant::now() + FILE_WATCH_FALLBACK_POLL;
            while !thread_stop.load(Ordering::SeqCst) {
                let now = std::time::Instant::now();
                if watch.is_none() && now >= next_retry {
                    watch = PathWatch::new(&path);
                    next_retry = now + FILE_WATCH_FALLBACK_POLL;
                }
                let check_deadline = pending
                    .as_ref()
                    .map(|(_, deadline)| *deadline)
                    .unwrap_or_else(|| now + FILE_WATCH_SAFETY_POLL);
                while !thread_stop.load(Ordering::SeqCst) {
                    let now = std::time::Instant::now();
                    if now >= check_deadline {
                        break;
                    }
                    let slice = (check_deadline - now).min(FILE_WATCH_STOP_SLICE);
                    if let Some(path_watch) = &watch {
                        if path_watch.wait(Some(slice)) {
                            break;
                        }
                    } else {
                        std::thread::sleep(slice.min(FILE_WATCH_FALLBACK_POLL));
                    }
                }
                if thread_stop.load(Ordering::SeqCst) {
                    break;
                }
                let current = file_signature(&path);
                match &pending {
                    Some((signature, deadline)) if *signature == current => {
                        if std::time::Instant::now() >= *deadline {
                            pending = None;
                            settled = current;
                            let value = reader(&path);
                            if sender.send(DomainEvent::new(member, value)).is_err() {
                                break;
                            }
                            notify_wake(&wake);
                        }
                    }
                    _ if settled != current => {
                        pending = Some((current, std::time::Instant::now() + settle));
                    }
                    _ => pending = None,
                }
            }
        })
        .ok()?;
    Some(DbusWatch {
        receiver,
        stop,
        child: None,
        join: Some(join),
    })
}

fn spawn_command_watch(
    mut command: Command,
    member: &'static str,
    mut parse: impl FnMut(&str) -> Option<Value> + Send + 'static,
    wake: Option<WakeFlag>,
) -> Option<DbusWatch> {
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
    let join = std::thread::Builder::new()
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
                let Some(value) = parse(&line) else {
                    continue;
                };
                if sender.send(DomainEvent::new(member, value)).is_err() {
                    break;
                }
                notify_wake(&wake);
            }
        })
        .ok()?;
    Some(DbusWatch {
        receiver,
        stop,
        child: Some(child),
        join: Some(join),
    })
}

#[cfg(test)]
pub(crate) fn spawn_test_watch(script: &str, member: &'static str) -> Option<DbusWatch> {
    spawn_test_filtered_watch(script, member, |_| Some(json!({"event": [true]})))
}

#[cfg(test)]
pub(crate) fn spawn_test_filtered_watch(
    script: &str,
    member: &'static str,
    parser: impl FnMut(&str) -> Option<Value> + Send + 'static,
) -> Option<DbusWatch> {
    let mut command = Command::new("sh");
    command.args(["-c", script]);
    spawn_command_watch(command, member, parser, None)
}

#[cfg(test)]
pub(crate) fn spawn_test_channel_watch() -> (DbusWatch, mpsc::Sender<DomainEvent>) {
    let (sender, receiver) = mpsc::channel();
    (
        DbusWatch {
            receiver,
            stop: Arc::new(AtomicBool::new(false)),
            child: None,
            join: None,
        },
        sender,
    )
}

#[cfg(test)]
pub(crate) fn spawn_test_file_watch(
    path: std::path::PathBuf,
    member: &'static str,
    settle: Duration,
    reader: impl Fn(&std::path::Path) -> Value + Send + 'static,
) -> Option<DbusWatch> {
    spawn_file_watch_inner(path, member, settle, reader, None)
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

/// Parse one socket2 line into a workspace event. Relevant lines without a
/// numeric id carry a null id so consumers fall back to a fresh state fetch.
pub fn workspace_event_from_line(line: &str) -> Option<DomainEvent> {
    match event_workspace_id(line)? {
        Some(id) => Some(DomainEvent::new(
            "onWorkspaceEvents",
            json!({"event": [id]}),
        )),
        None => Some(DomainEvent::new(
            "onWorkspaceEvents",
            json!({"event": [null]}),
        )),
    }
}

/// Watch Hyprland's socket2 stream and reconnect with capped backoff.
pub fn spawn_workspace_watch(wake: Option<WakeFlag>) -> Option<WorkspaceWatch> {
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
                            if let Some(event) = workspace_event_from_line(&line) {
                                if sender.send(event).is_err() {
                                    return;
                                }
                                notify_wake(&wake);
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
pub(crate) fn spawn_test_workspace_watch(script: &str) -> Option<WorkspaceWatch> {
    use std::io::BufRead;
    use std::process::{Command, Stdio};
    let mut command = Command::new("sh");
    command.args(["-c", script]);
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
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if thread_stop.load(Ordering::SeqCst) {
                break;
            }
            if let Some(event) = workspace_event_from_line(&line)
                && sender.send(event).is_err()
            {
                break;
            }
        }
        let _ = child.wait();
    });
    Some(WorkspaceWatch { receiver, stop })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_event_lines_keep_numeric_ids_and_null_fallback_markers() {
        let event = workspace_event_from_line("workspace>>7\n").expect("workspace event");
        assert_eq!(event.member, "onWorkspaceEvents");
        assert_eq!(event.value, json!({"event": [7]}));
        let named = workspace_event_from_line("workspace>>special").expect("fallback event");
        assert_eq!(named.value, json!({"event": [null]}));
        let reload = workspace_event_from_line("configreload>>").expect("config reload event");
        assert_eq!(reload.value, json!({"event": [null]}));
        let mon = workspace_event_from_line("focusedmon>>DP-1,name").expect("focusedmon event");
        assert_eq!(mon.value, json!({"event": [null]}));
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
        assert!(spawn_dbus_watch("org.bluez", "subscribeBluetoothStatus", None).is_none());
        assert!(
            spawn_dbus_watch(
                "org.freedesktop.UPower.PowerProfiles",
                "onProfileChanged",
                None
            )
            .is_none()
        );
        assert!(spawn_workspace_watch(None).is_none());
        assert!(
            spawn_file_watch(
                std::path::PathBuf::from("/tmp/never-watched"),
                "demo",
                Duration::from_millis(10),
                |_| json!(null),
                None
            )
            .is_none()
        );
    }
    #[test]
    fn file_watch_delivers_settled_change_without_idle_reads() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-file-watch-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("value.json");
        std::fs::write(&path, "one").unwrap();
        let reads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = std::sync::Arc::clone(&reads);
        let watch = spawn_test_file_watch(
            path.clone(),
            "demoFile",
            Duration::from_millis(20),
            move |path| {
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                json!(std::fs::read_to_string(path).unwrap_or_default())
            },
        )
        .expect("file watch spawns");
        std::thread::sleep(Duration::from_millis(300));
        assert!(watch.drain().is_empty());
        assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 0);
        std::fs::write(&path, "two").unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let mut events = Vec::new();
        while events.is_empty() && std::time::Instant::now() < deadline {
            events.extend(watch.drain());
            if events.is_empty() {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].value, json!("two"));
        assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 1);
        std::thread::sleep(Duration::from_millis(300));
        assert!(watch.drain().is_empty());
        assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 1);
        drop(watch);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn filtered_test_watch_parses_lines_and_skips_unmatched_ones() {
        let watch = spawn_test_filtered_watch("printf 'skip\\nkeep=7\\n'", "demoMember", |line| {
            line.strip_prefix("keep=")
                .and_then(|raw| raw.trim().parse::<i64>().ok())
                .map(|id| json!({"event": [id]}))
        })
        .expect("filtered test watch spawns");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut events = Vec::new();
        while events.is_empty() && std::time::Instant::now() < deadline {
            events.extend(watch.drain());
            if events.is_empty() {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].member, "demoMember");
        assert_eq!(events[0].value, json!({"event": [7]}));
    }

    #[test]
    fn workspace_fallback_lines_emit_null_markers() {
        let event = workspace_event_from_line("workspace>>special").expect("fallback");
        assert_eq!(event.value, json!({"event": [null]}));
        let reload = workspace_event_from_line("configreload>>").expect("reload");
        assert_eq!(reload.value, json!({"event": [null]}));
        assert!(workspace_event_from_line("activewindow>>kitty").is_none());
    }
}
