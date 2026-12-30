//! Dock app state and mount entry.
use crate::config::{
    APPLET_BATTERY, APPLET_BLUETOOTH, APPLET_BRIGHTNESS, APPLET_KEYBOARD, APPLET_LOCK_SESSION,
    APPLET_MEDIA, APPLET_OVERFLOW, APPLET_PERFORMANCE, APPLET_POWER, APPLET_SCREENGRAB,
    APPLET_VOLUME, APPLET_WIFI, APPLET_WORKSPACES,
};

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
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
use tinshell_applets::socket::{
    AppletsListener, AppletsServer, SocketWake, handle_frame_with_peer,
};
use tinshell_applets::{Applet, Backend, BackendUpdate};
use tinshell_ipc::applets::AppletEnvelope;
use tinshell_ui::{InputSource, Key as UiKey, Modifiers as UiModifiers};

use crate::applet_live::{
    ClockLaneState, ClockTransient, LiveCommitQueue, LiveModels, poll_interval_ms,
    poll_job_interval_ms,
};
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
use crate::live::{ElementFade, LiveState, growth_oh};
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
            MenuKind::Wifi => APPLET_WIFI,
            MenuKind::Bluetooth => APPLET_BLUETOOTH,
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

/// Startup reveal stage: wait for the first tick, then fade the overflow applet
/// in before playing the mode transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StartupPhase {
    Pending(crate::state::OverflowMode),
    Fade(crate::state::OverflowMode),
}

/// Shutdown stages: collapse to Hide view, then fade the whole dock out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ShutdownPhase {
    Closing,
    Collapse,
    Fade,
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
    pub overflow_move_glyph: ElementFade<bool>,
    pub(super) startup_phase: Option<StartupPhase>,
    pub(super) shutdown_phase: Option<ShutdownPhase>,
    pub(super) startup_checked: bool,
    pub(super) pending_move_request: Option<crate::state::OverflowMode>,
    pub(super) pending_move_entry: Option<crate::state::OverflowMode>,
    pub(super) move_return_mode: Option<crate::state::OverflowMode>,
    pub(super) suppress_move_return_transition: bool,
    pub(super) cursor_screen: Option<(f64, f64)>,
    pub(super) pending_cursor_route: bool,
    pub(super) interaction_blocked_prev: bool,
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
    pub pending_overflow_transition: Option<crate::state::OverflowMode>,
    pub notify_command: PathBuf,
    pub route_command: PathBuf,
    pub(crate) wl_copy_command: PathBuf,
    pub external: Arc<dyn ExternalRunner>,
    pub applets_server: Option<AppletsServer>,
    wake_notify: SocketWake,
    socket_user: String,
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
        let mut overflow_move_glyph = ElementFade::new();
        overflow_move_glyph.replace_state(false);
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
            overflow_move_glyph,
            startup_phase: None,
            shutdown_phase: None,
            startup_checked: false,
            pending_move_request: None,
            pending_move_entry: None,
            move_return_mode: None,
            suppress_move_return_transition: false,
            cursor_screen: None,
            pending_cursor_route: false,
            interaction_blocked_prev: false,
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
            pending_overflow_transition: None,
            notify_command: PathBuf::from("notify-send"),
            route_command: PathBuf::from("tinshell-route"),
            wl_copy_command: PathBuf::from("wl-copy"),
            external: Arc::new(SystemRunner),
            applets_server: None,
            wake_notify: Arc::new(Mutex::new(None)),
            socket_user: String::new(),
        };
        app.start_applets_socket();
        app.finish_mount();
        Ok(app)
    }
    fn finish_mount(&mut self) {
        self.models.external = Some(self.external.clone());
        // The inhibitor handle dies with the process, so re-apply the stored
        // intent before the first model refresh reads the live state.
        let _ = self.backend.call(APPLET_POWER, "restoreInhibitState", &[]);
        for key in [APPLET_VOLUME, APPLET_BRIGHTNESS] {
            self.refresh_applet_backend(key, 0);
            let interval = poll_interval_ms(&self.typed_config, key).ceil().max(1.0) as u64;
            self.backend_poll_deadlines
                .insert(key.to_string(), interval);
        }
        self.refresh_all_models(0);
        let _ = self.backend.call(
            APPLET_SCREENGRAB,
            "syncShowDock",
            &[Value::Bool(self.typed_config.screengrab.show_dock)],
        );
        let _ = self.backend.call("tablet", "startTabletWatchdog", &[]);
        self.schedule_all_polls(0);
        self.seed_clock_lanes();
        self.sync_model_visibility();
        self.pin_allocation_band(0.0);
        self.update_clock_dial(0.0);
        self.refresh_live_samples();
    }
    pub(super) fn maybe_start_startup_animation(&mut self) {
        if self.startup_checked || self.startup_phase.is_some() || self.selected_output.is_none() {
            return;
        }
        self.startup_checked = true;
        let target = self.state.overflow_mode_value();
        if !matches!(
            target,
            crate::state::OverflowMode::Auto | crate::state::OverflowMode::Show
        ) {
            return;
        }
        self.row
            .settle_to_mode_settled(crate::state::OverflowMode::Hide);
        self.startup_phase = Some(StartupPhase::Pending(target));
        self.scene_dirty = true;
        self.deadline_cache = Some(0);
        self.sync_applet_visibility();
    }
    pub(crate) fn advance_startup_animation(&mut self, now_ms: u64) {
        let Some(phase) = self.startup_phase else {
            return;
        };
        let now = now_ms as f64;
        match phase {
            StartupPhase::Pending(target) => {
                self.fade = Fade::fade_in(0.0, now, FADE_MS);
                self.startup_phase = Some(StartupPhase::Fade(target));
                self.scene_dirty = true;
                self.deadline_cache = Some(0);
            }
            StartupPhase::Fade(target) => {
                if !self.fade.is_done(now) {
                    return;
                }
                self.fade.settle(now);
                self.startup_phase = None;
                let from = self.row.mode();
                if !self.start_mode_transition_motion(from, target, now_ms) {
                    self.row.settle_to_mode_settled(target);
                }
                self.scene_dirty = true;
                self.deadline_cache = Some(0);
            }
        }
    }
    pub(super) fn cancel_startup_animation(&mut self) {
        self.startup_phase = None;
        self.startup_checked = true;
    }
    pub fn begin_shutdown(&mut self, now_ms: u64) {
        if self.shutdown_phase.is_some() || self.quit_requested {
            return;
        }
        let now = now_ms as f64;
        self.cancel_startup_animation();
        self.pending_move_request = None;
        self.pending_move_entry = None;
        self.pending_overflow_transition = None;
        self.pending_cursor_route = false;
        self.row.set_interaction_blocked(true);
        self.clear_input_for_transition(now);
        if self.menus.open.is_some() {
            self.close_menu(now_ms);
        }
        if self.panel_hub.is_open() {
            self.begin_close_open_panel(now);
        }
        self.close_overflow_panel(now);
        if self.row.is_move_mode() {
            self.move_pointer_down = false;
            self.move_drag_origin = None;
            self.move_last_press_ms = None;
            self.row.exit_move_mode();
            self.move_return_mode = None;
        }
        let easing = self.typed_config.timing.fade_easing;
        self.overflow_move_glyph.set_state(false, now, 0.0, easing);
        self.row.set_interaction_blocked(true);
        self.shutdown_phase = Some(ShutdownPhase::Closing);
        self.scene_dirty = true;
        self.deadline_cache = Some(0);
        self.sync_applet_visibility();
        self.refresh_live_samples();
        self.advance_shutdown(now_ms);
    }
    pub(crate) fn advance_shutdown(&mut self, now_ms: u64) {
        let Some(phase) = self.shutdown_phase else {
            return;
        };
        let now = now_ms as f64;
        match phase {
            ShutdownPhase::Closing => {
                self.row.set_interaction_blocked(true);
                let panels_ready = !self.overflow_panel_busy()
                    && !self.panel_hub.is_open()
                    && self.live.panel.name.is_none()
                    && self.live.closing_panels.is_empty()
                    && self.row.panel_open_set().is_empty()
                    && self.menus.active_kind().is_none()
                    && !self.row.is_overflow_transitioning();
                if !panels_ready {
                    return;
                }
                if self.row.is_revealed()
                    && !self.row.is_revealing()
                    && !self.row.is_animating()
                    && self.row.collapse(now)
                {
                    self.scene_dirty = true;
                    self.deadline_cache = Some(0);
                    self.router
                        .recompute_band(&self.row, &self.typed_config, now);
                    self.refresh_live_samples();
                    return;
                }
                if self.row.is_revealed()
                    || self.row.is_revealing()
                    || self.row.is_animating()
                    || self.row.is_overflow_transitioning()
                {
                    return;
                }
                let mode = self.row.mode();
                if mode != crate::state::OverflowMode::Hide
                    && self.start_mode_transition_motion(
                        mode,
                        crate::state::OverflowMode::Hide,
                        now_ms,
                    )
                {
                    self.row.set_interaction_blocked(true);
                    self.shutdown_phase = Some(ShutdownPhase::Collapse);
                } else {
                    if mode != crate::state::OverflowMode::Hide {
                        self.row
                            .settle_to_mode_settled(crate::state::OverflowMode::Hide);
                        self.row.set_interaction_blocked(true);
                    }
                    self.fade_out(now);
                    self.shutdown_phase = Some(ShutdownPhase::Fade);
                }
                self.scene_dirty = true;
                self.deadline_cache = Some(0);
            }
            ShutdownPhase::Collapse => {
                self.row.set_interaction_blocked(true);
                if !self.row.is_overflow_transitioning() && !self.row.is_animating() {
                    self.fade_out(now);
                    self.shutdown_phase = Some(ShutdownPhase::Fade);
                    self.scene_dirty = true;
                    self.deadline_cache = Some(0);
                }
            }
            ShutdownPhase::Fade => {
                self.row.set_interaction_blocked(true);
                if self.fade.is_done(now) {
                    self.fade.settle(now);
                    self.shutdown_phase = None;
                    self.quit_requested = true;
                    self.scene_dirty = true;
                    self.deadline_cache = Some(0);
                }
            }
        }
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
    /// Queue an overflow mode transition. Persist the target
    /// immediately; while the overflow panel or reveal fan is still open, leave
    /// the dock interactive so the normal close path can settle before motion.
    pub(super) fn begin_overflow_transition_request(
        &mut self,
        mode: crate::state::OverflowMode,
        now_ms: u64,
    ) {
        self.state.set_overflow_mode_value(mode);
        if self.row.is_overflow_transitioning() || self.pending_overflow_transition.is_some() {
            return;
        }
        if !self.dock_interaction_idle() {
            self.pending_overflow_transition = Some(mode);
            self.scene_dirty = true;
            self.deadline_cache = Some(0);
            return;
        }
        self.start_overflow_transition_motion(mode, now_ms);
    }
    /// Start the transition motion and interaction block once the overflow
    /// applet is closed and settled.
    pub(super) fn start_overflow_transition_motion(
        &mut self,
        mode: crate::state::OverflowMode,
        now_ms: u64,
    ) -> bool {
        let from = self.row.mode();
        self.start_mode_transition_motion(from, mode, now_ms)
    }
    pub(super) fn start_mode_transition_motion(
        &mut self,
        from: crate::state::OverflowMode,
        mode: crate::state::OverflowMode,
        now_ms: u64,
    ) -> bool {
        let now = now_ms as f64;
        self.pending_overflow_transition = None;
        let started = self.row.begin_overflow_transition_from(from, mode, now);
        let running = started || self.row.is_overflow_transitioning();
        if running {
            self.row.set_interaction_blocked(true);
            self.clear_input_for_transition(now);
            if self.menus.open.is_some() {
                self.close_menu(now_ms);
            }
        } else {
            self.row.set_interaction_blocked(false);
        }
        if let Some((start, end)) = self.row.target_band(self.typed_config.layout.icon_size) {
            self.router.provision_band(start, end, now);
        }
        if self.row.is_animating() {
            self.router
                .recompute_band(&self.row, &self.typed_config, now);
        } else {
            let _ = self.router.settle_band(&self.row, &self.typed_config, now);
        }
        self.scene_dirty = true;
        self.deadline_cache = Some(0);
        self.sync_applet_visibility();
        self.refresh_live_samples();
        running
    }
    pub(super) fn overflow_panel_busy(&self) -> bool {
        self.live.panel_open(APPLET_OVERFLOW)
            || self.live.is_closing(APPLET_OVERFLOW)
            || self.row.is_overflow_panel_open()
    }
    fn dock_ready_for_move(&self) -> bool {
        !self.overflow_panel_busy()
            && !self.row.is_revealed()
            && !self.row.is_revealing()
            && !self.panel_hub.is_open()
            && self.live.panel.name.is_none()
            && self.live.closing_panels.is_empty()
            && self.row.panel_open_set().is_empty()
            && self.menus.active_kind().is_none()
            && self.models.pointer_drag.is_none()
            && !self.panel_auto_close.touch_held()
            && !self.move_pointer_down
            && !self.row.is_animating()
            && !self.row.is_overflow_transitioning()
    }
    /// True once no applet panel is opening, open or closing, no menu is
    /// visible, and the pointer or touch is not interacting with the dock.
    pub(super) fn dock_interaction_idle(&self) -> bool {
        !self.overflow_panel_busy()
            && !self.row.is_revealed()
            && !self.row.is_revealing()
            && !self.panel_hub.is_open()
            && self.live.panel.name.is_none()
            && self.live.closing_panels.is_empty()
            && self.row.panel_open_set().is_empty()
            && self.menus.active_kind().is_none()
            && self.menus.text_drag.is_none()
            && self.models.pointer_drag.is_none()
            && self.router.hover_target.is_none()
            && self.router.last_pointer.is_none()
            && self.router.enter_open.is_none()
            && self.router.pending_open.is_none()
            && self.row.cursor_inside().is_empty()
            && self.touch_holds.is_empty()
            && !self.panel_auto_close.touch_held()
            && !self.move_pointer_down
            && self.move_drag_origin.is_none()
            && !self.row.is_move_mode()
    }
    pub(super) fn route_current_cursor(&mut self, now_ms: u64) {
        if self.row.is_move_mode() || self.row.blocks_interaction() {
            return;
        }
        let Some((sx, sy)) = self.cursor_screen else {
            return;
        };
        let Some((ox, oy)) = self.pill_layer_origin() else {
            return;
        };
        let now = now_ms as f64;
        let events = self.router.route_motion(
            &self.row,
            &self.typed_config,
            sx - ox,
            sy - oy,
            InputSource::Pointer,
            now,
        );
        self.apply_route_events(events, now);
    }
    pub(super) fn sync_interaction_resume(&mut self, now_ms: u64) {
        if self.shutdown_phase.is_some() || self.quit_requested {
            self.pending_cursor_route = false;
            return;
        }
        let blocked = self.row.blocks_interaction();
        if self.interaction_blocked_prev && !blocked {
            self.pending_cursor_route = true;
        }
        self.interaction_blocked_prev = blocked;
        if self.row.is_move_mode() {
            self.pending_cursor_route = false;
            return;
        }
        if blocked || !self.pending_cursor_route {
            return;
        }
        self.pending_cursor_route = false;
        self.route_current_cursor(now_ms);
    }
    pub(super) fn clear_input_for_transition(&mut self, now: f64) {
        self.clear_hover_state(now);
        self.router.cancel_enter_open();
        self.router.forget_pointer();
        self.router.clear_touch_press();
        self.touch_holds.clear();
        self.panel_auto_close.set_touch_held(false, now);
        self.panel_auto_close
            .set_panel_state(false, crate::input::PanelOrigin::Pointer, now);
        self.models.pointer_drag = None;
        self.move_pointer_down = false;
        self.move_drag_origin = None;
        self.move_last_press_ms = None;
        self.clock.panel_toggled = false;
        self.clock.cursor_in_overflow = false;
    }
    /// Clear input state and close any open menu when a visibility
    /// transition starts blocking the dock.
    pub(super) fn lock_input_for_visibility_transition(
        &mut self,
        was_transitioning: bool,
        now: f64,
    ) {
        if was_transitioning || !self.row.is_overflow_transitioning() {
            return;
        }
        self.clear_input_for_transition(now);
        if self.menus.open.is_some() {
            self.close_menu(self.host_now_ms);
        }
    }
    pub(super) fn interrupt_overflow_transition(&mut self, now: f64) {
        let target = self
            .pending_overflow_transition
            .or_else(|| self.row.overflow_transition_target())
            .unwrap_or(self.row.mode());
        self.pending_overflow_transition = None;
        if self.live.panel_open(APPLET_OVERFLOW) || self.row.is_overflow_panel_open() {
            if self.panel_hub.current() == Some(APPLET_OVERFLOW) {
                self.panel_hub.close_open_panel();
            }
            let config = self.typed_config.clone();
            self.live.clear_panel(APPLET_OVERFLOW, now, &config);
            self.finalize_overflow_close(now);
        }
        self.row.settle_to_mode_settled(target);
        self.scene_dirty = true;
        self.deadline_cache = Some(0);
        self.sync_applet_visibility();
        self.refresh_live_samples();
    }
    pub(super) fn advance_pending_move_request(&mut self, now_ms: u64) {
        let Some(return_mode) = self.pending_move_request else {
            return;
        };
        if self.row.is_move_mode() {
            self.pending_move_request = None;
            return;
        }
        let now = now_ms as f64;
        if !self.overflow_panel_busy()
            && !self.panel_hub.is_open()
            && self.live.panel.name.is_none()
            && self.live.closing_panels.is_empty()
            && self.row.panel_open_set().is_empty()
            && !self.row.is_overflow_transitioning()
            && self.menus.active_kind().is_none()
            && self.row.is_revealed()
            && !self.row.is_revealing()
            && self.row.collapse(now)
        {
            self.scene_dirty = true;
            self.deadline_cache = Some(0);
            self.router
                .recompute_band(&self.row, &self.typed_config, now);
            self.refresh_live_samples();
        }
        if !self.dock_ready_for_move() {
            return;
        }
        self.pending_move_request = None;
        let return_mode = self
            .pending_overflow_transition
            .take()
            .unwrap_or(return_mode);
        self.start_move_mode_transition(now_ms, return_mode);
    }
    pub(super) fn advance_pending_move_entry(&mut self, now_ms: u64) {
        let Some(return_mode) = self.pending_move_entry else {
            return;
        };
        if self.row.is_overflow_transitioning() {
            return;
        }
        self.pending_move_entry = None;
        self.enter_move_mode_now(now_ms, return_mode);
    }
    pub(super) fn advance_pending_overflow_transition(&mut self, now: f64) {
        if self.pending_move_request.is_some() || self.pending_move_entry.is_some() {
            return;
        }
        let Some(target) = self.pending_overflow_transition else {
            return;
        };
        if self.row.is_overflow_transitioning()
            || self.state.overflow_mode_value() != target
            || self.row.mode() == target
        {
            self.pending_overflow_transition = None;
            return;
        }
        if !self.dock_interaction_idle() {
            return;
        }
        self.start_overflow_transition_motion(target, now.max(0.0).round() as u64);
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
        if self.pending_overflow_transition.is_some() || self.row.is_overflow_transitioning() {
            self.interrupt_overflow_transition(self.host_now_ms as f64);
        }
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
            APPLET_SCREENGRAB,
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
            APPLET_PERFORMANCE | "performance.profile" => APPLET_PERFORMANCE,
            APPLET_BATTERY | "battery.cap" => APPLET_BATTERY,
            APPLET_WIFI | "wifi.net" => APPLET_WIFI,
            APPLET_BLUETOOTH | "bluetooth.net" => APPLET_BLUETOOTH,
            APPLET_SCREENGRAB => APPLET_SCREENGRAB,
            APPLET_MEDIA => APPLET_MEDIA,
            APPLET_WORKSPACES => APPLET_WORKSPACES,
            APPLET_POWER => APPLET_POWER,
            APPLET_KEYBOARD => APPLET_KEYBOARD,
            APPLET_LOCK_SESSION => APPLET_LOCK_SESSION,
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
                APPLET_VOLUME | APPLET_BRIGHTNESS => self.refresh_applet_backend(&key, now_ms),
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
        if let Ok(mut slot) = self.wake_notify.lock() {
            *slot = Some(Arc::clone(&notify));
        }
        self.backend.attach_wake_notifier(notify);
    }
    /// Bind the shared session applets socket when the runtime directory
    /// permits it. Missing or busy paths leave the dock running without the
    /// socket; the greeter reports media unavailable in that case.
    pub fn start_applets_socket(&mut self) {
        if self.applets_server.is_some() {
            return;
        }
        let Ok(listener) = AppletsListener::bind_for_paths(&self.env.paths) else {
            return;
        };
        let user = std::env::var("USER").unwrap_or_else(|_| "session".to_string());
        self.socket_user = user.clone();
        self.applets_server = Some(AppletsServer::spawn(
            listener,
            user,
            Arc::clone(&self.wake_notify),
        ));
    }
    /// Serve queued session applets socket requests on the owning thread.
    pub fn poll_applets_socket(&mut self) -> bool {
        let Some(server) = self.applets_server.as_ref() else {
            return false;
        };
        let owner_uid = server.owner_uid();
        let requests = server.drain();
        if requests.is_empty() {
            return false;
        }
        let user = self.socket_user.clone();
        for request in requests {
            let reply = handle_frame_with_peer(
                &mut self.backend,
                request.frame,
                user.clone(),
                request.peer_uid,
                owner_uid,
            );
            let _ = request.reply.send(reply);
        }
        true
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
            APPLET_VOLUME,
            APPLET_BRIGHTNESS,
            APPLET_PERFORMANCE,
            "performance.profile",
            APPLET_BATTERY,
            "battery.cap",
            APPLET_WORKSPACES,
            APPLET_MEDIA,
            APPLET_WIFI,
            "wifi.net",
            APPLET_BLUETOOTH,
            "bluetooth.net",
            APPLET_SCREENGRAB,
            APPLET_POWER,
            APPLET_KEYBOARD,
            APPLET_LOCK_SESSION,
            "tablet",
        ] {
            let interval = poll_job_interval_ms(&self.typed_config, key)
                .ceil()
                .max(1.0) as u64;
            self.backend_poll_deadlines
                .insert(key.to_string(), now_ms.saturating_add(interval));
        }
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
    /// Rebuild the row model at the persisted placement and overflow mode.
    pub fn rebuild_row(&mut self) {
        self.pending_overflow_transition = None;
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
        row.inherit_visibility_from(&self.row);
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
        if self.pending_overflow_transition.is_some() || self.row.is_overflow_transitioning() {
            self.interrupt_overflow_transition(self.host_now_ms as f64);
        }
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
        let now = self.host_now_ms as f64;
        self.cancel_startup_animation();
        self.pending_move_request = None;
        if self.pending_overflow_transition.is_some() || self.row.is_overflow_transitioning() {
            self.interrupt_overflow_transition(now);
        }
        self.pending_move_request = None;
        self.pending_move_entry = None;
        let exited_move = self.row.is_move_mode();
        if exited_move {
            self.suppress_move_return_transition = true;
            self.cancel_move_mode(self.host_now_ms);
            self.suppress_move_return_transition = false;
        }
        self.row.set_mode(mode, now);
        self.row.settle_animations();
        self.state.set_overflow_mode_value(mode);
        self.sync_applet_visibility();
        let _ = self.router.settle_band(&self.row, &self.typed_config, now);
        if exited_move || matches!(mode, crate::state::OverflowMode::Show) {
            self.scene_dirty = true;
            self.deadline_cache = Some(0);
            self.refresh_live_samples();
        }
    }
    /// Apply an overflow mode change with the animated transition.
    pub fn apply_overflow_mode_at(&mut self, mode: crate::state::OverflowMode, now_ms: u64) {
        let now = now_ms as f64;
        self.cancel_startup_animation();
        self.pending_move_request = None;
        if self.row.is_overflow_transitioning() {
            let target = self
                .row
                .overflow_transition_target()
                .unwrap_or(self.row.mode());
            if mode == target {
                self.state.set_overflow_mode_value(mode);
                return;
            }
            self.interrupt_overflow_transition(now);
            if self.row.mode() == mode {
                self.state.set_overflow_mode_value(mode);
                let _ = self.router.settle_band(&self.row, &self.typed_config, now);
                return;
            }
        } else if let Some(pending) = self.pending_overflow_transition {
            if mode == pending {
                self.state.set_overflow_mode_value(mode);
                return;
            }
            self.pending_overflow_transition = None;
            self.scene_dirty = true;
            self.deadline_cache = Some(0);
        }
        self.pending_move_request = None;
        self.pending_move_entry = None;
        let exited_move = self.row.is_move_mode();
        if exited_move {
            self.suppress_move_return_transition = true;
            self.cancel_move_mode(now_ms);
            self.suppress_move_return_transition = false;
        }
        if !self.row.is_move_mode()
            && crate::row::is_overflow_transition_pair(self.row.mode(), mode)
        {
            self.begin_overflow_transition_request(mode, now_ms);
            return;
        }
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

impl ConfigApp for DockApp {
    fn config_store(&self) -> &ConfigStore {
        &self.config
    }

    fn config_store_mut(&mut self) -> &mut ConfigStore {
        &mut self.config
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

mod backend;
mod capture;
mod menu;
mod scene;

#[cfg(test)]
pub(crate) use scene::MENU_CLOSED_FINGERPRINT;

#[cfg(test)]
mod tests;
