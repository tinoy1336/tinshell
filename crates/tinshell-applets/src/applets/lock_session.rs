//! Lock-session dock applet module.
//!
//! Parked in overflow by default. Steps toggle the sleep inhibitor, toggle
//! notification popups through notifications DND, lock the session and log out.
//! The Sleep step glyph tracks the live inhibit state and the Notifications
//! step glyph tracks the current DND state.

use serde_json::Value;
use tinshell_draw::{Canvas, Paint, TextStyleWeight};

use crate::applet::{Applet, AppletIcon};
use crate::backend::BackendUpdate;
use crate::domains::power::PowerAction;

#[derive(Debug, Clone, PartialEq)]
pub struct LockSessionIcons {
    pub sleep_blocked: String,
    pub sleep_allowed: String,
    pub notifications: String,
    pub notifications_blocked: String,
    pub lock_session_locked_allowed: String,
    pub lock_session_locked_blocked: String,
    pub lock_session_unlocked_allowed: String,
    pub lock_session_unlocked_blocked: String,
    pub lock: String,
    pub logout: String,
}

impl Default for LockSessionIcons {
    fn default() -> Self {
        Self {
            sleep_blocked: "\u{f023}".into(),
            sleep_allowed: "\u{f09c}".into(),
            notifications: "\u{f0f3}".into(),
            notifications_blocked: "\u{f1f6}".into(),
            lock_session_locked_allowed: "\u{f033e}".into(),
            lock_session_locked_blocked: "\u{f16a9}".into(),
            lock_session_unlocked_allowed: "\u{f033f}".into(),
            lock_session_unlocked_blocked: "\u{f16ac}".into(),
            lock: "\u{edcc}".into(),
            logout: "\u{f08b}".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LockSessionConfig {
    pub font_family: String,
    pub font_icon_size: f64,
    pub disc: Paint,
    pub backdrop_alpha: f64,
    pub disc_over_backdrop: bool,
    pub text_shadow: Paint,
    pub text_shadow_offset: f64,
    pub icons: LockSessionIcons,
    pub step_colours: [Paint; 4],
    pub danger: Paint,
}

impl Default for LockSessionConfig {
    fn default() -> Self {
        Self {
            font_family: "JetBrainsMono Nerd Font".into(),
            font_icon_size: 15.0,
            disc: Paint::new(0.04, 0.05, 0.07, 0.45),
            backdrop_alpha: 0.35,
            disc_over_backdrop: true,
            text_shadow: Paint::new(0.0, 0.0, 0.0, 0.44),
            text_shadow_offset: 1.0,
            icons: LockSessionIcons::default(),
            step_colours: [
                Paint::new(0.92, 0.92, 0.92, 0.8),
                Paint::new(0.92, 0.92, 0.92, 0.8),
                Paint::new(0.3, 0.6, 0.95, 0.9),
                Paint::new(0.85, 0.25, 0.25, 0.8),
            ],
            danger: Paint::new(0.9, 0.3, 0.3, 0.9),
        }
    }
}

fn number_at(value: Option<&Value>, fallback: f64) -> f64 {
    value.and_then(Value::as_f64).unwrap_or(fallback)
}

fn string_at(value: Option<&Value>, fallback: &str) -> String {
    value
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| fallback.to_string())
}

fn parse_paint(value: Option<&Value>, fallback: Paint) -> Paint {
    let Some(object) = value.and_then(Value::as_object) else {
        return fallback;
    };
    let items = object.get("rgb").and_then(Value::as_array);
    let channels = items.and_then(|items| {
        if items.len() == 3 {
            Some((items[0].as_f64()?, items[1].as_f64()?, items[2].as_f64()?))
        } else {
            None
        }
    });
    match channels {
        Some((red, green, blue)) => {
            Paint::new(red, green, blue, number_at(object.get("alpha"), fallback.a))
        }
        None => fallback,
    }
}

impl LockSessionConfig {
    pub fn from_dock_config(root: &Value) -> Self {
        let defaults = Self::default();
        let fonts = root.get("fonts");
        let appearance = root.get("appearance");
        let icons = appearance.and_then(|value| value.get("icons"));
        let step_items = appearance
            .and_then(|value| value.get("stepColours"))
            .and_then(|value| value.get("lockSession"))
            .and_then(Value::as_array);
        let mut steps = defaults.step_colours;
        if let Some(items) = step_items {
            for (index, item) in items.iter().take(4).enumerate() {
                steps[index] = parse_paint(Some(item), defaults.step_colours[index]);
            }
        }
        let fallback = LockSessionIcons::default();
        Self {
            font_family: string_at(fonts.and_then(|v| v.get("family")), &defaults.font_family),
            font_icon_size: number_at(
                fonts.and_then(|v| v.get("iconSize")),
                defaults.font_icon_size,
            ),
            disc: parse_paint(appearance.and_then(|v| v.get("disc")), defaults.disc),
            backdrop_alpha: number_at(
                appearance
                    .and_then(|v| v.get("backdrop"))
                    .and_then(|v| v.get("alpha")),
                defaults.backdrop_alpha,
            ),
            disc_over_backdrop: true,
            text_shadow: parse_paint(
                appearance.and_then(|v| v.get("textShadow")),
                defaults.text_shadow,
            ),
            text_shadow_offset: number_at(
                appearance
                    .and_then(|v| v.get("textShadow"))
                    .and_then(|v| v.get("offset")),
                defaults.text_shadow_offset,
            ),
            icons: LockSessionIcons {
                sleep_blocked: string_at(
                    icons.and_then(|v| v.get("sleepBlocked")),
                    &fallback.sleep_blocked,
                ),
                sleep_allowed: string_at(
                    icons.and_then(|v| v.get("sleepAllowed")),
                    &fallback.sleep_allowed,
                ),
                notifications: string_at(
                    icons.and_then(|v| v.get("notifications")),
                    &fallback.notifications,
                ),
                notifications_blocked: string_at(
                    icons.and_then(|v| v.get("notificationsBlocked")),
                    &fallback.notifications_blocked,
                ),
                lock_session_locked_allowed: string_at(
                    icons.and_then(|v| v.get("lockSessionLockedAllowed")),
                    &fallback.lock_session_locked_allowed,
                ),
                lock_session_locked_blocked: string_at(
                    icons.and_then(|v| v.get("lockSessionLockedBlocked")),
                    &fallback.lock_session_locked_blocked,
                ),
                lock_session_unlocked_allowed: string_at(
                    icons.and_then(|v| v.get("lockSessionUnlockedAllowed")),
                    &fallback.lock_session_unlocked_allowed,
                ),
                lock_session_unlocked_blocked: string_at(
                    icons.and_then(|v| v.get("lockSessionUnlockedBlocked")),
                    &fallback.lock_session_unlocked_blocked,
                ),
                lock: string_at(icons.and_then(|v| v.get("lock")), &fallback.lock),
                logout: string_at(icons.and_then(|v| v.get("logout")), &fallback.logout),
            },
            step_colours: steps,
            danger: parse_paint(
                appearance
                    .and_then(|v| v.get("menu"))
                    .and_then(|v| v.get("danger")),
                defaults.danger,
            ),
        }
    }

    fn effective_disc_alpha(&self) -> f64 {
        if self.disc_over_backdrop {
            (self.disc.a - self.backdrop_alpha).clamp(0.0, 1.0)
        } else {
            self.disc.a
        }
    }

    fn disc_paint(&self) -> Paint {
        self.disc.with_alpha(self.effective_disc_alpha())
    }

    fn shadow_paint(&self, alpha: f64) -> Paint {
        self.text_shadow.with_alpha(alpha)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockSessionStep {
    pub label: &'static str,
    pub emoji: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DockGlyph {
    pub emoji: String,
    pub colour: Paint,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockSessionStepEffect {
    pub power_action: Option<PowerAction>,
    pub notification_toggle: bool,
    pub close: bool,
    pub redraw_after_action: bool,
}

pub struct LockSessionApplet {
    config: LockSessionConfig,
    inhibit_active: bool,
    pending_inhibit: Option<bool>,
    pending_inhibit_previous: Option<bool>,
    dnd_enabled: bool,
    hidden: bool,
}

impl LockSessionApplet {
    pub fn new() -> Self {
        Self::with_config(LockSessionConfig::default())
    }

    pub fn with_config(config: LockSessionConfig) -> Self {
        Self {
            config,
            inhibit_active: false,
            pending_inhibit: None,
            pending_inhibit_previous: None,
            dnd_enabled: false,
            hidden: true,
        }
    }

    pub fn dnd_enabled(&self) -> bool {
        self.dnd_enabled
    }

    pub fn notifications_allowed(&self) -> bool {
        !self.dnd_enabled
    }

    pub fn set_dnd_enabled(&mut self, enabled: bool) {
        self.dnd_enabled = enabled;
    }

    pub fn apply_dnd_state(&mut self, enabled: bool) -> bool {
        self.dnd_enabled = enabled;
        true
    }

    pub fn config(&self) -> &LockSessionConfig {
        &self.config
    }

    pub fn set_inhibit_active(&mut self, active: bool) {
        self.inhibit_active = active;
    }

    pub fn inhibit_active(&self) -> bool {
        self.inhibit_active
    }

    pub fn pending_inhibit(&self) -> Option<bool> {
        self.pending_inhibit
    }

    /// Toggle the sleep inhibitor immediately and hold the desired state until
    /// the backend confirms or fails it.
    fn begin_inhibit_toggle(&mut self) {
        let desired = !self.inhibit_active;
        if self.pending_inhibit == Some(desired) {
            return;
        }
        if self.pending_inhibit.is_none() {
            self.pending_inhibit_previous = Some(self.inhibit_active);
        }
        self.pending_inhibit = Some(desired);
        self.inhibit_active = desired;
    }

    /// Apply one inhibit status reading. A mismatching reading is stale while
    /// a toggle is pending; only a pushed confirmation clears the pending
    /// intent.
    pub fn apply_inhibit_status(&mut self, active: bool, confirm: bool) -> bool {
        if let Some(desired) = self.pending_inhibit {
            if active != desired {
                return false;
            }
            if confirm {
                self.pending_inhibit = None;
                self.pending_inhibit_previous = None;
            }
        }
        self.inhibit_active = active;
        true
    }

    pub fn accept_inhibit_state(&mut self, active: bool) -> bool {
        if let Some(desired) = self.pending_inhibit
            && active != desired
        {
            return false;
        }
        self.inhibit_active = active;
        true
    }

    /// Settle an explicit action result. A failed action restores the last
    /// confirmed state; a matching success settles the pending intent.
    pub fn resolve_inhibit_result(&mut self, ok: bool, reported: Option<bool>) -> bool {
        if let Some(desired) = self.pending_inhibit {
            if reported.is_some_and(|active| active != desired) {
                return false;
            }
            if ok {
                if let Some(active) = reported {
                    self.inhibit_active = active;
                }
                self.pending_inhibit = None;
                self.pending_inhibit_previous = None;
            } else {
                self.rollback_inhibit();
            }
            return ok;
        }
        if ok && let Some(active) = reported {
            self.inhibit_active = active;
        }
        ok
    }

    pub fn rollback_inhibit(&mut self) -> Option<bool> {
        self.pending_inhibit = None;
        let previous = self.pending_inhibit_previous.take();
        if let Some(previous) = previous {
            self.inhibit_active = previous;
        }
        previous
    }

    /// Parked in overflow by default, so the host hides it until revealed.
    pub fn hidden(&self) -> bool {
        self.hidden
    }

    pub fn set_hidden(&mut self, hidden: bool) {
        self.hidden = hidden;
    }

    /// Closed disc glyph for the current lock and notifications state.
    pub fn disc_glyph(&self) -> &str {
        let icons = &self.config.icons;
        match (self.inhibit_active, self.dnd_enabled) {
            (true, false) => &icons.lock_session_locked_allowed,
            (true, true) => &icons.lock_session_locked_blocked,
            (false, false) => &icons.lock_session_unlocked_allowed,
            (false, true) => &icons.lock_session_unlocked_blocked,
        }
    }

    pub fn initial_step(&self) -> u8 {
        0
    }

    pub fn step_colour(&self, index: usize) -> Paint {
        let alert = match index {
            0 => self.inhibit_active,
            1 => self.dnd_enabled,
            _ => false,
        };
        if alert {
            return self.config.danger;
        }
        self.config
            .step_colours
            .get(index)
            .copied()
            .unwrap_or(self.config.step_colours[0])
    }

    /// Disc glyph colour: danger red for locked or blocked states, normal ink
    /// for unlocked and notifications allowed.
    pub fn disc_colour(&self) -> Paint {
        if self.inhibit_active || self.dnd_enabled {
            self.config.danger
        } else {
            Paint::new(0.9, 0.9, 0.9, 0.9)
        }
    }

    /// Step definitions read the live inhibit state for the Sleep glyph.
    pub fn steps(&self) -> [LockSessionStep; 4] {
        let icons = &self.config.icons;
        [
            LockSessionStep {
                label: "Sleep",
                emoji: if self.inhibit_active {
                    icons.lock_session_locked_allowed.clone()
                } else {
                    icons.lock_session_unlocked_allowed.clone()
                },
            },
            LockSessionStep {
                label: if self.dnd_enabled {
                    "Notifications blocked"
                } else {
                    "Notifications allowed"
                },
                emoji: if self.dnd_enabled {
                    icons.notifications_blocked.clone()
                } else {
                    icons.notifications.clone()
                },
            },
            LockSessionStep {
                label: "Lock",
                emoji: icons.lock.clone(),
            },
            LockSessionStep {
                label: "Logout",
                emoji: icons.logout.clone(),
            },
        ]
    }

    /// Closed-state glyph identity for the dock, with its fixed colour.
    pub fn dock_glyph(&self) -> DockGlyph {
        DockGlyph {
            emoji: self.disc_glyph().to_string(),
            colour: self.disc_colour(),
        }
    }

    pub fn on_select(&mut self, step: u8) -> LockSessionStepEffect {
        if step == 0 {
            self.begin_inhibit_toggle();
        }
        if step == 1 {
            self.dnd_enabled = !self.dnd_enabled;
        }
        match step {
            0 => LockSessionStepEffect {
                power_action: Some(PowerAction::Inhibit),
                notification_toggle: false,
                close: false,
                redraw_after_action: true,
            },
            1 => LockSessionStepEffect {
                power_action: None,
                notification_toggle: true,
                close: false,
                redraw_after_action: false,
            },
            2 => LockSessionStepEffect {
                power_action: Some(PowerAction::Lock),
                notification_toggle: false,
                close: true,
                redraw_after_action: false,
            },
            3 => LockSessionStepEffect {
                power_action: Some(PowerAction::Logout),
                notification_toggle: false,
                close: true,
                redraw_after_action: false,
            },
            _ => LockSessionStepEffect {
                power_action: None,
                notification_toggle: false,
                close: false,
                redraw_after_action: false,
            },
        }
    }

    pub fn draw_at(&self, canvas: &Canvas, cx: f64, cy: f64, size: f64, ring_fill: f64) {
        let ring_fill = ring_fill.clamp(0.0, 1.0);
        canvas.fill_circle(cx, cy, size / 2.0, self.config.disc_paint());
        let glyph = self.disc_glyph();
        let colour = self.disc_colour();
        let shadow = (
            self.config
                .shadow_paint(self.config.text_shadow.a * ring_fill),
            self.config.text_shadow_offset,
        );
        let _ = canvas.draw_glyph(
            cx,
            cy,
            glyph,
            &self.config.font_family,
            self.config.font_icon_size,
            Paint::new(colour.r, colour.g, colour.b, colour.a * ring_fill),
            TextStyleWeight::Normal,
            Some(shadow),
        );
    }
}

impl Default for LockSessionApplet {
    fn default() -> Self {
        Self::new()
    }
}

impl Applet for LockSessionApplet {
    fn key(&self) -> &'static str {
        "lockSession"
    }

    fn draw_icon(&self, icon: &AppletIcon<'_>) {
        self.draw_at(icon.canvas, icon.center.0, icon.center.1, icon.size, 1.0);
    }

    fn on_backend_update(&mut self, update: &BackendUpdate) {
        match update.domain.as_str() {
            "power" => {
                if update.member == "isInhibitActive" {
                    if let Some(active) = update.value.as_bool() {
                        let _ = self.apply_inhibit_status(active, true);
                    }
                } else if update.member == "powerActionResult" {
                    let ok = update.value.get("ok").and_then(Value::as_bool);
                    let reported = update.value.get("inhibit").and_then(Value::as_bool);
                    if let Some(ok) = ok {
                        let _ = self.resolve_inhibit_result(ok, reported);
                    }
                }
            }
            "notifications" => {
                if matches!(update.member.as_str(), "isDndEnabled" | "dndEnabled")
                    && let Some(enabled) = update.value.as_bool()
                {
                    self.apply_dnd_state(enabled);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_ui::headless::{HeadlessSurface, RenderTarget};

    #[test]
    fn default_config_matches_dock_icons_and_step_colours() {
        let config = LockSessionConfig::default();
        assert_eq!(config.icons.sleep_blocked, "\u{f023}");
        assert_eq!(config.icons.sleep_allowed, "\u{f09c}");
        assert_eq!(config.icons.notifications, "\u{f0f3}");
        assert_eq!(config.icons.notifications_blocked, "\u{f1f6}");
        assert_eq!(config.icons.lock_session_locked_allowed, "\u{f033e}");
        assert_eq!(config.icons.lock_session_locked_blocked, "\u{f16a9}");
        assert_eq!(config.icons.lock_session_unlocked_allowed, "\u{f033f}");
        assert_eq!(config.icons.lock_session_unlocked_blocked, "\u{f16ac}");
        assert_eq!(config.icons.lock, "\u{edcc}");
        assert_eq!(config.icons.logout, "\u{f08b}");
        assert_eq!(config.step_colours[2], Paint::new(0.3, 0.6, 0.95, 0.9));
        assert_eq!(config.danger, Paint::new(0.9, 0.3, 0.3, 0.9));
        assert!((config.effective_disc_alpha() - 0.1).abs() < 1e-12);

        let root = serde_json::json!({
            "fonts": {"family": "Mono", "iconSize": 16},
            "appearance": {
                "icons": {
                    "sleepBlocked": "B",
                    "notificationsBlocked": "N",
                    "lockSessionLockedAllowed": "LA",
                    "lockSessionLockedBlocked": "LB",
                    "lockSessionUnlockedAllowed": "UA",
                    "lockSessionUnlockedBlocked": "UB",
                    "lock": "L"
                },
                "stepColours": {"lockSession": [
                    {"rgb": [0.1, 0.1, 0.1], "alpha": 1},
                    {"rgb": [0.2, 0.2, 0.2], "alpha": 1},
                    {"rgb": [0.3, 0.3, 0.3], "alpha": 1},
                    {"rgb": [0.4, 0.4, 0.4], "alpha": 1}
                ]}
            }
        });
        let parsed = LockSessionConfig::from_dock_config(&root);
        assert_eq!(parsed.font_family, "Mono");
        assert_eq!(parsed.font_icon_size, 16.0);
        assert_eq!(parsed.icons.sleep_blocked, "B");
        assert_eq!(parsed.icons.notifications_blocked, "N");
        assert_eq!(parsed.icons.lock_session_locked_allowed, "LA");
        assert_eq!(parsed.icons.lock_session_locked_blocked, "LB");
        assert_eq!(parsed.icons.lock_session_unlocked_allowed, "UA");
        assert_eq!(parsed.icons.lock_session_unlocked_blocked, "UB");
        assert_eq!(parsed.icons.lock, "L");
        assert_eq!(parsed.icons.sleep_allowed, "\u{f09c}");
        assert_eq!(parsed.step_colours[3], Paint::new(0.4, 0.4, 0.4, 1.0));
        assert_eq!(parsed.danger, Paint::new(0.9, 0.3, 0.3, 0.9));
        let themed = LockSessionConfig::from_dock_config(&serde_json::json!({
            "appearance": {"menu": {"danger": {"rgb": [1.0, 0.0, 0.0], "alpha": 1.0}}}
        }));
        assert_eq!(themed.danger, Paint::new(1.0, 0.0, 0.0, 1.0));
    }

    #[test]
    fn steps_and_dock_glyph_track_inhibit_state() {
        let mut applet = LockSessionApplet::new();
        assert!(applet.hidden());
        assert_eq!(applet.initial_step(), 0);
        let steps = applet.steps();
        assert_eq!(steps[0].label, "Sleep");
        assert_eq!(steps[0].emoji, "\u{f033f}");
        assert_eq!(steps[1].label, "Notifications allowed");
        assert_eq!(steps[1].emoji, "\u{f0f3}");
        assert_eq!(steps[2].label, "Lock");
        assert_eq!(steps[2].emoji, applet.config.icons.lock);
        assert_eq!(steps[3].label, "Logout");
        assert_eq!(steps[3].emoji, applet.config.icons.logout);
        assert_eq!(
            applet.dock_glyph(),
            DockGlyph {
                emoji: "\u{f033f}".to_string(),
                colour: Paint::new(0.9, 0.9, 0.9, 0.9)
            }
        );

        applet.set_inhibit_active(true);
        let active = applet.steps();
        assert_eq!(active[0].emoji, "\u{f033e}");
        assert_eq!(applet.dock_glyph().emoji, "\u{f033e}");
        assert_eq!(applet.dock_glyph().colour, applet.config.danger);
        assert_eq!(applet.step_colour(0), applet.config.danger);
        applet.set_inhibit_active(false);
        assert_eq!(applet.steps()[0].emoji, "\u{f033f}");
        assert_eq!(applet.step_colour(0), applet.config.step_colours[0]);
    }

    #[test]
    fn disc_glyph_maps_all_four_locked_and_notification_states() {
        let mut applet = LockSessionApplet::new();
        assert_eq!(applet.disc_glyph(), "\u{f033f}");
        assert_eq!(applet.dock_glyph().emoji, "\u{f033f}");
        applet.set_dnd_enabled(true);
        assert_eq!(applet.disc_glyph(), "\u{f16ac}");
        assert_eq!(applet.dock_glyph().colour, applet.config.danger);
        assert_eq!(applet.steps()[0].emoji, "\u{f033f}");
        assert_eq!(applet.steps()[1].emoji, "\u{f1f6}");
        assert_eq!(applet.step_colour(0), applet.config.step_colours[0]);
        assert_eq!(applet.step_colour(1), applet.config.danger);
        applet.set_inhibit_active(true);
        assert_eq!(applet.disc_glyph(), "\u{f16a9}");
        assert_eq!(applet.steps()[0].emoji, "\u{f033e}");
        assert_eq!(applet.step_colour(0), applet.config.danger);
        applet.set_dnd_enabled(false);
        assert_eq!(applet.disc_glyph(), "\u{f033e}");
        assert_eq!(applet.steps()[1].emoji, "\u{f0f3}");
        assert_eq!(applet.step_colour(1), applet.config.step_colours[1]);
        applet.set_dnd_enabled(true);
        assert_eq!(applet.steps()[1].emoji, "\u{f1f6}");
        assert_eq!(applet.dock_glyph().colour, applet.config.danger);
    }

    #[test]
    fn step_actions_match_old_close_and_redraw_calls() {
        let mut applet = LockSessionApplet::new();
        let sleep = applet.on_select(0);
        assert_eq!(sleep.power_action, Some(PowerAction::Inhibit));
        assert!(sleep.redraw_after_action);
        assert!(!sleep.close);
        assert!(!sleep.notification_toggle);

        let notifs = applet.on_select(1);
        assert_eq!(notifs.power_action, None);
        assert!(notifs.notification_toggle);
        assert!(!notifs.close);
        assert!(applet.dnd_enabled());
        assert_eq!(applet.steps()[1].emoji, "\u{f1f6}");
        let notifs = applet.on_select(1);
        assert!(notifs.notification_toggle);
        assert!(!applet.dnd_enabled());
        assert!(applet.notifications_allowed());
        assert_eq!(applet.steps()[1].emoji, "\u{f0f3}");

        let lock = applet.on_select(2);
        assert_eq!(lock.power_action, Some(PowerAction::Lock));
        assert!(lock.close);
        let logout = applet.on_select(3);
        assert_eq!(logout.power_action, Some(PowerAction::Logout));
        assert!(logout.close);
        let unknown = applet.on_select(9);
        assert_eq!(unknown.power_action, None);
        assert!(!unknown.close);
    }

    #[test]
    fn draw_is_deterministic_and_tracks_inhibit_state() {
        let mut applet = LockSessionApplet::new();
        let target = RenderTarget::new(34.0, 34.0, 2.0);
        let png = |applet: &LockSessionApplet, ring_fill: f64| {
            HeadlessSurface::render_png(target, |canvas| {
                applet.draw_at(canvas, 17.0, 17.0, 34.0, ring_fill);
            })
            .unwrap()
        };
        let allowed = png(&applet, 1.0);
        assert_eq!(allowed, png(&applet, 1.0));
        assert_ne!(allowed, png(&applet, 0.0));
        applet.set_inhibit_active(true);
        assert_ne!(allowed, png(&applet, 1.0));
    }

    #[test]
    fn notifications_glyph_tracks_dnd_state_and_backend_updates() {
        let mut applet = LockSessionApplet::new();
        assert!(!applet.dnd_enabled());
        assert_eq!(applet.steps()[1].emoji, "\u{f0f3}");
        applet.on_backend_update(&BackendUpdate::new(
            "notifications",
            "isDndEnabled",
            serde_json::json!(true),
        ));
        assert!(applet.dnd_enabled());
        assert_eq!(applet.steps()[1].emoji, "\u{f1f6}");
        assert_eq!(applet.steps()[1].label, "Notifications blocked");
        applet.on_backend_update(&BackendUpdate::new(
            "notifications",
            "dndEnabled",
            serde_json::json!(false),
        ));
        assert!(!applet.dnd_enabled());
        assert_eq!(applet.steps()[1].emoji, "\u{f0f3}");
    }

    #[test]
    fn backend_inhibit_update_changes_sleep_glyph() {
        let mut applet = LockSessionApplet::new();
        applet.on_backend_update(&BackendUpdate::new(
            "power",
            "isInhibitActive",
            serde_json::json!(true),
        ));
        assert!(applet.inhibit_active());
        assert_eq!(applet.steps()[0].emoji, "\u{f033e}");
        applet.on_backend_update(&BackendUpdate::new(
            "power",
            "isInhibitActive",
            serde_json::json!(false),
        ));
        assert!(!applet.inhibit_active());
        assert_eq!(applet.steps()[0].emoji, "\u{f033f}");
    }

    #[test]
    fn sleep_toggle_shows_intent_before_confirmation_and_ignores_stale_polls() {
        let mut applet = LockSessionApplet::new();
        let effect = applet.on_select(0);
        assert_eq!(effect.power_action, Some(PowerAction::Inhibit));
        assert_eq!(applet.pending_inhibit(), Some(true));
        assert!(applet.inhibit_active());
        assert_eq!(applet.steps()[0].emoji, "\u{f033e}");
        assert_eq!(applet.dock_glyph().emoji, "\u{f033e}");
        assert_eq!(applet.dock_glyph().colour, applet.config.danger);

        assert!(!applet.apply_inhibit_status(false, false));
        assert_eq!(applet.pending_inhibit(), Some(true));
        assert!(applet.inhibit_active());
        assert!(!applet.apply_inhibit_status(false, true));
        assert!(applet.inhibit_active());

        assert!(applet.apply_inhibit_status(true, true));
        assert_eq!(applet.pending_inhibit(), None);
        assert!(applet.inhibit_active());
    }

    #[test]
    fn sleep_toggle_failure_rolls_back_to_confirmed_state() {
        let mut applet = LockSessionApplet::new();
        applet.on_select(0);
        assert!(!applet.resolve_inhibit_result(false, Some(true)));
        assert_eq!(applet.pending_inhibit(), None);
        assert!(!applet.inhibit_active());
        assert_eq!(applet.steps()[0].emoji, "\u{f033f}");

        applet.apply_inhibit_status(true, true);
        applet.on_select(0);
        assert_eq!(applet.pending_inhibit(), Some(false));
        assert!(!applet.inhibit_active());
        assert!(!applet.resolve_inhibit_result(false, None));
        assert!(applet.inhibit_active());
        assert_eq!(applet.pending_inhibit(), None);
    }

    #[test]
    fn rapid_sleep_toggles_keep_latest_intent_and_ignore_earlier_results() {
        let mut applet = LockSessionApplet::new();
        applet.on_select(0);
        applet.on_select(0);
        assert_eq!(applet.pending_inhibit(), Some(false));
        assert!(!applet.inhibit_active());

        assert!(!applet.resolve_inhibit_result(false, Some(true)));
        assert_eq!(applet.pending_inhibit(), Some(false));
        assert!(!applet.inhibit_active());
        assert!(!applet.apply_inhibit_status(true, true));
        assert_eq!(applet.pending_inhibit(), Some(false));

        assert!(applet.resolve_inhibit_result(true, Some(false)));
        assert_eq!(applet.pending_inhibit(), None);
        assert!(!applet.inhibit_active());
    }

    #[test]
    fn failed_power_action_event_rolls_back_pending_inhibit() {
        let mut applet = LockSessionApplet::new();
        applet.on_select(0);
        applet.on_backend_update(&BackendUpdate::new(
            "power",
            "powerActionResult",
            serde_json::json!({
                "ok": false,
                "action": "inhibit",
                "inhibit": true,
                "error": "Inhibit DBus call failed"
            }),
        ));
        assert_eq!(applet.pending_inhibit(), None);
        assert!(!applet.inhibit_active());
        assert_eq!(applet.steps()[0].emoji, "\u{f033f}");

        applet.on_select(0);
        applet.on_backend_update(&BackendUpdate::new(
            "power",
            "powerActionResult",
            serde_json::json!({"ok": false, "action": "inhibit", "inhibit": false}),
        ));
        assert_eq!(applet.pending_inhibit(), Some(true));
        assert!(applet.inhibit_active());
    }

    #[test]
    fn accepted_state_ignores_mismatch_without_clearing_pending() {
        let mut applet = LockSessionApplet::new();
        applet.on_select(0);
        assert!(!applet.accept_inhibit_state(false));
        assert_eq!(applet.pending_inhibit(), Some(true));
        assert!(applet.inhibit_active());
        assert!(applet.accept_inhibit_state(true));
        assert_eq!(applet.pending_inhibit(), Some(true));
        assert!(applet.inhibit_active());
    }
}
