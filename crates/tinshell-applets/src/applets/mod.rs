//! Applet module registry. Each module file is owned independently.

pub mod battery;
pub mod bluetooth;
pub mod brightness;
pub mod keyboard;
pub mod lock_session;
pub mod media;
pub mod performance;
pub mod power;
pub mod screengrab;
pub mod volume;
pub mod wifi;
pub mod workspaces;

pub use battery::BatteryApplet;
pub use bluetooth::BluetoothApplet;
pub use brightness::BrightnessApplet;
pub use keyboard::KeyboardApplet;
pub use lock_session::LockSessionApplet;
pub use media::MediaApplet;
pub use performance::PerformanceApplet;
pub use power::PowerApplet;
pub use screengrab::ScreengrabApplet;
pub use volume::VolumeApplet;
pub use wifi::WifiApplet;
pub use workspaces::WorkspacesApplet;

use crate::applet::Applet;

pub(crate) const SHADOW: tinshell_draw::Paint = tinshell_draw::Paint::new(0.0, 0.0, 0.0, 0.44);
pub(crate) const RING_THICKNESS: f64 = 2.5;
pub(crate) const LABEL_SIZE: f64 = 11.0;
pub(crate) const DISC_COLOUR: tinshell_draw::Paint =
    tinshell_draw::Paint::new(0.04, 0.05, 0.07, 0.10);
pub(crate) const DISC_BASE: tinshell_draw::Paint =
    tinshell_draw::Paint::new(0.04, 0.05, 0.07, 0.45);
pub(crate) const PCT_TEXT: tinshell_draw::Paint = tinshell_draw::Paint::new(1.0, 1.0, 1.0, 1.0);
pub(crate) const ICON_SIZE: f64 = 15.0;
pub(crate) const GLYPH_SIZE: f64 = 15.0;
pub(crate) const BACKDROP_ALPHA: f64 = 0.35;

/// Build one applet module by its config key.
pub fn from_key(key: &str) -> Option<Box<dyn Applet>> {
    match key {
        "performance" => Some(Box::new(PerformanceApplet::new())),
        "battery" => Some(Box::new(BatteryApplet::new())),
        "media" => Some(Box::new(MediaApplet::new())),
        "volume" => Some(Box::new(VolumeApplet::new())),
        "brightness" => Some(Box::new(BrightnessApplet::new())),
        "screengrab" => Some(Box::new(ScreengrabApplet::new())),
        "wifi" => Some(Box::new(WifiApplet::new())),
        "bluetooth" => Some(Box::new(BluetoothApplet::new())),
        "workspaces" => Some(Box::new(WorkspacesApplet::new())),
        "keyboard" => Some(Box::new(KeyboardApplet::new())),
        "lockSession" => Some(Box::new(lock_session::LockSessionApplet::new())),
        "power" => Some(Box::new(PowerApplet::new())),
        _ => None,
    }
}

/// Keys shipped in the dock defaults.
pub const DEFAULT_APPLETS: [&str; 12] = [
    "performance",
    "battery",
    "media",
    "volume",
    "brightness",
    "screengrab",
    "wifi",
    "bluetooth",
    "workspaces",
    "keyboard",
    "lockSession",
    "power",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_default_applet_builds_and_unknown_key_is_none() {
        for key in DEFAULT_APPLETS {
            let applet = from_key(key).unwrap_or_else(|| panic!("missing applet {key}"));
            assert_eq!(applet.key(), key);
        }
        assert!(from_key("clock").is_none());
    }

    #[test]
    fn default_applet_keys_are_unique() {
        let mut seen = std::collections::BTreeSet::new();
        for key in DEFAULT_APPLETS {
            assert!(seen.insert(key), "duplicate applet key {key}");
        }
        assert_eq!(seen.len(), DEFAULT_APPLETS.len());
    }
}
