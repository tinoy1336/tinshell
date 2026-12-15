//! Unix-socket command client with bounded timeouts.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use thiserror::Error;

use crate::frame::{FrameError, MAX_FRAME_BYTES, PROTOCOL_VERSION, read_frame, write_frame};
use crate::protocol::{Call, Request, Response};

/// Socket connect and request timeout.
pub const SOCKET_TIMEOUT: Duration = Duration::from_secs(30);

/// Client-side failures.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ClientError {
    #[error("io error: {0}")]
    Io(String),
    #[error(transparent)]
    Frame(#[from] FrameError),
    #[error("instance speaks protocol version {got}, expected {expected}")]
    VersionMismatch { got: u16, expected: u16 },
    #[error("response id {got} does not match request id {expected}")]
    IdMismatch { got: u64, expected: u64 },
}

/// Send one request over a reader/writer pair and validate the response.
pub fn exchange<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    request: &Request,
) -> Result<Response, ClientError> {
    write_frame(writer, request, MAX_FRAME_BYTES)?;
    let response: Response = read_frame(reader, MAX_FRAME_BYTES)?;
    if response.version != PROTOCOL_VERSION {
        return Err(ClientError::VersionMismatch {
            got: response.version,
            expected: PROTOCOL_VERSION,
        });
    }
    if response.id != request.id {
        return Err(ClientError::IdMismatch {
            got: response.id,
            expected: request.id,
        });
    }
    Ok(response)
}

/// Connect to an instance socket and send one request.
pub fn send_request(path: &Path, request: &Request) -> Result<Response, ClientError> {
    let stream = UnixStream::connect(path).map_err(|error| ClientError::Io(error.to_string()))?;
    stream
        .set_read_timeout(Some(SOCKET_TIMEOUT))
        .map_err(|error| ClientError::Io(error.to_string()))?;
    stream
        .set_write_timeout(Some(SOCKET_TIMEOUT))
        .map_err(|error| ClientError::Io(error.to_string()))?;
    let mut writer = stream
        .try_clone()
        .map_err(|error| ClientError::Io(error.to_string()))?;
    let mut reader = stream;
    exchange(&mut reader, &mut writer, request)
}

/// Send one call with a correlation id.
pub fn send_call(path: &Path, id: u64, call: Call) -> Result<Response, ClientError> {
    send_request(path, &Request::new(id, call))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::read_frame;
    use crate::protocol::Reply;
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::thread;

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn temp_socket() -> std::path::PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!("tinshell-ipc-test-{}-{n}.sock", std::process::id()))
    }

    #[test]
    fn exchange_round_trips_request_and_reply() {
        let (mut client, mut server) = UnixStream::pair().unwrap();
        let handle = thread::spawn(move || {
            let request: Request = read_frame(&mut server, MAX_FRAME_BYTES).unwrap();
            let response = Response::new(request.id, Reply::text("pong"));
            write_frame(&mut server, &response, MAX_FRAME_BYTES).unwrap();
        });
        let request = Request::new(9, Call::Ping);
        let mut writer = client.try_clone().unwrap();
        let response = exchange(&mut client, &mut writer, &request).unwrap();
        handle.join().unwrap();
        assert_eq!(response, Response::new(9, Reply::text("pong")));
    }

    #[test]
    fn exchange_rejects_mismatched_id_and_version() {
        let (mut client, mut server) = UnixStream::pair().unwrap();
        let handle = thread::spawn(move || {
            let request: Request = read_frame(&mut server, MAX_FRAME_BYTES).unwrap();
            let response = Response::new(request.id + 1, Reply::text("pong"));
            write_frame(&mut server, &response, MAX_FRAME_BYTES).unwrap();
        });
        let request = Request::new(3, Call::Ping);
        let mut writer = client.try_clone().unwrap();
        let error = exchange(&mut client, &mut writer, &request).unwrap_err();
        handle.join().unwrap();
        assert_eq!(
            error,
            ClientError::IdMismatch {
                got: 4,
                expected: 3
            }
        );

        let (mut client, mut server) = UnixStream::pair().unwrap();
        let handle = thread::spawn(move || {
            let request: Request = read_frame(&mut server, MAX_FRAME_BYTES).unwrap();
            let response = Response::new(request.id, Reply::text("pong"));
            let mut bad = response.clone();
            bad.version = 2;
            write_frame(&mut server, &bad, MAX_FRAME_BYTES).unwrap();
        });
        let mut writer = client.try_clone().unwrap();
        let error = exchange(&mut client, &mut writer, &request).unwrap_err();
        handle.join().unwrap();
        assert_eq!(
            error,
            ClientError::VersionMismatch {
                got: 2,
                expected: 1
            }
        );
    }

    #[test]
    fn send_request_talks_over_a_unix_socket() {
        let path = temp_socket();
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let request: Request = read_frame(&mut stream, MAX_FRAME_BYTES).unwrap();
            let response = Response::new(request.id, Reply::json(serde_json::json!({"ok": true})));
            write_frame(&mut stream, &response, MAX_FRAME_BYTES).unwrap();
        });
        let response = send_call(&path, 12, Call::ListNamespaces).unwrap();
        handle.join().unwrap();
        assert_eq!(response.id, 12);
        assert_eq!(response.reply, Reply::json(serde_json::json!({"ok": true})));
        let _ = std::fs::remove_file(&path);
    }
}
