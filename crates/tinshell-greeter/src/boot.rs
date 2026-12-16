//! Boot splash contract. The C splash program, its dracut module and its
//! external asset inputs stay; this module carries the config inputs and
//! installed paths the deployer uses.

use std::path::{Path, PathBuf};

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
pub const DRACUT_CONF_FILES: &[&str] = &[
    "/etc/dracut.conf.d/50-tinshell-splash.conf",
    "/etc/dracut.conf.d/zz-tinshell-splash.conf",
];
pub const SPLASH_BIN_DIR: &str = "/usr/libexec/tinshell-splash";

/// External inputs the image build requires; missing inputs fail the build.
pub const EXTERNAL_ASSETS: &[&str] = &[
    "/usr/local/src/tinshell-splash/mark.svg",
    "/efi/grub/bgrt-splash.bmp",
    "/boot/grub/themes/house/theme.txt",
    ASK_PASSWORD_DIR,
];

/// Config values compiled into the splash images.
#[derive(Debug, Clone, PartialEq)]
pub struct BootConfig {
    pub fade_steps: u32,
    pub fade_step_ms: u32,
    pub mark_top: u32,
    pub mark_height: u32,
    pub field_width: u32,
    pub field_height: u32,
    pub field_radius: u32,
    pub field_edge: u32,
    pub bullet_size: u32,
    pub frame_left: u32,
    pub frame_top: u32,
}

impl BootConfig {
    pub fn from_value(value: &Value) -> Option<Self> {
        let get = |path: &str| -> Option<u64> {
            let mut node = value;
            for part in path.split('.') {
                node = node.get(part)?;
            }
            node.as_u64()
        };
        Some(Self {
            fade_steps: get("fade.steps")? as u32,
            fade_step_ms: get("fade.stepMs")? as u32,
            mark_top: get("mark.top")? as u32,
            mark_height: get("mark.height")? as u32,
            field_width: get("field.width")? as u32,
            field_height: get("field.height")? as u32,
            field_radius: get("field.radius")? as u32,
            field_edge: get("field.edge")? as u32,
            bullet_size: get("bullet.size")? as u32,
            frame_left: get("frame.left")? as u32,
            frame_top: get("frame.top")? as u32,
        })
    }
}

pub fn boot_defaults() -> Value {
    serde_json::from_str(BOOT_DEFAULTS_JSON).expect("boot splash defaults parse")
}

pub fn boot_schema() -> Schema {
    Schema::from_json(BOOT_SCHEMA_JSON).expect("boot splash schema parses")
}

pub fn boot_config() -> BootConfig {
    BootConfig::from_value(&boot_defaults()).expect("boot splash defaults cover every key")
}

/// Report which external assets are missing under a filesystem root. Tests
/// point the root at a fixture directory; the image build uses `/`.
pub fn missing_assets(root: &Path) -> Vec<PathBuf> {
    EXTERNAL_ASSETS
        .iter()
        .map(|path| path.trim_start_matches('/'))
        .map(|relative| root.join(relative))
        .filter(|path| !path.exists())
        .collect()
}

/// Splash files installed into the boot image.
pub fn splash_installed_files(splash_dir: &Path) -> Vec<PathBuf> {
    vec![
        splash_dir.join("tinshell-splash.c"),
        splash_dir.join("config.defaults.json"),
        splash_dir.join("config.schema.json"),
        PathBuf::from(DRACUT_MODULE_DIR).join("module-setup.sh"),
        PathBuf::from(SPLASH_SERVICE),
        PathBuf::from(SPLASH_FALLBACK_SERVICE),
    ]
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

    #[test]
    fn boot_config_reads_typed_defaults_and_reports_missing_assets() {
        let config = boot_config();
        assert_eq!(config.fade_steps, 10);
        assert_eq!(config.fade_step_ms, 60);
        assert_eq!(config.mark_top, 1112);
        assert_eq!(config.field_width, 600);
        assert_eq!(config.frame_left, 1080);

        let root =
            std::env::temp_dir().join(format!("tinshell-greeter-boot-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("usr/local/src/tinshell-splash")).unwrap();
        let missing = missing_assets(&root);
        assert_eq!(missing.len(), 4);
        std::fs::write(root.join("usr/local/src/tinshell-splash/mark.svg"), "svg").unwrap();
        std::fs::create_dir_all(root.join("efi/grub")).unwrap();
        std::fs::write(root.join("efi/grub/bgrt-splash.bmp"), "bmp").unwrap();
        std::fs::create_dir_all(root.join("boot/grub/themes/house")).unwrap();
        std::fs::write(root.join("boot/grub/themes/house/theme.txt"), "theme").unwrap();
        std::fs::create_dir_all(root.join("run/systemd/ask-password")).unwrap();
        assert!(missing_assets(&root).is_empty());
        assert_eq!(splash_installed_files(Path::new("/tmp/splash")).len(), 6);
        assert_eq!(DRACUT_CONF_FILES.len(), 2);
        assert_eq!(SPLASH_BIN_DIR, "/usr/libexec/tinshell-splash");
        let _ = std::fs::remove_dir_all(root);
    }
}
