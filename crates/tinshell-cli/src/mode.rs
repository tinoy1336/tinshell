//! Mode switch CLI: status, shell, island and toggle operations.

use std::time::{Duration, Instant};

use tinshell_paths::Paths;

use crate::common::{
    ALL_APPS, LAZY_APPS, LONG_RUNNING_APPS, bin_path, live_instances, manifest_unit,
    output_timeout, probe_lazy_loaded, probe_namespaces, status_timeout, unit_active_state,
};
use crate::host::stop_instance;

fn usage() -> &'static str {
    "usage: tinshell-mode [status|shell|island [app...]|toggle]"
}

/// Run the mode CLI.
pub fn run(args: &[String]) -> i32 {
    let paths = match Paths::from_env() {
        Ok(paths) => paths,
        Err(error) => {
            eprintln!("tinshell-mode: {error}");
            return 1;
        }
    };
    match args.first().map(String::as_str) {
        None | Some("status") => status(&paths),
        Some("shell") => shell_mode(&paths),
        Some("island") => {
            let apps: Vec<String> = args[1..].to_vec();
            if apps.is_empty() {
                island_mode(&paths)
            } else {
                for app in &apps {
                    if !ALL_APPS.contains(&app.as_str()) {
                        eprintln!("tinshell-mode: unknown app '{app}'");
                        return 1;
                    }
                }
                stop_shell();
                let mut rc = 0;
                for app in &apps {
                    if start_island(&paths, app) {
                        println!("tinshell-mode: island {app} up");
                    } else {
                        rc = 1;
                    }
                }
                rc
            }
        }
        Some("toggle") => {
            if shell_live(&paths) {
                island_mode(&paths)
            } else {
                shell_mode(&paths)
            }
        }
        Some("-h" | "--help") => {
            println!("{}", usage());
            0
        }
        Some(other) => {
            eprintln!("tinshell-mode: unknown command '{other}'");
            eprintln!("{}", usage());
            1
        }
    }
}

fn shell_live(paths: &Paths) -> bool {
    probe_namespaces(paths, "shell").is_some()
}

fn island_live(paths: &Paths) -> bool {
    live_instances(paths)
        .iter()
        .any(|instance| instance.name != "shell")
}

fn hosting_instances(paths: &Paths, app: &str) -> Vec<String> {
    live_instances(paths)
        .into_iter()
        .filter(|instance| instance.namespaces.iter().any(|ns| ns == app))
        .map(|instance| instance.name)
        .collect()
}

fn hosting_loaded(paths: &Paths, app: &str) -> Vec<String> {
    let mut hosts = Vec::new();
    for instance in live_instances(paths) {
        if instance.name == app {
            hosts.push(instance.name);
            continue;
        }
        if let Some(loaded) = probe_lazy_loaded(paths, &instance.name)
            && loaded.iter().any(|name| name == app)
        {
            hosts.push(instance.name);
        }
    }
    hosts
}

fn unit_state_for(app: &str, instance: &str) -> String {
    if instance == "shell" {
        return unit_active_state("tinshell-shell.service")
            .unwrap_or_else(|| "unknown".to_string());
    }
    if let Some(unit) = manifest_unit(app) {
        return unit_active_state(unit).unwrap_or_else(|| "unknown".to_string());
    }
    match unit_active_state(&format!("tinshell-{instance}.service")) {
        Some(state) if state != "unknown" => "transient".to_string(),
        _ => "run.sh".to_string(),
    }
}

fn row_line(app: &str, hosts: &str, unit: &str, log: &str) -> String {
    format!("  {app:<13} {hosts:<24} {unit:<10} {log}")
}

fn status(paths: &Paths) -> i32 {
    let live = live_instances(paths);
    if shell_live(paths) {
        println!("mode: shell (production)");
    } else if island_live(paths) {
        println!("mode: island (dev)");
    } else {
        println!("mode: down (no live instances)");
    }
    if !live.is_empty() {
        let names: Vec<&str> = live.iter().map(|instance| instance.name.as_str()).collect();
        println!("live instances: {}", names.join(", "));
    }
    println!();
    println!(
        "  {:<13} {:<24} {:<10} LOG",
        "APP", "HOST-INSTANCE", "UNIT-STATE"
    );
    for app in LONG_RUNNING_APPS {
        let hosts = hosting_instances(paths, app);
        if let Some(first) = hosts.first() {
            let joined = hosts.join(",");
            println!(
                "{}",
                row_line(
                    app,
                    &joined,
                    &unit_state_for(app, first),
                    &format!("journalctl --user -u tinshell-{first}")
                )
            );
        } else {
            println!("{}", row_line(app, "(down)", "-", "-"));
        }
    }
    for app in LAZY_APPS {
        let hosts = hosting_loaded(paths, app);
        let Some(first) = hosts.first() else {
            continue;
        };
        let joined = hosts.join(",");
        println!(
            "{}",
            row_line(
                app,
                &joined,
                "lazy",
                &format!("journalctl --user -u tinshell-{first}")
            )
        );
    }
    0
}

fn stop_shell() {
    let _ = status_timeout(
        "systemctl",
        &["--user", "stop", "tinshell-shell.service"],
        Duration::from_secs(10),
    );
}

fn stop_islands(paths: &Paths) {
    for instance in live_instances(paths) {
        if instance.name == "shell" {
            continue;
        }
        stop_instance(paths, &instance.name);
    }
    for app in LONG_RUNNING_APPS {
        if let Some(unit) = manifest_unit(app) {
            let _ = status_timeout(
                "systemctl",
                &["--user", "stop", unit],
                Duration::from_secs(5),
            );
        }
    }
}

fn start_island(_paths: &Paths, app: &str) -> bool {
    if let Some(unit) = manifest_unit(app) {
        return match status_timeout(
            "systemctl",
            &["--user", "start", unit],
            Duration::from_secs(15),
        ) {
            Ok(status) if status.success() => true,
            Ok(_) => {
                eprintln!("tinshell-mode: failed to start island '{app}' ({unit})");
                false
            }
            Err(error) => {
                eprintln!("tinshell-mode: failed to start island '{app}': {error}");
                false
            }
        };
    }
    let Some(host) = bin_path("tinshell-host") else {
        eprintln!("tinshell-mode: failed to start island '{app}' (tinshell-host binary missing)");
        return false;
    };
    let program = host.to_string_lossy().into_owned();
    match output_timeout(&program, &["start", "--set", app], Duration::from_secs(20)) {
        Ok(output) if output.status.success() => true,
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            eprintln!(
                "tinshell-mode: failed to start island '{app}' (tinshell-host): {}",
                stderr.trim()
            );
            false
        }
        Err(error) => {
            eprintln!("tinshell-mode: failed to start island '{app}': {error}");
            false
        }
    }
}

fn shell_mode(paths: &Paths) -> i32 {
    stop_islands(paths);
    std::thread::sleep(Duration::from_millis(300));
    match status_timeout(
        "systemctl",
        &["--user", "start", "tinshell-shell.service"],
        Duration::from_secs(15),
    ) {
        Ok(status) if status.success() => {}
        Ok(_) => {
            eprintln!(
                "tinshell-mode: shell did NOT come up - still island mode (journalctl --user -u tinshell-shell)"
            );
            return 1;
        }
        Err(error) => {
            eprintln!("tinshell-mode: failed to start shell: {error}");
            return 1;
        }
    }
    let deadline = Instant::now() + Duration::from_secs(45);
    while Instant::now() < deadline {
        if shell_live(paths) {
            println!("tinshell-mode: shell up");
            return 0;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    eprintln!(
        "tinshell-mode: shell did NOT come up - still island mode (journalctl --user -u tinshell-shell)"
    );
    1
}

fn island_mode(paths: &Paths) -> i32 {
    stop_shell();
    std::thread::sleep(Duration::from_millis(300));
    let mut rc = 0;
    for app in LONG_RUNNING_APPS {
        if start_island(paths, app) {
            println!("tinshell-mode: island {app} up");
        } else {
            rc = 1;
        }
    }
    rc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_row_pads_columns_like_the_reference_table() {
        let line = row_line(
            "dock",
            "shell",
            "active",
            "journalctl --user -u tinshell-shell",
        );
        assert!(line.starts_with("  dock          shell                    active     "));
    }

    #[test]
    fn mode_usage_names_all_subcommands() {
        for word in ["status", "shell", "island", "toggle"] {
            assert!(usage().contains(word));
        }
    }

    #[test]
    fn launcher_binary_is_not_a_manifest_unit() {
        assert_eq!(manifest_unit("dock"), None);
        assert_eq!(manifest_unit("promptd"), Some("tinshell-promptd.service"));
    }
}
