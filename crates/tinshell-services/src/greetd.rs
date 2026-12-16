//! greetd login protocol and Unix-socket client.
//!
//! Messages are a 4-byte native-endian length followed by a JSON document
//! tagged with `type`. The client opens one connection per request, matching
//! the greeting flow the login screen expects.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Largest accepted greetd frame body.
pub const MAX_GREETD_FRAME: usize = 1024 * 1024;
/// Default bound for one greetd socket exchange.
pub const GREETD_TIMEOUT: Duration = Duration::from_secs(30);

/// Conversation prompt kind sent by greetd.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthMessageType {
    Visible,
    Secret,
    Info,
    Error,
}

/// Failure category sent by greetd.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorType {
    AuthError,
    Error,
}

/// Request sent from the greeter to greetd.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    CreateSession { username: String },
    PostAuthMessageResponse { response: Option<String> },
    StartSession { cmd: Vec<String>, env: Vec<String> },
    CancelSession,
}

/// Response sent by greetd to the greeter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Success,
    Error {
        error_type: ErrorType,
        description: String,
    },
    AuthMessage {
        auth_message_type: AuthMessageType,
        auth_message: String,
    },
}

/// Protocol, socket and configuration errors.
#[derive(Debug, Error)]
pub enum GreetdError {
    #[error("GREETD_SOCK is not set")]
    MissingSocket,
    #[error("greetd frame too large: {0} bytes")]
    FrameTooLarge(usize),
    #[error("greetd frame length {0} exceeds the maximum")]
    LengthTooLarge(u32),
    #[error("greetd io failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("greetd json failed: {0}")]
    Json(#[from] serde_json::Error),
}

fn write_frame<T: Serialize>(writer: &mut impl Write, value: &T) -> Result<(), GreetdError> {
    let payload = serde_json::to_vec(value)?;
    if payload.len() > MAX_GREETD_FRAME {
        return Err(GreetdError::FrameTooLarge(payload.len()));
    }
    let length = payload.len() as u32;
    writer.write_all(&length.to_ne_bytes())?;
    writer.write_all(&payload)?;
    writer.flush()?;
    Ok(())
}

fn read_frame<T: for<'de> Deserialize<'de>>(reader: &mut impl Read) -> Result<T, GreetdError> {
    let mut head = [0u8; 4];
    reader.read_exact(&mut head)?;
    let length = u32::from_ne_bytes(head) as usize;
    if length > MAX_GREETD_FRAME {
        return Err(GreetdError::LengthTooLarge(length as u32));
    }
    let mut payload = vec![0u8; length];
    reader.read_exact(&mut payload)?;
    Ok(serde_json::from_slice(&payload)?)
}

/// Write one request with its native-endian length prefix.
pub fn write_request(writer: &mut impl Write, request: &Request) -> Result<(), GreetdError> {
    write_frame(writer, request)
}

/// Read one request frame.
pub fn read_request(reader: &mut impl Read) -> Result<Request, GreetdError> {
    read_frame(reader)
}

/// Write one response with its native-endian length prefix.
pub fn write_response(writer: &mut impl Write, response: &Response) -> Result<(), GreetdError> {
    write_frame(writer, response)
}

/// Read one response frame.
pub fn read_response(reader: &mut impl Read) -> Result<Response, GreetdError> {
    read_frame(reader)
}

/// Transport interface for tests and alternate greetd sockets.
pub trait GreeterTransport {
    fn request(&mut self, request: &Request) -> Result<Response, GreetdError>;
}

/// Real greetd Unix-socket transport.
#[derive(Debug, Clone)]
pub struct GreetdClient {
    socket: PathBuf,
    timeout: Duration,
}

impl GreetdClient {
    pub fn new(socket: impl Into<PathBuf>) -> Self {
        Self {
            socket: socket.into(),
            timeout: GREETD_TIMEOUT,
        }
    }

    /// Resolve the socket from `GREETD_SOCK`.
    pub fn from_env() -> Result<Self, GreetdError> {
        let Some(path) = std::env::var_os("GREETD_SOCK").filter(|value| !value.is_empty()) else {
            return Err(GreetdError::MissingSocket);
        };
        Ok(Self::new(PathBuf::from(path)))
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn socket(&self) -> &Path {
        &self.socket
    }
}

impl<T: GreeterTransport + ?Sized> GreeterTransport for &mut T {
    fn request(&mut self, request: &Request) -> Result<Response, GreetdError> {
        (**self).request(request)
    }
}

impl GreeterTransport for GreetdClient {
    fn request(&mut self, request: &Request) -> Result<Response, GreetdError> {
        let mut stream = UnixStream::connect(&self.socket)?;
        stream.set_read_timeout(Some(self.timeout))?;
        stream.set_write_timeout(Some(self.timeout))?;
        let mut writer = stream.try_clone()?;
        write_request(&mut writer, request)?;
        read_response(&mut stream)
    }
}

/// Client transport that carries a session across connections. The greetd
/// server keeps session state per peer credentials, so one connection per
/// request behaves as one session.
pub struct GreetdSession<T: GreeterTransport> {
    transport: T,
}

impl<T: GreeterTransport> GreetdSession<T> {
    pub fn new(transport: T) -> Self {
        Self { transport }
    }

    pub fn create_session(&mut self, username: &str) -> Result<Response, GreetdError> {
        self.transport.request(&Request::CreateSession {
            username: username.to_string(),
        })
    }

    pub fn post_auth(&mut self, response: Option<&str>) -> Result<Response, GreetdError> {
        self.transport.request(&Request::PostAuthMessageResponse {
            response: response.map(str::to_string),
        })
    }

    pub fn start_session(
        &mut self,
        cmd: &[String],
        env: &[String],
    ) -> Result<Response, GreetdError> {
        self.transport.request(&Request::StartSession {
            cmd: cmd.to_vec(),
            env: env.to_vec(),
        })
    }

    pub fn cancel_session(&mut self) -> Result<Response, GreetdError> {
        self.transport.request(&Request::CancelSession)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::thread;

    fn scratch_socket(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-greetd-test-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("greetd.sock")
    }

    #[test]
    fn json_shapes_match_the_greetd_wire_tags() {
        let create = Request::CreateSession {
            username: "alice".into(),
        };
        assert_eq!(
            serde_json::to_value(&create).unwrap(),
            serde_json::json!({"type": "create_session", "username": "alice"})
        );
        assert_eq!(
            serde_json::to_value(Request::CancelSession).unwrap(),
            serde_json::json!({"type": "cancel_session"})
        );
        assert_eq!(
            serde_json::to_value(Request::PostAuthMessageResponse { response: None }).unwrap(),
            serde_json::json!({"type": "post_auth_message_response", "response": null})
        );
        let prompt = serde_json::from_value::<Response>(serde_json::json!({
            "type": "auth_message",
            "auth_message_type": "secret",
            "auth_message": "Password:"
        }))
        .unwrap();
        assert_eq!(
            prompt,
            Response::AuthMessage {
                auth_message_type: AuthMessageType::Secret,
                auth_message: "Password:".into(),
            }
        );
        let failure = serde_json::from_value::<Response>(serde_json::json!({
            "type": "error",
            "error_type": "auth_error",
            "description": "pam_authenticate: AUTH_ERR"
        }))
        .unwrap();
        assert_eq!(
            failure,
            Response::Error {
                error_type: ErrorType::AuthError,
                description: "pam_authenticate: AUTH_ERR".into(),
            }
        );
    }

    #[test]
    fn frames_carry_native_endian_length_prefix() {
        let mut bytes = Vec::new();
        write_request(
            &mut bytes,
            &Request::CreateSession {
                username: "alice".into(),
            },
        )
        .unwrap();
        let expected = br#"{"type":"create_session","username":"alice"}"#;
        assert_eq!(&bytes[..4], &(expected.len() as u32).to_ne_bytes());
        assert_eq!(&bytes[4..], expected);
        let decoded: Request = read_frame(&mut bytes.as_slice()).unwrap();
        assert_eq!(
            decoded,
            Request::CreateSession {
                username: "alice".into()
            }
        );
    }

    #[test]
    fn client_exchanges_one_frame_per_connection() {
        let socket = scratch_socket("client");
        let listener = UnixListener::bind(&socket).unwrap();
        let server_path = socket.clone();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let request = read_request(&mut stream).unwrap();
            assert_eq!(
                request,
                Request::CreateSession {
                    username: "alice".into()
                }
            );
            write_response(
                &mut stream,
                &Response::AuthMessage {
                    auth_message_type: AuthMessageType::Visible,
                    auth_message: "Login:".into(),
                },
            )
            .unwrap();
            let _ = std::fs::remove_file(server_path);
        });
        let mut client = GreetdClient::new(&socket).with_timeout(Duration::from_secs(5));
        let response = GreetdSession::new(&mut client)
            .create_session("alice")
            .unwrap();
        assert_eq!(
            response,
            Response::AuthMessage {
                auth_message_type: AuthMessageType::Visible,
                auth_message: "Login:".into(),
            }
        );
        handle.join().unwrap();
        let _ = std::fs::remove_dir_all(socket.parent().unwrap());
    }

    #[test]
    fn missing_socket_and_oversized_length_are_errors() {
        let path = scratch_socket("missing");
        let mut client = GreetdClient::new(&path).with_timeout(Duration::from_millis(100));
        assert!(client.request(&Request::CancelSession).is_err());
        let bytes = (MAX_GREETD_FRAME as u32 + 1).to_ne_bytes();
        let error = read_response(&mut bytes.as_slice()).unwrap_err();
        assert!(matches!(error, GreetdError::LengthTooLarge(_)));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
