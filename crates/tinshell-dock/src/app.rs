//! Dock app state and mount entry.

use std::collections::{BTreeMap, BTreeSet};

use tinshell_app::{
    AppEnv, AppError, CommandRegistry, ConfigApp, OutputId, OutputInfo, Service, ServiceError,
    WindowId, register_config_commands,
};
use tinshell_config::ConfigStore;
use tinshell_draw::Rect;
use tinshell_window::LayerSurfaceSpec;

use tinshell_applets::{Applet, Backend};

use crate::clock::{ClockState, ClockTimeline, DialTime};
use crate::commands;
use crate::config::{self, DockConfig};
use crate::fade::{FADE_MS, Fade};
use crate::host::DockWindowRole;
use crate::input::{PanelAutoClose, PanelHub, SurfaceRouter};
use crate::layout::row_offsets;
use crate::panels::{content_height, menu_panel_rect};
use crate::region::CaptureAxes;
use crate::render::AppletSample;
use crate::row::DockRow;
use crate::state::DockState;
use crate::surface::{corner_layer_spec, dock_layer_spec, menu_layer_spec};

/// Open menu identity for the centred dock menu shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuKind {
    Wifi,
    Bluetooth,
    ScreengrabCapture,
    ScreengrabSettings,
}

impl MenuKind {
    pub fn label(self) -> &'static str {
        match self {
            MenuKind::Wifi => "wifi",
            MenuKind::Bluetooth => "bluetooth",
            MenuKind::ScreengrabCapture => "screengrab-capture",
            MenuKind::ScreengrabSettings => "screengrab-settings",
        }
    }
}

/// Centred menu shell state.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MenuState {
    pub open: Option<MenuKind>,
    pub panel_rect: Option<Rect>,
}

impl MenuState {
    pub fn toggle(
        &mut self,
        kind: MenuKind,
        config: &DockConfig,
        rows: usize,
        max_natural_width: f64,
    ) -> bool {
        if self.open == Some(kind) {
            self.close();
            return false;
        }
        self.open = Some(kind);
        self.panel_rect = Some(menu_panel_rect(config, rows, max_natural_width));
        true
    }

    pub fn close(&mut self) {
        self.open = None;
        self.panel_rect = None;
    }

    pub fn debug_info(&self, config: &DockConfig) -> String {
        let kind = self.open.map(MenuKind::label).unwrap_or("null");
        let shell = crate::panels::MenuShellGeometry::for_config(config);
        let panel = self.panel_rect.unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0));
        format!(
            "kind={kind} shellOpen={} shell={}x{} panel=({:.0},{:.0} {:.0}x{:.0}) maxHeight={:.0}",
            self.open.is_some(),
            shell.shell_width,
            shell.shell_height,
            panel.x,
            panel.y,
            panel.width,
            panel.height,
            content_height(config, shell.max_rows)
        )
    }
}

/// One dock instance: config, runtime state, applet backend, row model and
/// command registry.
pub struct DockApp {
    pub env: AppEnv,
    pub config: ConfigStore,
    pub state: DockState,
    pub backend: Backend,
    pub typed_config: DockConfig,
    pub row: DockRow,
    pub router: SurfaceRouter,
    pub panel_hub: PanelHub,
    pub panel_auto_close: PanelAutoClose,
    pub menus: MenuState,
    pub clock: ClockState,
    pub samples: BTreeMap<String, AppletSample>,
    pub mounted_applets: Vec<Box<dyn Applet>>,
    pub screen_size: (f64, f64),
    pub fade: Fade,
    pub quit_requested: bool,
    pub clock_timeline: ClockTimeline,
    pub clock_deadline_ms: Option<u64>,
    pub host_now_ms: u64,
    pub windows: BTreeMap<WindowId, DockWindowRole>,
    pub configured_windows: BTreeSet<WindowId>,
    pub focused_window: Option<WindowId>,
    pub outputs: BTreeMap<OutputId, OutputInfo>,
    pub selected_output: Option<OutputId>,
    pub output_origin: (i32, i32),
}

impl DockApp {
    pub fn mount(env: AppEnv, args: &[String]) -> Result<Self, AppError> {
        if !args.is_empty() {
            return Err(AppError::Config(format!(
                "dock accepts no startup arguments: {}",
                args.join(" ")
            )));
        }
        let mut config = config::open(&env.paths);
        let mut state = DockState::open(&env.paths);
        state.migrate_legacy_position(&mut config);
        let typed_config = DockConfig::from_store(&config);
        let position = state.position();
        let mode = state.overflow_mode_value();
        let screen_size = (1440.0, 900.0);
        let mut row = DockRow::new(
            typed_config.clone(),
            &position,
            mode,
            screen_size.0,
            screen_size.1,
        );
        row.initial_layout();
        let mut router = SurfaceRouter::new(CaptureAxes::from_geometry(row.geometry()));
        router.attach(&row, &typed_config, 0.0);
        let panel_auto_close = PanelAutoClose::new(
            typed_config.timing.tablet_close_ms,
            typed_config.timing.touch_close_ms,
        );
        let mounted_applets = row
            .applets()
            .iter()
            .filter_map(|key| tinshell_applets::from_key(key))
            .collect();
        let mut samples = BTreeMap::new();
        for key in ["volume", "brightness"] {
            samples.insert(key.to_string(), AppletSample::percent(100.0));
        }
        Ok(Self {
            env,
            config,
            state,
            backend: Backend::new(),
            typed_config,
            row,
            router,
            panel_hub: PanelHub::new(),
            panel_auto_close,
            menus: MenuState::default(),
            clock: ClockState::resting(DialTime::fixed(0, 0, 0)),
            samples,
            mounted_applets,
            screen_size,
            fade: Fade::fade_in(0.0, 0.0, FADE_MS),
            quit_requested: false,
            clock_timeline: ClockTimeline::new(DialTime::fixed(0, 0, 0)),
            clock_deadline_ms: Some(0),
            host_now_ms: 0,
            windows: BTreeMap::new(),
            configured_windows: BTreeSet::new(),
            focused_window: None,
            outputs: BTreeMap::new(),
            selected_output: None,
            output_origin: (0, 0),
        })
    }

    /// Wrap the dock state in the shared app service loop with its host hooks.
    pub fn service(mut self) -> Result<Service<Self>, ServiceError> {
        let registry = self.register_commands();
        let mut service = Service::new(self, registry)?;
        let outputs = service.runtime.outputs();
        service.state.apply_outputs(&outputs);
        service.set_hooks(Self::host_hooks());
        Ok(service)
    }

    /// Layer-surface descriptors for the current dock generation.
    pub fn layer_specs(&self) -> Vec<LayerSurfaceSpec> {
        let panel_open = !self.row.panel_open_set().is_empty();
        vec![
            dock_layer_spec(
                &self.env.identity,
                &self.typed_config,
                self.row.geometry(),
                self.router.band_start,
                self.router.band_len,
                panel_open,
            ),
            menu_layer_spec(
                &self.env.identity,
                &self.typed_config,
                self.menus.open.is_some(),
            ),
            corner_layer_spec(&self.env.identity),
        ]
    }

    /// Current fade opacity at `now_ms`.
    pub fn opacity(&self, now_ms: f64) -> f64 {
        self.fade.sample(now_ms)
    }

    /// Restart the map fade-in from the current opacity.
    pub fn fade_in(&mut self, now_ms: f64) {
        self.fade = Fade::fade_in(self.fade.sample(now_ms), now_ms, FADE_MS);
    }

    /// Start the quit fade-out from the current opacity.
    pub fn fade_out(&mut self, now_ms: f64) {
        self.fade = Fade::fade_out(self.fade.sample(now_ms), now_ms, FADE_MS);
    }

    pub fn register_commands(&mut self) -> CommandRegistry<Self> {
        let mut registry = CommandRegistry::new("dock");
        commands::register(&mut registry);
        register_config_commands(&mut registry, false);
        registry
    }

    /// Re-read the typed config view after a live mutation and keep the row in
    /// step with it.
    pub fn sync_config(&mut self) {
        self.typed_config = DockConfig::from_store(&self.config);
        self.row.sync_config(self.typed_config.clone());
        self.panel_auto_close = PanelAutoClose::new(
            self.typed_config.timing.tablet_close_ms,
            self.typed_config.timing.touch_close_ms,
        );
        self.mounted_applets = self
            .row
            .applets()
            .iter()
            .filter_map(|key| tinshell_applets::from_key(key))
            .collect();
    }

    /// Rebuild the row model at the persisted placement and overflow mode.
    pub fn rebuild_row(&mut self) {
        let position = self.state.position();
        let mode = self.state.overflow_mode_value();
        let typed_config = DockConfig::from_store(&self.config);
        let mut row = DockRow::new(
            typed_config.clone(),
            &position,
            mode,
            self.screen_size.0,
            self.screen_size.1,
        );
        row.initial_layout();
        self.router = SurfaceRouter::new(CaptureAxes::from_geometry(row.geometry()));
        self.router.attach(&row, &typed_config, 0.0);
        self.typed_config = typed_config;
        self.row = row;
        self.panel_hub.close_open_panel();
        self.panel_auto_close
            .set_panel_state(false, crate::input::PanelOrigin::Pointer, 0.0);
    }

    /// Update the monitor size used by row offsets and snap geometry.
    pub fn set_screen_size(&mut self, width: f64, height: f64) {
        self.screen_size = (width, height);
        self.row.set_screen_size(width, height);
    }

    /// Stamp a new wall-clock reading into the dock clock.
    pub fn stamp_clock(&mut self, time: DialTime) {
        self.clock_timeline.stamp(time);
        let mut state = self.clock_timeline.sample();
        state.panel_toggled = self.clock.panel_toggled;
        state.cursor_in_overflow = self.clock.cursor_in_overflow;
        self.clock = state;
    }

    /// Row offset of a named applet on the current placement, if present.
    pub fn applet_offset(&self, name: &str) -> Option<f64> {
        row_offsets(
            self.row.geometry(),
            1,
            self.screen_size.0,
            self.screen_size.1,
            &self.typed_config.layout,
        )
        .first()
        .copied()
        .filter(|_| self.row.entry(name).is_some())
    }

    /// Apply the row's overflow mode and persist it.
    pub fn apply_overflow_mode(&mut self, mode: crate::state::OverflowMode) {
        self.row.set_mode(mode, 0.0);
        self.state.set_overflow_mode_value(mode);
        self.router
            .recompute_band(&self.row, &self.typed_config, 0.0);
    }

    /// Persist and apply a placement change.
    pub fn commit_position(&mut self, position: &str) {
        if self.state.set_position(position) {
            self.rebuild_row();
        }
    }
}

impl ConfigApp for DockApp {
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
    use crate::clock::DialTime;
    use crate::state::OverflowMode;
    use tinshell_app::AppIdentity;
    use tinshell_ipc::{Call, Reply, Request};
    use tinshell_paths::{MapEnv, Paths};

    fn app(name: &str) -> DockApp {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-dock-app-test-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let env = MapEnv::new()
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
        let paths = Paths::resolve(&env).unwrap();
        DockApp::mount(
            AppEnv {
                identity: AppIdentity::development("dock", "dock"),
                paths,
            },
            &[],
        )
        .unwrap()
    }

    #[test]
    fn mount_migrates_legacy_position_and_mounts_applets() {
        let mut app = app("mount");
        assert_eq!(app.mounted_applets.len(), 12);
        assert_eq!(app.row.applets().len(), 12);
        assert_eq!(app.state.position(), crate::state::DEFAULT_POSITION);
        app.stamp_clock(DialTime::fixed(12, 0, 0));
        assert_eq!(app.clock.time.hh, "12");
        app.apply_overflow_mode(OverflowMode::Show);
        assert_eq!(app.row.mode(), OverflowMode::Show);
        assert_eq!(app.state.overflow_mode(), "show");
    }

    #[test]
    fn layer_specs_describe_pill_menu_and_corner_windows() {
        let app = app("specs");
        let specs = app.layer_specs();
        assert_eq!(specs.len(), 3);
        assert_eq!(specs[0].namespace, "tinshell-v2-dev-dock-dock-pill");
        assert_eq!(specs[1].namespace, "tinshell-v2-dev-dock-dock-menu");
        assert_eq!(specs[2].namespace, "tinshell-v2-dev-dock-dock-corner");
        assert_eq!(specs[0].wire_size(), (394, 140));
    }

    #[test]
    fn fade_in_and_out_track_opacity() {
        let mut app = app("fade");
        assert_eq!(app.opacity(0.0), 0.0);
        assert!(app.opacity(100.0) > 0.8);
        assert_eq!(app.opacity(200.0), 1.0);
        app.fade_out(1000.0);
        assert_eq!(app.opacity(1000.0), 1.0);
        assert_eq!(app.opacity(1200.0), 0.0);
        app.fade_in(2000.0);
        assert_eq!(app.opacity(2200.0), 1.0);
    }

    #[test]
    fn service_handles_namespaces_invoke_and_quit() {
        let mut service = app("service").service().unwrap();
        let namespaces = service.handle_request(&Request::new(1, Call::ListNamespaces));
        match namespaces.0.reply {
            Reply::Json { value } => {
                let names = value["namespaces"].as_array().unwrap();
                assert!(names.iter().any(|name| name == "dock"));
                assert!(names.iter().any(|name| name == "applets"));
            }
            other => panic!("expected namespace list, got {other:?}"),
        }
        let ping = service.handle_request(&Request::new(
            2,
            Call::Invoke {
                argv: vec!["dock".into(), "ping".into()],
            },
        ));
        assert_eq!(ping.0.reply, Reply::text("pong"));
        let quit = service.handle_request(&Request::new(3, Call::Quit));
        assert!(quit.1);
        assert_eq!(quit.0.reply, Reply::text("ok"));
    }
}
