//! Bounded `gsettings` command helper for persisted settings records.

use std::ffi::OsString;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Result of one bounded subprocess run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsOutput {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// `gsettings` invocation settings with a hard timeout.
#[derive(Debug, Clone)]
pub struct GSettingsClient {
    pub program: OsString,
    pub env: Vec<(String, String)>,
    pub timeout: Duration,
}

impl Default for GSettingsClient {
    fn default() -> Self {
        Self {
            program: OsString::from("gsettings"),
            env: Vec::new(),
            timeout: Duration::from_secs(3),
        }
    }
}

impl GSettingsClient {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_program(mut self, program: impl Into<OsString>) -> Self {
        self.program = program.into();
        self
    }

    pub fn with_env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }

    pub fn with_env_entries(mut self, entries: Vec<(String, String)>) -> Self {
        self.env.extend(entries);
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Run `gsettings` with arguments, killing it when `timeout` expires.
    pub fn run(&self, args: &[&str]) -> Option<SettingsOutput> {
        let mut command = Command::new(&self.program);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (key, value) in &self.env {
            command.env(key, value);
        }
        let mut child = command.spawn().ok()?;
        let stdout = child.stdout.take()?;
        let stderr = child.stderr.take()?;
        let (stdout_tx, stdout_rx) = mpsc::channel();
        let (stderr_tx, stderr_rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = stdout;
            let mut buffer = Vec::new();
            let _ = reader.read_to_end(&mut buffer);
            let _ = stdout_tx.send(buffer);
        });
        std::thread::spawn(move || {
            let mut reader = stderr;
            let mut buffer = Vec::new();
            let _ = reader.read_to_end(&mut buffer);
            let _ = stderr_tx.send(buffer);
        });
        let deadline = Instant::now() + self.timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() >= deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(5)),
                Err(_) => return None,
            }
        };
        let stdout = stdout_rx
            .recv_timeout(Duration::from_millis(200))
            .unwrap_or_default();
        let stderr = stderr_rx
            .recv_timeout(Duration::from_millis(200))
            .unwrap_or_default();
        Some(SettingsOutput {
            success: status.success(),
            stdout: String::from_utf8_lossy(&stdout).to_string(),
            stderr: String::from_utf8_lossy(&stderr).to_string(),
        })
    }

    /// Read one schema key; returns `None` when the command fails or the value
    /// cannot be decoded.
    pub fn get(&self, schema: &str, key: &str) -> Option<String> {
        let output = self.run(&["get", schema, key])?;
        if !output.success {
            return None;
        }
        let text = output.stdout.trim();
        if text.is_empty() {
            return None;
        }
        Some(text.to_string())
    }

    /// Write one schema key and report whether `gsettings` accepted it.
    pub fn set(&self, schema: &str, key: &str, value: &str) -> bool {
        self.run(&["set", schema, key, value])
            .is_some_and(|output| output.success)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    fn script(dir: &std::path::Path, body: &str) -> std::path::PathBuf {
        let path = dir.join("gsettings");
        fs::write(&path, body).unwrap();
        let mut perms = fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&path, perms).unwrap();
        path
    }

    #[test]
    fn get_and_set_use_the_configured_program_and_environment() {
        let dir = std::env::temp_dir().join(format!("tinshell-settings-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let script_path = script(
            &dir,
            "#!/bin/sh\nif [ \"$1\" = get ]; then printf \"'hello'\\n\"; else printf \"%s\" \"$4\" > \"$SETTINGS_FILE\"; fi\n",
        );
        let store = dir.join("store");
        let client = GSettingsClient::new()
            .with_program(&script_path)
            .with_env("SETTINGS_FILE", store.to_string_lossy())
            .with_timeout(Duration::from_secs(2));
        assert_eq!(client.get("org.example", "key").as_deref(), Some("'hello'"));
        assert!(client.set("org.example", "key", "42"));
        assert_eq!(fs::read_to_string(&store).unwrap(), "42");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn hung_command_is_killed_at_timeout() {
        let dir =
            std::env::temp_dir().join(format!("tinshell-settings-hang-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let script_path = script(&dir, "#!/bin/sh\nsleep 5\n");
        let client = GSettingsClient::new()
            .with_program(&script_path)
            .with_timeout(Duration::from_millis(50));
        assert!(client.get("org.example", "key").is_none());
        let _ = fs::remove_dir_all(&dir);
    }
}
