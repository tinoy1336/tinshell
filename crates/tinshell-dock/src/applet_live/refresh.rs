use super::*;
use crate::config::{
    APPLET_BATTERY, APPLET_BLUETOOTH, APPLET_KEYBOARD, APPLET_PERFORMANCE, APPLET_POWER,
    APPLET_SCREENGRAB, APPLET_WIFI, APPLET_WORKSPACES,
};

/// Minimum gap between GPU telemetry probes while the dGPU is active with no
/// reported load, so the driver can runtime-suspend between probes.
const GPU_IDLE_PROBE_COOLDOWN_MS: f64 = 30_000.0;
/// Retry cadence after a failed GPU telemetry call.
const GPU_PROBE_ERROR_RETRY_MS: f64 = 5_000.0;

impl LiveModels {
    pub(super) fn refresh_performance(
        &mut self,
        backend: &mut Backend,
        config: &DockConfig,
        now: f64,
    ) {
        let visible = self.applet_visible(APPLET_PERFORMANCE);
        let visibility_changed = self.performance.poll_visible != visible;
        self.performance.poll_visible = visible;
        let cpu_reading = match backend.call("cpu", "cpuUtilization", &[]) {
            AppletEnvelope::Ok(value) => value.as_f64(),
            AppletEnvelope::Error(_) => None,
        };
        let cpu_ok = cpu_reading.is_some();
        if let Some(cpu) = cpu_reading {
            self.performance.cpu = cpu;
        }
        self.performance.cpu_smoother.kick(
            cpu_reading,
            now,
            config.timing.framerate,
            RING_DEADBAND,
            visible,
        );
        let ram_reading = match backend.call("cpu", "ramUtilization", &[]) {
            AppletEnvelope::Ok(value) => value.as_f64(),
            AppletEnvelope::Error(_) => None,
        };
        let ram_ok = ram_reading.is_some();
        if let Some(ram) = ram_reading {
            self.performance.ram = ram;
        }
        self.performance.ram_smoother.kick(
            ram_reading,
            now,
            config.timing.framerate,
            RING_DEADBAND,
            visible,
        );
        self.performance.readable = cpu_ok && ram_ok;
        let new_temp = match backend.call("cpu", "cpuTemperature", &[]) {
            AppletEnvelope::Ok(Value::Number(number)) => number.as_f64(),
            _ => self.performance.temp,
        };
        let temp_changed = option_f64_changed(self.performance.temp, new_temp);
        self.performance.temp = new_temp;
        let gpu_status = match backend.call("system", "systemTick", &[]) {
            AppletEnvelope::Ok(value) => value
                .get("gpuStatus")
                .and_then(Value::as_str)
                .map(str::to_string),
            _ => None,
        };
        if let Some(status) = gpu_status.as_deref() {
            self.performance.gpu_colour = call_str(
                backend,
                "system",
                "gpuColour",
                &[Value::String(status.to_string())],
            )
            .unwrap_or_else(|| "none".to_string());
        }
        self.refresh_gpu_telemetry(backend, config, now, visible, gpu_status.as_deref());
        self.refresh_profile_fields(backend, config, now);
        if let Some(tlp) = call_str(backend, "tlp", "tlpProfile", &[]) {
            self.performance.tlp_colour =
                call_str(backend, "tlp", "tlpProfileColour", &[Value::String(tlp)])
                    .unwrap_or_else(|| "none".to_string());
        }
        if temp_changed || visibility_changed {
            self.performance
                .temp_tick
                .update(self.performance.temp, visible, now, config);
        }
    }
    fn gpu_rings_present(&self) -> bool {
        self.performance.gpu_smoother.display_value().is_some()
            || self.performance.vram_smoother.display_value().is_some()
    }

    fn update_gpu_rings(
        &mut self,
        usage: Option<f64>,
        vram: Option<f64>,
        config: &DockConfig,
        now: f64,
        visible: bool,
    ) {
        self.performance.gpu_smoother.kick(
            usage,
            now,
            config.timing.framerate,
            RING_DEADBAND,
            visible,
        );
        self.performance.vram_smoother.kick(
            vram,
            now,
            config.timing.framerate,
            RING_DEADBAND,
            visible,
        );
    }

    fn request_gpu_spinner(&mut self, config: &DockConfig, now: f64) {
        if self.gpu_rings_present() {
            self.performance.gpu_spinner_deferred = true;
            return;
        }
        self.performance.gpu_spinner_deferred = false;
        self.performance
            .gpu_spinner
            .start(now, config.timing.pill_anim);
    }

    pub(super) fn maybe_start_deferred_gpu_spinner(&mut self, config: &DockConfig, now: f64) {
        if !self.performance.gpu_spinner_deferred || self.gpu_rings_present() {
            return;
        }
        self.performance.gpu_spinner_deferred = false;
        self.performance
            .gpu_spinner
            .start(now, config.timing.pill_anim);
        if self.performance.gpu_status.as_deref() == Some("active") {
            self.performance.gpu_next_probe_ms = Some(now);
        }
    }

    fn apply_gpu_reading(
        &mut self,
        reading: GpuReading,
        config: &DockConfig,
        now: f64,
        visible: bool,
    ) {
        self.update_gpu_rings(reading.usage, reading.vram, config, now, visible);
        let loaded = reading.usage.unwrap_or(0.0) > 0.0 || reading.vram.unwrap_or(0.0) > 0.0;
        let interval = if loaded {
            config.timing.poll.get("gpu").copied().unwrap_or(3000.0)
        } else {
            GPU_IDLE_PROBE_COOLDOWN_MS
        };
        self.performance.gpu_next_probe_ms = Some(now + interval.max(0.0));
    }

    fn parse_gpu_reading(value: &Value) -> GpuReading {
        let reading = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_f64)
                .filter(|value| value.is_finite())
                .map(|value| value.clamp(0.0, 100.0))
        };
        let usage = reading("usagePct");
        let vram = reading("vramPct");
        let client = value
            .get("client")
            .and_then(Value::as_bool)
            .unwrap_or(usage.is_some() || vram.is_some());
        GpuReading {
            client,
            usage,
            vram,
        }
    }

    fn refresh_gpu_telemetry(
        &mut self,
        backend: &mut Backend,
        config: &DockConfig,
        now: f64,
        visible: bool,
        status: Option<&str>,
    ) {
        let previous_status =
            std::mem::replace(&mut self.performance.gpu_status, status.map(str::to_string));
        if status == Some("resuming") {
            self.update_gpu_rings(None, None, config, now, visible);
            self.performance.gpu_pending = None;
            self.performance.gpu_next_probe_ms = None;
            self.request_gpu_spinner(config, now);
            return;
        }
        if status != Some("active") {
            self.performance.gpu_spinner.cancel();
            self.performance.gpu_spinner_deferred = false;
            self.performance.gpu_pending = None;
            self.performance.gpu_next_probe_ms = None;
            self.update_gpu_rings(None, None, config, now, visible);
            return;
        }
        if previous_status.as_deref() != Some("active") {
            self.update_gpu_rings(None, None, config, now, visible);
            self.performance.gpu_pending = None;
            self.request_gpu_spinner(config, now);
            self.performance.gpu_next_probe_ms = if self.performance.gpu_spinner_deferred {
                None
            } else {
                Some(now)
            };
        }
        self.maybe_start_deferred_gpu_spinner(config, now);
        if self.performance.gpu_spinner_deferred {
            return;
        }
        if self.performance.gpu_spinner.is_active() {
            if self.performance.gpu_spinner.is_stopping() {
                return;
            }
            if self
                .performance
                .gpu_next_probe_ms
                .is_some_and(|deadline| now < deadline)
            {
                return;
            }
            match backend.call(
                "system",
                "gpuTelemetry",
                &[Value::String(
                    config.appearance.gpu_usage_aggregation.as_str().to_string(),
                )],
            ) {
                AppletEnvelope::Ok(value) => {
                    let reading = Self::parse_gpu_reading(&value);
                    if reading.client && (reading.usage.is_some() || reading.vram.is_some()) {
                        self.performance.gpu_pending = Some(reading);
                        self.performance.gpu_spinner.request_stop(now);
                    } else {
                        self.performance.gpu_pending = None;
                        self.performance.gpu_spinner.request_stop(now);
                        let retry = if reading.client {
                            GPU_PROBE_ERROR_RETRY_MS
                        } else {
                            GPU_IDLE_PROBE_COOLDOWN_MS
                        };
                        self.performance.gpu_next_probe_ms = Some(now + retry);
                    }
                }
                _ => {
                    self.performance.gpu_pending = None;
                    self.performance.gpu_spinner.request_stop(now);
                    self.performance.gpu_next_probe_ms = Some(now + GPU_PROBE_ERROR_RETRY_MS);
                }
            }
            return;
        }
        if self
            .performance
            .gpu_next_probe_ms
            .is_some_and(|deadline| now < deadline)
        {
            return;
        }
        match backend.call(
            "system",
            "gpuTelemetry",
            &[Value::String(
                config.appearance.gpu_usage_aggregation.as_str().to_string(),
            )],
        ) {
            AppletEnvelope::Ok(value) => {
                let reading = Self::parse_gpu_reading(&value);
                if !reading.client {
                    self.update_gpu_rings(None, None, config, now, visible);
                    self.performance.gpu_next_probe_ms = Some(now + GPU_IDLE_PROBE_COOLDOWN_MS);
                    return;
                }
                if reading.usage.is_none() && reading.vram.is_none() {
                    self.update_gpu_rings(None, None, config, now, visible);
                    self.performance.gpu_next_probe_ms = Some(now + GPU_PROBE_ERROR_RETRY_MS);
                    return;
                }
                self.apply_gpu_reading(reading, config, now, visible);
            }
            _ => {
                self.update_gpu_rings(None, None, config, now, visible);
                self.performance.gpu_next_probe_ms = Some(now + GPU_PROBE_ERROR_RETRY_MS);
            }
        }
    }
    pub(super) fn finish_gpu_spinner(&mut self, config: &DockConfig, now: f64, visible: bool) {
        if !self.performance.gpu_spinner.advance(now) {
            return;
        }
        if let Some(reading) = self.performance.gpu_pending.take() {
            self.apply_gpu_reading(reading, config, now, visible);
        } else {
            self.update_gpu_rings(None, None, config, now, visible);
        }
    }
    pub(super) fn refresh_profile_fields(
        &mut self,
        backend: &mut Backend,
        config: &DockConfig,
        now: f64,
    ) {
        if let Some(profile) = call_str(backend, "power-profile", "readProfile", &[])
            && profile != "unknown"
        {
            self.performance.profile = profile;
        }
        if let Some(auto) = call_bool(
            backend,
            "power-profile",
            "profileStore.get",
            &[Value::String("autoProfile".to_string())],
        ) {
            self.performance.auto_mode = auto;
        }
        if self.performance.auto_mode {
            if self.performance.profile != "unknown" {
                let on_ac = match backend.call(
                    "fs",
                    "readFileAsync",
                    &[Value::String(
                        "/sys/class/power_supply/AC0/online".to_string(),
                    )],
                ) {
                    AppletEnvelope::Ok(Value::String(text)) => {
                        matches!(text.trim(), "1" | "true" | "yes")
                    }
                    _ => matches!(
                        tinshell_applets::domains::battery::battery_ac_state(&self.battery.status),
                        Some("charging")
                    ),
                };
                let target = if on_ac { "balanced" } else { "power-saver" };
                if target != self.performance.profile {
                    let _ = backend.call(
                        "power-profile",
                        "writeProfile",
                        &[Value::String(target.to_string())],
                    );
                    self.performance.profile = target.to_string();
                    let step = match target {
                        "power-saver" => 1,
                        "performance" => 3,
                        _ => 2,
                    };
                    self.performance
                        .step
                        .start_external(step, now, config.timing.external_change);
                }
            }
        } else if !self.performance.profile_restored {
            self.performance.profile_restored = true;
            if let Some(stored) = call_str(
                backend,
                "power-profile",
                "profileStore.get",
                &[Value::String("profile".to_string())],
            ) && matches!(stored.as_str(), "performance" | "balanced" | "power-saver")
                && self.performance.profile != "unknown"
                && stored != self.performance.profile
            {
                let _ = backend.call(
                    "power-profile",
                    "writeProfile",
                    &[Value::String(stored.clone())],
                );
                self.performance.profile = stored.clone();
                let step = match stored.as_str() {
                    "power-saver" => 1,
                    "performance" => 3,
                    _ => 2,
                };
                self.performance
                    .step
                    .start_external(step, now, config.timing.external_change);
            }
        }
    }
    pub(super) fn refresh_performance_profile(
        &mut self,
        backend: &mut Backend,
        config: &DockConfig,
        now: f64,
    ) {
        self.refresh_profile_fields(backend, config, now);
    }
    pub(super) fn refresh_battery(
        &mut self,
        backend: &mut Backend,
        config: &DockConfig,
        now: f64,
        panel_open: Option<&str>,
        panel_closing: Option<&str>,
    ) {
        let visible = self.applet_visible(APPLET_BATTERY);
        let visibility_changed = self.battery.poll_visible != visible;
        self.battery.poll_visible = visible;
        let old_wattage = self.battery.wattage;
        let battery_ok =
            if let AppletEnvelope::Ok(value) = backend.call(APPLET_BATTERY, "batteryState", &[]) {
                if let Some(pct) = value.get("percentage").and_then(Value::as_f64) {
                    self.battery.percentage = pct.clamp(0.0, 100.0);
                }
                self.battery.wattage = value.get("wattage").and_then(Value::as_f64);
                if let Some(status) = value.get("status").and_then(Value::as_str) {
                    self.battery.status = status.to_string();
                }
                self.battery.ac_online = value.get("acOnline").and_then(Value::as_bool);
                true
            } else {
                false
            };
        self.battery.readable = battery_ok;
        if option_f64_changed(old_wattage, self.battery.wattage) || visibility_changed {
            self.battery.wattage_tick.update(
                self.battery.wattage.map(f64::abs),
                visible,
                now,
                config,
            );
        }
        self.refresh_battery_cap(backend);
        let open = panel_open == Some(APPLET_BATTERY);
        let closing = panel_closing == Some(APPLET_BATTERY);
        let cap_value = self.battery.cap.unwrap_or(100.0);
        self.battery
            .slider
            .apply(cap_value, now, config, open, closing);
        let ac = battery_ac_state(&self.battery.status);
        let idle = ac == Some("plugged");
        self.refresh_battery_charge_counter(backend, idle);
        let level = crate::live_draw::battery_level_colour(
            config,
            self.battery.percentage,
            &self.battery.status,
        );
        self.battery.level_fade.set_state(
            level,
            now,
            config.timing.fade_anim,
            config.timing.fade_easing,
        );
        self.battery.level_fade.advance(now);
        self.refresh_battery_low_warning(config);
        let tlp = call_str(backend, "tlp", "tlpProfile", &[]).unwrap_or_default();
        if !tlp.is_empty() {
            self.battery.watt_colour =
                call_str(backend, "tlp", "tlpProfileColour", &[Value::String(tlp)])
                    .unwrap_or_else(|| "none".to_string());
        }
        let _ = ac;
    }
    fn refresh_battery_cap(&mut self, backend: &mut Backend) {
        let stored = match backend.call(
            APPLET_BATTERY,
            "chargeThresholdStore.get",
            &[Value::String("chargeThreshold".to_string())],
        ) {
            AppletEnvelope::Ok(Value::Number(number)) => number.as_f64(),
            _ => None,
        };
        let sysfs = match backend.call(
            "fs",
            "readFileAsync",
            &[Value::String(
                "/sys/class/power_supply/BAT0/charge_control_end_threshold".to_string(),
            )],
        ) {
            AppletEnvelope::Ok(Value::String(text)) => text.trim().parse::<f64>().ok(),
            _ => None,
        };
        if let Some(sysfs) = sysfs {
            if let Some(stored) = stored
                && (sysfs - stored).abs() > 0.5
            {
                let _ = backend.call(
                    "fs",
                    "writeFileAsync",
                    &[
                        Value::String(
                            "/sys/class/power_supply/BAT0/charge_control_end_threshold".to_string(),
                        ),
                        Value::String(format!("{}", stored.round())),
                    ],
                );
            }
            self.battery.cap = Some(stored.unwrap_or(sysfs).clamp(0.0, 100.0));
            self.battery.cap_verified = true;
        } else if let Some(stored) = stored {
            self.battery.cap = Some(stored.clamp(0.0, 100.0));
            self.battery.cap_verified = true;
        }
    }
    fn refresh_battery_charge_counter(&mut self, backend: &mut Backend, idle: bool) {
        if !self.battery.charge_loaded {
            let stored = match backend.call(
                APPLET_BATTERY,
                "pluggedSinceStore.get",
                &[Value::String("pluggedSince".to_string())],
            ) {
                AppletEnvelope::Ok(Value::Number(number)) => {
                    number.as_f64().unwrap_or(0.0).round() as i64
                }
                _ => 0,
            };
            self.battery.charge_counter = ChargeCounter::new(stored);
            self.battery.charge_loaded = true;
        }
        let mut counter = self.battery.charge_counter.clone();
        counter.observe(idle, wall_epoch_seconds(), &mut |value| {
            let _ = backend.call(
                APPLET_BATTERY,
                "pluggedSinceStore.set",
                &[
                    Value::String("pluggedSince".to_string()),
                    Value::from(value),
                ],
            );
        });
        self.battery.charge_counter = counter;
        self.battery.plugged_idle = self.battery.charge_counter.active();
    }
    fn refresh_battery_low_warning(&mut self, config: &DockConfig) {
        if !self.battery.warned_loaded {
            self.battery.warned = read_low_battery_warned();
            self.battery.warned_loaded = true;
        }
        let reading = tinshell_applets::applets::battery::BatteryReading {
            percentage: self.battery.percentage,
            wattage: self.battery.wattage,
            status: self.battery.status.clone(),
            ac_online: self.battery.ac_online,
        };
        match tinshell_applets::applets::battery::low_warning_step(
            &reading,
            config.appearance.thresholds.battery_low,
            self.battery.warned,
        ) {
            tinshell_applets::applets::battery::LowWarningAction::Warn => {
                self.battery.warned = true;
                write_low_battery_warned(true);
                let body = format!("{}% remaining", reading.percentage.round());
                if let Some(runner) = self.external.clone() {
                    std::thread::spawn(move || {
                        let args = vec![
                            "-a".to_string(),
                            "Battery".to_string(),
                            "-u".to_string(),
                            "normal".to_string(),
                            "Battery low".to_string(),
                            body,
                        ];
                        let _ = runner.run(Path::new("notify-send"), &args);
                    });
                }
            }
            tinshell_applets::applets::battery::LowWarningAction::Rearm => {
                self.battery.warned = false;
                write_low_battery_warned(false);
            }
            tinshell_applets::applets::battery::LowWarningAction::Idle => {}
        }
    }
    pub(super) fn refresh_workspaces(
        &mut self,
        backend: &mut Backend,
        config: &DockConfig,
        now: f64,
        panel_open: Option<&str>,
        panel_closing: Option<&str>,
    ) {
        if let AppletEnvelope::Ok(value) =
            backend.call(APPLET_WORKSPACES, "fetchWorkspaceState", &[])
        {
            for event in event_values(&value) {
                if let Some(active) = event.get("active").and_then(Value::as_f64) {
                    self.workspaces.active = active.round() as i64;
                    let reading = ((self.workspaces.active.max(1) - 1) * 10).min(100) as f64;
                    self.workspaces.slider.apply(
                        reading,
                        now,
                        config,
                        panel_open == Some(APPLET_WORKSPACES),
                        panel_closing == Some(APPLET_WORKSPACES),
                    );
                }
            }
        }
    }
    pub(super) fn refresh_media(&mut self, backend: &mut Backend, config: &DockConfig, now: f64) {
        let Some(value) = call_ok(backend, "mpris", "mprisState", &[]) else {
            self.media.no_player = true;
            self.media.playing = false;
            self.media.hidden = true;
            self.media.despawned = true;
            self.media.last_active_ms = None;
            self.media.idle_overflowed = false;
            self.media.progress_next_ms = None;
            return;
        };
        self.apply_media_update(&value, config, now);
    }
    pub(super) fn refresh_wifi_net(
        &mut self,
        backend: &mut Backend,
        config: &DockConfig,
        now: f64,
    ) {
        let visible = self.applet_visible(APPLET_WIFI);
        if !visible {
            self.wifi.net_visible = false;
            self.wifi.down_smoother.stop();
            self.wifi.up_smoother.stop();
            return;
        }
        let visibility_changed = !self.wifi.net_visible;
        self.wifi.net_visible = true;
        let args = serde_json::json!({
            "floor": config.appearance.wifi.floor,
            "windowSeconds": config.appearance.wifi.window,
        });
        if let AppletEnvelope::Ok(value) = backend.call("network", "netState", &[args]) {
            if let Some(down) = value.get("downRing").and_then(Value::as_f64) {
                let changed = option_f64_changed(self.wifi.last_net_down, Some(down));
                self.wifi.last_net_down = Some(down);
                if changed || visibility_changed {
                    self.wifi.down_smoother.kick(
                        Some(down),
                        now,
                        config.timing.framerate,
                        RING_DEADBAND,
                        true,
                    );
                }
            }
            if let Some(up) = value.get("upRing").and_then(Value::as_f64) {
                let changed = option_f64_changed(self.wifi.last_net_up, Some(up));
                self.wifi.last_net_up = Some(up);
                if changed || visibility_changed {
                    self.wifi.up_smoother.kick(
                        Some(up),
                        now,
                        config.timing.framerate,
                        RING_DEADBAND,
                        true,
                    );
                }
            }
            self.wifi.down_ring = self.wifi.down_smoother.value();
            self.wifi.up_ring = self.wifi.up_smoother.value();
        }
    }
    pub(super) fn refresh_wifi(&mut self, backend: &mut Backend, config: &DockConfig, now: f64) {
        if let AppletEnvelope::Ok(value) = backend.call(APPLET_WIFI, "wifiStatus", &[]) {
            self.apply_wifi_status_fields(&value);
        }
        self.finish_wifi_refresh(backend, config, now);
    }
    pub(super) fn refresh_bluetooth(
        &mut self,
        backend: &mut Backend,
        config: &DockConfig,
        now: f64,
    ) {
        if let AppletEnvelope::Ok(value) = backend.call(APPLET_BLUETOOTH, "bluetoothStatus", &[]) {
            let _ = self.bluetooth.apply_status(&value, false);
        }
        if let Some(discovering) = call_bool(backend, APPLET_BLUETOOTH, "adapterDiscovering", &[]) {
            self.bluetooth.discovering = discovering;
        }
        let adapter_exists = match self.bluetooth.adapter_exists {
            Some(exists) => Some(exists),
            None => {
                let exists = call_bool(backend, APPLET_BLUETOOTH, "adapterExists", &[]);
                self.bluetooth.adapter_exists = exists;
                exists
            }
        };
        if !self.bluetooth.restore_settled {
            if let Some(enabled) = call_bool(
                backend,
                APPLET_BLUETOOTH,
                "bluetoothEnabledStore.get",
                &[Value::String("bluetoothEnabled".to_string())],
            ) && adapter_exists.unwrap_or(false)
            {
                if enabled != self.bluetooth.enabled {
                    let _ = backend.call(
                        APPLET_BLUETOOTH,
                        "setBluetoothEnabled",
                        &[Value::Bool(enabled)],
                    );
                }
                self.bluetooth.restore_settled = true;
            } else if adapter_exists == Some(false) {
                self.bluetooth.restore_settled = true;
            }
        }
        self.finish_bluetooth_refresh(config, now);
        self.refresh_bluetooth_net(backend, config, now);
    }
    pub(super) fn finish_wifi_refresh(
        &mut self,
        backend: &mut Backend,
        config: &DockConfig,
        now: f64,
    ) {
        self.wifi.hidden = !self.wifi.enabled;
        let glyph = self.wifi.glyph_name().to_string();
        if self.applet_visible(APPLET_WIFI) {
            self.wifi.step.start_external(
                if self.wifi.enabled { 1 } else { 0 },
                now,
                config.timing.external_change,
            );
            self.wifi.glyph_fade.set_state(
                glyph,
                now,
                config.timing.fade_anim,
                config.timing.fade_easing,
            );
            self.wifi.glyph_fade.advance(now);
        } else {
            self.wifi
                .step
                .set_direct(if self.wifi.enabled { 1 } else { 0 });
            self.wifi.glyph_fade.replace_state(glyph);
        }
        self.refresh_wifi_net(backend, config, now);
        self.wifi.step.set_spin(
            2,
            self.applet_visible(APPLET_WIFI) && (self.wifi.scanning || self.wifi.menu_scan),
            now,
        );
    }
    pub(super) fn finish_bluetooth_refresh(&mut self, config: &DockConfig, now: f64) {
        if !self.bluetooth.enabled {
            self.bluetooth.devices.clear();
            self.bluetooth.discovering = false;
            self.bluetooth.busy_path = None;
            self.bluetooth.pending_action = None;
            self.bluetooth.pending_path = None;
            self.bluetooth.pending_then_connect = false;
        }
        self.bluetooth.hidden = !self.bluetooth.enabled;
        let glyph = self.bluetooth.glyph_name().to_string();
        if self.applet_visible(APPLET_BLUETOOTH) {
            self.bluetooth.step.start_external(
                if self.bluetooth.enabled { 1 } else { 0 },
                now,
                config.timing.external_change,
            );
            self.bluetooth.glyph_fade.set_state(
                glyph,
                now,
                config.timing.fade_anim,
                config.timing.fade_easing,
            );
            self.bluetooth.glyph_fade.advance(now);
        } else {
            self.bluetooth
                .step
                .set_direct(if self.bluetooth.enabled { 1 } else { 0 });
            self.bluetooth.glyph_fade.replace_state(glyph);
        }
        self.bluetooth.step.set_spin(
            2,
            self.applet_visible(APPLET_BLUETOOTH) && self.bluetooth.discovering,
            now,
        );
    }
    pub(super) fn refresh_screengrab(
        &mut self,
        backend: &mut Backend,
        config: &DockConfig,
        now: f64,
    ) {
        let recording = call_bool(backend, APPLET_SCREENGRAB, "isRecording", &[]).unwrap_or(false);
        self.apply_recording_state(recording, now);
        let _ = config;
    }
    pub(super) fn refresh_power(&mut self, backend: &mut Backend, now: f64) {
        self.power.uptime = match backend.call("system", "systemUptime", &[]) {
            AppletEnvelope::Ok(Value::Number(number)) => number.as_f64(),
            _ => None,
        };
        self.power.text = self
            .power
            .uptime
            .map(|seconds| format_elapsed(seconds as i64));
        let _ = now;
    }
    pub(super) fn refresh_keyboard(
        &mut self,
        backend: &mut Backend,
        config: &DockConfig,
        now: f64,
    ) {
        if let Some(mode) = call_str(backend, APPLET_KEYBOARD, "showMode", &[]) {
            self.keyboard.show_mode = mode;
        }
        if let Some(enabled) = call_bool(backend, APPLET_KEYBOARD, "enabled", &[]) {
            self.keyboard.enabled = enabled;
        }
        let step = match self.keyboard.show_mode.as_str() {
            "hide" => 0,
            "show" => 1,
            _ => 2,
        };
        if self.applet_visible(APPLET_KEYBOARD) {
            self.keyboard
                .step
                .start_external(step, now, config.timing.external_change);
        } else {
            self.keyboard.step.set_direct(step);
        }
    }
    pub(super) fn refresh_lock_session(&mut self, backend: &mut Backend, _now: f64) {
        if let Some(active) = call_bool(backend, APPLET_POWER, "isInhibitActive", &[]) {
            self.lock_session.apply_inhibit_status(active, false);
        }
        if let Some(enabled) = call_bool(backend, "notifications", "isDndEnabled", &[]) {
            self.lock_session.apply_dnd_state(enabled);
        }
    }
    pub(super) fn refresh_tablet(&mut self, backend: &mut Backend, config: &DockConfig, now: f64) {
        if let Some(info) = call_str(backend, "tablet", "tabletInfo", &[]) {
            let tablet = info
                .split_whitespace()
                .any(|token| token == "tablet=yes" || token == "tablet=true");
            self.tablet = tablet;
            self.tablet_seeded = true;
            self.keyboard.tablet_active = tablet;
            if tablet && self.keyboard.show_mode.is_empty() {
                self.keyboard.show_mode = "auto".to_string();
            }
        }
        let _ = (config, now);
    }
    /// Refresh Wi-Fi menu data from cached snapshots and queued scans.
    pub fn refresh_wifi_menu(&mut self, backend: &mut Backend) {
        let mut from_snapshot = false;
        if let AppletEnvelope::Ok(value) = backend.call(APPLET_WIFI, "wifiSnapshot", &[])
            && value.is_object()
            && (value.get("status").is_some() || value.get("networks").is_some())
        {
            self.apply_wifi_snapshot_fields(&value);
            from_snapshot = true;
        }
        if !from_snapshot
            && let AppletEnvelope::Ok(value) = backend.call(APPLET_WIFI, "wifiStatus", &[])
            && let Some(enabled) = value.get("enabled").and_then(Value::as_bool)
        {
            self.apply_wifi_status_fields(&value);
            let _ = enabled;
        }
        if !self.wifi.enabled {
            self.wifi.networks.clear();
            self.wifi.saved.clear();
            return;
        }
        let scanning_now = self.wifi.scanning;
        if let AppletEnvelope::Ok(Value::Array(items)) =
            backend.call(APPLET_WIFI, "scanWifiNetworks", &[])
        {
            let parsed = Self::parse_wifi_networks(items);
            if !parsed.is_empty() || !scanning_now {
                self.apply_wifi_networks_list(parsed.clone());
                if !parsed.is_empty() {
                    self.wifi.scanned = true;
                }
            }
        }
        if let AppletEnvelope::Ok(Value::Array(items)) =
            backend.call(APPLET_WIFI, "savedSsidList", &[])
        {
            self.wifi.saved = Self::parse_saved_ssids(items);
        }
    }
    /// Refresh Bluetooth menu data from the backend.
    pub fn refresh_bluetooth_menu(&mut self, backend: &mut Backend) {
        if let Some(enabled) = call_bool(backend, APPLET_BLUETOOTH, "isBluetoothEnabled", &[]) {
            let _ = self.bluetooth.accept_enabled(enabled);
        }
        if !self.bluetooth.enabled {
            self.bluetooth.discovering = false;
            self.bluetooth.devices.clear();
            return;
        }
        self.bluetooth.discovering =
            call_bool(backend, APPLET_BLUETOOTH, "adapterDiscovering", &[]).unwrap_or(false);
        if let AppletEnvelope::Ok(Value::Array(items)) =
            backend.call(APPLET_BLUETOOTH, "listBluetoothDevices", &[])
        {
            self.apply_bluetooth_devices(&Value::Array(items));
        }
    }
}
