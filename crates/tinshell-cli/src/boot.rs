//! Boot orchestrator and fallback fleet.

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use tinshell_paths::Paths;

use crate::common::{
    LONG_RUNNING_APPS, apply_session_env, bin_path, live_instances, manifest_unit, output_timeout,
    probe_namespaces, status_timeout,
};

/// Default probe window in seconds for a booting shell.
pub const PROBE_WINDOW_S: u64 = 45;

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
    let program = host.to_string_lossy().into_owned();
    let build_ok = match output_timeout(
        &program,
        &["warm", "--set", "shell"],
        Duration::from_secs(300),
    ) {
        Ok(output) if output.status.success() => true,
        Ok(_) => {
            log("build warm FAILED - fallback fleet uses existing binaries");
            false
        }
        Err(error) => {
            log(&format!("build warm failed: {error}"));
            false
        }
    };

    let mut child = match spawn_shell_foreground(&host) {
        Ok(child) => child,
        Err(error) => {
            eprintln!("tinshell-boot: {error}");
            let mode = if build_ok { "dispatch" } else { "perapp" };
            fleet_engage(&paths, mode);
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
        std::thread::sleep(Duration::from_millis(250));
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
    let mode = if build_ok { "dispatch" } else { "perapp" };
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
