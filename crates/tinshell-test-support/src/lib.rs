//! Isolated temporary directories and environment helpers for tests.

use std::fs;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use tinshell_paths::{MapEnv, Paths};

static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

fn create_unique_dir(base: PathBuf, prefix: &str, label: &str) -> PathBuf {
    loop {
        let id = NEXT_DIR.fetch_add(1, Ordering::SeqCst);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let path = base.join(format!(
            "{prefix}-{}-{id}-{label}-{nanos:x}",
            std::process::id()
        ));
        match fs::create_dir(&path) {
            Ok(()) => return path,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => panic!(
                "failed to create test directory {}: {error}",
                path.display()
            ),
        }
    }
}

/// Per-test temporary directory under the process temporary root.
pub struct TempDir {
    path: PathBuf,
}

impl TempDir {
    pub fn new(label: &str) -> Self {
        let path = create_unique_dir(std::env::temp_dir(), "tinshell-test", label);
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn join(&self, name: impl AsRef<Path>) -> PathBuf {
        self.path.join(name)
    }

    pub fn isolated_env(&self) -> MapEnv {
        isolated_env(&self.path)
    }

    pub fn paths(&self) -> Paths {
        paths_at(&self.path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

impl AsRef<Path> for TempDir {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

impl Deref for TempDir {
    type Target = Path;

    fn deref(&self) -> &Self::Target {
        &self.path
    }
}

/// Short temporary directory for tests that bind Unix sockets.
pub struct ShortTempDir {
    pub path: PathBuf,
}

impl ShortTempDir {
    pub fn new(label: &str) -> Self {
        // Unix socket paths must fit in SUN_LEN, so tests bind sockets in a
        // short /tmp directory instead of TMPDIR.
        let path = create_unique_dir(PathBuf::from("/tmp"), "ts", label);
        Self { path }
    }

    pub fn join(&self, name: impl AsRef<Path>) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for ShortTempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Map-backed development environment rooted at one test directory.
pub fn isolated_env(dir: &Path) -> MapEnv {
    MapEnv::new()
        .with("HOME", dir.join("home").to_string_lossy())
        .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
        .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
        .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
        .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
        .with("XDG_RUNTIME_DIR", dir.join("runtime").to_string_lossy())
        .with("TMPDIR", dir.join("tmp").to_string_lossy())
        .with("TINSHELL_DEV", "1")
        .with("TINSHELL_VAR_DIR", dir.join("var").to_string_lossy())
        .with("TINSHELL_RUN_DIR", dir.join("run").to_string_lossy())
        .with(
            "TINSHELL_GREETER_DIR",
            dir.join("greeter").to_string_lossy(),
        )
        .with("TINSHELL_SPLASH_DIR", dir.join("splash").to_string_lossy())
        .with(
            "TINSHELL_CRASH_LOG",
            dir.join("crash.log").to_string_lossy(),
        )
}

/// Resolve isolated development paths rooted at one test directory.
pub fn paths_at(dir: &Path) -> Paths {
    Paths::resolve(&isolated_env(dir)).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_temp_dir_fits_unix_socket_limit_and_removes_on_drop() {
        let dir = ShortTempDir::new("limit");
        let socket = dir.join("ipc.sock");
        assert!(socket.as_os_str().len() < 108);
        let path = dir.path.clone();
        drop(dir);
        assert!(!path.exists());
    }

    #[test]
    fn temp_dir_is_unique_and_removed_on_drop() {
        let first = TempDir::new("unique");
        let second = TempDir::new("unique");
        assert_ne!(first.path(), second.path());
        assert!(first.path().is_dir());
        let path = first.path().to_path_buf();
        drop(first);
        assert!(!path.exists());
        assert!(second.path().is_dir());
    }

    #[test]
    fn isolated_env_keeps_paths_under_the_test_root() {
        let dir = TempDir::new("env");
        let paths = dir.paths();
        assert_eq!(
            paths.config_file("dock"),
            dir.join("config/tinshell/dock.json")
        );
        assert_eq!(
            paths.state_file("files", "state.json"),
            dir.join("state/tinshell/apps/files/state.json")
        );
        assert_eq!(paths.runtime_home, dir.join("runtime"));
        assert_eq!(paths.run_dir, dir.join("run"));
        assert_eq!(paths.var_dir, dir.join("var"));
    }
}
