//! Files app state, window registry, lazily started listing results and
//! promptd completion.

mod drag;
mod fingerprint;
mod gesture;
mod input;
mod restore;
mod window;

use std::collections::BTreeSet;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};
use tinshell_ui::DOUBLE_CLICK_MS;

use cairo::ImageSurface;
use tinshell_app::session::{
    CloseMode, PlacementWindow, STATE_WRITE_DEBOUNCE_MS, WindowGeometry, WindowRecord,
    WindowSession, resolve_placement,
};
use tinshell_app::{
    AppEnv, AppError, AxisSource, CommandRegistry, ConfigApp, DragAction, DragStartRequest,
    FileClipboard, KeyModifiers, OutputEvent, OutputInfo, PointerKind, Service, ServiceError,
    ServiceHooks, SystemFileClipboard, TouchPhase, WindowApplication, WindowBinding, WindowEvent,
    register_config_commands,
};
use tinshell_config::ConfigStore;
use tinshell_draw::{Point, Rect};
use tinshell_ui::input::{Key, Modifiers};
use tinshell_ui::scroll::{ScrollSource, ScrollState, Scrollbar, ScrollbarHit};
use tinshell_ui::{CursorRole, WidgetId};
use tinshell_window::{WindowAppId, WindowSpec};

use crate::actions::{
    ProcessRunner, PromptRequest, RowAction, RunResult, SystemRunner, confirm_accepted,
    launch_row_action, prompt_input, router_path,
};
use crate::browser::{
    BrowserControl, BrowserKeyOutcome, BrowserOptions, BrowserRegistry, BrowserWindow,
    ControlOutcome, DragGhostVisual, DropAction, DropHoverTarget, SwipeDirection, TrashConfig,
    is_directory_entry,
};
use crate::commands;
use crate::config;
use crate::fs::{SortPolicy, absolute_path};
use crate::listing::ListingHub;
use crate::preview::{PreviewSettings, PreviewStore};
use crate::session::{FILES_PLACEMENT_POLL_MS, FilesSession, FilesWindowPayload};
use crate::state::{FilesState, migrate_legacy_view_keys};
use crate::style::FilesStyle;
use tinshell_ui::file_browser::SortKey;

use tinshell_ui::file_browser::{ColumnResize, ColumnResizeBoundary};

#[derive(Debug, Clone, Copy)]
struct ColumnDrag {
    window_id: u64,
    resize: ColumnResize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScrollbarTarget {
    Listing,
    PreviewDetails,
    BreadcrumbHorizontal,
}

#[derive(Debug, Clone, Copy)]
struct ScrollbarDrag {
    window_id: u64,
    target: ScrollbarTarget,
    grab_offset: f64,
}

#[derive(Debug, Clone, Copy)]
struct PathScrollDrag {
    window_id: u64,
    start_x: f64,
    start_offset: f64,
    moved: bool,
}

const DRAG_THRESHOLD_PX: f64 = 8.0;

#[derive(Debug, Clone)]
struct InternalDrag {
    window_id: u64,
    press_index: usize,
    start_x: f64,
    start_y: f64,
    last_x: f64,
    last_y: f64,
    paths: Vec<String>,
    emoji: &'static str,
    count: usize,
    started: bool,
    wayland_requested: bool,
    serial: u32,
    pressed_selected: bool,
}

/// Positive touchpad dx scrolls right, so it maps to forward and negative dx
/// to back; the gesture commits on the axis stop frame.
const SWIPE_AXIS_LOCK_PX: f64 = 24.0;
const SWIPE_NAV_THRESHOLD_PX: f64 = 100.0;
const SWIPE_AXIS_DOMINANCE: f64 = 1.5;
const SWIPE_TIMEOUT_MS: u64 = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SwipeAxis {
    Undecided,
    Horizontal,
    Vertical,
}

fn swipe_direction_for_dx(dx: f64) -> Option<SwipeDirection> {
    if dx > 0.0 {
        Some(SwipeDirection::Forward)
    } else if dx < 0.0 {
        Some(SwipeDirection::Back)
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct SwipeGesture {
    window_id: u64,
    dx_total: f64,
    dy_total: f64,
    dx_active: f64,
    axis: SwipeAxis,
    direction: Option<SwipeDirection>,
    last_timestamp_ms: u64,
}

/// One promptd request waiting for its completion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingPrompt {
    pub id: u64,
    pub request: PromptRequest,
}

/// One files browser instance: config, view state, windows and prompts.
pub struct FilesApp {
    pub env: AppEnv,
    pub config: ConfigStore,
    pub state: FilesState,
    pub preview_store: PreviewStore,
    pub session: FilesSession,
    pub hypr: Box<dyn tinshell_app::HyprlandBridge>,
    pub outputs: Vec<OutputInfo>,
    now: u64,
    last_session: WindowSession,
    snapshot_deadline: Option<u64>,
    preview_dirty: Arc<AtomicBool>,
    pub registry: BrowserRegistry,
    pub hub: ListingHub,
    pub pending_prompts: Vec<PendingPrompt>,
    pub file_clipboard: Vec<String>,
    pub file_clipboard_backend: Box<dyn FileClipboard>,
    pub runner: Box<dyn ProcessRunner>,
    next_prompt_id: u64,
    unload_requested: bool,
    pointer_pressed_control: Option<(u64, u64)>,
    divider_dragging: bool,
    divider_drag: Option<(u64, tinshell_ui::preview_divider::PreviewDividerDrag)>,
    column_drag: Option<ColumnDrag>,
    scrollbar_drag: Option<ScrollbarDrag>,
    path_drag: Option<PathScrollDrag>,
    pressed_path_caret: Option<(u64, usize)>,
    preview_touch: Option<(u64, f64, f64)>,
    path_touch: Option<(u64, f64, f64)>,
    swipe: Option<SwipeGesture>,
    status_rename_drag: Option<(u64, usize)>,
    path_edit_drag: Option<(u64, usize)>,
    last_row_press: Option<(u64, usize, Instant)>,
    drag: Option<InternalDrag>,
    pending_drag_start: Option<DragStartRequest>,
    prompt_inflight: Option<(PendingPrompt, Receiver<Result<RunResult, String>>)>,
}

const PROMPT_TIMEOUT_MS: u64 = 600_000;

#[cfg(not(test))]
fn default_hyprland() -> Box<dyn tinshell_app::HyprlandBridge> {
    Box::<tinshell_app::SystemHyprland>::default()
}

#[cfg(test)]
fn default_hyprland() -> Box<dyn tinshell_app::HyprlandBridge> {
    Box::new(UnavailableHyprland)
}

#[cfg(test)]
struct UnavailableHyprland;

#[cfg(test)]
impl tinshell_app::HyprlandBridge for UnavailableHyprland {
    fn eval(&mut self, _code: &str) -> Result<(), String> {
        Err("hyprland unavailable".to_string())
    }

    fn clients(&mut self) -> Result<Vec<tinshell_app::HyprClient>, String> {
        Err("hyprland unavailable".to_string())
    }

    fn dispatch(&mut self, _lua: &str) -> Result<(), String> {
        Err("hyprland unavailable".to_string())
    }
}

const POINTER_PRIMARY: u32 = 0x110;
const HIT_PATH_ENTRY: u64 = 9;
const HIT_LIST: u64 = 10;
const HIT_STATUS: u64 = 11;
const HIT_STATUS_NAME: u64 = 12;
const HIT_PREVIEW_DETAILS: u64 = 13;
const HIT_SEGMENT_BASE: u64 = crate::render::PATH_SEGMENT_HIT_BASE;
const HIT_SEGMENT_END: u64 = crate::render::PATH_SEGMENT_HIT_END;
const HIT_COLUMN_HEADER: u64 = 200;
const HIT_PREVIEW_OPEN: u64 = 300;
const HIT_PREVIEW_DIVIDER: u64 = 400;
const HIT_HEADER_ABSORB: u64 = crate::render::HEADER_ABSORB_HIT_ID;
const HIT_BREADCRUMB_MENU: u64 = crate::render::BREADCRUMB_MENU_HIT_ID;
const HIT_BREADCRUMB_ROW_BASE: u64 = crate::render::BREADCRUMB_ROW_HIT_BASE;
const HIT_ROW_BASE: u64 = 1000;
const PATH_DRAG_THRESHOLD: f64 = 4.0;
#[cfg(test)]
const PANED_STRIP: f64 = 9.0;

impl FilesApp {
    pub fn mount(env: AppEnv, args: &[String]) -> Result<Self, AppError> {
        let deployment = env.paths.deployment;
        let mut config = config::open(&env.paths);
        let mut state = FilesState::for_paths(&env.paths);
        migrate_legacy_view_keys(&mut config, &mut state);
        let last_session = state.session();
        let app_id = env.identity.app_id(WindowAppId::Files);
        let preview_store = PreviewStore::for_paths(&env.paths);
        let preview_dirty = Arc::new(AtomicBool::new(false));
        let dirty_flag = Arc::clone(&preview_dirty);
        let _ = preview_store.subscribe(move |_| {
            dirty_flag.store(true, Ordering::SeqCst);
        });
        let mut app = Self {
            env,
            config,
            state,
            preview_store,
            session: FilesSession::new(app_id),
            hypr: default_hyprland(),
            outputs: Vec::new(),
            now: 0,
            last_session,
            snapshot_deadline: None,
            preview_dirty,
            registry: BrowserRegistry::new(),
            hub: ListingHub::new(),
            pending_prompts: Vec::new(),
            file_clipboard: Vec::new(),
            file_clipboard_backend: Box::new(SystemFileClipboard::new(deployment)),
            runner: Box::<SystemRunner>::default(),
            next_prompt_id: 1,
            unload_requested: false,
            pointer_pressed_control: None,
            divider_dragging: false,
            divider_drag: None,
            column_drag: None,
            scrollbar_drag: None,
            path_drag: None,
            pressed_path_caret: None,
            preview_touch: None,
            path_touch: None,
            swipe: None,
            status_rename_drag: None,
            path_edit_drag: None,
            last_row_press: None,
            drag: None,
            pending_drag_start: None,
            prompt_inflight: None,
        };
        if !args.is_empty() {
            let path = if args[0] == "open" && args.len() > 1 {
                Some(args[1..].join(" "))
            } else {
                None
            };
            app.open_path(path.as_deref());
        }
        Ok(app)
    }

    pub fn register_commands(&mut self) -> CommandRegistry<Self> {
        let mut registry = CommandRegistry::new("files");
        commands::register(&mut registry);
        register_config_commands(&mut registry, true);
        // Override the shared config routes so live-tier sets and reloads
        // reach every open window. The shared handlers still answer the call.
        registry.register(&["config", "set"], commands::config_set_with_refresh);
        registry.register(&["config", "reload"], commands::config_reload_with_refresh);
        registry
    }

    pub fn set_runner(&mut self, runner: Box<dyn ProcessRunner>) {
        self.runner = runner;
    }

    pub fn set_file_clipboard(&mut self, backend: Box<dyn FileClipboard>) {
        self.file_clipboard_backend = backend;
    }

    pub fn set_hyprland(&mut self, hypr: Box<dyn tinshell_app::HyprlandBridge>) {
        self.hypr = hypr;
    }

    pub fn show_hidden(&self) -> bool {
        self.state.show_hidden(&self.config)
    }

    fn home_string(&self) -> String {
        self.env.paths.home.to_string_lossy().into_owned()
    }

    fn data_home_string(&self) -> String {
        self.env.paths.data_home.to_string_lossy().into_owned()
    }

    pub fn startup_dir(&self) -> String {
        let configured = self
            .config
            .get("startup.dir")
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.is_empty())
            .unwrap_or("~");
        absolute_path(configured, &self.home_string())
    }

    fn resolve_target(&self, path: Option<&str>) -> String {
        match path {
            Some(raw) => absolute_path(raw, &self.home_string()),
            None => self.startup_dir(),
        }
    }

    fn window_options(&self) -> BrowserOptions {
        BrowserOptions {
            width: self
                .config
                .get("window.width")
                .and_then(serde_json::Value::as_f64)
                .unwrap_or(620.0),
            height: self
                .config
                .get("window.height")
                .and_then(serde_json::Value::as_f64)
                .unwrap_or(390.0),
            style: FilesStyle::from_store(&self.config),
            home: self.home_string(),
            data_home: self.data_home_string(),
            preview_settings: self.preview_store.settings(),
            policy: SortPolicy::from_store(&self.config),
            show_hidden: self.show_hidden(),
            trash: TrashConfig::from_store(&self.config),
            reload_debounce_ms: self
                .config
                .get("timing.reloadDebounceMs")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(300),
        }
    }

    fn record_window_id(&mut self, id: u64) {
        let _ = self.state.set_next_window_id(id.saturating_add(1));
    }

    fn allocate_window_id(&mut self) -> u64 {
        let mut candidate = self.state.next_window_id().max(self.registry.next_id());
        loop {
            let key = format!("files-{candidate}");
            if !self
                .registry
                .windows()
                .iter()
                .any(|window| window.key == key)
            {
                self.registry.reserve_id(candidate);
                self.record_window_id(candidate);
                return candidate;
            }
            candidate = candidate.saturating_add(1);
        }
    }

    /// Create one browser window at `path` and start its listing.
    pub fn create_window(&mut self, path: &str) -> u64 {
        let id = self.allocate_window_id();
        let key = format!("files-{id}");
        let mut window = BrowserWindow::new(id, path, self.window_options());
        window.key = key.clone();
        window.title = key.clone();
        window.frame.present();
        window.start_listing(&self.hub);
        self.registry.push(window);
        self.session.track_window(&key, key.clone(), None, self.now);
        id
    }

    /// Surface the active browser and navigate it, creating one when none is
    /// open.
    pub fn open_path(&mut self, path: Option<&str>) {
        let target = self.resolve_target(path);
        if let Some(id) = self.registry.active_id() {
            if let Some(window) = self.registry.get_mut(id) {
                window.frame.present();
            }
            self.registry.focus(id);
            if let Some(window) = self.registry.get_mut(id)
                && window.path != target
            {
                window.navigate(&target, &self.hub);
            }
            return;
        }
        self.create_window(&target);
    }

    /// Always create another independent browser window.
    pub fn new_window(&mut self, path: Option<&str>) {
        let target = self.resolve_target(path);
        self.create_window(&target);
    }

    pub fn close_active_window(&mut self) -> bool {
        let Some(id) = self.registry.active().map(|window| window.id) else {
            return false;
        };
        self.close_window(id)
    }

    /// Close one browser window by id through its teardown path.
    pub fn close_window(&mut self, id: u64) -> bool {
        self.close_window_with_mode(id, CloseMode::User)
    }

    /// Close one window, removing its persisted record only for a user close.
    pub fn close_window_with_mode(&mut self, id: u64, mode: CloseMode) -> bool {
        let Some(mut window) = self.registry.remove(id) else {
            return false;
        };
        self.cancel_swipe_for_window(id);
        let key = window.key.clone();
        window.teardown();
        if mode.removes_record() {
            let _ = self.session.untrack_window(&key, self.hypr.as_mut());
            self.persist_session_now();
        } else {
            let _ = self.session.untrack_window(&key, self.hypr.as_mut());
        }
        if self.registry.is_empty() {
            self.unload_requested = true;
        }
        true
    }

    /// True when the last window closed and the host should arm idle unload.
    pub fn take_unload_request(&mut self) -> bool {
        std::mem::take(&mut self.unload_requested)
    }

    /// Close every window and preserve its session record for restore.
    pub fn close_all_windows(&mut self) {
        if !self.registry.is_empty() {
            self.flush_session_now();
        }
        self.session.reset();
        self.snapshot_deadline = None;
        self.last_session = self.state.session();
        self.registry.close_all();
        self.pending_prompts.clear();
        self.prompt_inflight = None;
        self.path_drag = None;
        self.pressed_path_caret = None;
        self.path_touch = None;
        self.preview_touch = None;
        self.column_drag = None;
        self.divider_dragging = false;
        self.divider_drag = None;
        self.status_rename_drag = None;
        self.path_edit_drag = None;
    }

    /// Apply config, state and preview settings to every open window.
    pub fn refresh_all(&mut self) {
        self.preview_dirty.store(false, Ordering::SeqCst);
        let policy = SortPolicy::from_store(&self.config);
        let show_hidden = self.show_hidden();
        let preview_settings = self.preview_store.settings();
        let trash = TrashConfig::from_store(&self.config);
        for window in self.registry.windows_mut() {
            window.sync_live(policy, show_hidden, preview_settings, trash);
        }
    }

    /// Refresh every open window when the shared preview store changed.
    pub fn sync_preview_from_store(&mut self) -> bool {
        if !self.preview_dirty.swap(false, Ordering::SeqCst) {
            return false;
        }
        self.refresh_all();
        true
    }

    /// Toggle the hidden filter, persist it and re-filter every window.
    pub fn toggle_hidden(&mut self) -> bool {
        let next = !self.show_hidden();
        self.state.set_show_hidden(next);
        for window in self.registry.windows_mut() {
            window.set_show_hidden(next);
        }
        next
    }

    /// Drain finished background listings into their windows.
    pub fn poll_listings(&mut self) {
        for message in self.hub.drain() {
            self.registry.apply_listing(message);
        }
    }

    /// Drain finished background preview loads into their windows.
    pub fn poll_previews(&mut self) {
        for window in self.registry.windows_mut() {
            window.poll_preview();
        }
    }

    /// Wait up to `timeout` for running preview loads to land.
    pub fn wait_for_previews(&mut self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            self.poll_previews();
            let busy = self
                .registry
                .windows()
                .iter()
                .any(|window| window.preview.is_loading());
            if !busy {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Wait up to `timeout` for running listings to land.
    pub fn wait_for_listings(&mut self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            self.poll_listings();
            let busy = self.registry.windows().iter().any(|window| window.loading);
            if !busy {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Advance monitor, debounce and preview loading state for every window.
    pub fn tick(&mut self, now_ms: u64) {
        self.now = now_ms;
        self.sync_preview_from_store();
        self.poll_listings();
        self.poll_previews();
        let count = self.registry.windows().len();
        for index in 0..count {
            let hub = &self.hub;
            self.registry.windows_mut()[index].tick(now_ms, hub);
        }
        self.poll_listings();
        self.poll_previews();
        let session_tick = self
            .session
            .tick(now_ms, self.hypr.as_mut(), FILES_PLACEMENT_POLL_MS);
        if session_tick.dirty {
            self.persist_session_now();
        }
        self.schedule_session_snapshot(now_ms);
    }

    fn session_deadlines(&self) -> impl Iterator<Item = u64> {
        [
            self.snapshot_deadline,
            self.session.poll_deadline(),
            self.session.write_deadline(),
            self.session.failsafe_deadline(),
        ]
        .into_iter()
        .flatten()
    }

    fn has_session_work(&self) -> bool {
        self.snapshot_deadline.is_some()
            || self.session.poll_deadline().is_some()
            || self.session.write_deadline().is_some()
            || self.session.failsafe_deadline().is_some()
    }

    fn build_session(&self) -> WindowSession {
        let context = self.session.context();
        let mut windows = Vec::new();
        for window in self
            .registry
            .windows()
            .iter()
            .filter(|window| !window.destroyed)
        {
            let mut geometry = self
                .session
                .geometry(&window.key)
                .cloned()
                .filter(WindowGeometry::is_valid)
                .unwrap_or_else(|| {
                    WindowGeometry::new(0.0, 0.0, window.width.max(1.0), window.height.max(1.0))
                });
            if geometry.output_name.is_none() && geometry.output_description.is_none() {
                let output = context
                    .outputs
                    .iter()
                    .find(|output| output.center_inside(&geometry))
                    .or_else(|| {
                        context
                            .outputs
                            .iter()
                            .find(|output| output.contains(&geometry))
                    });
                if let Some(output) = output {
                    geometry.output_name = output.name.clone();
                    geometry.output_description = output.description.clone();
                }
            }
            let payload = FilesWindowPayload::capture(window);
            windows.push(
                WindowRecord::new(window.key.clone(), window.title.clone(), geometry)
                    .with_state(payload.to_value()),
            );
        }
        let active = self
            .registry
            .active()
            .filter(|window| !window.destroyed)
            .map(|window| window.key.clone());
        WindowSession { windows, active }
    }

    fn schedule_session_snapshot(&mut self, now_ms: u64) {
        let snapshot = self.build_session();
        if snapshot == self.last_session {
            self.snapshot_deadline = None;
            return;
        }
        match self.snapshot_deadline {
            None => {
                self.snapshot_deadline = Some(now_ms.saturating_add(STATE_WRITE_DEBOUNCE_MS));
            }
            Some(deadline) if now_ms >= deadline => {
                self.persist_session_now();
            }
            Some(_) => {}
        }
    }

    /// Write the current window session to the validated state store.
    pub(crate) fn persist_session_now(&mut self) {
        let session = self.build_session();
        if session != self.last_session || self.state.session() != session {
            let _ = self.state.set_session(&session);
        }
        self.last_session = session;
        self.snapshot_deadline = None;
    }

    /// Sample live geometry and write the session synchronously.
    pub(crate) fn flush_session_now(&mut self) {
        self.session.flush(self.hypr.as_mut());
        self.persist_session_now();
    }

    pub fn queue_prompt(&mut self, request: PromptRequest) -> u64 {
        let id = self.next_prompt_id;
        self.next_prompt_id += 1;
        self.pending_prompts.push(PendingPrompt { id, request });
        id
    }

    fn queue_new_folder_prompt(&mut self, window_id: u64) -> Option<u64> {
        let request = self.registry.get(window_id)?.new_folder_prompt();
        Some(self.queue_prompt(request))
    }

    fn apply_prompt_result(&mut self, request: PromptRequest, result: Result<RunResult, String>) {
        let window_id = request.window_id();
        match result {
            Err(_) => {
                if let Some(window) = self.registry.get_mut(window_id) {
                    window.set_error(Some(request.failure_message()));
                }
            }
            Ok(result) => match request {
                PromptRequest::ConfirmTrash {
                    path, use_trash, ..
                } => {
                    if confirm_accepted(&result.stdout) {
                        let hub = &self.hub;
                        if let Some(window) = self.registry.get_mut(window_id) {
                            let _ = window.remove_entry(&path, use_trash, hub);
                        }
                    }
                }
                PromptRequest::NewFolder { .. } => {
                    if let Some(name) = prompt_input(&result.stdout) {
                        let hub = &self.hub;
                        let error = match self.registry.get_mut(window_id) {
                            Some(window) => window.mkdir(&name, hub).err(),
                            None => None,
                        };
                        if let Some(error) = error
                            && let Some(window) = self.registry.get_mut(window_id)
                        {
                            window.set_error(Some(error));
                        }
                    }
                }
            },
        }
    }

    /// Run one pending prompt through `runner` and apply its answer.
    pub fn run_prompt(&mut self, id: u64, runner: &mut dyn ProcessRunner) -> Result<(), String> {
        let Some(index) = self
            .pending_prompts
            .iter()
            .position(|prompt| prompt.id == id)
        else {
            return Err("no prompt".to_string());
        };
        let request = self.pending_prompts[index].request.clone();
        self.pending_prompts.remove(index);
        let router = router_path(&self.home_string());
        let argv = request.argv(&router);
        let result = runner.run(&argv, None);
        self.apply_prompt_result(request, result);
        Ok(())
    }

    /// Run queued prompts off the event loop so a dialog in the same host
    /// does not deadlock the loop that serves it.
    pub fn process_prompts(&mut self) {
        if let Some((_, receiver)) = &self.prompt_inflight {
            match receiver.try_recv() {
                Ok(result) => {
                    if let Some((prompt, _)) = self.prompt_inflight.take() {
                        self.apply_prompt_result(prompt.request, result);
                    }
                }
                Err(TryRecvError::Disconnected) => {
                    if let Some((prompt, _)) = self.prompt_inflight.take() {
                        self.apply_prompt_result(
                            prompt.request,
                            Err("prompt runner stopped".to_string()),
                        );
                    }
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if self.prompt_inflight.is_none() && !self.pending_prompts.is_empty() {
            let prompt = self.pending_prompts.remove(0);
            let router = router_path(&self.home_string());
            let argv = prompt.request.argv(&router);
            let (sender, receiver) = channel();
            let spawned = std::thread::Builder::new()
                .name("tinshell-files-prompt".to_string())
                .spawn(move || {
                    let mut runner = SystemRunner;
                    let result = runner.run(&argv, Some(PROMPT_TIMEOUT_MS));
                    let _ = sender.send(result);
                });
            if spawned.is_ok() {
                self.prompt_inflight = Some((prompt, receiver));
            } else {
                self.apply_prompt_result(
                    prompt.request,
                    Err("prompt runner unavailable".to_string()),
                );
            }
        }
    }

    /// Queue or execute trashing the active window's selection.
    pub fn trash_active(&mut self) -> Result<(), String> {
        let Some(window) = self.registry.active_mut() else {
            return Err("no window".to_string());
        };
        let paths: Vec<String> = window
            .selected_entries()
            .into_iter()
            .map(|entry| entry.path.clone())
            .collect();
        if paths.is_empty() {
            return Ok(());
        }
        let use_trash = window.trash.use_trash;
        if window.trash.confirm {
            window.request_trash_selected(use_trash)?;
            return Ok(());
        }
        let window_id = window.id;
        let hub = &self.hub;
        if let Some(window) = self.registry.get_mut(window_id) {
            window.remove_entries(&paths, use_trash, hub)?;
        }
        Ok(())
    }

    fn trash_window(&mut self, window_id: u64) {
        let Some(window) = self.registry.get_mut(window_id) else {
            return;
        };
        let paths: Vec<String> = window
            .selected_entries()
            .into_iter()
            .map(|entry| entry.path.clone())
            .collect();
        if paths.is_empty() {
            return;
        }
        let use_trash = window.trash.use_trash;
        if window.trash.confirm {
            let _ = window.request_trash_selected(use_trash);
            return;
        }
        let hub = &self.hub;
        if let Some(window) = self.registry.get_mut(window_id) {
            let _ = window.remove_entries(&paths, use_trash, hub);
        }
    }

    /// Attach listing delivery and directory-monitor timers to the shared
    /// service loop. Idle hosts with no browser windows do no timer work.
    pub fn attach_service_hooks(service: &mut Service<Self>) {
        service.set_hooks(
            ServiceHooks::new()
                .with_poll(|app: &mut Self| {
                    app.sync_preview_from_store();
                    app.poll_listings();
                    app.poll_previews();
                    app.process_prompts();
                })
                .with_tick(|app: &mut Self, now_ms: u64| {
                    if !app.registry.is_empty() || app.has_session_work() {
                        app.tick(now_ms);
                    }
                }),
        );
    }

    /// Wrap the app in the shared service loop with listing and monitor
    /// timers attached.
    pub fn service(mut self) -> Result<Service<Self>, ServiceError> {
        let registry = self.register_commands();
        let mut service = Service::new(self, registry)?;
        Self::attach_service_hooks(&mut service);
        Ok(service)
    }

    /// Next monitor scan, debounce, snapshot or placement deadline.
    pub fn next_deadline_ms(&self) -> Option<u64> {
        self.registry
            .windows()
            .iter()
            .flat_map(|window| {
                [
                    window.debounce.deadline(),
                    window.monitor.next_deadline_ms(),
                    window.preview_deadline_ms(),
                    window.drop_pulse_deadline_ms(),
                    window.popup_deadline_ms(self.now),
                    window.flick_deadline_ms(self.now),
                ]
            })
            .flatten()
            .chain(
                self.registry
                    .windows()
                    .iter()
                    .filter_map(|window| window.listing_scrollbar_deadline_ms(self.now)),
            )
            .chain(self.session_deadlines())
            .chain(
                (self.build_session() != self.last_session && self.snapshot_deadline.is_none())
                    .then_some(0),
            )
            .min()
    }

    /// Launch one resolved action and report a launch failure on the window.
    pub fn launch_action(&mut self, window_id: u64, action: &RowAction) -> Result<(), String> {
        let router = router_path(&self.home_string());
        let result = launch_row_action(action, &router, self.runner.as_mut());
        if let Err(error) = &result
            && let Some(window) = self.registry.get_mut(window_id)
        {
            window.set_error(Some(error.clone()));
        }
        result
    }

    /// Activate a row by pointer index; directories navigate in place.
    pub fn activate_row(&mut self, window_id: u64, index: usize) -> Option<RowAction> {
        let action = {
            let hub = &self.hub;
            self.registry.get_mut(window_id)?.activate_row(index, hub)
        };
        if let Some(action) = &action {
            let _ = self.launch_action(window_id, action);
        }
        action
    }

    fn open_breadcrumb_menu(&mut self, window_id: u64, arrow_index: usize) {
        let Some(window) = self.registry.get_mut(window_id) else {
            return;
        };
        window.now_ms = self.now;
        window.open_breadcrumb_menu(arrow_index);
        let layout = crate::render::compute_layout(window);
        let (Some(menu), Some(menu_layout)) =
            (window.breadcrumb_menu.as_mut(), layout.breadcrumb_menu)
        else {
            return;
        };
        tinshell_ui::path_navigator::reveal_breadcrumb_popup_current(menu, &menu_layout);
    }

    fn activate_segment_hit(&mut self, window_id: u64, index: usize) {
        let target = self.registry.get(window_id).and_then(|window| {
            crate::render::compute_layout(window)
                .segments
                .get(index)
                .map(|segment| segment.target.clone())
        });
        match target {
            Some(target) if !target.is_empty() => self.click_segment(window_id, &target),
            Some(_) => self.open_breadcrumb_menu(window_id, index),
            None => {}
        }
    }

    /// Navigate from a path bar segment click.
    pub fn click_segment(&mut self, window_id: u64, target: &str) {
        let hub = &self.hub;
        if let Some(window) = self.registry.get_mut(window_id) {
            window.hover_segment = None;
            window.navigate_segment(target, hub);
        }
    }

    /// Run the preview pane's open action for the item it holds.
    pub fn activate_preview_open(&mut self, window_id: u64, path: &str) -> Option<RowAction> {
        let action = {
            let hub = &self.hub;
            self.registry
                .get_mut(window_id)?
                .preview_open_action(path, hub)
        };
        if let Some(action) = &action {
            let _ = self.launch_action(window_id, action);
        }
        action
    }

    /// Handle one key release on a browser window.
    pub fn handle_key_release(&mut self, window_id: u64, key: Key) -> BrowserKeyOutcome {
        let hub = &self.hub;
        match self.registry.get_mut(window_id) {
            Some(window) => window.handle_key_release(key, hub),
            None => BrowserKeyOutcome::None,
        }
    }

    /// Handle one key press on a browser window.
    pub fn handle_key(
        &mut self,
        window_id: u64,
        key: Key,
        modifiers: Modifiers,
    ) -> BrowserKeyOutcome {
        self.cancel_swipe_for_window(window_id);
        let before_scroll = self
            .registry
            .get(window_id)
            .map(|window| window.scroll.offset);
        let outcome = {
            let hub = &self.hub;
            match self.registry.get_mut(window_id) {
                Some(window) => window.handle_key(key, modifiers, hub),
                None => return BrowserKeyOutcome::None,
            }
        };
        let now_ms = self.now;
        if let Some(window) = self.registry.get_mut(window_id)
            && Some(window.scroll.offset) != before_scroll
        {
            window.note_listing_scrollbar_activity(now_ms);
        }
        match &outcome {
            BrowserKeyOutcome::ToggleHidden => {
                self.toggle_hidden();
                BrowserKeyOutcome::Handled
            }
            BrowserKeyOutcome::NewFolderPrompt => {
                let _ = self.queue_new_folder_prompt(window_id);
                BrowserKeyOutcome::Handled
            }
            BrowserKeyOutcome::NewWindow(path) => {
                self.create_window(path);
                BrowserKeyOutcome::Handled
            }
            BrowserKeyOutcome::TrashSelected => {
                self.trash_window(window_id);
                BrowserKeyOutcome::Handled
            }
            BrowserKeyOutcome::CopySelected => {
                let _ = self.copy_window_selection(window_id);
                BrowserKeyOutcome::Handled
            }
            BrowserKeyOutcome::PasteClipboard => {
                let _ = self.paste_window_clipboard(window_id);
                BrowserKeyOutcome::Handled
            }
            BrowserKeyOutcome::Open(action) => {
                let _ = self.launch_action(window_id, action);
                outcome
            }
            other => other.clone(),
        }
    }

    /// Copy the selected rows to the system file clipboard and keep the
    /// internal list as an unavailable-clipboard fallback.
    pub fn copy_window_selection(&mut self, window_id: u64) -> Result<Vec<String>, String> {
        let paths = {
            let Some(window) = self.registry.get_mut(window_id) else {
                return Err("no window".to_string());
            };
            match window.copy_selected() {
                Ok(paths) => paths,
                Err(error) => {
                    window.set_error(Some(error.clone()));
                    return Err(error);
                }
            }
        };
        self.file_clipboard = paths.clone();
        let _ = self.file_clipboard_backend.publish_files(&paths);
        Ok(paths)
    }

    /// Paste copied file entries from the system clipboard, falling back to
    /// the internal list only when the clipboard cannot be queried.
    pub fn paste_window_clipboard(&mut self, window_id: u64) -> Result<(), String> {
        let sources = match self.file_clipboard_backend.read_files() {
            Ok(Some(paths)) if !paths.is_empty() => paths,
            Ok(Some(_)) | Ok(None) => Vec::new(),
            Err(_) => self.file_clipboard.clone(),
        };
        let hub = &self.hub;
        let Some(window) = self.registry.get_mut(window_id) else {
            return Err("no window".to_string());
        };
        match window.paste_from_clipboard(&sources, hub) {
            Ok(()) => Ok(()),
            Err(error) => {
                window.set_error(Some(error.clone()));
                Err(error)
            }
        }
    }

    /// Handle one header control click on a browser window.
    pub fn handle_control(&mut self, window_id: u64, control: BrowserControl) -> ControlOutcome {
        let outcome = {
            let hub = &self.hub;
            let store = &mut self.preview_store;
            match self.registry.get_mut(window_id) {
                Some(window) => window.click_control(control, hub, store),
                None => return ControlOutcome::Handled,
            }
        };
        if control == BrowserControl::Preview {
            self.refresh_all();
        }
        match &outcome {
            ControlOutcome::ToggleHidden => {
                self.toggle_hidden();
                ControlOutcome::Handled
            }
            ControlOutcome::NewFolderPrompt => {
                let _ = self.queue_new_folder_prompt(window_id);
                ControlOutcome::Handled
            }
            ControlOutcome::NewWindow(path) => {
                self.create_window(path);
                ControlOutcome::Handled
            }
            ControlOutcome::Handled => ControlOutcome::Handled,
        }
    }

    /// Preview settings currently stored, used by tests and debug reads.
    pub fn preview_settings(&self) -> PreviewSettings {
        self.preview_store.settings()
    }

    /// True when durable state records an existing restorable folder.
    pub fn restore_signal(&self) -> bool {
        self.state.restore_signal()
    }

    pub fn restore_wanted(&self) -> bool {
        self.state.restore_signal()
    }

    /// Lazy mount hook: reload state and restore recorded browser windows.
    pub fn mount_lazy(&mut self) -> Result<(), String> {
        self.state.reload();
        self.preview_store.reload();
        self.last_session = self.state.session();
        self.restore_once(self.now);
        Ok(())
    }

    pub fn unmount_lazy(&mut self) {
        self.close_all_windows();
    }
}

impl FilesApp {
    fn window_id_for_key(&self, key: &str) -> Option<u64> {
        self.registry
            .windows()
            .iter()
            .find(|window| window.key == key)
            .map(|window| window.id)
    }
}

impl ConfigApp for FilesApp {
    fn config_store(&self) -> &ConfigStore {
        &self.config
    }

    fn config_store_mut(&mut self) -> &mut ConfigStore {
        &mut self.config
    }
}

#[cfg(test)]
mod tests;
