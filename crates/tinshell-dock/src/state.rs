//! Dock runtime state: placement, overflow mode and legacy placement migration.

use serde_json::{Value, json};
use tinshell_config::ConfigStore;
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

/// Where hidden applets go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverflowMode {
    Auto,
    Show,
    Hide,
}

impl OverflowMode {
    pub fn as_str(self) -> &'static str {
        match self {
            OverflowMode::Auto => "auto",
            OverflowMode::Show => "show",
            OverflowMode::Hide => "hide",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "auto" => Some(OverflowMode::Auto),
            "show" => Some(OverflowMode::Show),
            "hide" => Some(OverflowMode::Hide),
            _ => None,
        }
    }
}

pub fn is_position(value: &Value) -> bool {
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

    pub fn has_position(&self) -> bool {
        self.store.get("position").is_some_and(is_position)
    }

    pub fn set_position(&mut self, position: &str) -> bool {
        if !POSITIONS.contains(&position) {
            return false;
        }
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

    pub fn overflow_mode_value(&self) -> OverflowMode {
        OverflowMode::parse(&self.overflow_mode()).unwrap_or(OverflowMode::Auto)
    }

    pub fn set_overflow_mode(&mut self, mode: &str) -> bool {
        if OverflowMode::parse(mode).is_none() {
            return false;
        }
        self.store
            .set("overflowMode", Value::from(mode.to_string()))
    }

    pub fn set_overflow_mode_value(&mut self, mode: OverflowMode) -> bool {
        self.set_overflow_mode(mode.as_str())
    }

    /// Carry a legacy `layout.position` key into the state store and remove it
    /// from the live config file. The stored position wins when both exist.
    /// Returns true when the config key was removed.
    pub fn migrate_legacy_position(&mut self, config: &mut ConfigStore) -> bool {
        if !self.has_position()
            && let Some(legacy) = config.get("layout.position").cloned()
            && is_position(&legacy)
            && let Some(name) = legacy.as_str()
        {
            self.set_position(name);
        }
        let mut clone = config.config().clone();
        let present = clone
            .get_mut("layout")
            .and_then(Value::as_object_mut)
            .is_some_and(|layout| layout.remove("position").is_some());
        if !present {
            return false;
        }
        config.apply_to_live(clone.clone());
        let _ = config.queue_write(&clone, &[]);
        true
    }

    /// JSON dump for `dock debug state`.
    pub fn dump(&self) -> String {
        self.store.dump()
    }

    /// Mirrors the config store's JSON shape for diagnostics.
    pub fn snapshot(&self) -> Value {
        json!({
            "position": self.position(),
            "overflowMode": self.overflow_mode(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn scratch(name: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "tinshell-dock-state-test-{}-{n}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn defaults_persist_and_reject_invalid_values() {
        let dir = scratch("persist");
        let path = dir.join("state.json");
        let mut state = DockState::at_path(path.clone());
        assert_eq!(state.position(), DEFAULT_POSITION);
        assert_eq!(state.overflow_mode(), "auto");
        assert!(state.set_position("bottom-middle"));
        assert_eq!(state.position(), "bottom-middle");
        assert!(!state.set_position("nowhere"));
        assert!(!state.set_overflow_mode("sometimes"));
        assert!(state.set_overflow_mode("show"));
        let reloaded = DockState::at_path(path);
        assert_eq!(reloaded.position(), "bottom-middle");
        assert_eq!(reloaded.overflow_mode(), "show");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn migration_copies_legacy_position_and_prunes_the_config_key() {
        let dir = scratch("migrate");
        let config_path = dir.join("dock.json");
        std::fs::write(
            &config_path,
            r#"{"layout":{"position":"bottom-left","iconSize":34}}"#,
        )
        .unwrap();
        let mut config = ConfigStore::new(
            config_path.clone(),
            crate::config::schema(),
            crate::config::defaults(),
        );
        let mut state = DockState::at_path(dir.join("state.json"));
        assert!(state.migrate_legacy_position(&mut config));
        assert_eq!(state.position(), "bottom-left");
        assert!(config.get("layout.position").is_none());
        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
        assert!(written["layout"].get("position").is_none());
        assert_eq!(written["layout"]["iconSize"], 34);
        assert!(!state.migrate_legacy_position(&mut config));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stored_position_wins_over_legacy_config_and_absent_key_writes_nothing() {
        let dir = scratch("stored");
        let config_path = dir.join("dock.json");
        std::fs::write(&config_path, r#"{"layout":{"position":"top-left"}}"#).unwrap();
        let mut config = ConfigStore::new(
            config_path.clone(),
            crate::config::schema(),
            crate::config::defaults(),
        );
        let mut state = DockState::at_path(dir.join("state.json"));
        state.set_position("bottom-right");
        assert!(state.migrate_legacy_position(&mut config));
        assert_eq!(state.position(), "bottom-right");
        assert!(config.get("layout.position").is_none());

        let clean_path = dir.join("clean.json");
        let mut clean = ConfigStore::new(
            clean_path.clone(),
            crate::config::schema(),
            crate::config::defaults(),
        );
        let before = clean.config().clone();
        assert!(!state.migrate_legacy_position(&mut clean));
        assert_eq!(clean.config(), &before);
        assert!(!clean_path.exists());
        let _ = std::fs::remove_dir_all(dir);
    }
}
