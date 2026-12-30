use super::*;

pub(super) const SYSTEMCTL_USER_RESTART: [&str; 2] = ["--user", "restart"];
pub(super) const RESTART_TIMEOUT: Duration = Duration::from_secs(20);
pub(super) const RESTART_RESET_TIMEOUT: Duration = Duration::from_secs(5);
pub(super) const RESTART_LOCK_FILE: &str = "restart-shell.lock";
pub(super) const RESTART_SKIP_WARM_FILE: &str = "restart-skip-warm";
pub(super) const RESTART_SKIP_WARM_TTL_SECS: u64 = 10;
pub(super) const RESTART_SKIP_WARM_CONSUME_TIMEOUT: Duration = Duration::from_secs(2);
pub(crate) const RESTART_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) fn restart_targets(live: &[LiveInstance], requested: Option<&str>) -> Vec<String> {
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

pub(super) fn default_restart_targets(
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

pub(super) fn internal_runtime_path(
    runtime_dir: &Path,
    deployment: Deployment,
    name: &str,
) -> PathBuf {
    let prefix = match deployment {
        Deployment::Production => "",
        Deployment::Development => "v2-",
    };
    runtime_dir.join(format!("{prefix}{name}"))
}

pub(super) fn restart_lock_path(runtime_dir: &Path, deployment: Deployment) -> PathBuf {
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

pub(crate) fn fresh_restart_skip_warm(created: u64, now: u64) -> bool {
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

pub(crate) fn wait_restart_skip_warm_consumed(path: &Path, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while path.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub(super) fn try_lock_restart(path: &Path) -> Result<Option<fs::File>, String> {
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

pub(super) fn restart_unit(target: &str) -> Result<(), String> {
    let reset_args = systemd::reset_failed_args(target);
    let reset_refs: Vec<&str> = reset_args.iter().map(String::as_str).collect();
    let _ = crate::common::output_timeout("systemctl", &reset_refs, RESTART_RESET_TIMEOUT);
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

pub(super) fn restart_units(
    targets: &[String],
    mut restart: impl FnMut(&str) -> Result<(), String>,
) -> i32 {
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

pub(super) fn shutdown_live_targets_with(
    targets: &[String],
    mut request: impl FnMut(&str) -> bool,
    mut gone: impl FnMut(&str) -> bool,
    timeout: Duration,
) {
    for target in targets {
        if !request(target) {
            continue;
        }
        let deadline = Instant::now() + timeout;
        while !gone(target) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn shutdown_live_targets(paths: &Paths, targets: &[String]) {
    shutdown_live_targets_with(
        targets,
        |target| super::lifecycle::send_quit(paths, target),
        |target| crate::common::probe_namespaces(paths, target).is_none(),
        RESTART_SHUTDOWN_TIMEOUT,
    );
}

pub(crate) fn run_restart(instance: Option<&str>) -> i32 {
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
    shutdown_live_targets(&paths, &targets);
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
