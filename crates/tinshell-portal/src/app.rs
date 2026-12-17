//! Portal app state, host hooks and mount entry.

use std::collections::BTreeMap;
use std::time::Duration;

use cairo::ImageSurface;
use tinshell_app::{
    AppEnv, AppError, CommandRegistry, ConfigApp, KeyModifiers, Service, ServiceError,
    ServiceHooks, WindowApplication, WindowBinding, WindowEvent, register_config_commands,
};
use tinshell_config::ConfigStore;
use tinshell_services::dbus::DbusError as SharedDbusError;
use tinshell_ui::{Key, Modifiers};
use tinshell_window::{WindowAppId, WindowSizeRules, WindowSpec};

use crate::commands;
use crate::config;
use crate::dbus::{DbusError, PortalDbus};
use crate::pointer::{PortalPointerState, handle_pointer};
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
    bus_address: Option<String>,
    startup_error: Option<String>,
    clock_ms: u64,
    next_deadline_ms: Option<u64>,
    poll_interval_ms: u64,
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
        let backend = PortalBackend::new(env.identity.service_names().clone(), env.paths.clone());
        Ok(Self {
            config,
            env,
            backend,
            chooser_open: false,
            dbus: None,
            bus_address,
            startup_error: None,
            clock_ms: 0,
            next_deadline_ms: None,
            poll_interval_ms: DBUS_POLL_INTERVAL_MS,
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
                Ok(())
            }
            Err(error) => {
                self.startup_error = Some(error.to_string());
                Err(error)
            }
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
                self.startup_error = Some(error.to_string());
                Err(error)
            }
        }
    }

    /// Next loop deadline in monotonic milliseconds.
    pub fn next_deadline_ms(&self) -> Option<u64> {
        self.next_deadline_ms
    }

    fn schedule_next(&mut self) {
        let interval = if self.dbus.is_some() {
            self.poll_interval_ms
        } else {
            DBUS_RETRY_INTERVAL_MS
        };
        self.next_deadline_ms = Some(self.clock_ms + interval);
    }

    fn poll_service(&mut self) {
        if self.dbus.is_none() && self.next_deadline_ms.is_some_and(|at| self.clock_ms >= at) {
            let _ = self.start_dbus();
            self.schedule_next();
        }
        let _ = self.poll_dbus();
    }

    fn tick_service(&mut self, now_ms: u64) {
        self.clock_ms = now_ms;
        if self.dbus.is_some() {
            self.next_deadline_ms = Some(now_ms + self.poll_interval_ms);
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

/// Attach the portal D-Bus endpoint to the shared service loop.
///
/// Hooks are installed before the startup attempt so a failed connection is
/// retried on the loop deadline.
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
            WindowEvent::Focus { .. } | WindowEvent::Configure { .. } => {}
            WindowEvent::Key { modifiers, .. } => {
                if let Some(state) = self.pointers.get_mut(&handle) {
                    state.modifiers = map_modifiers(*modifiers);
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
                let Some(key) = map_key(*keysym, utf8.as_deref()) else {
                    return;
                };
                let mods = map_modifiers(*modifiers);
                let _ = window.handle_key(key, mods);
                if window.was_destroyed() {
                    self.pointers.remove(&handle);
                    self.backend.sync_handle(&handle);
                }
            }
            WindowEvent::Pointer { .. } => {
                let Self {
                    backend, pointers, ..
                } = self;
                let Some(window) = backend.window_mut(&handle) else {
                    return;
                };
                let state = pointers.entry(handle.clone()).or_default();
                let _ = handle_pointer(window, state, event);
                if window.was_destroyed() {
                    pointers.remove(&handle);
                    backend.sync_handle(&handle);
                }
            }
            WindowEvent::Touch { .. } => {}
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

fn map_modifiers(modifiers: KeyModifiers) -> Modifiers {
    Modifiers {
        shift: modifiers.shift,
        ctrl: modifiers.ctrl,
        alt: modifiers.alt,
        super_key: modifiers.super_key,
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
    use std::path::Path;
    use tinshell_paths::Deployment;
    use tinshell_paths::{MapEnv, Paths};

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
}
