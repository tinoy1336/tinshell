//! Logind session lookup and user-name lookup.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

/// Command timeout for logind and `id` queries.
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(5);

/// Captured command output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub status: i32,
    pub stdout: String,
}

/// Runner for external account queries.
pub trait CommandRunner: Send + Sync {
    fn run(&self, program: &str, args: &[&str], timeout: Duration)
    -> Result<CommandOutput, String>;
}

/// Command runner that spawns the process and kills it at the deadline.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemCommandRunner;

impl CommandRunner for SystemCommandRunner {
    fn run(
        &self,
        program: &str,
        args: &[&str],
        timeout: Duration,
    ) -> Result<CommandOutput, String> {
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("{program} failed to start: {error}"))?;
        let stdout = child.stdout.take();
        let reader = thread::spawn(move || {
            let mut text = String::new();
            if let Some(mut pipe) = stdout {
                let _ = pipe.read_to_string(&mut text);
            }
            text
        });
        let deadline = Instant::now() + timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        let _ = reader.join();
                        return Err(format!(
                            "{program} timed out after {} ms",
                            timeout.as_millis()
                        ));
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = reader.join();
                    return Err(format!("{program} wait failed: {error}"));
                }
            }
        };
        let output = reader.join().unwrap_or_default();
        Ok(CommandOutput {
            status: status.code().unwrap_or(-1),
            stdout: output,
        })
    }
}

/// Session queries used to mirror polkitd's session resolution.
pub trait SessionQuery: Send + Sync {
    /// Session of this process, if it runs inside a session scope.
    fn own_session(&self) -> Option<String>;
    /// Login name of the current user.
    fn current_user(&self) -> Option<String>;
    /// Active display session of a user.
    fn display_session(&self, user: &str) -> Option<String>;
}

/// User-name lookup for a numeric identity.
pub trait UserNameResolver: Send + Sync {
    fn username_for_uid(&self, uid: u32) -> Option<String>;
}

/// Resolve the polkit subject session id.
///
/// Ask logind for this process's own session first, then fall back to the
/// user's active display session. polkitd rejects a subject that names a
/// different session than the caller's own.
pub fn resolve_session(query: &dyn SessionQuery) -> Option<String> {
    if let Some(own) = query.own_session().filter(|id| valid_session_id(id)) {
        return Some(own);
    }
    let user = query.current_user()?;
    query
        .display_session(&user)
        .filter(|id| valid_session_id(id))
}

/// Session ids are single words of letters, digits, dots, underscores or
/// dashes; anything else is rejected as a malformed logind answer.
pub fn valid_session_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
}

/// Logind-backed session query using `loginctl`.
#[derive(Clone)]
pub struct LoginctlSessionQuery<R: CommandRunner + ?Sized> {
    runner: Arc<R>,
}

impl<R: CommandRunner + ?Sized> LoginctlSessionQuery<R> {
    pub fn new(runner: Arc<R>) -> Self {
        Self { runner }
    }
}

impl<R: CommandRunner + ?Sized> SessionQuery for LoginctlSessionQuery<R> {
    fn own_session(&self) -> Option<String> {
        loginctl(
            self.runner.as_ref(),
            &["show-session", "self", "-p", "Id", "--value"],
        )
    }

    fn current_user(&self) -> Option<String> {
        let output = self.runner.run("id", &["-un"], COMMAND_TIMEOUT).ok()?;
        if output.status != 0 {
            return None;
        }
        let user = output.stdout.trim();
        (!user.is_empty()).then(|| user.to_string())
    }

    fn display_session(&self, user: &str) -> Option<String> {
        loginctl(
            self.runner.as_ref(),
            &["show-user", user, "-p", "Display", "--value"],
        )
    }
}

fn loginctl<R: CommandRunner + ?Sized>(runner: &R, args: &[&str]) -> Option<String> {
    let output = runner.run("loginctl", args, COMMAND_TIMEOUT).ok()?;
    if output.status != 0 {
        return None;
    }
    let value = output.stdout.trim();
    valid_session_id(value).then(|| value.to_string())
}

/// Resolve a login name from a numeric uid using `id -un`.
#[derive(Clone)]
pub struct IdUserNameResolver<R: CommandRunner + ?Sized> {
    runner: Arc<R>,
}

impl<R: CommandRunner + ?Sized> IdUserNameResolver<R> {
    pub fn new(runner: Arc<R>) -> Self {
        Self { runner }
    }
}

impl<R: CommandRunner + ?Sized> UserNameResolver for IdUserNameResolver<R> {
    fn username_for_uid(&self, uid: u32) -> Option<String> {
        let uid_text = uid.to_string();
        let output = self
            .runner
            .run("id", &["-un", uid_text.as_str()], COMMAND_TIMEOUT)
            .ok()?;
        if output.status != 0 {
            return None;
        }
        let name = output.stdout.trim();
        (!name.is_empty()).then(|| name.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct FakeQuery {
        own: Option<String>,
        user: Option<String>,
        display: Option<String>,
        calls: Mutex<Vec<String>>,
    }

    impl SessionQuery for FakeQuery {
        fn own_session(&self) -> Option<String> {
            self.calls.lock().unwrap().push("own".to_string());
            self.own.clone()
        }

        fn current_user(&self) -> Option<String> {
            self.calls.lock().unwrap().push("user".to_string());
            self.user.clone()
        }

        fn display_session(&self, user: &str) -> Option<String> {
            self.calls.lock().unwrap().push(format!("display:{user}"));
            self.display.clone()
        }
    }

    fn query(own: Option<&str>, user: Option<&str>, display: Option<&str>) -> FakeQuery {
        FakeQuery {
            own: own.map(str::to_string),
            user: user.map(str::to_string),
            display: display.map(str::to_string),
            calls: Mutex::new(Vec::new()),
        }
    }

    #[test]
    fn own_session_wins_and_skips_user_lookup() {
        let fake = query(Some("4"), Some("alice"), Some("7"));
        assert_eq!(resolve_session(&fake).as_deref(), Some("4"));
        assert_eq!(*fake.calls.lock().unwrap(), vec!["own"]);
    }

    #[test]
    fn missing_or_malformed_own_session_falls_back_to_display() {
        let fake = query(None, Some("alice"), Some("7"));
        assert_eq!(resolve_session(&fake).as_deref(), Some("7"));
        assert_eq!(
            *fake.calls.lock().unwrap(),
            vec!["own", "user", "display:alice"]
        );

        let fake = query(Some("bad id"), Some("alice"), Some("7"));
        assert_eq!(resolve_session(&fake).as_deref(), Some("7"));
        assert_eq!(
            *fake.calls.lock().unwrap(),
            vec!["own", "user", "display:alice"]
        );
    }

    #[test]
    fn invalid_display_session_and_missing_user_return_none() {
        let fake = query(None, Some("alice"), Some("bad/session"));
        assert_eq!(resolve_session(&fake), None);
        assert_eq!(
            *fake.calls.lock().unwrap(),
            vec!["own", "user", "display:alice"]
        );
        let fake = query(None, None, Some("7"));
        assert_eq!(resolve_session(&fake), None);
        assert_eq!(*fake.calls.lock().unwrap(), vec!["own", "user"]);
    }

    struct FakeRunner {
        responses: Mutex<Vec<Result<CommandOutput, String>>>,
        calls: Mutex<Vec<Vec<String>>>,
    }

    impl FakeRunner {
        fn new(responses: Vec<Result<CommandOutput, String>>) -> FakeRunner {
            FakeRunner {
                responses: Mutex::new(responses),
                calls: Mutex::new(Vec::new()),
            }
        }
    }

    impl CommandRunner for FakeRunner {
        fn run(
            &self,
            program: &str,
            args: &[&str],
            _timeout: Duration,
        ) -> Result<CommandOutput, String> {
            let mut call = vec![program.to_string()];
            call.extend(args.iter().map(|arg| (*arg).to_string()));
            self.calls.lock().unwrap().push(call);
            let mut responses = self.responses.lock().unwrap();
            if responses.is_empty() {
                return Err("no response".to_string());
            }
            responses.remove(0)
        }
    }

    fn ok(stdout: &str) -> Result<CommandOutput, String> {
        Ok(CommandOutput {
            status: 0,
            stdout: stdout.to_string(),
        })
    }

    #[test]
    fn loginctl_query_uses_show_session_then_show_user_display() {
        let runner = Arc::new(FakeRunner::new(vec![ok(""), ok("alice\n"), ok("7\n")]));
        let query = LoginctlSessionQuery::new(runner.clone());
        assert_eq!(resolve_session(&query).as_deref(), Some("7"));
        let calls = runner.calls.lock().unwrap();
        assert_eq!(
            *calls,
            vec![
                vec![
                    "loginctl".to_string(),
                    "show-session".to_string(),
                    "self".to_string(),
                    "-p".to_string(),
                    "Id".to_string(),
                    "--value".to_string()
                ],
                vec!["id".to_string(), "-un".to_string()],
                vec![
                    "loginctl".to_string(),
                    "show-user".to_string(),
                    "alice".to_string(),
                    "-p".to_string(),
                    "Display".to_string(),
                    "--value".to_string()
                ],
            ]
        );
    }

    #[test]
    fn loginctl_query_rejects_nonzero_and_bad_tokens() {
        let runner = Arc::new(FakeRunner::new(vec![
            Ok(CommandOutput {
                status: 1,
                stdout: "".to_string(),
            }),
            ok("alice"),
            ok("not a session"),
        ]));
        let query = LoginctlSessionQuery::new(runner);
        assert_eq!(resolve_session(&query), None);
    }

    #[test]
    fn username_lookup_runs_id_and_rejects_failure() {
        let runner = Arc::new(FakeRunner::new(vec![
            ok("alice\n"),
            Ok(CommandOutput {
                status: 1,
                stdout: String::new(),
            }),
        ]));
        let resolver = IdUserNameResolver::new(runner.clone());
        assert_eq!(resolver.username_for_uid(1000).as_deref(), Some("alice"));
        assert_eq!(resolver.username_for_uid(1001), None);
        let calls = runner.calls.lock().unwrap();
        assert_eq!(
            *calls,
            vec![
                vec!["id".to_string(), "-un".to_string(), "1000".to_string()],
                vec!["id".to_string(), "-un".to_string(), "1001".to_string()],
            ]
        );
    }

    #[test]
    fn session_id_validation_matches_allowed_characters() {
        assert!(valid_session_id("2"));
        assert!(valid_session_id("session_1.2-3"));
        assert!(!valid_session_id(""));
        assert!(!valid_session_id("two words"));
        assert!(!valid_session_id("a/b"));
    }
}
