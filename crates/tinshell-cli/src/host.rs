//! Resident host composition, lazy lifecycle, command dispatch and the host
//! lifecycle CLI.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::fs::OpenOptions;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use cairo::ImageSurface;
use serde_json::json;
use tinshell_annotate::app::AnnotateApp;
use tinshell_app::event::OutputChange;
use tinshell_app::event::{CommandResponder, IpcRequest, RuntimeEvent, WindowId};
use tinshell_app::frame_log::{self, FrameRecord, FrameRecorder};
use tinshell_app::{
    AppEnv, AppIdentity, DragStartRequest, LazyAppSpec, LazyHost, OutputEvent, OutputInfo, Runtime,
    RuntimeControl, Service, ServiceHooks, WindowApplication, WindowBinding, WindowBridge,
    WindowEvent,
};
use tinshell_clipboard::app::ClipboardApp;
use tinshell_dock::app::DockApp;
use tinshell_files::app::FilesApp;
use tinshell_files::state::FilesState;
use tinshell_ipc::{Call, ErrorKind, Reply, Request};
use tinshell_keyboard::app::KeyboardApp;
use tinshell_launcher::app::LauncherApp;
use tinshell_log::Logger;
use tinshell_media::MediaState;
use tinshell_media::app::MediaApp;
use tinshell_notes::app::NotesApp;
use tinshell_notes::state::NotesState;
use tinshell_notifications::app::NotificationsApp;
use tinshell_paths::{Deployment, Paths};
use tinshell_polkit::app::PolkitApp;
use tinshell_portal::app::PortalApp;
use tinshell_promptd::app::PromptdApp;
use tinshell_services::systemd;
use tinshell_window::CursorRole;

use crate::common::{
    ALL_APPS, CANONICAL_ORDER, LAZY_APPS, LONG_RUNNING_APPS, LiveInstance, SESSION_ENV,
    apply_session_env, bin_path, hosted_by, live_instances, status_timeout, unit_active_state,
    valid_instance_name,
};

mod frames;
pub(crate) mod restart;
use frames::{ActiveFrameRun, finish_frame_runs, start_debug_frames};
use restart::run_restart;

/// Options for the `start` subcommand.
pub struct StartOptions {
    pub set_raw: String,
    pub set: Vec<String>,
    pub name: String,
    pub foreground: bool,
    pub force: bool,
    pub if_absent: bool,
    pub extra_argv: Vec<String>,
}

/// Parse a raw app set into sorted unique app names.
pub fn resolve_set(raw: &str) -> Result<Vec<String>, String> {
    if raw.trim().is_empty() {
        return Err("empty app set".to_string());
    }
    let raw = if raw.trim() == "shell" {
        LONG_RUNNING_APPS.join(",")
    } else {
        raw.to_string()
    };
    let mut set = BTreeSet::new();
    for part in raw.split(',') {
        let app = part.trim();
        if app.is_empty() {
            continue;
        }
        if !ALL_APPS.contains(&app) {
            return Err(format!(
                "unknown app '{app}' (known: {})",
                ALL_APPS.join(" ")
            ));
        }
        set.insert(app.to_string());
    }
    if set.is_empty() {
        return Err("empty app set".to_string());
    }
    Ok(set.into_iter().collect())
}

/// Default instance name for a raw set and its resolved members.
pub fn default_instance_name(set_raw: &str, set: &[String]) -> String {
    if set_raw.trim() == "shell" {
        "shell".to_string()
    } else {
        set.join(".")
    }
}

/// True when at least one app in the set is eager.
pub fn has_eager_member(set: &[String]) -> bool {
    set.iter().any(|app| !LAZY_APPS.contains(&app.as_str()))
}

fn usage() -> &'static str {
    "usage: tinshell-host <env|start|warm|stop|list|status|namespaces|restart> [options]"
}

/// Run the host CLI.
pub fn run(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some("env") => {
            for (key, value) in SESSION_ENV {
                println!("{key}={value}");
            }
            0
        }
        Some("start") => match parse_start_options(&args[1..]) {
            Ok(options) => run_start(&options),
            Err(error) => {
                eprintln!("tinshell-host: {error}");
                1
            }
        },
        Some("internal-serve") => match parse_internal_options(&args[1..]) {
            Ok((set, name, extra)) => match serve_host(&set, &name, &extra) {
                Ok(()) => 0,
                Err(error) => {
                    eprintln!("tinshell-host: {error}");
                    1
                }
            },
            Err(error) => {
                eprintln!("tinshell-host: {error}");
                1
            }
        },
        Some("warm") => match parse_warm_options(&args[1..]) {
            Ok((set, _name)) => run_warm(&set),
            Err(error) => {
                eprintln!("tinshell-host: {error}");
                1
            }
        },
        Some("stop") => match args.get(1) {
            Some(instance) => run_stop(instance),
            None => {
                eprintln!("tinshell-host: usage: tinshell-host stop <instance>");
                1
            }
        },
        Some("list") => run_list(args.get(1).map(String::as_str) == Some("--names")),
        Some("status") => run_status(),
        Some("namespaces") => match args.get(1) {
            Some(instance) => run_namespaces(instance),
            None => {
                eprintln!("tinshell-host: usage: tinshell-host namespaces <instance>");
                1
            }
        },
        Some("restart") => run_restart(args.get(1).map(String::as_str)),
        Some("-h" | "--help") | None => {
            eprintln!("{}", usage());
            0
        }
        Some(other) => {
            eprintln!("tinshell-host: unknown command '{other}'");
            eprintln!("{}", usage());
            1
        }
    }
}

/// Parse `start` options with both `--set set` and positional set forms.
pub fn parse_start_options(args: &[String]) -> Result<StartOptions, String> {
    let mut set_raw = None;
    let mut name = None;
    let mut foreground = false;
    let mut force = false;
    let mut if_absent = false;
    let mut extra_argv = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        match arg {
            "--set" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "--set needs a value".to_string())?;
                set_raw = Some(value.clone());
                index += 2;
            }
            "--name" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "--name needs a value".to_string())?;
                name = Some(value.clone());
                index += 2;
            }
            "--foreground" => {
                foreground = true;
                index += 1;
            }
            "--force" => {
                force = true;
                index += 1;
            }
            "--if-absent" => {
                if_absent = true;
                index += 1;
            }
            "--" => {
                extra_argv.extend(args[index + 1..].iter().cloned());
                break;
            }
            other if other.starts_with("--set=") => {
                set_raw = Some(other["--set=".len()..].to_string());
                index += 1;
            }
            other if other.starts_with("--name=") => {
                name = Some(other["--name=".len()..].to_string());
                index += 1;
            }
            other if other.starts_with("--") => {
                return Err(format!("unknown option {other}"));
            }
            other => {
                if set_raw.is_none() {
                    set_raw = Some(other.to_string());
                    index += 1;
                } else {
                    extra_argv.extend(args[index..].iter().cloned());
                    break;
                }
            }
        }
    }
    let raw = set_raw.ok_or_else(|| "start requires an app set".to_string())?;
    let set = resolve_set(&raw)?;
    let resolved_name = name.unwrap_or_else(|| default_instance_name(&raw, &set));
    if !valid_instance_name(&resolved_name) {
        return Err(format!(
            "illegal instance name '{resolved_name}' (allowed: [A-Za-z0-9_.-])"
        ));
    }
    Ok(StartOptions {
        set_raw: raw,
        set,
        name: resolved_name,
        foreground,
        force,
        if_absent,
        extra_argv,
    })
}

fn parse_internal_options(args: &[String]) -> Result<(Vec<String>, String, Vec<String>), String> {
    let options = parse_start_options(args)?;
    Ok((options.set, options.name, options.extra_argv))
}

fn parse_warm_options(args: &[String]) -> Result<(Vec<String>, Option<String>), String> {
    let mut set_raw = None;
    let mut name = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--set" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "--set needs a value".to_string())?;
                set_raw = Some(value.clone());
                index += 2;
            }
            "--name" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "--name needs a value".to_string())?;
                name = Some(value.clone());
                index += 2;
            }
            other if other.starts_with("--set=") => {
                set_raw = Some(other["--set=".len()..].to_string());
                index += 1;
            }
            other if other.starts_with("--name=") => {
                name = Some(other["--name=".len()..].to_string());
                index += 1;
            }
            other if other.starts_with("--") => {
                return Err(format!("unknown option {other}"));
            }
            other => {
                if set_raw.is_none() {
                    set_raw = Some(other.to_string());
                    index += 1;
                } else {
                    return Err(format!("unexpected argument '{other}'"));
                }
            }
        }
    }
    let raw = set_raw.ok_or_else(|| "warm requires an app set".to_string())?;
    Ok((resolve_set(&raw)?, name))
}

fn host_env_pairs(set: &[String], name: &str, paths: &Paths) -> Vec<(String, String)> {
    let mut env = Vec::new();
    for (key, value) in SESSION_ENV {
        env.push(((*key).to_string(), (*value).to_string()));
    }
    env.push(("TINSHELL_HOST_SET".to_string(), set.join(",")));
    env.push(("TINSHELL_HOST_INSTANCE".to_string(), name.to_string()));
    if has_eager_member(set) {
        env.push(("TINSHELL_SHELL".to_string(), "1".to_string()));
    }
    env.push((
        "TINSHELL_HOME".to_string(),
        crate::common::tree_root().display().to_string(),
    ));
    env.push((
        "TINSHELL_CRASH_LOG".to_string(),
        paths.crash_log.display().to_string(),
    ));
    for key in [
        "TINSHELL_DEV",
        "TINSHELL_CONFIG_DIR",
        "TINSHELL_STATE_DIR",
        "TINSHELL_DATA_DIR",
        "TINSHELL_CACHE_DIR",
        "TINSHELL_RUNTIME_DIR",
        "TINSHELL_CLIPBOARD_DIR",
        "TINSHELL_VAR_DIR",
        "TINSHELL_RUN_DIR",
        "TINSHELL_GREETER_DIR",
        "TINSHELL_SPLASH_DIR",
        "TINSHELL_GPU_IMAGES",
        "TINSHELL_APPLETS_SOCKET",
        "TINSHELL_DEBUG_LOG_DIR",
        "TINSHELL_ROUTE_LOCK_DIR",
        "TINSHELL_GREETER_STATE_FILE",
        "XDG_CONFIG_HOME",
        "XDG_STATE_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "XDG_RUNTIME_DIR",
        "HOME",
        "USER",
        "PATH",
        "HYPRLAND_INSTANCE_SIGNATURE",
        "DBUS_SESSION_BUS_ADDRESS",
    ] {
        if let Ok(value) = std::env::var(key)
            && !env.iter().any(|(existing, _)| existing == key)
        {
            env.push((key.to_string(), value));
        }
    }
    env
}

fn crash_wrapper_command(
    crash_log: &Path,
    host_binary: &Path,
    set: &[String],
    name: &str,
    extra_argv: &[String],
) -> Command {
    let script = "exec 2> >(tee -a \"$1\" >&2); shift; exec \"$@\"";
    let mut command = Command::new("/bin/bash");
    command.arg("-c").arg(script).arg("_");
    command.arg(crash_log);
    command.arg(host_binary);
    command.arg("internal-serve");
    command.arg("--set").arg(set.join(","));
    command.arg("--name").arg(name);
    if !extra_argv.is_empty() {
        command.arg("--");
        command.args(extra_argv);
    }
    command
}

fn current_host_binary() -> Result<PathBuf, String> {
    if let Ok(exe) = std::env::current_exe() {
        return Ok(exe);
    }
    bin_path("tinshell-host").ok_or_else(|| "cannot locate tinshell-host binary".to_string())
}

fn run_start(options: &StartOptions) -> i32 {
    let paths = match Paths::from_env() {
        Ok(paths) => paths,
        Err(error) => {
            eprintln!("tinshell-host: {error}");
            return 1;
        }
    };
    let host_binary = match current_host_binary() {
        Ok(path) => path,
        Err(error) => {
            eprintln!("tinshell-host: {error}");
            return 1;
        }
    };
    if let Some(parent) = paths.crash_log.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = fs::create_dir_all(parent);
    }
    let env_pairs = host_env_pairs(&options.set, &options.name, &paths);

    if !options.force {
        let mut live = live_instances(&paths);
        retire_shims_for(&paths, &options.set, &mut live);
        for app in &options.set {
            if let Some(holder) = hosted_by(&live, app) {
                let holder = holder.name.clone();
                if options.if_absent {
                    eprintln!(
                        "tinshell-host: app '{app}' already hosted by live instance '{holder}' — nothing to do (--if-absent)"
                    );
                    return 0;
                }
                eprintln!(
                    "tinshell-host: app '{app}' already hosted by live instance '{holder}' — refusing to double-claim (use --force to override)"
                );
                return 2;
            }
        }
    }

    if options.foreground {
        let mut command = crash_wrapper_command(
            &paths.crash_log,
            &host_binary,
            &options.set,
            &options.name,
            &options.extra_argv,
        );
        for (key, value) in &env_pairs {
            command.env(key, value);
        }
        if !has_eager_member(&options.set) {
            command.env_remove("TINSHELL_SHELL");
        }
        apply_session_env(&mut command);
        let error = command.exec();
        eprintln!("tinshell-host: exec failed: {error}");
        return 1;
    }

    let _ = status_timeout(
        "systemctl",
        &[
            "--user",
            "reset-failed",
            &format!("tinshell-{}", options.name),
        ],
        Duration::from_secs(3),
    );
    let _ = status_timeout(
        "systemctl",
        &["--user", "stop", &format!("tinshell-{}", options.name)],
        Duration::from_secs(3),
    );

    let argv = vec![
        "/bin/bash".to_string(),
        "-c".to_string(),
        "exec 2> >(tee -a \"$1\" >&2); shift; exec \"$@\"".to_string(),
        "_".to_string(),
        paths.crash_log.display().to_string(),
        host_binary.display().to_string(),
        "internal-serve".to_string(),
        "--set".to_string(),
        options.set.join(","),
        "--name".to_string(),
        options.name.clone(),
    ]
    .into_iter()
    .chain(if options.extra_argv.is_empty() {
        Vec::new()
    } else {
        vec!["--".to_string()]
            .into_iter()
            .chain(options.extra_argv.iter().cloned())
            .collect::<Vec<String>>()
    })
    .collect::<Vec<String>>();
    let mut env_pairs = env_pairs;
    if !has_eager_member(&options.set) {
        env_pairs.retain(|(key, _)| key != "TINSHELL_SHELL");
    }
    let args = systemd::start_transient_args(&options.name, &env_pairs, &argv);
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let output =
        match crate::common::output_timeout("systemd-run", &arg_refs, Duration::from_secs(10)) {
            Ok(output) => output,
            Err(error) => {
                eprintln!("tinshell-host: {error}");
                return 1;
            }
        };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        eprintln!(
            "tinshell-host: systemd-run failed for instance '{}': {}",
            options.name,
            stderr.trim()
        );
        return 1;
    }
    println!(
        "tinshell-host: instance '{}' hosting: {}",
        options.name,
        options.set.join(" ")
    );
    health_probe(&options.name, &options.set)
}

fn retire_shims_for(paths: &Paths, set: &[String], live: &mut Vec<crate::common::LiveInstance>) {
    if set.len() <= 1 {
        return;
    }
    let mut retired = false;
    for app in set {
        let Some(holder) = hosted_by(live, app).cloned() else {
            continue;
        };
        if holder.namespaces.len() == 1 && holder.namespaces[0] == *app {
            eprintln!(
                "tinshell-host: retiring single-app shim '{}' (a real host supersedes it)",
                holder.name
            );
            if send_quit(paths, &holder.name) {
                let deadline = Instant::now() + Duration::from_secs(4);
                while Instant::now() < deadline {
                    if crate::common::probe_namespaces(paths, &holder.name).is_none() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                retired = true;
            }
        }
    }
    if retired {
        *live = live_instances(paths);
    }
}

fn health_probe(instance: &str, set: &[String]) -> i32 {
    let paths = match Paths::from_env() {
        Ok(paths) => paths,
        Err(_) => return 3,
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut namespaces = Vec::new();
    while Instant::now() < deadline {
        namespaces = crate::common::probe_namespaces(&paths, instance).unwrap_or_default();
        if set.iter().all(|app| namespaces.iter().any(|ns| ns == app)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let mut rc = 0;
    for app in set {
        if namespaces.iter().any(|ns| ns == app) {
            println!("  UP   {app}");
        } else {
            println!("  DOWN {app}");
            rc = 3;
        }
    }
    rc
}

fn run_warm(set: &[String]) -> i32 {
    let root = crate::common::tree_root();
    let script = root.join("scripts/build-all.sh");
    let result = if script.is_file() {
        crate::common::status_timeout(
            script.to_string_lossy().as_ref(),
            &["--quiet"],
            Duration::from_secs(300),
        )
    } else {
        crate::common::status_timeout(
            "cargo",
            &[
                "build",
                "--offline",
                "--workspace",
                "--release",
                "--quiet",
                "--manifest-path",
                root.join("Cargo.toml").to_string_lossy().as_ref(),
            ],
            Duration::from_secs(300),
        )
    };
    match result {
        Ok(status) if status.success() => {
            println!("tinshell-host: warmed {}", set.join(","));
            0
        }
        Ok(status) => {
            eprintln!(
                "tinshell-host: warm failed with exit code {}",
                status.code().unwrap_or(1)
            );
            status.code().unwrap_or(1)
        }
        Err(error) => {
            eprintln!("tinshell-host: warm failed: {error}");
            1
        }
    }
}

fn send_quit(paths: &Paths, instance: &str) -> bool {
    let request = Request::new(1, Call::Quit);
    tinshell_ipc::send_request(&paths.instance_socket_path(instance), &request)
        .map(|response| !matches!(response.reply, Reply::Error { .. }))
        .unwrap_or(false)
}

/// Stop an instance through its IPC quit call, then stop its unit.
pub fn stop_instance(paths: &Paths, instance: &str) {
    if send_quit(paths, instance) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if crate::common::probe_namespaces(paths, instance).is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    let unit = systemd::unit_name(instance);
    let _ = status_timeout(
        "systemctl",
        &["--user", "stop", &unit],
        Duration::from_secs(5),
    );
    let _ = status_timeout(
        "systemctl",
        &["--user", "reset-failed", &unit],
        Duration::from_secs(5),
    );
}

fn run_stop(instance: &str) -> i32 {
    let paths = match Paths::from_env() {
        Ok(paths) => paths,
        Err(error) => {
            eprintln!("tinshell-host: {error}");
            return 1;
        }
    };
    stop_instance(&paths, instance);
    println!("tinshell-host: stopped {instance}");
    0
}

fn run_list(names_only: bool) -> i32 {
    let paths = match Paths::from_env() {
        Ok(paths) => paths,
        Err(error) => {
            eprintln!("tinshell-host: {error}");
            return 1;
        }
    };
    for instance in live_instances(&paths) {
        if names_only {
            println!("{}", instance.name);
        } else {
            println!("{}\t{}", instance.name, instance.namespaces.join(","));
        }
    }
    0
}

fn run_status() -> i32 {
    let paths = match Paths::from_env() {
        Ok(paths) => paths,
        Err(error) => {
            eprintln!("tinshell-host: {error}");
            return 1;
        }
    };
    println!("{:<28} {:<12} APPS SERVED (probe)", "INSTANCE", "UNIT");
    for instance in live_instances(&paths) {
        let unit = systemd::unit_name(&instance.name);
        let state = unit_active_state(&unit).unwrap_or_else(|| "no-unit".to_string());
        let served = if instance.namespaces.is_empty() {
            " (none)".to_string()
        } else {
            format!(" {}", instance.namespaces.join(" "))
        };
        println!("{:<28} {:<12} {}", instance.name, state, served);
    }
    0
}

fn run_namespaces(instance: &str) -> i32 {
    let paths = match Paths::from_env() {
        Ok(paths) => paths,
        Err(error) => {
            eprintln!("tinshell-host: {error}");
            return 1;
        }
    };
    match crate::common::probe_namespaces(&paths, instance) {
        Some(namespaces) => {
            for namespace in namespaces {
                println!("{namespace}");
            }
            0
        }
        None => {
            eprintln!("tinshell-host: instance '{instance}' is not live");
            1
        }
    }
}

type BoolCallback<A> = Box<dyn FnMut(&mut A) -> bool>;
type ShutdownCallback<A> = Box<dyn FnMut(&mut A)>;
type WindowsCallback<A> = Box<dyn Fn(&A) -> Vec<WindowBinding>>;
type WindowEventCallback<A> = Box<dyn FnMut(&mut A, &str, &WindowEvent)>;
type RenderCallback<A> =
    Box<dyn FnMut(&mut A, &str, u32, u32, f64) -> Result<ImageSurface, String>>;
type OutputCallback<A> = Box<dyn FnMut(&mut A, &OutputEvent)>;
type DeadlineCallback<A> = Box<dyn Fn(&A) -> Option<u64>>;
type FingerprintCallback<A> = Box<dyn Fn(&A) -> u64>;
type FingerprintRevisionCallback<A> = Box<dyn Fn(&A) -> u64>;
type WakePendingCallback<A> = Box<dyn Fn(&A) -> bool>;
type WakeAttachCallback<A> = Box<dyn FnMut(&mut A, RuntimeControl)>;
type ForceRedrawCallback<A> = Box<dyn Fn(&A) -> bool>;
type WindowFingerprintsCallback<A> = Box<dyn Fn(&A) -> Vec<(&'static str, u64)>>;
type BindingsRevisionCallback<A> = Box<dyn Fn(&A) -> Option<u64>>;
type CommandCallback<A> = Box<dyn FnMut(&mut A, u64)>;
type PointerCursorCallback<A> = Box<dyn Fn(&A, &str, f64, f64) -> CursorRole>;
type DragStartCallback<A> = Box<dyn FnMut(&mut A) -> Option<DragStartRequest>>;
type DragFailedCallback<A> = Box<dyn FnMut(&mut A)>;
type RestoreCallback<A> = Box<dyn FnOnce(&mut A)>;

struct HostState {
    paths: Paths,
    instance: String,
    set: Vec<String>,
    resident: bool,
    services: BTreeMap<String, Box<dyn HostService>>,
    window_bridges: BTreeMap<String, WindowBridge>,
    frame_runs: Vec<ActiveFrameRun>,
    wayland_connected: bool,
    outputs: Vec<OutputInfo>,
    claim_retry_at: Option<Instant>,
    restoring_lazy: bool,
    quit: bool,
    wake: Option<RuntimeControl>,
}

impl HostState {
    fn attach_wake(&mut self, wake: RuntimeControl) {
        self.wake = Some(wake.clone());
        for service in self.services.values_mut() {
            service.attach_wake(wake.clone());
        }
    }

    fn attach_and_insert(&mut self, name: &str, mut service: Box<dyn HostService>) {
        if let Some(wake) = &self.wake {
            service.attach_wake(wake.clone());
        }
        self.services.insert(name.to_string(), service);
    }

    fn poll_timeout(&mut self) -> Option<Duration> {
        let mut wait: Option<Duration> = None;
        let mut push_ms = |millis: u64| {
            let wait_ms = Duration::from_millis(millis.max(1));
            wait = Some(wait.map_or(wait_ms, |current| current.min(wait_ms)));
        };
        for service in self.services.values_mut() {
            if let Some(remaining) = service.next_wake_ms() {
                push_ms(remaining);
            }
        }
        if let Some(deadline) = self.claim_retry_at {
            push_ms(ceil_millis(
                deadline.saturating_duration_since(Instant::now()),
            ));
        }
        if !self.frame_runs.is_empty() {
            let now = Instant::now();
            for run in &self.frame_runs {
                let deadline = run.started + Duration::from_secs(run.seconds);
                push_ms(ceil_millis(deadline.saturating_duration_since(now)));
                match run.next_due {
                    Some(due) => push_ms(ceil_millis(due.saturating_duration_since(now))),
                    None => push_ms(0),
                }
            }
        }
        wait
    }

    fn mount_app(&mut self, app: &str, args: &[String], lazy_restore: bool) -> Result<(), String> {
        if self.services.contains_key(app) {
            if lazy_restore && let Some(service) = self.services.get_mut(app) {
                service.restore_session();
            }
            return Ok(());
        }
        let service = build_app_service(&self.paths, &self.instance, self.resident, app, args)?;
        self.attach_and_insert(app, service);
        self.send_outputs_to(app);
        if lazy_restore && let Some(service) = self.services.get_mut(app) {
            service.restore_session();
        }
        Ok(())
    }

    fn send_outputs_to(&mut self, app: &str) {
        if self.outputs.is_empty() {
            return;
        }
        let Some(service) = self.services.get_mut(app) else {
            return;
        };
        for output in &self.outputs {
            service.output_event(&OutputEvent {
                output: output.clone(),
                change: OutputChange::Added,
            });
        }
    }

    fn restore_explicit_persistent(&mut self) {
        for app in persistent_restore_order(&self.set) {
            if let Some(service) = self.services.get_mut(app) {
                service.restore_session();
            }
        }
    }

    fn unmount_app(&mut self, app: &str) {
        if let Some(mut service) = self.services.remove(app) {
            service.shutdown();
        }
    }

    fn namespaces(&self, lazy: &LazyHost<HostState>) -> Vec<String> {
        let mut names = BTreeSet::new();
        for service in self.services.values() {
            for namespace in service.namespaces() {
                names.insert(namespace);
            }
        }
        for app in LAZY_APPS {
            if lazy.is_registered(app) {
                names.insert((*app).to_string());
            }
        }
        names.into_iter().collect()
    }

    fn app_owns_path(&self, namespace: &str, path: &[&str]) -> bool {
        self.services
            .values()
            .any(|service| service.has_route(namespace, path))
    }

    /// Service that serves `namespace`. A namespace may differ from the app
    /// key, as `applets` is served by the dock service.
    fn service_for_namespace(&mut self, namespace: &str) -> Option<&mut Box<dyn HostService>> {
        if self.services.contains_key(namespace) {
            return self.services.get_mut(namespace);
        }
        let key = self
            .services
            .iter()
            .find(|(_, service)| service.namespaces().iter().any(|name| name == namespace))
            .map(|(key, _)| key.clone())?;
        self.services.get_mut(&key)
    }

    fn shutdown_all(&mut self, lazy: &mut LazyHost<HostState>) {
        lazy.unload_all(self);
        for service in self.services.values_mut() {
            service.shutdown();
        }
        self.services.clear();
    }
}

fn ceil_millis(duration: Duration) -> u64 {
    duration
        .as_micros()
        .div_ceil(1000)
        .min(u128::from(u64::MAX)) as u64
}

struct HostServiceBox<A> {
    service: Service<A>,
    take_unload: Option<BoolCallback<A>>,
    take_quit: Option<BoolCallback<A>>,
    shutdown: Option<ShutdownCallback<A>>,
    restore: Option<RestoreCallback<A>>,
    windows: Option<WindowsCallback<A>>,
    window_event: Option<WindowEventCallback<A>>,
    render: Option<RenderCallback<A>>,
    output: Option<OutputCallback<A>>,
    deadline: Option<DeadlineCallback<A>>,
    fingerprint: Option<FingerprintCallback<A>>,
    fingerprint_revision: Option<FingerprintRevisionCallback<A>>,
    window_fingerprints: Option<WindowFingerprintsCallback<A>>,
    bindings_revision: Option<BindingsRevisionCallback<A>>,
    command: Option<CommandCallback<A>>,
    pointer_cursor: Option<PointerCursorCallback<A>>,
    take_drag_start: Option<DragStartCallback<A>>,
    drag_start_failed: Option<DragFailedCallback<A>>,
    force_redraw: Option<ForceRedrawCallback<A>>,
    wake_pending: Option<WakePendingCallback<A>>,
    wake_attach: Option<WakeAttachCallback<A>>,
    hook_deadline: bool,
    last_fingerprint: Option<u64>,
    last_fingerprint_revision: Option<u64>,
    last_window_fingerprints: BTreeMap<String, u64>,
    dirty_windows: BTreeSet<String>,
    fallback_bindings_revision: u64,
    redraw_on_deadline: bool,
    redraw_pending: bool,
    cached_deadline: Cell<Option<u64>>,
    deadline_valid: Cell<bool>,
}

impl<A: 'static> HostServiceBox<A> {
    fn new(service: Service<A>) -> Self {
        Self {
            service,
            take_unload: None,
            take_quit: None,
            shutdown: None,
            restore: None,
            windows: None,
            window_event: None,
            render: None,
            output: None,
            deadline: None,
            fingerprint: None,
            fingerprint_revision: None,
            window_fingerprints: None,
            bindings_revision: None,
            command: None,
            pointer_cursor: None,
            take_drag_start: None,
            drag_start_failed: None,
            force_redraw: None,
            wake_pending: None,
            wake_attach: None,
            hook_deadline: true,
            last_fingerprint: None,
            last_fingerprint_revision: None,
            last_window_fingerprints: BTreeMap::new(),
            dirty_windows: BTreeSet::new(),
            fallback_bindings_revision: 1,
            redraw_on_deadline: false,
            redraw_pending: false,
            cached_deadline: Cell::new(None),
            deadline_valid: Cell::new(false),
        }
    }

    fn new_windowed(service: Service<A>) -> Self
    where
        A: WindowApplication,
    {
        HostServiceBox::new(service)
            .on_windows(|app: &A| app.window_bindings())
            .on_window_event(|app: &mut A, key: &str, event: &WindowEvent| {
                app.window_event(key, event)
            })
            .on_render(
                |app: &mut A, key: &str, width: u32, height: u32, scale: f64| {
                    app.render_window(key, width, height, scale)
                },
            )
            .on_output(|app: &mut A, event: &OutputEvent| app.output_event(event))
            .on_pointer_cursor(|app: &A, key: &str, x: f64, y: f64| app.pointer_cursor(key, x, y))
            .on_take_drag_start(|app: &mut A| app.take_drag_start())
            .on_drag_start_failed(|app: &mut A| app.drag_start_failed())
    }

    fn on_drag_start_failed(mut self, callback: impl FnMut(&mut A) + 'static) -> Self {
        self.drag_start_failed = Some(Box::new(callback));
        self
    }

    fn on_pointer_cursor(
        mut self,
        callback: impl Fn(&A, &str, f64, f64) -> CursorRole + 'static,
    ) -> Self {
        self.pointer_cursor = Some(Box::new(callback));
        self
    }

    fn on_take_drag_start(
        mut self,
        callback: impl FnMut(&mut A) -> Option<DragStartRequest> + 'static,
    ) -> Self {
        self.take_drag_start = Some(Box::new(callback));
        self
    }

    fn on_windows(mut self, callback: impl Fn(&A) -> Vec<WindowBinding> + 'static) -> Self {
        self.windows = Some(Box::new(callback));
        self
    }

    fn on_window_event(
        mut self,
        callback: impl FnMut(&mut A, &str, &WindowEvent) + 'static,
    ) -> Self {
        self.window_event = Some(Box::new(callback));
        self
    }

    fn on_render(
        mut self,
        callback: impl FnMut(&mut A, &str, u32, u32, f64) -> Result<ImageSurface, String> + 'static,
    ) -> Self {
        self.render = Some(Box::new(callback));
        self
    }

    fn on_output(mut self, callback: impl FnMut(&mut A, &OutputEvent) + 'static) -> Self {
        self.output = Some(Box::new(callback));
        self
    }

    fn on_deadline(mut self, callback: impl Fn(&A) -> Option<u64> + 'static) -> Self {
        self.deadline = Some(Box::new(callback));
        self
    }

    fn redraw_at_deadline(mut self) -> Self {
        self.redraw_on_deadline = true;
        self
    }

    fn on_fingerprint(mut self, callback: impl Fn(&A) -> u64 + 'static) -> Self {
        self.fingerprint = Some(Box::new(callback));
        self
    }

    fn on_fingerprint_revision(mut self, callback: impl Fn(&A) -> u64 + 'static) -> Self {
        self.fingerprint_revision = Some(Box::new(callback));
        self
    }

    fn on_wake_attach(mut self, callback: impl FnMut(&mut A, RuntimeControl) + 'static) -> Self {
        self.wake_attach = Some(Box::new(callback));
        self
    }

    fn hook_deadline(mut self, enabled: bool) -> Self {
        self.hook_deadline = enabled;
        self
    }

    fn on_window_fingerprints(
        mut self,
        callback: impl Fn(&A) -> Vec<(&'static str, u64)> + 'static,
    ) -> Self {
        self.window_fingerprints = Some(Box::new(callback));
        self
    }

    fn on_window_bindings_revision(
        mut self,
        callback: impl Fn(&A) -> Option<u64> + 'static,
    ) -> Self {
        self.bindings_revision = Some(Box::new(callback));
        self
    }

    fn on_command(mut self, callback: impl FnMut(&mut A, u64) + 'static) -> Self {
        self.command = Some(Box::new(callback));
        self
    }

    fn on_force_redraw(mut self, callback: impl Fn(&A) -> bool + 'static) -> Self {
        self.force_redraw = Some(Box::new(callback));
        self
    }

    fn on_wake_pending(mut self, callback: impl Fn(&A) -> bool + 'static) -> Self {
        self.wake_pending = Some(Box::new(callback));
        self
    }

    fn bump_fallback_bindings(&mut self) {
        self.fallback_bindings_revision = self.fallback_bindings_revision.wrapping_add(1);
    }

    fn on_unload(mut self, callback: impl FnMut(&mut A) -> bool + 'static) -> Self {
        self.take_unload = Some(Box::new(callback));
        self
    }

    fn on_quit(mut self, callback: impl FnMut(&mut A) -> bool + 'static) -> Self {
        self.take_quit = Some(Box::new(callback));
        self
    }

    fn on_shutdown(mut self, callback: impl FnMut(&mut A) + 'static) -> Self {
        self.shutdown = Some(Box::new(callback));
        self
    }

    fn on_restore(mut self, callback: impl FnOnce(&mut A) + 'static) -> Self {
        self.restore = Some(Box::new(callback));
        self
    }

    fn into_host(self) -> Box<dyn HostService> {
        Box::new(self)
    }
}

trait HostService {
    fn namespaces(&self) -> Vec<String>;
    fn has_route(&self, namespace: &str, path: &[&str]) -> bool;
    fn serve(&mut self, request: Request, responder: CommandResponder);
    fn poll(&mut self);
    fn take_redraw(&mut self) -> bool {
        false
    }
    fn take_dirty_windows(&mut self) -> Option<Vec<String>> {
        None
    }
    fn next_wake_ms(&mut self) -> Option<u64> {
        None
    }
    fn attach_wake(&mut self, _control: RuntimeControl) {}
    fn take_unload_request(&mut self) -> bool;
    fn take_quit_request(&mut self) -> bool;
    fn shutdown(&mut self);
    fn restore_session(&mut self) {}
    fn window_bindings(&self) -> Vec<WindowBinding> {
        Vec::new()
    }
    fn window_bindings_revision(&self) -> Option<u64> {
        None
    }
    fn window_event(&mut self, _key: &str, _event: &WindowEvent) {}
    fn render_window(
        &mut self,
        _key: &str,
        _width: u32,
        _height: u32,
        _scale: f64,
    ) -> Result<ImageSurface, String> {
        Err("window rendering is not supported for this app".to_string())
    }
    fn output_event(&mut self, _event: &OutputEvent) {}
    fn pointer_cursor(&self, _key: &str, _x: f64, _y: f64) -> CursorRole {
        CursorRole::Default
    }
    fn take_drag_start(&mut self) -> Option<DragStartRequest> {
        None
    }
    fn drag_start_failed(&mut self) {}
}

impl<A: 'static> HostService for HostServiceBox<A> {
    fn namespaces(&self) -> Vec<String> {
        self.service.registry.namespaces()
    }

    fn has_route(&self, namespace: &str, path: &[&str]) -> bool {
        self.service.registry.has_route(namespace, path)
    }

    fn serve(&mut self, request: Request, responder: CommandResponder) {
        let invoke = matches!(&request.call, Call::Invoke { .. });
        let now_ms = self.service.runtime.now_ms();
        if let Some(callback) = &mut self.command {
            callback(&mut self.service.state, now_ms);
        }
        self.service.serve_ipc(IpcRequest { request, responder });
        if invoke {
            self.bump_fallback_bindings();
        }
        if self.window_fingerprints.is_none() {
            self.redraw_pending = true;
        }
    }

    fn attach_wake(&mut self, control: RuntimeControl) {
        if let Some(callback) = &mut self.wake_attach {
            callback(&mut self.service.state, control);
        }
    }

    fn poll(&mut self) {
        let now_ms = self
            .redraw_on_deadline
            .then(|| self.service.runtime.now_ms());
        let first_redraw = self.redraw_on_deadline && !self.deadline_valid.get();
        let cached_due = self.redraw_on_deadline
            && self
                .cached_deadline
                .get()
                .is_some_and(|deadline| deadline <= now_ms.unwrap_or_default());
        let deadline_before = if self.redraw_on_deadline && !first_redraw && !cached_due {
            self.deadline
                .as_ref()
                .and_then(|callback| callback(&self.service.state))
        } else {
            self.cached_deadline.get()
        };
        let _ = self.service.poll(Some(Duration::ZERO));
        if let Some(callback) = &self.fingerprint {
            let revision = self
                .fingerprint_revision
                .as_ref()
                .map(|callback| callback(&self.service.state));
            let recompute = self.last_fingerprint.is_none()
                || self.fingerprint_revision.is_none()
                || revision != self.last_fingerprint_revision;
            if recompute {
                let current = callback(&self.service.state);
                if self.last_fingerprint != Some(current) {
                    self.last_fingerprint = Some(current);
                    self.redraw_pending = true;
                }
                self.last_fingerprint_revision = revision;
            }
        }
        let window_fingerprints = self
            .window_fingerprints
            .as_ref()
            .map(|callback| callback(&self.service.state));
        let mut dirty_changed = false;
        if let Some(current) = window_fingerprints {
            for (key, fingerprint) in current {
                if self.last_window_fingerprints.get(key) != Some(&fingerprint) {
                    self.last_window_fingerprints
                        .insert(key.to_string(), fingerprint);
                    self.dirty_windows.insert(key.to_string());
                    dirty_changed = true;
                }
            }
        }
        if self
            .force_redraw
            .as_ref()
            .is_some_and(|callback| callback(&self.service.state))
        {
            self.redraw_pending = true;
        }
        let now_ms = now_ms.unwrap_or_default();
        let due = self.redraw_on_deadline
            && (first_redraw
                || cached_due
                || deadline_before.is_some_and(|deadline| deadline <= now_ms));
        let state_changed = self.redraw_pending;
        let deadline_after = if !self.redraw_on_deadline || due || state_changed {
            let deadline = self
                .deadline
                .as_ref()
                .and_then(|callback| callback(&self.service.state));
            self.cached_deadline.set(deadline);
            self.deadline_valid.set(true);
            deadline
        } else {
            self.cached_deadline.set(deadline_before);
            self.deadline_valid.set(true);
            deadline_before
        };
        if self.redraw_on_deadline
            && (due || deadline_after.is_some_and(|deadline| deadline <= now_ms))
        {
            self.redraw_pending = true;
        }
        if state_changed || dirty_changed {
            self.bump_fallback_bindings();
        }
    }

    fn take_redraw(&mut self) -> bool {
        std::mem::replace(&mut self.redraw_pending, false)
    }

    fn take_dirty_windows(&mut self) -> Option<Vec<String>> {
        self.window_fingerprints.as_ref()?;
        Some(
            std::mem::take(&mut self.dirty_windows)
                .into_iter()
                .collect(),
        )
    }

    fn next_wake_ms(&mut self) -> Option<u64> {
        if self
            .wake_pending
            .as_ref()
            .is_some_and(|callback| callback(&self.service.state))
        {
            return Some(0);
        }
        let app_deadline = if self.deadline_valid.get() {
            self.cached_deadline.get()
        } else {
            let deadline = self
                .deadline
                .as_ref()
                .and_then(|callback| callback(&self.service.state));
            self.cached_deadline.set(deadline);
            self.deadline_valid.set(true);
            deadline
        };
        let hook_deadline = if self.hook_deadline {
            self.service.next_deadline_ms()
        } else {
            None
        };
        let deadline = [app_deadline, hook_deadline].into_iter().flatten().min()?;
        Some(deadline.saturating_sub(self.service.runtime.now_ms()))
    }

    fn take_unload_request(&mut self) -> bool {
        self.take_unload
            .as_mut()
            .is_some_and(|callback| callback(&mut self.service.state))
    }

    fn take_quit_request(&mut self) -> bool {
        self.take_quit
            .as_mut()
            .is_some_and(|callback| callback(&mut self.service.state))
    }

    fn shutdown(&mut self) {
        if let Some(callback) = &mut self.shutdown {
            callback(&mut self.service.state);
        }
    }

    fn restore_session(&mut self) {
        if let Some(callback) = self.restore.take() {
            callback(&mut self.service.state);
        }
        self.bump_fallback_bindings();
    }

    fn window_bindings(&self) -> Vec<WindowBinding> {
        self.windows
            .as_ref()
            .map(|callback| callback(&self.service.state))
            .unwrap_or_default()
    }

    fn window_bindings_revision(&self) -> Option<u64> {
        match &self.bindings_revision {
            Some(callback) => callback(&self.service.state),
            None => Some(self.fallback_bindings_revision),
        }
    }

    fn window_event(&mut self, key: &str, event: &WindowEvent) {
        if let Some(callback) = &mut self.window_event {
            callback(&mut self.service.state, key, event);
        }
        self.bump_fallback_bindings();
    }

    fn render_window(
        &mut self,
        key: &str,
        width: u32,
        height: u32,
        scale: f64,
    ) -> Result<ImageSurface, String> {
        match &mut self.render {
            Some(callback) => callback(&mut self.service.state, key, width, height, scale),
            None => Err("window rendering is not supported for this app".to_string()),
        }
    }

    fn output_event(&mut self, event: &OutputEvent) {
        if let Some(callback) = &mut self.output {
            callback(&mut self.service.state, event);
        }
        self.bump_fallback_bindings();
    }

    fn pointer_cursor(&self, key: &str, x: f64, y: f64) -> CursorRole {
        self.pointer_cursor
            .as_ref()
            .map(|callback| callback(&self.service.state, key, x, y))
            .unwrap_or(CursorRole::Default)
    }

    fn take_drag_start(&mut self) -> Option<DragStartRequest> {
        self.take_drag_start
            .as_mut()
            .and_then(|callback| callback(&mut self.service.state))
    }

    fn drag_start_failed(&mut self) {
        if let Some(callback) = &mut self.drag_start_failed {
            callback(&mut self.service.state);
        }
    }
}

struct ServiceWindowApp<'a> {
    service: &'a mut dyn HostService,
}

impl WindowApplication for ServiceWindowApp<'_> {
    fn window_bindings(&self) -> Vec<WindowBinding> {
        self.service.window_bindings()
    }

    fn window_bindings_revision(&self) -> Option<u64> {
        self.service.window_bindings_revision()
    }

    fn window_event(&mut self, key: &str, event: &WindowEvent) {
        self.service.window_event(key, event);
    }

    fn render_window(
        &mut self,
        key: &str,
        width: u32,
        height: u32,
        scale: f64,
    ) -> Result<ImageSurface, String> {
        self.service.render_window(key, width, height, scale)
    }

    fn output_event(&mut self, event: &OutputEvent) {
        self.service.output_event(event);
    }

    fn pointer_cursor(&self, key: &str, x: f64, y: f64) -> CursorRole {
        self.service.pointer_cursor(key, x, y)
    }

    fn take_drag_start(&mut self) -> Option<DragStartRequest> {
        self.service.take_drag_start()
    }

    fn drag_start_failed(&mut self) {
        self.service.drag_start_failed();
    }
}

/// Build stamp path: explicit override, XDG cache, then HOME cache.
fn build_stamp_path() -> PathBuf {
    if let Ok(value) = std::env::var("TINSHELL_BUILD_STAMP")
        && !value.is_empty()
    {
        return PathBuf::from(value);
    }
    if let Ok(cache) = std::env::var("XDG_CACHE_HOME")
        && !cache.is_empty()
    {
        return Path::new(&cache).join("tinshell-v2/build-stamp.json");
    }
    let home = std::env::var("HOME").unwrap_or_default();
    Path::new(&home).join(".cache/tinshell-v2/build-stamp.json")
}

/// Report the running artifact and the recorded source stamp.
fn debug_build_reply(state: &HostState) -> Reply {
    let artifact = std::env::current_exe()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|_| "unknown".to_string());
    let stamp_path = build_stamp_path();
    let stamp = fs::read_to_string(&stamp_path)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|value| {
            value
                .get("fingerprint")
                .and_then(|item| item.as_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| "missing".to_string());
    Reply::text(format!(
        "artifact: {artifact}\nstamp: {stamp}\nstampPath: {}\nset: {}",
        stamp_path.display(),
        state.set.join(",")
    ))
}

/// Forward a clipboard preview dispatch to the instance that serves media.
/// The clipboard island never hosts media itself, so it finds a live media
/// instance, then falls back to the router or a cold-started media host.
fn forward_media_invoke(paths: &Paths, self_instance: &str, argv: &[String]) -> Reply {
    let request = Request::new(
        1,
        Call::Invoke {
            argv: argv.to_vec(),
        },
    );
    for holder in live_instances(paths) {
        if holder.name == self_instance || !holder.namespaces.iter().any(|name| name == "media") {
            continue;
        }
        let socket = paths.instance_socket_path(&holder.name);
        if let Ok(response) = tinshell_ipc::send_request(&socket, &request) {
            return response.reply;
        }
    }
    if let Some(route) = bin_path("tinshell-route") {
        let mut command = Command::new(route);
        command
            .args(argv)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Ok(output) = command.output() {
            let text = String::from_utf8_lossy(&output.stdout)
                .trim_end()
                .to_string();
            if !text.is_empty() {
                if text.starts_with('{')
                    && let Ok(value) = serde_json::from_str(&text)
                {
                    return Reply::json(value);
                }
                return Reply::text(text);
            }
        }
    }
    let Some(app) = argv.first().cloned() else {
        return Reply::error(ErrorKind::Usage, "empty command");
    };
    if let Some(host) = bin_path("tinshell-host") {
        let mut command = Command::new(host);
        command
            .args(["start", "--if-absent", "--set", &app])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let _ = command.status();
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            for holder in live_instances(paths) {
                if holder.name == self_instance
                    || !holder.namespaces.iter().any(|name| name == &app)
                {
                    continue;
                }
                let socket = paths.instance_socket_path(&holder.name);
                if let Ok(response) = tinshell_ipc::send_request(&socket, &request) {
                    return response.reply;
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    Reply::error(
        ErrorKind::Unavailable,
        format!("no instance serves '{app}'"),
    )
}

fn bump_notifications_dirty(dirty: &Rc<Cell<u64>>) {
    dirty.set(dirty.get().wrapping_add(1));
}

fn notifications_service_hooks(dirty: Rc<Cell<u64>>) -> ServiceHooks<NotificationsApp> {
    let poll_dirty = Rc::clone(&dirty);
    let tick_dirty = Rc::clone(&dirty);
    ServiceHooks::new()
        .with_poll(move |app: &mut NotificationsApp| {
            if matches!(app.poll_daemon(0), Ok(true)) {
                bump_notifications_dirty(&poll_dirty);
            }
        })
        .with_deadline(|app: &NotificationsApp| app.next_deadline_ms())
        .with_tick(move |app: &mut NotificationsApp, runtime_now_ms: u64| {
            let expiry_before = app.next_expiry_ms();
            let popups_before = app.popups.visible;
            let centre_before = app.centre_visible;
            app.service_tick_at(runtime_now_ms, tinshell_notifications::app::now_ms());
            if expiry_before != app.next_expiry_ms()
                || popups_before != app.popups.visible
                || centre_before != app.centre_visible
                || app.popups.visible
                || app.centre_visible
            {
                bump_notifications_dirty(&tick_dirty);
            }
        })
}

/// Content fingerprint for the notification windows. Replacing a live entry
/// keeps its id, so the fingerprint folds entry content, the centre visibility
/// and popup membership.
fn notifications_fingerprint(app: &NotificationsApp) -> u64 {
    let mut hasher = DefaultHasher::new();
    app.store.next_id().hash(&mut hasher);
    app.next_expiry_ms().hash(&mut hasher);
    app.centre_visible.hash(&mut hasher);
    app.popups.visible.hash(&mut hasher);
    app.popups.card_ids().hash(&mut hasher);
    app.popups.exiting_ids().hash(&mut hasher);
    let mut count = 0u64;
    for entry in app.store.history_iter() {
        count += 1;
        entry.id.hash(&mut hasher);
        entry.live.hash(&mut hasher);
        entry.urgency.hint_byte().hash(&mut hasher);
        entry.app_name.hash(&mut hasher);
        entry.desktop_entry.hash(&mut hasher);
        entry.summary.hash(&mut hasher);
        entry.image.hash(&mut hasher);
        entry.body.hash(&mut hasher);
        entry.time.hash(&mut hasher);
    }
    count.hash(&mut hasher);
    app.popup_surface_width.to_bits().hash(&mut hasher);
    app.popup_surface_height.to_bits().hash(&mut hasher);
    hasher.finish()
}

fn identity_for(app: &str, paths: &Paths, instance: &str) -> AppIdentity {
    match paths.deployment {
        Deployment::Production => AppIdentity::production(app),
        Deployment::Development => AppIdentity::development(app, instance),
    }
}

fn build_app_service(
    paths: &Paths,
    instance: &str,
    resident: bool,
    app: &str,
    args: &[String],
) -> Result<Box<dyn HostService>, String> {
    let env = AppEnv {
        identity: identity_for(app, paths, instance),
        paths: paths.clone(),
    };
    match app {
        "dock" => {
            let app = DockApp::mount(env, &[]).map_err(|error| error.to_string())?;
            let service = app.service().map_err(|error| error.to_string())?;
            let boxed = HostServiceBox::new_windowed(service)
                .on_deadline(|app: &DockApp| app.cached_deadline_ms())
                .on_wake_pending(|app: &DockApp| app.wake_pending())
                .on_wake_attach(|app: &mut DockApp, wake: RuntimeControl| {
                    app.attach_wake_notifier(wake.notifier());
                })
                .on_window_bindings_revision(|app: &DockApp| app.window_bindings_revision())
                .on_window_fingerprints(|app: &DockApp| app.scene_window_fingerprints())
                .on_command(|app: &mut DockApp, _now_ms| app.mark_scene_dirty())
                .on_quit(|app: &mut DockApp| app.quit_requested)
                .hook_deadline(false);
            Ok(boxed.into_host())
        }
        "launcher" => {
            let app = LauncherApp::mount(env, &[]).map_err(|error| error.to_string())?;
            let service = app.service().map_err(|error| error.to_string())?;
            let boxed = HostServiceBox::new_windowed(service)
                .on_deadline(|app: &LauncherApp| app.next_deadline_ms())
                .on_window_bindings_revision(
                    |app: &LauncherApp| {
                        if app.window.visible { None } else { Some(0) }
                    },
                )
                .redraw_at_deadline();
            Ok(boxed.into_host())
        }
        "notifications" => {
            let mut app = NotificationsApp::mount(env, &[]).map_err(|error| error.to_string())?;
            let registry = app.register_commands();
            let mut service = Service::new(app, registry).map_err(|error| error.to_string())?;
            let dirty = Rc::new(Cell::new(1u64));
            service.set_hooks(notifications_service_hooks(Rc::clone(&dirty)));
            let fingerprint_revision = Rc::clone(&dirty);
            let bindings_revision = Rc::clone(&dirty);
            let command_revision = Rc::clone(&dirty);
            let boxed = HostServiceBox::new_windowed(service)
                .on_fingerprint(notifications_fingerprint)
                .on_fingerprint_revision(move |_app: &NotificationsApp| fingerprint_revision.get())
                .on_deadline(|app: &NotificationsApp| app.next_deadline_ms())
                .on_wake_attach(|app: &mut NotificationsApp, wake: RuntimeControl| {
                    app.attach_wake(wake);
                })
                .on_window_bindings_revision(move |_app: &NotificationsApp| {
                    Some(bindings_revision.get())
                })
                .on_command(move |_app: &mut NotificationsApp, _now_ms| {
                    bump_notifications_dirty(&command_revision);
                })
                .redraw_at_deadline()
                .on_force_redraw(|app: &NotificationsApp| app.popups.visible);
            Ok(boxed.into_host())
        }
        "clipboard" => {
            let mut app = ClipboardApp::mount(env, &[]).map_err(|error| error.to_string())?;
            let registry = app.register_commands();
            let mut service = Service::new(app, registry).map_err(|error| error.to_string())?;
            ClipboardApp::attach_service_hooks(&mut service);
            let boxed = HostServiceBox::new_windowed(service)
                .on_wake_attach(|app: &mut ClipboardApp, wake: RuntimeControl| {
                    app.attach_wake_notifier(wake.notifier());
                })
                .on_window_bindings_revision(
                    |app: &ClipboardApp| {
                        if app.picker.visible { None } else { Some(0) }
                    },
                )
                .on_force_redraw(|app: &ClipboardApp| app.picker.visible);
            Ok(boxed.into_host())
        }
        "keyboard" => {
            let mut app = KeyboardApp::mount(env, &[]).map_err(|error| error.to_string())?;
            let registry = app.register_commands();
            let mut service = Service::new(app, registry).map_err(|error| error.to_string())?;
            KeyboardApp::attach_service_hooks(&mut service);
            let boxed = HostServiceBox::new_windowed(service)
                .on_deadline(|app: &KeyboardApp| app.next_deadline())
                .on_wake_attach(|app: &mut KeyboardApp, wake: RuntimeControl| {
                    app.attach_wake_notifier(wake.notifier());
                })
                .on_window_bindings_revision(|app: &KeyboardApp| {
                    if app.enabled && app.visible {
                        None
                    } else {
                        Some(0)
                    }
                })
                .redraw_at_deadline();
            Ok(boxed.into_host())
        }
        "promptd" => {
            let app = PromptdApp::mount(env, &[]).map_err(|error| error.to_string())?;
            let service = app.service().map_err(|error| error.to_string())?;
            let boxed = HostServiceBox::new_windowed(service)
                .on_deadline(|app: &PromptdApp| app.backend.next_deadline_ms())
                .on_window_bindings_revision(|app: &PromptdApp| match app.backend.window_state() {
                    Some(state) if state.visible => None,
                    _ => Some(0),
                })
                .redraw_at_deadline();
            Ok(boxed.into_host())
        }
        "portal" => {
            let app = PortalApp::mount(env, &[]).map_err(|error| error.to_string())?;
            let service = app.service().map_err(|error| error.to_string())?;
            let boxed = HostServiceBox::new_windowed(service)
                .on_fingerprint(|app: &PortalApp| app.host_fingerprint())
                .on_wake_attach(|app: &mut PortalApp, wake: RuntimeControl| {
                    app.attach_wake(wake);
                })
                .on_window_bindings_revision(|app: &PortalApp| {
                    if app.backend.has_active_handles() {
                        None
                    } else {
                        Some(0)
                    }
                });
            Ok(boxed.into_host())
        }
        "polkit" => {
            let app = PolkitApp::mount(env, &[]).map_err(|error| error.to_string())?;
            let service = app.service().map_err(|error| error.to_string())?;
            let boxed = HostServiceBox::new_windowed(service)
                .on_deadline(|app: &PolkitApp| app.next_deadline_ms())
                .on_window_bindings_revision(|_app: &PolkitApp| Some(0))
                .redraw_at_deadline();
            Ok(boxed.into_host())
        }
        "notes" => {
            let mut app = NotesApp::mount(env, args).map_err(|error| error.to_string())?;
            app.quit_when_empty = !resident;
            let service = app.service().map_err(|error| error.to_string())?;
            let boxed = HostServiceBox::new_windowed(service)
                .on_deadline(|app: &NotesApp| app.next_deadline())
                .redraw_at_deadline()
                .on_unload(|app: &mut NotesApp| app.take_unload_request())
                .on_quit(|app: &mut NotesApp| app.take_quit_request())
                .on_restore(|app: &mut NotesApp| {
                    app.cancel_cold_start_default();
                    let _ = app.mount_lazy();
                })
                .on_shutdown(|app: &mut NotesApp| app.unmount_lazy());
            Ok(boxed.into_host())
        }
        "files" => {
            let mut app = FilesApp::mount(env, args).map_err(|error| error.to_string())?;
            let registry = app.register_commands();
            let mut service = Service::new(app, registry).map_err(|error| error.to_string())?;
            FilesApp::attach_service_hooks(&mut service);
            let boxed = HostServiceBox::new_windowed(service)
                .on_deadline(|app: &FilesApp| app.next_deadline_ms())
                .on_fingerprint(|app: &FilesApp| app.render_fingerprint())
                .on_window_bindings_revision(|app: &FilesApp| app.window_bindings_revision())
                .on_unload(|app: &mut FilesApp| app.take_unload_request())
                .on_restore(|app: &mut FilesApp| {
                    let _ = app.mount_lazy();
                })
                .on_shutdown(|app: &mut FilesApp| app.unmount_lazy());
            Ok(boxed.into_host())
        }
        "annotate" => {
            let mut app = AnnotateApp::mount(env, args).map_err(|error| error.to_string())?;
            let registry = app.register_commands();
            let mut service = Service::new(app, registry).map_err(|error| error.to_string())?;
            AnnotateApp::attach_service_hooks(&mut service);
            let boxed = HostServiceBox::new_windowed(service)
                .on_deadline(|app: &AnnotateApp| app.next_deadline_ms())
                .on_fingerprint(|app: &AnnotateApp| app.render_fingerprint())
                .on_unload(|app: &mut AnnotateApp| app.take_unload_request())
                .on_restore(|app: &mut AnnotateApp| {
                    let _ = app.mount_lazy();
                })
                .on_shutdown(|app: &mut AnnotateApp| app.unmount_lazy());
            Ok(boxed.into_host())
        }
        "media" => {
            let app = MediaApp::mount(env, args).map_err(|error| error.to_string())?;
            let service = build_media_service(app).map_err(|error| error.to_string())?;
            let boxed = HostServiceBox::new_windowed(service)
                .on_deadline(|app: &MediaApp| app.next_deadline_ms())
                .on_fingerprint(|app: &MediaApp| app.render_fingerprint())
                .on_wake_attach(|app: &mut MediaApp, wake: RuntimeControl| app.attach_wake(wake))
                .on_command(|app: &mut MediaApp, now_ms| {
                    app.now_ms = now_ms as f64;
                })
                .on_unload(|app: &mut MediaApp| app.take_unload_request())
                .on_restore(|app: &mut MediaApp| {
                    let _ = app.mount_lazy();
                })
                .on_shutdown(|app: &mut MediaApp| app.unmount_lazy());
            Ok(boxed.into_host())
        }
        other => Err(format!("unknown app '{other}'")),
    }
}

/// Build the media service and seed its clock from the shared runtime.
/// Without this, the first command creates a window at clock zero, putting the
/// first placement poll deadline in the past before the first frame maps.
fn build_media_service(mut app: MediaApp) -> Result<Service<MediaApp>, tinshell_app::ServiceError> {
    let registry = app.register_commands();
    let mut service = Service::new(app, registry)?;
    service.state.now_ms = service.runtime.now_ms() as f64;
    MediaApp::attach_service_hooks(&mut service);
    Ok(service)
}

fn mount_lazy_notes(state: &mut HostState) -> Result<(), String> {
    state.mount_app("notes", &[], true)
}

fn mount_lazy_files(state: &mut HostState) -> Result<(), String> {
    let restore = state.restoring_lazy;
    state.mount_app("files", &[], restore)
}

fn mount_lazy_annotate(state: &mut HostState) -> Result<(), String> {
    state.mount_app("annotate", &[], true)
}

fn mount_lazy_media(state: &mut HostState) -> Result<(), String> {
    let restore = state.restoring_lazy;
    state.mount_app("media", &[], restore)
}

fn unmount_lazy(state: &mut HostState, app: &str) {
    state.unmount_app(app);
}

fn unmount_lazy_notes(state: &mut HostState) {
    unmount_lazy(state, "notes");
}

fn unmount_lazy_files(state: &mut HostState) {
    unmount_lazy(state, "files");
}

fn unmount_lazy_annotate(state: &mut HostState) {
    unmount_lazy(state, "annotate");
}

fn unmount_lazy_media(state: &mut HostState) {
    unmount_lazy(state, "media");
}

/// Deterministic persistent app restore order after outputs are known.
pub const PERSISTENT_RESTORE_ORDER: &[&str] = &["notes", "files", "annotate", "media"];

/// Persistent apps present in `set` in restore order.
pub fn persistent_restore_order(set: &[String]) -> Vec<&'static str> {
    PERSISTENT_RESTORE_ORDER
        .iter()
        .copied()
        .filter(|app| set.iter().any(|member| member == app))
        .collect()
}

fn restore_wanted(state: &HostState, app: &str) -> bool {
    match app {
        "notes" => NotesState::for_paths(&state.paths).restore_signal(),
        "files" => files_restore_wanted(state),
        "annotate" => annotate_restore_wanted(state),
        "media" => media_restore_wanted(state),
        _ => false,
    }
}

fn notes_restore_wanted(state: &HostState) -> bool {
    restore_wanted(state, "notes")
}

fn files_restore_wanted(state: &HostState) -> bool {
    FilesState::for_paths(&state.paths).restore_wanted()
}

fn annotate_restore_wanted(state: &HostState) -> bool {
    AnnotateApp::restore_wanted(&state.paths)
}

fn media_restore_wanted(state: &HostState) -> bool {
    MediaState::for_paths(&state.paths).restore_signal()
}

fn register_lazy_apps(lazy: &mut LazyHost<HostState>, set: &[String]) {
    for app in LAZY_APPS {
        if set.iter().any(|member| member == app) {
            continue;
        }
        let spec = match *app {
            "notes" => LazyAppSpec::new("notes", mount_lazy_notes, unmount_lazy_notes)
                .restore_if(notes_restore_wanted),
            "files" => LazyAppSpec::new("files", mount_lazy_files, unmount_lazy_files)
                .restore_if(files_restore_wanted),
            "annotate" => LazyAppSpec::new("annotate", mount_lazy_annotate, unmount_lazy_annotate)
                .restore_if(annotate_restore_wanted),
            "media" => LazyAppSpec::new("media", mount_lazy_media, unmount_lazy_media)
                .restore_if(media_restore_wanted),
            _ => continue,
        };
        lazy.register(spec);
    }
}

fn serve_host(set: &[String], instance: &str, extra_argv: &[String]) -> Result<(), String> {
    let paths = Paths::from_env().map_err(|error| error.to_string())?;
    let resident = has_eager_member(set);
    let mut state = HostState {
        paths: paths.clone(),
        instance: instance.to_string(),
        set: set.to_vec(),
        resident,
        services: BTreeMap::new(),
        window_bridges: BTreeMap::new(),
        frame_runs: Vec::new(),
        wayland_connected: false,
        outputs: Vec::new(),
        claim_retry_at: None,
        restoring_lazy: false,
        quit: false,
        wake: None,
    };
    let logger = Logger::new("[host]");
    if resident && tinshell_ui::image::warm_gpu_images() {
        logger.log("gpu image warm-up started");
    }
    let mut runtime = Runtime::new().map_err(|error| error.to_string())?;
    state.attach_wake(runtime.control());
    state.wayland_connected = runtime.connect_wayland().is_ok();
    state.outputs = runtime.outputs();
    for app in CANONICAL_ORDER {
        if !state.set.iter().any(|member| member == app) {
            continue;
        }
        let args: &[String] = if LAZY_APPS.contains(app) {
            extra_argv
        } else {
            &[]
        };
        state.mount_app(app, args, false)?;
    }
    state.restore_explicit_persistent();
    let mut lazy = LazyHost::with_restore(
        paths.clone(),
        instance.to_string(),
        std::process::id() as i32,
        instance == "shell",
    );
    if resident {
        register_lazy_apps(&mut lazy, set);
        state.restoring_lazy = true;
        let report = lazy.restore(&mut state);
        state.restoring_lazy = false;
        if !report.loaded.is_empty() {
            logger.log(&format!("restored lazy apps: {}", report.loaded.join(" ")));
        }
        if !report.claim_busy.is_empty() {
            logger.log(&format!(
                "lazy restore waiting for claims: {}",
                report.claim_busy.join(" ")
            ));
            state.claim_retry_at = Some(Instant::now() + Duration::from_millis(250));
        }
        for failed in &report.failed {
            logger.log(&format!(
                "lazy restore failed for '{}': {}",
                failed,
                lazy.last_error().unwrap_or("unknown error")
            ));
        }
        if !report.dropped.is_empty() {
            logger.log(&format!(
                "dropped lazy apps after repeated failures: {}",
                report.dropped.join(" ")
            ));
        }
    }
    let socket_path = paths.instance_socket_path(instance);
    runtime
        .attach_ipc(&socket_path)
        .map_err(|error| error.to_string())?;
    logger.log(&format!("instance '{instance}' hosting: {}", set.join(" ")));
    let result = serve_loop(&mut runtime, &mut state, &mut lazy);
    if state.wayland_connected {
        destroy_windows(&mut runtime, &mut state);
    }
    state.shutdown_all(&mut lazy);
    if result.is_ok() {
        std::thread::sleep(Duration::from_millis(50));
    }
    result
}

fn sync_windows(runtime: &mut Runtime, state: &mut HostState) {
    let now = Instant::now();
    let period = if state.frame_runs.is_empty() {
        Duration::ZERO
    } else {
        frame_log::frame_period(&runtime.outputs())
    };
    for run in &mut state.frame_runs {
        if run.frame_period.is_none() {
            run.frame_period = Some(period);
        }
        if run.next_due.is_none_or(|due| now >= due)
            && let Some(bridge) = state.window_bridges.get_mut(&run.target.app)
        {
            bridge.mark_window_dirty(run.target.window);
        }
    }
    let HostState {
        services,
        window_bridges,
        frame_runs,
        ..
    } = state;
    let initial_scale = if services
        .keys()
        .any(|app| !window_bridges.contains_key(app.as_str()))
    {
        tinshell_app::bridge::shared_output_scale(&runtime.outputs())
    } else {
        1.0
    };
    for app in services.keys() {
        if !window_bridges.contains_key(app.as_str()) {
            window_bridges.insert(app.clone(), WindowBridge::new(initial_scale));
        }
    }
    let mut removed = Vec::new();
    let mut presented = Vec::new();
    for (app, bridge) in window_bridges.iter_mut() {
        let Some(service) = services.get_mut(app) else {
            if let Err(error) = bridge.destroy_all(runtime) {
                eprintln!("tinshell-host: window teardown failed for '{app}': {error}");
            }
            removed.push(app.clone());
            continue;
        };
        let dirty_windows = service.take_dirty_windows();
        let redraw = service.take_redraw();
        let mut window_app = ServiceWindowApp {
            service: service.as_mut(),
        };
        if let Err(error) = bridge.sync(runtime, &window_app) {
            eprintln!("tinshell-host: window sync failed for '{app}': {error}");
        }
        if let Some(keys) = dirty_windows {
            for key in keys {
                if let Some(window) = bridge.window_id(&key) {
                    bridge.mark_window_dirty(window);
                }
            }
        } else if redraw {
            bridge.mark_all_dirty();
        }
        let tracked: Vec<WindowId> = frame_runs
            .iter()
            .filter(|run| run.target.app.as_str() == app.as_str())
            .map(|run| run.target.window)
            .collect();
        for window in &tracked {
            let _ = runtime.force_next_frame(*window);
        }
        if bridge.has_dirty() {
            if tracked.is_empty() {
                if let Err(error) = bridge.present_dirty(runtime, &mut window_app) {
                    eprintln!("tinshell-host: window present failed for '{app}': {error}");
                }
            } else {
                let mut presented_here = Vec::new();
                let render_started = Instant::now();
                match bridge.present_dirty_with(runtime, &mut window_app, |id| {
                    presented_here.push((id, render_started, Instant::now()));
                }) {
                    Ok(_) => presented.extend(presented_here),
                    Err(error) => {
                        eprintln!("tinshell-host: window present failed for '{app}': {error}");
                    }
                }
            }
        }
    }
    for app in removed {
        window_bridges.remove(&app);
    }
    for (window, render_started, at) in presented {
        for run in frame_runs
            .iter_mut()
            .filter(|run| run.target.window == window)
        {
            let period = run.frame_period.unwrap_or(period);
            let render_cost = at.saturating_duration_since(render_started);
            run.record_presented(at, period, render_cost);
        }
    }
}

fn dispatch_window_event(runtime: &mut Runtime, state: &mut HostState, event: &WindowEvent) {
    let HostState {
        services,
        window_bridges,
        ..
    } = state;
    for (app, bridge) in window_bridges.iter_mut() {
        let Some(service) = services.get_mut(app) else {
            continue;
        };
        let mut window_app = ServiceWindowApp {
            service: service.as_mut(),
        };
        match bridge.handle_event(runtime, &mut window_app, event) {
            Ok(true) => break,
            Ok(false) => {}
            Err(error) => {
                eprintln!("tinshell-host: window event failed for '{app}': {error}");
                break;
            }
        }
    }
}

fn dispatch_output_event(state: &mut HostState, event: &OutputEvent) {
    if event.change == OutputChange::Removed {
        state.outputs.retain(|output| output.id != event.output.id);
    } else if let Some(existing) = state
        .outputs
        .iter_mut()
        .find(|output| output.id == event.output.id)
    {
        *existing = event.output.clone();
    } else {
        state.outputs.push(event.output.clone());
    }
    for service in state.services.values_mut() {
        service.output_event(event);
    }
    for bridge in state.window_bridges.values_mut() {
        bridge.mark_all_dirty();
    }
}

fn destroy_windows(runtime: &mut Runtime, state: &mut HostState) {
    for bridge in state.window_bridges.values_mut() {
        let _ = bridge.destroy_all(runtime);
    }
    state.window_bridges.clear();
}

fn serve_loop(
    runtime: &mut Runtime,
    state: &mut HostState,
    lazy: &mut LazyHost<HostState>,
) -> Result<(), String> {
    loop {
        if state.quit {
            return Ok(());
        }
        poll_services(state, lazy, runtime.now_ms());
        if state.wayland_connected {
            sync_windows(runtime, state);
            finish_frame_runs(state, Instant::now());
        }
        if state.quit {
            return Ok(());
        }
        let timeout = state.poll_timeout();
        let events = runtime.poll(timeout).map_err(|error| error.to_string())?;
        for event in events {
            match event {
                RuntimeEvent::Ipc(ipc) => handle_ipc(state, lazy, ipc),
                RuntimeEvent::Window(event) if state.wayland_connected => {
                    dispatch_window_event(runtime, state, &event)
                }
                RuntimeEvent::Output(event) if state.wayland_connected => {
                    dispatch_output_event(state, &event)
                }
                RuntimeEvent::Timer(_)
                | RuntimeEvent::Service(_)
                | RuntimeEvent::Window(_)
                | RuntimeEvent::Output(_) => {}
            }
        }
    }
}

fn poll_services(state: &mut HostState, lazy: &mut LazyHost<HostState>, now_ms: u64) {
    let resident = state.resident;
    let dock_owns_process = state.instance == "dock";
    let mut unload_requests = Vec::new();
    let mut quit_requested = false;
    for (name, service) in state.services.iter_mut() {
        service.poll();
        if service.take_unload_request() {
            unload_requests.push(name.clone());
        }
        if service.take_quit_request() && (!resident || dock_owns_process) {
            quit_requested = true;
        }
    }
    for name in unload_requests {
        lazy.schedule_unload(&name, now_ms);
    }
    if quit_requested {
        state.quit = true;
    }
    let _ = lazy.poll_unloads(state, now_ms);
    if state
        .claim_retry_at
        .is_some_and(|deadline| Instant::now() >= deadline)
    {
        state.restoring_lazy = true;
        let report = lazy.retry_claim_busy(state);
        state.restoring_lazy = false;
        if report.claim_busy.is_empty() {
            state.claim_retry_at = None;
        } else {
            state.claim_retry_at = Some(Instant::now() + Duration::from_millis(250));
        }
    }
}

fn handle_ipc(state: &mut HostState, lazy: &mut LazyHost<HostState>, ipc: IpcRequest) {
    let IpcRequest { request, responder } = ipc;
    if request.version != tinshell_ipc::PROTOCOL_VERSION {
        let _ = responder.respond_reply(Reply::error(
            ErrorKind::Usage,
            format!("unsupported protocol version {}", request.version),
        ));
        return;
    }
    match request.call.clone() {
        Call::Ping => {
            let _ = responder.respond_reply(Reply::text("pong"));
        }
        Call::ListNamespaces => {
            let namespaces = state.namespaces(lazy);
            let _ = responder.respond_reply(Reply::json(json!({"namespaces": namespaces})));
        }
        Call::LazyStatus => {
            let loaded = lazy.loaded_apps();
            let _ = responder.respond_reply(Reply::json(json!({"loaded": loaded})));
        }
        Call::Quit => {
            let _ = responder.respond_reply(Reply::text("ok"));
            state.quit = true;
        }
        Call::Invoke { argv } => {
            handle_invoke(state, lazy, request, &argv, responder);
        }
    }
}

fn handle_invoke(
    state: &mut HostState,
    lazy: &mut LazyHost<HostState>,
    request: Request,
    argv: &[String],
    responder: CommandResponder,
) {
    let Some(namespace) = argv.first().map(String::as_str) else {
        let _ = responder.respond_reply(Reply::error(ErrorKind::Usage, "empty command"));
        return;
    };
    if namespace == "media" && state.set.len() == 1 && state.set[0] == "clipboard" {
        let paths = state.paths.clone();
        let instance = state.instance.clone();
        let argv = argv.to_vec();
        std::thread::spawn(move || {
            let reply = forward_media_invoke(&paths, &instance, &argv);
            let _ = responder.respond_reply(reply);
        });
        return;
    }
    let command = argv.get(1).map(String::as_str);
    if namespace == "lazy" {
        if command == Some("status") {
            let _ = responder.respond_reply(Reply::text(lazy.loaded_apps().join(" ")));
        } else {
            let _ = responder.respond_reply(Reply::error(
                ErrorKind::UnknownCommand,
                format!("unknown command '{}' under 'lazy'", command.unwrap_or("")),
            ));
        }
        return;
    }
    if namespace == state.instance
        && !state.app_owns_path(namespace, &["quit"])
        && command == Some("quit")
    {
        let _ = responder.respond_reply(Reply::text("quitting"));
        state.quit = true;
        return;
    }
    if namespace == state.instance
        && command == Some("debug")
        && argv.get(2).map(String::as_str) == Some("build")
        && !state.app_owns_path(namespace, &["debug", "build"])
    {
        let _ = responder.respond_reply(debug_build_reply(state));
        return;
    }
    if namespace == state.instance
        && command == Some("debug")
        && argv.get(2).map(String::as_str) == Some("frames")
        && !state.app_owns_path(namespace, &["debug", "frames"])
    {
        match start_debug_frames(state, &argv[3..], &responder) {
            Ok(()) => {}
            Err(reply) => {
                let _ = responder.respond_reply(reply);
            }
        }
        return;
    }
    if lazy.is_registered(namespace) {
        if command == Some("quit") && argv.len() == 2 {
            let _ = responder.respond_reply(Reply::text("quitting"));
            lazy.unload_now(state, namespace, true);
            return;
        }
        if !lazy.is_loaded(namespace) {
            if !lazy.ensure_loaded(state, namespace) {
                let detail = lazy.last_error().unwrap_or("mount failed").to_string();
                let _ = responder.respond_reply(Reply::error(
                    ErrorKind::Unavailable,
                    format!("failed to load app '{namespace}': {detail}"),
                ));
                return;
            }
        } else {
            let _ = lazy.cancel_unload(namespace);
        }
    }
    if let Some(service) = state.service_for_namespace(namespace) {
        service.serve(request, responder);
        return;
    }
    let _ = responder.respond_reply(Reply::error(
        ErrorKind::UnknownCommand,
        format!("unknown namespace '{namespace}'"),
    ));
}

/// Run the host binary and convert its result into an exit code.
pub fn main_exit(args: &[String]) -> ExitCode {
    ExitCode::from(run(args) as u8)
}

/// Entry point for the test helper binaries.
pub fn spawn_command_for_test(
    host_binary: &Path,
    set: &str,
    name: &str,
    extra: &[String],
) -> Command {
    let mut command = Command::new(host_binary);
    command
        .arg("internal-serve")
        .arg("--set")
        .arg(set)
        .arg("--name")
        .arg(name);
    if !extra.is_empty() {
        command.arg("--").args(extra);
    }
    command.stdin(Stdio::null());
    command
}

#[cfg(test)]
mod tests;
