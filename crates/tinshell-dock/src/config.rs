//! Dock config schema, defaults and typed view.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;
use tinshell_applets::applets::performance::{
    CpuRingStops, CpuThresholds, cpu_ring_colour_with_stops,
};
use tinshell_applets::domains::system::GpuUsageAggregation;
use tinshell_config::ConfigStore;
use tinshell_draw::Paint;

/// Applet and overflow panel keys shared by config, commands, host and live models.
pub(crate) const APPLET_WIFI: &str = "wifi";
pub(crate) const APPLET_VOLUME: &str = "volume";
pub(crate) const APPLET_BRIGHTNESS: &str = "brightness";
pub(crate) const APPLET_BLUETOOTH: &str = "bluetooth";
pub(crate) const APPLET_SCREENGRAB: &str = "screengrab";
pub(crate) const APPLET_WORKSPACES: &str = "workspaces";
pub(crate) const APPLET_BATTERY: &str = "battery";
pub(crate) const APPLET_LOCK_SESSION: &str = "lockSession";
pub(crate) const APPLET_KEYBOARD: &str = "keyboard";
pub(crate) const APPLET_PERFORMANCE: &str = "performance";
pub(crate) const APPLET_POWER: &str = "power";
pub(crate) const APPLET_MEDIA: &str = "media";
pub(crate) const APPLET_OVERFLOW: &str = "overflow";
tinshell_config::app_config!("dock", "../config.schema.json", "../config.defaults.json");

/// Colour in config form: three 0..1 channels and an alpha.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct ConfigColour {
    pub rgb: [f64; 3],
    pub alpha: f64,
}

impl ConfigColour {
    pub fn paint(self) -> Paint {
        Paint::new(self.rgb[0], self.rgb[1], self.rgb[2], self.alpha)
    }

    pub fn scaled_alpha(self, factor: f64) -> Paint {
        Paint::new(self.rgb[0], self.rgb[1], self.rgb[2], self.alpha * factor)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct TextShadow {
    pub rgb: [f64; 3],
    pub alpha: f64,
    pub offset: f64,
}

impl TextShadow {
    pub fn paint(self, alpha: f64) -> Paint {
        Paint::new(self.rgb[0], self.rgb[1], self.rgb[2], alpha)
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutConfig {
    pub icon_size: f64,
    pub pill_height: f64,
    pub spacing: f64,
    pub margin_top: f64,
    pub margin_bottom: f64,
    pub margin_left: f64,
    pub margin_right: f64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FontsConfig {
    pub family: String,
    pub icon_size: f64,
    pub label_size: f64,
    pub degree_size: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FadeEasing {
    Linear,
    EaseOut,
    EaseInOut,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimingConfig {
    pub framerate: f64,
    pub clock_tick_ms: f64,
    pub leave_grace: f64,
    pub pill_anim: f64,
    pub external_change: f64,
    pub step_snap: f64,
    pub appear_anim: f64,
    pub appear_out_anim: f64,
    pub fade_anim: f64,
    pub fade_easing: FadeEasing,
    pub tick_anim: f64,
    pub overflow_idle: f64,
    pub move_mode_timeout: f64,
    pub recording_blink: f64,
    pub menu_fade: f64,
    pub poll: BTreeMap<String, f64>,
    pub move_snap: f64,
    pub tablet_close_ms: f64,
    pub touch_close_ms: f64,
    pub workspace_poll: f64,
    pub media_idle_ms: f64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IconsConfig {
    pub volume_silent: String,
    pub volume_low: String,
    pub volume_high: String,
    pub volume_muted: String,
    pub brightness: String,
    pub battery_idle: String,
    pub sleep_blocked: String,
    pub sleep_allowed: String,
    pub auto_profile: String,
    pub power_saver: String,
    pub balanced: String,
    pub performance_profile: String,
    pub hibernate: String,
    pub restart: String,
    pub shutdown: String,
    pub wifi_disabled: String,
    pub wifi_scanning_weak: String,
    pub wifi_scanning_fair: String,
    pub wifi_scanning_good: String,
    pub wifi_scanning_strong: String,
    pub wifi_connected_weak: String,
    pub wifi_connected_fair: String,
    pub wifi_connected_good: String,
    pub wifi_connected_strong: String,
    pub wifi_no_internet_weak: String,
    pub wifi_no_internet_fair: String,
    pub wifi_no_internet_good: String,
    pub wifi_no_internet_strong: String,
    pub wifi_off: String,
    pub wifi_on: String,
    pub wifi_reconnect: String,
    pub wifi_open: String,
    pub bluetooth_disabled: String,
    pub bluetooth_idle: String,
    pub bluetooth_connected: String,
    pub bluetooth_off: String,
    pub bluetooth_on: String,
    pub bluetooth_reconnect: String,
    pub bluetooth_open: String,
    pub media_playing: String,
    pub media_paused: String,
    pub media_prev: String,
    pub media_next: String,
    pub media_pause: String,
    pub media_open: String,
    pub media_return: String,
    pub lock: String,
    pub logout: String,
    pub notifications: String,
    pub notifications_blocked: String,
    pub lock_session_locked_allowed: String,
    pub lock_session_locked_blocked: String,
    pub lock_session_unlocked_allowed: String,
    pub lock_session_unlocked_blocked: String,
    pub sleep: String,
    pub overflow: String,
    pub overflow_show_all: String,
    pub overflow_hide_all: String,
    pub overflow_auto: String,
    pub overflow_move: String,
    pub screengrab_still: String,
    pub screengrab_video: String,
    pub screengrab_files: String,
    pub screengrab_settings: String,
    pub screengrab_recording: String,
    pub screengrab_fullscreen: String,
    pub screengrab_idle: String,
    pub screengrab_window: String,
    pub screengrab_select: String,
    pub screengrab_cancel: String,
    pub screengrab_storage: String,
    pub keyboard_show: String,
    pub keyboard_hide: String,
    pub keyboard_cycle: String,
    pub menu_wifi_weak: String,
    pub menu_wifi_fair: String,
    pub menu_wifi_good: String,
    pub menu_wifi_strong: String,
    pub menu_lock: String,
    pub menu_check: String,
    pub menu_forget: String,
    pub menu_bluetooth: String,
    pub menu_audio: String,
    pub menu_keyboard: String,
    pub menu_mouse: String,
    pub menu_phone: String,
    pub menu_watch: String,
    pub menu_headphones: String,
    pub menu_spinner: String,
    pub menu_eye: String,
    pub menu_eye_off: String,
}

impl IconsConfig {
    /// Closed lockSession disc glyph for the current sleep-inhibit and
    /// notifications DND state.
    pub fn lock_session_disc_glyph(&self, inhibit: bool, dnd_enabled: bool) -> &str {
        match (inhibit, dnd_enabled) {
            (true, false) => &self.lock_session_locked_allowed,
            (true, true) => &self.lock_session_locked_blocked,
            (false, false) => &self.lock_session_unlocked_allowed,
            (false, true) => &self.lock_session_unlocked_blocked,
        }
    }
}

impl DockConfig {
    /// True while lockSession represents a locked or blocked state.
    pub fn lock_session_alert(&self, inhibit: bool, dnd_enabled: bool) -> bool {
        inhibit || dnd_enabled
    }

    /// Colour for the lockSession closed disc glyph; alert states use the
    /// house danger red while unlocked and allowed keeps the normal glyph ink.
    pub fn lock_session_disc_colour(&self, inhibit: bool, dnd_enabled: bool) -> ConfigColour {
        if self.lock_session_alert(inhibit, dnd_enabled) {
            self.appearance.menu.danger
        } else {
            ConfigColour {
                rgb: [0.9, 0.9, 0.9],
                alpha: 1.0,
            }
        }
    }

    /// Option glyph colour for one lockSession step. Locked option 0 and
    /// blocked option 1 use the danger red; other steps keep their configured
    /// step colours.
    pub fn lock_session_step_colour(
        &self,
        index: usize,
        inhibit: bool,
        dnd_enabled: bool,
    ) -> ConfigColour {
        let alert = match index {
            0 => inhibit,
            1 => dnd_enabled,
            _ => false,
        };
        if alert {
            self.appearance.menu.danger
        } else if index == 0 {
            self.lock_session_disc_colour(false, false)
        } else {
            self.appearance
                .step_colours
                .lock_session
                .get(index)
                .copied()
                .unwrap_or(self.appearance.glyph_colour)
        }
    }

    /// True when lockSession option 0 paints exactly the same glyph and
    /// colour as the applet's own closed disc glyph.
    pub fn lock_session_option_matches_disc(
        &self,
        inhibit: bool,
        dnd_enabled: bool,
        option_glyph: &str,
        option_colour: ConfigColour,
    ) -> bool {
        option_glyph
            == self
                .appearance
                .icons
                .lock_session_disc_glyph(inhibit, dnd_enabled)
            && option_colour == self.lock_session_disc_colour(inhibit, dnd_enabled)
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RingColours {
    pub volume: ConfigColour,
    pub brightness: ConfigColour,
    pub battery: BTreeMap<String, ConfigColour>,
    pub cpu: BTreeMap<String, ConfigColour>,
    pub ram: ConfigColour,
    pub gpu: ConfigColour,
    pub vram: ConfigColour,
    pub wifi_rate: BTreeMap<String, ConfigColour>,
    pub bluetooth_rate: BTreeMap<String, ConfigColour>,
    pub media: ConfigColour,
    pub volume_by_type: BTreeMap<String, ConfigColour>,
    pub media_by_player: BTreeMap<String, ConfigColour>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepColours {
    pub overflow: Vec<ConfigColour>,
    pub performance: Vec<ConfigColour>,
    pub lock_session: Vec<ConfigColour>,
    pub power: Vec<ConfigColour>,
    pub wifi: Vec<ConfigColour>,
    pub bluetooth: Vec<ConfigColour>,
    pub media: Vec<ConfigColour>,
    pub screengrab: Vec<ConfigColour>,
    pub keyboard: Vec<ConfigColour>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Thresholds {
    pub battery_low: f64,
    pub battery_notify_pct: f64,
    pub battery_warn: f64,
    pub cpu_high: f64,
    pub cpu_mid: f64,
    pub drag_dead_zone: f64,
    pub volume_high: f64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MenuConfig {
    pub width: f64,
    pub max_width: f64,
    pub corner_radius: f64,
    pub row_height: f64,
    pub font_size: f64,
    pub emoji_size: f64,
    pub max_rows: usize,
    pub bg: ConfigColour,
    pub row_highlight: ConfigColour,
    pub row_active: ConfigColour,
    pub text: ConfigColour,
    pub muted_text: ConfigColour,
    pub accent: ConfigColour,
    pub glow_alpha: f64,
    pub danger: ConfigColour,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClockMode {
    Analogue,
    Digital,
    Clean,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClockLayout {
    Stacked,
    OneLine,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClockConfig {
    pub enabled: bool,
    pub reappear_ms: f64,
    pub transient_hold_ms: f64,
    pub minor_ticks_per_gap: u32,
    pub mode: ClockMode,
    pub digital_layout: ClockLayout,
    pub text: ConfigColour,
    pub hour: ConfigColour,
    pub minute: ConfigColour,
    pub second: ConfigColour,
    pub centre: ConfigColour,
    pub dot: ConfigColour,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WifiConfig {
    pub floor: f64,
    pub window: f64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppearanceConfig {
    pub disc: ConfigColour,
    pub unfilled: ConfigColour,
    pub ring_thickness: f64,
    pub gpu_usage_aggregation: GpuUsageAggregation,
    pub backdrop: ConfigColour,
    pub debug_fill: bool,
    pub text_shadow: TextShadow,
    pub glyph_colour: ConfigColour,
    pub pct_text_colour: ConfigColour,
    pub uptime_text_colour: ConfigColour,
    pub disabled_disc: ConfigColour,
    pub disabled_glyph: ConfigColour,
    pub icons: IconsConfig,
    pub performance_temp_colours: BTreeMap<String, ConfigColour>,
    pub battery_watt_colours: BTreeMap<String, ConfigColour>,
    pub ring_colours: RingColours,
    pub step_colours: StepColours,
    pub thresholds: Thresholds,
    pub wifi: WifiConfig,
    pub menu: MenuConfig,
    pub recording_colour: ConfigColour,
    pub clock: ClockConfig,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreengrabConfig {
    pub dir: String,
    pub format: String,
    pub jpeg_quality: f64,
    pub codec: String,
    pub framerate: f64,
    pub video_quality: String,
    pub name_template: String,
    pub audio: bool,
    pub cursor: bool,
    pub notify: bool,
    pub show_dock: bool,
    pub overlay_pos: String,
    pub overlay_offset: f64,
    pub capture_mode: String,
    pub hw_encode: bool,
    pub vaapi_device: String,
}

/// Typed view of the live dock config used by geometry and drawing.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockConfig {
    pub applets: Vec<String>,
    pub layout: LayoutConfig,
    pub fonts: FontsConfig,
    pub timing: TimingConfig,
    pub appearance: AppearanceConfig,
    pub screengrab: ScreengrabConfig,
}

impl Default for DockConfig {
    fn default() -> Self {
        Self::from_value(&serde_json::json!({}))
    }
}

impl DockConfig {
    /// Merge `value` over the shipped defaults and deserialize.
    pub fn from_value(value: &Value) -> Self {
        let mut merged = defaults();
        tinshell_config::deep_merge(&mut merged, value);
        serde_json::from_value(merged).expect("dock config defaults cover every field")
    }

    pub fn from_store(store: &ConfigStore) -> Self {
        Self::from_value(store.config())
    }

    /// Backdrop-compensated disc alpha on the shared pill surface.
    pub fn effective_disc_alpha(&self) -> f64 {
        (self.appearance.disc.alpha - self.appearance.backdrop.alpha).clamp(0.0, 1.0)
    }

    pub fn backdrop_lift(&self) -> Paint {
        Paint::new(
            self.appearance.unfilled.rgb[0],
            self.appearance.unfilled.rgb[1],
            self.appearance.unfilled.rgb[2],
            self.effective_disc_alpha() / 2.0,
        )
    }

    pub fn disc_paint(&self) -> Paint {
        Paint::new(
            self.appearance.disc.rgb[0],
            self.appearance.disc.rgb[1],
            self.appearance.disc.rgb[2],
            self.effective_disc_alpha(),
        )
    }

    pub fn backdrop_paint(&self) -> Paint {
        self.appearance.backdrop.paint()
    }

    /// Continuous CPU ring colour: low to mid over 0..cpuMid, mid to high over
    /// cpuMid..cpuHigh, and high at or above cpuHigh.
    pub fn cpu_ring_colour(&self, cpu_pct: f64) -> ConfigColour {
        let ring = &self.appearance.ring_colours.cpu;
        let defaults = CpuRingStops::default();
        let stops = CpuRingStops {
            low: ring
                .get("low")
                .copied()
                .map(ConfigColour::paint)
                .unwrap_or(defaults.low),
            mid: ring
                .get("mid")
                .copied()
                .map(ConfigColour::paint)
                .unwrap_or(defaults.mid),
            high: ring
                .get("high")
                .copied()
                .map(ConfigColour::paint)
                .unwrap_or(defaults.high),
        };
        let thresholds = CpuThresholds {
            cpu_mid: self.appearance.thresholds.cpu_mid,
            cpu_high: self.appearance.thresholds.cpu_high,
        };
        let paint = cpu_ring_colour_with_stops(cpu_pct, thresholds, stops);
        ConfigColour {
            rgb: [paint.r, paint.g, paint.b],
            alpha: paint.a,
        }
    }

    /// Fallback glyph for an applet key when no applet module draws it.
    pub fn fallback_glyph(&self, key: &str) -> Option<&str> {
        let icons = &self.appearance.icons;
        match key {
            APPLET_VOLUME => Some(&icons.volume_high),
            APPLET_BRIGHTNESS => Some(&icons.brightness),
            APPLET_BATTERY => Some(&icons.battery_idle),
            APPLET_MEDIA => Some(&icons.media_paused),
            APPLET_SCREENGRAB => Some(&icons.screengrab_idle),
            APPLET_WIFI => Some(&icons.wifi_connected_strong),
            APPLET_BLUETOOTH => Some(&icons.bluetooth_connected),
            APPLET_LOCK_SESSION => Some(&icons.lock),
            APPLET_POWER => Some(&icons.logout),
            APPLET_KEYBOARD => Some(&icons.lock),
            APPLET_PERFORMANCE => Some(&icons.volume_high),
            APPLET_WORKSPACES => None,
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_defaults_match_shipped_values() {
        let config = DockConfig::default();
        assert_eq!(config.layout.icon_size, 34.0);
        assert_eq!(config.layout.pill_height, 140.0);
        assert_eq!(config.layout.spacing, 6.0);
        assert_eq!(config.fonts.family, "JetBrainsMono Nerd Font");
        assert_eq!(config.appearance.backdrop.alpha, 0.35);
        assert_eq!(config.appearance.ring_thickness, 2.5);
        assert_eq!(
            config.appearance.gpu_usage_aggregation,
            GpuUsageAggregation::Probability
        );
        assert_eq!(config.appearance.clock.mode, ClockMode::Digital);
        assert_eq!(config.appearance.clock.digital_layout, ClockLayout::Stacked);
        assert_eq!(config.appearance.clock.minor_ticks_per_gap, 3);
        assert_eq!(config.appearance.icons.overflow, "\u{f0d8}");
        assert_eq!(config.appearance.icons.notifications, "\u{f0f3}");
        assert_eq!(config.appearance.icons.notifications_blocked, "\u{f1f6}");
        assert_eq!(
            config.appearance.icons.lock_session_locked_allowed,
            "\u{f033e}"
        );
        assert_eq!(
            config.appearance.icons.lock_session_locked_blocked,
            "\u{f16a9}"
        );
        assert_eq!(
            config.appearance.icons.lock_session_unlocked_allowed,
            "\u{f033f}"
        );
        assert_eq!(
            config.appearance.icons.lock_session_unlocked_blocked,
            "\u{f16ac}"
        );
        assert_eq!(config.appearance.step_colours.overflow.len(), 4);
        assert_eq!(
            config.appearance.ring_colours.wifi_rate.get("down"),
            Some(&ConfigColour {
                rgb: [0.38, 0.82, 0.42],
                alpha: 1.0,
            })
        );
        assert_eq!(
            config.appearance.ring_colours.wifi_rate.get("up"),
            Some(&ConfigColour {
                rgb: [0.98, 0.67, 0.35],
                alpha: 1.0,
            })
        );
        assert_eq!(
            config.appearance.ring_colours.bluetooth_rate.get("down"),
            Some(&ConfigColour {
                rgb: [0.54, 0.71, 0.97],
                alpha: 1.0,
            })
        );
        assert_eq!(
            config.appearance.ring_colours.bluetooth_rate.get("up"),
            Some(&ConfigColour {
                rgb: [0.72, 0.55, 0.95],
                alpha: 1.0,
            })
        );
        assert_eq!(
            config.appearance.ring_colours.ram,
            ConfigColour {
                rgb: [0.35, 0.85, 0.35],
                alpha: 1.0,
            }
        );
        assert_eq!(
            config.appearance.ring_colours.gpu,
            ConfigColour {
                rgb: [0.70, 0.45, 0.95],
                alpha: 1.0,
            }
        );
        assert_eq!(
            config.appearance.ring_colours.vram,
            ConfigColour {
                rgb: [0.42, 0.56, 0.75],
                alpha: 1.0,
            }
        );
        assert_eq!(config.timing.pill_anim, 300.0);
        assert_eq!(config.timing.fade_anim, 180.0);
        assert_eq!(config.timing.fade_easing, FadeEasing::EaseOut);
        assert_eq!(config.timing.poll.get("volume"), Some(&30000.0));
        assert_eq!(config.timing.touch_close_ms, 5000.0);
        assert!(config.screengrab.show_dock);
        assert_eq!(config.applets.len(), 12);
    }

    #[test]
    fn partial_json_inherits_shipped_defaults() {
        let config = DockConfig::from_value(&serde_json::json!({
            "layout": {"iconSize": 20},
            "appearance": {"clock": {"mode": "analogue", "digitalLayout": "one-line"}}
        }));
        assert_eq!(config.layout.icon_size, 20.0);
        assert_eq!(config.layout.pill_height, 140.0);
        assert_eq!(config.appearance.clock.mode, ClockMode::Analogue);
        assert_eq!(config.appearance.clock.digital_layout, ClockLayout::OneLine);
        assert_eq!(config.appearance.clock.minor_ticks_per_gap, 3);
    }

    #[test]
    fn gpu_usage_aggregation_accepts_modes_and_falls_back_to_probability() {
        let busiest = DockConfig::from_value(&serde_json::json!({
            "appearance": {"gpuUsageAggregation": "busiest"}
        }));
        assert_eq!(
            busiest.appearance.gpu_usage_aggregation,
            GpuUsageAggregation::Busiest
        );
        let probability = DockConfig::from_value(&serde_json::json!({
            "appearance": {"gpuUsageAggregation": "probability"}
        }));
        assert_eq!(
            probability.appearance.gpu_usage_aggregation,
            GpuUsageAggregation::Probability
        );
        for invalid in [
            serde_json::json!("unknown"),
            serde_json::json!(""),
            serde_json::json!(7),
            serde_json::Value::Null,
        ] {
            let config = DockConfig::from_value(&serde_json::json!({
                "appearance": {"gpuUsageAggregation": invalid}
            }));
            assert_eq!(
                config.appearance.gpu_usage_aggregation,
                GpuUsageAggregation::Probability
            );
        }
        let schema: serde_json::Value = serde_json::from_str(SCHEMA_JSON).unwrap();
        let aggregation = &schema["properties"]["appearance"]["properties"]["gpuUsageAggregation"];
        assert_eq!(aggregation["type"], "string");
        assert_eq!(
            aggregation["enum"],
            serde_json::json!(["probability", "busiest"])
        );
        assert_eq!(
            defaults()["appearance"]["gpuUsageAggregation"],
            "probability"
        );
    }

    #[test]
    fn gpu_and_vram_ring_colours_override_and_schema_accept_the_blocks() {
        let config = DockConfig::from_value(&serde_json::json!({
            "appearance": {
                "ringColours": {
                    "gpu": {"rgb": [0.1, 0.2, 0.3], "alpha": 0.8},
                    "vram": {"rgb": [0.4, 0.5, 0.6], "alpha": 0.9}
                }
            }
        }));
        assert_eq!(
            config.appearance.ring_colours.gpu,
            ConfigColour {
                rgb: [0.1, 0.2, 0.3],
                alpha: 0.8,
            }
        );
        assert_eq!(
            config.appearance.ring_colours.vram,
            ConfigColour {
                rgb: [0.4, 0.5, 0.6],
                alpha: 0.9,
            }
        );
        let schema: serde_json::Value = serde_json::from_str(SCHEMA_JSON).unwrap();
        let properties =
            &schema["properties"]["appearance"]["properties"]["ringColours"]["properties"];
        assert!(properties["gpu"].is_object());
        assert!(properties["vram"].is_object());
    }

    #[test]
    fn bluetooth_rate_colours_override_and_schema_accepts_the_block() {
        let config = DockConfig::from_value(&serde_json::json!({
            "appearance": {
                "ringColours": {
                    "bluetoothRate": {
                        "down": {"rgb": [0.0, 0.0, 1.0], "alpha": 0.5},
                        "up": {"rgb": [0.5, 0.0, 0.5], "alpha": 0.75}
                    }
                }
            }
        }));
        assert_eq!(
            config.appearance.ring_colours.bluetooth_rate.get("down"),
            Some(&ConfigColour {
                rgb: [0.0, 0.0, 1.0],
                alpha: 0.5,
            })
        );
        assert_eq!(
            config.appearance.ring_colours.bluetooth_rate.get("up"),
            Some(&ConfigColour {
                rgb: [0.5, 0.0, 0.5],
                alpha: 0.75,
            })
        );
        let schema: serde_json::Value = serde_json::from_str(SCHEMA_JSON).unwrap();
        assert!(
            schema["properties"]["appearance"]["properties"]["ringColours"]["properties"]
                ["bluetoothRate"]
                .is_object()
        );
    }

    fn assert_colour(actual: ConfigColour, expected: [f64; 4]) {
        let expected = ConfigColour {
            rgb: [expected[0], expected[1], expected[2]],
            alpha: expected[3],
        };
        for i in 0..3 {
            assert!(
                (actual.rgb[i] - expected.rgb[i]).abs() < 1e-12,
                "channel {i}: {actual:?} != {expected:?}"
            );
        }
        assert!(
            (actual.alpha - expected.alpha).abs() < 1e-12,
            "alpha: {actual:?} != {expected:?}"
        );
    }

    #[test]
    fn cpu_ring_colour_interpolates_between_stops() {
        let config = DockConfig::default();
        assert_colour(config.cpu_ring_colour(0.0), [0.3, 0.8, 0.95, 1.0]);
        assert_colour(config.cpu_ring_colour(25.0), [0.65, 0.75, 0.625, 1.0]);
        assert_colour(config.cpu_ring_colour(50.0), [1.0, 0.7, 0.3, 1.0]);
        assert_colour(config.cpu_ring_colour(65.0), [1.0, 0.5, 0.3, 1.0]);
        assert_colour(config.cpu_ring_colour(80.0), [1.0, 0.3, 0.3, 1.0]);
        assert_eq!(config.cpu_ring_colour(95.0), config.cpu_ring_colour(80.0));
    }

    #[test]
    fn cpu_ring_colour_interpolates_alpha() {
        let config = DockConfig::from_value(&serde_json::json!({
            "appearance": {
                "ringColours": {"cpu": {
                    "low": {"rgb": [0.0, 0.0, 0.0], "alpha": 0.2},
                    "mid": {"rgb": [1.0, 0.0, 0.0], "alpha": 0.6},
                    "high": {"rgb": [1.0, 1.0, 0.0], "alpha": 1.0}
                }}
            }
        }));
        assert_colour(config.cpu_ring_colour(25.0), [0.5, 0.0, 0.0, 0.4]);
        assert_colour(config.cpu_ring_colour(65.0), [1.0, 0.5, 0.0, 0.8]);
    }

    #[test]
    fn cpu_ring_colour_guards_degenerate_thresholds() {
        let muted = DockConfig::from_value(&serde_json::json!({
            "appearance": {"thresholds": {"cpuMid": 50.0, "cpuHigh": 50.0}}
        }));
        assert_colour(muted.cpu_ring_colour(25.0), [0.65, 0.55, 0.625, 1.0]);
        assert_colour(muted.cpu_ring_colour(50.0), [1.0, 0.3, 0.3, 1.0]);
        let inverted = DockConfig::from_value(&serde_json::json!({
            "appearance": {"thresholds": {"cpuMid": 80.0, "cpuHigh": 50.0}}
        }));
        assert_colour(inverted.cpu_ring_colour(25.0), [0.65, 0.55, 0.625, 1.0]);
        let zero_mid = DockConfig::from_value(&serde_json::json!({
            "appearance": {"thresholds": {"cpuMid": 0.0, "cpuHigh": 80.0}}
        }));
        assert_colour(zero_mid.cpu_ring_colour(40.0), [0.65, 0.55, 0.625, 1.0]);
        let zero_all = DockConfig::from_value(&serde_json::json!({
            "appearance": {"thresholds": {"cpuMid": 0.0, "cpuHigh": 0.0}}
        }));
        assert_eq!(
            zero_all.cpu_ring_colour(0.0),
            zero_all.cpu_ring_colour(-10.0)
        );
        assert_colour(zero_all.cpu_ring_colour(10.0), [1.0, 0.3, 0.3, 1.0]);
        let config = DockConfig::default();
        assert_eq!(
            config.cpu_ring_colour(f64::NAN),
            config.cpu_ring_colour(0.0)
        );
        assert_eq!(
            config.cpu_ring_colour(f64::INFINITY),
            config.cpu_ring_colour(80.0)
        );
        assert_eq!(
            config.cpu_ring_colour(f64::NEG_INFINITY),
            config.cpu_ring_colour(0.0)
        );
    }

    #[test]
    fn backdrop_compensation_subtracts_backdrop_alpha() {
        let config = DockConfig::default();
        assert!((config.effective_disc_alpha() - 0.10).abs() < 1e-12);
        let lift = config.backdrop_lift();
        assert!((lift.a - 0.05).abs() < 1e-12);
        assert!((lift.r - 0.9).abs() < 1e-12);
        assert!((config.disc_paint().a - 0.10).abs() < 1e-12);
        assert!((config.backdrop_paint().a - 0.35).abs() < 1e-12);
    }
}
