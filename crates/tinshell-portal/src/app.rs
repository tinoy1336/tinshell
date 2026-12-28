//! Portal app state, host hooks and mount entry.

use std::collections::BTreeMap;
use std::time::Duration;
#[cfg(test)]
use tinshell_app::KeyModifiers;

use cairo::ImageSurface;
use tinshell_app::{
    AppEnv, AppError, CommandRegistry, ConfigApp, RuntimeControl, RuntimeFdWatch, Service,
    ServiceError, ServiceHooks, WindowApplication, WindowBinding, WindowEvent,
    register_config_commands,
};

use tinshell_config::ConfigStore;
use tinshell_services::dbus::DbusError as SharedDbusError;
use tinshell_ui::{CursorRole, Key};
use tinshell_window::{WindowAppId, WindowSizeRules, WindowSpec};

use crate::commands;
use crate::config;
use crate::dbus::{DbusError, PortalDbus};
use crate::pointer::{PortalPointerState, cursor_role, handle_pointer, handle_touch};
use crate::render::render_chooser_surface;
use crate::request::PortalBackend;

/// Hosts may start this app on first request instead of on mount.
pub const LAZY_START: bool = false;

/// Interval between non-blocking D-Bus polls on the service loop.
pub const DBUS_POLL_INTERVAL_MS: u64 = 20;

/// Interval before a failed bus connection is retried.
pub const DBUS_RETRY_INTERVAL_MS: u64 = 5_000;

/// One portal backend instance.
pub struct PortalApp {
    pub env: AppEnv,
    pub config: ConfigStore,
    pub backend: PortalBackend,
    pub chooser_open: bool,
    dbus: Option<PortalDbus>,
    control: Option<RuntimeControl>,
    bus_watch: Option<RuntimeFdWatch>,
    bus_address: Option<String>,
    startup_error: Option<String>,
    clock_ms: u64,
    next_deadline_ms: Option<u64>,
    pointers: BTreeMap<String, PortalPointerState>,
}

impl PortalApp {
    pub fn mount(env: AppEnv, args: &[String]) -> Result<Self, AppError> {
        Self::mount_with_bus_address(env, args, None)
    }

    /// Mount with an explicit session-bus address for tests and custom hosts.
    pub fn mount_with_bus_address(
        env: AppEnv,
        args: &[String],
        bus_address: Option<String>,
    ) -> Result<Self, AppError> {
        if !args.is_empty() {
            return Err(AppError::Config(format!(
                "portal accepts no startup arguments: {}",
                args.join(" ")
            )));
        }
        let config = config::open(&env.paths);
        let mut backend =
            PortalBackend::new(env.identity.service_names().clone(), env.paths.clone());
        let portal_class = env.identity.app_id(WindowAppId::Portal);
        backend.set_focus_hook(std::sync::Arc::new(move |title| {
            let _ =
                tinshell_services::portal::focus_existing_file_chooser(title, Some(&portal_class));
        }));
        Ok(Self {
            config,
            env,
            backend,
            chooser_open: false,
            dbus: None,
            control: None,
            bus_watch: None,
            bus_address,
            startup_error: None,
            clock_ms: 0,
            next_deadline_ms: None,
            pointers: BTreeMap::new(),
        })
    }

    pub fn register_commands(&mut self) -> CommandRegistry<Self> {
        let mut registry = CommandRegistry::new("portal");
        commands::register(&mut registry);
        register_config_commands(&mut registry, false);
        registry
    }

    /// Impl bus name owned by this process.
    pub fn impl_name(&self) -> &str {
        &self.env.identity.service_names().portal_backend_bus
    }

    /// Object path registered on the impl bus.
    pub fn object_path(&self) -> &str {
        &self.env.identity.service_names().portal_object_path
    }

    /// Claim the impl bus name on the configured session bus.
    pub fn start_dbus(&mut self) -> Result<(), DbusError> {
        if self.dbus.is_some() {
            return Ok(());
        }
        let address = self
            .bus_address
            .clone()
            .or_else(|| std::env::var("DBUS_SESSION_BUS_ADDRESS").ok())
            .ok_or_else(|| {
                let error = DbusError::Shared(SharedDbusError::Io(
                    "DBUS_SESSION_BUS_ADDRESS is unset".to_string(),
                ));
                self.startup_error = Some(error.to_string());
                error
            })?;
        self.connect_dbus(&address)
    }

    /// Claim the impl bus name on an explicit bus address.
    pub fn start_dbus_at(&mut self, address: &str) -> Result<(), DbusError> {
        self.bus_address = Some(address.to_string());
        self.connect_dbus(address)
    }

    fn connect_dbus(&mut self, address: &str) -> Result<(), DbusError> {
        if self.dbus.is_some() {
            return Ok(());
        }
        match PortalDbus::connect(address, &self.backend) {
            Ok(dbus) => {
                self.dbus = Some(dbus);
                self.startup_error = None;
                self.ensure_bus_watch();
                Ok(())
            }
            Err(error) => {
                self.startup_error = Some(error.to_string());
                Err(error)
            }
        }
    }

    /// Install the host setup handle, preview-store wake and bus socket watch.
    pub fn attach_wake(&mut self, control: RuntimeControl) {
        self.backend.attach_preview_wake(control.notifier());
        self.control = Some(control);
        self.ensure_bus_watch();
    }

    fn ensure_bus_watch(&mut self) {
        if self.bus_watch.is_some() {
            return;
        }
        let (Some(control), Some(dbus)) = (&self.control, &self.dbus) else {
            return;
        };
        if let Ok(stream) = dbus.try_clone_stream() {
            self.bus_watch = control.watch_readable(stream).ok();
        }
    }

    /// True when the impl name is owned.
    pub fn dbus_connected(&self) -> bool {
        self.dbus.is_some()
    }

    /// Last bus startup error, cleared after a successful connection.
    pub fn startup_error(&self) -> Option<&str> {
        self.startup_error.as_deref()
    }

    /// Serve pending FileChooser calls without waiting.
    pub fn poll_dbus(&mut self) -> Result<bool, DbusError> {
        if self.dbus.is_none() {
            return Ok(false);
        }
        let result = {
            let dbus = self.dbus.as_mut().expect("checked connected");
            poll_connection(dbus, &mut self.backend)
        };
        match result {
            Ok(handled) => Ok(handled),
            Err(error) => {
                self.dbus = None;
                self.bus_watch = None;
                self.startup_error = Some(error.to_string());
                Err(error)
            }
        }
    }

    /// Next loop deadline in monotonic milliseconds.
    pub fn next_deadline_ms(&self) -> Option<u64> {
        let flick = self
            .backend
            .active_handles()
            .into_iter()
            .filter_map(|handle| {
                self.backend
                    .window(&handle)
                    .and_then(|window| window.flick_deadline_ms(self.clock_ms))
            })
            .min();
        match (self.next_deadline_ms, flick) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Preview-store revision for every active chooser handle.
    pub fn preview_revisions(&self) -> Vec<(String, u64)> {
        self.backend
            .active_handles()
            .into_iter()
            .map(|handle| {
                let revision = self
                    .backend
                    .window(&handle)
                    .map(|window| window.preview_revision())
                    .unwrap_or(0);
                (handle, revision)
            })
            .collect()
    }

    /// Host fingerprint covering open handles and their preview-store revisions.
    pub fn host_fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.chooser_open.hash(&mut hasher);
        if self.backend.has_active_handles() {
            for (handle, revision) in self.preview_revisions() {
                handle.hash(&mut hasher);
                revision.hash(&mut hasher);
                if let Some(window) = self.backend.window(&handle) {
                    window.scroll_offset.to_bits().hash(&mut hasher);
                    window.places_scroll.to_bits().hash(&mut hasher);
                    window.hover_breadcrumb_row.hash(&mut hasher);
                    if let Some(menu) = &window.breadcrumb_popup {
                        menu.arrow_index.hash(&mut hasher);
                        menu.entries.len().hash(&mut hasher);
                        menu.scroll_offset.to_bits().hash(&mut hasher);
                        menu.horizontal_scroll_offset.to_bits().hash(&mut hasher);
                    }
                    if let Some(fade) = &window.breadcrumb_fade {
                        ((fade.opacity(window.now_ms) * 1000.0).round() as u64).hash(&mut hasher);
                    }
                    if let Some(closing) = &window.closing_breadcrumb_popup {
                        ((closing.fade.opacity(window.now_ms) * 1000.0).round() as u64)
                            .hash(&mut hasher);
                    }
                    window.footer_flash.hash(&mut hasher);
                    window.caret_pulse.hash(&mut hasher);
                    window
                        .caret_pulse
                        .opacity(window.now_ms)
                        .to_bits()
                        .hash(&mut hasher);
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
                    window.modal.is_some().hash(&mut hasher);
                    if let Some(fade) = &window.modal_fade {
                        ((fade.opacity(window.now_ms) * 1000.0).round() as u64).hash(&mut hasher);
                    }
                    if let Some(closing) = &window.closing_modal {
                        ((closing.fade.opacity(window.now_ms) * 1000.0).round() as u64)
                            .hash(&mut hasher);
                    }
                }
            }
        }
        hasher.finish()
    }

    fn sync_preview_settings(&mut self) {
        if !self.backend.has_active_handles() {
            return;
        }
        for handle in self.backend.active_handles() {
            if let Some(window) = self.backend.window_mut(&handle) {
                window.sync_preview_settings();
            }
        }
    }

    fn schedule_next(&mut self) {
        self.next_deadline_ms = if self.dbus.is_some() {
            None
        } else {
            Some(self.clock_ms + DBUS_RETRY_INTERVAL_MS)
        };
    }

    fn poll_service(&mut self) {
        self.sync_preview_settings();
        if self.dbus.is_none() && self.next_deadline_ms.is_some_and(|at| self.clock_ms >= at) {
            let _ = self.start_dbus();
            self.schedule_next();
        }
        let _ = self.poll_dbus();
    }

    fn tick_service(&mut self, now_ms: u64) {
        self.clock_ms = now_ms;
        for handle in self.backend.active_handles() {
            if let Some(window) = self.backend.window_mut(&handle) {
                window.advance_flicks(now_ms);
            }
        }
        if self.dbus.is_some() {
            self.next_deadline_ms = None;
        } else if self.next_deadline_ms.is_none_or(|at| now_ms >= at) {
            let _ = self.start_dbus();
            self.schedule_next();
        }
    }

    /// Wrap the app in the shared service loop with D-Bus polling attached.
    pub fn service(mut self) -> Result<Service<Self>, ServiceError> {
        let registry = self.register_commands();
        let mut service = Service::new(self, registry)?;
        let _ = attach_service(&mut service);
        Ok(service)
    }
}

/// Attach the portal D-Bus endpoint to the shared service loop. Hooks are
/// installed before the startup attempt so a failed connection is retried on
/// the loop deadline.
pub fn attach_service(service: &mut Service<PortalApp>) -> Result<(), DbusError> {
    let now_ms = service.runtime.now_ms();
    service.state.clock_ms = now_ms;
    let started = service.state.start_dbus();
    service.state.schedule_next();
    service.set_hooks(
        ServiceHooks::new()
            .with_poll(|app: &mut PortalApp| app.poll_service())
            .with_deadline(|app: &PortalApp| app.next_deadline_ms())
            .with_tick(|app: &mut PortalApp, now_ms| app.tick_service(now_ms)),
    );
    started
}

fn poll_connection(dbus: &mut PortalDbus, backend: &mut PortalBackend) -> Result<bool, DbusError> {
    let mut handled = 0usize;
    loop {
        let more = dbus.poll_once(backend, Some(Duration::ZERO))?;
        if !more {
            return Ok(handled > 0);
        }
        handled += 1;
        if handled >= 64 {
            return Ok(true);
        }
    }
}

impl WindowApplication for PortalApp {
    fn window_bindings(&self) -> Vec<WindowBinding> {
        if !self.backend.has_active_handles() {
            return Vec::new();
        }
        self.backend
            .active_handles()
            .into_iter()
            .filter_map(|handle| {
                let window = self.backend.window(&handle)?;
                if window.was_destroyed() {
                    return None;
                }
                let width = window.settings.window.default_width.max(520.0).round() as u32;
                let height = window.settings.window.default_height.max(360.0).round() as u32;
                let spec = WindowSpec::xdg(
                    self.env.identity.app_id(WindowAppId::Portal),
                    window.title().to_string(),
                    WindowSizeRules::pinned(width, height),
                );
                Some(WindowBinding::new(handle, spec))
            })
            .collect()
    }

    fn window_event(&mut self, key: &str, event: &WindowEvent) {
        let handle = key.to_string();
        match event {
            WindowEvent::Close(_) => {
                self.pointers.remove(&handle);
                self.backend.destroy_window(&handle);
            }
            WindowEvent::Focus { .. } => {}
            WindowEvent::Configure { width, height, .. } => {
                if let Some(window) = self.backend.window_mut(&handle) {
                    window.configure(*width, *height);
                }
            }
            WindowEvent::Key { modifiers, .. } => {
                if let Some(state) = self.pointers.get_mut(&handle) {
                    state.modifiers = tinshell_ui::Modifiers::from(*modifiers);
                }
                let WindowEvent::Key {
                    keysym,
                    utf8,
                    pressed: true,
                    ..
                } = event
                else {
                    return;
                };
                let Some(window) = self.backend.window_mut(&handle) else {
                    return;
                };
                window.cancel_flicks();
                if !modifiers.ctrl
                    && !modifiers.alt
                    && !modifiers.super_key
                    && let Some(text) = utf8.as_deref()
                    && text.chars().count() > 1
                    && text.chars().all(|ch| !ch.is_control())
                {
                    window.insert_text(text);
                    return;
                }
                let Some(key) = map_key(*keysym, utf8.as_deref()) else {
                    return;
                };
                let mods = tinshell_ui::Modifiers::from(*modifiers);
                let _ = window.handle_key(key, mods);
                if window.was_destroyed() {
                    self.pointers.remove(&handle);
                    self.backend.sync_handle(&handle);
                }
            }
            WindowEvent::Pointer { .. } | WindowEvent::Touch { .. } => {
                let Self {
                    backend, pointers, ..
                } = self;
                let Some(window) = backend.window_mut(&handle) else {
                    return;
                };
                let state = pointers.entry(handle.clone()).or_default();
                if matches!(event, WindowEvent::Touch { .. }) {
                    let _ = handle_touch(window, state, event);
                } else {
                    let _ = handle_pointer(window, state, event);
                }
                if window.was_destroyed() {
                    pointers.remove(&handle);
                    backend.sync_handle(&handle);
                } else {
                    backend.persist_column_widths(&handle);
                }
            }
            _ => {}
        }
    }

    fn render_window(
        &mut self,
        key: &str,
        _width: u32,
        _height: u32,
        scale: f64,
    ) -> Result<ImageSurface, String> {
        let window = self
            .backend
            .window(key)
            .ok_or_else(|| format!("portal window '{key}' is not open"))?;
        let hover = self
            .pointers
            .get(key)
            .map(|state| state.hover)
            .unwrap_or_default();
        render_chooser_surface(window, &hover, scale).map_err(|error| error.to_string())
    }

    fn pointer_cursor(&self, key: &str, x: f64, y: f64) -> CursorRole {
        let Some(window) = self.backend.window(key) else {
            return CursorRole::Default;
        };
        let state = self.pointers.get(key);
        cursor_role(
            window,
            state.unwrap_or(&PortalPointerState::default()),
            x,
            y,
        )
    }
}

fn map_key(keysym: Option<u32>, utf8: Option<&str>) -> Option<Key> {
    match keysym.and_then(Key::from_keysym) {
        Some(Key::Character(keysym_char)) => {
            if let Some(text) = utf8
                && !text.is_empty()
            {
                let mut chars = text.chars();
                if let (Some(ch), None) = (chars.next(), chars.next())
                    && !ch.is_control()
                {
                    return Some(Key::Character(ch));
                }
            }
            Some(Key::Character(keysym_char))
        }
        Some(key) => Some(key),
        None => {
            let text = utf8?;
            let ch = text.chars().next()?;
            match ch {
                '\r' => Some(Key::Enter),
                '\t' => Some(Key::Tab),
                '\u{8}' | '\u{7f}' => Some(Key::Backspace),
                '\u{1b}' => Some(Key::Escape),
                other if !other.is_control() => Some(Key::Character(other)),
                _ => None,
            }
        }
    }
}

impl ConfigApp for PortalApp {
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
    use crate::chooser::ChooserMode;
    use crate::dbus::DbusValue;
    use crate::render::{ChooserLayout, preview_open_box};
    use std::path::Path;
    use tinshell_app::{
        HostError, InputSource, PointerKind, TouchPhase, WindowBridge, WindowId, WindowPresenter,
    };
    use tinshell_paths::Deployment;
    use tinshell_paths::{MapEnv, Paths};
    use tinshell_window::{InputRegion, KeyboardInteractivity};

    #[derive(Default)]
    struct FakePresenter {
        next: u32,
        presented: Vec<(WindowId, i32, i32)>,
        destroyed: Vec<WindowId>,
    }

    impl WindowPresenter for FakePresenter {
        fn create_window(&mut self, _spec: WindowSpec, _scale: i32) -> Result<WindowId, HostError> {
            self.next += 1;
            Ok(WindowId(self.next))
        }

        fn present(
            &mut self,
            window: WindowId,
            surface: &cairo::ImageSurface,
        ) -> Result<(), HostError> {
            self.presented
                .push((window, surface.width(), surface.height()));
            Ok(())
        }

        fn set_input_region(
            &mut self,
            _window: WindowId,
            _region: &InputRegion,
        ) -> Result<(), HostError> {
            Ok(())
        }

        fn set_keyboard_mode(
            &mut self,
            _window: WindowId,
            _mode: KeyboardInteractivity,
        ) -> Result<(), HostError> {
            Ok(())
        }

        fn set_visible(&mut self, _window: WindowId, _visible: bool) -> Result<(), HostError> {
            Ok(())
        }

        fn destroy_window(&mut self, window: WindowId) -> Result<(), HostError> {
            self.destroyed.push(window);
            Ok(())
        }
    }

    fn configure(
        presenter: &mut FakePresenter,
        bridge: &mut WindowBridge,
        app: &mut PortalApp,
        key: &str,
        width: u32,
        height: u32,
    ) {
        let id = bridge.window_id(key).expect("window is bound");
        bridge
            .handle_event(
                presenter,
                app,
                &WindowEvent::Configure {
                    window: id,
                    width,
                    height,
                },
            )
            .unwrap();
    }

    fn pointer_event(window: WindowId, kind: PointerKind, x: f64, y: f64) -> WindowEvent {
        WindowEvent::Pointer {
            window,
            kind,
            source: InputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        }
    }

    fn touch_event(window: WindowId, phase: TouchPhase, x: f64, y: f64) -> WindowEvent {
        WindowEvent::Touch {
            window,
            phase,
            id: 1,
            x,
            y,
        }
    }

    fn surface_bytes(surface: &cairo::ImageSurface) -> Vec<u8> {
        surface.flush();
        let stride = surface.stride() as usize;
        let height = surface.height() as usize;
        let mut bytes = Vec::new();
        surface
            .with_data(|data| bytes.extend_from_slice(&data[..stride * height]))
            .unwrap();
        bytes
    }

    fn mount_request(
        fixture: &std::path::Path,
        name: &str,
        options: &BTreeMap<String, DbusValue>,
    ) -> (PortalApp, String) {
        mount_mode_request(fixture, name, ChooserMode::OpenFile, options)
    }

    fn mount_mode_request(
        fixture: &std::path::Path,
        name: &str,
        mode: ChooserMode,
        options: &BTreeMap<String, DbusValue>,
    ) -> (PortalApp, String) {
        let mut app = PortalApp::mount_with_bus_address(
            dev_env(fixture),
            &[],
            Some(format!(
                "unix:path={}",
                fixture.join("missing-bus.sock").display()
            )),
        )
        .unwrap();
        let title = if mode == ChooserMode::SaveFile {
            "Save File"
        } else {
            "Open File"
        };
        app.backend
            .start_request(
                mode,
                format!("/org/freedesktop/portal/desktop/request/test/{name}"),
                "test.app".to_string(),
                crate::request::RequestWindow {
                    parent_window: String::new(),

                    title: title.to_string(),
                },
                options,
                crate::request::ReplyTarget {
                    destination: ":1.99".to_string(),
                    reply_serial: 9,
                },
            )
            .unwrap();
        let handle = app.backend.active_handles()[0].clone();
        (app, handle)
    }

    fn dev_env(dir: &Path) -> AppEnv {
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let paths = Paths::resolve(
            &MapEnv::new()
                .with("HOME", home.to_string_lossy())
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
                ),
        )
        .unwrap();
        AppEnv {
            identity: tinshell_app::AppIdentity::development("portal", "portal"),
            paths,
        }
    }

    #[test]
    fn startup_rules_declare_an_eager_app() {
        let lazy = std::hint::black_box(LAZY_START);
        assert!(!lazy);
        let dir =
            std::env::temp_dir().join(format!("tinshell-portal-app-rules-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = PortalApp::mount(dev_env(&dir), &[]).unwrap();
        assert!(!app.dbus_connected());
        assert_eq!(app.env.paths.deployment, Deployment::Development);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_connection_schedules_a_retry_deadline() {
        let dir =
            std::env::temp_dir().join(format!("tinshell-portal-app-retry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let address = format!("unix:path={}", dir.join("missing-bus.sock").display());
        let app = PortalApp::mount_with_bus_address(dev_env(&dir), &[], Some(address)).unwrap();
        let mut service = app.service().unwrap();
        assert!(!service.state.dbus_connected());
        assert!(service.state.startup_error().is_some());
        let deadline = service.state.next_deadline_ms().unwrap();
        assert_eq!(deadline, service.runtime.now_ms() + DBUS_RETRY_INTERVAL_MS);
        let _ = service.poll(Some(Duration::ZERO));
        assert!(service.state.next_deadline_ms().is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chooser_key_events_ignore_modifier_keys_and_edit_path_and_name() {
        let dir =
            std::env::temp_dir().join(format!("tinshell-portal-app-keys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("alpha.txt"), b"alpha").unwrap();
        let mut options = BTreeMap::new();
        options.insert(
            "current_folder".to_string(),
            DbusValue::Array(
                home.to_string_lossy()
                    .bytes()
                    .chain(std::iter::once(0))
                    .map(DbusValue::Byte)
                    .collect(),
            ),
        );
        let (mut app, handle) = mount_request(&dir, "keys", &options);
        let mut presenter = FakePresenter::default();
        let mut bridge = WindowBridge::new(1.0);
        bridge.sync(&mut presenter, &app).unwrap();
        configure(&mut presenter, &mut bridge, &mut app, &handle, 630, 420);
        let id = bridge.window_id(&handle).unwrap();
        let key = |window: WindowId,
                   keysym: Option<u32>,
                   utf8: Option<&str>,
                   pressed: bool,
                   modifiers: KeyModifiers| WindowEvent::Key {
            window,
            keycode: 0,
            keysym,
            utf8: utf8.map(str::to_string),
            pressed,
            modifiers,
        };
        let ctrl = KeyModifiers {
            ctrl: true,
            ..KeyModifiers::default()
        };
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &key(id, Some(u32::from('l')), Some("\u{c}"), true, ctrl),
            )
            .unwrap();
        assert!(app.backend.window(&handle).unwrap().path_editing);
        let before = app
            .backend
            .window(&handle)
            .unwrap()
            .path_input
            .text()
            .to_string();
        for keysym in [0xffe1, 0xffe3, 0xffe5, 0xffe9, 0xffeb, 0xfe03, 0xff7e] {
            bridge
                .handle_event(
                    &mut presenter,
                    &mut app,
                    &key(id, Some(keysym), None, true, KeyModifiers::default()),
                )
                .unwrap();
            bridge
                .handle_event(
                    &mut presenter,
                    &mut app,
                    &key(id, Some(keysym), None, false, KeyModifiers::default()),
                )
                .unwrap();
        }
        assert_eq!(
            app.backend.window(&handle).unwrap().path_input.text(),
            before
        );
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &key(id, Some(0xff51), None, true, KeyModifiers::default()),
            )
            .unwrap();
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &key(id, Some(0xff53), None, true, KeyModifiers::default()),
            )
            .unwrap();
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &key(id, Some(0xff57), None, true, KeyModifiers::default()),
            )
            .unwrap();
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &key(
                    id,
                    Some(u32::from('z')),
                    Some("z"),
                    true,
                    KeyModifiers::default(),
                ),
            )
            .unwrap();
        let path_text = app
            .backend
            .window(&handle)
            .unwrap()
            .path_input
            .text()
            .to_string();
        assert!(path_text.ends_with('z'), "path text was {path_text:?}");
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &key(id, Some(u32::from('a')), Some("\u{1}"), true, ctrl),
            )
            .unwrap();
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &key(id, Some(0xff08), None, true, KeyModifiers::default()),
            )
            .unwrap();
        assert!(
            app.backend
                .window(&handle)
                .unwrap()
                .path_input
                .text()
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(&dir);

        let dir = std::env::temp_dir().join(format!(
            "tinshell-portal-app-save-keys-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let mut save_options = BTreeMap::new();
        save_options.insert(
            "current_name".to_string(),
            DbusValue::String("draft.txt".to_string()),
        );
        let (mut app, handle) =
            mount_mode_request(&dir, "save_keys", ChooserMode::SaveFile, &save_options);
        let mut presenter = FakePresenter::default();
        let mut bridge = WindowBridge::new(1.0);
        bridge.sync(&mut presenter, &app).unwrap();
        configure(&mut presenter, &mut bridge, &mut app, &handle, 630, 420);
        let id = bridge.window_id(&handle).unwrap();
        let initial = app
            .backend
            .window(&handle)
            .unwrap()
            .name_input
            .text()
            .to_string();
        for keysym in [0xffe1, 0xffe3, 0xffe5, 0xffe9, 0xffeb, 0xfe03] {
            bridge
                .handle_event(
                    &mut presenter,
                    &mut app,
                    &key(id, Some(keysym), Some(""), true, KeyModifiers::default()),
                )
                .unwrap();
        }
        assert_eq!(
            app.backend.window(&handle).unwrap().name_input.text(),
            initial
        );
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &key(id, Some(u32::from('a')), Some("\u{1}"), true, ctrl),
            )
            .unwrap();
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &key(id, Some(0xff08), None, true, KeyModifiers::default()),
            )
            .unwrap();
        assert_eq!(app.backend.window(&handle).unwrap().name_input.text(), "");
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &key(
                    id,
                    Some(u32::from('n')),
                    Some("n"),
                    true,
                    KeyModifiers::default(),
                ),
            )
            .unwrap();
        assert_eq!(app.backend.window(&handle).unwrap().name_input.text(), "n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_as_clicks_land_on_rendered_boundaries_through_bridge_at_scales() {
        use tinshell_draw::{Paint, TextStyle, TextStyleWeight};
        use tinshell_theme::FONT_FAMILY;
        use tinshell_ui::LIVE_INHERITED_FONT_SIZE;
        use tinshell_ui::text_input::layout_caret_x;
        let dir = std::env::temp_dir().join(format!(
            "tinshell-portal-app-save-click-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let mut options = BTreeMap::new();
        options.insert(
            "current_folder".to_string(),
            DbusValue::Array(
                home.to_string_lossy()
                    .bytes()
                    .chain(std::iter::once(0))
                    .map(DbusValue::Byte)
                    .collect(),
            ),
        );
        options.insert(
            "current_name".to_string(),
            DbusValue::String(
                "a-very-long-save-as-filename-that-scrolls-past-the-entry-width.png".to_string(),
            ),
        );
        let (mut app, handle) =
            mount_mode_request(&dir, "save_click_bridge", ChooserMode::SaveFile, &options);
        app.backend
            .window_mut(&handle)
            .unwrap()
            .name_input
            .clear_selection();
        app.backend
            .window_mut(&handle)
            .unwrap()
            .caret_pulse
            .touch(0);
        app.backend.window_mut(&handle).unwrap().now_ms = 0;
        let mut presenter = FakePresenter::default();
        let mut bridge = WindowBridge::new(1.0);
        bridge.sync(&mut presenter, &app).unwrap();
        configure(&mut presenter, &mut bridge, &mut app, &handle, 630, 420);
        let id = bridge.window_id(&handle).unwrap();
        let layout = ChooserLayout::compute(app.backend.window(&handle).unwrap());
        let inner = crate::render::name_entry_inner_rect(layout.name_entry.unwrap());
        let mut draw_style =
            TextStyle::new(LIVE_INHERITED_FONT_SIZE, Paint::new(1.0, 1.0, 1.0, 1.0));
        draw_style.family = FONT_FAMILY.to_string();
        draw_style.weight = TextStyleWeight::Normal;
        let display = app
            .backend
            .window(&handle)
            .unwrap()
            .name_input
            .visible_text();
        let (surface, cr) = tinshell_draw::Canvas::new_surface(1, 1).unwrap();
        let canvas = tinshell_draw::Canvas::new(&cr);
        let text_layout = canvas.pango_layout_logical(&display, &draw_style);
        let scroll = app
            .backend
            .window(&handle)
            .unwrap()
            .name_input
            .scroll_offset(&canvas, inner.width, &draw_style);
        assert!(scroll > 0.0, "long save name starts scrolled");
        let boundaries: Vec<f64> = (0..=display.chars().count())
            .map(|index| inner.x + layout_caret_x(&text_layout, &display, index) - scroll)
            .collect();
        drop(cr);
        drop(surface);
        let len = display.chars().count();
        let visible: Vec<usize> = (0..=len)
            .filter(|index| {
                let x = boundaries[*index];
                x >= inner.x && x <= inner.right() - 1.0
            })
            .collect();
        assert!(visible.len() > 6);
        let y = inner.y + inner.height / 2.0;
        for target in [
            visible[1],
            visible[visible.len() / 2],
            visible[visible.len() - 1],
        ] {
            let boundary = boundaries[target];
            let x = (boundary + 0.5).min(inner.right() - 0.5);
            bridge
                .handle_event(
                    &mut presenter,
                    &mut app,
                    &pointer_event(id, PointerKind::Press(0x110), x, y),
                )
                .unwrap();
            assert_eq!(
                app.backend.window(&handle).unwrap().name_input.cursor(),
                target,
                "bridge click at {x}"
            );
            bridge
                .handle_event(
                    &mut presenter,
                    &mut app,
                    &pointer_event(id, PointerKind::Release(0x110), x, y),
                )
                .unwrap();
            for scale in [1.0, 2.0] {
                let surface = app.render_window(&handle, 630, 420, scale).unwrap();
                surface.flush();
                let stride = surface.stride() as usize;
                let width_px = surface.width() as usize;
                let height_px = surface.height() as usize;
                let mut bytes = Vec::new();
                surface
                    .with_data(|data| bytes.extend_from_slice(&data[..stride * height_px]))
                    .unwrap();
                let mut min_accent = usize::MAX;
                for py in ((inner.y * scale) as usize)..((inner.bottom() * scale).ceil() as usize) {
                    for px in
                        ((inner.x * scale) as usize)..((inner.right() * scale).ceil() as usize)
                    {
                        if px >= width_px || py >= height_px {
                            continue;
                        }
                        let offset = py * stride + px * 4;
                        let (b, g, r, a) = (
                            bytes[offset],
                            bytes[offset + 1],
                            bytes[offset + 2],
                            bytes[offset + 3],
                        );
                        if b > 180 && r > 80 && g > 100 && b > r.saturating_add(30) && a > 120 {
                            min_accent = min_accent.min(px);
                        }
                    }
                }
                assert!(min_accent != usize::MAX, "caret renders at {scale}x");
                let expected = boundary * scale;
                assert!(
                    (min_accent as f64 - expected).abs() <= 2.0 * scale + 2.0,
                    "{scale}x click {x} rendered caret at {min_accent}, expected {expected}"
                );
            }
        }
        let start = visible[1];
        let end = visible[4];
        let start_x = boundaries[start] + 0.5;
        let end_x = boundaries[end] + 0.5;
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &pointer_event(id, PointerKind::Press(0x110), start_x, y),
            )
            .unwrap();
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &pointer_event(id, PointerKind::Motion, end_x, y),
            )
            .unwrap();
        let window = app.backend.window(&handle).unwrap();
        assert_eq!(window.name_input.selection(), Some((start, end)));
        assert_eq!(window.name_input.cursor(), end);
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &pointer_event(id, PointerKind::Release(0x110), end_x, y),
            )
            .unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pointer_preview_open_button_accepts_selected_file_through_bridge() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-portal-app-preview-open-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("alpha.txt"), b"alpha").unwrap();
        let mut options = BTreeMap::new();
        options.insert(
            "current_folder".to_string(),
            DbusValue::Array(
                home.to_string_lossy()
                    .bytes()
                    .chain(std::iter::once(0))
                    .map(DbusValue::Byte)
                    .collect(),
            ),
        );
        let (mut app, handle) = mount_request(&dir, "preview", &options);
        let mut presenter = FakePresenter::default();
        let mut bridge = WindowBridge::new(1.0);
        bridge.sync(&mut presenter, &app).unwrap();
        configure(&mut presenter, &mut bridge, &mut app, &handle, 630, 420);
        let id = bridge.window_id(&handle).unwrap();

        let (row, toggle) = {
            let window = app.backend.window(&handle).unwrap();
            let layout = ChooserLayout::compute(window);
            (layout.row_rect(0, 0.0), layout.preview_toggle)
        };
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &pointer_event(
                    id,
                    PointerKind::Press(0x110),
                    row.x + row.width / 2.0,
                    row.y + row.height / 2.0,
                ),
            )
            .unwrap();
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &pointer_event(
                    id,
                    PointerKind::Press(0x110),
                    toggle.x + toggle.width / 2.0,
                    toggle.y + toggle.height / 2.0,
                ),
            )
            .unwrap();
        let button = {
            let window = app.backend.window(&handle).unwrap();
            assert!(window.preview_path.is_some());
            let layout = ChooserLayout::compute(window);
            let pane = layout.preview.expect("preview pane visible");
            preview_open_box(window, pane).expect("preview open button present")
        };
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &pointer_event(
                    id,
                    PointerKind::Press(0x110),
                    button.x + button.width / 2.0,
                    button.y + button.height / 2.0,
                ),
            )
            .unwrap();
        let replies = app.backend.take_replies();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].code, 0);
        assert!(
            replies[0]
                .uris
                .as_ref()
                .is_some_and(|uris| uris.iter().any(|uri| uri.ends_with("/alpha.txt")))
        );
        bridge.sync(&mut presenter, &app).unwrap();
        assert!(bridge.window_id(&handle).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn touch_tap_selects_and_double_tap_accepts_file_through_bridge() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-portal-app-touch-tap-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("alpha.txt"), b"alpha").unwrap();
        let (mut app, handle) = mount_request(&dir, "touch_tap", &BTreeMap::new());
        let mut presenter = FakePresenter::default();
        let mut bridge = WindowBridge::new(1.0);
        bridge.sync(&mut presenter, &app).unwrap();
        configure(&mut presenter, &mut bridge, &mut app, &handle, 630, 420);
        let id = bridge.window_id(&handle).unwrap();
        let row = {
            let window = app.backend.window(&handle).unwrap();
            ChooserLayout::compute(window).row_rect(0, 0.0)
        };
        let x = row.x + row.width / 2.0;
        let y = row.y + row.height / 2.0;
        let base = surface_bytes(&app.render_window(&handle, 630, 420, 1.0).unwrap());

        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &touch_event(id, TouchPhase::Motion, x, y),
            )
            .unwrap();
        let after_motion = surface_bytes(&app.render_window(&handle, 630, 420, 1.0).unwrap());
        assert_eq!(base, after_motion);

        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &touch_event(id, TouchPhase::Down, x, y),
            )
            .unwrap();
        let hovered = surface_bytes(&app.render_window(&handle, 630, 420, 1.0).unwrap());
        assert_ne!(base, hovered);
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &touch_event(id, TouchPhase::Up, x, y),
            )
            .unwrap();
        assert!(app.backend.window(&handle).is_some_and(|window| {
            window
                .picked_entries()
                .iter()
                .any(|entry| entry.name == "alpha.txt")
        }));
        // Clear the row tap after the rendered hover frame so the double-tap
        // pair below runs on its own clock interval.
        let header = {
            let window = app.backend.window(&handle).unwrap();
            ChooserLayout::compute(window).columns.size_header
        };
        for phase in [TouchPhase::Down, TouchPhase::Up] {
            bridge
                .handle_event(
                    &mut presenter,
                    &mut app,
                    &touch_event(
                        id,
                        phase,
                        header.x + header.width / 2.0,
                        header.y + header.height / 2.0,
                    ),
                )
                .unwrap();
        }
        for _ in 0..2 {
            bridge
                .handle_event(
                    &mut presenter,
                    &mut app,
                    &touch_event(id, TouchPhase::Down, x, y),
                )
                .unwrap();
            bridge
                .handle_event(
                    &mut presenter,
                    &mut app,
                    &touch_event(id, TouchPhase::Up, x, y),
                )
                .unwrap();
        }
        let replies = app.backend.take_replies();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].code, 0);
        assert!(
            replies[0]
                .uris
                .as_ref()
                .is_some_and(|uris| uris.iter().any(|uri| uri.ends_with("/alpha.txt")))
        );
        bridge.sync(&mut presenter, &app).unwrap();
        assert!(bridge.window_id(&handle).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn touch_drags_preview_divider_and_cancel_ends_drag_through_bridge() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-portal-app-touch-drag-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("alpha.txt"), b"alpha").unwrap();
        let (mut app, handle) = mount_request(&dir, "touch_drag", &BTreeMap::new());
        let mut presenter = FakePresenter::default();
        let mut bridge = WindowBridge::new(1.0);
        bridge.sync(&mut presenter, &app).unwrap();
        configure(&mut presenter, &mut bridge, &mut app, &handle, 630, 420);
        let id = bridge.window_id(&handle).unwrap();
        let (row, toggle) = {
            let window = app.backend.window(&handle).unwrap();
            let layout = ChooserLayout::compute(window);
            (layout.row_rect(0, 0.0), layout.preview_toggle)
        };
        for (x, y) in [
            (row.x + row.width / 2.0, row.y + row.height / 2.0),
            (
                toggle.x + toggle.width / 2.0,
                toggle.y + toggle.height / 2.0,
            ),
        ] {
            bridge
                .handle_event(
                    &mut presenter,
                    &mut app,
                    &touch_event(id, TouchPhase::Down, x, y),
                )
                .unwrap();
            bridge
                .handle_event(
                    &mut presenter,
                    &mut app,
                    &touch_event(id, TouchPhase::Up, x, y),
                )
                .unwrap();
        }
        let (divider_x, divider_y, target_x, other_x) = {
            let window = app.backend.window(&handle).unwrap();
            let layout = ChooserLayout::compute(window);
            let pane = layout.preview.expect("preview pane visible");
            let start_width = window
                .preview_width()
                .min(crate::render::preview_max_width(window));
            (
                pane.x,
                pane.y + pane.height / 2.0,
                pane.x + start_width - 240.0,
                pane.x + start_width - 420.0,
            )
        };
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &touch_event(id, TouchPhase::Down, divider_x, divider_y),
            )
            .unwrap();
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &touch_event(id, TouchPhase::Motion, target_x, divider_y),
            )
            .unwrap();
        assert_eq!(
            app.backend
                .window(&handle)
                .map(|window| window.preview_width()),
            Some(240.0)
        );
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &touch_event(id, TouchPhase::Cancel, target_x, divider_y),
            )
            .unwrap();
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &touch_event(id, TouchPhase::Motion, other_x, divider_y),
            )
            .unwrap();
        assert_eq!(
            app.backend
                .window(&handle)
                .map(|window| window.preview_width()),
            Some(240.0)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn configure_resize_adopts_live_chooser_geometry_in_place() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-portal-app-configure-resize-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("alpha.txt"), b"alpha").unwrap();
        let (mut app, handle) = mount_request(&dir, "configure_resize", &BTreeMap::new());
        let mut presenter = FakePresenter::default();
        let mut bridge = WindowBridge::new(1.0);
        bridge.sync(&mut presenter, &app).unwrap();
        let initial_spec = app.window_bindings()[0].spec.clone();
        configure(&mut presenter, &mut bridge, &mut app, &handle, 780, 520);
        let id = bridge.window_id(&handle).unwrap();
        assert!(presenter.destroyed.is_empty());
        assert_eq!(app.window_bindings()[0].spec, initial_spec);
        let (layout, hidden_button) = {
            let window = app.backend.window(&handle).unwrap();
            assert_eq!(window.surface_size(), (780.0, 520.0));
            let layout = ChooserLayout::compute(window);
            (layout.clone(), layout.hidden_button)
        };
        assert_eq!(
            layout.surface,
            tinshell_draw::Rect::new(0.0, 0.0, 780.0, 520.0)
        );
        let surface = app.render_window(&handle, 780, 520, 1.0).unwrap();
        assert_eq!((surface.width(), surface.height()), (780, 520));
        let (x, y) = (
            hidden_button.x + hidden_button.width / 2.0,
            hidden_button.y + hidden_button.height / 2.0,
        );
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &pointer_event(id, PointerKind::Press(0x110), x, y),
            )
            .unwrap();
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &pointer_event(id, PointerKind::Release(0x110), x, y),
            )
            .unwrap();
        assert!(app.backend.window(&handle).unwrap().hidden);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pointer_cursor_reports_resize_over_the_preview_divider_and_while_dragging() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-portal-app-divider-cursor-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("alpha.txt"), b"alpha").unwrap();
        let (mut app, handle) = mount_request(&dir, "divider_cursor", &BTreeMap::new());
        let mut presenter = FakePresenter::default();
        let mut bridge = WindowBridge::new(1.0);
        bridge.sync(&mut presenter, &app).unwrap();
        configure(&mut presenter, &mut bridge, &mut app, &handle, 630, 420);
        let id = bridge.window_id(&handle).unwrap();
        let (row, toggle) = {
            let window = app.backend.window(&handle).unwrap();
            let layout = ChooserLayout::compute(window);
            (layout.row_rect(0, 0.0), layout.preview_toggle)
        };
        for (x, y) in [
            (row.x + row.width / 2.0, row.y + row.height / 2.0),
            (
                toggle.x + toggle.width / 2.0,
                toggle.y + toggle.height / 2.0,
            ),
        ] {
            bridge
                .handle_event(
                    &mut presenter,
                    &mut app,
                    &pointer_event(id, PointerKind::Press(0x110), x, y),
                )
                .unwrap();
            bridge
                .handle_event(
                    &mut presenter,
                    &mut app,
                    &pointer_event(id, PointerKind::Release(0x110), x, y),
                )
                .unwrap();
        }
        let (divider_x, divider_y, listing_x) = {
            let window = app.backend.window(&handle).unwrap();
            let layout = ChooserLayout::compute(window);
            let pane = layout.preview.expect("preview pane visible");
            (
                pane.x,
                pane.y + pane.height / 2.0,
                layout.listing.x + layout.listing.width / 2.0,
            )
        };
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &pointer_event(id, PointerKind::Motion, divider_x, divider_y),
            )
            .unwrap();
        assert_eq!(
            app.pointer_cursor(&handle, divider_x, divider_y),
            CursorRole::EwResize
        );
        assert_eq!(
            app.pointer_cursor(&handle, listing_x, divider_y),
            CursorRole::Default
        );
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &pointer_event(id, PointerKind::Press(0x110), divider_x, divider_y),
            )
            .unwrap();
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &pointer_event(id, PointerKind::Motion, listing_x, divider_y),
            )
            .unwrap();
        assert_eq!(
            app.pointer_cursor(&handle, listing_x, divider_y),
            CursorRole::EwResize
        );
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &pointer_event(id, PointerKind::Release(0x110), listing_x, divider_y),
            )
            .unwrap();
        assert_eq!(app.pointer_cursor(&handle, 2.0, 2.0), CursorRole::Default);
        bridge
            .handle_event(
                &mut presenter,
                &mut app,
                &pointer_event(id, PointerKind::Leave, 0.0, 0.0),
            )
            .unwrap();
        assert_eq!(app.pointer_cursor(&handle, 2.0, 2.0), CursorRole::Default);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn host_fingerprint_tracks_caret_pulse_and_column_widths() {
        let dir =
            std::env::temp_dir().join(format!("tinshell-portal-app-caret-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (mut app, handle) = mount_mode_request(
            &dir,
            "caret_fingerprint",
            ChooserMode::SaveFile,
            &BTreeMap::new(),
        );
        app.backend
            .window_mut(&handle)
            .unwrap()
            .caret_pulse
            .touch(0);
        app.backend.window_mut(&handle).unwrap().now_ms = 0;
        let full = app.host_fingerprint();
        app.backend.window_mut(&handle).unwrap().now_ms = 1050;
        let half = app.host_fingerprint();
        assert_ne!(full, half, "caret fade changes the host fingerprint");
        app.backend.window_mut(&handle).unwrap().now_ms = 1800;
        let back = app.host_fingerprint();
        assert_eq!(full, back, "caret returns after the blink cycle");
        app.backend.window_mut(&handle).unwrap().column_widths.size = Some(140.0);
        assert_ne!(app.host_fingerprint(), back);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn external_preview_write_changes_host_fingerprint_and_syncs_on_poll() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-portal-app-preview-sync-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let (mut app, handle) = mount_request(&dir, "preview_sync", &BTreeMap::new());
        let mut runtime = tinshell_app::Runtime::new().unwrap();
        app.attach_wake(runtime.control());
        let before = app.host_fingerprint();
        let store_path = app.env.paths.state_file("media-preview", "state.json");
        let mut external = tinshell_services::media_preview::PreviewStore::new(store_path);
        let started = std::time::Instant::now();
        external.set_width(360);
        let _ = runtime
            .poll(Some(std::time::Duration::from_secs(2)))
            .unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "preview store write did not wake the idle portal: {:?}",
            started.elapsed()
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while app
            .preview_revisions()
            .first()
            .is_none_or(|(_, revision)| *revision == 0)
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(5));
        }
        let after = app.host_fingerprint();
        assert_ne!(before, after);
        app.poll_service();
        let window = app.backend.window(&handle).unwrap();
        assert_eq!(window.preview_settings.width, 360);
        assert_eq!(window.preview_width(), 360.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pointer_cursor_marks_path_edit_and_save_name_as_text() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-portal-app-text-cursor-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let (mut app, handle) = mount_request(&dir, "text_cursor", &BTreeMap::new());
        let mut presenter = FakePresenter::default();
        let mut bridge = WindowBridge::new(1.0);
        bridge.sync(&mut presenter, &app).unwrap();
        configure(&mut presenter, &mut bridge, &mut app, &handle, 630, 420);
        {
            let window = app.backend.window_mut(&handle).unwrap();
            window.begin_path_edit();
        }
        let (path_point, outside) = {
            let window = app.backend.window(&handle).unwrap();
            let layout = ChooserLayout::compute(window);
            let inner = crate::render::path_edit_inner_rect(&layout);
            (
                (inner.x + inner.width / 2.0, inner.y + inner.height / 2.0),
                (layout.listing.x + 10.0, layout.listing.y + 60.0),
            )
        };
        assert_eq!(
            app.pointer_cursor(&handle, path_point.0, path_point.1),
            CursorRole::Text
        );
        assert_eq!(
            app.pointer_cursor(&handle, outside.0, outside.1),
            CursorRole::Default
        );
        app.backend.window_mut(&handle).unwrap().end_path_edit();
        assert_eq!(
            app.pointer_cursor(&handle, path_point.0, path_point.1),
            CursorRole::Default
        );

        let save_dir = dir.join("save");
        std::fs::create_dir_all(save_dir.join("home")).unwrap();
        let mut save_options = BTreeMap::new();
        save_options.insert(
            "current_name".to_string(),
            DbusValue::String("draft.txt".to_string()),
        );
        let (save_app, save_handle) = mount_mode_request(
            &save_dir,
            "text_cursor_save",
            ChooserMode::SaveFile,
            &save_options,
        );
        let name_point = {
            let window = save_app.backend.window(&save_handle).unwrap();
            let layout = ChooserLayout::compute(window);
            let inner = crate::render::name_entry_inner_rect(layout.name_entry.unwrap());
            (inner.x + inner.width / 2.0, inner.y + inner.height / 2.0)
        };
        assert_eq!(
            save_app.pointer_cursor(&save_handle, name_point.0, name_point.1),
            CursorRole::Text
        );
        assert_eq!(
            save_app.pointer_cursor(&save_handle, 2.0, 2.0),
            CursorRole::Default
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
