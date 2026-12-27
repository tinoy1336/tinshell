//! Boot orchestrator and fallback fleet.

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use tinshell_paths::Paths;

use crate::common::{
    LONG_RUNNING_APPS, apply_session_env, bin_path, live_instances, manifest_unit, output_timeout,
    probe_namespaces, status_timeout,
};
use crate::host::restart::{consume_restart_skip_warm, restart_skip_warm_path};

/// Default probe window in seconds for a booting shell.
pub const PROBE_WINDOW_S: u64 = 45;

const ARTIFACT_CHECK_TIMEOUT: Duration = Duration::from_secs(30);
const WARM_TIMEOUT: Duration = Duration::from_secs(300);
const HEALTH_POLL_INTERVAL: Duration = Duration::from_millis(100);

fn usage() -> &'static str {
    "usage: tinshell-boot boot|fleet"
}

/// Resolve the probe window with an optional environment override.
pub fn probe_window_seconds(raw: Option<&str>) -> u64 {
    raw.and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(PROBE_WINDOW_S)
}

fn probe_window() -> u64 {
    let raw = std::env::var("TINSHELL_BOOT_PROBE_WINDOW_S").ok();
    probe_window_seconds(raw.as_deref())
}

fn fleet_probe_seconds() -> u64 {
    std::env::var("TINSHELL_BOOT_FLEET_PROBE_S")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(3)
}

/// Long-running apps hosted by the fallback fleet.
pub fn fleet_apps() -> Vec<&'static str> {
    LONG_RUNNING_APPS.to_vec()
}

/// Run the boot CLI.
pub fn run(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some("boot") => cmd_boot(),
        Some("fleet") => cmd_fleet(),
        Some("-h" | "--help") => {
            println!("{}", usage());
            0
        }
        _ => {
            eprintln!("{}", usage());
            1
        }
    }
}

fn log(message: &str) {
    println!("tinshell-boot: {message}");
}

fn host_binary() -> Option<std::path::PathBuf> {
    bin_path("tinshell-host")
}

fn shell_healthy(paths: &Paths) -> bool {
    probe_namespaces(paths, "shell")
        .is_some_and(|namespaces| namespaces.iter().any(|ns| ns == "dock"))
}

fn fleet_needed(paths: &Paths) -> bool {
    let live = live_instances(paths);
    for app in fleet_apps() {
        let hosted = live
            .iter()
            .any(|instance| instance.namespaces.iter().any(|ns| ns == app));
        if !hosted {
            return true;
        }
    }
    false
}

fn fleet_spawn_app(host: &std::path::Path, app: &str, mode: &str) -> bool {
    if let Some(unit) = manifest_unit(app) {
        match status_timeout(
            "systemctl",
            &["--user", "start", unit],
            Duration::from_secs(15),
        ) {
            Ok(status) if status.success() => {
                log(&format!("fleet: {app} via {unit}"));
                return true;
            }
            _ => {
                log(&format!("fleet: unit {unit} failed to start"));
                return false;
            }
        }
    }
    let program = host.to_string_lossy().into_owned();
    match output_timeout(&program, &["start", "--set", app], Duration::from_secs(20)) {
        Ok(output) if output.status.success() => {
            log(&format!("fleet: {app} via tinshell-host ({mode})"));
            true
        }
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            log(&format!(
                "fleet: tinshell-host start failed for {app}: {}",
                stderr.trim()
            ));
            false
        }
        Err(error) => {
            log(&format!("fleet: {app} failed: {error}"));
            false
        }
    }
}

fn fleet_engage(paths: &Paths, mode: &str) {
    if !fleet_needed(paths) {
        log("all fleet apps already hosted - fleet NOT double-spawned");
        return;
    }
    let Some(host) = host_binary() else {
        log("fleet: tinshell-host binary missing");
        return;
    };
    log(&format!(
        "engaging fallback fleet (mode={mode}): {}",
        fleet_apps().join(",")
    ));
    for app in fleet_apps() {
        let _ = fleet_spawn_app(&host, app, mode);
    }
    std::thread::sleep(Duration::from_secs(fleet_probe_seconds()));
    for app in fleet_apps() {
        let live = live_instances(paths);
        let hosted = live
            .iter()
            .any(|instance| instance.namespaces.iter().any(|ns| ns == app));
        if !hosted {
            log(&format!("fleet: {app} NOT servable after engage"));
        }
    }
}

fn cmd_fleet() -> i32 {
    let paths = match Paths::from_env() {
        Ok(paths) => paths,
        Err(error) => {
            eprintln!("tinshell-boot: {error}");
            return 1;
        }
    };
    std::thread::sleep(Duration::from_secs(probe_window()));
    if shell_healthy(&paths) {
        log("shell instance serving again - fleet NOT engaged");
        return 0;
    }
    fleet_engage(&paths, "dispatch");
    0
}

fn spawn_shell_foreground(host: &std::path::Path) -> Result<Child, String> {
    let program = host.to_string_lossy().into_owned();
    let mut command = Command::new(program);
    command
        .arg("start")
        .arg("--set")
        .arg("shell")
        .arg("--foreground")
        .stdin(Stdio::null());
    apply_session_env(&mut command);
    command
        .spawn()
        .map_err(|error| format!("shell spawn failed: {error}"))
}

fn artifacts_current(root: &Path) -> bool {
    let script = root.join("scripts/check-builds.sh");
    if !script.is_file() {
        return false;
    }
    output_timeout(
        script.to_string_lossy().as_ref(),
        &["--quiet"],
        ARTIFACT_CHECK_TIMEOUT,
    )
    .is_ok_and(|output| output.status.success())
}

fn warm_artifacts(host_program: &str) -> bool {
    match output_timeout(host_program, &["warm", "--set", "shell"], WARM_TIMEOUT) {
        Ok(output) if output.status.success() => true,
        Ok(_) => {
            log("build warm FAILED - fallback fleet uses existing binaries");
            false
        }
        Err(error) => {
            log(&format!("build warm failed: {error}"));
            false
        }
    }
}

fn fallback_mode(build_ok: bool) -> &'static str {
    if build_ok { "dispatch" } else { "perapp" }
}

fn run_boot_prelude(
    current: bool,
    warm: impl FnOnce() -> bool,
    spawn: impl FnOnce() -> Result<Child, String>,
) -> (Result<Child, String>, bool) {
    let build_ok = if current {
        log("artifacts current - skipping warm");
        true
    } else {
        log("artifacts stale - warming");
        warm()
    };
    (spawn(), build_ok)
}

fn prepare_boot(
    root: &Path,
    host_program: &str,
    skip_warm: bool,
    spawn: impl FnOnce() -> Result<Child, String>,
) -> (Result<Child, String>, bool) {
    if skip_warm {
        log("explicit restart - skipping artifact check and warm");
        return (spawn(), true);
    }
    let current = artifacts_current(root);
    run_boot_prelude(current, || warm_artifacts(host_program), spawn)
}

fn cmd_boot() -> i32 {
    let paths = match Paths::from_env() {
        Ok(paths) => paths,
        Err(error) => {
            eprintln!("tinshell-boot: {error}");
            return 1;
        }
    };
    let Some(host) = host_binary() else {
        eprintln!("tinshell-boot: tinshell-host binary missing");
        return 1;
    };
    let skip_warm = consume_restart_skip_warm(&restart_skip_warm_path(
        &paths.runtime_dir,
        paths.deployment,
    ));
    let tree = crate::common::tree_root();
    let program = host.to_string_lossy().into_owned();
    let (spawned, build_ok) =
        prepare_boot(&tree, &program, skip_warm, || spawn_shell_foreground(&host));

    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => {
            eprintln!("tinshell-boot: {error}");
            fleet_engage(&paths, fallback_mode(build_ok));
            return 0;
        }
    };
    let deadline = Instant::now() + Duration::from_secs(probe_window());
    let mut healthy = false;
    while Instant::now() < deadline {
        if child.try_wait().ok().flatten().is_some() {
            break;
        }
        if shell_healthy(&paths) {
            healthy = true;
            break;
        }
        std::thread::sleep(HEALTH_POLL_INTERVAL);
    }
    if healthy {
        match child.wait() {
            Ok(status) => return status.code().unwrap_or(1),
            Err(error) => {
                eprintln!("tinshell-boot: shell wait failed: {error}");
                return 1;
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    let mode = fallback_mode(build_ok);
    log(&format!(
        "shell failed to answer within the probe window - fallback fleet ({mode})"
    ));
    fleet_engage(&paths, mode);
    log("boot exit 0 - unit inactive, fleet serving");
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::fs;
    use std::path::PathBuf;
    use std::rc::Rc;

    fn artifacts_fixture(name: &str, check_ok: bool) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("tinshell-boot-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let scripts = root.join("scripts");
        fs::create_dir_all(&scripts).unwrap();
        let checker = if check_ok { "/bin/true" } else { "/bin/false" };
        std::os::unix::fs::symlink(checker, scripts.join("check-builds.sh")).unwrap();
        root
    }

    #[test]
    fn artifacts_current_follows_check_builds_exit_status() {
        let current = artifacts_fixture("current", true);
        assert!(artifacts_current(&current));
        let _ = fs::remove_dir_all(&current);
        let stale = artifacts_fixture("stale", false);
        assert!(!artifacts_current(&stale));
        let _ = fs::remove_dir_all(&stale);
        let missing = artifacts_fixture("missing-check", true);
        fs::remove_file(missing.join("scripts/check-builds.sh")).unwrap();
        assert!(!artifacts_current(&missing));
        let _ = fs::remove_dir_all(&missing);
    }

    #[test]
    fn current_artifacts_skip_warm_and_spawn() {
        let events = Rc::new(RefCell::new(Vec::new()));
        let (spawned, build_ok) = run_boot_prelude(
            true,
            || {
                events.borrow_mut().push("warm");
                true
            },
            || {
                events.borrow_mut().push("spawn");
                Err("spawn stopped by test".to_string())
            },
        );
        assert!(spawned.is_err());
        assert!(build_ok);
        assert_eq!(*events.borrow(), vec!["spawn"]);
    }

    #[test]
    fn stale_artifacts_warm_once_before_spawn() {
        let events = Rc::new(RefCell::new(Vec::new()));
        let (spawned, build_ok) = run_boot_prelude(
            false,
            || {
                events.borrow_mut().push("warm");
                true
            },
            || {
                events.borrow_mut().push("spawn");
                Err("spawn stopped by test".to_string())
            },
        );
        assert!(spawned.is_err());
        assert!(build_ok);
        assert_eq!(*events.borrow(), vec!["warm", "spawn"]);
    }

    #[test]
    fn warm_failure_keeps_existing_fallback_mode() {
        let events = Rc::new(RefCell::new(Vec::new()));
        let (spawned, build_ok) = run_boot_prelude(
            false,
            || {
                events.borrow_mut().push("warm");
                false
            },
            || {
                events.borrow_mut().push("spawn");
                Err("spawn stopped by test".to_string())
            },
        );
        assert!(spawned.is_err());
        assert!(!build_ok);
        assert_eq!(*events.borrow(), vec!["warm", "spawn"]);
        assert_eq!(fallback_mode(build_ok), "perapp");
        assert_eq!(fallback_mode(true), "dispatch");
    }

    #[test]
    fn explicit_restart_skips_artifact_check_and_warm() {
        let stale = artifacts_fixture("explicit-skip", false);
        let events = Rc::new(RefCell::new(Vec::new()));
        let (spawned, build_ok) = prepare_boot(&stale, "/no/warm-command", true, || {
            events.borrow_mut().push("spawn");
            Err("spawn stopped by test".to_string())
        });
        assert!(spawned.is_err());
        assert!(build_ok);
        assert_eq!(*events.borrow(), vec!["spawn"]);
        let _ = fs::remove_dir_all(&stale);
    }

    #[test]
    fn normal_boot_still_checks_stale_artifacts() {
        let stale = artifacts_fixture("normal-stale", false);
        let events = Rc::new(RefCell::new(Vec::new()));
        let (spawned, build_ok) = prepare_boot(&stale, "/bin/false", false, || {
            events.borrow_mut().push("spawn");
            Err("spawn stopped by test".to_string())
        });
        assert!(spawned.is_err());
        assert!(!build_ok);
        assert_eq!(*events.borrow(), vec!["spawn"]);
        let _ = fs::remove_dir_all(&stale);
    }

    #[test]
    fn probe_window_honours_positive_override_and_defaults_to_45() {
        assert_eq!(probe_window_seconds(None), PROBE_WINDOW_S);
        assert_eq!(probe_window_seconds(Some("0")), PROBE_WINDOW_S);
        assert_eq!(probe_window_seconds(Some("bad")), PROBE_WINDOW_S);
        assert_eq!(probe_window_seconds(Some("5")), 5);
        assert_eq!(PROBE_WINDOW_S, 45);
    }

    #[test]
    fn fleet_apps_are_the_long_running_set() {
        let apps = fleet_apps();
        assert_eq!(apps.len(), 8);
        assert!(apps.contains(&"dock"));
        assert!(apps.contains(&"polkit"));
        assert!(!apps.contains(&"notes"));
    }

    #[test]
    fn usage_names_both_subcommands() {
        assert!(usage().contains("boot"));
        assert!(usage().contains("fleet"));
    }
}
