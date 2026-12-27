//! Files app state, window registry, lazily started listing results and
//! promptd completion.

use std::collections::BTreeSet;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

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
use crate::fs::{SortKey, SortPolicy, absolute_path};
use crate::listing::ListingHub;
use crate::preview::{PreviewMode, PreviewSettings, PreviewStore};
use crate::session::{FILES_PLACEMENT_POLL_MS, FilesSession, FilesWindowPayload};
use crate::state::{FilesState, migrate_legacy_view_keys};
use crate::style::FilesStyle;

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
const DOUBLE_CLICK_MS: u64 = 400;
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

    /// Hash of everything the browser renderers read. The host compares it
    /// between polls so background listing and state changes present without
    /// redrawing an unchanged window.
    pub fn render_fingerprint(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        for window in self.registry.windows() {
            window.id.hash(&mut hasher);
            self.session.is_sole_tiled(&window.key).hash(&mut hasher);
            window.width.to_bits().hash(&mut hasher);
            window.height.to_bits().hash(&mut hasher);
            window.path.hash(&mut hasher);
            window.loading.hash(&mut hasher);
            window.generation.hash(&mut hasher);
            window.error.hash(&mut hasher);
            window.footer_flash.hash(&mut hasher);
            window.caret_pulse.hash(&mut hasher);
            window
                .caret_pulse
                .opacity(window.now_ms)
                .to_bits()
                .hash(&mut hasher);
            window.rows.len().hash(&mut hasher);
            window.selection.hash(&mut hasher);
            window.selection_revision.hash(&mut hasher);
            window.hover_row.hash(&mut hasher);
            window.hover_segment.hash(&mut hasher);
            window
                .hover_column
                .map(|key| match key {
                    SortKey::Name => 0u8,
                    SortKey::Size => 1,
                    SortKey::Modified => 2,
                })
                .hash(&mut hasher);
            window.hover_breadcrumb_menu_row.hash(&mut hasher);
            if let Some(menu) = &window.breadcrumb_menu {
                1u8.hash(&mut hasher);
                menu.arrow_index.hash(&mut hasher);
                menu.parent.hash(&mut hasher);
                menu.scroll_offset.to_bits().hash(&mut hasher);
                menu.horizontal_scroll_offset.to_bits().hash(&mut hasher);
                for entry in &menu.entries {
                    entry.label.hash(&mut hasher);
                    entry.path.hash(&mut hasher);
                    entry.current.hash(&mut hasher);
                }
            } else {
                0u8.hash(&mut hasher);
            }
            window
                .breadcrumb_fade
                .map(|fade| fade.opacity(window.now_ms).to_bits())
                .hash(&mut hasher);
            window
                .closing_breadcrumb_menu
                .as_ref()
                .map(|closing| {
                    (
                        closing.menu.arrow_index,
                        closing.fade.opacity(window.now_ms).to_bits(),
                    )
                })
                .hash(&mut hasher);
            window
                .confirm_fade
                .map(|fade| fade.opacity(window.now_ms).to_bits())
                .hash(&mut hasher);
            window
                .closing_confirmation
                .as_ref()
                .map(|closing| closing.fade.opacity(window.now_ms).to_bits())
                .hash(&mut hasher);
            window.hover_status_name.hash(&mut hasher);
            window
                .column_widths
                .size
                .map(f64::to_bits)
                .hash(&mut hasher);
            window
                .column_widths
                .modified
                .map(f64::to_bits)
                .hash(&mut hasher);
            window
                .status_rename
                .as_ref()
                .map(|rename| {
                    (
                        rename.target_path.as_str(),
                        rename.input.text(),
                        rename.input.cursor(),
                        rename.input.selection(),
                    )
                })
                .hash(&mut hasher);
            window
                .drag_ghost
                .as_ref()
                .map(|ghost| {
                    (
                        ghost.x.to_bits(),
                        ghost.y.to_bits(),
                        ghost.emoji,
                        ghost.count,
                    )
                })
                .hash(&mut hasher);
            window
                .pending_confirmation
                .as_ref()
                .map(|pending| {
                    (
                        pending.popup.title.as_str(),
                        pending.popup.body.as_deref(),
                        matches!(
                            pending.popup.focus,
                            tinshell_ui::confirm_popup::ConfirmAction::Confirm
                        ),
                        pending.popup.hovered.map(|action| {
                            matches!(action, tinshell_ui::confirm_popup::ConfirmAction::Confirm)
                        }),
                        pending.popup.pressed.map(|action| {
                            matches!(action, tinshell_ui::confirm_popup::ConfirmAction::Confirm)
                        }),
                        match &pending.kind {
                            crate::browser::PendingConfirmationKind::Trash { paths, use_trash } => {
                                (
                                    0u8,
                                    paths.first().map(String::as_str).unwrap_or(""),
                                    *use_trash,
                                )
                            }
                            crate::browser::PendingConfirmationKind::RenameOverwrite {
                                source_path,
                                target_path,
                                ..
                            } => (1u8, source_path.as_str(), !target_path.is_empty()),
                            crate::browser::PendingConfirmationKind::PasteOverwrite {
                                sources,
                                dest_dir,
                                ..
                            } => (
                                2u8,
                                sources.first().map(String::as_str).unwrap_or(""),
                                !dest_dir.is_empty(),
                            ),
                            crate::browser::PendingConfirmationKind::DropOverwrite {
                                sources,
                                action,
                                ..
                            } => (
                                3u8,
                                sources.first().map(String::as_str).unwrap_or(""),
                                matches!(action, DropAction::Move),
                            ),
                        },
                    )
                })
                .hash(&mut hasher);
            window
                .hover_control
                .map(BrowserControl::id)
                .hash(&mut hasher);
            window
                .pressed_control
                .map(BrowserControl::id)
                .hash(&mut hasher);
            window
                .swipe_glow
                .map(|direction| match direction {
                    SwipeDirection::Back => 0u8,
                    SwipeDirection::Forward => 1,
                })
                .hash(&mut hasher);
            window.show_hidden.hash(&mut hasher);
            window.order.ascending.hash(&mut hasher);
            let order_key = match window.order.key {
                SortKey::Name => 0u8,
                SortKey::Size => 1,
                SortKey::Modified => 2,
            };
            order_key.hash(&mut hasher);
            window.policy.dirs_first.hash(&mut hasher);
            window.policy.show_size.hash(&mut hasher);
            window.policy.show_modified.hash(&mut hasher);
            window.scroll.offset.to_bits().hash(&mut hasher);
            window
                .preview
                .details_scroll
                .offset
                .to_bits()
                .hash(&mut hasher);
            window
                .listing_scrollbar
                .opacity()
                .to_bits()
                .hash(&mut hasher);
            window.preview.enabled.hash(&mut hasher);
            window.drop_target.hash(&mut hasher);
            window.drop_pulse_phase().to_bits().hash(&mut hasher);
            let preview_mode = match window.preview.mode {
                PreviewMode::Pane => 0u8,
                PreviewMode::Full => 1,
            };
            preview_mode.hash(&mut hasher);
            window.preview.width.to_bits().hash(&mut hasher);
            window
                .preview
                .current
                .as_ref()
                .map(|entry| &entry.path)
                .hash(&mut hasher);
            window.preview.identity.hash(&mut hasher);
            window.preview.openable.hash(&mut hasher);
            match &window.preview.content {
                crate::preview::PreviewContent::Empty => 0u8.hash(&mut hasher),
                crate::preview::PreviewContent::Loading { frame } => {
                    1u8.hash(&mut hasher);
                    frame.hash(&mut hasher);
                }
                crate::preview::PreviewContent::Still { .. } => 2u8.hash(&mut hasher),
                crate::preview::PreviewContent::Animated { player, .. } => {
                    4u8.hash(&mut hasher);
                    player.identity().hash(&mut hasher);
                    player.current_index().hash(&mut hasher);
                }
                crate::preview::PreviewContent::Placeholder { .. } => 3u8.hash(&mut hasher),
            }
            window.tooltip.map(BrowserControl::id).hash(&mut hasher);
            window.path_tooltip.hash(&mut hasher);
            window.path_bar.is_editing().hash(&mut hasher);
            window.path_scroll.map(f64::to_bits).hash(&mut hasher);
            window.path_bar.input().text().hash(&mut hasher);
            window.path_bar.input().cursor().hash(&mut hasher);
            window.header_state.hovered.map(|id| id.0).hash(&mut hasher);
            window
                .free_space
                .map(|space| (space.free, space.total))
                .hash(&mut hasher);
        }
        hasher.finish()
    }

    fn control_for_id(window: &BrowserWindow, id: u64) -> Option<BrowserControl> {
        let _ = window;
        BrowserControl::ALL
            .into_iter()
            .find(|control| control.id() == id)
    }

    fn header_sort_key(window: &BrowserWindow, x: f64, y: f64) -> Option<SortKey> {
        let columns = crate::render::compute_layout(window).columns?;
        let point = Point::new(x, y);
        let inside = |rect: Rect| {
            point.x >= rect.x
                && point.x < rect.right()
                && point.y >= rect.y
                && point.y < rect.bottom()
        };
        if inside(columns.name_header) {
            Some(SortKey::Name)
        } else if columns.size_header.is_some_and(inside) {
            Some(SortKey::Size)
        } else if columns.modified_header.is_some_and(inside) {
            Some(SortKey::Modified)
        } else {
            None
        }
    }

    fn scrollbar_target_at(&self, window_id: u64, x: f64, y: f64) -> Option<ScrollbarTarget> {
        let window = self.registry.get(window_id)?;
        let layout = crate::render::compute_layout(window);
        let point = Point::new(x, y);
        if let Some(menu) = &layout.breadcrumb_menu
            && menu.max_horizontal_scroll > 0.0
        {
            let state = ScrollState {
                offset: menu.horizontal_scroll_offset,
                content: menu.content_width,
                viewport: menu.label_viewport_width,
            };
            if Scrollbar::new(crate::render::BREADCRUMB_H_SCROLLBAR_SPEC)
                .hit_test(menu.rect, &state, point)
                .is_some()
            {
                return Some(ScrollbarTarget::BreadcrumbHorizontal);
            }
        }
        if let Some(list) = layout.list {
            let viewport = crate::render::listing_scrollbar_viewport(list);
            if window
                .listing_scrollbar
                .hit_test(viewport, &window.scroll, point)
                .is_some()
            {
                return Some(ScrollbarTarget::Listing);
            }
            if window.scroll.max_offset() > 0.0
                && crate::render::listing_scrollbar_gutter_contains(list, x, y)
            {
                return Some(ScrollbarTarget::Listing);
            }
        }
        if let Some(preview) = &layout.preview
            && let Some(details) = preview.details
        {
            let state = ScrollState {
                offset: preview.details_scroll_offset,
                content: preview.details_content_height,
                viewport: details.height,
            };
            if Scrollbar::new(crate::render::PREVIEW_DETAILS_SCROLLBAR_SPEC)
                .hit_test(details, &state, point)
                .is_some()
            {
                return Some(ScrollbarTarget::PreviewDetails);
            }
        }
        None
    }

    fn begin_scrollbar_drag(&mut self, window_id: u64, x: f64, y: f64) -> bool {
        let now = self.now;
        let Some(window) = self.registry.get_mut(window_id) else {
            return false;
        };
        let layout = crate::render::compute_layout(window);
        let point = Point::new(x, y);
        if let Some(menu_layout) = &layout.breadcrumb_menu
            && menu_layout.max_horizontal_scroll > 0.0
        {
            let sb = Scrollbar::new(crate::render::BREADCRUMB_H_SCROLLBAR_SPEC);
            let initial = ScrollState {
                offset: menu_layout.horizontal_scroll_offset,
                content: menu_layout.content_width,
                viewport: menu_layout.label_viewport_width,
            };
            if let Some(hit) = sb.hit_test(menu_layout.rect, &initial, point) {
                let mut grab_offset = 0.0;
                if let Some(menu) = window.breadcrumb_menu.as_mut() {
                    if hit == ScrollbarHit::Track
                        && let Some(offset) =
                            sb.track_click_offset(menu_layout.rect, &initial, point)
                    {
                        menu.horizontal_scroll_offset =
                            offset.clamp(0.0, menu_layout.max_horizontal_scroll);
                    }
                    let state = ScrollState {
                        offset: menu.horizontal_scroll_offset,
                        content: menu_layout.content_width,
                        viewport: menu_layout.label_viewport_width,
                    };
                    grab_offset = sb
                        .layout(menu_layout.rect, &state)
                        .map(|scrollbar| point.x - scrollbar.thumb.x)
                        .unwrap_or(0.0);
                }
                self.scrollbar_drag = Some(ScrollbarDrag {
                    window_id,
                    target: ScrollbarTarget::BreadcrumbHorizontal,
                    grab_offset,
                });
                return true;
            }
        }
        if let Some(list) = layout.list {
            let viewport = crate::render::listing_scrollbar_viewport(list);
            let in_gutter = crate::render::listing_scrollbar_gutter_contains(list, x, y);
            if in_gutter
                && window.scroll.max_offset() > 0.0
                && window
                    .listing_scrollbar
                    .hit_test(viewport, &window.scroll, point)
                    .is_none()
            {
                window.set_listing_scrollbar_pointer(true, true, now);
            }
            if let Some(hit) = window
                .listing_scrollbar
                .hit_test(viewport, &window.scroll, point)
            {
                if hit == ScrollbarHit::Track
                    && let Some(offset) =
                        window
                            .listing_scrollbar
                            .track_click_offset(viewport, &window.scroll, point)
                {
                    window.scroll.scroll_to(offset);
                    window.hover_row = None;
                }
                window.note_listing_scrollbar_activity(now);
                let grab_offset = window
                    .listing_scrollbar
                    .layout(viewport, &window.scroll)
                    .map(|scrollbar| point.y - scrollbar.thumb.y)
                    .unwrap_or(0.0);
                self.scrollbar_drag = Some(ScrollbarDrag {
                    window_id,
                    target: ScrollbarTarget::Listing,
                    grab_offset,
                });
                return true;
            }
        }
        if let Some(preview) = &layout.preview
            && let Some(details) = preview.details
        {
            let sb = Scrollbar::new(crate::render::PREVIEW_DETAILS_SCROLLBAR_SPEC);
            let initial = ScrollState {
                offset: preview.details_scroll_offset,
                content: preview.details_content_height,
                viewport: details.height,
            };
            if let Some(hit) = sb.hit_test(details, &initial, point) {
                window
                    .preview
                    .details_scroll
                    .resize(preview.details_content_height, details.height);
                if hit == ScrollbarHit::Track
                    && let Some(offset) = sb.track_click_offset(details, &initial, point)
                {
                    window.preview.details_scroll.scroll_to(offset);
                }
                let state = ScrollState {
                    offset: window.preview.details_scroll.offset,
                    content: window.preview.details_scroll.content,
                    viewport: window.preview.details_scroll.viewport,
                };
                let grab_offset = sb
                    .layout(details, &state)
                    .map(|scrollbar| point.y - scrollbar.thumb.y)
                    .unwrap_or(0.0);
                self.scrollbar_drag = Some(ScrollbarDrag {
                    window_id,
                    target: ScrollbarTarget::PreviewDetails,
                    grab_offset,
                });
                return true;
            }
        }
        false
    }

    fn update_scrollbar_drag(&mut self, x: f64, y: f64) {
        let Some(drag) = self.scrollbar_drag else {
            return;
        };
        let now = self.now;
        let point = Point::new(x, y);
        let Some(window) = self.registry.get_mut(drag.window_id) else {
            self.scrollbar_drag = None;
            return;
        };
        let layout = crate::render::compute_layout(window);
        match drag.target {
            ScrollbarTarget::Listing => {
                if let Some(list) = layout.list {
                    let viewport = crate::render::listing_scrollbar_viewport(list);
                    if let Some(offset) = window.listing_scrollbar.drag_offset(
                        viewport,
                        &window.scroll,
                        point,
                        drag.grab_offset,
                    ) && window.scroll.scroll_to(offset)
                    {
                        window.hover_row = None;
                    }
                    window.note_listing_scrollbar_activity(now);
                }
            }
            ScrollbarTarget::BreadcrumbHorizontal => {
                if let Some(menu_layout) = &layout.breadcrumb_menu
                    && let Some(menu) = window.breadcrumb_menu.as_mut()
                    && let Some(offset) =
                        tinshell_ui::path_navigator::drag_breadcrumb_popup_scrollbar(
                            menu_layout,
                            point,
                            drag.grab_offset,
                        )
                {
                    menu.horizontal_scroll_offset = offset;
                }
            }
            ScrollbarTarget::PreviewDetails => {
                if let Some(preview) = &layout.preview
                    && let Some(details) = preview.details
                {
                    window
                        .preview
                        .details_scroll
                        .resize(preview.details_content_height, details.height);
                    let state = ScrollState {
                        offset: window.preview.details_scroll.offset,
                        content: window.preview.details_scroll.content,
                        viewport: window.preview.details_scroll.viewport,
                    };
                    if let Some(offset) = Scrollbar::new(
                        crate::render::PREVIEW_DETAILS_SCROLLBAR_SPEC,
                    )
                    .drag_offset(details, &state, point, drag.grab_offset)
                    {
                        window.preview.details_scroll.scroll_to(offset);
                    }
                }
            }
        }
    }

    fn pointer_hit(&self, window_id: u64, x: f64, y: f64) -> Option<WidgetId> {
        let window = self.registry.get(window_id)?;
        let layout = crate::render::compute_layout(window);
        layout.hit_map(window).hit(Point::new(x, y))
    }

    fn in_listing_scrollbar_gutter(&self, window_id: u64, x: f64, y: f64) -> bool {
        self.registry.get(window_id).is_some_and(|window| {
            crate::render::compute_layout(window)
                .list
                .is_some_and(|list| crate::render::listing_scrollbar_gutter_contains(list, x, y))
        })
    }

    fn begin_divider_drag(&mut self, window_id: u64, x: f64) {
        let Some(window) = self.registry.get(window_id) else {
            return;
        };
        let start_width = window
            .preview
            .width
            .max(0.0)
            .min(crate::render::preview_max_width(window));
        self.divider_dragging = true;
        self.divider_drag = Some((
            window_id,
            tinshell_ui::preview_divider::PreviewDividerDrag::begin(x, start_width),
        ));
    }

    fn update_divider_drag(&mut self, window_id: u64, x: f64) {
        let Some((owner, mut drag)) = self.divider_drag else {
            return;
        };
        if owner != window_id {
            return;
        }
        let limit = self
            .registry
            .get(window_id)
            .map(crate::render::preview_max_width)
            .unwrap_or(f64::INFINITY);
        let asked = drag.asked_width(x, limit);
        let reenable = drag.reenable(asked);
        let preview_store = &mut self.preview_store;
        let Some(window) = self.registry.get_mut(window_id) else {
            return;
        };
        if reenable {
            window
                .preview_session
                .set_enabled(true, preview_store, false);
        }
        let outcome =
            crate::preview::divider_drag(asked, &mut window.preview_session, preview_store);
        if !outcome.folded && outcome.width as i64 != preview_store.settings().width {
            preview_store.set_width(outcome.width as i64);
        }
        window.preview_settings = preview_store.settings();
        window.sync_preview_layout();
        window.follow_preview();
        drag.snapped = outcome.folded;
        self.divider_drag = Some((owner, drag));
        // The width is shared state; every other open browser takes the new
        // side-slot size in the same step as the dragged one.
        self.refresh_all();
    }

    fn begin_column_drag(&mut self, window_id: u64, boundary: ColumnResizeBoundary, x: f64) {
        let Some(window) = self.registry.get(window_id) else {
            return;
        };
        let Some(columns) = crate::render::compute_layout(window).columns else {
            return;
        };
        let Some(resize) = ColumnResize::begin(
            boundary,
            x,
            columns.name_column.width,
            columns.size_column.map(|rect| rect.width).unwrap_or(0.0),
            columns
                .modified_column
                .map(|rect| rect.width)
                .unwrap_or(0.0),
            crate::render::column_title_widths(window),
        ) else {
            return;
        };
        self.column_drag = Some(ColumnDrag { window_id, resize });
    }

    fn update_column_drag(&mut self, x: f64) {
        let Some(drag) = self.column_drag else {
            return;
        };
        let Some(window) = self.registry.get_mut(drag.window_id) else {
            self.column_drag = None;
            return;
        };
        let _ = drag.resize.update(x, &mut window.column_widths);
        window.hover_column = None;
    }

    #[cfg(test)]
    fn handle_pointer(&mut self, window_id: u64, kind: PointerKind, x: f64, y: f64) -> bool {
        self.handle_pointer_with_modifiers(window_id, kind, x, y, KeyModifiers::default(), None)
    }

    pub fn handle_pointer_with_modifiers(
        &mut self,
        window_id: u64,
        kind: PointerKind,
        x: f64,
        y: f64,
        modifiers: KeyModifiers,
        serial: Option<u32>,
    ) -> bool {
        if self.registry.get(window_id).is_none() {
            return false;
        }
        if self
            .drag
            .as_ref()
            .is_some_and(|drag| drag.window_id == window_id)
        {
            match kind {
                PointerKind::Motion | PointerKind::Enter => {
                    self.update_drag_motion(window_id, x, y);
                    return true;
                }
                PointerKind::Release(button) if button == POINTER_PRIMARY => {
                    self.finish_drag_pointer(window_id, x, y);
                    return true;
                }
                _ => {}
            }
        }
        if matches!(kind, PointerKind::Press(_)) {
            self.cancel_swipe();
            if let Some(window) = self.registry.get_mut(window_id) {
                window.cancel_flicks();
            }
        }
        if self.registry.get(window_id).is_some_and(|window| {
            window.pending_confirmation.is_some() && window.confirmation_interactive()
        }) {
            return self.handle_confirmation_pointer(window_id, kind, Point::new(x, y));
        }
        if self.scrollbar_drag.is_some() {
            match kind {
                PointerKind::Motion | PointerKind::Enter => {
                    self.update_scrollbar_drag(x, y);
                }
                PointerKind::Release(_) => {
                    self.scrollbar_drag = None;
                }
                _ => {}
            }
            return true;
        }
        match kind {
            PointerKind::Motion | PointerKind::Enter => self.handle_pointer_motion(window_id, x, y),
            PointerKind::Leave => self.handle_pointer_leave(window_id),
            PointerKind::Press(button) if button == POINTER_PRIMARY => {
                self.handle_pointer_press(window_id, x, y, modifiers, serial)
            }
            PointerKind::Release(button) if button == POINTER_PRIMARY => {
                self.handle_pointer_release(window_id, x, y)
            }
            PointerKind::Axis { .. } | PointerKind::ScrollAxis { .. } => {
                self.handle_pointer_axis(window_id, x, y, kind)
            }
            PointerKind::Press(_) | PointerKind::Release(_) => false,
        }
    }
    fn handle_confirmation_pointer(
        &mut self,
        window_id: u64,
        kind: PointerKind,
        point: Point,
    ) -> bool {
        match kind {
            PointerKind::Motion | PointerKind::Enter => {
                let action = self.registry.get(window_id).and_then(|window| {
                    crate::render::compute_layout(window)
                        .confirm_popup
                        .and_then(|layout| layout.action_at(point))
                });
                if let Some(window) = self.registry.get_mut(window_id)
                    && let Some(pending) = window.pending_confirmation.as_mut()
                {
                    pending.popup.set_hover(action);
                }
                true
            }
            PointerKind::Leave => {
                if let Some(window) = self.registry.get_mut(window_id)
                    && let Some(pending) = window.pending_confirmation.as_mut()
                {
                    pending.popup.clear_transient();
                }
                true
            }
            PointerKind::Press(button) if button == POINTER_PRIMARY => {
                let layout = self
                    .registry
                    .get(window_id)
                    .and_then(|window| crate::render::compute_layout(window).confirm_popup);
                let Some(layout) = layout else {
                    return true;
                };
                let action = layout.action_at(point);
                let inside = layout.contains(point);
                let hub = &self.hub;
                if let Some(window) = self.registry.get_mut(window_id) {
                    if let Some(pending) = window.pending_confirmation.as_mut() {
                        pending.popup.clear_transient();
                    }
                    match action {
                        Some(tinshell_ui::confirm_popup::ConfirmAction::Cancel) => {
                            window.cancel_pending_confirmation();
                        }
                        Some(tinshell_ui::confirm_popup::ConfirmAction::Confirm) => {
                            if let Err(error) = window.confirm_pending_confirmation(hub) {
                                window.set_error(Some(error));
                            }
                            self.registry.focus(window_id);
                        }
                        None if !inside => {
                            window.cancel_pending_confirmation();
                        }
                        None => {}
                    }
                }
                true
            }
            PointerKind::Press(_)
            | PointerKind::Release(_)
            | PointerKind::Axis { .. }
            | PointerKind::ScrollAxis { .. } => true,
        }
    }

    fn handle_pointer_motion(&mut self, window_id: u64, x: f64, y: f64) -> bool {
        if let Some((owner, anchor)) = self.status_rename_drag
            && owner == window_id
        {
            let layout = self
                .registry
                .get(window_id)
                .map(crate::render::compute_layout);
            if let (Some(window), Some(layout)) = (self.registry.get_mut(window_id), layout) {
                crate::render::status_rename_drag_to(window, &layout, x, anchor);
            }
            return true;
        }
        if let Some((owner, anchor)) = self.path_edit_drag
            && owner == window_id
        {
            let layout = self
                .registry
                .get(window_id)
                .map(crate::render::compute_layout);
            if let (Some(window), Some(layout)) = (self.registry.get_mut(window_id), layout) {
                crate::render::path_edit_drag_to(window, &layout, x, anchor);
            }
            return true;
        }
        if let Some(drag) = self.path_drag
            && drag.window_id == window_id
        {
            let dx = x - drag.start_x;
            if drag.moved || dx.abs() > PATH_DRAG_THRESHOLD {
                if let Some(window) = self.registry.get_mut(window_id) {
                    crate::render::scroll_path_bar_to(window, drag.start_offset - dx);
                    window.hover_segment = None;
                    window.path_tooltip = None;
                }
                if let Some(active) = self.path_drag.as_mut() {
                    active.moved = true;
                }
                return true;
            }
        }
        let hit = self.pointer_hit(window_id, x, y);
        let control = hit.and_then(|id| {
            self.registry
                .get(window_id)
                .and_then(|window| Self::control_for_id(window, id.0))
        });
        let row_count = self
            .registry
            .get(window_id)
            .map_or(0, |window| window.rows.len() as u64);
        let row = if self.column_drag.is_some() || self.divider_dragging {
            None
        } else {
            hit.and_then(|id| {
                (id.0 >= HIT_ROW_BASE && id.0 < HIT_ROW_BASE + row_count)
                    .then(|| (id.0 - HIT_ROW_BASE) as usize)
            })
        };
        let segment = hit.and_then(|id| {
            (HIT_SEGMENT_BASE..=HIT_SEGMENT_END)
                .contains(&id.0)
                .then(|| (id.0 - HIT_SEGMENT_BASE) as usize)
        });
        let breadcrumb_row = hit.and_then(|id| {
            (id.0 >= HIT_BREADCRUMB_ROW_BASE).then(|| (id.0 - HIT_BREADCRUMB_ROW_BASE) as usize)
        });
        let column = if hit == Some(WidgetId(HIT_COLUMN_HEADER)) {
            self.registry
                .get(window_id)
                .and_then(|window| Self::header_sort_key(window, x, y))
        } else {
            None
        };
        let status_hover = hit == Some(WidgetId(HIT_STATUS_NAME));
        if let Some(window) = self.registry.get_mut(window_id) {
            if window.hover_control != control {
                window.tooltip = None;
                window.tooltip_since = control.map(|_| Instant::now());
            }
            if window.hover_segment != segment {
                window.path_tooltip = None;
                window.path_tooltip_since = segment.map(|_| Instant::now());
            }
            window.hover_control = control;
            window.hover_row = row;
            window.hover_segment = segment;
            window.hover_column = column;
            window.hover_breadcrumb_menu_row = breadcrumb_row;
            window.hover_status_name = status_hover;
            window.header_state.hovered = control.map(|value| WidgetId(value.id()));
        }
        if self.divider_dragging {
            self.update_divider_drag(window_id, x);
        } else if self.column_drag.is_some() {
            self.update_column_drag(x);
        }
        let now = self.now;
        if let Some(window) = self.registry.get_mut(window_id) {
            window.update_listing_scrollbar_pointer(x, y, now);
        }
        true
    }
    fn handle_pointer_leave(&mut self, window_id: u64) -> bool {
        self.status_rename_drag = None;
        self.path_edit_drag = None;
        self.path_drag = None;
        self.pressed_path_caret = None;
        self.path_touch = None;
        self.cancel_swipe_for_window(window_id);
        let now = self.now;
        if let Some(window) = self.registry.get_mut(window_id) {
            window.hover_control = None;
            window.tooltip = None;
            window.tooltip_since = None;
            window.path_tooltip = None;
            window.path_tooltip_since = None;
            window.hover_row = None;
            window.hover_segment = None;
            window.hover_column = None;
            window.hover_breadcrumb_menu_row = None;
            window.hover_status_name = false;
            window.header_state.hovered = None;
            window.set_listing_scrollbar_pointer(false, false, now);
        }
        true
    }
    fn handle_pointer_press(
        &mut self,
        window_id: u64,
        x: f64,
        y: f64,
        modifiers: KeyModifiers,
        serial: Option<u32>,
    ) -> bool {
        if let Some(window) = self.registry.get_mut(window_id) {
            window.tooltip = None;
            window.tooltip_since = None;
            window.path_tooltip = None;
            window.path_tooltip_since = None;
        }
        let hit = self.pointer_hit(window_id, x, y);
        let (path_editing, rename_active, inside_path_edit, inside_rename) =
            match self.registry.get(window_id) {
                Some(window) => {
                    let path_editing = window.path_bar.is_editing();
                    let rename_active = window.status_rename.is_some();
                    let inside_path_edit = path_editing && hit == Some(WidgetId(HIT_PATH_ENTRY));
                    let inside_rename = rename_active && {
                        let layout = crate::render::compute_layout(window);
                        let area = crate::render::status_rename_area(&layout);
                        x >= area.x && x < area.right() && y >= area.y && y < area.bottom()
                    };
                    (path_editing, rename_active, inside_path_edit, inside_rename)
                }
                None => (false, false, false, false),
            };
        let blur_path = path_editing && !inside_path_edit;
        let blur_rename = rename_active && !inside_rename;
        if blur_path || blur_rename {
            self.path_edit_drag = None;
            self.status_rename_drag = None;
            if let Some(window) = self.registry.get_mut(window_id) {
                if blur_path {
                    window.blur_path_edit();
                }
                if blur_rename {
                    window.blur_status_rename();
                }
            }
            self.registry.focus(window_id);
        }
        if self.begin_scrollbar_drag(window_id, x, y) {
            return true;
        }
        if self.registry.get(window_id).is_some_and(|window| {
            window.breadcrumb_menu.is_some() && window.breadcrumb_menu_interactive()
        }) {
            return self.handle_breadcrumb_menu_pointer_press(window_id, hit);
        }
        if self
            .registry
            .get(window_id)
            .is_some_and(|window| window.status_rename.is_some())
            && self.handle_status_rename_pointer_press(window_id, x, y, hit)
        {
            return true;
        }
        let Some(id) = hit else {
            return self.in_listing_scrollbar_gutter(window_id, x, y);
        };
        if id.0 == HIT_STATUS_NAME {
            if let Some(window) = self.registry.get_mut(window_id) {
                window.begin_status_rename();
            }
            return true;
        }
        if id.0 == HIT_STATUS {
            return true;
        }
        if id.0 == HIT_PREVIEW_DETAILS || id.0 == HIT_HEADER_ABSORB {
            return true;
        }
        if let Some(boundary) = ColumnResizeBoundary::from_hit_id(id.0) {
            self.begin_column_drag(window_id, boundary, x);
            return true;
        }
        if id.0 == HIT_PREVIEW_DIVIDER {
            self.begin_divider_drag(window_id, x);
            return true;
        }
        if let Some(control) = self
            .registry
            .get(window_id)
            .and_then(|window| Self::control_for_id(window, id.0))
        {
            if let Some(window) = self.registry.get_mut(window_id) {
                window.pressed_control = Some(control);
            }
            self.pointer_pressed_control = Some((window_id, id.0));
            return true;
        }
        if self.handle_row_pointer_press(window_id, id, x, y, modifiers, serial) {
            return true;
        }
        if id.0 == HIT_COLUMN_HEADER {
            self.column_drag = None;
            self.pointer_pressed_control = None;
            self.last_row_press = None;
            self.drag = None;
            self.clear_drop_hover_for(window_id);
            let key = self
                .registry
                .get(window_id)
                .and_then(|window| Self::header_sort_key(window, x, y));
            if let (Some(key), Some(window)) = (key, self.registry.get_mut(window_id)) {
                window.hover_column = Some(key);
                window.sort_by_column(key);
            }
            return true;
        }
        if (id.0 == HIT_PATH_ENTRY || (HIT_SEGMENT_BASE..=HIT_SEGMENT_END).contains(&id.0))
            && !self
                .registry
                .get(window_id)
                .is_some_and(|window| window.path_bar.is_editing())
            && let Some(start_offset) = self.registry.get(window_id).and_then(|window| {
                let (_, offset, max_offset) = crate::render::path_bar_scroll_bounds(window);
                (max_offset > 0.0).then_some(offset)
            })
        {
            self.path_drag = Some(PathScrollDrag {
                window_id,
                start_x: x,
                start_offset,
                moved: false,
            });
            return true;
        }
        if id.0 == HIT_PATH_ENTRY {
            let editing = self
                .registry
                .get(window_id)
                .is_some_and(|window| window.path_bar.is_editing());
            if editing {
                let layout = self
                    .registry
                    .get(window_id)
                    .map(crate::render::compute_layout);
                let index = self
                    .registry
                    .get_mut(window_id)
                    .zip(layout.as_ref())
                    .and_then(|(window, layout)| {
                        crate::render::path_edit_press_at(window, layout, x)
                    });
                if let Some(index) = index {
                    if let Some(window) = self.registry.get_mut(window_id) {
                        window.reset_path_autofill();
                    }
                    self.path_edit_drag = Some((window_id, index));
                    self.registry.focus(window_id);
                    return true;
                }
            }
            if let Some(window) = self.registry.get_mut(window_id)
                && !window.path_bar.is_editing()
            {
                window.click_path_tail();
                window.hover_segment = None;
            }
            return true;
        }
        id.0 == HIT_LIST || (HIT_SEGMENT_BASE..=HIT_SEGMENT_END).contains(&id.0)
    }

    fn handle_breadcrumb_menu_pointer_press(
        &mut self,
        window_id: u64,
        hit: Option<WidgetId>,
    ) -> bool {
        let caret_press = self.registry.get(window_id).and_then(|window| {
            let id = hit?;
            if !(HIT_SEGMENT_BASE..=HIT_SEGMENT_END).contains(&id.0) {
                return None;
            }
            let index = (id.0 - HIT_SEGMENT_BASE) as usize;
            crate::render::compute_layout(window)
                .segments
                .get(index)
                .filter(|segment| segment.target.is_empty())
                .map(|_| index)
        });
        if let Some(index) = caret_press {
            self.pressed_path_caret = Some((window_id, index));
            return true;
        }
        let target = hit
            .and_then(|id| {
                (id.0 >= HIT_BREADCRUMB_ROW_BASE).then(|| (id.0 - HIT_BREADCRUMB_ROW_BASE) as usize)
            })
            .and_then(|row| {
                self.registry.get(window_id).and_then(|window| {
                    window
                        .breadcrumb_menu
                        .as_ref()
                        .and_then(|menu| menu.entries.get(row))
                        .map(|entry| entry.path.clone())
                })
            });
        if let Some(window) = self.registry.get_mut(window_id) {
            window.close_breadcrumb_menu();
        }
        if let Some(target) = target {
            self.click_segment(window_id, &target);
        }
        true
    }

    fn handle_status_rename_pointer_press(
        &mut self,
        window_id: u64,
        x: f64,
        y: f64,
        hit: Option<WidgetId>,
    ) -> bool {
        let layout = self
            .registry
            .get(window_id)
            .map(crate::render::compute_layout);
        let rename_hit =
            self.registry
                .get(window_id)
                .zip(layout.as_ref())
                .and_then(|(window, layout)| {
                    let area = crate::render::status_rename_area(layout);
                    (x >= area.x && x < area.right() && y >= area.y && y < area.bottom())
                        .then(|| crate::render::status_rename_index_at(window, layout, x))
                        .flatten()
                });
        if let Some(target) = rename_hit {
            let index = self
                .registry
                .get_mut(window_id)
                .zip(layout.as_ref())
                .and_then(|(window, layout)| {
                    crate::render::status_rename_press_at(window, layout, x)
                })
                .unwrap_or(target);
            if let Some(window) = self.registry.get_mut(window_id) {
                window.reset_rename_autofill();
            }
            self.status_rename_drag = Some((window_id, index));
            self.registry.focus(window_id);
            return true;
        }
        if hit.is_some_and(|id| id.0 == HIT_STATUS_NAME) {
            return true;
        }
        self.status_rename_drag = None;
        if let Some(window) = self.registry.get_mut(window_id) {
            window.cancel_status_rename();
        }
        if hit.is_none_or(|id| id.0 == HIT_STATUS) {
            return true;
        }
        false
    }

    fn handle_row_pointer_press(
        &mut self,
        window_id: u64,
        id: WidgetId,
        x: f64,
        y: f64,
        modifiers: KeyModifiers,
        serial: Option<u32>,
    ) -> bool {
        let row_count = self
            .registry
            .get(window_id)
            .map_or(0, |window| window.rows.len() as u64);
        if id.0 >= HIT_ROW_BASE && id.0 < HIT_ROW_BASE + row_count {
            let index = (id.0 - HIT_ROW_BASE) as usize;
            if modifiers.shift {
                self.last_row_press = None;
                self.drag = None;
                let now_ms = self.now;
                if let Some(window) = self.registry.get_mut(window_id) {
                    window.drag_ghost = None;
                    window.clear_drop_hover();
                    let before = window.scroll.offset;
                    window.extend_selection_to(index);
                    if window.scroll.offset != before {
                        window.note_listing_scrollbar_activity(now_ms);
                    }
                }
                return true;
            }
            if modifiers.ctrl {
                self.last_row_press = None;
                self.drag = None;
                let now_ms = self.now;
                if let Some(window) = self.registry.get_mut(window_id) {
                    window.drag_ghost = None;
                    window.clear_drop_hover();
                    let before = window.scroll.offset;
                    window.toggle_row(index);
                    if window.scroll.offset != before {
                        window.note_listing_scrollbar_activity(now_ms);
                    }
                }
                return true;
            }
            let now = Instant::now();
            let double = matches!(
                self.last_row_press,
                Some((last_window, last_index, at))
                    if last_window == window_id
                        && last_index == index
                        && now.duration_since(at).as_millis() <= u128::from(DOUBLE_CLICK_MS)
            );
            if double {
                self.last_row_press = None;
                self.drag = None;
                self.clear_drop_hover_for(window_id);
                let _ = self.activate_row(window_id, index);
            } else {
                self.last_row_press = Some((window_id, index, now));
                let now_ms = self.now;
                let mut preserve = false;
                let mut paths = Vec::new();
                let mut emoji = "\u{2754}";
                if let Some(window) = self.registry.get_mut(window_id) {
                    let selected = window.selected_entries();
                    let row_selected = window.is_row_selected(index);
                    preserve = row_selected && selected.len() > 1;
                    if preserve {
                        paths = selected.iter().map(|entry| entry.path.clone()).collect();
                        emoji = selected
                            .first()
                            .map(|entry| crate::fs::file_emoji(entry))
                            .unwrap_or(emoji);
                        window.drag_ghost = None;
                    } else {
                        let row = window.rows.get(index);
                        emoji = row.map(crate::fs::file_emoji).unwrap_or(emoji);
                        paths = row
                            .map(|entry| vec![entry.path.clone()])
                            .unwrap_or_default();
                        let before = window.scroll.offset;
                        window.click_row(index);
                        if window.scroll.offset != before {
                            window.note_listing_scrollbar_activity(now_ms);
                        }
                    }
                }
                let count = paths.len();
                self.drag = Some(InternalDrag {
                    window_id,
                    press_index: index,
                    start_x: x,
                    start_y: y,
                    last_x: x,
                    last_y: y,
                    paths,
                    emoji,
                    count,
                    started: false,
                    wayland_requested: false,
                    serial: serial.unwrap_or(0),
                    pressed_selected: preserve,
                });
            }
            return true;
        }
        false
    }

    fn handle_pointer_release(&mut self, window_id: u64, x: f64, y: f64) -> bool {
        if let Some((press_window, press_index)) = self.pressed_path_caret.take()
            && press_window == window_id
        {
            {
                let release_caret = self.pointer_hit(window_id, x, y).and_then(|id| {
                    if !(HIT_SEGMENT_BASE..=HIT_SEGMENT_END).contains(&id.0) {
                        return None;
                    }
                    let index = (id.0 - HIT_SEGMENT_BASE) as usize;
                    self.registry.get(window_id).and_then(|window| {
                        crate::render::compute_layout(window)
                            .segments
                            .get(index)
                            .filter(|segment| segment.target.is_empty())
                            .map(|_| index)
                    })
                });
                if release_caret == Some(press_index) {
                    let already_open = self
                        .registry
                        .get(window_id)
                        .and_then(|window| window.breadcrumb_menu.as_ref())
                        .is_some_and(|menu| menu.arrow_index == press_index);
                    if already_open {
                        if let Some(window) = self.registry.get_mut(window_id) {
                            window.close_breadcrumb_menu();
                        }
                    } else {
                        self.open_breadcrumb_menu(window_id, press_index);
                    }
                    return true;
                }
            }
        }
        if let Some(drag) = self.path_drag
            && drag.window_id == window_id
        {
            self.path_drag = None;
            if !drag.moved {
                let hit = self.pointer_hit(window_id, x, y);
                if let Some(id) = hit {
                    if id.0 == HIT_PATH_ENTRY {
                        if let Some(window) = self.registry.get_mut(window_id) {
                            window.click_path_tail();
                            window.hover_segment = None;
                        }
                    } else if (HIT_SEGMENT_BASE..=HIT_SEGMENT_END).contains(&id.0) {
                        let index = (id.0 - HIT_SEGMENT_BASE) as usize;
                        self.activate_segment_hit(window_id, index);
                    }
                }
            }
            return true;
        }
        if self.scrollbar_drag.is_some() {
            self.scrollbar_drag = None;
            return true;
        }
        if self
            .status_rename_drag
            .is_some_and(|(owner, _)| owner == window_id)
        {
            self.status_rename_drag = None;
            return true;
        }
        if self
            .path_edit_drag
            .is_some_and(|(owner, _)| owner == window_id)
        {
            self.path_edit_drag = None;
            return true;
        }
        if self.divider_dragging {
            self.update_divider_drag(window_id, x);
            self.divider_dragging = false;
            self.divider_drag = None;
            return true;
        }
        if self.column_drag.is_some() {
            self.update_column_drag(x);
            self.column_drag = None;
            return true;
        }
        let hit = self.pointer_hit(window_id, x, y);
        let pressed = self.pointer_pressed_control.take();
        if let Some(window) = self.registry.get_mut(window_id) {
            window.pressed_control = None;
        }
        if let Some((pressed_window, control_id)) = pressed {
            if pressed_window == window_id && hit.is_some_and(|id| id.0 == control_id) {
                let control = self
                    .registry
                    .get(window_id)
                    .and_then(|window| Self::control_for_id(window, control_id));
                if let Some(control) = control {
                    let _ = self.handle_control(window_id, control);
                }
            }
            return true;
        }
        let Some(id) = hit else {
            return self.in_listing_scrollbar_gutter(window_id, x, y);
        };
        if id.0 == HIT_PREVIEW_OPEN {
            let target = self.registry.get(window_id).and_then(|window| {
                window
                    .preview
                    .current
                    .as_ref()
                    .map(|entry| entry.path.clone())
            });
            if let Some(path) = target {
                let _ = self.activate_preview_open(window_id, &path);
            }
            return true;
        }
        if (HIT_SEGMENT_BASE..=HIT_SEGMENT_END).contains(&id.0) {
            let index = (id.0 - HIT_SEGMENT_BASE) as usize;
            self.activate_segment_hit(window_id, index);
            return true;
        }
        true
    }
    fn handle_pointer_axis(&mut self, window_id: u64, x: f64, y: f64, kind: PointerKind) -> bool {
        match kind {
            PointerKind::Axis { dx, dy } => {
                self.cancel_swipe();
                self.handle_scroll_input(
                    window_id,
                    x,
                    y,
                    dx,
                    dy,
                    ScrollSource::Wheel,
                    false,
                    self.now,
                )
            }
            PointerKind::ScrollAxis {
                dx,
                dy,
                source,
                stop,
                timestamp_ms,
            } => {
                if source.is_touchpad()
                    && self.handle_swipe_axis(window_id, x, y, dx, dy, stop, timestamp_ms)
                {
                    return true;
                }
                if !source.is_touchpad() {
                    self.cancel_swipe();
                }
                let source = match source {
                    AxisSource::Wheel => ScrollSource::Wheel,
                    AxisSource::Finger => ScrollSource::Finger,
                    AxisSource::Continuous => ScrollSource::Continuous,
                    AxisSource::Unknown => ScrollSource::Unknown,
                };
                self.handle_scroll_input(window_id, x, y, dx, dy, source, stop, timestamp_ms)
            }
            _ => false,
        }
    }

    fn swipe_allowed(&self, window_id: u64, x: f64, y: f64) -> bool {
        let Some(window) = self.registry.get(window_id) else {
            return false;
        };
        if window.pending_confirmation.is_some()
            || window.breadcrumb_menu_interactive()
            || window.path_bar.is_editing()
            || window.status_rename.is_some()
        {
            return false;
        }
        let layout = crate::render::compute_layout(window);
        y >= crate::browser::HEADER_HEIGHT
            && y < layout.status.y
            && x >= 0.0
            && x < layout.surface.width
    }

    fn swipe_direction_available(&self, window_id: u64, direction: SwipeDirection) -> bool {
        self.registry
            .get(window_id)
            .is_some_and(|window| match direction {
                SwipeDirection::Back => window.can_go_back(),
                SwipeDirection::Forward => window.can_go_forward(),
            })
    }

    fn swipe_release_direction(
        &self,
        window_id: u64,
        gesture: &SwipeGesture,
    ) -> Option<SwipeDirection> {
        if gesture.axis != SwipeAxis::Horizontal {
            return None;
        }
        let direction = gesture.direction?;
        let travelled = match direction {
            SwipeDirection::Back => -gesture.dx_active,
            SwipeDirection::Forward => gesture.dx_active,
        };
        (travelled >= SWIPE_NAV_THRESHOLD_PX
            && self.swipe_direction_available(window_id, direction))
        .then_some(direction)
    }

    fn set_swipe_glow(&mut self, window_id: u64, direction: Option<SwipeDirection>) {
        if let Some(window) = self.registry.get_mut(window_id) {
            window.swipe_glow = direction;
        }
    }

    fn cancel_swipe(&mut self) {
        if let Some(gesture) = self.swipe.take() {
            self.set_swipe_glow(gesture.window_id, None);
        }
    }

    fn cancel_swipe_for_window(&mut self, window_id: u64) {
        if self
            .swipe
            .is_some_and(|gesture| gesture.window_id == window_id)
        {
            self.cancel_swipe();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_swipe_axis(
        &mut self,
        window_id: u64,
        x: f64,
        y: f64,
        dx: f64,
        dy: f64,
        stop: bool,
        timestamp_ms: u64,
    ) -> bool {
        if self
            .swipe
            .is_some_and(|gesture| gesture.window_id != window_id)
        {
            self.cancel_swipe();
        }
        if !stop
            && self.swipe.is_some_and(|gesture| {
                timestamp_ms.saturating_sub(gesture.last_timestamp_ms) > SWIPE_TIMEOUT_MS
            })
        {
            self.cancel_swipe();
        }
        if self.swipe.is_none() {
            if stop || !self.swipe_allowed(window_id, x, y) {
                return false;
            }
            self.swipe = Some(SwipeGesture {
                window_id,
                dx_total: 0.0,
                dy_total: 0.0,
                dx_active: 0.0,
                axis: SwipeAxis::Undecided,
                direction: None,
                last_timestamp_ms: timestamp_ms,
            });
        }
        let mut consume = false;
        if let Some(gesture) = self.swipe.as_mut() {
            gesture.dx_total += dx;
            gesture.dy_total += dy;
            gesture.last_timestamp_ms = timestamp_ms;
            if gesture.axis == SwipeAxis::Undecided {
                let abs_x = gesture.dx_total.abs();
                let abs_y = gesture.dy_total.abs();
                if abs_x >= SWIPE_AXIS_LOCK_PX || abs_y >= SWIPE_AXIS_LOCK_PX {
                    if abs_x >= abs_y * SWIPE_AXIS_DOMINANCE {
                        gesture.axis = SwipeAxis::Horizontal;
                    } else if abs_y > abs_x * SWIPE_AXIS_DOMINANCE {
                        gesture.axis = SwipeAxis::Vertical;
                    }
                }
            }
            if gesture.axis == SwipeAxis::Horizontal {
                consume = true;
                if gesture.direction.is_none() {
                    gesture.direction = swipe_direction_for_dx(gesture.dx_total);
                    gesture.dx_active = gesture.dx_total;
                } else if let Some(frame_direction) = swipe_direction_for_dx(dx)
                    && gesture.direction != Some(frame_direction)
                {
                    gesture.direction = Some(frame_direction);
                    gesture.dx_active = dx;
                } else {
                    gesture.dx_active += dx;
                }
            }
        }
        let release = self
            .swipe
            .as_ref()
            .and_then(|gesture| self.swipe_release_direction(window_id, gesture));
        if stop {
            self.cancel_swipe();
            if let Some(direction) = release {
                self.swipe_navigate(window_id, direction);
            }
        } else {
            self.set_swipe_glow(window_id, release);
        }
        consume
    }

    fn swipe_navigate(&mut self, window_id: u64, direction: SwipeDirection) {
        let hub = &self.hub;
        if let Some(window) = self.registry.get_mut(window_id) {
            window.cancel_flicks();
            window.swipe_glow = None;
            match direction {
                SwipeDirection::Back => window.back(hub),
                SwipeDirection::Forward => window.forward(hub),
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_scroll_input(
        &mut self,
        window_id: u64,
        x: f64,
        y: f64,
        dx: f64,
        dy: f64,
        source: ScrollSource,
        stop: bool,
        timestamp_ms: u64,
    ) -> bool {
        let active_input = self
            .registry
            .get(window_id)
            .is_some_and(|window| window.path_bar.is_editing() || window.status_rename.is_some());
        if active_input {
            self.path_edit_drag = None;
            self.status_rename_drag = None;
            if let Some(window) = self.registry.get_mut(window_id) {
                window.blur_text_inputs();
            }
            self.registry.focus(window_id);
        }
        let Some(window) = self.registry.get(window_id) else {
            return false;
        };
        let point = Point::new(x, y);
        let (path_area, path_offset, max_path_offset) =
            crate::render::path_bar_scroll_bounds(window);
        let path_scrollable = !window.path_bar.is_editing()
            && max_path_offset > 0.0
            && point.x >= path_area.x
            && point.x < path_area.right()
            && point.y >= path_area.y
            && point.y < path_area.bottom();
        if path_scrollable {
            if let Some(window) = self.registry.get_mut(window_id) {
                window.flicks.path.input(dx, dy, source, stop, timestamp_ms);
                let delta = if dx != 0.0 { dx } else { dy };
                if delta != 0.0 {
                    let current = path_offset.clamp(0.0, max_path_offset);
                    let next = (current + delta).clamp(0.0, max_path_offset);
                    if (next - current).abs() > f64::EPSILON || window.path_scroll.is_none() {
                        window.path_scroll = Some(next);
                    }
                    window.hover_segment = None;
                    window.path_tooltip = None;
                    window.close_breadcrumb_menu();
                }
            }
            return true;
        }
        let layout = crate::render::compute_layout(window);
        let map = layout.hit_map(window);
        if matches!(
            map.hit(point),
            Some(id) if id.0 == HIT_STATUS
                || id.0 == HIT_STATUS_NAME
                || id.0 == HIT_HEADER_ABSORB
                || id.0 == HIT_COLUMN_HEADER
                || matches!(id.0, 500..=502)
                || (1..=9).contains(&id.0)
                || (HIT_SEGMENT_BASE..=HIT_SEGMENT_END).contains(&id.0)
        ) {
            return true;
        }
        let target = match self.scrollbar_target_at(window_id, x, y) {
            Some(ScrollbarTarget::Listing) => Some(WidgetId(HIT_LIST)),
            Some(ScrollbarTarget::PreviewDetails) => Some(WidgetId(HIT_PREVIEW_DETAILS)),
            Some(ScrollbarTarget::BreadcrumbHorizontal) | None => map.scroll_target(point),
        };
        if target == Some(WidgetId(HIT_BREADCRUMB_MENU)) {
            let Some(menu_layout) = layout.breadcrumb_menu.as_ref() else {
                return false;
            };
            let (max_scroll, max_horizontal) =
                (menu_layout.max_scroll, menu_layout.max_horizontal_scroll);
            let Some(window) = self.registry.get_mut(window_id) else {
                return false;
            };
            window
                .flicks
                .breadcrumb
                .input(dx, dy, source, stop, timestamp_ms);
            let _ = (max_scroll, max_horizontal);
            if let Some(menu) = window.breadcrumb_menu.as_mut() {
                tinshell_ui::path_navigator::scroll_breadcrumb_popup(menu, menu_layout, dx, dy);
            }
            return true;
        }
        if target == Some(WidgetId(HIT_LIST)) {
            let now = self.now;
            if let Some(window) = self.registry.get_mut(window_id) {
                window
                    .flicks
                    .listing
                    .input(dx, dy, source, stop, timestamp_ms);
                if dy != 0.0 {
                    window.scroll_listing_by(dy, now);
                }
            }
            return true;
        }
        if target == Some(WidgetId(HIT_PREVIEW_DETAILS)) {
            let Some(preview) = layout.preview.as_ref() else {
                return false;
            };
            let Some(window) = self.registry.get_mut(window_id) else {
                return false;
            };
            let viewport = preview.details.map(|rect| rect.height).unwrap_or(0.0);
            window
                .preview
                .details_scroll
                .resize(preview.details_content_height, viewport);
            window
                .flicks
                .details
                .input(dx, dy, source, stop, timestamp_ms);
            if dy != 0.0 {
                window.preview.details_scroll.scroll_by(dy);
            }
            return true;
        }
        false
    }

    fn handle_touch(&mut self, window_id: u64, phase: TouchPhase, x: f64, y: f64) -> bool {
        match phase {
            TouchPhase::Down => {
                self.cancel_swipe_for_window(window_id);
                if let Some(window) = self.registry.get_mut(window_id) {
                    window.cancel_flicks();
                }
                let active_input = self.registry.get(window_id).is_some_and(|window| {
                    window.path_bar.is_editing() || window.status_rename.is_some()
                });
                if active_input {
                    self.path_edit_drag = None;
                    self.status_rename_drag = None;
                    if let Some(window) = self.registry.get_mut(window_id) {
                        window.blur_text_inputs();
                    }
                    self.registry.focus(window_id);
                }
                let Some(window) = self.registry.get(window_id) else {
                    return false;
                };
                let (path_area, path_offset, max_path_offset) =
                    crate::render::path_bar_scroll_bounds(window);
                if !window.path_bar.is_editing()
                    && max_path_offset > 0.0
                    && x >= path_area.x
                    && x < path_area.right()
                    && y >= path_area.y
                    && y < path_area.bottom()
                {
                    self.path_touch = Some((window_id, x, path_offset));
                    return true;
                }
                let Some(window) = self.registry.get_mut(window_id) else {
                    return false;
                };
                let layout = crate::render::compute_layout(window);
                let Some(preview) = layout.preview else {
                    return false;
                };
                let Some(details) = preview.details else {
                    return false;
                };
                if x < details.x || x >= details.right() || y < details.y || y >= details.bottom() {
                    return false;
                }
                let viewport = details.height;
                window
                    .preview
                    .details_scroll
                    .resize(preview.details_content_height, viewport);
                self.preview_touch = Some((window_id, y, window.preview.details_scroll.offset));
                true
            }
            TouchPhase::Motion => {
                if let Some((owner, start_x, start_offset)) = self.path_touch {
                    if owner != window_id {
                        return false;
                    }
                    if let Some(window) = self.registry.get_mut(window_id) {
                        crate::render::scroll_path_bar_to(window, start_offset + (start_x - x));
                        window.hover_segment = None;
                        window.path_tooltip = None;
                    }
                    return true;
                }
                let Some((owner, start_y, start_offset)) = self.preview_touch else {
                    return false;
                };
                if owner != window_id {
                    return false;
                }
                let Some(window) = self.registry.get_mut(window_id) else {
                    self.preview_touch = None;
                    return false;
                };
                let layout = crate::render::compute_layout(window);
                if let Some(preview) = layout.preview {
                    let viewport = preview.details.map(|rect| rect.height).unwrap_or(0.0);
                    window
                        .preview
                        .details_scroll
                        .resize(preview.details_content_height, viewport);
                }
                window
                    .preview
                    .details_scroll
                    .scroll_to(start_offset + start_y - y);
                true
            }
            TouchPhase::Up | TouchPhase::Cancel => {
                let preview = self
                    .preview_touch
                    .take()
                    .is_some_and(|(owner, _, _)| owner == window_id);
                let path = self
                    .path_touch
                    .take()
                    .is_some_and(|(owner, _, _)| owner == window_id);
                preview || path
            }
        }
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
    fn update_drag_motion(&mut self, window_id: u64, x: f64, y: f64) {
        let started = {
            let Some(drag) = self.drag.as_mut() else {
                return;
            };
            if drag.window_id != window_id {
                return;
            }
            drag.last_x = x;
            drag.last_y = y;
            if !drag.started {
                let dx = x - drag.start_x;
                let dy = y - drag.start_y;
                if dx * dx + dy * dy >= DRAG_THRESHOLD_PX * DRAG_THRESHOLD_PX {
                    drag.started = true;
                    if let Ok(icon) = crate::render::render_drag_icon(drag.emoji, drag.count) {
                        self.pending_drag_start = Some(DragStartRequest {
                            serial: drag.serial,
                            paths: drag.paths.clone(),
                            text: None,
                            icon,
                        });
                    }
                    self.last_row_press = None;
                }
            }
            if drag.started && !drag.wayland_requested {
                let ghost = DragGhostVisual {
                    x,
                    y,
                    emoji: drag.emoji,
                    count: drag.count,
                };
                if let Some(window) = self.registry.get_mut(window_id) {
                    window.drag_ghost = Some(ghost);
                }
            }
            drag.started
        };
        if started {
            self.update_drop_hover(window_id, x, y);
        }
    }

    fn update_drop_hover(&mut self, window_id: u64, x: f64, y: f64) {
        let target = self.drop_hover_target_at(window_id, x, y);
        let now = self.now;
        if let Some(window) = self.registry.get_mut(window_id) {
            window.set_drop_hover(target, now);
        }
    }

    fn clear_drop_hover_for(&mut self, window_id: u64) {
        if let Some(window) = self.registry.get_mut(window_id) {
            window.clear_drop_hover();
        }
    }

    fn finish_drag_pointer(&mut self, window_id: u64, x: f64, y: f64) {
        self.pending_drag_start = None;
        let Some(drag) = self.drag.take() else {
            return;
        };
        if let Some(window) = self.registry.get_mut(window_id) {
            window.drag_ghost = None;
            window.clear_drop_hover();
        }
        if !drag.started {
            if drag.pressed_selected
                && let Some(window) = self.registry.get_mut(window_id)
            {
                window.click_row(drag.press_index);
            }
            return;
        }
        if drag.wayland_requested {
            return;
        }
        let Some(dest_dir) = self.drop_target_at(window_id, x, y) else {
            return;
        };
        let result = if let Some(window) = self.registry.get_mut(window_id) {
            window.drop_paths(&drag.paths, &dest_dir, DropAction::Move, &self.hub)
        } else {
            Ok(())
        };
        if let Err(error) = result
            && let Some(window) = self.registry.get_mut(window_id)
        {
            window.set_error(Some(error));
        }
    }

    fn drop_target_at(&self, window_id: u64, x: f64, y: f64) -> Option<String> {
        let window = self.registry.get(window_id)?;
        let layout = crate::render::compute_layout(window);
        let point = Point::new(x, y);
        if window.breadcrumb_menu_interactive()
            && let Some(hit) = layout.hit_map(window).hit(point)
            && hit.0 >= HIT_BREADCRUMB_ROW_BASE
            && let Some(menu) = &window.breadcrumb_menu
        {
            let index = (hit.0 - HIT_BREADCRUMB_ROW_BASE) as usize;
            if let Some(entry) = menu.entries.get(index) {
                return Some(entry.path.clone());
            }
        }
        if let Some(hit) = layout.hit_map(window).hit(point) {
            let row_count = window.rows.len() as u64;
            if hit.0 >= HIT_ROW_BASE && hit.0 < HIT_ROW_BASE + row_count {
                let entry = &window.rows[(hit.0 - HIT_ROW_BASE) as usize];
                return is_directory_entry(entry).then(|| entry.path.clone());
            }
            if (HIT_SEGMENT_BASE..=HIT_SEGMENT_END).contains(&hit.0) {
                let index = (hit.0 - HIT_SEGMENT_BASE) as usize;
                if let Some(segment) = layout.segments.get(index)
                    && !segment.target.is_empty()
                {
                    return Some(segment.target.to_string());
                }
                return None;
            }
        }
        if let Some(list) = layout.list
            && x >= list.x
            && x < list.right()
            && y >= list.y
            && y < list.bottom()
        {
            return Some(window.path.clone());
        }
        None
    }

    fn drop_target_valid(paths: &[String], dest_dir: &str) -> bool {
        if paths.is_empty() || !std::path::Path::new(dest_dir).is_dir() {
            return false;
        }
        for source in paths {
            if std::fs::symlink_metadata(source).is_err() {
                return false;
            }
            let target = crate::fs::join(dest_dir, &crate::fs::basename(source));
            if target == *source {
                return false;
            }
            let prefix = if source.ends_with('/') {
                source.clone()
            } else {
                format!("{source}/")
            };
            if target.starts_with(&prefix) {
                return false;
            }
        }
        true
    }

    fn drop_hover_target_at(&self, window_id: u64, x: f64, y: f64) -> Option<DropHoverTarget> {
        let window = self.registry.get(window_id)?;
        let layout = crate::render::compute_layout(window);
        let point = Point::new(x, y);
        let paths = self
            .drag
            .as_ref()
            .filter(|drag| drag.window_id == window_id)
            .map(|drag| drag.paths.as_slice());
        let valid = |dest_dir: &str| -> bool {
            match paths {
                Some(paths) => Self::drop_target_valid(paths, dest_dir),
                None => std::path::Path::new(dest_dir).is_dir(),
            }
        };
        if window.breadcrumb_menu_interactive()
            && let Some(hit) = layout.hit_map(window).hit(point)
            && hit.0 >= HIT_BREADCRUMB_ROW_BASE
            && let Some(menu) = &window.breadcrumb_menu
        {
            let index = (hit.0 - HIT_BREADCRUMB_ROW_BASE) as usize;
            if let Some(entry) = menu.entries.get(index) {
                return valid(&entry.path).then_some(DropHoverTarget::BreadcrumbPopupRow(index));
            }
            return None;
        }
        if let Some(hit) = layout.hit_map(window).hit(point) {
            let row_count = window.rows.len() as u64;
            if hit.0 >= HIT_ROW_BASE && hit.0 < HIT_ROW_BASE + row_count {
                let index = (hit.0 - HIT_ROW_BASE) as usize;
                let entry = &window.rows[index];
                return (is_directory_entry(entry) && valid(&entry.path))
                    .then_some(DropHoverTarget::Row(index));
            }
            if (HIT_SEGMENT_BASE..=HIT_SEGMENT_END).contains(&hit.0) {
                let index = (hit.0 - HIT_SEGMENT_BASE) as usize;
                if let Some(segment) = layout.segments.get(index)
                    && !segment.target.is_empty()
                {
                    return valid(&segment.target)
                        .then_some(DropHoverTarget::BreadcrumbSegment(index));
                }
                return None;
            }
        }
        if let Some(list) = layout.list
            && x >= list.x
            && x < list.right()
            && y >= list.y
            && y < list.bottom()
            && valid(&window.path)
        {
            return Some(DropHoverTarget::ListingBackground);
        }
        None
    }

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

    /// Restore recorded windows once at their saved view and placement.
    pub fn restore(&mut self) -> Result<(), String> {
        self.mount_lazy()
    }

    /// Restore recorded windows once at their saved view and placement.
    pub fn restore_once(&mut self, now_ms: u64) {
        self.now = now_ms;
        if self.session.is_restored() {
            return;
        }
        let stored = self.state.session();
        let mut valid_records = Vec::new();
        let mut payloads = Vec::new();
        for record in &stored.windows {
            let Some(payload) = FilesWindowPayload::parse(&record.state) else {
                continue;
            };
            if !Path::new(&payload.path).is_dir() {
                continue;
            }
            valid_records.push(record.clone());
            payloads.push(payload);
        }
        let active = stored
            .active
            .clone()
            .filter(|key| valid_records.iter().any(|record| &record.key == key));
        let saved_placement: Vec<PlacementWindow> = valid_records
            .iter()
            .map(|record| {
                PlacementWindow::new(
                    record.key.clone(),
                    record.title.clone(),
                    record.geometry.clone(),
                )
            })
            .collect();
        let _ = self
            .session
            .restore_begin(saved_placement, self.hypr.as_mut());
        let context = self.session.context();
        for record in &valid_records {
            let resolved = resolve_placement(&record.geometry, &context).geometry;
            self.session.set_geometry(record.key.clone(), resolved);
        }
        let pruned = WindowSession {
            windows: valid_records.clone(),
            active: active.clone(),
        };
        if pruned != stored {
            let _ = self.state.set_session(&pruned);
        }
        self.last_session = pruned;
        if valid_records.is_empty() {
            return;
        }
        let mut used_titles = BTreeSet::new();
        for (record, payload) in valid_records.iter().zip(payloads.iter()) {
            self.restore_window(record, payload, now_ms, &mut used_titles);
        }
        if let Some(active) = active
            && let Some(id) = self
                .registry
                .windows()
                .iter()
                .find(|window| window.key == active)
                .map(|window| window.id)
        {
            self.registry.focus(id);
        }
        self.session
            .restore_started(now_ms, FILES_PLACEMENT_POLL_MS);
    }

    fn restore_window(
        &mut self,
        record: &WindowRecord,
        payload: &FilesWindowPayload,
        now_ms: u64,
        used_titles: &mut BTreeSet<String>,
    ) {
        let context = self.session.context();
        let resolved = resolve_placement(&record.geometry, &context);
        let geometry = resolved.geometry;
        let saved_width = if payload.width.is_finite() && payload.width > 0.0 {
            payload.width
        } else {
            geometry.w
        };
        let saved_height = if payload.height.is_finite() && payload.height > 0.0 {
            payload.height
        } else {
            geometry.h
        };
        let width = if resolved.clamped_output {
            saved_width.min(geometry.w)
        } else {
            saved_width
        };
        let height = if resolved.clamped_output {
            saved_height.min(geometry.h)
        } else {
            saved_height
        };
        let mut options = self.window_options();
        options.width = width.max(1.0);
        options.height = height.max(1.0);
        let id = match record
            .key
            .strip_prefix("files-")
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|id| *id > 0 && self.registry.get(*id).is_none())
        {
            Some(id) => {
                self.registry.reserve_id(id);
                self.record_window_id(id);
                id
            }
            None => self.allocate_window_id(),
        };
        let mut window = BrowserWindow::new(id, &payload.path, options.clone());
        window.key = record.key.clone();
        let title = if !record.title.is_empty() && used_titles.insert(record.title.clone()) {
            record.title.clone()
        } else if used_titles.insert(record.key.clone()) {
            record.key.clone()
        } else {
            let mut candidate = format!("{}-{id}", record.key);
            while !used_titles.insert(candidate.clone()) {
                candidate.push('-');
            }
            candidate
        };
        window.title = title.clone();
        window.width = width;
        window.height = height;
        window.back_stack = payload.back_stack.clone();
        window.forward_stack = payload.forward_stack.clone();
        window.order = payload.sort_order();
        window.column_widths = payload.widths();
        window.pending_selection_path = payload.selected_path.clone();
        window.pending_selection_row = payload.selected_row;
        window.pending_scroll_offset = Some(payload.scroll_offset);
        window.pending_preview_item = payload.preview.item.clone();
        window.preview_session = payload.preview.session();
        window.preview_settings = payload.preview.settings(options.preview_settings);
        window.sync_preview_layout();
        window.frame.present();
        window.start_listing(&self.hub);
        self.registry.push(window);
        self.session
            .track_window(&record.key, title, Some(geometry), now_ms);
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

impl WindowApplication for FilesApp {
    fn window_bindings_revision(&self) -> Option<u64> {
        let mut hasher = DefaultHasher::new();
        let mut count = 0u64;
        for window in self.registry.windows() {
            if window.destroyed {
                continue;
            }
            count += 1;
            window.key.hash(&mut hasher);
            window.title.hash(&mut hasher);
            let spec = window.frame.spec();
            spec.default_width.to_bits().hash(&mut hasher);
            spec.default_height.to_bits().hash(&mut hasher);
            spec.min_width.to_bits().hash(&mut hasher);
            spec.min_height.to_bits().hash(&mut hasher);
        }
        count.hash(&mut hasher);
        Some(hasher.finish())
    }

    fn window_bindings(&self) -> Vec<WindowBinding> {
        let identity = self.env.identity.window_identity();
        self.registry
            .windows()
            .iter()
            .filter(|window| !window.destroyed)
            .map(|window| {
                let spec = WindowSpec::xdg(
                    identity.app_id(WindowAppId::Files),
                    window.title.clone(),
                    window.frame.spec().size_rules(),
                );
                WindowBinding::new(window.key.clone(), spec)
            })
            .collect()
    }

    fn window_event(&mut self, key: &str, event: &WindowEvent) {
        let Some(id) = self.window_id_for_key(key) else {
            return;
        };
        match event {
            WindowEvent::Configure { width, height, .. } => {
                if let Some(window) = self.registry.get_mut(id) {
                    if *width > 0 {
                        window.width = f64::from(*width);
                    }
                    if *height > 0 {
                        window.height = f64::from(*height);
                    }
                    window.rerender();
                }
            }
            WindowEvent::Close(_) => {
                self.close_window(id);
            }
            WindowEvent::Focus { focused: true, .. } => {
                self.registry.focus(id);
                if let Some(window) = self.registry.get_mut(id) {
                    window.focused = true;
                }
            }
            WindowEvent::Focus { focused: false, .. } => {
                self.cancel_swipe_for_window(id);
                if self.drag.as_ref().is_some_and(|drag| drag.window_id == id) {
                    self.drag = None;
                }
                if let Some(window) = self.registry.get_mut(id) {
                    window.focused = false;
                    window.blur_text_inputs();
                    window.drag_ghost = None;
                    window.clear_drop_hover();
                }
            }
            WindowEvent::Key {
                keysym,
                utf8,
                pressed: true,
                modifiers,
                ..
            } => {
                self.cancel_swipe_for_window(id);
                if let Some(window) = self.registry.get_mut(id) {
                    window.cancel_flicks();
                }
                if !modifiers.ctrl
                    && !modifiers.alt
                    && !modifiers.super_key
                    && let Some(text) = utf8.as_deref()
                    && text.chars().count() > 1
                    && text.chars().all(|ch| !ch.is_control())
                    && let Some(window) = self.registry.get_mut(id)
                {
                    if let Some(rename) = window.status_rename.as_mut() {
                        rename.input.insert_text(text);
                        return;
                    }
                    if window.path_bar.is_editing() {
                        for ch in text.chars() {
                            window.path_bar.input_mut().insert_char(ch);
                        }
                        return;
                    }
                }
                let key = utf8
                    .as_deref()
                    .and_then(|text| text.chars().next())
                    .filter(|ch| !ch.is_control())
                    .map(Key::Character)
                    .or_else(|| keysym.and_then(Key::from_keysym));
                let Some(key) = key else {
                    return;
                };
                let mods = Modifiers {
                    shift: modifiers.shift,
                    ctrl: modifiers.ctrl,
                    alt: modifiers.alt,
                    super_key: modifiers.super_key,
                };
                let _ = self.handle_key(id, key, mods);
            }
            WindowEvent::Pointer {
                kind,
                x,
                y,
                modifiers,
                serial,
                ..
            } => {
                self.handle_pointer_with_modifiers(id, *kind, *x, *y, *modifiers, *serial);
            }
            WindowEvent::DndEnter {
                x,
                y,
                accepts_uri_list,
                ..
            } => {
                let now = self.now;
                if let Some(window) = self.registry.get_mut(id) {
                    window.drop_accepts_uri_list = *accepts_uri_list;
                    if !*accepts_uri_list {
                        window.clear_drop_hover();
                    }
                }
                if *accepts_uri_list {
                    let target = self.drop_hover_target_at(id, *x, *y);
                    if let Some(window) = self.registry.get_mut(id) {
                        window.set_drop_hover(target, now);
                    }
                }
            }
            WindowEvent::DndMotion { x, y, .. } => {
                let accepts = self
                    .registry
                    .get(id)
                    .is_some_and(|window| window.drop_accepts_uri_list);
                if accepts {
                    self.update_drop_hover(id, *x, *y);
                }
            }
            WindowEvent::DndLeave { .. } => {
                self.drag = None;
                if let Some(window) = self.registry.get_mut(id) {
                    window.drag_ghost = None;
                    window.clear_drop_hover();
                }
            }
            WindowEvent::DndDrop {
                x,
                y,
                paths,
                action,
                ..
            } => {
                let drop_action = if *action == DragAction::Copy {
                    DropAction::Copy
                } else {
                    DropAction::Move
                };
                if let Some(dest_dir) = self.drop_target_at(id, *x, *y) {
                    let result = if let Some(window) = self.registry.get_mut(id) {
                        window.drop_paths(paths, &dest_dir, drop_action, &self.hub)
                    } else {
                        Ok(())
                    };
                    if let Err(error) = result
                        && let Some(window) = self.registry.get_mut(id)
                    {
                        window.set_error(Some(error));
                    }
                }
                self.drag = None;
                if let Some(window) = self.registry.get_mut(id) {
                    window.drag_ghost = None;
                    window.clear_drop_hover();
                }
            }
            WindowEvent::DragSourceFinished { .. } => {
                self.drag = None;
                if let Some(window) = self.registry.get_mut(id) {
                    window.drag_ghost = None;
                    window.clear_drop_hover();
                }
            }
            WindowEvent::Touch { phase, x, y, .. } => {
                self.handle_touch(id, *phase, *x, *y);
            }
            WindowEvent::Key {
                keysym,
                utf8,
                pressed: false,
                ..
            } => {
                let key = utf8
                    .as_deref()
                    .and_then(|text| text.chars().next())
                    .filter(|ch| !ch.is_control())
                    .map(Key::Character)
                    .or_else(|| keysym.and_then(Key::from_keysym));
                if let Some(key) = key {
                    let _ = self.handle_key_release(id, key);
                }
            }
        }
    }

    fn take_drag_start(&mut self) -> Option<DragStartRequest> {
        let request = self.pending_drag_start.take()?;
        if let Some(drag) = self.drag.as_mut() {
            drag.wayland_requested = true;
            if let Some(window) = self.registry.get_mut(drag.window_id) {
                window.drag_ghost = None;
            }
        }
        Some(request)
    }

    fn drag_start_failed(&mut self) {
        let Some(drag) = self.drag.as_mut() else {
            return;
        };
        if !drag.started {
            return;
        }
        drag.wayland_requested = false;
        let ghost = DragGhostVisual {
            x: drag.last_x,
            y: drag.last_y,
            emoji: drag.emoji,
            count: drag.count,
        };
        if let Some(window) = self.registry.get_mut(drag.window_id) {
            window.drag_ghost = Some(ghost);
        }
    }

    fn pointer_cursor(&self, key: &str, x: f64, y: f64) -> CursorRole {
        if self.scrollbar_drag.is_some() {
            return CursorRole::Grabbing;
        }
        if self.divider_dragging || self.column_drag.is_some() {
            return CursorRole::EwResize;
        }
        let Some(id) = self.window_id_for_key(key) else {
            return CursorRole::Default;
        };
        let Some(window) = self.registry.get(id) else {
            return CursorRole::Default;
        };
        let layout = crate::render::compute_layout(window);
        layout.hit_map(window).cursor_at(Point::new(x, y))
    }

    fn render_window(
        &mut self,
        key: &str,
        _width: u32,
        _height: u32,
        scale: f64,
    ) -> Result<ImageSurface, String> {
        let Some(id) = self.window_id_for_key(key) else {
            return Err(format!("files window '{key}' is not open"));
        };
        let Some(window) = self.registry.get(id) else {
            return Err(format!("files window '{key}' is not open"));
        };
        let square_corners = self.session.is_sole_tiled(&window.key);
        crate::render::render_browser_surface_with_corners(window, scale, square_corners)
            .map_err(|error| error.to_string())
    }

    fn output_event(&mut self, event: &OutputEvent) {
        if event.change == tinshell_app::event::OutputChange::Removed {
            self.outputs.retain(|output| output.id != event.output.id);
        } else if let Some(existing) = self
            .outputs
            .iter_mut()
            .find(|output| output.id == event.output.id)
        {
            *existing = event.output.clone();
        } else {
            self.outputs.push(event.output.clone());
        }
        self.session
            .set_context(tinshell_app::session::PlacementContext::from_outputs(
                &self.outputs,
            ));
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
