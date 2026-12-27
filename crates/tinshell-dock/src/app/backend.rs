use super::*;
use crate::config::{
    APPLET_BATTERY, APPLET_BLUETOOTH, APPLET_BRIGHTNESS, APPLET_KEYBOARD, APPLET_LOCK_SESSION,
    APPLET_MEDIA, APPLET_OVERFLOW, APPLET_PERFORMANCE, APPLET_POWER, APPLET_SCREENGRAB,
    APPLET_VOLUME, APPLET_WIFI, APPLET_WORKSPACES,
};

impl DockApp {
    /// Read one applet's live reading through the backend domain.
    pub fn refresh_applet_backend(&mut self, key: &str, now_ms: u64) {
        let now = now_ms as f64;
        match key {
            APPLET_VOLUME => {
                let state = match self.backend.call(APPLET_VOLUME, "volumeState", &[]) {
                    AppletEnvelope::Ok(value) => {
                        VolumeState::from_json(&value).unwrap_or_else(no_sink_state)
                    }
                    AppletEnvelope::Error(_) => no_sink_state(),
                };
                self.apply_volume_state(&state, now);
            }
            APPLET_BRIGHTNESS => {
                let screen = match self.backend.call(APPLET_BRIGHTNESS, "brightnessState", &[]) {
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
    pub(super) fn apply_backend_update(&mut self, update: &BackendUpdate, now_ms: u64) {
        let now = now_ms as f64;
        if update.domain == APPLET_VOLUME
            && update.member == "volumeState"
            && let Some(state) = VolumeState::from_json(&update.value)
        {
            self.apply_volume_state(&state, now);
            return;
        }
        if update.domain == APPLET_BRIGHTNESS
            && update.member == "brightnessState"
            && let Some(screen) = brightness_screen_from_json(&update.value)
        {
            self.apply_brightness_screen(screen, now);
            return;
        }
        let config = self.typed_config.clone();
        match (update.domain.as_str(), update.member.as_str()) {
            (APPLET_WORKSPACES, "onWorkspaceEvents") => {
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
                        APPLET_WORKSPACES,
                        now_ms,
                        None,
                        None,
                    );
                }
                self.refresh_live_samples();
                return;
            }
            (APPLET_WIFI, "subscribeWifiStatus") => {
                self.models.refresh_group(
                    &mut self.backend,
                    &config,
                    APPLET_WIFI,
                    now_ms,
                    None,
                    None,
                );
                if self.menus.open == Some(MenuKind::Wifi) {
                    self.models.refresh_wifi_menu(&mut self.backend);
                }
                self.refresh_live_samples();
                return;
            }
            (APPLET_WIFI, "scanWifiNetworks") => {
                self.models.apply_wifi_networks(&update.value);
                self.refresh_live_samples();
                return;
            }
            (APPLET_WIFI, "savedSsidList") => {
                self.models.apply_wifi_saved(&update.value);
                self.refresh_live_samples();
                return;
            }
            (APPLET_WIFI, "wifiActionResult") => {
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
            (APPLET_BLUETOOTH, "subscribeBluetoothStatus") => {
                self.models.refresh_group(
                    &mut self.backend,
                    &config,
                    APPLET_BLUETOOTH,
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
            (APPLET_BLUETOOTH, "bluetoothStatus") => {
                self.models
                    .apply_bluetooth_status_update(&update.value, &config, now);
                let _ = self.sync_model_visibility();
                self.refresh_live_samples();
                return;
            }
            (APPLET_BLUETOOTH, "adapterDiscovering") => {
                if let Some(discovering) = update.value.as_bool() {
                    self.models
                        .apply_bluetooth_discovering(discovering, &config, now);
                    let _ = self.sync_model_visibility();
                    self.refresh_live_samples();
                }
                return;
            }
            (APPLET_BLUETOOTH, "adapterExists") => {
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
            (APPLET_BLUETOOTH, "listBluetoothDevices") => {
                self.models.apply_bluetooth_devices(&update.value);
                self.refresh_live_samples();
                return;
            }
            (APPLET_BLUETOOTH, "bluetoothActionResult") => {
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
                    APPLET_PERFORMANCE,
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
            (APPLET_POWER, "isInhibitActive") => {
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
            (APPLET_POWER, "powerActionResult") => {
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
            (APPLET_WIFI, "wifiStatus") => {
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
            (APPLET_BATTERY, "chargeThresholdStore.changed")
            | (APPLET_BATTERY, "pluggedSinceStore.changed") => {
                self.models.refresh_group(
                    &mut self.backend,
                    &config,
                    APPLET_BATTERY,
                    now_ms,
                    self.live.panel.name.as_deref(),
                    None,
                );
                self.refresh_live_samples();
                return;
            }
            (APPLET_SCREENGRAB, "recordingState") => {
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
            (APPLET_SCREENGRAB, "showDockState") => {
                self.sync_capture_visibility(now);
                self.refresh_live_samples();
                return;
            }
            ("tlp", "tlpProfile") => {
                self.models.refresh_group(
                    &mut self.backend,
                    &config,
                    APPLET_PERFORMANCE,
                    now_ms,
                    self.live.panel.name.as_deref(),
                    None,
                );
                self.models.refresh_group(
                    &mut self.backend,
                    &config,
                    APPLET_BATTERY,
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
                    APPLET_PERFORMANCE,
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
            .accept_reading(APPLET_VOLUME, state.volume, now_ms.max(0.0) as u64)
        {
            return;
        }
        let config = self.typed_config.clone();
        let panel_open = self.live.panel_open(APPLET_VOLUME);
        let panel_closing = self.live.is_closing(APPLET_VOLUME);
        match self.live.applet_mut(APPLET_VOLUME) {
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
                self.live.applets.insert(APPLET_VOLUME.to_string(), applet);
            }
        }
        self.refresh_live_samples();
    }
    /// Apply a brightness reading to the live brightness applet state.
    pub fn apply_brightness_screen(&mut self, screen: f64, now_ms: f64) {
        if !self
            .live_commits
            .accept_reading(APPLET_BRIGHTNESS, screen, now_ms.max(0.0) as u64)
        {
            return;
        }
        let config = self.typed_config.clone();
        let panel_open = self.live.panel_open(APPLET_BRIGHTNESS);
        let panel_closing = self.live.is_closing(APPLET_BRIGHTNESS);
        match self.live.applet_mut(APPLET_BRIGHTNESS) {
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
                self.live
                    .applets
                    .insert(APPLET_BRIGHTNESS.to_string(), applet);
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
                APPLET_VOLUME | APPLET_BRIGHTNESS => None,
                APPLET_BATTERY => {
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
                APPLET_WORKSPACES => {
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
        let overflow_growth = panel_growth_for(APPLET_OVERFLOW);
        let overflow_open = overflow_growth.is_some();
        fresh.push((
            APPLET_OVERFLOW.to_string(),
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
}

pub(super) fn poll_interval_ms(config: &DockConfig, key: &str) -> f64 {
    config
        .timing
        .poll
        .get(key)
        .copied()
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or(30_000.0)
}

/// Poll interval for one applet polling group.
pub(super) fn poll_job_interval_ms(config: &DockConfig, key: &str) -> f64 {
    let poll = |name: &str| poll_interval_ms(config, name);
    match key {
        APPLET_PERFORMANCE => poll("cpu").min(poll("ram")).min(poll("temp")),
        "performance.profile" => poll("tlp").min(poll("autoProfile")),
        APPLET_BATTERY => poll("batteryPower"),
        "battery.cap" => poll("chargeThreshold"),
        APPLET_WORKSPACES => config.timing.workspace_poll.max(200.0),
        APPLET_MEDIA => poll(APPLET_MEDIA),
        APPLET_WIFI => poll(APPLET_WIFI),
        "wifi.net" => 1500.0,
        APPLET_BLUETOOTH => poll(APPLET_BLUETOOTH),
        "bluetooth.net" => 1500.0,
        APPLET_SCREENGRAB => 500.0,
        APPLET_POWER => poll("uptime"),
        APPLET_KEYBOARD => 5000.0,
        APPLET_LOCK_SESSION => 1000.0,
        "tablet" => 1000.0,
        other => poll_interval_ms(config, other),
    }
}
