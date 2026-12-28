//! Calloop-backed runtime with timers, service channels, IPC and Wayland
//! window hosting.

use std::cell::RefCell;
use std::collections::HashMap;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use cairo::ImageSurface;
use calloop::channel::{Sender, channel};
use calloop::generic::Generic;
use calloop::ping::{Ping, make_ping};
use calloop::timer::{TimeoutAction, Timer};
use calloop::{EventLoop, Interest, LoopHandle, LoopSignal, Mode, PostAction, RegistrationToken};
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

/// Process-wide monotonic start instant. Host Wayland event timestamps and
/// each app service loop must use one clock so deadlines compare directly.
fn process_start() -> Instant {
    static START: OnceLock<Instant> = OnceLock::new();
    *START.get_or_init(Instant::now)
}

fn process_now_ms() -> u64 {
    process_start()
        .elapsed()
        .as_millis()
        .min(u128::from(u64::MAX)) as u64
}

/// The event loop's shared data. Wayland dispatch, timers and channels push
/// high-level events into `events`; apps read them from [`Runtime::poll`].
pub(crate) struct LoopData {
    pub(crate) events: Rc<RefCell<Vec<RuntimeEvent>>>,
    pub(crate) host: Rc<RefCell<HostShared>>,
    pub(crate) sender: Sender<RuntimeEvent>,
}

impl LoopData {
    pub(crate) fn now_ms(&self) -> u64 {
        process_now_ms()
    }
}

/// Cloneable handle for posting events into a running runtime.
#[derive(Clone)]
pub struct RuntimeHandle {
    sender: Sender<RuntimeEvent>,
    pending: Arc<AtomicUsize>,
}

/// Cloneable eventfd wake handle for a running runtime.
#[derive(Clone, Debug)]
pub struct RuntimeWake {
    ping: Ping,
}

impl RuntimeWake {
    /// Wake the event loop from any thread or callback.
    pub fn wake(&self) {
        self.ping.ping();
    }

    /// Wrap this handle as a thread-safe notifier callback.
    pub fn notifier(&self) -> Arc<dyn Fn() + Send + Sync> {
        let wake = self.clone();
        Arc::new(move || wake.wake())
    }
}

/// Event-loop setup handle used on the loop thread to add readiness sources.
#[derive(Clone)]
pub struct RuntimeControl {
    wake: RuntimeWake,
    loop_handle: LoopHandle<'static, LoopData>,
}

impl RuntimeControl {
    pub fn wake(&self) {
        self.wake.wake();
    }

    pub fn wake_handle(&self) -> RuntimeWake {
        self.wake.clone()
    }

    pub fn notifier(&self) -> Arc<dyn Fn() + Send + Sync> {
        self.wake.notifier()
    }

    /// Register a readable socket with the loop so incoming bytes wake its wait.
    pub fn watch_readable(&self, stream: UnixStream) -> Result<RuntimeFdWatch, RuntimeError> {
        let source = Generic::new(stream, Interest::READ, Mode::Level);
        let token = self
            .loop_handle
            .insert_source(source, |_, _, _| Ok(PostAction::Continue))
            .map_err(|error| RuntimeError::Source(error.to_string()))?;
        Ok(RuntimeFdWatch {
            handle: self.loop_handle.clone(),
            token,
        })
    }
}

/// Registration of a readable socket source. Dropping it removes the source.
pub struct RuntimeFdWatch {
    handle: LoopHandle<'static, LoopData>,
    token: RegistrationToken,
}

impl Drop for RuntimeFdWatch {
    fn drop(&mut self) {
        self.handle.remove(self.token);
    }
}

impl RuntimeHandle {
    /// Post one event to the runtime loop.
    pub fn post(&self, event: RuntimeEvent) -> bool {
        post_event(&self.sender, &self.pending, event)
    }
}

fn post_event(sender: &Sender<RuntimeEvent>, pending: &AtomicUsize, event: RuntimeEvent) -> bool {
    pending.fetch_add(1, Ordering::AcqRel);
    if sender.send(event).is_ok() {
        true
    } else {
        pending.fetch_sub(1, Ordering::AcqRel);
        false
    }
}

/// The shared app event loop and window host.
pub struct Runtime {
    event_loop: EventLoop<'static, LoopData>,
    loop_handle: LoopHandle<'static, LoopData>,
    signal: LoopSignal,
    sender: Sender<RuntimeEvent>,
    wake: RuntimeWake,
    events: Rc<RefCell<Vec<RuntimeEvent>>>,
    host: Rc<RefCell<HostShared>>,
    loop_data: LoopData,
    queue_handle: Option<QueueHandle<LoopData>>,
    connection: Option<Connection>,
    pending_posts: Arc<AtomicUsize>,
    external_sources: bool,
    shm_dir: PathBuf,
    socket_path: Option<PathBuf>,
    timers: Rc<RefCell<HashMap<u64, RegistrationToken>>>,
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
        let pending_posts = Arc::new(AtomicUsize::new(0));
        let channel_pending = Arc::clone(&pending_posts);
        loop_handle
            .insert_source(channel_source, move |event, _, data: &mut LoopData| {
                if let calloop::channel::Event::Msg(msg) = event {
                    channel_pending.fetch_sub(1, Ordering::AcqRel);
                    let _ = &events_for_channel;
                    data.events.borrow_mut().push(msg);
                }
            })
            .map_err(|error| RuntimeError::Source(error.to_string()))?;
        let (ping, ping_source) = make_ping().map_err(RuntimeError::Io)?;
        loop_handle
            .insert_source(ping_source, |(), &mut (), _data: &mut LoopData| {})
            .map_err(|error| RuntimeError::Source(error.to_string()))?;
        let wake = RuntimeWake { ping };
        let shm_dir = std::env::temp_dir().join(format!("v2-shm-{}", std::process::id()));
        let loop_data = LoopData {
            events: Rc::clone(&events),
            host: Rc::clone(&host),
            sender: sender.clone(),
        };
        Ok(Self {
            event_loop,
            loop_handle,
            signal,
            sender,
            events,
            host,
            loop_data,
            wake,
            queue_handle: None,
            connection: None,
            pending_posts,
            external_sources: false,
            shm_dir,
            socket_path: None,
            timers: Rc::new(RefCell::new(HashMap::new())),
            running: true,
        })
    }

    /// Handle used to post events from another thread or callback.
    pub fn handle(&self) -> RuntimeHandle {
        RuntimeHandle {
            sender: self.sender.clone(),
            pending: Arc::clone(&self.pending_posts),
        }
    }

    /// Eventfd wake handle for the loop wait.
    pub fn wake_handle(&self) -> RuntimeWake {
        self.wake.clone()
    }

    /// Setup handle for registering readiness sources on the loop thread.
    pub fn control(&self) -> RuntimeControl {
        RuntimeControl {
            wake: self.wake.clone(),
            loop_handle: self.loop_handle.clone(),
        }
    }

    /// Directory for transient wl_shm backing files. Tests point this at a
    /// scratch directory and clean it up.
    pub fn set_shm_dir(&mut self, dir: impl Into<PathBuf>) {
        self.shm_dir = dir.into();
    }

    /// Post one event directly into the loop.
    pub fn post(&self, event: RuntimeEvent) -> bool {
        post_event(&self.sender, &self.pending_posts, event)
    }

    /// Monotonic milliseconds shared by every runtime in this process.
    pub fn now_ms(&self) -> u64 {
        process_now_ms()
    }

    /// Schedule a one-shot timer event after `delay`. A timer already pending
    /// under the same id is cancelled first.
    pub fn schedule_timer(&mut self, id: u64, delay: Duration) -> Result<(), RuntimeError> {
        self.cancel_timer(id);
        let timer = Timer::from_duration(delay);
        let timers = Rc::clone(&self.timers);
        let token = self
            .loop_handle
            .insert_source(
                timer,
                move |_deadline: Instant, _meta: &mut (), data: &mut LoopData| {
                    timers.borrow_mut().remove(&id);
                    data.events.borrow_mut().push(RuntimeEvent::Timer(id));
                    TimeoutAction::Drop
                },
            )
            .map_err(|error| RuntimeError::Source(error.to_string()))?;
        self.timers.borrow_mut().insert(id, token);
        Ok(())
    }

    /// Cancel a pending timer by id. Returns false when no timer is pending.
    pub fn cancel_timer(&mut self, id: u64) -> bool {
        let Some(token) = self.timers.borrow_mut().remove(&id) else {
            return false;
        };
        self.loop_handle.remove(token);
        true
    }

    /// Current output state reported by the compositor, in bind order.
    pub fn outputs(&self) -> Vec<crate::event::OutputInfo> {
        host::outputs(&self.host.borrow())
    }

    pub fn outputs_revision(&self) -> u64 {
        self.host.borrow().output_revision
    }

    /// Drain pending events after waiting up to `timeout` for a source. Key
    /// repeat deadlines shorten the wait and emit due repeats before draining.
    pub fn poll(&mut self, timeout: Option<Duration>) -> Result<Vec<RuntimeEvent>, RuntimeError> {
        let mut timeout = timeout;
        if timeout != Some(Duration::ZERO) && host::has_active_key_repeat(&self.host.borrow()) {
            let now = Instant::now();
            if let Some(wait) = host::key_repeat_wait(&self.host.borrow(), now) {
                timeout = Some(timeout.map_or(wait, |requested| requested.min(wait)));
            }
        }
        // A zero-timeout service poll has no source to drain when nothing was
        // posted and no timer or external source is attached. Skipping the
        // dispatch avoids an epoll and timerfd round trip per service per tick.
        let idle_zero = timeout == Some(Duration::ZERO)
            && !self.external_sources
            && self.pending_posts.load(Ordering::Acquire) == 0
            && self.timers.borrow().is_empty()
            && !host::has_active_key_repeat(&self.host.borrow());
        if idle_zero && self.events.borrow().is_empty() {
            return Ok(Vec::new());
        }
        if !idle_zero {
            self.event_loop
                .dispatch(timeout, &mut self.loop_data)
                .map_err(|error| RuntimeError::Loop(error.to_string()))?;
        }
        let now = Instant::now();
        {
            let mut events = self.events.borrow_mut();
            host::emit_due_key_repeats(&mut events, &mut self.host.borrow_mut(), now);
        }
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
        self.attach_wayland(connection)
    }

    #[cfg(test)]
    pub(crate) fn connect_wayland_with_connection(
        &mut self,
        connection: Connection,
    ) -> Result<(), RuntimeError> {
        if self.connection.is_some() {
            return Ok(());
        }
        self.attach_wayland(connection)
    }

    fn attach_wayland(&mut self, connection: Connection) -> Result<(), RuntimeError> {
        let (qh, shared, mut queue) = host::bind_globals(&connection)?;
        *self.host.borrow_mut() = shared;
        self.connection = Some(connection.clone());
        self.queue_handle = Some(qh);
        queue
            .roundtrip(&mut self.loop_data)
            .map_err(|error| RuntimeError::Connect(error.to_string()))?;
        WaylandSource::new(connection, queue)
            .insert(self.loop_handle.clone())
            .map_err(|error| RuntimeError::Source(error.to_string()))?;
        self.external_sources = true;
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
        self.external_sources = true;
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
        host::surface::present(&mut shared, qh, &self.shm_dir, window, surface)
    }

    /// Commit the next present even when its pixels match the previous frame.
    pub fn force_next_frame(&mut self, window: WindowId) -> Result<(), HostError> {
        let mut shared = self.host.borrow_mut();
        host::force_next_frame(&mut shared, window)
    }

    /// True while a layer resize waits for the compositor configure.
    pub(crate) fn size_pending(&self, window: WindowId) -> bool {
        let shared = self.host.borrow();
        host::window_size_pending(&shared, window)
    }

    /// Request a pointer cursor role while the pointer is over a window.
    pub fn set_pointer_cursor(
        &mut self,
        window: WindowId,
        role: tinshell_window::CursorRole,
    ) -> Result<(), HostError> {
        let mut shared = self.host.borrow_mut();
        host::set_pointer_cursor(&mut shared, window, role)
    }

    /// Start one Wayland drag-and-drop operation from `origin` with an icon
    /// surface rendered from `icon` and optional UTF-8 text payload.
    pub fn start_drag(
        &mut self,
        origin: WindowId,
        serial: u32,
        paths: &[String],
        text: Option<&str>,
        icon: &ImageSurface,
    ) -> Result<(), HostError> {
        let qh = self
            .queue_handle
            .as_ref()
            .ok_or(HostError::NotConnected)?
            .clone();
        let mut shared = self.host.borrow_mut();
        host::start_drag(
            &mut shared,
            &qh,
            &self.shm_dir,
            host::DragRequest {
                origin,
                serial,
                paths,
                text,
                icon,
            },
        )
    }

    /// Update wl_surface buffer scale for an existing window.
    pub fn set_buffer_scale(&mut self, window: WindowId, scale: i32) -> Result<(), HostError> {
        let mut shared = self.host.borrow_mut();
        host::set_buffer_scale(&mut shared, window, scale)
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

    /// Apply an in-place layer spec change to an existing window.
    pub fn update_window_spec(
        &mut self,
        window: WindowId,
        spec: &WindowSpec,
    ) -> Result<bool, HostError> {
        let qh = self
            .queue_handle
            .as_ref()
            .ok_or(HostError::NotConnected)?
            .clone();
        let mut shared = self.host.borrow_mut();
        host::update_window_spec(&mut shared, &qh, window, spec)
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
        host::surface::set_visible(&mut shared, window, visible)
    }

    /// Destroy a window and its role object.
    pub fn destroy_window(&mut self, window: WindowId) -> Result<(), HostError> {
        let mut shared = self.host.borrow_mut();
        host::surface::destroy_window(&mut shared, window)
    }

    /// Destroy the active session lock object with the destructor matching
    /// whether the compositor sent `locked`, then roundtrip so the request
    /// reaches the compositor before the client exits.
    pub fn unlock_session_lock(&mut self) -> Result<bool, RuntimeError> {
        let sent = {
            let mut shared = self.host.borrow_mut();
            host::release_session_lock(&mut shared)
        };
        if !sent {
            return Ok(false);
        }
        self.roundtrip_wayland()?;
        Ok(true)
    }

    /// Flush queued requests and wait for the compositor to process them.
    pub fn roundtrip_wayland(&self) -> Result<(), RuntimeError> {
        if let Some(connection) = &self.connection {
            connection
                .flush()
                .map_err(|error| RuntimeError::Connect(error.to_string()))?;
            connection
                .roundtrip()
                .map_err(|error| RuntimeError::Connect(error.to_string()))?;
        }
        Ok(())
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
mod tests;
