//! Calloop-backed runtime with timers, service channels, IPC and Wayland
//! window hosting.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use cairo::ImageSurface;
use calloop::channel::{Sender, channel};
use calloop::timer::{TimeoutAction, Timer};
use calloop::{EventLoop, LoopHandle, LoopSignal};
use calloop_wayland_source::WaylandSource;
use tinshell_window::{InputRegion, KeyboardInteractivity, WindowSpec};
use wayland_client::{Connection, QueueHandle};

use crate::event::{RuntimeEvent, WindowId};
use crate::host::{self, HostError, HostShared};
use crate::ipc::attach_ipc;

/// Runtime construction and loop errors.
#[derive(Debug, thiserror::Error)]
pub enum RuntimeError {
    #[error("event loop failed: {0}")]
    Loop(String),
    #[error("event source failed: {0}")]
    Source(String),
    #[error("wayland connection failed: {0}")]
    Connect(String),
    #[error(transparent)]
    Host(#[from] HostError),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// The event loop's shared data. Wayland dispatch, timers and channels push
/// high-level events into `events`; apps read them from [`Runtime::poll`].
pub(crate) struct LoopData {
    pub(crate) events: Rc<RefCell<Vec<RuntimeEvent>>>,
    pub(crate) host: Rc<RefCell<HostShared>>,
    pub(crate) sender: Sender<RuntimeEvent>,
}

/// Cloneable handle for posting events into a running runtime.
#[derive(Clone)]
pub struct RuntimeHandle {
    sender: Sender<RuntimeEvent>,
}

impl RuntimeHandle {
    /// Post one event to the runtime loop.
    pub fn post(&self, event: RuntimeEvent) -> bool {
        self.sender.send(event).is_ok()
    }
}

/// The shared app event loop and window host.
pub struct Runtime {
    event_loop: EventLoop<'static, LoopData>,
    loop_handle: LoopHandle<'static, LoopData>,
    signal: LoopSignal,
    sender: Sender<RuntimeEvent>,
    events: Rc<RefCell<Vec<RuntimeEvent>>>,
    host: Rc<RefCell<HostShared>>,
    queue_handle: Option<QueueHandle<LoopData>>,
    connection: Option<Connection>,
    shm_dir: PathBuf,
    socket_path: Option<PathBuf>,
    running: bool,
}

impl Runtime {
    /// Create a runtime without a Wayland connection. Tests and headless
    /// rendering use this mode; `connect_wayland` attaches the host.
    pub fn new() -> Result<Self, RuntimeError> {
        let event_loop: EventLoop<'static, LoopData> =
            EventLoop::try_new().map_err(|error| RuntimeError::Loop(error.to_string()))?;
        let loop_handle = event_loop.handle();
        let signal = event_loop.get_signal();
        let events = Rc::new(RefCell::new(Vec::new()));
        let host = Rc::new(RefCell::new(HostShared::default()));
        let (sender, channel_source) = channel::<RuntimeEvent>();
        let events_for_channel = Rc::clone(&events);
        loop_handle
            .insert_source(channel_source, move |event, _, data: &mut LoopData| {
                if let calloop::channel::Event::Msg(msg) = event {
                    let _ = &events_for_channel;
                    data.events.borrow_mut().push(msg);
                }
            })
            .map_err(|error| RuntimeError::Source(error.to_string()))?;
        let shm_dir = std::env::temp_dir().join(format!("v2-shm-{}", std::process::id()));
        Ok(Self {
            event_loop,
            loop_handle,
            signal,
            sender,
            events,
            host,
            queue_handle: None,
            connection: None,
            shm_dir,
            socket_path: None,
            running: true,
        })
    }

    /// Handle used to post events from another thread or callback.
    pub fn handle(&self) -> RuntimeHandle {
        RuntimeHandle {
            sender: self.sender.clone(),
        }
    }

    /// Directory for transient wl_shm backing files. Tests point this at a
    /// scratch directory and clean it up.
    pub fn set_shm_dir(&mut self, dir: impl Into<PathBuf>) {
        self.shm_dir = dir.into();
    }

    /// Post one event directly into the loop.
    pub fn post(&self, event: RuntimeEvent) -> bool {
        self.sender.send(event).is_ok()
    }

    /// Schedule a one-shot timer event after `delay`.
    pub fn schedule_timer(&mut self, id: u64, delay: Duration) -> Result<(), RuntimeError> {
        let timer = Timer::from_duration(delay);
        self.loop_handle
            .insert_source(
                timer,
                move |_deadline: Instant, _meta: &mut (), data: &mut LoopData| {
                    data.events.borrow_mut().push(RuntimeEvent::Timer(id));
                    TimeoutAction::Drop
                },
            )
            .map_err(|error| RuntimeError::Source(error.to_string()))?;
        Ok(())
    }

    /// Drain pending events after waiting up to `timeout` for a source.
    pub fn poll(&mut self, timeout: Option<Duration>) -> Result<Vec<RuntimeEvent>, RuntimeError> {
        let mut data = LoopData {
            events: Rc::clone(&self.events),
            host: Rc::clone(&self.host),
            sender: self.sender.clone(),
        };
        self.event_loop
            .dispatch(timeout, &mut data)
            .map_err(|error| RuntimeError::Loop(error.to_string()))?;
        let drained: Vec<RuntimeEvent> = self.events.borrow_mut().drain(..).collect();
        Ok(drained)
    }

    /// Stop the loop after the current poll completes.
    pub fn stop(&mut self) {
        self.running = false;
        self.signal.stop();
        self.signal.wakeup();
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    /// Connect to the compositor and attach the Wayland event source.
    pub fn connect_wayland(&mut self) -> Result<(), RuntimeError> {
        if self.connection.is_some() {
            return Ok(());
        }
        let connection = Connection::connect_to_env()
            .map_err(|error| RuntimeError::Connect(error.to_string()))?;
        let (qh, shared, queue) = host::bind_globals(&connection)?;
        *self.host.borrow_mut() = shared;
        self.connection = Some(connection.clone());
        self.queue_handle = Some(qh);
        WaylandSource::new(connection, queue)
            .insert(self.loop_handle.clone())
            .map_err(|error| RuntimeError::Source(error.to_string()))?;
        Ok(())
    }

    /// Bind a command IPC socket to the runtime and forward requests as
    /// [`RuntimeEvent::Ipc`].
    pub fn attach_ipc(&mut self, path: &Path) -> Result<(), RuntimeError> {
        let listener = attach_ipc(
            &self.loop_handle,
            path,
            Rc::clone(&self.events),
            self.sender.clone(),
        )?;
        drop(listener);
        self.socket_path = Some(path.to_path_buf());
        Ok(())
    }

    /// Create a layer or card window from a [`WindowSpec`].
    pub fn create_window(&mut self, spec: WindowSpec, scale: i32) -> Result<WindowId, HostError> {
        let qh = self
            .queue_handle
            .as_ref()
            .ok_or(HostError::NotConnected)?
            .clone();
        let mut shared = self.host.borrow_mut();
        host::create_window(&mut shared, &qh, spec, scale)
    }

    /// Upload and commit one rendered surface for `window`.
    pub fn present(&mut self, window: WindowId, surface: &ImageSurface) -> Result<(), HostError> {
        let qh = self.queue_handle.as_ref().ok_or(HostError::NotConnected)?;
        let mut shared = self.host.borrow_mut();
        host::present(&mut shared, qh, &self.shm_dir, window, surface)
    }

    /// Set the pointer input region for `window`.
    pub fn set_input_region(
        &mut self,
        window: WindowId,
        region: &InputRegion,
    ) -> Result<(), HostError> {
        let qh = self
            .queue_handle
            .as_ref()
            .ok_or(HostError::NotConnected)?
            .clone();
        let mut shared = self.host.borrow_mut();
        host::set_input_region(&mut shared, &qh, window, region)
    }

    /// Change keyboard interactivity on a layer window after map.
    pub fn set_keyboard_mode(
        &mut self,
        window: WindowId,
        mode: KeyboardInteractivity,
    ) -> Result<(), HostError> {
        let mut shared = self.host.borrow_mut();
        host::set_keyboard_mode(&mut shared, window, mode)
    }

    /// Map or unmap a window.
    pub fn set_visible(&mut self, window: WindowId, visible: bool) -> Result<(), HostError> {
        let mut shared = self.host.borrow_mut();
        host::set_visible(&mut shared, window, visible)
    }

    /// Destroy a window and its role object.
    pub fn destroy_window(&mut self, window: WindowId) -> Result<(), HostError> {
        let mut shared = self.host.borrow_mut();
        host::destroy_window(&mut shared, window)
    }

    /// Flush queued Wayland requests.
    pub fn flush_wayland(&self) -> Result<(), RuntimeError> {
        if let Some(connection) = &self.connection {
            connection
                .flush()
                .map_err(|error| RuntimeError::Connect(error.to_string()))?;
        }
        Ok(())
    }

    fn clear_socket(&mut self) {
        if let Some(path) = self.socket_path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.clear_socket();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::ServiceEvent;
    use serde_json::json;

    #[test]
    fn runtime_drains_posted_events_and_returns_handle() {
        let mut runtime = Runtime::new().unwrap();
        let handle = runtime.handle();
        assert!(handle.post(RuntimeEvent::Service(ServiceEvent::new(
            "dbus",
            "NetworkManager",
            json!({"ssid": "test"})
        ))));
        let events = runtime.poll(Some(Duration::ZERO)).unwrap();
        assert_eq!(events.len(), 1);
        match &events[0] {
            RuntimeEvent::Service(event) => {
                assert_eq!(event.source, "dbus");
                assert_eq!(event.topic, "NetworkManager");
            }
            _ => panic!("expected service event"),
        }
    }

    #[test]
    fn runtime_schedule_timer_delivers_event() {
        let mut runtime = Runtime::new().unwrap();
        runtime.schedule_timer(7, Duration::from_millis(1)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut fired = false;
        while Instant::now() < deadline && !fired {
            let events = runtime.poll(Some(Duration::from_millis(20))).unwrap();
            for event in events {
                if let RuntimeEvent::Timer(id) = event {
                    assert_eq!(id, 7);
                    fired = true;
                }
            }
        }
        assert!(fired);
    }

    #[test]
    fn runtime_without_wayland_reports_host_errors() {
        let mut runtime = Runtime::new().unwrap();
        assert!(matches!(
            runtime.create_window(
                WindowSpec::xdg(
                    "test",
                    "test",
                    tinshell_window::WindowSizeRules::pinned(1, 1)
                ),
                1
            ),
            Err(HostError::NotConnected)
        ));
        assert!(runtime.poll(Some(Duration::ZERO)).is_ok());
    }
}
