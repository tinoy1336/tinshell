//! Files app state, window registry, lazily started listing results and
//! promptd completion.

use std::time::{Duration, Instant};

use cairo::ImageSurface;
use tinshell_app::{
    AppEnv, AppError, CommandRegistry, ConfigApp, WindowApplication, WindowBinding, WindowEvent,
    register_config_commands,
};
use tinshell_config::ConfigStore;
use tinshell_ui::input::{Key, Modifiers};
use tinshell_window::WindowAppId;

use crate::actions::{
    ProcessRunner, PromptRequest, RowAction, SystemRunner, confirm_accepted, launch_row_action,
    prompt_input, router_path,
};
use crate::browser::{
    BrowserControl, BrowserKeyOutcome, BrowserOptions, BrowserRegistry, BrowserWindow,
    ControlOutcome, TrashConfig,
};
use crate::commands;
use crate::config;
use crate::fs::{SortPolicy, absolute_path};
use crate::listing::ListingHub;
use crate::preview::{PreviewSettings, PreviewStore};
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
    pub registry: BrowserRegistry,
    pub hub: ListingHub,
    pub pending_prompts: Vec<PendingPrompt>,
    pub runner: Box<dyn ProcessRunner>,
    next_prompt_id: u64,
    unload_requested: bool,
}

impl FilesApp {
    pub fn mount(env: AppEnv, args: &[String]) -> Result<Self, AppError> {
        let mut config = config::open(&env.paths);
        let mut state = FilesState::for_paths(&env.paths);
        migrate_legacy_view_keys(&mut config, &mut state);
        let preview_store = PreviewStore::for_paths(&env.paths);
        let mut app = Self {
            env,
            config,
            state,
            preview_store,
            registry: BrowserRegistry::new(),
            hub: ListingHub::new(),
            pending_prompts: Vec::new(),
            runner: Box::<SystemRunner>::default(),
            next_prompt_id: 1,
            unload_requested: false,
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
    }

    /// Apply config, state and preview settings to every open window.
    pub fn refresh_all(&mut self) {
        let policy = SortPolicy::from_store(&self.config);
        let show_hidden = self.show_hidden();
        let preview_settings = self.preview_store.settings();
        let trash = TrashConfig::from_store(&self.config);
        for window in self.registry.windows_mut() {
            window.sync_live(policy, show_hidden, preview_settings, trash);
        }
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
        let Some(window_id) = Some(request.window_id()) else {
            return Ok(());
        };
        match result {
            Err(_) => {
                if let Some(window) = self.registry.get_mut(window_id) {
                    window.set_error(Some(request.failure_message()));
                }
                Ok(())
            }
            Ok(result) => {
                match request {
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
                }
                Ok(())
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
            WindowEvent::Pointer { .. } | WindowEvent::Touch { .. } | WindowEvent::Key { .. } => {}
        }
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
