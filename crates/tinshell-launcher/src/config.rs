//! Launcher config schema, defaults and typed reads.

use serde_json::Value;
use tinshell_config::{ConfigStore, Schema};
use tinshell_paths::Paths;

pub const APP: &str = "launcher";
pub const SCHEMA_JSON: &str = include_str!("../config.schema.json");
pub const DEFAULTS_JSON: &str = include_str!("../config.defaults.json");

/// Default insert mode.
pub const DEFAULT_INSERT_MODE: &str = "paste";
/// Default typer.
pub const DEFAULT_TYPER: &str = "wtype";

pub fn schema() -> Schema {
    Schema::from_json(SCHEMA_JSON).expect("launcher config schema parses")
}

pub fn defaults() -> Value {
    serde_json::from_str(DEFAULTS_JSON).expect("launcher config defaults parse")
}

pub fn open(paths: &Paths) -> ConfigStore {
    ConfigStore::for_app(paths, APP, schema(), defaults())
}

fn value<'a>(store: &'a ConfigStore, path: &str) -> Option<&'a Value> {
    store.get(path)
}

pub fn bool_value(store: &ConfigStore, path: &str, fallback: bool) -> bool {
    value(store, path)
        .and_then(Value::as_bool)
        .unwrap_or(fallback)
}

pub fn number_value(store: &ConfigStore, path: &str, fallback: f64) -> f64 {
    value(store, path)
        .and_then(Value::as_f64)
        .unwrap_or(fallback)
}

pub fn integer_value(store: &ConfigStore, path: &str, fallback: i64) -> i64 {
    value(store, path)
        .and_then(Value::as_i64)
        .unwrap_or(fallback)
}

pub fn string_value(store: &ConfigStore, path: &str, fallback: &str) -> String {
    value(store, path)
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| fallback.to_string())
}

pub fn string_array(store: &ConfigStore, path: &str) -> Vec<String> {
    value(store, path)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Card width for a monitor width: configured fraction capped by maxWidth.
pub fn card_width(store: &ConfigStore, monitor_width: f64) -> f64 {
    let fraction = number_value(store, "window.width", 0.3);
    let max_width = integer_value(store, "window.maxWidth", 800) as f64;
    (monitor_width * fraction).round().min(max_width)
}

pub fn list_height(store: &ConfigStore) -> usize {
    integer_value(store, "listHeight", 5).clamp(1, 20) as usize
}

pub fn emoji_columns(store: &ConfigStore) -> usize {
    integer_value(store, "grid.columns", 8).clamp(2, 16) as usize
}

pub fn emoji_visible_rows(store: &ConfigStore) -> usize {
    integer_value(store, "grid.visibleRows", 4).clamp(1, 12) as usize
}

pub fn emoji_glyph_size(store: &ConfigStore) -> f64 {
    integer_value(store, "grid.glyphSize", 22).clamp(12, 64) as f64
}

pub fn recents_limit(store: &ConfigStore) -> usize {
    integer_value(store, "recents.limit", 16).clamp(1, 64) as usize
}

pub fn recents_max(store: &ConfigStore) -> usize {
    integer_value(store, "recents.max", 50).clamp(1, 200) as usize
}

pub fn insert_mode(store: &ConfigStore) -> String {
    string_value(store, "insert.mode", DEFAULT_INSERT_MODE)
}

pub fn insert_typer(store: &ConfigStore) -> String {
    string_value(store, "insert.typer", DEFAULT_TYPER)
}

pub fn insert_delay_ms(store: &ConfigStore) -> u64 {
    integer_value(store, "insert.delayMs", 140).max(0) as u64
}

pub fn insert_restore_delay_ms(store: &ConfigStore) -> u64 {
    integer_value(store, "insert.restoreDelayMs", 350).max(0) as u64
}

pub fn insert_restore_clipboard(store: &ConfigStore) -> bool {
    bool_value(store, "insert.restoreClipboard", true)
}

pub fn terminal_classes(store: &ConfigStore) -> Vec<String> {
    string_array(store, "insert.terminalClasses")
}

pub fn calc_debounce_ms(store: &ConfigStore) -> u64 {
    integer_value(store, "calc.debounceMs", 175).max(0) as u64
}

pub fn calc_timeout_ms(store: &ConfigStore) -> u64 {
    integer_value(store, "calc.timeoutMs", 4000).max(100) as u64
}

pub fn currency_cache_ms(store: &ConfigStore) -> u64 {
    integer_value(store, "currency.cacheMs", 86_400_000).max(0) as u64
}

pub fn currency_timeout_ms(store: &ConfigStore) -> u64 {
    integer_value(store, "currency.timeoutMs", 6000).max(100) as u64
}

pub fn browser_firefox(store: &ConfigStore) -> String {
    string_value(store, "bangs.browserFirefox", "firefox")
}

pub fn browser_chromium(store: &ConfigStore) -> String {
    string_value(store, "bangs.browserChromium", "chromium")
}

pub fn search_url(store: &ConfigStore) -> String {
    string_value(store, "bangs.searchUrl", "https://www.google.com/search?q=")
}

pub fn accent_colour(store: &ConfigStore) -> String {
    string_value(store, "appearance.accentColour", "#8ab5f7")
}

pub fn selection_colour(store: &ConfigStore) -> String {
    string_value(
        store,
        "appearance.selectionColour",
        "rgba(138, 181, 247, 0.22)",
    )
}

pub fn hover_colour(store: &ConfigStore) -> String {
    string_value(store, "appearance.hoverColour", "rgba(255, 255, 255, 0.10)")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_paths::{MapEnv, Paths};

    fn store(dir: &std::path::Path) -> ConfigStore {
        let paths = Paths::resolve(
            &MapEnv::new()
                .with("HOME", dir.join("home").to_string_lossy())
                .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
                .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
                .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
                .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
                .with("XDG_RUNTIME_DIR", dir.join("runtime").to_string_lossy()),
        )
        .unwrap();
        open(&paths)
    }

    #[test]
    fn defaults_match_shipped_document() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-launcher-config-defaults-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = store(&dir);
        assert_eq!(store.all(), &defaults());
        assert_eq!(card_width(&store, 2880.0), 800.0);
        assert_eq!(card_width(&store, 1280.0), 384.0);
        assert_eq!(list_height(&store), 5);
        assert_eq!(emoji_columns(&store), 8);
        assert_eq!(emoji_visible_rows(&store), 4);
        assert_eq!(emoji_glyph_size(&store), 22.0);
        assert_eq!(insert_mode(&store), "paste");
        assert_eq!(insert_typer(&store), "wtype");
        assert_eq!(insert_delay_ms(&store), 140);
        assert_eq!(insert_restore_delay_ms(&store), 350);
        assert!(insert_restore_clipboard(&store));
        assert!(terminal_classes(&store).contains(&"kitty".to_string()));
        assert_eq!(calc_debounce_ms(&store), 175);
        assert_eq!(calc_timeout_ms(&store), 4000);
        assert_eq!(currency_cache_ms(&store), 86_400_000);
        assert_eq!(currency_timeout_ms(&store), 6000);
        assert_eq!(browser_firefox(&store), "firefox");
        assert_eq!(browser_chromium(&store), "chromium");
        assert_eq!(search_url(&store), "https://www.google.com/search?q=");
        assert_eq!(accent_colour(&store), "#8ab5f7");
        assert_eq!(selection_colour(&store), "rgba(138, 181, 247, 0.22)");
        assert_eq!(hover_colour(&store), "rgba(255, 255, 255, 0.10)");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn config_set_lands_on_live_reads_immediately() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-launcher-config-set-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut store = store(&dir);
        store.set("insert.mode", serde_json::json!("type")).unwrap();
        assert_eq!(insert_mode(&store), "type");
        assert!(
            store
                .set("insert.mode", serde_json::json!("bogus"))
                .is_err()
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
