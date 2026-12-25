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

    /// Mount with an explicit session list for tests and harness drivers.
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

    fn strip_config(&self) -> DockConfig {
        self.dock_config
            .as_ref()
            .map(DockConfig::from_store)
            .unwrap_or_default()
    }

    /// Advance strip fades, eased values and readout ticks.
    pub fn advance_strip(&mut self, now_ms: u64) -> bool {
        let config = self.strip_config();
        self.strip.state.advance(now_ms, &config)
    }

    /// Next strip animation, media progress or clock tick deadline.
    pub fn next_strip_deadline_ms(&self) -> Option<u64> {
        let config = self.strip_config();
        let now = self.strip.state.now_ms();
        self.strip.state.next_deadline_ms(now, &config)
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
                    PointerKind::Press(_) | PointerKind::Release(_) | PointerKind::Axis { .. } => {}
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
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
    use tinshell_app::AppIdentity;
    use tinshell_ipc::{Call, Reply, Request};
    use tinshell_paths::{MapEnv, Paths};
    use tinshell_services::greetd::{GreetdError, Request as GreetdRequest, Response};
    use tinshell_services::pam::{PamOutcome, PamReport};
    use tinshell_window::WindowKind;

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn env() -> AppEnv {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("tinshell-greeter-app-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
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
        let paths = Paths::resolve(&map).unwrap();
        AppEnv {
            identity: AppIdentity::development("greeter", "greeter"),
            paths,
        }
    }

    fn session() -> SessionEntry {
        SessionEntry::new(
            "hyprland.desktop",
            "Hyprland",
            vec!["Hyprland".into()],
            "Hyprland",
            crate::sessions::SessionType::Wayland,
        )
    }

    struct FakeTransport {
        responses: Vec<Response>,
        requests: Vec<GreetdRequest>,
    }

    impl GreeterTransport for FakeTransport {
        fn request(&mut self, request: &GreetdRequest) -> Result<Response, GreetdError> {
            self.requests.push(request.clone());
            if self.responses.is_empty() {
                return Err(GreetdError::MissingSocket);
            }
            Ok(self.responses.remove(0))
        }
    }

    struct FakeBatteryDomain {
        percentage: f64,
        stored: Option<f64>,
    }

    impl tinshell_applets::domains::Domain for FakeBatteryDomain {
        fn name(&self) -> &'static str {
            "battery"
        }

        fn members(&self) -> &'static [&'static str] {
            &[
                "batteryState",
                "chargeThresholdStore.reload",
                "chargeThresholdStore.get",
            ]
        }

        fn call(
            &mut self,
            member: &str,
            _args: &[Value],
        ) -> Result<Value, tinshell_ipc::applets::AppletError> {
            match member {
                "batteryState" => Ok(json!({
                    "percentage": self.percentage,
                    "status": "Discharging",
                    "wattage": null
                })),
                "chargeThresholdStore.reload" => Ok(Value::Null),
                "chargeThresholdStore.get" => {
                    Ok(self.stored.map(Value::from).unwrap_or(Value::Null))
                }
                other => Err(tinshell_ipc::applets::AppletError {
                    kind: tinshell_ipc::applets::AppletErrorKind::BadArg,
                    message: format!("unexpected battery member {other}"),
                }),
            }
        }
    }

    struct FakeFsDomain {
        threshold: Option<String>,
    }

    impl tinshell_applets::domains::Domain for FakeFsDomain {
        fn name(&self) -> &'static str {
            "fs"
        }

        fn members(&self) -> &'static [&'static str] {
            &[
                "readFileAsync",
                "writeFileAsync",
                "readUserFileAsync",
                "writeUserFileAsync",
            ]
        }

        fn call(
            &mut self,
            member: &str,
            _args: &[Value],
        ) -> Result<Value, tinshell_ipc::applets::AppletError> {
            match member {
                "readFileAsync" => Ok(Value::String(self.threshold.clone().unwrap_or_default())),
                "writeFileAsync" | "writeUserFileAsync" => Ok(Value::Bool(false)),
                "readUserFileAsync" => Ok(json!({"ok": false, "contents": ""})),
                other => Err(tinshell_ipc::applets::AppletError {
                    kind: tinshell_ipc::applets::AppletErrorKind::BadArg,
                    message: format!("unexpected fs member {other}"),
                }),
            }
        }
    }

    struct FakeVolumeDomain;

    impl tinshell_applets::domains::Domain for FakeVolumeDomain {
        fn name(&self) -> &'static str {
            "volume"
        }

        fn members(&self) -> &'static [&'static str] {
            &["volumeState", "sinkReady"]
        }

        fn call(
            &mut self,
            member: &str,
            _args: &[Value],
        ) -> Result<Value, tinshell_ipc::applets::AppletError> {
            match member {
                "volumeState" => {
                    Ok(json!({"available": false, "volume": 0, "muted": false, "kind": "speaker"}))
                }
                "sinkReady" => Ok(Value::Bool(false)),
                other => Err(tinshell_ipc::applets::AppletError {
                    kind: tinshell_ipc::applets::AppletErrorKind::BadArg,
                    message: format!("unexpected volume member {other}"),
                }),
            }
        }
    }

    fn isolate_strip_paths(app: &mut GreeterApp, dir: &std::path::Path) {
        let capacity = dir.join("capacity");
        std::fs::write(&capacity, "46\n").unwrap();
        app.strip_paths.battery_capacity = capacity;
        app.strip_paths.battery_charge_threshold = dir.join("charge_control_end_threshold");
        app.strip_paths.backlight_dir = dir.join("backlight");
        app.strip_paths.proc_stat = dir.join("stat");
        app.strip_paths.proc_meminfo = dir.join("meminfo");
    }

    fn open_battery_sample(
        state: &crate::strip::StripState,
    ) -> tinshell_dock::render::BatterySample {
        state
            .render_cells()
            .into_iter()
            .find(|cell| cell.name == "battery")
            .and_then(|cell| match cell.visual {
                Some(tinshell_dock::render::LiveVisual::Battery(sample)) => Some(sample),
                _ => None,
            })
            .expect("open battery sample")
    }

    struct FakeAuth {
        report: PamReport,
    }

    impl Authenticator for FakeAuth {
        fn authenticate(&mut self, _username: &str, _password: &str) -> PamReport {
            self.report.clone()
        }
    }

    #[test]
    fn greeter_registers_ping_and_build_report() {
        let environment = env();
        let dir = environment
            .paths
            .greeter_dir
            .parent()
            .unwrap()
            .to_path_buf();
        let stamp_path = environment
            .paths
            .cache_home
            .join("tinshell-v2/build-stamp.json");
        std::fs::create_dir_all(stamp_path.parent().unwrap()).unwrap();
        std::fs::write(&stamp_path, r#"{"fingerprint": "abc123"}"#).unwrap();
        let mut app = GreeterApp::mount(environment, RunMode::PreviewLogin, &[]).unwrap();
        let registry = app.register_commands();
        assert!(registry.has_route("greeter", &["ping"]));
        assert!(registry.has_route("greeter", &["debug", "build"]));
        assert!(registry.has_route("greeter", &["status"]));
        assert!(registry.has_route("greeter", &["quit"]));
        assert_eq!(
            registry.invoke(&mut app, &["greeter".into(), "ping".into()]),
            Reply::text("pong")
        );
        let build = registry.invoke(
            &mut app,
            &["greeter".into(), "debug".into(), "build".into()],
        );
        let Reply::Text { text } = build else {
            panic!("expected build text reply");
        };
        assert!(text.starts_with("product: preview\n"));
        assert!(text.contains("\nartifact: "));
        assert!(text.contains("\nstamp: abc123\n"));
        assert!(text.contains(&format!("\nstampPath: {}", stamp_path.display())));
        let status = registry.invoke(&mut app, &["greeter".into(), "status".into()]);
        match status {
            Reply::Json { value } => {
                assert_eq!(value["product"], "preview");
                assert_eq!(value["preview"], true);
                assert!(value.get("password").is_none());
            }
            other => panic!("expected status JSON, got {other:?}"),
        }
        assert_eq!(
            registry.invoke(&mut app, &["greeter".into(), "quit".into()]),
            Reply::text("quitting")
        );
        assert!(app.quit_requested);
        assert!(GreeterApp::mount(env(), RunMode::Login, &["extra".into()]).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn service_dispatches_greeter_routes_and_quit_call() {
        let environment = env();
        let dir = environment
            .paths
            .greeter_dir
            .parent()
            .unwrap()
            .to_path_buf();
        let app = GreeterApp::mount_with_sessions(
            environment,
            RunMode::PreviewLogin,
            &[],
            vec![session()],
        )
        .unwrap();
        let mut service = app.service().unwrap();
        let ping = Request::new(
            1,
            Call::Invoke {
                argv: vec!["greeter".into(), "ping".into()],
            },
        );
        let (response, quit) = service.handle_request(&ping);
        assert!(!quit);
        assert_eq!(response.reply, Reply::text("pong"));
        let quit_request = Request::new(2, Call::Quit);
        let (response, should_quit) = service.handle_request(&quit_request);
        assert!(should_quit);
        assert_eq!(response.reply, Reply::text("ok"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn preview_submit_reports_without_starting_a_session_or_writing_last_user() {
        let environment = env();
        let dir = environment
            .paths
            .greeter_dir
            .parent()
            .unwrap()
            .to_path_buf();
        let greeter_dir = environment.paths.greeter_dir.clone();
        let mut app = GreeterApp::mount_with_sessions(
            environment,
            RunMode::PreviewLogin,
            &[],
            vec![session()],
        )
        .unwrap();
        app.card.user.set_text("alice");
        let message = app.submit_preview().unwrap();
        assert_eq!(message, "Preview: would start Hyprland as alice");
        assert!(!app.card.busy);
        assert!(!greeter_dir.join("last-user").exists());
        assert!(!app.take_handoff_request());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn output_events_add_lock_surfaces_and_each_window_renders_its_size() {
        let environment = env();
        let dir = environment
            .paths
            .greeter_dir
            .parent()
            .unwrap()
            .to_path_buf();
        let mut app =
            GreeterApp::mount_with_sessions(environment, RunMode::Lock, &[], vec![]).unwrap();
        for id in [1u32, 2] {
            let event = OutputEvent {
                output: tinshell_app::OutputInfo {
                    id: tinshell_app::OutputId(id),
                    ..Default::default()
                },
                change: OutputChange::Added,
            };
            app.output_event(&event);
        }
        assert_eq!(app.window_specs().len(), 2);
        let first = app.render_window("greeter-0", 800, 600, 1.0).unwrap();
        assert_eq!((first.width(), first.height()), (800, 600));
        let second = app.render_window("greeter-1", 1024, 768, 1.0).unwrap();
        assert_eq!((second.width(), second.height()), (1024, 768));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn output_hotplug_removes_and_adds_lock_bindings_with_stable_keys() {
        let environment = env();
        let dir = environment
            .paths
            .greeter_dir
            .parent()
            .unwrap()
            .to_path_buf();
        let mut app =
            GreeterApp::mount_with_sessions(environment, RunMode::Lock, &[], vec![]).unwrap();
        for id in [1u32, 2] {
            app.output_event(&OutputEvent {
                output: tinshell_app::OutputInfo {
                    id: tinshell_app::OutputId(id),
                    ..Default::default()
                },
                change: OutputChange::Added,
            });
        }
        let keys: Vec<String> = app
            .window_bindings()
            .into_iter()
            .map(|binding| binding.key)
            .collect();
        assert_eq!(keys, vec!["greeter-0", "greeter-1"]);
        app.window_event(
            "greeter-0",
            &WindowEvent::Configure {
                window: tinshell_app::WindowId(1),
                width: 800,
                height: 600,
            },
        );
        app.output_event(&OutputEvent {
            output: tinshell_app::OutputInfo {
                id: tinshell_app::OutputId(1),
                ..Default::default()
            },
            change: OutputChange::Removed,
        });
        let keys: Vec<String> = app
            .window_bindings()
            .into_iter()
            .map(|binding| binding.key)
            .collect();
        assert_eq!(keys, vec!["greeter-1"]);
        assert!(!app.window_sizes.contains_key("greeter-0"));
        assert_eq!(app.window_specs().len(), 1);
        app.output_event(&OutputEvent {
            output: tinshell_app::OutputInfo {
                id: tinshell_app::OutputId(3),
                ..Default::default()
            },
            change: OutputChange::Added,
        });
        let keys: Vec<String> = app
            .window_bindings()
            .into_iter()
            .map(|binding| binding.key)
            .collect();
        assert_eq!(keys, vec!["greeter-1", "greeter-2"]);
        let rendered = app.render_window("greeter-2", 1024, 768, 1.0).unwrap();
        assert_eq!((rendered.width(), rendered.height()), (1024, 768));
        let _ = std::fs::remove_dir_all(dir);
    }

    fn char_key_event(ch: char) -> WindowEvent {
        WindowEvent::Key {
            window: tinshell_app::WindowId(1),
            keycode: 0,
            keysym: Some(ch as u32),
            utf8: Some(ch.to_string()),
            pressed: true,
            modifiers: tinshell_app::KeyModifiers::default(),
        }
    }

    #[test]
    fn lock_cards_keep_independent_password_and_focus_state_per_output() {
        let environment = env();
        let dir = environment
            .paths
            .greeter_dir
            .parent()
            .unwrap()
            .to_path_buf();
        let mut app =
            GreeterApp::mount_with_sessions(environment, RunMode::Lock, &[], vec![]).unwrap();
        for id in [1u32, 2] {
            app.output_event(&OutputEvent {
                output: tinshell_app::OutputInfo {
                    id: tinshell_app::OutputId(id),
                    ..Default::default()
                },
                change: OutputChange::Added,
            });
        }
        app.window_event(
            "greeter-0",
            &WindowEvent::Configure {
                window: tinshell_app::WindowId(1),
                width: 800,
                height: 600,
            },
        );
        app.window_event(
            "greeter-1",
            &WindowEvent::Configure {
                window: tinshell_app::WindowId(2),
                width: 1024,
                height: 768,
            },
        );
        app.window_event("greeter-0", &char_key_event('a'));
        app.window_event("greeter-1", &char_key_event('b'));
        app.window_event("greeter-1", &char_key_event('c'));
        assert_eq!(app.card_for_window("greeter-0").password.text(), "a");
        assert_eq!(app.card_for_window("greeter-1").password.text(), "bc");
        assert_ne!(
            app.card_for_window("greeter-0").password.text(),
            app.card_for_window("greeter-1").password.text()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn failed_lock_card_render_paints_the_minimal_fallback_surface() {
        let environment = env();
        let dir = environment
            .paths
            .greeter_dir
            .parent()
            .unwrap()
            .to_path_buf();
        let mut app =
            GreeterApp::mount_with_sessions(environment, RunMode::Lock, &[], vec![]).unwrap();
        for id in [1u32, 2] {
            app.output_event(&OutputEvent {
                output: tinshell_app::OutputInfo {
                    id: tinshell_app::OutputId(id),
                    ..Default::default()
                },
                change: OutputChange::Added,
            });
        }
        let mut normal = app.render_window("greeter-1", 800, 600, 1.0).unwrap();
        let normal_pixels = normal.data().unwrap().to_vec();
        app.lock_render_failures
            .insert("greeter-1".to_string(), "card broken".to_string());
        let mut fallback = app.render_window("greeter-1", 800, 600, 1.0).unwrap();
        assert_eq!((fallback.width(), fallback.height()), (800, 600));
        let fallback_pixels = fallback.data().unwrap().to_vec();
        assert_ne!(normal_pixels, fallback_pixels);
        let mut again = app.render_window("greeter-1", 800, 600, 1.0).unwrap();
        assert_eq!(fallback_pixels, again.data().unwrap().to_vec());
        let plan = app.lock_surface_plans.get("greeter-1").unwrap();
        assert!(plan.is_minimal());
        assert_eq!(plan.error(), Some("card broken"));
        app.lock_render_failures.remove("greeter-1");
        let mut recovered = app.render_window("greeter-1", 800, 600, 1.0).unwrap();
        assert_eq!(normal_pixels, recovered.data().unwrap().to_vec());
        assert!(!app.lock_surface_plans.contains_key("greeter-1"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn lock_render_failure_stays_isolated_to_one_output() {
        let environment = env();
        let dir = environment
            .paths
            .greeter_dir
            .parent()
            .unwrap()
            .to_path_buf();
        let mut app =
            GreeterApp::mount_with_sessions(environment, RunMode::Lock, &[], vec![]).unwrap();
        for id in [1u32, 2] {
            app.output_event(&OutputEvent {
                output: tinshell_app::OutputInfo {
                    id: tinshell_app::OutputId(id),
                    ..Default::default()
                },
                change: OutputChange::Added,
            });
        }
        app.window_event("greeter-0", &char_key_event('a'));
        app.window_event("greeter-1", &char_key_event('b'));
        let mut normal0 = app.render_window("greeter-0", 800, 600, 1.0).unwrap();
        let normal0_pixels = normal0.data().unwrap().to_vec();
        let mut normal1 = app.render_window("greeter-1", 1024, 768, 1.0).unwrap();
        let normal1_pixels = normal1.data().unwrap().to_vec();
        app.lock_render_failures
            .insert("greeter-0".to_string(), "card broken".to_string());
        let mut fallback0 = app.render_window("greeter-0", 800, 600, 1.0).unwrap();
        let fallback0_pixels = fallback0.data().unwrap().to_vec();
        assert_eq!((fallback0.width(), fallback0.height()), (800, 600));
        assert_ne!(fallback0_pixels, normal0_pixels);
        assert!(app.lock_surface_plans["greeter-0"].is_minimal());
        let mut still1 = app.render_window("greeter-1", 1024, 768, 1.0).unwrap();
        assert_eq!(still1.data().unwrap().to_vec(), normal1_pixels);
        assert!(!app.lock_surface_plans.contains_key("greeter-1"));
        assert_eq!(app.card_for_window("greeter-0").password.text(), "a");
        assert_eq!(app.card_for_window("greeter-1").password.text(), "b");
        app.lock_render_failures.remove("greeter-0");
        let mut recovered0 = app.render_window("greeter-0", 800, 600, 1.0).unwrap();
        assert_eq!(recovered0.data().unwrap().to_vec(), normal0_pixels);
        assert!(!app.lock_surface_plans.contains_key("greeter-0"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn lock_pointer_events_route_to_the_hovered_output_card() {
        let environment = env();
        let dir = environment
            .paths
            .greeter_dir
            .parent()
            .unwrap()
            .to_path_buf();
        let mut app =
            GreeterApp::mount_with_sessions(environment, RunMode::Lock, &[], vec![]).unwrap();
        for id in [1u32, 2] {
            app.output_event(&OutputEvent {
                output: tinshell_app::OutputInfo {
                    id: tinshell_app::OutputId(id),
                    ..Default::default()
                },
                change: OutputChange::Added,
            });
        }
        app.window_event(
            "greeter-0",
            &WindowEvent::Configure {
                window: tinshell_app::WindowId(1),
                width: 800,
                height: 600,
            },
        );
        app.window_event(
            "greeter-1",
            &WindowEvent::Configure {
                window: tinshell_app::WindowId(2),
                width: 1024,
                height: 768,
            },
        );
        let layout1 = app.card_layout_for_key("greeter-1");
        let eye = layout1.eye;
        app.window_event(
            "greeter-1",
            &WindowEvent::Pointer {
                window: tinshell_app::WindowId(2),
                kind: PointerKind::Motion,
                source: tinshell_app::InputSource::Pointer,
                x: eye.x + eye.width / 2.0,
                y: eye.y + eye.height / 2.0,
            },
        );
        assert!(app.card_for_window("greeter-1").hovered.is_some());
        assert!(app.card_for_window("greeter-0").hovered.is_none());
        app.window_event(
            "greeter-1",
            &WindowEvent::Pointer {
                window: tinshell_app::WindowId(2),
                kind: PointerKind::Release(0x110),
                source: tinshell_app::InputSource::Pointer,
                x: eye.x + eye.width / 2.0,
                y: eye.y + eye.height / 2.0,
            },
        );
        assert!(app.card_for_window("greeter-1").password_visible());
        assert!(!app.card_for_window("greeter-0").password_visible());
        let layout0 = app.card_layout_for_key("greeter-0");
        let field = layout0.password_field;
        app.window_event(
            "greeter-0",
            &WindowEvent::Pointer {
                window: tinshell_app::WindowId(1),
                kind: PointerKind::Release(0x110),
                source: tinshell_app::InputSource::Pointer,
                x: field.x + field.width / 2.0,
                y: field.y + field.height / 2.0,
            },
        );
        assert_eq!(
            app.card_for_window("greeter-0").focus,
            crate::login::CardFocus::Password
        );
        assert_eq!(
            app.card_for_window("greeter-1").focus,
            crate::login::CardFocus::Password
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn lock_close_event_marks_the_lock_failed_and_quits() {
        let environment = env();
        let dir = environment
            .paths
            .greeter_dir
            .parent()
            .unwrap()
            .to_path_buf();
        let mut app =
            GreeterApp::mount_with_sessions(environment, RunMode::Lock, &[], vec![]).unwrap();
        app.window_event("greeter-0", &WindowEvent::Close(tinshell_app::WindowId(1)));
        assert!(app.quit_requested);
        assert!(app.lock.is_failed());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn lock_wallpaper_queries_syncs_in_place_and_paints_the_backdrop() {
        let environment = env();
        let dir = environment
            .paths
            .greeter_dir
            .parent()
            .unwrap()
            .to_path_buf();
        let paths = environment.paths.clone();
        std::fs::create_dir_all(&paths.greeter_dir).unwrap();
        let source = dir.join("current.png");
        std::fs::write(&source, b"new-wallpaper").unwrap();
        let destination = crate::window::greeter_wallpaper_path(&paths);
        std::fs::write(&destination, b"old-longer-wallpaper-bytes").unwrap();
        let mut app =
            GreeterApp::mount_with_sessions(environment, RunMode::Lock, &[], vec![]).unwrap();
        let source_text = source.to_string_lossy().to_string();
        let queried = app.prepare_lock_wallpaper_with(&mut |argv| {
            assert_eq!(argv, ["awww", "query"]);
            Some(format!("currently displaying: image: {source_text}\n"))
        });
        assert_eq!(queried.as_deref(), Some(source.as_path()));
        assert_eq!(app.wallpaper_path.as_deref(), Some(source.as_path()));
        assert_eq!(std::fs::read(&destination).unwrap(), b"new-wallpaper");
        let none = app.prepare_lock_wallpaper_with(&mut |_| None);
        assert!(none.is_none());
        let preview =
            GreeterApp::mount_with_sessions(env(), RunMode::PreviewLock, &[], vec![]).unwrap();
        assert!(preview.wallpaper_path.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn preview_lock_submit_reports_unlock_message_without_pam() {
        let environment = env();
        let dir = environment
            .paths
            .greeter_dir
            .parent()
            .unwrap()
            .to_path_buf();
        let mut app =
            GreeterApp::mount_with_sessions(environment, RunMode::PreviewLock, &[], vec![])
                .unwrap();
        app.card.user.set_text("owner");
        let message = app.submit_preview().unwrap();
        assert_eq!(message, "Preview: unlock (PAM not invoked)");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn login_submit_writes_last_user_and_sets_handoff_on_success() {
        let environment = env();
        let dir = environment
            .paths
            .greeter_dir
            .parent()
            .unwrap()
            .to_path_buf();
        let last_user_path = environment.paths.greeter_last_user_path();
        let mut app =
            GreeterApp::mount_with_sessions(environment, RunMode::Login, &[], vec![session()])
                .unwrap();
        app.card.user.set_text("alice");
        app.card.password.set_text("secret");
        let mut transport = FakeTransport {
            responses: vec![
                Response::AuthMessage {
                    auth_message_type: tinshell_services::greetd::AuthMessageType::Secret,
                    auth_message: "Password:".into(),
                },
                Response::Success,
                Response::Success,
            ],
            requests: Vec::new(),
        };
        let outcome = app.submit_login_with(&mut transport).unwrap();
        assert!(matches!(outcome, LoginOutcome::SessionStarted { .. }));
        assert_eq!(std::fs::read_to_string(&last_user_path).unwrap(), "alice\n");
        assert_eq!(
            app.card.status.as_ref().map(|status| status.text.as_str()),
            Some("Logging in...")
        );
        assert!(app.take_handoff_request());
        assert!(!app.take_handoff_request());
        assert_eq!(app.card.last_user, "alice");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn lock_submit_uses_injected_pam_and_defers_quit() {
        let environment = env();
        let dir = environment
            .paths
            .greeter_dir
            .parent()
            .unwrap()
            .to_path_buf();
        let mut app =
            GreeterApp::mount_with_sessions(environment, RunMode::Lock, &[], vec![]).unwrap();
        app.card.user.set_text("owner");
        app.card.password.set_text("wrong");
        let mut auth = FakeAuth {
            report: PamReport {
                outcome: PamOutcome::AuthFailed,
                code: 7,
                message: "Authentication failure".into(),
            },
        };
        let outcome = app.submit_lock_with(&mut auth).unwrap();
        assert!(matches!(outcome, LockAuthOutcome::Failed(_)));
        assert!(app.card.error_state);
        assert!(!app.card.busy);
        app.card.password.set_text("secret");
        let mut ok = FakeAuth {
            report: PamReport {
                outcome: PamOutcome::Success,
                code: 0,
                message: "success".into(),
            },
        };
        let outcome = app.submit_lock_with(&mut ok).unwrap();
        assert_eq!(outcome, LockAuthOutcome::Unlocked);
        assert_eq!(app.unlock_effect(), LockEffect::DeferQuit);
        assert!(app.take_deferred_quit());
        assert!(!app.env.paths.greeter_last_user_path().exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn backend_values_gate_strip_cells_and_keep_power_visible() {
        let environment = env();
        let dir = environment
            .paths
            .greeter_dir
            .parent()
            .unwrap()
            .to_path_buf();
        let mut app =
            GreeterApp::mount_with_sessions(environment, RunMode::Login, &[], vec![session()])
                .unwrap();
        let visible = app.strip.state.visible_names();
        assert!(visible.contains(&"power".to_string()));
        assert!(!visible.contains(&"battery".to_string()));
        app.apply_strip_value(
            "battery",
            "batteryState",
            &json!({"percentage": 70, "status": "Discharging"}),
        );
        app.apply_strip_value("brightness", "brightnessState", &json!({"screen": 60}));
        let visible = app.strip.state.visible_names();
        assert!(visible.contains(&"battery".to_string()));
        assert!(visible.contains(&"brightness".to_string()));
        app.apply_strip_value(
            "mpris",
            "mprisState",
            &json!({"event": [{
                "noPlayer": false,
                "playing": true,
                "player": "spotify",
                "title": "Track One",
                "artist": "Artist",
                "positionUs": 30_000_000,
                "lengthUs": 100_000_000,
                "sampledAtUs": 1
            }]}),
        );
        let visible = app.strip.state.visible_names();
        assert!(visible.contains(&"media".to_string()));
        assert!(visible.contains(&"volume".to_string()));
        let media = app.strip.state.samples.get("media").unwrap();
        assert!(media.available);
        assert_eq!(media.glyph.as_deref(), Some("pause"));
        assert_eq!(media.percent, Some(30.0));
        assert_eq!(app.strip.state.media.player, "spotify");
        assert_eq!(app.strip.state.media.title, "Track One");
        assert!(app.strip.state.media.playing);
        assert!(!app.strip.state.media.no_player);
        let cells = app.strip.state.render_cells();
        assert!(cells.iter().any(|cell| {
            cell.name == "media"
                && matches!(
                    cell.visual,
                    Some(tinshell_dock::render::LiveVisual::Step(ref step))
                        if matches!(
                            step.icon,
                            tinshell_dock::live::StepIcon::Media { playing: true, .. }
                        )
                )
        }));
        app.apply_strip_value(
            "mpris",
            "mprisState",
            &json!({"event": [{
                "noPlayer": true,
                "playing": false,
                "player": "",
                "title": "",
                "artist": "",
                "positionUs": 0,
                "lengthUs": 0,
                "sampledAtUs": 2
            }]}),
        );
        let visible = app.strip.state.visible_names();
        assert!(!visible.contains(&"media".to_string()));
        assert!(!visible.contains(&"volume".to_string()));
        assert!(visible.contains(&"power".to_string()));
        assert!(app.strip.state.media.no_player);
        assert_eq!(
            app.strip
                .state
                .cells
                .iter()
                .find(|cell| cell.name == "media")
                .map(|cell| cell.deactivated),
            Some(true)
        );
        assert_eq!(
            app.strip.state.samples.get("media").map(|s| s.available),
            Some(false)
        );
        app.apply_strip_value("volume", "volumeState", &json!({"available": false}));
        assert_eq!(
            app.strip.state.samples.get("volume").map(|s| s.available),
            Some(false)
        );
        let png = app.render_png(1.0).unwrap();
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));
        assert!(app.refresh_local_strip(1_000));
        assert!(!app.refresh_local_strip(1_500));
        assert!(app.refresh_local_strip(2_000));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn poll_session_socket_unwraps_envelopes_for_no_player_and_playing() {
        use std::os::unix::net::UnixListener;
        use tinshell_ipc::applets::{AppletEnvelope, ClientFrame, ServerFrame};

        let environment = env();
        let dir = environment
            .paths
            .greeter_dir
            .parent()
            .unwrap()
            .to_path_buf();
        std::fs::create_dir_all(&dir).unwrap();
        let mut app =
            GreeterApp::mount_with_sessions(environment, RunMode::Lock, &[], vec![]).unwrap();
        let socket = dir.join("applets-test.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let replies = [
            json!({"event": [{
                "noPlayer": true,
                "playing": false,
                "player": "",
                "title": "",
                "artist": "",
                "positionUs": 0,
                "lengthUs": 0,
                "sampledAtUs": 1
            }]}),
            json!({"event": [{
                "noPlayer": false,
                "playing": true,
                "player": "mpv",
                "title": "Episode",
                "artist": "Show",
                "positionUs": 10_000_000,
                "lengthUs": 40_000_000,
                "sampledAtUs": 2
            }]}),
        ];
        let server = std::thread::spawn(move || {
            for reply in replies {
                let (mut stream, _) = listener.accept().unwrap();
                let hello = tinshell_ipc::read_frame::<_, ClientFrame>(
                    &mut stream,
                    tinshell_ipc::MAX_FRAME_BYTES,
                )
                .unwrap();
                let ClientFrame::Hello { id, proto } = hello else {
                    panic!("expected hello");
                };
                tinshell_ipc::write_frame(
                    &mut stream,
                    &ServerFrame::Hello {
                        id,
                        proto,
                        pid: 1,
                        user: "greeter".into(),
                        build: None,
                    },
                    tinshell_ipc::MAX_FRAME_BYTES,
                )
                .unwrap();
                let request = tinshell_ipc::read_frame::<_, ClientFrame>(
                    &mut stream,
                    tinshell_ipc::MAX_FRAME_BYTES,
                )
                .unwrap();
                let ClientFrame::Request {
                    id, domain, member, ..
                } = request
                else {
                    panic!("expected request");
                };
                assert_eq!((domain.as_str(), member.as_str()), ("mpris", "mprisState"));
                tinshell_ipc::write_frame(
                    &mut stream,
                    &ServerFrame::Reply {
                        id,
                        envelope: AppletEnvelope::ok(reply),
                    },
                    tinshell_ipc::MAX_FRAME_BYTES,
                )
                .unwrap();
            }
        });
        app.session_socket = crate::strip::SessionSocketClient::new(&socket)
            .with_timeout(std::time::Duration::from_secs(3));

        assert!(app.poll_session_socket());
        assert!(app.strip.state.media.no_player);
        assert!(
            !app.strip
                .state
                .visible_names()
                .contains(&"media".to_string())
        );
        assert!(
            !app.strip
                .state
                .visible_names()
                .contains(&"volume".to_string())
        );
        let media_cell = app
            .strip
            .state
            .cells
            .iter()
            .find(|cell| cell.name == "media")
            .unwrap();
        assert!(media_cell.deactivated);

        assert!(app.poll_session_socket());
        assert!(!app.strip.state.media.no_player);
        assert!(app.strip.state.media.playing);
        assert_eq!(app.strip.state.media.player, "mpv");
        assert_eq!(app.strip.state.media.title, "Episode");
        let visible = app.strip.state.visible_names();
        assert!(visible.contains(&"media".to_string()));
        assert!(visible.contains(&"volume".to_string()));
        server.join().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn volume_probe_is_requested_only_as_a_safety_poll() {
        use tinshell_applets::domains::Domain;

        struct CountingVolume {
            calls: Arc<AtomicUsize>,
        }
        impl Domain for CountingVolume {
            fn name(&self) -> &'static str {
                "volume"
            }
            fn members(&self) -> &'static [&'static str] {
                &["volumeState"]
            }
            fn call(
                &mut self,
                _member: &str,
                _args: &[Value],
            ) -> Result<Value, tinshell_ipc::applets::AppletError> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Ok(json!({"available": true, "volume": 40, "muted": false, "kind": "speaker"}))
            }
        }

        let environment = env();
        let dir = environment
            .paths
            .greeter_dir
            .parent()
            .unwrap()
            .to_path_buf();
        let mut app =
            GreeterApp::mount_with_sessions(environment, RunMode::Lock, &[], vec![]).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        app.backend.register_domain(Box::new(CountingVolume {
            calls: Arc::clone(&calls),
        }));
        assert!(app.refresh_local_strip(1_000));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        for now in [2_000, 3_000, 4_000, 5_000] {
            assert!(app.refresh_local_strip(now));
            assert_eq!(calls.load(Ordering::SeqCst), 1);
        }
        assert!(app.refresh_local_strip(6_000));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn greeter_battery_reads_live_sysfs_threshold_over_stale_store() {
        let environment = env();
        let dir = environment
            .paths
            .greeter_dir
            .parent()
            .unwrap()
            .to_path_buf();
        let mut app = GreeterApp::mount_with_sessions(
            environment,
            RunMode::PreviewLogin,
            &[],
            vec![session()],
        )
        .unwrap();
        app.backend.register_domain(Box::new(FakeBatteryDomain {
            percentage: 46.0,
            stored: Some(100.0),
        }));
        app.backend.register_domain(Box::new(FakeFsDomain {
            threshold: Some("50\n".to_string()),
        }));
        app.backend.register_domain(Box::new(FakeVolumeDomain));
        isolate_strip_paths(&mut app, &dir);

        assert!(app.refresh_local_strip(1_000));
        assert!(
            app.strip
                .state
                .visible_names()
                .contains(&"battery".to_string())
        );
        app.strip.state.open_panel("battery");
        app.advance_strip(1_300);
        let sample = open_battery_sample(&app.strip.state);
        assert_eq!(sample.percentage, 46.0);
        assert_eq!(sample.value, 50.0);
        assert_eq!(sample.text_value, 50.0);
        assert_eq!(sample.cap, Some(50.0));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn greeter_battery_threshold_falls_back_to_store_when_sysfs_unreadable() {
        let environment = env();
        let dir = environment
            .paths
            .greeter_dir
            .parent()
            .unwrap()
            .to_path_buf();
        let mut app = GreeterApp::mount_with_sessions(
            environment,
            RunMode::PreviewLogin,
            &[],
            vec![session()],
        )
        .unwrap();
        app.backend.register_domain(Box::new(FakeBatteryDomain {
            percentage: 46.0,
            stored: Some(60.0),
        }));
        app.backend
            .register_domain(Box::new(FakeFsDomain { threshold: None }));
        app.backend.register_domain(Box::new(FakeVolumeDomain));
        isolate_strip_paths(&mut app, &dir);

        assert!(app.refresh_local_strip(1_000));
        app.strip.state.open_panel("battery");
        app.advance_strip(1_300);
        let sample = open_battery_sample(&app.strip.state);
        assert_eq!(sample.value, 60.0);
        assert_eq!(sample.text_value, 60.0);
        assert_eq!(sample.cap, Some(60.0));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn greeter_battery_threshold_defaults_unverified_when_sources_missing() {
        let environment = env();
        let dir = environment
            .paths
            .greeter_dir
            .parent()
            .unwrap()
            .to_path_buf();
        let mut app = GreeterApp::mount_with_sessions(
            environment,
            RunMode::PreviewLogin,
            &[],
            vec![session()],
        )
        .unwrap();
        app.backend.register_domain(Box::new(FakeBatteryDomain {
            percentage: 46.0,
            stored: None,
        }));
        app.backend
            .register_domain(Box::new(FakeFsDomain { threshold: None }));
        app.backend.register_domain(Box::new(FakeVolumeDomain));
        isolate_strip_paths(&mut app, &dir);

        assert!(app.refresh_local_strip(1_000));
        app.strip.state.open_panel("battery");
        app.advance_strip(1_300);
        let sample = open_battery_sample(&app.strip.state);
        assert_eq!(sample.value, 100.0);
        assert_eq!(sample.text_value, 100.0);
        assert_eq!(sample.cap, None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn window_specs_follow_the_run_mode_and_development_names() {
        let environment = env();
        let dir = environment
            .paths
            .greeter_dir
            .parent()
            .unwrap()
            .to_path_buf();
        let login =
            GreeterApp::mount_with_sessions(environment.clone(), RunMode::Login, &[], vec![])
                .unwrap();
        let specs = login.window_specs();
        assert_eq!(specs.len(), 1);
        match &specs[0].kind {
            WindowKind::Layer(layer) => {
                assert!(layer.namespace.starts_with("tinshell-v2-dev-"));
                assert_eq!(
                    layer.keyboard,
                    tinshell_window::KeyboardInteractivity::Exclusive
                );
            }
            other => panic!("expected layer window, got {other:?}"),
        }
        let mut lock =
            GreeterApp::mount_with_sessions(environment.clone(), RunMode::Lock, &[], vec![])
                .unwrap();
        lock.set_outputs(vec!["DP-1".into(), "HDMI-A-1".into()]);
        let specs = lock.window_specs();
        assert_eq!(specs.len(), 2);
        assert!(matches!(specs[0].kind, WindowKind::SessionLock(_)));
        let preview =
            GreeterApp::mount_with_sessions(environment, RunMode::PreviewLogin, &[], vec![])
                .unwrap();
        let specs = preview.window_specs();
        match &specs[0].kind {
            WindowKind::Xdg { app_id, title, .. } => {
                assert!(app_id.starts_with("io.Astal.greeter.v2dev."));
                assert_eq!(title, crate::window::PREVIEW_TITLE);
            }
            other => panic!("expected xdg window, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn window_application_exposes_bindings_renders_and_tracks_configure() {
        let environment = env();
        let dir = environment
            .paths
            .greeter_dir
            .parent()
            .unwrap()
            .to_path_buf();
        let mut app = GreeterApp::mount_with_sessions(
            environment,
            RunMode::PreviewLogin,
            &[],
            vec![session()],
        )
        .unwrap();
        let bindings = app.window_bindings();
        assert_eq!(bindings.len(), 1);
        assert_eq!(bindings[0].key, "greeter-0");
        let surface = app.render_window(&bindings[0].key, 440, 600, 1.0).unwrap();
        assert!(surface.width() > 0 && surface.height() > 0);
        app.window_event(
            &bindings[0].key,
            &WindowEvent::Configure {
                window: tinshell_app::WindowId(1),
                width: 900,
                height: 620,
            },
        );
        assert_eq!(app.screen_size, (900.0, 620.0));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn keyboard_and_pointer_events_route_through_card_actions() {
        let environment = env();
        let dir = environment
            .paths
            .greeter_dir
            .parent()
            .unwrap()
            .to_path_buf();
        let mut app = GreeterApp::mount_with_sessions(
            environment,
            RunMode::PreviewLogin,
            &[],
            vec![session()],
        )
        .unwrap();
        app.card.user.set_text("");
        let mods = Modifiers::default();
        assert_eq!(
            app.route_key(Key::Character('a'), &mods, false),
            CardAction::None
        );
        assert_eq!(app.card.user.text(), "a");
        let eye_point = crate::render::widget_centre(
            &app.card_layout(),
            tinshell_ui::WidgetId(crate::render::ID_EYE),
        )
        .unwrap();
        assert_eq!(
            app.route_click(eye_point),
            CardAction::PasswordVisibility(true)
        );
        app.route_pointer_move(eye_point);
        assert_eq!(
            app.card.hovered,
            Some(tinshell_ui::WidgetId(crate::render::ID_EYE))
        );
        app.route_pointer_leave();
        assert!(app.card.hovered.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn window_pointer_events_drive_strip_panels_and_keep_card_clicks() {
        let environment = env();
        let dir = environment
            .paths
            .greeter_dir
            .parent()
            .unwrap()
            .to_path_buf();
        let mut app = GreeterApp::mount_with_sessions(
            environment,
            RunMode::PreviewLogin,
            &[],
            vec![session()],
        )
        .unwrap();
        let actions: Arc<std::sync::Mutex<Vec<StripAction>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let captured = actions.clone();
        app.strip_action_sink = Some(Box::new(move |action| {
            captured.lock().unwrap().push(action.clone());
        }));
        let key = app.window_bindings()[0].key.clone();
        let (width, height) = app.screen_size;
        let margin = app.settings.dock_margin_bottom;
        let (origin_x, origin_y) = app.strip.state.strip_origin(width, height, margin);
        let config = DockConfig::default();
        let geometry = tinshell_dock::layout::dock_geometry("bottom-middle", &config.layout);
        let icon_size = config.layout.icon_size;
        let power_x = origin_x + icon_size / 2.0;
        let power_y = origin_y + (config.layout.pill_height - icon_size) + icon_size / 2.0;
        let pointer = |kind: PointerKind, x: f64, y: f64| WindowEvent::Pointer {
            window: tinshell_app::WindowId(1),
            kind,
            source: tinshell_app::InputSource::Pointer,
            x,
            y,
        };
        let closed_frame = app.render_png(1.0).unwrap();
        app.window_event(&key, &pointer(PointerKind::Press(0x110), power_x, power_y));
        assert_eq!(app.strip.state.panel_name(), Some("power"));
        let start = app.strip.state.now_ms();
        app.advance_strip(start + config.timing.pill_anim as u64 + 1);
        let open_frame = app.render_png(1.0).unwrap();
        assert_ne!(closed_frame, open_frame);
        app.window_event(
            &key,
            &pointer(PointerKind::Release(0x110), power_x, power_y),
        );
        assert!(actions.lock().unwrap().is_empty());

        let shutdown_y = origin_y
            + tinshell_dock::panels::value_to_icon_centre_y(&config, &geometry, 2.0, 0.0, 3.0);
        app.window_event(
            &key,
            &pointer(PointerKind::Press(0x110), power_x, shutdown_y),
        );
        app.window_event(
            &key,
            &pointer(PointerKind::Release(0x110), power_x, shutdown_y),
        );
        assert_eq!(
            actions.lock().unwrap().as_slice(),
            &[StripAction::Power("reboot".into())]
        );

        let eye_point = crate::render::widget_centre(
            &app.card_layout(),
            tinshell_ui::WidgetId(crate::render::ID_EYE),
        )
        .unwrap();
        app.window_event(
            &key,
            &pointer(PointerKind::Release(0x110), eye_point.x, eye_point.y),
        );
        assert!(app.card.password_visible());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn strip_pointer_open_schedules_strip_frame_deadlines_and_settles() {
        let environment = env();
        let dir = environment
            .paths
            .greeter_dir
            .parent()
            .unwrap()
            .to_path_buf();
        let mut app = GreeterApp::mount_with_sessions(
            environment,
            RunMode::PreviewLogin,
            &[],
            vec![session()],
        )
        .unwrap();
        let key = app.window_bindings()[0].key.clone();
        let (width, height) = app.screen_size;
        let margin = app.settings.dock_margin_bottom;
        let (origin_x, origin_y) = app.strip.state.strip_origin(width, height, margin);
        let config = DockConfig::default();
        let icon_size = config.layout.icon_size;
        let power_x = origin_x + icon_size / 2.0;
        let power_y = origin_y + (config.layout.pill_height - icon_size) + icon_size / 2.0;
        let pointer = |kind: PointerKind, x: f64, y: f64| WindowEvent::Pointer {
            window: tinshell_app::WindowId(1),
            kind,
            source: tinshell_app::InputSource::Pointer,
            x,
            y,
        };
        let start = app.strip.state.now_ms();
        app.window_event(&key, &pointer(PointerKind::Press(0x110), power_x, power_y));
        assert_eq!(app.strip.state.panel_name(), Some("power"));
        assert!(app.strip.state.panel.is_animating());
        let mut deadline = app
            .next_strip_deadline_ms()
            .expect("strip open frame deadline");
        assert!(deadline > start);
        let mut frames = 0usize;
        while app.strip.state.panel.is_animating() {
            assert!(frames < 100, "open animation did not settle");
            app.advance_strip(deadline);
            frames += 1;
            let growth = app.strip.state.panel.growth;
            if app.strip.state.panel.is_animating() {
                assert!(growth > 0.0 && growth < 1.0);
                deadline = app
                    .next_strip_deadline_ms()
                    .expect("strip open frame deadline");
            } else {
                assert_eq!(growth, 1.0);
            }
        }
        let open_end = start + config.timing.pill_anim as u64;
        assert_eq!(deadline, open_end);
        assert!(frames >= 17, "strip open frames {frames}");
        assert_eq!(app.next_strip_deadline_ms(), None);

        app.strip_pointer_leave();
        assert!(app.strip.state.panel.closing);
        let mut close_frames = 0usize;
        while app.strip.state.panel_name().is_some() {
            assert!(close_frames < 100, "close animation did not settle");
            let next = app
                .next_strip_deadline_ms()
                .expect("strip close frame deadline");
            assert!(next > open_end && next <= open_end + config.timing.pill_anim as u64);
            app.advance_strip(next);
            close_frames += 1;
        }
        assert!(close_frames >= 17, "strip close frames {close_frames}");
        assert_eq!(app.strip.state.panel.growth, 0.0);
        assert_eq!(app.next_strip_deadline_ms(), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn login_card_ignores_modifier_key_events_and_keeps_typing() {
        let environment = env();
        let dir = environment
            .paths
            .greeter_dir
            .parent()
            .unwrap()
            .to_path_buf();
        let mut app = GreeterApp::mount_with_sessions(
            environment,
            RunMode::PreviewLogin,
            &[],
            vec![session()],
        )
        .unwrap();
        app.card.user.set_text("");
        let key = app.window_bindings()[0].key.clone();
        for keysym in [0xffe1, 0xffe3, 0xffe5, 0xffe9, 0xffeb, 0xfe03, 0xff7e] {
            app.window_event(
                &key,
                &WindowEvent::Key {
                    window: tinshell_app::WindowId(1),
                    keycode: 0,
                    keysym: Some(keysym),
                    utf8: None,
                    pressed: true,
                    modifiers: tinshell_app::KeyModifiers::default(),
                },
            );
            app.window_event(
                &key,
                &WindowEvent::Key {
                    window: tinshell_app::WindowId(1),
                    keycode: 0,
                    keysym: Some(keysym),
                    utf8: None,
                    pressed: false,
                    modifiers: tinshell_app::KeyModifiers::default(),
                },
            );
        }
        assert_eq!(app.card.user.text(), "");
        app.window_event(
            &key,
            &WindowEvent::Key {
                window: tinshell_app::WindowId(1),
                keycode: 0,
                keysym: Some(0xff51),
                utf8: None,
                pressed: true,
                modifiers: tinshell_app::KeyModifiers::default(),
            },
        );
        assert_eq!(app.card.user.text(), "");
        app.window_event(&key, &char_key_event('a'));
        assert_eq!(app.card.user.text(), "a");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn password_and_credentials_never_appear_in_status_output() {
        let environment = env();
        let dir = environment
            .paths
            .greeter_dir
            .parent()
            .unwrap()
            .to_path_buf();
        let mut app = GreeterApp::mount_with_sessions(
            environment,
            RunMode::PreviewLogin,
            &[],
            vec![session()],
        )
        .unwrap();
        app.card.password.set_text("super-secret-value");
        let registry = app.register_commands();
        let reply = registry.invoke(&mut app, &["greeter".into(), "status".into()]);
        let text = reply.stdout().unwrap_or_default();
        assert!(!text.contains("super-secret-value"));
        let _ = std::fs::remove_dir_all(dir);
    }

    fn reference_sessions() -> Vec<SessionEntry> {
        vec![
            SessionEntry::new(
                "hyprland.desktop",
                "Hyprland",
                vec!["Hyprland".into()],
                "Hyprland",
                crate::sessions::SessionType::Wayland,
            ),
            SessionEntry::new(
                "sway.desktop",
                "Sway",
                vec!["sway".into()],
                "sway",
                crate::sessions::SessionType::Wayland,
            ),
        ]
    }

    fn decode_png(bytes: &[u8]) -> (i32, i32, Vec<u8>) {
        let surface =
            cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(bytes)).unwrap();
        let (width, height) = (surface.width(), surface.height());
        let stride = surface.stride();
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        surface
            .with_data(|data| {
                for y in 0..height {
                    let row = (y * stride) as usize;
                    rgba.extend_from_slice(&data[row..row + (width * 4) as usize]);
                }
            })
            .unwrap();
        (width, height, rgba)
    }

    #[test]
    fn production_screen_scene_matches_captured_greeter_references() {
        let cases: [(&str, bool, &str, &str, Option<&str>); 6] = [
            ("greeter-login-empty", false, "", "", None),
            ("greeter-login-typing", false, "fixture-user", "", None),
            (
                "greeter-login-error",
                false,
                "fixture-user",
                "fixture-password",
                Some("Authentication failed"),
            ),
            ("greeter-lock-prompt", true, "fixture-user", "", None),
            (
                "greeter-lock-typing",
                true,
                "fixture-user",
                "fixture-password",
                None,
            ),
            (
                "greeter-lock-error",
                true,
                "fixture-user",
                "fixture-password",
                Some("Wrong password"),
            ),
        ];
        let mut failures = Vec::new();
        for (name, lock, user, password, error) in cases {
            let environment = env();
            let dir = environment
                .paths
                .greeter_dir
                .parent()
                .unwrap()
                .to_path_buf();
            let sessions = reference_sessions();
            let mode = if lock { RunMode::Lock } else { RunMode::Login };
            let mut app =
                GreeterApp::mount_with_sessions(environment, mode, &[], sessions).unwrap();
            app.card.user.set_text(user);
            app.card.password.set_text(password);
            if name == "greeter-login-typing" {
                app.card.user.move_home();
            }
            if matches!(
                name,
                "greeter-lock-typing" | "greeter-lock-error" | "greeter-login-error"
            ) {
                app.card.password.move_home();
            }
            app.card.focus = if lock {
                CardFocus::Password
            } else if user.is_empty() || name == "greeter-login-typing" {
                CardFocus::User
            } else {
                CardFocus::Password
            };
            if let Some(message) = error {
                app.card.auth_failed(message, None);
            }
            app.clock_time = "12:00".into();
            app.clock_date = "Thu, Jan 1".into();
            // Captured greeter screens carry no applet strip.
            app.settings.dock_applets.clear();
            let actual = app.render_png(2.0).unwrap();
            let expected = std::fs::read(format!(
                "{}/../../harness/expected/v1/{name}.png",
                env!("CARGO_MANIFEST_DIR")
            ))
            .unwrap();
            let (ew, eh, ep) = decode_png(&expected);
            let (aw, ah, ap) = decode_png(&actual);
            if (ew, eh) != (aw, ah) {
                failures.push(format!(
                    "{name}: dimensions expected {ew}x{eh}, actual {aw}x{ah}"
                ));
                continue;
            }
            let mut differing = 0usize;
            for (index, (left, right)) in ep.chunks_exact(4).zip(ap.chunks_exact(4)).enumerate() {
                if left != right {
                    if differing == 0 {
                        let x = (index as i32) % ew;
                        let y = (index as i32) / ew;
                        failures.push(format!(
                            "{name}: first diff at {x},{y} expected {left:?} actual {right:?}"
                        ));
                    }
                    differing += 1;
                }
            }
            if differing > 0 {
                failures.push(format!("{name}: differing pixels {differing}"));
            }
            let _ = std::fs::remove_dir_all(dir);
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn production_preview_and_strip_fixtures_match_expected_images() {
        for (name, mode) in [
            ("preview-login", RunMode::PreviewLogin),
            ("preview-lock", RunMode::PreviewLock),
        ] {
            let environment = env();
            let dir = environment
                .paths
                .greeter_dir
                .parent()
                .unwrap()
                .to_path_buf();
            let mut app =
                GreeterApp::mount_with_sessions(environment, mode, &[], reference_sessions())
                    .unwrap();
            app.clock_time = "12:00".into();
            app.clock_date = "Thu, Jan 1".into();
            app.strip.state.set_uptime(Some("1h".to_string()));
            let actual = app.render_png(1.0).unwrap();
            let expected = std::fs::read(format!(
                "{}/src/fixtures/{name}.png",
                env!("CARGO_MANIFEST_DIR")
            ))
            .unwrap();
            let (ew, eh, ep) = decode_png(&expected);
            let (aw, ah, ap) = decode_png(&actual);
            assert_eq!((ew, eh), (aw, ah), "{name}: dimensions");
            let differing = ep
                .chunks_exact(4)
                .zip(ap.chunks_exact(4))
                .filter(|(left, right)| left != right)
                .count();
            assert_eq!(differing, 0, "{name}: differing pixels");
            let _ = std::fs::remove_dir_all(dir);
        }
        let config = DockConfig::default();
        let sample = |percent: f64| crate::strip::StripIconSample {
            available: true,
            percent: Some(percent),
            muted: false,
            glyph: None,
        };
        let cells = vec![
            crate::render::StripRenderCell {
                name: "battery".into(),
                sample: sample(70.0),
                visible: true,
                visual: None,
                live: None,
                appear: 1.0,
                panel_open: false,
                growth: 0.0,
            },
            crate::render::StripRenderCell {
                name: "performance".into(),
                sample: sample(45.0),
                visible: true,
                visual: None,
                live: None,
                appear: 1.0,
                panel_open: false,
                growth: 0.0,
            },
            crate::render::StripRenderCell {
                name: "volume".into(),
                sample: sample(60.0),
                visible: true,
                visual: None,
                live: None,
                appear: 1.0,
                panel_open: false,
                growth: 0.0,
            },
            crate::render::StripRenderCell {
                name: "brightness".into(),
                sample: sample(80.0),
                visible: true,
                visual: None,
                live: None,
                appear: 1.0,
                panel_open: false,
                growth: 0.0,
            },
        ];
        let scene = crate::render::StripRenderScene {
            config,
            cells,
            margin_bottom: 8.0,
        };
        let actual = crate::render::render_strip_png(&scene, 2.0).unwrap();
        let expected = std::fs::read(format!(
            "{}/src/fixtures/strip-samples.png",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap();
        let (ew, eh, ep) = decode_png(&expected);
        let (aw, ah, ap) = decode_png(&actual);
        assert_eq!((ew, eh), (aw, ah), "strip-samples: dimensions");
        let differing = ep
            .chunks_exact(4)
            .zip(ap.chunks_exact(4))
            .filter(|(left, right)| left != right)
            .count();
        assert_eq!(differing, 0, "strip-samples: differing pixels");
    }

    #[test]
    fn clock_tick_aligns_deadline_and_recovers_after_wall_jump() {
        let environment = env();
        let dir = environment
            .paths
            .greeter_dir
            .parent()
            .unwrap()
            .to_path_buf();
        let mut app = GreeterApp::mount_with_sessions(
            environment,
            RunMode::PreviewLogin,
            &[],
            vec![session()],
        )
        .unwrap();
        let time_format = app.settings.time_format.clone();
        let date_format = app.settings.date_format.clone();

        let wall_ms = 1_722_988_800_400i64;
        let (time, date) = clock_strings(wall_ms.div_euclid(1000), &time_format, &date_format);
        assert!(app.tick_clock_at(wall_ms, 100));
        assert_eq!(app.clock_time, time);
        assert_eq!(app.clock_date, date);
        assert_eq!(app.clock_next_deadline_ms, Some(700));

        for step in 1..=10u64 {
            let now_ms = 100 + step * 50;
            assert!(!app.tick_clock_at(wall_ms + step as i64 * 50, now_ms));
            assert_eq!(app.clock_next_deadline_ms, Some(700));
        }

        // Suspend/resume: the monotonic clock advances only 50 ms while the
        // wall clock jumps 61 s, before the old deadline at mono 700.
        let jumped_wall_ms = wall_ms + 61_000;
        let jump_time = clock_strings(jumped_wall_ms.div_euclid(1000), &time_format, &date_format);
        assert!(app.tick_clock_at(jumped_wall_ms, 650));
        assert_eq!(app.clock_time, jump_time.0);
        assert_eq!(app.clock_date, jump_time.1);
        // Realigned to the next wall second: 600 ms after the jump lands now
        // at mono 1250, not the stale pre-suspend deadline.
        assert_eq!(app.clock_next_deadline_ms, Some(1_250));
        assert!(!app.tick_clock_at(jumped_wall_ms + 100, 750));
        assert_eq!(app.clock_next_deadline_ms, Some(1_250));
        let _ = app.tick_clock_at(jumped_wall_ms + 600, 1_250);
        assert_eq!(app.clock_next_deadline_ms, Some(2_250));
        let _ = std::fs::remove_dir_all(dir);
    }
}
