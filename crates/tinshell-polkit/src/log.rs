//! Append-only polkit debug log.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;

/// Debug log sink for polkit diagnostics.
#[derive(Debug, Clone, Default)]
pub struct AgentLog {
    path: Option<PathBuf>,
}

impl AgentLog {
    /// Log to a file path, creating parent directories on demand.
    pub fn file(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    /// Disable logging for tests that do not inspect it.
    pub fn disabled() -> Self {
        Self { path: None }
    }

    /// Append one tagged line. Logging never fails its caller.
    pub fn log(&self, message: &str) {
        let Some(path) = &self.path else {
            return;
        };
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(file, "[polkit] {message}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    #[test]
    fn file_sink_appends_tagged_lines() {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("tinshell-polkit-log-{}-{n}", std::process::id()));
        let path = dir.join("polkit.log");
        let log = AgentLog::file(path.clone());
        log.log("registered");
        log.log("helper conversation done (cookie c1, SUCCESS)");
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            text,
            "[polkit] registered\n[polkit] helper conversation done (cookie c1, SUCCESS)\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn disabled_log_writes_nothing() {
        AgentLog::disabled().log("ignored");
    }
}
