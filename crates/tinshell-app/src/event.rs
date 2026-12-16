//! Events delivered by the shared runtime.

use std::sync::mpsc::Sender;

use serde_json::Value;
use tinshell_ipc::{Request, Response};

use crate::timers::TimerId;

/// Window identifier assigned by the runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WindowId(pub u32);

/// Pointer input kind delivered with window coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PointerKind {
    Motion,
    Enter,
    Leave,
    Press(u32),
    Release(u32),
    Axis { dx: f64, dy: f64 },
}

/// One service event from a D-Bus subscription, socket, or watcher.
#[derive(Debug, Clone, PartialEq)]
pub struct ServiceEvent {
    pub source: String,
    pub topic: String,
    pub payload: Value,
}

impl ServiceEvent {
    pub fn new(source: impl Into<String>, topic: impl Into<String>, payload: Value) -> Self {
        Self {
            source: source.into(),
            topic: topic.into(),
            payload,
        }
    }
}

/// Events a hosted window reports to the app.
#[derive(Debug, Clone, PartialEq)]
pub enum WindowEvent {
    Configure {
        window: WindowId,
        width: u32,
        height: u32,
    },
    Close(WindowId),
    Pointer {
        window: WindowId,
        kind: PointerKind,
        x: f64,
        y: f64,
    },
    Key {
        window: WindowId,
        keycode: u32,
        pressed: bool,
    },
}

/// Reply channel for one IPC request handled on the app event loop.
#[derive(Debug)]
pub struct CommandResponder {
    sender: Sender<Response>,
}

impl CommandResponder {
    pub(crate) fn new(sender: Sender<Response>) -> Self {
        Self { sender }
    }

    /// Send the command reply to the waiting connection thread.
    pub fn respond(self, response: Response) -> bool {
        self.sender.send(response).is_ok()
    }
}

/// One IPC request awaiting command dispatch.
#[derive(Debug)]
pub struct IpcRequest {
    pub request: Request,
    pub responder: CommandResponder,
}

/// Events drained from the runtime event loop.
#[derive(Debug)]
pub enum RuntimeEvent {
    Timer(TimerId),
    Service(ServiceEvent),
    Window(WindowEvent),
    Ipc(IpcRequest),
}
