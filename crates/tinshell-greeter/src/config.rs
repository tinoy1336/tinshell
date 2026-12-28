//! Greeter config and the deployed dock config view the applet strip renders.

use std::path::Path;

use serde_json::Value;
use tinshell_config::ConfigStore;
use tinshell_paths::Paths;

// Live greeter config store under the deployed greeter directory. The file is
// read-only for the greeter; deploy seeds an absent file and preserves an
// existing one.
tinshell_config::app_config!(
    "greeter",
    "../config.schema.json",
    "../config.defaults.json",
    path: |paths: &Paths| paths.greeter_dir.join("config.json")
);

/// Typed view of the greeter config values.
#[derive(Debug, Clone, PartialEq)]
pub struct GreeterSettings {
    pub default_user: String,
    pub default_session: String,
    pub time_format: String,
    pub date_format: String,
    pub clock_visible: bool,
    pub session_picker_visible: bool,
    pub user_field_visible: bool,
    pub card_width: f64,
    pub field_width: f64,
    pub dock_applets: Vec<String>,
    pub dock_margin_bottom: f64,
}

impl Default for GreeterSettings {
    fn default() -> Self {
        let store = ConfigStore::new(std::path::Path::new(""), schema(), defaults());
        Self::from_store(&store)
    }
}

impl GreeterSettings {
    pub fn from_store(store: &ConfigStore) -> Self {
        let defaults = defaults();
        let get = |path: &str| {
            store
                .get(path)
                .or_else(|| tinshell_config::dotted_get(&defaults, path))
        };
        Self {
            default_user: get("defaultUser")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            default_session: get("defaultSession")
                .and_then(Value::as_str)
                .unwrap_or("hyprland.desktop")
                .to_string(),
            time_format: get("appearance.timeFormat")
                .and_then(Value::as_str)
                .unwrap_or("%H:%M")
                .to_string(),
            date_format: get("appearance.dateFormat")
                .and_then(Value::as_str)
                .unwrap_or("%a, %b %-e")
                .to_string(),
            clock_visible: get("appearance.clockVisible")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            session_picker_visible: get("appearance.sessionPickerVisible")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            user_field_visible: get("appearance.userFieldVisible")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            card_width: get("appearance.cardWidth")
                .and_then(Value::as_f64)
                .unwrap_or(440.0),
            field_width: get("appearance.fieldWidth")
                .and_then(Value::as_f64)
                .unwrap_or(320.0),
            dock_applets: get("dock.applets")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
            dock_margin_bottom: get("dock.marginBottom")
                .and_then(Value::as_f64)
                .unwrap_or(8.0),
        }
    }
}

/// Dock config store used by the strip. Prefers the live dock config when it
/// is readable (preview and lock), then the deployed dock copy under the
/// greeter directory. A directory with neither leaves the strip out.
pub fn dock_config_view(paths: &Paths) -> Option<ConfigStore> {
    let live = paths.config_file("dock");
    if live.is_file() {
        return Some(ConfigStore::new(
            live,
            tinshell_dock::config::schema(),
            tinshell_dock::config::defaults(),
        ));
    }
    let deployed_dir = paths.greeter_dir.join("dock");
    if deployed_dir.exists() {
        return Some(ConfigStore::new(
            deployed_dir.join("config.json"),
            tinshell_dock::config::schema(),
            tinshell_dock::config::defaults(),
        ));
    }
    None
}

/// Path of the deployed greeter config seed file.
pub fn live_config_path(paths: &Paths) -> std::path::PathBuf {
    paths.greeter_dir.join("config.json")
}

/// Path of the deployed greeter dock config directory.
pub fn deployed_dock_dir(paths: &Paths) -> std::path::PathBuf {
    paths.greeter_dir.join("dock")
}

/// True when the greeter directory exists as a directory.
pub fn greeter_dir_ready(paths: &Paths) -> bool {
    Path::new(&paths.greeter_dir).is_dir()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-greeter-config-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn paths_at(dir: &std::path::Path) -> Paths {
        let env = tinshell_paths::MapEnv::new()
            .with("HOME", dir.join("home").to_string_lossy())
            .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
            .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
            .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
            .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
            .with("XDG_RUNTIME_DIR", dir.join("runtime").to_string_lossy())
            .with("TINSHELL_DEV", "1")
            .with("TINSHELL_VAR_DIR", dir.join("var").to_string_lossy())
            .with("TINSHELL_RUN_DIR", dir.join("run").to_string_lossy())
            .with(
                "TINSHELL_GREETER_DIR",
                dir.join("greeter").to_string_lossy(),
            )
            .with("TINSHELL_SPLASH_DIR", dir.join("splash").to_string_lossy())
            .with(
                "TINSHELL_CRASH_LOG",
                dir.join("crash.log").to_string_lossy(),
            );
        Paths::resolve(&env).unwrap()
    }

    #[test]
    fn defaults_match_shipped_greeter_values() {
        assert_eq!(
            defaults(),
            json!({
                "defaultUser": "",
                "defaultSession": "hyprland.desktop",
                "appearance": {
                    "timeFormat": "%H:%M",
                    "dateFormat": "%a, %b %-e",
                    "clockVisible": true,
                    "sessionPickerVisible": true,
                    "userFieldVisible": true,
                    "cardWidth": 440,
                    "fieldWidth": 320
                },
                "dock": {
                    "applets": ["battery", "performance", "media", "volume", "brightness", "power"],
                    "marginBottom": 8
                }
            })
        );
    }

    #[test]
    fn schema_is_closed_and_bounds_widths_and_applets() {
        let store = ConfigStore::new("/nonexistent/config.json", schema(), defaults());
        assert!(
            store
                .check_type("appearance.cardWidth", &json!(200))
                .is_some()
        );
        assert!(
            store
                .check_type("appearance.fieldWidth", &json!(800))
                .is_some()
        );
        assert!(store.check_type("dock.applets", &json!([])).is_some());
        assert!(store.check_type("dock.marginBottom", &json!(201)).is_some());
        assert!(store.check_type("unknownTopLevel", &json!(true)).is_some());
    }

    #[test]
    fn settings_read_live_config_over_defaults() {
        let dir = scratch("settings");
        let paths = paths_at(&dir);
        std::fs::create_dir_all(&paths.greeter_dir).unwrap();
        std::fs::write(
            paths.greeter_dir.join("config.json"),
            r#"{"defaultUser":"alice","appearance":{"cardWidth":500}}"#,
        )
        .unwrap();
        let store = open(&paths);
        let settings = GreeterSettings::from_store(&store);
        assert_eq!(settings.default_user, "alice");
        assert_eq!(settings.card_width, 500.0);
        assert_eq!(settings.field_width, 320.0);
        assert_eq!(settings.dock_applets.len(), 6);
        assert_eq!(
            live_config_path(&paths),
            paths.greeter_dir.join("config.json")
        );
        assert!(greeter_dir_ready(&paths));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dock_config_view_prefers_live_then_deployed_then_none() {
        let dir = scratch("dock-view");
        let paths = paths_at(&dir);
        assert!(dock_config_view(&paths).is_none());

        std::fs::create_dir_all(deployed_dock_dir(&paths)).unwrap();
        let deployed = dock_config_view(&paths).unwrap();
        assert_eq!(
            deployed.path(),
            deployed_dock_dir(&paths).join("config.json")
        );

        std::fs::create_dir_all(paths.config_dir.clone()).unwrap();
        std::fs::write(paths.config_file("dock"), r#"{"layout":{"iconSize":20}}"#).unwrap();
        let live = dock_config_view(&paths).unwrap();
        assert_eq!(live.path(), paths.config_file("dock"));
        let config = tinshell_dock::DockConfig::from_store(&live);
        assert_eq!(config.layout.icon_size, 20.0);
        assert_eq!(
            config.appearance.gpu_usage_aggregation.as_str(),
            "probability"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dock_config_view_reads_gpu_usage_aggregation_mode() {
        let dir = scratch("dock-view-gpu-aggregation");
        let paths = paths_at(&dir);
        std::fs::create_dir_all(paths.config_dir.clone()).unwrap();
        std::fs::write(
            paths.config_file("dock"),
            r#"{"appearance":{"gpuUsageAggregation":"busiest"}}"#,
        )
        .unwrap();
        let live = dock_config_view(&paths).unwrap();
        let config = tinshell_dock::DockConfig::from_store(&live);
        assert_eq!(config.appearance.gpu_usage_aggregation.as_str(), "busiest");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn existing_v1_config_and_last_user_load_in_place() {
        let dir = scratch("existing");
        let paths = paths_at(&dir);
        std::fs::create_dir_all(&paths.greeter_dir).unwrap();
        std::fs::write(
            paths.greeter_dir.join("config.json"),
            r#"{"defaultUser":"bob","defaultSession":"sway.desktop","appearance":{"clockVisible":false}}"#,
        )
        .unwrap();
        std::fs::write(paths.greeter_last_user_path(), "alice\n").unwrap();
        let store = open(&paths);
        let settings = GreeterSettings::from_store(&store);
        assert_eq!(settings.default_user, "bob");
        assert_eq!(settings.default_session, "sway.desktop");
        assert!(!settings.clock_visible);
        assert_eq!(crate::state::read_last_user(&paths), "alice");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn development_greeter_paths_refuse_live_defaults_and_accept_overrides() {
        let dir = scratch("dev-isolated");
        let paths = paths_at(&dir);
        assert_eq!(paths.deployment, tinshell_paths::Deployment::Development);
        assert!(paths.greeter_dir.starts_with(&dir));
        assert!(!paths.greeter_dir.starts_with("/etc/greetd"));
        assert!(paths.applets_socket.starts_with(&dir));

        let live_env = tinshell_paths::MapEnv::new()
            .with("HOME", dir.join("home").to_string_lossy())
            .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
            .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
            .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
            .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
            .with("XDG_RUNTIME_DIR", dir.join("runtime").to_string_lossy())
            .with("TINSHELL_DEV", "1");
        let error = tinshell_paths::Paths::resolve(&live_env).unwrap_err();
        assert!(matches!(
            error,
            tinshell_paths::PathError::LivePathDenied { .. }
        ));
        let _ = std::fs::remove_dir_all(dir);
    }
}
