//! Dock runtime state: placement and overflow mode.

use serde_json::Value;
use tinshell_paths::Paths;
use tinshell_state::{StateKey, StateStore};

/// Placements the dock band can rest at.
pub const POSITIONS: [&str; 12] = [
    "bottom-middle",
    "bottom-left",
    "bottom-right",
    "top-middle",
    "top-left",
    "top-right",
    "left-middle",
    "left-top",
    "left-bottom",
    "right-middle",
    "right-top",
    "right-bottom",
];

/// Placement used until a drag records one.
pub const DEFAULT_POSITION: &str = "top-right";

fn is_position(value: &Value) -> bool {
    value.as_str().is_some_and(|name| POSITIONS.contains(&name))
}

fn is_overflow_mode(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|name| matches!(name, "auto" | "show" | "hide"))
}

/// Persisted dock placement and overflow mode.
pub struct DockState {
    pub store: StateStore,
}

impl DockState {
    pub fn open(paths: &Paths) -> Self {
        Self::at_path(paths.state_file("dock", "state.json"))
    }

    pub fn at_path(path: impl Into<std::path::PathBuf>) -> Self {
        Self {
            store: StateStore::new(
                path,
                1,
                vec![
                    StateKey::new("position", is_position),
                    StateKey::new("overflowMode", is_overflow_mode),
                ],
            ),
        }
    }

    pub fn position(&self) -> String {
        self.store
            .get("position")
            .and_then(Value::as_str)
            .unwrap_or(DEFAULT_POSITION)
            .to_string()
    }

    pub fn set_position(&mut self, position: &str) -> bool {
        self.store
            .set("position", Value::from(position.to_string()))
    }

    pub fn overflow_mode(&self) -> String {
        self.store
            .get("overflowMode")
            .and_then(Value::as_str)
            .unwrap_or("auto")
            .to_string()
    }

    pub fn set_overflow_mode(&mut self, mode: &str) -> bool {
        self.store
            .set("overflowMode", Value::from(mode.to_string()))
    }
}
