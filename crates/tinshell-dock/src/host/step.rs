use super::*;
use crate::config::DockConfig;
use crate::config::{
    APPLET_BATTERY, APPLET_BLUETOOTH, APPLET_BRIGHTNESS, APPLET_LOCK_SESSION, APPLET_OVERFLOW,
    APPLET_SCREENGRAB, APPLET_VOLUME, APPLET_WIFI, APPLET_WORKSPACES,
};

struct StepMenuRule<'a> {
    kind: crate::app::MenuKind,
    applet: &'a str,
    step: usize,
    panel_open: bool,
    config: &'a DockConfig,
    now: f64,
    now_ms: u64,
}

impl DockApp {
    pub(super) fn screengrab_resting_step(&self) -> usize {
        if self.models.screengrab.recording {
            1
        } else if self.menus.open == Some(crate::app::MenuKind::ScreengrabSettings) {
            3
        } else {
            0
        }
    }
    pub(super) fn sync_power_step(&mut self, now_ms: u64) {
        let now = now_ms as f64;
        let dur = self.typed_config.timing.external_change.max(0.0);
        let step = &mut self.models.power.step;
        if (step.target).abs() > 0.001 || (step.display).abs() > 0.001 {
            step.start_external(0, now, dur);
        }
    }
    pub(super) fn sync_lock_session_step(&mut self, now_ms: u64) {
        let now = now_ms as f64;
        let dur = self.typed_config.timing.external_change.max(0.0);
        let step = &mut self.models.lock_session.step;
        if (step.target).abs() > 0.001 || (step.display).abs() > 0.001 {
            step.start_external(0, now, dur);
        }
    }
    /// Keep the screengrab disc on the recording or settings slot while that
    /// state requires it, and return it to the default slot otherwise.
    pub(crate) fn sync_screengrab_step(&mut self, now_ms: u64) {
        let target = self.screengrab_resting_step();
        let now = now_ms as f64;
        let dur = self.typed_config.timing.external_change.max(0.0);
        let step = &mut self.models.screengrab.step;
        if (step.target - target as f64).abs() > 0.001
            || (step.display - target as f64).abs() > 0.001
        {
            step.start_external(target, now, dur);
        }
    }
    /// Run one selected step's action and apply its panel close rule.
    pub fn run_step_action(&mut self, key: &str, step: usize, now_ms: u64) {
        let config = self.typed_config.clone();
        let external = self.external.clone();
        let home = self.env.paths.home.clone();
        crate::applet_live::execute_step_action(&mut crate::applet_live::StepActionCtx {
            backend: &mut self.backend,
            models: &mut self.models,
            config: &config,
            key,
            step,
            now_ms,
            external: &external,
            home: &home,
        });
        let now = now_ms as f64;
        let panel_open = self.panel_hub.current() == Some(key);
        match key {
            APPLET_WIFI => self.apply_step_menu_rule(&StepMenuRule {
                kind: crate::app::MenuKind::Wifi,
                applet: APPLET_WIFI,
                step,
                panel_open,
                config: &config,
                now,
                now_ms,
            }),
            APPLET_BLUETOOTH => self.apply_step_menu_rule(&StepMenuRule {
                kind: crate::app::MenuKind::Bluetooth,
                applet: APPLET_BLUETOOTH,
                step,
                panel_open,
                config: &config,
                now,
                now_ms,
            }),
            APPLET_SCREENGRAB => {
                self.apply_step_screengrab_rule(step, panel_open, &config, now, now_ms);
            }
            APPLET_LOCK_SESSION if matches!(step, 2 | 3) && panel_open => {
                self.begin_close_open_panel(now);
            }
            APPLET_OVERFLOW => self.apply_step_overflow_rule(step, now, now_ms),
            _ => {}
        }
        self.sync_screengrab_step(now_ms);
        self.sync_power_step(now_ms);
        self.sync_lock_session_step(now_ms);
        self.sync_model_visibility();
        self.refresh_live_samples();
    }
    fn apply_step_menu_rule(&mut self, rule: &StepMenuRule<'_>) {
        let StepMenuRule {
            kind,
            applet,
            step,
            panel_open,
            config,
            now,
            now_ms,
        } = *rule;
        if step == 3 && panel_open {
            if self.menus.open == Some(kind) {
                self.close_menu(now_ms);
            } else {
                let opened =
                    self.menus
                        .toggle_at(kind, config, 1, config.appearance.menu.width, now);
                if opened {
                    self.prepare_menu(kind, now_ms);
                }
            }
        }
        self.models.refresh_group(
            &mut self.backend,
            config,
            applet,
            now_ms,
            self.live.panel.name.as_deref(),
            None,
        );
    }
    fn apply_step_screengrab_rule(
        &mut self,
        step: usize,
        panel_open: bool,
        config: &DockConfig,
        now: f64,
        now_ms: u64,
    ) {
        match step {
            0 if panel_open => {
                self.toggle_capture_menu(false, now_ms);
            }
            1 => {
                if self.models.screengrab.recording {
                    let _ = self.backend.call(APPLET_SCREENGRAB, "stopRecording", &[]);
                    self.models.screengrab.recording = false;
                    self.models.screengrab.start_ms = None;
                    self.models.screengrab.hidden = true;
                    self.models.screengrab.attention = false;
                    self.capture_active = false;
                    self.sync_capture_visibility(now);
                } else if panel_open {
                    self.toggle_capture_menu(true, now_ms);
                }
            }
            2 => {}
            3 if panel_open => {
                if self.menus.open == Some(crate::app::MenuKind::ScreengrabSettings) {
                    self.close_menu(now_ms);
                } else {
                    self.menus.toggle_at(
                        crate::app::MenuKind::ScreengrabSettings,
                        config,
                        1,
                        320.0,
                        now,
                    );
                    self.sync_open_menu_panel();
                }
            }
            _ => {}
        }
    }
    fn apply_step_overflow_rule(&mut self, step: usize, _now: f64, now_ms: u64) {
        match step {
            0 => {
                self.apply_overflow_mode_at(crate::state::OverflowMode::Hide, now_ms);
                self.models.overflow.set_direct(0);
            }
            1 => {
                self.apply_overflow_mode_at(crate::state::OverflowMode::Show, now_ms);
                self.models.overflow.set_direct(1);
            }
            2 => {
                self.apply_overflow_mode_at(crate::state::OverflowMode::Auto, now_ms);
                self.models.overflow.set_direct(2);
            }
            3 => {
                self.begin_move_mode(now_ms);
            }
            _ => {}
        }
    }
    pub(super) fn begin_move_mode(&mut self, now_ms: u64) {
        if self.row.is_move_mode()
            || self.pending_move_request.is_some()
            || self.pending_move_entry.is_some()
        {
            return;
        }
        self.cancel_startup_animation();
        let queued = self.pending_overflow_transition.take();
        let return_mode = queued.unwrap_or_else(|| self.row.mode());
        self.pending_move_request = Some(return_mode);
        let now = now_ms as f64;
        self.row.set_interaction_blocked(true);
        self.clear_input_for_transition(now);
        if self.menus.open.is_some() {
            self.close_menu(now_ms);
        }
        if self.panel_hub.is_open() {
            self.begin_close_open_panel(now);
        }
        self.close_overflow_panel(now);
        self.scene_dirty = true;
        self.deadline_cache = Some(0);
        self.advance_pending_move_request(now_ms);
    }
    pub(crate) fn start_move_mode_transition(
        &mut self,
        now_ms: u64,
        return_mode: crate::state::OverflowMode,
    ) {
        if self.row.is_overflow_transitioning() {
            return;
        }
        self.move_pointer_down = false;
        self.move_drag_origin = None;
        self.move_last_press_ms = None;
        let current = self.row.mode();
        self.close_overflow_panel(now_ms as f64);
        if current != crate::state::OverflowMode::Hide
            && self.start_mode_transition_motion(current, crate::state::OverflowMode::Hide, now_ms)
        {
            self.pending_move_entry = Some(return_mode);
            return;
        }
        self.enter_move_mode_now(now_ms, return_mode);
    }
    pub(super) fn toggle_capture_menu(&mut self, video: bool, now_ms: u64) {
        if self.menus.open == Some(crate::app::MenuKind::ScreengrabCapture) {
            if self.menus.capture_video == video {
                self.close_menu(now_ms);
            } else {
                self.menus.capture_video = video;
            }
            return;
        }
        let opened = self.menus.toggle_at(
            crate::app::MenuKind::ScreengrabCapture,
            &self.typed_config,
            1,
            142.0,
            now_ms as f64,
        );
        if opened {
            self.menus.capture_video = video;
        }
    }
    pub(super) fn apply_live_commit_state(&mut self, key: &str, value: f64) {
        let value = value.clamp(0.0, 100.0);
        if !value.is_finite() {
            return;
        }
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
    pub(super) fn commit_live_continuous(&mut self, key: &str, value: f64) {
        let value = value.clamp(0.0, 100.0);
        if !value.is_finite() {
            return;
        }
        self.apply_live_commit_state(key, value);
        match key {
            APPLET_VOLUME => {
                let _ = self
                    .backend
                    .call(APPLET_VOLUME, "setVolume", &[Value::from(value)]);
            }
            APPLET_BRIGHTNESS => {
                let _ = self.backend.call(
                    APPLET_BRIGHTNESS,
                    "setScreenBrightness",
                    &[Value::from(value)],
                );
            }
            _ => {}
        }
    }
    pub(super) fn flush_due_live_commits(&mut self, now_ms: u64) -> bool {
        let due = self.live_commits.take_due(now_ms);
        let changed = !due.is_empty();
        for (key, value) in due {
            self.commit_live_continuous(&key, value);
        }
        changed
    }
    pub(super) fn commit_continuous_value(&mut self, key: &str, value: f64, now_ms: f64) {
        let config = self.typed_config.clone();
        match key {
            APPLET_BATTERY => {
                let cap = (value.round() as i64).clamp(0, 100);
                let _ = self.backend.call(
                    "fs",
                    "writeFileAsync",
                    &[
                        Value::String(
                            "/sys/class/power_supply/BAT0/charge_control_end_threshold".to_string(),
                        ),
                        Value::String(cap.to_string()),
                    ],
                );
                let _ = self.backend.call(
                    APPLET_BATTERY,
                    "chargeThresholdStore.set",
                    &[
                        Value::String("chargeThreshold".to_string()),
                        Value::from(cap),
                    ],
                );
                // The store and sysfs writes land asynchronously; a synchronous
                // read here returns the old cap and pulls the released slider back.
                self.models.battery.cap = Some(cap as f64);
                self.models.battery.cap_verified = true;
                self.models.battery.slider.reading = cap as f64;
                self.models.battery.slider.target = cap as f64;
            }
            APPLET_WORKSPACES => {
                let ws = (1.0 + (value / 10.0).round()).clamp(1.0, 11.0) as i64;
                let _ = self
                    .backend
                    .call(APPLET_WORKSPACES, "jumpToWorkspace", &[Value::from(ws)]);
                self.models.workspaces.active = ws;
                self.models.workspaces.slider.apply(
                    ((ws - 1) * 10) as f64,
                    now_ms,
                    &config,
                    false,
                    false,
                );
            }
            _ => {}
        }
    }
}
