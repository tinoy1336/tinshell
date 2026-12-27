//! Events delivered by the shared runtime.

use std::sync::mpsc::Sender;

use serde_json::Value;
use tinshell_ipc::{Request, Response};

use crate::timers::TimerId;

/// Window identifier assigned by the runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WindowId(pub u32);

/// Output identifier assigned by the runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OutputId(pub u32);

/// Device that produced a window input event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputSource {
    Pointer,
    Touch,
}

/// Touch contact lifecycle phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchPhase {
    Down,
    Motion,
    Up,
    Cancel,
}

/// Modifier state delivered with a key event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct KeyModifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub super_key: bool,
    pub caps_lock: bool,
    pub num_lock: bool,
}

/// Device source of a pointer scroll axis event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AxisSource {
    #[default]
    Unknown,
    Wheel,
    Finger,
    Continuous,
}

impl AxisSource {
    /// True for touchpad and continuous axis sources that carry pixel deltas
    /// suitable for kinetic scrolling.
    pub fn is_touchpad(self) -> bool {
        matches!(self, Self::Finger | Self::Continuous)
    }
}

/// Drag-and-drop action negotiated with the compositor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DragAction {
    #[default]
    None,
    Copy,
    Move,
    Ask,
}

/// Pointer input kind delivered with surface-local coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PointerKind {
    Motion,
    Enter,
    Leave,
    Press(u32),
    Release(u32),
    /// Raw wheel or legacy axis delta. Discrete notches stay stepwise and
    /// carry the unchanged logical delta.
    Axis {
        dx: f64,
        dy: f64,
    },
    /// Frame-batched smooth axis input with its Wayland source, gesture stop
    /// flag and monotonic runtime timestamp in milliseconds.
    ScrollAxis {
        dx: f64,
        dy: f64,
        source: AxisSource,
        stop: bool,
        timestamp_ms: u64,
    },
}

/// Output rotation and reflection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutputTransform {
    #[default]
    Normal,
    Rotate90,
    Rotate180,
    Rotate270,
    Flipped,
    Flipped90,
    Flipped180,
    Flipped270,
    Unknown(i32),
}

/// Current state reported for one compositor output.
#[derive(Debug, Clone, PartialEq)]
pub struct OutputInfo {
    pub id: OutputId,
    pub name: Option<String>,
    pub x: i32,
    pub y: i32,
    pub physical_width: i32,
    pub physical_height: i32,
    pub mode_width: u32,
    pub mode_height: u32,
    /// Compositor logical size from zxdg_output_v1, including transform and
    /// fractional scaling when the compositor advertises it.
    pub logical_width: Option<f64>,
    pub logical_height: Option<f64>,
    pub refresh_mhz: i32,
    pub scale: i32,
    pub transform: OutputTransform,
    pub make: Option<String>,
    pub model: Option<String>,
}

impl Default for OutputInfo {
    fn default() -> Self {
        Self {
            id: OutputId(0),
            name: None,
            x: 0,
            y: 0,
            physical_width: 0,
            physical_height: 0,
            mode_width: 0,
            mode_height: 0,
            logical_width: None,
            logical_height: None,
            refresh_mhz: 0,
            scale: 1,
            transform: OutputTransform::Normal,
            make: None,
            model: None,
        }
    }
}

/// Lifecycle change carried by an output event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutputChange {
    Added,
    #[default]
    Updated,
    Removed,
}

/// Output geometry, mode, scale or lifecycle change.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OutputEvent {
    pub output: OutputInfo,
    pub change: OutputChange,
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
    Focus {
        window: WindowId,
        focused: bool,
    },
    Pointer {
        window: WindowId,
        kind: PointerKind,
        source: InputSource,
        x: f64,
        y: f64,
        modifiers: KeyModifiers,
        serial: Option<u32>,
    },
    DndEnter {
        window: WindowId,
        x: f64,
        y: f64,
        accepts_uri_list: bool,
    },
    DndMotion {
        window: WindowId,
        x: f64,
        y: f64,
    },
    DndLeave {
        window: WindowId,
    },
    DndDrop {
        window: WindowId,
        x: f64,
        y: f64,
        paths: Vec<String>,
        action: DragAction,
    },
    DragSourceFinished {
        window: WindowId,
        action: DragAction,
        dropped: bool,
    },
    Touch {
        window: WindowId,
        phase: TouchPhase,
        id: i32,
        x: f64,
        y: f64,
    },
    Key {
        window: WindowId,
        keycode: u32,
        keysym: Option<u32>,
        utf8: Option<String>,
        pressed: bool,
        modifiers: KeyModifiers,
    },
}

/// Reply channel for one IPC request handled on the app event loop.
#[derive(Debug, Clone)]
pub struct CommandResponder {
    sender: Sender<Response>,
    request_id: u64,
}

impl CommandResponder {
    pub(crate) fn new(sender: Sender<Response>, request_id: u64) -> Self {
        Self { sender, request_id }
    }

    /// Correlation id of the request this responder answers.
    pub fn request_id(&self) -> u64 {
        self.request_id
    }

    /// Send the command reply to the waiting connection thread.
    pub fn respond(self, response: Response) -> bool {
        self.sender.send(response).is_ok()
    }

    /// Send a reply correlated with the original request id.
    pub fn respond_reply(self, reply: tinshell_ipc::Reply) -> bool {
        let id = self.request_id;
        self.respond(Response::new(id, reply))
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
    Output(OutputEvent),
    Window(WindowEvent),
    Ipc(IpcRequest),
}
