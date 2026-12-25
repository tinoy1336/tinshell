//! Files app state, window registry, lazily started listing results and
//! promptd completion.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

use cairo::ImageSurface;
use tinshell_app::{
    AppEnv, AppError, CommandRegistry, ConfigApp, PointerKind, Service, ServiceError, ServiceHooks,
    WindowApplication, WindowBinding, WindowEvent, register_config_commands,
};
use tinshell_config::ConfigStore;
use tinshell_draw::{Point, Rect};
use tinshell_ui::input::{Key, Modifiers};
use tinshell_ui::{CursorRole, WidgetId};
use tinshell_window::WindowAppId;

use crate::actions::{
    ProcessRunner, PromptRequest, RowAction, RunResult, SystemRunner, confirm_accepted,
    launch_row_action, prompt_input, router_path,
};
use crate::browser::{
    BrowserControl, BrowserKeyOutcome, BrowserOptions, BrowserRegistry, BrowserWindow,
    ControlOutcome, TrashConfig,
};
use crate::commands;
use crate::config;
use crate::fs::{SortKey, SortPolicy, absolute_path};
use crate::listing::ListingHub;
use crate::preview::{PreviewMode, PreviewSettings, PreviewStore};
use crate::state::{FilesState, migrate_legacy_view_keys};
use crate::style::FilesStyle;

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
    preview_dirty: Arc<AtomicBool>,
    pub registry: BrowserRegistry,
    pub hub: ListingHub,
    pub pending_prompts: Vec<PendingPrompt>,
    pub runner: Box<dyn ProcessRunner>,
    next_prompt_id: u64,
    unload_requested: bool,
    pointer_pressed_control: Option<(u64, u64)>,
    divider_dragging: bool,
    last_row_press: Option<(u64, usize, Instant)>,
    prompt_inflight: Option<(PendingPrompt, Receiver<Result<RunResult, String>>)>,
}

const PROMPT_TIMEOUT_MS: u64 = 600_000;

const POINTER_PRIMARY: u32 = 0x110;
const HIT_PATH_ENTRY: u64 = 9;
const HIT_LIST: u64 = 10;
const HIT_SEGMENT_BASE: u64 = 100;
const HIT_COLUMN_HEADER: u64 = 200;
const HIT_PREVIEW_OPEN: u64 = 300;
const HIT_PREVIEW_DIVIDER: u64 = 400;
const HIT_ROW_BASE: u64 = 1000;
const DOUBLE_CLICK_MS: u64 = 400;
const WHEEL_STEP: f64 = 48.0;
const PANED_STRIP: f64 = 9.0;

impl FilesApp {
    pub fn mount(env: AppEnv, args: &[String]) -> Result<Self, AppError> {
        let mut config = config::open(&env.paths);
        let mut state = FilesState::for_paths(&env.paths);
        migrate_legacy_view_keys(&mut config, &mut state);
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
            preview_dirty,
            registry: BrowserRegistry::new(),
            hub: ListingHub::new(),
            pending_prompts: Vec::new(),
            runner: Box::<SystemRunner>::default(),
            next_prompt_id: 1,
            unload_requested: false,
            pointer_pressed_control: None,
            divider_dragging: false,
            last_row_press: None,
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

    /// Create one browser window at `path` and start its listing.
    pub fn create_window(&mut self, path: &str) -> u64 {
        let id = self.registry.next_id();
        let mut window = BrowserWindow::new(id, path, self.window_options());
        window.frame.present();
        window.start_listing(&self.hub);
        self.registry.push(window);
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
        let closed = self.registry.close_active();
        if closed && self.registry.is_empty() {
            self.unload_requested = true;
        }
        closed
    }

    /// Close one browser window by id through its teardown path.
    pub fn close_window(&mut self, id: u64) -> bool {
        let Some(mut window) = self.registry.remove(id) else {
            return false;
        };
        window.teardown();
        if self.registry.is_empty() {
            self.unload_requested = true;
        }
        true
    }

    /// True when the last window closed and the host should arm idle unload.
    pub fn take_unload_request(&mut self) -> bool {
        std::mem::take(&mut self.unload_requested)
    }

    /// Close every window and release its listing, monitor and preview state.
    pub fn close_all_windows(&mut self) {
        self.registry.close_all();
        self.pending_prompts.clear();
        self.prompt_inflight = None;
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

    /// Advance monitor and debounce state for every window.
    pub fn tick(&mut self, now_ms: u64) {
        self.sync_preview_from_store();
        self.poll_listings();
        let count = self.registry.windows().len();
        for index in 0..count {
            let hub = &self.hub;
            self.registry.windows_mut()[index].tick(now_ms, hub);
        }
        self.poll_listings();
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
        let Some(selected) = window.selected().cloned() else {
            return Ok(());
        };
        let window_id = window.id;
        let use_trash = window.trash.use_trash;
        if window.trash.confirm {
            if let Some(request) = window.trash_prompt() {
                self.queue_prompt(request);
            }
            return Ok(());
        }
        let hub = &self.hub;
        if let Some(window) = self.registry.get_mut(window_id) {
            let _ = window.remove_entry(&selected.path, use_trash, hub);
        }
        Ok(())
    }

    fn trash_window(&mut self, window_id: u64) {
        let Some(window) = self.registry.get_mut(window_id) else {
            return;
        };
        let Some(selected) = window.selected().cloned() else {
            return;
        };
        let use_trash = window.trash.use_trash;
        if window.trash.confirm {
            if let Some(request) = window.trash_prompt() {
                self.queue_prompt(request);
            }
            return;
        }
        let hub = &self.hub;
        if let Some(window) = self.registry.get_mut(window_id) {
            let _ = window.remove_entry(&selected.path, use_trash, hub);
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
                    app.process_prompts();
                })
                .with_tick(|app: &mut Self, now_ms: u64| {
                    if !app.registry.is_empty() {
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

    /// Next monitor scan or debounce deadline so the host wakes for pending
    /// directory checks and reloads.
    pub fn next_deadline_ms(&self) -> Option<u64> {
        self.registry
            .windows()
            .iter()
            .flat_map(|window| {
                [
                    window.debounce.deadline(),
                    window.monitor.next_deadline_ms(),
                ]
            })
            .flatten()
            .min()
    }

    /// Hash of everything the browser renderers read. The host compares it
    /// between polls so background listing and state changes present without
    /// redrawing an unchanged window.
    pub fn render_fingerprint(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        for window in self.registry.windows() {
            window.id.hash(&mut hasher);
            window.width.to_bits().hash(&mut hasher);
            window.height.to_bits().hash(&mut hasher);
            window.path.hash(&mut hasher);
            window.loading.hash(&mut hasher);
            window.generation.hash(&mut hasher);
            window.error.hash(&mut hasher);
            window.rows.len().hash(&mut hasher);
            window.selection.hash(&mut hasher);
            window.hover_row.hash(&mut hasher);
            window.hover_segment.hash(&mut hasher);
            window
                .hover_control
                .map(BrowserControl::id)
                .hash(&mut hasher);
            window
                .pressed_control
                .map(BrowserControl::id)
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
            window.preview.enabled.hash(&mut hasher);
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
            window.path_bar.is_editing().hash(&mut hasher);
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

    fn pointer_hit(&self, window_id: u64, x: f64, y: f64) -> Option<WidgetId> {
        let window = self.registry.get(window_id)?;
        let layout = crate::render::compute_layout(window);
        layout.hit_map(window).hit(Point::new(x, y))
    }

    fn update_divider_drag(&mut self, window_id: u64, x: f64) {
        let Some(window) = self.registry.get(window_id) else {
            return;
        };
        let body_right = crate::render::window_width(window);
        let asked = (body_right - x - 1.0 - PANED_STRIP).max(0.0);
        let preview_store = &mut self.preview_store;
        let Some(window) = self.registry.get_mut(window_id) else {
            return;
        };
        let outcome =
            crate::preview::divider_drag(asked, &mut window.preview_session, preview_store);
        window.preview_settings = preview_store.settings();
        window.sync_preview_layout();
        window.follow_preview();
        if outcome.folded {
            self.divider_dragging = false;
        }
        // The width is shared state; every other open browser takes the new
        // side-slot size in the same step as the dragged one.
        self.refresh_all();
    }

    fn handle_pointer(&mut self, window_id: u64, kind: PointerKind, x: f64, y: f64) -> bool {
        if self.registry.get(window_id).is_none() {
            return false;
        }
        match kind {
            PointerKind::Motion | PointerKind::Enter => {
                let hit = self.pointer_hit(window_id, x, y);
                let control = hit.and_then(|id| {
                    self.registry
                        .get(window_id)
                        .and_then(|window| Self::control_for_id(window, id.0))
                });
                let row = hit
                    .and_then(|id| (id.0 >= HIT_ROW_BASE).then(|| (id.0 - HIT_ROW_BASE) as usize));
                let segment = hit.and_then(|id| {
                    (HIT_SEGMENT_BASE..=199)
                        .contains(&id.0)
                        .then(|| (id.0 - HIT_SEGMENT_BASE) as usize)
                });
                if let Some(window) = self.registry.get_mut(window_id) {
                    window.hover_control = control;
                    window.hover_row = row;
                    window.hover_segment = segment;
                    window.header_state.hovered = control.map(|value| WidgetId(value.id()));
                }
                if self.divider_dragging {
                    self.update_divider_drag(window_id, x);
                }
                true
            }
            PointerKind::Leave => {
                if let Some(window) = self.registry.get_mut(window_id) {
                    window.hover_control = None;
                    window.hover_row = None;
                    window.hover_segment = None;
                    window.header_state.hovered = None;
                }
                true
            }
            PointerKind::Press(button) if button == POINTER_PRIMARY => {
                let Some(id) = self.pointer_hit(window_id, x, y) else {
                    return false;
                };
                if id.0 == HIT_PREVIEW_DIVIDER {
                    self.divider_dragging = true;
                    self.update_divider_drag(window_id, x);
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
                if id.0 >= HIT_ROW_BASE {
                    let index = (id.0 - HIT_ROW_BASE) as usize;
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
                        let _ = self.activate_row(window_id, index);
                    } else {
                        self.last_row_press = Some((window_id, index, now));
                        if let Some(window) = self.registry.get_mut(window_id) {
                            window.click_row(index);
                        }
                    }
                    return true;
                }
                if id.0 == HIT_COLUMN_HEADER {
                    let key = self.registry.get(window_id).and_then(|window| {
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
                    });
                    if let (Some(key), Some(window)) = (key, self.registry.get_mut(window_id)) {
                        window.sort_by_column(key);
                    }
                    return true;
                }
                if id.0 == HIT_PATH_ENTRY {
                    if let Some(window) = self.registry.get_mut(window_id)
                        && !window.path_bar.is_editing()
                    {
                        window.click_path_tail();
                        window.hover_segment = None;
                    }
                    return true;
                }
                id.0 == HIT_LIST || (HIT_SEGMENT_BASE..=199).contains(&id.0)
            }
            PointerKind::Release(button) if button == POINTER_PRIMARY => {
                if self.divider_dragging {
                    self.update_divider_drag(window_id, x);
                    self.divider_dragging = false;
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
                    return false;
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
                if (HIT_SEGMENT_BASE..=199).contains(&id.0) {
                    let index = (id.0 - HIT_SEGMENT_BASE) as usize;
                    let target = self.registry.get(window_id).and_then(|window| {
                        crate::render::compute_layout(window)
                            .segments
                            .get(index)
                            .map(|segment| segment.target.clone())
                    });
                    if let Some(target) = target {
                        self.click_segment(window_id, &target);
                    }
                    return true;
                }
                true
            }
            PointerKind::Axis { dy, .. } => {
                let target = self.registry.get(window_id).and_then(|window| {
                    let layout = crate::render::compute_layout(window);
                    layout.hit_map(window).scroll_target(Point::new(x, y))
                });
                if target == Some(WidgetId(HIT_LIST)) {
                    if let Some(window) = self.registry.get_mut(window_id) {
                        let moved = window.scroll.scroll_by(dy * WHEEL_STEP);
                        if moved {
                            window.hover_row = None;
                        }
                    }
                    return true;
                }
                false
            }
            PointerKind::Press(_) | PointerKind::Release(_) => false,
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

    /// Handle one key press on a browser window.
    pub fn handle_key(
        &mut self,
        window_id: u64,
        key: Key,
        modifiers: Modifiers,
    ) -> BrowserKeyOutcome {
        let outcome = {
            let hub = &self.hub;
            match self.registry.get_mut(window_id) {
                Some(window) => window.handle_key(key, modifiers, hub),
                None => return BrowserKeyOutcome::None,
            }
        };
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
            BrowserKeyOutcome::Open(action) => {
                let _ = self.launch_action(window_id, action);
                outcome
            }
            other => other.clone(),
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

    pub fn mount_lazy(&mut self) -> Result<(), String> {
        self.state.reload();
        self.preview_store.reload();
        Ok(())
    }

    pub fn unmount_lazy(&mut self) {
        self.close_all_windows();
    }
}

impl WindowApplication for FilesApp {
    fn window_bindings(&self) -> Vec<WindowBinding> {
        let identity = self.env.identity.window_identity();
        self.registry
            .windows()
            .iter()
            .filter(|window| !window.destroyed)
            .map(|window| {
                WindowBinding::new(
                    format!("files-{}", window.id),
                    window.frame.window_spec(identity, WindowAppId::Files),
                )
            })
            .collect()
    }

    fn window_event(&mut self, key: &str, event: &WindowEvent) {
        let Some(id) = key
            .strip_prefix("files-")
            .and_then(|value| value.parse::<u64>().ok())
        else {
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
            }
            WindowEvent::Focus { .. } => {}
            WindowEvent::Key {
                keysym,
                utf8,
                pressed: true,
                modifiers,
                ..
            } => {
                if !modifiers.ctrl
                    && !modifiers.alt
                    && !modifiers.super_key
                    && let Some(text) = utf8.as_deref()
                    && text.chars().count() > 1
                    && text.chars().all(|ch| !ch.is_control())
                    && let Some(window) = self.registry.get_mut(id)
                    && window.path_bar.is_editing()
                {
                    for ch in text.chars() {
                        window.path_bar.input_mut().insert_char(ch);
                    }
                    return;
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
            WindowEvent::Pointer { kind, x, y, .. } => {
                self.handle_pointer(id, *kind, *x, *y);
            }
            WindowEvent::Touch { .. } | WindowEvent::Key { .. } => {}
        }
    }

    fn pointer_cursor(&self, key: &str, x: f64, y: f64) -> CursorRole {
        if self.divider_dragging {
            return CursorRole::EwResize;
        }
        let Some(id) = key
            .strip_prefix("files-")
            .and_then(|value| value.parse::<u64>().ok())
        else {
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
        let Some(id) = key
            .strip_prefix("files-")
            .and_then(|value| value.parse::<u64>().ok())
        else {
            return Err(format!("bad files window key '{key}'"));
        };
        let Some(window) = self.registry.get(id) else {
            return Err(format!("files window '{key}' is not open"));
        };
        crate::render::render_browser_surface(window, scale).map_err(|error| error.to_string())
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

    #[derive(Default)]
    struct FakePresenter {
        next: u32,
        created: Vec<WindowSpec>,
        destroyed: Vec<WindowId>,
        presented: Vec<(WindowId, u32, u32)>,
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
    }

    fn pointer(window: WindowId, kind: PointerKind, x: f64, y: f64) -> WindowEvent {
        WindowEvent::Pointer {
            window,
            kind,
            source: tinshell_app::InputSource::Pointer,
            x,
            y,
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
        let mut service = app.service().unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && target.exists() {
            let _ = service.poll(Some(Duration::from_millis(10))).unwrap();
        }
        assert!(!target.exists(), "prompt answer was never applied");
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
        assert!(app.handle_pointer(id, PointerKind::Axis { dx: 0.0, dy: 1.0 }, x, y));
        let window = app.registry.get(id).unwrap();
        assert!((window.scroll.offset - WHEEL_STEP).abs() < f64::EPSILON);
        assert_eq!(window.hover_row, None);
        assert!(app.handle_pointer(id, PointerKind::Axis { dx: 0.0, dy: -1.0 }, x, y));
        assert_eq!(app.registry.get(id).unwrap().scroll.offset, 0.0);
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
}
