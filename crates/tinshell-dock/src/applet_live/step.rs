use super::*;
use crate::config::{
    APPLET_BLUETOOTH, APPLET_KEYBOARD, APPLET_LOCK_SESSION, APPLET_MEDIA, APPLET_PERFORMANCE,
    APPLET_POWER, APPLET_SCREENGRAB, APPLET_WIFI,
};

/// Close animation for one step applet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct StepAnim {
    pub(super) from: f64,
    pub(super) to: f64,
    pub(super) start_ms: f64,
    pub(super) dur_ms: f64,
    pub(super) commit: bool,
}

/// Live step selector animation state shared by step applets.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StepLive {
    pub display: f64,
    pub target: f64,
    pub(super) anim: Option<StepAnim>,
    pub spin_index: Option<usize>,
    pub spin_angle: f64,
    pub(super) spin_active: bool,
    pub(super) spin_ease_from: f64,
    pub(super) spin_ease_to: f64,
    pub(super) spin_ease_start_ms: f64,
    pub(super) spin_last_ms: f64,
    pub(super) spinning: bool,
}

impl StepLive {
    pub fn new(step: usize) -> Self {
        Self {
            display: step as f64,
            target: step as f64,
            ..Self::default()
        }
    }

    pub fn is_animating(&self) -> bool {
        self.anim.is_some() || self.spinning
    }

    pub fn start_external(&mut self, step: usize, now_ms: f64, dur_ms: f64) {
        let to = step as f64;
        // A pending snap keeps its commit; external changes wait for it.
        if self.anim.is_some_and(|anim| anim.commit) {
            self.target = to;
            return;
        }
        let same_target = (self.target - to).abs() < 0.001;
        self.target = to;
        if same_target {
            if self.anim.is_none() && (self.display - to).abs() > 0.001 {
                self.start_external_glide(now_ms, dur_ms);
            }
            return;
        }
        self.start_external_glide(now_ms, dur_ms);
    }

    pub(super) fn start_external_glide(&mut self, now_ms: f64, dur_ms: f64) {
        let to = self.target;
        if dur_ms <= 0.0 || !now_ms.is_finite() || (self.display - to).abs() <= 0.001 {
            self.display = to;
            self.anim = None;
            return;
        }
        self.anim = Some(StepAnim {
            from: self.display,
            to,
            start_ms: now_ms,
            dur_ms,
            commit: false,
        });
    }

    pub fn start_snap(&mut self, step: usize, now_ms: f64, dur_ms: f64) {
        let to = step as f64;
        self.target = to;
        if dur_ms <= 0.0 || !now_ms.is_finite() {
            self.display = to;
            self.anim = None;
            return;
        }
        self.anim = Some(StepAnim {
            from: self.display,
            to,
            start_ms: now_ms,
            dur_ms,
            commit: true,
        });
    }

    pub fn set_direct(&mut self, step: usize) {
        self.display = step as f64;
        self.target = step as f64;
        self.anim = None;
    }

    pub fn drag_to(&mut self, value: f64) {
        self.display = value;
        self.target = value;
        self.anim = None;
    }

    pub fn set_spin(&mut self, index: usize, active: bool, now_ms: f64) {
        if active {
            self.spin_index = Some(index);
            self.spin_active = true;
            self.spinning = true;
            if self.spin_last_ms <= 0.0 {
                self.spin_last_ms = now_ms;
            }
            return;
        }
        self.spin_active = false;
        if self.spin_angle.abs() <= 0.001 {
            self.spin_index = None;
            self.spin_angle = 0.0;
            self.spinning = false;
            return;
        }
        self.spinning = true;
        self.spin_ease_from = self.spin_angle;
        self.spin_ease_to =
            (self.spin_angle / (2.0 * std::f64::consts::PI)).round() * 2.0 * std::f64::consts::PI;
        self.spin_ease_start_ms = now_ms;
    }

    /// Advance animations for `now_ms`. Returns the selected step once a snap
    /// animation commits.
    pub fn tick(&mut self, now_ms: f64, config: &DockConfig) -> Option<usize> {
        let mut commit = None;
        if let Some(anim) = self.anim {
            let t = if anim.dur_ms <= 0.0 {
                1.0
            } else {
                ((now_ms - anim.start_ms) / anim.dur_ms).clamp(0.0, 1.0)
            };
            self.display = anim.from + (anim.to - anim.from) * ease_quad_in_out(t);
            if t >= 1.0 {
                self.display = anim.to;
                self.anim = None;
                if anim.commit {
                    commit = Some(anim.to.round().max(0.0) as usize);
                }
                if (self.target - self.display).abs() > 0.001 {
                    self.start_external_glide(now_ms, config.timing.external_change.max(0.0));
                }
            }
        }
        if self.spinning {
            if self.spin_active {
                let dt = ((now_ms - self.spin_last_ms) / 1000.0).max(0.0);
                self.spin_angle += std::f64::consts::TAU * dt * 1000.0 / SPIN_TURN_MS;
                self.spin_last_ms = now_ms;
            } else {
                let t = ((now_ms - self.spin_ease_start_ms) / SPIN_EASE_BACK_MS).clamp(0.0, 1.0);
                self.spin_angle = self.spin_ease_from
                    + (self.spin_ease_to - self.spin_ease_from) * ease_out_cubic(t);
                if t >= 1.0 {
                    self.spin_angle = 0.0;
                    self.spin_index = None;
                    self.spinning = false;
                }
            }
        }
        commit
    }

    pub fn next_deadline_ms(&self, now_ms: f64, config: &DockConfig) -> Option<f64> {
        let anim = self.anim.and_then(|anim| {
            frame_deadline_ms(anim.start_ms, anim.dur_ms, now_ms, config.timing.framerate)
        });
        let spin = if self.spinning {
            if self.spin_active {
                frame_interval_ms(config.timing.framerate).map(|interval| now_ms + interval)
            } else {
                frame_deadline_ms(
                    self.spin_ease_start_ms,
                    SPIN_EASE_BACK_MS,
                    now_ms,
                    config.timing.framerate,
                )
            }
        } else {
            None
        };
        [anim, spin]
            .into_iter()
            .flatten()
            .min_by(|a, b| a.total_cmp(b))
    }
}

/// Action requested by a step selection, applied by the dock host.
#[derive(Debug, Clone, PartialEq)]
pub enum StepAction {
    Select { key: String, step: usize },
}

/// Backend, models and caller context for one selected step action.
pub struct StepActionCtx<'a> {
    pub backend: &'a mut Backend,
    pub models: &'a mut LiveModels,
    pub config: &'a DockConfig,
    pub key: &'a str,
    pub step: usize,
    pub now_ms: u64,
    pub external: &'a Arc<dyn ExternalRunner>,
    pub home: &'a Path,
}

/// Action requested by a selected step.
pub fn execute_step_action(ctx: &mut StepActionCtx<'_>) {
    let _ = execute_step_action_result(ctx);
}

/// Run one selected step and report backend refusals instead of discarding
/// them. The dock ignores the result; the greeter surfaces it.
pub fn execute_step_action_result(ctx: &mut StepActionCtx<'_>) -> Result<(), String> {
    let now = ctx.now_ms as f64;
    match ctx.key {
        APPLET_PERFORMANCE => step_action_performance_result(ctx.backend, ctx.models, ctx.step),
        APPLET_MEDIA => step_action_media(ctx.backend, ctx.models, ctx.external, ctx.step),
        APPLET_WIFI => {
            step_action_wifi(ctx.backend, ctx.models, ctx.config, ctx.step, now);
            Ok(())
        }
        APPLET_BLUETOOTH => {
            step_action_bluetooth(ctx.backend, ctx.models, ctx.config, ctx.step, now);
            Ok(())
        }
        APPLET_LOCK_SESSION => {
            step_action_lock_session(ctx.backend, ctx.models, ctx.step);
            Ok(())
        }
        APPLET_POWER => step_action_power_result(ctx.backend, ctx.step),
        APPLET_KEYBOARD => {
            step_action_keyboard(ctx.backend, ctx.models, ctx.step);
            Ok(())
        }
        APPLET_SCREENGRAB => {
            step_action_screengrab(ctx.config, ctx.external, ctx.home, ctx.step);
            Ok(())
        }
        _ => Ok(()),
    }
}

fn backend_error(envelope: &AppletEnvelope) -> Option<String> {
    match envelope {
        AppletEnvelope::Error(error) => Some(error.message.clone()),
        AppletEnvelope::Ok(_) => None,
    }
}

fn step_action_performance_result(
    backend: &mut Backend,
    models: &mut LiveModels,
    step: usize,
) -> Result<(), String> {
    match step {
        0 => {
            let _ = backend.call(
                "power-profile",
                "profileStore.set",
                &[Value::String("autoProfile".to_string()), Value::Bool(true)],
            );
            let on_ac = matches!(
                backend.call(
                    "fs",
                    "readFileAsync",
                    &[Value::String("/sys/class/power_supply/AC0/online".to_string())],
                ),
                AppletEnvelope::Ok(Value::String(ref text)) if text.trim() == "1"
            );
            let target = if on_ac { "balanced" } else { "power-saver" };
            let envelope = backend.call(
                "power-profile",
                "writeProfile",
                &[Value::String(target.to_string())],
            );
            if let Some(error) = backend_error(&envelope) {
                return Err(error);
            }
            models.performance.auto_mode = true;
            models.performance.profile = target.to_string();
            models.performance.profile_restored = true;
        }
        other => {
            let profile = match other {
                1 => "power-saver",
                2 => "balanced",
                _ => "performance",
            };
            let envelope = backend.call(
                "power-profile",
                "writeProfile",
                &[Value::String(profile.to_string())],
            );
            if let Some(error) = backend_error(&envelope) {
                return Err(error);
            }
            let _ = backend.call(
                "power-profile",
                "profileStore.set",
                &[Value::String("autoProfile".to_string()), Value::Bool(false)],
            );
            let _ = backend.call(
                "power-profile",
                "profileStore.set",
                &[
                    Value::String("profile".to_string()),
                    Value::String(profile.to_string()),
                ],
            );
            models.performance.auto_mode = false;
            models.performance.profile = profile.to_string();
            models.performance.profile_restored = true;
        }
    }
    Ok(())
}

fn step_action_media(
    backend: &mut Backend,
    models: &mut LiveModels,
    external: &Arc<dyn ExternalRunner>,
    step: usize,
) -> Result<(), String> {
    match step {
        0 => {
            let envelope = backend.call("mpris", "playPause", &[]);
            if let Some(error) = backend_error(&envelope) {
                return Err(error);
            }
        }
        1 => {
            let hyprctl = |args: &[&str]| {
                let args: Vec<String> = args.iter().map(|arg| (*arg).to_string()).collect();
                external.run(Path::new("hyprctl"), &args)
            };
            let Some(output) = hyprctl(&["-j", "clients"]) else {
                return Err("hyprctl is unavailable".to_string());
            };
            {
                let clients = String::from_utf8_lossy(&output.stdout).to_string();
                if let AppletEnvelope::Ok(window) = backend.call(
                    "media-window",
                    "findMediaWindow",
                    &[
                        Value::String(clients.clone()),
                        Value::String(models.media.player.clone()),
                        Value::String(models.media.title.clone()),
                        Value::String(models.media.artist.clone()),
                    ],
                ) {
                    if let Some(origin) = models.media.goto_origin.take() {
                        let addr = origin.0.filter(|addr| clients.contains(addr));
                        let dispatch = if let Some(addr) = addr {
                            Some(("focuswindow", format!("address:{addr}")))
                        } else {
                            Some(("workspace", origin.1.to_string()))
                        };
                        if let Some((verb, arg)) = dispatch {
                            let _ = hyprctl(&["dispatch", verb, &arg]);
                        }
                    } else {
                        let addr = window.get("addr").and_then(Value::as_str);
                        let ws = window.get("ws").and_then(Value::as_i64);
                        let origin_ws = hyprctl(&["-j", "activeworkspace"])
                            .and_then(|out| {
                                serde_json::from_slice::<Value>(&out.stdout)
                                    .ok()
                                    .and_then(|v| v.get("id").and_then(Value::as_i64))
                            })
                            .unwrap_or(1);
                        models.media.goto_origin = Some((addr.map(str::to_string), origin_ws));
                        if let Some(addr) = addr {
                            let _ =
                                hyprctl(&["dispatch", "focuswindow", &format!("address:{addr}")]);
                        } else if let Some(ws) = ws {
                            let _ = hyprctl(&["dispatch", "workspace", &ws.to_string()]);
                        }
                    }
                }
            }
        }
        2 => {
            let envelope = backend.call("mpris", "previous", &[]);
            if let Some(error) = backend_error(&envelope) {
                return Err(error);
            }
        }
        3 => {
            let envelope = backend.call("mpris", "next", &[]);
            if let Some(error) = backend_error(&envelope) {
                return Err(error);
            }
        }
        _ => {}
    }
    Ok(())
}

fn step_action_wifi(
    backend: &mut Backend,
    models: &mut LiveModels,
    config: &DockConfig,
    step: usize,
    now: f64,
) {
    match step {
        0 | 1 => {
            let enable = step == 1;
            if models.wifi.pending_toggle == Some(enable) {
                return;
            }
            if models.wifi.pending_toggle.is_none() {
                models.wifi.pending_toggle_previous = Some(models.wifi.enabled);
            }
            models.wifi.pending_toggle = Some(enable);
            models.wifi.enabled = enable;
            models.wifi.menu_error = None;
            models.finish_wifi_refresh(backend, config, now);
            let result = backend.call(APPLET_WIFI, "setWifiEnabled", &[Value::Bool(enable)]);
            if let AppletEnvelope::Error(error) = result {
                models.wifi.rollback_toggle();
                models.wifi.menu_error = Some(error.message);
                models.refresh_wifi(backend, config, now);
            }
        }
        2 if models.wifi.enabled => {
            if models.wifi.scanning {
                models.wifi.scanning = false;
                models.wifi.menu_scan = false;
                models.wifi.scan_deadline_ms = None;
                models.wifi.step.set_spin(2, false, now);
            } else {
                models.wifi.scanning = true;
                let _ = backend.call(APPLET_WIFI, "rescanWifi", &[]);
                models.wifi.scan_deadline_ms = Some(now + 2800.0);
                models.wifi.step.set_spin(2, true, now);
            }
        }
        3 => {}
        _ => {}
    }
}

fn step_action_bluetooth(
    backend: &mut Backend,
    models: &mut LiveModels,
    config: &DockConfig,
    step: usize,
    now: f64,
) {
    match step {
        0 | 1 => {
            let enable = step == 1;
            if models.bluetooth.pending_toggle == Some(enable) {
                return;
            }
            if models.bluetooth.pending_toggle.is_none() {
                models.bluetooth.pending_toggle_previous = Some(models.bluetooth.enabled);
            }
            models.bluetooth.pending_toggle = Some(enable);
            models.bluetooth.enabled = enable;
            models.bluetooth.menu_error = None;
            models.finish_bluetooth_refresh(config, now);
            let result = backend.call(
                APPLET_BLUETOOTH,
                "setBluetoothEnabled",
                &[Value::Bool(enable)],
            );
            let _ = backend.call(
                APPLET_BLUETOOTH,
                "bluetoothEnabledStore.set",
                &[
                    Value::String("bluetoothEnabled".to_string()),
                    Value::Bool(enable),
                ],
            );
            if !crate::app::action_is_pending(&result) {
                let (ok, error) = crate::app::connect_result(result);
                if ok {
                    models.bluetooth.pending_toggle = None;
                    models.bluetooth.pending_toggle_previous = None;
                    models.finish_bluetooth_refresh(config, now);
                } else {
                    models.bluetooth.rollback_toggle();
                    models.bluetooth.menu_error =
                        Some(error.unwrap_or_else(|| "Bluetooth toggle failed".into()));
                    models.refresh_bluetooth(backend, config, now);
                }
            }
        }
        2 if models.bluetooth.enabled => {
            let discovering =
                call_bool(backend, APPLET_BLUETOOTH, "adapterDiscovering", &[]).unwrap_or(false);
            if discovering {
                let _ = backend.call(APPLET_BLUETOOTH, "stopDiscovery", &[]);
            } else {
                let _ = backend.call(APPLET_BLUETOOTH, "startDiscovery", &[]);
            }
        }
        3 => {}
        _ => {}
    }
}

fn step_action_lock_session(backend: &mut Backend, models: &mut LiveModels, step: usize) {
    match step {
        0 => {
            let desired = !models.lock_session.inhibit;
            if models.lock_session.pending_inhibit == Some(desired) {
                return;
            }
            if models.lock_session.pending_inhibit.is_none() {
                models.lock_session.pending_inhibit_previous = Some(models.lock_session.inhibit);
            }
            models.lock_session.pending_inhibit = Some(desired);
            models.lock_session.inhibit = desired;
            let result = backend.call(
                APPLET_POWER,
                "executePowerAction",
                &[Value::String("inhibit".to_string()), Value::Bool(true)],
            );
            if matches!(result, AppletEnvelope::Error(_)) {
                models.lock_session.rollback_inhibit();
            }
        }
        1 => {
            let desired = !models.lock_session.dnd_enabled;
            match backend.call("notifications", "setDnd", &[Value::Bool(desired)]) {
                AppletEnvelope::Ok(value) => {
                    let reported = value.as_bool().unwrap_or(desired);
                    models.lock_session.apply_dnd_state(reported);
                }
                AppletEnvelope::Error(_) => {}
            }
        }
        2 => {
            let _ = backend.call(
                APPLET_POWER,
                "executePowerAction",
                &[Value::String("lock".to_string()), Value::Bool(true)],
            );
        }
        3 => {
            let _ = backend.call(
                APPLET_POWER,
                "executePowerAction",
                &[Value::String("logout".to_string()), Value::Bool(true)],
            );
        }
        _ => {}
    }
}

fn step_action_power_result(backend: &mut Backend, step: usize) -> Result<(), String> {
    let action = match step {
        0 => "sleep",
        1 => "hibernate",
        2 => "reboot",
        _ => "shutdown",
    };
    let envelope = backend.call(
        APPLET_POWER,
        "executePowerAction",
        &[Value::String(action.to_string()), Value::Bool(true)],
    );
    if let Some(error) = backend_error(&envelope) {
        return Err(error);
    }
    Ok(())
}

fn step_action_keyboard(backend: &mut Backend, models: &mut LiveModels, step: usize) {
    let enabled = call_bool(backend, APPLET_KEYBOARD, "enabled", &[]).unwrap_or(false);
    if enabled && models.keyboard.tablet_active {
        let mode = match step {
            0 => Some("hide"),
            1 => Some("show"),
            2 => Some("auto"),
            _ => None,
        };
        if let Some(mode) = mode {
            let _ = backend.call(
                APPLET_KEYBOARD,
                "setShowMode",
                &[Value::String(mode.to_string())],
            );
            models.keyboard.show_mode = mode.to_string();
            models.keyboard.step.set_direct(step);
            models.keyboard.step.target = step as f64;
        } else if step == 3 {
            let _ = backend.call(APPLET_KEYBOARD, "nextLayout", &[]);
            models.keyboard.step.set_direct(3);
            models.keyboard.step.target = 3.0;
        }
    }
}

fn step_action_screengrab(
    config: &DockConfig,
    external: &Arc<dyn ExternalRunner>,
    home: &Path,
    step: usize,
) {
    match step {
        0 | 1 | 3 => {}
        2 => {
            let dir = config.screengrab.dir.clone();
            let home = home.to_path_buf();
            let runner = external.clone();
            std::thread::spawn(move || {
                let expanded = if let Some(rest) = dir.strip_prefix("~/") {
                    home.join(rest).to_string_lossy().to_string()
                } else {
                    dir
                };
                let _ = runner.run(Path::new("xdg-open"), &[expanded]);
            });
        }
        _ => {}
    }
}

/// Pointer helpers for panel drags shared with the renderer.
pub fn panel_grow_coord(geometry: &DockGeometry, x: f64, y: f64) -> f64 {
    match geometry.row_axis {
        Axis::Y => x,
        Axis::X => y,
    }
}

pub fn panel_value_coord(geometry: &DockGeometry, x: f64, y: f64) -> f64 {
    match geometry.grow_axis {
        Axis::Y => y,
        Axis::X => x,
    }
}

pub fn step_value_from_coord(
    config: &DockConfig,
    geometry: &DockGeometry,
    coord: f64,
    count: usize,
) -> f64 {
    let max = count.saturating_sub(1).max(1) as f64;
    icon_centre_y_to_value(config, geometry, coord, 0.0, max)
}

pub fn step_coord_for_value(
    config: &DockConfig,
    geometry: &DockGeometry,
    value: f64,
    count: usize,
) -> f64 {
    let max = count.saturating_sub(1).max(1) as f64;
    value_to_icon_centre_y(config, geometry, value, 0.0, max)
}
