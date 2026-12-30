use super::*;

pub fn usage() -> &'static str {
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

pub(super) fn run_start(options: &StartOptions) -> i32 {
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

    if !options.force
        && let Some(code) = check_double_claim(options, &paths)
    {
        return code;
    }
    if options.foreground {
        return exec_foreground(options, &paths, &host_binary, &env_pairs);
    }
    submit_transient_unit(options, &paths, &host_binary, env_pairs)
}

fn check_double_claim(options: &StartOptions, paths: &Paths) -> Option<i32> {
    let mut live = live_instances(paths);
    retire_shims_for(paths, &options.set, &mut live);
    for app in &options.set {
        if let Some(holder) = hosted_by(&live, app) {
            let holder = holder.name.clone();
            if options.if_absent {
                eprintln!(
                    "tinshell-host: app '{app}' already hosted by live instance '{holder}' — nothing to do (--if-absent)"
                );
                return Some(0);
            }
            eprintln!(
                "tinshell-host: app '{app}' already hosted by live instance '{holder}' — refusing to double-claim (use --force to override)"
            );
            return Some(2);
        }
    }
    None
}

fn exec_foreground(
    options: &StartOptions,
    paths: &Paths,
    host_binary: &Path,
    env_pairs: &[(String, String)],
) -> i32 {
    let mut command = crash_wrapper_command(
        &paths.crash_log,
        host_binary,
        &options.set,
        &options.name,
        &options.extra_argv,
    );
    for (key, value) in env_pairs {
        command.env(key, value);
    }
    if !has_eager_member(&options.set) {
        command.env_remove("TINSHELL_SHELL");
    }
    apply_session_env(&mut command);
    let error = command.exec();
    eprintln!("tinshell-host: exec failed: {error}");
    1
}

fn submit_transient_unit(
    options: &StartOptions,
    paths: &Paths,
    host_binary: &Path,
    mut env_pairs: Vec<(String, String)>,
) -> i32 {
    let _ = crate::common::output_timeout(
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
    let argv = transient_argv(options, paths, host_binary);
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

fn transient_argv(options: &StartOptions, paths: &Paths, host_binary: &Path) -> Vec<String> {
    let mut argv = vec![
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
    ];
    if !options.extra_argv.is_empty() {
        argv.push("--".to_string());
        argv.extend(options.extra_argv.iter().cloned());
    }
    argv
}

pub(super) fn retire_shims_for(
    paths: &Paths,
    set: &[String],
    live: &mut Vec<crate::common::LiveInstance>,
) {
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

pub(super) fn health_probe(instance: &str, set: &[String]) -> i32 {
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

pub(super) fn run_warm(set: &[String]) -> i32 {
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

pub(super) fn send_quit(paths: &Paths, instance: &str) -> bool {
    let request = Request::new(1, Call::Quit);
    tinshell_ipc::send_request(&paths.instance_socket_path(instance), &request)
        .map(|response| !matches!(response.reply, Reply::Error { .. }))
        .unwrap_or(false)
}

/// Stop an instance through its IPC quit call, then stop its unit.
pub fn stop_instance(paths: &Paths, instance: &str) {
    if send_quit(paths, instance) {
        let deadline = Instant::now() + super::restart::RESTART_SHUTDOWN_TIMEOUT;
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
    let _ = crate::common::output_timeout(
        "systemctl",
        &["--user", "reset-failed", &unit],
        Duration::from_secs(5),
    );
}

pub(super) fn run_stop(instance: &str) -> i32 {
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

pub(super) fn run_list(names_only: bool) -> i32 {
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

pub(super) fn run_status() -> i32 {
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

pub(super) fn run_namespaces(instance: &str) -> i32 {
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
