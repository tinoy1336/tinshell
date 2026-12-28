//! File and command helpers shared by the applet domains.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tinshell_ipc::applets::AppletError;

use super::{Domain, bad_arg, unknown};

/// Captured result of one bounded command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub success: bool,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
}

/// Run one command and stop it after `timeout_ms`.
pub fn run_bounded(
    program: &str,
    args: &[&str],
    timeout_ms: u64,
) -> std::io::Result<CommandOutput> {
    let child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    collect_output(child, timeout_ms)
}

/// Run one command with stdin payload and stop it after `timeout_ms`.
pub fn run_with_stdin_bounded(
    program: &str,
    args: &[&str],
    input: &[u8],
    timeout_ms: u64,
) -> std::io::Result<CommandOutput> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input);
    }
    collect_output(child, timeout_ms)
}

fn collect_output(
    mut child: std::process::Child,
    timeout_ms: u64,
) -> std::io::Result<CommandOutput> {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut timed_out = false;
    loop {
        if child.try_wait()?.is_some() {
            break;
        }
        if Instant::now() >= deadline {
            timed_out = true;
            let _ = child.kill();
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    let output = child.wait_with_output()?;
    Ok(CommandOutput {
        success: output.status.success() && !timed_out,
        exit_code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).trim().to_string(),
        stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        timed_out,
    })
}

/// Read a sysfs or proc file, trimmed. Missing or unreadable files read as empty.
pub fn read_file_trimmed(path: impl AsRef<Path>) -> String {
    fs::read_to_string(path)
        .map(|text| text.trim().to_string())
        .unwrap_or_default()
}

/// Directory child names without `.` and `..`. Unreadable directories list empty.
pub fn list_dir_entries(path: impl AsRef<Path>) -> Vec<String> {
    let Ok(entries) = fs::read_dir(path) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name != "." && name != "..")
        .collect()
}

/// Write a sysfs control attribute directly, then through `sudo -n tee` on refusal.
pub fn write_file_with_fallback(path: &str, contents: &str) -> bool {
    if fs::write(path, contents).is_ok() {
        return true;
    }
    let args = ["-n", "tee", path];
    match run_with_stdin_bounded("sudo", &args, contents.as_bytes(), 2000) {
        Ok(output) => output.success,
        Err(_) => false,
    }
}

/// Write a user-owned file through a same-directory atomic replace.
pub fn write_user_file(path: impl AsRef<Path>, contents: &str) -> bool {
    tinshell_fs::write_atomic(path.as_ref(), contents.as_bytes()).is_ok()
}

/// Read a user-owned file without trimming.
pub fn read_user_file(path: impl AsRef<Path>) -> (bool, String) {
    match fs::read_to_string(path) {
        Ok(contents) => (true, contents),
        Err(_) => (false, String::new()),
    }
}

fn arg_str(args: &[Value], index: usize) -> Result<&str, AppletError> {
    args.get(index)
        .and_then(Value::as_str)
        .ok_or_else(|| bad_arg(&format!("argument {index} must be a string")))
}

pub struct FsDomain;

impl Domain for FsDomain {
    fn name(&self) -> &'static str {
        "fs"
    }

    fn members(&self) -> &'static [&'static str] {
        &[
            "readFile",
            "listDir",
            "readFileAsync",
            "writeFileAsync",
            "readUserFileAsync",
            "writeUserFileAsync",
        ]
    }

    fn needs_poll(&self) -> bool {
        false
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("fs", member);
        }
        match member {
            "readFile" | "readFileAsync" => Ok(json!(read_file_trimmed(arg_str(args, 0)?))),
            "listDir" => Ok(json!(list_dir_entries(arg_str(args, 0)?))),
            "writeFileAsync" => {
                let path = arg_str(args, 0)?;
                let contents = arg_str(args, 1)?;
                Ok(json!(write_file_with_fallback(path, contents)))
            }
            "readUserFileAsync" => {
                let (ok, contents) = read_user_file(arg_str(args, 0)?);
                Ok(json!({"ok": ok, "contents": contents}))
            }
            "writeUserFileAsync" => {
                let path = arg_str(args, 0)?;
                let contents = arg_str(args, 1)?;
                Ok(json!(write_user_file(path, contents)))
            }
            _ => unreachable!(),
        }
    }
}

/// Filesystem domain scoped for a host without user-file access, such as the
/// greeter login user. System reads and sysfs writes stay available; user-file
/// reads and writes answer as unavailable without touching the path.
pub struct ScopedFsDomain {
    inner: FsDomain,
    allow_user_files: bool,
}

impl ScopedFsDomain {
    pub fn new(allow_user_files: bool) -> Self {
        Self {
            inner: FsDomain,
            allow_user_files,
        }
    }
}

impl Domain for ScopedFsDomain {
    fn name(&self) -> &'static str {
        "fs"
    }

    fn members(&self) -> &'static [&'static str] {
        self.inner.members()
    }

    fn needs_poll(&self) -> bool {
        false
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        if !self.allow_user_files {
            match member {
                "readUserFileAsync" => return Ok(json!({"ok": false, "contents": ""})),
                "writeUserFileAsync" => return Ok(Value::Bool(false)),
                _ => {}
            }
        }
        self.inner.call(member, args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};
    use tinshell_ipc::applets::AppletErrorKind;

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn temp_dir() -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("tinshell-fs-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn domain_members_read_write_and_list_fixtures() {
        let dir = temp_dir();
        let file = dir.join("sample.txt");
        let mut domain = FsDomain;
        assert_eq!(
            domain
                .call("writeUserFileAsync", &[json!(file), json!("  hello\n")])
                .unwrap(),
            json!(true)
        );
        assert_eq!(
            domain.call("readFile", &[json!(file)]).unwrap(),
            json!("hello")
        );
        assert_eq!(
            domain.call("readFileAsync", &[json!(file)]).unwrap(),
            json!("hello")
        );
        assert_eq!(
            domain.call("readUserFileAsync", &[json!(file)]).unwrap(),
            json!({"ok": true, "contents": "  hello\n"})
        );
        assert_eq!(
            domain
                .call("readUserFileAsync", &[json!(dir.join("missing"))])
                .unwrap(),
            json!({"ok": false, "contents": ""})
        );
        let mut names = domain.call("listDir", &[json!(dir)]).unwrap();
        let names = names.as_array_mut().unwrap();
        names.sort_by_key(|value| value.as_str().unwrap().to_string());
        assert_eq!(names, &vec![json!("sample.txt")]);
        assert_eq!(
            domain
                .call("listDir", &[json!(dir.join("missing"))])
                .unwrap(),
            json!([])
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_or_wrong_arguments_answer_bad_arg() {
        let mut domain = FsDomain;
        for member in ["readFile", "writeFileAsync", "writeUserFileAsync"] {
            let error = domain.call(member, &[]).unwrap_err();
            assert_eq!(error.kind, AppletErrorKind::BadArg);
        }
        assert_eq!(
            domain
                .call("writeUserFileAsync", &[json!("x"), json!(1)])
                .unwrap_err()
                .kind,
            AppletErrorKind::BadArg
        );
        assert_eq!(
            domain.call("readFile", &[]).unwrap_err().kind,
            AppletErrorKind::BadArg
        );
    }

    #[test]
    fn bounded_command_reports_success_and_timeout() {
        let ok = run_bounded("sh", &["-c", "printf hi"], 1000).unwrap();
        assert!(ok.success);
        assert_eq!(ok.stdout, "hi");
        assert!(!ok.timed_out);
        let slow = run_bounded("sh", &["-c", "sleep 5"], 50).unwrap();
        assert!(slow.timed_out);
        assert!(!slow.success);
    }
}
