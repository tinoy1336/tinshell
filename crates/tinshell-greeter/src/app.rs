//! Greeter app entry: config, run mode, card state, strip backend and command
//! dispatch.

use cairo::ImageSurface;
use serde_json::Value;
use tinshell_app::{
    AppEnv, AppError, CommandRegistry, ConfigApp, PointerKind, Service, ServiceError, ServiceHooks,
    TouchPhase, WindowApplication, WindowBinding, WindowEvent,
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
use crate::lock::{LockAuthOutcome, LockController, LockEffect, authenticate_lock};
use crate::login::{CardAction, CardFocus, LoginCardState};
use crate::mode::RunMode;
use crate::render::{
    CardScene, ScreenScene, StripRenderScene, layout_for_screen, render_screen_png,
};
use crate::sessions::{SessionEntry, load_sessions};
use crate::state::{read_last_user, write_last_user};
use crate::strip::{StripHost, StripIconSample, local_backend};
use crate::theme::GreeterPalette;
use crate::window::{
    greeter_app_id, lock_window_spec, lock_window_specs, login_window_spec, preview_window_spec,
};
use tinshell_applets::backend::BackendUpdate;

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
    pub screen_size: (f64, f64),
    pub outputs: Vec<String>,
    pub wallpaper_path: Option<std::path::PathBuf>,
    pub last_local_poll_ms: Option<u64>,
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
        let strip = StripHost::with_applets(&settings.dock_applets, settings.dock_margin_bottom);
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
        let (clock_time, clock_date) = clock_strings(
            crate::clock::now_epoch(),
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
            screen_size,
            outputs: Vec::new(),
            wallpaper_path: None,
            last_local_poll_ms: None,
        })
    }

    pub fn register_commands(&mut self) -> CommandRegistry<Self> {
        let mut registry = CommandRegistry::new("greeter");
        commands::register(&mut registry);
        registry
    }

    /// Wrap the app in the shared service loop with its poll hooks.
    pub fn service(mut self) -> Result<Service<Self>, ServiceError> {
        let registry = self.register_commands();
        let mut service = Service::new(self, registry)?;
        service.set_hooks(Self::host_hooks());
        Ok(service)
    }

    pub fn host_hooks() -> ServiceHooks<Self> {
        ServiceHooks::new()
            .with_poll(|app: &mut Self| app.poll_local_backend())
            .with_tick(|app, now_ms| {
                app.refresh_local_strip(now_ms);
            })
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

    pub fn sync_clock(&mut self) {
        let (time, date) = clock_strings(
            crate::clock::now_epoch(),
            &self.settings.time_format,
            &self.settings.date_format,
        );
        self.clock_time = time;
        self.clock_date = date;
    }

    /// Window descriptors for the active mode.
    pub fn window_specs(&self) -> Vec<tinshell_window::WindowSpec> {
        let identity = self.env.identity.window_identity();
        match self.mode {
            RunMode::Login => vec![login_window_spec(identity)],
            RunMode::Lock => {
                let specs = lock_window_specs(identity, &self.outputs);
                if specs.is_empty() {
                    vec![lock_window_spec(identity, Vec::new())]
                } else {
                    specs
                }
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
                state: &self.card,
                settings: &self.settings,
                palette: &self.palette,
                clock_time: self.clock_time.clone(),
                clock_date: self.clock_date.clone(),
                focus: self.card.focus,
                hovered: self.card.hovered,
                password_visible: self.card.password_visible(),
                unlocking: 0.0,
            },
            width: self.screen_size.0,
            height: self.screen_size.1,
            lock_background: self.mode == RunMode::Lock,
            wallpaper_path: self.wallpaper_path.as_deref(),
            strip,
        }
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

    /// Route one pointer click through the current layout.
    pub fn route_click(&mut self, point: Point) -> CardAction {
        let layout = self.card_layout();
        self.card.click(point, &layout)
    }

    /// Route pointer motion for hover state.
    pub fn route_pointer_move(&mut self, point: Point) {
        let layout = self.card_layout();
        self.card.pointer_move(point, &layout);
    }

    pub fn route_pointer_leave(&mut self) {
        self.card.pointer_leave();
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

    /// Handle a click end to end, submitting when the card requests it.
    pub fn handle_click_event(&mut self, point: Point) -> CardAction {
        let action = self.route_click(point);
        if action == CardAction::Submit {
            self.submit_current();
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
        let submission = self.card.submit()?;
        let username = if submission.user.trim().is_empty() {
            std::env::var("USER").unwrap_or_default()
        } else {
            submission.user
        };
        let outcome = authenticate_lock(auth, &mut self.card, &username, &submission.password);
        if outcome == LockAuthOutcome::Unlocked {
            let _ = self.lock.on_unlocked();
            self.card
                .set_status("Unlocking...", crate::login::StatusKind::Info);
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
    /// readings. Returns true when a poll ran.
    pub fn refresh_local_strip(&mut self, now_ms: u64) -> bool {
        if let Some(last) = self.last_local_poll_ms
            && now_ms.saturating_sub(last) < 1000
        {
            return false;
        }
        self.last_local_poll_ms = Some(now_ms);
        let calls = [
            ("battery", "batteryState"),
            ("brightness", "brightnessState"),
            ("volume", "volumeState"),
            ("cpu", "cpuUtilization"),
            ("cpu", "ramUtilization"),
        ];
        let mut results = Vec::with_capacity(calls.len());
        for (domain, member) in calls {
            let envelope = self.backend.call(domain, member, &[]);
            results.push((domain, member, envelope));
        }
        for (domain, member, envelope) in results {
            if let tinshell_ipc::applets::AppletEnvelope::Ok(value) = envelope {
                self.apply_strip_value(domain, member, &value);
            }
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
                let percent = value.get("percentage").and_then(Value::as_f64);
                if let Some(percent) = percent {
                    self.strip.state.set_sample(
                        "battery",
                        StripIconSample {
                            available: true,
                            percent: Some(percent),
                            muted: false,
                            glyph: None,
                        },
                    );
                }
            }
            ("brightness", "brightnessState") => {
                if let Some(screen) = value.get("screen").and_then(Value::as_f64) {
                    self.strip.state.set_sample(
                        "brightness",
                        StripIconSample {
                            available: true,
                            percent: Some(screen),
                            muted: false,
                            glyph: None,
                        },
                    );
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
                self.strip.state.set_sample_ready("performance", true);
            }
            ("volume", "volumeState") => {
                let available = value
                    .get("available")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let percent = value.get("volume").and_then(Value::as_f64);
                let muted = value.get("muted").and_then(Value::as_bool).unwrap_or(false);
                self.strip.state.set_sample(
                    "volume",
                    StripIconSample {
                        available,
                        percent,
                        muted,
                        glyph: None,
                    },
                );
            }
            ("mpris", "mprisState") => {
                let no_player = value
                    .get("no_player")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let playing = value
                    .get("playing")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if no_player {
                    self.strip.state.set_transport(true);
                    self.strip.state.set_deactivated("media", true);
                } else {
                    self.strip.state.set_transport(true);
                    self.strip.state.set_deactivated("media", false);
                    self.strip.state.set_sample(
                        "media",
                        StripIconSample {
                            available: true,
                            percent: None,
                            muted: false,
                            glyph: Some(if playing {
                                "pause".into()
                            } else {
                                "play".into()
                            }),
                        },
                    );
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

impl WindowApplication for GreeterApp {
    fn window_bindings(&self) -> Vec<WindowBinding> {
        self.window_specs()
            .into_iter()
            .enumerate()
            .map(|(index, spec)| WindowBinding::new(format!("greeter-{index}"), spec))
            .collect()
    }

    fn window_event(&mut self, _key: &str, event: &WindowEvent) {
        match event {
            WindowEvent::Configure { width, height, .. } => {
                self.set_screen_size(f64::from(*width), f64::from(*height));
            }
            WindowEvent::Close(_) => {
                if self.mode.is_preview() {
                    self.quit_requested = true;
                }
            }
            WindowEvent::Focus { .. } => {}
            WindowEvent::Pointer { kind, x, y, .. } => {
                let point = Point::new(*x, *y);
                match kind {
                    PointerKind::Motion | PointerKind::Enter => self.route_pointer_move(point),
                    PointerKind::Leave => self.route_pointer_leave(),
                    PointerKind::Release(button) if *button == 0x110 => {
                        let _ = self.handle_click_event(point);
                    }
                    PointerKind::Press(_) | PointerKind::Release(_) | PointerKind::Axis { .. } => {}
                }
            }
            WindowEvent::Touch { phase, x, y, .. } => {
                let point = Point::new(*x, *y);
                match phase {
                    TouchPhase::Down | TouchPhase::Motion => self.route_pointer_move(point),
                    TouchPhase::Up => {
                        let _ = self.handle_click_event(point);
                    }
                    TouchPhase::Cancel => self.route_pointer_leave(),
                }
            }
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
                let _ = self.handle_key_event(key, &mods, modifiers.caps_lock);
            }
            WindowEvent::Key { .. } => {}
        }
    }

    fn render_window(
        &mut self,
        _key: &str,
        _width: u32,
        _height: u32,
        scale: f64,
    ) -> Result<ImageSurface, String> {
        self.render_surface(scale)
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
    use std::sync::atomic::{AtomicU32, Ordering};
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
        assert_eq!(
            registry.invoke(
                &mut app,
                &["greeter".into(), "debug".into(), "build".into()]
            ),
            Reply::text("product: preview")
        );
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
        assert_eq!(message, "Preview: would start Hyprland (wayland) as alice");
        assert!(!app.card.busy);
        assert!(!greeter_dir.join("last-user").exists());
        assert!(!app.take_handoff_request());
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
            &json!({"no_player": false, "playing": true}),
        );
        let visible = app.strip.state.visible_names();
        assert!(visible.contains(&"media".to_string()));
        assert!(visible.contains(&"volume".to_string()));
        app.apply_strip_value("mpris", "mprisState", &json!({"no_player": true}));
        let visible = app.strip.state.visible_names();
        assert!(!visible.contains(&"media".to_string()));
        assert!(!visible.contains(&"volume".to_string()));
        assert!(visible.contains(&"power".to_string()));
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
}
