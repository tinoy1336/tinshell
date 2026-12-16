//! Boot splash contract. The C splash program, its dracut module and its
//! external asset inputs stay; this module carries the config inputs and
//! installed paths the deployer uses.

use serde_json::Value;
use tinshell_config::Schema;

pub const BOOT_DEFAULTS_JSON: &str = include_str!("../boot-config.defaults.json");
pub const BOOT_SCHEMA_JSON: &str = include_str!("../boot-config.schema.json");

pub const SPLASH_PROGRAM: &str = "tinshell-splash.c";
pub const BOOT_REFRESH: &str = "tinshell-boot-refresh";
pub const DRACUT_MODULE_DIR: &str = "/usr/lib/dracut/modules.d/80tinshell-splash";
pub const SPLASH_SERVICE: &str = "/usr/lib/systemd/system/tinshell-splash.service";
pub const SPLASH_FALLBACK_SERVICE: &str =
    "/usr/lib/systemd/system/tinshell-splash-fallback.service";
pub const SPLASH_DEFAULTS_PATH: &str = "/usr/local/src/tinshell-splash/config.defaults.json";
pub const SPLASH_SCHEMA_PATH: &str = "/usr/local/src/tinshell-splash/config.schema.json";
pub const SPLASH_SOURCE_DIR: &str = "/usr/local/src/tinshell-splash";
pub const ASK_PASSWORD_DIR: &str = "/run/systemd/ask-password";

/// External inputs the image build requires; missing inputs fail the build.
pub const EXTERNAL_ASSETS: &[&str] = &[
    "/usr/local/src/tinshell-splash/mark.svg",
    "/efi/grub/bgrt-splash.bmp",
    "/boot/grub/themes/house/theme.txt",
    ASK_PASSWORD_DIR,
];

pub fn boot_defaults() -> Value {
    serde_json::from_str(BOOT_DEFAULTS_JSON).expect("boot splash defaults parse")
}

pub fn boot_schema() -> Schema {
    Schema::from_json(BOOT_SCHEMA_JSON).expect("boot splash schema parses")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn boot_defaults_match_shipped_values_and_schema_bounds() {
        assert_eq!(
            boot_defaults(),
            json!({
                "fade": {"steps": 10, "stepMs": 60},
                "mark": {"top": 1112, "height": 88},
                "field": {"width": 600, "height": 68, "radius": 24, "edge": 2},
                "bullet": {"size": 12},
                "frame": {"left": 1080, "top": 720}
            })
        );
        let store = tinshell_config::ConfigStore::new(
            "/nonexistent/boot.json",
            boot_schema(),
            boot_defaults(),
        );
        assert!(store.check_type("fade.steps", &json!(61)).is_some());
        assert_eq!(EXTERNAL_ASSETS.len(), 4);
        assert_eq!(
            SPLASH_DEFAULTS_PATH,
            "/usr/local/src/tinshell-splash/config.defaults.json"
        );
    }
}
