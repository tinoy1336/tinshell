use super::*;
use crate::config::{
    APPLET_BATTERY, APPLET_BLUETOOTH, APPLET_KEYBOARD, APPLET_LOCK_SESSION, APPLET_MEDIA,
    APPLET_OVERFLOW, APPLET_PERFORMANCE, APPLET_POWER, APPLET_SCREENGRAB, APPLET_WIFI,
    APPLET_WORKSPACES,
};

impl LiveModels {
    /// One-line debug snapshot for an applet backed by the live models.
    pub fn debug_line(&self, name: &str) -> Option<String> {
        match name {
            APPLET_BATTERY => Some(format!(
                "battery percentage={:.1} status={} wattage={:?} cap={:?} verified={} counter={:?} value={:.1} display={:.1} target={:.1} usable={} pluggedIdle={}",
                self.battery.percentage,
                self.battery.status,
                self.battery.wattage,
                self.battery.cap,
                self.battery.cap_verified,
                self.battery.counter,
                self.battery.slider.current(false),
                self.battery.slider.display,
                self.battery.slider.target,
                self.battery.slider.reading,
                self.battery.plugged_idle
            )),
            APPLET_WORKSPACES => Some(format!(
                "workspaces active={} value={:.1} display={:.1} target={:.1}",
                self.workspaces.active,
                self.workspaces.slider.current(false),
                self.workspaces.slider.display,
                self.workspaces.slider.target
            )),
            APPLET_PERFORMANCE => Some(format!(
                "performance cpu={:.1} ram={:.1} gpu={:?} vram={:?} gpuStatus={:?} gpuSpinner={} temp={:?} gpuState={} profile={} auto={} step={:.1} spin={:?}",
                self.performance.cpu,
                self.performance.ram,
                self.performance.gpu_smoother.display_value(),
                self.performance.vram_smoother.display_value(),
                self.performance.gpu_status,
                self.performance.gpu_spinner.is_active(),
                self.performance.temp,
                self.performance.gpu_colour,
                self.performance.profile,
                self.performance.auto_mode,
                self.performance.step.display,
                self.performance.step.spin_index
            )),
            APPLET_MEDIA => Some(format!(
                "media playing={} noPlayer={} player={} lengthUs={} progress={:.3} hidden={} step={:.1}",
                self.media.playing,
                self.media.no_player,
                self.media.player,
                self.media.length_us,
                self.media.progress(self.now_ms),
                self.media.hidden,
                self.media.step.display
            )),
            APPLET_WIFI => Some(format!(
                "wifi enabled={} connected={} signal={} connectivity={} glyph={} scanning={} hidden={} step={:.1} downRing={:.1} upRing={:.1}",
                self.wifi.enabled,
                self.wifi.connected,
                self.wifi.signal,
                self.wifi.connectivity,
                self.wifi.glyph_name(),
                self.wifi.scanning,
                self.wifi.hidden,
                self.wifi.step.display,
                self.wifi.down_ring,
                self.wifi.up_ring
            )),
            APPLET_BLUETOOTH => Some(format!(
                "bluetooth enabled={} connected={} discovering={} glyph={} hidden={} step={:.1} downRing={:.1} upRing={:.1}",
                self.bluetooth.enabled,
                self.bluetooth.connected,
                self.bluetooth.discovering,
                self.bluetooth.glyph_name(),
                self.bluetooth.hidden,
                self.bluetooth.step.display,
                self.bluetooth.down_ring,
                self.bluetooth.up_ring
            )),
            APPLET_SCREENGRAB => Some(format!(
                "screengrab recording={} blinkMs={:.0} hidden={} attention={} step={:.1}",
                self.screengrab.recording,
                self.screengrab.blink_ms,
                self.screengrab.hidden,
                self.screengrab.attention,
                self.screengrab.step.display
            )),
            APPLET_POWER => Some(format!(
                "power uptime={:?} text={:?} step={:.1}",
                self.power.uptime, self.power.text, self.power.step.display
            )),
            APPLET_KEYBOARD => Some(format!(
                "keyboard showMode={} tabletActive={} enabled={} step={:.1}",
                self.keyboard.show_mode,
                self.keyboard.tablet_active,
                self.keyboard.enabled,
                self.keyboard.step.display
            )),
            APPLET_LOCK_SESSION => Some(format!(
                "lockSession inhibit={} dndEnabled={} step={:.1}",
                self.lock_session.inhibit,
                self.lock_session.dnd_enabled,
                self.lock_session.step.display
            )),
            APPLET_OVERFLOW => Some(format!(
                "overflowStep value={:.1} target={:.1} spin={:?} tablet={} seeded={}",
                self.overflow.display,
                self.overflow.target,
                self.overflow.spin_index,
                self.tablet,
                self.tablet_seeded
            )),
            _ => None,
        }
    }
    /// Schedule the media applet hide after a no-player reading. Repeated
    /// no-player polls keep the first deadline; returning media cancels it.
    pub(super) fn mark_media_absent(&mut self, now: f64) {
        if self.media.no_player && self.media.hidden {
            return;
        }
        if self.media.hide_deadline_ms.is_none() {
            self.media.hide_deadline_ms = Some(now + MEDIA_HIDE_GRACE_MS);
        }
    }
    fn commit_media_absent(&mut self) {
        self.media.hide_deadline_ms = None;
        self.media.no_player = true;
        self.media.playing = false;
        self.media.despawned = true;
        self.media.hidden = true;
        self.media.last_active_ms = None;
        self.media.idle_overflowed = false;
        self.media.position_us = 0;
        self.media.length_us = 0;
        self.media.progress_next_ms = None;
        self.media.seek_motion = None;
    }
    pub(super) fn tick_media_hide(&mut self, now: f64) {
        if let Some(deadline) = self.media.hide_deadline_ms
            && now >= deadline
        {
            self.commit_media_absent();
        }
    }
    /// Apply one MPRIS state value from a poll or pushed event.
    pub fn apply_media_update(&mut self, value: &Value, _config: &DockConfig, now: f64) {
        let Some(state) = value
            .get("event")
            .and_then(Value::as_array)
            .and_then(|events| events.first().cloned())
            .or_else(|| value.get("event").is_none().then_some(value.clone()))
        else {
            return;
        };
        let no_player = state
            .get("noPlayer")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let playing = state
            .get("playing")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if no_player {
            self.mark_media_absent(now);
            return;
        }
        self.media.hide_deadline_ms = None;
        let had_reading = !self.media.no_player
            && self.media.length_us > 0
            && self.media.sampled_at_ms.is_finite();
        let previous_position_us = self.media.position_us;
        let previous_sampled_at_ms = self.media.sampled_at_ms;
        let previous_playing = self.media.playing;
        let previous_progress = self.media.progress(now);
        let was_playing = self.media.playing;
        self.media.no_player = false;
        self.media.despawned = false;
        self.media.playing = playing;
        self.media.player = state
            .get("player")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        self.media.title = state
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        self.media.artist = state
            .get("artist")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        self.media.position_us = state.get("positionUs").and_then(Value::as_i64).unwrap_or(0);
        self.media.length_us = state.get("lengthUs").and_then(Value::as_i64).unwrap_or(0);
        self.media.sampled_at_ms = now;
        if self.media.length_us <= 0 {
            self.media.seek_motion = None;
        }
        if had_reading && self.media.length_us > 0 {
            let elapsed_us = if previous_playing {
                ((now - previous_sampled_at_ms).max(0.0) * 1000.0) as i64
            } else {
                0
            };
            let expected_us = previous_position_us.saturating_add(elapsed_us);
            let jump_us = self.media.position_us.saturating_sub(expected_us);
            let target_progress = self.media.raw_progress(now);
            if jump_us.abs() >= MEDIA_SEEK_DISCONTINUITY_US
                && (target_progress - previous_progress).abs() > 1e-4
            {
                self.media.seek_motion = Some(MediaSeekMotion {
                    direction: if jump_us > 0 {
                        MediaSeekDirection::Forward
                    } else {
                        MediaSeekDirection::Backward
                    },
                    from: previous_progress,
                    to: target_progress,
                    start_ms: now,
                    dur_ms: MEDIA_SEEK_SWEEP_MS,
                });
            }
        }
        if playing {
            self.media.last_active_ms = Some(now);
            self.media.idle_overflowed = false;
            self.media.hidden = false;
        } else {
            if was_playing || self.media.last_active_ms.is_none() {
                self.media.last_active_ms = Some(now);
            }
            if !self.media.idle_overflowed {
                self.media.hidden = false;
            }
        }
    }
    pub(super) fn apply_wifi_status_fields(&mut self, value: &Value) {
        if let Some(enabled) = value.get("enabled").and_then(Value::as_bool) {
            self.wifi.enabled = enabled;
        }
        if let Some(connected) = value.get("connected").and_then(Value::as_bool) {
            self.wifi.connected = connected;
        }
        if let Some(signal) = value.get("signal").and_then(Value::as_i64) {
            self.wifi.signal = signal;
        }
        if let Some(connectivity) = value.get("connectivity").and_then(Value::as_str) {
            self.wifi.connectivity = connectivity.to_string();
        }
        if !self.wifi.enabled {
            self.wifi.networks.clear();
            self.wifi.saved.clear();
            self.wifi.scanned = false;
            self.wifi.scanning = false;
            self.wifi.menu_scan = false;
            self.wifi.scan_deadline_ms = None;
            self.wifi.password_for = None;
            self.wifi.password_buffer.set_text("");
            self.wifi.password_visible = false;
        }
    }
    pub(super) fn parse_wifi_networks(items: Vec<Value>) -> Vec<crate::menu::WifiNet> {
        items
            .into_iter()
            .filter_map(|item| {
                Some(crate::menu::WifiNet {
                    ssid: item.get("ssid")?.as_str()?.to_string(),
                    signal: item.get("signal")?.as_i64()?,
                    security: item
                        .get("security")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    in_use: item.get("inUse").and_then(Value::as_bool).unwrap_or(false),
                })
            })
            .collect()
    }
    pub(super) fn parse_saved_ssids(items: Vec<Value>) -> Vec<String> {
        items
            .into_iter()
            .filter_map(|item| item.as_str().map(str::to_string))
            .collect()
    }
    pub(super) fn apply_wifi_networks_list(&mut self, networks: Vec<crate::menu::WifiNet>) {
        self.wifi.networks = networks;
        if let Some(ssid) = &self.wifi.password_for
            && !self.wifi.networks.iter().any(|net| &net.ssid == ssid)
        {
            self.wifi.password_for = None;
            self.wifi.password_buffer.set_text("");
            self.wifi.password_visible = false;
        }
    }
    /// Apply a pushed scan result and finish the scan indicator.
    pub fn apply_wifi_networks(&mut self, value: &Value) {
        let Some(items) = value.as_array().cloned() else {
            return;
        };
        let networks = Self::parse_wifi_networks(items);
        self.apply_wifi_networks_list(networks);
        self.wifi.scanned = true;
        self.wifi.scanning = false;
        self.wifi.scan_deadline_ms = None;
    }
    /// Apply a pushed saved-network list.
    pub fn apply_wifi_saved(&mut self, value: &Value) {
        if let Some(items) = value.as_array().cloned() {
            self.wifi.saved = Self::parse_saved_ssids(items);
        }
    }
    /// Apply a completed Wi-Fi action result delivered as an event.
    pub fn apply_wifi_action_result(
        &mut self,
        value: &Value,
        backend: &mut Backend,
        config: &DockConfig,
        now_ms: u64,
    ) {
        let action = value
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let ok = value.get("ok").and_then(Value::as_bool).unwrap_or(false);
        let error = value
            .get("error")
            .and_then(Value::as_str)
            .map(str::to_string);
        let pending_ssid = self.wifi.pending_ssid.take();
        let pending_security = std::mem::take(&mut self.wifi.pending_security);
        let pending_password = std::mem::take(&mut self.wifi.pending_password);
        self.wifi.pending_action = None;
        self.wifi.connecting = None;
        if ok {
            self.wifi.menu_error = None;
            self.refresh_wifi(backend, config, now_ms as f64);
            return;
        }
        if action == "connect"
            && !pending_password
            && !pending_security.is_empty()
            && let Some(ssid) = pending_ssid
            && !ssid.is_empty()
        {
            self.wifi.password_for = Some(ssid);
            self.wifi.password_buffer.set_text("");
            self.wifi.password_visible = false;
            self.wifi.menu_error = None;
            return;
        }
        let fallback = match action.as_str() {
            "connect" => "Connection failed",
            "disconnect" => "Disconnect failed",
            "forget" => "Forget failed",
            _ => "Wi-Fi action failed",
        };
        self.wifi.menu_error = Some(error.unwrap_or_else(|| fallback.to_string()));
    }
    pub(super) fn apply_wifi_snapshot_fields(&mut self, value: &Value) {
        if let Some(status) = value.get("status").filter(|status| status.is_object()) {
            self.apply_wifi_status_fields(status);
        } else {
            self.apply_wifi_status_fields(value);
        }
        if !self.wifi.enabled {
            return;
        }
        if let Some(networks) = value.get("networks").and_then(Value::as_array) {
            let parsed = Self::parse_wifi_networks(networks.clone());
            let scanning = value
                .get("scanning")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if !parsed.is_empty() {
                self.apply_wifi_networks_list(parsed);
                self.wifi.scanned = true;
            } else if !scanning {
                self.apply_wifi_networks_list(parsed);
            }
        }
        if let Some(saved) = value.get("saved").and_then(Value::as_array) {
            self.wifi.saved = Self::parse_saved_ssids(saved.clone());
        }
        if let Some(scanning) = value.get("scanning").and_then(Value::as_bool) {
            self.wifi.scanning = scanning;
            if scanning && self.wifi.networks.is_empty() {
                self.wifi.scanned = false;
            }
        }
        if let Some(pending) = value.get("pendingAction").and_then(Value::as_str) {
            let pending = pending.strip_suffix("Wifi").unwrap_or(pending).to_string();
            self.wifi.pending_action = Some(pending);
            if self.wifi.connecting.is_none() {
                self.wifi.connecting = Some(String::new());
            }
        }
    }
    /// Apply a pushed wifiStatus value without another backend query.
    pub fn apply_wifi_status_update(
        &mut self,
        value: &Value,
        backend: &mut Backend,
        config: &DockConfig,
        now_ms: u64,
    ) {
        self.now_ms = now_ms as f64;
        self.apply_wifi_status_fields(value);
        self.finish_wifi_refresh(backend, config, now_ms as f64);
    }
    /// Apply a pushed Bluetooth status without another backend query.
    pub fn apply_bluetooth_status_update(&mut self, value: &Value, config: &DockConfig, now: f64) {
        let _ = self.bluetooth.apply_status(value, true);
        self.finish_bluetooth_refresh(config, now);
    }
    /// Apply a pushed Bluetooth device list.
    pub fn apply_bluetooth_devices(&mut self, value: &Value) {
        let Some(items) = value.as_array() else {
            return;
        };
        if !self.bluetooth.enabled {
            self.bluetooth.devices.clear();
            return;
        }
        self.bluetooth.devices = items
            .iter()
            .filter_map(|item| {
                Some(crate::menu::BtDevice {
                    path: item.get("path")?.as_str()?.to_string(),
                    name: item.get("name")?.as_str()?.to_string(),
                    icon: item
                        .get("icon")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    connected: item
                        .get("connected")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    paired: item.get("paired").and_then(Value::as_bool).unwrap_or(false),
                    trusted: item
                        .get("trusted")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                })
            })
            .collect();
    }
    /// Apply a pushed adapter presence flag and update restore state.
    pub fn apply_bluetooth_adapter_exists(
        &mut self,
        exists: bool,
        backend: &mut Backend,
        config: &DockConfig,
        now: f64,
    ) {
        self.bluetooth.adapter_exists = Some(exists);
        if !exists {
            self.bluetooth.restore_settled = true;
            if self.bluetooth.pending_toggle.is_none() {
                self.bluetooth.enabled = false;
            }
            self.bluetooth.connected = false;
            self.finish_bluetooth_refresh(config, now);
            return;
        }
        if !self.bluetooth.restore_settled
            && let Some(enabled) = call_bool(
                backend,
                APPLET_BLUETOOTH,
                "bluetoothEnabledStore.get",
                &[Value::String("bluetoothEnabled".to_string())],
            )
        {
            if enabled != self.bluetooth.enabled {
                let _ = backend.call(
                    APPLET_BLUETOOTH,
                    "setBluetoothEnabled",
                    &[Value::Bool(enabled)],
                );
            }
            self.bluetooth.restore_settled = true;
        }
    }
    /// Apply a pushed discovering flag.
    pub fn apply_bluetooth_discovering(
        &mut self,
        discovering: bool,
        config: &DockConfig,
        now: f64,
    ) {
        self.bluetooth.discovering = discovering && self.bluetooth.enabled;
        self.finish_bluetooth_refresh(config, now);
    }
    /// Apply a completed Bluetooth action result delivered as an event.
    pub fn apply_bluetooth_action_result(
        &mut self,
        value: &Value,
        backend: &mut Backend,
        config: &DockConfig,
        now: f64,
    ) {
        let action = value
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let ok = value.get("ok").and_then(Value::as_bool).unwrap_or(false);
        let error = value
            .get("error")
            .and_then(Value::as_str)
            .map(str::to_string);
        if action == "setEnabled" {
            let reported = value.get("enabled").and_then(Value::as_bool);
            if let Some(desired) = self.bluetooth.pending_toggle {
                if reported.is_some_and(|enabled| enabled != desired) {
                    return;
                }
                if ok {
                    if let Some(enabled) = reported {
                        self.bluetooth.enabled = enabled;
                    }
                    self.bluetooth.menu_error = None;
                    self.finish_bluetooth_refresh(config, now);
                } else {
                    self.bluetooth.rollback_toggle();
                    self.bluetooth.menu_error =
                        Some(error.unwrap_or_else(|| "Bluetooth toggle failed".into()));
                    self.refresh_bluetooth(backend, config, now);
                }
                return;
            }
            if !ok {
                self.bluetooth.menu_error =
                    Some(error.unwrap_or_else(|| "Bluetooth toggle failed".into()));
            }
            self.refresh_bluetooth(backend, config, now);
            return;
        }
        let pending_path = self.bluetooth.pending_path.take();
        let then_connect = std::mem::take(&mut self.bluetooth.pending_then_connect);
        self.bluetooth.pending_action = None;
        self.bluetooth.busy_path = None;
        if ok && action == "pairDevice" && then_connect {
            if let Some(path) = pending_path {
                self.bluetooth.busy_path = Some(path.clone());
                self.bluetooth.pending_action = Some("connectDevice".to_string());
                self.bluetooth.pending_path = Some(path.clone());
                let result =
                    backend.call(APPLET_BLUETOOTH, "connectDevice", &[Value::String(path)]);
                if !matches!(&result, AppletEnvelope::Ok(value) if value.get("pending").and_then(Value::as_bool) == Some(true))
                {
                    self.bluetooth.pending_action = None;
                    self.bluetooth.busy_path = None;
                    let (ok, error) = crate::app::connect_result(result);
                    if !ok {
                        self.bluetooth.menu_error =
                            Some(error.unwrap_or_else(|| "Connection failed".into()));
                    }
                }
            }
        } else if ok {
            self.bluetooth.menu_error = None;
        } else {
            let fallback = match action.as_str() {
                "startDiscovery" | "stopDiscovery" => "Discovery failed",
                "disconnectDevice" => "Disconnect failed",
                "removeDevice" => "Forget failed",
                "pairDevice" => "Pairing failed",
                _ => "Connection failed",
            };
            self.bluetooth.menu_error = Some(error.unwrap_or_else(|| fallback.to_string()));
        }
        let _ = (config, now);
    }
    /// Apply recording state from a pushed event or the safety poll.
    pub fn apply_recording_state(&mut self, recording: bool, now: f64) {
        if recording && !self.screengrab.recording {
            self.screengrab.start_ms = Some(now);
        }
        if !recording {
            self.screengrab.start_ms = None;
        }
        self.screengrab.recording = recording;
        self.screengrab.hidden = !recording;
        self.screengrab.attention = recording;
    }
    /// True when a safety poll observed the recorder stop on its own.
    pub fn screengrab_recording_ended(&self, backend: &mut Backend) -> bool {
        let recording = call_bool(backend, APPLET_SCREENGRAB, "isRecording", &[]).unwrap_or(false);
        self.screengrab.recording && !recording
    }
}
