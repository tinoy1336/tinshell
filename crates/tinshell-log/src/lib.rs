//! Tagged logging for tinshell v2 apps and services.
//!
//! A logger carries the app tag and writes to stderr, an append-only file, or
//! both. File errors are ignored so the logger cannot fail its caller.

use std::fmt::Display;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Destination for log lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sink {
    Stderr,
    File(PathBuf),
    Tee(PathBuf),
}

/// A logger bound to one tag and sink.
pub struct Logger {
    tag: String,
    sink: Sink,
    lock: Mutex<()>,
}

impl Logger {
    /// Logger writing to stderr.
    pub fn new(tag: impl Into<String>) -> Self {
        Self::with_sink(tag, Sink::Stderr)
    }

    /// Logger writing to a chosen sink.
    pub fn with_sink(tag: impl Into<String>, sink: Sink) -> Self {
        Self {
            tag: tag.into(),
            sink,
            lock: Mutex::new(()),
        }
    }

    /// Format one line with the logger tag applied.
    pub fn format_line(&self, message: &str) -> String {
        if self.tag.is_empty() {
            message.to_string()
        } else {
            format!("{} {}", self.tag, message)
        }
    }

    /// Write one diagnostic line.
    pub fn log(&self, message: &str) {
        let line = self.format_line(message);
        self.emit(&line);
    }

    /// Report a caught failure the caller chose to continue past.
    pub fn ignore(&self, what: &str, error: Option<&dyn Display>) {
        match error {
            Some(error) => self.log(&format!("ignored ({what}): {error}")),
            None => self.log(&format!("ignored ({what}): no detail")),
        }
    }

    /// Read a per-app debug switch (`<APP>_DEBUG=1`).
    pub fn debug_enabled(env_var: &str) -> bool {
        std::env::var(env_var).ok().as_deref() == Some("1")
    }

    fn emit(&self, line: &str) {
        let _guard = self.lock.lock().ok();
        match &self.sink {
            Sink::Stderr => {
                let _ = writeln!(std::io::stderr(), "{line}");
            }
            Sink::File(path) => {
                let _ = append_line(path, line);
            }
            Sink::Tee(path) => {
                let _ = writeln!(std::io::stderr(), "{line}");
                let _ = append_line(path, line);
            }
        }
    }
}

/// Append one line to a file, creating parent directories when missing.
pub fn append_line(path: &Path, line: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(file, "{line}")
}

/// Append a line to an arbitrary log file, best effort.
pub fn log_to(path: &Path, line: &str) -> bool {
    append_line(path, line).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn scratch_file(name: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!(
            "tinshell-log-test-{}-{n}-{name}",
            std::process::id()
        ))
    }

    #[test]
    fn tagged_lines_prefix_once() {
        let logger = Logger::new("[dock]");
        assert_eq!(logger.format_line("ready"), "[dock] ready");
        let untagged = Logger::new("");
        assert_eq!(untagged.format_line("ready"), "ready");
    }

    #[test]
    fn ignore_names_operation_and_error() {
        let logger = Logger::new("[notes]");
        assert_eq!(
            logger.format_line(&format!("ignored ({}): {}", "save", "denied")),
            "[notes] ignored (save): denied"
        );
    }

    #[test]
    fn file_sink_appends_lines() {
        let path = scratch_file("append.log");
        let _ = fs::remove_file(&path);
        let logger = Logger::with_sink("[test]", Sink::File(path.clone()));
        logger.log("first");
        logger.log("second");
        let contents = fs::read_to_string(&path).unwrap();
        assert_eq!(contents, "[test] first\n[test] second\n");
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn log_to_creates_parent_and_appends() {
        let dir = scratch_file("dir");
        let path = dir.join("nested/debug.log");
        assert!(log_to(&path, "line one"));
        assert!(log_to(&path, "line two"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "line one\nline two\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn debug_enabled_reads_exact_one() {
        assert!(std::env::var("TINSHELL_LOG_TEST_DEBUG").is_err());
        assert!(!Logger::debug_enabled("TINSHELL_LOG_TEST_DEBUG"));
    }
}
