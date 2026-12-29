use std::path::PathBuf;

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
