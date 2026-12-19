//! Key injection backends. Production delivery uses ydotool through short
//! lived processes; tests supply a recording backend.

use std::process::{Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::evdev::{key_argv, keysym_to_evdev};

/// Delivery timeout for one awaited ydotool key.
pub const DELIVERY_TIMEOUT_MS: u64 = 3_000;

/// Delivery timeout for the ydotoold liveness probe.
pub const DAEMON_PROBE_TIMEOUT_MS: u64 = 3_000;

/// Backend that injects keys or text.
pub trait KeyBackend {
    /// Start the input daemon when it is not active.
    fn ensure_daemon(&mut self);

    /// Deliver one keysym without waiting for the process.
    fn send_key(&mut self, keysym: &str);

    /// Type raw UTF-8 text.
    fn send_text(&mut self, text: &str);

    /// Deliver one keysym and report whether ydotool accepted it.
    fn send_key_checked(&mut self, keysym: &str) -> bool;
}

/// ydotool backend using evdev keycodes.
#[derive(Debug, Default)]
pub struct YdotoolBackend;

impl YdotoolBackend {
    pub fn new() -> Self {
        Self
    }
}

impl KeyBackend for YdotoolBackend {
    fn ensure_daemon(&mut self) {
        let active = run_with_timeout(&daemon_probe_argv(), DAEMON_PROBE_TIMEOUT_MS)
            .is_some_and(|status| status.success());
        if !active {
            let _ = spawn_quiet(&daemon_start_argv());
        }
    }

    fn send_key(&mut self, keysym: &str) {
        let Some(spec) = keysym_to_evdev(keysym) else {
            return;
        };
        spawn_detached(&key_argv(&spec));
    }

    fn send_text(&mut self, text: &str) {
        spawn_detached(&text_argv(text));
    }

    fn send_key_checked(&mut self, keysym: &str) -> bool {
        let Some(spec) = keysym_to_evdev(keysym) else {
            return false;
        };
        run_with_timeout(&key_argv(&spec), DELIVERY_TIMEOUT_MS)
            .is_some_and(|status| status.success())
    }
}

/// Arguments for typing text with ydotool.
pub fn text_argv(text: &str) -> Vec<String> {
    vec!["ydotool".to_string(), "type".to_string(), text.to_string()]
}

/// Probe arguments for the ydotoold user unit.
pub fn daemon_probe_argv() -> Vec<String> {
    vec![
        "systemctl".to_string(),
        "--user".to_string(),
        "is-active".to_string(),
        "ydotoold".to_string(),
    ]
}

/// Start arguments for the ydotoold transient unit.
pub fn daemon_start_argv() -> Vec<String> {
    vec![
        "systemd-run".to_string(),
        "--user".to_string(),
        "--unit=ydotoold".to_string(),
        "--collect".to_string(),
        "ydotoold".to_string(),
    ]
}

/// Arguments that detach a child in its own transient scope.
pub fn scoped_spawn_argv(argv: &[String]) -> Vec<String> {
    let mut out = vec![
        "systemd-run".to_string(),
        "--user".to_string(),
        "--scope".to_string(),
        "--collect".to_string(),
    ];
    out.extend(argv.iter().cloned());
    out
}

fn spawn_detached(argv: &[String]) {
    let scoped = scoped_spawn_argv(argv);
    if spawn_quiet(&scoped) {
        return;
    }
    let _ = spawn_quiet(argv);
}

fn spawn_quiet(argv: &[String]) -> bool {
    let Some((program, args)) = argv.split_first() else {
        return false;
    };
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .is_ok()
}

fn run_with_timeout(argv: &[String], timeout_ms: u64) -> Option<ExitStatus> {
    let (program, args) = argv.split_first()?;
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                thread::sleep(Duration::from_millis(5));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_and_daemon_arguments_match_ydotool_contract() {
        assert_eq!(text_argv("hi"), vec!["ydotool", "type", "hi"]);
        assert_eq!(
            daemon_probe_argv(),
            vec!["systemctl", "--user", "is-active", "ydotoold"]
        );
        assert_eq!(
            daemon_start_argv(),
            vec![
                "systemd-run",
                "--user",
                "--unit=ydotoold",
                "--collect",
                "ydotoold"
            ]
        );
        assert_eq!(
            scoped_spawn_argv(&["ydotool".to_string(), "type".to_string()]),
            vec![
                "systemd-run",
                "--user",
                "--scope",
                "--collect",
                "ydotool",
                "type"
            ]
        );
    }
}
