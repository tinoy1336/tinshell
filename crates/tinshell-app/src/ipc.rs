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
use tinshell_ipc::{MAX_FRAME_BYTES, Request, Response, read_frame, write_frame};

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
    thread::spawn(move || {
        let _ = stream.set_read_timeout(Some(SOCKET_TIMEOUT));
        let _ = stream.set_write_timeout(Some(SOCKET_TIMEOUT));
        let Ok(mut reader) = stream.try_clone() else {
            return;
        };
        let Ok(request) = read_frame::<_, Request>(&mut reader, MAX_FRAME_BYTES) else {
            return;
        };
        let (reply_tx, reply_rx) = mpsc::channel::<Response>();
        let event = RuntimeEvent::Ipc(IpcRequest {
            request: request.clone(),
            responder: CommandResponder::new(reply_tx, request.id),
        });
        if sender.send(event).is_err() {
            return;
        }
        let Ok(response) = reply_rx.recv_timeout(SOCKET_TIMEOUT) else {
            return;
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
