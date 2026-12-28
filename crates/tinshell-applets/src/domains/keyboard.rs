//! On-screen keyboard show-mode and layout domain served in process.

use std::path::Path;

use serde_json::{Value, json};
use tinshell_ipc::applets::{AppletError, AppletErrorKind};
use tinshell_paths::Paths;
use tinshell_state::{StateKey, StateStore};

use super::{Domain, bad_arg, unknown};

const SHOW_MODES: [&str; 3] = ["auto", "show", "hide"];
const LAYOUTS: [&str; 2] = ["standard", "thumbs"];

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

fn is_show_mode(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|mode| SHOW_MODES.contains(&mode))
}

fn is_layout(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|layout| LAYOUTS.contains(&layout))
}

fn keyboard_state(path: &Path) -> StateStore {
    StateStore::new(
        path,
        1,
        vec![
            StateKey::new("layout", is_layout),
            StateKey::new("showMode", is_show_mode),
        ],
    )
}

fn show_mode_at(path: Option<&Path>) -> String {
    path.map(keyboard_state)
        .and_then(|store| {
            store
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
    if !SHOW_MODES.contains(&mode) {
        return Err(bad_arg("setShowMode expects auto, show or hide"));
    }
    let mut store = keyboard_state(path);
    if !store.set("showMode", Value::String(mode.to_string())) {
        return Err(call_failed("could not write keyboard state"));
    }
    Ok(())
}

fn layout_at(path: Option<&Path>) -> String {
    path.map(keyboard_state)
        .and_then(|store| {
            store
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
    let mut store = keyboard_state(path);
    if !store.set("layout", Value::from(next)) {
        return Err(call_failed("could not write keyboard state"));
    }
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
            "showMode" => Ok(json!(show_mode_at(state.as_deref()))),
            "enabled" => Ok(json!(enabled_at(config.as_deref()))),
            "setShowMode" => {
                let mode = args
                    .first()
                    .and_then(Value::as_str)
                    .ok_or_else(|| bad_arg("setShowMode expects a mode"))?;
                let Some(path) = state else {
                    return Err(call_failed("cannot resolve keyboard state path"));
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
        let state = dir.join("state.json");
        assert_eq!(show_mode_at(Some(&state)), "hide");
        set_show_mode_at(&state, "show").unwrap();
        assert_eq!(show_mode_at(Some(&state)), "show");
        set_show_mode_at(&state, "auto").unwrap();
        assert_eq!(show_mode_at(Some(&state)), "auto");
        assert_eq!(
            set_show_mode_at(&state, "bogus").unwrap_err().kind,
            AppletErrorKind::BadArg
        );
        let document = read_json(&state).unwrap();
        assert_eq!(document["version"], 1);
        assert_eq!(document["showMode"], "auto");
        assert!(document.get("layout").is_none());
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

    #[test]
    fn layout_and_show_mode_share_state_without_clobbering() {
        let dir = temp_dir();
        let state = dir.join("state.json");
        set_show_mode_at(&state, "show").unwrap();
        assert_eq!(next_layout_at(&state).unwrap(), "thumbs");
        let document = read_json(&state).unwrap();
        assert_eq!(document["layout"], "thumbs");
        assert_eq!(document["showMode"], "show");
        set_show_mode_at(&state, "auto").unwrap();
        let document = read_json(&state).unwrap();
        assert_eq!(document["layout"], "thumbs");
        assert_eq!(document["showMode"], "auto");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
