//! systemd user unit command builders.
//!
//! The host launcher spawns each instance as a transient user unit named
//! `tinshell-<instance>` with `Restart=on-failure`. Stop sends the instance
//! quit request before the unit is stopped and reset-failed.

/// Systemd service unit name for an instance.
pub fn unit_name(instance: &str) -> String {
    format!("tinshell-{instance}.service")
}

/// Transient unit name passed to `systemd-run --unit`.
pub fn transient_unit_name(instance: &str) -> String {
    format!("tinshell-{instance}")
}

/// Arguments for `systemd-run` that start a transient user unit.
pub fn start_transient_args(
    instance: &str,
    env: &[(String, String)],
    argv: &[String],
) -> Vec<String> {
    let mut args = vec![
        "--user".to_string(),
        "--quiet".to_string(),
        "--unit".to_string(),
        transient_unit_name(instance),
        "--property".to_string(),
        "Restart=on-failure".to_string(),
    ];
    for (key, value) in env {
        args.push("--setenv".to_string());
        args.push(format!("{key}={value}"));
    }
    args.push("--".to_string());
    args.extend(argv.iter().cloned());
    args
}

/// Arguments for `systemctl --user stop`.
pub fn stop_unit_args(instance: &str) -> Vec<String> {
    vec![
        "--user".to_string(),
        "stop".to_string(),
        unit_name(instance),
    ]
}

/// Arguments for `systemctl --user reset-failed`.
pub fn reset_failed_args(instance: &str) -> Vec<String> {
    vec![
        "--user".to_string(),
        "reset-failed".to_string(),
        unit_name(instance),
    ]
}

/// Arguments for `systemctl --user show` returning the active state.
pub fn active_state_args(instance: &str) -> Vec<String> {
    vec![
        "--user".to_string(),
        "show".to_string(),
        "--property=ActiveState".to_string(),
        "--value".to_string(),
        unit_name(instance),
    ]
}

/// Arguments for listing tinshell user units.
pub fn list_units_args() -> Vec<String> {
    vec![
        "--user".to_string(),
        "list-units".to_string(),
        "--type=service".to_string(),
        "--plain".to_string(),
        "--no-legend".to_string(),
        "tinshell-*".to_string(),
    ]
}

/// Parse an active-state query answer.
pub fn is_active_state(output: &str) -> bool {
    matches!(output.trim(), "active" | "activating" | "reloading")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_names_follow_instance_pattern() {
        assert_eq!(unit_name("shell"), "tinshell-shell.service");
        assert_eq!(unit_name("dock.notes"), "tinshell-dock.notes.service");
        assert_eq!(transient_unit_name("dock"), "tinshell-dock");
    }

    #[test]
    fn transient_args_set_restart_and_environment() {
        let args = start_transient_args(
            "dock",
            &[
                ("TINSHELL_HOST_SET".to_string(), "dock".to_string()),
                ("TINSHELL_SHELL".to_string(), "1".to_string()),
            ],
            &[
                "/usr/bin/tinshell-host".to_string(),
                "--foreground".to_string(),
            ],
        );
        assert_eq!(
            args,
            vec![
                "--user",
                "--quiet",
                "--unit",
                "tinshell-dock",
                "--property",
                "Restart=on-failure",
                "--setenv",
                "TINSHELL_HOST_SET=dock",
                "--setenv",
                "TINSHELL_SHELL=1",
                "--",
                "/usr/bin/tinshell-host",
                "--foreground",
            ]
        );
    }

    #[test]
    fn stop_and_reset_order_unit_name_last() {
        assert_eq!(
            stop_unit_args("notes"),
            vec!["--user", "stop", "tinshell-notes.service"]
        );
        assert_eq!(
            reset_failed_args("notes"),
            vec!["--user", "reset-failed", "tinshell-notes.service"]
        );
        assert_eq!(
            active_state_args("notes"),
            vec![
                "--user",
                "show",
                "--property=ActiveState",
                "--value",
                "tinshell-notes.service",
            ]
        );
        assert_eq!(list_units_args()[0], "--user");
    }

    #[test]
    fn active_state_parses_standard_states() {
        assert!(is_active_state("active\n"));
        assert!(is_active_state("activating"));
        assert!(!is_active_state("inactive"));
        assert!(!is_active_state("failed"));
    }
}
