use super::*;
use crate::config::{
    APPLET_BATTERY, APPLET_BLUETOOTH, APPLET_BRIGHTNESS, APPLET_OVERFLOW, APPLET_PERFORMANCE,
    APPLET_POWER, APPLET_SCREENGRAB, APPLET_VOLUME, APPLET_WIFI, APPLET_WORKSPACES,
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
        if self.apply_wifi_update(update, &config, now_ms) {
            return;
        }
        if self.apply_bluetooth_update(update, &config, now, now_ms) {
            return;
        }
        if self.apply_system_update(update, &config, now, now_ms) {
            return;
        }
        for applet in &mut self.mounted_applets {
            applet.on_backend_update(update);
        }
    }
    fn apply_wifi_update(
        &mut self,
        update: &BackendUpdate,
        config: &DockConfig,
        now_ms: u64,
    ) -> bool {
        match update.member.as_str() {
            "subscribeWifiStatus" if update.domain == APPLET_WIFI => {
                self.models.refresh_group(
                    &mut self.backend,
                    config,
                    APPLET_WIFI,
                    now_ms,
                    None,
                    None,
                );
                if self.menus.open == Some(MenuKind::Wifi) {
                    self.models.refresh_wifi_menu(&mut self.backend);
                }
            }
            "scanWifiNetworks" if update.domain == APPLET_WIFI => {
                self.models.apply_wifi_networks(&update.value);
            }
            "savedSsidList" if update.domain == APPLET_WIFI => {
                self.models.apply_wifi_saved(&update.value);
            }
            "wifiActionResult" if update.domain == APPLET_WIFI => {
                self.models.apply_wifi_action_result(
                    &update.value,
                    &mut self.backend,
                    config,
                    now_ms,
                );
                if self.menus.open == Some(MenuKind::Wifi) {
                    self.models.refresh_wifi_menu(&mut self.backend);
                }
            }
            "wifiStatus" if update.domain == APPLET_WIFI => {
                self.models.apply_wifi_status_update(
                    &update.value,
                    &mut self.backend,
                    config,
                    now_ms,
                );
                let _ = self.sync_model_visibility();
            }
            _ => return false,
        }
        self.refresh_live_samples();
        true
    }
    fn apply_bluetooth_update(
        &mut self,
        update: &BackendUpdate,
        config: &DockConfig,
        now: f64,
        now_ms: u64,
    ) -> bool {
        if update.domain != APPLET_BLUETOOTH {
            return false;
        }
        match update.member.as_str() {
            "subscribeBluetoothStatus" => {
                self.models.refresh_group(
                    &mut self.backend,
                    config,
                    APPLET_BLUETOOTH,
                    now_ms,
                    None,
                    None,
                );
                if self.menus.open == Some(MenuKind::Bluetooth) {
                    self.models.refresh_bluetooth_menu(&mut self.backend);
                }
            }
            "bluetoothStatus" => {
                self.models
                    .apply_bluetooth_status_update(&update.value, config, now);
                let _ = self.sync_model_visibility();
            }
            "adapterDiscovering" => {
                if let Some(discovering) = update.value.as_bool() {
                    self.models
                        .apply_bluetooth_discovering(discovering, config, now);
                    let _ = self.sync_model_visibility();
                }
            }
            "adapterExists" => {
                if let Some(exists) = update.value.as_bool() {
                    self.models.apply_bluetooth_adapter_exists(
                        exists,
                        &mut self.backend,
                        config,
                        now,
                    );
                    let _ = self.sync_model_visibility();
                }
            }
            "listBluetoothDevices" => {
                self.models.apply_bluetooth_devices(&update.value);
            }
            "bluetoothActionResult" => {
                self.models.apply_bluetooth_action_result(
                    &update.value,
                    &mut self.backend,
                    config,
                    now,
                );
            }
            _ => return false,
        }
        self.refresh_live_samples();
        true
    }
    fn apply_system_update(
        &mut self,
        update: &BackendUpdate,
        config: &DockConfig,
        now: f64,
        now_ms: u64,
    ) -> bool {
        let refresh = match (update.domain.as_str(), update.member.as_str()) {
            (APPLET_WORKSPACES, "onWorkspaceEvents") => {
                Some(self.apply_workspace_events(update, config, now, now_ms))
            }
            ("power-profile", "onProfileChanged") => {
                self.refresh_applet_group(APPLET_PERFORMANCE, config, now_ms, false);
                Some(true)
            }
            ("tablet", "onTabletChange") => Some(self.apply_tablet_change(update)),
            (APPLET_POWER, "isInhibitActive") => Some(self.apply_inhibit_status(update)),
            ("notifications", "isDndEnabled") | ("notifications", "dndEnabled") => {
                Some(self.apply_dnd_update(update))
            }
            (APPLET_POWER, "powerActionResult") => Some(self.apply_power_action_result(update)),
            ("mpris", "mprisState") => {
                self.models.apply_media_update(&update.value, config, now);
                Some(true)
            }
            (APPLET_BATTERY, "chargeThresholdStore.changed")
            | (APPLET_BATTERY, "pluggedSinceStore.changed") => {
                self.refresh_panel_applet_group(APPLET_BATTERY, config, now_ms);
                Some(true)
            }
            (APPLET_SCREENGRAB, "recordingState") => Some(self.apply_recording_update(update, now)),
            (APPLET_SCREENGRAB, "showDockState") => {
                self.sync_capture_visibility(now);
                Some(true)
            }
            ("tlp", "tlpProfile") => {
                self.refresh_panel_applet_group(APPLET_PERFORMANCE, config, now_ms);
                self.refresh_panel_applet_group(APPLET_BATTERY, config, now_ms);
                Some(true)
            }
            ("power-profile", "readProfile") => {
                self.refresh_panel_applet_group(APPLET_PERFORMANCE, config, now_ms);
                Some(true)
            }
            _ => None,
        };
        let Some(refresh) = refresh else {
            return false;
        };
        if refresh {
            self.refresh_live_samples();
        }
        true
    }
    fn apply_workspace_events(
        &mut self,
        update: &BackendUpdate,
        config: &DockConfig,
        now: f64,
        now_ms: u64,
    ) -> bool {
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
                .apply(reading, now, config, false, false);
        } else {
            self.models.refresh_group(
                &mut self.backend,
                config,
                APPLET_WORKSPACES,
                now_ms,
                None,
                None,
            );
        }
        true
    }
    fn apply_tablet_change(&mut self, update: &BackendUpdate) -> bool {
        let tablet = update
            .value
            .get("event")
            .and_then(Value::as_array)
            .and_then(|events| events.first())
            .and_then(Value::as_bool);
        let Some(tablet) = tablet else {
            return false;
        };
        self.models.tablet = tablet;
        self.models.tablet_seeded = true;
        self.models.keyboard.tablet_active = tablet;
        if tablet && self.models.keyboard.show_mode.is_empty() {
            self.models.keyboard.show_mode = "auto".to_string();
        }
        self.sync_model_visibility();
        true
    }
    fn apply_inhibit_status(&mut self, update: &BackendUpdate) -> bool {
        let Some(active) = update.value.as_bool() else {
            return false;
        };
        self.models.lock_session.apply_inhibit_status(active, true);
        let _ = self.sync_model_visibility();
        true
    }
    fn apply_dnd_update(&mut self, update: &BackendUpdate) -> bool {
        let Some(enabled) = update.value.as_bool() else {
            return false;
        };
        self.models.lock_session.apply_dnd_state(enabled);
        true
    }
    fn apply_power_action_result(&mut self, update: &BackendUpdate) -> bool {
        if update.value.get("action").and_then(Value::as_str) != Some("inhibit") {
            return false;
        }
        let ok = update
            .value
            .get("ok")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let inhibit = update.value.get("inhibit").and_then(Value::as_bool);
        self.models.lock_session.resolve_inhibit_result(ok, inhibit);
        let _ = self.sync_model_visibility();
        true
    }
    fn apply_recording_update(&mut self, update: &BackendUpdate, now: f64) -> bool {
        let recording = update
            .value
            .get("recording")
            .and_then(Value::as_bool)
            .or_else(|| update.value.as_bool());
        let Some(recording) = recording else {
            return false;
        };
        self.models.apply_recording_state(recording, now);
        let _ = self.sync_model_visibility();
        true
    }
    fn refresh_applet_group(
        &mut self,
        applet: &str,
        config: &DockConfig,
        now_ms: u64,
        panel_scoped: bool,
    ) {
        let panel_name = if panel_scoped {
            self.live.panel.name.as_deref()
        } else {
            None
        };
        self.models
            .refresh_group(&mut self.backend, config, applet, now_ms, panel_name, None);
    }
    fn refresh_panel_applet_group(&mut self, applet: &str, config: &DockConfig, now_ms: u64) {
        self.refresh_applet_group(applet, config, now_ms, true);
    }
    /// Apply a volume reading to the live volume applet state.
    pub fn apply_volume_state(&mut self, state: &VolumeState, now_ms: f64) {
        let config = self.typed_config.clone();
        if crate::applet_engine::apply_volume_reading(
            &mut self.live,
            &mut self.live_commits,
            state,
            now_ms,
            &config,
        ) {
            self.refresh_live_samples();
        }
    }
    /// Apply a brightness reading to the live brightness applet state.
    pub fn apply_brightness_screen(&mut self, screen: f64, now_ms: f64) {
        let config = self.typed_config.clone();
        if crate::applet_engine::apply_brightness_reading(
            &mut self.live,
            &mut self.live_commits,
            screen,
            now_ms,
            &config,
        ) {
            self.refresh_live_samples();
        }
    }
    /// Rebuild render samples for every applet from the current live frame.
    pub fn refresh_live_samples(&mut self) {
        self.sample_refresh_count = self.sample_refresh_count.wrapping_add(1);
        let now = self.current_host_now_ms();
        let config = &self.typed_config;
        let panel_growth_for = |key: &str| {
            let row_open = self.row.entry(key).is_some_and(|entry| entry.panel_open);
            if row_open {
                self.live.panel_growth(key)
            } else {
                None
            }
        };
        let mut fresh = crate::applet_engine::collect_live_samples(
            &self.row,
            &self.live,
            &self.models,
            config,
            now as f64,
        );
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
