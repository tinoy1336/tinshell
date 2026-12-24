//! On-screen keyboard show-mode and layout domain served in process.

use std::path::Path;

use serde_json::{Map, Value, json};
use tinshell_ipc::applets::{AppletError, AppletErrorKind};
use tinshell_paths::Paths;

use super::{Domain, unknown};

fn bad_arg(message: &str) -> AppletError {
    AppletError {
        kind: AppletErrorKind::BadArg,
        message: message.to_string(),
    }
}

fn call_failed(message: impl Into<String>) -> AppletError {
    AppletError {
        kind: AppletErrorKind::CallFailed,
        message: message.into(),
    }
}

fn read_json(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_json(path: &Path, value: &Value) -> Result<(), AppletError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| call_failed(error.to_string()))?;
    }
    let text =
        serde_json::to_string_pretty(value).map_err(|error| call_failed(error.to_string()))?;
    tinshell_fs::write_atomic(path, format!("{text}\n").as_bytes())
        .map_err(|error| call_failed(error.to_string()))
}

fn show_mode_at(path: Option<&Path>) -> String {
    path.and_then(read_json)
        .and_then(|value| {
            value
                .get("showMode")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| "hide".to_string())
}

fn enabled_at(path: Option<&Path>) -> bool {
    path.and_then(read_json)
        .and_then(|value| value.get("enabled").and_then(Value::as_bool))
        .unwrap_or(false)
}

fn set_show_mode_at(path: &Path, mode: &str) -> Result<(), AppletError> {
    if !matches!(mode, "auto" | "show" | "hide") {
        return Err(bad_arg("setShowMode expects auto, show or hide"));
    }
    let mut document = read_json(path).unwrap_or_else(|| Value::Object(Map::new()));
    let Some(object) = document.as_object_mut() else {
        return Err(bad_arg("keyboard config is not an object"));
    };
    object.insert("showMode".to_string(), Value::String(mode.to_string()));
    write_json(path, &document)
}

fn layout_at(path: Option<&Path>) -> String {
    path.and_then(read_json)
        .and_then(|value| {
            value
                .get("layout")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| "standard".to_string())
}

fn next_layout_at(path: &Path) -> Result<String, AppletError> {
    let current = layout_at(Some(path));
    let next = if current == "thumbs" {
        "standard"
    } else {
        "thumbs"
    };
    write_json(path, &json!({"version": 1, "layout": next}))?;
    Ok(next.to_string())
}

pub struct KeyboardDomain;

impl Domain for KeyboardDomain {
    fn name(&self) -> &'static str {
        "keyboard"
    }

    fn members(&self) -> &'static [&'static str] {
        &["showMode", "enabled", "setShowMode", "layout", "nextLayout"]
    }

    fn needs_poll(&self) -> bool {
        false
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        let config = Paths::from_env()
            .ok()
            .map(|paths| paths.config_file("keyboard"));
        let state = Paths::from_env()
            .ok()
            .map(|paths| paths.app_state_dir("keyboard").join("state.json"));
        match member {
            "showMode" => Ok(json!(show_mode_at(config.as_deref()))),
            "enabled" => Ok(json!(enabled_at(config.as_deref()))),
            "setShowMode" => {
                let mode = args
                    .first()
                    .and_then(Value::as_str)
                    .ok_or_else(|| bad_arg("setShowMode expects a mode"))?;
                let Some(path) = config else {
                    return Err(call_failed("cannot resolve keyboard config path"));
                };
                set_show_mode_at(&path, mode)?;
                Ok(Value::Null)
            }
            "layout" => Ok(json!(layout_at(state.as_deref()))),
            "nextLayout" => {
                let Some(path) = state else {
                    return Err(call_failed("cannot resolve keyboard state path"));
                };
                Ok(json!(next_layout_at(&path)?))
            }
            other => unknown("keyboard", other),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn temp_dir() -> std::path::PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "tinshell-keyboard-domain-{}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn show_mode_reads_writes_and_rejects_unknown_modes() {
        let dir = temp_dir();
        let config = dir.join("keyboard.json");
        assert_eq!(show_mode_at(Some(&config)), "hide");
        set_show_mode_at(&config, "show").unwrap();
        assert_eq!(show_mode_at(Some(&config)), "show");
        set_show_mode_at(&config, "auto").unwrap();
        assert_eq!(show_mode_at(Some(&config)), "auto");
        assert_eq!(
            set_show_mode_at(&config, "bogus").unwrap_err().kind,
            AppletErrorKind::BadArg
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn next_layout_toggles_standard_and_thumbs_in_versioned_state() {
        let dir = temp_dir();
        let state = dir.join("state.json");
        assert_eq!(layout_at(Some(&state)), "standard");
        assert_eq!(next_layout_at(&state).unwrap(), "thumbs");
        assert_eq!(layout_at(Some(&state)), "thumbs");
        let document = read_json(&state).unwrap();
        assert_eq!(document["version"], 1);
        assert_eq!(document["layout"], "thumbs");
        assert_eq!(next_layout_at(&state).unwrap(), "standard");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
