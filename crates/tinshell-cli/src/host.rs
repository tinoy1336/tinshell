//! Resident host composition, lazy lifecycle, command dispatch and the host
//! lifecycle CLI.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::fs::OpenOptions;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use cairo::ImageSurface;
use serde_json::json;
use tinshell_annotate::app::AnnotateApp;
use tinshell_app::event::OutputChange;
use tinshell_app::event::{CommandResponder, IpcRequest, RuntimeEvent, WindowId};
use tinshell_app::frame_log::{self, FrameRecord, FrameRecorder};
use tinshell_app::{
    AppEnv, AppIdentity, DragStartRequest, LazyAppSpec, LazyHost, OutputEvent, OutputInfo, Runtime,
    RuntimeControl, Service, ServiceHooks, WindowApplication, WindowBinding, WindowBridge,
    WindowEvent,
};
use tinshell_clipboard::app::ClipboardApp;
use tinshell_dock::app::DockApp;
use tinshell_files::app::FilesApp;
use tinshell_files::state::FilesState;
use tinshell_ipc::{Call, ErrorKind, Reply, Request};
use tinshell_keyboard::app::KeyboardApp;
use tinshell_launcher::app::LauncherApp;
use tinshell_log::Logger;
use tinshell_media::MediaState;
use tinshell_media::app::MediaApp;
use tinshell_notes::app::NotesApp;
use tinshell_notes::state::NotesState;
use tinshell_notifications::app::NotificationsApp;
use tinshell_paths::{Deployment, Paths};
use tinshell_polkit::app::PolkitApp;
use tinshell_portal::app::PortalApp;
use tinshell_promptd::app::PromptdApp;
use tinshell_services::systemd;
use tinshell_window::CursorRole;

use crate::common::{
    ALL_APPS, CANONICAL_ORDER, LAZY_APPS, LONG_RUNNING_APPS, LiveInstance, SESSION_ENV,
    apply_session_env, bin_path, hosted_by, live_instances, status_timeout, unit_active_state,
    valid_instance_name,
};

mod frames;
mod lifecycle;
mod options;
pub(crate) mod restart;
mod runner;
mod service;

use frames::{ActiveFrameRun, finish_frame_runs, start_debug_frames};
use options::*;
use restart::run_restart;
use runner::*;
use service::*;

pub use lifecycle::{main_exit, run, spawn_command_for_test, stop_instance};
pub use options::{
    StartOptions, default_instance_name, has_eager_member, parse_start_options, resolve_set,
};
pub use service::{PERSISTENT_RESTORE_ORDER, persistent_restore_order};
type BoolCallback<A> = Box<dyn FnMut(&mut A) -> bool>;
type ShutdownCallback<A> = Box<dyn FnMut(&mut A)>;
type ShutdownStartCallback<A> = Box<dyn FnMut(&mut A, u64) -> bool>;
type WindowsCallback<A> = Box<dyn Fn(&A) -> Vec<WindowBinding>>;
type WindowEventCallback<A> = Box<dyn FnMut(&mut A, &str, &WindowEvent)>;
type RenderCallback<A> =
    Box<dyn FnMut(&mut A, &str, u32, u32, f64) -> Result<ImageSurface, String>>;
type OutputCallback<A> = Box<dyn FnMut(&mut A, &OutputEvent)>;
type DeadlineCallback<A> = Box<dyn Fn(&A) -> Option<u64>>;
type FingerprintCallback<A> = Box<dyn Fn(&A) -> u64>;
type FingerprintRevisionCallback<A> = Box<dyn Fn(&A) -> u64>;
type WakePendingCallback<A> = Box<dyn Fn(&A) -> bool>;
type WakeAttachCallback<A> = Box<dyn FnMut(&mut A, RuntimeControl)>;
type ForceRedrawCallback<A> = Box<dyn Fn(&A) -> bool>;
type WindowFingerprintsCallback<A> = Box<dyn Fn(&A) -> Vec<(&'static str, u64)>>;
type BindingsRevisionCallback<A> = Box<dyn Fn(&A) -> Option<u64>>;
type CommandCallback<A> = Box<dyn FnMut(&mut A, u64)>;
type PointerCursorCallback<A> = Box<dyn Fn(&A, &str, f64, f64) -> CursorRole>;
type DragStartCallback<A> = Box<dyn FnMut(&mut A) -> Option<DragStartRequest>>;
type DragFailedCallback<A> = Box<dyn FnMut(&mut A)>;
type RestoreCallback<A> = Box<dyn FnOnce(&mut A)>;

struct HostState {
    paths: Paths,
    instance: String,
    set: Vec<String>,
    resident: bool,
    services: BTreeMap<String, Box<dyn HostService>>,
    window_bridges: BTreeMap<String, WindowBridge>,
    frame_runs: Vec<ActiveFrameRun>,
    wayland_connected: bool,
    outputs: Vec<OutputInfo>,
    claim_retry_at: Option<Instant>,
    restoring_lazy: bool,
    shutdown_requested: bool,
    quit: bool,
    wake: Option<RuntimeControl>,
}

impl HostState {
    fn attach_wake(&mut self, wake: RuntimeControl) {
        self.wake = Some(wake.clone());
        for service in self.services.values_mut() {
            service.attach_wake(wake.clone());
        }
    }

    fn attach_and_insert(&mut self, name: &str, mut service: Box<dyn HostService>) {
        if let Some(wake) = &self.wake {
            service.attach_wake(wake.clone());
        }
        self.services.insert(name.to_string(), service);
    }

    fn poll_timeout(&mut self) -> Option<Duration> {
        let mut wait: Option<Duration> = None;
        let mut push_ms = |millis: u64| {
            let wait_ms = Duration::from_millis(millis.max(1));
            wait = Some(wait.map_or(wait_ms, |current| current.min(wait_ms)));
        };
        for service in self.services.values_mut() {
            if let Some(remaining) = service.next_wake_ms() {
                push_ms(remaining);
            }
        }
        if let Some(deadline) = self.claim_retry_at {
            push_ms(ceil_millis(
                deadline.saturating_duration_since(Instant::now()),
            ));
        }
        if !self.frame_runs.is_empty() {
            let now = Instant::now();
            for run in &self.frame_runs {
                let deadline = run.started + Duration::from_secs(run.seconds);
                push_ms(ceil_millis(deadline.saturating_duration_since(now)));
                match run.next_due {
                    Some(due) => push_ms(ceil_millis(due.saturating_duration_since(now))),
                    None => push_ms(0),
                }
            }
        }
        wait
    }

    fn mount_app(&mut self, app: &str, args: &[String], lazy_restore: bool) -> Result<(), String> {
        if self.services.contains_key(app) {
            if lazy_restore && let Some(service) = self.services.get_mut(app) {
                service.restore_session();
            }
            return Ok(());
        }
        let service = build_app_service(&self.paths, &self.instance, self.resident, app, args)?;
        self.attach_and_insert(app, service);
        self.send_outputs_to(app);
        if lazy_restore && let Some(service) = self.services.get_mut(app) {
            service.restore_session();
        }
        Ok(())
    }

    fn send_outputs_to(&mut self, app: &str) {
        if self.outputs.is_empty() {
            return;
        }
        let Some(service) = self.services.get_mut(app) else {
            return;
        };
        for output in &self.outputs {
            service.output_event(&OutputEvent {
                output: output.clone(),
                change: OutputChange::Added,
            });
        }
    }

    fn restore_explicit_persistent(&mut self) {
        for app in persistent_restore_order(&self.set) {
            if let Some(service) = self.services.get_mut(app) {
                service.restore_session();
            }
        }
    }

    fn unmount_app(&mut self, app: &str) {
        if let Some(mut service) = self.services.remove(app) {
            service.shutdown();
        }
    }

    fn namespaces(&self, lazy: &LazyHost<HostState>) -> Vec<String> {
        let mut names = BTreeSet::new();
        for service in self.services.values() {
            for namespace in service.namespaces() {
                names.insert(namespace);
            }
        }
        for app in LAZY_APPS {
            if lazy.is_registered(app) {
                names.insert((*app).to_string());
            }
        }
        names.into_iter().collect()
    }

    fn app_owns_path(&self, namespace: &str, path: &[&str]) -> bool {
        self.services
            .values()
            .any(|service| service.has_route(namespace, path))
    }

    /// Service that serves `namespace`. A namespace may differ from the app
    /// key, as `applets` is served by the dock service.
    fn service_for_namespace(&mut self, namespace: &str) -> Option<&mut Box<dyn HostService>> {
        if self.services.contains_key(namespace) {
            return self.services.get_mut(namespace);
        }
        let key = self
            .services
            .iter()
            .find(|(_, service)| service.namespaces().iter().any(|name| name == namespace))
            .map(|(key, _)| key.clone())?;
        self.services.get_mut(&key)
    }

    fn begin_shutdown(&mut self) -> bool {
        let mut delayed = false;
        for service in self.services.values_mut() {
            if service.begin_shutdown() {
                delayed = true;
            }
        }
        if delayed {
            self.shutdown_requested = true;
        }
        delayed
    }

    fn shutdown_all(&mut self, lazy: &mut LazyHost<HostState>) {
        lazy.unload_all(self);
        for service in self.services.values_mut() {
            service.shutdown();
        }
        self.services.clear();
    }
}

fn ceil_millis(duration: Duration) -> u64 {
    duration
        .as_micros()
        .div_ceil(1000)
        .min(u128::from(u64::MAX)) as u64
}

struct HostServiceBox<A> {
    service: Service<A>,
    take_unload: Option<BoolCallback<A>>,
    take_quit: Option<BoolCallback<A>>,
    shutdown: Option<ShutdownCallback<A>>,
    begin_shutdown: Option<ShutdownStartCallback<A>>,
    restore: Option<RestoreCallback<A>>,
    windows: Option<WindowsCallback<A>>,
    window_event: Option<WindowEventCallback<A>>,
    render: Option<RenderCallback<A>>,
    output: Option<OutputCallback<A>>,
    deadline: Option<DeadlineCallback<A>>,
    fingerprint: Option<FingerprintCallback<A>>,
    fingerprint_revision: Option<FingerprintRevisionCallback<A>>,
    window_fingerprints: Option<WindowFingerprintsCallback<A>>,
    bindings_revision: Option<BindingsRevisionCallback<A>>,
    command: Option<CommandCallback<A>>,
    pointer_cursor: Option<PointerCursorCallback<A>>,
    take_drag_start: Option<DragStartCallback<A>>,
    drag_start_failed: Option<DragFailedCallback<A>>,
    force_redraw: Option<ForceRedrawCallback<A>>,
    wake_pending: Option<WakePendingCallback<A>>,
    wake_attach: Option<WakeAttachCallback<A>>,
    hook_deadline: bool,
    last_fingerprint: Option<u64>,
    last_fingerprint_revision: Option<u64>,
    last_window_fingerprints: BTreeMap<String, u64>,
    dirty_windows: BTreeSet<String>,
    fallback_bindings_revision: u64,
    redraw_on_deadline: bool,
    redraw_pending: bool,
    cached_deadline: Cell<Option<u64>>,
    deadline_valid: Cell<bool>,
}

impl<A: 'static> HostServiceBox<A> {
    fn new(service: Service<A>) -> Self {
        Self {
            service,
            take_unload: None,
            take_quit: None,
            shutdown: None,
            begin_shutdown: None,
            restore: None,
            windows: None,
            window_event: None,
            render: None,
            output: None,
            deadline: None,
            fingerprint: None,
            fingerprint_revision: None,
            window_fingerprints: None,
            bindings_revision: None,
            command: None,
            pointer_cursor: None,
            take_drag_start: None,
            drag_start_failed: None,
            force_redraw: None,
            wake_pending: None,
            wake_attach: None,
            hook_deadline: true,
            last_fingerprint: None,
            last_fingerprint_revision: None,
            last_window_fingerprints: BTreeMap::new(),
            dirty_windows: BTreeSet::new(),
            fallback_bindings_revision: 1,
            redraw_on_deadline: false,
            redraw_pending: false,
            cached_deadline: Cell::new(None),
            deadline_valid: Cell::new(false),
        }
    }

    fn new_windowed(service: Service<A>) -> Self
    where
        A: WindowApplication,
    {
        HostServiceBox::new(service)
            .on_windows(|app: &A| app.window_bindings())
            .on_window_event(|app: &mut A, key: &str, event: &WindowEvent| {
                app.window_event(key, event)
            })
            .on_render(
                |app: &mut A, key: &str, width: u32, height: u32, scale: f64| {
                    app.render_window(key, width, height, scale)
                },
            )
            .on_output(|app: &mut A, event: &OutputEvent| app.output_event(event))
            .on_pointer_cursor(|app: &A, key: &str, x: f64, y: f64| app.pointer_cursor(key, x, y))
            .on_take_drag_start(|app: &mut A| app.take_drag_start())
            .on_drag_start_failed(|app: &mut A| app.drag_start_failed())
    }

    fn on_drag_start_failed(mut self, callback: impl FnMut(&mut A) + 'static) -> Self {
        self.drag_start_failed = Some(Box::new(callback));
        self
    }

    fn on_pointer_cursor(
        mut self,
        callback: impl Fn(&A, &str, f64, f64) -> CursorRole + 'static,
    ) -> Self {
        self.pointer_cursor = Some(Box::new(callback));
        self
    }

    fn on_take_drag_start(
        mut self,
        callback: impl FnMut(&mut A) -> Option<DragStartRequest> + 'static,
    ) -> Self {
        self.take_drag_start = Some(Box::new(callback));
        self
    }

    fn on_windows(mut self, callback: impl Fn(&A) -> Vec<WindowBinding> + 'static) -> Self {
        self.windows = Some(Box::new(callback));
        self
    }

    fn on_window_event(
        mut self,
        callback: impl FnMut(&mut A, &str, &WindowEvent) + 'static,
    ) -> Self {
        self.window_event = Some(Box::new(callback));
        self
    }

    fn on_render(
        mut self,
        callback: impl FnMut(&mut A, &str, u32, u32, f64) -> Result<ImageSurface, String> + 'static,
    ) -> Self {
        self.render = Some(Box::new(callback));
        self
    }

    fn on_output(mut self, callback: impl FnMut(&mut A, &OutputEvent) + 'static) -> Self {
        self.output = Some(Box::new(callback));
        self
    }

    fn on_deadline(mut self, callback: impl Fn(&A) -> Option<u64> + 'static) -> Self {
        self.deadline = Some(Box::new(callback));
        self
    }

    fn redraw_at_deadline(mut self) -> Self {
        self.redraw_on_deadline = true;
        self
    }

    fn on_fingerprint(mut self, callback: impl Fn(&A) -> u64 + 'static) -> Self {
        self.fingerprint = Some(Box::new(callback));
        self
    }

    fn on_fingerprint_revision(mut self, callback: impl Fn(&A) -> u64 + 'static) -> Self {
        self.fingerprint_revision = Some(Box::new(callback));
        self
    }

    fn on_wake_attach(mut self, callback: impl FnMut(&mut A, RuntimeControl) + 'static) -> Self {
        self.wake_attach = Some(Box::new(callback));
        self
    }

    fn hook_deadline(mut self, enabled: bool) -> Self {
        self.hook_deadline = enabled;
        self
    }

    fn on_window_fingerprints(
        mut self,
        callback: impl Fn(&A) -> Vec<(&'static str, u64)> + 'static,
    ) -> Self {
        self.window_fingerprints = Some(Box::new(callback));
        self
    }

    fn on_window_bindings_revision(
        mut self,
        callback: impl Fn(&A) -> Option<u64> + 'static,
    ) -> Self {
        self.bindings_revision = Some(Box::new(callback));
        self
    }

    fn on_command(mut self, callback: impl FnMut(&mut A, u64) + 'static) -> Self {
        self.command = Some(Box::new(callback));
        self
    }

    fn on_force_redraw(mut self, callback: impl Fn(&A) -> bool + 'static) -> Self {
        self.force_redraw = Some(Box::new(callback));
        self
    }

    fn on_wake_pending(mut self, callback: impl Fn(&A) -> bool + 'static) -> Self {
        self.wake_pending = Some(Box::new(callback));
        self
    }

    fn bump_fallback_bindings(&mut self) {
        self.fallback_bindings_revision = self.fallback_bindings_revision.wrapping_add(1);
    }

    fn on_unload(mut self, callback: impl FnMut(&mut A) -> bool + 'static) -> Self {
        self.take_unload = Some(Box::new(callback));
        self
    }

    fn on_quit(mut self, callback: impl FnMut(&mut A) -> bool + 'static) -> Self {
        self.take_quit = Some(Box::new(callback));
        self
    }

    fn on_shutdown(mut self, callback: impl FnMut(&mut A) + 'static) -> Self {
        self.shutdown = Some(Box::new(callback));
        self
    }

    fn on_shutdown_request(mut self, callback: impl FnMut(&mut A, u64) -> bool + 'static) -> Self {
        self.begin_shutdown = Some(Box::new(callback));
        self
    }

    fn on_restore(mut self, callback: impl FnOnce(&mut A) + 'static) -> Self {
        self.restore = Some(Box::new(callback));
        self
    }

    fn into_host(self) -> Box<dyn HostService> {
        Box::new(self)
    }
}

trait HostService {
    fn namespaces(&self) -> Vec<String>;
    fn has_route(&self, namespace: &str, path: &[&str]) -> bool;
    fn serve(&mut self, request: Request, responder: CommandResponder);
    fn poll(&mut self);
    fn take_redraw(&mut self) -> bool {
        false
    }
    fn take_dirty_windows(&mut self) -> Option<Vec<String>> {
        None
    }
    fn next_wake_ms(&mut self) -> Option<u64> {
        None
    }
    fn attach_wake(&mut self, _control: RuntimeControl) {}
    fn take_unload_request(&mut self) -> bool;
    fn take_quit_request(&mut self) -> bool;
    fn shutdown(&mut self);
    fn begin_shutdown(&mut self) -> bool {
        false
    }
    fn restore_session(&mut self) {}
    fn window_bindings(&self) -> Vec<WindowBinding> {
        Vec::new()
    }
    fn window_bindings_revision(&self) -> Option<u64> {
        None
    }
    fn window_event(&mut self, _key: &str, _event: &WindowEvent) {}
    fn render_window(
        &mut self,
        _key: &str,
        _width: u32,
        _height: u32,
        _scale: f64,
    ) -> Result<ImageSurface, String> {
        Err("window rendering is not supported for this app".to_string())
    }
    fn output_event(&mut self, _event: &OutputEvent) {}
    fn pointer_cursor(&self, _key: &str, _x: f64, _y: f64) -> CursorRole {
        CursorRole::Default
    }
    fn take_drag_start(&mut self) -> Option<DragStartRequest> {
        None
    }
    fn drag_start_failed(&mut self) {}
}

impl<A: 'static> HostService for HostServiceBox<A> {
    fn namespaces(&self) -> Vec<String> {
        self.service.registry.namespaces()
    }

    fn has_route(&self, namespace: &str, path: &[&str]) -> bool {
        self.service.registry.has_route(namespace, path)
    }

    fn serve(&mut self, request: Request, responder: CommandResponder) {
        let invoke = matches!(&request.call, Call::Invoke { .. });
        let now_ms = self.service.runtime.now_ms();
        if let Some(callback) = &mut self.command {
            callback(&mut self.service.state, now_ms);
        }
        self.service.serve_ipc(IpcRequest { request, responder });
        if invoke {
            self.bump_fallback_bindings();
        }
        if self.window_fingerprints.is_none() {
            self.redraw_pending = true;
        }
    }

    fn attach_wake(&mut self, control: RuntimeControl) {
        if let Some(callback) = &mut self.wake_attach {
            callback(&mut self.service.state, control);
        }
    }

    fn poll(&mut self) {
        let now_ms = self
            .redraw_on_deadline
            .then(|| self.service.runtime.now_ms());
        let first_redraw = self.redraw_on_deadline && !self.deadline_valid.get();
        let cached_due = self.redraw_on_deadline
            && self
                .cached_deadline
                .get()
                .is_some_and(|deadline| deadline <= now_ms.unwrap_or_default());
        let deadline_before = if self.redraw_on_deadline && !first_redraw && !cached_due {
            self.deadline
                .as_ref()
                .and_then(|callback| callback(&self.service.state))
        } else {
            self.cached_deadline.get()
        };
        let _ = self.service.poll(Some(Duration::ZERO));
        if let Some(callback) = &self.fingerprint {
            let revision = self
                .fingerprint_revision
                .as_ref()
                .map(|callback| callback(&self.service.state));
            let recompute = self.last_fingerprint.is_none()
                || self.fingerprint_revision.is_none()
                || revision != self.last_fingerprint_revision;
            if recompute {
                let current = callback(&self.service.state);
                if self.last_fingerprint != Some(current) {
                    self.last_fingerprint = Some(current);
                    self.redraw_pending = true;
                }
                self.last_fingerprint_revision = revision;
            }
        }
        let window_fingerprints = self
            .window_fingerprints
            .as_ref()
            .map(|callback| callback(&self.service.state));
        let mut dirty_changed = false;
        if let Some(current) = window_fingerprints {
            for (key, fingerprint) in current {
                if self.last_window_fingerprints.get(key) != Some(&fingerprint) {
                    self.last_window_fingerprints
                        .insert(key.to_string(), fingerprint);
                    self.dirty_windows.insert(key.to_string());
                    dirty_changed = true;
                }
            }
        }
        if self
            .force_redraw
            .as_ref()
            .is_some_and(|callback| callback(&self.service.state))
        {
            self.redraw_pending = true;
        }
        let now_ms = now_ms.unwrap_or_default();
        let due = self.redraw_on_deadline
            && (first_redraw
                || cached_due
                || deadline_before.is_some_and(|deadline| deadline <= now_ms));
        let state_changed = self.redraw_pending;
        let deadline_after = if !self.redraw_on_deadline || due || state_changed {
            let deadline = self
                .deadline
                .as_ref()
                .and_then(|callback| callback(&self.service.state));
            self.cached_deadline.set(deadline);
            self.deadline_valid.set(true);
            deadline
        } else {
            self.cached_deadline.set(deadline_before);
            self.deadline_valid.set(true);
            deadline_before
        };
        if self.redraw_on_deadline
            && (due || deadline_after.is_some_and(|deadline| deadline <= now_ms))
        {
            self.redraw_pending = true;
        }
        if state_changed || dirty_changed {
            self.bump_fallback_bindings();
        }
    }

    fn take_redraw(&mut self) -> bool {
        std::mem::replace(&mut self.redraw_pending, false)
    }

    fn take_dirty_windows(&mut self) -> Option<Vec<String>> {
        self.window_fingerprints.as_ref()?;
        Some(
            std::mem::take(&mut self.dirty_windows)
                .into_iter()
                .collect(),
        )
    }

    fn next_wake_ms(&mut self) -> Option<u64> {
        if self
            .wake_pending
            .as_ref()
            .is_some_and(|callback| callback(&self.service.state))
        {
            return Some(0);
        }
        let app_deadline = if self.deadline_valid.get() {
            self.cached_deadline.get()
        } else {
            let deadline = self
                .deadline
                .as_ref()
                .and_then(|callback| callback(&self.service.state));
            self.cached_deadline.set(deadline);
            self.deadline_valid.set(true);
            deadline
        };
        let hook_deadline = if self.hook_deadline {
            self.service.next_deadline_ms()
        } else {
            None
        };
        let deadline = [app_deadline, hook_deadline].into_iter().flatten().min()?;
        Some(deadline.saturating_sub(self.service.runtime.now_ms()))
    }

    fn take_unload_request(&mut self) -> bool {
        self.take_unload
            .as_mut()
            .is_some_and(|callback| callback(&mut self.service.state))
    }

    fn take_quit_request(&mut self) -> bool {
        self.take_quit
            .as_mut()
            .is_some_and(|callback| callback(&mut self.service.state))
    }

    fn shutdown(&mut self) {
        if let Some(callback) = &mut self.shutdown {
            callback(&mut self.service.state);
        }
    }

    fn begin_shutdown(&mut self) -> bool {
        let now_ms = self.service.runtime.now_ms();
        self.begin_shutdown
            .as_mut()
            .is_some_and(|callback| callback(&mut self.service.state, now_ms))
    }

    fn restore_session(&mut self) {
        if let Some(callback) = self.restore.take() {
            callback(&mut self.service.state);
        }
        self.bump_fallback_bindings();
    }

    fn window_bindings(&self) -> Vec<WindowBinding> {
        self.windows
            .as_ref()
            .map(|callback| callback(&self.service.state))
            .unwrap_or_default()
    }

    fn window_bindings_revision(&self) -> Option<u64> {
        match &self.bindings_revision {
            Some(callback) => callback(&self.service.state),
            None => Some(self.fallback_bindings_revision),
        }
    }

    fn window_event(&mut self, key: &str, event: &WindowEvent) {
        if let Some(callback) = &mut self.window_event {
            callback(&mut self.service.state, key, event);
        }
        self.bump_fallback_bindings();
    }

    fn render_window(
        &mut self,
        key: &str,
        width: u32,
        height: u32,
        scale: f64,
    ) -> Result<ImageSurface, String> {
        match &mut self.render {
            Some(callback) => callback(&mut self.service.state, key, width, height, scale),
            None => Err("window rendering is not supported for this app".to_string()),
        }
    }

    fn output_event(&mut self, event: &OutputEvent) {
        if let Some(callback) = &mut self.output {
            callback(&mut self.service.state, event);
        }
        self.bump_fallback_bindings();
    }

    fn pointer_cursor(&self, key: &str, x: f64, y: f64) -> CursorRole {
        self.pointer_cursor
            .as_ref()
            .map(|callback| callback(&self.service.state, key, x, y))
            .unwrap_or(CursorRole::Default)
    }

    fn take_drag_start(&mut self) -> Option<DragStartRequest> {
        self.take_drag_start
            .as_mut()
            .and_then(|callback| callback(&mut self.service.state))
    }

    fn drag_start_failed(&mut self) {
        if let Some(callback) = &mut self.drag_start_failed {
            callback(&mut self.service.state);
        }
    }
}

struct ServiceWindowApp<'a> {
    service: &'a mut dyn HostService,
}

impl WindowApplication for ServiceWindowApp<'_> {
    fn window_bindings(&self) -> Vec<WindowBinding> {
        self.service.window_bindings()
    }

    fn window_bindings_revision(&self) -> Option<u64> {
        self.service.window_bindings_revision()
    }

    fn window_event(&mut self, key: &str, event: &WindowEvent) {
        self.service.window_event(key, event);
    }

    fn render_window(
        &mut self,
        key: &str,
        width: u32,
        height: u32,
        scale: f64,
    ) -> Result<ImageSurface, String> {
        self.service.render_window(key, width, height, scale)
    }

    fn output_event(&mut self, event: &OutputEvent) {
        self.service.output_event(event);
    }

    fn pointer_cursor(&self, key: &str, x: f64, y: f64) -> CursorRole {
        self.service.pointer_cursor(key, x, y)
    }

    fn take_drag_start(&mut self) -> Option<DragStartRequest> {
        self.service.take_drag_start()
    }

    fn drag_start_failed(&mut self) {
        self.service.drag_start_failed();
    }
}

#[cfg(test)]
mod tests;
