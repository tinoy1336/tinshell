//! Annotation colour history state.

use std::path::Path;

use serde_json::{Value, json};
use tinshell_config::ConfigStore;
use tinshell_paths::Paths;
use tinshell_state::{StateKey, StateStore};

pub const STATE_APP: &str = "annotate";
/// Number of one-click colour chips in the picker row.
pub const RECENT_COLOURS_MAX: usize = 6;

/// Versioned state store wrapper for the colour history.
pub struct AnnotateState {
    store: StateStore,
}

impl AnnotateState {
    pub fn for_paths(paths: &Paths) -> Self {
        let keys = vec![StateKey::new("colours", |value| {
            value
                .as_array()
                .is_some_and(|items| items.iter().all(Value::is_string))
        })];
        Self {
            store: StateStore::for_app(paths, STATE_APP, "state.json", 1, keys),
        }
    }

    pub fn path(&self) -> &Path {
        self.store.path()
    }

    pub fn reload(&mut self) {
        self.store.reload();
    }

    pub fn stored_colours(&self) -> Vec<String> {
        self.store
            .get("colours")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Configured default colours deduplicated case-insensitively and capped.
    pub fn default_colours(config: &ConfigStore) -> Vec<String> {
        let configured = config
            .get("tools.colours")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        dedupe(configured)
    }

    /// Picker list: used colours most recent first, or the configured seed
    /// when nothing has been used yet.
    pub fn recent_colours(&mut self, config: &ConfigStore) -> Vec<String> {
        self.reload();
        let stored = dedupe(self.stored_colours());
        if stored.is_empty() {
            Self::default_colours(config)
        } else {
            stored
        }
    }

    /// Record a used colour. Reusing the current first colour writes nothing.
    pub fn remember_colour(&mut self, config: &ConfigStore, colour: &str) {
        let list = self.recent_colours(config);
        if list.first().map(String::as_str) == Some(colour) {
            return;
        }
        let mut next = vec![colour.to_string()];
        next.extend(list);
        let value = json!(dedupe(next));
        self.store.set("colours", value);
    }
}

/// Deduplicate case-insensitively keeping the first spelling, then cap.
pub fn dedupe(colours: Vec<String>) -> Vec<String> {
    let mut seen = Vec::new();
    let mut out = Vec::new();
    for colour in colours {
        let key = colour.to_lowercase();
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        out.push(colour);
        if out.len() == RECENT_COLOURS_MAX {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-annotate-state-{}-{name}",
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
    fn history_seeds_from_config_and_records_reused_colours() {
        let dir = scratch("history");
        let paths = paths_at(&dir);
        let config = ConfigStore::new(
            paths.config_file("annotate"),
            config::schema(),
            config::defaults(),
        );
        let mut state = AnnotateState::for_paths(&paths);
        assert_eq!(state.path(), paths.state_file("annotate", "state.json"));
        let seed = state.recent_colours(&config);
        assert_eq!(seed.len(), 6);
        assert_eq!(seed[0], "#8ab5f7");
        assert!(!state.path().exists());
        state.remember_colour(&config, "#8ab5f7");
        assert!(!state.path().exists());
        state.remember_colour(&config, "#EF5350");
        assert_eq!(state.stored_colours().len(), 6);
        assert_eq!(
            state.stored_colours().first().map(String::as_str),
            Some("#EF5350")
        );
        assert!(!state.stored_colours().contains(&"#ef5350".to_string()));
        state.remember_colour(&config, "#ef5350");
        assert_eq!(
            state.stored_colours().first().map(String::as_str),
            Some("#ef5350")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dedupe_is_case_insensitive_and_capped() {
        let colours = vec![
            "#aaa".to_string(),
            "#AAA".to_string(),
            "#1".into(),
            "#2".into(),
            "#3".into(),
            "#4".into(),
            "#5".into(),
            "#6".into(),
        ];
        let unique = dedupe(colours);
        assert_eq!(unique.len(), 6);
        assert_eq!(unique[0], "#aaa");
        assert_eq!(unique[1], "#1");
    }
}
