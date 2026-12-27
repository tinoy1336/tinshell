//! Greeter app entry: config, run mode, card state, strip backend and command
//! dispatch.

use cairo::ImageSurface;
use serde_json::Value;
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

use crate::auth::{LoginFlow, LoginOutcome};
use crate::clock::clock_strings;
use crate::commands;
use crate::config::{self, GreeterSettings};
use crate::lock::{LockAuthOutcome, LockController, LockEffect, LockSurfacePlan, submit_lock_card};
use crate::login::{CardAction, CardFocus, LoginCardState};
use crate::mode::RunMode;
use crate::render::{
    CardScene, ScreenScene, StripRenderScene, layout_for_screen, render_screen_png,
};
use crate::sessions::{SessionEntry, load_sessions};
use crate::state::{read_last_user, write_last_user};
use crate::strip::{StripAction, StripHost, StripIconSample, StripRelease, local_backend};
use crate::theme::GreeterPalette;
use crate::window::{greeter_app_id, lock_window_spec, login_window_spec, preview_window_spec};
use tinshell_applets::backend::BackendUpdate;

type StripActionSink = Box<dyn FnMut(&StripAction)>;

/// One greeter process: config, run mode, card state, strip backend and lock
/// lifecycle.
pub struct GreeterApp {
    pub env: AppEnv,
    pub config: ConfigStore,
    pub settings: GreeterSettings,
    pub mode: RunMode,
    pub palette: GreeterPalette,
    pub dock_config: Option<ConfigStore>,
    pub card: LoginCardState,
    pub lock_cards: BTreeMap<String, LoginCardState>,
    pub lock_surface_plans: BTreeMap<String, LockSurfacePlan>,
    #[cfg(test)]
    pub(crate) lock_render_failures: BTreeMap<String, String>,
    pub strip: StripHost,
    pub backend: tinshell_applets::Backend,
    pub session_socket: crate::strip::SessionSocketClient,
    pub auth_flow: LoginFlow,
    pub lock: LockController,
    pub last_auth_outcome: Option<LoginOutcome>,
    pub last_lock_outcome: Option<LockAuthOutcome>,
    pub handoff_requested: bool,
    pub quit_requested: bool,
    pub clock_time: String,
    pub clock_date: String,
    clock_epoch_sec: i64,
    clock_mono_ms: Option<u64>,
    clock_next_deadline_ms: Option<u64>,
    pub screen_size: (f64, f64),
    pub outputs: Vec<String>,
    pub window_sizes: BTreeMap<String, (f64, f64)>,
    pub wallpaper_path: Option<std::path::PathBuf>,
    pub last_local_poll_ms: Option<u64>,
    last_volume_request_ms: Option<u64>,
    strip_action_sink: Option<StripActionSink>,
    pub(crate) strip_paths: crate::strip::StripPaths,
    strip_config_cache: std::cell::RefCell<Option<(Option<Value>, DockConfig)>>,
    #[cfg(test)]
    pub(crate) strip_config_builds: std::cell::Cell<u64>,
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
        let mut strip =
            StripHost::with_applets(&settings.dock_applets, settings.dock_margin_bottom);
        strip.state.set_config(strip_config);
        let backend = local_backend(mode.is_lock());
        let session_socket =
            crate::strip::SessionSocketClient::new(env.paths.applets_socket.clone());
        let screen_size = if mode.is_preview() {
            (
                crate::preview::PREVIEW_WIDTH,
                crate::preview::PREVIEW_HEIGHT,
            )
        } else {
            (1440.0, 900.0)
        };
        let clock_wall_ms = crate::clock::now_epoch_millis();
        let clock_epoch_sec = clock_wall_ms.div_euclid(1000);
        let (clock_time, clock_date) = clock_strings(
            clock_epoch_sec,
            &settings.time_format,
            &settings.date_format,
        );
        Ok(Self {
            env,
            config,
            settings,
            mode,
            palette,
            dock_config,
            card,
            lock_cards: BTreeMap::new(),
            lock_surface_plans: BTreeMap::new(),
            #[cfg(test)]
            lock_render_failures: BTreeMap::new(),
            strip,
            backend,
            session_socket,
            auth_flow: LoginFlow::new(),
            lock: LockController::new(),
            last_auth_outcome: None,
            last_lock_outcome: None,
            handoff_requested: false,
            quit_requested: false,
            clock_time,
            clock_date,
            clock_epoch_sec,
            clock_mono_ms: None,
            clock_next_deadline_ms: None,
            screen_size,
            outputs: Vec::new(),
            window_sizes: BTreeMap::new(),
            wallpaper_path: None,
            last_local_poll_ms: None,
            last_volume_request_ms: None,
            strip_action_sink: None,
            strip_paths: crate::strip::StripPaths::default(),
            strip_config_cache: std::cell::RefCell::new(None),
            #[cfg(test)]
            strip_config_builds: std::cell::Cell::new(0),
        })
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
        let registry = self.register_commands();
        let mut service = Service::new(self, registry)?;
        service.set_hooks(Self::host_hooks());
        Ok(service)
    }

    pub fn host_hooks() -> ServiceHooks<Self> {
        ServiceHooks::new()
            .with_poll(|app: &mut Self| app.poll_local_backend())
            .with_deadline(|app: &Self| app.next_deadline_ms())
            .with_tick(|app, now_ms| {
                app.tick_clock(now_ms);
                app.advance_strip(now_ms);
                app.refresh_local_strip(now_ms);
            })
    }

    fn ensure_strip_config(&self, current: Option<&Value>) {
        let cached = self
            .strip_config_cache
            .borrow()
            .as_ref()
            .is_some_and(|(key, _)| key.as_ref() == current);
        if !cached {
            let config = current.map(DockConfig::from_value).unwrap_or_default();
            *self.strip_config_cache.borrow_mut() = Some((current.cloned(), config));
            #[cfg(test)]
            self.strip_config_builds
                .set(self.strip_config_builds.get().saturating_add(1));
        }
    }

    /// Advance strip fades, eased values and readout ticks.
    pub fn advance_strip(&mut self, now_ms: u64) -> bool {
        let current = self.dock_config.as_ref().map(|store| store.config());
        self.ensure_strip_config(current);
        let borrow = self.strip_config_cache.borrow();
        let config = &borrow.as_ref().expect("strip config cache populated").1;
        self.strip.state.advance(now_ms, config)
    }

    /// Next strip animation, media progress or clock tick deadline.
    pub fn next_strip_deadline_ms(&self) -> Option<u64> {
        let now = self.strip.state.now_ms();
        let current = self.dock_config.as_ref().map(|store| store.config());
        self.ensure_strip_config(current);
        let borrow = self.strip_config_cache.borrow();
        let config = &borrow.as_ref().expect("strip config cache populated").1;
        self.strip.state.next_deadline_ms(now, config)
    }

    pub fn next_deadline_ms(&self) -> Option<u64> {
        [self.next_strip_deadline_ms(), self.clock_next_deadline_ms]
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

    /// Wallpaper image painted behind the lock card when readable.
    pub fn set_wallpaper_path(&mut self, path: Option<std::path::PathBuf>) {
        self.wallpaper_path = path;
    }

    /// Query awww before locking, paint that image behind the card and sync it
    /// in place as the next login screen's wallpaper.
    pub fn prepare_lock_wallpaper(&mut self) -> Option<PathBuf> {
        let source = crate::lock::query_awww_wallpaper();
        self.apply_lock_wallpaper(source)
    }

    /// Apply a queried wallpaper path through an injected runner for tests.
    pub fn prepare_lock_wallpaper_with(
        &mut self,
        runner: &mut dyn FnMut(&[&str]) -> Option<String>,
    ) -> Option<PathBuf> {
        let source = crate::lock::query_awww_wallpaper_with(runner);
        self.apply_lock_wallpaper(source)
    }

    fn apply_lock_wallpaper(&mut self, source: Option<String>) -> Option<PathBuf> {
        if self.mode != RunMode::Lock {
            return None;
        }
        let source = source.map(PathBuf::from)?;
        self.wallpaper_path = Some(source.clone());
        let destination = crate::window::greeter_wallpaper_path(&self.env.paths);
        if source != destination {
            let _ = crate::lock::sync_wallpaper_in_place(&source, &destination);
        }
        Some(source)
    }

    pub fn sync_clock(&mut self) {
        let wall_ms = crate::clock::now_epoch_millis();
        let _ = self.apply_clock_wall(wall_ms);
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
            RunMode::Login => vec![login_window_spec(identity)],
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
        self.screen_scene_with(&self.card, width, height)
    }

    fn screen_scene_with<'a>(
        &'a self,
        card: &'a LoginCardState,
        width: f64,
        height: f64,
    ) -> ScreenScene<'a> {
        let dock_config = self
            .dock_config
            .as_ref()
            .map(DockConfig::from_store)
            .unwrap_or_default();
        let strip = if self.settings.dock_applets.is_empty() {
            None
        } else {
            Some(StripRenderScene {
                config: dock_config,
                cells: self.strip.state.render_cells(),
                margin_bottom: self.settings.dock_margin_bottom,
            })
        };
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
            },
            width,
            height,
            lock_background: self.mode == RunMode::Lock,
            wallpaper_path: self.wallpaper_path.as_deref(),
            strip,
        }
    }

    fn ensure_card(&mut self, key: &str) {
        if self.mode == RunMode::Lock && !self.lock_cards.contains_key(key) {
            let template = self.card.clone();
            self.lock_cards.insert(key.to_string(), template);
        }
    }

    fn card_mut_for_key(&mut self, key: &str) -> &mut LoginCardState {
        if self.mode == RunMode::Lock {
            self.ensure_card(key);
            self.lock_cards
                .get_mut(key)
                .expect("lock card exists after ensure")
        } else {
            &mut self.card
        }
    }

    pub fn card_for_window(&self, key: &str) -> &LoginCardState {
        if self.mode == RunMode::Lock {
            self.lock_cards.get(key).unwrap_or(&self.card)
        } else {
            &self.card
        }
    }

    pub fn status_card(&self) -> &LoginCardState {
        if self.mode == RunMode::Lock {
            self.lock_cards
                .get("greeter-0")
                .or_else(|| self.lock_cards.values().next())
                .unwrap_or(&self.card)
        } else {
            &self.card
        }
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

    /// Route one key event through the focused card field. A Submit action is
    /// returned to the host, which calls [`GreeterApp::submit_current`].
    pub fn route_key(&mut self, key: Key, modifiers: &Modifiers, caps_lock: bool) -> CardAction {
        self.card
            .handle_key(key, modifiers, caps_lock, &self.settings)
    }

    pub fn route_key_for(
        &mut self,
        window: &str,
        key: Key,
        modifiers: &Modifiers,
        caps_lock: bool,
    ) -> CardAction {
        let settings = self.settings.clone();
        self.card_mut_for_key(window)
            .handle_key(key, modifiers, caps_lock, &settings)
    }

    /// Route one pointer click through the current layout.
    pub fn route_click(&mut self, point: Point) -> CardAction {
        let layout = self.card_layout();
        self.card.click(point, &layout)
    }

    pub fn route_click_for(&mut self, window: &str, point: Point) -> CardAction {
        let layout = self.card_layout_for_key(window);
        self.card_mut_for_key(window).click(point, &layout)
    }

    /// Route pointer motion for hover state.
    pub fn route_pointer_move(&mut self, point: Point) {
        let layout = self.card_layout();
        self.card.pointer_move(point, &layout);
    }

    pub fn route_pointer_move_for(&mut self, window: &str, point: Point) {
        let layout = self.card_layout_for_key(window);
        self.card_mut_for_key(window).pointer_move(point, &layout);
    }

    pub fn route_pointer_leave(&mut self) {
        self.card.pointer_leave();
    }

    pub fn route_pointer_leave_for(&mut self, window: &str) {
        self.card_mut_for_key(window).pointer_leave();
    }

    pub fn strip_pointer_move_for(&mut self, window: &str, point: Point) -> bool {
        let (width, height) = self.window_size_for(window);
        self.strip
            .state
            .pointer_move(point, width, height, self.settings.dock_margin_bottom)
    }

    pub fn strip_pointer_press_for(
        &mut self,
        window: &str,
        point: Point,
        from_touch: bool,
    ) -> bool {
        let (width, height) = self.window_size_for(window);
        self.strip.state.pointer_press(
            point,
            width,
            height,
            self.settings.dock_margin_bottom,
            from_touch,
        )
    }

    pub fn strip_pointer_release_for(&mut self, window: &str, point: Point) -> StripRelease {
        let (width, height) = self.window_size_for(window);
        self.strip
            .state
            .pointer_release(point, width, height, self.settings.dock_margin_bottom)
    }

    pub fn strip_pointer_leave(&mut self) {
        self.strip.state.pointer_leave();
    }

    pub fn strip_pointer_cancel(&mut self) {
        self.strip.state.pointer_cancel();
    }

    /// Apply one selected strip action through the local domains or logind.
    pub fn dispatch_strip_action(&mut self, action: StripAction) {
        if let Some(sink) = self.strip_action_sink.as_mut() {
            sink(&action);
            return;
        }
        match action {
            StripAction::Volume(value) => {
                let _ = self
                    .backend
                    .call("volume", "setVolume", &[Value::from(value)]);
            }
            StripAction::Brightness(value) => {
                let _ =
                    self.backend
                        .call("brightness", "setScreenBrightness", &[Value::from(value)]);
            }
            StripAction::Battery(value) => {
                let cap = (value.round() as i64).clamp(0, 100);
                let _ = self.backend.call(
                    "fs",
                    "writeFileAsync",
                    &[
                        Value::String(
                            "/sys/class/power_supply/BAT0/charge_control_end_threshold".to_string(),
                        ),
                        Value::String(cap.to_string()),
                    ],
                );
                let _ = self.backend.call(
                    "battery",
                    "chargeThresholdStore.set",
                    &[
                        Value::String("chargeThreshold".to_string()),
                        Value::from(cap),
                    ],
                );
                self.strip.state.set_battery_cap(Some(cap as f64));
            }
            StripAction::Performance(step) => match step {
                0 => {
                    let _ = self.backend.call(
                        "power-profile",
                        "profileStore.set",
                        &[Value::String("autoProfile".to_string()), Value::Bool(true)],
                    );
                    let on_ac = matches!(
                        self.backend.call(
                            "fs",
                            "readFileAsync",
                            &[Value::String(
                                "/sys/class/power_supply/AC0/online".to_string()
                            )],
                        ),
                        tinshell_ipc::applets::AppletEnvelope::Ok(Value::String(ref text))
                            if text.trim() == "1"
                    );
                    let target = if on_ac { "balanced" } else { "power-saver" };
                    let _ = self.backend.call(
                        "power-profile",
                        "writeProfile",
                        &[Value::String(target.to_string())],
                    );
                }
                other => {
                    let profile = match other {
                        1 => "power-saver",
                        2 => "balanced",
                        _ => "performance",
                    };
                    let _ = self.backend.call(
                        "power-profile",
                        "profileStore.set",
                        &[Value::String("autoProfile".to_string()), Value::Bool(false)],
                    );
                    let _ = self.backend.call(
                        "power-profile",
                        "profileStore.set",
                        &[
                            Value::String("profile".to_string()),
                            Value::String(profile.to_string()),
                        ],
                    );
                    let _ = self.backend.call(
                        "power-profile",
                        "writeProfile",
                        &[Value::String(profile.to_string())],
                    );
                }
            },
            StripAction::Media(step) => {
                let member = match step {
                    0 => Some("playPause"),
                    2 => Some("previous"),
                    3 => Some("next"),
                    _ => None,
                };
                if let Some(member) = member {
                    let _ = self.session_socket.request("mpris", member, &[]);
                }
                if step == 0 {
                    let playing = self.strip.state.media.playing;
                    self.strip.state.media.playing = !playing;
                    let glyph = if !playing { "pause" } else { "play" };
                    self.strip.state.set_sample(
                        "media",
                        StripIconSample {
                            available: true,
                            percent: None,
                            muted: false,
                            glyph: Some(glyph.to_string()),
                        },
                    );
                }
            }
            StripAction::Power(action) => {
                let _ = crate::strip::execute_power_action(&action);
            }
        }
    }

    /// Handle a key event end to end, submitting when the card requests it.
    pub fn handle_key_event(
        &mut self,
        key: Key,
        modifiers: &Modifiers,
        caps_lock: bool,
    ) -> CardAction {
        let action = self.route_key(key, modifiers, caps_lock);
        if action == CardAction::Submit {
            self.submit_current();
        }
        action
    }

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

    /// Handle a click end to end, submitting when the card requests it.
    pub fn handle_click_event(&mut self, point: Point) -> CardAction {
        let action = self.route_click(point);
        if action == CardAction::Submit {
            self.submit_current();
        }
        action
    }

    pub fn handle_click_event_for(&mut self, window: &str, point: Point) -> CardAction {
        let action = self.route_click_for(window, point);
        if action == CardAction::Submit {
            self.submit_current_for(window);
        }
        action
    }

    /// Submit the card using the active mode's backend.
    pub fn submit_current(&mut self) {
        match self.mode {
            RunMode::PreviewLogin | RunMode::PreviewLock => {
                let _ = self.submit_preview();
            }
            RunMode::Lock => {
                let mut auth = PamAuthenticator::lock();
                let _ = self.submit_lock_with(&mut auth);
            }
            RunMode::Login => match GreetdClient::from_env() {
                Ok(mut client) => {
                    let _ = self.submit_login_with(&mut client);
                }
                Err(error) => {
                    self.card.set_busy(false);
                    self.card.set_status_detail(
                        "Login backend unavailable",
                        crate::login::StatusKind::Error,
                        Some(error.to_string()),
                    );
                    self.last_auth_outcome = Some(LoginOutcome::TransportError {
                        message: error.to_string(),
                    });
                }
            },
        }
    }

    /// Submit the card for one window using the active mode's backend.
    pub fn submit_current_for(&mut self, window: &str) {
        match self.mode {
            RunMode::PreviewLogin | RunMode::PreviewLock => {
                let _ = self.submit_preview();
            }
            RunMode::Lock => {
                let mut auth = PamAuthenticator::lock();
                let _ = self.submit_lock_for(window, &mut auth);
            }
            RunMode::Login => self.submit_current(),
        }
    }

    /// Submit a preview card; no greetd, PAM or session start runs.
    pub fn submit_preview(&mut self) -> Option<String> {
        let submission = self.card.submit()?;
        let message = crate::preview::preview_submit_message(&submission);
        self.card.preview_submission_message(&submission);
        Some(message)
    }

    /// Submit a login attempt through a greetd transport.
    pub fn submit_login_with<T: GreeterTransport>(
        &mut self,
        transport: &mut T,
    ) -> Option<LoginOutcome> {
        if self.mode.is_lock() {
            return None;
        }
        let submission = self.card.submit()?;
        if self.mode.is_preview() {
            let message = crate::preview::preview_submit_message(&submission);
            self.card.preview_submission_message(&submission);
            return Some(LoginOutcome::Cancelled { text: message });
        }
        let _ = write_last_user(&self.env.paths, &submission.user);
        self.card.last_user = submission.user.clone();
        let outcome = self
            .auth_flow
            .submit(&mut self.card, &submission, transport);
        if let LoginOutcome::SessionStarted { .. } = &outcome {
            self.card
                .set_status("Logging in...", crate::login::StatusKind::Info);
            self.handoff_requested = true;
        }
        self.last_auth_outcome = Some(outcome.clone());
        Some(outcome)
    }

    /// Submit a lock attempt through the supplied PAM authenticator.
    pub fn submit_lock_with(&mut self, auth: &mut dyn Authenticator) -> Option<LockAuthOutcome> {
        let outcome = submit_lock_card(&mut self.card, auth)?;
        if outcome == LockAuthOutcome::Unlocked {
            let _ = self.lock.on_unlocked();
        }
        self.last_lock_outcome = Some(outcome.clone());
        Some(outcome)
    }

    /// Submit the lock card belonging to one output window.
    pub fn submit_lock_for(
        &mut self,
        window: &str,
        auth: &mut dyn Authenticator,
    ) -> Option<LockAuthOutcome> {
        self.ensure_card(window);
        let outcome = {
            let card = self
                .lock_cards
                .get_mut(window)
                .expect("lock card exists after ensure");
            submit_lock_card(card, auth)?
        };
        if outcome == LockAuthOutcome::Unlocked {
            let _ = self.lock.on_unlocked();
        }
        self.last_lock_outcome = Some(outcome.clone());
        Some(outcome)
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

    /// Drain local domain events and apply them to the strip model.
    pub fn poll_local_backend(&mut self) {
        let updates = self.backend.poll_updates();
        for update in updates {
            self.apply_backend_update(&update);
        }
    }

    /// Poll the local strip domains at most once per second and apply their
    /// readings. Session and probe events drive updates in between.
    pub fn refresh_local_strip(&mut self, now_ms: u64) -> bool {
        if let Some(last) = self.last_local_poll_ms
            && now_ms.saturating_sub(last) < 1000
        {
            return false;
        }
        self.last_local_poll_ms = Some(now_ms);
        self.strip.state.set_now_ms(now_ms);
        let battery_ready =
            crate::strip::battery_capacity_readable(&self.strip_paths.battery_capacity);
        let brightness_ready =
            crate::strip::brightness_level_readable(&self.strip_paths.backlight_dir);
        let performance_ready = crate::strip::performance_counters_readable(
            &self.strip_paths.proc_stat,
            &self.strip_paths.proc_meminfo,
        );
        let mut calls: Vec<(&str, &str, Vec<Value>)> = Vec::new();
        if battery_ready {
            calls.push(("battery", "batteryState", vec![]));
            calls.push(("battery", "chargeThresholdStore.reload", vec![]));
            calls.push((
                "battery",
                "chargeThresholdStore.get",
                vec![Value::String("chargeThreshold".to_string())],
            ));
            calls.push((
                "fs",
                "readFileAsync",
                vec![Value::String(
                    self.strip_paths
                        .battery_charge_threshold
                        .to_string_lossy()
                        .into_owned(),
                )],
            ));
        }
        if brightness_ready {
            calls.push(("brightness", "brightnessState", vec![]));
        }
        if performance_ready {
            calls.push(("cpu", "cpuUtilization", vec![]));
            calls.push(("cpu", "ramUtilization", vec![]));
            calls.push(("cpu", "cpuTemperature", vec![]));
            calls.push(("system", "systemTick", vec![]));
            calls.push(("system", "systemUptime", vec![]));
        }
        let volume_due = self
            .last_volume_request_ms
            .is_none_or(|last| now_ms.saturating_sub(last) >= crate::strip::VOLUME_SAFETY_POLL_MS);
        if volume_due {
            self.last_volume_request_ms = Some(now_ms);
            calls.push(("volume", "volumeState", vec![]));
        }
        let mut results = Vec::with_capacity(calls.len());
        for (domain, member, args) in calls {
            let envelope = self.backend.call(domain, member, &args);
            results.push((domain, member, envelope));
        }
        let mut stored_threshold = None;
        let mut sysfs_threshold = None;
        for (domain, member, envelope) in results {
            let tinshell_ipc::applets::AppletEnvelope::Ok(value) = envelope else {
                continue;
            };
            if domain == "battery" && member == "chargeThresholdStore.get" {
                stored_threshold = value.as_f64();
                continue;
            }
            if domain == "fs" && member == "readFileAsync" {
                sysfs_threshold = value
                    .as_str()
                    .and_then(tinshell_applets::applets::battery::parse_sysfs_threshold);
                continue;
            }
            self.apply_strip_value(domain, member, &value);
        }
        if let Some(cap) = sysfs_threshold.or(stored_threshold) {
            self.strip.state.set_battery_cap(Some(cap));
        }
        true
    }

    /// Apply one backend update to strip cell samples.
    pub fn apply_backend_update(&mut self, update: &BackendUpdate) {
        self.apply_strip_value(&update.domain, &update.member, &update.value);
    }

    /// Apply one domain member value to the strip model.
    pub fn apply_strip_value(&mut self, domain: &str, member: &str, value: &Value) {
        match (domain, member) {
            ("battery", "batteryState") => {
                if let Some(percent) = value.get("percentage").and_then(Value::as_f64) {
                    let status = value.get("status").and_then(Value::as_str).unwrap_or("");
                    let wattage = value.get("wattage").and_then(Value::as_f64);
                    self.strip.state.set_battery_state(percent, status, wattage);
                }
            }
            ("battery", "chargeThresholdStore.get") => {
                self.strip.state.set_battery_cap(value.as_f64());
            }
            ("battery", "chargeThresholdStore.changed") => {
                self.strip
                    .state
                    .set_battery_cap(value.get("value").and_then(Value::as_f64));
            }
            ("brightness", "brightnessState") => {
                if let Some(screen) = value.get("screen").and_then(Value::as_f64) {
                    self.strip.state.set_brightness_state(screen);
                }
            }
            ("cpu", "cpuUtilization") => {
                if let Some(percent) = value.as_f64() {
                    self.strip.state.set_sample(
                        "performance",
                        StripIconSample {
                            available: true,
                            percent: Some(percent),
                            muted: false,
                            glyph: None,
                        },
                    );
                }
            }
            ("cpu" | "system", "ramUtilization") if value.as_f64().is_some() => {
                if let Some(ram) = value.as_f64() {
                    self.strip.state.set_performance_ram(ram);
                }
                self.strip.state.set_sample_ready("performance", true);
            }
            ("cpu", "cpuTemperature") => {
                self.strip.state.set_performance_temp(value.as_f64());
            }
            ("system", "systemUptime") => {
                if let Some(seconds) = value.as_f64() {
                    self.strip.state.set_uptime(Some(
                        tinshell_applets::applets::power::format_elapsed(seconds),
                    ));
                }
            }
            ("system", "systemTick") => {
                if let Some(status) = value.get("gpuStatus").and_then(Value::as_str) {
                    let envelope = self.backend.call(
                        "system",
                        "gpuColour",
                        &[Value::String(status.to_string())],
                    );
                    if let tinshell_ipc::applets::AppletEnvelope::Ok(Value::String(colour)) =
                        envelope
                    {
                        self.strip.state.set_performance_gpu_colour(&colour);
                    }
                }
            }
            ("volume", "volumeState") => {
                let available = value
                    .get("available")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let volume = value.get("volume").and_then(Value::as_f64).unwrap_or(0.0);
                let muted = value.get("muted").and_then(Value::as_bool).unwrap_or(false);
                let kind = value
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("speaker");
                self.strip
                    .state
                    .set_volume_state(available, volume, muted, kind);
            }
            ("mpris", "mprisState") => {
                let now_ms = self.strip.state.now_ms();
                if let Some(media) = crate::strip::MediaStripState::from_envelope(value, now_ms) {
                    self.strip.state.set_media_state(media);
                }
            }
            _ => {}
        }
    }

    /// Query the session applets socket once for the media reading.
    pub fn poll_session_socket(&mut self) -> bool {
        match crate::strip::probe_session_media(&mut self.session_socket) {
            Ok(envelope) => {
                match envelope {
                    tinshell_ipc::applets::AppletEnvelope::Ok(value) => {
                        self.apply_strip_value("mpris", "mprisState", &value);
                    }
                    tinshell_ipc::applets::AppletEnvelope::Error(error) => {
                        if error.kind == tinshell_ipc::applets::AppletErrorKind::NoSample {
                            self.strip.state.set_transport(true);
                        } else {
                            self.strip.state.set_transport(false);
                        }
                    }
                }
                true
            }
            Err(_) => {
                self.strip.state.set_transport(false);
                false
            }
        }
    }

    pub fn greeter_app_id(&self) -> String {
        greeter_app_id(self.env.identity.window_identity())
    }

    /// Current focus target, kept for diagnostics and tests.
    pub fn focus(&self) -> CardFocus {
        self.card.focus
    }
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
                self.lock_cards.remove(&key);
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
                let width = f64::from(*width);
                let height = f64::from(*height);
                if width > 0.0 && height > 0.0 {
                    self.window_sizes.insert(key.to_string(), (width, height));
                    self.screen_size = (width, height);
                }
            }
            WindowEvent::Close(_) => {
                if self.mode.is_lock() {
                    let _ = self.lock.on_lock_failed("session lock finished");
                }
                self.quit_requested = true;
            }
            WindowEvent::Focus { .. } => {}
            WindowEvent::Pointer { kind, x, y, .. } => {
                let point = Point::new(*x, *y);
                match kind {
                    PointerKind::Motion | PointerKind::Enter => {
                        if !self.strip_pointer_move_for(key, point) {
                            self.route_pointer_move_for(key, point);
                        }
                    }
                    PointerKind::Leave => {
                        self.route_pointer_leave_for(key);
                        self.strip_pointer_leave();
                    }
                    PointerKind::Press(button) if *button == 0x110 => {
                        let _ = self.strip_pointer_press_for(key, point, false);
                    }
                    PointerKind::Release(button) if *button == 0x110 => {
                        let release = self.strip_pointer_release_for(key, point);
                        if let Some(action) = release.action {
                            self.dispatch_strip_action(action);
                        }
                        if !release.handled {
                            let _ = self.handle_click_event_for(key, point);
                        }
                    }
                    PointerKind::Press(_)
                    | PointerKind::Release(_)
                    | PointerKind::Axis { .. }
                    | PointerKind::ScrollAxis { .. } => {}
                }
            }
            WindowEvent::Touch { phase, x, y, .. } => {
                let point = Point::new(*x, *y);
                match phase {
                    TouchPhase::Down => {
                        if !self.strip_pointer_press_for(key, point, true) {
                            self.route_pointer_move_for(key, point);
                        }
                    }
                    TouchPhase::Motion => {
                        if !self.strip_pointer_move_for(key, point) {
                            self.route_pointer_move_for(key, point);
                        }
                    }
                    TouchPhase::Up => {
                        let release = self.strip_pointer_release_for(key, point);
                        if let Some(action) = release.action {
                            self.dispatch_strip_action(action);
                        }
                        if !release.handled {
                            let _ = self.handle_click_event_for(key, point);
                        }
                    }
                    TouchPhase::Cancel => {
                        self.route_pointer_leave_for(key);
                        self.strip_pointer_cancel();
                    }
                }
            }
            WindowEvent::Key {
                keysym,
                utf8,
                pressed: true,
                modifiers,
                ..
            } => {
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
