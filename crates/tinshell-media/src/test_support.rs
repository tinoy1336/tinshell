use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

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

/// Silent compositor bridge for headless tests.
pub(crate) struct NoopHyprland;

impl tinshell_app::HyprlandBridge for NoopHyprland {
    fn eval(&mut self, _code: &str) -> Result<(), String> {
        Ok(())
    }

    fn clients(&mut self) -> Result<Vec<tinshell_app::HyprClient>, String> {
        Ok(Vec::new())
    }

    fn dispatch(&mut self, _lua: &str) -> Result<(), String> {
        Ok(())
    }
}

impl Drop for ShortTempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Fresh per-test scratch directory under the temporary directory.
pub(crate) fn scratch(namespace: &str, name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tinshell-media-{namespace}-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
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
