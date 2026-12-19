//! On-screen keyboard show-mode and layout domain served in process.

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

fn read_json(path: &std::path::Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_json(path: &std::path::Path, value: &Value) -> Result<(), AppletError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| AppletError {
            kind: AppletErrorKind::CallFailed,
            message: error.to_string(),
        })?;
    }
    let text = serde_json::to_string_pretty(value).map_err(|error| AppletError {
        kind: AppletErrorKind::CallFailed,
        message: error.to_string(),
    })?;
    std::fs::write(path, format!("{text}\n")).map_err(|error| AppletError {
        kind: AppletErrorKind::CallFailed,
        message: error.to_string(),
    })
}

fn config_path() -> Option<std::path::PathBuf> {
    let paths = Paths::from_env().ok()?;
    Some(paths.config_file("keyboard"))
}

fn layout_state_path() -> Option<std::path::PathBuf> {
    let paths = Paths::from_env().ok()?;
    Some(paths.app_state_dir("keyboard").join("state.json"))
}

pub struct KeyboardDomain;

impl Domain for KeyboardDomain {
    fn name(&self) -> &'static str {
        "keyboard"
    }

    fn members(&self) -> &'static [&'static str] {
        &["showMode", "enabled", "setShowMode", "layout", "nextLayout"]
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        match member {
            "showMode" => {
                let mode = config_path()
                    .and_then(|path| read_json(&path))
                    .and_then(|value| {
                        value
                            .get("showMode")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .unwrap_or_else(|| "hide".to_string());
                Ok(json!(mode))
            }
            "enabled" => {
                let enabled = config_path()
                    .and_then(|path| read_json(&path))
                    .and_then(|value| value.get("enabled").and_then(Value::as_bool))
                    .unwrap_or(false);
                Ok(json!(enabled))
            }
            "setShowMode" => {
                let mode = args
                    .first()
                    .and_then(Value::as_str)
                    .ok_or_else(|| bad_arg("setShowMode expects a mode"))?;
                if !matches!(mode, "auto" | "show" | "hide") {
                    return Err(bad_arg("setShowMode expects auto, show or hide"));
                }
                let Some(path) = config_path() else {
                    return Err(AppletError {
                        kind: AppletErrorKind::CallFailed,
                        message: "cannot resolve keyboard config path".to_string(),
                    });
                };
                let mut document = read_json(&path).unwrap_or_else(|| Value::Object(Map::new()));
                let Some(object) = document.as_object_mut() else {
                    return Err(bad_arg("keyboard config is not an object"));
                };
                object.insert("showMode".to_string(), Value::String(mode.to_string()));
                write_json(&path, &document)?;
                Ok(Value::Null)
            }
            "layout" => {
                let layout = layout_state_path()
                    .and_then(|path| read_json(&path))
                    .and_then(|value| {
                        value
                            .get("layout")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .unwrap_or_else(|| "standard".to_string());
                Ok(json!(layout))
            }
            "nextLayout" => {
                let Some(path) = layout_state_path() else {
                    return Err(AppletError {
                        kind: AppletErrorKind::CallFailed,
                        message: "cannot resolve keyboard state path".to_string(),
                    });
                };
                let current = read_json(&path)
                    .and_then(|value| {
                        value
                            .get("layout")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .unwrap_or_else(|| "standard".to_string());
                let next = if current == "thumbs" {
                    "standard"
                } else {
                    "thumbs"
                };
                write_json(&path, &json!({"version": 1, "layout": next}))?;
                Ok(json!(next))
            }
            other => unknown("keyboard", other),
        }
    }
}
