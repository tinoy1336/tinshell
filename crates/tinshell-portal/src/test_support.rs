use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use tinshell_paths::{MapEnv, Paths};

pub(crate) fn isolated_env(dir: &Path) -> MapEnv {
    MapEnv::new()
        .with("HOME", dir.join("home").to_string_lossy())
        .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
        .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
        .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
        .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
        .with("XDG_RUNTIME_DIR", dir.join("runtime").to_string_lossy())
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

pub(crate) fn paths_at(dir: &Path) -> Paths {
    Paths::resolve(&isolated_env(dir)).unwrap()
}

pub(crate) fn dev_env(dir: &Path) -> tinshell_app::AppEnv {
    std::fs::create_dir_all(dir.join("home")).unwrap();
    tinshell_app::AppEnv {
        identity: tinshell_app::AppIdentity::development("portal", "portal"),
        paths: paths_at(dir),
    }
}

static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

pub(crate) struct ShortTempDir {
    pub(crate) path: PathBuf,
}

impl ShortTempDir {
    pub(crate) fn new(label: &str) -> Self {
        let id = NEXT_DIR.fetch_add(1, Ordering::SeqCst);
        // Unix socket paths must fit in SUN_LEN, so tests bind sockets in a
        // short /tmp directory instead of TMPDIR.
        let path = PathBuf::from("/tmp").join(format!("ts-{}-{id}-{label}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    pub(crate) fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for ShortTempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_temp_dir_fits_unix_socket_limit_and_removes_on_drop() {
        let dir = ShortTempDir::new("limit");
        let socket = dir.join("bus.sock");
        assert!(socket.as_os_str().len() < 108);
        let path = dir.path.clone();
        drop(dir);
        assert!(!path.exists());
    }
}
