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

/// Socket bound for reading a request and for non-interactive replies.
pub const SOCKET_TIMEOUT: Duration = DEBUG_FRAMES_TIMEOUT;

/// Promptd commands whose reply waits for the user to dismiss a dialog.
pub const PROMPTD_INTERACTIVE_COMMANDS: &[&str] =
    &["askpass", "approve", "input", "confirm", "choice", "form"];

/// Bounds used when selecting a request timeout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RequestTimeouts {
    pub ordinary: Duration,
    pub debug_frames: Duration,
}

impl Default for RequestTimeouts {
    fn default() -> Self {
        Self {
            ordinary: REQUEST_TIMEOUT,
            debug_frames: DEBUG_FRAMES_TIMEOUT,
        }
    }
}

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

/// True for promptd invoke requests that open an interactive dialog and reply
/// only after the user acts or cancels.
pub fn is_promptd_interactive_request(request: &Request) -> bool {
    matches!(
        &request.call,
        Call::Invoke { argv }
            if argv.first().map(String::as_str) == Some("promptd")
                && argv.get(1).is_some_and(|command| {
                    PROMPTD_INTERACTIVE_COMMANDS.contains(&command.as_str())
                })
    )
}

/// Reply timeout under explicit bounds. Interactive promptd dialogs wait for
/// a reply or host disconnect; `debug frames` gets room for the 60 s cap;
/// ordinary requests keep the 30 s bound.
pub fn timeout_for_request_with(request: &Request, bounds: RequestTimeouts) -> Option<Duration> {
    if is_promptd_interactive_request(request) {
        None
    } else if is_debug_frames_request(request) {
        Some(bounds.debug_frames)
    } else {
        Some(bounds.ordinary)
    }
}

/// Request timeout with the default bounds.
pub fn timeout_for_request(request: &Request) -> Option<Duration> {
    timeout_for_request_with(request, RequestTimeouts::default())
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

/// Connect to an instance socket and send one request with selected timeouts.
pub fn send_request(path: &Path, request: &Request) -> Result<Response, ClientError> {
    send_request_with_bounds(path, request, RequestTimeouts::default())
}

/// Connect to an instance socket and send one request with injected timeout
/// bounds.
pub fn send_request_with_bounds(
    path: &Path,
    request: &Request,
    bounds: RequestTimeouts,
) -> Result<Response, ClientError> {
    let read_timeout = timeout_for_request_with(request, bounds);
    let write_timeout = Some(bounds.ordinary);
    send_request_with_stream_timeouts(path, request, read_timeout, write_timeout)
}

/// Connect to an instance socket and send one request with an explicit timeout.
pub fn send_request_with_timeout(
    path: &Path,
    request: &Request,
    timeout: Duration,
) -> Result<Response, ClientError> {
    send_request_with_stream_timeouts(path, request, Some(timeout), Some(timeout))
}

fn send_request_with_stream_timeouts(
    path: &Path,
    request: &Request,
    read_timeout: Option<Duration>,
    write_timeout: Option<Duration>,
) -> Result<Response, ClientError> {
    let stream = UnixStream::connect(path).map_err(|error| ClientError::Io(error.to_string()))?;
    stream
        .set_read_timeout(read_timeout)
        .map_err(|error| ClientError::Io(error.to_string()))?;
    stream
        .set_write_timeout(write_timeout)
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
    use std::sync::mpsc;
    use std::thread;
    use std::time::Instant;
    use tinshell_test_support::ShortTempDir;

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
        assert_eq!(
            RequestTimeouts::default(),
            RequestTimeouts {
                ordinary: REQUEST_TIMEOUT,
                debug_frames: DEBUG_FRAMES_TIMEOUT,
            }
        );

        let frames = Request::new(
            1,
            Call::Invoke {
                argv: vec!["host".into(), "debug".into(), "frames".into(), "60".into()],
            },
        );
        assert!(is_debug_frames_request(&frames));
        assert_eq!(timeout_for_request(&frames), Some(DEBUG_FRAMES_TIMEOUT));

        let build = Request::new(
            2,
            Call::Invoke {
                argv: vec!["host".into(), "debug".into(), "build".into()],
            },
        );
        assert!(!is_debug_frames_request(&build));
        assert_eq!(timeout_for_request(&build), Some(REQUEST_TIMEOUT));
        assert_eq!(
            timeout_for_request(&Request::new(3, Call::Ping)),
            Some(REQUEST_TIMEOUT)
        );
    }

    fn invoke(argv: &[&str]) -> Request {
        Request::new(
            1,
            Call::Invoke {
                argv: argv.iter().map(|token| (*token).to_string()).collect(),
            },
        )
    }

    #[test]
    fn timeout_selection_is_unbounded_for_every_interactive_promptd_command() {
        for command in PROMPTD_INTERACTIVE_COMMANDS {
            let request = invoke(&["promptd", command, "payload"]);
            assert!(is_promptd_interactive_request(&request), "{command}");
            assert_eq!(timeout_for_request(&request), None, "{command}");
            assert!(!is_debug_frames_request(&request), "{command}");
        }
        assert_eq!(
            PROMPTD_INTERACTIVE_COMMANDS,
            &["askpass", "approve", "input", "confirm", "choice", "form"]
        );
    }

    #[test]
    fn timeout_selection_keeps_non_interactive_promptd_and_other_apps_bounded() {
        for argv in [
            vec!["promptd", "ping"],
            vec!["promptd", "close"],
            vec!["promptd", "config", "get"],
            vec!["promptd", "config", "set"],
            vec!["promptd", "config", "reload"],
            vec!["promptd", "config", "all"],
            vec!["promptd", "approve-unknown"],
            vec!["other", "approve", "payload"],
            vec!["promptd"],
        ] {
            let request = invoke(&argv);
            assert!(!is_promptd_interactive_request(&request), "{argv:?}");
            assert_eq!(
                timeout_for_request(&request),
                Some(REQUEST_TIMEOUT),
                "{argv:?}"
            );
        }
        assert_eq!(
            timeout_for_request(&invoke(&["host", "debug", "frames", "60"])),
            Some(DEBUG_FRAMES_TIMEOUT)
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
    fn timeout_selection_uses_injected_bounds_for_each_class() {
        let bounds = RequestTimeouts {
            ordinary: Duration::from_millis(7),
            debug_frames: Duration::from_millis(11),
        };
        assert_eq!(
            timeout_for_request_with(&invoke(&["promptd", "ping"]), bounds),
            Some(Duration::from_millis(7))
        );
        assert_eq!(
            timeout_for_request_with(&invoke(&["host", "debug", "frames", "60"]), bounds),
            Some(Duration::from_millis(11))
        );
        assert_eq!(
            timeout_for_request_with(&invoke(&["promptd", "form", "payload"]), bounds),
            None
        );
    }

    #[test]
    fn interactive_promptd_reply_survives_for_every_command() {
        let sockets = ShortTempDir::new("client-promptd-unbounded");
        let bounds = RequestTimeouts {
            ordinary: Duration::from_millis(40),
            debug_frames: Duration::from_millis(40),
        };
        for command in PROMPTD_INTERACTIVE_COMMANDS {
            let name = format!("ipc-{command}.sock");
            let path = sockets.join(&name);
            let listener = UnixListener::bind(&path).unwrap();
            let handle = thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let request: Request = read_frame(&mut stream, MAX_FRAME_BYTES).unwrap();
                thread::sleep(Duration::from_millis(90));
                let response = Response::new(request.id, Reply::text("approved"));
                write_frame(&mut stream, &response, MAX_FRAME_BYTES).unwrap();
            });
            let response =
                send_request_with_bounds(&path, &invoke(&["promptd", command, "payload"]), bounds)
                    .unwrap();
            handle.join().unwrap();
            assert_eq!(response.reply, Reply::text("approved"), "{command}");
        }
    }

    #[test]
    fn bounded_requests_fail_at_injected_bounds_while_debug_frames_survives() {
        let sockets = ShortTempDir::new("client-bounds");
        let path = sockets.join("ipc.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let ordinary = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _: Request = read_frame(&mut stream, MAX_FRAME_BYTES).unwrap();
            thread::sleep(Duration::from_millis(200));
        });
        let bounds = RequestTimeouts {
            ordinary: Duration::from_millis(50),
            debug_frames: Duration::from_millis(500),
        };
        let started = Instant::now();
        let error =
            send_request_with_bounds(&path, &invoke(&["promptd", "ping"]), bounds).unwrap_err();
        assert!(
            matches!(
                error,
                ClientError::Io(_)
                    | ClientError::Frame(
                        FrameError::Io(_) | FrameError::Closed | FrameError::Truncated
                    )
            ),
            "{error:?}"
        );
        assert!(started.elapsed() < Duration::from_millis(300));
        ordinary.join().unwrap();
        let _ = std::fs::remove_file(&path);

        let listener = UnixListener::bind(&path).unwrap();
        let frames = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let request: Request = read_frame(&mut stream, MAX_FRAME_BYTES).unwrap();
            thread::sleep(Duration::from_millis(100));
            let response = Response::new(request.id, Reply::text("frames"));
            write_frame(&mut stream, &response, MAX_FRAME_BYTES).unwrap();
        });
        let response =
            send_request_with_bounds(&path, &invoke(&["host", "debug", "frames", "60"]), bounds)
                .unwrap();
        frames.join().unwrap();
        assert_eq!(response.reply, Reply::text("frames"));
    }

    #[test]
    fn missing_socket_fails_immediately_for_ordinary_and_interactive_requests() {
        let sockets = ShortTempDir::new("client-missing-socket");
        let path = sockets.join("missing.sock");
        for argv in [
            vec!["promptd", "ping"],
            vec!["promptd", "askpass", "prompt"],
        ] {
            let started = Instant::now();
            let error = send_request(&path, &invoke(&argv)).unwrap_err();
            assert!(matches!(error, ClientError::Io(_)), "{argv:?}: {error:?}");
            assert!(started.elapsed() < Duration::from_secs(1), "{argv:?}");
        }
    }

    #[test]
    fn interactive_promptd_fails_when_host_disconnects_without_reply() {
        let sockets = ShortTempDir::new("client-promptd-disconnect");
        let path = sockets.join("ipc.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _: Request = read_frame(&mut stream, MAX_FRAME_BYTES).unwrap();
        });
        let started = Instant::now();
        let error = send_request(&path, &invoke(&["promptd", "approve", "payload"])).unwrap_err();
        assert!(
            matches!(
                error,
                ClientError::Io(_)
                    | ClientError::Frame(
                        FrameError::Io(_) | FrameError::Closed | FrameError::Truncated
                    )
            ),
            "{error:?}"
        );
        assert!(started.elapsed() < Duration::from_secs(2));
        handle.join().unwrap();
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
