//! Clipboard config schema and defaults.

tinshell_config::app_config!(
    "clipboard",
    "../config.schema.json",
    "../config.defaults.json"
);

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn defaults_match_shipped_clipboard_values() {
        assert_eq!(
            defaults(),
            json!({
                "capture": true,
                "maxEntries": 100,
                "persistImages": true,
                "window": {"width": 0.5, "maxWidth": 800, "maxHeight": 600},
                "appearance": {
                    "cardRgb": [10, 12, 17],
                    "cardAlpha": 0.5,
                    "radius": 14,
                    "ink": "#e6e6e6",
                    "muted": "#a6a6a6",
                    "accent": "#8ab5f7",
                    "hoverBg": "rgba(255, 255, 255, 0.10)",
                    "focusBg": "rgba(10, 12, 17, 0.72)"
                }
            })
        );
    }

    #[test]
    fn schema_is_closed_and_enforces_bounds() {
        let dir =
            std::env::temp_dir().join(format!("tinshell-clipboard-config-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let paths = crate::test_support::paths(&dir);
        let mut store = open(&paths);
        assert!(store.set("maxEntries", json!(0)).is_err());
        assert!(store.set("maxEntries", json!(501)).is_err());
        assert!(store.set("maxEntries", json!(25)).is_ok());
        assert!(store.set("unknown", json!(true)).is_err());
        assert!(store.set("window.width", json!(0.01)).is_err());
        assert!(store.set("appearance.radius", json!(65)).is_err());
        assert!(store.set("appearance.cardRgb", json!([1, 2])).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
