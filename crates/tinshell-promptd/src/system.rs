//! Sudo cache probes, PAM validation and the temporary password file.

use std::fs::OpenOptions;
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tinshell_services::pam::{self, PamCredentials, PamOutcome};

/// Validation lock timeout in milliseconds.
pub const VALIDATION_TIMEOUT_MS: u64 = 8000;

/// Local sudo cache probe timeout in milliseconds.
pub const CACHE_PROBE_TIMEOUT_MS: u64 = 8000;

/// Cache watch interval in milliseconds.
pub const CACHE_WATCH_INTERVAL_MS: u64 = 20000;

/// Error string reported when validation exceeds its bound.
pub const VALIDATION_TIMEOUT_ERROR: &str = "password validation timed out";

/// Cache hint note in cache-valid mode.
pub const CACHE_NOTE: &str = "Sudo credentials are cached — no password needed";

/// Note shown when a valid cache expires before approval.
pub const CACHE_EXPIRED_NOTE: &str = "Sudo credentials expired — enter your password";

/// Result of one password validation attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationResult {
    pub ok: bool,
    pub error: String,
}

impl ValidationResult {
    pub fn success() -> Self {
        Self {
            ok: true,
            error: String::new(),
        }
    }

    pub fn failure(error: impl Into<String>) -> Self {
        Self {
            ok: false,
            error: error.into(),
        }
    }
}

/// Caller-probed or locally probed sudo cache state.
pub trait SudoProbe {
    fn cache_valid(&mut self) -> bool;
}

/// Password validation inside the dialog process.
pub trait PasswordValidator {
    fn validate(&mut self, password: &str) -> ValidationResult;
}

/// Local `sudo -n -v` cache probe with an eight-second bound.
#[derive(Debug, Default)]
pub struct SudoCommandProbe;

impl SudoProbe for SudoCommandProbe {
    fn cache_valid(&mut self) -> bool {
        let started = Instant::now();
        let Ok(child) = Command::new("sudo")
            .args(["-n", "-v"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return false;
        };
        let ok = wait_child_status(child, Duration::from_millis(CACHE_PROBE_TIMEOUT_MS))
            .map(|code| code == 0)
            .unwrap_or(false);
        let elapsed = started.elapsed();
        if elapsed > Duration::from_secs(2) {
            eprintln!("sudoCacheValid: slow ({}ms)", elapsed.as_millis());
        }
        ok
    }
}

fn wait_child_status(mut child: Child, timeout: Duration) -> io::Result<i32> {
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status.code().unwrap_or(1));
        }
        if started.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(io::ErrorKind::TimedOut, "probe timed out"));
        }
        thread::sleep(Duration::from_millis(20));
    }
}

/// PAM validation against the `astal-auth` service for the current user.
#[derive(Debug, Clone, Default)]
pub struct PamPasswordValidator {
    pub service: String,
}

impl PamPasswordValidator {
    pub fn new() -> Self {
        Self {
            service: "astal-auth".to_string(),
        }
    }
}

impl PasswordValidator for PamPasswordValidator {
    fn validate(&mut self, password: &str) -> ValidationResult {
        let username = current_username();
        let Some(username) = username else {
            return ValidationResult::failure("PAM backend unavailable: current user unknown");
        };
        let service = self.service.clone();
        let password = password.to_string();
        let (sender, receiver) = mpsc::channel();
        let spawned = thread::Builder::new()
            .name("promptd-pam".to_string())
            .spawn(move || {
                let credentials = PamCredentials { username, password };
                let outcome = pam::authenticate(&service, &credentials);
                let _ = sender.send(outcome);
            });
        if spawned.is_err() {
            return ValidationResult::failure("PAM backend unavailable: worker spawn failed");
        }
        match receiver.recv_timeout(Duration::from_millis(VALIDATION_TIMEOUT_MS)) {
            Ok(outcome) => outcome_to_result(outcome),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                ValidationResult::failure(VALIDATION_TIMEOUT_ERROR)
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                ValidationResult::failure("PAM backend unavailable")
            }
        }
    }
}

fn current_username() -> Option<String> {
    std::env::var("USER")
        .ok()
        .filter(|name| !name.is_empty())
        .or_else(|| {
            std::env::var("LOGNAME")
                .ok()
                .filter(|name| !name.is_empty())
        })
}

fn outcome_to_result(outcome: PamOutcome) -> ValidationResult {
    if outcome.is_success() {
        return ValidationResult::success();
    }
    let message = match outcome {
        PamOutcome::AuthFailed => "Authentication failure",
        PamOutcome::CredInsufficient => "Authentication information insufficient",
        PamOutcome::AuthInfoUnavailable => {
            "Authentication service cannot retrieve authentication info"
        }
        PamOutcome::UserUnknown => "User not known to the underlying authentication module",
        PamOutcome::MaxTries => "Maximum tries exceeded",
        PamOutcome::NewAuthTokenRequired => "New authentication token required",
        PamOutcome::AccountExpired => "User account has expired",
        PamOutcome::CredentialsExpired => "User credentials have expired",
        PamOutcome::ConversationError => "Conversation error",
        PamOutcome::SystemError => "System error",
        PamOutcome::Other(code) => return ValidationResult::failure(format!("PAM error {code}")),
        PamOutcome::Success => "Authentication failure",
    };
    ValidationResult::failure(message)
}

static PASSWORD_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Write a password to a mode 0600 temporary file with a trailing newline.
pub fn write_password_file(dir: &Path, password: &str) -> io::Result<PathBuf> {
    let pid = std::process::id();
    for attempt in 0..64u64 {
        let counter = PASSWORD_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.subsec_nanos())
            .unwrap_or(0);
        let suffix = format!(
            "{:06x}",
            (u64::from(pid) ^ counter ^ u64::from(nanos) ^ attempt) & 0xff_ffff
        );
        let path = dir.join(format!("sudo-approve-pw-{suffix}"));
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path);
        let mut file = match file {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        let write_result = (|| -> io::Result<()> {
            file.write_all(password.as_bytes())?;
            file.write_all(b"\n")?;
            file.flush()?;
            let permissions = std::fs::Permissions::from_mode(0o600);
            std::fs::set_permissions(&path, permissions)?;
            Ok(())
        })();
        if let Err(error) = write_result {
            let _ = std::fs::remove_file(&path);
            return Err(error);
        }
        return Ok(path);
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not create a unique password file",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn scratch() -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "tinshell-promptd-password-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn password_file_is_private_newline_terminated_and_unique() {
        let dir = scratch();
        let first = write_password_file(&dir, "fixture-pass").unwrap();
        let second = write_password_file(&dir, "fixture-pass").unwrap();
        assert_ne!(first, second);
        assert!(
            first
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("sudo-approve-pw-")
        );
        let mode = std::fs::metadata(&first).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let content = std::fs::read(&first).unwrap();
        assert_eq!(content, b"fixture-pass\n");
        assert_eq!(
            std::fs::metadata(&second).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn missing_directory_fails_without_creating_a_file() {
        let dir = scratch().join("absent");
        assert!(write_password_file(&dir, "fixture-pass").is_err());
    }

    #[test]
    fn pam_outcomes_map_to_error_text() {
        assert!(outcome_to_result(PamOutcome::Success).ok);
        assert_eq!(
            outcome_to_result(PamOutcome::AuthFailed).error,
            "Authentication failure"
        );
        assert!(!outcome_to_result(PamOutcome::SystemError).ok);
        assert_eq!(
            outcome_to_result(PamOutcome::Other(42)).error,
            "PAM error 42"
        );
    }
}
