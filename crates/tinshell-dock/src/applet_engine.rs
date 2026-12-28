//! Headless applet strip engine shared by the dock and greeter.
//!
//! Owns the same row model, live applets, live models, samples, panel state,
//! pointer drag handling and step actions as the dock pill. The greeter builds
//! one over a permission-scoped backend and renders it with the shared dock
//! scene painter; host adapters only supply the backend, placement and clock.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use serde_json::Value;
use tinshell_applets::domains::brightness::brightness_screen_from_json;
use tinshell_applets::domains::volume::{VolumeState, no_sink_state};
use tinshell_applets::{Backend, BackendUpdate};
use tinshell_ipc::applets::AppletEnvelope;

use crate::applet_live::{
    LiveCommitQueue, LiveModels, PanelPointer, StepAction, apply_media_update_value,
    execute_step_action_result, poll_job_interval_ms,
};
use crate::clock::ClockState;
use crate::config::{
    APPLET_BATTERY, APPLET_BLUETOOTH, APPLET_BRIGHTNESS, APPLET_KEYBOARD, APPLET_LOCK_SESSION,
    APPLET_MEDIA, APPLET_PERFORMANCE, APPLET_POWER, APPLET_SCREENGRAB, APPLET_VOLUME, APPLET_WIFI,
    APPLET_WORKSPACES, DockConfig,
};
use crate::input::{PanelAutoClose, PanelHub, PanelOrigin, SurfaceRouter};
use crate::layout::Axis;
use crate::live::{LiveApplet, LiveState, ReadingUpdate};
use crate::region::CaptureAxes;
use crate::render::{AppletSample, DockScene, LiveVisual};
use crate::row::DockRow;
use crate::runner::ExternalRunner;

/// Minimum domains each applet module reads through the backend. An applet is
/// offered by the shared engine only when its required domains are present in
/// the host's permission scope.
pub fn applet_domains(key: &str) -> &'static [&'static str] {
    match key {
        APPLET_PERFORMANCE => &["cpu"],
        APPLET_BATTERY => &["battery"],
        APPLET_MEDIA => &["mpris"],
        APPLET_VOLUME => &["volume"],
        APPLET_BRIGHTNESS => &["brightness"],
        APPLET_POWER => &["power"],
        APPLET_WIFI => &["wifi"],
        APPLET_BLUETOOTH => &["bluetooth"],
        APPLET_WORKSPACES => &["workspaces"],
        APPLET_KEYBOARD => &["keyboard"],
        APPLET_LOCK_SESSION => &["power", "notifications"],
        APPLET_SCREENGRAB => &["screengrab"],
        _ => &[],
    }
}

/// Configured applet keys that the backend scope can actually serve, in order.
pub fn supported_applets_for(applets: &[String], backend: &Backend) -> Vec<String> {
    applets
        .iter()
        .filter(|key| tinshell_applets::from_key(key).is_some())
        .filter(|key| {
            let domains = applet_domains(key);
            !domains.is_empty() && domains.iter().all(|domain| backend.has_domain(domain))
        })
        .cloned()
        .collect()
}

/// Configured applet keys that the backend scope can actually serve, in dock
/// config order.
pub fn supported_applets(config: &DockConfig, backend: &Backend) -> Vec<String> {
    supported_applets_for(&config.applets, backend)
}

/// Apply one volume reading to the shared live state.
pub fn apply_volume_reading(
    live: &mut LiveState,
    live_commits: &mut LiveCommitQueue,
    state: &VolumeState,
    now_ms: f64,
    config: &DockConfig,
) -> bool {
    if !live_commits.accept_reading(APPLET_VOLUME, state.volume, now_ms.max(0.0) as u64) {
        return false;
    }
    let panel_open = live.panel_open(APPLET_VOLUME);
    let panel_closing = live.is_closing(APPLET_VOLUME);
    match live.applet_mut(APPLET_VOLUME) {
        Some(applet) => applet.apply_reading(&ReadingUpdate {
            reading: state.volume,
            muted: state.muted,
            available: state.available,
            kind: state.kind.as_str(),
            now_ms,
            config,
            panel_open,
            panel_closing,
        }),
        None => {
            let mut applet = LiveApplet::from_volume(state, now_ms, config);
            if panel_open {
                applet.apply_reading(&ReadingUpdate {
                    reading: state.volume,
                    muted: state.muted,
                    available: state.available,
                    kind: state.kind.as_str(),
                    now_ms,
                    config,
                    panel_open,
                    panel_closing,
                });
            }
            live.applets.insert(APPLET_VOLUME.to_string(), applet);
        }
    }
    true
}

/// Apply one brightness reading to the shared live state.
pub fn apply_brightness_reading(
    live: &mut LiveState,
    live_commits: &mut LiveCommitQueue,
    screen: f64,
    now_ms: f64,
    config: &DockConfig,
) -> bool {
    if !live_commits.accept_reading(APPLET_BRIGHTNESS, screen, now_ms.max(0.0) as u64) {
        return false;
    }
    let panel_open = live.panel_open(APPLET_BRIGHTNESS);
    let panel_closing = live.is_closing(APPLET_BRIGHTNESS);
    match live.applet_mut(APPLET_BRIGHTNESS) {
        Some(applet) => applet.apply_reading(&ReadingUpdate {
            reading: screen,
            muted: false,
            available: true,
            kind: "",
            now_ms,
            config,
            panel_open,
            panel_closing,
        }),
        None => {
            let applet = LiveApplet::from_brightness(screen, now_ms, config);
            live.applets.insert(APPLET_BRIGHTNESS.to_string(), applet);
        }
    }
    true
}

/// Build the render samples for every row applet from one live frame. The dock
/// adds its overflow sample on top; the greeter uses the same entries directly.
pub fn collect_live_samples(
    row: &DockRow,
    live: &LiveState,
    models: &LiveModels,
    config: &DockConfig,
    now_ms: f64,
) -> Vec<(String, AppletSample)> {
    let geometry = row.geometry();
    let panel_growth_for = |key: &str| {
        let row_open = row.entry(key).is_some_and(|entry| entry.panel_open);
        if row_open {
            live.panel_growth(key)
        } else {
            None
        }
    };
    let mut fresh = Vec::with_capacity(live.applets.len() + row.applets().len());
    for (key, applet) in &live.applets {
        let panel_growth = panel_growth_for(key.as_str());
        let panel_open = panel_growth.is_some();
        let growth = panel_growth.unwrap_or(0.0);
        let oh = crate::live::growth_oh(config, growth);
        let sample = applet.sample(panel_open, growth, oh, config, geometry);
        fresh.push((key.clone(), AppletSample::live(sample)));
    }
    for key in row.applets() {
        let panel_growth = panel_growth_for(key.as_str());
        let panel_open = panel_growth.is_some();
        let growth = panel_growth.unwrap_or(0.0);
        let sample = match key.as_str() {
            APPLET_VOLUME | APPLET_BRIGHTNESS => None,
            APPLET_BATTERY => {
                let mut sample = models.battery_sample(config, geometry, panel_open);
                if panel_open {
                    sample.growth = growth;
                    sample.ring_fill = crate::live::ring_fill_for(
                        config,
                        geometry,
                        crate::live::growth_oh(config, growth),
                        sample.value,
                    );
                }
                Some(AppletSample::visual(LiveVisual::Battery(sample)))
            }
            APPLET_WORKSPACES => {
                let mut sample = models.workspaces_sample(panel_open);
                if panel_open {
                    sample.growth = growth;
                }
                Some(AppletSample::visual(LiveVisual::Workspaces(sample)))
            }
            other => {
                if models.step_live(other).is_none() {
                    None
                } else {
                    Some(AppletSample::visual(LiveVisual::Step(
                        models.step_sample(other, config, now_ms, growth, None),
                    )))
                }
            }
        };
        if let Some(sample) = sample {
            fresh.push((key.clone(), sample));
        }
    }
    fresh
}

/// Shared applet strip engine for the greeter and headless renders.
pub struct AppletEngine {
    pub config: DockConfig,
    pub row: DockRow,
    pub live: LiveState,
    pub models: LiveModels,
    pub live_commits: LiveCommitQueue,
    pub samples: BTreeMap<String, AppletSample>,
    pub backend_poll_deadlines: BTreeMap<String, u64>,
    pub backend: Backend,
    pub panel_hub: PanelHub,
    pub panel_auto_close: PanelAutoClose,
    pub router: SurfaceRouter,
    pub external: Arc<dyn ExternalRunner>,
    pub home: PathBuf,
    pub now_ms: u64,
    host_anchor: Instant,
    host_anchor_ms: u64,
    pub last_action_error: Option<String>,
    pub media_poll_floor_ms: u64,
    pub touch_holds: BTreeSet<i32>,
    requested_applets: Option<Vec<String>>,
    initialized: bool,
    press_handled: bool,
}

impl AppletEngine {
    /// Build a linear strip over `config` and `backend` at `position`.
    pub fn new(
        config: DockConfig,
        position: &str,
        screen_size: (f64, f64),
        backend: Backend,
        external: Arc<dyn ExternalRunner>,
        home: PathBuf,
    ) -> Self {
        Self::new_with_applets(config, None, position, screen_size, backend, external, home)
    }

    /// Build a strip over an explicit applet subset/order (greeter config).
    pub fn new_with_applets(
        config: DockConfig,
        requested_applets: Option<Vec<String>>,
        position: &str,
        screen_size: (f64, f64),
        backend: Backend,
        external: Arc<dyn ExternalRunner>,
        home: PathBuf,
    ) -> Self {
        let applets = supported_applets_for(
            requested_applets.as_deref().unwrap_or(&config.applets),
            &backend,
        );
        let row = DockRow::strip(
            config.clone(),
            applets,
            position,
            screen_size.0,
            screen_size.1,
        );
        let axes = CaptureAxes::from_geometry(row.geometry());
        let mut router = SurfaceRouter::new(axes);
        router.attach(&row, &config, 0.0);
        let panel_auto_close =
            PanelAutoClose::new(config.timing.tablet_close_ms, config.timing.touch_close_ms);
        let mut engine = Self {
            models: LiveModels::new(),
            live: LiveState::new(),
            live_commits: LiveCommitQueue::default(),
            samples: BTreeMap::new(),
            backend_poll_deadlines: BTreeMap::new(),
            config,
            row,
            backend,
            panel_hub: PanelHub::new(),
            panel_auto_close,
            router,
            external,
            home,
            now_ms: 0,
            host_anchor: Instant::now(),
            host_anchor_ms: 0,
            last_action_error: None,
            media_poll_floor_ms: 0,
            touch_holds: BTreeSet::new(),
            requested_applets,
            initialized: false,
            press_handled: false,
        };
        engine.models.external = Some(engine.external.clone());
        engine
    }

    /// Run the first model refresh and poll schedule once. Mount stays free of
    /// subprocess probes so a host can install scoped domains first.
    pub fn ensure_initialized(&mut self, now_ms: u64) {
        if !self.initialized {
            self.initialized = true;
            self.refresh_all(now_ms);
        }
    }

    pub fn host_now_ms(&self) -> u64 {
        self.host_anchor_ms
            .saturating_add(self.host_anchor.elapsed().as_millis() as u64)
    }

    pub fn screen_size(&self) -> (f64, f64) {
        self.row.screen_size()
    }

    pub fn set_screen_size(&mut self, width: f64, height: f64, now_ms: u64) {
        if width <= 0.0 || height <= 0.0 || self.row.screen_size() == (width, height) {
            return;
        }
        self.row.set_screen_size(width, height);
        let axes = CaptureAxes::from_geometry(self.row.geometry());
        self.router.axes = axes;
        self.router.attach(&self.row, &self.config, now_ms as f64);
        self.refresh_live_samples(now_ms);
    }

    fn wanted_applets(&self, config: &DockConfig) -> Vec<String> {
        supported_applets_for(
            self.requested_applets.as_deref().unwrap_or(&config.applets),
            &self.backend,
        )
    }

    /// Apply a new dock config, rebuilding the strip when its applet list
    /// changes and keeping live data for surviving applets.
    pub fn set_config(&mut self, config: DockConfig, now_ms: u64) {
        let wanted = self.wanted_applets(&config);
        let applets_changed = wanted.as_slice() != self.row.applets();
        let position = self.row.geometry().position.clone();
        let screen = self.row.screen_size();
        self.config = config.clone();
        if applets_changed {
            self.row = DockRow::strip(config, wanted, &position, screen.0, screen.1);
            let axes = CaptureAxes::from_geometry(self.row.geometry());
            self.router = SurfaceRouter::new(axes);
            self.router.attach(&self.row, &self.config, now_ms as f64);
        } else {
            self.row.sync_config(config);
        }
        self.sync_visibility();
        self.refresh_live_samples(now_ms);
    }

    pub fn refresh_all(&mut self, now_ms: u64) {
        self.set_clock(now_ms);
        self.refresh_all_models(now_ms);
        self.refresh_continuous_backend(now_ms);
        self.schedule_all_polls(now_ms);
        self.sync_visibility();
        self.router.attach(&self.row, &self.config, now_ms as f64);
        self.refresh_live_samples(now_ms);
    }

    fn set_clock(&mut self, now_ms: u64) {
        self.now_ms = now_ms;
        self.host_anchor = Instant::now();
        self.host_anchor_ms = now_ms;
    }

    fn refresh_all_models(&mut self, now_ms: u64) {
        let config = self.config.clone();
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

    fn refresh_continuous_backend(&mut self, now_ms: u64) {
        let now = now_ms as f64;
        if self.row.applets().iter().any(|key| key == APPLET_VOLUME)
            && let Some(state) = volume_state_from_backend(&mut self.backend)
        {
            apply_volume_reading(
                &mut self.live,
                &mut self.live_commits,
                &state,
                now,
                &self.config,
            );
        }
        if self
            .row
            .applets()
            .iter()
            .any(|key| key == APPLET_BRIGHTNESS)
            && let AppletEnvelope::Ok(value) =
                self.backend.call(APPLET_BRIGHTNESS, "brightnessState", &[])
            && let Some(screen) = brightness_screen_from_json(&value)
        {
            apply_brightness_reading(
                &mut self.live,
                &mut self.live_commits,
                screen,
                now,
                &self.config,
            );
        }
    }

    pub fn schedule_all_polls(&mut self, now_ms: u64) {
        for key in [
            APPLET_VOLUME,
            APPLET_BRIGHTNESS,
            APPLET_PERFORMANCE,
            "performance.profile",
            APPLET_BATTERY,
            "battery.cap",
            APPLET_MEDIA,
            APPLET_POWER,
        ] {
            let mut interval = poll_job_interval_ms(&self.config, key).ceil().max(1.0) as u64;
            if key == APPLET_MEDIA && self.media_poll_floor_ms > 0 {
                interval = interval.min(self.media_poll_floor_ms);
            }
            self.backend_poll_deadlines
                .insert(key.to_string(), now_ms.saturating_add(interval));
        }
    }

    fn poll_key_hidden(&self, key: &str) -> bool {
        let applet = match key {
            APPLET_PERFORMANCE | "performance.profile" => APPLET_PERFORMANCE,
            APPLET_BATTERY | "battery.cap" => APPLET_BATTERY,
            APPLET_MEDIA => APPLET_MEDIA,
            APPLET_POWER => APPLET_POWER,
            _ => return false,
        };
        !self.models.applet_visible(applet)
    }

    /// Drain backend updates and run due poll groups. Returns true when any
    /// model or sample changed.
    pub fn poll(&mut self, now_ms: u64) -> bool {
        self.ensure_initialized(now_ms);
        self.set_clock(now_ms);
        let mut changed = false;
        let updates = self.backend.poll_updates();
        for update in updates {
            changed |= self.apply_backend_update(&update, now_ms);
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
                APPLET_VOLUME | APPLET_BRIGHTNESS => self.refresh_continuous_backend(now_ms),
                group => {
                    let panel_open = self.live.panel.name.clone();
                    let panel_closing = panel_open
                        .as_deref()
                        .filter(|name| self.live.is_closing(name))
                        .map(str::to_string);
                    self.models.refresh_group(
                        &mut self.backend,
                        &self.config,
                        group,
                        now_ms,
                        panel_open.as_deref(),
                        panel_closing.as_deref(),
                    );
                }
            }
            let mut interval = poll_job_interval_ms(&self.config, &key);
            if key == APPLET_MEDIA && self.media_poll_floor_ms > 0 {
                interval = interval.min(self.media_poll_floor_ms as f64);
            }
            if self.poll_key_hidden(&key) {
                interval = interval.max(1_000.0);
            }
            self.backend_poll_deadlines
                .insert(key, now_ms.saturating_add(interval.ceil().max(1.0) as u64));
        }
        if changed {
            self.sync_visibility();
            self.refresh_live_samples(now_ms);
        }
        changed
    }

    pub fn apply_backend_update(&mut self, update: &BackendUpdate, now_ms: u64) -> bool {
        let now = now_ms as f64;
        let config = self.config.clone();
        match (update.domain.as_str(), update.member.as_str()) {
            (APPLET_VOLUME, "volumeState") => {
                let Some(state) = VolumeState::from_json(&update.value) else {
                    return false;
                };
                apply_volume_reading(&mut self.live, &mut self.live_commits, &state, now, &config);
                true
            }
            (APPLET_BRIGHTNESS, "brightnessState") => {
                let Some(screen) = brightness_screen_from_json(&update.value) else {
                    return false;
                };
                apply_brightness_reading(
                    &mut self.live,
                    &mut self.live_commits,
                    screen,
                    now,
                    &config,
                );
                true
            }
            ("mpris", "mprisState") => {
                apply_media_update_value(&mut self.models, &update.value, &config, now);
                true
            }
            ("battery", "chargeThresholdStore.changed")
            | ("battery", "pluggedSinceStore.changed") => {
                self.refresh_group(APPLET_BATTERY, now_ms);
                true
            }
            ("power-profile", "onProfileChanged") | ("power-profile", "readProfile") => {
                self.refresh_group(APPLET_PERFORMANCE, now_ms);
                true
            }
            ("tlp", "tlpProfile") => {
                self.refresh_group(APPLET_PERFORMANCE, now_ms);
                self.refresh_group(APPLET_BATTERY, now_ms);
                true
            }
            ("power-supply-events", _) => {
                self.refresh_group(APPLET_BATTERY, now_ms);
                true
            }
            ("system", "gpuColour") => {
                self.refresh_group(APPLET_PERFORMANCE, now_ms);
                false
            }
            _ => false,
        }
    }

    fn refresh_group(&mut self, group: &str, now_ms: u64) {
        let panel_open = self.live.panel.name.clone();
        let panel_closing = panel_open
            .as_deref()
            .filter(|name| self.live.is_closing(name))
            .map(str::to_string);
        self.models.refresh_group(
            &mut self.backend,
            &self.config,
            group,
            now_ms,
            panel_open.as_deref(),
            panel_closing.as_deref(),
        );
    }

    /// Hide applets the session scope cannot show and mirror the dock's live
    /// visibility rules for supported applets.
    pub fn sync_visibility(&mut self) {
        let media_shown = !self.models.media.hidden && !self.models.media.no_player;
        let visible: Vec<(String, bool)> = self
            .row
            .applets()
            .iter()
            .map(|key| {
                let shown = match key.as_str() {
                    // Volume carries no visibility of its own: it follows the
                    // media cell, matching the greeter target and dock pair.
                    APPLET_VOLUME => media_shown,
                    APPLET_BRIGHTNESS => self.live.applet(APPLET_BRIGHTNESS).is_some(),
                    APPLET_MEDIA => media_shown,
                    APPLET_PERFORMANCE => self.models.performance.readable,
                    APPLET_BATTERY => self.models.battery.readable,
                    APPLET_POWER => true,
                    APPLET_WIFI => !self.models.wifi.hidden,
                    APPLET_BLUETOOTH => !self.models.bluetooth.hidden,
                    APPLET_SCREENGRAB => !self.models.screengrab.hidden,
                    other => self.models.applet_visible(other),
                };
                (key.clone(), shown)
            })
            .collect();
        for (key, shown) in visible {
            self.row.set_applet_hidden(&key, !shown);
        }
        self.sync_panel_growths();
        self.router
            .recompute_band(&self.row, &self.config, self.now_ms as f64);
        if !self.row.is_animating() {
            self.router
                .settle_band(&self.row, &self.config, self.now_ms as f64);
        }
        if !self.active_panel_visible() && self.panel_hub.current().is_some() {
            self.close_open_panel(self.now_ms as f64);
        }
    }

    fn active_panel_visible(&self) -> bool {
        let Some(name) = self.panel_hub.current() else {
            return true;
        };
        self.row
            .entry(name)
            .is_some_and(|entry| !entry.hidden && (!entry.suppressed || entry.appear > 0.001))
    }

    pub fn sync_panel_growths(&mut self) {
        let config = self.config.clone();
        for (name, growth) in self.live.panel_growths() {
            let oh = crate::live::growth_oh(&config, growth);
            self.row.set_panel_oh(&name, oh);
        }
    }

    pub fn refresh_live_samples(&mut self, now_ms: u64) {
        let now = if now_ms > 0 {
            now_ms as f64
        } else {
            self.host_now_ms() as f64
        };
        let fresh = collect_live_samples(&self.row, &self.live, &self.models, &self.config, now);
        for (key, sample) in fresh {
            self.samples.insert(key, sample);
        }
    }

    fn flush_due_live_commits(&mut self, now_ms: u64) -> bool {
        let due = self.live_commits.take_due(now_ms);
        let changed = !due.is_empty();
        for (key, value) in due {
            self.commit_live_continuous(&key, value, now_ms);
        }
        changed
    }

    pub fn commit_live_continuous(&mut self, key: &str, value: f64, now_ms: u64) {
        let value = value.clamp(0.0, 100.0);
        if !value.is_finite() {
            return;
        }
        let previous = self
            .live
            .applet(key)
            .map(|applet| (applet.reading, applet.display, applet.target, applet.muted));
        self.apply_live_commit_state(key, value);
        let envelope = match key {
            APPLET_VOLUME => self
                .backend
                .call(APPLET_VOLUME, "setVolume", &[Value::from(value)]),
            APPLET_BRIGHTNESS => self.backend.call(
                APPLET_BRIGHTNESS,
                "setScreenBrightness",
                &[Value::from(value)],
            ),
            _ => return,
        };
        if let AppletEnvelope::Error(error) = envelope {
            self.last_action_error =
                Some(format!("{key} set {:.0}: {}", value.round(), error.message));
            if let (Some(applet), Some((reading, display, target, muted))) =
                (self.live.applet_mut(key), previous)
            {
                applet.reading = reading;
                applet.display = display;
                applet.target = target;
                applet.muted = muted;
            }
        } else {
            self.last_action_error = None;
        }
        let _ = now_ms;
    }

    fn apply_live_commit_state(&mut self, key: &str, value: f64) {
        match key {
            APPLET_VOLUME => {
                if let Some(applet) = self.live.applet_mut(APPLET_VOLUME) {
                    applet.reading = value;
                    if value > 0.0 {
                        applet.muted = false;
                    }
                }
            }
            APPLET_BRIGHTNESS => {
                if let Some(applet) = self.live.applet_mut(APPLET_BRIGHTNESS) {
                    applet.reading = value;
                }
            }
            _ => {}
        }
    }

    pub fn commit_continuous_value(&mut self, key: &str, value: f64, now_ms: f64) {
        match key {
            APPLET_BATTERY => {
                let cap = (value.round() as i64).clamp(0, 100);
                let fs_result = self.backend.call(
                    "fs",
                    "writeFileAsync",
                    &[
                        Value::String(
                            "/sys/class/power_supply/BAT0/charge_control_end_threshold".to_string(),
                        ),
                        Value::String(cap.to_string()),
                    ],
                );
                let store_result = self.backend.call(
                    APPLET_BATTERY,
                    "chargeThresholdStore.set",
                    &[
                        Value::String("chargeThreshold".to_string()),
                        Value::from(cap),
                    ],
                );
                let failed = |envelope: &AppletEnvelope| {
                    matches!(
                        envelope,
                        AppletEnvelope::Error(_) | AppletEnvelope::Ok(Value::Bool(false))
                    )
                };
                if failed(&fs_result) && failed(&store_result) {
                    self.last_action_error = Some(format!(
                        "battery charge threshold {cap} was refused by sysfs and the store"
                    ));
                    return;
                }
                self.last_action_error = None;
                self.models.battery.cap = Some(cap as f64);
                self.models.battery.cap_verified = true;
                self.models.battery.slider.reading = cap as f64;
                self.models.battery.slider.target = cap as f64;
            }
            _ => {
                let _ = now_ms;
            }
        }
    }

    /// Advance row, panel, model, action and fade timelines.
    pub fn tick(&mut self, now_ms: u64) -> bool {
        self.ensure_initialized(now_ms);
        self.set_clock(now_ms);
        let now = now_ms as f64;
        let mut changed = self.flush_due_live_commits(now_ms);
        changed |= self.poll(now_ms);
        let live_tick = self.live.tick(now, &self.config);
        if !live_tick.close_finished.is_empty() {
            changed = true;
        }
        for name in live_tick.close_finished {
            let config = self.config.clone();
            self.live.clear_panel(&name, now, &config);
            match name.as_str() {
                APPLET_BATTERY => self.models.battery.slider.on_panel_closed(),
                APPLET_WORKSPACES => self.models.workspaces.slider.on_panel_closed(),
                _ => {}
            }
            if self.panel_hub.current() == Some(name.as_str()) {
                self.panel_hub.close_open_panel();
                self.panel_auto_close
                    .set_panel_state(false, PanelOrigin::Pointer, now);
            }
            self.row.set_panel_open(&name, false);
            self.row.detach_panel(&name);
        }
        self.sync_panel_growths();
        if !self.live.panel_opening(APPLET_BATTERY) {
            self.models
                .battery
                .slider
                .release_settle_hold(now, &self.config);
        }
        self.models.performance.visible = self
            .row
            .entry(APPLET_PERFORMANCE)
            .is_none_or(|entry| !entry.hidden);
        self.models.battery.visible = self
            .row
            .entry(APPLET_BATTERY)
            .is_none_or(|entry| !entry.hidden);
        let media_visible = self
            .row
            .entry(APPLET_MEDIA)
            .is_some_and(|entry| !entry.hidden && (!entry.suppressed || entry.appear > 0.001));
        self.models.media.visible = media_visible;
        self.models.media.panel_open = self.live.panel_open(APPLET_MEDIA);
        self.models.open_panel = self.live.active_panel_name();
        let actions = self.models.tick(&mut self.backend, &self.config, now_ms);
        if !actions.is_empty() {
            changed = true;
        }
        for action in actions {
            let StepAction::Select { key, step } = action;
            self.run_step_action(&key, step, now_ms);
        }
        if self.models.pointer_drag.is_none() && self.sync_power_step(now_ms) {
            changed = true;
        }
        self.tick_panel_auto_close(now);
        let row_action = self.row.tick(now);
        if !matches!(row_action, crate::row::RowAction::None) {
            self.settle_row_action(now);
            changed = true;
        }
        self.sync_visibility();
        let tick_changed = self.tick_leave_and_hover(now);
        changed |= tick_changed;
        if changed {
            self.refresh_live_samples(now_ms);
        }
        changed
    }

    fn settle_row_action(&mut self, now: f64) {
        if let Some((start, end)) = self.row.revealed_band(self.config.layout.icon_size) {
            self.router.recompute_band(&self.row, &self.config, now);
            let _ = (start, end);
        }
        self.router.settle_band(&self.row, &self.config, now);
    }

    fn tick_panel_auto_close(&mut self, now: f64) {
        if !self.touch_holds.is_empty() || !self.panel_auto_close.tick(now) {
            return;
        }
        if self.panel_hub.is_open() {
            let grace = self.config.timing.leave_grace.max(0.0);
            if grace <= 0.0 {
                self.begin_close_open_panel(now);
            } else if self.panel_hub.current().is_some() {
                self.live.schedule_auto_close_leave(now, grace);
            }
        }
    }

    fn tick_leave_and_hover(&mut self, now: f64) -> bool {
        let mut changed = false;
        if self.panel_hub.is_open()
            && self.live.panel.name.is_some()
            && let Some(deadline) = self.live.panel.leave_deadline_ms
            && now >= deadline
        {
            self.begin_close_open_panel(now);
            changed = true;
        }
        if let Some(entry) = self.router.enter_open.clone()
            && now >= entry.deadline_ms
            && self.panel_hub.current().map(str::to_string) != Some(entry.target.clone())
        {
            let target = entry.target;
            self.open_panel(&target, PanelOrigin::Pointer, now, false);
            changed = true;
        }
        changed
    }

    pub fn next_deadline_ms(&self) -> Option<u64> {
        let now = self.host_now_ms();
        let now_f = now as f64;
        let mut deadlines = Vec::new();
        if let Some(deadline) = self.row.next_deadline_ms(now_f) {
            deadlines.push(deadline.ceil().max(0.0) as u64);
        }
        if let Some(deadline) = self.live.next_deadline_ms(now_f, &self.config) {
            deadlines.push(deadline.ceil().max(0.0) as u64);
        }
        if let Some(deadline) = self.models.next_deadline_ms(now_f, &self.config) {
            deadlines.push(deadline.ceil().max(0.0) as u64);
        }
        if let Some(deadline) = self.live_commits.next_deadline_ms() {
            deadlines.push(deadline);
        }
        if let Some(deadline) = self.backend_poll_deadlines.values().copied().min() {
            deadlines.push(deadline);
        }
        if !self.touch_holds.is_empty() {
            deadlines.clear();
        }
        if self.touch_holds.is_empty()
            && let Some(deadline) = self.panel_auto_close.deadline_ms()
        {
            deadlines.push(deadline.ceil().max(0.0) as u64);
        }
        if let Some(entry) = &self.router.enter_open {
            deadlines.push(entry.deadline_ms.ceil().max(0.0) as u64);
        }
        deadlines.into_iter().min()
    }

    /// Screen placement of the strip scene origin derived from the row
    /// geometry, margins and current band.
    pub fn origin(&self) -> (f64, f64) {
        let geometry = self.row.geometry();
        let screen = self.row.screen_size();
        let pill = self.config.layout.pill_height;
        let margin = geometry.margin;
        match geometry.grow_axis {
            Axis::Y => {
                let oy = if geometry.grow_dir < 0 {
                    screen.1 - margin.bottom - pill
                } else {
                    margin.top
                };
                (self.router.band_start, oy)
            }
            Axis::X => {
                let ox = if geometry.grow_dir < 0 {
                    screen.0 - margin.right - pill
                } else {
                    margin.left
                };
                (ox, self.router.band_start)
            }
        }
    }

    /// Build the shared dock scene for rendering.
    pub fn dock_scene<'a>(&'a self, clock: &'a ClockState) -> DockScene<'a> {
        DockScene::from_row(&self.config, &self.row, clock, &self.samples)
    }

    /// Input region for the strip layer, offset into fullscreen coordinates.
    pub fn input_region(&self) -> tinshell_window::InputRegion {
        let local = self.router.input_region(&self.row, &self.config);
        offset_region(&local, self.origin())
    }

    /// Blur region for the strip pill, offset into fullscreen coordinates.
    /// Matches the painted pill stadium and open panel shapes.
    pub fn blur_region(&self) -> tinshell_window::InputRegion {
        self.input_region()
    }

    fn local_point(&self, x: f64, y: f64) -> (f64, f64) {
        let (ox, oy) = self.origin();
        (x - ox, y - oy)
    }

    /// Pointer entered the strip surface. Returns whether the pointer is over
    /// a strip target or an open strip panel.
    pub fn pointer_enter(&mut self, x: f64, y: f64, now_ms: u64) -> bool {
        let (lx, ly) = self.local_point(x, y);
        let name = self.router.hit(&self.row, &self.config, lx, ly);
        self.router.last_pointer = Some((lx, ly));
        self.router.last_in_bounds_motion_ms = now_ms as f64;
        self.router.hover_target = name.clone();
        self.router.cancel_enter_open();
        if let Some(name) = name {
            self.row.note_interaction(&name, now_ms as f64);
            self.live.cancel_leave(&name);
            if self.panel_hub.current().map(str::to_string) != Some(name.clone()) {
                self.router.enter_open = Some(crate::input::PendingEnterOpen {
                    target: name.clone(),
                    x: lx,
                    y: ly,
                    deadline_ms: now_ms as f64 + crate::input::ENTER_OPEN_DELAY_MS,
                });
            }
            return true;
        }
        if self.panel_hub.is_open() {
            if let Some(current) = self.panel_hub.current().map(str::to_string) {
                self.live
                    .schedule_leave(&current, now_ms as f64, self.config.timing.leave_grace);
            }
            return false;
        }
        false
    }

    /// Pointer moved over the strip surface. Returns whether the strip handled
    /// the move (over an applet, an open panel or an active drag).
    pub fn pointer_move(&mut self, x: f64, y: f64, now_ms: u64) -> bool {
        let (lx, ly) = self.local_point(x, y);
        if self.models.pointer_drag.is_some() {
            self.update_panel_drag(x, y, now_ms as f64);
            return true;
        }
        let name = self.router.hit(&self.row, &self.config, lx, ly);
        self.router.last_pointer = Some((lx, ly));
        self.router.last_in_bounds_motion_ms = now_ms as f64;
        self.router.hover_target = name.clone();
        if let Some(name) = name {
            self.row.note_interaction(&name, now_ms as f64);
            self.live.cancel_leave(&name);
            if self.panel_hub.current().map(str::to_string) != Some(name.clone()) {
                self.open_panel(&name, PanelOrigin::Pointer, now_ms as f64, false);
            }
            return true;
        }
        if self.panel_hub.is_open() {
            if let Some(current) = self.panel_hub.current().map(str::to_string)
                && !self.touch_holds_active()
            {
                self.live
                    .schedule_leave(&current, now_ms as f64, self.config.timing.leave_grace);
            }
            return false;
        }
        false
    }

    /// Pointer left the strip surface.
    pub fn pointer_leave(&mut self, now_ms: u64) {
        self.router.last_pointer = None;
        self.router.cancel_enter_open();
        if self.models.pointer_drag.is_some() {
            return;
        }
        if let Some(name) = self.panel_hub.current().map(str::to_string)
            && !self.touch_holds_active()
        {
            self.live
                .schedule_leave(&name, now_ms as f64, self.config.timing.leave_grace);
        }
    }

    /// Pointer press over the strip. Returns whether the strip handled it.
    pub fn pointer_press(&mut self, x: f64, y: f64, from_touch: bool, now_ms: u64) -> bool {
        let (lx, ly) = self.local_point(x, y);
        let hit = self.router.hit(&self.row, &self.config, lx, ly);
        let origin = if from_touch {
            PanelOrigin::Touch
        } else {
            PanelOrigin::Pointer
        };
        if let Some(name) = hit {
            let same_open = self.panel_hub.current() == Some(name.as_str());
            if same_open {
                self.begin_panel_drag(&name, x, y, from_touch, now_ms as f64);
            } else {
                self.open_panel(&name, origin, now_ms as f64, true);
            }
            self.router.cancel_enter_open();
            self.press_handled = true;
            return true;
        }
        if self.panel_hub.is_open() {
            self.begin_close_open_panel(now_ms as f64);
            self.panel_auto_close
                .set_panel_state(false, PanelOrigin::Pointer, now_ms as f64);
            self.press_handled = true;
            return true;
        }
        self.press_handled = false;
        false
    }

    /// Pointer release over the strip. Returns whether the strip handled it.
    pub fn pointer_release(&mut self, x: f64, y: f64, now_ms: u64) -> bool {
        let handled = self.press_handled || self.models.pointer_drag.is_some();
        self.press_handled = false;
        if self.models.pointer_drag.is_some() {
            self.finish_panel_drag(x, y, now_ms as f64);
            return true;
        }
        handled
    }

    pub fn pointer_cancel(&mut self, now: f64) {
        self.cancel_panel_drag();
        if self.panel_hub.is_open() {
            self.begin_close_open_panel(now);
        }
    }

    pub fn set_touch_hold(&mut self, id: i32, held: bool, now: f64) {
        let changed = if held {
            self.touch_holds.insert(id)
        } else {
            self.touch_holds.remove(&id)
        };
        if !changed {
            return;
        }
        let active = self.touch_holds_active();
        self.panel_auto_close.set_touch_held(active, now);
        if active && let Some(name) = self.panel_hub.current().map(str::to_string) {
            self.live.cancel_leave(&name);
        }
    }

    fn touch_holds_active(&self) -> bool {
        !self.touch_holds.is_empty()
    }

    fn open_panel(&mut self, name: &str, origin: PanelOrigin, now: f64, toggle: bool) {
        if self.panel_hub.current() == Some(name) {
            if toggle && self.live.is_closing(name) {
                self.live.open_panel(name, origin, now, &self.config);
                self.begin_model_panel(name);
                self.sync_panel_growths();
                self.refresh_live_samples(now.max(0.0) as u64);
            }
            return;
        }
        if self.panel_hub.current().is_some() {
            self.begin_close_open_panel(now);
        }
        self.panel_hub.open_panel(name, origin);
        self.row.set_panel_open(name, true);
        self.live.open_panel(name, origin, now, &self.config);
        self.begin_model_panel(name);
        self.sync_panel_growths();
        self.panel_auto_close.set_panel_state(true, origin, now);
        self.refresh_live_samples(now.max(0.0) as u64);
    }

    fn begin_model_panel(&mut self, name: &str) {
        match name {
            APPLET_BATTERY => self.models.battery.slider.begin_open(),
            APPLET_WORKSPACES => self.models.workspaces.slider.begin_open(),
            _ => {}
        }
    }

    pub fn begin_close_open_panel(&mut self, now: f64) {
        let Some(name) = self.panel_hub.current().map(str::to_string) else {
            return;
        };
        self.models.pointer_drag = None;
        if self.live.panel.name.as_deref() != Some(name.as_str()) || self.live.panel.closing {
            return;
        }
        let config = self.config.clone();
        self.live
            .panel
            .start_close(now, config.timing.pill_anim.max(0.0));
        if !self.live.panel.is_animating() {
            self.close_open_panel(now);
            return;
        }
        self.sync_panel_growths();
        self.refresh_live_samples(now.max(0.0) as u64);
    }

    pub fn close_open_panel(&mut self, now: f64) -> Option<String> {
        let name = self.panel_hub.close_open_panel()?;
        let config = self.config.clone();
        self.live.clear_panel(&name, now, &config);
        match name.as_str() {
            APPLET_BATTERY => self.models.battery.slider.on_panel_closed(),
            APPLET_WORKSPACES => self.models.workspaces.slider.on_panel_closed(),
            _ => {}
        }
        self.row.set_panel_open(&name, false);
        self.row.detach_panel(&name);
        self.panel_auto_close
            .set_panel_state(false, PanelOrigin::Pointer, now);
        self.sync_panel_growths();
        self.refresh_live_samples(now.max(0.0) as u64);
        Some(name)
    }

    fn begin_panel_drag(&mut self, name: &str, x: f64, y: f64, from_touch: bool, now: f64) {
        let geometry = self.row.geometry().clone();
        let config = self.config.clone();
        let (lx, ly) = self.local_point(x, y);
        let coord = crate::applet_live::panel_value_coord(&geometry, lx, ly);
        let origin = self.panel_hub.origin().unwrap_or(PanelOrigin::Pointer);
        let start_muted = if name == APPLET_VOLUME {
            self.live
                .applet(APPLET_VOLUME)
                .is_some_and(|applet| applet.muted)
        } else {
            false
        };
        let (anchor_value, anchor_centre, start_display) = match name {
            APPLET_VOLUME | APPLET_BRIGHTNESS => {
                let applet = self.live.applet(name);
                let target = applet.map(|applet| applet.target).unwrap_or(0.0);
                let display = applet.map(|applet| applet.display).unwrap_or(0.0);
                (
                    target,
                    crate::panels::value_to_icon_centre_y(&config, &geometry, target, 0.0, 100.0),
                    display,
                )
            }
            APPLET_BATTERY => {
                let slider = &self.models.battery.slider;
                (
                    slider.target,
                    crate::panels::value_to_icon_centre_y(
                        &config,
                        &geometry,
                        slider.target,
                        0.0,
                        100.0,
                    ),
                    slider.display,
                )
            }
            other => {
                let count = self.models.step_emojis(other, &config).len().max(2);
                let display = self
                    .models
                    .step_live(other)
                    .map(|step| step.display)
                    .unwrap_or(0.0);
                (
                    display,
                    crate::applet_live::step_coord_for_value(&config, &geometry, display, count),
                    display,
                )
            }
        };
        if matches!(name, APPLET_VOLUME | APPLET_BRIGHTNESS)
            && let Some(applet) = self.live.applet_mut(name)
        {
            applet.begin_drag();
        }
        self.models.pointer_drag = Some(PanelPointer {
            name: name.to_string(),
            press_coord: coord,
            anchor_value,
            anchor_centre,
            start_display,
            start_muted,
            dragging: false,
            from_touch,
            origin,
        });
        let _ = now;
    }

    fn update_panel_drag(&mut self, x: f64, y: f64, now: f64) {
        let geometry = self.row.geometry().clone();
        let config = self.config.clone();
        let (lx, ly) = self.local_point(x, y);
        let coord = crate::applet_live::panel_value_coord(&geometry, lx, ly);
        let Some(drag) = self.models.pointer_drag.clone() else {
            return;
        };
        let off = coord - drag.press_coord;
        if !drag.dragging && off.abs() <= config.appearance.thresholds.drag_dead_zone.max(0.0) {
            return;
        }
        if let Some(pointer) = self.models.pointer_drag.as_mut() {
            pointer.dragging = true;
        }
        match drag.name.as_str() {
            APPLET_VOLUME | APPLET_BRIGHTNESS => {
                let range = (config.layout.pill_height - config.layout.icon_size).max(1.0) / 100.0;
                let raw =
                    (drag.anchor_value + geometry.grow_dir as f64 * off / range).clamp(0.0, 100.0);
                let target = raw.round().clamp(0.0, 100.0);
                if let Some(applet) = self.live.applet_mut(&drag.name) {
                    applet.display = raw;
                    applet.target = target;
                }
                self.apply_live_commit_state(&drag.name, target);
                self.live_commits
                    .schedule(&drag.name, target, now.max(0.0) as u64);
            }
            APPLET_BATTERY => {
                let range = (config.layout.pill_height - config.layout.icon_size).max(1.0) / 100.0;
                let raw = drag.anchor_value + geometry.grow_dir as f64 * off / range;
                self.models.battery.slider.drag_to(raw);
            }
            other => {
                let count = self.models.step_emojis(other, &config).len().max(2);
                let display = crate::applet_live::step_value_from_coord(
                    &config,
                    &geometry,
                    drag.anchor_centre + off,
                    count,
                );
                if let Some(step) = self.models.step_live_mut(other) {
                    step.drag_to(display.clamp(0.0, (count - 1) as f64));
                }
            }
        }
        self.refresh_live_samples(now.max(0.0) as u64);
    }

    fn finish_panel_drag(&mut self, x: f64, y: f64, now: f64) {
        let geometry = self.row.geometry().clone();
        let config = self.config.clone();
        let (lx, ly) = self.local_point(x, y);
        let coord = crate::applet_live::panel_value_coord(&geometry, lx, ly);
        let Some(drag) = self.models.pointer_drag.take() else {
            return;
        };
        match drag.name.as_str() {
            APPLET_VOLUME | APPLET_BRIGHTNESS => {
                let value = if drag.dragging {
                    self.live
                        .applet(&drag.name)
                        .map(|applet| applet.target)
                        .unwrap_or(drag.start_display)
                } else {
                    crate::panels::icon_centre_y_to_value(&config, &geometry, coord, 0.0, 100.0)
                        .round()
                        .clamp(0.0, 100.0)
                };
                let opening = self.live.panel_opening(&drag.name);
                if let Some(applet) = self.live.applet_mut(&drag.name) {
                    applet.end_drag();
                    if drag.dragging {
                        applet.target = value;
                        applet.start_settle(now, &config, opening);
                    } else {
                        applet.display = value;
                        applet.target = value;
                        applet.start_settle(now, &config, false);
                    }
                }
                if let Some(commit_value) =
                    self.live_commits
                        .take_final(&drag.name, value, now.max(0.0) as u64)
                {
                    self.commit_live_continuous(&drag.name, commit_value, now.max(0.0) as u64);
                }
            }
            APPLET_BATTERY => {
                let opening = self.live.panel_opening(APPLET_BATTERY);
                let slider = &mut self.models.battery.slider;
                if drag.dragging {
                    slider.start_settle(now, &config, opening);
                } else {
                    let value = crate::panels::icon_centre_y_to_value(
                        &config, &geometry, coord, 0.0, 100.0,
                    );
                    slider.click_value(value);
                }
                let value = slider.target;
                self.commit_continuous_value(APPLET_BATTERY, value, now);
            }
            other => {
                let count = self.models.step_emojis(other, &config).len().max(2);
                let target = if drag.dragging {
                    self.models
                        .step_live(other)
                        .map(|step| step.display)
                        .unwrap_or(0.0)
                } else {
                    crate::applet_live::step_value_from_coord(&config, &geometry, coord, count)
                }
                .round()
                .clamp(0.0, (count - 1) as f64) as usize;
                if let Some(step) = self.models.step_live_mut(other) {
                    step.start_snap(target, now, config.timing.step_snap.max(0.0));
                }
            }
        }
        if drag.from_touch || drag.origin == PanelOrigin::Touch {
            self.panel_auto_close.note_touch_interaction(now);
        }
        self.refresh_live_samples(now.max(0.0) as u64);
    }

    fn cancel_panel_drag(&mut self) {
        let Some(drag) = self.models.pointer_drag.take() else {
            return;
        };
        match drag.name.as_str() {
            APPLET_VOLUME | APPLET_BRIGHTNESS => {
                self.live_commits.cancel(&drag.name);
                if let Some(applet) = self.live.applet_mut(&drag.name) {
                    applet.end_drag();
                    applet.display = drag.start_display;
                    applet.target = drag.anchor_value;
                    applet.reading = drag.anchor_value;
                    if drag.name == APPLET_VOLUME {
                        applet.muted = drag.start_muted;
                    }
                }
            }
            APPLET_BATTERY => {
                let slider = &mut self.models.battery.slider;
                slider.display = drag.start_display;
                slider.target = (drag.start_display / slider.step).round() * slider.step;
            }
            other => {
                if let Some(step) = self.models.step_live_mut(other) {
                    step.drag_to(drag.start_display);
                }
            }
        }
    }

    fn run_step_action(&mut self, key: &str, step: usize, now_ms: u64) {
        let config = self.config.clone();
        let external = self.external.clone();
        let result = execute_step_action_result(&mut crate::applet_live::StepActionCtx {
            backend: &mut self.backend,
            models: &mut self.models,
            config: &config,
            key,
            step,
            now_ms,
            external: &external,
            home: &self.home,
        });
        match result {
            Ok(()) => {
                self.last_action_error = None;
                if key == APPLET_POWER {
                    self.sync_power_step(now_ms);
                }
            }
            Err(message) => {
                self.last_action_error = Some(format!("{key}: {message}"));
            }
        }
        self.sync_visibility();
        self.refresh_live_samples(now_ms);
    }

    fn sync_power_step(&mut self, now_ms: u64) -> bool {
        let now = now_ms as f64;
        let duration = self.config.timing.external_change.max(0.0);
        let step = &mut self.models.power.step;
        if step.target.abs() > 0.001 || step.display.abs() > 0.001 {
            step.start_external(0, now, duration);
            return true;
        }
        false
    }

    pub fn applet_visible(&self, name: &str) -> bool {
        self.row
            .entry(name)
            .is_some_and(|entry| !entry.hidden && (!entry.suppressed || entry.appear > 0.001))
    }

    pub fn visible_names(&self) -> Vec<String> {
        let mut names: Vec<(String, f64)> = self
            .row
            .entries()
            .iter()
            .filter(|entry| !entry.hidden && (!entry.suppressed || entry.appear > 0.001))
            .map(|entry| (entry.name.clone(), entry.slot))
            .collect();
        names.sort_by(|a, b| a.1.total_cmp(&b.1));
        names.into_iter().map(|(name, _)| name).collect()
    }

    pub fn panel_name(&self) -> Option<&str> {
        self.panel_hub.current()
    }

    pub fn step_display(&self, key: &str) -> Option<f64> {
        self.models.step_live(key).map(|step| step.display)
    }

    pub fn debug_snapshot(&self) -> String {
        let visible = self.visible_names().join(",");
        let hidden = self
            .row
            .applets()
            .iter()
            .filter(|key| !self.applet_visible(key))
            .cloned()
            .collect::<Vec<_>>()
            .join(",");
        let errors = self.last_action_error.clone().unwrap_or_default();
        format!(
            "applets={} visible=[{}] hidden=[{}] panel={:?} error={}",
            self.row.applets().join(","),
            visible,
            hidden,
            self.panel_name(),
            errors
        )
    }
}

fn volume_state_from_backend(backend: &mut Backend) -> Option<VolumeState> {
    match backend.call(APPLET_VOLUME, "volumeState", &[]) {
        AppletEnvelope::Ok(value) => {
            Some(VolumeState::from_json(&value).unwrap_or_else(no_sink_state))
        }
        AppletEnvelope::Error(_) => None,
    }
}

fn offset_region(
    region: &tinshell_window::InputRegion,
    (ox, oy): (f64, f64),
) -> tinshell_window::InputRegion {
    let mut out = tinshell_window::InputRegion::new();
    for rect in region.rects() {
        out.add(tinshell_window::RectI::new(
            rect.x + ox.round() as i32,
            rect.y + oy.round() as i32,
            rect.width,
            rect.height,
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use serde_json::json;

    use crate::app::DockApp;
    use tinshell_app::AppIdentity;
    use tinshell_applets::domains::Domain;
    use tinshell_applets::remote::RemoteDomain;
    use tinshell_ipc::applets::AppletError;
    use tinshell_paths::{MapEnv, Paths};

    struct ProbeDomain;
    impl Domain for ProbeDomain {
        fn name(&self) -> &'static str {
            "probe"
        }
        fn members(&self) -> &'static [&'static str] {
            &["echo"]
        }
        fn call(&mut self, _member: &str, args: &[Value]) -> Result<Value, AppletError> {
            Ok(json!({"args": args}))
        }
    }

    struct DuckDomain;
    impl Domain for DuckDomain {
        fn name(&self) -> &'static str {
            "battery"
        }
        fn members(&self) -> &'static [&'static str] {
            &["batteryState"]
        }
        fn call(&mut self, _member: &str, _args: &[Value]) -> Result<Value, AppletError> {
            Ok(json!({"percentage": 80, "status": "Discharging", "wattage": null}))
        }
    }

    fn dev_env(label: &str) -> (tinshell_app::AppEnv, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("tinshell-dock-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("runtime")).unwrap();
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
        let env = tinshell_app::AppEnv {
            identity: AppIdentity::development("dock", "dock"),
            paths,
        };
        (env, dir)
    }

    #[test]
    fn dock_mount_serves_the_session_applets_socket() {
        let (env, dir) = dev_env("sock");
        let socket = env.paths.applets_socket.clone();
        std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
        let mut backend = Backend::empty();
        backend.register_domain(Box::new(ProbeDomain));
        let mut app = DockApp::mount_with_backend(env, &[], backend).unwrap();
        let socket_meta = std::fs::symlink_metadata(&socket).unwrap();
        assert!(
            socket_meta.file_type().is_socket(),
            "dock binds the applets socket at mount"
        );
        let mode = socket_meta.permissions().mode() & 0o777;
        assert_eq!(mode, 0o660);
        let client_socket = socket.clone();
        let (tx, rx) = mpsc::channel();
        let handle = std::thread::spawn(move || {
            let mut domain = RemoteDomain::new("probe", &["echo"], client_socket);
            let result = domain.call("echo", &[json!(7)]);
            let _ = tx.send(result.map_err(|error| error.message));
        });
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut result = None;
        while Instant::now() < deadline && result.is_none() {
            app.poll_applets_socket();
            if let Ok(reply) = rx.try_recv() {
                result = Some(reply);
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        handle.join().unwrap();
        assert_eq!(result.expect("socket reply"), Ok(json!({"args": [7]})));
        drop(app);
        assert!(!socket.exists(), "dropping the dock removes its socket");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn strip_blur_region_covers_only_the_pill_band() {
        let (env, dir) = dev_env("blur");
        let mut backend = Backend::empty();
        backend.register_domain(Box::new(DuckDomain));
        backend.register_domain(Box::new(ProbeDomain));
        let engine = AppletEngine::new_with_applets(
            DockConfig::default(),
            Some(vec!["battery".to_string()]),
            "bottom-middle",
            (1440.0, 900.0),
            backend,
            Arc::new(crate::runner::SystemRunner),
            env.paths.home.clone(),
        );
        let blur = engine.blur_region();
        assert!(!blur.is_empty());
        assert_eq!(blur, engine.input_region());
        for rect in blur.rects() {
            assert!(rect.y >= 780, "blur rect {rect:?} outside bottom pill band");
            assert!(rect.y + rect.height <= 900);
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
