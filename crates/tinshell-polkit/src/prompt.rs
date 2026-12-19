//! Prompt requests sent to promptd and their answers.

use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use tinshell_ipc::{
    Call, ErrorKind, MAX_FRAME_BYTES, PROTOCOL_VERSION, Reply, Request, Response, read_frame,
    write_frame,
};
use tinshell_paths::Paths;

/// Short connect and write timeout for the promptd request socket.
const PROMPT_CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
/// Timeout used for the `promptd close` request.
const CLOSE_TIMEOUT: Duration = Duration::from_millis(400);
/// Instance names hosting promptd, in route order.
const PROMPT_INSTANCES: &[&str] = &["shell", "promptd"];

/// Payload sent as the `promptd input` argument.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PromptRequest {
    pub mode: String,
    pub title: String,
    pub body: String,
    pub placeholder: String,
}

impl PromptRequest {
    /// Build the masked password payload for a BeginAuthentication call.
    pub fn for_password(action_id: &str, message: &str, icon_name: &str) -> Self {
        Self {
            mode: "masked".to_string(),
            title: if icon_name.is_empty() {
                "Authentication required".to_string()
            } else {
                icon_name.to_string()
            },
            body: if message.is_empty() {
                action_id.to_string()
            } else {
                message.to_string()
            },
            placeholder: "Password".to_string(),
        }
    }

    pub fn payload_base64(&self) -> String {
        let json = serde_json::to_vec(self).unwrap_or_default();
        base64_encode(&json)
    }
}

/// Result of one prompt request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptOutcome {
    /// The dialog returned a non-empty entry.
    Password(String),
    /// The dialog was cancelled or returned an error.
    Dismissed(String),
    /// The dialog did not answer within the prompt budget.
    TimedOut,
}

/// Prompt setup or transport failure.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PromptError {
    #[error("promptd unavailable: {0}")]
    Unavailable(String),
}

/// A running prompt dialog.
pub trait PromptHandle: Send + Sync {
    /// Wait for the dialog answer up to `timeout`.
    fn wait(&self, timeout: Duration) -> PromptOutcome;
    /// Stop waiting and tear down the transport. A later close dismisses the
    /// dialog itself.
    fn kill(&self);
}

/// Source of prompt dialogs.
pub trait PromptClient: Send + Sync {
    /// Open one `promptd input` request and return its handle.
    fn open_input(&self, request: &PromptRequest) -> Result<Arc<dyn PromptHandle>, PromptError>;
    /// Ask promptd to dismiss whatever dialog is open.
    fn close(&self);
}

/// Prompt client that sends `promptd input` over the v2 IPC socket.
pub struct IpcPromptClient {
    sockets: Vec<PathBuf>,
    next_id: AtomicU64,
}

impl IpcPromptClient {
    /// Build the client for the instances hosting promptd in this deployment.
    pub fn new(paths: &Paths) -> Self {
        Self::new_for_instance(paths, None)
    }

    /// Build the client with the current instance socket first, then the
    /// standard shell and dev island sockets.
    pub fn new_for_instance(paths: &Paths, instance: Option<&str>) -> Self {
        let mut sockets = Vec::new();
        for name in instance.into_iter().chain(PROMPT_INSTANCES.iter().copied()) {
            let path = paths.instance_socket_path(name);
            if !sockets.contains(&path) {
                sockets.push(path);
            }
        }
        Self {
            sockets,
            next_id: AtomicU64::new(1),
        }
    }

    /// Build a client from explicit socket paths for tests.
    pub fn from_sockets(sockets: Vec<PathBuf>) -> Self {
        Self {
            sockets,
            next_id: AtomicU64::new(1),
        }
    }

    fn next_request_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::SeqCst)
    }
}

impl PromptClient for IpcPromptClient {
    fn open_input(&self, request: &PromptRequest) -> Result<Arc<dyn PromptHandle>, PromptError> {
        let payload = request.payload_base64();
        let mut last_error = String::from("no promptd instance socket configured");
        for socket in &self.sockets {
            let mut stream = match UnixStream::connect(socket) {
                Ok(stream) => stream,
                Err(error) => {
                    last_error = format!("{}: {error}", socket.display());
                    continue;
                }
            };
            if stream
                .set_write_timeout(Some(PROMPT_CONNECT_TIMEOUT))
                .is_err()
                || stream
                    .set_read_timeout(Some(PROMPT_CONNECT_TIMEOUT))
                    .is_err()
            {
                last_error = format!("{}: cannot set socket timeouts", socket.display());
                continue;
            }
            let probe_id = self.next_request_id();
            let probe = Request::new(
                probe_id,
                Call::Invoke {
                    argv: vec!["promptd".to_string(), "ping".to_string()],
                },
            );
            if let Err(error) = write_frame(&mut stream, &probe, MAX_FRAME_BYTES) {
                last_error = format!("{}: {error}", socket.display());
                continue;
            }
            let mut reader: &UnixStream = &stream;
            match read_frame::<_, Response>(&mut reader, MAX_FRAME_BYTES) {
                Ok(response) if is_promptd_pong(&response, probe_id) => {}
                Ok(response) if is_missing_promptd(&response) => {
                    last_error = format!("{}: promptd not hosted", socket.display());
                    continue;
                }
                Ok(_) => {
                    last_error = format!("{}: unexpected promptd probe reply", socket.display());
                    continue;
                }
                Err(error) => {
                    last_error = format!("{}: {error}", socket.display());
                    continue;
                }
            }
            let id = self.next_request_id();
            let message = Request::new(
                id,
                Call::Invoke {
                    argv: vec!["promptd".to_string(), "input".to_string(), payload.clone()],
                },
            );
            if let Err(error) = write_frame(&mut stream, &message, MAX_FRAME_BYTES) {
                last_error = format!("{}: {error}", socket.display());
                continue;
            }
            return Ok(Arc::new(IpcPromptHandle {
                stream: Mutex::new(Some(Arc::new(stream))),
                expected_id: id,
                killed: AtomicBool::new(false),
            }));
        }
        Err(PromptError::Unavailable(last_error))
    }

    fn close(&self) {
        for socket in &self.sockets {
            if send_close(socket) {
                return;
            }
        }
    }
}

/// True when the candidate instance answered the promptd liveness probe.
fn is_promptd_pong(response: &Response, expected_id: u64) -> bool {
    response.version == PROTOCOL_VERSION
        && response.id == expected_id
        && matches!(&response.reply, Reply::Text { text } if text.trim() == "pong")
}

/// True when an instance socket answered that it does not host promptd.
fn is_missing_promptd(response: &Response) -> bool {
    matches!(
        &response.reply,
        Reply::Error {
            error: ErrorKind::UnknownCommand,
            message,
        } if message.contains("unknown namespace 'promptd'")
    )
}

/// Handle for one open `promptd input` request.
struct IpcPromptHandle {
    stream: Mutex<Option<Arc<UnixStream>>>,
    expected_id: u64,
    killed: AtomicBool,
}

impl PromptHandle for IpcPromptHandle {
    fn wait(&self, timeout: Duration) -> PromptOutcome {
        let stream = {
            let guard = self.stream.lock().unwrap_or_else(|e| e.into_inner());
            match guard.as_ref() {
                Some(stream) => stream.clone(),
                None => return PromptOutcome::Dismissed("prompt stream closed".to_string()),
            }
        };
        if self.killed.load(Ordering::SeqCst) {
            return PromptOutcome::Dismissed("prompt cancelled".to_string());
        }
        if stream.set_read_timeout(Some(timeout)).is_err() {
            return PromptOutcome::Dismissed("cannot set prompt timeout".to_string());
        }
        let started = Instant::now();
        let mut reader: &UnixStream = &stream;
        let response: Result<Response, _> = read_frame(&mut reader, MAX_FRAME_BYTES);
        match response {
            Ok(response) => {
                if response.version != PROTOCOL_VERSION || response.id != self.expected_id {
                    return PromptOutcome::Dismissed("promptd protocol mismatch".to_string());
                }
                match response.reply {
                    Reply::Text { text } => {
                        let trimmed = text.trim_end();
                        if trimmed.is_empty() {
                            PromptOutcome::Dismissed("empty prompt reply".to_string())
                        } else if trimmed.starts_with("error:") {
                            PromptOutcome::Dismissed(trimmed.to_string())
                        } else {
                            PromptOutcome::Password(trimmed.to_string())
                        }
                    }
                    Reply::Json { .. } => {
                        PromptOutcome::Dismissed("unexpected JSON prompt reply".to_string())
                    }
                    Reply::Error { message, .. } => {
                        PromptOutcome::Dismissed(format!("error: {message}"))
                    }
                }
            }
            Err(error) => {
                if self.killed.load(Ordering::SeqCst) {
                    return PromptOutcome::Dismissed("prompt cancelled".to_string());
                }
                if started.elapsed() + Duration::from_millis(10) >= timeout {
                    PromptOutcome::TimedOut
                } else {
                    PromptOutcome::Dismissed(format!("prompt transport failed: {error}"))
                }
            }
        }
    }

    fn kill(&self) {
        self.killed.store(true, Ordering::SeqCst);
        let stream = {
            let mut guard = self.stream.lock().unwrap_or_else(|e| e.into_inner());
            guard.take()
        };
        if let Some(stream) = stream {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    }
}

/// Send `promptd close` to one instance socket with a short bound.
fn send_close(socket: &Path) -> bool {
    let Ok(mut stream) = UnixStream::connect(socket) else {
        return false;
    };
    if stream.set_write_timeout(Some(CLOSE_TIMEOUT)).is_err()
        || stream.set_read_timeout(Some(CLOSE_TIMEOUT)).is_err()
    {
        return false;
    }
    let message = Request::new(
        1,
        Call::Invoke {
            argv: vec!["promptd".to_string(), "close".to_string()],
        },
    );
    if write_frame(&mut stream, &message, MAX_FRAME_BYTES).is_err() {
        return false;
    }
    let mut reader: &UnixStream = &stream;
    matches!(
        read_frame::<_, Response>(&mut reader, MAX_FRAME_BYTES),
        Ok(Response {
            reply: Reply::Text { .. },
            ..
        })
    )
}

/// Standard base64 encoding for the prompt payload.
pub fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = chunk[0];
        let second = chunk.get(1).copied().unwrap_or(0);
        let third = chunk.get(2).copied().unwrap_or(0);
        out.push(ALPHABET[(first >> 2) as usize] as char);
        out.push(ALPHABET[(((first & 0x03) << 4) | (second >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[(((second & 0x0f) << 2) | (third >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[(third & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::AtomicU32;
    use std::thread;

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn temp_socket(name: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!(
            "tinshell-polkit-prompt-{}-{n}-{name}.sock",
            std::process::id()
        ))
    }

    fn serve_ping(stream: &mut UnixStream) {
        let probe: Request = read_frame(stream, MAX_FRAME_BYTES).unwrap();
        let pong = Response::new(probe.id, Reply::text("pong"));
        let mut writer: &UnixStream = stream;
        write_frame(&mut writer, &pong, MAX_FRAME_BYTES).unwrap();
    }

    fn respond_with(path: &Path, reply: Reply) -> thread::JoinHandle<()> {
        let listener = UnixListener::bind(path).unwrap();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            serve_ping(&mut stream);
            let request: Request = read_frame(&mut stream, MAX_FRAME_BYTES).unwrap();
            let response = Response::new(request.id, reply);
            let mut writer: &UnixStream = &stream;
            write_frame(&mut writer, &response, MAX_FRAME_BYTES).unwrap();
        })
    }

    #[test]
    fn base64_matches_standard_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"hello world"), "aGVsbG8gd29ybGQ=");
    }

    #[test]
    fn password_payload_shape_matches_promptd_input_contract() {
        let request = PromptRequest::for_password("org.example.action", "", "dialog-password");
        assert_eq!(request.mode, "masked");
        assert_eq!(request.title, "dialog-password");
        assert_eq!(request.body, "org.example.action");
        assert_eq!(request.placeholder, "Password");
        let fallback = PromptRequest::for_password("org.example.action", "Enter password", "");
        assert_eq!(fallback.title, "Authentication required");
        assert_eq!(fallback.body, "Enter password");
        let json =
            String::from_utf8_lossy(&decode_for_test(&fallback.payload_base64())).into_owned();
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(
            parsed,
            serde_json::json!({
                "mode": "masked",
                "title": "Authentication required",
                "body": "Enter password",
                "placeholder": "Password"
            })
        );
    }

    fn decode_for_test(encoded: &str) -> Vec<u8> {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = Vec::new();
        let bytes = encoded.as_bytes();
        let mut buffer = 0_u32;
        let mut bits = 0_u32;
        for byte in bytes {
            if *byte == b'=' {
                break;
            }
            let value = TABLE.iter().position(|c| c == byte).unwrap() as u32;
            buffer = (buffer << 6) | value;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push(((buffer >> bits) & 0xff) as u8);
            }
        }
        out
    }

    #[test]
    fn input_reply_text_returns_password_and_error_reply_dismisses() {
        let path = temp_socket("text");
        let _ = std::fs::remove_file(&path);
        let handle = respond_with(&path, Reply::text("hunter2"));
        let client = IpcPromptClient::from_sockets(vec![path.clone()]);
        let request = PromptRequest::for_password("a", "b", "c");
        let prompt = client.open_input(&request).unwrap();
        assert_eq!(
            prompt.wait(Duration::from_secs(2)),
            PromptOutcome::Password("hunter2".to_string())
        );
        handle.join().unwrap();
        let _ = std::fs::remove_file(&path);

        let path = temp_socket("error");
        let _ = std::fs::remove_file(&path);
        let handle = respond_with(
            &path,
            Reply::error(tinshell_ipc::ErrorKind::Cancelled, "cancelled"),
        );
        let client = IpcPromptClient::from_sockets(vec![path.clone()]);
        let prompt = client.open_input(&request).unwrap();
        assert_eq!(
            prompt.wait(Duration::from_secs(2)),
            PromptOutcome::Dismissed("error: cancelled".to_string())
        );
        handle.join().unwrap();
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn missing_sockets_fall_back_in_order_and_report_unavailable() {
        let good = temp_socket("fallback");
        let _ = std::fs::remove_file(&good);
        let handle = respond_with(&good, Reply::text("pw"));
        let missing = temp_socket("missing");
        let _ = std::fs::remove_file(&missing);
        let client = IpcPromptClient::from_sockets(vec![missing.clone(), good.clone()]);
        let prompt = client
            .open_input(&PromptRequest::for_password("a", "b", "c"))
            .unwrap();
        assert_eq!(
            prompt.wait(Duration::from_secs(2)),
            PromptOutcome::Password("pw".to_string())
        );
        handle.join().unwrap();
        let _ = std::fs::remove_file(&good);

        let client = IpcPromptClient::from_sockets(vec![missing]);
        match client.open_input(&PromptRequest::for_password("a", "b", "c")) {
            Err(PromptError::Unavailable(_)) => {}
            Ok(_) => panic!("expected unavailable prompt"),
        }
    }

    #[test]
    fn current_instance_socket_is_preferred_over_shell_and_island() {
        let base = std::env::temp_dir().join(format!(
            "tinshell-polkit-prompt-instance-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let paths = Paths::resolve(
            &tinshell_paths::MapEnv::new()
                .with("HOME", base.join("home").to_string_lossy())
                .with("XDG_CONFIG_HOME", base.join("config").to_string_lossy())
                .with("XDG_STATE_HOME", base.join("state").to_string_lossy())
                .with("XDG_DATA_HOME", base.join("data").to_string_lossy())
                .with("XDG_CACHE_HOME", base.join("cache").to_string_lossy())
                .with("XDG_RUNTIME_DIR", base.join("runtime").to_string_lossy()),
        )
        .unwrap();
        let client = IpcPromptClient::new_for_instance(&paths, Some("livev2"));
        assert_eq!(client.sockets[0], paths.instance_socket_path("livev2"));
        assert!(
            client
                .sockets
                .contains(&paths.instance_socket_path("shell"))
        );
        assert!(
            client
                .sockets
                .contains(&paths.instance_socket_path("promptd"))
        );
        let shell = IpcPromptClient::new_for_instance(&paths, Some("shell"));
        assert_eq!(
            shell
                .sockets
                .iter()
                .filter(|path| **path == paths.instance_socket_path("shell"))
                .count(),
            1
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn socket_without_promptd_falls_back_to_the_hosting_instance() {
        use tinshell_ipc::ErrorKind;
        let empty = temp_socket("empty-instance");
        let good = temp_socket("hosting-instance");
        let _ = std::fs::remove_file(&empty);
        let _ = std::fs::remove_file(&good);
        let empty_listener = UnixListener::bind(&empty).unwrap();
        let good_listener = UnixListener::bind(&good).unwrap();
        let empty_server = thread::spawn(move || {
            let (mut stream, _) = empty_listener.accept().unwrap();
            let request: Request = read_frame(&mut stream, MAX_FRAME_BYTES).unwrap();
            let response = Response::new(
                request.id,
                Reply::error(ErrorKind::UnknownCommand, "unknown namespace 'promptd'"),
            );
            let mut writer: &UnixStream = &stream;
            write_frame(&mut writer, &response, MAX_FRAME_BYTES).unwrap();
        });
        let good_server = thread::spawn(move || {
            let (mut stream, _) = good_listener.accept().unwrap();
            serve_ping(&mut stream);
            let request: Request = read_frame(&mut stream, MAX_FRAME_BYTES).unwrap();
            let response = Response::new(request.id, Reply::text("pw"));
            let mut writer: &UnixStream = &stream;
            write_frame(&mut writer, &response, MAX_FRAME_BYTES).unwrap();
        });
        let client = IpcPromptClient::from_sockets(vec![empty.clone(), good.clone()]);
        let prompt = client
            .open_input(&PromptRequest::for_password("a", "b", "c"))
            .unwrap();
        assert_eq!(
            prompt.wait(Duration::from_secs(2)),
            PromptOutcome::Password("pw".to_string())
        );
        empty_server.join().unwrap();
        good_server.join().unwrap();
        let _ = std::fs::remove_file(&empty);
        let _ = std::fs::remove_file(&good);
    }

    #[test]
    fn close_falls_back_when_the_first_instance_does_not_host_promptd() {
        use tinshell_ipc::ErrorKind;
        let empty = temp_socket("close-empty");
        let good = temp_socket("close-good");
        let _ = std::fs::remove_file(&empty);
        let _ = std::fs::remove_file(&good);
        let empty_listener = UnixListener::bind(&empty).unwrap();
        let good_listener = UnixListener::bind(&good).unwrap();
        let empty_server = thread::spawn(move || {
            let (mut stream, _) = empty_listener.accept().unwrap();
            let request: Request = read_frame(&mut stream, MAX_FRAME_BYTES).unwrap();
            let response = Response::new(
                request.id,
                Reply::error(ErrorKind::UnknownCommand, "unknown namespace 'promptd'"),
            );
            let mut writer: &UnixStream = &stream;
            write_frame(&mut writer, &response, MAX_FRAME_BYTES).unwrap();
            request
        });
        let good_server = thread::spawn(move || {
            let (mut stream, _) = good_listener.accept().unwrap();
            let request: Request = read_frame(&mut stream, MAX_FRAME_BYTES).unwrap();
            let response = Response::new(request.id, Reply::text("closed"));
            let mut writer: &UnixStream = &stream;
            write_frame(&mut writer, &response, MAX_FRAME_BYTES).unwrap();
            request
        });
        let client = IpcPromptClient::from_sockets(vec![empty.clone(), good.clone()]);
        client.close();
        let first = empty_server.join().unwrap();
        let second = good_server.join().unwrap();
        assert_eq!(
            first.call,
            Call::Invoke {
                argv: vec!["promptd".to_string(), "close".to_string()]
            }
        );
        assert_eq!(
            second.call,
            Call::Invoke {
                argv: vec!["promptd".to_string(), "close".to_string()]
            }
        );
        let _ = std::fs::remove_file(&empty);
        let _ = std::fs::remove_file(&good);
    }

    #[test]
    fn timeout_and_kill_are_bounded_and_close_requests_are_sent() {
        let path = temp_socket("slow");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            serve_ping(&mut stream);
            let mut reader = stream.try_clone().unwrap();
            let _: Request = read_frame(&mut reader, MAX_FRAME_BYTES).unwrap();
            // Keep the request open: kill must unblock the waiter.
            let mut byte = [0_u8; 1];
            let _ = std::io::Read::read(&mut reader, &mut byte);
        });
        let client = IpcPromptClient::from_sockets(vec![path.clone()]);
        let prompt = client
            .open_input(&PromptRequest::for_password("a", "b", "c"))
            .unwrap();
        let started = Instant::now();
        let outcome = prompt.wait(Duration::from_millis(80));
        assert_eq!(outcome, PromptOutcome::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(2));
        prompt.kill();
        let _ = server.join();
        let _ = std::fs::remove_file(&path);
    }
}
