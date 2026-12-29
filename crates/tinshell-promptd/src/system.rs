//! Sudo cache probes, PAM validation and the temporary password file.

use std::fs::OpenOptions;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tinshell_services::pam::{self, PamCredentials, PamReport};

/// Prefix shared by every approved password file name.
pub const PASSWORD_FILE_PREFIX: &str = "sudo-approve-pw-";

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
/// The service defines no account stack, so validation stops at `pam_authenticate`.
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
                let report = pam::authenticate_only_detailed(&service, &credentials);
                let _ = sender.send(report);
            });
        if spawned.is_err() {
            return ValidationResult::failure("PAM backend unavailable: worker spawn failed");
        }
        match receiver.recv_timeout(Duration::from_millis(VALIDATION_TIMEOUT_MS)) {
            Ok(report) => report_to_result(report),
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
    tinshell_services::auth::current_user_name()
}

pub(crate) fn report_to_result(report: PamReport) -> ValidationResult {
    if report.outcome.is_success() {
        return ValidationResult::success();
    }
    ValidationResult::failure(report.message)
}

/// Create the password directory and restrict it to the process owner.
pub fn prepare_password_dir(dir: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(dir) {
        Ok(metadata) => {
            if !metadata.file_type().is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "password directory is not a directory",
                ));
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)?;
        }
        Err(error) => return Err(error),
    }
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

/// Remove stale approved password files owned by this process owner.
pub fn cleanup_stale_password_files(dir: &Path) -> io::Result<usize> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),
    };
    let owner = tinshell_services::auth::current_uid();
    let mut removed = 0;
    for entry in entries {
        let Ok(entry) = entry else {
            continue;
        };
        if !entry
            .file_name()
            .to_string_lossy()
            .starts_with(PASSWORD_FILE_PREFIX)
        {
            continue;
        }
        let path = entry.path();
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.uid() != owner {
            continue;
        }
        let file_type = metadata.file_type();
        if !(file_type.is_file() || file_type.is_symlink()) {
            continue;
        }
        if remove_password_file(&path).is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

/// Remove one approved password file; a missing file is already clean.
pub fn remove_password_file(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

static PASSWORD_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Write a password to a mode 0600 temporary file with a trailing newline.
pub fn write_password_file(dir: &Path, password: &str) -> io::Result<PathBuf> {
    let metadata = std::fs::symlink_metadata(dir)?;
    if !metadata.file_type().is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "password directory is not a directory",
        ));
    }
    if metadata.permissions().mode() & 0o777 != 0o700 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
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
        let path = dir.join(format!("{PASSWORD_FILE_PREFIX}{suffix}"));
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
    use tinshell_services::pam::PamOutcome;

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
        prepare_password_dir(&dir).unwrap();
        let first = write_password_file(&dir, "fixture-pass").unwrap();
        let second = write_password_file(&dir, "fixture-pass").unwrap();
        assert_ne!(first, second);
        assert!(
            first
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(PASSWORD_FILE_PREFIX)
        );
        let dir_mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700);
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
    fn password_directory_is_owner_only_and_not_a_symlink() {
        let dir = scratch();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        prepare_password_dir(&dir).unwrap();
        assert_eq!(
            std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let link = dir.join("link");
        let target = dir.join("target");
        std::fs::create_dir_all(&target).unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(prepare_password_dir(&link).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stale_password_files_are_removed_without_touching_other_files() {
        let dir = scratch();
        prepare_password_dir(&dir).unwrap();
        let stale = write_password_file(&dir, "fixture-pass").unwrap();
        let unrelated = dir.join("keep.txt");
        std::fs::write(&unrelated, b"keep").unwrap();
        let nested = dir.join(format!("{PASSWORD_FILE_PREFIX}dir"));
        std::fs::create_dir_all(&nested).unwrap();
        assert_eq!(cleanup_stale_password_files(&dir).unwrap(), 1);
        assert!(!stale.exists());
        assert!(unrelated.exists());
        assert!(nested.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn wrapper_unlinks_password_file_after_reading_it() {
        let dir = scratch();
        prepare_password_dir(&dir).unwrap();
        let path = write_password_file(&dir, "fixture-pass").unwrap();
        let script = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../scripts/clients/sudo-approve-password-cat.sh");
        let output = Command::new("bash")
            .arg(&script)
            .env("SUDO_APPROVE_PASSWORD_FILE", &path)
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"fixture-pass\n");
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pam_username_resolves_from_kernel_uid_lookup() {
        let username = current_username().expect("process owner resolves");
        assert!(!username.trim().is_empty());
        assert_eq!(Some(username), tinshell_services::auth::current_user_name());
    }

    #[test]
    fn pam_report_keeps_libpam_error_text() {
        assert!(
            report_to_result(PamReport {
                outcome: PamOutcome::Success,
                code: 0,
                message: "Success".into(),
            })
            .ok
        );
        let failed = report_to_result(PamReport {
            outcome: PamOutcome::AuthFailed,
            code: 7,
            message: "Authentication failure".into(),
        });
        assert!(!failed.ok);
        assert_eq!(failed.error, "Authentication failure");
        let unknown = report_to_result(PamReport {
            outcome: PamOutcome::Other(42),
            code: 42,
            message: "custom libpam text".into(),
        });
        assert_eq!(unknown.error, "custom libpam text");
    }
}
