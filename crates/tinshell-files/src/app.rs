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

/// One column separator that can be dragged to resize listing columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ColumnBoundary {
    NameSize,
    SizeModified,
    NameModified,
}

impl ColumnBoundary {
    fn from_id(id: u64) -> Option<Self> {
        match id {
            500 => Some(Self::NameSize),
            501 => Some(Self::SizeModified),
            502 => Some(Self::NameModified),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct ColumnDrag {
    window_id: u64,
    boundary: ColumnBoundary,
    start_x: f64,
    start_name: f64,
    start_size: f64,
    start_modified: f64,
    min_name: f64,
    min_size: f64,
    min_modified: f64,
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

    fn begin_column_drag(&mut self, window_id: u64, boundary: ColumnBoundary, x: f64) {
        let Some(window) = self.registry.get(window_id) else {
            return;
        };
        let Some(columns) = crate::render::compute_layout(window).columns else {
            return;
        };
        let start_name = columns.name_column.width;
        let start_size = columns.size_column.map(|rect| rect.width).unwrap_or(0.0);
        let start_modified = columns
            .modified_column
            .map(|rect| rect.width)
            .unwrap_or(0.0);
        let valid = match boundary {
            ColumnBoundary::NameSize => start_size > 0.0,
            ColumnBoundary::SizeModified => start_size > 0.0 && start_modified > 0.0,
            ColumnBoundary::NameModified => start_size == 0.0 && start_modified > 0.0,
        };
        if !valid {
            return;
        }
        let (min_name, min_size, min_modified) = crate::render::column_title_widths(window);
        self.column_drag = Some(ColumnDrag {
            window_id,
            boundary,
            start_x: x,
            start_name,
            start_size,
            start_modified,
            min_name,
            min_size,
            min_modified,
        });
    }

    fn update_column_drag(&mut self, x: f64) {
        let Some(drag) = self.column_drag else {
            return;
        };
        let Some(window) = self.registry.get_mut(drag.window_id) else {
            self.column_drag = None;
            return;
        };
        let split = |left: f64, right: f64, min_left: f64, min_right: f64| {
            let sum = left + right;
            let lower = min_left.min(sum);
            let upper = (sum - min_right).max(lower);
            let new_left = (left + (x - drag.start_x)).clamp(lower, upper);
            (new_left, (sum - new_left).max(0.0))
        };
        match drag.boundary {
            ColumnBoundary::NameSize => {
                let (_, new_size) = split(
                    drag.start_name,
                    drag.start_size,
                    drag.min_name,
                    drag.min_size,
                );
                window.column_widths.size = Some(new_size);
            }
            ColumnBoundary::SizeModified => {
                let (new_size, new_modified) = split(
                    drag.start_size,
                    drag.start_modified,
                    drag.min_size,
                    drag.min_modified,
                );
                window.column_widths.size = Some(new_size);
                window.column_widths.modified = Some(new_modified);
            }
            ColumnBoundary::NameModified => {
                let (_, new_modified) = split(
                    drag.start_name,
                    drag.start_modified,
                    drag.min_name,
                    drag.min_modified,
                );
                window.column_widths.modified = Some(new_modified);
            }
        }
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
            let point = Point::new(x, y);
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
                    return true;
                }
                PointerKind::Leave => {
                    if let Some(window) = self.registry.get_mut(window_id)
                        && let Some(pending) = window.pending_confirmation.as_mut()
                    {
                        pending.popup.clear_transient();
                    }
                    return true;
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
                    return true;
                }
                PointerKind::Press(_)
                | PointerKind::Release(_)
                | PointerKind::Axis { .. }
                | PointerKind::ScrollAxis { .. } => {
                    return true;
                }
            }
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
            PointerKind::Motion | PointerKind::Enter => {
                if let Some((owner, anchor)) = self.status_rename_drag
                    && owner == window_id
                {
                    let layout = self
                        .registry
                        .get(window_id)
                        .map(crate::render::compute_layout);
                    if let (Some(window), Some(layout)) = (self.registry.get_mut(window_id), layout)
                    {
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
                    if let (Some(window), Some(layout)) = (self.registry.get_mut(window_id), layout)
                    {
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
                    (id.0 >= HIT_BREADCRUMB_ROW_BASE)
                        .then(|| (id.0 - HIT_BREADCRUMB_ROW_BASE) as usize)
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
            PointerKind::Leave => {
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
            PointerKind::Press(button) if button == POINTER_PRIMARY => {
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
                            let inside_path_edit =
                                path_editing && hit == Some(WidgetId(HIT_PATH_ENTRY));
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
                            (id.0 >= HIT_BREADCRUMB_ROW_BASE)
                                .then(|| (id.0 - HIT_BREADCRUMB_ROW_BASE) as usize)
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
                    return true;
                }
                if self
                    .registry
                    .get(window_id)
                    .is_some_and(|window| window.status_rename.is_some())
                {
                    let layout = self
                        .registry
                        .get(window_id)
                        .map(crate::render::compute_layout);
                    let rename_hit = self.registry.get(window_id).zip(layout.as_ref()).and_then(
                        |(window, layout)| {
                            let area = crate::render::status_rename_area(layout);
                            (x >= area.x && x < area.right() && y >= area.y && y < area.bottom())
                                .then(|| crate::render::status_rename_index_at(window, layout, x))
                                .flatten()
                        },
                    );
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
                if let Some(boundary) = ColumnBoundary::from_id(id.0) {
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
            PointerKind::Release(button) if button == POINTER_PRIMARY => {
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
            PointerKind::Press(_) | PointerKind::Release(_) => false,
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
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use tinshell_app::{AppIdentity, HostError, WindowBridge, WindowId, WindowPresenter};
    use tinshell_ipc::{Call, Request};
    use tinshell_paths::{MapEnv, Paths};
    use tinshell_window::{InputRegion, KeyboardInteractivity, WindowSpec};

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tinshell-files-app-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn env_for(dir: &Path) -> AppEnv {
        std::fs::create_dir_all(dir.join("home")).unwrap();
        let map = MapEnv::new()
            .with("HOME", dir.join("home").to_string_lossy())
            .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
            .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
            .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
            .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
            .with("XDG_RUNTIME_DIR", dir.join("runtime").to_string_lossy())
            .with("TINSHELL_DEV", "1")
            .with("TINSHELL_VAR_DIR", dir.join("var").to_string_lossy())
            .with("TINSHELL_RUN_DIR", dir.join("run").to_string_lossy())
            .with(
                "TINSHELL_GREETER_DIR",
                dir.join("greeter").to_string_lossy(),
            )
            .with("TINSHELL_SPLASH_DIR", dir.join("splash").to_string_lossy())
            .with(
                "TINSHELL_CRASH_LOG",
                dir.join("crash.log").to_string_lossy(),
            );
        AppEnv {
            identity: AppIdentity::development("files", "files"),
            paths: Paths::resolve(&map).unwrap(),
        }
    }

    type RecordedDrag = (WindowId, u32, Vec<String>, (i32, i32));

    #[derive(Default)]
    struct FakePresenter {
        next: u32,
        created: Vec<WindowSpec>,
        destroyed: Vec<WindowId>,
        presented: Vec<(WindowId, u32, u32)>,
        drag_starts: Vec<RecordedDrag>,
        fail_drag: bool,
    }

    impl WindowPresenter for FakePresenter {
        fn create_window(&mut self, spec: WindowSpec, _scale: i32) -> Result<WindowId, HostError> {
            self.next += 1;
            self.created.push(spec);
            Ok(WindowId(self.next))
        }
        fn present(&mut self, window: WindowId, surface: &ImageSurface) -> Result<(), HostError> {
            self.presented
                .push((window, surface.width() as u32, surface.height() as u32));
            Ok(())
        }
        fn set_input_region(&mut self, _w: WindowId, _r: &InputRegion) -> Result<(), HostError> {
            Ok(())
        }
        fn set_keyboard_mode(
            &mut self,
            _w: WindowId,
            _m: KeyboardInteractivity,
        ) -> Result<(), HostError> {
            Ok(())
        }
        fn set_visible(&mut self, _w: WindowId, _v: bool) -> Result<(), HostError> {
            Ok(())
        }
        fn destroy_window(&mut self, w: WindowId) -> Result<(), HostError> {
            self.destroyed.push(w);
            Ok(())
        }
        fn start_drag(
            &mut self,
            origin: WindowId,
            serial: u32,
            paths: &[String],
            _text: Option<&str>,
            icon: &ImageSurface,
        ) -> Result<(), HostError> {
            self.drag_starts.push((
                origin,
                serial,
                paths.to_vec(),
                (icon.width(), icon.height()),
            ));
            if self.fail_drag {
                Err(HostError::Global(
                    "wl_data_device_manager unavailable".to_string(),
                ))
            } else {
                Ok(())
            }
        }
    }

    fn pointer(window: WindowId, kind: PointerKind, x: f64, y: f64) -> WindowEvent {
        WindowEvent::Pointer {
            window,
            kind,
            source: tinshell_app::InputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        }
    }

    fn center(rect: Rect) -> (f64, f64) {
        (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
    }

    #[test]
    fn configure_resize_updates_geometry_without_recreating_window() {
        let dir = scratch("resize");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("alpha.txt"), b"a").unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let key = format!("files-{id}");
        let mut presenter = FakePresenter::default();
        let mut bridge = WindowBridge::new(1.0);
        bridge.sync(&mut presenter, &app).unwrap();
        assert_eq!(presenter.created.len(), 1);
        let window_id = bridge.window_id(&key).unwrap();
        let initial_spec = presenter.created[0].clone();

        for (width, height) in [(820_u32, 520_u32), (560, 400)] {
            assert!(
                bridge
                    .handle_event(
                        &mut presenter,
                        &mut app,
                        &WindowEvent::Configure {
                            window: window_id,
                            width,
                            height,
                        },
                    )
                    .unwrap()
            );
            bridge.sync(&mut presenter, &app).unwrap();
            assert_eq!(bridge.window_id(&key), Some(window_id));
            assert_eq!(presenter.created.len(), 1);
            assert!(presenter.destroyed.is_empty());
            assert_eq!(app.window_bindings()[0].spec, initial_spec);
            let window = app.registry.get(id).unwrap();
            assert_eq!(
                (window.width, window.height),
                (f64::from(width), f64::from(height))
            );
            assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
            assert_eq!(
                presenter.presented.last().copied(),
                Some((window_id, width, height))
            );
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn configure_resize_keeps_long_status_render_and_hit_geometry_at_window_width() {
        let dir = scratch("resize-long-status");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("alpha.txt"), b"a").unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        app.registry.get_mut(id).unwrap().set_error(Some(
            "Error opening directory '/tmp/example-long-parent-folder/missing': No such file or directory"
                .to_string(),
        ));
        let key = format!("files-{id}");
        let mut presenter = FakePresenter::default();
        let mut bridge = WindowBridge::new(1.0);
        bridge.sync(&mut presenter, &app).unwrap();
        let window_id = bridge.window_id(&key).unwrap();
        assert!(
            app.registry
                .get(id)
                .unwrap()
                .status_text()
                .contains("missing")
        );
        assert_eq!(
            crate::render::window_width(app.registry.get(id).unwrap()),
            620.0
        );

        for (width, height) in [(760_u32, 430_u32), (560, 360)] {
            bridge
                .handle_event(
                    &mut presenter,
                    &mut app,
                    &WindowEvent::Configure {
                        window: window_id,
                        width,
                        height,
                    },
                )
                .unwrap();
            bridge.sync(&mut presenter, &app).unwrap();
            assert_eq!(bridge.present_dirty(&mut presenter, &mut app).unwrap(), 1);
            assert_eq!(
                presenter.presented.last().copied(),
                Some((window_id, width, height))
            );
            let window = app.registry.get(id).unwrap();
            let layout = crate::render::compute_layout(window);
            assert_eq!(layout.surface.width, f64::from(width));
            assert_eq!(layout.surface.height, f64::from(height));
            let hits = layout.hit_map(window);
            let header_right = layout.header_content.right();
            assert!(header_right <= layout.surface.right());
            assert!(hits.hit(Point::new(header_right - 2.0, 20.0)).is_some());
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pointer_click_selects_rows_and_drives_controls_and_divider() {
        let dir = scratch("pointer");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("alpha.txt"), b"a").unwrap();
        std::fs::write(work.join("beta.txt"), b"b").unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let window = app.registry.get(id).unwrap();
        let layout = crate::render::compute_layout(window);
        let row = crate::render::row_rect(layout.list.unwrap(), 1, 0.0);
        let (x, y) = center(row);
        app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), x, y);
        assert_eq!(app.registry.get(id).unwrap().selection, Some(1));
        app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), x, y);

        let hidden = app
            .registry
            .get(id)
            .and_then(|window| {
                crate::render::compute_layout(window).control_rect(BrowserControl::Hidden)
            })
            .unwrap();
        let (cx, cy) = center(hidden);
        app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), cx, cy);
        app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), cx, cy);
        assert!(app.show_hidden());
        let preview = app
            .registry
            .get(id)
            .and_then(|window| {
                crate::render::compute_layout(window).control_rect(BrowserControl::Preview)
            })
            .unwrap();
        let (px, py) = center(preview);
        app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), px, py);
        app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), px, py);
        assert!(app.registry.get(id).unwrap().preview.enabled);
        let before = app.preview_settings().width;
        let divider = app
            .registry
            .get(id)
            .and_then(|window| crate::render::compute_layout(window).divider_x)
            .unwrap();
        app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), divider, 150.0);
        app.handle_pointer(id, PointerKind::Motion, divider - 60.0, 150.0);
        app.handle_pointer(
            id,
            PointerKind::Release(POINTER_PRIMARY),
            divider - 60.0,
            150.0,
        );
        assert_ne!(app.preview_settings().width, before);

        let mut presenter = FakePresenter::default();
        let mut bridge = WindowBridge::new(1.0);
        bridge.sync(&mut presenter, &app).unwrap();
        let window_id = bridge.window_id(&format!("files-{id}")).unwrap();
        let column = app
            .registry
            .get(id)
            .and_then(|window| crate::render::compute_layout(window).columns)
            .map(|columns| columns.name_header)
            .unwrap();
        let (hx, hy) = center(column);
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &pointer(window_id, PointerKind::Motion, hx, hy),
            )
            .unwrap();
        assert_eq!(app.registry.get(id).unwrap().hover_row, None);
        app.registry.get_mut(id).unwrap().path_bar.begin_edit();
        app.window_event(
            &format!("files-{id}"),
            &WindowEvent::Key {
                window: WindowId(1),
                keycode: 0,
                keysym: None,
                utf8: Some("hé".to_string()),
                pressed: true,
                modifiers: tinshell_app::KeyModifiers::default(),
            },
        );
        assert!(
            app.registry
                .get(id)
                .unwrap()
                .path_bar
                .input()
                .text()
                .ends_with("hé")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn path_bar_ignores_modifier_keys_and_keeps_ctrl_l_and_ctrl_a() {
        let dir = scratch("modifier-path");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("alpha.txt"), b"a").unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let key = format!("files-{id}");
        let key_event = |keysym: u32,
                         utf8: Option<&str>,
                         pressed: bool,
                         modifiers: tinshell_app::KeyModifiers| {
            WindowEvent::Key {
                window: WindowId(1),
                keycode: 0,
                keysym: Some(keysym),
                utf8: utf8.map(str::to_string),
                pressed,
                modifiers,
            }
        };
        let ctrl = tinshell_app::KeyModifiers {
            ctrl: true,
            ..tinshell_app::KeyModifiers::default()
        };
        app.window_event(&key, &key_event(u32::from('l'), Some("\u{c}"), true, ctrl));
        assert!(app.registry.get(id).unwrap().path_bar.is_editing());
        let before = app
            .registry
            .get(id)
            .unwrap()
            .path_bar
            .input()
            .text()
            .to_string();
        for keysym in [0xffe1, 0xffe3, 0xffe5, 0xffe9, 0xffeb, 0xfe03, 0xff7e] {
            app.window_event(
                &key,
                &key_event(keysym, None, true, tinshell_app::KeyModifiers::default()),
            );
            app.window_event(
                &key,
                &key_event(keysym, None, false, tinshell_app::KeyModifiers::default()),
            );
        }
        assert_eq!(
            app.registry.get(id).unwrap().path_bar.input().text(),
            before
        );
        app.window_event(
            &key,
            &key_event(0xff51, None, true, tinshell_app::KeyModifiers::default()),
        );
        app.window_event(
            &key,
            &key_event(0xff53, None, true, tinshell_app::KeyModifiers::default()),
        );
        app.window_event(
            &key,
            &key_event(0xff57, None, true, tinshell_app::KeyModifiers::default()),
        );
        app.window_event(
            &key,
            &key_event(
                u32::from('z'),
                Some("z"),
                true,
                tinshell_app::KeyModifiers::default(),
            ),
        );
        assert!(
            app.registry
                .get(id)
                .unwrap()
                .path_bar
                .input()
                .text()
                .ends_with('z')
        );
        app.window_event(&key, &key_event(u32::from('a'), Some("\u{1}"), true, ctrl));
        app.window_event(
            &key,
            &key_event(0xff08, None, true, tinshell_app::KeyModifiers::default()),
        );
        assert!(
            app.registry
                .get(id)
                .unwrap()
                .path_bar
                .input()
                .text()
                .is_empty()
        );
        for ch in "ab cd".chars() {
            app.window_event(
                &key,
                &key_event(
                    u32::from(ch),
                    Some(&ch.to_string()),
                    true,
                    tinshell_app::KeyModifiers::default(),
                ),
            );
        }
        app.window_event(&key, &key_event(0xff08, None, true, ctrl));
        assert_eq!(app.registry.get(id).unwrap().path_bar.input().text(), "ab ");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn breadcrumb_motion_sets_hover_and_empty_tail_click_opens_the_editor() {
        let dir = scratch("tail");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("alpha.txt"), b"a").unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        {
            let window = app.registry.get_mut(id).unwrap();
            window.path = "/tmp".into();
            window.path_bar.set_path("/tmp");
        }
        let layout = app
            .registry
            .get(id)
            .map(crate::render::compute_layout)
            .unwrap();
        let (segment_index, segment) = layout
            .segments
            .iter()
            .enumerate()
            .find(|(_, segment)| {
                !segment.target.is_empty()
                    && !segment.current
                    && segment.rect.x >= layout.path_area.x
                    && segment.rect.right() <= layout.path_area.right()
            })
            .map(|(index, segment)| (index, segment.rect))
            .unwrap();
        let (sx, sy) = center(segment);
        app.handle_pointer(id, PointerKind::Motion, sx, sy);
        assert_eq!(
            app.registry.get(id).unwrap().hover_segment,
            Some(segment_index)
        );
        app.handle_pointer(id, PointerKind::Leave, 0.0, 0.0);
        assert_eq!(app.registry.get(id).unwrap().hover_segment, None);

        let tx = layout.path_area.right() - 2.0;
        let ty = layout.path_area.y + layout.path_area.height / 2.0;
        app.handle_pointer(id, PointerKind::Motion, tx, ty);
        assert_eq!(app.registry.get(id).unwrap().hover_segment, None);
        app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), tx, ty);
        let window = app.registry.get(id).unwrap();
        assert!(window.path_bar.is_editing());
        assert_eq!(window.path_bar.input().text(), window.path);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn breadcrumb_path_scroll_axis_drag_touch_inert_pipes_and_segment_hits() {
        let dir = scratch("path-scroll");
        let mut deep = dir.clone();
        for name in [
            "alpha-long-segment-one",
            "beta-long-segment-two",
            "gamma-long-segment-three",
            "current-directory",
        ] {
            deep = deep.join(name);
            std::fs::create_dir_all(&deep).unwrap();
        }
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&deep.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        app.registry.get_mut(id).unwrap().width = 520.0;
        let layout = app
            .registry
            .get(id)
            .map(crate::render::compute_layout)
            .unwrap();
        let scroll = layout.path_scroll;
        assert!(scroll.max_offset > 120.0, "deep path overflows the header");
        assert_eq!(scroll.offset, scroll.max_offset);
        assert!(scroll.left_indicator.is_some());
        assert!(scroll.right_indicator.is_none());
        let last = layout.segments.last().unwrap();
        assert!(last.current);
        assert!((last.rect.right() - layout.path_area.right()).abs() < 1e-6);
        let (path_x, path_y) = center(layout.path_area);

        let (index, segment_rect) = layout
            .segments
            .iter()
            .enumerate()
            .filter(|(_, segment)| {
                let cx = segment.rect.x + segment.rect.width / 2.0;
                cx > layout.path_area.x + 4.0
                    && cx < layout.path_area.right() - 4.0
                    && !segment.label.is_empty()
            })
            .map(|(index, segment)| (index, segment.rect))
            .next_back()
            .unwrap();
        let (sx, sy) = center(segment_rect);
        app.handle_pointer(id, PointerKind::Motion, sx, sy);
        assert_eq!(app.registry.get(id).unwrap().hover_segment, Some(index));

        assert!(app.handle_pointer(id, PointerKind::Axis { dx: -80.0, dy: 0.0 }, path_x, path_y));
        let after_left = crate::render::compute_layout(app.registry.get(id).unwrap());
        assert!(after_left.path_scroll.offset < scroll.max_offset);
        assert_eq!(
            app.registry.get(id).unwrap().path_scroll,
            Some(after_left.path_scroll.offset)
        );
        assert!(after_left.path_scroll.right_indicator.is_some());

        let before_dy = after_left.path_scroll.offset;
        assert!(app.handle_pointer(id, PointerKind::Axis { dx: 0.0, dy: 40.0 }, path_x, path_y));
        let after_dy = crate::render::compute_layout(app.registry.get(id).unwrap());
        assert_eq!(
            after_dy.path_scroll.offset,
            (before_dy + 40.0).min(scroll.max_offset)
        );
        assert!(app.handle_pointer(
            id,
            PointerKind::Axis {
                dx: 100_000.0,
                dy: 0.0
            },
            path_x,
            path_y
        ));
        assert_eq!(
            crate::render::compute_layout(app.registry.get(id).unwrap())
                .path_scroll
                .offset,
            scroll.max_offset
        );
        assert!(app.handle_pointer(
            id,
            PointerKind::Axis {
                dx: -100_000.0,
                dy: 0.0
            },
            path_x,
            path_y
        ));
        assert_eq!(app.registry.get(id).unwrap().path_scroll, Some(0.0));
        let left = crate::render::compute_layout(app.registry.get(id).unwrap());
        assert!(left.path_scroll.left_indicator.is_none());
        let right_indicator = left.path_scroll.right_indicator.unwrap();
        let (rx, ry) = center(right_indicator);
        let key = format!("files-{id}");
        assert_eq!(app.pointer_cursor(&key, rx, ry), CursorRole::Default);
        let path_before_inert = app.registry.get(id).unwrap().path.clone();
        app.handle_pointer(id, PointerKind::Motion, rx, ry);
        assert_eq!(app.registry.get(id).unwrap().hover_segment, None);
        app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), rx, ry);
        app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), rx, ry);
        assert_eq!(app.registry.get(id).unwrap().path, path_before_inert);
        assert_eq!(app.registry.get(id).unwrap().path_scroll, Some(0.0));

        let drag_start = left.path_scroll.offset;
        let path_before = app.registry.get(id).unwrap().path.clone();
        app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), path_x, path_y);
        assert!(app.path_drag.is_some());
        app.handle_pointer(id, PointerKind::Motion, path_x - 50.0, path_y);
        let dragged = crate::render::compute_layout(app.registry.get(id).unwrap());
        assert_eq!(
            app.registry.get(id).unwrap().path_scroll,
            Some((drag_start + 50.0).min(scroll.max_offset))
        );
        assert!(dragged.path_scroll.offset >= drag_start);
        app.handle_pointer(
            id,
            PointerKind::Release(POINTER_PRIMARY),
            path_x - 50.0,
            path_y,
        );
        assert_eq!(app.registry.get(id).unwrap().path, path_before);

        let touch_start = crate::render::compute_layout(app.registry.get(id).unwrap())
            .path_scroll
            .offset;
        assert!(app.handle_touch(id, TouchPhase::Down, path_x, path_y));
        assert!(app.handle_touch(id, TouchPhase::Motion, path_x - 35.0, path_y));
        assert_eq!(
            app.registry.get(id).unwrap().path_scroll,
            Some((touch_start + 35.0).min(scroll.max_offset))
        );
        assert!(app.handle_touch(id, TouchPhase::Up, path_x - 35.0, path_y));
        assert!(app.path_touch.is_none());

        app.registry.get_mut(id).unwrap().path_scroll = Some(0.0);
        let left = crate::render::compute_layout(app.registry.get(id).unwrap());
        let (target_index, target_rect, target_path) = left
            .segments
            .iter()
            .enumerate()
            .find_map(|(index, segment)| {
                let cx = segment.rect.x + segment.rect.width / 2.0;
                (!segment.target.is_empty()
                    && !segment.current
                    && cx > left.path_area.x + 4.0
                    && cx < left.path_area.right() - 4.0
                    && Path::new(segment.target.as_ref()).is_dir())
                .then(|| (index, segment.rect, segment.target.clone()))
            })
            .unwrap();
        let hits = left.hit_map(app.registry.get(id).unwrap());
        let (tx, ty) = center(target_rect);
        assert_eq!(
            hits.hit(Point::new(tx, ty)),
            Some(WidgetId(HIT_SEGMENT_BASE + target_index as u64))
        );
        app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), tx, ty);
        app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), tx, ty);
        assert_eq!(app.registry.get(id).unwrap().path, target_path.as_ref());
        assert_eq!(app.registry.get(id).unwrap().path_scroll, None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn breadcrumb_deep_path_axis_scroll_is_fractional_and_reuses_cached_layout() {
        let dir = scratch("deep-scroll");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let mut deep = String::new();
        for index in 0..180 {
            deep.push_str(&format!("/segment-{index:03}"));
        }
        {
            let window = app.registry.get_mut(id).unwrap();
            window.width = 520.0;
            window.path = deep.clone();
            window.path_bar.set_path(deep);
        }
        let layout = crate::render::compute_layout(app.registry.get(id).unwrap());
        let builds = app
            .registry
            .get(id)
            .unwrap()
            .render_cache
            .borrow()
            .path_segment_builds;
        let max = layout.path_scroll.max_offset;
        assert!(max > 200.0);
        let (path_x, path_y) = center(layout.path_area);
        assert!(app.handle_pointer(id, PointerKind::Axis { dx: -0.5, dy: 0.0 }, path_x, path_y));
        assert_eq!(app.registry.get(id).unwrap().path_scroll, Some(max - 0.5));
        assert!(app.handle_pointer(id, PointerKind::Axis { dx: -0.25, dy: 0.0 }, path_x, path_y));
        assert_eq!(app.registry.get(id).unwrap().path_scroll, Some(max - 0.75));
        for _ in 0..120 {
            assert!(app.handle_pointer(
                id,
                PointerKind::Axis { dx: -1.0, dy: 0.0 },
                path_x,
                path_y
            ));
        }
        assert_eq!(
            app.registry.get(id).unwrap().path_scroll,
            Some(max - 120.75)
        );
        assert_eq!(
            app.registry
                .get(id)
                .unwrap()
                .render_cache
                .borrow()
                .path_segment_builds,
            builds,
            "axis scrolling never rebuilds cached path layout"
        );
        let before_drag = app.registry.get(id).unwrap().path_scroll.unwrap();
        let drag_window = app.registry.get(id).unwrap();
        let drag_layout = crate::render::compute_layout(drag_window);
        let drag_hits = drag_layout.hit_map(drag_window);
        let (drag_x, drag_y) = drag_layout
            .segments
            .iter()
            .enumerate()
            .find_map(|(index, segment)| {
                let cx = segment.rect.x + segment.rect.width / 2.0;
                let cy = segment.rect.y + segment.rect.height / 2.0;
                if cx > drag_layout.path_area.x + 4.0
                    && cx < drag_layout.path_area.right() - 4.0
                    && drag_hits.hit(Point::new(cx, cy))
                        == Some(WidgetId(HIT_SEGMENT_BASE + index as u64))
                {
                    Some((cx, cy))
                } else {
                    None
                }
            })
            .unwrap();
        assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), drag_x, drag_y));
        assert!(app.path_drag.is_some());
        assert!(app.handle_pointer(id, PointerKind::Motion, drag_x - 7.5, drag_y));
        assert_eq!(
            app.registry.get(id).unwrap().path_scroll,
            Some((before_drag + 7.5).min(max))
        );
        app.handle_pointer(
            id,
            PointerKind::Release(POINTER_PRIMARY),
            drag_x - 7.5,
            drag_y,
        );
        assert_eq!(
            app.registry
                .get(id)
                .unwrap()
                .render_cache
                .borrow()
                .path_segment_builds,
            builds,
            "drag scrolling reuses cached path layout"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn double_click_navigates_into_a_directory_and_service_hook_delivers_listing() {
        let dir = scratch("dbl");
        let work = dir.join("work");
        let sub = work.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("inside.txt"), b"x").unwrap();
        let env = env_for(&dir);
        let mut app = FilesApp::mount(env.clone(), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let window = app.registry.get(id).unwrap();
        let row_index = window
            .rows
            .iter()
            .position(|entry| entry.name == "sub")
            .unwrap();
        let layout = crate::render::compute_layout(window);
        let row = crate::render::row_rect(layout.list.unwrap(), row_index, 0.0);
        let (x, y) = center(row);
        for _ in 0..2 {
            app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), x, y);
            app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), x, y);
        }
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert_eq!(app.registry.get(id).unwrap().path, sub.to_string_lossy());

        let mut service = FilesApp::mount(env, &[]).unwrap().service().unwrap();
        let request = Request::new(
            1,
            Call::Invoke {
                argv: vec![
                    "files".to_string(),
                    "new".to_string(),
                    work.to_string_lossy().into_owned(),
                ],
            },
        );
        let (response, _) = service.handle_request(&request);
        assert_eq!(response.reply, tinshell_ipc::Reply::text("ok"));
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            let _ = service.poll(Some(Duration::from_millis(5))).unwrap();
            if service
                .state
                .registry
                .windows()
                .iter()
                .any(|window| !window.rows.is_empty())
            {
                break;
            }
        }
        assert!(
            service
                .state
                .registry
                .windows()
                .iter()
                .any(|window| window.rows.iter().any(|entry| entry.name == "sub"))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn service_prompt_worker_answers_without_blocking_the_loop() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("prompt-worker");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let target = work.join("gone.txt");
        std::fs::write(&target, b"x").unwrap();
        let env = env_for(&dir);
        let bin = env.paths.home.join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let router = bin.join("tinshell-route");
        std::fs::write(&router, "#!/bin/sh\nprintf 'ok\\n'\n").unwrap();
        let mut perms = std::fs::metadata(&router).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&router, perms).unwrap();
        let mut app = FilesApp::mount(env, &[]).unwrap();
        app.config
            .set("trash.useTrash", serde_json::json!(false))
            .unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let index = app
            .registry
            .get(id)
            .unwrap()
            .rows
            .iter()
            .position(|entry| entry.name == "gone.txt")
            .unwrap();
        app.registry.get_mut(id).unwrap().select(Some(index));
        app.trash_active().unwrap();
        assert!(app.registry.get(id).unwrap().pending_confirmation.is_some());
        let hub = &app.hub;
        app.registry
            .get_mut(id)
            .unwrap()
            .confirm_pending_confirmation(hub)
            .unwrap();
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert!(!target.exists(), "confirmed trash action did not delete");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn render_fingerprint_tracks_listing_completion_and_next_deadline_tracks_debounce() {
        let dir = scratch("fingerprint");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let env = env_for(&dir);
        let mut app = FilesApp::mount(env, &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let first = app.render_fingerprint();
        let mut counts = 0usize;
        for now in 0..10u64 {
            app.tick(now * 40);
        }
        assert_eq!(app.render_fingerprint(), first);
        std::fs::write(work.join("later.txt"), b"x").unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut changed = false;
        while Instant::now() < deadline {
            let _ = counts;
            counts += 1;
            app.tick(10_000 + counts as u64 * 400);
            if app.render_fingerprint() != first
                && app
                    .registry
                    .get(id)
                    .unwrap()
                    .rows
                    .iter()
                    .any(|entry| entry.name == "later.txt")
            {
                changed = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(changed);
        assert!(
            app.registry
                .get(id)
                .unwrap()
                .rows
                .iter()
                .any(|entry| entry.name == "later.txt")
        );
        app.registry.get_mut(id).unwrap().debounce.schedule(1234);
        assert_eq!(app.next_deadline_ms(), Some(1234 + 300));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn divider_drag_updates_every_open_window_layout() {
        let dir = scratch("preview-share");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("note.txt"), b"hello").unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let first = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert_eq!(
            app.handle_control(first, BrowserControl::Preview),
            ControlOutcome::Handled
        );
        let second = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert!(app.registry.get(second).unwrap().preview_session.enabled);
        let before = app.registry.get(second).unwrap().preview.width;
        let divider = app
            .registry
            .get(first)
            .and_then(|window| crate::render::compute_layout(window).divider_x)
            .unwrap();
        app.handle_pointer(first, PointerKind::Press(POINTER_PRIMARY), divider, 150.0);
        app.handle_pointer(first, PointerKind::Motion, divider - 60.0, 150.0);
        app.handle_pointer(
            first,
            PointerKind::Release(POINTER_PRIMARY),
            divider - 60.0,
            150.0,
        );
        let first_width = app.registry.get(first).unwrap().preview.width;
        assert_ne!(first_width, before);
        let second_window = app.registry.get(second).unwrap();
        assert_eq!(second_window.preview.width, first_width);
        assert_eq!(second_window.preview_settings.width as f64, first_width);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn external_preview_store_write_reaches_open_window() {
        let dir = scratch("preview-external");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("note.txt"), b"hello").unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        app.handle_control(id, BrowserControl::Preview);
        let mut external = PreviewStore::for_paths(&app.env.paths);
        external.set_width(330);
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            app.sync_preview_from_store();
            if app.registry.get(id).unwrap().preview.width == 330.0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(app.registry.get(id).unwrap().preview.width, 330.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn wheel_axis_over_a_row_scrolls_the_listing() {
        let dir = scratch("wheel-scroll");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        for index in 0..40 {
            std::fs::write(work.join(format!("entry-{index:02}.txt")), b"x").unwrap();
        }
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let window = app.registry.get(id).unwrap();
        let layout = crate::render::compute_layout(window);
        let list = layout.list.expect("listing visible");
        assert!(window.scroll.max_offset() > 0.0);
        let row = crate::render::row_rect(list, 5, 0.0);
        let (x, y) = center(row);
        let notch = tinshell_ui::scroll::WHEEL_NOTCH_PX;
        assert!(app.handle_pointer(id, PointerKind::Axis { dx: 0.0, dy: notch }, x, y));
        let window = app.registry.get(id).unwrap();
        assert!((window.scroll.offset - notch).abs() < f64::EPSILON);
        assert_eq!(window.hover_row, None);
        assert!(app.handle_pointer(
            id,
            PointerKind::Axis {
                dx: 0.0,
                dy: -notch
            },
            x,
            y
        ));
        assert_eq!(app.registry.get(id).unwrap().scroll.offset, 0.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn touchpad_flick_glides_listing_and_stops_on_press_or_wheel() {
        let dir = scratch("flick-scroll");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        for index in 0..80 {
            std::fs::write(work.join(format!("entry-{index:02}.txt")), b"x").unwrap();
        }
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let (x, y) = {
            let window = app.registry.get(id).unwrap();
            let layout = crate::render::compute_layout(window);
            let list = layout.list.expect("listing visible");
            let row = crate::render::row_rect(list, 5, 0.0);
            center(row)
        };
        let touchpad = |dx: f64, dy: f64, stop: bool, timestamp_ms: u64| PointerKind::ScrollAxis {
            dx,
            dy,
            source: AxisSource::Finger,
            stop,
            timestamp_ms,
        };
        assert!(app.handle_pointer(id, touchpad(0.0, 16.0, false, 100), x, y));
        assert!(app.handle_pointer(id, touchpad(0.0, 16.0, false, 116), x, y));
        let immediate = app.registry.get(id).unwrap().scroll.offset;
        assert!(immediate >= 31.0, "immediate {immediate}");
        assert!(app.handle_pointer(id, touchpad(0.0, 0.0, true, 132), x, y));
        app.tick(148);
        let glided = app.registry.get(id).unwrap().scroll.offset;
        assert!(glided > immediate, "flick glided {glided} from {immediate}");
        assert!(glided <= app.registry.get(id).unwrap().scroll.max_offset());
        let held = glided;
        assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), x, y));
        app.tick(164);
        assert!((app.registry.get(id).unwrap().scroll.offset - held).abs() < 1e-6);

        let before_wheel = app.registry.get(id).unwrap().scroll.offset;
        assert!(app.handle_pointer(id, touchpad(0.0, 20.0, false, 200), x, y));
        assert!(app.handle_pointer(id, touchpad(0.0, 0.0, true, 216), x, y));
        let wheel_before = app.registry.get(id).unwrap().scroll.offset;
        assert!(app.handle_pointer(id, PointerKind::Axis { dx: 0.0, dy: 15.0 }, x, y));
        let stepped = app.registry.get(id).unwrap().scroll.offset;
        assert!(stepped > wheel_before && stepped != wheel_before);
        app.tick(232);
        assert!((app.registry.get(id).unwrap().scroll.offset - stepped).abs() < 1e-6);
        let _ = before_wheel;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn touchpad_drag_timeline_follows_raw_deltas_and_coasts_monotonically() {
        let dir = scratch("flick-timeline");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        for index in 0..200 {
            std::fs::write(work.join(format!("entry-{index:03}.txt")), b"x").unwrap();
        }
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let window = app.registry.get(id).unwrap();
        assert!(window.scroll.max_offset() > 200.0);
        let layout = crate::render::compute_layout(window);
        let list = layout.list.expect("listing visible");
        let (x, y) = center(crate::render::row_rect(list, 2, window.scroll.offset));
        let touchpad = |dy: f64, stop: bool, timestamp_ms: u64| PointerKind::ScrollAxis {
            dx: 0.0,
            dy,
            source: AxisSource::Finger,
            stop,
            timestamp_ms,
        };
        let mut raw = 0.0;
        let mut timestamp = 1_000u64;
        let frame_delta = 7.25;
        for _ in 0..12 {
            assert!(app.handle_pointer(id, touchpad(frame_delta, false, timestamp), x, y));
            raw += frame_delta;
            let offset = app.registry.get(id).unwrap().scroll.offset;
            assert!(
                (offset - raw).abs() < 1e-6,
                "drag offset {offset} diverged from raw {raw}"
            );
            timestamp += 16;
        }
        let release = timestamp + 8;
        assert!(app.handle_pointer(id, touchpad(0.0, true, release), x, y));
        let at_lift = app.registry.get(id).unwrap().scroll.offset;
        assert!((at_lift - raw).abs() < 1e-6, "stop frame moved offset");
        app.tick(release);
        assert!((app.registry.get(id).unwrap().scroll.offset - at_lift).abs() < 1e-6);
        let mut steps = Vec::new();
        let mut now = release;
        let mut previous = at_lift;
        while let Some(deadline) = app.registry.get(id).unwrap().flick_deadline_ms(now) {
            if deadline > now + 5_000 || steps.len() > 300 {
                break;
            }
            now = deadline;
            app.tick(now);
            let offset = app.registry.get(id).unwrap().scroll.offset;
            steps.push(offset - previous);
            previous = offset;
        }
        assert!(steps.len() > 8, "coast settled too fast: {steps:?}");
        let per_frame = (frame_delta / 16.0) * (1000.0 / 60.0);
        assert!(
            steps[0] > 0.0 && steps[0] <= per_frame + 1e-6,
            "first post-lift step {} exceeds {per_frame} per frame",
            steps[0]
        );
        for pair in steps.windows(2) {
            assert!(
                pair[1] <= pair[0] + 1e-9,
                "files coast accelerated after lift: {pair:?}"
            );
        }
        assert!(
            app.registry
                .get(id)
                .unwrap()
                .flick_deadline_ms(now)
                .is_none()
        );

        let before_reversal = app.registry.get(id).unwrap().scroll.offset;
        let reverse_ts = now + 100;
        assert!(app.handle_pointer(id, touchpad(-6.0, false, reverse_ts), x, y));
        assert_eq!(
            app.registry.get(id).unwrap().scroll.offset,
            before_reversal - 6.0
        );
        assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), x, y));
        app.tick(reverse_ts + 80);
        assert_eq!(
            app.registry.get(id).unwrap().scroll.offset,
            before_reversal - 6.0,
            "press did not cancel the new touch gesture"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn touchpad_horizontal_swipe_navigates_history_only_after_stop_and_threshold() {
        let dir = scratch("swipe-nav");
        let work = dir.join("work");
        let sub = work.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(work.join("alpha.txt"), b"a").unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let sub_path = sub.to_string_lossy().into_owned();
        {
            let hub = &app.hub;
            app.registry.get_mut(id).unwrap().navigate(&sub_path, hub);
        }
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert_eq!(app.registry.get(id).unwrap().path, sub_path);
        assert!(app.registry.get(id).unwrap().can_go_back());
        let touchpad = |dx: f64, dy: f64, stop: bool, timestamp_ms: u64| PointerKind::ScrollAxis {
            dx,
            dy,
            source: AxisSource::Finger,
            stop,
            timestamp_ms,
        };
        let (x, y) = (300.0, 200.0);

        assert!(app.handle_pointer(id, touchpad(-45.0, 0.0, false, 100), x, y));
        assert!(app.handle_pointer(id, touchpad(-45.0, 0.0, false, 116), x, y));
        assert_eq!(app.registry.get(id).unwrap().path, sub_path);
        assert!(app.handle_pointer(id, touchpad(0.0, 0.0, true, 132), x, y));
        assert_eq!(
            app.registry.get(id).unwrap().path,
            sub_path,
            "mid-range swipe below threshold must cancel without navigating"
        );

        assert!(app.handle_pointer(
            id,
            touchpad(-SWIPE_NAV_THRESHOLD_PX / 2.0, 0.0, false, 200),
            x,
            y
        ));
        assert!(app.handle_pointer(
            id,
            touchpad(-SWIPE_NAV_THRESHOLD_PX / 2.0, 0.0, false, 216),
            x,
            y
        ));
        assert_eq!(
            app.registry.get(id).unwrap().path,
            sub_path,
            "navigation waits for gesture completion"
        );
        assert!(app.handle_pointer(id, touchpad(0.0, 0.0, true, 232), x, y));
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert_eq!(app.registry.get(id).unwrap().path, work.to_string_lossy());

        assert!(app.handle_pointer(
            id,
            touchpad(SWIPE_NAV_THRESHOLD_PX / 2.0, 0.0, false, 300),
            x,
            y
        ));
        assert!(app.handle_pointer(
            id,
            touchpad(SWIPE_NAV_THRESHOLD_PX / 2.0, 0.0, false, 316),
            x,
            y
        ));
        assert!(app.handle_pointer(id, touchpad(0.0, 0.0, true, 332), x, y));
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert_eq!(app.registry.get(id).unwrap().path, sub_path);

        assert!(app.handle_pointer(id, touchpad(-60.0, 0.0, false, 400), 300.0, 20.0));
        assert!(app.handle_pointer(id, touchpad(-60.0, 0.0, false, 416), 300.0, 20.0));
        assert!(app.handle_pointer(id, touchpad(0.0, 0.0, true, 432), 300.0, 20.0));
        assert_eq!(
            app.registry.get(id).unwrap().path,
            sub_path,
            "header swipes leave controls and path bar alone"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn touchpad_swipe_glow_tracks_direction_reversal_and_clears_on_stop() {
        let dir = scratch("swipe-glow");
        let work = dir.join("work");
        let sub_a = work.join("a");
        let sub_b = sub_a.join("b");
        std::fs::create_dir_all(&sub_b).unwrap();
        std::fs::write(work.join("alpha.txt"), b"a").unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let sub_a_path = sub_a.to_string_lossy().into_owned();
        let sub_b_path = sub_b.to_string_lossy().into_owned();
        {
            let hub = &app.hub;
            let window = app.registry.get_mut(id).unwrap();
            window.navigate(&sub_a_path, hub);
        }
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        {
            let hub = &app.hub;
            app.registry.get_mut(id).unwrap().navigate(&sub_b_path, hub);
        }
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        {
            let hub = &app.hub;
            app.registry.get_mut(id).unwrap().back(hub);
        }
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert_eq!(app.registry.get(id).unwrap().path, sub_a_path);
        assert!(app.registry.get(id).unwrap().can_go_back());
        assert!(app.registry.get(id).unwrap().can_go_forward());
        let touchpad = |dx: f64, dy: f64, stop: bool, timestamp_ms: u64| PointerKind::ScrollAxis {
            dx,
            dy,
            source: AxisSource::Finger,
            stop,
            timestamp_ms,
        };
        let (x, y) = (300.0, 200.0);
        let glow = |app: &FilesApp| app.registry.get(id).unwrap().swipe_glow;
        let plain = app.render_fingerprint();
        let half = SWIPE_NAV_THRESHOLD_PX / 2.0;
        let opposite = 40.0;

        assert!(app.handle_pointer(id, touchpad(-half, 0.0, false, 100), x, y));
        assert_eq!(glow(&app), None, "below-threshold swipe stays unlit");
        assert_eq!(app.render_fingerprint(), plain);
        assert!(app.handle_pointer(id, touchpad(-half, 0.0, false, 116), x, y));
        assert_eq!(glow(&app), Some(SwipeDirection::Back));
        let glow_back = app.render_fingerprint();
        assert_ne!(glow_back, plain);
        assert!(app.handle_pointer(id, touchpad(opposite, 0.0, false, 132), x, y));
        assert_eq!(
            glow(&app),
            None,
            "reversal back into the dead zone clears glow"
        );
        assert_eq!(app.render_fingerprint(), plain);
        assert!(app.handle_pointer(id, touchpad(0.0, 0.0, true, 148), x, y));
        assert_eq!(glow(&app), None);
        assert_eq!(
            app.registry.get(id).unwrap().path,
            sub_a_path,
            "reversal cancels the aborted back swipe"
        );

        assert!(app.handle_pointer(id, touchpad(-half, 0.0, false, 200), x, y));
        assert_eq!(glow(&app), None);
        assert!(app.handle_pointer(id, touchpad(-half, 0.0, false, 216), x, y));
        assert_eq!(glow(&app), Some(SwipeDirection::Back));
        assert!(app.handle_pointer(id, touchpad(opposite, 0.0, false, 232), x, y));
        assert_eq!(glow(&app), None);
        assert!(app.handle_pointer(id, touchpad(opposite, 0.0, false, 248), x, y));
        assert_eq!(glow(&app), None, "opposite dead zone stays unlit");
        assert!(app.handle_pointer(
            id,
            touchpad(SWIPE_NAV_THRESHOLD_PX - 2.0 * opposite, 0.0, false, 264),
            x,
            y
        ));
        assert_eq!(glow(&app), Some(SwipeDirection::Forward));
        let glow_forward = app.render_fingerprint();
        assert_ne!(glow_forward, plain);
        assert!(app.handle_pointer(id, touchpad(0.0, 0.0, true, 280), x, y));
        assert_eq!(glow(&app), None);
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert_eq!(
            app.registry.get(id).unwrap().path,
            sub_b_path,
            "armed opposite direction navigates after its own threshold"
        );

        assert!(!app.registry.get(id).unwrap().can_go_forward());
        assert!(app.handle_pointer(id, touchpad(SWIPE_NAV_THRESHOLD_PX, 0.0, false, 300), x, y));
        assert_eq!(
            glow(&app),
            None,
            "disabled history direction stays unlit past threshold"
        );
        assert!(app.handle_pointer(id, touchpad(0.0, 0.0, true, 316), x, y));
        assert_eq!(glow(&app), None);
        assert_eq!(app.registry.get(id).unwrap().path, sub_b_path);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn non_swipe_inputs_do_not_glow_history_arrows() {
        let dir = scratch("swipe-glow-none");
        let work = dir.join("work");
        let sub = work.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        for index in 0..30 {
            std::fs::write(sub.join(format!("entry-{index:02}.txt")), b"x").unwrap();
        }
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let sub_path = sub.to_string_lossy().into_owned();
        {
            let hub = &app.hub;
            app.registry.get_mut(id).unwrap().navigate(&sub_path, hub);
        }
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let glow = |app: &FilesApp| app.registry.get(id).unwrap().swipe_glow;
        let (x, y) = (300.0, 200.0);
        assert!(app.registry.get(id).unwrap().can_go_back());
        assert!(!app.registry.get(id).unwrap().can_go_forward());

        assert!(app.handle_pointer(
            id,
            PointerKind::Axis {
                dx: -120.0,
                dy: 0.0
            },
            x,
            y
        ));
        assert_eq!(glow(&app), None);
        let touchpad = |dx: f64, dy: f64, stop: bool, timestamp_ms: u64| PointerKind::ScrollAxis {
            dx,
            dy,
            source: AxisSource::Finger,
            stop,
            timestamp_ms,
        };
        assert!(app.handle_pointer(id, touchpad(0.0, 30.0, false, 100), x, y));
        assert_eq!(glow(&app), None);
        assert!(app.handle_pointer(id, touchpad(0.0, 30.0, false, 116), x, y));
        assert_eq!(glow(&app), None);
        assert!(app.handle_pointer(id, touchpad(0.0, 0.0, true, 132), x, y));
        assert_eq!(glow(&app), None);
        for kind in [
            PointerKind::Motion,
            PointerKind::Enter,
            PointerKind::Press(POINTER_PRIMARY),
            PointerKind::Release(POINTER_PRIMARY),
            PointerKind::Leave,
        ] {
            let _ = app.handle_pointer(id, kind, x, y);
            assert_eq!(glow(&app), None, "{kind:?} does not glow swipe arrows");
        }
        assert!(app.handle_pointer(id, touchpad(-60.0, 0.0, false, 200), 300.0, 20.0));
        assert_eq!(glow(&app), None, "header swipe does not glow arrows");
        assert!(app.handle_pointer(id, touchpad(0.0, 0.0, true, 216), 300.0, 20.0));
        assert!(app.handle_pointer(
            id,
            PointerKind::ScrollAxis {
                dx: -120.0,
                dy: 0.0,
                source: AxisSource::Wheel,
                stop: false,
                timestamp_ms: 300,
            },
            x,
            y
        ));
        assert_eq!(glow(&app), None);
        assert!(app.handle_pointer(id, touchpad(SWIPE_NAV_THRESHOLD_PX, 0.0, false, 400), x, y));
        assert_eq!(glow(&app), None, "unavailable forward direction stays dark");
        assert!(app.handle_pointer(id, touchpad(0.0, 0.0, true, 416), x, y));
        assert!(app.handle_pointer(
            id,
            touchpad(-(SWIPE_NAV_THRESHOLD_PX + 40.0), 0.0, false, 500),
            x,
            y
        ));
        assert_eq!(glow(&app), Some(SwipeDirection::Back));
        assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), x, y));
        assert_eq!(glow(&app), None, "press cancels swipe glow");
        assert!(app.handle_pointer(id, touchpad(0.0, 0.0, true, 516), x, y));
        assert_eq!(glow(&app), None);
        assert_eq!(app.registry.get(id).unwrap().path, sub_path);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn touchpad_swipe_cancels_on_reversal_press_key_wheel_and_vertical_scroll_wins() {
        let dir = scratch("swipe-cancel");
        let work = dir.join("work");
        let sub = work.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        for index in 0..40 {
            std::fs::write(sub.join(format!("entry-{index:02}.txt")), b"x").unwrap();
        }
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let sub_path = sub.to_string_lossy().into_owned();
        {
            let hub = &app.hub;
            app.registry.get_mut(id).unwrap().navigate(&sub_path, hub);
        }
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let (x, y) = {
            let window = app.registry.get(id).unwrap();
            let layout = crate::render::compute_layout(window);
            let list = layout.list.expect("listing visible");
            center(crate::render::row_rect(list, 5, 0.0))
        };
        let touchpad = |dx: f64, dy: f64, stop: bool, timestamp_ms: u64| PointerKind::ScrollAxis {
            dx,
            dy,
            source: AxisSource::Finger,
            stop,
            timestamp_ms,
        };

        let before = app.registry.get(id).unwrap().scroll.offset;
        assert!(app.handle_pointer(id, touchpad(0.0, 30.0, false, 100), x, y));
        assert!(app.handle_pointer(id, touchpad(0.0, 30.0, false, 116), x, y));
        assert!(app.handle_pointer(id, touchpad(0.0, 0.0, true, 132), x, y));
        let scrolled = app.registry.get(id).unwrap().scroll.offset;
        assert!(
            scrolled > before,
            "vertical touchpad scroll still moves listing"
        );
        assert_eq!(app.registry.get(id).unwrap().path, sub_path);

        app.registry.get_mut(id).unwrap().scroll.scroll_to(0.0);
        assert!(app.handle_pointer(id, touchpad(60.0, 20.0, false, 200), x, y));
        assert!(app.handle_pointer(id, touchpad(0.0, 0.0, true, 216), x, y));
        assert_eq!(app.registry.get(id).unwrap().scroll.offset, 0.0);
        assert_eq!(app.registry.get(id).unwrap().path, sub_path);

        assert!(app.handle_pointer(id, touchpad(-SWIPE_NAV_THRESHOLD_PX, 0.0, false, 300), x, y));
        assert!(app.handle_pointer(id, touchpad(-SWIPE_NAV_THRESHOLD_PX, 0.0, false, 316), x, y));
        assert!(app.handle_pointer(id, touchpad(40.0, 0.0, false, 332), x, y));
        assert!(app.handle_pointer(id, touchpad(0.0, 0.0, true, 348), x, y));
        assert_eq!(
            app.registry.get(id).unwrap().path,
            sub_path,
            "reversing the swipe cancels navigation"
        );

        assert!(app.handle_pointer(
            id,
            touchpad(SWIPE_NAV_THRESHOLD_PX + 40.0, 0.0, false, 400),
            x,
            y
        ));
        assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), x, y));
        assert!(app.handle_pointer(id, touchpad(0.0, 0.0, true, 416), x, y));
        assert_eq!(app.registry.get(id).unwrap().path, sub_path);

        assert!(app.handle_pointer(
            id,
            touchpad(SWIPE_NAV_THRESHOLD_PX + 40.0, 0.0, false, 500),
            x,
            y
        ));
        let _ = app.handle_key(id, Key::Down, Modifiers::default());
        assert!(app.handle_pointer(id, touchpad(0.0, 0.0, true, 516), x, y));
        assert_eq!(app.registry.get(id).unwrap().path, sub_path);

        assert!(app.handle_pointer(
            id,
            touchpad(-(SWIPE_NAV_THRESHOLD_PX + 40.0), 0.0, false, 600),
            x,
            y
        ));
        assert!(app.handle_pointer(id, PointerKind::Axis { dx: 0.0, dy: 15.0 }, x, y));
        assert!(app.handle_pointer(id, touchpad(0.0, 0.0, true, 616), x, y));
        assert_eq!(app.registry.get(id).unwrap().path, sub_path);

        let alt_left = Modifiers {
            alt: true,
            ..Modifiers::default()
        };
        let _ = app.handle_key(id, Key::Left, alt_left);
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert_eq!(app.registry.get(id).unwrap().path, work.to_string_lossy());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pointer_cursor_reports_resize_over_the_divider_during_hover_and_drag() {
        let dir = scratch("divider-cursor");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("alpha.txt"), b"a").unwrap();
        std::fs::write(work.join("beta.txt"), b"b").unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert_eq!(
            app.handle_control(id, BrowserControl::Preview),
            ControlOutcome::Handled
        );
        let key = format!("files-{id}");
        let (divider, row) = {
            let window = app.registry.get(id).unwrap();
            let layout = crate::render::compute_layout(window);
            (
                layout.divider_x.unwrap(),
                center(crate::render::row_rect(
                    layout.list.unwrap(),
                    1,
                    window.scroll.offset,
                )),
            )
        };
        assert_eq!(
            app.pointer_cursor(&key, divider, 150.0),
            CursorRole::EwResize
        );
        assert_eq!(app.pointer_cursor(&key, row.0, row.1), CursorRole::Default);
        app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), divider, 150.0);
        assert_eq!(app.pointer_cursor(&key, 40.0, 150.0), CursorRole::EwResize);
        app.handle_pointer(id, PointerKind::Motion, 40.0, 150.0);
        assert_eq!(app.pointer_cursor(&key, 40.0, 150.0), CursorRole::EwResize);
        app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), 40.0, 150.0);
        assert_eq!(app.pointer_cursor(&key, 4.0, 150.0), CursorRole::Default);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn preview_divider_snap_shut_reopens_while_held_and_syncs_siblings() {
        let dir = scratch("divider-snap-back");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("note.txt"), b"hello").unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let first = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert_eq!(
            app.handle_control(first, BrowserControl::Preview),
            ControlOutcome::Handled
        );
        let second = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert!(app.registry.get(second).unwrap().preview_session.enabled);
        let initial_width = app.preview_settings().width;
        let (divider, body_right) = {
            let window = app.registry.get(first).unwrap();
            let layout = crate::render::compute_layout(window);
            (
                layout.divider_x.unwrap(),
                crate::render::window_width(window),
            )
        };
        let key = format!("files-{first}");
        assert_eq!(
            app.pointer_cursor(&key, divider - 5.0, 150.0),
            CursorRole::EwResize
        );
        assert_eq!(
            app.pointer_cursor(&key, divider + 5.0, 150.0),
            CursorRole::EwResize
        );
        assert_eq!(
            app.pointer_cursor(&key, divider + 9.0, 150.0),
            CursorRole::Default
        );
        app.handle_pointer(first, PointerKind::Press(POINTER_PRIMARY), divider, 150.0);
        let fold_x = body_right - 80.0 - 1.0 - PANED_STRIP;
        app.handle_pointer(first, PointerKind::Motion, fold_x, 150.0);
        assert!(!app.registry.get(first).unwrap().preview_session.enabled);
        assert!(!app.registry.get(first).unwrap().preview.enabled);
        assert_eq!(
            app.pointer_cursor(&key, fold_x, 150.0),
            CursorRole::EwResize,
            "held snap-shut drag keeps the resize cursor"
        );
        assert_eq!(app.preview_settings().width, initial_width);
        assert!(app.preview_settings().enabled);
        assert!(app.registry.get(second).unwrap().preview.enabled);
        let open_x = body_right - 320.0 - 1.0 - PANED_STRIP;
        app.handle_pointer(first, PointerKind::Motion, open_x, 150.0);
        assert!(app.registry.get(first).unwrap().preview_session.enabled);
        assert!(app.registry.get(first).unwrap().preview.enabled);
        assert_eq!(app.registry.get(first).unwrap().preview.width, 320.0);
        assert_eq!(app.registry.get(second).unwrap().preview.width, 320.0);
        assert_eq!(app.preview_settings().width, 320);
        assert_eq!(
            app.pointer_cursor(&key, open_x, 150.0),
            CursorRole::EwResize
        );
        app.handle_pointer(first, PointerKind::Release(POINTER_PRIMARY), open_x, 150.0);
        let new_divider = app
            .registry
            .get(first)
            .and_then(|window| crate::render::compute_layout(window).divider_x)
            .unwrap();
        assert_eq!(
            app.pointer_cursor(&key, new_divider, 150.0),
            CursorRole::EwResize
        );
        assert_eq!(app.preview_settings().width, 320);
        assert!(app.registry.get(first).unwrap().preview_session.enabled);
        assert!(app.registry.get(second).unwrap().preview.enabled);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn preview_divider_release_on_closed_side_stays_closed() {
        let dir = scratch("divider-release-closed");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("note.txt"), b"hello").unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let first = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        app.handle_control(first, BrowserControl::Preview);
        let second = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let initial_width = app.preview_settings().width;
        let (divider, body_right) = {
            let window = app.registry.get(first).unwrap();
            let layout = crate::render::compute_layout(window);
            (
                layout.divider_x.unwrap(),
                crate::render::window_width(window),
            )
        };
        app.handle_pointer(first, PointerKind::Press(POINTER_PRIMARY), divider, 150.0);
        let fold_x = body_right - 80.0 - 1.0 - PANED_STRIP;
        app.handle_pointer(first, PointerKind::Motion, fold_x, 150.0);
        app.handle_pointer(first, PointerKind::Release(POINTER_PRIMARY), fold_x, 150.0);
        assert!(!app.registry.get(first).unwrap().preview_session.enabled);
        assert!(!app.registry.get(first).unwrap().preview.enabled);
        assert_eq!(app.preview_settings().width, initial_width);
        assert!(app.preview_settings().enabled);
        assert!(app.registry.get(second).unwrap().preview.enabled);
        let key = format!("files-{first}");
        assert_eq!(app.pointer_cursor(&key, fold_x, 150.0), CursorRole::Default);
        let open_x = body_right - 320.0 - 1.0 - PANED_STRIP;
        app.handle_pointer(first, PointerKind::Motion, open_x, 150.0);
        assert!(!app.registry.get(first).unwrap().preview_session.enabled);
        assert_eq!(app.preview_settings().width, initial_width);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn divider_press_after_resize_keeps_width_and_drag_tracks_cursor_delta() {
        let dir = scratch("divider-resize-drag");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("note.txt"), b"hello").unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert_eq!(
            app.handle_control(id, BrowserControl::Preview),
            ControlOutcome::Handled
        );
        let key = format!("files-{id}");
        for (width, height) in [(940_u32, 520_u32), (560, 400), (1_000, 640), (620, 390)] {
            app.preview_store.set_width(260);
            app.refresh_all();
            app.window_event(
                &key,
                &WindowEvent::Configure {
                    window: tinshell_app::WindowId(0),
                    width,
                    height,
                },
            );
            for scale in [1.0, 2.0] {
                let window = app.registry.get(id).unwrap();
                let png = crate::render::render_browser_png(window, scale).unwrap();
                let surface =
                    cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(&png)).unwrap();
                assert_eq!(surface.width(), (f64::from(width) * scale).round() as i32);
            }
            let divider = {
                let window = app.registry.get(id).unwrap();
                assert_eq!(window.preview.width, 260.0);
                let layout = crate::render::compute_layout(window);
                let divider = layout.divider_x.unwrap();
                let window_w = crate::render::window_width(window);
                assert!(divider < window_w - 1.0);
                divider
            };
            assert_eq!(
                app.pointer_cursor(&key, divider, 150.0),
                CursorRole::EwResize,
                "{width} wide divider stays under the cursor"
            );
            app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), divider, 150.0);
            assert_eq!(
                app.registry.get(id).unwrap().preview.width,
                260.0,
                "{width} press leaves preview width unchanged"
            );
            let after_press = app
                .registry
                .get(id)
                .and_then(|window| crate::render::compute_layout(window).divider_x)
                .unwrap();
            assert_eq!(
                after_press, divider,
                "{width} press leaves divider in place"
            );
            app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), divider, 150.0);
            assert_eq!(app.registry.get(id).unwrap().preview.width, 260.0);

            let drag_left = divider - 20.0;
            app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), divider, 150.0);
            app.handle_pointer(id, PointerKind::Motion, drag_left, 150.0);
            let widened = app.registry.get(id).unwrap().preview.width;
            assert_eq!(
                widened, 280.0,
                "{width} drag delta changes preview width exactly by delta"
            );
            let moved = app
                .registry
                .get(id)
                .and_then(|window| crate::render::compute_layout(window).divider_x)
                .unwrap();
            assert_eq!(moved, drag_left, "{width} divider follows the cursor");
            assert_eq!(
                app.pointer_cursor(&key, drag_left, 150.0),
                CursorRole::EwResize
            );
            app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), drag_left, 150.0);
            assert_eq!(app.registry.get(id).unwrap().preview.width, 280.0);
            let settled = app
                .registry
                .get(id)
                .and_then(|window| crate::render::compute_layout(window).divider_x)
                .unwrap();
            assert_eq!(settled, drag_left);

            let drag_right = settled + 12.0;
            app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), settled, 150.0);
            app.handle_pointer(id, PointerKind::Motion, drag_right, 150.0);
            assert_eq!(
                app.registry.get(id).unwrap().preview.width,
                268.0,
                "{width} opposite drag delta changes width exactly"
            );
            let narrowed = app
                .registry
                .get(id)
                .and_then(|window| crate::render::compute_layout(window).divider_x)
                .unwrap();
            assert_eq!(
                narrowed, drag_right,
                "{width} divider tracks rightward delta"
            );
            app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), drag_right, 150.0);
            assert_eq!(app.registry.get(id).unwrap().preview.width, 268.0);
            assert_eq!(app.preview_settings().width, 268);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn column_separators_drag_resize_each_column_and_update_hits() {
        let dir = scratch("column-resize");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        for name in ["alpha.txt", "beta.txt", "gamma.txt"] {
            std::fs::write(work.join(name), b"content").unwrap();
        }
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let key = format!("files-{id}");
        let (header_y, name0, size0, modified0, sep1, sep2) = {
            let window = app.registry.get(id).unwrap();
            let layout = crate::render::compute_layout(window);
            let columns = layout.columns.unwrap();
            (
                columns.header.y + crate::browser::COLUMN_HEADER_HEIGHT / 2.0,
                columns.name_column.width,
                columns.size_column.unwrap().width,
                columns.modified_column.unwrap().width,
                columns.size_column.unwrap().x,
                columns.modified_column.unwrap().x,
            )
        };
        assert_eq!(
            app.pointer_cursor(&key, sep1, header_y),
            CursorRole::EwResize
        );
        assert_eq!(
            app.pointer_cursor(&key, sep2, header_y),
            CursorRole::EwResize
        );
        let header_name = app
            .registry
            .get(id)
            .and_then(|window| crate::render::compute_layout(window).columns)
            .map(|columns| columns.name_header)
            .unwrap();
        assert_eq!(
            app.pointer_cursor(&key, header_name.x + 8.0, header_y),
            CursorRole::Default
        );
        app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), sep1, header_y);
        assert_eq!(app.pointer_cursor(&key, 10.0, 150.0), CursorRole::EwResize);
        app.handle_pointer(id, PointerKind::Motion, sep1 - 20.0, header_y);
        assert_eq!(app.pointer_cursor(&key, 10.0, 150.0), CursorRole::EwResize);
        app.handle_pointer(
            id,
            PointerKind::Release(POINTER_PRIMARY),
            sep1 - 20.0,
            header_y,
        );
        let (columns, name1, size1, modified1) = {
            let window = app.registry.get(id).unwrap();
            let layout = crate::render::compute_layout(window);
            let columns = layout.columns.unwrap();
            (
                columns,
                columns.name_column.width,
                columns.size_column.unwrap().width,
                columns.modified_column.unwrap().width,
            )
        };
        assert!((name1 - (name0 - 20.0)).abs() < 0.01);
        assert!((size1 - (size0 + 20.0)).abs() < 0.01);
        assert_eq!(modified1, modified0);
        let new_sep1 = columns.size_column.unwrap().x;
        assert_eq!(
            app.pointer_cursor(&key, new_sep1, header_y),
            CursorRole::EwResize
        );
        assert_eq!(app.pointer_hit(id, new_sep1, header_y), Some(WidgetId(500)));
        let size_header = columns.size_header.unwrap();
        app.handle_pointer(
            id,
            PointerKind::Press(POINTER_PRIMARY),
            size_header.x + size_header.width / 2.0,
            header_y,
        );
        app.handle_pointer(
            id,
            PointerKind::Release(POINTER_PRIMARY),
            size_header.x + size_header.width / 2.0,
            header_y,
        );
        assert_eq!(app.registry.get(id).unwrap().order.key, SortKey::Size);
        let columns = app
            .registry
            .get(id)
            .and_then(|window| crate::render::compute_layout(window).columns)
            .unwrap();
        let sep2 = columns.modified_column.unwrap().x;
        app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), sep2, header_y);
        app.handle_pointer(id, PointerKind::Motion, sep2 - 15.0, header_y);
        app.handle_pointer(
            id,
            PointerKind::Release(POINTER_PRIMARY),
            sep2 - 15.0,
            header_y,
        );
        let (columns, name2, size2, modified2) = {
            let window = app.registry.get(id).unwrap();
            let layout = crate::render::compute_layout(window);
            let columns = layout.columns.unwrap();
            (
                columns,
                columns.name_column.width,
                columns.size_column.unwrap().width,
                columns.modified_column.unwrap().width,
            )
        };
        assert_eq!(name2, name1);
        assert!((size2 - (size1 - 15.0)).abs() < 0.05);
        assert!((modified2 - (modified1 + 15.0)).abs() < 0.05);
        let new_sep2 = columns.modified_column.unwrap().x;
        assert_eq!(
            app.pointer_cursor(&key, new_sep2, header_y),
            CursorRole::EwResize
        );
        assert_eq!(app.pointer_hit(id, new_sep2, header_y), Some(WidgetId(501)));
        let min_size = crate::render::column_title_widths(app.registry.get(id).unwrap()).1;
        app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), new_sep1, header_y);
        app.handle_pointer(id, PointerKind::Motion, 2000.0, header_y);
        app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), 2000.0, header_y);
        let window = app.registry.get(id).unwrap();
        let layout = crate::render::compute_layout(window);
        let columns = layout.columns.unwrap();
        assert!((columns.size_column.unwrap().width - min_size).abs() < 0.01);
        assert!(columns.name_column.width > 0.0);
        let list = layout.list.unwrap();
        let scroll_point = Point::new(
            list.x + 10.0,
            list.y + crate::browser::COLUMN_HEADER_HEIGHT + 10.0,
        );
        assert_eq!(
            layout.hit_map(window).scroll_target(scroll_point),
            Some(WidgetId(HIT_LIST))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pointer_cursor_reports_resize_over_name_modified_separator_when_size_hidden() {
        let dir = scratch("column-resize-hidden-size");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        for name in ["alpha.txt", "beta.txt"] {
            std::fs::write(work.join(name), b"content").unwrap();
        }
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let window = app.registry.get_mut(id).unwrap();
        window.policy.show_size = false;
        window.rerender();
        let key = format!("files-{id}");
        let (header_y, sep, modified_header) = {
            let window = app.registry.get(id).unwrap();
            let layout = crate::render::compute_layout(window);
            let columns = layout.columns.unwrap();
            assert!(columns.size_column.is_none());
            (
                columns.header.y + crate::browser::COLUMN_HEADER_HEIGHT / 2.0,
                columns.modified_column.unwrap().x,
                columns.modified_header.unwrap(),
            )
        };
        assert_eq!(app.pointer_hit(id, sep, header_y), Some(WidgetId(502)));
        assert_eq!(
            app.pointer_cursor(&key, sep, header_y),
            CursorRole::EwResize
        );
        assert_eq!(
            app.pointer_cursor(&key, modified_header.x + 8.0, header_y),
            CursorRole::Default
        );
        app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), sep, header_y);
        assert_eq!(app.pointer_cursor(&key, 10.0, 150.0), CursorRole::EwResize);
        app.handle_pointer(id, PointerKind::Motion, sep - 25.0, header_y);
        assert_eq!(app.pointer_cursor(&key, 10.0, 150.0), CursorRole::EwResize);
        app.handle_pointer(
            id,
            PointerKind::Release(POINTER_PRIMARY),
            sep - 25.0,
            header_y,
        );
        let moved = app
            .registry
            .get(id)
            .and_then(|window| crate::render::compute_layout(window).columns)
            .unwrap()
            .modified_column
            .unwrap()
            .x;
        assert_eq!(
            app.pointer_cursor(&key, moved, header_y),
            CursorRole::EwResize
        );
        assert_eq!(app.pointer_hit(id, moved, header_y), Some(WidgetId(502)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn status_bar_absorbs_pointer_over_a_row() {
        let dir = scratch("status-absorb");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        for index in 0..10 {
            std::fs::write(work.join(format!("file-{index:02}.txt")), b"x").unwrap();
        }
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert_eq!(app.registry.get(id).unwrap().selection, Some(0));
        let (status, row) = {
            let window = app.registry.get(id).unwrap();
            let layout = crate::render::compute_layout(window);
            (
                layout.status,
                crate::render::row_rect(layout.list.unwrap(), 6, window.scroll.offset),
            )
        };
        assert!(row.y < status.bottom() && row.bottom() > status.y);
        let x = status.right() - 20.0;
        let y = status.y + status.height / 2.0;
        {
            let window = app.registry.get(id).unwrap();
            let layout = crate::render::compute_layout(window);
            assert_eq!(
                layout.hit_map(window).hit(Point::new(x, y)),
                Some(WidgetId(HIT_STATUS))
            );
            assert_eq!(
                layout.hit_map(window).cursor_at(Point::new(x, y)),
                CursorRole::Default
            );
        }
        assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), x, y));
        app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), x, y);
        assert_eq!(app.registry.get(id).unwrap().selection, Some(0));
        assert!(app.handle_pointer(id, PointerKind::Motion, x, y));
        assert_eq!(app.registry.get(id).unwrap().hover_row, None);
        let before = app.registry.get(id).unwrap().scroll.offset;
        assert!(app.handle_pointer(id, PointerKind::Axis { dx: 0.0, dy: 1.0 }, x, y));
        assert_eq!(app.registry.get(id).unwrap().scroll.offset, before);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn preview_details_wheel_touch_scroll_clamps_and_keeps_divider_target() {
        let dir = scratch("preview-details-scroll");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("alpha.txt"), b"a").unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let selected = app.registry.get(id).unwrap().selected().cloned();
        {
            let window = app.registry.get_mut(id).unwrap();
            window.width = 620.0;
            window.height = 360.0;
            window.preview.enabled = true;
            window.preview.mode = PreviewMode::Pane;
            window.preview.width = 260.0;
            window.preview.current = selected;
            window.preview.openable = true;
            window.preview.details = (0..40)
                .map(|index| crate::preview::DetailRow {
                    label: if index % 2 == 0 {
                        "modified".to_string()
                    } else {
                        format!("label-{index}")
                    },
                    value: format!("value-{index}"),
                })
                .collect();
        }
        let window = app.registry.get(id).unwrap();
        let layout = crate::render::compute_layout(window);
        let preview_layout = layout.preview.clone().unwrap();
        let details = preview_layout.details.unwrap();
        let divider_x = layout.divider_x.unwrap();
        let max_scroll = preview_layout.details_max_scroll();
        assert!(max_scroll > 0.0);
        let hits = layout.hit_map(window);
        let center = (
            details.x + details.width / 2.0,
            details.y + details.height / 2.0,
        );
        assert_eq!(
            hits.hit(Point::new(center.0, center.1)),
            Some(WidgetId(HIT_PREVIEW_DETAILS))
        );
        assert_eq!(
            hits.scroll_target(Point::new(center.0, center.1)),
            Some(WidgetId(HIT_PREVIEW_DETAILS))
        );
        assert_eq!(
            hits.cursor_at(Point::new(center.0, center.1)),
            CursorRole::Default
        );
        assert!(divider_x < details.x);
        assert_eq!(
            hits.hit(Point::new(details.x + 1.0, center.1)),
            Some(WidgetId(HIT_PREVIEW_DIVIDER))
        );
        let thumb = preview_layout.details_scrollbar.unwrap();
        let thumb_point = (thumb.x + thumb.width / 2.0, thumb.y + thumb.height / 2.0);
        assert_eq!(
            hits.hit(Point::new(thumb_point.0, thumb_point.1)),
            Some(WidgetId(651))
        );
        assert_eq!(
            hits.scroll_target(Point::new(thumb_point.0, thumb_point.1)),
            Some(WidgetId(HIT_PREVIEW_DETAILS))
        );
        assert_eq!(
            hits.cursor_at(Point::new(thumb_point.0, thumb_point.1)),
            CursorRole::Grab
        );

        let selection = app.registry.get(id).unwrap().selection;
        assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), center.0, center.1));
        assert!(app.handle_pointer(
            id,
            PointerKind::Release(POINTER_PRIMARY),
            center.0,
            center.1
        ));
        assert_eq!(app.registry.get(id).unwrap().selection, selection);
        assert!(app.registry.get(id).unwrap().status_rename.is_none());
        assert!(app.handle_pointer(
            id,
            PointerKind::Press(POINTER_PRIMARY),
            thumb_point.0,
            thumb_point.1
        ));
        assert!(app.handle_pointer(
            id,
            PointerKind::Release(POINTER_PRIMARY),
            thumb_point.0,
            thumb_point.1
        ));
        assert_eq!(app.registry.get(id).unwrap().selection, selection);
        assert!(app.registry.get(id).unwrap().status_rename.is_none());

        let list_scroll = app.registry.get(id).unwrap().scroll.offset;
        let notch = tinshell_ui::scroll::WHEEL_NOTCH_PX;
        assert!(app.handle_pointer(
            id,
            PointerKind::Axis { dx: 0.0, dy: notch },
            thumb_point.0,
            thumb_point.1
        ));
        assert!((app.registry.get(id).unwrap().preview.details_scroll.offset - notch).abs() < 1e-6);
        assert_eq!(app.registry.get(id).unwrap().scroll.offset, list_scroll);
        app.registry
            .get_mut(id)
            .unwrap()
            .preview
            .details_scroll
            .offset = 0.0;
        assert!(app.handle_pointer(
            id,
            PointerKind::Axis { dx: 0.0, dy: notch },
            center.0,
            center.1
        ));
        assert!((app.registry.get(id).unwrap().preview.details_scroll.offset - notch).abs() < 1e-6);
        assert_eq!(app.registry.get(id).unwrap().scroll.offset, list_scroll);
        for _ in 0..100 {
            app.handle_pointer(
                id,
                PointerKind::Axis { dx: 0.0, dy: notch },
                center.0,
                center.1,
            );
        }
        let offset = app.registry.get(id).unwrap().preview.details_scroll.offset;
        assert!((offset - max_scroll).abs() < 1e-6);
        let clamped = crate::render::compute_layout(app.registry.get(id).unwrap())
            .preview
            .unwrap();
        assert_eq!(clamped.details_scroll_offset, max_scroll);
        for _ in 0..100 {
            app.handle_pointer(
                id,
                PointerKind::Axis {
                    dx: 0.0,
                    dy: -notch,
                },
                center.0,
                center.1,
            );
        }
        assert_eq!(
            app.registry.get(id).unwrap().preview.details_scroll.offset,
            0.0
        );

        let key = format!("files-{id}");
        let touch = |phase: TouchPhase, x: f64, y: f64| WindowEvent::Touch {
            window: WindowId(1),
            phase,
            id: 1,
            x,
            y,
        };
        app.window_event(&key, &touch(TouchPhase::Down, thumb_point.0, thumb_point.1));
        assert!(app.preview_touch.is_some());
        app.window_event(&key, &touch(TouchPhase::Up, thumb_point.0, thumb_point.1));
        assert!(app.preview_touch.is_none());
        app.window_event(&key, &touch(TouchPhase::Down, center.0, center.1));
        assert!(app.preview_touch.is_some());
        app.window_event(&key, &touch(TouchPhase::Motion, center.0, center.1 - 30.0));
        assert!((app.registry.get(id).unwrap().preview.details_scroll.offset - 30.0).abs() < 1e-6);
        app.window_event(&key, &touch(TouchPhase::Up, center.0, center.1 - 30.0));
        assert!(app.preview_touch.is_none());
        let held = app.registry.get(id).unwrap().preview.details_scroll.offset;
        app.window_event(&key, &touch(TouchPhase::Motion, center.0, center.1 - 60.0));
        assert_eq!(
            app.registry.get(id).unwrap().preview.details_scroll.offset,
            held
        );
        app.window_event(&key, &touch(TouchPhase::Down, 10.0, 100.0));
        assert!(app.preview_touch.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn status_filename_hover_glow_and_inline_rename() {
        let dir = scratch("status-rename");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("alpha.txt"), b"a").unwrap();
        std::fs::write(work.join("beta.txt"), b"b").unwrap();
        std::fs::create_dir_all(work.join("taken")).unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let key = format!("files-{id}");
        let index_of = |app: &FilesApp, name: &str| {
            app.registry
                .get(id)
                .unwrap()
                .rows
                .iter()
                .position(|entry| entry.name == name)
                .unwrap()
        };
        let alpha_index = index_of(&app, "alpha.txt");
        app.registry.get_mut(id).unwrap().select(Some(alpha_index));
        let status_name = crate::render::compute_layout(app.registry.get(id).unwrap())
            .status_name
            .unwrap();
        let plain = crate::render::render_browser_png(app.registry.get(id).unwrap(), 2.0).unwrap();
        let (nx, ny) = center(status_name);
        app.handle_pointer(id, PointerKind::Motion, nx, ny);
        assert!(app.registry.get(id).unwrap().hover_status_name);
        assert_eq!(app.pointer_cursor(&key, nx, ny), CursorRole::Default);
        let hovered =
            crate::render::render_browser_png(app.registry.get(id).unwrap(), 2.0).unwrap();
        assert_ne!(hovered, plain);
        let row = app
            .registry
            .get(id)
            .and_then(|window| {
                let layout = crate::render::compute_layout(window);
                Some(center(crate::render::row_rect(
                    layout.list?,
                    0,
                    window.scroll.offset,
                )))
            })
            .unwrap();
        app.handle_pointer(id, PointerKind::Motion, row.0, row.1);
        assert!(!app.registry.get(id).unwrap().hover_status_name);
        app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), nx, ny);
        app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), nx, ny);
        assert!(app.registry.get(id).unwrap().status_rename.is_some());
        assert_eq!(
            app.registry
                .get(id)
                .unwrap()
                .status_rename
                .as_ref()
                .unwrap()
                .input
                .text(),
            "alpha.txt"
        );
        app.window_event(
            &key,
            &WindowEvent::Key {
                window: WindowId(1),
                keycode: 0,
                keysym: None,
                utf8: Some("renamed.txt".to_string()),
                pressed: true,
                modifiers: tinshell_app::KeyModifiers::default(),
            },
        );
        assert_eq!(
            app.registry
                .get(id)
                .unwrap()
                .status_rename
                .as_ref()
                .unwrap()
                .input
                .text(),
            "renamed.txt"
        );
        app.handle_key(id, Key::Enter, Modifiers::default());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert!(app.registry.get(id).unwrap().status_rename.is_none());
        assert!(work.join("renamed.txt").exists());
        assert!(!work.join("alpha.txt").exists());

        let beta_index = index_of(&app, "beta.txt");
        app.registry.get_mut(id).unwrap().select(Some(beta_index));
        let status_name = crate::render::compute_layout(app.registry.get(id).unwrap())
            .status_name
            .unwrap();
        let (nx, ny) = center(status_name);
        app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), nx, ny);
        app.registry
            .get_mut(id)
            .unwrap()
            .status_rename
            .as_mut()
            .unwrap()
            .input
            .set_text("ignored.txt");
        app.handle_key(id, Key::Escape, Modifiers::default());
        assert!(app.registry.get(id).unwrap().status_rename.is_none());
        assert!(work.join("beta.txt").exists());
        assert!(!work.join("ignored.txt").exists());

        app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), nx, ny);
        app.registry
            .get_mut(id)
            .unwrap()
            .status_rename
            .as_mut()
            .unwrap()
            .input
            .set_text("bad/name");
        app.handle_key(id, Key::Enter, Modifiers::default());
        assert_eq!(
            app.registry.get(id).unwrap().error.as_deref(),
            Some("invalid name")
        );
        assert!(work.join("beta.txt").exists());

        app.registry.get_mut(id).unwrap().set_error(None);
        let status_name = crate::render::compute_layout(app.registry.get(id).unwrap())
            .status_name
            .unwrap();
        let (nx, ny) = center(status_name);
        app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), nx, ny);
        app.registry
            .get_mut(id)
            .unwrap()
            .status_rename
            .as_mut()
            .unwrap()
            .input
            .set_text("taken");
        app.handle_key(id, Key::Enter, Modifiers::default());
        assert_eq!(app.registry.get(id).unwrap().error, None);
        assert!(app.registry.get(id).unwrap().pending_confirmation.is_some());
        assert!(work.join("beta.txt").exists());
        assert!(work.join("taken").is_dir());
        let _ = app.handle_key(id, Key::Escape, Modifiers::default());
        assert!(app.registry.get(id).unwrap().pending_confirmation.is_none());

        app.registry.get_mut(id).unwrap().set_error(None);
        let status_name = crate::render::compute_layout(app.registry.get(id).unwrap())
            .status_name
            .unwrap();
        let (nx, ny) = center(status_name);
        app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), nx, ny);
        assert!(app.registry.get(id).unwrap().status_rename.is_some());
        app.window_event(
            &key,
            &WindowEvent::Focus {
                window: WindowId(1),
                focused: false,
            },
        );
        assert!(app.registry.get(id).unwrap().status_rename.is_none());
        assert!(work.join("beta.txt").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn status_rename_click_places_caret_and_drag_selects_text() {
        let dir = scratch("status-click");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("alpha-long-name.txt"), b"a").unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert!(app.registry.get_mut(id).unwrap().begin_status_rename());
        let text_len = app
            .registry
            .get(id)
            .unwrap()
            .status_rename
            .as_ref()
            .unwrap()
            .input
            .text()
            .len();
        for target in [0usize, 4, 9, text_len] {
            let (x, y, area) = {
                let window = app.registry.get(id).unwrap();
                let layout = crate::render::compute_layout(window);
                let caret = crate::render::status_rename_caret_x(window, &layout, target).unwrap();
                let area = crate::render::status_rename_area(&layout);
                let x = if target == 0 {
                    caret + 0.25
                } else {
                    caret + 1.0
                };
                (x, area.y + area.height / 2.0, area)
            };
            assert!(x > area.x && x < area.right());
            assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), x, y));
            assert_eq!(
                app.registry
                    .get(id)
                    .unwrap()
                    .status_rename
                    .as_ref()
                    .unwrap()
                    .input
                    .cursor(),
                target
            );
            assert!(
                app.registry
                    .get(id)
                    .unwrap()
                    .status_rename
                    .as_ref()
                    .unwrap()
                    .input
                    .selection()
                    .is_none()
            );
            assert_eq!(app.status_rename_drag, Some((id, target)));
            assert!(app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), x, y));
            assert!(app.status_rename_drag.is_none());
        }
        let (start_x, end_x, y) = {
            let window = app.registry.get(id).unwrap();
            let layout = crate::render::compute_layout(window);
            let area = crate::render::status_rename_area(&layout);
            (
                crate::render::status_rename_caret_x(window, &layout, 2).unwrap() + 1.0,
                crate::render::status_rename_caret_x(window, &layout, 7).unwrap() + 1.0,
                area.y + area.height / 2.0,
            )
        };
        assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), start_x, y));
        assert!(app.handle_pointer(id, PointerKind::Motion, end_x, y));
        assert_eq!(
            app.registry
                .get(id)
                .unwrap()
                .status_rename
                .as_ref()
                .unwrap()
                .input
                .selection(),
            Some((2, 7))
        );
        assert!(app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), end_x, y));
        assert!(app.status_rename_drag.is_none());
        let trailing = {
            let window = app.registry.get(id).unwrap();
            let layout = crate::render::compute_layout(window);
            let area = crate::render::status_rename_area(&layout);
            (area.right() - 1.0, area.y + area.height / 2.0, text_len)
        };
        assert!(app.handle_pointer(
            id,
            PointerKind::Press(POINTER_PRIMARY),
            trailing.0,
            trailing.1
        ));
        assert_eq!(
            app.registry
                .get(id)
                .unwrap()
                .status_rename
                .as_ref()
                .unwrap()
                .input
                .cursor(),
            trailing.2
        );
        assert!(app.handle_pointer(
            id,
            PointerKind::Release(POINTER_PRIMARY),
            trailing.0,
            trailing.1
        ));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn header_path_edit_click_places_caret_and_drag_selects_text() {
        let dir = scratch("path-edit-click");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("alpha.txt"), b"a").unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        app.registry.get_mut(id).unwrap().path_bar.begin_edit();
        let text_len = app.registry.get(id).unwrap().path_bar.input().char_count();
        for target in [0usize, 3, text_len / 2, text_len] {
            let (x, y, area) = {
                let window = app.registry.get_mut(id).unwrap();
                window.path_bar.input_mut().set_cursor(target);
                let layout = crate::render::compute_layout(window);
                let caret = crate::render::path_edit_caret_x(window, &layout, target).unwrap();
                let area = crate::render::path_edit_text_rect(&layout);
                let x = if target == 0 {
                    caret + 0.25
                } else if caret + 1.0 < area.right() {
                    caret + 1.0
                } else {
                    caret - 0.25
                };
                (x, area.y + area.height / 2.0, area)
            };
            assert!(
                x > area.x && x < area.right(),
                "target {target} x {x} area {area:?}"
            );
            assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), x, y));
            assert_eq!(
                app.registry.get(id).unwrap().path_bar.input().cursor(),
                target
            );
            assert_eq!(app.path_edit_drag, Some((id, target)));
            assert!(app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), x, y));
            assert!(app.path_edit_drag.is_none());
        }
        let (start_x, end_x, y) = {
            let window = app.registry.get_mut(id).unwrap();
            window.path_bar.input_mut().set_cursor(0);
            let layout = crate::render::compute_layout(window);
            let area = crate::render::path_edit_text_rect(&layout);
            (
                crate::render::path_edit_caret_x(window, &layout, 1).unwrap() + 1.0,
                crate::render::path_edit_caret_x(window, &layout, 5).unwrap() + 1.0,
                area.y + area.height / 2.0,
            )
        };
        assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), start_x, y));
        assert!(app.handle_pointer(id, PointerKind::Motion, end_x, y));
        assert_eq!(
            app.registry.get(id).unwrap().path_bar.input().selection(),
            Some((1, 5))
        );
        assert!(app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), end_x, y));
        let (trailing_x, trailing_y, len) = {
            let window = app.registry.get_mut(id).unwrap();
            let len = window.path_bar.input().char_count();
            window.path_bar.input_mut().set_cursor(len);
            let layout = crate::render::compute_layout(window);
            let area = crate::render::path_edit_text_rect(&layout);
            (
                area.right() - 1.0,
                area.y + area.height / 2.0,
                window.path_bar.input().char_count(),
            )
        };
        assert!(app.handle_pointer(
            id,
            PointerKind::Press(POINTER_PRIMARY),
            trailing_x,
            trailing_y
        ));
        assert_eq!(app.registry.get(id).unwrap().path_bar.input().cursor(), len);
        app.registry.get_mut(id).unwrap().path_bar.end_edit();
        app.registry.get_mut(id).unwrap().path_bar.begin_edit();
        let long_path = format!("/tmp/{}", "long-directory-name/".repeat(12));
        app.registry
            .get_mut(id)
            .unwrap()
            .path_bar
            .input_mut()
            .set_text(&long_path);
        let (inner, y, len) = {
            let window = app.registry.get(id).unwrap();
            let layout = crate::render::compute_layout(window);
            let inner = crate::render::path_edit_text_rect(&layout);
            (
                inner,
                inner.y + inner.height / 2.0,
                window.path_bar.input().char_count(),
            )
        };
        assert!(app.handle_pointer(
            id,
            PointerKind::Press(POINTER_PRIMARY),
            inner.right() - 1.0,
            y
        ));
        assert_eq!(app.registry.get(id).unwrap().path_bar.input().cursor(), len);
        app.registry
            .get_mut(id)
            .unwrap()
            .path_bar
            .input_mut()
            .set_cursor(0);
        assert!(app.handle_pointer(
            id,
            PointerKind::Press(POINTER_PRIMARY),
            inner.x + inner.width / 2.0,
            y
        ));
        let mid = app.registry.get(id).unwrap().path_bar.input().cursor();
        assert!(mid > 0 && mid < len, "mid index {mid}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn header_button_hover_shows_tooltip_after_delay_and_hides_on_leave_or_press() {
        let dir = scratch("tooltip");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("alpha.txt"), b"a").unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let (x, y) = app
            .registry
            .get(id)
            .and_then(|window| {
                crate::render::compute_layout(window).control_rect(BrowserControl::Reload)
            })
            .map(center)
            .unwrap();
        app.handle_pointer(id, PointerKind::Motion, x, y);
        assert!(app.registry.get(id).unwrap().tooltip.is_none());
        assert!(app.registry.get(id).unwrap().tooltip_since.is_some());
        app.tick(100);
        assert!(app.registry.get(id).unwrap().tooltip.is_none());
        app.registry.get_mut(id).unwrap().tooltip_since =
            Some(Instant::now() - Duration::from_millis(400));
        app.registry.get_mut(id).unwrap().update_tooltip();
        assert_eq!(
            app.registry.get(id).unwrap().tooltip,
            Some(BrowserControl::Reload)
        );
        let layout = crate::render::compute_layout(app.registry.get(id).unwrap());
        let bounds =
            crate::render::header_tooltip_bounds(app.registry.get(id).unwrap(), &layout).unwrap();
        assert!(bounds.right() <= layout.surface.right() + 0.001);
        assert!(bounds.bottom() <= layout.surface.bottom() + 0.001);
        app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), x, y);
        assert!(app.registry.get(id).unwrap().tooltip.is_none());
        app.handle_pointer(id, PointerKind::Motion, x, y);
        app.registry.get_mut(id).unwrap().tooltip_since =
            Some(Instant::now() - Duration::from_millis(400));
        app.registry.get_mut(id).unwrap().update_tooltip();
        assert_eq!(
            app.registry.get(id).unwrap().tooltip,
            Some(BrowserControl::Reload)
        );
        app.handle_pointer(id, PointerKind::Leave, x, y);
        assert!(app.registry.get(id).unwrap().tooltip.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn preview_toggle_shows_loading_placeholder_and_cancels_stale_loads() {
        let dir = scratch("preview-toggle-async");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let png = |width: f64, height: f64| {
            tinshell_ui::HeadlessSurface::render_png(
                tinshell_ui::RenderTarget::new(width, height, 1.0),
                |canvas| {
                    canvas.fill_rect(
                        Rect::new(0.0, 0.0, width, height),
                        tinshell_draw::Paint::new(0.2, 0.5, 0.8, 1.0),
                    );
                },
            )
            .unwrap()
        };
        std::fs::write(work.join("first.png"), png(2.0, 2.0)).unwrap();
        std::fs::write(work.join("second.png"), png(5.0, 4.0)).unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let index_of = |app: &FilesApp, name: &str| {
            app.registry
                .get(id)
                .unwrap()
                .rows
                .iter()
                .position(|entry| entry.name == name)
                .unwrap()
        };
        let first_index = index_of(&app, "first.png");
        let second_index = index_of(&app, "second.png");
        app.registry.get_mut(id).unwrap().select(Some(first_index));
        assert_eq!(
            app.handle_control(id, BrowserControl::Preview),
            ControlOutcome::Handled
        );
        assert!(matches!(
            app.registry.get(id).unwrap().preview.content,
            crate::preview::PreviewContent::Loading { frame: 0 }
        ));
        assert!(
            app.registry
                .get(id)
                .unwrap()
                .preview
                .details
                .iter()
                .any(|row| row.label == "dimensions" && row.value == "2 × 2")
        );
        assert!(!app.registry.get(id).unwrap().preview.openable);
        assert_eq!(
            app.handle_control(id, BrowserControl::Preview),
            ControlOutcome::Handled
        );
        assert!(matches!(
            app.registry.get(id).unwrap().preview.content,
            crate::preview::PreviewContent::Empty
        ));
        assert!(!app.registry.get(id).unwrap().preview.is_loading());
        assert_eq!(
            app.handle_control(id, BrowserControl::Preview),
            ControlOutcome::Handled
        );
        assert!(matches!(
            app.registry.get(id).unwrap().preview.content,
            crate::preview::PreviewContent::Loading { frame: 0 }
        ));
        app.registry.get_mut(id).unwrap().select(Some(second_index));
        assert!(matches!(
            app.registry.get(id).unwrap().preview.content,
            crate::preview::PreviewContent::Loading { frame: 0 }
        ));
        assert!(app.wait_for_previews(Duration::from_secs(2)));
        match &app.registry.get(id).unwrap().preview.content {
            crate::preview::PreviewContent::Still { width, height, .. } => {
                assert_eq!((*width, *height), (5, 4));
            }
            other => panic!("expected latest still, got {other:?}"),
        }
        assert_eq!(
            app.handle_control(id, BrowserControl::Preview),
            ControlOutcome::Handled
        );
        assert!(matches!(
            app.registry.get(id).unwrap().preview.content,
            crate::preview::PreviewContent::Empty
        ));
        std::thread::sleep(Duration::from_millis(20));
        app.poll_previews();
        assert!(matches!(
            app.registry.get(id).unwrap().preview.content,
            crate::preview::PreviewContent::Empty
        ));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn breadcrumb_caret_opens_on_release_toggles_same_and_switches_carets() {
        let dir = scratch("caret-click");
        let root = dir.join("root");
        let alpha = root.join("alpha");
        let deep = alpha.join("deep");
        std::fs::create_dir_all(&deep).unwrap();
        for name in ["beta", "gamma"] {
            std::fs::create_dir_all(root.join(name)).unwrap();
        }
        for name in ["sibling-a", "sibling-b"] {
            std::fs::create_dir_all(alpha.join(name)).unwrap();
        }
        let work_text = deep.to_string_lossy().into_owned();
        let alpha_text = alpha.to_string_lossy().into_owned();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work_text);
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        app.registry.get_mut(id).unwrap().width = 2400.0;
        let layout = crate::render::compute_layout(app.registry.get(id).unwrap());
        let caret_for = |target: &str| {
            let next = layout
                .segments
                .iter()
                .position(|segment| segment.target.as_ref() == target)
                .unwrap();
            (next - 1, layout.segments[next - 1].rect)
        };
        let (caret_a, rect_a) = caret_for(&alpha_text);
        let (caret_b, rect_b) = caret_for(&work_text);
        assert!(layout.segments[caret_a].target.is_empty());
        assert!(layout.segments[caret_b].target.is_empty());
        let (ax, ay) = center(rect_a);
        let (bx, by) = center(rect_b);

        assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), ax, ay));
        assert!(
            app.registry.get(id).unwrap().breadcrumb_menu.is_none(),
            "press alone does not open the popup"
        );
        assert!(app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), ax, ay));
        assert_eq!(
            app.registry
                .get(id)
                .unwrap()
                .breadcrumb_menu
                .as_ref()
                .unwrap()
                .arrow_index,
            caret_a
        );

        assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), ax, ay));
        assert_eq!(
            app.registry
                .get(id)
                .unwrap()
                .breadcrumb_menu
                .as_ref()
                .unwrap()
                .arrow_index,
            caret_a,
            "pressing the open caret keeps the popup until release"
        );
        assert!(app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), ax, ay));
        assert!(
            app.registry.get(id).unwrap().breadcrumb_menu.is_none(),
            "releasing the same caret closes its popup"
        );

        app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), ax, ay);
        app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), ax, ay);
        assert_eq!(
            app.registry
                .get(id)
                .unwrap()
                .breadcrumb_menu
                .as_ref()
                .unwrap()
                .arrow_index,
            caret_a
        );
        assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), bx, by));
        assert_eq!(
            app.registry
                .get(id)
                .unwrap()
                .breadcrumb_menu
                .as_ref()
                .unwrap()
                .arrow_index,
            caret_a,
            "pressing another caret keeps the old popup open"
        );
        assert!(app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), bx, by));
        assert_eq!(
            app.registry
                .get(id)
                .unwrap()
                .breadcrumb_menu
                .as_ref()
                .unwrap()
                .arrow_index,
            caret_b,
            "releasing another caret switches the popup without closing"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn breadcrumb_arrow_opens_scrollable_sibling_popup_and_dismisses() {
        let dir = scratch("breadcrumb-menu");
        let root = dir.join("root");
        let work = root.join("beta");
        std::fs::create_dir_all(&work).unwrap();
        for name in ["alpha", "gamma"] {
            std::fs::create_dir_all(root.join(name)).unwrap();
        }
        for index in 0..15 {
            std::fs::create_dir_all(root.join(format!("zz-{index:02}"))).unwrap();
        }
        std::fs::create_dir_all(
            root.join(
                "a-very-long-sibling-directory-name-that-overflows-the-breadcrumb-popup-width-0123456789abcdefghijklmnopqrstuvwxyz",
            ),
        )
        .unwrap();
        let work_text = work.to_string_lossy().into_owned();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work_text);
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        app.registry.get_mut(id).unwrap().width = 2400.0;
        let (arrow_index, arrow_rect) = {
            let window = app.registry.get(id).unwrap();
            let layout = crate::render::compute_layout(window);
            let index = layout
                .segments
                .iter()
                .enumerate()
                .find(|(index, segment)| {
                    segment.target.is_empty()
                        && layout
                            .segments
                            .get(index + 1)
                            .is_some_and(|next| next.target.as_ref() == work_text.as_str())
                })
                .map(|(index, _)| index)
                .unwrap();
            (index, layout.segments[index].rect)
        };
        let (arrow_x, arrow_y) = center(arrow_rect);
        app.handle_pointer(id, PointerKind::Motion, arrow_x, arrow_y);
        assert_eq!(
            app.registry.get(id).unwrap().hover_segment,
            Some(arrow_index)
        );
        assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), arrow_x, arrow_y));
        assert!(app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), arrow_x, arrow_y));
        let (menu_rect, alpha_index, max_horizontal_scroll) = {
            let window = app.registry.get(id).unwrap();
            let menu = window.breadcrumb_menu.as_ref().unwrap();
            assert_eq!(menu.parent, root.to_string_lossy());
            let beta = menu
                .entries
                .iter()
                .position(|entry| entry.label == "beta")
                .unwrap();
            let alpha = menu
                .entries
                .iter()
                .position(|entry| entry.label == "alpha")
                .unwrap();
            assert!(menu.entries[beta].current);
            assert!(
                menu.entries
                    .iter()
                    .enumerate()
                    .all(|(index, entry)| entry.current == (index == beta))
            );
            let layout = crate::render::compute_layout(window);
            let menu_layout = layout.breadcrumb_menu.as_ref().unwrap();
            assert!(menu_layout.rect.x >= 0.0 && menu_layout.rect.y >= 0.0);
            assert!(menu_layout.rect.right() <= layout.surface.right() + 0.001);
            assert!(menu_layout.rect.bottom() <= layout.surface.bottom() + 0.001);
            assert!(menu_layout.rect.y >= arrow_rect.bottom());
            assert!(menu_layout.max_scroll > 0.0);
            assert!(menu_layout.rows.len() < menu.entries.len());
            assert!(
                menu_layout
                    .rows
                    .iter()
                    .any(|row| row.index == beta && row.active)
            );
            (menu_layout.rect, alpha, menu_layout.max_horizontal_scroll)
        };
        let (menu_x, menu_y) = center(menu_rect);
        let notch = tinshell_ui::scroll::WHEEL_NOTCH_PX;
        let max_scroll = crate::render::compute_layout(app.registry.get(id).unwrap())
            .breadcrumb_menu
            .unwrap()
            .max_scroll;
        assert!(max_horizontal_scroll > 0.0);
        assert!(app.handle_pointer(id, PointerKind::Axis { dx: notch, dy: 0.0 }, menu_x, menu_y));
        assert!(
            (app.registry
                .get(id)
                .unwrap()
                .breadcrumb_menu
                .as_ref()
                .unwrap()
                .horizontal_scroll_offset
                - notch)
                .abs()
                < 1e-6
        );
        assert_eq!(
            app.registry
                .get(id)
                .unwrap()
                .breadcrumb_menu
                .as_ref()
                .unwrap()
                .scroll_offset,
            0.0
        );
        for _ in 0..200 {
            app.handle_pointer(id, PointerKind::Axis { dx: notch, dy: 0.0 }, menu_x, menu_y);
        }
        assert_eq!(
            app.registry
                .get(id)
                .unwrap()
                .breadcrumb_menu
                .as_ref()
                .unwrap()
                .horizontal_scroll_offset,
            max_horizontal_scroll
        );
        for _ in 0..200 {
            app.handle_pointer(
                id,
                PointerKind::Axis {
                    dx: -notch,
                    dy: 0.0,
                },
                menu_x,
                menu_y,
            );
        }
        assert_eq!(
            app.registry
                .get(id)
                .unwrap()
                .breadcrumb_menu
                .as_ref()
                .unwrap()
                .horizontal_scroll_offset,
            0.0
        );
        assert!(app.handle_pointer(id, PointerKind::Axis { dx: 0.0, dy: notch }, menu_x, menu_y));
        assert!(
            (app.registry
                .get(id)
                .unwrap()
                .breadcrumb_menu
                .as_ref()
                .unwrap()
                .scroll_offset
                - notch)
                .abs()
                < 1e-6
        );
        for _ in 0..40 {
            app.handle_pointer(id, PointerKind::Axis { dx: 0.0, dy: notch }, menu_x, menu_y);
        }
        assert_eq!(
            app.registry
                .get(id)
                .unwrap()
                .breadcrumb_menu
                .as_ref()
                .unwrap()
                .scroll_offset,
            max_scroll
        );
        for _ in 0..40 {
            app.handle_pointer(
                id,
                PointerKind::Axis {
                    dx: 0.0,
                    dy: -notch,
                },
                menu_x,
                menu_y,
            );
        }
        assert_eq!(
            app.registry
                .get(id)
                .unwrap()
                .breadcrumb_menu
                .as_ref()
                .unwrap()
                .scroll_offset,
            0.0
        );
        let row_rect = crate::render::compute_layout(app.registry.get(id).unwrap())
            .breadcrumb_menu
            .unwrap()
            .rows
            .iter()
            .find(|row| row.index == alpha_index)
            .unwrap()
            .rect;
        let (row_x, row_y) = center(row_rect);
        assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), row_x, row_y));
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert!(app.registry.get(id).unwrap().breadcrumb_menu.is_none());
        assert_eq!(
            app.registry.get(id).unwrap().path,
            root.join("alpha").to_string_lossy()
        );

        let layout = crate::render::compute_layout(app.registry.get(id).unwrap());
        let arrow_index = layout
            .segments
            .iter()
            .enumerate()
            .find(|(index, segment)| {
                segment.target.is_empty()
                    && layout
                        .segments
                        .get(index + 1)
                        .is_some_and(|next| next.target.ends_with("/alpha"))
            })
            .map(|(index, _)| index)
            .unwrap();
        let arrow = layout.segments[arrow_index].rect;
        let (ax, ay) = center(arrow);
        app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), ax, ay);
        app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), ax, ay);
        assert!(app.registry.get(id).unwrap().breadcrumb_menu.is_some());
        assert!(
            app.registry
                .get(id)
                .unwrap()
                .breadcrumb_menu
                .as_ref()
                .unwrap()
                .entries
                .iter()
                .any(|entry| entry.label == "alpha" && entry.current)
        );
        let selection = app.registry.get(id).unwrap().selection;
        assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), 20.0, 220.0));
        assert!(app.registry.get(id).unwrap().breadcrumb_menu.is_none());
        assert_eq!(app.registry.get(id).unwrap().selection, selection);

        app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), ax, ay);
        app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), ax, ay);
        assert!(app.registry.get(id).unwrap().breadcrumb_menu.is_some());
        let _ = app.handle_key(id, Key::Escape, Modifiers::default());
        assert!(app.registry.get(id).unwrap().breadcrumb_menu.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn header_bar_absorbs_empty_pointer_and_wheel_and_keeps_targets() {
        let dir = scratch("header-absorb");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(work.join("alpha-folder")).unwrap();
        for index in 0..40 {
            std::fs::write(work.join(format!("entry-{index:02}.txt")), b"x").unwrap();
        }
        let work_text = work.to_string_lossy().into_owned();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work_text);
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        {
            let window = app.registry.get_mut(id).unwrap();
            window.width = 620.0;
            window.path_scroll = Some(0.0);
            window.select(Some(5));
            window.scroll.offset = 20.0;
            assert!(
                window.rows[0].is_dir,
                "folder row sits under the Size header"
            );
        }
        let before_path = app
            .registry
            .get(id)
            .unwrap()
            .selected_path()
            .unwrap()
            .to_string();
        let (
            header_point,
            size_header_point,
            separator_point,
            hidden_rect,
            arrow_point,
            home_point,
        ) = {
            let window = app.registry.get(id).unwrap();
            let layout = crate::render::compute_layout(window);
            let columns = layout.columns.as_ref().unwrap();
            let row0 = crate::render::row_rect(layout.list.unwrap(), 0, window.scroll.offset);
            let header_point = (300.0, layout.header.bottom() - 2.0);
            let size = columns.size_header.unwrap();
            let size_header_point = (size.x + size.width / 2.0, size.y + size.height / 2.0);
            assert!(
                row0.y < size_header_point.1 && row0.bottom() > size_header_point.1,
                "folder row overlaps the header strip"
            );
            let separator_point = (columns.size_column.unwrap().x, size_header_point.1);
            let hidden_rect = layout.control_rect(BrowserControl::Hidden).unwrap();
            let arrow_point = layout
                .segments
                .iter()
                .find(|segment| segment.target.is_empty() && segment.rect.x >= layout.path_area.x)
                .map(|segment| center(segment.rect))
                .unwrap();
            let home_point = layout
                .segments
                .iter()
                .find(|segment| segment.target.as_ref() == "/")
                .map(|segment| center(segment.rect))
                .unwrap();
            (
                header_point,
                size_header_point,
                separator_point,
                hidden_rect,
                arrow_point,
                home_point,
            )
        };
        let hits = {
            let window = app.registry.get(id).unwrap();
            let layout = crate::render::compute_layout(window);
            layout.hit_map(window)
        };
        assert_eq!(
            hits.hit(Point::new(header_point.0, header_point.1)),
            Some(WidgetId(HIT_HEADER_ABSORB))
        );
        assert_eq!(
            hits.hit(Point::new(size_header_point.0, size_header_point.1)),
            Some(WidgetId(HIT_COLUMN_HEADER))
        );
        assert_eq!(
            hits.cursor_at(Point::new(separator_point.0, separator_point.1)),
            CursorRole::EwResize
        );

        app.handle_pointer(id, PointerKind::Motion, header_point.0, header_point.1);
        {
            let window = app.registry.get(id).unwrap();
            assert_eq!(window.hover_row, None);
            assert_eq!(window.hover_segment, None);
            assert_eq!(window.hover_control, None);
            assert_eq!(window.hover_column, None);
            assert!(window.tooltip.is_none());
        }
        assert!(app.handle_pointer(
            id,
            PointerKind::Press(POINTER_PRIMARY),
            header_point.0,
            header_point.1
        ));
        assert!(app.handle_pointer(
            id,
            PointerKind::Release(POINTER_PRIMARY),
            header_point.0,
            header_point.1
        ));
        assert!(!app.registry.get(id).unwrap().path_bar.is_editing());
        assert!(app.registry.get(id).unwrap().status_rename.is_none());
        assert_eq!(
            app.registry.get(id).unwrap().selected_path(),
            Some(before_path.as_str())
        );
        let notch = tinshell_ui::scroll::WHEEL_NOTCH_PX;
        assert!(app.handle_pointer(
            id,
            PointerKind::Axis { dx: 0.0, dy: notch },
            header_point.0,
            header_point.1
        ));
        assert_eq!(app.registry.get(id).unwrap().scroll.offset, 20.0);

        app.handle_pointer(
            id,
            PointerKind::Motion,
            size_header_point.0,
            size_header_point.1,
        );
        {
            let window = app.registry.get(id).unwrap();
            assert_eq!(window.hover_row, None);
            assert_eq!(window.hover_column, Some(SortKey::Size));
        }
        assert!(app.handle_pointer(
            id,
            PointerKind::Axis { dx: 0.0, dy: notch },
            size_header_point.0,
            size_header_point.1
        ));
        assert_eq!(app.registry.get(id).unwrap().scroll.offset, 20.0);
        assert!(app.handle_pointer(
            id,
            PointerKind::Press(POINTER_PRIMARY),
            size_header_point.0,
            size_header_point.1
        ));
        assert!(app.handle_pointer(
            id,
            PointerKind::Release(POINTER_PRIMARY),
            size_header_point.0,
            size_header_point.1
        ));
        {
            let window = app.registry.get(id).unwrap();
            assert_eq!(window.order.key, SortKey::Size);
            assert_eq!(window.selected_path(), Some(before_path.as_str()));
            assert_ne!(
                window.selected_path(),
                window.rows.first().map(|e| e.path.as_str())
            );
        }

        let size_before = crate::render::compute_layout(app.registry.get(id).unwrap())
            .columns
            .unwrap()
            .size_column
            .unwrap()
            .width;
        assert!(app.handle_pointer(
            id,
            PointerKind::Press(POINTER_PRIMARY),
            separator_point.0,
            separator_point.1
        ));
        assert!(app.column_drag.is_some());
        assert!(app.handle_pointer(
            id,
            PointerKind::Motion,
            separator_point.0 - 24.0,
            separator_point.1
        ));
        assert!(app.handle_pointer(
            id,
            PointerKind::Release(POINTER_PRIMARY),
            separator_point.0 - 24.0,
            separator_point.1
        ));
        let size_after = crate::render::compute_layout(app.registry.get(id).unwrap())
            .columns
            .unwrap()
            .size_column
            .unwrap()
            .width;
        assert_ne!(size_after, size_before);

        let (hx, hy) = center(hidden_rect);
        assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), hx, hy));
        assert!(app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), hx, hy));
        assert!(app.show_hidden());

        assert!(app.handle_pointer(
            id,
            PointerKind::Press(POINTER_PRIMARY),
            arrow_point.0,
            arrow_point.1
        ));
        assert!(app.handle_pointer(
            id,
            PointerKind::Release(POINTER_PRIMARY),
            arrow_point.0,
            arrow_point.1
        ));
        assert!(app.registry.get(id).unwrap().breadcrumb_menu.is_some());
        assert!(app.handle_pointer(
            id,
            PointerKind::Press(POINTER_PRIMARY),
            header_point.0,
            header_point.1
        ));
        assert!(app.registry.get(id).unwrap().breadcrumb_menu.is_none());
        assert_eq!(
            app.registry.get(id).unwrap().selected_path(),
            Some(before_path.as_str())
        );

        assert!(app.handle_pointer(
            id,
            PointerKind::Press(POINTER_PRIMARY),
            home_point.0,
            home_point.1
        ));
        assert!(app.handle_pointer(
            id,
            PointerKind::Release(POINTER_PRIMARY),
            home_point.0,
            home_point.1
        ));
        assert_eq!(app.registry.get(id).unwrap().path, "/");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn root_path_slash_keeps_navigation_hover_and_tooltip() {
        let dir = scratch("home-slash");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        {
            let window = app.registry.get_mut(id).unwrap();
            window.width = 1200.0;
            window.path_scroll = Some(0.0);
        }
        let (home_index, home_point) = {
            let window = app.registry.get(id).unwrap();
            let layout = crate::render::compute_layout(window);
            let index = layout
                .segments
                .iter()
                .position(|segment| segment.target.as_ref() == "/")
                .unwrap();
            assert_eq!(layout.segments[index].label.as_ref(), "/");
            (index, center(layout.segments[index].rect))
        };
        app.handle_pointer(id, PointerKind::Motion, home_point.0, home_point.1);
        assert_eq!(
            app.registry.get(id).unwrap().hover_segment,
            Some(home_index)
        );
        assert!(app.registry.get(id).unwrap().path_tooltip.is_none());
        assert!(app.registry.get(id).unwrap().path_tooltip_since.is_some());
        app.registry.get_mut(id).unwrap().path_tooltip_since =
            Some(Instant::now() - Duration::from_millis(400));
        app.registry.get_mut(id).unwrap().update_tooltip();
        assert_eq!(app.registry.get(id).unwrap().path_tooltip, Some(home_index));
        {
            let window = app.registry.get(id).unwrap();
            let layout = crate::render::compute_layout(window);
            let bounds = crate::render::header_tooltip_bounds(window, &layout).unwrap();
            assert!(bounds.right() <= layout.surface.right() + 0.001);
            assert!(bounds.bottom() <= layout.surface.bottom() + 0.001);
        }
        assert!(app.handle_pointer(
            id,
            PointerKind::Press(POINTER_PRIMARY),
            home_point.0,
            home_point.1
        ));
        assert!(app.registry.get(id).unwrap().path_tooltip.is_none());
        assert!(app.handle_pointer(
            id,
            PointerKind::Release(POINTER_PRIMARY),
            home_point.0,
            home_point.1
        ));
        assert_eq!(app.registry.get(id).unwrap().path, "/");
        let _ = app.wait_for_listings(Duration::from_secs(2));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[derive(Clone, Default)]
    struct FakeHypr {
        inner: Arc<std::sync::Mutex<FakeHyprInner>>,
    }

    struct FakeHyprInner {
        clients: Result<Vec<tinshell_app::HyprClient>, String>,
        eval: Vec<String>,
        dispatches: Vec<String>,
        active: Option<f64>,
    }

    impl Default for FakeHyprInner {
        fn default() -> Self {
            Self {
                clients: Ok(Vec::new()),
                eval: Vec::new(),
                dispatches: Vec::new(),
                active: None,
            }
        }
    }

    impl FakeHypr {
        fn new(clients: Vec<tinshell_app::HyprClient>) -> Self {
            Self {
                inner: Arc::new(std::sync::Mutex::new(FakeHyprInner {
                    clients: Ok(clients),
                    ..FakeHyprInner::default()
                })),
            }
        }

        fn with_active_workspace(
            clients: Vec<tinshell_app::HyprClient>,
            active: Option<f64>,
        ) -> Self {
            Self {
                inner: Arc::new(std::sync::Mutex::new(FakeHyprInner {
                    clients: Ok(clients),
                    active,
                    ..FakeHyprInner::default()
                })),
            }
        }

        fn empty() -> Self {
            Self::new(Vec::new())
        }

        fn eval_codes(&self) -> Vec<String> {
            self.inner.lock().unwrap().eval.clone()
        }

        fn dispatches(&self) -> Vec<String> {
            self.inner.lock().unwrap().dispatches.clone()
        }
    }

    impl tinshell_app::HyprlandBridge for FakeHypr {
        fn eval(&mut self, code: &str) -> Result<(), String> {
            self.inner.lock().unwrap().eval.push(code.to_string());
            Ok(())
        }

        fn clients(&mut self) -> Result<Vec<tinshell_app::HyprClient>, String> {
            self.inner.lock().unwrap().clients.clone()
        }

        fn dispatch(&mut self, lua: &str) -> Result<(), String> {
            self.inner.lock().unwrap().dispatches.push(lua.to_string());
            Ok(())
        }

        fn active_workspace(&mut self) -> Result<Option<f64>, String> {
            Ok(self.inner.lock().unwrap().active)
        }
    }

    fn payload_for(path: &Path) -> serde_json::Value {
        FilesWindowPayload {
            path: path.to_string_lossy().into_owned(),
            ..Default::default()
        }
        .to_value()
    }

    fn record_for(key: &str, title: &str, path: &Path, geometry: WindowGeometry) -> WindowRecord {
        WindowRecord::new(key, title, geometry).with_state(payload_for(path))
    }

    fn add_files(dir: &Path, count: usize) {
        std::fs::create_dir_all(dir).unwrap();
        for index in 0..count {
            std::fs::write(dir.join(format!("file-{index:02}.txt")), b"x").unwrap();
        }
    }

    #[test]
    fn restore_round_trips_multiple_windows_view_state_and_geometry() {
        let dir = scratch("restore-roundtrip");
        let work1 = dir.join("work-one");
        let sub1 = work1.join("sub-one");
        let sub2 = work1.join("sub-two");
        add_files(&sub1, 20);
        std::fs::create_dir_all(&sub2).unwrap();
        let work2 = dir.join("work-two");
        add_files(&work2, 2);

        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        app.set_hyprland(Box::new(FakeHypr::empty()));
        let id1 = app.create_window(&work1.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        {
            let hub = &app.hub;
            app.registry
                .get_mut(id1)
                .unwrap()
                .navigate(&sub1.to_string_lossy(), hub);
        }
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        {
            let hub = &app.hub;
            app.registry
                .get_mut(id1)
                .unwrap()
                .navigate(&sub2.to_string_lossy(), hub);
        }
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        {
            let hub = &app.hub;
            app.registry.get_mut(id1).unwrap().back(hub);
        }
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        {
            let window = app.registry.get_mut(id1).unwrap();
            window.sort_by_column(SortKey::Size);
            window.sort_by_column(SortKey::Size);
            window.select(Some(12));
            window.column_widths.size = Some(150.0);
            window.column_widths.modified = Some(130.0);
        }
        app.window_event(
            &format!("files-{id1}"),
            &WindowEvent::Configure {
                window: tinshell_app::WindowId(0),
                width: 760,
                height: 430,
            },
        );
        app.preview_store.set_mode(PreviewMode::Full);
        app.preview_store.set_width(320);
        {
            let store = &mut app.preview_store;
            app.registry.get_mut(id1).unwrap().toggle_preview(store);
        }
        assert!(app.wait_for_previews(Duration::from_secs(2)));
        let preview_item = {
            let window = app.registry.get_mut(id1).unwrap();
            let entry = window.rows[2].clone();
            window.preview.follow(Some(&entry));
            entry.path
        };
        let expected_path = sub1.to_string_lossy().into_owned();
        let expected_selected = app
            .registry
            .get(id1)
            .unwrap()
            .selected_path()
            .map(str::to_string);
        let expected_scroll = app.registry.get(id1).unwrap().scroll.offset;
        let expected_back = app.registry.get(id1).unwrap().back_stack.clone();
        let expected_forward = app.registry.get(id1).unwrap().forward_stack.clone();
        let geometry1 = WindowGeometry {
            x: 50.0,
            y: 60.0,
            w: 760.0,
            h: 430.0,
            workspace_id: Some(3.0),
            workspace_name: Some("three".into()),
            output_name: None,
            output_description: Some("BOE panel".into()),
        };
        app.session.set_geometry("files-1", geometry1.clone());

        let id2 = app.create_window(&work2.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        {
            let window = app.registry.get_mut(id2).unwrap();
            window.width = 640.0;
            window.height = 410.0;
            window.preview_session.enabled = false;
            window.preview_settings = PreviewSettings {
                enabled: false,
                mode: PreviewMode::Pane,
                width: 260,
            };
            window.sync_preview_layout();
            window.follow_preview();
        }
        let geometry2 = WindowGeometry {
            x: 900.0,
            y: 60.0,
            w: 640.0,
            h: 410.0,
            workspace_id: Some(3.0),
            workspace_name: Some("three".into()),
            output_name: None,
            output_description: Some("BOE panel".into()),
        };
        app.session.set_geometry("files-2", geometry2.clone());
        app.registry.focus(id2);
        app.registry.focus(id1);

        app.tick(1000);
        assert!(
            app.state.session().windows.is_empty(),
            "snapshot is debounced"
        );
        app.tick(1000 + STATE_WRITE_DEBOUNCE_MS);
        let written = app.state.session();
        assert_eq!(written.windows.len(), 2);
        assert_eq!(written.active.as_deref(), Some("files-1"));
        assert_eq!(written.windows[0].geometry, geometry1);
        assert_eq!(written.windows[1].geometry, geometry2);
        let reloaded = FilesState::for_paths(&app.env.paths);
        assert_eq!(reloaded.session().windows.len(), 2);

        let mut restored = FilesApp::mount(env_for(&dir), &[]).unwrap();
        restored.set_hyprland(Box::new(FakeHypr::empty()));
        restored.mount_lazy().unwrap();
        assert!(restored.wait_for_listings(Duration::from_secs(2)));
        assert!(restored.wait_for_previews(Duration::from_secs(2)));
        assert_eq!(restored.registry.windows().len(), 2);
        assert_eq!(
            restored.registry.active().map(|window| window.key.as_str()),
            Some("files-1")
        );
        let window1 = restored.registry.get(1).unwrap();
        assert_eq!(window1.key, "files-1");
        assert_eq!(window1.path, expected_path);
        assert_eq!(window1.back_stack, expected_back);
        assert_eq!(window1.forward_stack, expected_forward);
        assert_eq!(
            window1.selected_path().map(str::to_string),
            expected_selected
        );
        assert!((window1.scroll.offset - expected_scroll).abs() < 0.001);
        assert_eq!(window1.order.key, SortKey::Size);
        assert!(!window1.order.ascending);
        assert_eq!(window1.column_widths.size, Some(150.0));
        assert_eq!(window1.column_widths.modified, Some(130.0));
        assert!(window1.preview_session.enabled);
        assert!(window1.preview.enabled);
        assert_eq!(window1.preview.mode, PreviewMode::Full);
        assert_eq!(window1.preview.width, 320.0);
        assert!(window1.preview.is_full());
        assert_eq!(
            window1
                .preview
                .current
                .as_ref()
                .map(|entry| entry.path.clone()),
            Some(preview_item)
        );
        assert_eq!((window1.width, window1.height), (760.0, 430.0));
        let window2 = restored.registry.get(2).unwrap();
        assert_eq!(window2.key, "files-2");
        assert_eq!(window2.path, work2.to_string_lossy());
        assert!(!window2.preview_session.enabled);
        assert!(!window2.preview.enabled);
        assert_eq!((window2.width, window2.height), (640.0, 410.0));
        assert!(restored.preview_store.settings().enabled);
        assert_eq!(restored.preview_store.settings().width, 320);
        assert_eq!(restored.session.geometry("files-1"), Some(&geometry1));
        assert_eq!(restored.session.geometry("files-2"), Some(&geometry2));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn user_close_removes_record_while_unmount_preserves_it() {
        let dir = scratch("close-modes");
        let work = dir.join("work");
        add_files(&work, 2);
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        app.set_hyprland(Box::new(FakeHypr::empty()));
        let id1 = app.create_window(&work.to_string_lossy());
        let id2 = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        app.tick(1000);
        app.tick(1000 + STATE_WRITE_DEBOUNCE_MS);
        assert_eq!(app.state.session().windows.len(), 2);

        assert!(app.close_window(id1));
        let after_one = app.state.session();
        assert_eq!(after_one.windows.len(), 1);
        assert_eq!(after_one.windows[0].key, "files-2");
        assert_eq!(
            FilesState::for_paths(&app.env.paths)
                .session()
                .windows
                .len(),
            1
        );
        assert!(app.close_window(id2));
        assert!(app.state.session().windows.is_empty());
        assert!(app.take_unload_request());
        let mut empty = FilesApp::mount(env_for(&dir), &[]).unwrap();
        empty.set_hyprland(Box::new(FakeHypr::empty()));
        assert!(!empty.restore_wanted());
        empty.mount_lazy().unwrap();
        assert!(empty.registry.is_empty());
        let _ = std::fs::remove_dir_all(dir);

        let dir = scratch("unmount-preserves");
        let work = dir.join("work");
        add_files(&work, 2);
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        app.set_hyprland(Box::new(FakeHypr::empty()));
        let id1 = app.create_window(&work.to_string_lossy());
        let _ = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        app.tick(1000);
        app.tick(1000 + STATE_WRITE_DEBOUNCE_MS);
        app.unmount_lazy();
        assert!(app.registry.is_empty());
        assert_eq!(app.state.session().windows.len(), 2);
        assert_eq!(
            FilesState::for_paths(&app.env.paths)
                .session()
                .windows
                .len(),
            2
        );

        let mut restored = FilesApp::mount(env_for(&dir), &[]).unwrap();
        restored.set_hyprland(Box::new(FakeHypr::empty()));
        restored.mount_lazy().unwrap();
        assert!(restored.wait_for_listings(Duration::from_secs(2)));
        assert_eq!(restored.registry.windows().len(), 2);
        let first_key = restored.registry.windows()[0].key.clone();
        restored.window_event(&first_key, &WindowEvent::Close(tinshell_app::WindowId(0)));
        let after_close = restored.state.session();
        assert_eq!(after_close.windows.len(), 1);
        assert_ne!(after_close.windows[0].key, first_key);
        let _ = id1;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn restore_prunes_missing_paths_and_drops_dangling_active() {
        let dir = scratch("restore-missing");
        let present = dir.join("present");
        std::fs::create_dir_all(&present).unwrap();
        let missing = dir.join("missing");
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let missing_record = record_for(
            "files-1",
            "files-1",
            &missing,
            WindowGeometry::new(0.0, 0.0, 620.0, 390.0),
        );
        let present_record = record_for(
            "files-2",
            "files-2",
            &present,
            WindowGeometry::new(20.0, 30.0, 620.0, 390.0),
        );
        assert!(
            app.state
                .set_windows(&[missing_record, present_record.clone()], Some("files-1"))
        );
        app.set_hyprland(Box::new(FakeHypr::empty()));
        assert!(app.restore_wanted());
        app.mount_lazy().unwrap();
        assert_eq!(app.registry.windows().len(), 1);
        assert_eq!(app.registry.windows()[0].key, "files-2");
        assert_eq!(app.registry.windows()[0].path, present.to_string_lossy());
        let pruned = app.state.session();
        assert_eq!(pruned.windows, vec![present_record]);
        assert_eq!(pruned.active, None);
        assert_eq!(
            FilesState::for_paths(&app.env.paths)
                .session()
                .windows
                .len(),
            1
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn restore_clamps_absent_monitor_and_workspace_to_primary_and_current() {
        use tinshell_app::session::{PlacementContext, PlacementOutput, PlacementWorkspace};

        let dir = scratch("restore-clamp");
        let present = dir.join("present");
        std::fs::create_dir_all(&present).unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let saved_geometry = WindowGeometry {
            x: 3000.0,
            y: 100.0,
            w: 1000.0,
            h: 700.0,
            workspace_id: Some(9.0),
            workspace_name: Some("nine".into()),
            output_name: Some("HDMI-A-9".into()),
            output_description: Some("LG monitor".into()),
        };
        let payload = FilesWindowPayload {
            path: present.to_string_lossy().into_owned(),
            width: 1200.0,
            height: 900.0,
            ..Default::default()
        };
        let record =
            WindowRecord::new("files-1", "files-1", saved_geometry).with_state(payload.to_value());
        assert!(app.state.set_windows(&[record], None));
        let hypr = FakeHypr::empty();
        let handle = hypr.clone();
        app.set_hyprland(Box::new(hypr));
        app.session.set_context(PlacementContext {
            outputs: vec![PlacementOutput {
                name: Some("eDP-1".into()),
                description: Some("BOE panel".into()),
                x: 0.0,
                y: 0.0,
                w: 1400.0,
                h: 900.0,
                primary: true,
            }],
            workspaces: vec![
                PlacementWorkspace {
                    id: 1.0,
                    name: Some("one".into()),
                },
                PlacementWorkspace {
                    id: 2.0,
                    name: Some("two".into()),
                },
            ],
            current_workspace: Some(2.0),
        });
        app.mount_lazy().unwrap();
        let geometry = app.session.geometry("files-1").unwrap().clone();
        assert_eq!(geometry.x, 400.0);
        assert_eq!(geometry.y, 100.0);
        assert_eq!((geometry.w, geometry.h), (1000.0, 700.0));
        assert_eq!(geometry.workspace_id, Some(2.0));
        assert_eq!(geometry.workspace_name.as_deref(), Some("two"));
        assert_eq!(geometry.output_name.as_deref(), Some("eDP-1"));
        assert_eq!(geometry.output_description.as_deref(), Some("BOE panel"));
        let window = app.registry.windows().first().unwrap();
        assert_eq!((window.width, window.height), (1000.0, 700.0));
        let rules = handle.eval_codes();
        assert_eq!(rules.len(), 1);
        assert!(rules[0].contains("class = \"^io\\\\.Astal\\\\.files"));
        assert!(rules[0].contains("title = \"^files-1$\""));
        assert!(
            rules[0]
                .contains("workspace = \"2 silent\", move = { 400, 100 }, size = { 1000, 700 }")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn sole_tiled_window_squares_corners_and_updates_with_client_changes() {
        use tinshell_app::session::{HyprClient, HyprWorkspace};

        let dir = scratch("square-corners");
        let work = dir.join("work");
        add_files(&work, 1);
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let key = app.registry.get(id).unwrap().key.clone();
        let title = app.registry.get(id).unwrap().title.clone();
        let class = app.env.identity.app_id(WindowAppId::Files);
        let own = HyprClient {
            address: "0x1".into(),
            class,
            title,
            at: vec![0.0, 0.0],
            size: vec![620.0, 390.0],
            workspace: Some(HyprWorkspace {
                id: Some(1.0),
                name: Some("1".into()),
            }),
            floating: false,
        };
        let hypr = FakeHypr::new(vec![own.clone()]);
        let handle = hypr.clone();
        app.set_hyprland(Box::new(hypr));
        let before = app.render_fingerprint();
        app.tick(250);
        assert!(app.session.is_sole_tiled(&key));
        assert_ne!(app.render_fingerprint(), before);
        let square = WindowApplication::render_window(&mut app, &key, 620, 390, 1.0).unwrap();
        let corner_alpha = |surface: &ImageSurface| {
            let mut alpha = 0;
            let _ = surface.with_data(|data| alpha = data[3]);
            alpha
        };
        assert!(corner_alpha(&square) >= 100);

        let mut peer = own.clone();
        peer.address = "0x2".into();
        peer.class = "other.app".into();
        peer.title = "peer".into();
        handle.inner.lock().unwrap().clients = Ok(vec![own, peer]);
        let before = app.render_fingerprint();
        let deadline = app.session.poll_deadline().unwrap();
        app.tick(deadline);
        assert!(!app.session.is_sole_tiled(&key));
        assert_ne!(app.render_fingerprint(), before);
        let rounded = WindowApplication::render_window(&mut app, &key, 620, 390, 1.0).unwrap();
        assert!(corner_alpha(&rounded) < corner_alpha(&square));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn launcher_new_on_demand_mount_skips_saved_windows_and_places_fresh_window_on_active_workspace()
     {
        use tinshell_app::session::{HyprClient, HyprWorkspace};

        let dir = scratch("launcher-open");
        let saved_dir = dir.join("saved");
        let work = dir.join("work");
        std::fs::create_dir_all(&saved_dir).unwrap();
        add_files(&work, 1);
        let saved_geometry = WindowGeometry {
            x: 100.0,
            y: 100.0,
            w: 620.0,
            h: 390.0,
            workspace_id: Some(2.0),
            workspace_name: Some("2".into()),
            output_name: None,
            output_description: None,
        };
        let mut seeded = FilesApp::mount(env_for(&dir), &[]).unwrap();
        assert!(seeded.state.set_windows(
            &[record_for("files-1", "files-1", &saved_dir, saved_geometry)],
            Some("files-1")
        ));

        let mut launcher = FilesApp::mount(env_for(&dir), &[]).unwrap();
        assert!(launcher.registry.windows().is_empty());
        let app_id = launcher.env.identity.app_id(WindowAppId::Files);
        let hypr = FakeHypr::with_active_workspace(
            vec![HyprClient {
                address: "0x2".into(),
                class: app_id,
                title: "files-2".into(),
                at: vec![50.0, 50.0],
                size: vec![620.0, 390.0],
                workspace: Some(HyprWorkspace {
                    id: Some(2.0),
                    name: Some("2".into()),
                }),
                floating: true,
            }],
            Some(4.0),
        );
        let handle = hypr.clone();
        launcher.set_hyprland(Box::new(hypr));
        launcher.new_window(Some(&work.to_string_lossy()));
        assert_eq!(launcher.registry.windows().len(), 1);
        assert_eq!(launcher.registry.windows()[0].key, "files-2");
        assert_eq!(launcher.registry.windows()[0].path, work.to_string_lossy());
        launcher.tick(250);
        assert!(handle.dispatches().iter().any(|statement| {
            statement
                == "hl.dsp.window.move({ workspace = 4, follow = false, window = 'address:0x2' })"
        }));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn window_keys_and_titles_stay_unique_and_stable() {
        use tinshell_window::WindowKind;

        let dir = scratch("unique-titles");
        let work = dir.join("work");
        add_files(&work, 1);
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        app.set_hyprland(Box::new(FakeHypr::empty()));
        app.create_window(&work.to_string_lossy());
        app.create_window(&work.to_string_lossy());
        app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let bindings = app.window_bindings();
        let mut keys: Vec<String> = bindings.iter().map(|binding| binding.key.clone()).collect();
        keys.sort();
        assert_eq!(keys, vec!["files-1", "files-2", "files-3"]);
        let mut titles = Vec::new();
        for binding in &bindings {
            match &binding.spec.kind {
                WindowKind::Xdg { title, .. } => titles.push(title.clone()),
                other => panic!("expected xdg, got {other:?}"),
            }
        }
        titles.sort();
        assert_eq!(titles, vec!["files-1", "files-2", "files-3"]);
        let _ = std::fs::remove_dir_all(dir);

        let dir = scratch("unique-restored-titles");
        let present = dir.join("present");
        std::fs::create_dir_all(&present).unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let first = record_for(
            "files-1",
            "files",
            &present,
            WindowGeometry::new(0.0, 0.0, 620.0, 390.0),
        );
        let second = record_for(
            "files-2",
            "files",
            &present,
            WindowGeometry::new(40.0, 0.0, 620.0, 390.0),
        );
        assert!(app.state.set_windows(&[first, second], None));
        app.set_hyprland(Box::new(FakeHypr::empty()));
        app.mount_lazy().unwrap();
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let restored = app.window_bindings();
        let mut restored_keys: Vec<String> =
            restored.iter().map(|binding| binding.key.clone()).collect();
        restored_keys.sort();
        assert_eq!(restored_keys, vec!["files-1", "files-2"]);
        let mut restored_titles = Vec::new();
        for binding in &restored {
            match &binding.spec.kind {
                WindowKind::Xdg { title, .. } => restored_titles.push(title.clone()),
                other => panic!("expected xdg, got {other:?}"),
            }
        }
        assert_eq!(restored_titles.len(), 2);
        let unique: BTreeSet<&String> = restored_titles.iter().collect();
        assert_eq!(unique.len(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn column_separators_drag_from_mid_list_and_near_bottom_without_row_activation() {
        let dir = scratch("column-full-height");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        for index in 0..20 {
            std::fs::write(work.join(format!("file-{index:02}.txt")), b"content").unwrap();
        }
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let key = format!("files-{id}");
        app.registry.get_mut(id).unwrap().select(Some(0));
        let (sep_x, mid_y, bottom_y) = {
            let window = app.registry.get(id).unwrap();
            let layout = crate::render::compute_layout(window);
            let list = layout.list.unwrap();
            let columns = layout.columns.unwrap();
            (
                columns.size_column.unwrap().x,
                list.y
                    + crate::browser::COLUMN_HEADER_HEIGHT
                    + crate::browser::ROW_HEIGHT * 2.0
                    + 20.0,
                list.bottom() - 6.0,
            )
        };
        for y in [mid_y, bottom_y] {
            let x = crate::render::compute_layout(app.registry.get(id).unwrap())
                .columns
                .unwrap()
                .size_column
                .unwrap()
                .x;
            assert_eq!(app.pointer_hit(id, x, y), Some(WidgetId(500)));
            assert_eq!(app.pointer_cursor(&key, x, y), CursorRole::EwResize);
            let width_before = app
                .registry
                .get(id)
                .and_then(|window| crate::render::compute_layout(window).columns)
                .unwrap()
                .size_column
                .unwrap()
                .width;
            assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), x, y));
            assert!(app.column_drag.is_some());
            assert!(app.handle_pointer(id, PointerKind::Motion, x - 10.0, y));
            assert!(app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), x - 10.0, y));
            assert!(app.column_drag.is_none());
            let width_after = app
                .registry
                .get(id)
                .and_then(|window| crate::render::compute_layout(window).columns)
                .unwrap()
                .size_column
                .unwrap()
                .width;
            assert!((width_after - width_before).abs() > 1.0);
            assert_eq!(app.registry.get(id).unwrap().selection, Some(0));
            assert_eq!(app.registry.get(id).unwrap().hover_row, None);
        }
        let row = crate::render::compute_layout(app.registry.get(id).unwrap())
            .list
            .map(|list| {
                crate::render::row_rect(list, 1, app.registry.get(id).unwrap().scroll.offset)
            })
            .unwrap();
        let (x, y) = center(row);
        let click_x = x.min(200.0);
        assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), click_x, y));
        assert!(app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), click_x, y));
        assert_eq!(app.registry.get(id).unwrap().selection, Some(1));
        let _ = sep_x;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn breadcrumb_popup_idle_keeps_render_fingerprint_stable() {
        let dir = scratch("popup-idle");
        let root = dir.join("root");
        let work = root.join("beta");
        std::fs::create_dir_all(&work).unwrap();
        for name in ["alpha", "gamma", "delta"] {
            std::fs::create_dir_all(root.join(name)).unwrap();
        }
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        app.registry.get_mut(id).unwrap().width = 1000.0;
        let arrow_index = {
            let layout = crate::render::compute_layout(app.registry.get(id).unwrap());
            layout
                .segments
                .iter()
                .position(|segment| {
                    segment.target.is_empty() && segment.rect.x >= layout.path_area.x
                })
                .unwrap()
        };
        app.open_breadcrumb_menu(id, arrow_index);
        assert!(app.registry.get(id).unwrap().breadcrumb_menu.is_some());
        app.tick(1_000);
        let stable = app.render_fingerprint();
        app.poll_listings();
        app.poll_previews();
        app.tick(1000);
        assert_eq!(app.render_fingerprint(), stable);
        let _ = crate::render::render_browser_png(app.registry.get(id).unwrap(), 1.0);
        assert_eq!(app.render_fingerprint(), stable);
        let row_rect = crate::render::compute_layout(app.registry.get(id).unwrap())
            .breadcrumb_menu
            .unwrap()
            .rows
            .first()
            .unwrap()
            .rect;
        let (row_x, row_y) = center(row_rect);
        assert!(app.handle_pointer(id, PointerKind::Motion, row_x, row_y));
        let hovered = app.render_fingerprint();
        assert_ne!(hovered, stable);
        assert!(app.handle_pointer(id, PointerKind::Motion, row_x + 2.0, row_y));
        assert_eq!(app.render_fingerprint(), hovered);
        let next_row = crate::render::compute_layout(app.registry.get(id).unwrap())
            .breadcrumb_menu
            .unwrap()
            .rows
            .get(1)
            .unwrap()
            .rect;
        let (next_x, next_y) = center(next_row);
        assert!(app.handle_pointer(id, PointerKind::Motion, next_x, next_y));
        assert_ne!(app.render_fingerprint(), hovered);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn render_fingerprint_and_binding_revision_stay_cheap_for_large_listing() {
        use crate::fs::{DirEntry, EntryKind};
        let dir = scratch("large-fingerprint");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let rows: Vec<DirEntry> = (0..3000usize)
            .map(|index| {
                let is_dir = index % 17 == 0;
                let name = format!("file_{index:05}_{}.txt", index % 7);
                DirEntry {
                    display_name: name.clone(),
                    hidden: index % 31 == 0,
                    path: format!("{}/{name}", work.to_string_lossy()),
                    name,
                    kind: if is_dir {
                        EntryKind::Directory
                    } else {
                        EntryKind::File
                    },
                    is_dir,
                    is_symlink: false,
                    is_executable: index % 13 == 0,
                    size: if is_dir { 0 } else { index as u64 * 7919 },
                    modified_ms: 1_700_000_000_000 + index as u64 * 37_000,
                }
            })
            .collect();
        {
            let window = app.registry.get_mut(id).unwrap();
            window.items = rows;
            window.loading = false;
            window.rerender();
            let layout = crate::render::compute_layout(window);
            assert!(layout.visible_row_range(window).count() < 40);
            assert_eq!(window.render_cache.borrow().meta_builds, 1);
        }
        {
            let window = app.registry.get_mut(id).unwrap();
            assert!(window.select_all());
            assert!(window.rows.len() > 2500);
            assert_eq!(window.selected_count(), window.rows.len());
        }
        crate::render::reset_text_layout_cache_stats();
        let stable = app.render_fingerprint();
        for _ in 0..100 {
            assert_eq!(app.render_fingerprint(), stable);
        }
        {
            let cache = app.registry.get(id).unwrap().render_cache.borrow();
            assert_eq!(cache.meta_builds, 1);
            assert_eq!(cache.row_text_builds, 0);
        }
        let (_, misses) = crate::render::text_layout_cache_stats();
        assert_eq!(
            misses, 0,
            "fingerprint does no row layout or formatting work"
        );
        let toggled = {
            let window = app.registry.get_mut(id).unwrap();
            assert!(window.toggle_row(1));
            app.render_fingerprint()
        };
        assert_ne!(
            toggled, stable,
            "toggling one picked row invalidates the fingerprint"
        );
        let revision = app.window_bindings_revision().unwrap();
        let window = app.registry.get_mut(id).unwrap();
        window.scroll.offset = 120.0;
        assert_eq!(app.window_bindings_revision(), Some(revision));
        assert_ne!(app.render_fingerprint(), stable);
        let second = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert_ne!(app.window_bindings_revision(), Some(revision));
        app.close_window(second);
        assert_eq!(app.window_bindings_revision(), Some(revision));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn header_sort_clicks_keep_caret_slots_and_titles_centered() {
        let dir = scratch("sort-carets");
        let work = dir.join("work");
        std::fs::create_dir_all(work.join("folder")).unwrap();
        for (index, name) in ["alpha.txt", "beta-long-name.txt", "gamma.rs", "tiny"]
            .into_iter()
            .enumerate()
        {
            std::fs::write(work.join(name), vec![b'x'; index * 257 + 1]).unwrap();
        }
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let work_text = work.to_string_lossy().into_owned();
        let id = app.create_window(&work_text);
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let base = {
            let window = app.registry.get(id).unwrap();
            crate::render::compute_layout(window).columns.unwrap()
        };
        let slots = [
            base.name_indicator,
            base.size_indicator.unwrap(),
            base.modified_indicator.unwrap(),
        ];
        let assert_layout = |window: &BrowserWindow| {
            let columns = crate::render::compute_layout(window).columns.unwrap();
            assert_eq!(columns.name_indicator, slots[0], "Name caret slot moved");
            assert_eq!(
                columns.size_indicator.unwrap(),
                slots[1],
                "Size caret slot moved"
            );
            assert_eq!(
                columns.modified_indicator.unwrap(),
                slots[2],
                "Modified caret slot moved"
            );
            let cases = [
                (columns.name_header, columns.name_indicator, "name", true),
                (
                    columns.size_header.unwrap(),
                    columns.size_indicator.unwrap(),
                    "size",
                    false,
                ),
                (
                    columns.modified_header.unwrap(),
                    columns.modified_indicator.unwrap(),
                    "modified",
                    false,
                ),
            ];
            for (cell, indicator, title, first) in cases {
                let title_width = tinshell_ui::file_browser::column_header_title_width(title);
                let title_x = tinshell_ui::file_browser::column_title_x(cell, first, title_width);
                assert!(
                    (title_x + title_width / 2.0 - (cell.x + cell.width / 2.0)).abs() <= 1.0,
                    "{title} title stays centered after sort click"
                );
                assert!(
                    indicator.x >= title_x + title_width && indicator.right() <= cell.right(),
                    "{title} caret slot stays beside its centered title"
                );
            }
        };
        assert_layout(app.registry.get(id).unwrap());

        let clicks = [
            (SortKey::Size, true),
            (SortKey::Size, false),
            (SortKey::Modified, true),
            (SortKey::Modified, false),
            (SortKey::Name, true),
            (SortKey::Name, false),
        ];
        for (key, expected_ascending) in clicks {
            let (x, y) = {
                let window = app.registry.get(id).unwrap();
                let columns = crate::render::compute_layout(window).columns.unwrap();
                let cell = match key {
                    SortKey::Name => columns.name_header,
                    SortKey::Size => columns.size_header.unwrap(),
                    SortKey::Modified => columns.modified_header.unwrap(),
                };
                center(cell)
            };
            assert!(app.handle_pointer(id, PointerKind::Motion, x, y));
            assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), x, y));
            assert!(app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), x, y));
            let window = app.registry.get(id).unwrap();
            assert_eq!(window.order.key, key);
            assert_eq!(window.order.ascending, expected_ascending);
            assert_layout(window);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn listing_scrollbar_preserves_row_wheel_and_divider_input() {
        let dir = scratch("listing-scrollbar-input");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        for index in 0..40 {
            std::fs::write(work.join(format!("entry-{index:02}.txt")), b"x").unwrap();
        }
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        app.tick(100);
        {
            let window = app.registry.get_mut(id).unwrap();
            window.width = 620.0;
            window.height = 390.0;
        }
        let (list, zone_x) = {
            let window = app.registry.get(id).unwrap();
            let layout = crate::render::compute_layout(window);
            let list = layout.list.unwrap();
            assert!(window.scroll.max_offset() > 0.0);
            assert_eq!(layout.listing_scrollbar, None);
            (list, list.right() + 4.0)
        };
        let zone_y = list.y
            + crate::browser::COLUMN_HEADER_HEIGHT
            + 2.0 * crate::browser::ROW_HEIGHT
            + crate::browser::ROW_HEIGHT / 2.0;
        assert!(app.handle_pointer(id, PointerKind::Motion, zone_x, zone_y));
        {
            let window = app.registry.get(id).unwrap();
            assert!(window.listing_scrollbar_hovered());
            assert!(window.listing_scrollbar.opacity() > 0.99);
            let layout = crate::render::compute_layout(window);
            let thumb = layout
                .listing_scrollbar
                .expect("proximity shows listing strip");
            assert_eq!(thumb.width, tinshell_ui::scroll::SCROLLBAR_THIN_WIDTH);
            assert!(thumb.x >= list.right());
            assert_eq!(thumb.right(), list.right() + 8.0);
            let hit = layout.hit_map(window).hit(Point::new(zone_x, zone_y));
            assert_eq!(
                hit,
                Some(WidgetId(650)),
                "listing scrollbar owns its gutter hit region"
            );
        }

        let notch = tinshell_ui::scroll::WHEEL_NOTCH_PX;
        let row_point = center(crate::render::row_rect(list, 5, 0.0));
        assert!(app.handle_pointer(
            id,
            PointerKind::Axis { dx: 0.0, dy: notch },
            row_point.0,
            row_point.1
        ));
        {
            let window = app.registry.get(id).unwrap();
            assert_eq!(window.scroll.offset, notch);
            assert_eq!(window.hover_row, None);
            assert!(window.listing_scrollbar.opacity() > 0.99);
            assert!(
                crate::render::compute_layout(window)
                    .listing_scrollbar
                    .is_some()
            );
        }

        let click_x = list.right() - 3.0;
        let click_y = crate::render::row_rect(list, 2, notch).y + crate::browser::ROW_HEIGHT / 2.0;
        assert!(app.handle_pointer(id, PointerKind::Motion, click_x, click_y));
        assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), click_x, click_y));
        assert!(app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), click_x, click_y));
        {
            let window = app.registry.get(id).unwrap();
            assert_eq!(window.selection, Some(2));
            assert!(window.status_rename.is_none());
            assert!(window.listing_scrollbar.opacity() > 0.99);
        }

        assert_eq!(
            app.handle_control(id, BrowserControl::Preview),
            ControlOutcome::Handled
        );
        let before = {
            let window = app.registry.get(id).unwrap();
            let layout = crate::render::compute_layout(window);
            (
                layout.divider_x.expect("divider visible"),
                window.preview.width,
                layout.listing_scrollbar,
            )
        };
        assert!(
            before.2.is_some(),
            "listing strip remains on overflow with preview"
        );
        assert_eq!(
            before.2.unwrap().right(),
            before.0,
            "listing strip sits directly left of the preview divider"
        );
        let divider = before.0;
        assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), divider, 150.0));
        assert!(app.handle_pointer(id, PointerKind::Motion, divider - 40.0, 150.0));
        assert!(app.handle_pointer(
            id,
            PointerKind::Release(POINTER_PRIMARY),
            divider - 40.0,
            150.0
        ));
        {
            let window = app.registry.get(id).unwrap();
            let layout = crate::render::compute_layout(window);
            assert_ne!(layout.divider_x.unwrap(), divider);
            assert_ne!(window.preview.width, before.1);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pointer_cursor_marks_path_edit_and_inline_rename_as_text() {
        let dir = scratch("text-cursor");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("alpha.txt"), b"a").unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let key = format!("files-{id}");
        {
            let window = app.registry.get_mut(id).unwrap();
            window.path_bar.begin_edit();
        }
        let layout = crate::render::compute_layout(app.registry.get(id).unwrap());
        let input = crate::render::path_edit_text_rect(&layout);
        assert_eq!(
            app.pointer_cursor(
                &key,
                input.x + input.width / 2.0,
                input.y + input.height / 2.0
            ),
            CursorRole::Text
        );
        let reload = layout.control_rect(BrowserControl::Reload).unwrap();
        assert_eq!(
            app.pointer_cursor(&key, center(reload).0, center(reload).1),
            CursorRole::Default
        );
        app.registry.get_mut(id).unwrap().path_bar.end_edit();
        assert_eq!(
            app.pointer_cursor(
                &key,
                input.x + input.width / 2.0,
                input.y + input.height / 2.0
            ),
            CursorRole::Default
        );
        {
            let window = app.registry.get_mut(id).unwrap();
            assert!(window.begin_status_rename());
        }
        let layout = crate::render::compute_layout(app.registry.get(id).unwrap());
        let rename = crate::render::status_rename_area(&layout);
        assert_eq!(
            app.pointer_cursor(
                &key,
                rename.x + rename.width / 2.0,
                rename.y + rename.height / 2.0
            ),
            CursorRole::Text
        );
        let reload = layout.control_rect(BrowserControl::Reload).unwrap();
        assert_eq!(
            app.pointer_cursor(&key, center(reload).0, center(reload).1),
            CursorRole::Default
        );
        app.registry.get_mut(id).unwrap().cancel_status_rename();
        assert_eq!(
            app.pointer_cursor(
                &key,
                rename.x + rename.width / 2.0,
                rename.y + rename.height / 2.0
            ),
            CursorRole::Default
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn header_sort_cross_transitions_toggle_and_ignore_hover_sweep() {
        use crate::fs::{DirEntry, EntryKind};
        let dir = scratch("sort-cross-transitions");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("placeholder.txt"), b"x").unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let items = [
            ("alpha.txt", 300u64, 3_000u64),
            ("beta.txt", 100, 1_000),
            ("gamma.txt", 200, 2_000),
            ("delta.txt", 400, 1_500),
        ];
        {
            let window = app.registry.get_mut(id).unwrap();
            window.items = items
                .iter()
                .map(|(name, size, modified_ms)| DirEntry {
                    display_name: (*name).into(),
                    name: (*name).into(),
                    path: format!("{}/{name}", work.to_string_lossy()),
                    kind: EntryKind::File,
                    is_dir: false,
                    is_symlink: false,
                    is_executable: false,
                    hidden: false,
                    size: *size,
                    modified_ms: 1_700_000_000_000 + modified_ms,
                })
                .collect();
            window.rerender();
        }
        let base_columns = {
            let window = app.registry.get(id).unwrap();
            crate::render::compute_layout(window).columns.unwrap()
        };
        let slots = [
            base_columns.name_indicator,
            base_columns.size_indicator.unwrap(),
            base_columns.modified_indicator.unwrap(),
        ];
        let point_for = |window: &BrowserWindow, key: SortKey| {
            let columns = crate::render::compute_layout(window).columns.unwrap();
            let cell = match key {
                SortKey::Name => columns.name_header,
                SortKey::Size => columns.size_header.unwrap(),
                SortKey::Modified => columns.modified_header.unwrap(),
            };
            center(cell)
        };
        let assert_state = |window: &BrowserWindow, key: SortKey, ascending: bool| {
            assert_eq!(window.order.key, key);
            assert_eq!(window.order.ascending, ascending);
            let mut expected = window.rows.clone();
            expected.sort_by(|left, right| window.policy.compare(left, right, window.order));
            let expected: Vec<&str> = expected.iter().map(|row| row.name.as_str()).collect();
            let actual: Vec<&str> = window.rows.iter().map(|row| row.name.as_str()).collect();
            assert_eq!(actual, expected);
            let columns = crate::render::compute_layout(window).columns.unwrap();
            assert_eq!(columns.name_indicator, slots[0]);
            assert_eq!(columns.size_indicator.unwrap(), slots[1]);
            assert_eq!(columns.modified_indicator.unwrap(), slots[2]);
        };
        let click = |app: &mut FilesApp, key: SortKey, sweep: bool| {
            let mut points = vec![point_for(app.registry.get(id).unwrap(), key)];
            if sweep {
                for other in [SortKey::Name, SortKey::Size, SortKey::Modified] {
                    if other != key {
                        points.push(point_for(app.registry.get(id).unwrap(), other));
                    }
                }
                points.push(point_for(app.registry.get(id).unwrap(), key));
            }
            for (x, y) in &points {
                assert!(app.handle_pointer(id, PointerKind::Motion, *x, *y));
            }
            let (x, y) = points.last().copied().unwrap();
            assert_eq!(
                app.registry.get(id).unwrap().hover_column,
                Some(key),
                "hover follows final header before click"
            );
            let hit = {
                let window = app.registry.get(id).unwrap();
                let layout = crate::render::compute_layout(window);
                layout.hit_map(window).hit(Point::new(x, y))
            };
            assert_eq!(hit, Some(WidgetId(HIT_COLUMN_HEADER)));
            assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), x, y));
            assert!(app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), x, y));
            assert!(app.column_drag.is_none());
            assert!(!app.divider_dragging);
            assert_eq!(app.registry.get(id).unwrap().hover_column, Some(key));
        };
        let cursor_point = |window: &BrowserWindow, key: SortKey| {
            let columns = crate::render::compute_layout(window).columns.unwrap();
            let indicator = match key {
                SortKey::Name => columns.name_indicator,
                SortKey::Size => columns.size_indicator.unwrap(),
                SortKey::Modified => columns.modified_indicator.unwrap(),
            };
            center(indicator)
        };
        let transitions = [
            SortKey::Size,
            SortKey::Name,
            SortKey::Modified,
            SortKey::Size,
            SortKey::Modified,
            SortKey::Name,
        ];
        for (index, key) in transitions.into_iter().enumerate() {
            click(&mut app, key, index % 2 == 1);
            assert_state(app.registry.get(id).unwrap(), key, true);
            click(&mut app, key, false);
            assert_state(app.registry.get(id).unwrap(), key, false);
        }
        for key in [SortKey::Name, SortKey::Size, SortKey::Modified] {
            let (x, y) = cursor_point(app.registry.get(id).unwrap(), key);
            let hit = {
                let window = app.registry.get(id).unwrap();
                let layout = crate::render::compute_layout(window);
                layout.hit_map(window).hit(Point::new(x, y))
            };
            assert_eq!(
                hit,
                Some(WidgetId(HIT_COLUMN_HEADER)),
                "sort caret click at {key:?} remains a header target"
            );
            let _ = (x, y);
        }

        // Pressing another header without a preceding Motion still sorts by it
        // and moves hover/caret/title state off the previously hovered column.
        let (name_x, name_y) = point_for(app.registry.get(id).unwrap(), SortKey::Name);
        assert!(app.handle_pointer(id, PointerKind::Motion, name_x, name_y));
        assert_eq!(
            app.registry.get(id).unwrap().hover_column,
            Some(SortKey::Name)
        );
        let (size_x, size_y) = point_for(app.registry.get(id).unwrap(), SortKey::Size);
        assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), size_x, size_y));
        assert!(app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), size_x, size_y));
        {
            let window = app.registry.get(id).unwrap();
            assert_state(window, SortKey::Size, true);
            assert_eq!(
                window.hover_column,
                Some(SortKey::Size),
                "header press updates hover/title to the clicked column"
            );
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn header_sort_clicks_reorder_rendered_rows_at_all_scales_and_points() {
        use crate::fs::{DirEntry, EntryKind, SortOrder};
        let dir = scratch("sort-real-rows");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("placeholder.txt"), b"x").unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let specs = [
            ("alpha_dir", true, 300u64, 3_000u64),
            ("beta_dir", true, 200, 1_000),
            ("zeta_dir", true, 100, 2_000),
            ("delta.txt", false, 500, 4_000),
            ("epsilon.txt", false, 50, 500),
            ("gamma.txt", false, 300, 2_500),
            ("beta.txt", false, 150, 1_500),
        ];
        {
            let window = app.registry.get_mut(id).unwrap();
            window.width = 620.0;
            window.height = 390.0;
            window.items = specs
                .iter()
                .map(|(name, is_dir, size, modified_ms)| DirEntry {
                    display_name: (*name).into(),
                    name: (*name).into(),
                    path: format!("{}/{name}", work.to_string_lossy()),
                    kind: if *is_dir {
                        EntryKind::Directory
                    } else {
                        EntryKind::File
                    },
                    is_dir: *is_dir,
                    is_symlink: false,
                    is_executable: false,
                    hidden: false,
                    size: *size,
                    modified_ms: 1_700_000_000_000 + *modified_ms,
                })
                .collect();
            window.order = SortOrder {
                key: SortKey::Name,
                ascending: true,
            };
            window.rerender();
        }
        let click_transitions = [
            (SortKey::Size, true),
            (SortKey::Size, false),
            (SortKey::Modified, true),
            (SortKey::Modified, false),
            (SortKey::Name, true),
            (SortKey::Name, false),
            (SortKey::Modified, true),
            (SortKey::Modified, false),
            (SortKey::Size, true),
            (SortKey::Size, false),
            (SortKey::Name, true),
            (SortKey::Name, false),
        ];
        for (width, height, scale) in [
            (620.0, 390.0, 1.0),
            (520.0, 360.0, 2.0),
            (900.0, 720.0, 1.0),
        ] {
            {
                let window = app.registry.get_mut(id).unwrap();
                window.width = width;
                window.height = height;
                window.order = SortOrder {
                    key: SortKey::Name,
                    ascending: true,
                };
                window.rerender();
            }
            let mut previous_png =
                crate::render::render_browser_png(app.registry.get(id).unwrap(), scale).unwrap();
            let mut previous_rows: Vec<String> = app
                .registry
                .get(id)
                .unwrap()
                .rows
                .iter()
                .map(|row| row.name.clone())
                .collect();
            for (click_index, (key, expected_ascending)) in
                click_transitions.iter().copied().enumerate()
            {
                let (x, y) = {
                    let window = app.registry.get(id).unwrap();
                    let columns = crate::render::compute_layout(window).columns.unwrap();
                    let (cell, indicator, title, first) = match key {
                        SortKey::Name => {
                            (columns.name_header, columns.name_indicator, "name", true)
                        }
                        SortKey::Size => (
                            columns.size_header.unwrap(),
                            columns.size_indicator.unwrap(),
                            "size",
                            false,
                        ),
                        SortKey::Modified => (
                            columns.modified_header.unwrap(),
                            columns.modified_indicator.unwrap(),
                            "modified",
                            false,
                        ),
                    };
                    let title_width = tinshell_ui::file_browser::column_header_title_width(title);
                    let title_x =
                        tinshell_ui::file_browser::column_title_x(cell, first, title_width);
                    match click_index % 3 {
                        0 => (title_x + title_width / 2.0, cell.y + cell.height / 2.0),
                        1 => (
                            indicator.x + indicator.width / 2.0,
                            indicator.y + indicator.height / 2.0,
                        ),
                        _ => (
                            cell.x + if first { 12.0 } else { 15.0 },
                            cell.y + cell.height / 2.0,
                        ),
                    }
                };
                // Rapid cross-column clicks without intervening motion must
                // still sort by the pressed column and its first-click default.
                if click_index % 2 == 1 {
                    assert!(app.handle_pointer(id, PointerKind::Motion, x, y));
                }
                assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), x, y));
                assert!(app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), x, y));
                let window = app.registry.get(id).unwrap();
                assert_eq!(window.order.key, key);
                assert_eq!(window.order.ascending, expected_ascending);
                assert_eq!(window.hover_column, Some(key));
                assert!(app.column_drag.is_none());
                assert!(!app.divider_dragging);
                let mut expected = window.rows.clone();
                expected.sort_by(|left, right| window.policy.compare(left, right, window.order));
                let expected_names: Vec<&str> =
                    expected.iter().map(|row| row.name.as_str()).collect();
                let rendered_names: Vec<&str> =
                    window.rows.iter().map(|row| row.name.as_str()).collect();
                assert_eq!(
                    rendered_names, expected_names,
                    "rows drive the listing in sorted order at {width}x{height} scale {scale} click {click_index}"
                );
                let current_rows: Vec<String> =
                    window.rows.iter().map(|row| row.name.clone()).collect();
                assert_ne!(
                    current_rows, previous_rows,
                    "sort click {click_index} changes actual row order at {width}x{height} scale {scale}"
                );
                let png = crate::render::render_browser_png(window, scale).unwrap();
                assert_ne!(
                    png, previous_png,
                    "sort click {click_index} redraws a different listing frame at {width}x{height} scale {scale}"
                );
                previous_png = png;
                previous_rows = current_rows;
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn active_text_inputs_blur_before_other_files_interactions() {
        let dir = scratch("blur-inputs");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        for index in 0..40 {
            std::fs::write(work.join(format!("entry-{index:02}.txt")), b"x").unwrap();
        }
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        app.tick(100);
        {
            let window = app.registry.get_mut(id).unwrap();
            window.width = 620.0;
            window.height = 390.0;
            window.select(Some(0));
        }
        let activate = |app: &mut FilesApp, rename: bool| {
            let window = app.registry.get_mut(id).unwrap();
            window.blur_text_inputs();
            if rename {
                window.select(Some(0));
                assert!(window.begin_status_rename());
                window
                    .status_rename
                    .as_mut()
                    .unwrap()
                    .input
                    .set_text("stale rename");
            } else {
                window.path_bar.begin_edit();
                window.path_bar.input_mut().set_text("/tmp/stale-path");
            }
            assert!(window.path_bar.is_editing() || window.status_rename.is_some());
        };
        let assert_blurred = |app: &FilesApp, label: &str| {
            let window = app.registry.get(id).unwrap();
            assert!(
                !window.path_bar.is_editing(),
                "{label}: path edit left editing state"
            );
            assert!(
                window.path_bar.input().text().is_empty(),
                "{label}: path edit clears text/caret"
            );
            assert!(
                window.status_rename.is_none(),
                "{label}: status rename cancelled on blur"
            );
        };

        for rename in [false, true] {
            let label = if rename { "rename" } else { "path" };
            // Row click blurs the input and selects the row.
            activate(&mut app, rename);
            let row_point = {
                let window = app.registry.get(id).unwrap();
                let layout = crate::render::compute_layout(window);
                let list = layout.list.unwrap();
                center(crate::render::row_rect(list, 2, window.scroll.offset))
            };
            assert!(app.handle_pointer(
                id,
                PointerKind::Press(POINTER_PRIMARY),
                row_point.0,
                row_point.1
            ));
            assert!(app.handle_pointer(
                id,
                PointerKind::Release(POINTER_PRIMARY),
                row_point.0,
                row_point.1
            ));
            assert_blurred(&app, &format!("{label} row click"));
            assert_eq!(app.registry.get(id).unwrap().selection, Some(2));
            let _ = app.handle_key(id, Key::Down, Modifiers::default());
            assert_eq!(
                app.registry.get(id).unwrap().selection,
                Some(3),
                "{label}: keyboard focus returns to listing after row-click blur"
            );

            // Header click blurs first and sorts by the clicked column.
            {
                let window = app.registry.get_mut(id).unwrap();
                window.order = crate::fs::SortOrder {
                    key: SortKey::Name,
                    ascending: true,
                };
                window.rerender();
            }
            activate(&mut app, rename);
            let size_point = {
                let window = app.registry.get(id).unwrap();
                let columns = crate::render::compute_layout(window).columns.unwrap();
                center(columns.size_header.unwrap())
            };
            assert!(app.handle_pointer(
                id,
                PointerKind::Press(POINTER_PRIMARY),
                size_point.0,
                size_point.1
            ));
            assert!(app.handle_pointer(
                id,
                PointerKind::Release(POINTER_PRIMARY),
                size_point.0,
                size_point.1
            ));
            assert_blurred(&app, &format!("{label} header click"));
            assert_eq!(app.registry.get(id).unwrap().order.key, SortKey::Size);

            // Preview toggle control blurs first and toggles preview.
            if app.registry.get(id).unwrap().preview.enabled {
                assert_eq!(
                    app.handle_control(id, BrowserControl::Preview),
                    ControlOutcome::Handled
                );
            }
            activate(&mut app, rename);
            let preview_point = {
                let window = app.registry.get(id).unwrap();
                center(
                    crate::render::compute_layout(window)
                        .control_rect(BrowserControl::Preview)
                        .unwrap(),
                )
            };
            assert!(app.handle_pointer(
                id,
                PointerKind::Press(POINTER_PRIMARY),
                preview_point.0,
                preview_point.1
            ));
            assert!(app.handle_pointer(
                id,
                PointerKind::Release(POINTER_PRIMARY),
                preview_point.0,
                preview_point.1
            ));
            assert_blurred(&app, &format!("{label} preview toggle"));
            assert!(app.registry.get(id).unwrap().preview.enabled);

            // Preview divider drag blurs first and still resizes the preview.
            activate(&mut app, rename);
            let (divider, old_width) = {
                let window = app.registry.get(id).unwrap();
                let layout = crate::render::compute_layout(window);
                (layout.divider_x.unwrap(), window.preview.width)
            };
            assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), divider, 150.0));
            assert!(app.handle_pointer(id, PointerKind::Motion, divider - 40.0, 150.0));
            assert!(app.handle_pointer(
                id,
                PointerKind::Release(POINTER_PRIMARY),
                divider - 40.0,
                150.0
            ));
            assert_blurred(&app, &format!("{label} preview divider"));
            assert_ne!(app.registry.get(id).unwrap().preview.width, old_width);

            // Status bar press blurs first.
            let status_point = {
                let window = app.registry.get_mut(id).unwrap();
                window.blur_text_inputs();
                let layout = crate::render::compute_layout(window);
                (
                    layout.status.right() - 2.0,
                    layout.status.y + layout.status.height / 2.0,
                )
            };
            activate(&mut app, rename);
            assert!(app.handle_pointer(
                id,
                PointerKind::Press(POINTER_PRIMARY),
                status_point.0,
                status_point.1
            ));
            assert!(app.handle_pointer(
                id,
                PointerKind::Release(POINTER_PRIMARY),
                status_point.0,
                status_point.1
            ));
            assert_blurred(&app, &format!("{label} status bar"));
            let _ = app.handle_key(id, Key::Down, Modifiers::default());
            let after_down = app.registry.get(id).unwrap().selection.unwrap();
            let _ = app.handle_key(id, Key::Up, Modifiers::default());
            assert_eq!(
                app.registry.get(id).unwrap().selection.unwrap(),
                after_down - 1,
                "{label}: listing keeps keyboard navigation after status blur"
            );

            // Scrollbar gutter click and wheel both blur first.
            if app.registry.get(id).unwrap().preview.enabled {
                assert_eq!(
                    app.handle_control(id, BrowserControl::Preview),
                    ControlOutcome::Handled
                );
            }
            let (gutter_point, row_point) = {
                let window = app.registry.get(id).unwrap();
                let layout = crate::render::compute_layout(window);
                let list = layout.list.unwrap();
                let gutter = (
                    list.right() + 4.0,
                    list.y + crate::browser::COLUMN_HEADER_HEIGHT + 60.0,
                );
                let row = center(crate::render::row_rect(list, 0, window.scroll.offset));
                (gutter, row)
            };
            activate(&mut app, rename);
            assert!(app.handle_pointer(
                id,
                PointerKind::Press(POINTER_PRIMARY),
                gutter_point.0,
                gutter_point.1
            ));
            assert!(app.handle_pointer(
                id,
                PointerKind::Release(POINTER_PRIMARY),
                gutter_point.0,
                gutter_point.1
            ));
            assert_blurred(&app, &format!("{label} scrollbar gutter click"));
            let before_scroll = app.registry.get(id).unwrap().scroll.offset;
            activate(&mut app, rename);
            let notch = tinshell_ui::scroll::WHEEL_NOTCH_PX;
            assert!(app.handle_pointer(
                id,
                PointerKind::Axis { dx: 0.0, dy: notch },
                row_point.0,
                row_point.1
            ));
            assert_blurred(&app, &format!("{label} scrollbar wheel"));
            assert_ne!(
                app.registry.get(id).unwrap().scroll.offset,
                before_scroll,
                "{label}: wheel scrolls listing after blur"
            );
        }
        let key = format!("files-{id}");
        for rename in [false, true] {
            activate(&mut app, rename);
            app.window_event(
                &key,
                &WindowEvent::Focus {
                    window: WindowId(1),
                    focused: false,
                },
            );
            assert_blurred(
                &app,
                if rename {
                    "rename window focus loss"
                } else {
                    "path window focus loss"
                },
            );
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn path_and_rename_autofill_complete_accept_and_navigate() {
        let dir = scratch("files-autofill");
        let work = dir.join("work");
        std::fs::create_dir_all(work.join("alpha_dir")).unwrap();
        std::fs::create_dir_all(work.join("alpine_dir")).unwrap();
        std::fs::write(work.join("alpha.txt"), b"a").unwrap();
        std::fs::write(work.join("beta.txt"), b"b").unwrap();
        std::fs::write(work.join("alpine.txt"), b"c").unwrap();
        let work_text = work.to_string_lossy().into_owned();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work_text);
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        {
            let window = app.registry.get_mut(id).unwrap();
            window.click_path_tail();
            window
                .path_bar
                .input_mut()
                .set_text(format!("{}/al", work.display()));
            window.path_bar.input_mut().set_cursor(100);
        }
        let typed_len = format!("{}/al", work.display()).chars().count();
        let _ = app.handle_key(id, Key::Tab, Modifiers::default());
        {
            let window = app.registry.get(id).unwrap();
            let text = window.path_bar.input().text().to_string();
            assert!(text.ends_with("alpha_dir/"), "first path completion {text}");
            assert_eq!(
                window.path_bar.input().selection(),
                Some((typed_len, text.chars().count()))
            );
        }
        let _ = app.handle_key(id, Key::Tab, Modifiers::default());
        {
            let window = app.registry.get(id).unwrap();
            assert!(window.path_bar.input().text().ends_with("alpine_dir/"));
        }
        let _ = app.handle_key(
            id,
            Key::Tab,
            Modifiers {
                shift: true,
                ..Modifiers::default()
            },
        );
        {
            let window = app.registry.get(id).unwrap();
            assert!(window.path_bar.input().text().ends_with("alpha_dir/"));
        }
        let _ = app.handle_key(id, Key::Right, Modifiers::default());
        {
            let window = app.registry.get(id).unwrap();
            assert!(window.path_bar.is_editing());
            assert_eq!(window.path_bar.input().selection(), None);
            assert!(window.path_bar.input().text().ends_with("alpha_dir/"));
        }
        {
            let window = app.registry.get_mut(id).unwrap();
            window.path_bar.end_edit();
            window.path_autofill.reset();
            window.click_path_tail();
            window
                .path_bar
                .input_mut()
                .set_text(format!("{}/al", work.display()));
        }
        let _ = app.handle_key(id, Key::Tab, Modifiers::default());
        let _ = app.handle_key(id, Key::Enter, Modifiers::default());
        {
            let window = app.registry.get(id).unwrap();
            assert!(!window.path_bar.is_editing());
            assert_eq!(window.path, work.join("alpha_dir").to_string_lossy());
        }

        // Inline rename completes sibling basenames and resets on edits.
        {
            let window = app.registry.get_mut(id).unwrap();
            window.click_path_tail();
            window.path_bar.end_edit();
            window.set_path(&work_text, &app.hub);
        }
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        {
            let window = app.registry.get_mut(id).unwrap();
            let beta = window
                .rows
                .iter()
                .position(|row| row.name == "beta.txt")
                .unwrap();
            window.select(Some(beta));
            assert!(window.begin_status_rename());
            window.status_rename.as_mut().unwrap().input.set_text("al");
        }
        let _ = app.handle_key(id, Key::Tab, Modifiers::default());
        {
            let window = app.registry.get(id).unwrap();
            let rename = window.status_rename.as_ref().unwrap();
            assert_eq!(rename.input.text(), "alpha_dir");
            assert_eq!(rename.input.selection(), Some((2, 9)));
        }
        let _ = app.handle_key(id, Key::Tab, Modifiers::default());
        {
            let window = app.registry.get(id).unwrap();
            let rename = window.status_rename.as_ref().unwrap();
            assert_eq!(rename.input.text(), "alpine_dir");
            assert_eq!(rename.input.selection(), Some((2, 10)));
        }
        let _ = app.handle_key(id, Key::Right, Modifiers::default());
        {
            let window = app.registry.get(id).unwrap();
            let rename = window.status_rename.as_ref().unwrap();
            assert_eq!(rename.input.text(), "alpine_dir");
            assert_eq!(rename.input.selection(), None);
        }
        let _ = app.handle_key(id, Key::Escape, Modifiers::default());
        assert!(app.registry.get(id).unwrap().status_rename.is_none());

        // A real edit after Tab replaces the ghost and resets the cycle.
        {
            let window = app.registry.get_mut(id).unwrap();
            let beta = window
                .rows
                .iter()
                .position(|row| row.name == "beta.txt")
                .unwrap();
            window.select(Some(beta));
            assert!(window.begin_status_rename());
            window.status_rename.as_mut().unwrap().input.set_text("al");
        }
        let _ = app.handle_key(id, Key::Tab, Modifiers::default());
        let _ = app.handle_key(id, Key::Character('x'), Modifiers::default());
        {
            let window = app.registry.get(id).unwrap();
            let rename = window.status_rename.as_ref().unwrap();
            assert_eq!(rename.input.text(), "alx");
            assert_eq!(rename.input.selection(), None);
        }
        let _ = app.handle_key(id, Key::Right, Modifiers::default());
        {
            let window = app.registry.get(id).unwrap();
            assert_eq!(window.status_rename.as_ref().unwrap().input.text(), "alx");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn files_confirmation_popup_covers_trash_and_rename_overwrite() {
        use tinshell_ui::confirm_popup::ConfirmAction;
        let dir = scratch("confirm-popup");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("alpha.txt"), b"one").unwrap();
        std::fs::write(work.join("beta.txt"), b"two").unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        app.config
            .set_live("trash.confirm", serde_json::json!(true));
        app.config
            .set_live("trash.useTrash", serde_json::json!(false));
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let select = |app: &mut FilesApp, name: &str| {
            let window = app.registry.get_mut(id).unwrap();
            let index = window
                .rows
                .iter()
                .position(|row| row.name == name)
                .unwrap_or_else(|| {
                    panic!(
                        "missing {name} in {:?}",
                        window.rows.iter().map(|r| &r.name).collect::<Vec<_>>()
                    )
                });
            window.select(Some(index));
        };
        select(&mut app, "alpha.txt");
        app.trash_active().unwrap();
        let layout = {
            let window = app.registry.get(id).unwrap();
            assert!(window.pending_confirmation.is_some());
            crate::render::compute_layout(window).confirm_popup.unwrap()
        };
        assert!(layout.panel.width < 620.0);
        assert!(layout.panel.x > 0.0 && layout.panel.right() < 620.0);
        app.tick(1_000);
        let confirm = center(layout.confirm);
        let cancel = center(layout.cancel);
        let before = crate::render::render_browser_png(app.registry.get(id).unwrap(), 1.0).unwrap();
        assert!(app.handle_pointer(id, PointerKind::Motion, confirm.0, confirm.1));
        {
            let window = app.registry.get(id).unwrap();
            assert_eq!(
                window.pending_confirmation.as_ref().unwrap().popup.hovered,
                Some(ConfirmAction::Confirm)
            );
        }
        let hovered =
            crate::render::render_browser_png(app.registry.get(id).unwrap(), 1.0).unwrap();
        assert_ne!(before, hovered, "hovering a glyph action glows the popup");

        // Click-away cancels and never deletes.
        assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), 2.0, 2.0));
        assert!(app.registry.get(id).unwrap().pending_confirmation.is_none());
        assert!(work.join("alpha.txt").exists());

        // Cancel button cancels.
        app.trash_active().unwrap();
        assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), cancel.0, cancel.1));
        assert!(app.registry.get(id).unwrap().pending_confirmation.is_none());
        assert!(work.join("alpha.txt").exists());

        // Confirm button deletes and reloads.
        app.trash_active().unwrap();
        assert!(app.handle_pointer(
            id,
            PointerKind::Press(POINTER_PRIMARY),
            confirm.0,
            confirm.1
        ));
        assert!(app.registry.get(id).unwrap().pending_confirmation.is_none());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert!(!work.join("alpha.txt").exists());

        // Keyboard default focuses Confirm: press arms glow, release commits.
        let key = format!("files-{id}");
        let enter_press = WindowEvent::Key {
            window: WindowId(1),
            keycode: 0,
            keysym: Some(0xff0d),
            utf8: Some("\r".to_string()),
            pressed: true,
            modifiers: tinshell_app::KeyModifiers::default(),
        };
        let enter_release = WindowEvent::Key {
            window: WindowId(1),
            keycode: 0,
            keysym: Some(0xff0d),
            utf8: None,
            pressed: false,
            modifiers: tinshell_app::KeyModifiers::default(),
        };
        select(&mut app, "beta.txt");
        app.trash_active().unwrap();
        app.tick(5_000);
        let rest = crate::render::render_browser_png(app.registry.get(id).unwrap(), 1.0).unwrap();
        app.window_event(&key, &enter_press);
        {
            let window = app.registry.get(id).unwrap();
            let pending = window.pending_confirmation.as_ref().unwrap();
            assert_eq!(pending.popup.focus, ConfirmAction::Confirm);
            assert_eq!(pending.popup.pressed, Some(ConfirmAction::Confirm));
            assert!(work.join("beta.txt").exists());
        }
        let pressed_render =
            crate::render::render_browser_png(app.registry.get(id).unwrap(), 1.0).unwrap();
        assert_ne!(
            rest, pressed_render,
            "holding Enter glows the focused confirm action"
        );
        app.window_event(&key, &enter_release);
        assert!(app.registry.get(id).unwrap().pending_confirmation.is_none());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert!(!work.join("beta.txt").exists());

        // Tab moves focus to Cancel; Enter press/release cancels without deleting.
        std::fs::write(work.join("gamma.txt"), b"three").unwrap();
        {
            let hub = &app.hub;
            app.registry.get_mut(id).unwrap().reload(hub);
        }
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        select(&mut app, "gamma.txt");
        app.trash_active().unwrap();
        let _ = app.handle_key(id, Key::Tab, Modifiers::default());
        assert_eq!(
            app.registry
                .get(id)
                .unwrap()
                .pending_confirmation
                .as_ref()
                .unwrap()
                .popup
                .focus,
            ConfirmAction::Cancel
        );
        app.window_event(&key, &enter_press);
        assert_eq!(
            app.registry
                .get(id)
                .unwrap()
                .pending_confirmation
                .as_ref()
                .unwrap()
                .popup
                .pressed,
            Some(ConfirmAction::Cancel)
        );
        app.window_event(&key, &enter_release);
        assert!(app.registry.get(id).unwrap().pending_confirmation.is_none());
        assert!(work.join("gamma.txt").exists());

        // Rename collision popup: cancel keeps both entries, confirm overwrites.
        std::fs::write(work.join("source.txt"), b"new").unwrap();
        std::fs::write(work.join("target.txt"), b"old").unwrap();
        {
            let hub = &app.hub;
            app.registry.get_mut(id).unwrap().reload(hub);
        }
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        select(&mut app, "source.txt");
        assert!(app.registry.get_mut(id).unwrap().begin_status_rename());
        app.registry
            .get_mut(id)
            .unwrap()
            .status_rename
            .as_mut()
            .unwrap()
            .input
            .set_text("target.txt");
        let _ = app.handle_key(id, Key::Enter, Modifiers::default());
        {
            let window = app.registry.get(id).unwrap();
            assert!(window.status_rename.is_none());
            assert!(window.pending_confirmation.is_some());
        }
        assert_eq!(std::fs::read(work.join("target.txt")).unwrap(), b"old");
        let _ = app.handle_key(id, Key::Escape, Modifiers::default());
        assert!(app.registry.get(id).unwrap().pending_confirmation.is_none());
        assert!(work.join("source.txt").exists());
        assert_eq!(std::fs::read(work.join("target.txt")).unwrap(), b"old");

        // Existing rename path (command/rename_selected) shows same popup.
        let index = {
            let window = app.registry.get(id).unwrap();
            window
                .rows
                .iter()
                .position(|row| row.name == "source.txt")
                .unwrap()
        };
        app.registry.get_mut(id).unwrap().select(Some(index));
        app.registry
            .get_mut(id)
            .unwrap()
            .rename_selected("target.txt", &app.hub)
            .unwrap();
        assert!(app.registry.get(id).unwrap().pending_confirmation.is_some());
        let layout = crate::render::compute_layout(app.registry.get(id).unwrap())
            .confirm_popup
            .unwrap();
        let confirm = center(layout.confirm);
        app.tick(10_000);
        let rest = crate::render::render_browser_png(app.registry.get(id).unwrap(), 1.0).unwrap();
        app.window_event(&key, &enter_press);
        {
            let pending = app
                .registry
                .get(id)
                .unwrap()
                .pending_confirmation
                .as_ref()
                .unwrap();
            assert_eq!(pending.popup.pressed, Some(ConfirmAction::Confirm));
            assert!(work.join("source.txt").exists());
            assert_eq!(std::fs::read(work.join("target.txt")).unwrap(), b"old");
        }
        let pressed_render =
            crate::render::render_browser_png(app.registry.get(id).unwrap(), 1.0).unwrap();
        assert_ne!(
            rest, pressed_render,
            "holding Enter glows the rename collision confirm action"
        );
        app.window_event(&key, &enter_release);
        assert!(app.registry.get(id).unwrap().pending_confirmation.is_none());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert!(!work.join("source.txt").exists());
        assert_eq!(std::fs::read(work.join("target.txt")).unwrap(), b"new");
        let _ = confirm;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn multi_selection_trash_confirmation_removes_all_selected_paths() {
        let dir = scratch("multi-trash");
        let work = dir.join("work");
        let folder = work.join("folder");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("nested.txt"), b"nested").unwrap();
        for name in ["alpha.txt", "beta.txt", "gamma.txt"] {
            std::fs::write(work.join(name), b"x").unwrap();
        }
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        app.config
            .set_live("trash.confirm", serde_json::json!(true));
        app.config
            .set_live("trash.useTrash", serde_json::json!(false));
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));

        let (ax, ay) = row_point_for(&app, id, "alpha.txt");
        app.handle_pointer_with_modifiers(
            id,
            PointerKind::Press(POINTER_PRIMARY),
            ax,
            ay,
            KeyModifiers::default(),
            Some(1),
        );
        app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), ax, ay);
        let ctrl = KeyModifiers {
            ctrl: true,
            ..KeyModifiers::default()
        };
        for (serial, name) in [(2, "beta.txt"), (3, "folder")] {
            let (x, y) = row_point_for(&app, id, name);
            app.handle_pointer_with_modifiers(
                id,
                PointerKind::Press(POINTER_PRIMARY),
                x,
                y,
                ctrl,
                Some(serial),
            );
            app.handle_pointer_with_modifiers(
                id,
                PointerKind::Release(POINTER_PRIMARY),
                x,
                y,
                KeyModifiers::default(),
                Some(serial + 10),
            );
        }
        assert_eq!(app.registry.get(id).unwrap().selected_entries().len(), 3);

        {
            let window = app.registry.get_mut(id).unwrap();
            window.request_trash_selected(true).unwrap();
            let pending = window.pending_confirmation.as_ref().unwrap();
            assert_eq!(pending.popup.title, "Move 3 items to trash?");
            let body = pending.popup.body.as_deref().unwrap();
            assert!(body.contains("alpha.txt"), "{body}");
            assert!(body.contains("beta.txt"), "{body}");
            assert!(body.contains("folder/"), "{body}");
            window.cancel_pending_confirmation();
        }

        assert_eq!(
            app.handle_key(id, Key::Delete, Modifiers::default()),
            BrowserKeyOutcome::Handled
        );
        {
            let window = app.registry.get(id).unwrap();
            let pending = window.pending_confirmation.as_ref().unwrap();
            assert_eq!(pending.popup.title, "Delete 3 items permanently?");
        }
        {
            let hub = &app.hub;
            app.registry
                .get_mut(id)
                .unwrap()
                .confirm_pending_confirmation(hub)
                .unwrap();
        }
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert!(!work.join("alpha.txt").exists());
        assert!(!work.join("beta.txt").exists());
        assert!(!folder.exists());
        assert!(work.join("gamma.txt").exists());
        let window = app.registry.get(id).unwrap();
        assert!(window.pending_confirmation.is_none());
        assert!(window.error.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn trash_without_confirmation_removes_selection_and_skips_missing_paths() {
        let dir = scratch("multi-trash-missing");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        for name in ["alpha.txt", "beta.txt", "gamma.txt"] {
            std::fs::write(work.join(name), b"x").unwrap();
        }
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        app.config
            .set_live("trash.confirm", serde_json::json!(true));
        app.config
            .set_live("trash.useTrash", serde_json::json!(false));
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        {
            let window = app.registry.get_mut(id).unwrap();
            window.select_all();
            window.request_trash_selected(false).unwrap();
        }
        std::fs::remove_file(work.join("alpha.txt")).unwrap();
        {
            let hub = &app.hub;
            let result = app
                .registry
                .get_mut(id)
                .unwrap()
                .confirm_pending_confirmation(hub);
            assert!(result.is_ok(), "missing path should be skipped: {result:?}");
        }
        assert!(!work.join("beta.txt").exists());
        assert!(!work.join("gamma.txt").exists());
        assert!(app.registry.get(id).unwrap().error.is_none());

        std::fs::write(work.join("delta.txt"), b"d").unwrap();
        std::fs::write(work.join("epsilon.txt"), b"e").unwrap();
        {
            let hub = &app.hub;
            let window = app.registry.get_mut(id).unwrap();
            window.reload(hub);
        }
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        app.config
            .set_live("trash.confirm", serde_json::json!(false));
        app.refresh_all();
        {
            let window = app.registry.get_mut(id).unwrap();
            window.select_all();
        }
        app.trash_active().unwrap();
        assert!(!work.join("delta.txt").exists());
        assert!(!work.join("epsilon.txt").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn confirmation_enter_glow_clears_on_leave_blur_press_cancel_and_close() {
        use tinshell_ui::confirm_popup::ConfirmAction;
        let dir = scratch("confirm-glow-clear");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("alpha.txt"), b"one").unwrap();
        std::fs::write(work.join("beta.txt"), b"two").unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        app.config
            .set_live("trash.confirm", serde_json::json!(true));
        app.config
            .set_live("trash.useTrash", serde_json::json!(false));
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let key = format!("files-{id}");
        let enter_press = WindowEvent::Key {
            window: WindowId(1),
            keycode: 0,
            keysym: Some(0xff0d),
            utf8: Some("\r".to_string()),
            pressed: true,
            modifiers: tinshell_app::KeyModifiers::default(),
        };
        let enter_release = WindowEvent::Key {
            window: WindowId(1),
            keycode: 0,
            keysym: Some(0xff0d),
            utf8: None,
            pressed: false,
            modifiers: tinshell_app::KeyModifiers::default(),
        };
        let select = |app: &mut FilesApp, name: &str| {
            let window = app.registry.get_mut(id).unwrap();
            let index = window.rows.iter().position(|row| row.name == name).unwrap();
            window.select(Some(index));
        };
        let armed = |app: &FilesApp| {
            app.registry
                .get(id)
                .unwrap()
                .pending_confirmation
                .as_ref()
                .and_then(|pending| pending.popup.pressed)
        };
        let open = |app: &mut FilesApp, name: &str| {
            select(app, name);
            app.trash_active().unwrap();
            let next = app.registry.get(id).unwrap().now_ms.saturating_add(1_000);
            app.tick(next);
        };

        // Pointer leave clears the Enter glow and disarms release commit.
        open(&mut app, "alpha.txt");
        app.window_event(&key, &enter_press);
        assert_eq!(armed(&app), Some(ConfirmAction::Confirm));
        assert!(app.handle_pointer(id, PointerKind::Leave, 0.0, 0.0));
        assert_eq!(armed(&app), None);
        app.window_event(&key, &enter_release);
        assert!(app.registry.get(id).unwrap().pending_confirmation.is_some());
        assert!(work.join("alpha.txt").exists());

        // Escape cancel clears the glow and the closing copy stays unlit.
        app.window_event(&key, &enter_press);
        assert_eq!(armed(&app), Some(ConfirmAction::Confirm));
        let _ = app.handle_key(id, Key::Escape, Modifiers::default());
        assert!(app.registry.get(id).unwrap().pending_confirmation.is_none());
        assert_eq!(
            app.registry
                .get(id)
                .unwrap()
                .closing_confirmation
                .as_ref()
                .unwrap()
                .popup
                .pressed,
            None
        );
        app.window_event(&key, &enter_release);
        assert!(app.registry.get(id).unwrap().pending_confirmation.is_none());
        assert!(work.join("alpha.txt").exists());

        // Focus loss clears the glow without closing; release no longer commits.
        open(&mut app, "alpha.txt");
        app.window_event(&key, &enter_press);
        assert_eq!(armed(&app), Some(ConfirmAction::Confirm));
        app.window_event(
            &key,
            &WindowEvent::Focus {
                window: WindowId(1),
                focused: false,
            },
        );
        assert!(app.registry.get(id).unwrap().pending_confirmation.is_some());
        assert_eq!(armed(&app), None);
        app.window_event(&key, &enter_release);
        assert!(app.registry.get(id).unwrap().pending_confirmation.is_some());
        assert!(work.join("alpha.txt").exists());
        let _ = app.handle_key(id, Key::Escape, Modifiers::default());

        // Pointer press inside the panel clears the glow; release does not commit.
        open(&mut app, "alpha.txt");
        let layout = crate::render::compute_layout(app.registry.get(id).unwrap())
            .confirm_popup
            .unwrap();
        app.window_event(&key, &enter_press);
        assert_eq!(armed(&app), Some(ConfirmAction::Confirm));
        assert!(app.handle_pointer(
            id,
            PointerKind::Press(POINTER_PRIMARY),
            layout.panel.x + layout.panel.width / 2.0,
            layout.panel.y + 8.0,
        ));
        assert!(app.registry.get(id).unwrap().pending_confirmation.is_some());
        assert_eq!(armed(&app), None);
        app.window_event(&key, &enter_release);
        assert!(app.registry.get(id).unwrap().pending_confirmation.is_some());
        assert!(work.join("alpha.txt").exists());
        let _ = app.handle_key(id, Key::Escape, Modifiers::default());

        // Reopening a fresh popup after a press does not inherit the arming.
        open(&mut app, "alpha.txt");
        app.window_event(&key, &enter_press);
        assert_eq!(armed(&app), Some(ConfirmAction::Confirm));
        let _ = app.handle_key(id, Key::Escape, Modifiers::default());
        open(&mut app, "beta.txt");
        assert_eq!(armed(&app), None);
        app.window_event(&key, &enter_release);
        assert!(app.registry.get(id).unwrap().pending_confirmation.is_some());
        assert!(work.join("beta.txt").exists());
        let _ = app.handle_key(id, Key::Escape, Modifiers::default());
        assert!(work.join("alpha.txt").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn interactive_listing_and_preview_scrollbars_drag_click_clamp_and_keep_divider() {
        let dir = scratch("interactive-scrollbars");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        for index in 0..40 {
            std::fs::write(work.join(format!("entry-{index:02}.txt")), b"x").unwrap();
        }
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        app.tick(100);
        {
            let window = app.registry.get_mut(id).unwrap();
            window.width = 620.0;
            window.height = 390.0;
            window.select(Some(0));
        }
        let key = format!("files-{id}");
        let list = crate::render::compute_layout(app.registry.get(id).unwrap())
            .list
            .unwrap();
        let gutter_x = list.right() + 4.0;
        let gutter_y = list.y + crate::browser::COLUMN_HEADER_HEIGHT + 100.0;
        assert!(app.handle_pointer(id, PointerKind::Motion, gutter_x, gutter_y));
        let first_layout = crate::render::compute_layout(app.registry.get(id).unwrap());
        let thumb = first_layout
            .listing_scrollbar
            .expect("listing thumb visible");
        let hits = first_layout.hit_map(app.registry.get(id).unwrap());
        assert_eq!(
            hits.hit(Point::new(gutter_x, gutter_y)),
            Some(WidgetId(650))
        );
        assert_eq!(
            hits.cursor_at(Point::new(gutter_x, gutter_y)),
            CursorRole::Grab
        );

        // Thumb drag changes the listing scroll without selecting rows.
        let thumb_point = center(thumb);
        let selection = app.registry.get(id).unwrap().selection;
        assert!(app.handle_pointer(
            id,
            PointerKind::Press(POINTER_PRIMARY),
            thumb_point.0,
            thumb_point.1
        ));
        assert!(app.handle_pointer(
            id,
            PointerKind::Motion,
            thumb_point.0,
            thumb_point.1 + 120.0
        ));
        assert_eq!(
            app.pointer_cursor(&key, thumb_point.0, thumb_point.1 + 120.0),
            CursorRole::Grabbing
        );
        assert!(app.registry.get(id).unwrap().scroll.offset > 0.0);
        assert_eq!(app.registry.get(id).unwrap().selection, selection);
        assert!(app.handle_pointer(
            id,
            PointerKind::Release(POINTER_PRIMARY),
            thumb_point.0,
            thumb_point.1 + 120.0
        ));
        assert_eq!(
            app.pointer_cursor(&key, gutter_x, gutter_y),
            CursorRole::Grab
        );
        let dragged_offset = app.registry.get(id).unwrap().scroll.offset;

        // Track click jumps and drag clamps at the bottom.
        let track_y = list.y + crate::browser::COLUMN_HEADER_HEIGHT + 30.0;
        assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), gutter_x, track_y));
        assert!((app.registry.get(id).unwrap().scroll.offset - dragged_offset).abs() > 1.0);
        assert!(app.handle_pointer(id, PointerKind::Motion, gutter_x, 10_000.0));
        let max_offset = app.registry.get(id).unwrap().scroll.max_offset();
        assert!((app.registry.get(id).unwrap().scroll.offset - max_offset).abs() < 1e-6);
        assert!(app.handle_pointer(
            id,
            PointerKind::Release(POINTER_PRIMARY),
            gutter_x,
            10_000.0
        ));
        let _ = app.handle_pointer(
            id,
            PointerKind::Axis {
                dx: 0.0,
                dy: -100_000.0,
            },
            list.x + 2.0,
            list.y + 40.0,
        );

        // Preview details scrollbar drag/click also works and does not resize preview.
        {
            let window = app.registry.get_mut(id).unwrap();
            window.preview_session = crate::preview::PreviewSession { enabled: true };
            window.preview.enabled = true;
            window.preview.mode = PreviewMode::Pane;
            window.preview.width = 260.0;
            window.preview.current = window.selected().cloned();
            window.preview.details = (0..40)
                .map(|index| crate::preview::DetailRow {
                    label: format!("label-{index}"),
                    value: format!("value-{index}"),
                })
                .collect();
        }
        let layout = crate::render::compute_layout(app.registry.get(id).unwrap());
        let preview = layout.preview.clone().unwrap();
        let details = preview.details.unwrap();
        let details_thumb = preview.details_scrollbar.unwrap();
        let divider_x = layout.divider_x.unwrap();
        let width_before = app.registry.get(id).unwrap().preview.width;
        let listing_before = app.registry.get(id).unwrap().scroll.offset;
        let dt = center(details_thumb);
        assert_eq!(
            layout
                .hit_map(app.registry.get(id).unwrap())
                .hit(Point::new(dt.0, dt.1)),
            Some(WidgetId(651))
        );
        assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), dt.0, dt.1));
        assert!(app.handle_pointer(
            id,
            PointerKind::Motion,
            dt.0,
            (details.bottom() - 2.0).min(dt.1 + 100.0)
        ));
        assert!(app.handle_pointer(
            id,
            PointerKind::Release(POINTER_PRIMARY),
            dt.0,
            details.bottom() - 2.0
        ));
        assert!(app.registry.get(id).unwrap().preview.details_scroll.offset > 0.0);
        assert_eq!(app.registry.get(id).unwrap().preview.width, width_before);
        assert_eq!(app.registry.get(id).unwrap().scroll.offset, listing_before);
        let px = details_thumb.x + details_thumb.width / 2.0;
        let low_y = details.bottom() - 4.0;
        assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), px, low_y));
        assert!(app.handle_pointer(id, PointerKind::Motion, px, 10_000.0));
        assert!(app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), px, 10_000.0));
        let max_details = preview.details_max_scroll();
        assert!(
            (app.registry.get(id).unwrap().preview.details_scroll.offset - max_details).abs()
                < 1e-6
        );
        assert_eq!(app.registry.get(id).unwrap().preview.width, width_before);

        // Dragging the listing scrollbar gutter never resizes the preview.
        let preview_list = crate::render::compute_layout(app.registry.get(id).unwrap())
            .list
            .unwrap();
        let gutter_point = (
            preview_list.right() + 4.0,
            preview_list.y + crate::browser::COLUMN_HEADER_HEIGHT + 30.0,
        );
        assert!(app.handle_pointer(
            id,
            PointerKind::Press(POINTER_PRIMARY),
            gutter_point.0,
            gutter_point.1
        ));
        assert!(app.handle_pointer(
            id,
            PointerKind::Motion,
            gutter_point.0,
            gutter_point.1 + 100.0
        ));
        assert!(app.handle_pointer(
            id,
            PointerKind::Release(POINTER_PRIMARY),
            gutter_point.0,
            gutter_point.1 + 100.0
        ));
        assert_eq!(app.registry.get(id).unwrap().preview.width, width_before);

        // Divider remains draggable outside the scrollbar strip.
        let right_of_divider = divider_x + 2.0;
        assert!(app.handle_pointer(
            id,
            PointerKind::Press(POINTER_PRIMARY),
            right_of_divider,
            150.0
        ));
        assert!(app.handle_pointer(id, PointerKind::Motion, right_of_divider - 40.0, 150.0));
        assert!(app.handle_pointer(
            id,
            PointerKind::Release(POINTER_PRIMARY),
            right_of_divider - 40.0,
            150.0
        ));
        assert_ne!(app.registry.get(id).unwrap().preview.width, width_before);
        {
            let window = app.registry.get_mut(id).unwrap();
            window.preview.current = window.selected().cloned();
            window.preview.details = (0..40)
                .map(|index| crate::preview::DetailRow {
                    label: format!("label-{index}"),
                    value: format!("value-{index}"),
                })
                .collect();
            window.preview.details_scroll.offset = 0.0;
        }

        // Both scrollbars work in narrow and wide window sizes.
        for (width, height) in [(520.0, 360.0), (900.0, 720.0)] {
            {
                let window = app.registry.get_mut(id).unwrap();
                window.width = width;
                window.height = height;
                window.scroll.offset = 0.0;
                window.preview.details_scroll.offset = 0.0;
            }
            let layout = crate::render::compute_layout(app.registry.get(id).unwrap());
            let list = layout.list.unwrap();
            let gutter = (
                list.right() + 4.0,
                list.y + crate::browser::COLUMN_HEADER_HEIGHT + 100.0,
            );
            assert!(app.handle_pointer(id, PointerKind::Motion, gutter.0, gutter.1));
            let thumb = crate::render::compute_layout(app.registry.get(id).unwrap())
                .listing_scrollbar
                .expect("listing thumb visible after hover");
            let p = center(thumb);
            assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), p.0, p.1));
            assert!(app.handle_pointer(id, PointerKind::Motion, p.0, p.1 + 80.0));
            assert!(app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), p.0, p.1 + 80.0));
            assert!(app.registry.get(id).unwrap().scroll.offset > 0.0);

            let layout = crate::render::compute_layout(app.registry.get(id).unwrap());
            let preview = layout.preview.clone().unwrap();
            let details = preview.details.unwrap();
            let dthumb = preview.details_scrollbar.unwrap();
            let dp = center(dthumb);
            assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), dp.0, dp.1));
            assert!(app.handle_pointer(id, PointerKind::Motion, dp.0, dp.1 + 80.0));
            assert!(app.handle_pointer(
                id,
                PointerKind::Release(POINTER_PRIMARY),
                dp.0,
                dp.1 + 80.0
            ));
            assert!(app.registry.get(id).unwrap().preview.details_scroll.offset > 0.0);
            let _ = details;
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn breadcrumb_popup_horizontal_wheel_drag_and_scrollbar_visibility() {
        let dir = scratch("breadcrumb-hscroll");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("alpha.txt"), b"a").unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let long_label =
            "a-very-long-sibling-directory-name-0123456789abcdefghijklmnopqrstuvwxyz-0123456789";
        {
            let window = app.registry.get_mut(id).unwrap();
            window.width = 520.0;
            window.height = 390.0;
            let layout = crate::render::compute_layout(window);
            let arrow_index = layout
                .segments
                .iter()
                .rposition(|segment| segment.target.is_empty())
                .unwrap();
            window.breadcrumb_menu = Some(crate::browser::BreadcrumbMenu {
                arrow_index,
                parent: "/".into(),
                entries: vec![
                    crate::browser::BreadcrumbEntry {
                        label: long_label.into(),
                        path: "/x".into(),
                        current: true,
                    },
                    crate::browser::BreadcrumbEntry {
                        label: "short".into(),
                        path: "/short".into(),
                        current: false,
                    },
                ],
                scroll_offset: 0.0,
                horizontal_scroll_offset: 0.0,
            });
        }
        let layout = crate::render::compute_layout(app.registry.get(id).unwrap());
        let menu = layout.breadcrumb_menu.clone().unwrap();
        assert!(menu.max_horizontal_scroll > 0.0);
        assert!(
            menu.rect.width <= crate::render::BREADCRUMB_MENU_MAX_WIDTH || menu.rect.width <= 520.0
        );
        let thumb = menu
            .horizontal_scrollbar
            .expect("overflow horizontal thumb");
        let before = crate::render::render_browser_png(app.registry.get(id).unwrap(), 1.0).unwrap();
        let hits = layout.hit_map(app.registry.get(id).unwrap());
        let thumb_point = center(thumb);
        assert_eq!(
            hits.hit(Point::new(thumb_point.0, thumb_point.1)),
            Some(WidgetId(660))
        );
        assert_eq!(
            hits.cursor_at(Point::new(thumb_point.0, thumb_point.1)),
            CursorRole::Grab
        );

        // Horizontal wheel/touchpad dx scrolls the popup and clips its text.
        assert!(app.handle_pointer(
            id,
            PointerKind::Axis { dx: 40.0, dy: 0.0 },
            menu.rect.x + menu.rect.width / 2.0,
            menu.inner.y + 8.0
        ));
        let offset = app
            .registry
            .get(id)
            .unwrap()
            .breadcrumb_menu
            .as_ref()
            .unwrap()
            .horizontal_scroll_offset;
        assert!((offset - 40.0).abs() < 1e-6);
        assert!(app.registry.get(id).unwrap().breadcrumb_menu.is_some());
        let after = crate::render::render_browser_png(app.registry.get(id).unwrap(), 1.0).unwrap();
        assert_ne!(before, after, "horizontal scroll reveals clipped text");

        // Thumb drag changes offset and keeps the popup open.
        let layout = crate::render::compute_layout(app.registry.get(id).unwrap());
        let thumb = layout
            .breadcrumb_menu
            .as_ref()
            .unwrap()
            .horizontal_scrollbar
            .unwrap();
        let p = center(thumb);
        assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), p.0, p.1));
        assert!(app.handle_pointer(id, PointerKind::Motion, p.0 + 30.0, p.1));
        assert!(app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), p.0 + 30.0, p.1));
        let dragged = app
            .registry
            .get(id)
            .unwrap()
            .breadcrumb_menu
            .as_ref()
            .unwrap()
            .horizontal_scroll_offset;
        assert!(dragged > 40.0);
        assert!(app.registry.get(id).unwrap().breadcrumb_menu.is_some());

        // Track click clamps at max; dragging far right clamps too.
        let layout = crate::render::compute_layout(app.registry.get(id).unwrap());
        let menu = layout.breadcrumb_menu.as_ref().unwrap().clone();
        let track_x = menu.rect.right() - 12.0;
        let track_y = menu.rect.bottom() - 6.0;
        assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), track_x, track_y));
        assert!(app.handle_pointer(id, PointerKind::Motion, menu.rect.right() + 500.0, track_y));
        assert!(app.handle_pointer(
            id,
            PointerKind::Release(POINTER_PRIMARY),
            menu.rect.right() + 500.0,
            track_y
        ));
        let maxed = app
            .registry
            .get(id)
            .unwrap()
            .breadcrumb_menu
            .as_ref()
            .unwrap()
            .horizontal_scroll_offset;
        assert!((maxed - menu.max_horizontal_scroll).abs() < 1e-6);
        // Horizontal wheel left returns toward zero and clamps.
        assert!(app.handle_pointer(
            id,
            PointerKind::Axis {
                dx: -100_000.0,
                dy: 0.0
            },
            menu.rect.x + menu.rect.width / 2.0,
            menu.inner.y + 8.0
        ));
        assert_eq!(
            app.registry
                .get(id)
                .unwrap()
                .breadcrumb_menu
                .as_ref()
                .unwrap()
                .horizontal_scroll_offset,
            0.0
        );

        // Fit hides the scrollbar and disables horizontal offset.
        {
            let window = app.registry.get_mut(id).unwrap();
            let menu = window.breadcrumb_menu.as_mut().unwrap();
            menu.entries = vec![crate::browser::BreadcrumbEntry {
                label: "short".into(),
                path: "/short".into(),
                current: true,
            }];
            menu.horizontal_scroll_offset = 25.0;
        }
        let fit = crate::render::compute_layout(app.registry.get(id).unwrap());
        let fit_menu = fit.breadcrumb_menu.as_ref().unwrap();
        assert_eq!(fit_menu.max_horizontal_scroll, 0.0);
        assert_eq!(fit_menu.horizontal_scrollbar, None);
        assert_eq!(fit_menu.horizontal_scroll_offset, 0.0);
        // Resize re-evaluates overflow and clamps offset inside the capped popup.
        {
            let window = app.registry.get_mut(id).unwrap();
            window.width = 900.0;
            let menu = window.breadcrumb_menu.as_mut().unwrap();
            menu.entries = vec![crate::browser::BreadcrumbEntry {
                label: long_label.into(),
                path: "/x".into(),
                current: true,
            }];
            menu.horizontal_scroll_offset = 1_000.0;
        }
        let wide = crate::render::compute_layout(app.registry.get(id).unwrap());
        let wide_menu = wide.breadcrumb_menu.as_ref().unwrap();
        assert!(wide_menu.max_horizontal_scroll > 0.0);
        assert!(wide_menu.rect.width <= crate::render::BREADCRUMB_MENU_MAX_WIDTH);
        assert_eq!(
            wide_menu.horizontal_scroll_offset,
            wide_menu.max_horizontal_scroll
        );
        assert!(wide_menu.horizontal_scrollbar.is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[derive(Clone, Default)]
    struct StubFileClipboard {
        inner: Arc<std::sync::Mutex<StubFileClipboardInner>>,
    }

    #[derive(Default)]
    struct StubFileClipboardInner {
        published: Vec<Vec<String>>,
        read: Option<Result<Option<Vec<String>>, String>>,
    }

    impl StubFileClipboard {
        fn new(read: Result<Option<Vec<String>>, String>) -> Self {
            Self {
                inner: Arc::new(std::sync::Mutex::new(StubFileClipboardInner {
                    published: Vec::new(),
                    read: Some(read),
                })),
            }
        }

        fn set_read(&self, read: Result<Option<Vec<String>>, String>) {
            self.inner.lock().unwrap().read = Some(read);
        }

        fn published(&self) -> Vec<Vec<String>> {
            self.inner.lock().unwrap().published.clone()
        }
    }

    impl FileClipboard for StubFileClipboard {
        fn publish_files(&mut self, paths: &[String]) -> Result<(), String> {
            self.inner.lock().unwrap().published.push(paths.to_vec());
            Ok(())
        }

        fn read_files(&mut self) -> Result<Option<Vec<String>>, String> {
            self.inner
                .lock()
                .unwrap()
                .read
                .clone()
                .unwrap_or(Err("clipboard unavailable".to_string()))
        }
    }

    #[test]
    fn copy_publishes_files_and_external_paste_handles_collisions_and_missing_paths() {
        let dir = scratch("external-clipboard");
        let source = dir.join("source");
        let other = dir.join("other");
        let dest = dir.join("dest");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::create_dir_all(&dest).unwrap();
        let alpha = source.join("alpha.txt");
        let beta = source.join("beta.txt");
        let external = other.join("alpha.txt");
        std::fs::write(&alpha, b"alpha").unwrap();
        std::fs::write(&beta, b"beta").unwrap();
        std::fs::write(&external, b"external").unwrap();
        std::fs::write(dest.join("alpha.txt"), b"old").unwrap();

        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let stub = StubFileClipboard::new(Ok(Some(vec![external.to_string_lossy().into_owned()])));
        app.set_file_clipboard(Box::new(stub.clone()));
        let source_id = app.create_window(&source.to_string_lossy());
        let dest_id = app.create_window(&dest.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        assert_eq!(
            app.handle_key(source_id, Key::Character('a'), ctrl),
            BrowserKeyOutcome::Handled
        );
        assert_eq!(
            app.handle_key(source_id, Key::Character('c'), ctrl),
            BrowserKeyOutcome::Handled
        );
        let selected = app.registry.get(source_id).unwrap().selected_entries();
        let expected: Vec<String> = selected.iter().map(|entry| entry.path.clone()).collect();
        assert_eq!(stub.published(), vec![expected]);
        assert_eq!(app.file_clipboard.len(), 2);

        assert_eq!(
            app.handle_key(dest_id, Key::Character('v'), ctrl),
            BrowserKeyOutcome::Handled
        );
        assert!(
            app.registry
                .get(dest_id)
                .unwrap()
                .pending_confirmation
                .is_some()
        );
        assert_eq!(std::fs::read(dest.join("alpha.txt")).unwrap(), b"old");
        let hub = &app.hub;
        app.registry
            .get_mut(dest_id)
            .unwrap()
            .confirm_pending_confirmation(hub)
            .unwrap();
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert_eq!(std::fs::read(dest.join("alpha.txt")).unwrap(), b"external");

        std::fs::remove_file(&external).unwrap();
        app.registry.get_mut(dest_id).unwrap().set_error(None);
        let _ = app.handle_key(dest_id, Key::Character('v'), ctrl);
        assert!(
            app.registry
                .get(dest_id)
                .unwrap()
                .status_text()
                .contains("no longer exists")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn paste_falls_back_to_internal_when_clipboard_unavailable_and_rejects_non_file_text() {
        let dir = scratch("clipboard-fallback");
        let source = dir.join("source");
        let dest = dir.join("dest");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::write(source.join("note.txt"), b"note").unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let stub = StubFileClipboard::new(Err("no wl-paste".to_string()));
        app.set_file_clipboard(Box::new(stub.clone()));
        let source_id = app.create_window(&source.to_string_lossy());
        let dest_id = app.create_window(&dest.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        assert_eq!(
            app.handle_key(source_id, Key::Character('a'), ctrl),
            BrowserKeyOutcome::Handled
        );
        assert_eq!(
            app.handle_key(source_id, Key::Character('c'), ctrl),
            BrowserKeyOutcome::Handled
        );
        assert_eq!(
            app.handle_key(dest_id, Key::Character('v'), ctrl),
            BrowserKeyOutcome::Handled
        );
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert_eq!(std::fs::read(dest.join("note.txt")).unwrap(), b"note");

        stub.set_read(Ok(None));
        let _ = app.handle_key(dest_id, Key::Character('v'), ctrl);
        assert_eq!(
            app.registry.get(dest_id).unwrap().status_text(),
            "error: nothing to paste"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn copy_paste_selection_handles_collisions_refreshes_and_surfaces_errors() {
        let dir = scratch("copy-paste");
        let source_dir = dir.join("source");
        let dest_dir = dir.join("dest");
        std::fs::create_dir_all(source_dir.join("folder")).unwrap();
        std::fs::create_dir_all(&dest_dir).unwrap();
        std::fs::write(source_dir.join("alpha.txt"), b"new").unwrap();
        std::fs::write(source_dir.join("beta.txt"), b"beta").unwrap();
        std::fs::write(source_dir.join("folder/nested.txt"), b"nested").unwrap();
        std::fs::write(dest_dir.join("alpha.txt"), b"old").unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let source_id = app.create_window(&source_dir.to_string_lossy());
        let dest_id = app.create_window(&dest_dir.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };

        assert_eq!(
            app.handle_key(source_id, Key::Character('v'), ctrl),
            BrowserKeyOutcome::Handled
        );
        assert_eq!(
            app.registry.get(source_id).unwrap().status_text(),
            "error: nothing to paste"
        );
        assert_eq!(
            app.handle_key(source_id, Key::Character('a'), ctrl),
            BrowserKeyOutcome::Handled
        );
        assert_eq!(
            app.handle_key(source_id, Key::Character('c'), ctrl),
            BrowserKeyOutcome::Handled
        );
        assert_eq!(app.file_clipboard.len(), 3);
        let first_target = dest_dir.join(crate::fs::basename(&app.file_clipboard[0]));
        assert_eq!(
            app.handle_key(dest_id, Key::Character('v'), ctrl),
            BrowserKeyOutcome::Handled
        );
        assert!(
            app.registry
                .get(dest_id)
                .unwrap()
                .pending_confirmation
                .is_some()
        );
        assert!(!dest_dir.join("beta.txt").exists());
        assert_eq!(std::fs::read(dest_dir.join("alpha.txt")).unwrap(), b"old");
        let hub = &app.hub;
        app.registry
            .get_mut(dest_id)
            .unwrap()
            .confirm_pending_confirmation(hub)
            .unwrap();
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert_eq!(std::fs::read(dest_dir.join("alpha.txt")).unwrap(), b"new");
        assert_eq!(std::fs::read(dest_dir.join("beta.txt")).unwrap(), b"beta");
        assert_eq!(
            std::fs::read(dest_dir.join("folder/nested.txt")).unwrap(),
            b"nested"
        );
        assert_eq!(
            app.registry.get(dest_id).unwrap().selected_path(),
            Some(first_target.to_string_lossy().as_ref())
        );

        let missing = source_dir.join("beta.txt");
        std::fs::remove_file(&missing).unwrap();
        app.registry.get_mut(dest_id).unwrap().set_error(None);
        assert_eq!(
            app.handle_key(source_id, Key::Character('c'), ctrl),
            BrowserKeyOutcome::Handled
        );
        let _ = app.handle_key(dest_id, Key::Character('v'), ctrl);
        assert!(
            app.registry
                .get(dest_id)
                .unwrap()
                .status_text()
                .contains("no longer exists")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    fn row_point_for(app: &FilesApp, id: u64, name: &str) -> (f64, f64) {
        let window = app.registry.get(id).unwrap();
        let index = window
            .rows
            .iter()
            .position(|row| row.name == name)
            .unwrap_or_else(|| panic!("missing row {name}"));
        let layout = crate::render::compute_layout(window);
        let list = layout.list.expect("listing visible");
        center(crate::render::row_rect(list, index, window.scroll.offset))
    }

    #[test]
    fn shift_click_extends_contiguous_range_from_anchor_with_pointer_modifiers() {
        let dir = scratch("shift-select");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        for name in ["alpha.txt", "beta.txt", "gamma.txt", "delta.txt"] {
            std::fs::write(work.join(name), b"x").unwrap();
        }
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let key = format!("files-{id}");
        let order: Vec<String> = app
            .registry
            .get(id)
            .unwrap()
            .rows
            .iter()
            .map(|row| row.name.clone())
            .collect();
        let first = order[0].clone();
        let second = order[1].clone();
        let third = order[2].clone();
        let (ax, ay) = row_point_for(&app, id, &first);
        app.handle_pointer_with_modifiers(
            id,
            PointerKind::Press(POINTER_PRIMARY),
            ax,
            ay,
            KeyModifiers::default(),
            Some(3),
        );
        app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), ax, ay);
        assert_eq!(
            app.registry.get(id).unwrap().selected_path(),
            Some(work.join(&first).to_string_lossy().as_ref())
        );
        let (gx, gy) = row_point_for(&app, id, &third);
        let shift = KeyModifiers {
            shift: true,
            ..KeyModifiers::default()
        };
        app.window_event(
            &key,
            &WindowEvent::Pointer {
                window: WindowId(1),
                kind: PointerKind::Press(POINTER_PRIMARY),
                source: tinshell_app::InputSource::Pointer,
                x: gx,
                y: gy,
                modifiers: shift,
                serial: Some(4),
            },
        );
        app.window_event(
            &key,
            &WindowEvent::Pointer {
                window: WindowId(1),
                kind: PointerKind::Release(POINTER_PRIMARY),
                source: tinshell_app::InputSource::Pointer,
                x: gx,
                y: gy,
                modifiers: KeyModifiers::default(),
                serial: Some(5),
            },
        );
        let names: Vec<String> = app
            .registry
            .get(id)
            .unwrap()
            .selected_entries()
            .iter()
            .map(|entry| entry.name.clone())
            .collect();
        assert_eq!(names, vec![first.clone(), second.clone(), third.clone()]);
        let (bx, by) = row_point_for(&app, id, &second);
        app.handle_pointer_with_modifiers(
            id,
            PointerKind::Press(POINTER_PRIMARY),
            bx,
            by,
            shift,
            Some(6),
        );
        app.handle_pointer_with_modifiers(
            id,
            PointerKind::Release(POINTER_PRIMARY),
            bx,
            by,
            KeyModifiers::default(),
            Some(7),
        );
        let names: Vec<String> = app
            .registry
            .get(id)
            .unwrap()
            .selected_entries()
            .iter()
            .map(|entry| entry.name.clone())
            .collect();
        assert_eq!(names, vec![first, second]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn ctrl_click_toggles_selection_and_dragging_picked_row_moves_all() {
        let dir = scratch("ctrl-click");
        let work = dir.join("work");
        let dest = work.join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        for name in ["alpha.txt", "beta.txt", "gamma.txt"] {
            std::fs::write(work.join(name), b"x").unwrap();
        }
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let files: Vec<String> = app
            .registry
            .get(id)
            .unwrap()
            .rows
            .iter()
            .filter(|row| row.name != "dest")
            .map(|row| row.name.clone())
            .collect();
        let first = files[0].clone();
        let second = files[1].clone();
        let ctrl = KeyModifiers {
            ctrl: true,
            ..KeyModifiers::default()
        };
        let click = |app: &mut FilesApp, name: &str, modifiers: KeyModifiers| {
            let (x, y) = row_point_for(app, id, name);
            app.handle_pointer_with_modifiers(
                id,
                PointerKind::Press(POINTER_PRIMARY),
                x,
                y,
                modifiers,
                Some(1),
            );
            app.handle_pointer_with_modifiers(
                id,
                PointerKind::Release(POINTER_PRIMARY),
                x,
                y,
                KeyModifiers::default(),
                Some(2),
            );
        };
        let selected_names = |app: &FilesApp| -> Vec<String> {
            app.registry
                .get(id)
                .unwrap()
                .selected_entries()
                .iter()
                .map(|entry| entry.name.clone())
                .collect()
        };

        click(&mut app, &first, KeyModifiers::default());
        click(&mut app, &second, ctrl);
        assert_eq!(selected_names(&app), vec![first.clone(), second.clone()]);
        {
            let window = app.registry.get(id).unwrap();
            assert_eq!(
                window.selected_path(),
                Some(work.join(&second).to_string_lossy().as_ref())
            );
            assert_eq!(
                window.selection_anchor.as_deref(),
                Some(work.join(&second).to_string_lossy().as_ref())
            );
        }

        click(&mut app, &first, ctrl);
        assert_eq!(selected_names(&app), vec![second.clone()]);
        {
            let window = app.registry.get(id).unwrap();
            assert_eq!(
                window.selected_path(),
                Some(work.join(&second).to_string_lossy().as_ref())
            );
            assert_eq!(
                window.selection_anchor.as_deref(),
                Some(work.join(&second).to_string_lossy().as_ref())
            );
        }

        click(&mut app, &second, ctrl);
        assert!(selected_names(&app).is_empty());
        {
            let window = app.registry.get(id).unwrap();
            assert_eq!(window.selected_path(), None);
            assert_eq!(window.selection_anchor, None);
        }

        click(&mut app, &first, ctrl);
        click(&mut app, &second, ctrl);
        assert_eq!(selected_names(&app), vec![first.clone(), second.clone()]);
        let (bx, by) = row_point_for(&app, id, &second);
        app.handle_pointer_with_modifiers(
            id,
            PointerKind::Press(POINTER_PRIMARY),
            bx,
            by,
            KeyModifiers::default(),
            Some(11),
        );
        let (dx, dy) = row_point_for(&app, id, "dest");
        app.handle_pointer_with_modifiers(
            id,
            PointerKind::Motion,
            dx,
            dy,
            KeyModifiers::default(),
            None,
        );
        assert_eq!(
            app.registry
                .get(id)
                .unwrap()
                .drag_ghost
                .as_ref()
                .map(|ghost| ghost.count),
            Some(2)
        );
        app.handle_pointer_with_modifiers(
            id,
            PointerKind::Release(POINTER_PRIMARY),
            dx,
            dy,
            KeyModifiers::default(),
            Some(12),
        );
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert!(dest.join(&first).exists());
        assert!(dest.join(&second).exists());
        assert!(work.join(&files[2]).exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dragging_selected_row_moves_whole_selection_with_emoji_ghost() {
        let dir = scratch("drag-selection");
        let work = dir.join("work");
        let dest = work.join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        for name in ["alpha.txt", "beta.txt", "gamma.txt"] {
            std::fs::write(work.join(name), b"x").unwrap();
        }
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let files: Vec<String> = app
            .registry
            .get(id)
            .unwrap()
            .rows
            .iter()
            .filter(|row| row.name != "dest")
            .map(|row| row.name.clone())
            .collect();
        let first = files[0].clone();
        let second = files[1].clone();
        let third = files[2].clone();
        let (ax, ay) = row_point_for(&app, id, &first);
        app.handle_pointer_with_modifiers(
            id,
            PointerKind::Press(POINTER_PRIMARY),
            ax,
            ay,
            KeyModifiers::default(),
            Some(1),
        );
        app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), ax, ay);
        let (bx, by) = row_point_for(&app, id, &second);
        app.handle_pointer_with_modifiers(
            id,
            PointerKind::Press(POINTER_PRIMARY),
            bx,
            by,
            KeyModifiers {
                shift: true,
                ..KeyModifiers::default()
            },
            Some(2),
        );
        app.handle_pointer_with_modifiers(
            id,
            PointerKind::Release(POINTER_PRIMARY),
            bx,
            by,
            KeyModifiers::default(),
            Some(3),
        );
        let before = crate::render::render_browser_png(app.registry.get(id).unwrap(), 1.0).unwrap();
        app.handle_pointer_with_modifiers(
            id,
            PointerKind::Press(POINTER_PRIMARY),
            bx,
            by,
            KeyModifiers::default(),
            Some(11),
        );
        assert_eq!(
            app.registry.get(id).unwrap().selected_entries().len(),
            2,
            "pressing a selected row preserves the multi-selection"
        );
        let (dx, dy) = row_point_for(&app, id, "dest");
        app.handle_pointer_with_modifiers(
            id,
            PointerKind::Motion,
            dx,
            dy,
            KeyModifiers::default(),
            None,
        );
        {
            let window = app.registry.get(id).unwrap();
            let ghost = window.drag_ghost.as_ref().expect("in-window ghost");
            assert_eq!((ghost.x, ghost.y), (dx, dy));
            assert_eq!(
                ghost.emoji,
                crate::fs::file_emoji(window.rows.iter().find(|r| r.name == first).unwrap())
            );
            assert_eq!(ghost.count, 2);
            let request = app.pending_drag_start.as_ref().expect("drag request");
            assert_eq!(request.serial, 11);
            assert_eq!(request.paths.len(), 2);
            assert_eq!((request.icon.width(), request.icon.height()), (42, 42));
        }
        let after = crate::render::render_browser_png(app.registry.get(id).unwrap(), 1.0).unwrap();
        assert_ne!(before, after, "drag ghost paints inside the Files window");
        app.handle_pointer_with_modifiers(
            id,
            PointerKind::Release(POINTER_PRIMARY),
            dx,
            dy,
            KeyModifiers::default(),
            Some(12),
        );
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert!(!work.join(&first).exists());
        assert!(!work.join(&second).exists());
        assert!(dest.join(&first).exists());
        assert!(dest.join(&second).exists());
        assert!(work.join(&third).exists());
        let window = app.registry.get(id).unwrap();
        assert!(window.drag_ghost.is_none());
        assert!(
            window
                .selected_entries()
                .iter()
                .all(|entry| entry.name != first && entry.name != second)
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn external_drag_start_hides_window_ghost_and_failed_start_restores_fallback() {
        for (case, fail_drag) in [("ok", false), ("fallback", true)] {
            let dir = scratch(&format!("external-ghost-{case}"));
            let work = dir.join("work");
            let dest = work.join("dest");
            std::fs::create_dir_all(&dest).unwrap();
            std::fs::write(work.join("alpha.txt"), b"a").unwrap();
            std::fs::write(work.join("beta.txt"), b"b").unwrap();
            let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
            let id = app.create_window(&work.to_string_lossy());
            assert!(app.wait_for_listings(Duration::from_secs(2)));
            let key = format!("files-{id}");
            let (ax, ay) = row_point_for(&app, id, "alpha.txt");
            let (dx, dy) = row_point_for(&app, id, "dest");
            let mut presenter = FakePresenter {
                fail_drag,
                ..FakePresenter::default()
            };
            let mut bridge = WindowBridge::new(1.0);
            bridge.sync(&mut presenter, &app).unwrap();
            let window_id = bridge.window_id(&key).unwrap();
            bridge
                .handle_event(
                    &mut presenter,
                    &mut app,
                    &WindowEvent::Configure {
                        window: window_id,
                        width: 620,
                        height: 390,
                    },
                )
                .unwrap();
            bridge
                .handle_event(
                    &mut presenter,
                    &mut app,
                    &WindowEvent::Pointer {
                        window: window_id,
                        kind: PointerKind::Press(POINTER_PRIMARY),
                        source: tinshell_app::InputSource::Pointer,
                        x: ax,
                        y: ay,
                        modifiers: KeyModifiers::default(),
                        serial: Some(7),
                    },
                )
                .unwrap();
            let motion = WindowEvent::Pointer {
                window: window_id,
                kind: PointerKind::Motion,
                source: tinshell_app::InputSource::Pointer,
                x: dx,
                y: dy,
                modifiers: KeyModifiers::default(),
                serial: None,
            };
            let motion_result = bridge.handle_event(&mut presenter, &mut app, &motion);
            assert_eq!(
                presenter.drag_starts,
                vec![(
                    window_id,
                    7,
                    vec![work.join("alpha.txt").to_string_lossy().into_owned()],
                    (42, 42),
                )]
            );
            if fail_drag {
                motion_result.unwrap();
                let drag = app.drag.as_ref().expect("fallback drag state");
                assert!(!drag.wayland_requested);
                assert!(
                    app.registry.get(id).unwrap().drag_ghost.is_some(),
                    "in-window ghost restores when start_drag fails"
                );
                bridge
                    .handle_event(
                        &mut presenter,
                        &mut app,
                        &WindowEvent::Pointer {
                            window: window_id,
                            kind: PointerKind::Release(POINTER_PRIMARY),
                            source: tinshell_app::InputSource::Pointer,
                            x: dx,
                            y: dy,
                            modifiers: KeyModifiers::default(),
                            serial: Some(8),
                        },
                    )
                    .unwrap();
                assert!(app.wait_for_listings(Duration::from_secs(2)));
                assert!(dest.join("alpha.txt").exists());
            } else {
                motion_result.unwrap();
                let drag = app.drag.as_ref().expect("Wayland drag state");
                assert!(drag.wayland_requested);
                assert!(
                    app.registry.get(id).unwrap().drag_ghost.is_none(),
                    "external Wayland icon replaces the in-window ghost"
                );
                bridge
                    .handle_event(
                        &mut presenter,
                        &mut app,
                        &WindowEvent::DragSourceFinished {
                            window: window_id,
                            action: DragAction::None,
                            dropped: false,
                        },
                    )
                    .unwrap();
                assert!(app.drag.is_none());
            }
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn dragging_unselected_row_drags_only_it_and_external_copy_drop_works() {
        let dir = scratch("drag-unselected");
        let work = dir.join("work");
        let dest = work.join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::write(work.join("alpha.txt"), b"a").unwrap();
        std::fs::write(work.join("beta.txt"), b"b").unwrap();
        let external = dir.join("external.txt");
        std::fs::write(&external, b"external").unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let (ax, ay) = row_point_for(&app, id, "alpha.txt");
        app.handle_pointer_with_modifiers(
            id,
            PointerKind::Press(POINTER_PRIMARY),
            ax,
            ay,
            KeyModifiers::default(),
            Some(1),
        );
        app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), ax, ay);
        let (bx, by) = row_point_for(&app, id, "beta.txt");
        app.handle_pointer_with_modifiers(
            id,
            PointerKind::Press(POINTER_PRIMARY),
            bx,
            by,
            KeyModifiers::default(),
            Some(2),
        );
        {
            let window = app.registry.get(id).unwrap();
            assert_eq!(window.selected_entries().len(), 1);
            assert_eq!(window.selected().unwrap().name, "beta.txt");
        }
        let (dx, dy) = row_point_for(&app, id, "dest");
        app.handle_pointer_with_modifiers(
            id,
            PointerKind::Motion,
            dx,
            dy,
            KeyModifiers::default(),
            None,
        );
        {
            let ghost = app.registry.get(id).unwrap().drag_ghost.clone().unwrap();
            assert_eq!(ghost.count, 1);
            assert_eq!(ghost.emoji, "📄");
        }
        app.handle_pointer_with_modifiers(
            id,
            PointerKind::Release(POINTER_PRIMARY),
            dx,
            dy,
            KeyModifiers::default(),
            Some(3),
        );
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert!(work.join("alpha.txt").exists());
        assert!(!work.join("beta.txt").exists());
        assert!(dest.join("beta.txt").exists());

        let key = format!("files-{id}");
        let list = crate::render::compute_layout(app.registry.get(id).unwrap())
            .list
            .unwrap();
        let (lx, ly) = center(list);
        app.window_event(
            &key,
            &WindowEvent::DndDrop {
                window: WindowId(1),
                x: lx,
                y: ly,
                paths: vec![external.to_string_lossy().into_owned()],
                action: DragAction::Copy,
            },
        );
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert!(external.exists(), "copy drop keeps the external source");
        assert_eq!(
            std::fs::read(work.join("external.txt")).unwrap(),
            b"external"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn drop_hover_lights_valid_targets_and_clears_on_leave_invalid_and_focus_loss() {
        let dir = scratch("drop-hover");
        let work = dir.join("work");
        let dest = work.join("dest");
        let nested = dest.join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(work.join("alpha.txt"), b"a").unwrap();
        std::fs::write(work.join("beta.txt"), b"b").unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let key = format!("files-{id}");
        let (ax, ay) = row_point_for(&app, id, "alpha.txt");
        let (dx, dy) = row_point_for(&app, id, "dest");
        let dest_index = app
            .registry
            .get(id)
            .unwrap()
            .rows
            .iter()
            .position(|row| row.name == "dest")
            .unwrap();
        assert_eq!(
            app.drop_hover_target_at(id, dx, dy),
            Some(crate::browser::DropHoverTarget::Row(dest_index))
        );
        assert_eq!(app.drop_hover_target_at(id, ax, ay), None);
        assert!(!FilesApp::drop_target_valid(
            &[dest.to_string_lossy().into_owned()],
            &nested.to_string_lossy()
        ));
        assert!(!FilesApp::drop_target_valid(
            &[dest.to_string_lossy().into_owned()],
            &dest.to_string_lossy()
        ));
        assert!(FilesApp::drop_target_valid(
            &[work.join("alpha.txt").to_string_lossy().into_owned()],
            &dest.to_string_lossy()
        ));

        app.update_drop_hover(id, dx, dy);
        {
            let window = app.registry.get(id).unwrap();
            assert_eq!(
                window.drop_target,
                Some(crate::browser::DropHoverTarget::Row(dest_index))
            );
            assert_eq!(window.drop_pulse_deadline_ms(), Some(app.now + 16));
            assert!(
                app.next_deadline_ms()
                    .is_some_and(|deadline| deadline <= app.now + 16)
            );
        }
        let start = app.now;
        app.tick(start + 80);
        {
            let window = app.registry.get(id).unwrap();
            assert!(window.drop_pulse_phase() > 0.0);
            assert_eq!(window.drop_pulse_deadline_ms(), Some(start + 80 + 16));
        }
        app.window_event(
            &key,
            &WindowEvent::DndEnter {
                window: WindowId(1),
                x: dx,
                y: dy,
                accepts_uri_list: true,
            },
        );
        assert_eq!(
            app.registry.get(id).unwrap().drop_target,
            Some(crate::browser::DropHoverTarget::Row(dest_index))
        );
        app.window_event(
            &key,
            &WindowEvent::DndMotion {
                window: WindowId(1),
                x: ax,
                y: ay,
            },
        );
        assert_eq!(app.registry.get(id).unwrap().drop_target, None);
        app.window_event(
            &key,
            &WindowEvent::DndMotion {
                window: WindowId(1),
                x: dx,
                y: dy,
            },
        );
        assert_eq!(
            app.registry.get(id).unwrap().drop_target,
            Some(crate::browser::DropHoverTarget::Row(dest_index))
        );
        app.window_event(
            &key,
            &WindowEvent::DndLeave {
                window: WindowId(1),
            },
        );
        {
            let window = app.registry.get(id).unwrap();
            assert_eq!(window.drop_target, None);
            assert_eq!(window.drop_pulse_deadline_ms(), None);
        }

        app.handle_pointer_with_modifiers(
            id,
            PointerKind::Press(POINTER_PRIMARY),
            ax,
            ay,
            KeyModifiers::default(),
            Some(1),
        );
        app.handle_pointer_with_modifiers(
            id,
            PointerKind::Motion,
            dx,
            dy,
            KeyModifiers::default(),
            None,
        );
        assert_eq!(
            app.registry.get(id).unwrap().drop_target,
            Some(crate::browser::DropHoverTarget::Row(dest_index))
        );
        assert!(
            app.registry
                .get(id)
                .unwrap()
                .drop_pulse_deadline_ms()
                .is_some()
        );
        app.handle_pointer_with_modifiers(
            id,
            PointerKind::Motion,
            ax,
            ay,
            KeyModifiers::default(),
            None,
        );
        assert_eq!(app.registry.get(id).unwrap().drop_target, None);
        assert_eq!(app.registry.get(id).unwrap().drop_pulse_deadline_ms(), None);
        app.handle_pointer_with_modifiers(
            id,
            PointerKind::Motion,
            dx,
            dy,
            KeyModifiers::default(),
            None,
        );
        assert!(app.registry.get(id).unwrap().drop_target.is_some());
        app.window_event(
            &key,
            &WindowEvent::Focus {
                window: WindowId(1),
                focused: false,
            },
        );
        assert_eq!(app.registry.get(id).unwrap().drop_target, None);
        assert_eq!(app.registry.get(id).unwrap().drop_pulse_deadline_ms(), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn drop_paths_validates_targets_and_guards_overwrites_through_confirmation() {
        let dir = scratch("drop-validate");
        let work = dir.join("work");
        let folder = work.join("folder");
        let nested = folder.join("nested");
        let dest = work.join("dest");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::write(work.join("alpha.txt"), b"new").unwrap();
        std::fs::write(dest.join("alpha.txt"), b"old").unwrap();
        std::fs::write(work.join("copy.txt"), b"copy").unwrap();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work.to_string_lossy());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        let alpha = work.join("alpha.txt").to_string_lossy().into_owned();
        let folder_path = folder.to_string_lossy().into_owned();
        let nested_path = nested.to_string_lossy().into_owned();
        let work_path = work.to_string_lossy().into_owned();
        let dest_path = dest.to_string_lossy().into_owned();
        let list = crate::render::compute_layout(app.registry.get(id).unwrap())
            .list
            .unwrap();
        let (bx, by) = (list.x + 12.0, list.bottom() - 12.0);
        let file_row = row_point_for(&app, id, "alpha.txt");
        let folder_row = row_point_for(&app, id, "folder");
        assert_eq!(app.drop_target_at(id, file_row.0, file_row.1), None);
        assert_eq!(
            app.drop_target_at(id, folder_row.0, folder_row.1),
            Some(folder.to_string_lossy().into_owned())
        );
        assert_eq!(app.drop_target_at(id, bx, by), Some(work_path.clone()));
        {
            let window = app.registry.get_mut(id).unwrap();
            let self_err = window
                .drop_paths(
                    std::slice::from_ref(&alpha),
                    &work_path,
                    DropAction::Move,
                    &app.hub,
                )
                .unwrap_err();
            assert!(self_err.contains("onto itself"));
            let descendant_err = window
                .drop_paths(&[folder_path], &nested_path, DropAction::Move, &app.hub)
                .unwrap_err();
            assert!(descendant_err.contains("into itself"));
            window
                .drop_paths(
                    std::slice::from_ref(&alpha),
                    &dest_path,
                    DropAction::Move,
                    &app.hub,
                )
                .unwrap();
            assert!(window.pending_confirmation.is_some());
        }
        assert_eq!(std::fs::read(work.join("alpha.txt")).unwrap(), b"new");
        assert_eq!(std::fs::read(dest.join("alpha.txt")).unwrap(), b"old");
        app.registry
            .get_mut(id)
            .unwrap()
            .confirm_pending_confirmation(&app.hub)
            .unwrap();
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert!(!work.join("alpha.txt").exists());
        assert_eq!(std::fs::read(dest.join("alpha.txt")).unwrap(), b"new");
        let copy = work.join("copy.txt").to_string_lossy().into_owned();
        {
            let window = app.registry.get_mut(id).unwrap();
            window
                .drop_paths(&[copy], &dest_path, DropAction::Copy, &app.hub)
                .unwrap();
        }
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert!(work.join("copy.txt").exists());
        assert_eq!(std::fs::read(dest.join("copy.txt")).unwrap(), b"copy");
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    fn breadcrumb_popup_keyboard_escape_and_enter_match_shared_routing() {
        let dir = scratch("breadcrumb-keys");
        let root = dir.join("root");
        let work = root.join("work");
        std::fs::create_dir_all(&work).unwrap();
        for name in ["alpha", "beta", "zeta"] {
            std::fs::create_dir_all(root.join(name)).unwrap();
        }
        let work_text = work.to_string_lossy().into_owned();
        let mut app = FilesApp::mount(env_for(&dir), &[]).unwrap();
        let id = app.create_window(&work_text);
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        app.registry.get_mut(id).unwrap().width = 2400.0;
        let (arrow_index, arrow_rect) = {
            let window = app.registry.get(id).unwrap();
            let layout = crate::render::compute_layout(window);
            let index = layout
                .segments
                .iter()
                .enumerate()
                .find(|(index, segment)| {
                    segment.target.is_empty()
                        && layout
                            .segments
                            .get(index + 1)
                            .is_some_and(|next| next.target.as_ref() == work_text.as_str())
                })
                .map(|(index, _)| index)
                .unwrap();
            (index, layout.segments[index].rect)
        };
        let (x, y) = center(arrow_rect);
        let open = |app: &mut FilesApp| {
            assert!(app.handle_pointer(id, PointerKind::Press(POINTER_PRIMARY), x, y));
            assert!(app.handle_pointer(id, PointerKind::Release(POINTER_PRIMARY), x, y));
            assert!(app.registry.get(id).unwrap().breadcrumb_menu.is_some());
        };
        open(&mut app);
        assert_eq!(
            app.registry
                .get(id)
                .unwrap()
                .breadcrumb_menu
                .as_ref()
                .unwrap()
                .arrow_index,
            arrow_index
        );
        let _ = app.handle_key(id, Key::Escape, Modifiers::default());
        assert!(app.registry.get(id).unwrap().breadcrumb_menu.is_none());

        open(&mut app);
        let _ = app.handle_key(id, Key::Down, Modifiers::default());
        let hovered = app
            .registry
            .get(id)
            .unwrap()
            .hover_breadcrumb_menu_row
            .expect("Down hovers a sibling row");
        let target = app
            .registry
            .get(id)
            .unwrap()
            .breadcrumb_menu
            .as_ref()
            .unwrap()
            .entries[hovered]
            .path
            .clone();
        let _ = app.handle_key(id, Key::Enter, Modifiers::default());
        assert!(app.wait_for_listings(Duration::from_secs(2)));
        assert!(app.registry.get(id).unwrap().breadcrumb_menu.is_none());
        assert_eq!(app.registry.get(id).unwrap().path, target);
        let _ = std::fs::remove_dir_all(dir);
    }
}
