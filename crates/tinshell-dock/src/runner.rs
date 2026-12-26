//! External command and opener runner injected into the dock app.

use std::path::Path;
use std::process::{Command, Stdio};

/// Captured output of one external command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub success: bool,
    pub stdout: Vec<u8>,
}

/// Runs external helpers and file openers on behalf of the dock.
pub trait ExternalRunner: std::fmt::Debug + Send + Sync {
    /// Run one program with arguments, stdin closed, capturing stdout.
    fn run(&self, program: &Path, args: &[String]) -> Option<CommandOutput>;
    /// Copy an image file to the clipboard helper; true when it was spawned.
    fn copy_image(&self, program: &Path, file: &Path) -> bool;
}

/// Production runner spawning the real programs.
#[derive(Debug, Default)]
pub struct SystemRunner;

/// File openers launch applications and must leave the shell unit cgroup.
fn is_detached_opener(program: &Path) -> bool {
    program.file_name().and_then(|name| name.to_str()) == Some("xdg-open")
}

impl ExternalRunner for SystemRunner {
    fn run(&self, program: &Path, args: &[String]) -> Option<CommandOutput> {
        if is_detached_opener(program) {
            let mut argv = vec![program.to_string_lossy().into_owned()];
            argv.extend(args.iter().cloned());
            tinshell_app::spawn_detached(&argv).ok()?;
            return Some(CommandOutput {
                success: true,
                stdout: Vec::new(),
            });
        }
        let output = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        Some(CommandOutput {
            success: output.status.success(),
            stdout: output.stdout,
        })
    }

    fn copy_image(&self, program: &Path, file: &Path) -> bool {
        let Ok(mut child) = crate::app::spawn_image_copy(program, file) else {
            return false;
        };
        let _ = child.wait();
        true
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    /// One recorded runner call.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct RecordedCall {
        pub program: String,
        pub args: Vec<String>,
    }

    /// Test runner that records calls and spawns nothing.
    #[derive(Debug, Clone, Default)]
    #[allow(clippy::type_complexity)]
    pub struct FakeRunner {
        pub calls: Arc<Mutex<Vec<RecordedCall>>>,
        pub stdout: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
        pub copied: Arc<Mutex<Vec<(String, Vec<u8>)>>>,
    }

    impl FakeRunner {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn with_stdout(&self, program: &str, bytes: &[u8]) {
            self.stdout
                .lock()
                .unwrap()
                .insert(program.to_string(), bytes.to_vec());
        }

        pub fn calls(&self) -> Vec<RecordedCall> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl ExternalRunner for FakeRunner {
        fn run(&self, program: &Path, args: &[String]) -> Option<CommandOutput> {
            let key = program.to_string_lossy().to_string();
            self.calls.lock().unwrap().push(RecordedCall {
                program: key.clone(),
                args: args.to_vec(),
            });
            let stdout = {
                let map = self.stdout.lock().unwrap();
                map.get(&key).cloned().or_else(|| {
                    let name = program.file_name()?.to_string_lossy().to_string();
                    map.get(&name).cloned()
                })
            }
            .unwrap_or_default();
            Some(CommandOutput {
                success: true,
                stdout,
            })
        }

        fn copy_image(&self, program: &Path, file: &Path) -> bool {
            let bytes = std::fs::read(file).unwrap_or_default();
            self.calls.lock().unwrap().push(RecordedCall {
                program: program.to_string_lossy().to_string(),
                args: vec!["-t".to_string(), "image/png".to_string()],
            });
            self.copied
                .lock()
                .unwrap()
                .push((PathBuf::from(file).to_string_lossy().to_string(), bytes));
            true
        }
    }

    #[test]
    fn system_runner_runs_echo_and_reports_stdout() {
        let runner = SystemRunner;
        let output = runner
            .run(Path::new("/bin/echo"), &["hello".to_string()])
            .expect("echo runs");
        assert!(output.success);
        let mut text = String::from_utf8_lossy(&output.stdout).to_string();
        while text.ends_with('\n') {
            text.pop();
        }
        assert_eq!(text, "hello");
    }

    #[test]
    fn xdg_open_uses_detached_opener() {
        assert!(is_detached_opener(Path::new("xdg-open")));
        assert!(is_detached_opener(Path::new("/usr/bin/xdg-open")));
        assert!(!is_detached_opener(Path::new("notify-send")));
    }

    #[test]
    fn fake_runner_records_without_spawning() {
        let runner = FakeRunner::new();
        runner.with_stdout("/bin/notify", b"annotate\n");
        let out = runner
            .run(Path::new("/bin/notify"), &["arg".to_string()])
            .unwrap();
        assert_eq!(out.stdout, b"annotate\n");
        assert_eq!(runner.calls().len(), 1);
    }

    #[test]
    fn production_sources_spawn_only_through_the_runner() {
        for (name, source) in [
            ("app.rs", include_str!("app.rs")),
            ("applet_live.rs", include_str!("applet_live.rs")),
            ("commands.rs", include_str!("commands.rs")),
            ("host.rs", include_str!("host.rs")),
            ("live.rs", include_str!("live.rs")),
            ("live_draw.rs", include_str!("live_draw.rs")),
            ("menu.rs", include_str!("menu.rs")),
        ] {
            let production = source.split("#[cfg(test)]").next().unwrap_or(source);
            let command_hits = production.matches("Command::new").count();
            if name == "app.rs" {
                assert_eq!(command_hits, 1, "{name} spawns outside spawn_image_copy");
            } else {
                assert_eq!(command_hits, 0, "{name} spawns an external command");
            }
        }
        let runner_source = include_str!("runner.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap_or("");
        assert_eq!(runner_source.matches("Command::new").count(), 1);
    }
}
