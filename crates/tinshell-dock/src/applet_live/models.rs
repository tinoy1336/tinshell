use super::*;
use crate::config::{
    APPLET_BATTERY, APPLET_BLUETOOTH, APPLET_KEYBOARD, APPLET_LOCK_SESSION, APPLET_MEDIA,
    APPLET_OVERFLOW, APPLET_PERFORMANCE, APPLET_POWER, APPLET_SCREENGRAB, APPLET_WIFI,
    APPLET_WORKSPACES,
};

/// All live applet state beyond volume and brightness.
#[derive(Debug, Default)]
pub struct LiveModels {
    pub battery: BatteryLive,
    pub workspaces: WorkspacesLive,
    pub performance: PerformanceLive,
    pub media: MediaLive,
    pub wifi: WifiLive,
    pub bluetooth: BluetoothLive,
    pub screengrab: ScreengrabLive,
    pub power: PowerLive,
    pub keyboard: KeyboardLive,
    pub lock_session: LockSessionLive,
    pub overflow: StepLive,
    pub tablet: bool,
    pub tablet_seeded: bool,
    pub open_panel: Option<String>,
    pub now_ms: f64,
    pub pointer_drag: Option<PanelPointer>,
    pub external: Option<Arc<dyn ExternalRunner>>,
    /// Rendered row visibility per applet; drives visual animation and deadlines.
    pub activity_visible: BTreeMap<String, bool>,
}

/// Active pointer or touch interaction on an open applet panel.
#[derive(Debug, Clone, PartialEq)]
pub struct PanelPointer {
    pub name: String,
    pub press_coord: f64,
    pub anchor_value: f64,
    pub anchor_centre: f64,
    pub start_display: f64,
    pub start_muted: bool,
    pub dragging: bool,
    pub from_touch: bool,
    pub origin: PanelOrigin,
}

/// One transient dial readout (volume or brightness adjustment).
#[derive(Debug, Clone, PartialEq)]
pub struct ClockTransient {
    pub source: ReadoutSource,
    pub value: f64,
    pub colour: ConfigColour,
    pub until_ms: f64,
}

/// Clock dial readout lanes comparing readings against their last values.
#[derive(Debug, Clone, Default)]
pub struct ClockLaneState {
    pub volume_baseline: Option<f64>,
    pub volume_device: Option<String>,
    pub volume_seen: bool,
    pub brightness_baseline: Option<f64>,
    pub last_ac: Option<String>,
    pub transient: Option<ClockTransient>,
    pub battery_smoother: EasedValue,
    pub transient_smoother: EasedValue,
}

struct TickVisibility {
    performance: bool,
    battery: bool,
    workspaces: bool,
    wifi: bool,
    bluetooth: bool,
    media: bool,
    screengrab: bool,
    power: bool,
    keyboard: bool,
    lock_session: bool,
    overflow: bool,
}

impl LiveModels {
    pub fn new() -> Self {
        Self {
            overflow: StepLive::new(2),
            ..Self::default()
        }
    }
    pub fn sync_activity_visibility(&mut self, row: &crate::row::DockRow) {
        self.activity_visible.clear();
        for name in row.applets() {
            self.activity_visible
                .insert(name.clone(), row.applet_activity_visible(name));
        }
        self.activity_visible.insert(
            APPLET_OVERFLOW.to_string(),
            row.applet_activity_visible(APPLET_OVERFLOW),
        );
        self.performance.visible = row.applet_activity_visible(APPLET_PERFORMANCE);
        self.battery.visible = row.applet_activity_visible(APPLET_BATTERY);
        self.media.visible = row.applet_activity_visible(APPLET_MEDIA);
    }
    pub fn applet_visible(&self, key: &str) -> bool {
        if self.open_panel.as_deref() == Some(key) {
            return true;
        }
        if let Some(visible) = self.activity_visible.get(key) {
            return *visible;
        }
        match key {
            APPLET_WIFI => !self.wifi.hidden,
            APPLET_BLUETOOTH => !self.bluetooth.hidden,
            APPLET_SCREENGRAB => !self.screengrab.hidden,
            APPLET_MEDIA => !self.media.hidden && (self.media.visible || self.media.panel_open),
            APPLET_PERFORMANCE => self.performance.visible,
            APPLET_BATTERY => self.battery.visible,
            _ => true,
        }
    }
    pub fn battery_sample(
        &self,
        config: &DockConfig,
        geometry: &DockGeometry,
        panel_open: bool,
    ) -> crate::render::BatterySample {
        let value = self.battery.slider.current(panel_open);
        let text_value = self.battery.slider.text_value(value, 0.0, 100.0);
        let growth = if panel_open { 1.0 } else { 0.0 };
        let _ = geometry;
        let level = self.battery.level_fade.layers();
        crate::render::BatterySample {
            value,
            text_value,
            percentage: self.battery.percentage,
            status: self.battery.status.clone(),
            ac_online: self.battery.ac_online,
            wattage: self.battery.wattage,
            wattage_readout: self
                .battery
                .wattage
                .map(|_| self.battery.wattage_tick.value()),
            cap: if self.battery.cap_verified {
                self.battery.cap
            } else {
                None
            },
            counter: self.battery.counter.clone(),
            watt_colour: self.battery.watt_colour.clone(),
            growth,
            ring_fill: if panel_open {
                crate::live::ring_fill_for(
                    config,
                    geometry,
                    crate::live::growth_oh(config, 1.0),
                    value,
                )
            } else {
                1.0
            },
            level_fade: level,
        }
    }
    pub fn workspaces_sample(&self, panel_open: bool) -> crate::render::WorkspacesSample {
        let value = self.workspaces.slider.current(panel_open);
        let text_value = self.workspaces.slider.text_value(value, 0.0, 100.0);
        let workspace = if panel_open {
            (1.0 + (value / 10.0).round()).clamp(1.0, 11.0) as i64
        } else {
            self.workspaces.active.max(1)
        };
        crate::render::WorkspacesSample {
            value,
            text_value,
            workspace,
            growth: if panel_open { 1.0 } else { 0.0 },
            ring_fill: 1.0,
        }
    }
    /// Step emoji list for one applet key, using live config and state.
    pub fn step_emojis(&self, key: &str, config: &DockConfig) -> Vec<String> {
        let icons = &config.appearance.icons;
        match key {
            APPLET_PERFORMANCE => vec![
                icons.auto_profile.clone(),
                icons.power_saver.clone(),
                icons.balanced.clone(),
                icons.performance_profile.clone(),
            ],
            APPLET_MEDIA => {
                let swap = false;
                let play = if self.media.playing {
                    icons.media_pause.clone()
                } else {
                    icons.media_playing.clone()
                };
                let goto = if self.media.goto_origin.is_some() {
                    icons.media_return.clone()
                } else {
                    icons.media_open.clone()
                };
                if swap {
                    vec![
                        play,
                        goto,
                        icons.media_next.clone(),
                        icons.media_prev.clone(),
                    ]
                } else {
                    vec![
                        play,
                        goto,
                        icons.media_prev.clone(),
                        icons.media_next.clone(),
                    ]
                }
            }
            APPLET_WIFI => vec![
                icons.wifi_off.clone(),
                icons.wifi_on.clone(),
                icons.wifi_reconnect.clone(),
                icons.wifi_open.clone(),
            ],
            APPLET_BLUETOOTH => vec![
                icons.bluetooth_off.clone(),
                icons.bluetooth_on.clone(),
                icons.bluetooth_reconnect.clone(),
                icons.bluetooth_open.clone(),
            ],
            APPLET_KEYBOARD => vec![
                icons.keyboard_hide.clone(),
                icons.keyboard_show.clone(),
                icons.keyboard_show.clone(),
                icons.keyboard_cycle.clone(),
            ],
            APPLET_LOCK_SESSION => vec![
                if self.lock_session.inhibit {
                    icons.lock_session_locked_allowed.clone()
                } else {
                    icons.lock_session_unlocked_allowed.clone()
                },
                if self.lock_session.dnd_enabled {
                    icons.notifications_blocked.clone()
                } else {
                    icons.notifications.clone()
                },
                icons.lock.clone(),
                icons.logout.clone(),
            ],
            APPLET_POWER => vec![
                icons.sleep.clone(),
                icons.hibernate.clone(),
                icons.restart.clone(),
                icons.shutdown.clone(),
            ],
            APPLET_SCREENGRAB => vec![
                icons.screengrab_still.clone(),
                if self.screengrab.recording {
                    icons.screengrab_recording.clone()
                } else {
                    icons.screengrab_video.clone()
                },
                icons.screengrab_files.clone(),
                icons.screengrab_settings.clone(),
            ],
            APPLET_OVERFLOW => vec![
                icons.overflow_hide_all.clone(),
                icons.overflow_show_all.clone(),
                icons.overflow_auto.clone(),
                icons.overflow_move.clone(),
            ],
            _ => Vec::new(),
        }
    }
    pub fn step_live(&self, key: &str) -> Option<&StepLive> {
        match key {
            APPLET_PERFORMANCE => Some(&self.performance.step),
            APPLET_MEDIA => Some(&self.media.step),
            APPLET_WIFI => Some(&self.wifi.step),
            APPLET_BLUETOOTH => Some(&self.bluetooth.step),
            APPLET_SCREENGRAB => Some(&self.screengrab.step),
            APPLET_POWER => Some(&self.power.step),
            APPLET_KEYBOARD => Some(&self.keyboard.step),
            APPLET_LOCK_SESSION => Some(&self.lock_session.step),
            APPLET_OVERFLOW => Some(&self.overflow),
            _ => None,
        }
    }
    pub fn step_live_mut(&mut self, key: &str) -> Option<&mut StepLive> {
        match key {
            APPLET_PERFORMANCE => Some(&mut self.performance.step),
            APPLET_MEDIA => Some(&mut self.media.step),
            APPLET_WIFI => Some(&mut self.wifi.step),
            APPLET_BLUETOOTH => Some(&mut self.bluetooth.step),
            APPLET_SCREENGRAB => Some(&mut self.screengrab.step),
            APPLET_POWER => Some(&mut self.power.step),
            APPLET_KEYBOARD => Some(&mut self.keyboard.step),
            APPLET_LOCK_SESSION => Some(&mut self.lock_session.step),
            APPLET_OVERFLOW => Some(&mut self.overflow),
            _ => None,
        }
    }
    pub(super) fn step_icon(&self, key: &str, _config: &DockConfig, now_ms: f64) -> StepIcon {
        match key {
            APPLET_PERFORMANCE => {
                let spinner_active = self.performance.gpu_spinner.is_active();
                StepIcon::Performance {
                    cpu: self.performance.cpu_smoother.value(),
                    ram: self.performance.ram_smoother.value(),
                    gpu_usage: if spinner_active {
                        None
                    } else {
                        self.performance.gpu_smoother.display_value()
                    },
                    vram_usage: if spinner_active {
                        None
                    } else {
                        self.performance.vram_smoother.display_value()
                    },
                    gpu_spinner: self.performance.gpu_spinner.sample(now_ms),
                    temp: self
                        .performance
                        .temp
                        .map(|_| self.performance.temp_tick.value()),
                    gpu_colour: self.performance.gpu_colour.clone(),
                }
            }
            APPLET_MEDIA => StepIcon::Media {
                progress: self.media.progress(now_ms),
                player: self.media.player.clone(),
                playing: self.media.playing,
            },
            APPLET_WIFI => StepIcon::Wifi {
                glyph: self.wifi.glyph_name().to_string(),
                down_ring: self.wifi.down_ring,
                up_ring: self.wifi.up_ring,
            },
            APPLET_BLUETOOTH => StepIcon::Bluetooth {
                glyph: self.bluetooth.glyph_name().to_string(),
                down_ring: self.bluetooth.down_ring,
                up_ring: self.bluetooth.up_ring,
            },
            APPLET_SCREENGRAB => {
                let start = self.screengrab.start_ms.unwrap_or(now_ms);
                let secs = ((now_ms - start).max(0.0) / 1000.0).floor() as i64;
                StepIcon::Screengrab {
                    recording: self.screengrab.recording,
                    blink_ms: (now_ms - start).max(0.0),
                    elapsed: format!("{}:{:02}", secs / 60, secs % 60),
                }
            }
            APPLET_KEYBOARD => StepIcon::Keyboard,
            APPLET_LOCK_SESSION => StepIcon::LockSession {
                inhibit: self.lock_session.inhibit,
                dnd_enabled: self.lock_session.dnd_enabled,
            },
            APPLET_POWER => StepIcon::Power {
                uptime: self.power.text.clone(),
            },
            _ => StepIcon::None,
        }
    }
    pub fn step_sample(
        &self,
        key: &str,
        config: &DockConfig,
        now_ms: f64,
        growth: f64,
        ring_fill: Option<f64>,
    ) -> crate::render::StepSample {
        let step = self.step_live(key).cloned().unwrap_or_default();
        let steps = self.step_emojis(key, config);
        let same_as_step0 = matches!(key, APPLET_MEDIA | APPLET_LOCK_SESSION);
        let rf = ring_fill.unwrap_or(1.0 - growth);
        crate::render::StepSample {
            key: key.to_string(),
            steps,
            display: step.display,
            growth,
            ring_fill: rf,
            skip_step0: same_as_step0,
            spin_index: step.spin_index,
            spin_angle: step.spin_angle,
            icon: self.step_icon(key, config, now_ms),
            glyph_reveal: crate::render::StepGlyphReveal::Curved,
        }
    }
    /// Refresh one polling group.
    pub fn refresh_group(
        &mut self,
        backend: &mut Backend,
        config: &DockConfig,
        group: &str,
        now_ms: u64,
        panel_open: Option<&str>,
        panel_closing: Option<&str>,
    ) {
        let now = now_ms as f64;
        self.now_ms = now;
        match group {
            APPLET_PERFORMANCE => self.refresh_performance(backend, config, now),
            "performance.profile" => self.refresh_performance_profile(backend, config, now),
            "wifi.net" => self.refresh_wifi_net(backend, config, now),
            APPLET_BATTERY => self.refresh_battery(backend, config, now, panel_open, panel_closing),
            "battery.cap" => self.refresh_battery(backend, config, now, panel_open, panel_closing),
            APPLET_WORKSPACES => {
                self.refresh_workspaces(backend, config, now, panel_open, panel_closing)
            }
            APPLET_MEDIA => self.refresh_media(backend, config, now),
            APPLET_WIFI => self.refresh_wifi(backend, config, now),
            APPLET_BLUETOOTH => self.refresh_bluetooth(backend, config, now),
            "bluetooth.net" => self.refresh_bluetooth_net(backend, config, now),
            APPLET_SCREENGRAB => self.refresh_screengrab(backend, config, now),
            APPLET_POWER => self.refresh_power(backend, now),
            APPLET_KEYBOARD => self.refresh_keyboard(backend, config, now),
            APPLET_LOCK_SESSION => self.refresh_lock_session(backend, now),
            "tablet" => self.refresh_tablet(backend, config, now),
            _ => {}
        }
    }
    pub fn refresh_all(
        &mut self,
        backend: &mut Backend,
        config: &DockConfig,
        now_ms: u64,
        panel_open: Option<&str>,
        panel_closing: Option<&str>,
    ) {
        let now = now_ms as f64;
        self.now_ms = now;
        self.refresh_performance(backend, config, now);
        self.refresh_battery(backend, config, now, panel_open, panel_closing);
        self.refresh_workspaces(backend, config, now, panel_open, panel_closing);
        self.refresh_media(backend, config, now);
        self.refresh_wifi(backend, config, now);
        self.refresh_bluetooth(backend, config, now);
        self.refresh_screengrab(backend, config, now);
        self.refresh_power(backend, now);
        self.refresh_keyboard(backend, config, now);
        self.refresh_lock_session(backend, now);
        self.refresh_tablet(backend, config, now);
    }
    pub fn tick(
        &mut self,
        backend: &mut Backend,
        config: &DockConfig,
        now_ms: u64,
    ) -> Vec<StepAction> {
        let now = now_ms as f64;
        self.now_ms = now;
        let vis = TickVisibility {
            performance: self.applet_visible(APPLET_PERFORMANCE),
            battery: self.applet_visible(APPLET_BATTERY),
            workspaces: self.applet_visible(APPLET_WORKSPACES),
            wifi: self.applet_visible(APPLET_WIFI),
            bluetooth: self.applet_visible(APPLET_BLUETOOTH),
            media: self.applet_visible(APPLET_MEDIA),
            screengrab: self.applet_visible(APPLET_SCREENGRAB),
            power: self.applet_visible(APPLET_POWER),
            keyboard: self.applet_visible(APPLET_KEYBOARD),
            lock_session: self.applet_visible(APPLET_LOCK_SESSION),
            overflow: self.applet_visible(APPLET_OVERFLOW),
        };
        let actions = self.tick_animated_steps(config, now, &vis);
        self.tick_state_timers(config, now, &vis);
        let _ = backend;
        actions
    }
    fn tick_animated_steps(
        &mut self,
        config: &DockConfig,
        now: f64,
        vis: &TickVisibility,
    ) -> Vec<StepAction> {
        let mut actions = Vec::new();
        if vis.performance {
            self.finish_gpu_spinner(config, now, vis.performance);
        }
        let cpu_duration = config.timing.poll.get("cpu").copied().unwrap_or(3000.0);
        let ram_duration = config.timing.poll.get("ram").copied().unwrap_or(5000.0);
        let gpu_duration = config.timing.poll.get("gpu").copied().unwrap_or(3000.0);
        let vram_duration = config.timing.poll.get("vram").copied().unwrap_or(3000.0);
        self.performance.cpu_smoother.tick(
            now,
            config.timing.framerate,
            cpu_duration,
            vis.performance,
        );
        self.performance.ram_smoother.tick(
            now,
            config.timing.framerate,
            ram_duration,
            vis.performance,
        );
        self.performance.gpu_smoother.tick(
            now,
            config.timing.framerate,
            gpu_duration,
            vis.performance,
        );
        self.performance.vram_smoother.tick(
            now,
            config.timing.framerate,
            vram_duration,
            vis.performance,
        );
        self.maybe_start_deferred_gpu_spinner(config, now);
        self.wifi
            .down_smoother
            .tick(now, config.timing.framerate, WIFI_RING_SMOOTH_MS, vis.wifi);
        self.wifi
            .up_smoother
            .tick(now, config.timing.framerate, WIFI_RING_SMOOTH_MS, vis.wifi);
        self.wifi.down_ring = self.wifi.down_smoother.value();
        self.wifi.up_ring = self.wifi.up_smoother.value();
        self.bluetooth.down_smoother.tick(
            now,
            config.timing.framerate,
            BLUETOOTH_RING_SMOOTH_MS,
            vis.bluetooth,
        );
        self.bluetooth.up_smoother.tick(
            now,
            config.timing.framerate,
            BLUETOOTH_RING_SMOOTH_MS,
            vis.bluetooth,
        );
        self.bluetooth.down_ring = self.bluetooth.down_smoother.value();
        self.bluetooth.up_ring = self.bluetooth.up_smoother.value();
        self.performance.temp_tick.set_visible(vis.performance);
        self.performance.temp_tick.advance(now, config);
        self.battery.wattage_tick.set_visible(vis.battery);
        self.battery.wattage_tick.advance(now, config);
        if vis.performance
            && let Some(value) = self.performance.profile_step()
        {
            self.performance
                .step
                .start_external(value, now, config.timing.external_change);
        }
        for (key, live, visible) in [
            (
                APPLET_PERFORMANCE,
                &mut self.performance.step,
                vis.performance,
            ),
            (APPLET_MEDIA, &mut self.media.step, vis.media),
            (APPLET_WIFI, &mut self.wifi.step, vis.wifi),
            (APPLET_BLUETOOTH, &mut self.bluetooth.step, vis.bluetooth),
            (APPLET_SCREENGRAB, &mut self.screengrab.step, vis.screengrab),
            (APPLET_POWER, &mut self.power.step, vis.power),
            (APPLET_KEYBOARD, &mut self.keyboard.step, vis.keyboard),
            (
                APPLET_LOCK_SESSION,
                &mut self.lock_session.step,
                vis.lock_session,
            ),
            (APPLET_OVERFLOW, &mut self.overflow, vis.overflow),
        ] {
            if !visible {
                continue;
            }
            if let Some(step) = live.tick(now, config) {
                actions.push(StepAction::Select {
                    key: key.to_string(),
                    step,
                });
            }
        }
        actions
    }
    fn tick_state_timers(&mut self, config: &DockConfig, now: f64, vis: &TickVisibility) {
        self.tick_continuous_timers(config, now, vis);
        self.tick_battery_counter(now);
        self.tick_media_progress(now);
        self.tick_media_seek(config, now);
        self.tick_wifi_scan(now, vis.wifi);
        self.tick_media_hide(now);
        self.tick_media_idle(config, now);
    }
    fn tick_continuous_timers(&mut self, config: &DockConfig, now: f64, vis: &TickVisibility) {
        // Continuous sliders only advance while their applets are painted.
        if vis.battery {
            self.battery.slider.tick(now, config);
            self.battery.level_fade.advance(now);
        }
        if vis.workspaces {
            self.workspaces.slider.tick(now, config);
        }
    }
    fn tick_battery_counter(&mut self, now: f64) {
        // Battery charge counter and recording blink.
        if self.battery.charge_counter.active() {
            self.battery.counter = Some(self.battery.charge_counter.text(wall_epoch_seconds()));
        } else {
            self.battery.counter = None;
        }
        if self.screengrab.recording {
            self.screengrab.blink_ms = (now - self.screengrab.start_ms.unwrap_or(now)).max(0.0);
        }
    }
    fn tick_media_progress(&mut self, now: f64) {
        // Media progress tick while playing. A closed ring updates on a
        // quantized slow cadence; an open panel animates smoothly.
        let active =
            self.media.playing && self.media.length_us > 0 && self.applet_visible(APPLET_MEDIA);
        let panel_changed = self.media.progress_panel_open != self.media.panel_open;
        self.media.progress_panel_open = self.media.panel_open;
        if !active {
            self.media.progress_next_ms = None;
            return;
        }
        let interval = if self.media.panel_open {
            MEDIA_PROGRESS_OPEN_MS
        } else {
            MEDIA_PROGRESS_CLOSED_MS
        };
        if self.media.progress_next_ms.is_none()
            || panel_changed
            || self
                .media
                .progress_next_ms
                .is_some_and(|deadline| now >= deadline)
        {
            self.media.progress_next_ms = Some(now + interval);
        }
    }
    fn tick_media_seek(&mut self, config: &DockConfig, now: f64) {
        // A skip sweep advances on frame deadlines while the media ring is painted.
        let Some(motion) = self.media.seek_motion else {
            return;
        };
        let painted = self.applet_visible(APPLET_MEDIA);
        if !painted || motion.is_complete(now) {
            self.media.seek_motion = None;
            return;
        }
        if frame_interval_ms(config.timing.framerate).is_none() {
            self.media.seek_motion = None;
        }
    }
    fn tick_wifi_scan(&mut self, now: f64, visible: bool) {
        // Wifi scan window and menu scan re-arm.
        if !visible {
            return;
        }
        let Some(deadline) = self.wifi.scan_deadline_ms else {
            return;
        };
        if now < deadline {
            return;
        }
        if self.wifi.menu_scan {
            self.wifi.scan_deadline_ms = Some(now + 2800.0);
        } else {
            self.wifi.scan_deadline_ms = None;
            self.wifi.scanning = false;
            self.wifi.step.set_spin(2, false, now);
        }
    }
    fn tick_media_idle(&mut self, config: &DockConfig, now: f64) {
        // Media idle overflow.
        if !self.media.playing
            && !self.media.no_player
            && !self.media.idle_overflowed
            && let Some(last) = self.media.last_active_ms
            && now - last >= config.timing.media_idle_ms.max(0.0)
        {
            self.media.idle_overflowed = true;
            self.media.hidden = true;
        }
    }
    pub fn next_deadline_ms(&self, now_ms: f64, config: &DockConfig) -> Option<f64> {
        let now = now_ms;
        let mut earliest: Option<f64> = None;
        let mut consider = |deadline: Option<f64>| {
            if let Some(value) = deadline.filter(|value| value.is_finite()) {
                earliest = Some(earliest.map_or(value, |current| current.min(value)));
            }
        };
        let framerate = config.timing.framerate;
        consider(self.media.hide_deadline_ms);
        if self.applet_visible(APPLET_BATTERY) {
            consider(self.battery.slider.next_deadline_ms(now, config));
            consider(self.battery.level_fade.next_frame_ms(now, framerate));
            consider(self.battery.wattage_tick.next_deadline_ms());
            if self.battery.plugged_idle {
                consider(Some(now + 1000.0));
            }
        }
        if self.applet_visible(APPLET_WORKSPACES) {
            consider(self.workspaces.slider.next_deadline_ms(now, config));
        }
        if self.applet_visible(APPLET_PERFORMANCE) {
            consider(self.performance.cpu_smoother.next_deadline_ms());
            consider(self.performance.ram_smoother.next_deadline_ms());
            if self.performance.gpu_spinner.is_active() {
                consider(
                    self.performance
                        .gpu_spinner
                        .next_deadline_ms(now, framerate),
                );
            }
            consider(self.performance.gpu_smoother.next_deadline_ms());
            consider(self.performance.vram_smoother.next_deadline_ms());
            consider(self.performance.temp_tick.next_deadline_ms());
        }
        if self.applet_visible(APPLET_WIFI) {
            consider(self.wifi.glyph_fade.next_frame_ms(now, framerate));
            consider(self.wifi.scan_deadline_ms);
            consider(self.wifi.down_smoother.next_deadline_ms());
            consider(self.wifi.up_smoother.next_deadline_ms());
        }
        if self.applet_visible(APPLET_BLUETOOTH) {
            consider(self.bluetooth.glyph_fade.next_frame_ms(now, framerate));
            consider(self.bluetooth.down_smoother.next_deadline_ms());
            consider(self.bluetooth.up_smoother.next_deadline_ms());
        }
        if self.applet_visible(APPLET_MEDIA) {
            consider(self.media.progress_next_ms);
            consider(self.media.seek_deadline_ms(now, framerate));
            if !self.media.playing
                && !self.media.no_player
                && !self.media.idle_overflowed
                && let Some(last) = self.media.last_active_ms
            {
                consider(Some(last + config.timing.media_idle_ms.max(0.0)));
            }
        }
        for key in [
            APPLET_PERFORMANCE,
            APPLET_MEDIA,
            APPLET_WIFI,
            APPLET_BLUETOOTH,
            APPLET_SCREENGRAB,
            APPLET_POWER,
            APPLET_KEYBOARD,
            APPLET_LOCK_SESSION,
            APPLET_OVERFLOW,
        ] {
            if !self.applet_visible(key) {
                continue;
            }
            if let Some(step) = self.step_live(key) {
                consider(step.next_deadline_ms(now, config));
            }
        }
        if self.applet_visible(APPLET_SCREENGRAB) && self.screengrab.recording {
            consider(Some(now + 1000.0 / framerate.max(1.0)));
        }
        earliest
    }
    pub(super) fn refresh_bluetooth_net(
        &mut self,
        backend: &mut Backend,
        config: &DockConfig,
        now: f64,
    ) {
        if self.bluetooth.hidden {
            self.bluetooth.net_visible = false;
            self.bluetooth.down_smoother.stop();
            self.bluetooth.up_smoother.stop();
            return;
        }
        let visibility_changed = !self.bluetooth.net_visible;
        self.bluetooth.net_visible = true;
        let args = serde_json::json!({
            "floor": tinshell_applets::domains::bluetooth::RATE_DEFAULT_FLOOR,
            "windowSeconds": tinshell_applets::domains::bluetooth::RATE_DEFAULT_WINDOW_SECONDS,
        });
        if let AppletEnvelope::Ok(value) = backend.call(APPLET_BLUETOOTH, "bluetoothRate", &[args])
        {
            if let Some(down) = value.get("downRing").and_then(Value::as_f64) {
                let changed = option_f64_changed(self.bluetooth.last_net_down, Some(down));
                self.bluetooth.last_net_down = Some(down);
                if changed || visibility_changed {
                    self.bluetooth.down_smoother.kick(
                        Some(down),
                        now,
                        config.timing.framerate,
                        RING_DEADBAND,
                        true,
                    );
                }
            }
            if let Some(up) = value.get("upRing").and_then(Value::as_f64) {
                let changed = option_f64_changed(self.bluetooth.last_net_up, Some(up));
                self.bluetooth.last_net_up = Some(up);
                if changed || visibility_changed {
                    self.bluetooth.up_smoother.kick(
                        Some(up),
                        now,
                        config.timing.framerate,
                        RING_DEADBAND,
                        true,
                    );
                }
            }
            self.bluetooth.down_ring = self.bluetooth.down_smoother.value();
            self.bluetooth.up_ring = self.bluetooth.up_smoother.value();
        }
    }
}
