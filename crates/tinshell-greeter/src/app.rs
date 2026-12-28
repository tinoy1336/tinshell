//! Greeter app entry: config, run mode, card state, strip backend and command
//! dispatch.

use cairo::ImageSurface;
use std::collections::BTreeMap;
use std::path::PathBuf;

use tinshell_app::event::OutputChange;
use tinshell_app::{
    AppEnv, AppError, CommandRegistry, ConfigApp, OutputEvent, PointerKind, Service, ServiceError,
    ServiceHooks, TouchPhase, WindowApplication, WindowBinding, WindowEvent,
};
use tinshell_config::ConfigStore;
use tinshell_dock::DockConfig;
use tinshell_draw::Point;
use tinshell_services::auth::{Authenticator, PamAuthenticator};
use tinshell_services::greetd::{GreetdClient, GreeterTransport};
use tinshell_ui::{Key, Modifiers, UiError};

use crate::auth::{AuthOutcome, LoginFlow, submit_lock_card};
use crate::clock::clock_strings;
use crate::commands;
use crate::config::{self, GreeterSettings};
use crate::lock::{LockController, LockEffect, LockSurfacePlan};
use crate::login::{CardAction, CardFocus, LoginCardState};
use crate::mode::RunMode;
use crate::render::{
    CardScene, ScreenScene, StripRenderScene, layout_for_screen, render_screen_png,
};
use crate::sessions::{SessionEntry, load_sessions};
use crate::state::{read_last_user, write_last_user};
use crate::strip::StripHost;
use crate::theme::GreeterPalette;
use crate::wallpaper::{self, WallpaperSource};
use crate::window::{
    greeter_app_id, lock_window_spec, login_window_spec_with_blur, preview_window_spec,
};

/// One lock attempt running on a worker thread.
struct PendingLockAuth {
    window: String,
    rx: std::sync::mpsc::Receiver<tinshell_services::pam::PamReport>,
}

/// Window key used by the single login card and as the lock fallback.
pub const PRIMARY_WINDOW_KEY: &str = "greeter-0";

/// One greeter process: config, run mode, card state, strip backend and lock
/// lifecycle.
pub struct GreeterApp {
    pub env: AppEnv,
    pub config: ConfigStore,
    pub settings: GreeterSettings,
    pub mode: RunMode,
    pub palette: GreeterPalette,
    pub dock_config: Option<ConfigStore>,
    /// One shared card store for login (one entry) and lock (one per output).
    pub cards: BTreeMap<String, LoginCardState>,
    pub card_template: LoginCardState,
    pub wallpapers: BTreeMap<String, Option<WallpaperSource>>,
    pub lock_surface_plans: BTreeMap<String, LockSurfacePlan>,
    #[cfg(test)]
    pub(crate) lock_render_failures: BTreeMap<String, String>,
    pub strip: StripHost,
    pub auth_flow: LoginFlow,
    pub lock: LockController,
    pub last_auth_outcome: Option<AuthOutcome>,
    pub handoff_requested: bool,
    pub quit_requested: bool,
    pub clock_time: String,
    pub clock_date: String,
    clock_epoch_sec: i64,
    clock_mono_ms: Option<u64>,
    clock_next_deadline_ms: Option<u64>,
    pub now_ms: u64,
    pub screen_size: (f64, f64),
    pub outputs: Vec<String>,
    pub window_sizes: BTreeMap<String, (f64, f64)>,
    pub render_generation: u64,
    pub default_wallpaper_path: PathBuf,
    auth_wake: Option<tinshell_app::RuntimeWake>,
    pending_lock_auth: Option<PendingLockAuth>,
}

impl GreeterApp {
    pub fn mount(env: AppEnv, mode: RunMode, args: &[String]) -> Result<Self, AppError> {
        let sessions = if mode.is_lock() {
            Vec::new()
        } else {
            load_sessions()
        };
        Self::mount_with_sessions(env, mode, args, sessions)
    }

    /// Mount with an explicit session list for tests and preview drivers.
    pub fn mount_with_sessions(
        env: AppEnv,
        mode: RunMode,
        args: &[String],
        sessions: Vec<SessionEntry>,
    ) -> Result<Self, AppError> {
        if !args.is_empty() {
            return Err(AppError::Config(format!(
                "greeter accepts no startup arguments: {}",
                args.join(" ")
            )));
        }
        let config = config::open(&env.paths);
        let settings = GreeterSettings::from_store(&config);
        let dock_config = config::dock_config_view(&env.paths);
        let palette = dock_config
            .as_ref()
            .map(|store| GreeterPalette::from_dock_config(&DockConfig::from_store(store)))
            .unwrap_or_else(GreeterPalette::mirrored_defaults);
        let last_user = if mode.is_lock() {
            String::new()
        } else {
            read_last_user(&env.paths)
        };
        let mut card =
            LoginCardState::from_settings(&settings, mode.is_lock(), &last_user, sessions);
        card.apply_settings(&settings);
        let strip_config = dock_config
            .as_ref()
            .map(DockConfig::from_store)
            .unwrap_or_default();
        let screen_size = if mode.is_preview() {
            (
                crate::preview::PREVIEW_WIDTH,
                crate::preview::PREVIEW_HEIGHT,
            )
        } else {
            (1440.0, 900.0)
        };
        let strip = StripHost::new(
            &env,
            mode,
            strip_config,
            &settings.dock_applets,
            settings.dock_margin_bottom,
            screen_size,
        );
        let env_greeter_dir = env.paths.greeter_dir.clone();
        let clock_wall_ms = crate::clock::now_epoch_millis();
        let clock_epoch_sec = clock_wall_ms.div_euclid(1000);
        let (clock_time, clock_date) = clock_strings(
            clock_epoch_sec,
            &settings.time_format,
            &settings.date_format,
        );
        let mut app = Self {
            env,
            config,
            settings,
            mode,
            palette,
            dock_config,
            cards: BTreeMap::new(),
            card_template: card.clone(),
            wallpapers: BTreeMap::new(),
            lock_surface_plans: BTreeMap::new(),
            #[cfg(test)]
            lock_render_failures: BTreeMap::new(),
            strip,
            auth_flow: LoginFlow::new(),
            lock: LockController::new(),
            last_auth_outcome: None,
            handoff_requested: false,
            quit_requested: false,
            clock_time,
            clock_date,
            clock_epoch_sec,
            clock_mono_ms: None,
            clock_next_deadline_ms: None,
            now_ms: 0,
            screen_size,
            outputs: Vec::new(),
            window_sizes: BTreeMap::new(),
            render_generation: 0,
            default_wallpaper_path: wallpaper::default_wallpaper_path(&env_greeter_dir),
            auth_wake: None,
            pending_lock_auth: None,
        };
        app.cards
            .insert(PRIMARY_WINDOW_KEY.to_string(), app.card_template.clone());
        let user = wallpaper_user(&app.card_template);
        app.refresh_wallpaper_for_user(&user);
        Ok(app)
    }

    pub fn register_commands(&mut self) -> CommandRegistry<Self> {
        let mut registry = CommandRegistry::new("greeter");
        commands::register(&mut registry);
        registry
    }

    /// Wrap the app in the shared service loop with its poll hooks.
    pub fn service(mut self) -> Result<Service<Self>, ServiceError> {
        if self.mode == RunMode::Lock {
            let _ = self.prepare_lock_wallpaper();
        }
        self.warm_wallpaper_images();
        let registry = self.register_commands();
        let mut service = Service::new(self, registry)?;
        service.set_hooks(Self::host_hooks());
        Ok(service)
    }

    /// Pre-decode the active and fallback wallpapers before the compositor
    /// lock request waits for the first frame.
    fn warm_wallpaper_images(&self) {
        if let Some(source) = self.wallpaper_for_card(self.status_card()) {
            let _ = crate::image_cache::load_still(&source.path);
        }
        let _ = crate::image_cache::load_still(&self.default_wallpaper_path);
    }

    pub fn set_auth_wake(&mut self, wake: tinshell_app::RuntimeWake) {
        self.auth_wake = Some(wake);
    }

    fn bump_generation(&mut self) {
        self.render_generation = self.render_generation.wrapping_add(1);
    }

    pub fn host_hooks() -> ServiceHooks<Self> {
        ServiceHooks::new()
            .with_deadline(|app: &Self| app.next_deadline_ms())
            .with_tick(|app, now_ms| {
                app.now_ms = now_ms;
                app.poll_pending_lock_auth();
                let clock_changed = app.tick_clock(now_ms);
                let strip_changed = app.advance_strip(now_ms);
                if clock_changed || strip_changed {
                    app.bump_generation();
                }
            })
    }

    /// Advance the shared strip engine, live models and panel timelines.
    pub fn advance_strip(&mut self, now_ms: u64) -> bool {
        if let Some(value) = self.dock_config.as_ref().map(|store| store.config()) {
            let config = DockConfig::from_value(value);
            self.strip.set_config(config, now_ms);
        }
        self.strip.tick(now_ms)
    }

    /// Poll the strip backend without advancing animation timers.
    pub fn refresh_local_strip(&mut self, now_ms: u64) -> bool {
        self.strip.poll(now_ms)
    }

    /// Next strip animation, media progress or clock tick deadline.
    pub fn next_strip_deadline_ms(&self) -> Option<u64> {
        self.strip.next_deadline_ms()
    }

    pub fn next_deadline_ms(&self) -> Option<u64> {
        let caret = self
            .cards
            .values()
            .filter_map(|card| card.caret_deadline_ms(self.now_ms))
            .min();
        [
            self.next_strip_deadline_ms(),
            self.clock_next_deadline_ms,
            caret,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    pub fn dock_config(&self) -> Option<ConfigStore> {
        config::dock_config_view(&self.env.paths)
    }

    pub fn product_label(&self) -> &'static str {
        self.mode.product_label()
    }

    pub fn set_screen_size(&mut self, width: f64, height: f64) {
        if width > 0.0 && height > 0.0 {
            self.screen_size = (width, height);
        }
    }

    pub fn set_outputs(&mut self, outputs: Vec<String>) {
        self.outputs = outputs;
    }

    fn refresh_wallpaper_for_user(&mut self, user: &str) {
        let source = wallpaper::resolve_wallpaper(&self.env.paths.greeter_dir, Some(user));
        let changed = self.wallpapers.get(user) != Some(&source);
        self.wallpapers.insert(user.to_string(), source);
        if changed {
            self.render_generation = self.render_generation.wrapping_add(1);
        }
    }

    fn wallpaper_for_card(&self, card: &LoginCardState) -> Option<&WallpaperSource> {
        let user = wallpaper_user(card);
        self.wallpapers
            .get(&user)
            .and_then(|source| source.as_ref())
    }

    /// Query awww before locking, publish the live image into the active
    /// user's keyed wallpaper and paint the shared backdrop.
    pub fn prepare_lock_wallpaper(&mut self) -> Option<PathBuf> {
        let source = wallpaper::query_awww_wallpaper();
        self.apply_lock_wallpaper(source)
    }

    /// Apply a queried wallpaper path through an injected runner for tests.
    pub fn prepare_lock_wallpaper_with(
        &mut self,
        runner: &mut dyn FnMut(&[&str]) -> Option<String>,
    ) -> Option<PathBuf> {
        let source = wallpaper::query_awww_wallpaper_with(runner);
        self.apply_lock_wallpaper(source)
    }

    fn apply_lock_wallpaper(&mut self, source: Option<String>) -> Option<PathBuf> {
        if self.mode != RunMode::Lock {
            return None;
        }
        let user = wallpaper_user(self.card_for_window(PRIMARY_WINDOW_KEY));
        let queried = source.map(PathBuf::from);
        let mut published = None;
        if let Some(source) = queried.as_ref()
            && source.is_file()
            && let Ok(path) =
                wallpaper::publish_user_wallpaper(&self.env.paths.greeter_dir, &user, source, None)
        {
            published = Some(path);
        }
        self.refresh_wallpaper_for_user(&user);
        self.bump_generation();
        published.or_else(|| {
            self.wallpapers
                .get(&user)
                .and_then(|source| source.as_ref())
                .map(|source| source.path.clone())
        })
    }

    pub fn sync_clock(&mut self) {
        let wall_ms = crate::clock::now_epoch_millis();
        if self.apply_clock_wall(wall_ms) {
            self.bump_generation();
        }
        if let Some(now_ms) = self.clock_mono_ms {
            self.clock_next_deadline_ms =
                Some(now_ms.saturating_add(crate::clock::millis_until_next_second(wall_ms)));
        }
    }

    /// Refresh clock strings from a wall-clock millisecond sample and realign
    /// the next tick to the next wall-clock second.
    pub fn tick_clock_at(&mut self, wall_ms: i64, now_ms: u64) -> bool {
        self.clock_mono_ms = Some(now_ms);
        let due = self
            .clock_next_deadline_ms
            .is_none_or(|deadline| now_ms >= deadline);
        let sec = wall_ms.div_euclid(1000);
        if !due && sec == self.clock_epoch_sec {
            return false;
        }
        let changed = self.apply_clock_wall(wall_ms);
        self.clock_next_deadline_ms =
            Some(now_ms.saturating_add(crate::clock::millis_until_next_second(wall_ms)));
        changed
    }

    pub fn tick_clock(&mut self, now_ms: u64) -> bool {
        let wall_ms = crate::clock::now_epoch_millis();
        self.tick_clock_at(wall_ms, now_ms)
    }

    fn apply_clock_wall(&mut self, wall_ms: i64) -> bool {
        let epoch_sec = wall_ms.div_euclid(1000);
        let (time, date) = clock_strings(
            epoch_sec,
            &self.settings.time_format,
            &self.settings.date_format,
        );
        self.clock_epoch_sec = epoch_sec;
        let changed = time != self.clock_time || date != self.clock_date;
        self.clock_time = time;
        self.clock_date = date;
        changed
    }

    /// Window descriptors for the active mode.
    pub fn window_specs(&self) -> Vec<tinshell_window::WindowSpec> {
        let identity = self.env.identity.window_identity();
        match self.mode {
            RunMode::Login => vec![login_window_spec_with_blur(
                identity,
                self.strip.engine.blur_region(),
            )],
            RunMode::Lock => {
                let count = self.outputs.len().max(1);
                (0..count)
                    .map(|_| lock_window_spec(identity, Vec::new()))
                    .collect()
            }
            RunMode::PreviewLogin | RunMode::PreviewLock => vec![preview_window_spec(
                identity,
                self.screen_size.0,
                self.screen_size.1,
            )],
        }
    }

    /// Render the current screen into a Cairo surface at `scale`.
    pub fn render_surface(&self, scale: f64) -> Result<ImageSurface, UiError> {
        let scene = self.screen_scene();
        crate::render::render_screen_surface(&scene, scale)
    }

    /// Render the current screen into PNG bytes at `scale`.
    pub fn render_png(&self, scale: f64) -> Result<Vec<u8>, UiError> {
        let scene = self.screen_scene();
        render_screen_png(&scene, scale)
    }

    fn screen_scene(&self) -> ScreenScene<'_> {
        self.screen_scene_for(self.screen_size.0, self.screen_size.1)
    }

    fn screen_scene_for(&self, width: f64, height: f64) -> ScreenScene<'_> {
        self.screen_scene_with(self.status_card(), width, height)
    }

    fn screen_scene_with<'a>(
        &'a self,
        card: &'a LoginCardState,
        width: f64,
        height: f64,
    ) -> ScreenScene<'a> {
        let strip = if self.strip.engine.row.applets().is_empty() {
            None
        } else {
            Some(StripRenderScene {
                engine: &self.strip.engine,
            })
        };
        let wallpaper = self.wallpaper_for_card(card);
        ScreenScene {
            card: CardScene {
                state: card,
                settings: &self.settings,
                palette: &self.palette,
                clock_time: self.clock_time.clone(),
                clock_date: self.clock_date.clone(),
                focus: card.focus,
                hovered: card.hovered,
                password_visible: card.password_visible(),
                unlocking: 0.0,
                caret_opacity: card.caret_opacity(self.now_ms),
            },
            width,
            height,
            wallpaper_path: wallpaper.map(|source| source.path.as_path()),
            wallpaper_fit: wallpaper.map(|source| source.fit).unwrap_or_default(),
            fallback_wallpaper_path: Some(self.default_wallpaper_path.as_path()),
            strip,
        }
    }

    fn ensure_card(&mut self, key: &str) {
        if !self.cards.contains_key(key) {
            let template = self.card_template.clone();
            let user = wallpaper_user(&template);
            self.refresh_wallpaper_for_user(&user);
            self.cards.insert(key.to_string(), template);
        }
    }

    fn card_mut_for_key(&mut self, key: &str) -> &mut LoginCardState {
        self.ensure_card(key);
        self.cards.get_mut(key).expect("card exists after ensure")
    }

    pub fn card_for_window(&self, key: &str) -> &LoginCardState {
        self.cards.get(key).unwrap_or(&self.card_template)
    }

    pub fn status_card(&self) -> &LoginCardState {
        self.cards
            .get(PRIMARY_WINDOW_KEY)
            .or_else(|| self.cards.values().next())
            .unwrap_or(&self.card_template)
    }

    fn window_size_for(&self, key: &str) -> (f64, f64) {
        self.window_sizes
            .get(key)
            .copied()
            .unwrap_or(self.screen_size)
    }

    pub fn card_layout_for_key(&self, key: &str) -> crate::render::CardLayout {
        let card = self.card_for_window(key);
        let scene = self.screen_scene_with(card, 0.0, 0.0);
        let (width, height) = self.window_size_for(key);
        layout_for_screen(&scene.card, width, height)
    }

    pub fn card_layout(&self) -> crate::render::CardLayout {
        let scene = self.screen_scene();
        layout_for_screen(&scene.card, self.screen_size.0, self.screen_size.1)
    }

    /// Route one key event to a window's card and refresh username wallpaper.
    pub fn route_key_for(
        &mut self,
        window: &str,
        key: Key,
        modifiers: &Modifiers,
        caps_lock: bool,
    ) -> CardAction {
        let settings = self.settings.clone();
        let now = self.now_ms;
        let user_changed;
        let action = {
            let card = self.card_mut_for_key(window);
            let before = card.user.text().to_string();
            let action = card.handle_key(key, modifiers, caps_lock, &settings);
            card.touch_caret(now);
            user_changed = card.user.text() != before;
            action
        };
        if user_changed {
            let user = wallpaper_user(self.card_for_window(window));
            self.refresh_wallpaper_for_user(&user);
        }
        self.bump_generation();
        action
    }

    /// Route one pointer click through one window's card layout.
    pub fn route_click_for(&mut self, window: &str, point: Point) -> CardAction {
        let layout = self.card_layout_for_key(window);
        let now = self.now_ms;
        let card = self.card_mut_for_key(window);
        let action = card.click(point, &layout);
        card.touch_caret(now);
        if action != CardAction::None {
            self.bump_generation();
        }
        action
    }

    pub fn pointer_press_field_for(&mut self, window: &str, point: Point) -> bool {
        let layout = self.card_layout_for_key(window);
        let now = self.now_ms;
        let card = self.card_mut_for_key(window);
        let pressed = card.pointer_press_field(point, &layout);
        if pressed {
            card.touch_caret(now);
            self.bump_generation();
        }
        pressed
    }

    pub fn pointer_drag_field_for(&mut self, window: &str, point: Point) -> bool {
        let layout = self.card_layout_for_key(window);
        let now = self.now_ms;
        let card = self.card_mut_for_key(window);
        let dragged = card.pointer_drag_field(point, &layout);
        if dragged {
            card.touch_caret(now);
            self.bump_generation();
        }
        dragged
    }

    pub fn pointer_release_field_for(&mut self, window: &str) -> bool {
        let released = self.card_mut_for_key(window).pointer_release_field();
        if released {
            self.bump_generation();
        }
        released
    }

    /// Route pointer motion for hover state.
    pub fn route_pointer_move_for(&mut self, window: &str, point: Point) {
        let layout = self.card_layout_for_key(window);
        let hovered_before = self.card_for_window(window).hovered;
        self.card_mut_for_key(window).pointer_move(point, &layout);
        if self.card_for_window(window).hovered != hovered_before {
            self.bump_generation();
        }
    }

    pub fn route_pointer_leave_for(&mut self, window: &str) {
        let card = self.card_mut_for_key(window);
        let changed = card.pointer_release_field() || card.hovered.is_some();
        card.pointer_leave();
        if changed {
            self.bump_generation();
        }
    }

    fn sync_strip_window(&mut self, window: &str) -> u64 {
        let (width, height) = self.window_size_for(window);
        let now = self.strip.now_ms();
        self.strip.set_screen_size(width, height, now);
        now
    }

    pub fn strip_pointer_enter_for(&mut self, window: &str, point: Point) -> bool {
        let now = self.sync_strip_window(window);
        let changed = self.strip.pointer_enter(point.x, point.y, now);
        if changed {
            self.bump_generation();
        }
        changed
    }

    pub fn strip_pointer_move_for(&mut self, window: &str, point: Point) -> bool {
        let now = self.sync_strip_window(window);
        let changed = self.strip.pointer_move(point.x, point.y, now);
        if changed {
            self.bump_generation();
        }
        changed
    }

    pub fn strip_pointer_press_for(
        &mut self,
        window: &str,
        point: Point,
        from_touch: bool,
    ) -> bool {
        let now = self.sync_strip_window(window);
        let changed = self.strip.pointer_press(point.x, point.y, from_touch, now);
        if changed {
            self.bump_generation();
        }
        changed
    }

    pub fn strip_pointer_release_for(&mut self, window: &str, point: Point) -> bool {
        let now = self.sync_strip_window(window);
        let changed = self.strip.pointer_release(point.x, point.y, now);
        if changed {
            self.bump_generation();
        }
        changed
    }

    pub fn strip_pointer_leave(&mut self) {
        let now = self.strip.now_ms();
        self.strip.pointer_leave(now);
        self.bump_generation();
    }

    pub fn strip_pointer_cancel(&mut self) {
        let now = self.strip.now_ms();
        self.strip.pointer_cancel(now);
        self.bump_generation();
    }

    /// Handle one key event end to end, submitting when the card requests it.
    pub fn handle_key_event_for(
        &mut self,
        window: &str,
        key: Key,
        modifiers: &Modifiers,
        caps_lock: bool,
    ) -> CardAction {
        let action = self.route_key_for(window, key, modifiers, caps_lock);
        if action == CardAction::Submit {
            self.submit_current_for(window);
        }
        action
    }

    /// Handle one pointer click end to end, submitting when the card requests
    /// it.
    pub fn handle_click_event_for(&mut self, window: &str, point: Point) -> CardAction {
        let action = self.route_click_for(window, point);
        if action == CardAction::Submit {
            self.submit_current_for(window);
        }
        action
    }

    /// Submit a window's card using the active mode's backend.
    pub fn submit_current_for(&mut self, window: &str) {
        match self.mode {
            RunMode::PreviewLogin | RunMode::PreviewLock => {
                let _ = self.submit_preview_for(window);
            }
            RunMode::Lock => {
                let _ = self.begin_lock_auth_for(window, Box::new(PamAuthenticator::lock()));
            }
            RunMode::Login => match GreetdClient::from_env() {
                Ok(mut client) => {
                    let _ = self.submit_login_for(window, &mut client);
                }
                Err(error) => {
                    let card = self.card_mut_for_key(window);
                    card.set_busy(false);
                    card.set_status_detail(
                        "Login backend unavailable",
                        crate::login::StatusKind::Error,
                        Some(error.to_string()),
                    );
                    self.last_auth_outcome = Some(AuthOutcome::TransportError {
                        message: error.to_string(),
                    });
                    self.bump_generation();
                }
            },
        }
    }

    /// Submit a preview card; no greetd, PAM or session start runs.
    pub fn submit_preview_for(&mut self, window: &str) -> Option<String> {
        let card = self.card_mut_for_key(window);
        let submission = card.submit()?;
        let message = crate::preview::preview_submit_message(&submission);
        card.preview_submission_message(&submission);
        self.bump_generation();
        Some(message)
    }

    /// Submit one window's login attempt through a greetd transport.
    pub fn submit_login_for<T: GreeterTransport>(
        &mut self,
        window: &str,
        transport: &mut T,
    ) -> Option<AuthOutcome> {
        if self.mode.is_lock() {
            return None;
        }
        self.ensure_card(window);
        let submission = self.cards.get_mut(window)?.submit()?;
        if self.mode.is_preview() {
            let message = crate::preview::preview_submit_message(&submission);
            let card = self.cards.get_mut(window)?;
            card.preview_submission_message(&submission);
            return Some(AuthOutcome::Cancelled { text: message });
        }
        let _ = write_last_user(&self.env.paths, &submission.user);
        let outcome;
        let mut refresh_user = None;
        let mut started = false;
        {
            let card = self.cards.get_mut(window)?;
            card.last_user = submission.user.clone();
            let user = wallpaper_user(card);
            outcome = self.auth_flow.submit(card, &submission, transport);
            match &outcome {
                AuthOutcome::SessionStarted { .. } => {
                    card.set_status("Logging in...", crate::login::StatusKind::Info);
                    started = true;
                }
                AuthOutcome::AuthFailed(_)
                | AuthOutcome::Cancelled { .. }
                | AuthOutcome::TransportError { .. } => {
                    refresh_user = Some(user);
                }
                _ => {}
            }
        }
        if started {
            self.handoff_requested = true;
        }
        if let Some(user) = refresh_user {
            self.refresh_wallpaper_for_user(&user);
        }
        self.last_auth_outcome = Some(outcome.clone());
        self.bump_generation();
        Some(outcome)
    }

    /// Submit one window's lock attempt through the supplied authenticator.
    pub fn submit_lock_for(
        &mut self,
        window: &str,
        auth: &mut dyn Authenticator,
    ) -> Option<AuthOutcome> {
        self.ensure_card(window);
        let outcome = {
            let card = self
                .cards
                .get_mut(window)
                .expect("card exists after ensure");
            submit_lock_card(card, auth)?
        };
        if outcome == AuthOutcome::Unlocked {
            let _ = self.lock.on_unlocked();
        }
        self.last_auth_outcome = Some(outcome.clone());
        self.bump_generation();
        Some(outcome)
    }

    /// Start one lock authentication attempt on a worker thread. The card
    /// enters busy mode immediately; the result applies on the UI thread when
    /// the worker wakes the loop or a later tick polls the channel.
    pub fn begin_lock_auth_for(
        &mut self,
        window: &str,
        auth: Box<dyn Authenticator + Send>,
    ) -> bool {
        if self.mode != RunMode::Lock {
            return false;
        }
        self.ensure_card(window);
        let (username, password) = {
            let Some(card) = self.cards.get_mut(window) else {
                return false;
            };
            let Some(submission) = card.submit() else {
                self.bump_generation();
                return false;
            };
            let username = if submission.user.trim().is_empty() {
                crate::login::owner_user_name()
            } else {
                submission.user
            };
            (username, submission.password)
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let wake = self.auth_wake.clone();
        let spawned = std::thread::Builder::new()
            .name("lock-pam-auth".to_string())
            .spawn(move || {
                let mut auth = auth;
                let report = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    auth.authenticate(&username, &password)
                }))
                .unwrap_or_else(|_| tinshell_services::pam::PamReport {
                    outcome: tinshell_services::pam::PamOutcome::SystemError,
                    code: 4,
                    message: "authentication worker panicked".to_string(),
                });
                let _ = tx.send(report);
                if let Some(wake) = wake {
                    wake.wake();
                }
            });
        if spawned.is_err() {
            if let Some(card) = self.cards.get_mut(window) {
                card.set_busy(false);
                card.set_status_detail(
                    "Authentication unavailable",
                    crate::login::StatusKind::Error,
                    Some("auth worker failed to start".to_string()),
                );
            }
            self.last_auth_outcome = Some(AuthOutcome::TransportError {
                message: "auth worker failed to start".to_string(),
            });
            self.bump_generation();
            return false;
        }
        self.pending_lock_auth = Some(PendingLockAuth {
            window: window.to_string(),
            rx,
        });
        self.bump_generation();
        true
    }

    /// Apply a finished worker authentication report on the UI thread.
    pub fn poll_pending_lock_auth(&mut self) {
        let Some(pending) = self.pending_lock_auth.take() else {
            return;
        };
        match pending.rx.try_recv() {
            Ok(report) => self.apply_lock_report(&pending.window, report),
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                self.pending_lock_auth = Some(pending);
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                let report = tinshell_services::pam::PamReport {
                    outcome: tinshell_services::pam::PamOutcome::SystemError,
                    code: 4,
                    message: "authentication worker stopped".to_string(),
                };
                self.apply_lock_report(&pending.window, report);
            }
        }
    }

    fn apply_lock_report(&mut self, window: &str, report: tinshell_services::pam::PamReport) {
        let outcome = if report.outcome.is_success() {
            AuthOutcome::Unlocked
        } else {
            let failure = crate::auth_failure::describe_pam_report(&report, true);
            let now = self.now_ms;
            {
                let card = self.card_mut_for_key(window);
                card.set_busy(false);
                card.auth_failed(&failure.text, failure.detail.as_deref());
                card.touch_caret(now);
            }
            AuthOutcome::AuthFailed(failure)
        };
        if outcome == AuthOutcome::Unlocked {
            eprintln!("[greeter] lock authenticated; unlocking session");
            let _ = self.lock.on_unlocked();
        } else if let AuthOutcome::AuthFailed(_) = &outcome {
            eprintln!("[greeter] lock authentication failed");
        }
        self.last_auth_outcome = Some(outcome);
        self.bump_generation();
    }

    /// Consume the deferred quit request after the unlock round-trip.
    pub fn take_deferred_quit(&mut self) -> bool {
        self.lock.take_deferred_quit()
    }

    pub fn unlock_effect(&self) -> LockEffect {
        if self.lock.is_unlocked() {
            LockEffect::DeferQuit
        } else {
            LockEffect::None
        }
    }

    /// Consume a pending production handoff request.
    pub fn take_handoff_request(&mut self) -> bool {
        std::mem::take(&mut self.handoff_requested)
    }

    /// Spawn the deployed handoff script. Only production login success calls
    /// this.
    pub fn spawn_handoff(&self) -> std::io::Result<()> {
        std::process::Command::new(crate::deploy::HANDOFF_SCRIPT_PATH)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(|_| ())
    }

    pub fn greeter_app_id(&self) -> String {
        greeter_app_id(self.env.identity.window_identity())
    }

    /// Current focus target, kept for diagnostics and tests.
    pub fn focus(&self) -> CardFocus {
        self.status_card().focus
    }
}

/// Username whose wallpaper backs a card: the active session owner in lock
/// mode, otherwise the username currently entered in the login box.
fn wallpaper_user(card: &LoginCardState) -> String {
    let entered = card.user.text().trim();
    if card.lock_mode {
        if !entered.is_empty() {
            return entered.to_string();
        }
        return crate::login::owner_user_name();
    }
    if !entered.is_empty() {
        return entered.to_string();
    }
    if !card.last_user.is_empty() {
        return card.last_user.clone();
    }
    card.default_user.trim().to_string()
}

fn output_name(id: u32) -> String {
    format!("output-{id:04}")
}

fn lock_window_key(name: &str, index: usize) -> String {
    match name
        .strip_prefix("output-")
        .and_then(|suffix| suffix.parse::<u32>().ok())
    {
        Some(id) => format!("greeter-{}", id.saturating_sub(1)),
        None => format!("greeter-{index}"),
    }
}

impl WindowApplication for GreeterApp {
    fn output_event(&mut self, event: &OutputEvent) {
        let name = output_name(event.output.id.0);
        if event.change == OutputChange::Removed {
            self.outputs.retain(|candidate| candidate != &name);
            if let Some(key) = name.strip_prefix("output-").and_then(|suffix| {
                suffix
                    .parse::<u32>()
                    .ok()
                    .map(|id| format!("greeter-{}", id.saturating_sub(1)))
            }) {
                self.window_sizes.remove(&key);
                self.cards.remove(&key);
                self.lock_surface_plans.remove(&key);
            }
            return;
        }
        if !self.outputs.contains(&name) {
            self.outputs.push(name);
            self.outputs.sort();
        }
    }

    fn window_bindings(&self) -> Vec<WindowBinding> {
        self.window_specs()
            .into_iter()
            .enumerate()
            .map(|(index, spec)| {
                let key = if self.mode.is_lock() {
                    self.outputs
                        .get(index)
                        .map(|name| lock_window_key(name, index))
                        .unwrap_or_else(|| format!("greeter-{index}"))
                } else {
                    format!("greeter-{index}")
                };
                WindowBinding::new(key, spec)
            })
            .collect()
    }

    fn window_content_generation(&self, _key: &str) -> u64 {
        self.render_generation
    }

    fn pointer_cursor(&self, key: &str, x: f64, y: f64) -> tinshell_ui::CursorRole {
        let layout = self.card_layout_for_key(key);
        let card = self.card_for_window(key);
        crate::render::hit_map(&layout, card).cursor_at(tinshell_draw::Point::new(x, y))
    }

    fn window_event(&mut self, key: &str, event: &WindowEvent) {
        if !matches!(event, WindowEvent::Configure { .. })
            && let Some(size) = self.window_sizes.get(key)
        {
            self.screen_size = *size;
        }
        match event {
            WindowEvent::Configure { width, height, .. } => {
                self.handle_configure_window_event(key, *width, *height)
            }
            WindowEvent::Close(_) => {
                if self.mode.is_lock() {
                    eprintln!("[greeter] session lock closed by compositor");
                    let _ = self.lock.on_lock_failed("session lock finished");
                }
                self.quit_requested = true;
            }
            WindowEvent::Focus { .. } => {}
            WindowEvent::Pointer { kind, x, y, .. } => {
                self.handle_pointer_window_event(key, kind, *x, *y)
            }
            WindowEvent::Touch { phase, x, y, .. } => {
                self.handle_touch_window_event(key, *phase, *x, *y)
            }
            WindowEvent::Key { pressed: true, .. } => self.handle_key_window_event(key, event),
            WindowEvent::Key { .. } => {}
            _ => {}
        }
    }

    fn render_window(
        &mut self,
        key: &str,
        width: u32,
        height: u32,
        scale: f64,
    ) -> Result<ImageSurface, String> {
        let (default_width, default_height) = self.screen_size;
        let (width, height) = if width > 0 && height > 0 {
            (f64::from(width), f64::from(height))
        } else {
            self.window_sizes
                .get(key)
                .copied()
                .unwrap_or((default_width, default_height))
        };
        self.ensure_card(key);
        let now = self.strip.now_ms();
        self.strip.set_screen_size(width, height, now);
        #[cfg(test)]
        if let Some(reason) = self.lock_render_failures.get(key).cloned() {
            return self.render_lock_fallback(key, width, height, scale, &reason);
        }
        let rendered = {
            let card = self.card_for_window(key);
            let scene = self.screen_scene_with(card, width, height);
            crate::render::render_screen_surface(&scene, scale).map_err(|error| error.to_string())
        };
        match rendered {
            Ok(surface) => {
                self.lock_surface_plans.remove(key);
                Ok(surface)
            }
            Err(error) if self.mode == RunMode::Lock => {
                self.render_lock_fallback(key, width, height, scale, &error)
            }
            Err(error) => Err(error),
        }
    }
}

impl GreeterApp {
    fn render_lock_fallback(
        &mut self,
        key: &str,
        width: f64,
        height: f64,
        scale: f64,
        reason: &str,
    ) -> Result<ImageSurface, String> {
        eprintln!("[greeter] lock card render failed on {key}: {reason}");
        self.lock_surface_plans.insert(
            key.to_string(),
            LockSurfacePlan::Minimal {
                reason: reason.to_string(),
            },
        );
        let palette = self.palette;
        crate::render::render_lock_fallback_surface(width, height, scale, &palette)
            .map_err(|error| error.to_string())
    }
}

impl GreeterApp {
    fn handle_configure_window_event(&mut self, key: &str, width: u32, height: u32) {
        let width = f64::from(width);
        let height = f64::from(height);
        if width > 0.0 && height > 0.0 {
            self.window_sizes.insert(key.to_string(), (width, height));
            self.screen_size = (width, height);
            let now = self.strip.now_ms();
            self.strip.set_screen_size(width, height, now);
            self.bump_generation();
        }
    }

    fn handle_pointer_window_event(&mut self, key: &str, kind: &PointerKind, x: f64, y: f64) {
        let point = Point::new(x, y);
        match kind {
            PointerKind::Enter => {
                if !self.strip_pointer_enter_for(key, point) {
                    self.route_pointer_move_for(key, point);
                }
            }
            PointerKind::Motion => {
                if !self.strip_pointer_move_for(key, point)
                    && !self.pointer_drag_field_for(key, point)
                {
                    self.route_pointer_move_for(key, point);
                }
            }
            PointerKind::Leave => {
                self.route_pointer_leave_for(key);
                self.strip_pointer_leave();
            }
            PointerKind::Press(button) if *button == 0x110 => {
                if !self.strip_pointer_press_for(key, point, false) {
                    let _ = self.pointer_press_field_for(key, point);
                }
            }
            PointerKind::Release(button) if *button == 0x110 => {
                if !self.strip_pointer_release_for(key, point)
                    && !self.pointer_release_field_for(key)
                {
                    let _ = self.handle_click_event_for(key, point);
                }
            }
            PointerKind::Press(_)
            | PointerKind::Release(_)
            | PointerKind::Axis { .. }
            | PointerKind::ScrollAxis { .. } => {}
        }
    }

    fn handle_touch_window_event(&mut self, key: &str, phase: TouchPhase, x: f64, y: f64) {
        let point = Point::new(x, y);
        match phase {
            TouchPhase::Down => {
                if !self.strip_pointer_press_for(key, point, true) {
                    let _ = self.pointer_press_field_for(key, point);
                }
            }
            TouchPhase::Motion => {
                if !self.strip_pointer_move_for(key, point)
                    && !self.pointer_drag_field_for(key, point)
                {
                    self.route_pointer_move_for(key, point);
                }
            }
            TouchPhase::Up => {
                if !self.strip_pointer_release_for(key, point)
                    && !self.pointer_release_field_for(key)
                {
                    let _ = self.handle_click_event_for(key, point);
                }
            }
            TouchPhase::Cancel => {
                self.route_pointer_leave_for(key);
                self.strip_pointer_cancel();
            }
        }
    }

    fn handle_key_window_event(&mut self, key: &str, event: &WindowEvent) {
        let WindowEvent::Key {
            keysym,
            utf8,
            pressed: true,
            modifiers,
            ..
        } = event
        else {
            return;
        };
        let mapped_key = utf8
            .as_deref()
            .and_then(|text| text.chars().next())
            .filter(|ch| !ch.is_control())
            .map(Key::Character)
            .or_else(|| keysym.and_then(Key::from_keysym));
        let Some(mapped_key) = mapped_key else {
            return;
        };
        let mods = Modifiers {
            shift: modifiers.shift,
            ctrl: modifiers.ctrl,
            alt: modifiers.alt,
            super_key: modifiers.super_key,
        };
        let _ = self.handle_key_event_for(key, mapped_key, &mods, modifiers.caps_lock);
    }
}

impl ConfigApp for GreeterApp {
    fn config_store(&self) -> &ConfigStore {
        &self.config
    }

    fn config_store_mut(&mut self) -> &mut ConfigStore {
        &mut self.config
    }
}

#[cfg(test)]
#[path = "app_tests.rs"]
mod tests;
