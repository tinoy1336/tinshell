//! Shared media preview preference and per-window preview session.

use serde_json::Value;
use tinshell_paths::Paths;
use tinshell_state::{StateKey, StateStore};

pub const STATE_APP: &str = "media-preview";
pub const PREVIEW_MIN_WIDTH: f64 = 200.0;
pub const PREVIEW_SNAP_SHUT_WIDTH: f64 = PREVIEW_MIN_WIDTH / 2.0;
pub const DEFAULT_WIDTH: f64 = 260.0;

/// Pane shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewMode {
    Pane,
    Full,
}

impl PreviewMode {
    pub fn as_str(self) -> &'static str {
        match self {
            PreviewMode::Pane => "pane",
            PreviewMode::Full => "full",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "pane" => Some(PreviewMode::Pane),
            "full" => Some(PreviewMode::Full),
            _ => None,
        }
    }
}

/// Effective preference read by every host.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreviewSettings {
    pub enabled: bool,
    pub mode: PreviewMode,
    pub width: f64,
}

impl Default for PreviewSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: PreviewMode::Pane,
            width: DEFAULT_WIDTH,
        }
    }
}

/// State store wrapper for the preview preference.
pub struct PreviewStore {
    store: StateStore,
}

impl PreviewStore {
    pub fn for_paths(paths: &Paths) -> Self {
        let keys = vec![
            StateKey::new("enabled", Value::is_boolean),
            StateKey::new("mode", |value| {
                value.as_str().and_then(PreviewMode::parse).is_some()
            }),
            StateKey::new("width", |value| {
                value
                    .as_i64()
                    .is_some_and(|width| width >= PREVIEW_MIN_WIDTH as i64)
            }),
        ];
        Self {
            store: StateStore::for_app(paths, STATE_APP, "state.json", 1, keys),
        }
    }

    pub fn path(&self) -> &std::path::Path {
        self.store.path()
    }

    pub fn settings(&self) -> PreviewSettings {
        let enabled = self
            .store
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mode = self
            .store
            .get("mode")
            .and_then(Value::as_str)
            .and_then(PreviewMode::parse)
            .unwrap_or(PreviewMode::Pane);
        let width = self
            .store
            .get("width")
            .and_then(Value::as_i64)
            .filter(|width| *width >= PREVIEW_MIN_WIDTH as i64)
            .map(|width| width as f64)
            .unwrap_or(DEFAULT_WIDTH);
        PreviewSettings {
            enabled,
            mode,
            width,
        }
    }

    pub fn set_enabled(&mut self, enabled: bool) -> PreviewSettings {
        self.store.set("enabled", Value::Bool(enabled));
        self.settings()
    }

    pub fn set_width(&mut self, width: f64) -> PreviewSettings {
        if width.is_finite() && width >= PREVIEW_MIN_WIDTH && width.fract() == 0.0 {
            self.store.set("width", Value::from(width as i64));
        }
        self.settings()
    }

    pub fn reload(&mut self) {
        self.store.reload();
    }
}

/// One dialog's preview switch, seeded from the stored last-applied value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreviewSession {
    pub enabled: bool,
}

impl PreviewSession {
    pub fn seeded(settings: PreviewSettings) -> Self {
        Self {
            enabled: settings.enabled,
        }
    }

    /// Flip this window's switch. The stored value is updated so a new window
    /// starts from the last applied setting.
    pub fn toggle(&mut self, store: &mut PreviewStore) {
        self.enabled = !self.enabled;
        store.set_enabled(self.enabled);
    }

    pub fn set_enabled(&mut self, enabled: bool, store: &mut PreviewStore, remember: bool) {
        if self.enabled == enabled {
            return;
        }
        self.enabled = enabled;
        if remember {
            store.set_enabled(enabled);
        }
    }
}

/// Result of a divider drag step.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DividerOutcome {
    pub width: f64,
    pub folded: bool,
}

/// Hold a drag at the floor; fold only below half the floor. A fold writes no
/// stored width.
pub fn divider_drag(
    asked_width: f64,
    session: &mut PreviewSession,
    store: &mut PreviewStore,
) -> DividerOutcome {
    if asked_width < PREVIEW_SNAP_SHUT_WIDTH {
        session.set_enabled(false, store, false);
        return DividerOutcome {
            width: PREVIEW_MIN_WIDTH,
            folded: true,
        };
    }
    if asked_width < PREVIEW_MIN_WIDTH {
        return DividerOutcome {
            width: PREVIEW_MIN_WIDTH,
            folded: false,
        };
    }
    let width = asked_width.round();
    store.set_width(width);
    DividerOutcome {
        width,
        folded: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_paths::MapEnv;

    fn paths(dir: &std::path::Path) -> Paths {
        Paths::resolve(
            &MapEnv::new()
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
                ),
        )
        .unwrap()
    }

    #[test]
    fn defaults_are_off_pane_and_260() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-portal-preview-{}-defaults",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = paths(&dir);
        let store = PreviewStore::for_paths(&p);
        assert_eq!(store.settings(), PreviewSettings::default());
        assert_eq!(store.path(), p.state_file("media-preview", "state.json"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn session_toggle_persists_and_invalid_widths_are_rejected() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-portal-preview-{}-toggle",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = paths(&dir);
        let mut store = PreviewStore::for_paths(&p);
        let mut session = PreviewSession::seeded(store.settings());
        assert!(!session.enabled);
        session.toggle(&mut store);
        assert!(session.enabled);
        assert!(store.settings().enabled);
        assert!(PreviewSession::seeded(store.settings()).enabled);

        let mut other = PreviewSession::seeded(store.settings());
        other.set_enabled(false, &mut store, false);
        assert!(!other.enabled);
        assert!(store.settings().enabled);

        assert_eq!(store.set_width(199.0).width, 260.0);
        assert_eq!(store.set_width(300.5).width, 260.0);
        assert_eq!(store.set_width(320.0).width, 320.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn divider_holds_floor_and_folds_only_below_snap() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-portal-preview-{}-divider",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = paths(&dir);
        let mut store = PreviewStore::for_paths(&p);
        store.set_enabled(true);
        store.set_width(300.0);
        let mut session = PreviewSession::seeded(store.settings());
        let held = divider_drag(150.0, &mut session, &mut store);
        assert_eq!(
            held,
            DividerOutcome {
                width: 200.0,
                folded: false
            }
        );
        assert!(session.enabled);
        let folded = divider_drag(80.0, &mut session, &mut store);
        assert_eq!(
            folded,
            DividerOutcome {
                width: 200.0,
                folded: true
            }
        );
        assert!(!session.enabled);
        assert_eq!(store.settings().width, 300.0);
        let _ = std::fs::remove_dir_all(dir);
    }
}
