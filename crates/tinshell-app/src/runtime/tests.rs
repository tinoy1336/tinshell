use super::*;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::bridge::{WindowApplication, WindowBinding, WindowBridge};
use crate::event::{DragAction, OutputChange, OutputId, ServiceEvent, WindowEvent, WindowId};
use serde_json::json;
use tinshell_test_support::ShortTempDir;
use tinshell_window::{SessionLockSpec, WindowSpec};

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
fn runtime_idle_zero_poll_skips_dispatch_and_keeps_posts_delivered() {
    let mut runtime = Runtime::new().unwrap();
    assert!(runtime.poll(Some(Duration::ZERO)).unwrap().is_empty());
    assert_eq!(runtime.pending_posts.load(Ordering::Acquire), 0);
    let handle = runtime.handle();
    assert!(handle.post(RuntimeEvent::Service(ServiceEvent::new(
        "test",
        "idle",
        json!(1)
    ))));
    assert_eq!(runtime.pending_posts.load(Ordering::Acquire), 1);
    let events = runtime.poll(Some(Duration::ZERO)).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(runtime.pending_posts.load(Ordering::Acquire), 0);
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
fn runtime_poll_without_work_waits_for_timeout() {
    let mut runtime = Runtime::new().unwrap();
    let sockets = ShortTempDir::new("runtime-idle");
    runtime.attach_ipc(&sockets.join("ipc.sock")).unwrap();
    let _ = runtime.poll(Some(Duration::ZERO)).unwrap();
    let started = Instant::now();
    let events = runtime.poll(Some(Duration::from_millis(30))).unwrap();
    assert!(events.is_empty());
    assert!(started.elapsed() >= Duration::from_millis(20));
    drop(runtime);
}

#[test]
fn runtime_wake_handle_unblocks_indefinite_poll() {
    let mut runtime = Runtime::new().unwrap();
    let wake = runtime.wake_handle();
    let started = Instant::now();
    let ping_thread = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(40));
        wake.wake();
    });
    let events = runtime.poll(None).unwrap();
    assert!(events.is_empty());
    assert!(started.elapsed() >= Duration::from_millis(20));
    assert!(started.elapsed() < Duration::from_secs(2));
    ping_thread.join().unwrap();
}

#[test]
fn runtime_fd_watch_unblocks_indefinite_poll_on_readable_socket() {
    let mut runtime = Runtime::new().unwrap();
    let control = runtime.control();
    let (left, right) = UnixStream::pair().unwrap();
    let watch = control.watch_readable(left.try_clone().unwrap()).unwrap();
    let started = Instant::now();
    let writer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(40));
        (&right).write_all(b"x").unwrap();
        right
    });
    let events = runtime.poll(None).unwrap();
    assert!(events.is_empty());
    assert!(started.elapsed() >= Duration::from_millis(20));
    assert!(started.elapsed() < Duration::from_secs(2));
    drop(watch);
    let _right = writer.join().unwrap();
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
    assert!(matches!(
        runtime.set_buffer_scale(crate::event::WindowId(1), 2),
        Err(HostError::UnknownWindow(_))
    ));
    assert!(runtime.poll(Some(Duration::ZERO)).is_ok());
}

#[test]
fn key_repeat_shortens_poll_and_emits_repeated_presses() {
    let mut runtime = Runtime::new().unwrap();
    let window = WindowId(7);
    let now = Instant::now();
    {
        let mut shared = runtime.host.borrow_mut();
        host::arm_test_repeat(&mut shared, window, 14, 0xff08, 20, 20, now);
    }
    let started = Instant::now();
    let events = runtime.poll(Some(Duration::from_secs(2))).unwrap();
    assert!(started.elapsed() < Duration::from_millis(500));
    let repeat = events
        .iter()
        .find_map(|event| match event {
            RuntimeEvent::Window(WindowEvent::Key {
                window: w,
                keycode,
                keysym,
                pressed: true,
                ..
            }) => (*w == window && *keycode == 14).then_some(*keysym),
            _ => None,
        })
        .expect("repeat key event");
    assert_eq!(repeat, Some(0xff08));
}

#[test]
fn cancelled_timer_never_fires_and_clock_advances() {
    let mut runtime = Runtime::new().unwrap();
    runtime.schedule_timer(9, Duration::from_millis(5)).unwrap();
    assert!(runtime.cancel_timer(9));
    assert!(!runtime.cancel_timer(9));
    let events = runtime.poll(Some(Duration::from_millis(30))).unwrap();
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, RuntimeEvent::Timer(_)))
    );
    let first = runtime.now_ms();
    std::thread::sleep(Duration::from_millis(5));
    assert!(runtime.now_ms() >= first);
}

#[test]
fn separate_runtimes_share_one_process_monotonic_clock() {
    let first = Runtime::new().unwrap();
    std::thread::sleep(Duration::from_millis(25));
    let second = Runtime::new().unwrap();
    let first_now = first.now_ms();
    let second_now = second.now_ms();
    assert!(
        second_now >= first_now && second_now - first_now < 5,
        "runtime clocks diverged: first={first_now} second={second_now}"
    );
    let loop_now = second.loop_data.now_ms();
    assert!(
        loop_now >= second_now && loop_now - second_now < 5,
        "host loop clock diverged: second={second_now} loop={loop_now}"
    );
    let host_event_ts = loop_now;
    let flick_deadline = host_event_ts + 16;
    let wait = flick_deadline.saturating_sub(first.now_ms());
    assert!(
        wait <= 25,
        "late-mounted app runtime delayed flick deadline by {wait}ms"
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FakeObject {
    Display,
    Registry,
    Compositor,
    Shm,
    ShmPool,
    Buffer,
    Region,
    LayerShell,
    WmBase,
    Output,
    SessionLockManager,
    SessionLock,
    LockSurface,
    Surface,
    Callback,
    Seat,
    DataDeviceManager,
    DataSource,
    DataDevice,
    DataOffer,
    Unknown,
}

#[derive(Default)]
struct FakeSurface {
    lock: Option<u32>,
    pending_attach: Option<u32>,
    attach_dirty: bool,
    attached: Option<u32>,
    pending_scale: Option<i32>,
    scale: i32,
}

struct FakeLockSurface {
    serial: u32,
    acked: bool,
}

#[derive(Default)]
struct FakeAssertions {
    output_objects: Vec<u32>,
    bound_output_names: Vec<u32>,
    lock_surfaces: usize,
    lock_destroy_requests: usize,
    lock_unlock_requests: usize,
    lock_output: Option<u32>,
    lock_outputs: Vec<u32>,
    released_outputs: Vec<u32>,
    null_buffer_commits: usize,
    commit_before_ack: usize,
    invalid_acks: usize,
    acked: bool,
    committed_buffers: Vec<(i32, i32, i32)>,
    scale_requests: Vec<i32>,
    surfaces_created: Vec<u32>,
    surface_destroys: Vec<u32>,
    surface_commits: Vec<(u32, Option<u32>, i32)>,
    data_devices: Vec<u32>,
    data_sources: Vec<u32>,
    source_offers: Vec<(u32, String)>,
    source_actions: Vec<(u32, u32)>,
    source_destroys: Vec<u32>,
    start_drags: Vec<(u32, u32, u32, u32)>,
    wire_order: Vec<(&'static str, u32)>,
    offer_log: Vec<(u32, &'static str)>,
    offer_accepts: Vec<(u32, Option<String>)>,
    offer_actions: Vec<(u32, u32, u32)>,
    offer_receives: Vec<(u32, String)>,
}

#[derive(Clone)]
struct FakeOutputSpec {
    model: String,
    width: i32,
    height: i32,
    scale: i32,
}

impl Default for FakeOutputSpec {
    fn default() -> Self {
        Self {
            model: "Output".into(),
            width: 80,
            height: 40,
            scale: 2,
        }
    }
}

enum FakeCommand {
    AddOutput {
        name: u32,
        spec: FakeOutputSpec,
    },
    RemoveOutput {
        name: u32,
    },
    SendEvent {
        object: u32,
        opcode: u16,
        payload: Vec<u8>,
    },
    AddObject {
        id: u32,
        kind: FakeObject,
    },
}

struct FakeServerShared {
    assertions: Mutex<FakeAssertions>,
    commands: Mutex<Vec<FakeCommand>>,
    stop: AtomicBool,
}

fn payload_u32(payload: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(payload[offset..offset + 4].try_into().unwrap())
}

fn payload_i32(payload: &[u8], offset: usize) -> i32 {
    i32::from_le_bytes(payload[offset..offset + 4].try_into().unwrap())
}

fn payload_string(payload: &[u8], offset: &mut usize) -> String {
    let len = payload_u32(payload, *offset) as usize;
    *offset += 4;
    let end = (*offset + len).min(payload.len());
    let text = String::from_utf8_lossy(&payload[*offset..end])
        .trim_end_matches('\0')
        .to_string();
    *offset += (len + 3) & !3;
    text
}

fn push_string(buffer: &mut Vec<u8>, text: &str) {
    let bytes = text.as_bytes();
    buffer.extend(((bytes.len() + 1) as u32).to_le_bytes());
    buffer.extend(bytes);
    buffer.push(0);
    while !buffer.len().is_multiple_of(4) {
        buffer.push(0);
    }
}

struct FakeServer {
    stream: UnixStream,
    shared: Arc<FakeServerShared>,
    pending: Vec<u8>,
    finish_before_locked: bool,
    objects: HashMap<u32, FakeObject>,
    surfaces: HashMap<u32, FakeSurface>,
    locks: HashMap<u32, FakeLockSurface>,
    buffers: HashMap<u32, (i32, i32)>,
    output_specs: HashMap<u32, FakeOutputSpec>,
    registry: Option<u32>,
}

impl FakeServer {
    fn start(stream: UnixStream) -> (Arc<FakeServerShared>, std::thread::JoinHandle<()>) {
        Self::start_with_outputs(stream, vec![(6, FakeOutputSpec::default())])
    }

    fn start_finished_without_locked(
        stream: UnixStream,
    ) -> (Arc<FakeServerShared>, std::thread::JoinHandle<()>) {
        Self::start_with_options(stream, vec![(6, FakeOutputSpec::default())], true)
    }

    fn start_with_outputs(
        stream: UnixStream,
        outputs: Vec<(u32, FakeOutputSpec)>,
    ) -> (Arc<FakeServerShared>, std::thread::JoinHandle<()>) {
        Self::start_with_options(stream, outputs, false)
    }

    fn start_with_options(
        stream: UnixStream,
        outputs: Vec<(u32, FakeOutputSpec)>,
        finish_before_locked: bool,
    ) -> (Arc<FakeServerShared>, std::thread::JoinHandle<()>) {
        let shared = Arc::new(FakeServerShared {
            assertions: Mutex::new(FakeAssertions::default()),
            commands: Mutex::new(Vec::new()),
            stop: AtomicBool::new(false),
        });
        let server_shared = Arc::clone(&shared);
        let handle = std::thread::spawn(move || {
            let _ = stream.set_read_timeout(Some(Duration::from_millis(50)));
            let mut objects = HashMap::new();
            objects.insert(1, FakeObject::Display);
            let mut server = FakeServer {
                stream,
                shared: server_shared,
                pending: Vec::new(),
                finish_before_locked,
                objects,
                surfaces: HashMap::new(),
                locks: HashMap::new(),
                buffers: HashMap::new(),
                output_specs: outputs.into_iter().collect(),
                registry: None,
            };
            server.run();
        });
        (shared, handle)
    }

    fn process_commands(&mut self) {
        let commands = std::mem::take(&mut *self.shared.commands.lock().unwrap());
        for command in commands {
            match command {
                FakeCommand::AddOutput { name, spec } => {
                    self.output_specs.insert(name, spec);
                    if let Some(registry) = self.registry {
                        let mut payload = Vec::new();
                        payload.extend(name.to_le_bytes());
                        push_string(&mut payload, "wl_output");
                        payload.extend(4u32.to_le_bytes());
                        self.send(registry, 0, &payload);
                    }
                }
                FakeCommand::RemoveOutput { name } => {
                    self.output_specs.remove(&name);
                    if let Some(registry) = self.registry {
                        self.send(registry, 1, &name.to_le_bytes());
                    }
                }
                FakeCommand::SendEvent {
                    object,
                    opcode,
                    payload,
                } => self.send(object, opcode, &payload),
                FakeCommand::AddObject { id, kind } => {
                    self.objects.insert(id, kind);
                }
            }
        }
    }

    fn run(&mut self) {
        let mut buffer = [0u8; 4096];
        loop {
            if self.shared.stop.load(Ordering::Acquire) {
                break;
            }
            self.process_commands();
            match self.stream.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    self.pending.extend_from_slice(&buffer[..count]);
                    self.process_pending();
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
    }

    fn process_pending(&mut self) {
        while self.pending.len() >= 8 {
            let object = u32::from_le_bytes(self.pending[0..4].try_into().unwrap());
            let word = u32::from_le_bytes(self.pending[4..8].try_into().unwrap());
            let size = (word >> 16) as usize;
            let opcode = (word & 0xffff) as usize;
            if size < 8 || !size.is_multiple_of(4) || self.pending.len() < size {
                break;
            }
            let payload = self.pending[8..size].to_vec();
            self.pending.drain(..size);
            self.dispatch(object, opcode, &payload);
        }
    }

    fn send(&mut self, object: u32, opcode: u16, payload: &[u8]) {
        let size = 8 + payload.len();
        let mut message = Vec::with_capacity(size);
        message.extend(object.to_le_bytes());
        let word = ((size as u32) << 16) | u32::from(opcode);
        message.extend(word.to_le_bytes());
        message.extend_from_slice(payload);
        let _ = self.stream.write_all(&message);
    }

    fn send_globals(&mut self, registry: u32) {
        self.registry = Some(registry);
        let globals = [
            (1u32, "wl_compositor", 4u32),
            (2, "wl_shm", 1),
            (3, "zwlr_layer_shell_v1", 3),
            (4, "xdg_wm_base", 1),
            (5, "ext_session_lock_manager_v1", 1),
            (12, "wl_seat", 7),
            (13, "wl_data_device_manager", 3),
        ];
        for (name, interface, version) in globals {
            let mut payload = Vec::new();
            payload.extend(name.to_le_bytes());
            push_string(&mut payload, interface);
            payload.extend(version.to_le_bytes());
            self.send(registry, 0, &payload);
        }
        let mut output_names: Vec<u32> = self.output_specs.keys().copied().collect();
        output_names.sort();
        for name in output_names {
            let mut payload = Vec::new();
            payload.extend(name.to_le_bytes());
            push_string(&mut payload, "wl_output");
            payload.extend(4u32.to_le_bytes());
            self.send(registry, 0, &payload);
        }
    }

    fn send_output_events(&mut self, output: u32, spec: &FakeOutputSpec) {
        let mut geometry = Vec::new();
        for value in [0i32, 0, 0, 0, 0] {
            geometry.extend(value.to_le_bytes());
        }
        push_string(&mut geometry, "Fake");
        push_string(&mut geometry, &spec.model);
        geometry.extend(0i32.to_le_bytes());
        self.send(output, 0, &geometry);

        let mut mode = Vec::new();
        mode.extend(0u32.to_le_bytes());
        mode.extend(spec.width.to_le_bytes());
        mode.extend(spec.height.to_le_bytes());
        mode.extend(60000i32.to_le_bytes());
        self.send(output, 1, &mode);

        self.send(output, 3, &spec.scale.to_le_bytes());
        self.send(output, 2, &[]);
    }

    fn dispatch(&mut self, object: u32, opcode: usize, payload: &[u8]) {
        let kind = self
            .objects
            .get(&object)
            .copied()
            .unwrap_or(FakeObject::Unknown);
        match kind {
            FakeObject::Display => match opcode {
                0 => {
                    let callback = payload_u32(payload, 0);
                    self.objects.insert(callback, FakeObject::Callback);
                    self.send(callback, 0, &1u32.to_le_bytes());
                }
                1 => {
                    let registry = payload_u32(payload, 0);
                    self.objects.insert(registry, FakeObject::Registry);
                    self.send_globals(registry);
                }
                _ => {}
            },
            FakeObject::Registry => match opcode {
                0 => {
                    let global_name = payload_u32(payload, 0);
                    let mut offset = 4;
                    let interface = payload_string(payload, &mut offset);
                    offset += 4;
                    let new_id = payload_u32(payload, offset);
                    let kind = match interface.as_str() {
                        "wl_compositor" => FakeObject::Compositor,
                        "wl_shm" => FakeObject::Shm,
                        "zwlr_layer_shell_v1" => FakeObject::LayerShell,
                        "xdg_wm_base" => FakeObject::WmBase,
                        "ext_session_lock_manager_v1" => FakeObject::SessionLockManager,
                        "wl_seat" => FakeObject::Seat,
                        "wl_data_device_manager" => FakeObject::DataDeviceManager,
                        "wl_output" => FakeObject::Output,
                        _ => FakeObject::Unknown,
                    };
                    self.objects.insert(new_id, kind);
                    if kind == FakeObject::Output {
                        {
                            let mut assertions = self.shared.assertions.lock().unwrap();
                            assertions.output_objects.push(new_id);
                            assertions.bound_output_names.push(global_name);
                        }
                        let spec = self
                            .output_specs
                            .get(&global_name)
                            .cloned()
                            .unwrap_or_default();
                        self.send_output_events(new_id, &spec);
                    }
                }
                1 => {
                    self.objects.remove(&object);
                }
                _ => {}
            },
            FakeObject::Compositor => match opcode {
                0 => {
                    let surface = payload_u32(payload, 0);
                    self.objects.insert(surface, FakeObject::Surface);
                    self.surfaces.insert(surface, FakeSurface::default());
                    self.shared
                        .assertions
                        .lock()
                        .unwrap()
                        .surfaces_created
                        .push(surface);
                }
                1 => {
                    let region = payload_u32(payload, 0);
                    self.objects.insert(region, FakeObject::Region);
                }
                _ => {}
            },
            FakeObject::Surface => self.surface_request(object, opcode, payload),
            FakeObject::Shm if opcode == 0 => {
                let pool = payload_u32(payload, 0);
                self.objects.insert(pool, FakeObject::ShmPool);
            }
            FakeObject::ShmPool => match opcode {
                0 => {
                    let buffer = payload_u32(payload, 0);
                    let width = payload_i32(payload, 8);
                    let height = payload_i32(payload, 12);
                    self.buffers.insert(buffer, (width, height));
                    self.objects.insert(buffer, FakeObject::Buffer);
                }
                1 => {
                    self.objects.remove(&object);
                }
                _ => {}
            },
            FakeObject::Buffer if opcode == 0 => {
                self.objects.remove(&object);
                self.buffers.remove(&object);
            }
            FakeObject::Output if opcode == 0 => {
                self.objects.remove(&object);
                self.shared
                    .assertions
                    .lock()
                    .unwrap()
                    .released_outputs
                    .push(object);
            }
            FakeObject::Seat => {
                let child = payload_u32(payload, 0);
                self.objects.insert(child, FakeObject::Unknown);
            }
            FakeObject::DataDeviceManager => match opcode {
                0 => {
                    let source = payload_u32(payload, 0);
                    self.objects.insert(source, FakeObject::DataSource);
                    self.shared
                        .assertions
                        .lock()
                        .unwrap()
                        .data_sources
                        .push(source);
                }
                1 => {
                    let device = payload_u32(payload, 0);
                    self.objects.insert(device, FakeObject::DataDevice);
                    self.shared
                        .assertions
                        .lock()
                        .unwrap()
                        .data_devices
                        .push(device);
                }
                _ => {}
            },
            FakeObject::DataSource => match opcode {
                0 => {
                    let mut offset = 0;
                    let mime = payload_string(payload, &mut offset);
                    self.shared
                        .assertions
                        .lock()
                        .unwrap()
                        .source_offers
                        .push((object, mime));
                }
                1 => {
                    self.objects.remove(&object);
                    self.shared
                        .assertions
                        .lock()
                        .unwrap()
                        .source_destroys
                        .push(object);
                }
                2 => {
                    let actions = payload_u32(payload, 0);
                    self.shared
                        .assertions
                        .lock()
                        .unwrap()
                        .source_actions
                        .push((object, actions));
                }
                _ => {}
            },
            FakeObject::DataDevice => match opcode {
                0 => {
                    let source = payload_u32(payload, 0);
                    let origin = payload_u32(payload, 4);
                    let icon = payload_u32(payload, 8);
                    let serial = payload_u32(payload, 12);
                    let mut assertions = self.shared.assertions.lock().unwrap();
                    assertions.wire_order.push(("start_drag", icon));
                    assertions.start_drags.push((source, origin, icon, serial));
                }
                1 => {}
                2 => {
                    self.objects.remove(&object);
                }
                _ => {}
            },
            FakeObject::DataOffer => match opcode {
                0 => {
                    let mut offset = 4;
                    let mime = payload_string(payload, &mut offset);
                    let mime = (!mime.is_empty()).then_some(mime);
                    let mut assertions = self.shared.assertions.lock().unwrap();
                    assertions.offer_log.push((object, "accept"));
                    assertions.offer_accepts.push((object, mime));
                }
                1 => {
                    let mut offset = 0;
                    let mime = payload_string(payload, &mut offset);
                    let mut assertions = self.shared.assertions.lock().unwrap();
                    assertions.offer_log.push((object, "receive"));
                    assertions.offer_receives.push((object, mime));
                }
                2 => {
                    self.objects.remove(&object);
                    let mut assertions = self.shared.assertions.lock().unwrap();
                    assertions.offer_log.push((object, "destroy"));
                }
                3 => {
                    self.shared
                        .assertions
                        .lock()
                        .unwrap()
                        .offer_log
                        .push((object, "finish"));
                }
                4 => {
                    let actions = payload_u32(payload, 0);
                    let preferred = payload_u32(payload, 4);
                    let mut assertions = self.shared.assertions.lock().unwrap();
                    assertions.offer_log.push((object, "set_actions"));
                    assertions.offer_actions.push((object, actions, preferred));
                }
                _ => {}
            },
            FakeObject::SessionLockManager => match opcode {
                0 => {
                    self.objects.remove(&object);
                }
                1 => {
                    let lock = payload_u32(payload, 0);
                    self.objects.insert(lock, FakeObject::SessionLock);
                    let event = if self.finish_before_locked { 1 } else { 0 };
                    self.send(lock, event, &[]);
                }
                _ => {}
            },
            FakeObject::SessionLock => match opcode {
                0 => {
                    self.objects.remove(&object);
                    self.shared.assertions.lock().unwrap().lock_destroy_requests += 1;
                }
                2 => {
                    self.objects.remove(&object);
                    self.shared.assertions.lock().unwrap().lock_unlock_requests += 1;
                }
                1 => {
                    let lock_surface = payload_u32(payload, 0);
                    let surface = payload_u32(payload, 4);
                    let output = payload_u32(payload, 8);
                    self.objects.insert(lock_surface, FakeObject::LockSurface);
                    self.surfaces.entry(surface).or_default().lock = Some(lock_surface);
                    self.locks.insert(
                        lock_surface,
                        FakeLockSurface {
                            serial: 1,
                            acked: false,
                        },
                    );
                    {
                        let mut assertions = self.shared.assertions.lock().unwrap();
                        assertions.lock_surfaces += 1;
                        assertions.lock_output = Some(output);
                        assertions.lock_outputs.push(output);
                    }
                    let mut configure = Vec::new();
                    configure.extend(1u32.to_le_bytes());
                    configure.extend(80u32.to_le_bytes());
                    configure.extend(40u32.to_le_bytes());
                    self.send(lock_surface, 0, &configure);
                }
                _ => {}
            },
            FakeObject::LockSurface => match opcode {
                0 => {
                    self.objects.remove(&object);
                    for surface in self.surfaces.values_mut() {
                        if surface.lock == Some(object) {
                            surface.lock = None;
                        }
                    }
                }
                1 => {
                    let serial = payload_u32(payload, 0);
                    if let Some(lock) = self.locks.get_mut(&object) {
                        if lock.serial == serial {
                            lock.acked = true;
                            self.shared.assertions.lock().unwrap().acked = true;
                        } else {
                            self.shared.assertions.lock().unwrap().invalid_acks += 1;
                        }
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn surface_request(&mut self, surface: u32, opcode: usize, payload: &[u8]) {
        match opcode {
            0 => {
                self.objects.remove(&surface);
                self.surfaces.remove(&surface);
                self.shared
                    .assertions
                    .lock()
                    .unwrap()
                    .surface_destroys
                    .push(surface);
            }
            1 => {
                let buffer = payload_u32(payload, 0);
                let state = self.surfaces.entry(surface).or_default();
                state.pending_attach = (buffer != 0).then_some(buffer);
                state.attach_dirty = true;
            }
            3 => {
                let callback = payload_u32(payload, 0);
                self.objects.insert(callback, FakeObject::Callback);
                self.send(callback, 0, &0u32.to_le_bytes());
            }
            6 => {
                let Some(state) = self.surfaces.get_mut(&surface) else {
                    return;
                };
                if state.attach_dirty {
                    state.attached = state.pending_attach;
                    state.attach_dirty = false;
                }
                if let Some(scale) = state.pending_scale.take() {
                    state.scale = scale;
                }
                let attached = state.attached;
                let scale = state.scale;
                self.shared
                    .assertions
                    .lock()
                    .unwrap()
                    .surface_commits
                    .push((surface, attached, scale));
                self.shared
                    .assertions
                    .lock()
                    .unwrap()
                    .wire_order
                    .push(("surface_commit", surface));
                let lock = state.lock;
                let Some(lock) = lock else {
                    return;
                };
                let acked = self.locks.get(&lock).is_some_and(|state| state.acked);
                let dims = attached.and_then(|buffer| self.buffers.get(&buffer).copied());
                let mut assertions = self.shared.assertions.lock().unwrap();
                if !acked {
                    assertions.commit_before_ack += 1;
                }
                if attached.is_none() {
                    assertions.null_buffer_commits += 1;
                }
                if let Some((width, height)) = dims {
                    assertions.committed_buffers.push((width, height, scale));
                }
            }
            8 => {
                let scale = payload_i32(payload, 0);
                self.surfaces.entry(surface).or_default().pending_scale = Some(scale);
                self.shared
                    .assertions
                    .lock()
                    .unwrap()
                    .scale_requests
                    .push(scale);
            }
            _ => {}
        }
    }
}

#[derive(Default)]
struct LockApp {
    rendered: Vec<(String, u32, u32, f64)>,
}

impl WindowApplication for LockApp {
    fn window_bindings(&self) -> Vec<WindowBinding> {
        vec![WindowBinding::new(
            "lock-0",
            WindowSpec::session_lock(SessionLockSpec::new("test.lock", Vec::new())),
        )]
    }

    fn window_event(&mut self, _key: &str, _event: &WindowEvent) {}

    fn render_window(
        &mut self,
        key: &str,
        width: u32,
        height: u32,
        scale: f64,
    ) -> Result<cairo::ImageSurface, String> {
        self.rendered.push((key.to_string(), width, height, scale));
        let pixel_width = (f64::from(width) * scale).round().max(1.0) as i32;
        let pixel_height = (f64::from(height) * scale).round().max(1.0) as i32;
        cairo::ImageSurface::create(cairo::Format::ARgb32, pixel_width, pixel_height)
            .map_err(|error| error.to_string())
    }
}

#[test]
fn session_lock_surface_maps_and_presents_without_null_commit() {
    let (client, server) = UnixStream::pair().unwrap();
    let (shared, handle) = FakeServer::start(server);
    let connection = Connection::from_socket(client).unwrap();
    let mut runtime = Runtime::new().unwrap();
    runtime.connect_wayland_with_connection(connection).unwrap();
    let outputs = runtime.outputs();
    assert_eq!(outputs.len(), 1);
    assert_eq!(outputs[0].scale, 2);

    let mut bridge = WindowBridge::new(1.0);
    let mut app = LockApp::default();
    bridge.sync(&mut runtime, &app).unwrap();
    assert_eq!(bridge.scale(), 2.0);

    let deadline = Instant::now() + Duration::from_secs(2);
    let mut configured = false;
    while Instant::now() < deadline && !configured {
        runtime.flush_wayland().unwrap();
        let events = runtime.poll(Some(Duration::from_millis(50))).unwrap();
        for event in events {
            if let RuntimeEvent::Window(event) = event {
                if matches!(event, WindowEvent::Configure { .. }) {
                    configured = true;
                }
                bridge.handle_event(&mut runtime, &mut app, &event).unwrap();
            }
        }
    }
    assert!(configured, "lock surface did not configure");
    assert_eq!(bridge.present_dirty(&mut runtime, &mut app).unwrap(), 1);
    assert_eq!(app.rendered, vec![("lock-0".to_string(), 80, 40, 2.0)]);
    runtime.flush_wayland().unwrap();

    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let committed = {
            let assertions = shared.assertions.lock().unwrap();
            !assertions.committed_buffers.is_empty()
        };
        if committed || Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    let assertions = shared.assertions.lock().unwrap();
    assert_eq!(assertions.lock_surfaces, 1);
    assert_eq!(assertions.output_objects.len(), 1);
    assert_eq!(
        assertions.lock_output,
        assertions.output_objects.first().copied()
    );
    assert_eq!(assertions.null_buffer_commits, 0);
    assert_eq!(assertions.commit_before_ack, 0);
    assert_eq!(assertions.invalid_acks, 0);
    assert!(assertions.acked);
    assert_eq!(assertions.committed_buffers, vec![(160, 80, 2)]);
    assert!(assertions.scale_requests.contains(&2));
    drop(assertions);

    shared.stop.store(true, Ordering::Release);
    drop(bridge);
    drop(runtime);
    handle.join().unwrap();
}

#[test]
fn session_lock_unlock_sends_unlock_and_destroy_then_roundtrips() {
    let (client, server) = UnixStream::pair().unwrap();
    let (shared, handle) = FakeServer::start(server);
    let connection = Connection::from_socket(client).unwrap();
    let mut runtime = Runtime::new().unwrap();
    runtime.connect_wayland_with_connection(connection).unwrap();
    let mut bridge = WindowBridge::new(1.0);
    let mut app = LockApp::default();
    bridge.sync(&mut runtime, &app).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut configured = false;
    while Instant::now() < deadline && !configured {
        runtime.flush_wayland().unwrap();
        let events = runtime.poll(Some(Duration::from_millis(50))).unwrap();
        for event in events {
            if let RuntimeEvent::Window(event) = event {
                if matches!(event, WindowEvent::Configure { .. }) {
                    configured = true;
                }
                bridge.handle_event(&mut runtime, &mut app, &event).unwrap();
            }
        }
    }
    assert!(configured);
    assert_eq!(bridge.present_dirty(&mut runtime, &mut app).unwrap(), 1);
    runtime.flush_wayland().unwrap();

    assert!(runtime.unlock_session_lock().unwrap());
    assert!(!runtime.unlock_session_lock().unwrap());
    let assertions = shared.assertions.lock().unwrap();
    assert_eq!(assertions.lock_unlock_requests, 1);
    assert_eq!(assertions.lock_destroy_requests, 0);
    drop(assertions);

    bridge.destroy_all(&mut runtime).unwrap();
    assert!(!runtime.unlock_session_lock().unwrap());

    shared.stop.store(true, Ordering::Release);
    drop(bridge);
    drop(runtime);
    handle.join().unwrap();
}

#[test]
fn session_lock_finished_before_locked_uses_destroy_not_unlock() {
    let (client, server) = UnixStream::pair().unwrap();
    let (shared, handle) = FakeServer::start_finished_without_locked(server);
    let connection = Connection::from_socket(client).unwrap();
    let mut runtime = Runtime::new().unwrap();
    runtime.connect_wayland_with_connection(connection).unwrap();
    let mut bridge = WindowBridge::new(1.0);
    let mut app = LockApp::default();
    bridge.sync(&mut runtime, &app).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut closed = false;
    while Instant::now() < deadline && !closed {
        runtime.flush_wayland().unwrap();
        let events = runtime.poll(Some(Duration::from_millis(50))).unwrap();
        for event in events {
            if let RuntimeEvent::Window(WindowEvent::Close(_)) = event {
                closed = true;
            }
            if let RuntimeEvent::Window(event) = event {
                bridge.handle_event(&mut runtime, &mut app, &event).unwrap();
            }
        }
    }
    assert!(closed, "finished event closes the lock window");
    runtime.roundtrip_wayland().unwrap();
    let assertions = shared.assertions.lock().unwrap();
    assert_eq!(assertions.lock_destroy_requests, 1);
    assert_eq!(assertions.lock_unlock_requests, 0);
    drop(assertions);
    shared.stop.store(true, Ordering::Release);
    drop(bridge);
    drop(runtime);
    handle.join().unwrap();
}

#[test]
fn output_globals_bind_by_name_and_hotplug_adds_updates_and_removes_outputs() {
    let (client, server) = UnixStream::pair().unwrap();
    let outputs = vec![
        (
            6,
            FakeOutputSpec {
                model: "First".into(),
                width: 80,
                height: 40,
                scale: 2,
            },
        ),
        (
            7,
            FakeOutputSpec {
                model: "Second".into(),
                width: 100,
                height: 50,
                scale: 1,
            },
        ),
    ];
    let (shared, handle) = FakeServer::start_with_outputs(server, outputs);
    let connection = Connection::from_socket(client).unwrap();
    let mut runtime = Runtime::new().unwrap();
    runtime.connect_wayland_with_connection(connection).unwrap();

    let snapshot = runtime.outputs();
    assert_eq!(snapshot.len(), 2);
    assert_eq!(snapshot[0].id, OutputId(1));
    assert_eq!(snapshot[0].model.as_deref(), Some("First"));
    assert_eq!((snapshot[0].mode_width, snapshot[0].mode_height), (80, 40));
    assert_eq!(snapshot[0].scale, 2);
    assert_eq!(snapshot[1].id, OutputId(2));
    assert_eq!(snapshot[1].model.as_deref(), Some("Second"));
    assert_eq!((snapshot[1].mode_width, snapshot[1].mode_height), (100, 50));
    assert_eq!(snapshot[1].scale, 1);
    {
        let assertions = shared.assertions.lock().unwrap();
        assert_eq!(assertions.bound_output_names, vec![6, 7]);
        assert_eq!(assertions.output_objects.len(), 2);
    }
    let events = runtime.poll(Some(Duration::ZERO)).unwrap();
    let added: Vec<(OutputId, Option<String>, u32, i32, &'static str)> = events
        .iter()
        .filter_map(|event| match event {
            RuntimeEvent::Output(output) if output.change == OutputChange::Added => Some((
                output.output.id,
                output.output.model.clone(),
                output.output.mode_width,
                output.output.scale,
                "added",
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        added,
        vec![
            (OutputId(1), Some("First".into()), 80, 2, "added"),
            (OutputId(2), Some("Second".into()), 100, 1, "added"),
        ]
    );

    let lock_spec = || WindowSpec::session_lock(SessionLockSpec::new("test.lock", Vec::new()));
    let first_lock = runtime.create_window(lock_spec(), 2).unwrap();
    let second_lock = runtime.create_window(lock_spec(), 1).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        runtime.flush_wayland().unwrap();
        let _ = runtime.poll(Some(Duration::from_millis(20))).unwrap();
        if shared.assertions.lock().unwrap().lock_outputs.len() == 2 {
            break;
        }
    }
    {
        let assertions = shared.assertions.lock().unwrap();
        assert_eq!(assertions.lock_outputs.len(), 2);
        assert_eq!(assertions.lock_outputs[0], assertions.output_objects[0]);
        assert_eq!(assertions.lock_outputs[1], assertions.output_objects[1]);
    }

    shared
        .commands
        .lock()
        .unwrap()
        .push(FakeCommand::AddOutput {
            name: 8,
            spec: FakeOutputSpec {
                model: "Third".into(),
                width: 120,
                height: 60,
                scale: 3,
            },
        });
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut third_added = false;
    while Instant::now() < deadline && !third_added {
        runtime.flush_wayland().unwrap();
        let events = runtime.poll(Some(Duration::from_millis(20))).unwrap();
        for event in events {
            if let RuntimeEvent::Output(output) = event
                && output.change == OutputChange::Added
                && output.output.id == OutputId(3)
            {
                assert_eq!(output.output.model.as_deref(), Some("Third"));
                assert_eq!(
                    (output.output.mode_width, output.output.mode_height),
                    (120, 60)
                );
                assert_eq!(output.output.scale, 3);
                third_added = true;
            }
        }
    }
    assert!(third_added, "hotplugged output did not emit Added");
    assert_eq!(runtime.outputs().len(), 3);
    assert_eq!(runtime.outputs()[2].model.as_deref(), Some("Third"));

    let third_lock = runtime.create_window(lock_spec(), 3).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        runtime.flush_wayland().unwrap();
        let _ = runtime.poll(Some(Duration::from_millis(20))).unwrap();
        if shared.assertions.lock().unwrap().lock_outputs.len() == 3 {
            break;
        }
    }
    {
        let assertions = shared.assertions.lock().unwrap();
        assert_eq!(assertions.lock_outputs.len(), 3);
        assert_eq!(assertions.lock_outputs[2], assertions.output_objects[2]);
        assert_eq!(assertions.bound_output_names, vec![6, 7, 8]);
    }

    shared
        .commands
        .lock()
        .unwrap()
        .push(FakeCommand::RemoveOutput { name: 7 });
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut removed = None;
    while Instant::now() < deadline && removed.is_none() {
        runtime.flush_wayland().unwrap();
        let events = runtime.poll(Some(Duration::from_millis(20))).unwrap();
        for event in events {
            if let RuntimeEvent::Output(output) = event
                && output.change == OutputChange::Removed
            {
                removed = Some((output.output.id, output.output.model.clone()));
            }
        }
    }
    assert_eq!(removed, Some((OutputId(2), Some("Second".into()))));
    let remaining = runtime.outputs();
    assert_eq!(remaining.len(), 2);
    assert_eq!(remaining[0].id, OutputId(1));
    assert_eq!(remaining[1].id, OutputId(3));
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        runtime.flush_wayland().unwrap();
        let _ = runtime.poll(Some(Duration::from_millis(20))).unwrap();
        let released = {
            let assertions = shared.assertions.lock().unwrap();
            assertions.released_outputs.len()
        };
        if released == 1 {
            break;
        }
    }
    {
        let assertions = shared.assertions.lock().unwrap();
        assert_eq!(
            assertions.released_outputs,
            vec![assertions.output_objects[1]]
        );
    }
    runtime.destroy_window(second_lock).unwrap();
    runtime.destroy_window(third_lock).unwrap();
    runtime.destroy_window(first_lock).unwrap();

    shared.stop.store(true, Ordering::Release);
    drop(runtime);
    handle.join().unwrap();
}

fn pump_until(
    shared: &Arc<FakeServerShared>,
    runtime: &mut Runtime,
    mut check: impl FnMut(&FakeAssertions) -> bool,
) -> Vec<RuntimeEvent> {
    let mut collected = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        runtime.flush_wayland().unwrap();
        collected.extend(runtime.poll(Some(Duration::from_millis(10))).unwrap());
        if check(&shared.assertions.lock().unwrap()) {
            return collected;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for fake compositor state"
        );
    }
}

fn poll_until_event(
    runtime: &mut Runtime,
    mut predicate: impl FnMut(&RuntimeEvent) -> bool,
) -> Vec<RuntimeEvent> {
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut collected = Vec::new();
    loop {
        runtime.flush_wayland().unwrap();
        let events = runtime.poll(Some(Duration::from_millis(10))).unwrap();
        for event in events {
            let hit = predicate(&event);
            collected.push(event);
            if hit {
                return collected;
            }
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for wayland event"
        );
    }
}

fn fake_drag_runtime() -> (
    Arc<FakeServerShared>,
    std::thread::JoinHandle<()>,
    Runtime,
    WindowId,
    u32,
) {
    let (client, server) = UnixStream::pair().unwrap();
    let (shared, handle) = FakeServer::start(server);
    let connection = Connection::from_socket(client).unwrap();
    let mut runtime = Runtime::new().unwrap();
    runtime.connect_wayland_with_connection(connection).unwrap();
    let window = runtime
        .create_window(
            WindowSpec::xdg(
                "test",
                "test",
                tinshell_window::WindowSizeRules::pinned(120, 80),
            ),
            1,
        )
        .unwrap();
    let _ = pump_until(&shared, &mut runtime, |assertions| {
        !assertions.surfaces_created.is_empty() && !assertions.data_devices.is_empty()
    });
    let origin = shared.assertions.lock().unwrap().surfaces_created[0];
    (shared, handle, runtime, window, origin)
}

fn send_server_event(shared: &Arc<FakeServerShared>, object: u32, opcode: u16, payload: Vec<u8>) {
    shared
        .commands
        .lock()
        .unwrap()
        .push(FakeCommand::SendEvent {
            object,
            opcode,
            payload,
        });
}

fn begin_test_drag(
    runtime: &mut Runtime,
    shared: &Arc<FakeServerShared>,
    window: WindowId,
    origin: u32,
) -> (u32, u32) {
    let icon = cairo::ImageSurface::create(cairo::Format::ARgb32, 42, 42).unwrap();
    {
        let context = cairo::Context::new(&icon).unwrap();
        context.set_source_rgba(1.0, 0.0, 0.0, 1.0);
        context.paint().unwrap();
    }
    runtime
        .start_drag(
            window,
            77,
            &["/tmp/a".to_string(), "/tmp/b".to_string()],
            None,
            &icon,
        )
        .unwrap();
    let _ = pump_until(shared, runtime, |assertions| {
        !assertions.start_drags.is_empty()
    });
    let assertions = shared.assertions.lock().unwrap();
    assert_eq!(assertions.start_drags.len(), 1);
    let (source, drag_origin, icon_surface, serial) = assertions.start_drags[0];
    assert_eq!(drag_origin, origin);
    assert_eq!(serial, 77);
    assert_ne!(source, 0);
    assert_ne!(icon_surface, 0);
    assert_ne!(icon_surface, origin);
    assert!(assertions.data_sources.contains(&source));
    assert!(
        assertions
            .source_offers
            .contains(&(source, "text/uri-list".to_string()))
    );
    assert!(
        assertions
            .source_offers
            .contains(&(source, "x-special/gnome-copied-files".to_string()))
    );
    assert!(assertions.source_actions.contains(&(source, 3)));
    let icon_commit = assertions
        .surface_commits
        .iter()
        .find(|(surface, _, _)| *surface == icon_surface)
        .copied();
    assert_eq!(
        icon_commit.map(|(_, buffer, scale)| (buffer.is_some(), scale)),
        Some((true, 1))
    );
    let start_index = assertions
        .wire_order
        .iter()
        .position(|(kind, surface)| *kind == "start_drag" && *surface == icon_surface)
        .expect("start_drag request");
    let commit_index = assertions
        .wire_order
        .iter()
        .position(|(kind, surface)| *kind == "surface_commit" && *surface == icon_surface)
        .expect("icon surface commit");
    assert!(
        start_index < commit_index,
        "drag icon buffer must commit after start_drag: {:?}",
        assertions.wire_order
    );
    drop(assertions);
    (source, icon_surface)
}

fn send_enter(
    shared: &Arc<FakeServerShared>,
    data_device: u32,
    origin: u32,
    offer_id: u32,
    mime: &str,
    x: u32,
    y: u32,
) {
    shared
        .commands
        .lock()
        .unwrap()
        .push(FakeCommand::AddObject {
            id: offer_id,
            kind: FakeObject::DataOffer,
        });
    send_server_event(shared, data_device, 0, offer_id.to_le_bytes().to_vec());
    let mut offer = Vec::new();
    push_string(&mut offer, mime);
    send_server_event(shared, offer_id, 0, offer);
    send_server_event(shared, offer_id, 1, 3u32.to_le_bytes().to_vec());
    let mut enter = Vec::new();
    enter.extend(91u32.to_le_bytes());
    enter.extend(origin.to_le_bytes());
    enter.extend((x * 256).to_le_bytes());
    enter.extend((y * 256).to_le_bytes());
    enter.extend(offer_id.to_le_bytes());
    send_server_event(shared, data_device, 1, enter);
}

#[test]
fn data_device_drag_accepts_uri_list_and_routes_drop_coordinates() {
    let (shared, handle, mut runtime, window, origin) = fake_drag_runtime();
    let (_source, _icon_surface) = begin_test_drag(&mut runtime, &shared, window, origin);
    let data_device = shared.assertions.lock().unwrap().data_devices[0];
    let offer_id = 0xff00_0000u32;

    send_enter(
        &shared,
        data_device,
        origin,
        offer_id,
        "text/uri-list",
        24,
        36,
    );
    let events = pump_until(&shared, &mut runtime, |assertions| {
        assertions
            .offer_log
            .iter()
            .any(|(id, kind)| *id == offer_id && *kind == "accept")
    });
    assert!(events.iter().any(|event| matches!(
        event,
        RuntimeEvent::Window(WindowEvent::DndEnter {
            window: w,
            x,
            y,
            accepts_uri_list: true,
        }) if *w == window && (*x - 24.0).abs() < 0.01 && (*y - 36.0).abs() < 0.01
    )));
    {
        let assertions = shared.assertions.lock().unwrap();
        let log: Vec<&str> = assertions
            .offer_log
            .iter()
            .filter(|(id, _)| *id == offer_id)
            .map(|(_, kind)| *kind)
            .collect();
        assert_eq!(log, vec!["set_actions", "accept"]);
        assert_eq!(assertions.offer_actions, vec![(offer_id, 3, 2)]);
        assert_eq!(
            assertions.offer_accepts,
            vec![(offer_id, Some("text/uri-list".to_string()))]
        );
    }

    let mut motion = Vec::new();
    motion.extend(0u32.to_le_bytes());
    motion.extend((50i32 * 256).to_le_bytes());
    motion.extend((60i32 * 256).to_le_bytes());
    send_server_event(&shared, data_device, 3, motion);
    let events = poll_until_event(&mut runtime, |event| {
        matches!(event, RuntimeEvent::Window(WindowEvent::DndMotion { .. }))
    });
    assert!(events.iter().any(|event| matches!(
            event,
            RuntimeEvent::Window(WindowEvent::DndMotion { window: w, x, y }) if *w == window && (*x - 50.0).abs() < 0.01 && (*y - 60.0).abs() < 0.01
        )));

    send_server_event(&shared, offer_id, 2, 2u32.to_le_bytes().to_vec());
    send_server_event(&shared, data_device, 4, Vec::new());
    let events = poll_until_event(&mut runtime, |event| {
        matches!(event, RuntimeEvent::Window(WindowEvent::DndDrop { .. }))
    });
    assert!(events.iter().any(|event| matches!(
        event,
        RuntimeEvent::Window(WindowEvent::DndDrop {
            window: w,
            x,
            y,
            paths,
            action,
        }) if *w == window
            && (*x - 50.0).abs() < 0.01
            && (*y - 60.0).abs() < 0.01
            && paths.is_empty()
            && *action == DragAction::Move
    )));
    let _ = pump_until(&shared, &mut runtime, |assertions| {
        assertions
            .offer_log
            .iter()
            .any(|(id, kind)| *id == offer_id && *kind == "destroy")
    });
    {
        let assertions = shared.assertions.lock().unwrap();
        let log: Vec<&str> = assertions
            .offer_log
            .iter()
            .filter(|(id, _)| *id == offer_id)
            .map(|(_, kind)| *kind)
            .collect();
        assert_eq!(
            log,
            vec!["set_actions", "accept", "receive", "finish", "destroy"]
        );
        assert_eq!(
            assertions.offer_receives,
            vec![(offer_id, "text/uri-list".to_string())]
        );
    }

    shared.stop.store(true, Ordering::Release);
    drop(runtime);
    handle.join().unwrap();
}

#[test]
fn data_device_drag_rejects_non_uri_offer_without_finish() {
    let (shared, handle, mut runtime, window, origin) = fake_drag_runtime();
    let _ = begin_test_drag(&mut runtime, &shared, window, origin);
    let data_device = shared.assertions.lock().unwrap().data_devices[0];
    let offer_id = 0xff00_0000u32;

    send_enter(&shared, data_device, origin, offer_id, "text/plain", 10, 12);
    let events = pump_until(&shared, &mut runtime, |assertions| {
        assertions
            .offer_log
            .iter()
            .any(|(id, kind)| *id == offer_id && *kind == "accept")
    });
    assert!(events.iter().any(|event| matches!(
        event,
        RuntimeEvent::Window(WindowEvent::DndEnter {
            window: w,
            accepts_uri_list: false,
            ..
        }) if *w == window
    )));
    {
        let assertions = shared.assertions.lock().unwrap();
        let log: Vec<&str> = assertions
            .offer_log
            .iter()
            .filter(|(id, _)| *id == offer_id)
            .map(|(_, kind)| *kind)
            .collect();
        assert_eq!(log, vec!["accept"]);
        assert_eq!(assertions.offer_accepts, vec![(offer_id, None)]);
    }

    send_server_event(&shared, data_device, 4, Vec::new());
    let _ = pump_until(&shared, &mut runtime, |assertions| {
        assertions
            .offer_log
            .iter()
            .any(|(id, kind)| *id == offer_id && *kind == "destroy")
    });
    let deadline = Instant::now() + Duration::from_millis(150);
    let mut dropped = false;
    while Instant::now() < deadline {
        runtime.flush_wayland().unwrap();
        for event in runtime.poll(Some(Duration::from_millis(20))).unwrap() {
            if matches!(event, RuntimeEvent::Window(WindowEvent::DndDrop { .. })) {
                dropped = true;
            }
        }
    }
    assert!(!dropped);
    let assertions = shared.assertions.lock().unwrap();
    let log: Vec<&str> = assertions
        .offer_log
        .iter()
        .filter(|(id, _)| *id == offer_id)
        .map(|(_, kind)| *kind)
        .collect();
    assert_eq!(log, vec!["accept", "destroy"]);
    assert!(assertions.offer_receives.is_empty());
    drop(assertions);

    shared.stop.store(true, Ordering::Release);
    drop(runtime);
    handle.join().unwrap();
}

#[test]
fn selection_offer_during_drag_keeps_active_drag_offer_alive() {
    let (shared, handle, mut runtime, window, origin) = fake_drag_runtime();
    let _ = begin_test_drag(&mut runtime, &shared, window, origin);
    let data_device = shared.assertions.lock().unwrap().data_devices[0];
    let drag_offer = 0xff00_0000u32;

    send_enter(
        &shared,
        data_device,
        origin,
        drag_offer,
        "text/uri-list",
        24,
        36,
    );
    let _ = pump_until(&shared, &mut runtime, |assertions| {
        assertions
            .offer_log
            .iter()
            .any(|(id, kind)| *id == drag_offer && *kind == "accept")
    });

    let selection_offer = 0xff00_0001u32;
    shared
        .commands
        .lock()
        .unwrap()
        .push(FakeCommand::AddObject {
            id: selection_offer,
            kind: FakeObject::DataOffer,
        });
    send_server_event(
        &shared,
        data_device,
        0,
        selection_offer.to_le_bytes().to_vec(),
    );
    let mut mime = Vec::new();
    push_string(&mut mime, "text/plain");
    send_server_event(&shared, selection_offer, 0, mime);
    send_server_event(
        &shared,
        data_device,
        5,
        selection_offer.to_le_bytes().to_vec(),
    );
    let _ = pump_until(&shared, &mut runtime, |assertions| {
        assertions
            .offer_log
            .iter()
            .any(|(id, kind)| *id == selection_offer && *kind == "destroy")
    });
    {
        let assertions = shared.assertions.lock().unwrap();
        assert!(
            !assertions
                .offer_log
                .iter()
                .any(|(id, kind)| *id == drag_offer && *kind == "destroy")
        );
    }

    send_server_event(&shared, drag_offer, 2, 2u32.to_le_bytes().to_vec());
    send_server_event(&shared, data_device, 4, Vec::new());
    let events = poll_until_event(&mut runtime, |event| {
        matches!(event, RuntimeEvent::Window(WindowEvent::DndDrop { .. }))
    });
    assert!(events.iter().any(|event| matches!(
        event,
        RuntimeEvent::Window(WindowEvent::DndDrop { window: w, .. }) if *w == window
    )));
    let _ = pump_until(&shared, &mut runtime, |assertions| {
        assertions
            .offer_log
            .iter()
            .any(|(id, kind)| *id == drag_offer && *kind == "destroy")
    });

    shared.stop.store(true, Ordering::Release);
    drop(runtime);
    handle.join().unwrap();
}

#[test]
fn data_source_with_text_offers_plain_text_utf8_mime() {
    let (shared, handle, mut runtime, window, origin) = fake_drag_runtime();
    let icon = cairo::ImageSurface::create(cairo::Format::ARgb32, 42, 42).unwrap();
    runtime
        .start_drag(
            window,
            77,
            &["/tmp/note.md".to_string()],
            Some("selected note text"),
            &icon,
        )
        .unwrap();
    let _ = pump_until(&shared, &mut runtime, |assertions| {
        assertions
            .source_offers
            .iter()
            .any(|(_, mime)| mime == crate::clipboard::TEXT_PLAIN_UTF8_MIME)
    });
    let assertions = shared.assertions.lock().unwrap();
    let source = assertions.start_drags[0].0;
    assert_eq!(assertions.start_drags[0].1, origin);
    assert!(
        assertions
            .source_offers
            .contains(&(source, crate::clipboard::TEXT_PLAIN_UTF8_MIME.to_string()))
    );
    assert!(
        assertions
            .source_offers
            .contains(&(source, "text/uri-list".to_string()))
    );
    assert!(
        assertions
            .source_offers
            .contains(&(source, "x-special/gnome-copied-files".to_string()))
    );
    drop(assertions);

    shared.stop.store(true, Ordering::Release);
    drop(runtime);
    handle.join().unwrap();
}

#[test]
fn data_source_cancel_cleans_up_icon_and_reports_finished() {
    let (shared, handle, mut runtime, window, origin) = fake_drag_runtime();
    let (source, icon_surface) = begin_test_drag(&mut runtime, &shared, window, origin);

    send_server_event(&shared, source, 2, Vec::new());
    let events = poll_until_event(&mut runtime, |event| {
        matches!(
            event,
            RuntimeEvent::Window(WindowEvent::DragSourceFinished { dropped: false, .. })
        )
    });
    assert!(events.iter().any(|event| matches!(
        event,
        RuntimeEvent::Window(WindowEvent::DragSourceFinished {
            window: w,
            action: DragAction::None,
            dropped: false,
        }) if *w == window
    )));
    let _ = pump_until(&shared, &mut runtime, |assertions| {
        assertions.source_destroys.contains(&source)
            && assertions.surface_destroys.contains(&icon_surface)
    });

    shared.stop.store(true, Ordering::Release);
    drop(runtime);
    handle.join().unwrap();
}
