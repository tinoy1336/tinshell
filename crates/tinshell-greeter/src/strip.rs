//! Greeter applet strip adapter over the shared dock applet engine.
//!
//! The greeter keeps only its permission/session adapter here: the backend
//! domains bound for the greeter user, the mounted applet subset and the
//! bottom-centre strip placement. Rendering, live models, visibility, panel
//! animation, pointer drags and step actions all come from `tinshell-dock`.

use std::sync::Arc;

use tinshell_app::{AppEnv, PointerKind, TouchPhase};
use tinshell_applets::Backend;
use tinshell_applets::domains::battery::BatteryDomain;
use tinshell_applets::domains::brightness::ScopedBrightnessDomain;
use tinshell_applets::domains::cpu::CpuDomain;
use tinshell_applets::domains::fs::ScopedFsDomain;
use tinshell_applets::domains::power::{LogindPowerProvider, PowerDomain};
use tinshell_applets::domains::power_profile::PowerProfileDomain;
use tinshell_applets::domains::power_supply_events::PowerSupplyEventsDomain;
use tinshell_applets::domains::system::SystemDomain;
use tinshell_applets::domains::tlp::TlpDomain;
use tinshell_applets::domains::volume::ScopedVolumeDomain;
use tinshell_applets::remote::RemoteDomain;
use tinshell_dock::applet_engine::AppletEngine;
use tinshell_dock::config::DockConfig;
use tinshell_dock::runner::SystemRunner;

use crate::mode::RunMode;

/// Applets the greeter strip can host (the AGS v1 greeter subset).
pub const MOUNTED_APPLETS: &[&str] = &[
    "battery",
    "brightness",
    "media",
    "performance",
    "power",
    "volume",
];

/// Default greeter strip applet order when the greeter config omits it.
pub const DEFAULT_GREETER_APPLETS: &[&str] = &[
    "battery",
    "performance",
    "media",
    "volume",
    "brightness",
    "power",
];

/// MPRIS members available over the session applets socket.
const MPRIS_MEMBERS: &[&str] = &["mprisState", "playPause", "next", "previous"];
/// Media-window member available over the session applets socket.
const MEDIA_WINDOW_MEMBERS: &[&str] = &["findMediaWindow"];

/// Build the greeter's permission-scoped backend. Only domains valid for the
/// greeter's process are registered; applets whose domains are absent drop out
/// before the engine sees them.
pub fn greeter_backend(env: &AppEnv, mode: RunMode) -> Backend {
    let paths = &env.paths;
    let mut backend = Backend::empty();
    backend.register_domain(Box::new(BatteryDomain));
    backend.register_domain(Box::new(ScopedBrightnessDomain::system_logind()));
    backend.register_domain(Box::new(CpuDomain::default()));
    backend.register_domain(Box::new(SystemDomain));
    backend.register_domain(Box::new(PowerProfileDomain));
    backend.register_domain(Box::new(TlpDomain::default()));
    backend.register_domain(Box::new(PowerSupplyEventsDomain));
    // Lock and preview run as the session user, so the user's audio server
    // answers; login runs as the greeter user with no session audio.
    backend.register_domain(Box::new(ScopedVolumeDomain::new(mode != RunMode::Login)));
    // The greeter never crosses the owner's HOME boundary.
    backend.register_domain(Box::new(ScopedFsDomain::new(false)));
    backend.register_domain(Box::new(PowerDomain::with_provider(
        Box::new(LogindPowerProvider),
        paths.state_file("power", "state.json"),
    )));
    backend.register_domain(Box::new(RemoteDomain::new(
        "mpris",
        MPRIS_MEMBERS,
        paths.applets_socket.clone(),
    )));
    backend.register_domain(Box::new(RemoteDomain::new(
        "media-window",
        MEDIA_WINDOW_MEMBERS,
        paths.applets_socket.clone(),
    )));
    backend
}

/// Filter configured greeter applets to the mounted greeter subset, keeping
/// the configured order. Unknown names are skipped.
pub fn greeter_applets(configured: &[String]) -> Vec<String> {
    let source: Vec<&str> = if configured.is_empty() {
        DEFAULT_GREETER_APPLETS.to_vec()
    } else {
        configured.iter().map(String::as_str).collect()
    };
    source
        .into_iter()
        .filter(|name| MOUNTED_APPLETS.contains(name))
        .map(str::to_string)
        .collect()
}

/// One greeter strip: shared engine plus the greeter's permission adapter.
pub struct StripHost {
    pub engine: AppletEngine,
    pub applets: Vec<String>,
    margin_bottom: f64,
}

impl StripHost {
    /// Build the strip from the dock config view and greeter applet settings.
    pub fn new(
        env: &AppEnv,
        mode: RunMode,
        dock_config: DockConfig,
        configured_applets: &[String],
        margin_bottom: f64,
        screen_size: (f64, f64),
    ) -> Self {
        let applets = greeter_applets(configured_applets);
        let backend = greeter_backend(env, mode);
        let mut config = dock_config;
        config.layout.margin_bottom = margin_bottom.max(0.0);
        let mut engine = AppletEngine::new_with_applets(
            config,
            Some(applets.clone()),
            "bottom-middle",
            screen_size,
            backend,
            Arc::new(SystemRunner),
            env.paths.home.clone(),
        );
        // The greeter polls the session MPRIS proxy at 1 s so media changes
        // appear without waiting for the dock's long poll interval.
        engine.media_poll_floor_ms = 1_000;
        Self {
            engine,
            applets,
            margin_bottom: margin_bottom.max(0.0),
        }
    }

    pub fn margin_bottom(&self) -> f64 {
        self.margin_bottom
    }

    /// Re-read the dock config and update the shared engine.
    pub fn set_config(&mut self, dock_config: DockConfig, now_ms: u64) {
        let mut config = dock_config;
        config.layout.margin_bottom = self.margin_bottom;
        self.engine.set_config(config, now_ms);
    }

    pub fn set_screen_size(&mut self, width: f64, height: f64, now_ms: u64) {
        self.engine.set_screen_size(width, height, now_ms);
    }

    pub fn tick(&mut self, now_ms: u64) -> bool {
        let changed = self.engine.tick(now_ms);
        self.engine.sync_visibility();
        changed
    }

    pub fn poll(&mut self, now_ms: u64) -> bool {
        let changed = self.engine.poll(now_ms);
        self.engine.sync_visibility();
        changed
    }

    pub fn next_deadline_ms(&self) -> Option<u64> {
        self.engine.next_deadline_ms()
    }

    pub fn now_ms(&self) -> u64 {
        self.engine.host_now_ms()
    }

    pub fn visible_names(&self) -> Vec<String> {
        self.engine.visible_names()
    }

    pub fn panel_name(&self) -> Option<&str> {
        self.engine.panel_name()
    }

    /// True when the session media transport has a player reading.
    pub fn transport_up(&self) -> bool {
        self.engine.row.applets().iter().any(|key| key == "media")
            && !self.engine.models.media.no_player
    }

    pub fn last_error(&self) -> Option<&str> {
        self.engine.last_action_error.as_deref()
    }

    pub fn pointer_enter(&mut self, x: f64, y: f64, now_ms: u64) -> bool {
        self.engine.pointer_enter(x, y, now_ms)
    }

    pub fn pointer_move(&mut self, x: f64, y: f64, now_ms: u64) -> bool {
        self.engine.pointer_move(x, y, now_ms)
    }

    pub fn pointer_press(&mut self, x: f64, y: f64, from_touch: bool, now_ms: u64) -> bool {
        self.engine.pointer_press(x, y, from_touch, now_ms)
    }

    pub fn pointer_release(&mut self, x: f64, y: f64, now_ms: u64) -> bool {
        self.engine.pointer_release(x, y, now_ms)
    }

    pub fn pointer_leave(&mut self, now_ms: u64) {
        self.engine.pointer_leave(now_ms);
    }

    pub fn pointer_cancel(&mut self, now_ms: u64) {
        self.engine.pointer_cancel(now_ms as f64);
    }
}

#[allow(dead_code)]
fn _pointer_markers(_kind: &PointerKind, _phase: &TouchPhase) {}
