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

/// Options for the `start` subcommand.
#[derive(Debug, Clone, PartialEq, Eq)]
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

const SYSTEMCTL_USER_RESTART: [&str; 2] = ["--user", "restart"];
const RESTART_TIMEOUT: Duration = Duration::from_secs(20);
const RESTART_RESET_TIMEOUT: Duration = Duration::from_secs(5);
const RESTART_LOCK_FILE: &str = "restart-shell.lock";
const RESTART_SKIP_WARM_FILE: &str = "restart-skip-warm";
const RESTART_SKIP_WARM_TTL_SECS: u64 = 10;
const RESTART_SKIP_WARM_CONSUME_TIMEOUT: Duration = Duration::from_secs(2);

fn restart_targets(live: &[LiveInstance], requested: Option<&str>) -> Vec<String> {
    match requested {
        Some(name) => vec![name.to_string()],
        None => {
            if live.iter().any(|item| item.name == "shell") {
                vec!["shell".to_string()]
            } else {
                live.iter().map(|item| item.name.clone()).collect()
            }
        }
    }
}

fn default_restart_targets(
    live: &[LiveInstance],
    requested: Option<&str>,
    production: bool,
) -> Vec<String> {
    let targets = restart_targets(live, requested);
    if targets.is_empty() && requested.is_none() && production {
        return vec!["shell".to_string()];
    }
    targets
}

fn internal_runtime_path(runtime_dir: &Path, deployment: Deployment, name: &str) -> PathBuf {
    let prefix = match deployment {
        Deployment::Production => "",
        Deployment::Development => "v2-",
    };
    runtime_dir.join(format!("{prefix}{name}"))
}

fn restart_lock_path(runtime_dir: &Path, deployment: Deployment) -> PathBuf {
    internal_runtime_path(runtime_dir, deployment, RESTART_LOCK_FILE)
}

pub(crate) fn restart_skip_warm_path(runtime_dir: &Path, deployment: Deployment) -> PathBuf {
    internal_runtime_path(runtime_dir, deployment, RESTART_SKIP_WARM_FILE)
}

pub(crate) fn mark_restart_skip_warm(path: &Path) -> bool {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    if let Some(parent) = path.parent()
        && fs::create_dir_all(parent).is_err()
    {
        return false;
    }
    fs::write(path, format!("{now}\n")).is_ok()
}

fn fresh_restart_skip_warm(created: u64, now: u64) -> bool {
    now >= created && now.saturating_sub(created) <= RESTART_SKIP_WARM_TTL_SECS
}

pub(crate) fn consume_restart_skip_warm(path: &Path) -> bool {
    let text = fs::read_to_string(path).ok();
    let _ = fs::remove_file(path);
    let Some(text) = text else {
        return false;
    };
    let Ok(created) = text.trim().parse::<u64>() else {
        return false;
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    fresh_restart_skip_warm(created, now)
}

fn wait_restart_skip_warm_consumed(path: &Path, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while path.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn try_lock_restart(path: &Path) -> Result<Option<fs::File>, String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("restart lock directory {}: {error}", parent.display()))?;
    }
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
        .map_err(|error| format!("restart lock {}: {error}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(error)) => {
            Err(format!("restart lock {}: {error}", path.display()))
        }
    }
}

fn restart_unit(target: &str) -> Result<(), String> {
    let reset_args = systemd::reset_failed_args(target);
    let reset_refs: Vec<&str> = reset_args.iter().map(String::as_str).collect();
    let _ = status_timeout("systemctl", &reset_refs, RESTART_RESET_TIMEOUT);
    let unit = systemd::unit_name(target);
    match status_timeout(
        "systemctl",
        &[SYSTEMCTL_USER_RESTART[0], SYSTEMCTL_USER_RESTART[1], &unit],
        RESTART_TIMEOUT,
    ) {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("exit code {}", status.code().unwrap_or(1))),
        Err(error) => Err(error),
    }
}

fn restart_units(targets: &[String], mut restart: impl FnMut(&str) -> Result<(), String>) -> i32 {
    let mut rc = 0;
    for target in targets {
        match restart(target) {
            Ok(()) => println!("tinshell-host: restarted {target}"),
            Err(error) => {
                eprintln!("tinshell-host: restart of {target} failed: {error}");
                rc = 1;
            }
        }
    }
    rc
}

fn run_restart(instance: Option<&str>) -> i32 {
    let paths = match Paths::from_env() {
        Ok(paths) => paths,
        Err(error) => {
            eprintln!("tinshell-host: {error}");
            return 1;
        }
    };
    let lock_path = restart_lock_path(&paths.runtime_dir, paths.deployment);
    let _restart_lock = match try_lock_restart(&lock_path) {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            println!("tinshell-host: restart already in progress");
            return 0;
        }
        Err(error) => {
            eprintln!("tinshell-host: {error}");
            return 1;
        }
    };
    let targets = default_restart_targets(
        &live_instances(&paths),
        instance,
        paths.deployment == Deployment::Production,
    );
    if targets.is_empty() {
        eprintln!("tinshell-host: no live instance to restart");
        return 1;
    }
    let shell_restart = targets.iter().any(|target| target == "shell");
    let skip_warm_path = restart_skip_warm_path(&paths.runtime_dir, paths.deployment);
    let marked = shell_restart && mark_restart_skip_warm(&skip_warm_path);
    let rc = restart_units(&targets, restart_unit);
    if marked {
        if rc == 0 {
            wait_restart_skip_warm_consumed(&skip_warm_path, RESTART_SKIP_WARM_CONSUME_TIMEOUT);
        } else {
            let _ = fs::remove_file(&skip_warm_path);
        }
    }
    rc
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

struct FrameTarget {
    app: String,
    window: WindowId,
    label: String,
}

struct ActiveFrameRun {
    target: FrameTarget,
    seconds: u64,
    started: Instant,
    recorder: FrameRecorder,
    next_due: Option<Instant>,
    frame_period: Option<Duration>,
    stall_note: Option<String>,
    responder: CommandResponder,
}

impl ActiveFrameRun {
    fn record_presented(&mut self, at: Instant, period: Duration, render_cost: Duration) {
        if let FrameRecord::Stalled(delta_us) = self.recorder.record(at) {
            self.stall_note = Some(frame_log::stall_note(delta_us));
        }
        // Start the next repaint early enough that render time does not add to
        // the display period once the instance keeps up.
        self.next_due = Some(at + period.saturating_sub(render_cost));
    }
}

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

fn select_frame_target(state: &HostState, prefix: &str) -> Option<FrameTarget> {
    for (app, bridge) in &state.window_bridges {
        for window in bridge.window_infos() {
            if !window.configured || (!prefix.is_empty() && !window.label.starts_with(prefix)) {
                continue;
            }
            return Some(FrameTarget {
                app: app.clone(),
                window: window.id,
                label: window.label,
            });
        }
    }
    None
}

fn start_debug_frames(
    state: &mut HostState,
    args: &[String],
    responder: &CommandResponder,
) -> Result<(), Reply> {
    let request = frame_log::parse_frame_request(args)
        .map_err(|message| Reply::error(ErrorKind::Usage, message))?;
    let Some(target) = select_frame_target(state, &request.prefix) else {
        let message = if request.prefix.is_empty() {
            "no mapped window to measure".to_string()
        } else {
            format!(
                "no mapped window whose label starts with \"{}\"",
                request.prefix
            )
        };
        return Err(Reply::error(ErrorKind::Unavailable, message));
    };
    state.frame_runs.push(ActiveFrameRun {
        target,
        seconds: request.seconds,
        started: Instant::now(),
        recorder: FrameRecorder::default(),
        next_due: None,
        frame_period: None,
        stall_note: None,
        responder: responder.clone(),
    });
    Ok(())
}

fn finish_frame_run(state: &HostState, run: &ActiveFrameRun, finished_at: Instant) -> Reply {
    let elapsed = finished_at.saturating_duration_since(run.started);
    let intervals = run.recorder.intervals_us();
    let Some(stats) = frame_log::compute_stats(intervals, elapsed) else {
        let note = run
            .stall_note
            .as_deref()
            .unwrap_or(frame_log::NO_FRAME_NOTE);
        return Reply::text(frame_log::report_no_frames(
            &run.target.label,
            elapsed,
            note,
        ));
    };
    let now_ms = tinshell_clipboard::time::now_ms();
    let epoch_secs = now_ms.div_euclid(1000);
    let offset_secs = tinshell_app::localtime::local_offset_seconds(epoch_secs);
    let ts_iso = frame_log::format_iso_local(epoch_secs, offset_secs);
    let row = frame_log::format_row(&ts_iso, &run.target.label, run.seconds, &stats);
    let path = frame_log::results_path(&state.paths);
    let wrote = frame_log::append_tsv(&path, &row).is_ok();
    Reply::text(frame_log::report_with_stats(
        &run.target.label,
        elapsed,
        &stats,
        run.stall_note.as_deref(),
        &path,
        wrote,
    ))
}

fn finish_frame_runs(state: &mut HostState, now: Instant) {
    let mut done = Vec::new();
    let mut kept = Vec::new();
    for run in state.frame_runs.drain(..) {
        let deadline = run.started + Duration::from_secs(run.seconds);
        if run.stall_note.is_some() || now >= deadline {
            done.push(run);
        } else {
            kept.push(run);
        }
    }
    state.frame_runs = kept;
    for run in done {
        let reply = finish_frame_run(state, &run, now);
        let _ = run.responder.respond_reply(reply);
    }
}

/// Content fingerprint for the notification windows. Replacing a live entry
/// keeps its id, so the fingerprint folds entry content, the centre visibility
/// and popup membership.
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
mod tests {
    use super::*;

    #[test]
    fn resolve_shell_preset_and_sorted_instance_name() {
        let set = resolve_set("shell").unwrap();
        let mut expected: Vec<String> = LONG_RUNNING_APPS
            .iter()
            .map(|app| (*app).to_string())
            .collect();
        expected.sort();
        assert_eq!(set, expected);
        assert_eq!(default_instance_name("shell", &set), "shell");
        let combo = resolve_set("notes,dock,dock").unwrap();
        assert_eq!(combo, vec!["dock".to_string(), "notes".to_string()]);
        assert_eq!(default_instance_name("notes,dock", &combo), "dock.notes");
        assert!(has_eager_member(&combo));
        let lazy_only = resolve_set("notes,files").unwrap();
        assert!(!has_eager_member(&lazy_only));
        assert_eq!(
            default_instance_name("notes,files", &lazy_only),
            "files.notes"
        );
    }

    #[test]
    fn resolve_set_refuses_unknown_and_empty_apps() {
        assert_eq!(resolve_set("").unwrap_err(), "empty app set");
        assert!(
            resolve_set("bogus")
                .unwrap_err()
                .contains("unknown app 'bogus'")
        );
    }

    #[test]
    fn parse_start_options_supports_contract_flags_and_extra_argv() {
        let args = vec![
            "--set".to_string(),
            "notes".to_string(),
            "--name".to_string(),
            "notes".to_string(),
            "--foreground".to_string(),
            "--".to_string(),
            "open".to_string(),
            "foo.md".to_string(),
        ];
        let options = parse_start_options(&args).unwrap();
        assert_eq!(options.set, vec!["notes".to_string()]);
        assert_eq!(options.name, "notes");
        assert!(options.foreground);
        assert_eq!(
            options.extra_argv,
            vec!["open".to_string(), "foo.md".to_string()]
        );

        let positional =
            parse_start_options(&["dock".to_string(), "open".to_string(), "x".to_string()])
                .unwrap();
        assert_eq!(positional.set, vec!["dock".to_string()]);
        assert_eq!(
            positional.extra_argv,
            vec!["open".to_string(), "x".to_string()]
        );
        let positional = parse_start_options(&["dock".to_string()]).unwrap();
        assert_eq!(positional.set, vec!["dock".to_string()]);
        assert_eq!(positional.name, "dock");
    }

    #[test]
    fn parse_start_options_rejects_unsafe_instance_names() {
        let args = vec![
            "--set".to_string(),
            "dock".to_string(),
            "--name".to_string(),
            "bad/name".to_string(),
        ];
        assert!(parse_start_options(&args).is_err());
    }

    #[test]
    fn default_instance_names_match_sorted_sets() {
        let set = resolve_set("notes,files").unwrap();
        assert_eq!(default_instance_name("notes,files", &set), "files.notes");
    }

    #[test]
    fn host_env_pair_set_omits_shell_for_lazy_only_sets() {
        let dir = std::env::temp_dir().join(format!("tinshell-host-env-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = Paths::resolve(
            &tinshell_paths::MapEnv::new()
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
                ),
        )
        .unwrap();
        let lazy_set = resolve_set("notes").unwrap();
        let pairs = host_env_pairs(&lazy_set, "notes", &paths);
        assert!(!pairs.iter().any(|(key, _)| key == "TINSHELL_SHELL"));
        let eager_set = resolve_set("dock").unwrap();
        let pairs = host_env_pairs(&eager_set, "dock", &paths);
        assert!(
            pairs
                .iter()
                .any(|(key, value)| key == "TINSHELL_SHELL" && value == "1")
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[derive(Default)]
    struct DemoWindows {
        events: Vec<String>,
        outputs: usize,
    }

    impl WindowApplication for DemoWindows {
        fn window_bindings(&self) -> Vec<WindowBinding> {
            vec![WindowBinding::new(
                "main",
                tinshell_window::WindowSpec::xdg(
                    "demo.test",
                    "demo",
                    tinshell_window::WindowSizeRules::pinned(20, 10),
                ),
            )]
        }

        fn window_event(&mut self, key: &str, event: &WindowEvent) {
            self.events.push(format!("{key}:{event:?}"));
        }

        fn render_window(
            &mut self,
            _key: &str,
            width: u32,
            height: u32,
            _scale: f64,
        ) -> Result<ImageSurface, String> {
            ImageSurface::create(cairo::Format::ARgb32, width as i32, height as i32)
                .map_err(|error| error.to_string())
        }

        fn output_event(&mut self, _event: &OutputEvent) {
            self.outputs += 1;
        }
    }

    #[test]
    fn host_service_box_attaches_window_bindings_events_and_render() {
        let service = Service::new(
            DemoWindows::default(),
            tinshell_app::CommandRegistry::new("demo"),
        )
        .unwrap();
        let mut boxed = HostServiceBox::new_windowed(service);
        let bindings = boxed.window_bindings();
        assert_eq!(bindings.len(), 1);
        assert_eq!(bindings[0].key, "main");
        boxed.window_event(
            "main",
            &WindowEvent::Configure {
                window: tinshell_app::WindowId(1),
                width: 20,
                height: 10,
            },
        );
        assert_eq!(boxed.service.state.events.len(), 1);
        let surface = boxed.render_window("main", 20, 10, 1.0).unwrap();
        assert_eq!((surface.width(), surface.height()), (20, 10));
        boxed.output_event(&OutputEvent {
            output: tinshell_app::event::OutputInfo::default(),
            change: Default::default(),
        });
        assert_eq!(boxed.service.state.outputs, 1);

        let plain = HostServiceBox::new(
            Service::new(
                DemoWindows::default(),
                tinshell_app::CommandRegistry::new("demo"),
            )
            .unwrap(),
        );
        assert!(plain.window_bindings().is_empty());
    }

    #[test]
    fn host_service_box_forwards_bindings_revision_to_window_app() {
        struct RevisionApp {
            revision: Option<u64>,
        }
        impl WindowApplication for RevisionApp {
            fn window_bindings(&self) -> Vec<WindowBinding> {
                Vec::new()
            }
            fn window_bindings_revision(&self) -> Option<u64> {
                self.revision
            }
            fn window_event(&mut self, _key: &str, _event: &WindowEvent) {}
            fn render_window(
                &mut self,
                _key: &str,
                _width: u32,
                _height: u32,
                _scale: f64,
            ) -> Result<ImageSurface, String> {
                Err("no windows".to_string())
            }
        }
        let service = Service::new(
            RevisionApp { revision: Some(7) },
            tinshell_app::CommandRegistry::new("revision"),
        )
        .unwrap();
        let boxed = HostServiceBox::new_windowed(service)
            .on_window_bindings_revision(|app: &RevisionApp| app.revision);
        assert_eq!(boxed.window_bindings_revision(), Some(7));
        let mut boxed = boxed;
        let app = ServiceWindowApp {
            service: &mut boxed,
        };
        assert_eq!(app.window_bindings_revision(), Some(7));
    }

    #[test]
    fn host_service_fallback_bindings_revision_tracks_window_changes() {
        struct FallbackApp;
        impl WindowApplication for FallbackApp {
            fn window_bindings(&self) -> Vec<WindowBinding> {
                Vec::new()
            }
            fn window_event(&mut self, _key: &str, _event: &WindowEvent) {}
            fn render_window(
                &mut self,
                _key: &str,
                _width: u32,
                _height: u32,
                _scale: f64,
            ) -> Result<ImageSurface, String> {
                Err("no windows".to_string())
            }
        }
        let service =
            Service::new(FallbackApp, tinshell_app::CommandRegistry::new("fallback")).unwrap();
        let mut boxed = HostServiceBox::new_windowed(service);
        let initial = boxed
            .window_bindings_revision()
            .expect("apps without a revision callback get a host revision");
        boxed.poll();
        assert_eq!(
            boxed.window_bindings_revision(),
            Some(initial),
            "idle poll keeps the fallback revision stable"
        );
        boxed.window_event(
            "main",
            &WindowEvent::Focus {
                window: WindowId(1),
                focused: true,
            },
        );
        let after_event = boxed.window_bindings_revision().unwrap();
        assert_ne!(after_event, initial);
        boxed.output_event(&OutputEvent {
            output: tinshell_app::event::OutputInfo::default(),
            change: Default::default(),
        });
        let after_output = boxed.window_bindings_revision().unwrap();
        assert_ne!(after_output, after_event);
        boxed.restore_session();
        let after_restore = boxed.window_bindings_revision().unwrap();
        assert_ne!(after_restore, after_output);

        let explicit =
            Service::new(FallbackApp, tinshell_app::CommandRegistry::new("explicit")).unwrap();
        let boxed = HostServiceBox::new_windowed(explicit)
            .on_window_bindings_revision(|_app: &FallbackApp| None);
        assert_eq!(
            boxed.window_bindings_revision(),
            None,
            "explicit None keeps always-sync semantics"
        );
    }

    #[test]
    fn host_service_poll_redraws_or_idles_on_deadline() {
        struct TimedApp {
            deadline: Option<u64>,
        }
        impl WindowApplication for TimedApp {
            fn window_bindings(&self) -> Vec<WindowBinding> {
                Vec::new()
            }
            fn window_event(&mut self, _key: &str, _event: &WindowEvent) {}
            fn render_window(
                &mut self,
                _key: &str,
                _width: u32,
                _height: u32,
                _scale: f64,
            ) -> Result<ImageSurface, String> {
                Err("no windows".to_string())
            }
        }
        let mut service = Service::new(
            TimedApp { deadline: Some(0) },
            tinshell_app::CommandRegistry::new("timed"),
        )
        .unwrap();
        service.set_hooks(tinshell_app::ServiceHooks::new().with_tick(
            |app: &mut TimedApp, now_ms| {
                if app.deadline.is_some_and(|deadline| deadline <= now_ms) {
                    app.deadline = Some(now_ms.saturating_add(60_000));
                }
            },
        ));
        let mut boxed = HostServiceBox::new(service)
            .on_deadline(|app: &TimedApp| app.deadline)
            .redraw_at_deadline();
        boxed.poll();
        assert!(boxed.take_redraw());
        boxed.poll();
        assert!(!boxed.take_redraw());
        boxed.poll();
        assert!(!boxed.take_redraw());
        boxed.service.state.deadline = Some(0);
        boxed.poll();
        assert!(boxed.take_redraw());
        assert!(!boxed.take_redraw());
    }

    #[test]
    fn host_service_deadline_callback_runs_once_per_loop() {
        use std::rc::Rc;

        struct TimedApp {
            deadline: Option<u64>,
        }
        let calls = Rc::new(Cell::new(0usize));
        let counter = Rc::clone(&calls);
        let service = Service::new(
            TimedApp {
                deadline: Some(500),
            },
            tinshell_app::CommandRegistry::new("timed"),
        )
        .unwrap();
        let mut boxed = HostServiceBox::new(service).on_deadline(move |app: &TimedApp| {
            counter.set(counter.get() + 1);
            app.deadline
        });
        boxed.poll();
        let after_first = calls.get();
        assert_eq!(after_first, 1);
        let _ = boxed.next_wake_ms();
        assert_eq!(calls.get(), after_first);
        boxed.poll();
        assert_eq!(calls.get(), after_first + 1);
        let _ = boxed.next_wake_ms();
        assert_eq!(calls.get(), after_first + 1);
    }

    #[test]
    fn host_service_wake_pending_requests_an_immediate_poll() {
        struct WakeApp {
            wake: bool,
        }
        let service = Service::new(
            WakeApp { wake: false },
            tinshell_app::CommandRegistry::new("wake"),
        )
        .unwrap();
        let mut boxed = HostServiceBox::new(service).on_wake_pending(|app: &WakeApp| app.wake);
        assert!(boxed.next_wake_ms().is_none());
        boxed.service.state.wake = true;
        assert_eq!(boxed.next_wake_ms(), Some(0));
    }

    struct PollTestApp {
        deadline: Option<u64>,
    }

    impl WindowApplication for PollTestApp {
        fn window_bindings(&self) -> Vec<WindowBinding> {
            Vec::new()
        }
        fn window_event(&mut self, _key: &str, _event: &WindowEvent) {}
        fn render_window(
            &mut self,
            _key: &str,
            _width: u32,
            _height: u32,
            _scale: f64,
        ) -> Result<ImageSurface, String> {
            Err("no windows".to_string())
        }
    }

    #[test]
    fn host_service_redraw_deadline_callback_runs_once_per_idle_poll() {
        use std::rc::Rc;
        let calls = Rc::new(Cell::new(0usize));
        let counter = Rc::clone(&calls);
        let mut service = Service::new(
            PollTestApp {
                deadline: Some(600),
            },
            tinshell_app::CommandRegistry::new("timed"),
        )
        .unwrap();
        service.set_hooks(
            ServiceHooks::new().with_tick(|app: &mut PollTestApp, now_ms| {
                if app.deadline.is_some_and(|deadline| deadline <= now_ms) {
                    app.deadline = Some(now_ms.saturating_add(600));
                }
            }),
        );
        let mut boxed = HostServiceBox::new(service)
            .on_deadline(move |app: &PollTestApp| {
                counter.set(counter.get() + 1);
                app.deadline
            })
            .redraw_at_deadline();
        boxed.poll();
        assert_eq!(calls.get(), 1);
        assert!(boxed.take_redraw());
        boxed.poll();
        assert_eq!(calls.get(), 2, "idle poll evaluates deadline once");
        assert!(!boxed.take_redraw());
        boxed.service.state.deadline = Some(0);
        boxed.poll();
        assert!(boxed.take_redraw());
        assert_eq!(calls.get(), 4, "due poll checks before and after tick");
    }

    #[test]
    fn host_service_fingerprint_is_gated_on_revision() {
        use std::rc::Rc;
        struct FingerprintApp {
            fingerprint: u64,
            revision: u64,
        }
        let calls = Rc::new(Cell::new(0usize));
        let counter = Rc::clone(&calls);
        let service = Service::new(
            FingerprintApp {
                fingerprint: 10,
                revision: 1,
            },
            tinshell_app::CommandRegistry::new("fp"),
        )
        .unwrap();
        let mut boxed = HostServiceBox::new(service)
            .on_fingerprint(move |app: &FingerprintApp| {
                counter.set(counter.get() + 1);
                app.fingerprint
            })
            .on_fingerprint_revision(|app: &FingerprintApp| app.revision);
        boxed.poll();
        assert_eq!(calls.get(), 1);
        boxed.poll();
        assert_eq!(
            calls.get(),
            1,
            "unchanged revision skips history fingerprint"
        );
        boxed.service.state.revision = 2;
        boxed.service.state.fingerprint = 11;
        boxed.poll();
        assert_eq!(calls.get(), 2);
        assert!(boxed.take_redraw());
    }

    #[test]
    fn host_service_bindings_revision_skips_closed_window_rebuild() {
        use std::rc::Rc;
        struct BindingApp {
            calls: Rc<Cell<usize>>,
            revision: Option<u64>,
        }
        impl WindowApplication for BindingApp {
            fn window_bindings(&self) -> Vec<WindowBinding> {
                self.calls.set(self.calls.get() + 1);
                Vec::new()
            }
            fn window_bindings_revision(&self) -> Option<u64> {
                self.revision
            }
            fn window_event(&mut self, _key: &str, _event: &WindowEvent) {}
            fn render_window(
                &mut self,
                _key: &str,
                _width: u32,
                _height: u32,
                _scale: f64,
            ) -> Result<ImageSurface, String> {
                Err("no windows".to_string())
            }
        }
        let calls = Rc::new(Cell::new(0usize));
        let service = Service::new(
            BindingApp {
                calls: Rc::clone(&calls),
                revision: Some(0),
            },
            tinshell_app::CommandRegistry::new("bind"),
        )
        .unwrap();
        let mut boxed = HostServiceBox::new_windowed(service)
            .on_window_bindings_revision(|app: &BindingApp| app.revision);
        let mut runtime = Runtime::new().unwrap();
        let mut bridge = WindowBridge::new(1.0);
        let window_app = ServiceWindowApp {
            service: &mut boxed,
        };
        bridge.sync(&mut runtime, &window_app).unwrap();
        assert_eq!(calls.get(), 1);
        bridge.sync(&mut runtime, &window_app).unwrap();
        assert_eq!(calls.get(), 1, "unchanged revision reuses cached bindings");
    }

    #[test]
    fn host_poll_timeout_blocks_without_deadlines_and_uses_earliest() {
        let dir =
            std::env::temp_dir().join(format!("tinshell-host-timeout-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = host_paths_at(&dir);
        let mut state = empty_host_state(&paths);
        assert!(
            state.poll_timeout().is_none(),
            "no deadlines must block until an event"
        );
        let service = Service::new(
            PollTestApp { deadline: Some(50) },
            tinshell_app::CommandRegistry::new("timed"),
        )
        .unwrap();
        let boxed = HostServiceBox::new(service).on_deadline(|app: &PollTestApp| app.deadline);
        state.services.insert("timed".to_string(), Box::new(boxed));
        let wait = state.poll_timeout().expect("service deadline");
        assert!(wait <= Duration::from_millis(50));
        assert!(wait >= Duration::from_millis(1));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn host_state_attach_wake_forwards_to_services() {
        use std::rc::Rc;
        let dir = std::env::temp_dir().join(format!("tinshell-host-wake-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = host_paths_at(&dir);
        let called = Rc::new(Cell::new(false));
        let flag = Rc::clone(&called);
        let service = Service::new(
            PollTestApp { deadline: None },
            tinshell_app::CommandRegistry::new("wake"),
        )
        .unwrap();
        let boxed =
            HostServiceBox::new(service).on_wake_attach(move |_app: &mut PollTestApp, wake| {
                wake.wake();
                flag.set(true);
            });
        let mut state = empty_host_state(&paths);
        state.services.insert("wake".to_string(), Box::new(boxed));
        let runtime = Runtime::new().unwrap();
        state.attach_wake(runtime.control());
        assert!(called.get());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn host_state_attaches_wake_to_services_mounted_after_attach() {
        use std::rc::Rc;
        let dir =
            std::env::temp_dir().join(format!("tinshell-host-late-wake-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = host_paths_at(&dir);
        let called = Rc::new(Cell::new(false));
        let flag = Rc::clone(&called);
        let service = Service::new(
            PollTestApp { deadline: None },
            tinshell_app::CommandRegistry::new("late"),
        )
        .unwrap();
        let boxed =
            HostServiceBox::new(service).on_wake_attach(move |_app: &mut PollTestApp, wake| {
                wake.wake();
                flag.set(true);
            });
        let mut state = empty_host_state(&paths);
        let runtime = Runtime::new().unwrap();
        state.attach_wake(runtime.control());
        assert!(!called.get());
        state.attach_and_insert("late", Box::new(boxed));
        assert!(
            called.get(),
            "service mounted after attach receives the wake handle"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn notifications_fingerprint_tracks_replacement_content_and_centre_state() {
        use tinshell_notifications::notifd::NotificationInput;
        use tinshell_notifications::persistence::MemoryPersistence;

        let dir =
            std::env::temp_dir().join(format!("tinshell-host-notif-fp-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = Paths::resolve(
            &tinshell_paths::MapEnv::new()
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
                ),
        )
        .unwrap();
        let env = AppEnv {
            identity: AppIdentity::development("notifications", "notifications"),
            paths,
        };
        let mut app =
            NotificationsApp::mount_with(env, &[], Box::new(MemoryPersistence::default()), 1_000)
                .unwrap();
        let empty = notifications_fingerprint(&app);
        let accepted =
            app.accept_notification(NotificationInput::new("app", "first", "body"), 1_000);
        let first = notifications_fingerprint(&app);
        assert_ne!(empty, first);
        let mut replacement = NotificationInput::new("app", "first", "changed body");
        replacement.replaces_id = accepted.id;
        app.accept_notification(replacement, 1_100);
        let replaced = notifications_fingerprint(&app);
        assert_ne!(first, replaced);
        app.centre_visible = true;
        assert_ne!(replaced, notifications_fingerprint(&app));
        let _ = fs::remove_dir_all(&dir);
    }

    fn host_paths_at(dir: &Path) -> Paths {
        Paths::resolve(
            &tinshell_paths::MapEnv::new()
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
                ),
        )
        .unwrap()
    }

    fn empty_host_state(paths: &Paths) -> HostState {
        HostState {
            paths: paths.clone(),
            instance: "testhost".to_string(),
            set: vec!["promptd".to_string()],
            resident: true,
            services: BTreeMap::new(),
            window_bridges: BTreeMap::new(),
            frame_runs: Vec::new(),
            wayland_connected: false,
            outputs: Vec::new(),
            claim_retry_at: None,
            restoring_lazy: false,
            quit: false,
            wake: None,
        }
    }

    fn invoke_ipc(
        runtime: &mut Runtime,
        state: &mut HostState,
        lazy: &mut LazyHost<HostState>,
        argv: &[&str],
    ) -> Reply {
        let socket = state.paths.instance_socket_path(&state.instance);
        let argv: Vec<String> = argv.iter().map(|token| (*token).to_string()).collect();
        let client = std::thread::spawn(move || {
            let request = Request::new(7, Call::Invoke { argv });
            tinshell_ipc::send_request(&socket, &request).unwrap().reply
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut handled = false;
        while !handled && Instant::now() < deadline {
            for event in runtime.poll(Some(Duration::from_millis(50))).unwrap() {
                if let RuntimeEvent::Ipc(ipc) = event {
                    handle_ipc(state, lazy, ipc);
                    handled = true;
                }
            }
        }
        assert!(handled, "ipc request did not arrive");
        client.join().unwrap()
    }

    #[test]
    fn debug_frames_command_reports_usage_and_missing_window_over_ipc() {
        let dir = PathBuf::from("/tmp").join(format!("tsh-df-err-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = host_paths_at(&dir);
        let mut state = empty_host_state(&paths);
        let mut lazy = LazyHost::new();
        let socket = paths.instance_socket_path("testhost");
        let mut runtime = Runtime::new().unwrap();
        runtime.attach_ipc(&socket).unwrap();

        assert_eq!(
            invoke_ipc(
                &mut runtime,
                &mut state,
                &mut lazy,
                &["testhost", "debug", "frames", "nope"]
            ),
            Reply::error(
                ErrorKind::Usage,
                "usage: debug frames [seconds] [window-label-prefix]"
            )
        );
        assert_eq!(
            invoke_ipc(
                &mut runtime,
                &mut state,
                &mut lazy,
                &["testhost", "debug", "frames", "1", "dock"]
            ),
            Reply::error(
                ErrorKind::Unavailable,
                "no mapped window whose label starts with \"dock\""
            )
        );
        assert_eq!(
            invoke_ipc(
                &mut runtime,
                &mut state,
                &mut lazy,
                &["testhost", "debug", "frames"]
            ),
            Reply::error(ErrorKind::Unavailable, "no mapped window to measure")
        );
        assert!(state.frame_runs.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    struct FrameTestPresenter {
        next: u32,
    }

    impl tinshell_app::WindowPresenter for FrameTestPresenter {
        fn create_window(
            &mut self,
            _spec: tinshell_window::WindowSpec,
            _scale: i32,
        ) -> Result<WindowId, tinshell_app::HostError> {
            self.next += 1;
            Ok(WindowId(self.next))
        }

        fn present(
            &mut self,
            _window: WindowId,
            _surface: &ImageSurface,
        ) -> Result<(), tinshell_app::HostError> {
            Ok(())
        }

        fn set_input_region(
            &mut self,
            _window: WindowId,
            _region: &tinshell_window::InputRegion,
        ) -> Result<(), tinshell_app::HostError> {
            Ok(())
        }

        fn set_keyboard_mode(
            &mut self,
            _window: WindowId,
            _mode: tinshell_window::KeyboardInteractivity,
        ) -> Result<(), tinshell_app::HostError> {
            Ok(())
        }

        fn set_visible(
            &mut self,
            _window: WindowId,
            _visible: bool,
        ) -> Result<(), tinshell_app::HostError> {
            Ok(())
        }

        fn destroy_window(&mut self, _window: WindowId) -> Result<(), tinshell_app::HostError> {
            Ok(())
        }
    }

    struct FrameTestApp {
        rendered: usize,
    }

    impl WindowApplication for FrameTestApp {
        fn window_bindings(&self) -> Vec<WindowBinding> {
            let spec = tinshell_window::WindowSpec::layer(
                tinshell_window::LayerSurfaceSpec::new("dock-pill", tinshell_window::Layer::Bottom)
                    .size(
                        tinshell_window::SurfaceDimension::Px(120),
                        tinshell_window::SurfaceDimension::Px(32),
                    ),
            );
            vec![WindowBinding::new("pill", spec)]
        }

        fn window_event(&mut self, _key: &str, _event: &WindowEvent) {}

        fn render_window(
            &mut self,
            _key: &str,
            width: u32,
            height: u32,
            _scale: f64,
        ) -> Result<ImageSurface, String> {
            self.rendered += 1;
            ImageSurface::create(cairo::Format::ARgb32, width as i32, height as i32)
                .map_err(|error| error.to_string())
        }
    }

    #[test]
    fn debug_frames_command_measures_writes_tsv_and_replies_fields_over_ipc() {
        let dir = PathBuf::from("/tmp").join(format!("tsh-df-run-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = host_paths_at(&dir);
        let mut state = empty_host_state(&paths);

        let mut presenter = FrameTestPresenter { next: 0 };
        let mut app = FrameTestApp { rendered: 0 };
        let mut bridge = WindowBridge::new(1.0);
        bridge.sync(&mut presenter, &app).unwrap();
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &WindowEvent::Configure {
                    window: WindowId(1),
                    width: 120,
                    height: 32,
                },
            )
            .unwrap();
        state.window_bridges.insert("dock".to_string(), bridge);

        let mut lazy = LazyHost::new();
        let socket = paths.instance_socket_path("testhost");
        let mut runtime = Runtime::new().unwrap();
        runtime.attach_ipc(&socket).unwrap();
        let client_socket = socket.clone();
        let client = std::thread::spawn(move || {
            let request = Request::new(
                11,
                Call::Invoke {
                    argv: vec![
                        "testhost".to_string(),
                        "debug".to_string(),
                        "frames".to_string(),
                        "1".to_string(),
                        "dock".to_string(),
                    ],
                },
            );
            tinshell_ipc::send_request(&client_socket, &request)
                .unwrap()
                .reply
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut handled = false;
        while !handled && Instant::now() < deadline {
            for event in runtime.poll(Some(Duration::from_millis(50))).unwrap() {
                if let RuntimeEvent::Ipc(ipc) = event {
                    handle_ipc(&mut state, &mut lazy, ipc);
                    handled = true;
                }
            }
        }
        assert!(handled, "debug frames request did not arrive");
        assert_eq!(state.frame_runs.len(), 1);
        assert_eq!(state.frame_runs[0].target.label, "dock-pill");
        assert_eq!(state.frame_runs[0].seconds, 1);

        let now = Instant::now();
        let run = &mut state.frame_runs[0];
        run.started = now - Duration::from_secs(2);
        let base = run.started;
        run.recorder.record(base + Duration::from_millis(10));
        run.recorder.record(base + Duration::from_millis(30));
        run.recorder.record(base + Duration::from_millis(60));
        finish_frame_runs(&mut state, Instant::now());
        assert!(state.frame_runs.is_empty());

        let reply = client.join().unwrap();
        let Reply::Text { text } = reply else {
            panic!("expected frame report text, got {reply:?}");
        };
        assert!(
            text.starts_with("window: dock-pill\nframes: 2 over "),
            "{text}"
        );
        assert!(text.contains("fps sustained"), "{text}");
        assert!(
            text.contains("intervals (ms): mean 25.0  p50 30.0  p95 30.0  worst 30.0  best 20.0"),
            "{text}"
        );
        assert!(
            text.contains("missed deadlines: 1 past 1.5x60Hz, 0 past 1.5x30Hz"),
            "{text}"
        );
        assert!(text.contains("logged to "), "{text}");

        let tsv_path = paths.state_dir.join("frame-runs.tsv");
        assert_eq!(
            tsv_path,
            dir.join("state/tinshell/frame-runs.tsv"),
            "dev frame log belongs under isolated state"
        );
        let tsv = fs::read_to_string(&tsv_path).unwrap();
        let lines: Vec<&str> = tsv.lines().collect();
        assert_eq!(lines.len(), 2, "{tsv}");
        assert_eq!(lines[0], frame_log::RESULTS_HEADER);
        let columns: Vec<&str> = lines[1].split('\t').collect();
        assert_eq!(columns.len(), 11, "{tsv}");
        assert_eq!(columns[1], "dock-pill");
        assert_eq!(columns[2], "1");
        assert_eq!(columns[3], "2");
        assert_eq!(columns[5], "25.0");
        assert_eq!(columns[6], "30.0");
        assert_eq!(columns[7], "30.0");
        assert_eq!(columns[8], "30.0");
        assert_eq!(columns[9], "1");
        assert_eq!(columns[10], "0");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn crash_wrapper_preserves_extra_argv() {
        let command = crash_wrapper_command(
            Path::new("/tmp/crash.log"),
            Path::new("/tmp/tinshell-host"),
            &["notes".to_string()],
            "notes",
            &["open".to_string(), "a b.md".to_string()],
        );
        let args: Vec<String> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert!(args.contains(&"internal-serve".to_string()));
        assert!(args.contains(&"a b.md".to_string()));
    }

    struct FingerprintWindows {
        fingerprints: Vec<(&'static str, u64)>,
    }

    impl WindowApplication for FingerprintWindows {
        fn window_bindings(&self) -> Vec<WindowBinding> {
            ["pill", "menu", "corner"]
                .into_iter()
                .map(|key| {
                    let spec = tinshell_window::WindowSpec::layer(
                        tinshell_window::LayerSurfaceSpec::new(key, tinshell_window::Layer::Bottom)
                            .size(
                                tinshell_window::SurfaceDimension::Px(120),
                                tinshell_window::SurfaceDimension::Px(32),
                            ),
                    );
                    WindowBinding::new(key, spec)
                })
                .collect()
        }

        fn window_event(&mut self, _key: &str, _event: &WindowEvent) {}

        fn render_window(
            &mut self,
            _key: &str,
            width: u32,
            height: u32,
            _scale: f64,
        ) -> Result<ImageSurface, String> {
            ImageSurface::create(cairo::Format::ARgb32, width as i32, height as i32)
                .map_err(|error| error.to_string())
        }
    }

    type RecordedDrag = (WindowId, u32, Vec<String>, Option<String>, (i32, i32));

    #[derive(Default)]
    struct RecordingPresenter {
        next: u32,
        presented: Vec<WindowId>,
        cursors: Vec<(WindowId, CursorRole)>,
        drag_starts: Vec<RecordedDrag>,
        fail_drag: bool,
    }

    impl tinshell_app::WindowPresenter for RecordingPresenter {
        fn create_window(
            &mut self,
            _spec: tinshell_window::WindowSpec,
            _scale: i32,
        ) -> Result<WindowId, tinshell_app::HostError> {
            self.next += 1;
            Ok(WindowId(self.next))
        }

        fn present(
            &mut self,
            window: WindowId,
            _surface: &ImageSurface,
        ) -> Result<(), tinshell_app::HostError> {
            self.presented.push(window);
            Ok(())
        }

        fn set_input_region(
            &mut self,
            _window: WindowId,
            _region: &tinshell_window::InputRegion,
        ) -> Result<(), tinshell_app::HostError> {
            Ok(())
        }

        fn set_keyboard_mode(
            &mut self,
            _window: WindowId,
            _mode: tinshell_window::KeyboardInteractivity,
        ) -> Result<(), tinshell_app::HostError> {
            Ok(())
        }

        fn set_visible(
            &mut self,
            _window: WindowId,
            _visible: bool,
        ) -> Result<(), tinshell_app::HostError> {
            Ok(())
        }

        fn destroy_window(&mut self, _window: WindowId) -> Result<(), tinshell_app::HostError> {
            Ok(())
        }

        fn set_pointer_cursor(
            &mut self,
            window: WindowId,
            role: CursorRole,
        ) -> Result<(), tinshell_app::HostError> {
            self.cursors.push((window, role));
            Ok(())
        }

        fn start_drag(
            &mut self,
            origin: WindowId,
            serial: u32,
            paths: &[String],
            text: Option<&str>,
            icon: &ImageSurface,
        ) -> Result<(), tinshell_app::HostError> {
            self.drag_starts.push((
                origin,
                serial,
                paths.to_vec(),
                text.map(str::to_string),
                (icon.width(), icon.height()),
            ));
            if self.fail_drag {
                return Err(tinshell_app::HostError::Protocol(
                    "drag refused".to_string(),
                ));
            }
            Ok(())
        }
    }

    #[test]
    fn window_fingerprints_mark_only_changed_surfaces_for_render() {
        let service = Service::new(
            FingerprintWindows {
                fingerprints: vec![("pill", 1), ("menu", 2), ("corner", 3)],
            },
            tinshell_app::CommandRegistry::new("demo"),
        )
        .unwrap();
        let mut boxed = HostServiceBox::new_windowed(service)
            .on_window_fingerprints(|app: &FingerprintWindows| app.fingerprints.clone());
        boxed.poll();
        let mut initial = boxed.take_dirty_windows().unwrap();
        initial.sort();
        assert_eq!(initial, vec!["corner", "menu", "pill"]);
        boxed.poll();
        assert!(boxed.take_dirty_windows().unwrap().is_empty());

        boxed.service.state.fingerprints[0].1 += 1;
        boxed.poll();
        assert_eq!(boxed.take_dirty_windows().unwrap(), vec!["pill"]);
        boxed.poll();
        assert!(boxed.take_dirty_windows().unwrap().is_empty());

        boxed.service.state.fingerprints[1].1 += 1;
        boxed.poll();
        assert_eq!(boxed.take_dirty_windows().unwrap(), vec!["menu"]);

        let mut app = FingerprintWindows {
            fingerprints: vec![("pill", 1), ("menu", 2), ("corner", 3)],
        };
        let mut bridge = WindowBridge::new(1.0);
        let mut presenter = RecordingPresenter::default();
        bridge.sync(&mut presenter, &app).unwrap();
        for key in ["pill", "menu", "corner"] {
            let window = bridge.window_id(key).unwrap();
            bridge
                .handle_event(
                    &mut presenter,
                    &mut app,
                    &WindowEvent::Configure {
                        window,
                        width: 120,
                        height: 32,
                    },
                )
                .unwrap();
        }
        bridge.present_dirty(&mut presenter, &mut app).unwrap();
        assert_eq!(presenter.presented.len(), 3);
        presenter.presented.clear();
        let pill = bridge.window_id("pill").unwrap();
        bridge.mark_window_dirty(pill);
        bridge.present_dirty(&mut presenter, &mut app).unwrap();
        assert_eq!(presenter.presented, vec![pill]);
        presenter.presented.clear();
        assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 0);
        assert!(presenter.presented.is_empty());
    }

    struct CursorTestApp;

    impl WindowApplication for CursorTestApp {
        fn window_bindings(&self) -> Vec<WindowBinding> {
            let spec = tinshell_window::WindowSpec::layer(
                tinshell_window::LayerSurfaceSpec::new("main", tinshell_window::Layer::Top).size(
                    tinshell_window::SurfaceDimension::Px(120),
                    tinshell_window::SurfaceDimension::Px(64),
                ),
            );
            vec![WindowBinding::new("main", spec)]
        }

        fn window_event(&mut self, _key: &str, _event: &WindowEvent) {}

        fn render_window(
            &mut self,
            _key: &str,
            width: u32,
            height: u32,
            _scale: f64,
        ) -> Result<ImageSurface, String> {
            ImageSurface::create(cairo::Format::ARgb32, width as i32, height as i32)
                .map_err(|error| error.to_string())
        }

        fn pointer_cursor(&self, _key: &str, x: f64, _y: f64) -> CursorRole {
            if x >= 40.0 {
                CursorRole::EwResize
            } else {
                CursorRole::Default
            }
        }
    }

    struct DragTestApp {
        request: Option<DragStartRequest>,
        failed_starts: usize,
    }

    impl WindowApplication for DragTestApp {
        fn window_bindings(&self) -> Vec<WindowBinding> {
            let spec = tinshell_window::WindowSpec::layer(
                tinshell_window::LayerSurfaceSpec::new("main", tinshell_window::Layer::Top).size(
                    tinshell_window::SurfaceDimension::Px(120),
                    tinshell_window::SurfaceDimension::Px(64),
                ),
            );
            vec![WindowBinding::new("main", spec)]
        }

        fn window_event(&mut self, _key: &str, _event: &WindowEvent) {}

        fn render_window(
            &mut self,
            _key: &str,
            width: u32,
            height: u32,
            _scale: f64,
        ) -> Result<ImageSurface, String> {
            ImageSurface::create(cairo::Format::ARgb32, width as i32, height as i32)
                .map_err(|error| error.to_string())
        }

        fn take_drag_start(&mut self) -> Option<DragStartRequest> {
            self.request.take()
        }

        fn drag_start_failed(&mut self) {
            self.failed_starts += 1;
        }
    }

    #[test]
    fn host_service_forwards_drag_start_through_bridge() {
        use tinshell_app::{InputSource, PointerKind};

        let icon = ImageSurface::create(cairo::Format::ARgb32, 42, 42).unwrap();
        let service = Service::new(
            DragTestApp {
                request: Some(DragStartRequest {
                    serial: 17,
                    paths: vec!["/tmp/a".into(), "/tmp/b".into()],
                    text: Some("shared text".into()),
                    icon,
                }),
                failed_starts: 0,
            },
            tinshell_app::CommandRegistry::new("drag"),
        )
        .unwrap();
        let mut boxed = HostServiceBox::new_windowed(service);
        let mut presenter = RecordingPresenter::default();
        let mut bridge = WindowBridge::new(1.0);
        let mut window_app = ServiceWindowApp {
            service: &mut boxed,
        };
        bridge.sync(&mut presenter, &window_app).unwrap();
        let id = bridge.window_id("main").unwrap();
        bridge
            .handle_event(
                &mut presenter,
                &mut window_app,
                &WindowEvent::Pointer {
                    window: id,
                    kind: PointerKind::Motion,
                    source: InputSource::Pointer,
                    x: 10.0,
                    y: 10.0,
                    modifiers: Default::default(),
                    serial: None,
                },
            )
            .unwrap();
        assert_eq!(
            presenter.drag_starts,
            vec![(
                id,
                17,
                vec!["/tmp/a".to_string(), "/tmp/b".to_string()],
                Some("shared text".to_string()),
                (42, 42),
            )]
        );
    }

    #[test]
    fn host_service_forwards_drag_start_failure_through_bridge() {
        use tinshell_app::{InputSource, PointerKind};

        let icon = ImageSurface::create(cairo::Format::ARgb32, 42, 42).unwrap();
        let service = Service::new(
            DragTestApp {
                request: Some(DragStartRequest {
                    serial: 23,
                    paths: vec!["/tmp/a".into()],
                    text: None,
                    icon,
                }),
                failed_starts: 0,
            },
            tinshell_app::CommandRegistry::new("drag"),
        )
        .unwrap();
        let mut boxed = HostServiceBox::new_windowed(service);
        let mut presenter = RecordingPresenter {
            fail_drag: true,
            ..Default::default()
        };
        let mut bridge = WindowBridge::new(1.0);
        let mut window_app = ServiceWindowApp {
            service: &mut boxed,
        };
        bridge.sync(&mut presenter, &window_app).unwrap();
        let id = bridge.window_id("main").unwrap();
        bridge
            .handle_event(
                &mut presenter,
                &mut window_app,
                &WindowEvent::Pointer {
                    window: id,
                    kind: PointerKind::Motion,
                    source: InputSource::Pointer,
                    x: 10.0,
                    y: 10.0,
                    modifiers: Default::default(),
                    serial: None,
                },
            )
            .unwrap();
        assert_eq!(boxed.service.state.failed_starts, 1);
    }

    #[test]
    fn host_service_forwards_pointer_cursor_through_bridge() {
        use tinshell_app::{InputSource, PointerKind};

        let service =
            Service::new(CursorTestApp, tinshell_app::CommandRegistry::new("cursor")).unwrap();
        let mut boxed = HostServiceBox::new_windowed(service);
        assert_eq!(
            boxed.pointer_cursor("main", 50.0, 10.0),
            CursorRole::EwResize
        );
        assert_eq!(boxed.pointer_cursor("main", 5.0, 10.0), CursorRole::Default);

        let mut presenter = RecordingPresenter::default();
        let mut bridge = WindowBridge::new(1.0);
        let mut window_app = ServiceWindowApp {
            service: &mut boxed,
        };
        bridge.sync(&mut presenter, &window_app).unwrap();
        let id = bridge.window_id("main").unwrap();
        bridge
            .handle_event(
                &mut presenter,
                &mut window_app,
                &WindowEvent::Pointer {
                    window: id,
                    kind: PointerKind::Motion,
                    source: InputSource::Pointer,
                    x: 50.0,
                    y: 10.0,
                    modifiers: Default::default(),
                    serial: None,
                },
            )
            .unwrap();
        assert_eq!(presenter.cursors, vec![(id, CursorRole::EwResize)]);
        bridge
            .handle_event(
                &mut presenter,
                &mut window_app,
                &WindowEvent::Pointer {
                    window: id,
                    kind: PointerKind::Motion,
                    source: InputSource::Pointer,
                    x: 5.0,
                    y: 10.0,
                    modifiers: Default::default(),
                    serial: None,
                },
            )
            .unwrap();
        assert_eq!(presenter.cursors.last(), Some(&(id, CursorRole::Default)));
        bridge
            .handle_event(
                &mut presenter,
                &mut window_app,
                &WindowEvent::Pointer {
                    window: id,
                    kind: PointerKind::Leave,
                    source: InputSource::Pointer,
                    x: 50.0,
                    y: 10.0,
                    modifiers: Default::default(),
                    serial: None,
                },
            )
            .unwrap();
        assert_eq!(presenter.cursors.last(), Some(&(id, CursorRole::Default)));
    }

    #[test]
    fn restart_targets_prefer_shell_and_keep_live_order() {
        let shell = LiveInstance {
            name: "shell".to_string(),
            namespaces: vec!["dock".to_string()],
        };
        let dock = LiveInstance {
            name: "dock".to_string(),
            namespaces: vec!["dock".to_string()],
        };
        let live = vec![dock.clone(), shell];
        assert_eq!(restart_targets(&live, None), vec!["shell".to_string()]);
        assert_eq!(
            restart_targets(&live, Some("dock")),
            vec!["dock".to_string()]
        );
        let others = vec![
            LiveInstance {
                name: "alpha".to_string(),
                namespaces: Vec::new(),
            },
            dock,
        ];
        assert_eq!(
            restart_targets(&others, None),
            vec!["alpha".to_string(), "dock".to_string()]
        );
    }

    #[test]
    fn restart_units_run_in_order_and_keep_going_after_failure() {
        let targets = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        let mut seen = Vec::new();
        let rc = restart_units(&targets, |target| {
            seen.push(target.to_string());
            match target {
                "b" => Err("systemctl: timed out".to_string()),
                _ => Ok(()),
            }
        });
        assert_eq!(rc, 1);
        assert_eq!(seen, vec!["a", "b", "c"]);
        assert_eq!(restart_units(&targets, |_| Ok(())), 0);
    }

    #[test]
    fn restart_uses_user_systemctl_restart_with_twenty_second_timeout() {
        assert_eq!(SYSTEMCTL_USER_RESTART, ["--user", "restart"]);
        assert_eq!(RESTART_TIMEOUT, Duration::from_secs(20));
        assert_eq!(RESTART_RESET_TIMEOUT, Duration::from_secs(5));
        assert_eq!(
            systemd::reset_failed_args("shell"),
            vec!["--user", "reset-failed", "tinshell-shell.service"]
        );
    }

    #[test]
    fn restart_targets_fall_back_to_production_shell_when_none_are_live() {
        assert_eq!(
            default_restart_targets(&[], None, true),
            vec!["shell".to_string()]
        );
        assert!(default_restart_targets(&[], None, false).is_empty());
    }

    #[test]
    fn restart_lock_serializes_overlapping_invocations() {
        let dir =
            std::env::temp_dir().join(format!("tinshell-restart-lock-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = restart_lock_path(&dir, Deployment::Production);
        assert_eq!(path.file_name().unwrap(), "restart-shell.lock");
        let first = try_lock_restart(&path).unwrap().unwrap();
        assert!(try_lock_restart(&path).unwrap().is_none());
        drop(first);
        assert!(try_lock_restart(&path).unwrap().is_some());
        let dev = restart_lock_path(&dir, Deployment::Development);
        assert_eq!(dev.file_name().unwrap(), "v2-restart-shell.lock");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn restart_skip_warm_marker_is_single_use_and_expires() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-restart-skip-warm-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let path = restart_skip_warm_path(&dir, Deployment::Production);
        let dev = restart_skip_warm_path(&dir, Deployment::Development);
        assert_eq!(path.file_name().unwrap(), "restart-skip-warm");
        assert_eq!(dev.file_name().unwrap(), "v2-restart-skip-warm");
        assert!(!consume_restart_skip_warm(&path));
        assert!(mark_restart_skip_warm(&path));
        assert!(consume_restart_skip_warm(&path));
        assert!(!path.exists());
        assert!(!consume_restart_skip_warm(&path));
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let expired = now.saturating_sub(RESTART_SKIP_WARM_TTL_SECS + 1);
        fs::write(&path, format!("{expired}\n")).unwrap();
        assert!(!consume_restart_skip_warm(&path));
        assert!(!path.exists());
        assert!(fresh_restart_skip_warm(100, 100));
        assert!(fresh_restart_skip_warm(
            100,
            100 + RESTART_SKIP_WARM_TTL_SECS
        ));
        assert!(!fresh_restart_skip_warm(
            100,
            101 + RESTART_SKIP_WARM_TTL_SECS
        ));
        assert!(!fresh_restart_skip_warm(100, 99));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn restart_waits_for_boot_to_consume_skip_warm_marker() {
        let dir =
            std::env::temp_dir().join(format!("tinshell-restart-wait-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = restart_skip_warm_path(&dir, Deployment::Production);
        assert!(mark_restart_skip_warm(&path));
        let remover = path.clone();
        let handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            let _ = fs::remove_file(remover);
        });
        let started = Instant::now();
        wait_restart_skip_warm_consumed(&path, Duration::from_millis(500));
        handle.join().unwrap();
        assert!(!path.exists());
        assert!(started.elapsed() < Duration::from_millis(500));
        let _ = fs::remove_dir_all(&dir);
    }

    struct RecordingService {
        name: &'static str,
        log: Rc<std::cell::RefCell<Vec<String>>>,
    }

    impl HostService for RecordingService {
        fn namespaces(&self) -> Vec<String> {
            vec![self.name.to_string()]
        }
        fn has_route(&self, _namespace: &str, _path: &[&str]) -> bool {
            false
        }
        fn serve(&mut self, _request: Request, _responder: CommandResponder) {}
        fn poll(&mut self) {}
        fn take_unload_request(&mut self) -> bool {
            false
        }
        fn take_quit_request(&mut self) -> bool {
            false
        }
        fn shutdown(&mut self) {}
        fn output_event(&mut self, event: &OutputEvent) {
            self.log
                .borrow_mut()
                .push(format!("output:{}:{}", self.name, event.output.id.0));
        }
        fn restore_session(&mut self) {
            self.log.borrow_mut().push(format!("restore:{}", self.name));
        }
    }

    #[test]
    fn persistent_restore_waits_for_outputs_and_uses_fixed_order() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-host-restore-order-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = host_paths_at(&dir);
        let log = Rc::new(std::cell::RefCell::new(Vec::new()));
        let mut state = empty_host_state(&paths);
        state.set = vec![
            "media".into(),
            "annotate".into(),
            "files".into(),
            "notes".into(),
        ];
        for app in ["media", "annotate", "files", "notes"] {
            state.services.insert(
                app.to_string(),
                Box::new(RecordingService {
                    name: app,
                    log: Rc::clone(&log),
                }),
            );
        }
        assert!(
            !log.borrow()
                .iter()
                .any(|entry| entry.starts_with("output:"))
        );
        state.outputs.push(OutputInfo {
            id: tinshell_app::OutputId(1),
            mode_width: 1920,
            mode_height: 1080,
            scale: 1,
            ..OutputInfo::default()
        });
        state.send_outputs_to("notes");
        state.restore_explicit_persistent();
        let recorded = log.borrow().clone();
        let note_output = recorded
            .iter()
            .position(|entry| entry == "output:notes:1")
            .unwrap();
        let first_restore = recorded
            .iter()
            .position(|entry| entry.starts_with("restore:"))
            .unwrap();
        assert!(note_output < first_restore);
        let order: Vec<&str> = recorded
            .iter()
            .filter_map(|entry| entry.strip_prefix("restore:"))
            .collect();
        assert_eq!(order, vec!["notes", "files", "annotate", "media"]);
        assert_eq!(
            persistent_restore_order(&state.set),
            vec!["notes", "files", "annotate", "media"]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn on_demand_files_lazy_mount_skips_restore_while_restore_pass_restores_saved_window() {
        use tinshell_app::session::{WindowGeometry, WindowRecord, WindowSession};

        let dir = std::env::temp_dir().join(format!(
            "tinshell-host-files-lazy-restore-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let folder = dir.join("folder");
        fs::create_dir_all(&folder).unwrap();
        let paths = host_paths_at(&dir);
        let geometry = WindowGeometry {
            x: 100.0,
            y: 100.0,
            w: 620.0,
            h: 390.0,
            workspace_id: Some(2.0),
            workspace_name: Some("2".into()),
            output_name: None,
            output_description: None,
        };
        let record = WindowRecord::new("files-1", "files-1", geometry).with_state(json!({
            "path": folder.to_string_lossy().into_owned()
        }));
        assert!(FilesState::for_paths(&paths).set_session(&WindowSession {
            windows: vec![record],
            active: Some("files-1".into()),
        }));
        let mut state = empty_host_state(&paths);
        state.restoring_lazy = false;
        mount_lazy_files(&mut state).unwrap();
        assert!(
            state
                .services
                .get("files")
                .unwrap()
                .window_bindings()
                .is_empty(),
            "on-demand launcher mount does not restore saved windows"
        );
        unmount_lazy_files(&mut state);
        state.restoring_lazy = true;
        mount_lazy_files(&mut state).unwrap();
        let bindings = state.services.get("files").unwrap().window_bindings();
        assert_eq!(bindings.len(), 1);
        assert_eq!(bindings[0].key, "files-1");
        unmount_lazy_files(&mut state);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn persistent_restore_predicates_read_durable_app_state() {
        use serde_json::json;
        use tinshell_annotate::{AnnotateState, AnnotateWindowPayload};
        use tinshell_app::session::{WindowGeometry, WindowRecord, WindowSession};
        use tinshell_media::{MediaState, MediaWindowMode, MediaWindowPayload, MediaZoomPayload};

        let dir = std::env::temp_dir().join(format!(
            "tinshell-host-restore-predicates-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = host_paths_at(&dir);
        let state = empty_host_state(&paths);
        assert!(!files_restore_wanted(&state));
        assert!(!annotate_restore_wanted(&state));
        assert!(!media_restore_wanted(&state));

        let folder = dir.join("folder");
        fs::create_dir_all(&folder).unwrap();
        let image = dir.join("image.png");
        fs::write(&image, b"x").unwrap();
        let session = |key: &str, payload| WindowSession {
            windows: vec![
                WindowRecord::new(key, key, WindowGeometry::new(10.0, 20.0, 400.0, 300.0))
                    .with_state(payload),
            ],
            active: Some(key.to_string()),
        };

        let files = session(
            "files-1",
            json!({"path": folder.to_string_lossy().into_owned()}),
        );
        assert!(FilesState::for_paths(&paths).set_session(&files));
        assert!(files_restore_wanted(&state));

        let annotate_payload = AnnotateWindowPayload {
            source_path: Some(image.to_string_lossy().into_owned()),
            ..AnnotateWindowPayload::default()
        };
        assert!(
            AnnotateState::for_paths(&paths)
                .set_windows(&session("annotate-1", annotate_payload.to_value()))
        );
        assert!(annotate_restore_wanted(&state));

        let media_payload = MediaWindowPayload {
            mode: MediaWindowMode::Viewer,
            path: String::new(),
            ring_path: None,
            ring_index: -1,
            playlist: Vec::new(),
            playlist_pos: -1,
            volume: 100.0,
            muted: false,
            speed: 1.0,
            zoom: MediaZoomPayload::Fit,
            animation_frame: None,
            time_pos: None,
            paused: true,
            width: 400.0,
            height: 300.0,
        };
        assert!(
            MediaState::for_paths(&paths)
                .set_session(&session("media-1", media_payload.to_value()))
        );
        assert!(media_restore_wanted(&state));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn on_demand_media_lazy_mount_skips_restore_and_maps_an_empty_window_promptly() {
        use tinshell_app::session::{WindowGeometry, WindowRecord, WindowSession};
        use tinshell_media::{MediaWindowMode, MediaWindowPayload, MediaZoomPayload};

        let dir = std::env::temp_dir().join(format!(
            "tinshell-host-media-lazy-restore-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = host_paths_at(&dir);
        let saved = dir.join("saved.png");
        fs::write(&saved, b"saved viewer file").unwrap();
        let payload = MediaWindowPayload {
            mode: MediaWindowMode::Viewer,
            path: saved.to_string_lossy().into_owned(),
            ring_path: None,
            ring_index: -1,
            playlist: Vec::new(),
            playlist_pos: -1,
            volume: 100.0,
            muted: false,
            speed: 1.0,
            zoom: MediaZoomPayload::Fit,
            animation_frame: None,
            time_pos: None,
            paused: true,
            width: 400.0,
            height: 300.0,
        };
        let saved_audio = dir.join("saved.mp3");
        fs::write(&saved_audio, b"saved transport file").unwrap();
        let transport_payload = MediaWindowPayload {
            mode: MediaWindowMode::Transport,
            path: saved_audio.to_string_lossy().into_owned(),
            ring_path: None,
            ring_index: -1,
            playlist: vec![saved_audio.to_string_lossy().into_owned()],
            playlist_pos: 0,
            volume: 100.0,
            muted: false,
            speed: 1.0,
            zoom: MediaZoomPayload::Fit,
            animation_frame: None,
            time_pos: Some(4.0),
            paused: true,
            width: 400.0,
            height: 300.0,
        };
        let viewer_record = WindowRecord::new(
            "media-7",
            "media-7",
            WindowGeometry::new(10.0, 20.0, 400.0, 300.0),
        )
        .with_state(payload.to_value());
        let transport_record = WindowRecord::new(
            "media-8",
            "media-8",
            WindowGeometry::new(60.0, 80.0, 400.0, 300.0),
        )
        .with_state(transport_payload.to_value());
        assert!(MediaState::for_paths(&paths).set_session(&WindowSession {
            windows: vec![viewer_record, transport_record],
            active: Some("media-7".into()),
        }));

        let mut state = empty_host_state(&paths);
        let mut lazy = LazyHost::new();
        register_lazy_apps(&mut lazy, &[]);
        let socket = paths.instance_socket_path("testhost");
        let mut runtime = Runtime::new().unwrap();
        runtime.attach_ipc(&socket).unwrap();

        let started = Instant::now();
        let reply = invoke_ipc(&mut runtime, &mut state, &mut lazy, &["media", "new"]);
        let command_elapsed = started.elapsed();
        assert_eq!(reply, Reply::text("ok"));
        assert!(
            command_elapsed < Duration::from_secs(2),
            "media new on demand must not wait on saved restore: {command_elapsed:?}"
        );
        let bindings = state.services.get("media").unwrap().window_bindings();
        assert_eq!(bindings.len(), 1, "on-demand mount replays no saved window");
        assert_eq!(bindings[0].key, "media-1");
        let session = MediaState::for_paths(&paths).session();
        assert_eq!(session.windows.len(), 2);
        assert_eq!(session.windows[0].key, "media-7");
        assert_eq!(session.windows[1].key, "media-8");

        let started = Instant::now();
        let surface = state
            .services
            .get_mut("media")
            .unwrap()
            .render_window("media-1", 670, 380, 1.0)
            .unwrap();
        let render_elapsed = started.elapsed();
        assert_eq!((surface.width(), surface.height()), (670, 380));
        assert!(
            render_elapsed < Duration::from_secs(2),
            "empty media first frame must render without backend or restore waits: {render_elapsed:?}"
        );
        state.services.get_mut("media").unwrap().shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn media_clock_is_seeded_before_first_window_tracking() {
        struct CountingHypr {
            clients_calls: Rc<Cell<usize>>,
        }
        impl tinshell_app::HyprlandBridge for CountingHypr {
            fn eval(&mut self, _code: &str) -> Result<(), String> {
                Ok(())
            }
            fn clients(&mut self) -> Result<Vec<tinshell_app::HyprClient>, String> {
                self.clients_calls.set(self.clients_calls.get() + 1);
                Ok(Vec::new())
            }
            fn dispatch(&mut self, _lua: &str) -> Result<(), String> {
                Ok(())
            }
        }

        let dir =
            std::env::temp_dir().join(format!("tinshell-host-media-clock-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = host_paths_at(&dir);
        let env = AppEnv {
            identity: AppIdentity::development("media", "media"),
            paths: paths.clone(),
        };
        let mut app = MediaApp::mount_with_factory(
            env,
            &[],
            Box::new(|| Box::new(tinshell_media::SimulatedBackend::new(None))),
        )
        .unwrap();
        let calls = Rc::new(Cell::new(0));
        app.set_hyprland(Box::new(CountingHypr {
            clients_calls: Rc::clone(&calls),
        }));
        let clock = Runtime::new().unwrap();
        while clock.now_ms() < 300 {
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(clock);
        let mut service = build_media_service(app).unwrap();
        let seeded = service.runtime.now_ms() as f64;
        assert!((service.state.now_ms - seeded).abs() < 100.0);
        service.state.new_surface_deferred(None).unwrap();
        let tick_now = service.runtime.now_ms() as f64;
        service.state.tick(tick_now);
        assert_eq!(
            calls.get(),
            0,
            "first empty window must not query Hyprland on its creation tick"
        );
        let later = service.state.now_ms + 250.0;
        service.state.tick(later);
        assert!(
            calls.get() > 0,
            "placement poll still runs once its deadline elapses"
        );
        service.state.unmount_lazy();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn command_callback_receives_the_current_runtime_clock() {
        struct ClockApp;
        fn clock_ping(_app: &mut ClockApp, _args: &[String]) -> Reply {
            Reply::text("pong")
        }

        let dir = std::env::temp_dir().join(format!(
            "tinshell-host-command-clock-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = host_paths_at(&dir);
        let mut registry = tinshell_app::CommandRegistry::new("clock");
        registry.register(&["ping"], clock_ping);
        let service = Service::new(ClockApp, registry).unwrap();
        let seen = Rc::new(Cell::new(0u64));
        let stamp = Rc::clone(&seen);
        let boxed = HostServiceBox::new(service).on_command(move |_app, now_ms| {
            stamp.set(now_ms);
        });
        let mut state = empty_host_state(&paths);
        state
            .services
            .insert("clock".to_string(), boxed.into_host());
        let mut lazy = LazyHost::new();
        let mut runtime = Runtime::new().unwrap();
        let socket = paths.instance_socket_path("testhost");
        runtime.attach_ipc(&socket).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        let call_start = runtime.now_ms();
        let reply = invoke_ipc(&mut runtime, &mut state, &mut lazy, &["clock", "ping"]);
        let call_end = runtime.now_ms();
        assert_eq!(reply, Reply::text("pong"));
        assert!(
            seen.get() >= call_start && seen.get() <= call_end,
            "callback clock {} outside [{call_start}, {call_end}]",
            seen.get()
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
