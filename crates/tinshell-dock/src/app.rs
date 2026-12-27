//! Dock app state and mount entry.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;
use tinshell_app::{
    AppEnv, AppError, CommandRegistry, ConfigApp, KeyModifiers, OutputId, OutputInfo, Service,
    ServiceError, WindowId, register_config_commands,
};
use tinshell_config::ConfigStore;
use tinshell_draw::Rect;
use tinshell_window::LayerSurfaceSpec;

use tinshell_applets::domains::brightness::brightness_screen_from_json;
use tinshell_applets::domains::volume::{SpeakerKind, VolumeState, no_sink_state};
use tinshell_applets::{Applet, Backend, BackendUpdate};
use tinshell_ipc::applets::AppletEnvelope;
use tinshell_ui::{Key as UiKey, Modifiers as UiModifiers};

use crate::applet_live::{ClockLaneState, ClockTransient, LiveCommitQueue, LiveModels};
use crate::clock::{
    ClockState, ClockTimeline, DialTextIdentity, DialTextState, DialTime, NotchBand, NotchLayer,
    NotchRunState, ReadoutSource, TextLayer,
};
use crate::commands;
use crate::config::{self, ClockMode, DockConfig};
use crate::fade::{FADE_MS, Fade};
use crate::host::DockWindowRole;
use crate::input::{PanelAutoClose, PanelHub, SurfaceRouter};
use crate::layout::row_offsets;
use crate::live::{ElementFade, LiveApplet, LiveState, growth_oh};
use crate::panels::{content_height, menu_panel_rect};
use crate::region::CaptureAxes;
use crate::render::AppletSample;
use crate::row::DockRow;
use crate::runner::{ExternalRunner, SystemRunner};
use crate::state::{DockState, OverflowMode};
use crate::surface::{corner_layer_spec, dock_layer_spec_for_row, menu_layer_spec};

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
#[derive(Debug, Clone, PartialEq)]
pub struct MenuState {
    pub open: Option<MenuKind>,
    pub panel_rect: Option<Rect>,
    pub hovered_row: Option<usize>,
    pub hovered_eye_row: Option<usize>,
    pub scroll: f64,
    pub flick: tinshell_ui::scroll::FlickScroll,
    pub scrollbar: tinshell_ui::scroll::Scrollbar,
    pub option_pin: Option<String>,
    pub pointer: Option<(f64, f64)>,
    pub capture_video: bool,
    pub edit: Option<crate::menu::MenuEdit>,
    pub text_drag: Option<crate::menu::MenuTextDrag>,
    pub closing: Option<MenuKind>,
    pub fade: Fade,
}

impl Default for MenuState {
    fn default() -> Self {
        Self {
            open: None,
            panel_rect: None,
            hovered_row: None,
            hovered_eye_row: None,
            scroll: 0.0,
            flick: tinshell_ui::scroll::FlickScroll::new(),
            scrollbar: tinshell_ui::scroll::Scrollbar::new(
                tinshell_ui::scroll::ScrollbarSpec::dock_menu(),
            ),
            option_pin: None,
            pointer: None,
            capture_video: false,
            edit: None,
            text_drag: None,
            closing: None,
            fade: Fade::fade_in(1.0, 0.0, 0.0),
        }
    }
}

impl MenuState {
    /// Kinds still attached to the menu layer, including a closing fade.
    pub fn active_kind(&self) -> Option<MenuKind> {
        self.open.or(self.closing)
    }

    /// Menu layer opacity at `now_ms`; closed menus paint nothing.
    pub fn opacity(&self, now_ms: f64) -> f64 {
        if self.active_kind().is_none() {
            return 0.0;
        }
        self.fade.sample(now_ms).clamp(0.0, 1.0)
    }

    /// True while the menu layer is fading in or out.
    pub fn is_fading(&self, now_ms: f64) -> bool {
        self.active_kind().is_some() && !self.fade.is_done(now_ms)
    }

    /// Next frame deadline while the menu layer fade runs.
    pub fn next_frame_ms(&self, now_ms: f64, framerate: f64) -> Option<f64> {
        self.active_kind()?;
        self.fade.next_frame_ms(now_ms, framerate)
    }

    pub fn toggle(
        &mut self,
        kind: MenuKind,
        config: &DockConfig,
        rows: usize,
        max_natural_width: f64,
    ) -> bool {
        self.toggle_at(kind, config, rows, max_natural_width, 0.0)
    }

    pub fn toggle_at(
        &mut self,
        kind: MenuKind,
        config: &DockConfig,
        rows: usize,
        max_natural_width: f64,
        now_ms: f64,
    ) -> bool {
        if self.open == Some(kind) {
            let _ = self.begin_close(now_ms, config.timing.menu_fade.max(0.0));
            return false;
        }
        let from = self.opacity(now_ms);
        self.open = Some(kind);
        self.closing = None;
        self.panel_rect = Some(menu_panel_rect(config, rows, max_natural_width));
        self.hovered_row = None;
        self.hovered_eye_row = None;
        self.reset_transient_state();
        self.fade = Fade::fade_in(from, now_ms, config.timing.menu_fade.max(0.0));
        true
    }

    /// Start the close fade and hide logical menu state immediately.
    pub fn begin_close(&mut self, now_ms: f64, duration_ms: f64) -> Option<MenuKind> {
        let was = self.open.take()?;
        let from = self.fade.sample(now_ms).clamp(0.0, 1.0);
        self.closing = Some(was);
        self.fade = Fade::fade_out(from, now_ms, duration_ms.max(0.0));
        if self.fade.is_done(now_ms) {
            self.finish_close();
        }
        Some(was)
    }

    /// Clear the displayed menu and all transient state.
    pub fn close(&mut self) {
        self.open = None;
        self.finish_close();
    }

    fn finish_close(&mut self) {
        self.closing = None;
        self.panel_rect = None;
        self.hovered_row = None;
        self.hovered_eye_row = None;
        self.reset_transient_state();
        self.fade = Fade::fade_out(0.0, 0.0, 0.0);
    }

    /// Advance fade settling; true while fading or when the close fade ends.
    pub fn tick(&mut self, now_ms: f64) -> bool {
        if self.active_kind().is_none() {
            return false;
        }
        let was_fading = !self.fade.is_done(now_ms);
        let settled_now = self.fade.settle(now_ms);
        if self.closing.is_some() && self.fade.is_done(now_ms) {
            self.finish_close();
            return true;
        }
        was_fading || settled_now
    }

    fn reset_transient_state(&mut self) {
        self.scroll = 0.0;
        self.flick.cancel();
        self.scrollbar =
            tinshell_ui::scroll::Scrollbar::new(tinshell_ui::scroll::ScrollbarSpec::dock_menu());
        self.option_pin = None;
        self.pointer = None;
        self.capture_video = false;
        self.edit = None;
        self.text_drag = None;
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

/// Outcome of one capture request from the overlay or command route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureOutcome {
    Cancelled,
    Pending { file: String, video: bool },
    Saved { file: String, video: bool },
    Failed { file: String },
}

/// Delay the capture waits after hiding the dock so the compositor presents it.
pub const CAPTURE_HIDE_SETTLE_MS: f64 = 80.0;

#[derive(Debug, Clone)]
pub struct PendingCapture {
    pub video: bool,
    pub geo: Option<String>,
    pub file: String,
    pub copy: bool,
    pub due_ms: u64,
    pub started_ms: f64,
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
    pub live: LiveState,
    pub models: LiveModels,
    pub live_commits: LiveCommitQueue,
    pub clock_lanes: ClockLaneState,
    pub clock_notch_fade: ElementFade<NotchRunState>,
    pub clock_text_fade: ElementFade<DialTextState>,
    pub menu_spinner: crate::live::SpinnerState,
    pub scene_fingerprint: u64,
    pub pill_fingerprint: u64,
    pub menu_fingerprint: u64,
    pub menu_content_generation: u64,
    pub corner_fingerprint: u64,
    pub scene_dirty: bool,
    pub config_generation: u64,
    pub(crate) sample_refresh_count: u64,
    pub(crate) full_tick_count: u64,
    pub deadline_cache: Option<u64>,
    pub bindings_revision: u64,
    pub binding_signature: Option<u64>,
    pub backend_poll_deadlines: BTreeMap<String, u64>,
    pub mounted_applets: Vec<Box<dyn Applet>>,
    pub screen_size: (f64, f64),
    pub fade: Fade,
    pub quit_requested: bool,
    pub move_pointer_down: bool,
    pub move_drag_origin: Option<(f64, f64)>,
    pub move_last_press_ms: Option<f64>,
    pub move_cancel_rearm: bool,
    pub(crate) touch_holds: BTreeSet<i32>,
    pub clock_timeline: ClockTimeline,
    pub clock_deadline_ms: Option<u64>,
    pub host_now_ms: u64,
    pub(crate) host_anchor: std::time::Instant,
    pub(crate) host_anchor_ms: u64,
    pub windows: BTreeMap<WindowId, DockWindowRole>,
    pub configured_windows: BTreeSet<WindowId>,
    pub configured_pill_size: Option<(u32, u32)>,
    pub focused_window: Option<WindowId>,
    pub outputs: BTreeMap<OutputId, OutputInfo>,
    pub selected_output: Option<OutputId>,
    pub output_origin: (i32, i32),
    pub pending_capture: Option<PendingCapture>,
    pub capture_active: bool,
    pub notify_command: PathBuf,
    pub route_command: PathBuf,
    pub(crate) wl_copy_command: PathBuf,
    pub external: Arc<dyn ExternalRunner>,
}

impl DockApp {
    pub fn mount(env: AppEnv, args: &[String]) -> Result<Self, AppError> {
        let backend = Backend::for_paths(&env.paths);
        Self::mount_with_backend(env, args, backend)
    }

    pub(crate) fn mount_with_backend(
        env: AppEnv,
        args: &[String],
        backend: Backend,
    ) -> Result<Self, AppError> {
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
        let mut app = Self {
            env,
            config,
            state,
            backend,
            typed_config,
            row,
            router,
            panel_hub: PanelHub::new(),
            panel_auto_close,
            menus: MenuState::default(),
            clock: ClockState::resting(DialTime::fixed(0, 0, 0)),
            samples: BTreeMap::new(),
            live: LiveState::new(),
            models: LiveModels::new(),
            live_commits: LiveCommitQueue::default(),
            clock_lanes: ClockLaneState::default(),
            clock_notch_fade: ElementFade::new(),
            clock_text_fade: ElementFade::new(),
            menu_spinner: crate::live::SpinnerState::new(),
            scene_fingerprint: 0,
            pill_fingerprint: 0,
            menu_fingerprint: 0,
            menu_content_generation: 0,
            corner_fingerprint: 0,
            scene_dirty: false,
            config_generation: 0,
            sample_refresh_count: 0,
            full_tick_count: 0,
            deadline_cache: Some(0),
            bindings_revision: 0,
            binding_signature: None,
            backend_poll_deadlines: BTreeMap::new(),
            mounted_applets,
            screen_size,
            fade: Fade::fade_in(0.0, 0.0, FADE_MS),
            quit_requested: false,
            move_pointer_down: false,
            move_drag_origin: None,
            move_last_press_ms: None,
            move_cancel_rearm: false,
            touch_holds: BTreeSet::new(),
            clock_timeline: ClockTimeline::new(DialTime::fixed(0, 0, 0)),
            clock_deadline_ms: Some(0),
            host_now_ms: 0,
            host_anchor: std::time::Instant::now(),
            host_anchor_ms: 0,
            windows: BTreeMap::new(),
            configured_windows: BTreeSet::new(),
            configured_pill_size: None,
            focused_window: None,
            outputs: BTreeMap::new(),
            selected_output: None,
            output_origin: (0, 0),
            pending_capture: None,
            capture_active: false,
            notify_command: PathBuf::from("notify-send"),
            route_command: PathBuf::from("tinshell-route"),
            wl_copy_command: PathBuf::from("wl-copy"),
            external: Arc::new(SystemRunner),
        };
        app.models.external = Some(app.external.clone());
        // The inhibitor handle dies with the process, so re-apply the stored
        // intent before the first model refresh reads the live state.
        let _ = app.backend.call("power", "restoreInhibitState", &[]);
        for key in ["volume", "brightness"] {
            app.refresh_applet_backend(key, 0);
            let interval = poll_interval_ms(&app.typed_config, key).ceil().max(1.0) as u64;
            app.backend_poll_deadlines.insert(key.to_string(), interval);
        }
        app.refresh_all_models(0);
        let _ = app.backend.call(
            "screengrab",
            "syncShowDock",
            &[Value::Bool(app.typed_config.screengrab.show_dock)],
        );
        let _ = app.backend.call("tablet", "startTabletWatchdog", &[]);
        app.schedule_all_polls(0);
        app.seed_clock_lanes();
        app.sync_model_visibility();
        app.pin_allocation_band(0.0);
        app.update_clock_dial(0.0);
        app.refresh_live_samples();
        Ok(app)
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

    pub(crate) fn capture_overlay_geometry(&self) -> crate::panels::OverlayGeometry {
        crate::panels::screengrab_overlay_geometry_for_dock(
            &self.typed_config,
            self.row.geometry(),
            self.screen_size.0,
            self.screen_size.1,
            4,
        )
    }

    /// Layer-surface descriptors for the current dock generation.
    pub fn layer_specs(&self) -> Vec<LayerSurfaceSpec> {
        let panel_open = !self.row.panel_open_set().is_empty();
        vec![
            dock_layer_spec_for_row(
                &self.env.identity,
                &self.typed_config,
                &self.row,
                self.router.band_start,
                self.router.band_len,
                panel_open,
            ),
            match self.menus.active_kind() {
                Some(MenuKind::ScreengrabCapture) => {
                    let overlay = self.capture_overlay_geometry();
                    crate::surface::capture_overlay_spec(&self.env.identity, overlay)
                }
                _ => menu_layer_spec(
                    &self.env.identity,
                    &self.typed_config,
                    self.menus.open.is_some(),
                ),
            },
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
        self.scene_dirty = true;
    }

    /// Start the quit fade-out from the current opacity.
    pub fn fade_out(&mut self, now_ms: f64) {
        self.fade = Fade::fade_out(self.fade.sample(now_ms), now_ms, FADE_MS);
        self.scene_dirty = true;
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
        self.deadline_cache = Some(0);
        self.bindings_revision = self.bindings_revision.wrapping_add(1);
        self.config_generation = self.config_generation.wrapping_add(1);
        self.typed_config = DockConfig::from_store(&self.config);
        self.row.sync_config(self.typed_config.clone());
        self.router.axes = CaptureAxes::from_geometry(self.row.geometry());
        self.pin_allocation_band(self.host_now_ms as f64);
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
        let _ = self.backend.call(
            "screengrab",
            "syncShowDock",
            &[Value::Bool(self.typed_config.screengrab.show_dock)],
        );
        self.refresh_all_models(self.host_now_ms);
        self.sync_model_visibility();
        self.refresh_live_samples();
    }

    /// Poll domain events and sample applets on their timers.
    fn poll_key_hidden(&self, key: &str) -> bool {
        let applet = match key {
            "performance" | "performance.profile" => "performance",
            "battery" | "battery.cap" => "battery",
            "wifi" | "wifi.net" => "wifi",
            "bluetooth" | "bluetooth.net" => "bluetooth",
            "screengrab" => "screengrab",
            "media" => "media",
            "workspaces" => "workspaces",
            "power" => "power",
            "keyboard" => "keyboard",
            "lockSession" => "lockSession",
            _ => return false,
        };
        !self.models.applet_visible(applet)
    }

    pub fn poll_backend(&mut self, now_ms: u64) -> bool {
        let updates = self.backend.poll_updates();
        let mut changed = !updates.is_empty();
        for update in updates {
            self.apply_backend_update(&update, now_ms);
        }
        let due: Vec<String> = self
            .backend_poll_deadlines
            .iter()
            .filter(|(_, deadline)| now_ms >= **deadline)
            .map(|(key, _)| key.clone())
            .collect();
        changed |= !due.is_empty();
        for key in due {
            match key.as_str() {
                "volume" | "brightness" => self.refresh_applet_backend(&key, now_ms),
                group => {
                    let panel_open = self.live.panel.name.as_deref();
                    let panel_closing = panel_open.filter(|name| self.live.is_closing(name));
                    self.models.refresh_group(
                        &mut self.backend,
                        &self.typed_config,
                        group,
                        now_ms,
                        panel_open,
                        panel_closing,
                    );
                }
            }
            let interval = poll_job_interval_ms(&self.typed_config, &key);
            let interval = if self.poll_key_hidden(&key) {
                interval.max(1_000.0)
            } else {
                interval
            };
            self.backend_poll_deadlines
                .insert(key, now_ms.saturating_add(interval.ceil().max(1.0) as u64));
        }
        if changed && self.menus.open.is_some() {
            self.sync_open_menu_panel();
        }
        changed
    }

    /// True while a watcher or worker has queued domain events.
    pub fn wake_pending(&self) -> bool {
        self.backend.wake_pending()
    }

    /// Install the host loop eventfd wake notifier for queued backend events.
    pub fn attach_wake_notifier(&mut self, notify: Arc<dyn Fn() + Send + Sync>) {
        self.backend.attach_wake_notifier(notify);
    }

    pub fn refresh_all_models(&mut self, now_ms: u64) {
        let config = self.typed_config.clone();
        let panel_open = self.live.panel.name.clone();
        let panel_closing = panel_open
            .as_deref()
            .filter(|name| self.live.is_closing(name))
            .map(str::to_string);
        self.models.refresh_all(
            &mut self.backend,
            &config,
            now_ms,
            panel_open.as_deref(),
            panel_closing.as_deref(),
        );
    }

    pub fn schedule_all_polls(&mut self, now_ms: u64) {
        for key in [
            "volume",
            "brightness",
            "performance",
            "performance.profile",
            "battery",
            "battery.cap",
            "workspaces",
            "media",
            "wifi",
            "wifi.net",
            "bluetooth",
            "bluetooth.net",
            "screengrab",
            "power",
            "keyboard",
            "lockSession",
            "tablet",
        ] {
            let interval = poll_job_interval_ms(&self.typed_config, key)
                .ceil()
                .max(1.0) as u64;
            self.backend_poll_deadlines
                .insert(key.to_string(), now_ms.saturating_add(interval));
        }
    }

    /// Read one applet's live reading through the backend domain.
    pub fn refresh_applet_backend(&mut self, key: &str, now_ms: u64) {
        let now = now_ms as f64;
        match key {
            "volume" => {
                let state = match self.backend.call("volume", "volumeState", &[]) {
                    AppletEnvelope::Ok(value) => {
                        VolumeState::from_json(&value).unwrap_or_else(no_sink_state)
                    }
                    AppletEnvelope::Error(_) => no_sink_state(),
                };
                self.apply_volume_state(&state, now);
            }
            "brightness" => {
                let screen = match self.backend.call("brightness", "brightnessState", &[]) {
                    AppletEnvelope::Ok(value) => brightness_screen_from_json(&value),
                    AppletEnvelope::Error(_) => None,
                };
                if let Some(screen) = screen {
                    self.apply_brightness_screen(screen, now);
                }
            }
            _ => {}
        }
    }

    fn apply_backend_update(&mut self, update: &BackendUpdate, now_ms: u64) {
        let now = now_ms as f64;
        if update.domain == "volume"
            && update.member == "volumeState"
            && let Some(state) = VolumeState::from_json(&update.value)
        {
            self.apply_volume_state(&state, now);
            return;
        }
        if update.domain == "brightness"
            && update.member == "brightnessState"
            && let Some(screen) = brightness_screen_from_json(&update.value)
        {
            self.apply_brightness_screen(screen, now);
            return;
        }
        let config = self.typed_config.clone();
        match (update.domain.as_str(), update.member.as_str()) {
            ("workspaces", "onWorkspaceEvents") => {
                let id = update
                    .value
                    .get("event")
                    .and_then(Value::as_array)
                    .and_then(|events| events.first())
                    .and_then(Value::as_i64);
                if let Some(id) = id {
                    self.models.workspaces.active = id;
                    let reading = ((id.max(1) - 1) * 10).min(100) as f64;
                    self.models
                        .workspaces
                        .slider
                        .apply(reading, now, &config, false, false);
                } else {
                    self.models.refresh_group(
                        &mut self.backend,
                        &config,
                        "workspaces",
                        now_ms,
                        None,
                        None,
                    );
                }
                self.refresh_live_samples();
                return;
            }
            ("wifi", "subscribeWifiStatus") => {
                self.models
                    .refresh_group(&mut self.backend, &config, "wifi", now_ms, None, None);
                if self.menus.open == Some(MenuKind::Wifi) {
                    self.models.refresh_wifi_menu(&mut self.backend);
                }
                self.refresh_live_samples();
                return;
            }
            ("wifi", "scanWifiNetworks") => {
                self.models.apply_wifi_networks(&update.value);
                self.refresh_live_samples();
                return;
            }
            ("wifi", "savedSsidList") => {
                self.models.apply_wifi_saved(&update.value);
                self.refresh_live_samples();
                return;
            }
            ("wifi", "wifiActionResult") => {
                self.models.apply_wifi_action_result(
                    &update.value,
                    &mut self.backend,
                    &config,
                    now_ms,
                );
                if self.menus.open == Some(MenuKind::Wifi) {
                    self.models.refresh_wifi_menu(&mut self.backend);
                }
                self.refresh_live_samples();
                return;
            }
            ("bluetooth", "subscribeBluetoothStatus") => {
                self.models.refresh_group(
                    &mut self.backend,
                    &config,
                    "bluetooth",
                    now_ms,
                    None,
                    None,
                );
                if self.menus.open == Some(MenuKind::Bluetooth) {
                    self.models.refresh_bluetooth_menu(&mut self.backend);
                }
                self.refresh_live_samples();
                return;
            }
            ("bluetooth", "bluetoothStatus") => {
                self.models
                    .apply_bluetooth_status_update(&update.value, &config, now);
                let _ = self.sync_model_visibility();
                self.refresh_live_samples();
                return;
            }
            ("bluetooth", "adapterDiscovering") => {
                if let Some(discovering) = update.value.as_bool() {
                    self.models
                        .apply_bluetooth_discovering(discovering, &config, now);
                    let _ = self.sync_model_visibility();
                    self.refresh_live_samples();
                }
                return;
            }
            ("bluetooth", "adapterExists") => {
                if let Some(exists) = update.value.as_bool() {
                    self.models.apply_bluetooth_adapter_exists(
                        exists,
                        &mut self.backend,
                        &config,
                        now,
                    );
                    let _ = self.sync_model_visibility();
                    self.refresh_live_samples();
                }
                return;
            }
            ("bluetooth", "listBluetoothDevices") => {
                self.models.apply_bluetooth_devices(&update.value);
                self.refresh_live_samples();
                return;
            }
            ("bluetooth", "bluetoothActionResult") => {
                self.models.apply_bluetooth_action_result(
                    &update.value,
                    &mut self.backend,
                    &config,
                    now,
                );
                self.refresh_live_samples();
                return;
            }
            ("power-profile", "onProfileChanged") => {
                self.models.refresh_group(
                    &mut self.backend,
                    &config,
                    "performance",
                    now_ms,
                    None,
                    None,
                );
                self.refresh_live_samples();
                return;
            }
            ("tablet", "onTabletChange") => {
                let tablet = update
                    .value
                    .get("event")
                    .and_then(Value::as_array)
                    .and_then(|events| events.first())
                    .and_then(Value::as_bool);
                if let Some(tablet) = tablet {
                    self.models.tablet = tablet;
                    self.models.tablet_seeded = true;
                    self.models.keyboard.tablet_active = tablet;
                    if tablet && self.models.keyboard.show_mode.is_empty() {
                        self.models.keyboard.show_mode = "auto".to_string();
                    }
                    self.sync_model_visibility();
                    self.refresh_live_samples();
                }
                return;
            }
            ("power", "isInhibitActive") => {
                if let Some(active) = update.value.as_bool() {
                    self.models.lock_session.apply_inhibit_status(active, true);
                    let _ = self.sync_model_visibility();
                    self.refresh_live_samples();
                }
                return;
            }
            ("notifications", "isDndEnabled") | ("notifications", "dndEnabled") => {
                if let Some(enabled) = update.value.as_bool() {
                    self.models.lock_session.apply_dnd_state(enabled);
                    self.refresh_live_samples();
                }
                return;
            }
            ("power", "powerActionResult") => {
                if update.value.get("action").and_then(Value::as_str) == Some("inhibit") {
                    let ok = update
                        .value
                        .get("ok")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let inhibit = update.value.get("inhibit").and_then(Value::as_bool);
                    self.models.lock_session.resolve_inhibit_result(ok, inhibit);
                    let _ = self.sync_model_visibility();
                    self.refresh_live_samples();
                }
                return;
            }
            ("mpris", "mprisState") => {
                self.models.apply_media_update(&update.value, &config, now);
                self.refresh_live_samples();
                return;
            }
            ("wifi", "wifiStatus") => {
                self.models.apply_wifi_status_update(
                    &update.value,
                    &mut self.backend,
                    &config,
                    now_ms,
                );
                let _ = self.sync_model_visibility();
                self.refresh_live_samples();
                return;
            }
            ("battery", "chargeThresholdStore.changed")
            | ("battery", "pluggedSinceStore.changed") => {
                self.models.refresh_group(
                    &mut self.backend,
                    &config,
                    "battery",
                    now_ms,
                    self.live.panel.name.as_deref(),
                    None,
                );
                self.refresh_live_samples();
                return;
            }
            ("screengrab", "recordingState") => {
                let recording = update
                    .value
                    .get("recording")
                    .and_then(Value::as_bool)
                    .or_else(|| update.value.as_bool());
                if let Some(recording) = recording {
                    self.models.apply_recording_state(recording, now);
                    let _ = self.sync_model_visibility();
                    self.refresh_live_samples();
                }
                return;
            }
            ("screengrab", "showDockState") => {
                self.sync_capture_visibility(now);
                self.refresh_live_samples();
                return;
            }
            ("tlp", "tlpProfile") => {
                self.models.refresh_group(
                    &mut self.backend,
                    &config,
                    "performance",
                    now_ms,
                    self.live.panel.name.as_deref(),
                    None,
                );
                self.models.refresh_group(
                    &mut self.backend,
                    &config,
                    "battery",
                    now_ms,
                    self.live.panel.name.as_deref(),
                    None,
                );
                self.refresh_live_samples();
                return;
            }
            ("power-profile", "readProfile") => {
                self.models.refresh_group(
                    &mut self.backend,
                    &config,
                    "performance",
                    now_ms,
                    self.live.panel.name.as_deref(),
                    None,
                );
                self.refresh_live_samples();
                return;
            }
            _ => {}
        }
        for applet in &mut self.mounted_applets {
            applet.on_backend_update(update);
        }
    }

    /// Apply a volume reading to the live volume applet state.
    pub fn apply_volume_state(&mut self, state: &VolumeState, now_ms: f64) {
        if !self
            .live_commits
            .accept_reading("volume", state.volume, now_ms.max(0.0) as u64)
        {
            return;
        }
        let config = self.typed_config.clone();
        let panel_open = self.live.panel_open("volume");
        let panel_closing = self.live.is_closing("volume");
        match self.live.applet_mut("volume") {
            Some(applet) => applet.apply_reading(
                state.volume,
                state.muted,
                state.available,
                state.kind.as_str(),
                now_ms,
                &config,
                panel_open,
                panel_closing,
            ),
            None => {
                let mut applet = LiveApplet::from_volume(state, now_ms, &config);
                if panel_open {
                    applet.apply_reading(
                        state.volume,
                        state.muted,
                        state.available,
                        state.kind.as_str(),
                        now_ms,
                        &config,
                        panel_open,
                        panel_closing,
                    );
                }
                self.live.applets.insert("volume".to_string(), applet);
            }
        }
        self.refresh_live_samples();
    }

    /// Apply a brightness reading to the live brightness applet state.
    pub fn apply_brightness_screen(&mut self, screen: f64, now_ms: f64) {
        if !self
            .live_commits
            .accept_reading("brightness", screen, now_ms.max(0.0) as u64)
        {
            return;
        }
        let config = self.typed_config.clone();
        let panel_open = self.live.panel_open("brightness");
        let panel_closing = self.live.is_closing("brightness");
        match self.live.applet_mut("brightness") {
            Some(applet) => applet.apply_reading(
                screen,
                false,
                true,
                "",
                now_ms,
                &config,
                panel_open,
                panel_closing,
            ),
            None => {
                let applet = LiveApplet::from_brightness(screen, now_ms, &config);
                self.live.applets.insert("brightness".to_string(), applet);
            }
        }
        self.refresh_live_samples();
    }

    /// Rebuild render samples for every applet from the current live frame.
    pub fn refresh_live_samples(&mut self) {
        self.sample_refresh_count = self.sample_refresh_count.wrapping_add(1);
        let now = self.current_host_now_ms();
        let config = &self.typed_config;
        let geometry = self.row.geometry();
        let panel_growth_for = |key: &str| {
            let row_open = self.row.entry(key).is_some_and(|entry| entry.panel_open);
            if row_open {
                self.live.panel_growth(key)
            } else {
                None
            }
        };
        let mut fresh = Vec::with_capacity(self.live.applets.len() + self.row.applets().len() + 1);
        for (key, applet) in &self.live.applets {
            let panel_growth = panel_growth_for(key.as_str());
            let panel_open = panel_growth.is_some();
            let growth = panel_growth.unwrap_or(0.0);
            let oh = growth_oh(config, growth);
            let sample = applet.sample(panel_open, growth, oh, config, geometry);
            fresh.push((key.clone(), AppletSample::live(sample)));
        }
        for key in self.row.applets() {
            let panel_growth = panel_growth_for(key.as_str());
            let panel_open = panel_growth.is_some();
            let panel_growth = panel_growth.unwrap_or(0.0);
            let sample = match key.as_str() {
                "volume" | "brightness" => None,
                "battery" => {
                    let mut sample = self.models.battery_sample(config, geometry, panel_open);
                    if panel_open {
                        sample.growth = panel_growth;
                        sample.ring_fill = crate::live::ring_fill_for(
                            config,
                            geometry,
                            growth_oh(config, panel_growth),
                            sample.value,
                        );
                    }
                    Some(AppletSample::visual(crate::render::LiveVisual::Battery(
                        sample,
                    )))
                }
                "workspaces" => {
                    let mut sample = self.models.workspaces_sample(panel_open);
                    if panel_open {
                        sample.growth = panel_growth;
                    }
                    Some(AppletSample::visual(crate::render::LiveVisual::Workspaces(
                        sample,
                    )))
                }
                other => {
                    if self.models.step_live(other).is_none() {
                        None
                    } else {
                        Some(AppletSample::visual(crate::render::LiveVisual::Step(
                            self.models
                                .step_sample(other, config, now as f64, panel_growth, None),
                        )))
                    }
                }
            };
            if let Some(sample) = sample {
                fresh.push((key.clone(), sample));
            }
        }
        let overflow_growth = panel_growth_for("overflow");
        let overflow_open = overflow_growth.is_some();
        fresh.push((
            "overflow".to_string(),
            AppletSample::visual(crate::render::LiveVisual::Step(
                self.overflow_sample(overflow_growth.unwrap_or(0.0), overflow_open),
            )),
        ));
        for (key, sample) in fresh {
            self.samples.insert(key, sample);
        }
        self.scene_dirty = false;
        self.refresh_scene_fingerprints();
        self.refresh_bindings_revision();
    }

    /// Hash the fields that determine layer specs and input regions.
    fn bindings_signature(&self) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.config_generation.hash(&mut hasher);
        let geometry = self.row.geometry();
        geometry.position.hash(&mut hasher);
        geometry.rotation.hash(&mut hasher);
        geometry.grow_dir.hash(&mut hasher);
        hash_axis(&mut hasher, geometry.row_axis);
        hash_axis(&mut hasher, geometry.grow_axis);
        hash_row_align(&mut hasher, geometry.row_align);
        for value in [
            geometry.margin.top,
            geometry.margin.bottom,
            geometry.margin.left,
            geometry.margin.right,
        ] {
            hash_f64(&mut hasher, value);
        }
        for value in [
            self.router.band_start,
            self.router.band_len,
            self.router.band_applied_start,
            self.router.band_applied_len,
        ] {
            hash_f64(&mut hasher, value);
        }
        self.router.ghosted.hash(&mut hasher);
        self.row.is_move_mode().hash(&mut hasher);
        self.row.is_revealed().hash(&mut hasher);
        let (x_margin, y_margin) = self.row.free_margins();
        hash_f64(&mut hasher, x_margin);
        hash_f64(&mut hasher, y_margin);
        let (x_key, y_key) = self.row.free_margin_keys();
        x_key.hash(&mut hasher);
        y_key.hash(&mut hasher);
        for name in self.row.panel_open_set() {
            name.hash(&mut hasher);
        }
        for entry in self.row.entries() {
            entry.name.hash(&mut hasher);
            hash_f64(&mut hasher, entry.slot);
            entry.hidden.hash(&mut hasher);
            entry.suppressed.hash(&mut hasher);
            entry.panel_open.hash(&mut hasher);
            hash_f64(&mut hasher, entry.panel_oh);
            hash_f64(&mut hasher, entry.region_oh);
            hash_f64(&mut hasher, entry.appear);
        }
        self.menus.open.map(MenuKind::label).hash(&mut hasher);
        self.menus.capture_video.hash(&mut hasher);
        match self.menus.panel_rect {
            Some(rect) => {
                1u8.hash(&mut hasher);
                hash_f64(&mut hasher, rect.x);
                hash_f64(&mut hasher, rect.y);
                hash_f64(&mut hasher, rect.width);
                hash_f64(&mut hasher, rect.height);
            }
            None => 0u8.hash(&mut hasher),
        }
        hash_f64(&mut hasher, self.screen_size.0);
        hash_f64(&mut hasher, self.screen_size.1);
        hasher.finish()
    }

    /// Bump the bindings revision only when binding inputs actually change.
    pub(crate) fn refresh_bindings_revision(&mut self) {
        let signature = self.bindings_signature();
        if self.binding_signature != Some(signature) {
            self.binding_signature = Some(signature);
            self.bindings_revision = self.bindings_revision.wrapping_add(1);
        }
    }

    /// Mark painted state stale so the next tick refreshes samples and fingerprints.
    pub fn mark_scene_dirty(&mut self) {
        self.scene_dirty = true;
        self.deadline_cache = Some(0);
    }

    /// Stable hash of the painted clock state for change detection.
    pub fn clock_hash(&self) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        hash_clock_state(&mut hasher, &self.clock);
        hasher.finish()
    }

    /// Recompute the per-window fingerprints from currently painted state.
    pub fn refresh_scene_fingerprints(&mut self) {
        let pill = self.pill_fingerprint();
        let menu = self.menu_fingerprint();
        if menu != self.menu_fingerprint {
            self.menu_content_generation = self.menu_content_generation.wrapping_add(1);
        }
        let corner = CORNER_FINGERPRINT;
        self.pill_fingerprint = pill;
        self.menu_fingerprint = menu;
        self.corner_fingerprint = corner;
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        pill.hash(&mut hasher);
        menu.hash(&mut hasher);
        corner.hash(&mut hasher);
        self.scene_fingerprint = hasher.finish();
    }

    /// Fingerprints for the pill, menu and corner windows.
    pub fn scene_window_fingerprints(&self) -> Vec<(&'static str, u64)> {
        vec![
            ("pill", self.pill_fingerprint),
            ("menu", self.menu_fingerprint),
            ("corner", self.corner_fingerprint),
        ]
    }

    fn pill_fingerprint(&self) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.config_generation.hash(&mut hasher);
        let geometry = self.row.geometry();
        geometry.position.hash(&mut hasher);
        geometry.rotation.hash(&mut hasher);
        geometry.grow_dir.hash(&mut hasher);
        hash_axis(&mut hasher, geometry.row_axis);
        hash_axis(&mut hasher, geometry.grow_axis);
        hash_row_align(&mut hasher, geometry.row_align);
        for value in [
            geometry.margin.top,
            geometry.margin.bottom,
            geometry.margin.left,
            geometry.margin.right,
            self.router.band_start,
            self.router.band_len,
            self.row.overflow_caret_rot(),
            self.opacity(self.host_now_ms as f64),
        ] {
            hash_f64(&mut hasher, value);
        }
        self.row.is_move_mode().hash(&mut hasher);
        self.row.is_revealed().hash(&mut hasher);
        self.live.panel.closing.hash(&mut hasher);
        for (name, growth) in self.live.panel_growths() {
            name.hash(&mut hasher);
            hash_f64(&mut hasher, growth);
        }
        hash_clock_state(&mut hasher, &self.clock);
        for entry in self.row.entries() {
            if entry.hidden {
                continue;
            }
            entry.name.hash(&mut hasher);
            hash_f64(&mut hasher, entry.slot);
            entry.suppressed.hash(&mut hasher);
            entry.panel_open.hash(&mut hasher);
            hash_f64(&mut hasher, entry.panel_oh);
            hash_f64(&mut hasher, entry.appear);
            let painted = !entry.suppressed || entry.appear > 0.001;
            match self.samples.get(&entry.name) {
                Some(sample) if painted => {
                    1u8.hash(&mut hasher);
                    hash_applet_sample(&mut hasher, sample);
                }
                Some(_) => 1u8.hash(&mut hasher),
                None => 0u8.hash(&mut hasher),
            }
        }
        hasher.finish()
    }

    fn menu_fingerprint(&self) -> u64 {
        let Some(kind) = self.menus.active_kind() else {
            return MENU_CLOSED_FINGERPRINT;
        };
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        "open".hash(&mut hasher);
        kind.label().hash(&mut hasher);
        self.config_generation.hash(&mut hasher);
        hash_f64(&mut hasher, self.menus.opacity(self.host_now_ms as f64));
        if kind != MenuKind::ScreengrabCapture {
            hash_f64(&mut hasher, self.menus.scroll);
            hash_f64(&mut hasher, self.menus.scrollbar.factor());
            hash_f64(&mut hasher, self.menus.scrollbar.opacity());
            if let Some(model) = self.menu_model_for(kind) {
                model.painted_fingerprint().hash(&mut hasher);
            }
        }
        hasher.finish()
    }

    fn overflow_sample(&self, growth: f64, panel_open: bool) -> crate::render::StepSample {
        let config = &self.typed_config;
        let icons = &config.appearance.icons;
        let steps = vec![
            icons.overflow_hide_all.clone(),
            icons.overflow_show_all.clone(),
            icons.overflow_auto.clone(),
            icons.overflow_move.clone(),
        ];
        let row_active = self.row.is_move_mode() || self.row.is_revealed();
        let clock_fade = if config.appearance.clock.enabled && !row_active {
            self.clock.fade
        } else {
            0.0
        };
        let caret_angle = self.row.overflow_caret_rot();
        let screengrab_parked = self.row.is_move_mode()
            || !self.row.is_dock_visible()
            || self
                .row
                .entry("screengrab")
                .is_none_or(|entry| entry.hidden || entry.suppressed);
        let recording_pulse = if self.models.screengrab.attention && screengrab_parked {
            let period = config.timing.recording_blink.max(1.0);
            let elapsed = self
                .models
                .screengrab
                .start_ms
                .map(|start| self.current_host_now_ms() as f64 - start)
                .unwrap_or(0.0)
                .max(0.0);
            Some(0.5 + 0.5 * (std::f64::consts::TAU * elapsed / period).sin())
        } else {
            None
        };
        let icon = crate::live::StepIcon::Overflow {
            clock_fade,
            caret_angle,
            clock: self.clock.clone(),
            recording_pulse,
        };
        crate::render::StepSample {
            key: "overflow".to_string(),
            steps,
            display: self.models.overflow.display,
            growth,
            ring_fill: if panel_open { 1.0 - growth } else { 1.0 },
            skip_step0: false,
            spin_index: None,
            spin_angle: 0.0,
            icon,
            glyph_reveal: crate::render::StepGlyphReveal::Curved,
        }
    }

    /// Seed the clock readout lanes from the current readings.
    pub fn seed_clock_lanes(&mut self) {
        self.clock_lanes.volume_baseline = None;
        self.clock_lanes.volume_device = None;
        self.clock_lanes.volume_seen = false;
        if let Some(applet) = self.live.applet("volume")
            && applet.available
        {
            self.clock_lanes.volume_baseline = Some(applet.reading);
            self.clock_lanes.volume_device = Some(applet.kind.clone());
            self.clock_lanes.volume_seen = true;
        }
        self.clock_lanes.brightness_baseline = None;
        self.clock_lanes.last_ac =
            tinshell_applets::domains::battery::battery_ac_state(&self.models.battery.status)
                .map(str::to_string);
    }

    fn arm_clock_transient(
        &mut self,
        source: ReadoutSource,
        value: f64,
        colour: crate::config::ConfigColour,
        now_ms: u64,
    ) {
        let same_source = self
            .clock_lanes
            .transient
            .as_ref()
            .is_some_and(|transient| transient.source == source);
        if !same_source {
            self.clock_lanes.transient_smoother.adopt(value);
        }
        self.clock_lanes.transient = Some(ClockTransient {
            source,
            value,
            colour,
            until_ms: now_ms as f64
                + self
                    .typed_config
                    .appearance
                    .clock
                    .transient_hold_ms
                    .max(0.0),
        });
    }

    /// Advance the dial's eased values for one frame timestamp.
    pub fn advance_clock_notch_values(&mut self, now_ms: u64) {
        let config = &self.typed_config;
        let readout_mode = self.row.mode() != OverflowMode::Show;
        if !readout_mode {
            return;
        }
        if config.appearance.clock.mode != ClockMode::Clean {
            let reading = self.models.battery.percentage;
            self.clock_lanes.battery_smoother.advance(reading);
        }
        let transient = self.clock_lanes.transient.clone();
        if let Some(transient) = transient
            && now_ms as f64 <= transient.until_ms
        {
            if !self.clock_lanes.transient_smoother.seeded() {
                self.clock_lanes.transient_smoother.adopt(transient.value);
            } else {
                self.clock_lanes.transient_smoother.advance(transient.value);
            }
        }
    }

    /// True while the dial's frame loop must keep stepping and repainting.
    pub fn clock_smooth_active(&self, _now_ms: u64) -> bool {
        let config = &self.typed_config;
        if !config.appearance.clock.enabled || self.clock.fade <= 0.001 {
            return false;
        }
        if self.row.mode() == OverflowMode::Show {
            return false;
        }
        self.clock_lanes.battery_smoother.moving()
            || self.clock_lanes.transient_smoother.moving()
            || self.clock_notch_fade.is_animating()
            || self.clock_text_fade.is_animating()
    }

    /// Cache which applets are hidden for live easing deadlines.
    pub fn sync_applet_visibility(&mut self) {
        for (key, applet) in &mut self.live.applets {
            applet.visible = self.models.applet_visible(key);
        }
    }

    /// Compare readings against the dial lanes and arm transient readouts.
    pub fn update_clock_readouts(&mut self, now_ms: u64) {
        let now = now_ms as f64;
        let readout_mode = self.row.mode() != OverflowMode::Show;
        let mut changed = false;
        if readout_mode {
            let volume = self
                .live
                .applet("volume")
                .map(|applet| (applet.available, applet.reading, applet.kind.clone()));
            if let Some((available, reading, kind)) = volume {
                let device = available.then_some(kind.as_str());
                let swapped = self.clock_lanes.volume_seen
                    && device != self.clock_lanes.volume_device.as_deref();
                if available {
                    if self.clock_lanes.volume_device.as_deref() != Some(kind.as_str()) {
                        self.clock_lanes.volume_device = Some(kind.clone());
                    }
                    self.clock_lanes.volume_seen = true;
                    let colour = {
                        let kind = SpeakerKind::parse(&kind).unwrap_or(SpeakerKind::Speaker);
                        let colours = &self.typed_config.appearance.ring_colours;
                        colours
                            .volume_by_type
                            .get(kind.as_str())
                            .copied()
                            .unwrap_or(colours.volume)
                    };
                    if swapped {
                        self.clock_timeline.show_readout(
                            reading,
                            ReadoutSource::Volume,
                            now,
                            &self.typed_config,
                        );
                        self.clock_lanes.volume_baseline = Some(reading);
                        self.arm_clock_transient(ReadoutSource::Volume, reading, colour, now_ms);
                        changed = true;
                    } else if self.clock_lanes.volume_baseline != Some(reading) {
                        let first = self.clock_lanes.volume_baseline.is_none();
                        self.clock_lanes.volume_baseline = Some(reading);
                        if !first {
                            self.clock_timeline.show_readout(
                                reading,
                                ReadoutSource::Volume,
                                now,
                                &self.typed_config,
                            );
                            self.arm_clock_transient(
                                ReadoutSource::Volume,
                                reading,
                                colour,
                                now_ms,
                            );
                            changed = true;
                        }
                    }
                } else if self.clock_lanes.volume_device.is_some() {
                    self.clock_lanes.volume_device = None;
                }
            }
            if let Some(applet) = self.live.applet("brightness") {
                let reading = applet.reading;
                match self.clock_lanes.brightness_baseline {
                    None => self.clock_lanes.brightness_baseline = Some(reading),
                    Some(previous) if (previous - reading).abs() < 0.001 => {}
                    Some(_) => {
                        self.clock_lanes.brightness_baseline = Some(reading);
                        self.clock_timeline.show_readout(
                            reading,
                            ReadoutSource::Brightness,
                            now,
                            &self.typed_config,
                        );
                        let colour = self.typed_config.appearance.ring_colours.brightness;
                        self.arm_clock_transient(
                            ReadoutSource::Brightness,
                            reading,
                            colour,
                            now_ms,
                        );
                        changed = true;
                    }
                }
            }
            let charged =
                tinshell_applets::domains::battery::battery_ac_state(&self.models.battery.status);
            if let Some(previous) = self.clock_lanes.last_ac.as_deref()
                && let Some(current) = charged
                && current != previous
            {
                self.clock_timeline.show_readout(
                    self.models.battery.percentage,
                    ReadoutSource::Battery,
                    now,
                    &self.typed_config,
                );
                changed = true;
            }
            if let Some(current) = charged
                && self.clock_lanes.last_ac.as_deref() != Some(current)
            {
                self.clock_lanes.last_ac = Some(current.to_string());
            }
        }
        self.advance_clock_notch_values(now_ms);
        if let Some(transient) = &self.clock_lanes.transient
            && now >= transient.until_ms
        {
            self.clock_lanes.transient = None;
            changed = true;
        }
        if let Some(source) = self.clock_timeline.readout_source() {
            match source {
                ReadoutSource::Battery => {
                    self.clock_timeline
                        .set_readout_value(self.clock_lanes.battery_smoother.value());
                }
                ReadoutSource::Volume | ReadoutSource::Brightness => {
                    if self.clock_lanes.transient.is_some() {
                        self.clock_timeline
                            .set_readout_value(self.clock_lanes.transient_smoother.value());
                    }
                }
            }
        }
        let _ = changed;
        let mut state = self.clock_timeline.sample();
        state.panel_toggled = self.clock.panel_toggled;
        state.cursor_in_overflow = self.clock.cursor_in_overflow;
        state.notch = self.clock.notch.take();
        state.notch_layers = self.clock.notch_layers.take();
        state.text_layers = self.clock.text_layers.take();
        state.recording_pulse = self.clock.recording_pulse;
        let identity = match self.clock_timeline.readout_source() {
            Some(source) => DialTextIdentity::Readout(source),
            None => DialTextIdentity::Time,
        };
        let layout = self.typed_config.appearance.clock.digital_layout;
        let same_identity = self
            .clock_text_fade
            .incoming()
            .is_some_and(|current| current.identity == identity);
        let same_lines = same_identity
            && self.clock_text_fade.incoming().is_some_and(|current| {
                match state.readout.as_deref() {
                    Some(readout) => current.lines.len() == 1 && current.lines[0] == readout,
                    None => match layout {
                        crate::config::ClockLayout::OneLine => {
                            current.lines.len() == 1
                                && one_line_matches(
                                    &current.lines[0],
                                    &state.time.hh,
                                    &state.time.mm,
                                )
                        }
                        crate::config::ClockLayout::Stacked => {
                            current.lines.len() == 2
                                && current.lines[0] == state.time.hh
                                && current.lines[1] == state.time.mm
                        }
                    },
                }
            });
        let build_lines = |state: &ClockState| -> Vec<String> {
            match state.readout.as_deref() {
                Some(readout) => vec![readout.to_string()],
                None => match layout {
                    crate::config::ClockLayout::OneLine => {
                        vec![format!("{}:{}", state.time.hh, state.time.mm)]
                    }
                    crate::config::ClockLayout::Stacked => {
                        vec![state.time.hh.clone(), state.time.mm.clone()]
                    }
                },
            }
        };
        let fade_anim = self.typed_config.timing.fade_anim;
        let fade_easing = self.typed_config.timing.fade_easing;
        let mut rebuild_text = state.text_layers.is_none() || self.clock_text_fade.is_animating();
        if same_identity {
            if !same_lines {
                let lines = build_lines(&state);
                self.clock_text_fade
                    .replace_state(DialTextState { lines, identity });
                rebuild_text = true;
            }
        } else {
            let lines = build_lines(&state);
            self.clock_text_fade.set_state(
                DialTextState { lines, identity },
                now,
                fade_anim,
                fade_easing,
            );
            rebuild_text = true;
        }
        if self.clock_text_fade.is_animating() {
            self.clock_text_fade.advance(now);
            rebuild_text = true;
        }
        self.clock = state;
        self.update_clock_dial(now);
        if rebuild_text {
            self.clock.text_layers = Some(
                self.clock_text_fade
                    .layers()
                    .into_iter()
                    .map(|(state, alpha)| TextLayer {
                        lines: state.lines,
                        alpha,
                    })
                    .collect(),
            );
        }
    }

    /// Publish the dial rim bands for the current mode and transient lane.
    pub fn update_clock_dial(&mut self, now_ms: f64) {
        let readout_mode = self.row.mode() != OverflowMode::Show;
        if !readout_mode {
            if self.clock.notch.is_some() || self.clock.notch_layers.is_some() {
                self.clock.notch = None;
                self.clock.notch_layers = None;
            }
            return;
        }
        let transient = self
            .clock_lanes
            .transient
            .as_ref()
            .filter(|transient| now_ms <= transient.until_ms);
        let (value, bands) = if let Some(transient) = transient {
            let value = if self.clock_lanes.transient_smoother.seeded() {
                self.clock_lanes.transient_smoother.value()
            } else {
                transient.value
            };
            (
                value,
                vec![NotchBand {
                    start: 0.0,
                    end: 100.0,
                    colour: transient.colour,
                }],
            )
        } else {
            let percentage = self.models.battery.percentage;
            let value = if self.clock_lanes.battery_smoother.seeded() {
                self.clock_lanes.battery_smoother.value()
            } else {
                percentage
            };
            let cap = if self.models.battery.cap_verified {
                self.models.battery.cap
            } else {
                None
            };
            let bands = crate::live_draw::battery_bands(
                &self.typed_config,
                percentage,
                &self.models.battery.status,
                cap,
            )
            .into_iter()
            .map(|(start, end, colour)| NotchBand { start, end, colour })
            .collect();
            (value, bands)
        };
        let incoming = self.clock_notch_fade.incoming();
        let bands_same = incoming.is_some_and(|current| current.bands == bands);
        let value_same = incoming.is_some_and(|current| current.value.to_bits() == value.to_bits());
        let fade_anim = self.typed_config.timing.fade_anim;
        let fade_easing = self.typed_config.timing.fade_easing;
        let mut rebuild = self.clock.notch_layers.is_none() || self.clock_notch_fade.is_animating();
        if bands_same {
            if !value_same {
                self.clock_notch_fade.replace_state(NotchRunState {
                    value,
                    bands: bands.clone(),
                });
                rebuild = true;
            }
        } else {
            self.clock_notch_fade.set_state(
                NotchRunState {
                    value,
                    bands: bands.clone(),
                },
                now_ms,
                fade_anim,
                fade_easing,
            );
            rebuild = true;
        }
        if self.clock_notch_fade.is_animating() {
            self.clock_notch_fade.advance(now_ms);
            rebuild = true;
        }
        if rebuild {
            self.clock.notch_layers = Some(
                self.clock_notch_fade
                    .layers()
                    .into_iter()
                    .map(|(run, alpha)| NotchLayer {
                        value: run.value,
                        bands: run.bands,
                        alpha,
                    })
                    .collect(),
            );
        }
        self.clock.notch = Some((value, bands));
    }

    /// Estimate the host clock between ticks so pointer events carry current time.
    pub fn current_host_now_ms(&self) -> u64 {
        self.host_anchor_ms
            .saturating_add(self.host_anchor.elapsed().as_millis() as u64)
    }

    pub fn live_snapshot(&self, name: &str) -> String {
        match self.live.applet(name) {
            Some(applet) => crate::live::live_debug_line(
                name,
                applet,
                &self.live.panel,
                &self.typed_config,
                self.row.geometry(),
            ),
            None => self
                .models
                .debug_line(name)
                .unwrap_or_else(|| format!("{name} live=false")),
        }
    }

    pub fn live_snapshot_all(&self) -> String {
        let mut lines: Vec<String> = Vec::new();
        for key in self.row.applets() {
            lines.push(self.live_snapshot(key));
        }
        for key in self.live.applets.keys() {
            if !self.row.applets().iter().any(|name| name == key) {
                lines.push(self.live_snapshot(key));
            }
        }
        if let Some(name) = &self.live.panel.name {
            let growth = self.live.panel.growth;
            let oh = growth_oh(&self.typed_config, growth);
            lines.push(format!(
                "panel name={name} growth={growth:.3} oh={oh:.0} closing={} origin={:?} leaveDeadline={}",
                self.live.panel.closing,
                self.live.panel.origin,
                self.live
                    .panel
                    .leave_deadline_ms
                    .map(|deadline| format!("{deadline:.0}"))
                    .unwrap_or_else(|| "none".to_string())
            ));
        } else {
            lines.push("panel none".to_string());
        }
        lines.join("\n")
    }

    pub fn apply_panel_growth(&mut self, name: &str) {
        if let Some(growth) = self.live.panel_growth(name) {
            let oh = growth_oh(&self.typed_config, growth);
            self.row.set_panel_oh(name, oh);
        }
    }

    /// Apply every active and retiring panel growth to its row entry.
    pub fn sync_panel_growths(&mut self) {
        let config = &self.typed_config;
        for (name, growth) in self.live.panel_growths() {
            let oh = growth_oh(config, growth);
            self.row.set_panel_oh(&name, oh);
        }
    }

    /// Rows for the centred menu window from live state.
    /// Production menu model for the open menu, or none for the capture
    /// overlay and closed shell.
    pub(crate) fn live_menu_model(&self) -> Option<crate::menu::MenuModel> {
        self.menu_model_for(self.menus.open?)
    }

    pub(crate) fn menu_model_for(&self, kind: MenuKind) -> Option<crate::menu::MenuModel> {
        match kind {
            MenuKind::Wifi => Some(crate::menu::wifi_menu_model_at(
                &self.typed_config,
                &self.models.wifi.menu_view(),
                self.menus.hovered_row,
                self.menu_spinner.angle(),
                self.menus.hovered_eye_row,
            )),
            MenuKind::Bluetooth => Some(crate::menu::bluetooth_menu_model_at(
                &self.typed_config,
                &self.models.bluetooth.menu_view(),
                self.menus.hovered_row,
                self.menu_spinner.angle(),
            )),
            MenuKind::ScreengrabSettings => Some(crate::menu::screengrab_settings_model(
                &self.typed_config,
                self.menus.hovered_row,
                self.menus.edit.as_ref(),
            )),
            MenuKind::ScreengrabCapture => None,
        }
    }

    pub fn menu_spinner_active(&self) -> bool {
        match self.menus.open {
            Some(MenuKind::Wifi) => self.models.wifi.connecting.is_some(),
            Some(MenuKind::Bluetooth) => {
                self.models.bluetooth.busy_path.is_some()
                    || (self.models.bluetooth.discovering
                        && self.models.bluetooth.devices.is_empty())
            }
            _ => false,
        }
    }

    /// Advance the shared menu spinner angle and its active/idle state.
    pub fn update_menu_spinner(&mut self, now_ms: u64) {
        let now = now_ms as f64;
        let active = self.menu_spinner_active();
        self.menu_spinner.set_spinning(active, now);
        self.menu_spinner.tick(now);
    }

    /// Prepare live menu data and poll timing after a menu opens.
    pub fn prepare_menu(&mut self, kind: MenuKind, now_ms: u64) {
        self.scene_dirty = true;
        let now = now_ms as f64;
        match kind {
            MenuKind::Wifi => {
                self.models.refresh_wifi_menu(&mut self.backend);
                if self.models.wifi.enabled {
                    let _ = self.backend.call("wifi", "rescanWifi", &[]);
                    self.models.wifi.menu_scan = true;
                    self.models.wifi.scanning = true;
                    self.models.wifi.scan_deadline_ms = Some(now + 2800.0);
                }
                self.backend_poll_deadlines
                    .insert("wifiMenu".to_string(), 0);
            }
            MenuKind::Bluetooth => {
                let _ = self.backend.call("bluetooth", "registerAgent", &[]);
                self.models.refresh_bluetooth_menu(&mut self.backend);
                if self.models.bluetooth.enabled {
                    let _ = self.backend.call("bluetooth", "startDiscovery", &[]);
                    self.models.bluetooth.we_started_discovery = true;
                }
                self.backend_poll_deadlines
                    .insert("bluetoothMenu".to_string(), 0);
            }
            _ => {}
        }
        self.sync_open_menu_panel();
        self.menu_content_generation = self.menu_content_generation.wrapping_add(1);
        self.sync_screengrab_step(now_ms);
    }

    /// Drop the hovered applet, row cursor keeper and overflow clock hover state.
    pub fn clear_hover_state(&mut self, now_ms: f64) {
        self.router.clear_hover_target();
        self.clock.cursor_in_overflow = false;
        let names: Vec<String> = self.row.cursor_inside().iter().cloned().collect();
        for name in names {
            self.row.cursor_leave(&name, now_ms);
        }
    }

    /// Close the open menu and stop discovery the menu started.
    pub fn close_menu(&mut self, now_ms: u64) {
        self.scene_dirty = true;
        let was = self.menus.open;
        if was == Some(MenuKind::Bluetooth) {
            let _ = self.backend.call("bluetooth", "unregisterAgent", &[]);
            if self.models.bluetooth.we_started_discovery {
                let _ = self.backend.call("bluetooth", "stopDiscovery", &[]);
                self.models.bluetooth.we_started_discovery = false;
            }
        }
        if was == Some(MenuKind::Wifi) {
            self.models.wifi.menu_scan = false;
            self.models.wifi.scanning = false;
            self.models.wifi.scan_deadline_ms = None;
            self.models.wifi.step.set_spin(2, false, now_ms as f64);
        }
        self.backend_poll_deadlines.remove("wifiMenu");
        self.backend_poll_deadlines.remove("bluetoothMenu");
        let _ = self
            .menus
            .begin_close(now_ms as f64, self.typed_config.timing.menu_fade.max(0.0));
        self.update_menu_spinner(now_ms);
        self.menu_content_generation = self.menu_content_generation.wrapping_add(1);
        self.clear_hover_state(now_ms as f64);
        self.sync_screengrab_step(now_ms);
        let paired = match was {
            Some(MenuKind::Wifi) => "wifi",
            Some(MenuKind::Bluetooth) => "bluetooth",
            Some(MenuKind::ScreengrabCapture | MenuKind::ScreengrabSettings) => "screengrab",
            _ => return,
        };
        if self.panel_hub.current() == Some(paired) && self.live.panel_open(paired) {
            self.begin_close_open_panel(now_ms as f64);
        }
    }

    /// Update the content-driven panel rect from the current menu model.
    pub fn sync_open_menu_panel(&mut self) {
        self.scene_dirty = true;
        let Some(model) = self.live_menu_model() else {
            return;
        };
        let panel = if model.rows.is_empty() {
            None
        } else {
            crate::menu::shell_menu_panel(&self.typed_config, &model.rows).ok()
        };
        if self.menus.panel_rect != panel {
            self.menus.panel_rect = panel;
            self.bindings_revision = self.bindings_revision.wrapping_add(1);
        }
        self.menu_content_generation = self.menu_content_generation.wrapping_add(1);
    }

    /// Refresh live data for the open data-backed menu.
    pub fn refresh_open_menu(&mut self) {
        match self.menus.open {
            Some(MenuKind::Wifi) => self.models.refresh_wifi_menu(&mut self.backend),
            Some(MenuKind::Bluetooth) => self.models.refresh_bluetooth_menu(&mut self.backend),
            _ => {}
        }
    }

    /// Run one menu row action against the backend or config.
    pub fn apply_menu_action(&mut self, action: crate::menu::MenuAction, now_ms: u64) {
        let now = now_ms as f64;
        if !matches!(action, crate::menu::MenuAction::SgEdit { .. }) {
            self.menus.edit = None;
            self.menus.text_drag = None;
        }
        match action {
            crate::menu::MenuAction::WifiClick { ssid, security } => {
                if self.models.wifi.connecting.is_some()
                    || self.models.wifi.pending_action.is_some()
                {
                    return;
                }
                if self.models.wifi.password_for.as_deref() == Some(ssid.as_str()) {
                    self.models.wifi.password_for = None;
                    self.models.wifi.password_buffer.set_text("");
                    self.models.wifi.password_visible = false;
                    return;
                }
                self.models.wifi.connecting = Some(ssid.clone());
                self.models.wifi.pending_action = Some("connect".to_string());
                self.models.wifi.pending_ssid = Some(ssid.clone());
                self.models.wifi.pending_security = security.clone();
                self.models.wifi.pending_password = false;
                self.models.wifi.menu_error = None;
                let result = self.backend.call(
                    "wifi",
                    "connectWifi",
                    &[Value::String(ssid.clone()), Value::Null],
                );
                if action_is_pending(&result) {
                    self.refresh_open_menu();
                    self.refresh_live_samples();
                    return;
                }
                self.models.wifi.pending_action = None;
                self.models.wifi.pending_ssid = None;
                self.models.wifi.pending_security.clear();
                self.models.wifi.connecting = None;
                let (ok, error) = connect_result(result);
                if ok {
                    self.models.refresh_wifi_menu(&mut self.backend);
                } else if !security.is_empty() {
                    self.models.wifi.password_for = Some(ssid);
                    self.models.wifi.password_buffer.set_text("");
                    self.models.wifi.password_visible = false;
                } else {
                    self.models.wifi.menu_error =
                        Some(error.unwrap_or_else(|| "Connection failed".into()));
                }
            }
            crate::menu::MenuAction::WifiDisconnect => {
                if self.models.wifi.connecting.is_some()
                    || self.models.wifi.pending_action.is_some()
                {
                    return;
                }
                self.models.wifi.connecting = Some(String::new());
                self.models.wifi.pending_action = Some("disconnect".to_string());
                self.models.wifi.pending_ssid = None;
                self.models.wifi.pending_security.clear();
                self.models.wifi.pending_password = false;
                self.models.wifi.menu_error = None;
                let result = self.backend.call("wifi", "disconnectWifi", &[]);
                if action_is_pending(&result) {
                    self.refresh_open_menu();
                    self.refresh_live_samples();
                    return;
                }
                self.models.wifi.pending_action = None;
                self.models.wifi.connecting = None;
                let (ok, error) = connect_result(result);
                if ok {
                    self.models.refresh_wifi_menu(&mut self.backend);
                } else {
                    self.models.wifi.menu_error =
                        Some(error.unwrap_or_else(|| "Disconnect failed".into()));
                }
            }
            crate::menu::MenuAction::WifiForget { ssid } => {
                if self.models.wifi.connecting.is_some()
                    || self.models.wifi.pending_action.is_some()
                {
                    return;
                }
                self.models.wifi.pending_action = Some("forget".to_string());
                self.models.wifi.pending_ssid = Some(ssid.clone());
                self.models.wifi.pending_security.clear();
                self.models.wifi.pending_password = false;
                let result = self
                    .backend
                    .call("wifi", "forgetWifiNetwork", &[Value::String(ssid)]);
                if action_is_pending(&result) {
                    self.refresh_open_menu();
                    self.refresh_live_samples();
                    return;
                }
                self.models.wifi.pending_action = None;
                self.models.wifi.pending_ssid = None;
                let (ok, error) = connect_result(result);
                if ok {
                    self.models.refresh_wifi_menu(&mut self.backend);
                } else {
                    self.models.wifi.menu_error =
                        Some(error.unwrap_or_else(|| "Forget failed".into()));
                }
            }
            crate::menu::MenuAction::WifiSubmit { ssid } => {
                if self.models.wifi.connecting.is_some()
                    || self.models.wifi.pending_action.is_some()
                {
                    return;
                }
                let password = self.models.wifi.password_buffer.text().to_string();
                self.models.wifi.password_buffer.set_text("");
                self.models.wifi.password_visible = false;
                self.models.wifi.connecting = Some(ssid.clone());
                self.models.wifi.pending_action = Some("connect".to_string());
                self.models.wifi.pending_ssid = Some(ssid.clone());
                self.models.wifi.pending_security.clear();
                self.models.wifi.pending_password = true;
                self.models.wifi.password_for = None;
                self.models.wifi.menu_error = None;
                let result = self.backend.call(
                    "wifi",
                    "connectWifi",
                    &[Value::String(ssid), Value::String(password)],
                );
                if action_is_pending(&result) {
                    self.refresh_open_menu();
                    self.refresh_live_samples();
                    return;
                }
                self.models.wifi.pending_action = None;
                self.models.wifi.pending_ssid = None;
                self.models.wifi.pending_password = false;
                self.models.wifi.connecting = None;
                let (ok, error) = connect_result(result);
                if ok {
                    self.models.refresh_wifi_menu(&mut self.backend);
                } else {
                    self.models.wifi.menu_error =
                        Some(error.unwrap_or_else(|| "Connection failed".into()));
                }
            }
            crate::menu::MenuAction::WifiCancelPassword => {
                self.models.wifi.password_for = None;
                self.models.wifi.password_buffer.set_text("");
                self.models.wifi.password_visible = false;
            }
            crate::menu::MenuAction::WifiTogglePassword => {
                self.models.wifi.password_visible = !self.models.wifi.password_visible;
            }
            crate::menu::MenuAction::BtClick {
                path,
                connected,
                paired,
            } => {
                if self.models.bluetooth.busy_path.is_some()
                    || self.models.bluetooth.pending_action.is_some()
                {
                    return;
                }
                self.models.bluetooth.busy_path = Some(path.clone());
                self.models.bluetooth.menu_error = None;
                let result = if connected {
                    self.models.bluetooth.pending_action = Some("disconnectDevice".to_string());
                    self.models.bluetooth.pending_path = Some(path.clone());
                    self.models.bluetooth.pending_then_connect = false;
                    self.backend.call(
                        "bluetooth",
                        "disconnectDevice",
                        &[Value::String(path.clone())],
                    )
                } else if paired {
                    self.models.bluetooth.pending_action = Some("connectDevice".to_string());
                    self.models.bluetooth.pending_path = Some(path.clone());
                    self.models.bluetooth.pending_then_connect = false;
                    self.backend
                        .call("bluetooth", "connectDevice", &[Value::String(path.clone())])
                } else {
                    self.models.bluetooth.pending_action = Some("pairDevice".to_string());
                    self.models.bluetooth.pending_path = Some(path.clone());
                    self.models.bluetooth.pending_then_connect = true;
                    self.backend
                        .call("bluetooth", "pairDevice", &[Value::String(path.clone())])
                };
                if action_is_pending(&result) {
                    self.refresh_open_menu();
                    self.refresh_live_samples();
                    return;
                }
                self.models.bluetooth.pending_action = None;
                self.models.bluetooth.pending_path = None;
                self.models.bluetooth.pending_then_connect = false;
                let (ok, error) = connect_result(result);
                if ok && !connected && !paired {
                    self.models.bluetooth.pending_action = Some("connectDevice".to_string());
                    self.models.bluetooth.pending_path = Some(path.clone());
                    let connect =
                        self.backend
                            .call("bluetooth", "connectDevice", &[Value::String(path)]);
                    if action_is_pending(&connect) {
                        self.refresh_open_menu();
                        self.refresh_live_samples();
                        return;
                    }
                    self.models.bluetooth.pending_action = None;
                    self.models.bluetooth.pending_path = None;
                    let (ok, error) = connect_result(connect);
                    if !ok {
                        self.models.bluetooth.menu_error =
                            Some(error.unwrap_or_else(|| "Connection failed".into()));
                    }
                } else if !ok {
                    self.models.bluetooth.menu_error =
                        Some(error.unwrap_or_else(|| "Connection failed".into()));
                }
                self.models.bluetooth.busy_path = None;
                self.models.refresh_bluetooth_menu(&mut self.backend);
            }
            crate::menu::MenuAction::BtForget { path } => {
                if self.models.bluetooth.busy_path.is_some()
                    || self.models.bluetooth.pending_action.is_some()
                {
                    return;
                }
                self.models.bluetooth.pending_action = Some("removeDevice".to_string());
                self.models.bluetooth.pending_path = Some(path.clone());
                self.models.bluetooth.pending_then_connect = false;
                let result = self
                    .backend
                    .call("bluetooth", "removeDevice", &[Value::String(path)]);
                if action_is_pending(&result) {
                    self.refresh_open_menu();
                    self.refresh_live_samples();
                    return;
                }
                self.models.bluetooth.pending_action = None;
                self.models.bluetooth.pending_path = None;
                let (ok, error) = connect_result(result);
                if ok {
                    self.models.refresh_bluetooth_menu(&mut self.backend);
                } else {
                    self.models.bluetooth.menu_error =
                        Some(error.unwrap_or_else(|| "Forget failed".into()));
                }
            }
            crate::menu::MenuAction::SgCycle { key } => self.cycle_screengrab_setting(&key),
            crate::menu::MenuAction::SgToggle { key } => self.toggle_screengrab_setting(&key),
            crate::menu::MenuAction::SgReset => self.reset_screengrab_settings(),
            crate::menu::MenuAction::SgEdit { field } => {
                if !self
                    .menus
                    .edit
                    .as_ref()
                    .is_some_and(|edit| edit.field == field)
                {
                    let text = screengrab_field_text(field, &self.typed_config.screengrab);
                    self.menus.edit = Some(crate::menu::MenuEdit::new(field, &text));
                }
            }
            crate::menu::MenuAction::Capture { mode } => {
                let video = self.menus.capture_video || self.models.screengrab.recording;
                let _ = self.run_capture(&mode, video, now, false);
            }
        }
        self.refresh_open_menu();
        self.refresh_live_samples();
    }

    /// Handle one key event while the menu has an active inline text entry.
    pub fn menu_key(&mut self, keysym: u32) -> bool {
        self.menu_key_with(keysym, KeyModifiers::default(), None)
    }

    /// Handle one key event with modifiers and the decoded character text.
    pub fn menu_key_with(
        &mut self,
        keysym: u32,
        modifiers: KeyModifiers,
        utf8: Option<&str>,
    ) -> bool {
        if self.menus.open == Some(MenuKind::Wifi) && self.models.wifi.password_for.is_some() {
            return self.wifi_password_key(keysym, modifiers, utf8);
        }
        if self.menus.open == Some(MenuKind::ScreengrabSettings) && self.menus.edit.is_some() {
            return self.settings_edit_key(keysym, modifiers, utf8);
        }
        false
    }

    fn settings_edit_key(
        &mut self,
        keysym: u32,
        modifiers: KeyModifiers,
        utf8: Option<&str>,
    ) -> bool {
        if matches!(keysym, 0xff0d | 0xff8d) {
            self.commit_menu_edit();
            self.sync_open_menu_panel();
            self.refresh_live_samples();
            return true;
        }
        if keysym == 0xff1b {
            self.menus.edit = None;
            self.menus.text_drag = None;
            self.sync_open_menu_panel();
            self.refresh_live_samples();
            return true;
        }
        if let Some(key) = menu_key_from_event(keysym, modifiers, utf8)
            && let Some(edit) = self.menus.edit.as_mut()
        {
            let mut clipboard = tinshell_ui::SystemTextClipboard;
            let changed = edit.buffer.handle_key_with_clipboard(
                &key,
                &ui_modifiers(modifiers),
                &mut clipboard,
            );
            if changed {
                self.refresh_live_samples();
            }
        }
        true
    }

    fn commit_menu_edit(&mut self) {
        let Some(edit) = self.menus.edit.clone() else {
            return;
        };
        let text = edit.buffer.text().trim().to_string();
        let (path, value) = match edit.field {
            crate::menu::ScreengrabField::Dir => {
                if text.is_empty() {
                    return;
                }
                ("screengrab.dir", Value::String(text))
            }
            crate::menu::ScreengrabField::NameTemplate => {
                if text.is_empty() {
                    return;
                }
                ("screengrab.nameTemplate", Value::String(text))
            }
            crate::menu::ScreengrabField::JpegQuality => {
                let Some(number) = parse_leading_i64(&text) else {
                    return;
                };
                ("screengrab.jpegQuality", Value::from(number.clamp(1, 100)))
            }
            crate::menu::ScreengrabField::FrameRate => {
                let Some(number) = parse_leading_i64(&text) else {
                    return;
                };
                ("screengrab.framerate", Value::from(number.clamp(1, 240)))
            }
        };
        let _ = self.config.set(path, value);
        self.menus.edit = None;
        self.menus.text_drag = None;
        self.sync_config();
    }

    fn wifi_password_key(
        &mut self,
        keysym: u32,
        modifiers: KeyModifiers,
        utf8: Option<&str>,
    ) -> bool {
        if matches!(keysym, 0xff0d | 0xff8d) {
            if let Some(ssid) = self.models.wifi.password_for.clone() {
                self.apply_menu_action(
                    crate::menu::MenuAction::WifiSubmit { ssid },
                    self.current_host_now_ms(),
                );
            }
            return true;
        }
        if keysym == 0xff1b {
            self.models.wifi.password_for = None;
            self.models.wifi.password_buffer.set_text("");
            self.models.wifi.password_visible = false;
            self.menus.text_drag = None;
            self.refresh_live_samples();
            return true;
        }
        if let Some(key) = menu_key_from_event(keysym, modifiers, utf8) {
            let mut clipboard = tinshell_ui::SystemTextClipboard;
            let changed = self.models.wifi.password_buffer.handle_key_with_clipboard(
                &key,
                &ui_modifiers(modifiers),
                &mut clipboard,
            );
            if changed {
                self.refresh_live_samples();
            }
        }
        true
    }

    fn toggle_screengrab_setting(&mut self, key: &str) {
        let current = match key {
            "audio" => self.typed_config.screengrab.audio,
            "hwEncode" => self.typed_config.screengrab.hw_encode,
            "cursor" => self.typed_config.screengrab.cursor,
            "notify" => self.typed_config.screengrab.notify,
            "showDock" => self.typed_config.screengrab.show_dock,
            _ => return,
        };
        let _ = key;
        let path = format!("screengrab.{key}");
        let _ = self.config.set(&path, Value::Bool(!current));
        self.sync_config();
    }

    fn cycle_screengrab_setting(&mut self, key: &str) {
        let sg = &self.typed_config.screengrab;
        let (path, next) = match key {
            "format" => (
                "screengrab.format",
                if sg.format.eq_ignore_ascii_case("jpg") {
                    "png".to_string()
                } else {
                    "jpg".to_string()
                },
            ),
            "codec" => (
                "screengrab.codec",
                match sg.codec.as_str() {
                    "h264" => "vp9".to_string(),
                    "vp9" => "av1".to_string(),
                    _ => "h264".to_string(),
                },
            ),
            "framerate" => (
                "screengrab.framerate",
                if (sg.framerate - 60.0).abs() < 0.1 {
                    "30".to_string()
                } else if (sg.framerate - 30.0).abs() < 0.1 {
                    "24".to_string()
                } else {
                    "60".to_string()
                },
            ),
            "videoQuality" => (
                "screengrab.videoQuality",
                match sg.video_quality.as_str() {
                    "low" => "medium".to_string(),
                    "medium" => "high".to_string(),
                    _ => "low".to_string(),
                },
            ),
            _ => return,
        };
        let _ = path;
        let _ = next;
        // The settings cycle values are persisted through the config store.
        self.write_screengrab_value(path, &next);
    }

    fn write_screengrab_value(&mut self, path: &str, next: &str) {
        let value = match path {
            "screengrab.framerate" => next
                .parse::<f64>()
                .map(Value::from)
                .unwrap_or(Value::from(60.0)),
            _ => Value::String(next.to_string()),
        };
        let _ = self.config.set(path, value);
        self.sync_config();
    }

    fn reset_screengrab_settings(&mut self) {
        let defaults = crate::config::defaults();
        let Some(sg) = defaults.get("screengrab").and_then(Value::as_object) else {
            return;
        };
        for (key, value) in sg {
            let _ = self.config.set(&format!("screengrab.{key}"), value.clone());
        }
        self.sync_config();
    }

    /// Run one capture request, persist the geometry choice, and return its
    /// outcome. A cancelled selection writes nothing and starts no recorder.
    pub fn run_capture(
        &mut self,
        mode: &str,
        video: bool,
        now: f64,
        copy_to_clipboard: bool,
    ) -> CaptureOutcome {
        let choice = mode.to_string();
        if choice == "cancel" {
            self.close_menu(self.host_now_ms);
            return CaptureOutcome::Cancelled;
        }
        if self.typed_config.screengrab.capture_mode != choice {
            let _ = self
                .config
                .set("screengrab.captureMode", Value::String(choice.clone()));
            self.sync_config();
        }
        let mut geo = match self.backend.call(
            "screengrab",
            "resolveGeometry",
            &[Value::String(choice.clone())],
        ) {
            AppletEnvelope::Ok(Value::String(geo)) => Some(geo),
            _ => None,
        };
        let mut window_fallback = false;
        if choice == "window" && geo.is_none() {
            geo = match self.backend.call(
                "screengrab",
                "resolveGeometry",
                &[Value::String("fullscreen".into())],
            ) {
                AppletEnvelope::Ok(Value::String(geo)) => Some(geo),
                _ => None,
            };
            window_fallback = true;
        }
        if choice == "select" && geo.is_none() {
            self.close_menu(self.host_now_ms);
            return CaptureOutcome::Cancelled;
        }
        let sg = self.typed_config.screengrab.clone();
        let dir = if let Some(rest) = sg.dir.strip_prefix("~/") {
            self.env.paths.home.join(rest).to_string_lossy().to_string()
        } else {
            sg.dir.clone()
        };
        let _ = std::fs::create_dir_all(&dir);
        let ext = if video {
            if sg.codec == "vp9" { "webm" } else { "mp4" }
        } else if sg.format.eq_ignore_ascii_case("jpg") {
            "jpg"
        } else {
            "png"
        };
        let file = match self.backend.call(
            "screengrab-naming",
            "renderCapturePath",
            &[
                Value::String(dir.clone()),
                Value::String(sg.name_template.clone()),
                Value::String(ext.to_string()),
            ],
        ) {
            AppletEnvelope::Ok(Value::String(file)) => file,
            _ => {
                let stamp = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                format!("{dir}/capture-{stamp}.{ext}")
            }
        };
        if window_fallback {
            self.spawn_capture_notice(
                "Screen capture",
                "No focused window — captured the monitor",
                &[],
            );
        }
        self.close_menu(self.host_now_ms);
        self.capture_active = true;
        self.sync_capture_visibility(now);
        let due_ms = self
            .host_now_ms
            .saturating_add(CAPTURE_HIDE_SETTLE_MS.ceil().max(0.0) as u64);
        self.pending_capture = Some(PendingCapture {
            video,
            geo,
            file: file.clone(),
            copy: copy_to_clipboard,
            due_ms,
            started_ms: now,
        });
        CaptureOutcome::Pending { file, video }
    }

    pub(crate) fn sync_capture_visibility(&mut self, now_ms: f64) {
        let visible = self.typed_config.screengrab.show_dock || !self.capture_active;
        self.row.set_dock_visible(visible, now_ms);
        self.router.set_ghosted(!visible, now_ms);
        self.scene_dirty = true;
        self.refresh_live_samples();
    }

    fn spawn_capture_notice(&self, summary: &str, body: &str, actions: &[(&str, &str)]) {
        if !self.typed_config.screengrab.notify {
            return;
        }
        let program = self.notify_command.clone();
        let route = self.route_command.clone();
        let runner = self.external.clone();
        let summary = summary.to_string();
        let body = body.to_string();
        let actions: Vec<(String, String)> = actions
            .iter()
            .map(|(id, label)| ((*id).to_string(), (*label).to_string()))
            .collect();
        std::thread::spawn(move || {
            let mut args = vec!["-a".to_string(), "ScreenGrab".to_string()];
            for (id, label) in &actions {
                args.push(format!("--action={id}={label}"));
            }
            args.push(summary);
            args.push(body.clone());
            let output = runner.run(&program, &args);
            if actions.is_empty() {
                return;
            }
            let action = output
                .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
                .unwrap_or_default();
            let route_args: Option<Vec<String>> = match action.as_str() {
                "annotate" => Some(vec![
                    "annotate".to_string(),
                    "open".to_string(),
                    body.clone(),
                ]),
                "preview" => Some(vec!["media".to_string(), "new".to_string(), body.clone()]),
                _ => None,
            };
            if let Some(args) = route_args {
                let _ = runner.run(&route, &args);
            }
        });
    }

    pub(crate) fn tick_pending_capture(&mut self, now_ms: u64) -> bool {
        let Some(pending) = self.pending_capture.clone() else {
            return false;
        };
        if now_ms < pending.due_ms {
            return false;
        }
        self.pending_capture = None;
        let now = pending.started_ms;
        let geo_value = pending
            .geo
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null);
        if pending.video {
            let result = self.backend.call(
                "screengrab",
                "startRecording",
                &[geo_value, Value::String(pending.file.clone())],
            );
            if start_recording_succeeded(&result) {
                self.models.screengrab.recording = true;
                self.models.screengrab.start_ms = Some(now);
                self.models.screengrab.hidden = false;
                self.models.screengrab.attention = true;
                self.spawn_capture_notice("Recording started", &pending.file, &[]);
            } else {
                self.capture_active = false;
                self.sync_capture_visibility(now);
                self.spawn_capture_notice("Recording failed", &pending.file, &[]);
            }
        } else {
            let ok = matches!(
                self.backend.call(
                    "screengrab",
                    "takeStill",
                    &[geo_value, Value::String(pending.file.clone())],
                ),
                AppletEnvelope::Ok(Value::Bool(true))
            );
            self.capture_active = false;
            self.sync_capture_visibility(now);
            if ok {
                if pending.copy {
                    self.copy_capture_to_clipboard(&pending.file);
                }
                self.spawn_capture_notice(
                    "Screenshot saved",
                    &pending.file,
                    &[("annotate", "Annotate"), ("preview", "Preview")],
                );
            } else {
                self.spawn_capture_notice("Screenshot failed", "grim exited non-zero", &[]);
            }
        }
        self.scene_dirty = true;
        self.sync_model_visibility();
        self.refresh_live_samples();
        true
    }

    fn copy_capture_to_clipboard(&self, file: &str) {
        let program = self.wl_copy_command.clone();
        let path = PathBuf::from(file);
        let runner = self.external.clone();
        std::thread::spawn(move || {
            let _ = runner.copy_image(&program, &path);
        });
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
        self.pin_allocation_band(0.0);
        self.bindings_revision = self.bindings_revision.wrapping_add(1);
        self.panel_hub.close_open_panel();
        self.panel_auto_close
            .set_panel_state(false, crate::input::PanelOrigin::Pointer, 0.0);
    }

    /// Update the monitor size used by row offsets and snap geometry.
    pub fn set_screen_size(&mut self, width: f64, height: f64) {
        self.screen_size = (width, height);
        self.row.set_screen_size(width, height);
    }

    pub(crate) fn pin_allocation_band(&mut self, now_ms: f64) {
        self.refresh_allocation_band(now_ms, true);
    }

    pub(crate) fn refresh_allocation_band(&mut self, now_ms: f64, allow_shrink: bool) {
        if let Some((start, end)) = self.row.allocation_band(self.typed_config.layout.icon_size) {
            self.router
                .refresh_allocation(start, end, now_ms, allow_shrink);
        }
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

    /// Apply the row's overflow mode and persist it, settling immediately.
    pub fn apply_overflow_mode(&mut self, mode: crate::state::OverflowMode) {
        let exited_move = self.row.is_move_mode();
        if exited_move {
            self.cancel_move_mode(self.host_now_ms);
        }
        let now = self.host_now_ms as f64;
        self.row.set_mode(mode, now);
        self.row.settle_animations();
        self.state.set_overflow_mode_value(mode);
        let _ = self.router.settle_band(&self.row, &self.typed_config, now);
        if exited_move {
            self.scene_dirty = true;
            self.deadline_cache = Some(0);
            self.refresh_live_samples();
        }
    }

    /// Apply an overflow mode change with the animated transition.
    pub fn apply_overflow_mode_at(&mut self, mode: crate::state::OverflowMode, now_ms: u64) {
        let exited_move = self.row.is_move_mode();
        if exited_move {
            self.cancel_move_mode(now_ms);
        }
        let now = now_ms as f64;
        self.row.set_mode(mode, now);
        self.state.set_overflow_mode_value(mode);
        if let Some((start, end)) = self.row.target_band(self.typed_config.layout.icon_size) {
            self.router.provision_band(start, end, now);
        }
        if self.row.is_revealing() || self.row.is_animating() {
            self.router
                .recompute_band(&self.row, &self.typed_config, now);
        } else {
            let _ = self.router.settle_band(&self.row, &self.typed_config, now);
        }
        if exited_move {
            self.scene_dirty = true;
            self.deadline_cache = Some(0);
            self.refresh_live_samples();
        }
    }

    /// Persist and apply a placement change.
    pub fn commit_position(&mut self, position: &str) {
        if self.state.set_position(position) {
            self.rebuild_row();
        }
    }
}

fn poll_interval_ms(config: &DockConfig, key: &str) -> f64 {
    config
        .timing
        .poll
        .get(key)
        .copied()
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or(30_000.0)
}

/// Poll interval for one applet polling group.
fn poll_job_interval_ms(config: &DockConfig, key: &str) -> f64 {
    let poll = |name: &str| poll_interval_ms(config, name);
    match key {
        "performance" => poll("cpu").min(poll("ram")).min(poll("temp")),
        "performance.profile" => poll("tlp").min(poll("autoProfile")),
        "battery" => poll("batteryPower"),
        "battery.cap" => poll("chargeThreshold"),
        "workspaces" => config.timing.workspace_poll.max(200.0),
        "media" => poll("media"),
        "wifi" => poll("wifi"),
        "wifi.net" => 1500.0,
        "bluetooth" => poll("bluetooth"),
        "bluetooth.net" => 1500.0,
        "screengrab" => 500.0,
        "power" => poll("uptime"),
        "keyboard" => 5000.0,
        "lockSession" => 1000.0,
        "tablet" => 1000.0,
        other => poll_interval_ms(config, other),
    }
}

fn screengrab_field_text(
    field: crate::menu::ScreengrabField,
    sg: &crate::config::ScreengrabConfig,
) -> String {
    match field {
        crate::menu::ScreengrabField::Dir => sg.dir.clone(),
        crate::menu::ScreengrabField::JpegQuality => {
            format!("{}", sg.jpeg_quality.round() as i64)
        }
        crate::menu::ScreengrabField::FrameRate => format!("{}", sg.framerate.round() as i64),
        crate::menu::ScreengrabField::NameTemplate => sg.name_template.clone(),
    }
}

pub(crate) fn spawn_image_copy(
    program: &Path,
    file: &Path,
) -> std::io::Result<std::process::Child> {
    let input = File::open(file)?;
    Command::new(program)
        .args(["-t", "image/png"])
        .stdin(Stdio::from(input))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

fn parse_leading_i64(text: &str) -> Option<i64> {
    let trimmed = text.trim_start();
    let mut digits = String::new();
    for (index, ch) in trimmed.chars().enumerate() {
        if (index == 0 && matches!(ch, '+' | '-')) || ch.is_ascii_digit() {
            digits.push(ch);
        } else {
            break;
        }
    }
    if digits.is_empty() || digits == "+" || digits == "-" {
        return None;
    }
    digits.parse().ok()
}

fn ui_modifiers(modifiers: KeyModifiers) -> UiModifiers {
    UiModifiers {
        shift: modifiers.shift,
        ctrl: modifiers.ctrl,
        alt: modifiers.alt,
        super_key: modifiers.super_key,
    }
}

fn menu_key_from_event(keysym: u32, modifiers: KeyModifiers, utf8: Option<&str>) -> Option<UiKey> {
    if !modifiers.ctrl
        && !modifiers.alt
        && !modifiers.super_key
        && let Some(text) = utf8
    {
        let mut chars = text.chars();
        if let (Some(ch), None) = (chars.next(), chars.next())
            && !ch.is_control()
        {
            return Some(UiKey::Character(ch));
        }
    }
    UiKey::from_keysym(keysym)
}

impl ConfigApp for DockApp {
    fn config_store(&self) -> &ConfigStore {
        &self.config
    }

    fn config_store_mut(&mut self) -> &mut ConfigStore {
        &mut self.config
    }
}

pub(crate) const MENU_CLOSED_FINGERPRINT: u64 = 0x6d65_6e75_2d63_6c6f;
const CORNER_FINGERPRINT: u64 = 0x636f_726e_6572_0001;

fn hash_f64<H: Hasher>(hasher: &mut H, value: f64) {
    let bits = if value == 0.0 {
        0.0_f64.to_bits()
    } else {
        value.to_bits()
    };
    bits.hash(hasher);
}

fn hash_option_f64<H: Hasher>(hasher: &mut H, value: Option<f64>) {
    match value {
        Some(value) => {
            1u8.hash(hasher);
            hash_f64(hasher, value);
        }
        None => 0u8.hash(hasher),
    }
}

fn hash_colour<H: Hasher>(hasher: &mut H, colour: crate::config::ConfigColour) {
    for channel in colour.rgb {
        hash_f64(hasher, channel);
    }
    hash_f64(hasher, colour.alpha);
}

fn hash_paint<H: Hasher>(hasher: &mut H, paint: tinshell_draw::Paint) {
    hash_f64(hasher, paint.r);
    hash_f64(hasher, paint.g);
    hash_f64(hasher, paint.b);
    hash_f64(hasher, paint.a);
}

fn hash_axis<H: Hasher>(hasher: &mut H, axis: crate::layout::Axis) {
    let tag = match axis {
        crate::layout::Axis::X => 0u8,
        crate::layout::Axis::Y => 1u8,
    };
    tag.hash(hasher);
}

fn one_line_matches(existing: &str, hh: &str, mm: &str) -> bool {
    let bytes = existing.as_bytes();
    bytes.len() == hh.len() + 1 + mm.len()
        && bytes.starts_with(hh.as_bytes())
        && bytes.get(hh.len()) == Some(&b':')
        && &bytes[hh.len() + 1..] == mm.as_bytes()
}

fn hash_row_align<H: Hasher>(hasher: &mut H, align: crate::layout::RowAlign) {
    let tag = match align {
        crate::layout::RowAlign::Center => 0u8,
        crate::layout::RowAlign::Start => 1u8,
        crate::layout::RowAlign::End => 2u8,
    };
    tag.hash(hasher);
}

fn hash_clock_state<H: Hasher>(hasher: &mut H, clock: &ClockState) {
    clock.time.second.hash(hasher);
    hash_f64(hasher, clock.time.minute);
    hash_f64(hasher, clock.time.hour);
    clock.time.hh.hash(hasher);
    clock.time.mm.hash(hasher);
    hash_f64(hasher, clock.fade);
    clock.cursor_in_overflow.hash(hasher);
    clock.panel_toggled.hash(hasher);
    clock.readout.hash(hasher);
    match &clock.notch {
        Some((value, bands)) => {
            1u8.hash(hasher);
            hash_f64(hasher, *value);
            bands.len().hash(hasher);
            for band in bands {
                hash_f64(hasher, band.start);
                hash_f64(hasher, band.end);
                hash_colour(hasher, band.colour);
            }
        }
        None => 0u8.hash(hasher),
    }
    match &clock.notch_layers {
        Some(layers) => {
            1u8.hash(hasher);
            layers.len().hash(hasher);
            for layer in layers {
                hash_f64(hasher, layer.value);
                hash_f64(hasher, layer.alpha);
                for band in &layer.bands {
                    hash_f64(hasher, band.start);
                    hash_f64(hasher, band.end);
                    hash_colour(hasher, band.colour);
                }
            }
        }
        None => 0u8.hash(hasher),
    }
    match &clock.text_layers {
        Some(layers) => {
            1u8.hash(hasher);
            layers.len().hash(hasher);
            for layer in layers {
                layer.lines.hash(hasher);
                hash_f64(hasher, layer.alpha);
            }
        }
        None => 0u8.hash(hasher),
    }
    hash_option_f64(hasher, clock.recording_pulse);
}

fn hash_step_icon<H: Hasher>(hasher: &mut H, icon: &crate::live::StepIcon) {
    use crate::live::StepIcon;
    match icon {
        StepIcon::Performance {
            cpu,
            ram,
            temp,
            gpu_colour,
        } => {
            0u8.hash(hasher);
            hash_f64(hasher, *cpu);
            hash_f64(hasher, *ram);
            hash_option_f64(hasher, *temp);
            gpu_colour.hash(hasher);
        }
        StepIcon::Media {
            progress,
            player,
            playing,
        } => {
            1u8.hash(hasher);
            hash_f64(hasher, *progress);
            player.hash(hasher);
            playing.hash(hasher);
        }
        StepIcon::Wifi {
            glyph,
            down_ring,
            up_ring,
        } => {
            2u8.hash(hasher);
            glyph.hash(hasher);
            hash_f64(hasher, *down_ring);
            hash_f64(hasher, *up_ring);
        }
        StepIcon::Bluetooth {
            glyph,
            down_ring,
            up_ring,
        } => {
            3u8.hash(hasher);
            glyph.hash(hasher);
            hash_f64(hasher, *down_ring);
            hash_f64(hasher, *up_ring);
        }
        StepIcon::Screengrab {
            recording,
            blink_ms,
            elapsed,
        } => {
            4u8.hash(hasher);
            recording.hash(hasher);
            hash_f64(hasher, *blink_ms);
            elapsed.hash(hasher);
        }
        StepIcon::Keyboard => 5u8.hash(hasher),
        StepIcon::LockSession {
            inhibit,
            dnd_enabled,
        } => {
            6u8.hash(hasher);
            inhibit.hash(hasher);
            dnd_enabled.hash(hasher);
        }
        StepIcon::Power { uptime } => {
            7u8.hash(hasher);
            uptime.hash(hasher);
        }
        StepIcon::Overflow {
            clock_fade,
            caret_angle,
            clock,
            recording_pulse,
        } => {
            8u8.hash(hasher);
            hash_f64(hasher, *clock_fade);
            hash_f64(hasher, *caret_angle);
            hash_clock_state(hasher, clock);
            hash_option_f64(hasher, *recording_pulse);
        }
        StepIcon::None => 9u8.hash(hasher),
    }
}

fn hash_step_sample<H: Hasher>(hasher: &mut H, sample: &crate::render::StepSample) {
    sample.key.hash(hasher);
    sample.steps.hash(hasher);
    hash_f64(hasher, sample.display);
    hash_f64(hasher, sample.growth);
    hash_f64(hasher, sample.ring_fill);
    sample.skip_step0.hash(hasher);
    sample.spin_index.hash(hasher);
    hash_f64(hasher, sample.spin_angle);
    hash_step_icon(hasher, &sample.icon);
}

fn hash_live_sample<H: Hasher>(hasher: &mut H, sample: &crate::live::LiveSample) {
    hash_f64(hasher, sample.value);
    hash_f64(hasher, sample.ring_fill);
    hash_f64(hasher, sample.growth);
    sample.available.hash(hasher);
    sample.muted.hash(hasher);
    sample.ring_layers.len().hash(hasher);
    for (paint, alpha) in &sample.ring_layers {
        hash_paint(hasher, *paint);
        hash_f64(hasher, *alpha);
    }
    sample.glyph_layers.len().hash(hasher);
    for (glyph, alpha) in &sample.glyph_layers {
        glyph.hash(hasher);
        hash_f64(hasher, *alpha);
    }
}

fn hash_visual<H: Hasher>(hasher: &mut H, visual: &crate::render::LiveVisual) {
    use crate::render::LiveVisual;
    match visual {
        LiveVisual::Battery(sample) => {
            0u8.hash(hasher);
            hash_f64(hasher, sample.value);
            hash_f64(hasher, sample.text_value);
            hash_f64(hasher, sample.percentage);
            sample.status.hash(hasher);
            hash_option_f64(hasher, sample.wattage);
            hash_option_f64(hasher, sample.cap);
            sample.counter.hash(hasher);
            sample.watt_colour.hash(hasher);
            hash_f64(hasher, sample.growth);
            hash_f64(hasher, sample.ring_fill);
            sample.level_fade.len().hash(hasher);
            for (colour, alpha) in &sample.level_fade {
                hash_colour(hasher, *colour);
                hash_f64(hasher, *alpha);
            }
        }
        LiveVisual::Workspaces(sample) => {
            1u8.hash(hasher);
            hash_f64(hasher, sample.value);
            hash_f64(hasher, sample.text_value);
            sample.workspace.hash(hasher);
            hash_f64(hasher, sample.growth);
            hash_f64(hasher, sample.ring_fill);
        }
        LiveVisual::Step(sample) => {
            2u8.hash(hasher);
            hash_step_sample(hasher, sample);
        }
    }
}

fn hash_applet_sample<H: Hasher>(hasher: &mut H, sample: &AppletSample) {
    hash_option_f64(hasher, sample.percent);
    sample.label.hash(hasher);
    match &sample.live {
        Some(live) => {
            1u8.hash(hasher);
            hash_live_sample(hasher, live);
        }
        None => 0u8.hash(hasher),
    }
    match &sample.visual {
        Some(visual) => {
            1u8.hash(hasher);
            hash_visual(hasher, visual);
        }
        None => 0u8.hash(hasher),
    }
}

pub(crate) fn connect_result(result: AppletEnvelope) -> (bool, Option<String>) {
    match result {
        AppletEnvelope::Ok(value) => {
            let ok = value
                .get("ok")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(true);
            let error = value
                .get("error")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string);
            (ok, error)
        }
        AppletEnvelope::Error(error) => (false, Some(error.message)),
    }
}

pub(crate) fn action_is_pending(result: &AppletEnvelope) -> bool {
    matches!(result, AppletEnvelope::Ok(value) if value.get("pending").and_then(Value::as_bool) == Some(true))
}

pub(crate) fn start_recording_succeeded(result: &AppletEnvelope) -> bool {
    match result {
        AppletEnvelope::Ok(Value::Bool(ok)) => *ok,
        AppletEnvelope::Ok(Value::Object(object)) => {
            object.get("ok").and_then(Value::as_bool).unwrap_or(true)
        }
        AppletEnvelope::Ok(_) => true,
        AppletEnvelope::Error(_) => false,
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

    fn test_env(name: &str) -> AppEnv {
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
        AppEnv {
            identity: AppIdentity::development("dock", "dock"),
            paths,
        }
    }

    fn app(name: &str) -> DockApp {
        let mut app = DockApp::mount(test_env(name), &[]).unwrap();
        install_fake(&mut app);
        app
    }

    fn install_fake(app: &mut DockApp) -> crate::runner::tests::FakeRunner {
        let fake = crate::runner::tests::FakeRunner::new();
        let external: std::sync::Arc<dyn crate::runner::ExternalRunner> =
            std::sync::Arc::new(fake.clone());
        app.external = external.clone();
        app.models.external = Some(external);
        fake
    }

    struct FakePowerProvider {
        log: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl tinshell_applets::domains::power::PowerProvider for FakePowerProvider {
        fn acquire_inhibit(&mut self) -> Result<u32, String> {
            self.log.lock().unwrap().push("acquire".to_string());
            Ok(42)
        }

        fn release_inhibit(&mut self, handle: u32) {
            self.log.lock().unwrap().push(format!("release={handle}"));
        }

        fn run_session_command(
            &mut self,
            action: tinshell_applets::domains::power::PowerAction,
        ) -> Result<(), String> {
            self.log.lock().unwrap().push(format!("session={action:?}"));
            Ok(())
        }

        fn spawn_action(&mut self, action: tinshell_applets::domains::power::PowerAction) {
            self.log.lock().unwrap().push(format!("spawn={action:?}"));
        }
    }

    fn power_mount(
        env: AppEnv,
        state_path: &Path,
        log: &std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    ) -> DockApp {
        let mut backend = Backend::empty();
        backend.register_domain(Box::new(
            tinshell_applets::domains::power::PowerDomain::with_provider(
                Box::new(FakePowerProvider { log: log.clone() }),
                state_path.to_path_buf(),
            ),
        ));
        let mut app = DockApp::mount_with_backend(env, &[], backend).unwrap();
        let fake = std::sync::Arc::new(crate::runner::tests::FakeRunner::new());
        app.external = fake.clone();
        app.models.external = Some(fake);
        app
    }

    #[test]
    fn mount_restores_sleep_inhibit_and_toggles_persist_both_directions() {
        use tinshell_applets::domains::power::STORE_KEY;

        let env = test_env("lock-restore");
        let state_path = env.paths.state_file("power", "state.json");
        let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut app = power_mount(env.clone(), &state_path, &log);
        let blocked = app
            .typed_config
            .appearance
            .icons
            .lock_session_locked_allowed
            .clone();
        let allowed = app
            .typed_config
            .appearance
            .icons
            .lock_session_unlocked_allowed
            .clone();
        assert!(!app.models.lock_session.inhibit);
        assert_eq!(
            app.models.step_emojis("lockSession", &app.typed_config)[0],
            allowed
        );
        assert!(log.lock().unwrap().is_empty());

        let external = app.external.clone();
        crate::applet_live::execute_step_action(
            &mut app.backend,
            &mut app.models,
            &app.typed_config,
            "lockSession",
            0,
            100,
            &external,
            &app.env.paths.home,
        );
        app.refresh_live_samples();
        assert!(app.models.lock_session.inhibit);
        assert_eq!(
            app.models.step_emojis("lockSession", &app.typed_config)[0],
            blocked
        );
        let sample = app.samples.get("lockSession").unwrap();
        match sample.visual.as_ref().expect("lockSession sample") {
            crate::render::LiveVisual::Step(step) => {
                assert_eq!(step.steps[0], blocked);
                assert_eq!(
                    step.icon,
                    crate::live::StepIcon::LockSession {
                        inhibit: true,
                        dnd_enabled: false,
                    }
                );
            }
            other => panic!("unexpected sample {other:?}"),
        }
        assert_eq!(log.lock().unwrap().as_slice(), &["acquire"]);
        let stored: Value =
            serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
        assert_eq!(stored[STORE_KEY], Value::Bool(true));

        app.refresh_all_models(200);
        app.tick(300);
        app.refresh_live_samples();
        assert_eq!(log.lock().unwrap().as_slice(), &["acquire"]);
        drop(app);

        let restored_log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut restored = power_mount(env.clone(), &state_path, &restored_log);
        assert!(restored.models.lock_session.inhibit);
        assert_eq!(
            restored
                .models
                .step_emojis("lockSession", &restored.typed_config)[0],
            blocked
        );
        assert_eq!(restored_log.lock().unwrap().as_slice(), &["acquire"]);

        let external = restored.external.clone();
        crate::applet_live::execute_step_action(
            &mut restored.backend,
            &mut restored.models,
            &restored.typed_config,
            "lockSession",
            0,
            400,
            &external,
            &restored.env.paths.home,
        );
        restored.refresh_live_samples();
        assert!(!restored.models.lock_session.inhibit);
        assert_eq!(
            restored
                .models
                .step_emojis("lockSession", &restored.typed_config)[0],
            allowed
        );
        assert_eq!(
            restored_log.lock().unwrap().as_slice(),
            &["acquire", "release=42"]
        );
        let stored: Value =
            serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
        assert_eq!(stored[STORE_KEY], Value::Bool(false));
        drop(restored);

        let off_log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let off = power_mount(env, &state_path, &off_log);
        assert!(!off.models.lock_session.inhibit);
        assert_eq!(
            off.models.step_emojis("lockSession", &off.typed_config)[0],
            allowed
        );
        assert!(off_log.lock().unwrap().is_empty());
    }

    #[test]
    fn lock_session_inhibit_pending_holds_intent_and_confirms_or_rolls_back() {
        let env = test_env("lock-pending");
        let state_path = env.paths.state_file("power", "state.json");
        let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut app = power_mount(env, &state_path, &log);
        let blocked = app
            .typed_config
            .appearance
            .icons
            .lock_session_locked_allowed
            .clone();
        let allowed = app
            .typed_config
            .appearance
            .icons
            .lock_session_unlocked_allowed
            .clone();
        let external = app.external.clone();
        let select_sleep = |app: &mut DockApp, now_ms: u64| {
            crate::applet_live::execute_step_action(
                &mut app.backend,
                &mut app.models,
                &app.typed_config,
                "lockSession",
                0,
                now_ms,
                &external,
                &app.env.paths.home,
            );
            app.refresh_live_samples();
        };

        select_sleep(&mut app, 100);
        assert!(app.models.lock_session.inhibit);
        assert_eq!(app.models.lock_session.pending_inhibit(), Some(true));
        assert_eq!(
            app.models.step_emojis("lockSession", &app.typed_config)[0],
            blocked
        );
        assert_eq!(log.lock().unwrap().as_slice(), &["acquire"]);

        app.apply_backend_update(
            &BackendUpdate {
                domain: "power".to_string(),
                member: "isInhibitActive".to_string(),
                value: Value::Bool(false),
            },
            200,
        );
        assert!(app.models.lock_session.inhibit, "stale poll ignored");
        assert_eq!(app.models.lock_session.pending_inhibit(), Some(true));

        app.apply_backend_update(
            &BackendUpdate {
                domain: "power".to_string(),
                member: "isInhibitActive".to_string(),
                value: Value::Bool(true),
            },
            300,
        );
        assert!(app.models.lock_session.inhibit);
        assert_eq!(app.models.lock_session.pending_inhibit(), None);

        select_sleep(&mut app, 400);
        assert!(!app.models.lock_session.inhibit);
        assert_eq!(app.models.lock_session.pending_inhibit(), Some(false));
        assert_eq!(
            app.models.step_emojis("lockSession", &app.typed_config)[0],
            allowed
        );
        select_sleep(&mut app, 500);
        assert!(app.models.lock_session.inhibit);
        assert_eq!(app.models.lock_session.pending_inhibit(), Some(true));
        assert_eq!(
            log.lock().unwrap().as_slice(),
            &["acquire", "release=42", "acquire"]
        );
        app.apply_backend_update(
            &BackendUpdate {
                domain: "power".to_string(),
                member: "isInhibitActive".to_string(),
                value: Value::Bool(true),
            },
            600,
        );
        assert_eq!(app.models.lock_session.pending_inhibit(), None);

        app.models.lock_session.pending_inhibit = Some(true);
        app.models.lock_session.pending_inhibit_previous = Some(false);
        app.models.lock_session.inhibit = true;
        app.apply_backend_update(
            &BackendUpdate {
                domain: "power".to_string(),
                member: "powerActionResult".to_string(),
                value: serde_json::json!({
                    "ok": false,
                    "action": "inhibit",
                    "inhibit": true,
                    "error": "Inhibit DBus call failed",
                }),
            },
            700,
        );
        assert!(!app.models.lock_session.inhibit, "failure rolls back");
        assert_eq!(app.models.lock_session.pending_inhibit(), None);
    }

    struct FakeWifiDomain {
        connected: std::sync::Arc<std::sync::Mutex<bool>>,
        events: std::sync::Arc<std::sync::Mutex<Vec<tinshell_applets::domains::DomainEvent>>>,
        status_calls: std::sync::Arc<std::sync::Mutex<usize>>,
    }

    impl tinshell_applets::domains::Domain for FakeWifiDomain {
        fn name(&self) -> &'static str {
            "wifi"
        }

        fn members(&self) -> &'static [&'static str] {
            &["wifiStatus", "subscribeWifiStatus"]
        }

        fn call(
            &mut self,
            member: &str,
            _args: &[Value],
        ) -> Result<Value, tinshell_ipc::applets::AppletError> {
            match member {
                "wifiStatus" => {
                    *self.status_calls.lock().unwrap() += 1;
                    Ok(serde_json::json!({
                        "enabled": true,
                        "connected": *self.connected.lock().unwrap(),
                        "signal": 80,
                        "connectivity": "full"
                    }))
                }
                _ => Ok(Value::Null),
            }
        }

        fn take_events(&mut self) -> Vec<tinshell_applets::domains::DomainEvent> {
            std::mem::take(&mut *self.events.lock().unwrap())
        }
    }

    #[test]
    fn wifi_watch_event_refreshes_the_live_model_without_waiting_for_the_poll() {
        let env = test_env("wifi-event");
        let connected = std::sync::Arc::new(std::sync::Mutex::new(false));
        let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let status_calls = std::sync::Arc::new(std::sync::Mutex::new(0usize));
        let mut backend = Backend::empty();
        backend.register_domain(Box::new(FakeWifiDomain {
            connected: connected.clone(),
            events: events.clone(),
            status_calls: status_calls.clone(),
        }));
        let mut app = DockApp::mount_with_backend(env, &[], backend).unwrap();
        install_fake(&mut app);
        assert!(!app.models.wifi.connected);
        assert_ne!(app.models.wifi.glyph_name(), "wifiConnectedGood");

        *connected.lock().unwrap() = true;
        events
            .lock()
            .unwrap()
            .push(tinshell_applets::domains::DomainEvent::new(
                "subscribeWifiStatus",
                serde_json::json!({"event": [true]}),
            ));
        assert!(app.poll_backend(1_000));
        assert!(app.models.wifi.connected);
        assert_eq!(app.models.wifi.glyph_name(), "wifiConnectedStrong");
        let sample = app.samples.get("wifi").unwrap();
        match sample.visual.as_ref().expect("wifi sample") {
            crate::render::LiveVisual::Step(step) => {
                assert_eq!(step.key, "wifi");
                assert!(step.steps.len() >= 2);
            }
            other => panic!("unexpected sample {other:?}"),
        }
    }

    #[test]
    fn wifi_pushed_status_update_applies_without_another_backend_call() {
        let env = test_env("wifi-pushed");
        let connected = std::sync::Arc::new(std::sync::Mutex::new(false));
        let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let status_calls = std::sync::Arc::new(std::sync::Mutex::new(0usize));
        let mut backend = Backend::empty();
        backend.register_domain(Box::new(FakeWifiDomain {
            connected: connected.clone(),
            events: events.clone(),
            status_calls: status_calls.clone(),
        }));
        let mut app = DockApp::mount_with_backend(env, &[], backend).unwrap();
        install_fake(&mut app);
        assert!(!app.models.wifi.connected);
        let before = *status_calls.lock().unwrap();
        events
            .lock()
            .unwrap()
            .push(tinshell_applets::domains::DomainEvent::new(
                "wifiStatus",
                serde_json::json!({
                    "enabled": true,
                    "connected": true,
                    "signal": 80,
                    "connectivity": "full"
                }),
            ));
        assert!(app.poll_backend(1_000));
        assert_eq!(*status_calls.lock().unwrap(), before);
        assert!(app.models.wifi.connected);
        assert_eq!(app.models.wifi.glyph_name(), "wifiConnectedStrong");
    }

    struct FakeCpuDomain {
        temperature: std::sync::Arc<std::sync::Mutex<f64>>,
    }

    impl tinshell_applets::domains::Domain for FakeCpuDomain {
        fn name(&self) -> &'static str {
            "cpu"
        }

        fn members(&self) -> &'static [&'static str] {
            &["cpuUtilization", "ramUtilization", "cpuTemperature"]
        }

        fn call(
            &mut self,
            member: &str,
            _args: &[Value],
        ) -> Result<Value, tinshell_ipc::applets::AppletError> {
            match member {
                "cpuTemperature" => Ok(Value::from(*self.temperature.lock().unwrap())),
                _ => Ok(Value::from(25.0)),
            }
        }
    }

    #[test]
    fn performance_temperature_readout_walks_on_frame_deadlines_without_snapping() {
        let env = test_env("temp-tick");
        let temperature = std::sync::Arc::new(std::sync::Mutex::new(40.0));
        let mut backend = Backend::empty();
        backend.register_domain(Box::new(FakeCpuDomain {
            temperature: temperature.clone(),
        }));
        let mut app = DockApp::mount_with_backend(env, &[], backend).unwrap();
        install_fake(&mut app);
        assert_eq!(app.models.performance.temp_tick.value(), 40.0);
        *temperature.lock().unwrap() = 70.0;
        app.models.refresh_group(
            &mut app.backend,
            &app.typed_config,
            "performance",
            1_000,
            None,
            None,
        );
        assert_eq!(app.models.performance.temp, Some(70.0));
        assert_eq!(app.models.performance.temp_tick.value(), 40.0);
        let first_deadline = app
            .models
            .performance
            .temp_tick
            .next_deadline_ms()
            .expect("temperature deadline");
        assert!((first_deadline - 1_000.0 - 1000.0 / 60.0).abs() < 1e-3);
        let mut frames = 0;
        let mut intermediate = false;
        while let Some(deadline) = app.models.performance.temp_tick.next_deadline_ms() {
            app.tick(deadline.ceil() as u64);
            let value = app.models.performance.temp_tick.value();
            if value > 40.0 && value < 70.0 {
                intermediate = true;
            }
            frames += 1;
            assert!(frames < 500, "temperature walk did not settle");
        }
        assert!(intermediate);
        assert_eq!(app.models.performance.temp_tick.value(), 70.0);
    }

    struct FakeBatteryDomain {
        wattage: std::sync::Arc<std::sync::Mutex<Option<f64>>>,
    }

    impl tinshell_applets::domains::Domain for FakeBatteryDomain {
        fn name(&self) -> &'static str {
            "battery"
        }

        fn members(&self) -> &'static [&'static str] {
            &["batteryState"]
        }

        fn call(
            &mut self,
            member: &str,
            _args: &[Value],
        ) -> Result<Value, tinshell_ipc::applets::AppletError> {
            match member {
                "batteryState" => {
                    let wattage = *self.wattage.lock().unwrap();
                    Ok(serde_json::json!({
                        "percentage": 80.0,
                        "wattage": wattage,
                        "status": "Discharging"
                    }))
                }
                _ => Ok(Value::Null),
            }
        }
    }

    #[test]
    fn battery_wattage_readout_walks_on_frame_deadlines_without_snapping() {
        let env = test_env("watt-tick");
        let wattage = std::sync::Arc::new(std::sync::Mutex::new(Some(-10.0)));
        let mut backend = Backend::empty();
        backend.register_domain(Box::new(FakeBatteryDomain {
            wattage: wattage.clone(),
        }));
        let mut app = DockApp::mount_with_backend(env, &[], backend).unwrap();
        install_fake(&mut app);
        app.apply_overflow_mode(OverflowMode::Show);
        app.sync_model_visibility();
        app.models.battery.visible = true;
        assert_eq!(app.models.battery.wattage_tick.value(), 10.0);
        *wattage.lock().unwrap() = Some(-16.0);
        app.models.refresh_group(
            &mut app.backend,
            &app.typed_config,
            "battery",
            1_000,
            None,
            None,
        );
        assert_eq!(app.models.battery.wattage, Some(-16.0));
        assert_eq!(app.models.battery.wattage_tick.value(), 10.0);
        assert!(app.models.battery.wattage_tick.next_deadline_ms().is_some());
        let mut frames = 0;
        let mut intermediate = false;
        while let Some(deadline) = app.models.battery.wattage_tick.next_deadline_ms() {
            app.tick(deadline.ceil() as u64);
            let value = app.models.battery.wattage_tick.value();
            if value > 10.0 && value < 16.0 {
                intermediate = true;
            }
            frames += 1;
            assert!(frames < 500, "wattage walk did not settle");
        }
        assert!(intermediate);
        assert_eq!(app.models.battery.wattage_tick.value(), 16.0);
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
        let icon_size = app.typed_config.layout.icon_size;
        let (alloc_start, alloc_end) = app.row.allocation_band(icon_size).unwrap();
        let expected_len = (alloc_end - alloc_start).round() as u32;
        assert_eq!(specs[0].wire_size(), (expected_len, 140));
        assert_eq!(specs[0].margins.right, 0);
        assert_eq!(specs[0].margins.left, alloc_start.round() as i32);
        assert_eq!(
            f64::from(expected_len) + alloc_start.round(),
            app.screen_size.0 - 8.0
        );
    }

    #[test]
    fn dock_pill_layer_geometry_matches_rendered_buffer_for_all_positions_and_modes() {
        use crate::layout::{Axis, POSITIONS, row_end_anchored};
        use tinshell_app::WindowApplication;

        let mut app = app("geometry-matrix");
        app.set_screen_size(1440.0, 900.0);
        let icon = app.typed_config.layout.icon_size;
        for position in POSITIONS {
            app.commit_position(position);
            for mode in [OverflowMode::Auto, OverflowMode::Show, OverflowMode::Hide] {
                app.apply_overflow_mode(mode);
                app.sync_model_visibility();
                let specs = app.layer_specs();
                let pill = &specs[0];
                let geometry = app.row.geometry();
                let (screen_row, margin_end) = match geometry.row_axis {
                    Axis::X => (app.screen_size.0, geometry.margin.right),
                    Axis::Y => (app.screen_size.1, geometry.margin.bottom),
                };
                let row_len = app.router.band_len.max(icon).round() as u32;
                let (width, height) = match geometry.grow_axis {
                    Axis::Y => (row_len, 140),
                    Axis::X => (140, row_len),
                };
                assert_eq!(pill.wire_size(), (width, height), "{position} {mode:?}");
                let margin_start = match geometry.row_axis {
                    Axis::X => pill.margins.left,
                    Axis::Y => pill.margins.top,
                };
                assert_eq!(
                    f64::from(margin_start),
                    app.router.band_start.round(),
                    "{position} {mode:?} row start"
                );
                assert!(app.router.band_start >= 0.0);
                assert!(app.router.band_start + f64::from(row_len) <= screen_row);
                if row_end_anchored(geometry) {
                    assert_eq!(
                        app.router.band_start + f64::from(row_len),
                        screen_row - margin_end,
                        "{position} {mode:?} right edge"
                    );
                }
                let rendered = app.render_window("pill", width, height, 1.0).unwrap();
                assert_eq!(
                    (rendered.width() as u32, rendered.height() as u32),
                    (width, height),
                    "{position} {mode:?} buffer"
                );
                for entry in app.row.entries().iter().filter(|entry| !entry.hidden) {
                    let local = entry.slot - app.router.band_start;
                    assert!(
                        local >= -0.5,
                        "{position} {mode:?} {} clipped start",
                        entry.name
                    );
                    assert!(
                        local + icon <= f64::from(row_len) + 0.5,
                        "{position} {mode:?} {} clipped end",
                        entry.name
                    );
                }
            }
        }
    }

    #[test]
    fn overflow_visibility_transitions_keep_preallocated_pill_band() {
        let mut app = app("band-transitions");
        app.set_screen_size(1440.0, 900.0);
        app.commit_position("top-right");
        let icon = app.typed_config.layout.icon_size;
        let (alloc_start, alloc_end) = app.row.allocation_band(icon).unwrap();
        let expected_len = (alloc_end - alloc_start).round() as u32;
        let auto = app.layer_specs()[0].wire_size();
        assert_eq!(auto.0, expected_len);
        app.apply_overflow_mode(OverflowMode::Show);
        let show = app.layer_specs()[0].wire_size();
        assert_eq!(show, auto);
        assert_eq!(app.router.band_start + f64::from(show.0), 1432.0);
        app.apply_overflow_mode(OverflowMode::Hide);
        let hide = app.layer_specs()[0].wire_size();
        assert_eq!(hide, auto);
        assert_eq!(app.router.band_start + f64::from(hide.0), 1432.0);
        app.apply_overflow_mode(OverflowMode::Auto);
        assert_eq!(app.layer_specs()[0].wire_size(), auto);
        assert_eq!(app.router.band_start + f64::from(auto.0), 1432.0);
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

    #[test]
    fn screengrab_command_copies_still_through_wl_copy_stub_only_on_request() {
        struct CopyDomain {
            name: &'static str,
            file: String,
            still_ok: bool,
        }
        impl tinshell_applets::domains::Domain for CopyDomain {
            fn name(&self) -> &'static str {
                self.name
            }
            fn members(&self) -> &'static [&'static str] {
                if self.name == "screengrab" {
                    &[
                        "resolveGeometry",
                        "takeStill",
                        "startRecording",
                        "stopRecording",
                    ]
                } else {
                    &["renderCapturePath"]
                }
            }
            fn call(
                &mut self,
                member: &str,
                args: &[serde_json::Value],
            ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
                match (self.name, member) {
                    ("screengrab", "resolveGeometry") => {
                        let mode = args.first().and_then(serde_json::Value::as_str);
                        Ok(if matches!(mode, Some("fullscreen" | "window")) {
                            serde_json::json!("0,0 10x10")
                        } else {
                            serde_json::Value::Null
                        })
                    }
                    ("screengrab", "takeStill") => Ok(serde_json::json!(self.still_ok)),
                    ("screengrab", "startRecording") | ("screengrab", "stopRecording") => {
                        Ok(serde_json::Value::Null)
                    }
                    ("screengrab-naming", "renderCapturePath") => Ok(serde_json::json!(self.file)),
                    _ => Ok(serde_json::Value::Null),
                }
            }
        }

        let dir =
            std::env::temp_dir().join(format!("tinshell-dock-copy-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let output = dir.join("capture.png");
        let image = b"\x89PNG fixture bytes".to_vec();
        std::fs::write(&output, &image).unwrap();

        let mut app = app("copy");
        let fake = install_fake(&mut app);
        app.wl_copy_command = std::path::PathBuf::from("wl-copy-stub");
        app.notify_command = std::path::PathBuf::from("notify-send");
        let mut backend = Backend::empty();
        for name in ["screengrab", "screengrab-naming"] {
            backend.register_domain(Box::new(CopyDomain {
                name,
                file: output.display().to_string(),
                still_ok: true,
            }));
        }
        app.backend = backend;

        assert!(matches!(
            app.run_capture("fullscreen", false, 0.0, true),
            CaptureOutcome::Pending { video: false, .. }
        ));
        app.tick(80);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while fake.copied.lock().unwrap().is_empty() {
            assert!(
                std::time::Instant::now() < deadline,
                "wl-copy call recorded"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let copy_calls = fake
            .calls()
            .into_iter()
            .filter(|call| call.program == "wl-copy-stub")
            .map(|call| call.args)
            .collect::<Vec<_>>();
        assert_eq!(copy_calls, vec![vec!["-t", "image/png"]]);
        let copied = fake.copied.lock().unwrap().clone();
        assert_eq!(copied.len(), 1);
        assert_eq!(copied[0].1, image);

        assert!(matches!(
            app.run_capture("fullscreen", false, 0.0, false),
            CaptureOutcome::Pending { video: false, .. }
        ));
        app.tick(200);
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert_eq!(fake.copied.lock().unwrap().len(), 1);

        assert!(matches!(
            app.run_capture("fullscreen", true, 0.0, true),
            CaptureOutcome::Pending { video: true, .. }
        ));
        app.tick(400);
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert_eq!(fake.copied.lock().unwrap().len(), 1);

        let mut backend = Backend::empty();
        for name in ["screengrab", "screengrab-naming"] {
            backend.register_domain(Box::new(CopyDomain {
                name,
                file: output.display().to_string(),
                still_ok: false,
            }));
        }
        app.backend = backend;
        assert!(matches!(
            app.run_capture("fullscreen", false, 0.0, true),
            CaptureOutcome::Pending { video: false, .. }
        ));
        app.tick(600);
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert_eq!(fake.copied.lock().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn backend_profile_event_refreshes_the_performance_model() {
        struct ProfileEventDomain {
            events: Vec<tinshell_applets::domains::DomainEvent>,
        }
        impl tinshell_applets::domains::Domain for ProfileEventDomain {
            fn name(&self) -> &'static str {
                "power-profile"
            }
            fn members(&self) -> &'static [&'static str] {
                &["readProfile", "profileStore.get"]
            }
            fn call(
                &mut self,
                member: &str,
                args: &[serde_json::Value],
            ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
                match member {
                    "readProfile" => Ok(serde_json::json!("performance")),
                    "profileStore.get" => {
                        let key = args.first().and_then(serde_json::Value::as_str);
                        Ok(if key == Some("autoProfile") {
                            serde_json::json!(false)
                        } else {
                            serde_json::Value::Null
                        })
                    }
                    _ => Ok(serde_json::Value::Null),
                }
            }
            fn take_events(&mut self) -> Vec<tinshell_applets::domains::DomainEvent> {
                std::mem::take(&mut self.events)
            }
        }
        let mut app = app("profile-event");
        let mut backend = Backend::empty();
        backend.register_domain(Box::new(ProfileEventDomain {
            events: vec![tinshell_applets::domains::DomainEvent::new(
                "onProfileChanged",
                serde_json::json!({"event": [true]}),
            )],
        }));
        app.backend = backend;
        app.models.performance.auto_mode = false;
        app.models.performance.profile_restored = true;
        app.models.performance.profile = "balanced".to_string();
        app.poll_backend(1_000);
        assert_eq!(app.models.performance.profile, "performance");
    }

    #[test]
    fn backend_push_updates_refresh_workspace_wifi_and_tablet_models() {
        struct EventDomain {
            name: &'static str,
            events: Vec<tinshell_applets::domains::DomainEvent>,
        }
        impl tinshell_applets::domains::Domain for EventDomain {
            fn name(&self) -> &'static str {
                self.name
            }
            fn members(&self) -> &'static [&'static str] {
                match self.name {
                    "workspaces" => &["onWorkspaceEvents", "fetchWorkspaceState"],
                    "wifi" => &["subscribeWifiStatus", "wifiStatus"],
                    "network" => &["netState"],
                    _ => &[
                        "bluetoothStatus",
                        "adapterDiscovering",
                        "adapterExists",
                        "isBluetoothEnabled",
                    ],
                }
            }
            fn call(
                &mut self,
                member: &str,
                _args: &[serde_json::Value],
            ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
                match (self.name, member) {
                    ("wifi", "wifiStatus") => Ok(serde_json::json!({
                        "enabled": true, "connected": true, "signal": 80, "connectivity": "full"
                    })),
                    ("network", "netState") => Ok(serde_json::json!({
                        "downRing": 60, "upRing": 10
                    })),
                    ("bluetooth", "bluetoothStatus") => Ok(serde_json::json!({
                        "enabled": true, "connected": true
                    })),
                    ("bluetooth", "adapterDiscovering") => Ok(serde_json::json!(false)),
                    ("bluetooth", "adapterExists") => Ok(serde_json::json!(true)),
                    ("bluetooth", "isBluetoothEnabled") => Ok(serde_json::json!(true)),
                    _ => Ok(serde_json::Value::Null),
                }
            }
            fn take_events(&mut self) -> Vec<tinshell_applets::domains::DomainEvent> {
                std::mem::take(&mut self.events)
            }
        }
        let mut app = app("events");
        let mut backend = Backend::empty();
        for name in ["workspaces", "wifi", "network", "bluetooth"] {
            let events = match name {
                "workspaces" => vec![tinshell_applets::domains::DomainEvent::new(
                    "onWorkspaceEvents",
                    serde_json::json!({"event": [7]}),
                )],
                "wifi" => vec![tinshell_applets::domains::DomainEvent::new(
                    "subscribeWifiStatus",
                    serde_json::json!({"event": [true]}),
                )],
                _ => Vec::new(),
            };
            backend.register_domain(Box::new(EventDomain { name, events }));
        }
        app.backend = backend;
        app.poll_backend(2_000);
        assert_eq!(app.models.workspaces.active, 7);
        assert!(app.models.wifi.enabled && app.models.wifi.connected);
        assert_eq!(app.models.wifi.glyph_name(), "wifiConnectedStrong");
    }

    #[test]
    fn paused_media_idle_overflow_wakes_at_the_exact_threshold() {
        let mut models = crate::applet_live::LiveModels::new();
        models.media.no_player = false;
        models.media.playing = false;
        models.media.idle_overflowed = false;
        models.media.hidden = false;
        models.media.last_active_ms = Some(1_000.0);
        let mut config = crate::config::DockConfig::default();
        config.timing.media_idle_ms = 2_500.0;
        let deadline = models
            .next_deadline_ms(1_000.0, &config)
            .expect("paused media idle deadline");
        assert_eq!(deadline, 3_500.0);
        let mut backend = Backend::empty();
        models.tick(&mut backend, &config, 3_499);
        assert!(!models.media.idle_overflowed);
        assert!(!models.media.hidden);
        models.tick(&mut backend, &config, 3_500);
        assert!(models.media.idle_overflowed);
        assert!(models.media.hidden);
    }

    #[test]
    fn media_progress_cadence_slows_quantized_when_closed_and_smooth_when_open() {
        let mut models = crate::applet_live::LiveModels::new();
        models.media.no_player = false;
        models.media.playing = true;
        models.media.hidden = false;
        models.media.visible = true;
        models.media.position_us = 0;
        models.media.length_us = 100_000_000;
        models.media.sampled_at_ms = 1_000.0;
        let config = crate::config::DockConfig::default();
        let mut backend = Backend::empty();

        models.tick(&mut backend, &config, 1_000);
        assert_eq!(models.media.progress_next_ms, Some(2_000.0));
        assert_eq!(models.media.progress(2_100.0), 0.01);
        assert_eq!(models.media.progress(2_400.0), 0.01);
        assert!(models.media.progress(2_500.0) > 0.01);

        models.media.panel_open = true;
        models.tick(&mut backend, &config, 1_060);
        assert_eq!(models.media.progress_next_ms, Some(1_110.0));
        assert!((models.media.progress(2_100.0) - 0.011).abs() < 1e-9);
        models.tick(&mut backend, &config, 1_110);
        assert_eq!(models.media.progress_next_ms, Some(1_160.0));

        models.media.panel_open = false;
        models.media.visible = false;
        models.tick(&mut backend, &config, 1_200);
        assert!(models.media.progress_next_ms.is_none());

        models.media.visible = true;
        models.media.hidden = true;
        models.tick(&mut backend, &config, 1_300);
        assert!(models.media.progress_next_ms.is_none());

        models.media.hidden = false;
        models.tick(&mut backend, &config, 1_400);
        assert_eq!(models.media.progress_next_ms, Some(2_400.0));
    }

    #[test]
    fn noop_polls_do_not_start_easing_or_arm_deadlines() {
        use std::sync::{Arc, Mutex};
        struct CpuDomain {
            cpu: Arc<Mutex<f64>>,
        }
        impl tinshell_applets::domains::Domain for CpuDomain {
            fn name(&self) -> &'static str {
                "cpu"
            }
            fn members(&self) -> &'static [&'static str] {
                &["cpuUtilization", "ramUtilization", "cpuTemperature"]
            }
            fn call(
                &mut self,
                member: &str,
                _args: &[serde_json::Value],
            ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
                Ok(match member {
                    "cpuUtilization" => serde_json::json!(*self.cpu.lock().unwrap()),
                    "ramUtilization" => serde_json::json!(28.0),
                    "cpuTemperature" => serde_json::json!(43.75),
                    _ => serde_json::Value::Null,
                })
            }
        }
        struct NetDomain {
            down: Arc<Mutex<f64>>,
            up: Arc<Mutex<f64>>,
        }
        impl tinshell_applets::domains::Domain for NetDomain {
            fn name(&self) -> &'static str {
                "network"
            }
            fn members(&self) -> &'static [&'static str] {
                &["netState"]
            }
            fn call(
                &mut self,
                _member: &str,
                _args: &[serde_json::Value],
            ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
                Ok(serde_json::json!({
                    "downRing": *self.down.lock().unwrap(),
                    "upRing": *self.up.lock().unwrap()
                }))
            }
        }
        let config = crate::config::DockConfig::default();
        let cpu = Arc::new(Mutex::new(7.0));
        let down = Arc::new(Mutex::new(10.0));
        let up = Arc::new(Mutex::new(20.0));
        let mut backend = Backend::empty();
        backend.register_domain(Box::new(CpuDomain {
            cpu: Arc::clone(&cpu),
        }));
        backend.register_domain(Box::new(NetDomain {
            down: Arc::clone(&down),
            up: Arc::clone(&up),
        }));
        let mut models = crate::applet_live::LiveModels::new();
        models.wifi.hidden = false;
        models.refresh_group(&mut backend, &config, "performance", 0, None, None);
        assert_eq!(models.performance.cpu, 7.0);
        assert!(!models.performance.cpu_smoother.is_running());
        assert!(models.performance.temp_tick.next_deadline_ms().is_none());
        models.refresh_group(&mut backend, &config, "performance", 3_000, None, None);
        assert!(!models.performance.cpu_smoother.is_running());
        assert!(
            models.performance.temp_tick.next_deadline_ms().is_none(),
            "identical temperature polls must not arm easing"
        );
        models.refresh_group(&mut backend, &config, "wifi.net", 0, None, None);
        assert!(!models.wifi.down_smoother.is_running());
        models.refresh_group(&mut backend, &config, "wifi.net", 1_500, None, None);
        assert!(
            !models.wifi.down_smoother.is_running() && !models.wifi.up_smoother.is_running(),
            "identical network polls must not start easing"
        );
        assert!(
            models.wifi.down_smoother.next_deadline_ms().is_none()
                && models.wifi.up_smoother.next_deadline_ms().is_none()
        );
        *cpu.lock().unwrap() = 55.0;
        models.refresh_group(&mut backend, &config, "performance", 6_000, None, None);
        assert!(
            models.performance.cpu_smoother.is_running(),
            "real value change keeps full smooth easing"
        );
        *down.lock().unwrap() = 80.0;
        models.refresh_group(&mut backend, &config, "wifi.net", 3_000, None, None);
        assert!(models.wifi.down_smoother.is_running());
    }

    #[test]
    fn hidden_applets_arm_no_easing_deadlines() {
        use std::sync::{Arc, Mutex};
        struct ConstantNet {
            down: Arc<Mutex<f64>>,
        }
        impl tinshell_applets::domains::Domain for ConstantNet {
            fn name(&self) -> &'static str {
                "network"
            }
            fn members(&self) -> &'static [&'static str] {
                &["netState"]
            }
            fn call(
                &mut self,
                _member: &str,
                _args: &[serde_json::Value],
            ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
                Ok(serde_json::json!({
                    "downRing": *self.down.lock().unwrap(),
                    "upRing": 0.0
                }))
            }
        }
        let config = crate::config::DockConfig::default();
        let down = Arc::new(Mutex::new(10.0));
        let mut backend = Backend::empty();
        backend.register_domain(Box::new(ConstantNet {
            down: Arc::clone(&down),
        }));
        let mut models = crate::applet_live::LiveModels::new();
        models.wifi.hidden = false;
        models.refresh_group(&mut backend, &config, "wifi.net", 0, None, None);
        *down.lock().unwrap() = 80.0;
        models.refresh_group(&mut backend, &config, "wifi.net", 1_500, None, None);
        assert!(models.wifi.down_smoother.is_running());
        assert!(models.next_deadline_ms(1_500.0, &config).is_some());
        models.wifi.hidden = true;
        assert!(
            models.next_deadline_ms(1_500.0, &config).is_none(),
            "hidden wifi must not arm smoother deadlines"
        );
        models.tick(&mut backend, &config, 1_500);
        assert!(!models.wifi.down_smoother.is_running());

        models
            .battery
            .wattage_tick
            .update(Some(10.0), true, 0.0, &config);
        models
            .battery
            .wattage_tick
            .update(Some(20.0), true, 0.0, &config);
        assert!(models.battery.wattage_tick.next_deadline_ms().is_some());
        models.battery.visible = false;
        assert!(models.next_deadline_ms(0.0, &config).is_none());
        models.tick(&mut backend, &config, 16);
        assert!(models.battery.wattage_tick.next_deadline_ms().is_none());

        models.performance.visible = true;
        models
            .performance
            .cpu_smoother
            .kick(40.0, 0.0, &config, 3000.0, 2.0, true);
        models
            .performance
            .cpu_smoother
            .kick(60.0, 0.0, &config, 3000.0, 2.0, true);
        assert!(models.performance.cpu_smoother.is_running());
        models.performance.visible = false;
        assert!(models.next_deadline_ms(0.0, &config).is_none());
        models.tick(&mut backend, &config, 16);
        assert!(!models.performance.cpu_smoother.is_running());
    }

    #[test]
    fn wifi_net_arm_uses_configured_scale_and_glides_rings() {
        use std::sync::{Arc, Mutex};
        struct NetDomain {
            calls: Arc<Mutex<Vec<(String, serde_json::Value)>>>,
            down: Arc<Mutex<f64>>,
            up: Arc<Mutex<f64>>,
        }
        impl tinshell_applets::domains::Domain for NetDomain {
            fn name(&self) -> &'static str {
                "network"
            }
            fn members(&self) -> &'static [&'static str] {
                &["netState"]
            }
            fn call(
                &mut self,
                member: &str,
                args: &[serde_json::Value],
            ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
                self.calls.lock().unwrap().push((
                    member.to_string(),
                    args.first().cloned().unwrap_or_default(),
                ));
                Ok(serde_json::json!({
                    "downRing": *self.down.lock().unwrap(),
                    "upRing": *self.up.lock().unwrap()
                }))
            }
        }
        struct WifiDomain {
            calls: Arc<Mutex<Vec<(String, serde_json::Value)>>>,
        }
        impl tinshell_applets::domains::Domain for WifiDomain {
            fn name(&self) -> &'static str {
                "wifi"
            }
            fn members(&self) -> &'static [&'static str] {
                &["wifiStatus"]
            }
            fn call(
                &mut self,
                member: &str,
                _args: &[serde_json::Value],
            ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
                self.calls
                    .lock()
                    .unwrap()
                    .push((member.to_string(), serde_json::Value::Null));
                Ok(serde_json::json!({
                    "enabled": true, "connected": true, "signal": 80, "connectivity": "full"
                }))
            }
        }
        let mut app = app("wifi-net");
        let calls = Arc::new(Mutex::new(Vec::new()));
        let down = Arc::new(Mutex::new(10.0));
        let up = Arc::new(Mutex::new(20.0));
        let mut backend = Backend::empty();
        backend.register_domain(Box::new(NetDomain {
            calls: calls.clone(),
            down: down.clone(),
            up: up.clone(),
        }));
        backend.register_domain(Box::new(WifiDomain {
            calls: calls.clone(),
        }));
        app.backend = backend;
        app.models.wifi.down_smoother = crate::live::RingSmoother::new();
        app.models.wifi.up_smoother = crate::live::RingSmoother::new();
        app.typed_config.appearance.wifi.floor = 1234.0;
        app.typed_config.appearance.wifi.window = 12.0;
        let config = app.typed_config.clone();
        app.models
            .refresh_group(&mut app.backend, &config, "wifi", 0, None, None);
        assert_eq!(app.models.wifi.down_ring, 10.0);
        assert_eq!(app.models.wifi.up_ring, 20.0);
        calls.lock().unwrap().clear();
        *down.lock().unwrap() = 80.0;
        *up.lock().unwrap() = 60.0;
        app.models
            .refresh_group(&mut app.backend, &config, "wifi.net", 1500, None, None);
        let recorded = calls.lock().unwrap().clone();
        assert_eq!(recorded.len(), 1, "only network netState refreshes");
        assert_eq!(recorded[0].0, "netState");
        assert_eq!(recorded[0].1["floor"], serde_json::json!(1234.0));
        assert_eq!(recorded[0].1["windowSeconds"], serde_json::json!(12.0));
        assert!(app.models.wifi.down_smoother.is_running());
        assert_eq!(app.models.wifi.down_smoother.value(), 10.0);
        let mut intermediate = 0usize;
        while let Some(next) = app.models.wifi.down_smoother.next_deadline_ms() {
            app.models
                .wifi
                .down_smoother
                .tick(next, &config, 500.0, true);
            if app.models.wifi.down_smoother.value() > 10.0
                && app.models.wifi.down_smoother.value() < 80.0
            {
                intermediate += 1;
            }
        }
        assert!(intermediate >= 3);
        assert_eq!(app.models.wifi.down_smoother.value(), 80.0);
    }

    #[test]
    fn bluetooth_net_arm_uses_default_scale_and_glides_rings() {
        use std::sync::{Arc, Mutex};
        struct BluetoothDomain {
            calls: Arc<Mutex<Vec<(String, serde_json::Value)>>>,
            down: Arc<Mutex<f64>>,
            up: Arc<Mutex<f64>>,
        }
        impl tinshell_applets::domains::Domain for BluetoothDomain {
            fn name(&self) -> &'static str {
                "bluetooth"
            }
            fn members(&self) -> &'static [&'static str] {
                &[
                    "bluetoothStatus",
                    "adapterDiscovering",
                    "adapterExists",
                    "bluetoothEnabledStore.get",
                    "bluetoothRate",
                ]
            }
            fn call(
                &mut self,
                member: &str,
                args: &[serde_json::Value],
            ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
                self.calls.lock().unwrap().push((
                    member.to_string(),
                    args.first().cloned().unwrap_or_default(),
                ));
                Ok(match member {
                    "bluetoothStatus" => serde_json::json!({"enabled": true, "connected": true}),
                    "adapterDiscovering" => serde_json::json!(false),
                    "adapterExists" => serde_json::json!(true),
                    "bluetoothEnabledStore.get" => serde_json::json!(true),
                    "bluetoothRate" => serde_json::json!({
                        "downRing": *self.down.lock().unwrap(),
                        "upRing": *self.up.lock().unwrap()
                    }),
                    _ => serde_json::Value::Null,
                })
            }
        }
        let mut app = app("bt-net");
        let calls = Arc::new(Mutex::new(Vec::new()));
        let down = Arc::new(Mutex::new(10.0));
        let up = Arc::new(Mutex::new(20.0));
        let mut backend = Backend::empty();
        backend.register_domain(Box::new(BluetoothDomain {
            calls: calls.clone(),
            down: down.clone(),
            up: up.clone(),
        }));
        app.backend = backend;
        let config = app.typed_config.clone();
        app.models
            .refresh_group(&mut app.backend, &config, "bluetooth", 0, None, None);
        assert_eq!(app.models.bluetooth.down_ring, 10.0);
        assert_eq!(app.models.bluetooth.up_ring, 20.0);
        let sample = app.models.step_sample("bluetooth", &config, 0.0, 0.0, None);
        match sample.icon {
            crate::live::StepIcon::Bluetooth {
                glyph,
                down_ring,
                up_ring,
            } => {
                assert_eq!(glyph, "bluetoothConnected");
                assert_eq!(down_ring, 10.0);
                assert_eq!(up_ring, 20.0);
            }
            other => panic!("unexpected bluetooth icon {other:?}"),
        }
        calls.lock().unwrap().clear();
        *down.lock().unwrap() = 80.0;
        *up.lock().unwrap() = 60.0;
        app.models
            .refresh_group(&mut app.backend, &config, "bluetooth.net", 1500, None, None);
        let recorded = calls.lock().unwrap().clone();
        assert_eq!(recorded.len(), 1, "only bluetoothRate refreshes");
        assert_eq!(recorded[0].0, "bluetoothRate");
        assert_eq!(
            recorded[0].1["floor"],
            serde_json::json!(tinshell_applets::domains::bluetooth::RATE_DEFAULT_FLOOR)
        );
        assert_eq!(
            recorded[0].1["windowSeconds"],
            serde_json::json!(tinshell_applets::domains::bluetooth::RATE_DEFAULT_WINDOW_SECONDS)
        );
        assert!(app.models.bluetooth.down_smoother.is_running());
        assert_eq!(app.models.bluetooth.down_smoother.value(), 10.0);
        let mut intermediate = 0usize;
        while let Some(next) = app.models.bluetooth.down_smoother.next_deadline_ms() {
            app.models
                .bluetooth
                .down_smoother
                .tick(next, &config, 500.0, true);
            if app.models.bluetooth.down_smoother.value() > 10.0
                && app.models.bluetooth.down_smoother.value() < 80.0
            {
                intermediate += 1;
            }
        }
        assert!(intermediate >= 3);
        assert_eq!(app.models.bluetooth.down_smoother.value(), 80.0);
    }

    #[test]
    fn wifi_and_bluetooth_rate_rings_decay_to_zero_on_frame_deadlines() {
        use std::sync::{Arc, Mutex};

        struct WifiNetDomain {
            down: Arc<Mutex<f64>>,
            up: Arc<Mutex<f64>>,
        }
        impl tinshell_applets::domains::Domain for WifiNetDomain {
            fn name(&self) -> &'static str {
                "network"
            }
            fn members(&self) -> &'static [&'static str] {
                &["netState"]
            }
            fn call(
                &mut self,
                _member: &str,
                _args: &[serde_json::Value],
            ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
                Ok(serde_json::json!({
                    "downRing": *self.down.lock().unwrap(),
                    "upRing": *self.up.lock().unwrap()
                }))
            }
        }
        struct BluetoothRateDomain {
            down: Arc<Mutex<f64>>,
            up: Arc<Mutex<f64>>,
        }
        impl tinshell_applets::domains::Domain for BluetoothRateDomain {
            fn name(&self) -> &'static str {
                "bluetooth"
            }
            fn members(&self) -> &'static [&'static str] {
                &["bluetoothRate"]
            }
            fn call(
                &mut self,
                _member: &str,
                _args: &[serde_json::Value],
            ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
                Ok(serde_json::json!({
                    "downRing": *self.down.lock().unwrap(),
                    "upRing": *self.up.lock().unwrap()
                }))
            }
        }

        let config = crate::config::DockConfig::default();
        let wifi_down = Arc::new(Mutex::new(80.0));
        let wifi_up = Arc::new(Mutex::new(60.0));
        let bt_down = Arc::new(Mutex::new(80.0));
        let bt_up = Arc::new(Mutex::new(60.0));
        let mut backend = Backend::empty();
        backend.register_domain(Box::new(WifiNetDomain {
            down: Arc::clone(&wifi_down),
            up: Arc::clone(&wifi_up),
        }));
        backend.register_domain(Box::new(BluetoothRateDomain {
            down: Arc::clone(&bt_down),
            up: Arc::clone(&bt_up),
        }));
        let mut models = crate::applet_live::LiveModels::new();
        models.wifi.hidden = false;
        models.bluetooth.hidden = false;
        models.refresh_group(&mut backend, &config, "wifi.net", 0, None, None);
        models.refresh_group(&mut backend, &config, "bluetooth.net", 0, None, None);
        assert_eq!(models.wifi.down_ring, 80.0);
        assert_eq!(models.wifi.up_ring, 60.0);
        assert_eq!(models.bluetooth.down_ring, 80.0);
        assert_eq!(models.bluetooth.up_ring, 60.0);

        *wifi_down.lock().unwrap() = 0.0;
        *wifi_up.lock().unwrap() = 0.0;
        *bt_down.lock().unwrap() = 0.0;
        *bt_up.lock().unwrap() = 0.0;
        models.refresh_group(&mut backend, &config, "wifi.net", 1500, None, None);
        models.refresh_group(&mut backend, &config, "bluetooth.net", 1500, None, None);
        assert_eq!(models.wifi.down_ring, 80.0, "wifi must not snap to zero");
        assert_eq!(
            models.bluetooth.down_ring, 80.0,
            "bluetooth must not snap to zero"
        );
        assert!(models.wifi.down_smoother.is_running());
        assert!(models.wifi.up_smoother.is_running());
        assert!(models.bluetooth.down_smoother.is_running());
        assert!(models.bluetooth.up_smoother.is_running());
        assert!(models.next_deadline_ms(1500.0, &config).is_some());

        let mut now = 1500u64;
        let mut frames = 0usize;
        let mut wifi_down_steps = 0usize;
        let mut wifi_up_steps = 0usize;
        let mut bt_down_steps = 0usize;
        let mut bt_up_steps = 0usize;
        while let Some(next) = models.next_deadline_ms(now as f64, &config) {
            let tick_ms = next.ceil() as u64;
            models.tick(&mut backend, &config, tick_ms);
            now = tick_ms.max(now + 1);
            if models.wifi.down_ring > 0.0 && models.wifi.down_ring < 80.0 {
                wifi_down_steps += 1;
            }
            if models.wifi.up_ring > 0.0 && models.wifi.up_ring < 60.0 {
                wifi_up_steps += 1;
            }
            if models.bluetooth.down_ring > 0.0 && models.bluetooth.down_ring < 80.0 {
                bt_down_steps += 1;
            }
            if models.bluetooth.up_ring > 0.0 && models.bluetooth.up_ring < 60.0 {
                bt_up_steps += 1;
            }
            frames += 1;
            assert!(frames < 500, "ring decay did not settle");
            if !models.wifi.down_smoother.is_running()
                && !models.wifi.up_smoother.is_running()
                && !models.bluetooth.down_smoother.is_running()
                && !models.bluetooth.up_smoother.is_running()
            {
                break;
            }
        }
        assert!(
            wifi_down_steps >= 3,
            "wifi down decay frames {wifi_down_steps}"
        );
        assert!(wifi_up_steps >= 3, "wifi up decay frames {wifi_up_steps}");
        assert!(
            bt_down_steps >= 3,
            "bluetooth down decay frames {bt_down_steps}"
        );
        assert!(bt_up_steps >= 3, "bluetooth up decay frames {bt_up_steps}");
        assert_eq!(models.wifi.down_ring, 0.0);
        assert_eq!(models.wifi.up_ring, 0.0);
        assert_eq!(models.bluetooth.down_ring, 0.0);
        assert_eq!(models.bluetooth.up_ring, 0.0);
        assert!(models.next_deadline_ms(now as f64, &config).is_none());

        *wifi_down.lock().unwrap() = 80.0;
        *wifi_up.lock().unwrap() = 60.0;
        *bt_down.lock().unwrap() = 80.0;
        *bt_up.lock().unwrap() = 60.0;
        models.refresh_group(&mut backend, &config, "wifi.net", now, None, None);
        models.refresh_group(&mut backend, &config, "bluetooth.net", now, None, None);
        assert_eq!(models.wifi.down_ring, 0.0);
        assert_eq!(models.bluetooth.down_ring, 0.0);
        assert!(models.wifi.down_smoother.is_running());
        assert!(models.bluetooth.down_smoother.is_running());
        let next = models.next_deadline_ms(now as f64, &config).unwrap();
        models.tick(&mut backend, &config, next.ceil() as u64);
        assert!(models.wifi.down_ring > 0.0 && models.wifi.down_ring < 80.0);
        assert!(models.wifi.up_ring > 0.0 && models.wifi.up_ring < 60.0);
        assert!(models.bluetooth.down_ring > 0.0 && models.bluetooth.down_ring < 80.0);
        assert!(models.bluetooth.up_ring > 0.0 && models.bluetooth.up_ring < 60.0);
    }

    #[test]
    fn bluetooth_net_hidden_applet_arms_no_easing_deadline() {
        use std::sync::{Arc, Mutex};
        struct RateDomain {
            down: Arc<Mutex<f64>>,
        }
        impl tinshell_applets::domains::Domain for RateDomain {
            fn name(&self) -> &'static str {
                "bluetooth"
            }
            fn members(&self) -> &'static [&'static str] {
                &["bluetoothRate"]
            }
            fn call(
                &mut self,
                _member: &str,
                _args: &[serde_json::Value],
            ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
                Ok(serde_json::json!({
                    "downRing": *self.down.lock().unwrap(),
                    "upRing": 0.0
                }))
            }
        }
        let config = crate::config::DockConfig::default();
        let down = Arc::new(Mutex::new(10.0));
        let mut backend = Backend::empty();
        backend.register_domain(Box::new(RateDomain {
            down: Arc::clone(&down),
        }));
        let mut models = crate::applet_live::LiveModels::new();
        models.bluetooth.hidden = false;
        models.refresh_group(&mut backend, &config, "bluetooth.net", 0, None, None);
        *down.lock().unwrap() = 80.0;
        models.refresh_group(&mut backend, &config, "bluetooth.net", 1_500, None, None);
        assert!(models.bluetooth.down_smoother.is_running());
        assert!(models.next_deadline_ms(1_500.0, &config).is_some());
        models.bluetooth.hidden = true;
        assert!(
            models.next_deadline_ms(1_500.0, &config).is_none(),
            "hidden bluetooth must not arm smoother deadlines"
        );
        models.tick(&mut backend, &config, 1_500);
        assert!(!models.bluetooth.down_smoother.is_running());
    }

    #[test]
    fn performance_rings_glide_with_deadband_and_profile_arm_switches() {
        use std::sync::{Arc, Mutex};
        struct CpuDomain {
            cpu: Arc<Mutex<f64>>,
            ram: Arc<Mutex<f64>>,
        }
        impl tinshell_applets::domains::Domain for CpuDomain {
            fn name(&self) -> &'static str {
                "cpu"
            }
            fn members(&self) -> &'static [&'static str] {
                &["cpuUtilization", "ramUtilization", "cpuTemperature"]
            }
            fn call(
                &mut self,
                member: &str,
                _args: &[serde_json::Value],
            ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
                match member {
                    "cpuUtilization" => Ok(serde_json::json!(*self.cpu.lock().unwrap())),
                    "ramUtilization" => Ok(serde_json::json!(*self.ram.lock().unwrap())),
                    _ => Ok(serde_json::Value::Null),
                }
            }
        }
        struct ProfileDomain {
            auto: bool,
            writes: Arc<Mutex<Vec<(String, String)>>>,
        }
        impl tinshell_applets::domains::Domain for ProfileDomain {
            fn name(&self) -> &'static str {
                "power-profile"
            }
            fn members(&self) -> &'static [&'static str] {
                &[
                    "readProfile",
                    "profileStore.get",
                    "profileStore.set",
                    "writeProfile",
                ]
            }
            fn call(
                &mut self,
                member: &str,
                args: &[serde_json::Value],
            ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
                match member {
                    "readProfile" => Ok(serde_json::json!("balanced")),
                    "profileStore.get"
                        if args.first().and_then(|v| v.as_str()) == Some("autoProfile") =>
                    {
                        Ok(serde_json::json!(self.auto))
                    }
                    "writeProfile" => {
                        self.writes.lock().unwrap().push((
                            member.to_string(),
                            args.first()
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string(),
                        ));
                        Ok(serde_json::Value::Null)
                    }
                    _ => Ok(serde_json::Value::Null),
                }
            }
        }
        struct FsDomain;
        impl tinshell_applets::domains::Domain for FsDomain {
            fn name(&self) -> &'static str {
                "fs"
            }
            fn members(&self) -> &'static [&'static str] {
                &["readFileAsync"]
            }
            fn call(
                &mut self,
                member: &str,
                _args: &[serde_json::Value],
            ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
                if member == "readFileAsync" {
                    return Ok(serde_json::json!("0"));
                }
                Ok(serde_json::Value::Null)
            }
        }
        let mut app = app("perf-smooth");
        let cpu = Arc::new(Mutex::new(20.0));
        let ram = Arc::new(Mutex::new(40.0));
        let writes = Arc::new(Mutex::new(Vec::new()));
        let mut backend = Backend::empty();
        backend.register_domain(Box::new(CpuDomain {
            cpu: cpu.clone(),
            ram: ram.clone(),
        }));
        backend.register_domain(Box::new(ProfileDomain {
            auto: true,
            writes: writes.clone(),
        }));
        backend.register_domain(Box::new(FsDomain));
        app.backend = backend;
        app.models.performance.visible = true;
        app.models.performance.cpu_smoother = crate::live::RingSmoother::new();
        app.models.performance.ram_smoother = crate::live::RingSmoother::new();
        let config = app.typed_config.clone();
        app.models
            .refresh_group(&mut app.backend, &config, "performance", 0, None, None);
        assert_eq!(app.models.performance.cpu_smoother.value(), 20.0);
        *cpu.lock().unwrap() = 60.0;
        *ram.lock().unwrap() = 41.5;
        app.models
            .refresh_group(&mut app.backend, &config, "performance", 3000, None, None);
        assert!(app.models.performance.cpu_smoother.is_running());
        assert!(
            !app.models.performance.ram_smoother.is_running(),
            "RAM moves inside the 2.0 deadband"
        );
        let mut intermediate = 0usize;
        while let Some(next) = app.models.performance.cpu_smoother.next_deadline_ms() {
            app.models.performance.cpu_smoother.tick(
                next,
                &config,
                config.timing.poll["cpu"],
                true,
            );
            let value = app.models.performance.cpu_smoother.value();
            if value > 20.0 && value < 60.0 {
                intermediate += 1;
            }
        }
        assert!(intermediate >= 5);
        assert_eq!(app.models.performance.cpu_smoother.value(), 60.0);

        app.models.performance.auto_mode = true;
        app.models.performance.profile = "balanced".to_string();
        app.models.refresh_group(
            &mut app.backend,
            &config,
            "performance.profile",
            4000,
            None,
            None,
        );
        assert!(
            writes
                .lock()
                .unwrap()
                .iter()
                .any(|(_, profile)| profile == "power-saver"),
            "auto profile switches on the 1 s arm"
        );
    }

    #[test]
    fn battery_charge_counter_writes_zero_and_resumes_stale_stamp_from_temp_file() {
        use std::sync::{Arc, Mutex};
        struct BatteryDomain {
            path: std::path::PathBuf,
            status: Arc<Mutex<String>>,
        }
        impl tinshell_applets::domains::Domain for BatteryDomain {
            fn name(&self) -> &'static str {
                "battery"
            }
            fn members(&self) -> &'static [&'static str] {
                &[
                    "batteryState",
                    "chargeThresholdStore.get",
                    "chargeThresholdStore.set",
                    "pluggedSinceStore.get",
                    "pluggedSinceStore.set",
                ]
            }
            fn call(
                &mut self,
                member: &str,
                args: &[serde_json::Value],
            ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
                match member {
                    "batteryState" => Ok(serde_json::json!({
                        "percentage": 80.0,
                        "wattage": null,
                        "status": self.status.lock().unwrap().clone()
                    })),
                    "pluggedSinceStore.get" => {
                        let raw = std::fs::read_to_string(&self.path).unwrap_or_default();
                        let value = serde_json::from_str::<serde_json::Value>(&raw)
                            .ok()
                            .and_then(|doc| doc.get("pluggedSince").cloned())
                            .unwrap_or(serde_json::Value::Null);
                        Ok(value)
                    }
                    "pluggedSinceStore.set" => {
                        let value = args.get(1).cloned().unwrap_or(serde_json::Value::Null);
                        let doc = serde_json::json!({"version": 1, "pluggedSince": value});
                        std::fs::write(&self.path, doc.to_string()).unwrap();
                        Ok(serde_json::Value::Null)
                    }
                    _ => Ok(serde_json::Value::Null),
                }
            }
        }
        let dir =
            std::env::temp_dir().join(format!("tinshell-dock-machine-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("plugged-since");
        std::fs::write(
            &path,
            serde_json::json!({"version": 1, "pluggedSince": 1000000}).to_string(),
        )
        .unwrap();
        let status = Arc::new(Mutex::new("Full".to_string()));
        let mut app = app("battery-counter");
        let mut backend = Backend::empty();
        backend.register_domain(Box::new(BatteryDomain {
            path: path.clone(),
            status: status.clone(),
        }));
        app.backend = backend;
        app.models.battery.charge_loaded = false;
        let config = app.typed_config.clone();
        app.models
            .refresh_group(&mut app.backend, &config, "battery", 0, None, None);
        assert!(app.models.battery.plugged_idle);
        let stored = |path: &std::path::Path| -> f64 {
            let raw = std::fs::read_to_string(path).unwrap();
            serde_json::from_str::<serde_json::Value>(&raw).unwrap()["pluggedSince"]
                .as_f64()
                .unwrap()
        };
        assert_eq!(stored(&path), 1_000_000.0, "stale stamp resumed on entry");
        *status.lock().unwrap() = "Discharging".to_string();
        app.models
            .refresh_group(&mut app.backend, &config, "battery", 1000, None, None);
        assert!(
            !app.models.battery.plugged_idle,
            "status={} stored={} counter_active={}",
            app.models.battery.status,
            stored(&path),
            app.models.battery.charge_counter.active()
        );
        assert_eq!(stored(&path), 0.0, "leaving plugged-idle clears the stamp");
        *status.lock().unwrap() = "Full".to_string();
        app.models
            .refresh_group(&mut app.backend, &config, "battery", 2000, None, None);
        assert!(app.models.battery.plugged_idle);
        let restarted = stored(&path);
        assert!(
            restarted > 1_000_000_000.0,
            "fresh start after clear: {restarted}"
        );
        app.models.tick(&mut app.backend, &config, 3000);
        assert!(app.models.battery.counter.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clock_transients_follow_backend_events_and_cross_fade_notches_and_text() {
        let mut app = app("clock-fades");
        app.apply_overflow_mode(OverflowMode::Hide);
        app.apply_volume_state(
            &VolumeState {
                available: true,
                volume: 40.0,
                muted: false,
                kind: SpeakerKind::Speaker,
            },
            0.0,
        );
        app.apply_brightness_screen(20.0, 0.0);
        app.seed_clock_lanes();
        app.update_clock_readouts(0);
        let update = BackendUpdate {
            domain: "volume".to_string(),
            member: "volumeState".to_string(),
            value: serde_json::json!({
                "available": true,
                "volume": 70.0,
                "muted": false,
                "kind": "speaker"
            }),
        };
        app.apply_backend_update(&update, 500);
        app.update_clock_readouts(500);
        assert_eq!(app.clock.readout.as_deref(), Some("70"));
        assert_eq!(
            app.clock_lanes.transient.as_ref().map(|t| t.source),
            Some(ReadoutSource::Volume)
        );
        app.apply_brightness_screen(20.0, 0.0);
        app.update_clock_readouts(100);
        app.apply_brightness_screen(60.0, 200.0);
        app.update_clock_readouts(700);
        let text_layers = app.clock.text_layers.as_ref().cloned().unwrap();
        assert_eq!(text_layers.len(), 2, "volume -> brightness text cross-fade");
        assert!(text_layers.iter().any(|layer| layer.alpha < 1.0));
        let notch_layers = app.clock.notch_layers.as_ref().cloned().unwrap();
        assert_eq!(notch_layers.len(), 2, "notch colour cross-fade");
        assert!(notch_layers.iter().any(|layer| layer.alpha < 1.0));
        app.update_clock_readouts(700.0 as u64 + 200);
        assert_eq!(app.clock.text_layers.as_ref().unwrap().len(), 1);
        assert_eq!(app.clock.notch_layers.as_ref().unwrap().len(), 1);
    }

    #[test]
    fn overflow_volume_transient_uses_bluetooth_ring_colour() {
        let mut app = app("clock-bluetooth-colour");
        app.apply_overflow_mode(OverflowMode::Hide);
        app.apply_volume_state(
            &VolumeState {
                available: true,
                volume: 40.0,
                muted: false,
                kind: SpeakerKind::Bluetooth,
            },
            0.0,
        );
        app.seed_clock_lanes();
        app.update_clock_readouts(0);
        let update = BackendUpdate {
            domain: "volume".to_string(),
            member: "volumeState".to_string(),
            value: serde_json::json!({
                "available": true,
                "volume": 70.0,
                "muted": false,
                "kind": "bluetooth"
            }),
        };
        app.apply_backend_update(&update, 500);
        app.update_clock_readouts(500);
        let transient = app
            .clock_lanes
            .transient
            .as_ref()
            .expect("volume transient");
        let colours = &app.typed_config.appearance.ring_colours;
        assert_eq!(
            transient.colour,
            colours.volume_by_type.get("bluetooth").copied().unwrap()
        );
        assert_ne!(
            transient.colour,
            colours.volume_by_type.get("speaker").copied().unwrap()
        );
    }

    #[test]
    fn overflow_volume_device_swap_arms_ring_colour_and_transitions() {
        let mut app = app("clock-device-swap-colour");
        app.apply_overflow_mode(OverflowMode::Hide);
        app.apply_volume_state(
            &VolumeState {
                available: true,
                volume: 40.0,
                muted: false,
                kind: SpeakerKind::Speaker,
            },
            0.0,
        );
        app.seed_clock_lanes();
        app.update_clock_readouts(0);
        assert!(app.clock_lanes.transient.is_none());
        let battery_band = app.clock.notch.as_ref().expect("initial notch").1[0].colour;

        let colours = &app.typed_config.appearance.ring_colours;
        let speaker = colours.volume_by_type.get("speaker").copied().unwrap();
        let bluetooth = colours.volume_by_type.get("bluetooth").copied().unwrap();
        let usb = colours.volume_by_type.get("usb").copied().unwrap();
        assert_ne!(speaker, bluetooth);

        let push_kind = |app: &mut DockApp, kind: &str, now_ms: u64| {
            app.apply_backend_update(
                &BackendUpdate {
                    domain: "volume".to_string(),
                    member: "volumeState".to_string(),
                    value: serde_json::json!({
                        "available": true,
                        "volume": 40.0,
                        "muted": false,
                        "kind": kind
                    }),
                },
                now_ms,
            );
            app.update_clock_readouts(now_ms);
        };

        push_kind(&mut app, "bluetooth", 500);
        let transient = app.clock_lanes.transient.as_ref().expect("swap transient");
        assert_eq!(transient.colour, bluetooth);
        assert_eq!(app.clock.readout.as_deref(), Some("40"));
        let notch = app.clock.notch.as_ref().expect("swap notch");
        assert_eq!(notch.1.len(), 1);
        assert_eq!(notch.1[0].colour, bluetooth);
        let layers = app.clock.notch_layers.as_ref().expect("notch layers");
        assert!(
            layers
                .iter()
                .any(|layer| layer.bands.len() == 1 && layer.bands[0].colour == bluetooth)
        );
        let fade_ms = app.typed_config.timing.fade_anim;
        app.update_clock_readouts(500 + (fade_ms * 0.5).round() as u64);
        let mid_layers = app.clock.notch_layers.as_ref().expect("mid fade layers");
        assert!(mid_layers.iter().any(|layer| {
            layer.bands.len() == 1 && layer.bands[0].colour == bluetooth && layer.alpha > 0.0
        }));
        assert!(mid_layers.iter().any(|layer| {
            layer.bands.iter().any(|band| band.colour == battery_band) && layer.alpha > 0.0
        }));

        let hold = app.typed_config.appearance.clock.transient_hold_ms as u64;
        app.update_clock_readouts(500 + hold + 1);
        assert!(app.clock_lanes.transient.is_none());
        let battery_bands: Vec<_> = app
            .clock
            .notch
            .as_ref()
            .expect("battery notch")
            .1
            .iter()
            .map(|band| band.colour)
            .collect();
        assert!(!battery_bands.contains(&bluetooth));

        push_kind(&mut app, "usb", 500 + hold + 2);
        let usb_transient = app
            .clock_lanes
            .transient
            .as_ref()
            .expect("usb swap transient");
        assert_eq!(usb_transient.colour, usb);
        assert_ne!(usb_transient.colour, bluetooth);
        let usb_bands = &app.clock.notch.as_ref().expect("usb notch").1;
        assert_eq!(usb_bands.len(), 1);
        assert_eq!(usb_bands[0].colour, usb);
    }

    #[test]
    fn overflow_readout_updates_continuously_for_rapid_volume_and_brightness_events() {
        let time = DialTime::fixed(10, 30, 0);
        for mode in [OverflowMode::Hide, OverflowMode::Auto] {
            let mut script = ScriptBackend::new();
            let mut app = app(&format!("readout-sequence-{mode:?}"));
            app.backend = script.backend(&[
                ("volume", &["volumeState", "setVolume"]),
                ("brightness", &["brightnessState", "setScreenBrightness"]),
            ]);
            hold_all_poll_deadlines(&mut app, 1_000_000);
            app.apply_overflow_mode(mode);
            let push_volume = |script: &ScriptBackend, volume: f64| {
                script.push(
                    "volume",
                    "volumeState",
                    serde_json::json!({
                        "available": true,
                        "volume": volume,
                        "muted": false,
                        "kind": "speaker"
                    }),
                );
            };
            let push_brightness = |script: &ScriptBackend, screen: f64| {
                script.push(
                    "brightness",
                    "brightnessState",
                    serde_json::json!({"screen": screen}),
                );
            };
            let painted_lines = |app: &DockApp| -> Vec<String> {
                app.clock
                    .text_layers
                    .as_ref()
                    .and_then(|layers| layers.last())
                    .map(|layer| layer.lines.clone())
                    .unwrap_or_default()
            };

            // Seed both lanes silently: the first reading after mount is not an adjustment.
            push_volume(&script, 50.0);
            push_brightness(&script, 80.0);
            app.tick_with_clock(0, Some(time.clone()));
            assert!(app.clock.readout.is_none());
            assert_eq!(app.clock_lanes.volume_baseline, Some(50.0));
            assert_eq!(app.clock_lanes.brightness_baseline, Some(80.0));

            // Rapid key-bind style volume steps down to 0 then up to 100.
            let mut now = 500;
            let mut last: Option<f64> = None;
            for volume in [40.0, 30.0, 20.0, 0.0] {
                push_volume(&script, volume);
                app.tick_with_clock(now, Some(time.clone()));
                let readout = app.clock.readout.clone().expect("volume readout");
                assert_eq!(painted_lines(&app), vec![readout.clone()]);
                assert!(!readout.is_empty());
                let (notch, _) = app.clock.notch.clone().expect("volume notch");
                if let Some(previous) = last {
                    assert!(
                        notch <= previous + 1e-6,
                        "volume notch rose from {previous} to {notch} in {mode:?}"
                    );
                }
                last = Some(notch);
                now += 16;
            }
            for _ in 0..120 {
                app.tick_with_clock(now, Some(time.clone()));
                now += 16;
            }
            assert_eq!(app.clock.readout.as_deref(), Some("0"));
            assert_eq!(painted_lines(&app), vec!["0"]);

            push_volume(&script, 100.0);
            app.tick_with_clock(now, Some(time.clone()));
            now += 16;
            assert_ne!(app.clock.readout.as_deref(), Some("0"));
            for _ in 0..120 {
                app.tick_with_clock(now, Some(time.clone()));
                now += 16;
            }
            assert_eq!(app.clock.readout.as_deref(), Some("100"));
            assert_eq!(painted_lines(&app), vec!["100"]);

            // The hold expires and the text cross-fades back to the clock time.
            let hold_end = now + app.typed_config.appearance.clock.transient_hold_ms as u64 + 32;
            app.tick_with_clock(hold_end, Some(time.clone()));
            let layers = app.clock.text_layers.as_ref().expect("time cross-fade");
            assert_eq!(
                layers.len(),
                2,
                "readout -> time text cross-fade in {mode:?}"
            );
            assert_eq!(layers[1].lines, vec!["10", "30"]);
            let settled = hold_end + app.typed_config.timing.fade_anim as u64 + 16;
            app.tick_with_clock(settled, Some(time.clone()));
            assert_eq!(painted_lines(&app), vec!["10", "30"]);
            assert_eq!(app.clock.text_layers.as_ref().unwrap().len(), 1);
            assert!(app.clock.readout.is_none());

            // Rapid brightness steps update the same way, including the 0 and 100 edges.
            let mut now = settled + 100;
            for screen in [60.0, 25.0, 0.0] {
                push_brightness(&script, screen);
                app.tick_with_clock(now, Some(time.clone()));
                assert_eq!(
                    app.clock_lanes.transient.as_ref().map(|t| t.source),
                    Some(ReadoutSource::Brightness)
                );
                let readout = app.clock.readout.clone().expect("brightness readout");
                let layers = app.clock.text_layers.as_ref().unwrap();
                assert!(
                    layers
                        .iter()
                        .any(|layer| layer.lines == vec![readout.clone()]),
                    "brightness readout {readout} painted in {mode:?}"
                );
                now += 16;
            }
            for _ in 0..120 {
                app.tick_with_clock(now, Some(time.clone()));
                now += 16;
            }
            assert_eq!(app.clock.readout.as_deref(), Some("0"));
            assert_eq!(painted_lines(&app), vec!["0"]);
            push_brightness(&script, 100.0);
            app.tick_with_clock(now, Some(time.clone()));
            now += 16;
            for _ in 0..120 {
                app.tick_with_clock(now, Some(time.clone()));
                now += 16;
            }
            assert_eq!(app.clock.readout.as_deref(), Some("100"));
            assert_eq!(painted_lines(&app), vec!["100"]);

            let hold_end = now + app.typed_config.appearance.clock.transient_hold_ms as u64 + 32;
            app.tick_with_clock(hold_end, Some(time.clone()));
            let settled = hold_end + app.typed_config.timing.fade_anim as u64 + 16;
            app.tick_with_clock(settled, Some(time.clone()));
            assert!(app.clock.readout.is_none());
            assert_eq!(painted_lines(&app), vec!["10", "30"]);
        }
    }

    #[test]
    fn capture_notices_honor_notify_and_wire_annotate_preview_actions() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        struct CaptureDomain {
            still_ok: Arc<AtomicBool>,
        }
        impl tinshell_applets::domains::Domain for CaptureDomain {
            fn name(&self) -> &'static str {
                "screengrab"
            }
            fn members(&self) -> &'static [&'static str] {
                &[
                    "resolveGeometry",
                    "takeStill",
                    "startRecording",
                    "stopRecording",
                ]
            }
            fn call(
                &mut self,
                member: &str,
                _args: &[serde_json::Value],
            ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
                match member {
                    "resolveGeometry" => Ok(serde_json::json!("0,0 10x10")),
                    "takeStill" => Ok(serde_json::json!(self.still_ok.load(Ordering::SeqCst))),
                    "startRecording" | "stopRecording" => Ok(serde_json::Value::Null),
                    _ => Ok(serde_json::Value::Null),
                }
            }
        }
        struct NamingDomain;
        impl tinshell_applets::domains::Domain for NamingDomain {
            fn name(&self) -> &'static str {
                "screengrab-naming"
            }
            fn members(&self) -> &'static [&'static str] {
                &["renderCapturePath"]
            }
            fn call(
                &mut self,
                _member: &str,
                _args: &[serde_json::Value],
            ) -> Result<serde_json::Value, tinshell_ipc::applets::AppletError> {
                Ok(serde_json::json!("/tmp/tinshell-notice-capture.png"))
            }
        }
        let still_ok = Arc::new(AtomicBool::new(true));
        let mut app = app("capture-notice");
        let fake = install_fake(&mut app);
        fake.with_stdout("capture-notify", b"annotate\n");
        app.notify_command = std::path::PathBuf::from("capture-notify");
        app.route_command = std::path::PathBuf::from("capture-route");
        let mut backend = Backend::empty();
        backend.register_domain(Box::new(CaptureDomain {
            still_ok: still_ok.clone(),
        }));
        backend.register_domain(Box::new(NamingDomain));
        app.backend = backend;
        assert!(matches!(
            app.run_capture("fullscreen", false, 0.0, false),
            CaptureOutcome::Pending { .. }
        ));
        app.tick(80);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !fake
            .calls()
            .iter()
            .any(|call| call.program == "capture-route")
        {
            assert!(std::time::Instant::now() < deadline, "action route ran");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let calls = fake.calls();
        let notice = calls
            .iter()
            .find(|call| call.program == "capture-notify")
            .expect("notify call");
        let notice = notice.args.join(" ");
        assert!(notice.contains("Screenshot saved"), "{notice}");
        assert!(notice.contains("--action=annotate=Annotate"), "{notice}");
        assert!(notice.contains("--action=preview=Preview"), "{notice}");
        assert!(
            notice.contains("/tmp/tinshell-notice-capture.png"),
            "{notice}"
        );
        let routed = calls
            .iter()
            .find(|call| call.program == "capture-route")
            .expect("route call");
        assert_eq!(
            routed.args,
            vec!["annotate", "open", "/tmp/tinshell-notice-capture.png"]
        );

        still_ok.store(false, Ordering::SeqCst);
        let before_notices = fake
            .calls()
            .iter()
            .filter(|call| call.program == "capture-notify")
            .count();
        assert!(matches!(
            app.run_capture("fullscreen", false, 100.0, false),
            CaptureOutcome::Pending { .. }
        ));
        app.tick(180);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            let failed = fake
                .calls()
                .into_iter()
                .filter(|call| call.program == "capture-notify")
                .skip(before_notices)
                .map(|call| call.args.join(" "))
                .collect::<Vec<_>>();
            if failed.iter().any(|line| line.contains("Screenshot failed")) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "failure notice ran: {failed:?}"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        app.config
            .set_live("screengrab.notify", serde_json::json!(false));
        app.sync_config();
        let before_silent = fake.calls().len();
        assert!(matches!(
            app.run_capture("fullscreen", true, 300.0, false),
            CaptureOutcome::Pending { video: true, .. }
        ));
        app.tick(380);
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert_eq!(
            fake.calls().len(),
            before_silent,
            "notify=false suppresses capture notices"
        );
    }

    struct ScriptDomain {
        name: &'static str,
        members: &'static [&'static str],
        values: std::sync::Arc<std::sync::Mutex<BTreeMap<String, Value>>>,
        calls: std::sync::Arc<std::sync::Mutex<Vec<(String, Value)>>>,
        events: std::sync::Arc<std::sync::Mutex<Vec<tinshell_applets::domains::DomainEvent>>>,
    }

    impl tinshell_applets::domains::Domain for ScriptDomain {
        fn name(&self) -> &'static str {
            self.name
        }
        fn members(&self) -> &'static [&'static str] {
            self.members
        }
        fn call(
            &mut self,
            member: &str,
            args: &[Value],
        ) -> Result<Value, tinshell_ipc::applets::AppletError> {
            self.calls.lock().unwrap().push((
                member.to_string(),
                args.first().cloned().unwrap_or(Value::Null),
            ));
            Ok(self
                .values
                .lock()
                .unwrap()
                .get(member)
                .cloned()
                .unwrap_or(Value::Null))
        }
        fn take_events(&mut self) -> Vec<tinshell_applets::domains::DomainEvent> {
            std::mem::take(&mut *self.events.lock().unwrap())
        }
    }

    struct ScriptBackend {
        values: std::sync::Arc<std::sync::Mutex<BTreeMap<String, Value>>>,
        calls: std::sync::Arc<std::sync::Mutex<Vec<(String, Value)>>>,
        events: BTreeMap<
            &'static str,
            std::sync::Arc<std::sync::Mutex<Vec<tinshell_applets::domains::DomainEvent>>>,
        >,
    }

    impl ScriptBackend {
        fn new() -> Self {
            Self {
                values: std::sync::Arc::new(std::sync::Mutex::new(BTreeMap::new())),
                calls: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
                events: BTreeMap::new(),
            }
        }
        fn set(&self, member: &str, value: Value) {
            self.values
                .lock()
                .unwrap()
                .insert(member.to_string(), value);
        }
        fn calls_for(&self, member: &str) -> usize {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .filter(|(called, _)| called == member)
                .count()
        }
        fn push(&self, domain: &'static str, member: &str, value: Value) {
            self.events
                .get(domain)
                .unwrap()
                .lock()
                .unwrap()
                .push(tinshell_applets::domains::DomainEvent::new(member, value));
        }
        fn backend(&mut self, domains: &[(&'static str, &'static [&'static str])]) -> Backend {
            let mut backend = Backend::empty();
            for (name, members) in domains {
                let events = self.events.entry(name).or_default().clone();
                backend.register_domain(Box::new(ScriptDomain {
                    name,
                    members,
                    values: self.values.clone(),
                    calls: self.calls.clone(),
                    events,
                }));
            }
            backend
        }
    }

    fn hold_all_poll_deadlines(app: &mut DockApp, deadline: u64) {
        app.schedule_all_polls(0);
        for value in app.backend_poll_deadlines.values_mut() {
            *value = deadline;
        }
        for key in ["wifiMenu", "bluetoothMenu"] {
            app.backend_poll_deadlines.insert(key.to_string(), deadline);
        }
    }

    #[test]
    fn wifi_menu_snapshot_and_events_apply_before_poll_deadline() {
        let mut script = ScriptBackend::new();
        script.set(
            "wifiSnapshot",
            serde_json::json!({
                "status": {"enabled": true, "connected": false, "signal": 50, "connectivity": "full"},
                "networks": [{"ssid": "Cached", "signal": 40, "security": "wpa", "inUse": false}],
                "saved": ["Cached"],
                "scanning": true,
                "pendingAction": null
            }),
        );
        script.set("scanWifiNetworks", serde_json::json!([]));
        script.set("savedSsidList", serde_json::json!(["Cached"]));
        script.set("netState", serde_json::json!({"downRing": 10, "upRing": 5}));
        let mut app = app("wifi-events");
        app.backend = script.backend(&[
            (
                "wifi",
                &[
                    "wifiSnapshot",
                    "scanWifiNetworks",
                    "savedSsidList",
                    "wifiStatus",
                ],
            ),
            ("network", &["netState"]),
        ]);
        hold_all_poll_deadlines(&mut app, 30_000);
        app.menus.open = Some(MenuKind::Wifi);
        app.models.refresh_wifi_menu(&mut app.backend);
        assert!(app.models.wifi.enabled);
        assert_eq!(app.models.wifi.networks.len(), 1);
        assert_eq!(app.models.wifi.networks[0].ssid, "Cached");
        assert_eq!(app.models.wifi.saved, vec!["Cached".to_string()]);
        assert!(app.models.wifi.scanning);

        script.push(
            "wifi",
            "scanWifiNetworks",
            serde_json::json!([
                {"ssid": "Fresh", "signal": 70, "security": "", "inUse": false}
            ]),
        );
        script.push("wifi", "savedSsidList", serde_json::json!(["Fresh"]));
        app.tick(1_000);
        assert_eq!(app.models.wifi.networks[0].ssid, "Fresh");
        assert_eq!(app.models.wifi.saved, vec!["Fresh".to_string()]);
        assert!(!app.models.wifi.scanning);
        assert!(app.models.wifi.scanned);

        script.push(
            "wifi",
            "wifiStatus",
            serde_json::json!({"enabled": false, "connected": false, "signal": 0, "connectivity": "none"}),
        );
        app.tick(2_000);
        assert!(app.models.wifi.networks.is_empty());
        assert!(app.models.wifi.saved.is_empty());
        assert!(!app.models.wifi.scanned);
        let rows = app.live_menu_model().unwrap().rows;
        assert!(rows.iter().any(|row| matches!(
            &row.kind,
            crate::menu::RowKind::Info { text, .. } if text == "WiFi is off"
        )));
        let scans_before = script.calls_for("scanWifiNetworks");
        script.set(
            "wifiSnapshot",
            serde_json::json!({
                "status": {"enabled": false, "connected": false, "signal": 0, "connectivity": "none"},
                "networks": [],
                "saved": [],
                "scanning": false,
                "pendingAction": null
            }),
        );
        app.models.refresh_wifi_menu(&mut app.backend);
        assert_eq!(script.calls_for("scanWifiNetworks"), scans_before);
    }

    #[test]
    fn wifi_pending_actions_resolve_from_action_result_events() {
        let mut script = ScriptBackend::new();
        script.set(
            "wifiStatus",
            serde_json::json!({"enabled": true, "connected": false, "signal": 60, "connectivity": "full"}),
        );
        script.set(
            "connectWifi",
            serde_json::json!({"ok": true, "pending": true, "action": "connectWifi"}),
        );
        script.set(
            "disconnectWifi",
            serde_json::json!({"ok": true, "pending": true, "action": "disconnectWifi"}),
        );
        script.set("netState", serde_json::json!({"downRing": 0, "upRing": 0}));
        let mut app = app("wifi-pending");
        app.backend = script.backend(&[
            (
                "wifi",
                &[
                    "wifiStatus",
                    "connectWifi",
                    "disconnectWifi",
                    "wifiSnapshot",
                    "scanWifiNetworks",
                    "savedSsidList",
                ],
            ),
            ("network", &["netState"]),
        ]);
        hold_all_poll_deadlines(&mut app, 30_000);
        app.models.wifi.enabled = true;
        app.apply_menu_action(
            crate::menu::MenuAction::WifiClick {
                ssid: "Cafe".to_string(),
                security: "wpa".to_string(),
            },
            100,
        );
        assert_eq!(app.models.wifi.connecting.as_deref(), Some("Cafe"));
        assert_eq!(app.models.wifi.pending_action.as_deref(), Some("connect"));
        script.push(
            "wifi",
            "wifiActionResult",
            serde_json::json!({"ok": false, "error": "needs password", "action": "connect"}),
        );
        app.tick(1_000);
        assert!(app.models.wifi.connecting.is_none());
        assert!(app.models.wifi.pending_action.is_none());
        assert_eq!(app.models.wifi.password_for.as_deref(), Some("Cafe"));

        script.push(
            "wifi",
            "wifiStatus",
            serde_json::json!({"enabled": true, "connected": true, "signal": 80, "connectivity": "full"}),
        );
        app.tick(1_500);
        app.apply_menu_action(crate::menu::MenuAction::WifiDisconnect, 2_000);
        assert_eq!(
            app.models.wifi.pending_action.as_deref(),
            Some("disconnect")
        );
        script.push(
            "wifi",
            "wifiActionResult",
            serde_json::json!({"ok": false, "error": "busy", "action": "disconnect"}),
        );
        app.tick(3_000);
        assert!(app.models.wifi.connecting.is_none());
        assert!(app.models.wifi.pending_action.is_none());
        assert_eq!(app.models.wifi.menu_error.as_deref(), Some("busy"));
    }

    #[test]
    fn bluetooth_events_and_pending_actions_apply_before_poll_deadline() {
        let mut script = ScriptBackend::new();
        script.set(
            "bluetoothStatus",
            serde_json::json!({"enabled": true, "connected": false}),
        );
        script.set("adapterExists", serde_json::json!(true));
        script.set("adapterDiscovering", serde_json::json!(false));
        script.set("isBluetoothEnabled", serde_json::json!(true));
        script.set("bluetoothEnabledStore.get", serde_json::json!(true));
        script.set("listBluetoothDevices", serde_json::json!([]));
        script.set(
            "connectDevice",
            serde_json::json!({"ok": true, "pending": true, "action": "connectDevice"}),
        );
        script.set(
            "pairDevice",
            serde_json::json!({"ok": true, "pending": true, "action": "pairDevice"}),
        );
        script.set(
            "removeDevice",
            serde_json::json!({"ok": true, "pending": true, "action": "removeDevice"}),
        );
        let mut app = app("bt-events");
        app.backend = script.backend(&[(
            "bluetooth",
            &[
                "bluetoothStatus",
                "adapterExists",
                "adapterDiscovering",
                "isBluetoothEnabled",
                "bluetoothEnabledStore.get",
                "setBluetoothEnabled",
                "listBluetoothDevices",
                "connectDevice",
                "pairDevice",
                "removeDevice",
                "registerAgent",
                "unregisterAgent",
                "startDiscovery",
                "stopDiscovery",
            ],
        )]);
        hold_all_poll_deadlines(&mut app, 30_000);
        app.models.bluetooth.enabled = true;
        app.models.bluetooth.restore_settled = true;
        script.push(
            "bluetooth",
            "listBluetoothDevices",
            serde_json::json!([
                {"path": "/dev/1", "name": "Headset", "icon": "audio", "connected": false, "paired": true, "trusted": false},
                {"path": "/dev/2", "name": "Speaker", "icon": "audio", "connected": false, "paired": false, "trusted": false}
            ]),
        );
        script.push("bluetooth", "adapterDiscovering", serde_json::json!(true));
        app.tick(500);
        assert_eq!(app.models.bluetooth.devices.len(), 2);
        assert!(app.models.bluetooth.discovering);

        app.apply_menu_action(
            crate::menu::MenuAction::BtClick {
                path: "/dev/1".to_string(),
                connected: false,
                paired: true,
            },
            600,
        );
        assert_eq!(app.models.bluetooth.busy_path.as_deref(), Some("/dev/1"));
        assert_eq!(
            app.models.bluetooth.pending_action.as_deref(),
            Some("connectDevice")
        );
        script.push(
            "bluetooth",
            "bluetoothActionResult",
            serde_json::json!({"ok": true, "action": "connectDevice"}),
        );
        app.tick(1_000);
        assert!(app.models.bluetooth.busy_path.is_none());
        assert!(app.models.bluetooth.pending_action.is_none());

        app.apply_menu_action(
            crate::menu::MenuAction::BtClick {
                path: "/dev/2".to_string(),
                connected: false,
                paired: false,
            },
            1_100,
        );
        assert_eq!(
            app.models.bluetooth.pending_action.as_deref(),
            Some("pairDevice")
        );
        script.push(
            "bluetooth",
            "bluetoothActionResult",
            serde_json::json!({"ok": true, "action": "pairDevice"}),
        );
        app.tick(1_500);
        assert!(script.calls_for("connectDevice") >= 2);
        assert_eq!(
            app.models.bluetooth.pending_action.as_deref(),
            Some("connectDevice")
        );
        script.push(
            "bluetooth",
            "bluetoothActionResult",
            serde_json::json!({"ok": true, "action": "connectDevice"}),
        );
        app.tick(2_000);
        assert!(app.models.bluetooth.busy_path.is_none());
        assert!(app.models.bluetooth.pending_action.is_none());

        app.apply_menu_action(
            crate::menu::MenuAction::BtForget {
                path: "/dev/1".to_string(),
            },
            2_100,
        );
        script.push(
            "bluetooth",
            "bluetoothActionResult",
            serde_json::json!({"ok": false, "error": "remove denied", "action": "removeDevice"}),
        );
        app.tick(2_500);
        assert!(app.models.bluetooth.pending_action.is_none());
        assert_eq!(
            app.models.bluetooth.menu_error.as_deref(),
            Some("remove denied")
        );

        app.models.bluetooth.enabled = true;
        app.menus.open = Some(MenuKind::Bluetooth);
        app.prepare_menu(MenuKind::Bluetooth, 2_600);
        assert!(script.calls_for("registerAgent") >= 1);
        assert!(script.calls_for("startDiscovery") >= 1);
        app.close_menu(2_700);
        assert!(script.calls_for("unregisterAgent") >= 1);
        assert!(script.calls_for("stopDiscovery") >= 1);

        script.push("bluetooth", "adapterExists", serde_json::json!(false));
        app.tick(3_000);
        assert_eq!(app.models.bluetooth.adapter_exists, Some(false));
        assert!(!app.models.bluetooth.enabled);
        assert!(app.models.bluetooth.devices.is_empty());
        assert!(app.models.bluetooth.hidden);

        app.models.bluetooth.enabled = false;
        app.models.bluetooth.restore_settled = false;
        script.push("bluetooth", "adapterExists", serde_json::json!(true));
        app.tick(3_500);
        assert_eq!(app.models.bluetooth.adapter_exists, Some(true));
        assert!(app.models.bluetooth.restore_settled);
        assert!(script.calls_for("setBluetoothEnabled") >= 1);
    }

    #[test]
    fn bluetooth_toggle_keeps_pending_state_and_ignores_stale_status() {
        let mut script = ScriptBackend::new();
        script.set(
            "bluetoothStatus",
            serde_json::json!({"enabled": false, "connected": false}),
        );
        script.set("adapterExists", serde_json::json!(true));
        script.set("adapterDiscovering", serde_json::json!(false));
        script.set("isBluetoothEnabled", serde_json::json!(false));
        script.set("bluetoothEnabledStore.get", serde_json::json!(false));
        script.set("listBluetoothDevices", serde_json::json!([]));
        script.set(
            "setBluetoothEnabled",
            serde_json::json!({"ok": true, "pending": true, "action": "setEnabled"}),
        );
        let mut app = app("bt-toggle-bounce");
        app.backend = script.backend(&[(
            "bluetooth",
            &[
                "bluetoothStatus",
                "adapterExists",
                "adapterDiscovering",
                "isBluetoothEnabled",
                "bluetoothEnabledStore.get",
                "bluetoothEnabledStore.set",
                "setBluetoothEnabled",
                "listBluetoothDevices",
            ],
        )]);
        hold_all_poll_deadlines(&mut app, 30_000);
        app.models.bluetooth.enabled = false;
        app.models.bluetooth.hidden = true;
        app.models.bluetooth.restore_settled = true;

        // Off -> on: the immediate stale poll must not snap the applet back.
        app.run_step_action("bluetooth", 1, 100);
        assert_eq!(app.models.bluetooth.pending_toggle, Some(true));
        assert!(app.models.bluetooth.enabled);
        assert!(!app.models.bluetooth.hidden);
        assert_eq!(app.models.bluetooth.step.target, 1.0);

        script.push(
            "bluetooth",
            "bluetoothStatus",
            serde_json::json!({"enabled": false, "connected": false}),
        );
        app.tick(200);
        assert_eq!(app.models.bluetooth.pending_toggle, Some(true));
        assert!(app.models.bluetooth.enabled);
        assert_eq!(app.models.bluetooth.step.target, 1.0);
        let config = app.typed_config.clone();
        app.models
            .refresh_group(&mut app.backend, &config, "bluetooth", 250, None, None);
        assert!(app.models.bluetooth.enabled);
        assert_eq!(app.models.bluetooth.pending_toggle, Some(true));

        script.push(
            "bluetooth",
            "bluetoothActionResult",
            serde_json::json!({"ok": true, "action": "setEnabled", "enabled": true}),
        );
        app.tick(300);
        assert!(app.models.bluetooth.enabled);
        assert_eq!(app.models.bluetooth.pending_toggle, Some(true));
        script.push(
            "bluetooth",
            "bluetoothStatus",
            serde_json::json!({"enabled": false, "connected": false}),
        );
        app.tick(350);
        assert!(app.models.bluetooth.enabled);
        assert_eq!(app.models.bluetooth.pending_toggle, Some(true));
        script.push(
            "bluetooth",
            "bluetoothStatus",
            serde_json::json!({"enabled": true, "connected": false}),
        );
        app.tick(400);
        assert!(app.models.bluetooth.enabled);
        assert_eq!(app.models.bluetooth.pending_toggle, None);
        assert_eq!(app.models.bluetooth.pending_toggle_previous, None);

        // On -> off: stale true values must not snap the applet back either.
        script.set(
            "bluetoothStatus",
            serde_json::json!({"enabled": true, "connected": false}),
        );
        app.run_step_action("bluetooth", 0, 500);
        assert_eq!(app.models.bluetooth.pending_toggle, Some(false));
        assert!(!app.models.bluetooth.enabled);
        assert!(app.models.bluetooth.hidden);
        assert_eq!(app.models.bluetooth.step.target, 0.0);
        script.push(
            "bluetooth",
            "bluetoothStatus",
            serde_json::json!({"enabled": true, "connected": false}),
        );
        app.tick(550);
        assert_eq!(app.models.bluetooth.pending_toggle, Some(false));
        assert!(!app.models.bluetooth.enabled);
        script.push(
            "bluetooth",
            "bluetoothActionResult",
            serde_json::json!({"ok": true, "action": "setEnabled", "enabled": false}),
        );
        app.tick(600);
        assert!(!app.models.bluetooth.enabled);
        assert_eq!(app.models.bluetooth.pending_toggle, Some(false));
        script.push(
            "bluetooth",
            "bluetoothStatus",
            serde_json::json!({"enabled": false, "connected": false}),
        );
        app.tick(650);
        assert!(!app.models.bluetooth.enabled);
        assert_eq!(app.models.bluetooth.pending_toggle, None);
        script.set(
            "bluetoothStatus",
            serde_json::json!({"enabled": false, "connected": false}),
        );

        // Rapid repeat clicks keep the latest desired state and ignore the
        // earlier mutation result and status events.
        let before_repeat = script.calls_for("setBluetoothEnabled");
        app.run_step_action("bluetooth", 1, 700);
        assert_eq!(app.models.bluetooth.pending_toggle, Some(true));
        assert!(app.models.bluetooth.enabled);
        app.run_step_action("bluetooth", 0, 710);
        assert_eq!(app.models.bluetooth.pending_toggle, Some(false));
        assert!(!app.models.bluetooth.enabled);
        assert!(script.calls_for("setBluetoothEnabled") >= before_repeat + 2);
        script.push(
            "bluetooth",
            "bluetoothActionResult",
            serde_json::json!({"ok": true, "action": "setEnabled", "enabled": true}),
        );
        app.tick(750);
        assert_eq!(app.models.bluetooth.pending_toggle, Some(false));
        assert!(!app.models.bluetooth.enabled);
        script.push(
            "bluetooth",
            "bluetoothStatus",
            serde_json::json!({"enabled": true, "connected": false}),
        );
        app.tick(800);
        assert_eq!(app.models.bluetooth.pending_toggle, Some(false));
        assert!(!app.models.bluetooth.enabled);
        script.push(
            "bluetooth",
            "bluetoothActionResult",
            serde_json::json!({"ok": true, "action": "setEnabled", "enabled": false}),
        );
        app.tick(850);
        script.push(
            "bluetooth",
            "bluetoothStatus",
            serde_json::json!({"enabled": false, "connected": false}),
        );
        app.tick(900);
        assert_eq!(app.models.bluetooth.pending_toggle, None);
        assert!(!app.models.bluetooth.enabled);

        // A failed mutation rolls back to the real backend state and keeps
        // the existing error text.
        app.run_step_action("bluetooth", 1, 1000);
        assert_eq!(app.models.bluetooth.pending_toggle, Some(true));
        assert!(app.models.bluetooth.enabled);
        script.push(
            "bluetooth",
            "bluetoothActionResult",
            serde_json::json!({"ok": false, "error": "adapter busy", "action": "setEnabled", "enabled": true}),
        );
        app.tick(1050);
        assert_eq!(app.models.bluetooth.pending_toggle, None);
        assert!(!app.models.bluetooth.enabled);
        assert!(app.models.bluetooth.hidden);
        assert_eq!(
            app.models.bluetooth.menu_error.as_deref(),
            Some("adapter busy")
        );
    }

    #[test]
    fn battery_store_events_refresh_cap_before_poll_deadline() {
        let mut script = ScriptBackend::new();
        script.set(
            "batteryState",
            serde_json::json!({"percentage": 80.0, "wattage": -4.0, "status": "Discharging"}),
        );
        script.set("chargeThresholdStore.get", serde_json::json!(80));
        script.set("pluggedSinceStore.get", serde_json::json!(0));
        script.set("readFileAsync", serde_json::json!("80"));
        let mut app = app("battery-events");
        app.backend = script.backend(&[
            (
                "battery",
                &[
                    "batteryState",
                    "chargeThresholdStore.get",
                    "pluggedSinceStore.get",
                    "pluggedSinceStore.set",
                ],
            ),
            ("fs", &["readFileAsync", "writeFileAsync"]),
        ]);
        hold_all_poll_deadlines(&mut app, 30_000);
        script.set("chargeThresholdStore.get", serde_json::json!(70));
        script.set("readFileAsync", serde_json::json!("70"));
        script.push(
            "battery",
            "chargeThresholdStore.changed",
            serde_json::json!({"key": "chargeThreshold", "value": 70}),
        );
        let state_before = script.calls_for("batteryState");
        app.tick(1_000);
        assert!(script.calls_for("batteryState") > state_before);
        assert_eq!(app.models.battery.cap, Some(70.0));
        assert!(app.models.battery.cap_verified);

        script.set("pluggedSinceStore.get", serde_json::json!(1_234_567));
        script.push(
            "battery",
            "pluggedSinceStore.changed",
            serde_json::json!({"key": "pluggedSince", "value": 1_234_567}),
        );
        let state_before = script.calls_for("batteryState");
        app.tick(2_000);
        assert!(script.calls_for("batteryState") > state_before);
    }

    #[test]
    fn volume_brightness_mpris_tablet_and_workspace_events_skip_backend_polls() {
        let mut script = ScriptBackend::new();
        let mut app = app("readout-events");
        app.backend = script.backend(&[
            ("volume", &["volumeState", "setVolume"]),
            ("brightness", &["brightnessState", "setScreenBrightness"]),
            ("mpris", &["mprisState"]),
            ("tablet", &["onTabletChange"]),
            ("workspaces", &["onWorkspaceEvents"]),
        ]);
        hold_all_poll_deadlines(&mut app, 30_000);
        script.push(
            "volume",
            "volumeState",
            serde_json::json!({"available": true, "volume": 65, "muted": false, "kind": "speaker"}),
        );
        script.push(
            "brightness",
            "brightnessState",
            serde_json::json!({"screen": 42.0}),
        );
        script.push(
            "mpris",
            "mprisState",
            serde_json::json!({"event": [{
                "noPlayer": false,
                "playing": true,
                "player": "spotify",
                "title": "Track",
                "artist": "Artist",
                "positionUs": 0,
                "lengthUs": 1_000_000,
                "sampledAtUs": 0
            }]}),
        );
        script.push(
            "tablet",
            "onTabletChange",
            serde_json::json!({"event": [true]}),
        );
        script.push(
            "workspaces",
            "onWorkspaceEvents",
            serde_json::json!({"event": [7]}),
        );
        app.tick(1_000);
        assert_eq!(
            app.live.applet("volume").map(|applet| applet.reading),
            Some(65.0)
        );
        assert_eq!(
            app.live.applet("brightness").map(|applet| applet.reading),
            Some(42.0)
        );
        assert_eq!(app.models.media.title, "Track");
        assert!(app.models.media.playing);
        assert!(app.models.tablet);
        assert_eq!(app.models.workspaces.active, 7);
        assert!(script.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn screengrab_recording_event_and_start_failure_notice_apply_before_poll() {
        let mut script = ScriptBackend::new();
        script.set("resolveGeometry", serde_json::json!("0,0 10x10"));
        script.set(
            "renderCapturePath",
            serde_json::json!("/tmp/tinshell-fail.mp4"),
        );
        script.set("startRecording", serde_json::json!(false));
        script.set("isRecording", serde_json::json!(false));
        let mut app = app("capture-events");
        let fake = install_fake(&mut app);
        app.notify_command = std::path::PathBuf::from("capture-notify");
        app.config
            .set_live("screengrab.showDock", serde_json::json!(false));
        app.sync_config();
        app.backend = script.backend(&[
            (
                "screengrab",
                &[
                    "resolveGeometry",
                    "startRecording",
                    "isRecording",
                    "syncShowDock",
                ],
            ),
            ("screengrab-naming", &["renderCapturePath"]),
        ]);
        hold_all_poll_deadlines(&mut app, 30_000);
        assert!(matches!(
            app.run_capture("fullscreen", true, 0.0, false),
            CaptureOutcome::Pending { video: true, .. }
        ));
        app.tick(80);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            let logged = fake
                .calls()
                .into_iter()
                .filter(|call| call.program == "capture-notify")
                .map(|call| call.args.join(" "))
                .collect::<Vec<_>>();
            if logged.iter().any(|line| line.contains("Recording failed")) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "failure notice ran: {logged:?}"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!app.models.screengrab.recording);
        assert!(!app.capture_active);
        assert!(app.row.is_dock_visible());

        script.set("isRecording", serde_json::json!(true));
        script.push(
            "screengrab",
            "recordingState",
            serde_json::json!({"recording": true, "startUs": 12345}),
        );
        app.tick(1_000);
        assert!(app.models.screengrab.recording);
        assert!(app.models.screengrab.start_ms.is_some());
        assert!(!app.models.screengrab.hidden);
        assert!(app.models.screengrab.attention);

        script.push(
            "screengrab",
            "recordingState",
            serde_json::json!({"recording": false, "startUs": null}),
        );
        app.tick(2_000);
        assert!(!app.models.screengrab.recording);
        assert!(app.models.screengrab.start_ms.is_none());
        assert!(app.models.screengrab.hidden);

        script.calls.lock().unwrap().clear();
        app.config
            .set_live("screengrab.showDock", serde_json::json!(true));
        app.sync_config();
        assert!(
            script.calls.lock().unwrap().iter().any(|(member, arg)| {
                member == "syncShowDock" && arg == &serde_json::json!(true)
            })
        );
    }
}
