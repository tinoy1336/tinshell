//! Unix-socket IPC listener and per-connection request bridge.

use std::io::ErrorKind as IoErrorKind;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use calloop::generic::{Generic, NoIoDrop};
use calloop::{Interest, LoopHandle, Mode, PostAction};
use tinshell_ipc::client::SOCKET_TIMEOUT;
use tinshell_ipc::{
    MAX_FRAME_BYTES, Request, RequestTimeouts, Response, read_frame, timeout_for_request_with,
    write_frame,
};

use crate::event::{CommandResponder, IpcRequest, RuntimeEvent};
use crate::runtime::{LoopData, RuntimeError};

/// Bind a command socket and insert its accept source into the event loop.
///
/// Each accepted connection gets one request. The request is delivered to the
/// app loop through a channel event; the accept thread waits for the reply and
/// writes it back to the client.
pub(crate) fn attach_ipc(
    handle: &LoopHandle<'static, LoopData>,
    path: &Path,
    _events: std::rc::Rc<std::cell::RefCell<Vec<RuntimeEvent>>>,
    _sender: calloop::channel::Sender<RuntimeEvent>,
) -> Result<UnixListener, RuntimeError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let _ = std::fs::remove_file(path);
    let listener = UnixListener::bind(path)?;
    listener.set_nonblocking(true)?;
    let source = Generic::new(listener.try_clone()?, Interest::READ, Mode::Level);
    handle
        .insert_source(
            source,
            move |_readiness, listener: &mut NoIoDrop<UnixListener>, data: &mut LoopData| {
                loop {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            spawn_connection(stream, data.sender.clone());
                        }
                        Err(error) if error.kind() == IoErrorKind::WouldBlock => break,
                        Err(error) => return Err(error),
                    }
                }
                Ok(PostAction::Continue)
            },
        )
        .map_err(|error| RuntimeError::Source(error.to_string()))?;
    Ok(listener)
}

/// Read one request from a client connection and forward it to the app loop.
pub fn spawn_connection(stream: UnixStream, sender: calloop::channel::Sender<RuntimeEvent>) {
    spawn_connection_with_timeouts(stream, sender, RequestTimeouts::default());
}

fn spawn_connection_with_timeouts(
    stream: UnixStream,
    sender: calloop::channel::Sender<RuntimeEvent>,
    bounds: RequestTimeouts,
) {
    thread::spawn(move || {
        let _ = stream.set_read_timeout(Some(SOCKET_TIMEOUT));
        let _ = stream.set_write_timeout(Some(SOCKET_TIMEOUT));
        let Ok(mut reader) = stream.try_clone() else {
            return;
        };
        let Ok(request) = read_frame::<_, Request>(&mut reader, MAX_FRAME_BYTES) else {
            return;
        };
        let reply_timeout = timeout_for_request_with(&request, bounds);
        let _ = stream.set_read_timeout(reply_timeout);
        let _ = stream.set_write_timeout(Some(SOCKET_TIMEOUT));
        let (reply_tx, reply_rx) = mpsc::channel::<Response>();
        let event = RuntimeEvent::Ipc(IpcRequest {
            request: request.clone(),
            responder: CommandResponder::new(reply_tx, request.id),
        });
        if sender.send(event).is_err() {
            return;
        }
        let response = match reply_timeout {
            Some(limit) => match reply_rx.recv_timeout(limit) {
                Ok(response) => response,
                Err(_) => return,
            },
            None => match reply_rx.recv() {
                Ok(response) => response,
                Err(_) => return,
            },
        };
        let mut writer = stream;
        let _ = write_frame(&mut writer, &response, MAX_FRAME_BYTES);
    });
}

/// Synchronous one-connection helper used by tests.
pub fn serve_one(
    stream: UnixStream,
    dispatch: impl FnOnce(&Request) -> Response,
) -> std::io::Result<()> {
    let mut reader = stream.try_clone()?;
    let _ = reader.set_read_timeout(Some(Duration::from_secs(5)));
    let request = read_frame::<_, Request>(&mut reader, MAX_FRAME_BYTES)
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    let response = dispatch(&request);
    let mut writer = stream;
    write_frame(&mut writer, &response, MAX_FRAME_BYTES)
        .map_err(|error| std::io::Error::other(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;
    use std::time::Instant;
    use tinshell_ipc::{Call, Reply, Request, Response, read_frame, write_frame};

    fn invoke_request(argv: &[&str]) -> Request {
        Request::new(
            7,
            Call::Invoke {
                argv: argv.iter().map(|token| (*token).to_string()).collect(),
            },
        )
    }

    fn receive_ipc(channel: &calloop::channel::Channel<RuntimeEvent>) -> IpcRequest {
        match channel.recv().unwrap() {
            RuntimeEvent::Ipc(ipc) => ipc,
            other => panic!("expected ipc event, got {other:?}"),
        }
    }

    #[test]
    fn host_connection_keeps_every_interactive_promptd_command_open() {
        for command in tinshell_ipc::PROMPTD_INTERACTIVE_COMMANDS {
            let (client, server) = UnixStream::pair().unwrap();
            let (sender, channel) = calloop::channel::channel::<RuntimeEvent>();
            spawn_connection_with_timeouts(
                server,
                sender,
                RequestTimeouts {
                    ordinary: Duration::from_millis(40),
                    debug_frames: Duration::from_millis(40),
                },
            );
            let mut writer = client.try_clone().unwrap();
            let request = invoke_request(&["promptd", command, "payload"]);
            write_frame(&mut writer, &request, MAX_FRAME_BYTES).unwrap();
            let ipc = receive_ipc(&channel);
            thread::sleep(Duration::from_millis(90));
            assert!(
                ipc.responder.respond_reply(Reply::text("approved")),
                "{command}"
            );
            let mut reader = client;
            reader
                .set_read_timeout(Some(Duration::from_secs(1)))
                .unwrap();
            let response: Response = read_frame(&mut reader, MAX_FRAME_BYTES).unwrap();
            assert_eq!(response.id, 7, "{command}");
            assert_eq!(response.reply, Reply::text("approved"), "{command}");
        }
    }

    #[test]
    fn host_connection_closes_ordinary_request_at_injected_bound() {
        let (client, server) = UnixStream::pair().unwrap();
        let (sender, channel) = calloop::channel::channel::<RuntimeEvent>();
        spawn_connection_with_timeouts(
            server,
            sender,
            RequestTimeouts {
                ordinary: Duration::from_millis(50),
                debug_frames: Duration::from_millis(500),
            },
        );
        let mut writer = client.try_clone().unwrap();
        let request = invoke_request(&["promptd", "ping"]);
        write_frame(&mut writer, &request, MAX_FRAME_BYTES).unwrap();
        let ipc = receive_ipc(&channel);
        thread::sleep(Duration::from_millis(250));
        assert!(!ipc.responder.respond_reply(Reply::text("pong")));
        let started = Instant::now();
        let mut reader = client;
        reader
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let error = read_frame::<_, Response>(&mut reader, MAX_FRAME_BYTES).unwrap_err();
        assert!(matches!(
            error,
            tinshell_ipc::frame::FrameError::Closed
                | tinshell_ipc::frame::FrameError::Io(_)
                | tinshell_ipc::frame::FrameError::Truncated
        ));
        assert!(started.elapsed() < Duration::from_millis(500));
    }

    #[test]
    fn host_connection_keeps_debug_frames_open_at_injected_debug_bound() {
        let (client, server) = UnixStream::pair().unwrap();
        let (sender, channel) = calloop::channel::channel::<RuntimeEvent>();
        spawn_connection_with_timeouts(
            server,
            sender,
            RequestTimeouts {
                ordinary: Duration::from_millis(50),
                debug_frames: Duration::from_millis(500),
            },
        );
        let mut writer = client.try_clone().unwrap();
        let request = invoke_request(&["host", "debug", "frames", "60"]);
        write_frame(&mut writer, &request, MAX_FRAME_BYTES).unwrap();
        let ipc = receive_ipc(&channel);
        thread::sleep(Duration::from_millis(150));
        assert!(ipc.responder.respond_reply(Reply::text("frames")));
        let mut reader = client;
        reader
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let response: Response = read_frame(&mut reader, MAX_FRAME_BYTES).unwrap();
        assert_eq!(response.reply, Reply::text("frames"));
    }
}
