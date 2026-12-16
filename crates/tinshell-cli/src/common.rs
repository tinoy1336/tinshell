//! Shared CLI helpers: app catalogue, environment block, live probes and
//! bounded subprocess calls.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Output, Stdio};
use std::time::{Duration, Instant};

use tinshell_ipc::protocol::{Call, Reply, Request, Response};
use tinshell_ipc::{MAX_FRAME_BYTES, exchange};
use tinshell_paths::{Deployment, Paths};

/// Long-running apps hosted by the shell preset.
pub const LONG_RUNNING_APPS: &[&str] = &[
    "dock",
    "launcher",
    "notifications",
    "keyboard",
    "clipboard",
    "promptd",
    "portal",
    "polkit",
];

/// Apps registered on demand in a resident instance.
pub const LAZY_APPS: &[&str] = &["notes", "files", "annotate", "media"];

/// Every app the host accepts in a set.
pub const ALL_APPS: &[&str] = &[
    "dock",
    "launcher",
    "notifications",
    "keyboard",
    "clipboard",
    "promptd",
    "portal",
    "polkit",
    "notes",
    "files",
    "annotate",
    "media",
];

/// Canonical app order for host mounts and debug output.
pub const CANONICAL_ORDER: &[&str] = ALL_APPS;

/// Session identity block exported to every spawned host.
pub const SESSION_ENV: &[(&str, &str)] = &[
    ("WAYLAND_DISPLAY", "wayland-1"),
    ("DISPLAY", ":0"),
    ("XDG_CURRENT_DESKTOP", "Hyprland"),
    ("XDG_SESSION_TYPE", "wayland"),
    ("XDG_SESSION_DESKTOP", "Hyprland"),
    (
        "DESKTOP_SESSION",
        "/usr/share/wayland-sessions/hyprland.desktop",
    ),
    ("MOZ_ENABLE_WAYLAND", "1"),
    ("_JAVA_AWT_WM_NONREPARENTING", "1"),
    (
        "__EGL_VENDOR_LIBRARY_FILENAMES",
        "/usr/share/glvnd/egl_vendor.d/50_mesa.json",
    ),
    (
        "VK_ICD_FILENAMES",
        "/usr/share/vulkan/icd.d/radeon_icd.json",
    ),
];

/// Manifest service unit for an app that ships a development unit.
pub fn manifest_unit(app: &str) -> Option<&'static str> {
    match app {
        "promptd" => Some("tinshell-promptd.service"),
        "portal" => Some("tinshell-portal.service"),
        "polkit" => Some("tinshell-polkit.service"),
        _ => None,
    }
}

/// A live instance and the namespaces it answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveInstance {
    pub name: String,
    pub namespaces: Vec<String>,
}

/// Apply the session identity block to a command.
pub fn apply_session_env(command: &mut Command) {
    for (key, value) in SESSION_ENV {
        command.env(key, value);
    }
}

/// Whether an app is lazy.
pub fn is_lazy_app(app: &str) -> bool {
    LAZY_APPS.contains(&app)
}

/// Resolve the workspace tree root from the environment or executable path.
pub fn tree_root() -> PathBuf {
    if let Ok(value) = std::env::var("TINSHELL_HOME")
        && value.starts_with('/')
    {
        return PathBuf::from(value);
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(root) = find_tree_ancestor(&exe)
    {
        return root;
    }
    if let Ok(cwd) = std::env::current_dir()
        && let Some(root) = find_tree_ancestor(&cwd)
    {
        return root;
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn find_tree_ancestor(path: &Path) -> Option<PathBuf> {
    let mut current = Some(path);
    while let Some(ancestor) = current {
        if ancestor.join("Cargo.toml").is_file() && ancestor.join("scripts").is_dir() {
            return Some(ancestor.to_path_buf());
        }
        current = ancestor.parent();
    }
    None
}

/// Locate a compiled tinshell binary.
pub fn bin_path(name: &str) -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("TINSHELL_BIN_DIR")
        && !dir.is_empty()
    {
        let candidate = PathBuf::from(&dir).join(name);
        if executable_file(&candidate) {
            return Some(candidate);
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let candidate = dir.join(name);
        if executable_file(&candidate) {
            return Some(candidate);
        }
    }
    let root = tree_root();
    [
        root.join("target/release").join(name),
        root.join("target/debug").join(name),
    ]
    .into_iter()
    .find(|candidate| executable_file(candidate))
}

fn executable_file(path: &Path) -> bool {
    path.metadata()
        .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

/// Probe one instance socket and return its namespaces.
pub fn probe_namespaces(paths: &Paths, instance: &str) -> Option<Vec<String>> {
    let socket = paths.instance_socket_path(instance);
    let response = probe_call(&socket, Call::ListNamespaces)?;
    namespaces_from_reply(&response.reply)
}

/// Probe one instance and return loaded lazy apps.
pub fn probe_lazy_loaded(paths: &Paths, instance: &str) -> Option<Vec<String>> {
    let socket = paths.instance_socket_path(instance);
    let response = probe_call(&socket, Call::LazyStatus)?;
    match response.reply {
        Reply::Json { value } => value
            .get("loaded")
            .and_then(serde_json::Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_string))
                    .collect()
            }),
        Reply::Text { text } => Some(
            text.split_whitespace()
                .map(str::to_string)
                .collect::<Vec<String>>(),
        ),
        _ => None,
    }
}

fn probe_call(socket: &Path, call: Call) -> Option<Response> {
    let stream = UnixStream::connect(socket).ok()?;
    let timeout = Duration::from_secs(2);
    stream.set_read_timeout(Some(timeout)).ok()?;
    stream.set_write_timeout(Some(timeout)).ok()?;
    let mut reader = stream.try_clone().ok()?;
    let mut writer = stream;
    exchange(&mut reader, &mut writer, &Request::new(1, call)).ok()
}

fn namespaces_from_reply(reply: &Reply) -> Option<Vec<String>> {
    match reply {
        Reply::Json { value } => value
            .get("namespaces")
            .and_then(serde_json::Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_string))
                    .collect()
            }),
        _ => None,
    }
}

/// Socket filename prefix for the current deployment.
pub fn socket_prefix(deployment: Deployment) -> &'static str {
    match deployment {
        Deployment::Production => "instance-",
        Deployment::Development => "v2-instance-",
    }
}

/// List live instances that answer the namespace request, sorted by name.
pub fn live_instances(paths: &Paths) -> Vec<LiveInstance> {
    let Ok(entries) = fs::read_dir(&paths.runtime_dir) else {
        return Vec::new();
    };
    let prefix = socket_prefix(paths.deployment);
    let mut names = Vec::new();
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(text) = file_name.to_str() else {
            continue;
        };
        let Some(rest) = text.strip_prefix(prefix) else {
            continue;
        };
        let Some(name) = rest.strip_suffix(".sock") else {
            continue;
        };
        if !name.is_empty() {
            names.push(name.to_string());
        }
    }
    names.sort();
    names.dedup();
    let mut live = Vec::new();
    for name in names {
        if let Some(namespaces) = probe_namespaces(paths, &name) {
            live.push(LiveInstance { name, namespaces });
        }
    }
    live
}

/// Find a live host that serves an app.
pub fn hosted_by<'a>(live: &'a [LiveInstance], app: &str) -> Option<&'a LiveInstance> {
    live.iter()
        .find(|instance| instance.namespaces.iter().any(|ns| ns == app))
}

/// Run a command with captured output and a wall-clock timeout.
pub fn output_timeout(program: &str, args: &[&str], timeout: Duration) -> Result<Output, String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("{program}: {error}"))?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{program}: timed out"));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(error) => return Err(format!("{program}: {error}")),
        }
    }
    child
        .wait_with_output()
        .map_err(|error| format!("{program}: {error}"))
}

/// Run a command with inherited output and a wall-clock timeout.
pub fn status_timeout(
    program: &str,
    args: &[&str],
    timeout: Duration,
) -> Result<ExitStatus, String> {
    let mut child = Command::new(program)
        .args(args)
        .spawn()
        .map_err(|error| format!("{program}: {error}"))?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{program}: timed out"));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(error) => return Err(format!("{program}: {error}")),
        }
    }
}

/// Query systemd's active state for a unit, or None when unavailable.
pub fn unit_active_state(unit: &str) -> Option<String> {
    let output = output_timeout(
        "systemctl",
        &["--user", "is-active", unit],
        Duration::from_secs(3),
    )
    .ok()?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// Validate an instance name against the systemd and D-Bus safe charset.
pub fn valid_instance_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// Validate an app name against the catalogue.
pub fn known_app(app: &str) -> bool {
    ALL_APPS.contains(&app)
}

/// Load a parsed reply from a socket with the shared client timeout.
pub fn send_call(
    paths: &Paths,
    instance: &str,
    call: Call,
) -> Result<Response, tinshell_ipc::ClientError> {
    tinshell_ipc::send_call(&paths.instance_socket_path(instance), 1, call)
}

/// Frame size shared by CLI requests.
pub fn max_frame() -> usize {
    MAX_FRAME_BYTES
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_paths::MapEnv;

    fn dev_paths(dir: &Path) -> Paths {
        Paths::resolve(
            &MapEnv::new()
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
                .with(
                    "TINSHELL_ROUTE_LOCK_DIR",
                    dir.join("locks").to_string_lossy(),
                ),
        )
        .unwrap()
    }

    #[test]
    fn app_catalogue_matches_shell_preset_and_lazy_set() {
        assert_eq!(LONG_RUNNING_APPS.len(), 8);
        assert_eq!(LAZY_APPS.len(), 4);
        for app in LONG_RUNNING_APPS {
            assert!(known_app(app));
            assert!(!is_lazy_app(app));
        }
        for app in LAZY_APPS {
            assert!(known_app(app));
            assert!(is_lazy_app(app));
        }
        assert_eq!(manifest_unit("portal"), Some("tinshell-portal.service"));
        assert_eq!(manifest_unit("dock"), None);
    }

    #[test]
    fn session_env_block_has_no_gtk_or_bundle_variables() {
        let keys: Vec<&str> = SESSION_ENV.iter().map(|(key, _)| *key).collect();
        assert!(keys.contains(&"WAYLAND_DISPLAY"));
        assert!(keys.contains(&"DISPLAY"));
        assert!(keys.contains(&"DESKTOP_SESSION"));
        assert!(!keys.contains(&"GSK_RENDERER"));
        assert!(!keys.contains(&"TINSHELL_HOST_ENTRY"));
        assert!(!keys.contains(&"TINSHELL_BUNDLE_CACHE"));
    }

    #[test]
    fn instance_name_validation_matches_safe_charset() {
        assert!(valid_instance_name("shell"));
        assert!(valid_instance_name("dock.notes"));
        assert!(valid_instance_name("v2-dev_1"));
        assert!(!valid_instance_name(""));
        assert!(!valid_instance_name("bad name"));
        assert!(!valid_instance_name("bad/name"));
    }

    #[test]
    fn live_instance_scan_reads_only_socket_names() {
        let dir = std::env::temp_dir().join(format!("tinshell-cli-live-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = dev_paths(&dir);
        fs::create_dir_all(&paths.runtime_dir).unwrap();
        fs::write(paths.runtime_dir.join("v2-instance-shell.sock"), b"").unwrap();
        fs::write(paths.runtime_dir.join("v2-instance-dock.txt"), b"").unwrap();
        assert!(live_instances(&paths).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn socket_prefix_differs_between_deployments() {
        assert_eq!(socket_prefix(Deployment::Production), "instance-");
        assert_eq!(socket_prefix(Deployment::Development), "v2-instance-");
    }

    #[test]
    fn tree_ancestor_finds_workspace_root_shape() {
        let dir = std::env::temp_dir().join(format!("tinshell-cli-root-{}", std::process::id()));
        let nested = dir.join("target/debug");
        fs::create_dir_all(nested.join("..")).unwrap();
        fs::create_dir_all(dir.join("scripts")).unwrap();
        fs::write(dir.join("Cargo.toml"), b"[workspace]\n").unwrap();
        fs::create_dir_all(&nested).unwrap();
        assert_eq!(
            find_tree_ancestor(&nested.join("tinshell-host")),
            Some(dir.clone())
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
