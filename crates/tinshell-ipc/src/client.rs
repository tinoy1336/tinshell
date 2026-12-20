//! Unix-socket command client with bounded timeouts.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use thiserror::Error;

use crate::frame::{FrameError, MAX_FRAME_BYTES, PROTOCOL_VERSION, read_frame, write_frame};
use crate::protocol::{Call, Request, Response};

/// Default client timeout for one request.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Maximum duration accepted by `debug frames`.
pub const DEBUG_FRAMES_MAX_SECONDS: u64 = 60;

/// Timeout for `debug frames` requests: the 60 s cap plus render, transport and
/// reply margin.
pub const DEBUG_FRAMES_TIMEOUT: Duration = Duration::from_secs(75);

/// Socket bound for connection threads waiting on a deferred reply.
pub const SOCKET_TIMEOUT: Duration = DEBUG_FRAMES_TIMEOUT;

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

/// True for `<instance> debug frames ...` invoke requests, whose reply is
/// deferred past the ordinary request timeout.
pub fn is_debug_frames_request(request: &Request) -> bool {
    matches!(
        &request.call,
        Call::Invoke { argv }
            if argv.len() >= 3 && argv[1] == "debug" && argv[2] == "frames"
    )
}

/// Client timeout for one request. Ordinary requests keep the 30 s bound;
/// deferred `debug frames` runs get room for the 60 s cap.
pub fn timeout_for_request(request: &Request) -> Duration {
    if is_debug_frames_request(request) {
        DEBUG_FRAMES_TIMEOUT
    } else {
        REQUEST_TIMEOUT
    }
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
    send_request_with_timeout(path, request, timeout_for_request(request))
}

/// Connect to an instance socket and send one request with an explicit timeout.
pub fn send_request_with_timeout(
    path: &Path,
    request: &Request,
    timeout: Duration,
) -> Result<Response, ClientError> {
    let stream = UnixStream::connect(path).map_err(|error| ClientError::Io(error.to_string()))?;
    stream
        .set_read_timeout(Some(timeout))
        .map_err(|error| ClientError::Io(error.to_string()))?;
    stream
        .set_write_timeout(Some(timeout))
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
    use crate::test_support::ShortTempDir;
    use std::os::unix::net::UnixListener;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Instant;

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
        let sockets = ShortTempDir::new("client-send");
        let path = sockets.join("ipc.sock");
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
    }

    #[test]
    fn timeout_selection_covers_debug_frames_cap_and_margin() {
        assert_eq!(DEBUG_FRAMES_MAX_SECONDS, 60);
        assert_eq!(DEBUG_FRAMES_TIMEOUT, Duration::from_secs(75));
        assert_eq!(SOCKET_TIMEOUT, DEBUG_FRAMES_TIMEOUT);
        assert!(
            DEBUG_FRAMES_TIMEOUT
                >= Duration::from_secs(DEBUG_FRAMES_MAX_SECONDS) + Duration::from_secs(10)
        );
        assert_eq!(REQUEST_TIMEOUT, Duration::from_secs(30));

        let frames = Request::new(
            1,
            Call::Invoke {
                argv: vec!["host".into(), "debug".into(), "frames".into(), "60".into()],
            },
        );
        assert!(is_debug_frames_request(&frames));
        assert_eq!(timeout_for_request(&frames), DEBUG_FRAMES_TIMEOUT);

        let build = Request::new(
            2,
            Call::Invoke {
                argv: vec!["host".into(), "debug".into(), "build".into()],
            },
        );
        assert!(!is_debug_frames_request(&build));
        assert_eq!(timeout_for_request(&build), REQUEST_TIMEOUT);
        assert_eq!(
            timeout_for_request(&Request::new(3, Call::Ping)),
            REQUEST_TIMEOUT
        );
    }

    #[test]
    fn slow_reply_within_injected_timeout_succeeds() {
        let sockets = ShortTempDir::new("client-slow-ok");
        let path = sockets.join("ipc.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let request: Request = read_frame(&mut stream, MAX_FRAME_BYTES).unwrap();
            thread::sleep(Duration::from_millis(80));
            let response = Response::new(request.id, Reply::text("slow"));
            write_frame(&mut stream, &response, MAX_FRAME_BYTES).unwrap();
        });
        let response = send_request_with_timeout(
            &path,
            &Request::new(21, Call::Ping),
            Duration::from_millis(500),
        )
        .unwrap();
        handle.join().unwrap();
        assert_eq!(response, Response::new(21, Reply::text("slow")));
    }

    #[test]
    fn stalled_reply_fails_at_injected_timeout() {
        let sockets = ShortTempDir::new("client-slow-timeout");
        let path = sockets.join("ipc.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _: Request = read_frame(&mut stream, MAX_FRAME_BYTES).unwrap();
            let _ = release_rx.recv_timeout(Duration::from_secs(2));
        });
        let started = Instant::now();
        let error = send_request_with_timeout(
            &path,
            &Request::new(22, Call::Ping),
            Duration::from_millis(50),
        )
        .unwrap_err();
        let elapsed = started.elapsed();
        assert!(
            matches!(
                error,
                ClientError::Io(_) | ClientError::Frame(FrameError::Io(_))
            ),
            "{error:?}"
        );
        assert!(elapsed < Duration::from_secs(1), "timed out at {elapsed:?}");
        release_tx.send(()).unwrap();
        handle.join().unwrap();
    }
}
