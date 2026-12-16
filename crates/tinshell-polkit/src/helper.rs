//! Conversation with `polkit-agent-helper-1` over its socket.

use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Poll interval for cancellation and deadline checks on the helper socket.
const POLL_STEP: Duration = Duration::from_millis(25);
/// Largest accepted helper line. PAM prompts are short; this bounds memory.
const MAX_LINE_BYTES: usize = 64 * 1024;

/// Result of a completed helper conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelperOutcome {
    Success,
    Failure,
    Timeout,
    Cancelled,
}

/// Transport or setup failure before a PAM result arrived.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HelperError {
    #[error("helper socket connect failed: {0}")]
    Connect(String),
    #[error("helper socket io failed: {0}")]
    Io(String),
    #[error("cannot resolve username for uid {0}")]
    UserUnresolved(u32),
}

/// Connect to the helper socket and run the PAM prompt exchange.
///
/// The agent writes the user name and cookie, answers `PAM_PROMPT_ECHO_OFF`
/// lines with the password, and waits for `SUCCESS` or `FAILURE`. An empty
/// password is still written when the prompt is answered; a cancellation stops
/// the exchange without writing one.
pub fn run_at(
    socket: &Path,
    user: &str,
    cookie: &str,
    password: &str,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<HelperOutcome, HelperError> {
    let deadline = Instant::now() + timeout;
    if cancel.load(Ordering::SeqCst) {
        return Ok(HelperOutcome::Cancelled);
    }
    let mut stream =
        UnixStream::connect(socket).map_err(|error| HelperError::Connect(error.to_string()))?;
    let write_budget = time_left(deadline).unwrap_or_default().min(timeout);
    stream
        .set_write_timeout(Some(write_budget.max(Duration::from_millis(1))))
        .map_err(|error| HelperError::Io(error.to_string()))?;
    write_all_checked(
        &mut stream,
        format!("{user}\n{cookie}\n").as_bytes(),
        deadline,
        cancel,
    )?;
    converse(&mut stream, password, deadline, cancel)
}

/// Run the line exchange over an already connected helper stream.
///
/// The caller has already written the user name and cookie.
fn converse(
    stream: &mut UnixStream,
    password: &str,
    deadline: Instant,
    cancel: &AtomicBool,
) -> Result<HelperOutcome, HelperError> {
    let mut lines = LineReader::new();
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Ok(HelperOutcome::Cancelled);
        }
        let line = match lines.read_line(stream, deadline, cancel)? {
            LineRead::Line(line) => line,
            LineRead::Eof => return Ok(HelperOutcome::Failure),
            LineRead::Cancelled => return Ok(HelperOutcome::Cancelled),
            LineRead::Timeout => return Ok(HelperOutcome::Timeout),
        };
        if line.starts_with("PAM_PROMPT_ECHO_OFF") {
            if cancel.load(Ordering::SeqCst) {
                return Ok(HelperOutcome::Cancelled);
            }
            let reply = format!("{password}\n");
            write_all_checked(stream, reply.as_bytes(), deadline, cancel)?;
            if cancel.load(Ordering::SeqCst) {
                return Ok(HelperOutcome::Cancelled);
            }
            if time_left(deadline).is_none() {
                return Ok(HelperOutcome::Timeout);
            }
        } else if line == "SUCCESS" || line.starts_with("SUCCESS ") {
            return Ok(HelperOutcome::Success);
        } else if line == "FAILURE" || line.starts_with("FAILURE ") {
            return Ok(HelperOutcome::Failure);
        }
        // Echo-on prompts, PAM messages and status lines are informational.
    }
}

enum LineRead {
    Line(String),
    Eof,
    Cancelled,
    Timeout,
}

/// One line-buffered reader that polls the socket so cancellation and the
/// overall deadline stay responsive.
struct LineReader {
    buffer: Vec<u8>,
}

impl LineReader {
    fn new() -> Self {
        Self { buffer: Vec::new() }
    }

    fn read_line(
        &mut self,
        stream: &mut UnixStream,
        deadline: Instant,
        cancel: &AtomicBool,
    ) -> Result<LineRead, HelperError> {
        loop {
            if let Some(index) = self.buffer.iter().position(|byte| *byte == b'\n') {
                let mut line: Vec<u8> = self.buffer.drain(..=index).collect();
                line.pop();
                return Ok(LineRead::Line(String::from_utf8_lossy(&line).into_owned()));
            }
            if self.buffer.len() > MAX_LINE_BYTES {
                return Err(HelperError::Io("helper line exceeds limit".to_string()));
            }
            if cancel.load(Ordering::SeqCst) {
                return Ok(LineRead::Cancelled);
            }
            let Some(left) = time_left(deadline) else {
                return Ok(LineRead::Timeout);
            };
            let step = left.min(POLL_STEP);
            stream
                .set_read_timeout(Some(step.max(Duration::from_millis(1))))
                .map_err(|error| HelperError::Io(error.to_string()))?;
            let mut chunk = [0_u8; 512];
            match stream.read(&mut chunk) {
                Ok(0) => return Ok(LineRead::Eof),
                Ok(count) => self.buffer.extend_from_slice(&chunk[..count]),
                Err(error)
                    if error.kind() == io::ErrorKind::WouldBlock
                        || error.kind() == io::ErrorKind::TimedOut =>
                {
                    if cancel.load(Ordering::SeqCst) {
                        return Ok(LineRead::Cancelled);
                    }
                    if time_left(deadline).is_none() {
                        return Ok(LineRead::Timeout);
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(HelperError::Io(error.to_string())),
            }
        }
    }
}

fn write_all_checked(
    stream: &mut UnixStream,
    bytes: &[u8],
    deadline: Instant,
    cancel: &AtomicBool,
) -> Result<(), HelperError> {
    let mut offset = 0;
    while offset < bytes.len() {
        if cancel.load(Ordering::SeqCst) {
            return Ok(());
        }
        let Some(left) = time_left(deadline) else {
            return Ok(());
        };
        let step = left.min(POLL_STEP);
        stream
            .set_write_timeout(Some(step.max(Duration::from_millis(1))))
            .map_err(|error| HelperError::Io(error.to_string()))?;
        match stream.write(&bytes[offset..]) {
            Ok(0) => return Err(HelperError::Io("short helper write".to_string())),
            Ok(count) => offset += count,
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock
                    || error.kind() == io::ErrorKind::TimedOut =>
            {
                if cancel.load(Ordering::SeqCst) || time_left(deadline).is_none() {
                    return Ok(());
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(HelperError::Io(error.to_string())),
        }
    }
    Ok(())
}

fn time_left(deadline: Instant) -> Option<Duration> {
    deadline.checked_duration_since(Instant::now())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::AtomicU32;
    use std::thread;

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn temp_socket(name: &str) -> std::path::PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!(
            "tinshell-polkit-helper-{}-{n}-{name}.sock",
            std::process::id()
        ))
    }

    fn spawn_helper(
        path: &std::path::Path,
        script: impl FnOnce(&mut UnixStream) + Send + 'static,
    ) -> thread::JoinHandle<()> {
        let listener = UnixListener::bind(path).unwrap();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            script(&mut stream);
        })
    }

    fn read_line(reader: &mut BufReader<UnixStream>) -> String {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        line.trim_end_matches('\n').to_string()
    }

    #[test]
    fn helper_success_reads_user_cookie_prompt_then_success() {
        let path = temp_socket("success");
        let _ = std::fs::remove_file(&path);
        let observed = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = observed.clone();
        let handle = spawn_helper(&path, move |stream| {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let user = read_line(&mut reader);
            let cookie = read_line(&mut reader);
            seen.lock().unwrap().push(user);
            seen.lock().unwrap().push(cookie);
            stream
                .write_all(b"PAM_PROMPT_ECHO_OFF Password: \n")
                .unwrap();
            let password = read_line(&mut reader);
            seen.lock().unwrap().push(password);
            stream.write_all(b"SUCCESS\n").unwrap();
        });
        let cancel = AtomicBool::new(false);
        let outcome = run_at(
            &path,
            "alice",
            "cookie-1",
            "s3cret",
            Duration::from_secs(2),
            &cancel,
        )
        .unwrap();
        handle.join().unwrap();
        assert_eq!(outcome, HelperOutcome::Success);
        assert_eq!(
            *observed.lock().unwrap(),
            vec!["alice", "cookie-1", "s3cret"]
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn helper_failure_and_eof_map_to_failure() {
        let path = temp_socket("failure");
        let _ = std::fs::remove_file(&path);
        let handle = spawn_helper(&path, |stream| {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let _ = read_line(&mut reader);
            let _ = read_line(&mut reader);
            stream.write_all(b"FAILURE\n").unwrap();
        });
        let cancel = AtomicBool::new(false);
        let outcome = run_at(
            &path,
            "alice",
            "cookie-2",
            "pw",
            Duration::from_secs(2),
            &cancel,
        )
        .unwrap();
        handle.join().unwrap();
        assert_eq!(outcome, HelperOutcome::Failure);
        let _ = std::fs::remove_file(&path);

        let path = temp_socket("eof");
        let _ = std::fs::remove_file(&path);
        let handle = spawn_helper(&path, |stream| {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let _ = read_line(&mut reader);
            let _ = read_line(&mut reader);
            stream
                .write_all(b"PAM_PROMPT_ECHO_OFF Password: \n")
                .unwrap();
            let _ = read_line(&mut reader);
        });
        let outcome = run_at(
            &path,
            "alice",
            "cookie-3",
            "pw",
            Duration::from_secs(2),
            &cancel,
        )
        .unwrap();
        handle.join().unwrap();
        assert_eq!(outcome, HelperOutcome::Failure);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn informational_lines_keep_the_conversation_going() {
        let path = temp_socket("info");
        let _ = std::fs::remove_file(&path);
        let handle = spawn_helper(&path, |stream| {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let _ = read_line(&mut reader);
            let _ = read_line(&mut reader);
            stream
                .write_all(b"PAM_TEXT_INFO Welcome\nPAM_ERROR_MSG Try again\n")
                .unwrap();
            stream
                .write_all(b"PAM_PROMPT_ECHO_OFF Password: \n")
                .unwrap();
            let _ = read_line(&mut reader);
            stream.write_all(b"SUCCESS\n").unwrap();
        });
        let cancel = AtomicBool::new(false);
        let outcome = run_at(
            &path,
            "alice",
            "cookie-4",
            "pw",
            Duration::from_secs(2),
            &cancel,
        )
        .unwrap();
        handle.join().unwrap();
        assert_eq!(outcome, HelperOutcome::Success);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn cancellation_closes_without_writing_a_password() {
        let path = temp_socket("cancel");
        let _ = std::fs::remove_file(&path);
        let flag = std::sync::Arc::new(AtomicBool::new(false));
        let observed = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = observed.clone();
        let handle = spawn_helper(&path, move |stream| {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let user = read_line(&mut reader);
            let cookie = read_line(&mut reader);
            let mut after = String::new();
            let _ = reader.read_line(&mut after);
            seen.lock().unwrap().push(user);
            seen.lock().unwrap().push(cookie);
            seen.lock().unwrap().push(after);
        });
        let flag_for_thread = flag.clone();
        let cancel_thread = thread::spawn(move || {
            thread::sleep(Duration::from_millis(60));
            flag_for_thread.store(true, Ordering::SeqCst);
        });
        let outcome = run_at(
            &path,
            "alice",
            "cookie-5",
            "s3cret",
            Duration::from_secs(2),
            &flag,
        )
        .unwrap();
        cancel_thread.join().unwrap();
        handle.join().unwrap();
        assert_eq!(outcome, HelperOutcome::Cancelled);
        assert_eq!(*observed.lock().unwrap(), vec!["alice", "cookie-5", ""]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn timeouts_and_missing_socket_are_reported() {
        let missing = temp_socket("missing");
        let _ = std::fs::remove_file(&missing);
        let cancel = AtomicBool::new(false);
        let error = run_at(
            &missing,
            "alice",
            "cookie-6",
            "pw",
            Duration::from_millis(100),
            &cancel,
        )
        .unwrap_err();
        assert!(matches!(error, HelperError::Connect(_)));

        let path = temp_socket("timeout");
        let _ = std::fs::remove_file(&path);
        let handle = spawn_helper(&path, |stream| {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let _ = read_line(&mut reader);
            let _ = read_line(&mut reader);
            thread::sleep(Duration::from_millis(300));
        });
        let outcome = run_at(
            &path,
            "alice",
            "cookie-7",
            "pw",
            Duration::from_millis(80),
            &cancel,
        )
        .unwrap();
        assert_eq!(outcome, HelperOutcome::Timeout);
        let _ = handle.join();
        let _ = std::fs::remove_file(&path);
    }
}
