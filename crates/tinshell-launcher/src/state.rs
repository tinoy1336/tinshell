//! Emoji usage state with recency and frequency ranking.
//! The file keeps the version 1 emoji map: glyph to `{count, last}` with
//! `last` in epoch milliseconds. A legacy `recents` array migrates once.

use std::cmp::Reverse;
use std::fs;

use serde_json::{Map, Value, json};
use tinshell_paths::Paths;
use tinshell_state::{StateKey, StateStore};

/// One glyph's usage record.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RecencyEntry {
    pub count: u64,
    pub last: u64,
}

/// Maximum query history entries kept in the launcher state file.
pub const HISTORY_LIMIT: usize = 20;

fn is_history(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|items| items.iter().all(Value::is_string))
}

/// Persisted query history in the version 1 launcher state file.
pub struct HistoryStore {
    pub store: StateStore,
}

impl HistoryStore {
    pub fn open(paths: &Paths) -> Self {
        Self::at_path(paths.state_file("launcher", "state.json"))
    }

    pub fn at_path(path: impl Into<std::path::PathBuf>) -> Self {
        Self {
            store: StateStore::new(path, 1, vec![StateKey::new("history", is_history)]),
        }
    }

    /// Stored queries newest first, deduplicated and capped at the history limit.
    pub fn queries(&self) -> Vec<String> {
        let Some(items) = self.store.get("history").and_then(Value::as_array) else {
            return Vec::new();
        };
        let mut seen = std::collections::HashSet::new();
        items
            .iter()
            .filter_map(Value::as_str)
            .filter(|entry| !entry.trim().is_empty() && seen.insert(entry.trim().to_string()))
            .take(HISTORY_LIMIT)
            .map(|entry| entry.trim().to_string())
            .collect()
    }

    /// Replace the stored history, deduplicated, and persist it.
    pub fn set_queries(&mut self, queries: &[String]) -> bool {
        let mut seen = std::collections::HashSet::new();
        let values: Vec<Value> = queries
            .iter()
            .map(|entry| entry.trim())
            .filter(|entry| !entry.is_empty() && seen.insert((*entry).to_string()))
            .take(HISTORY_LIMIT)
            .map(|entry| Value::String(entry.to_string()))
            .collect();
        self.store.set("history", Value::Array(values))
    }

    /// Insert one query at the front, removing any earlier duplicate.
    pub fn record(&mut self, query: &str) -> bool {
        let query = query.trim();
        if query.is_empty() {
            return false;
        }
        let mut queries = self.queries();
        let before = queries.clone();
        queries.retain(|entry| entry != query);
        queries.insert(0, query.to_string());
        queries.truncate(HISTORY_LIMIT);
        if queries == before {
            return false;
        }
        self.set_queries(&queries)
    }
}

/// Launcher emoji usage state stored under the `emoji` app directory.
pub struct LauncherState {
    pub store: StateStore,
}

impl LauncherState {
    pub fn open(paths: &Paths) -> Self {
        Self::at_path(paths.state_file("emoji", "state.json"))
    }

    pub fn at_path(path: impl Into<std::path::PathBuf>) -> Self {
        let path = path.into();
        let mut store = StateStore::new(
            path.clone(),
            1,
            vec![StateKey::new("emoji", Value::is_object)],
        );
        if store.get("emoji").is_none()
            && let Ok(raw) = fs::read_to_string(&path)
            && let Ok(Value::Object(object)) = serde_json::from_str::<Value>(&raw)
            && let Some(Value::Array(items)) = object.get("recents")
        {
            let mut map = Map::new();
            for (index, value) in items.iter().filter_map(Value::as_str).enumerate() {
                if !map.contains_key(value) {
                    map.insert(value.to_string(), json!({"count": 1, "last": index as u64}));
                }
            }
            if !map.is_empty() {
                store.set("emoji", Value::Object(map));
            }
        }
        Self { store }
    }

    /// Usage records in file order.
    pub fn entries(&self) -> Vec<(String, RecencyEntry)> {
        let Some(Value::Object(map)) = self.store.get("emoji") else {
            return Vec::new();
        };
        map.iter()
            .filter_map(|(glyph, value)| {
                let count = value.get("count").and_then(Value::as_u64)?;
                let last = value.get("last").and_then(Value::as_u64)?;
                Some((glyph.clone(), RecencyEntry { count, last }))
            })
            .collect()
    }

    fn map_value(entries: &[(String, RecencyEntry)]) -> Value {
        let mut map = Map::new();
        for (glyph, entry) in entries {
            map.insert(
                glyph.clone(),
                json!({"count": entry.count, "last": entry.last}),
            );
        }
        Value::Object(map)
    }

    /// Glyphs ordered by most recent use.
    pub fn recent_glyphs(&self, limit: usize) -> Vec<String> {
        let mut entries = self.entries();
        entries.sort_by_key(|entry| Reverse(entry.1.last));
        entries
            .into_iter()
            .take(limit)
            .map(|(glyph, _)| glyph)
            .collect()
    }

    /// Glyphs ordered by frequency weighted with recency.
    pub fn top_glyphs(&self, limit: usize, now_ms: u64) -> Vec<String> {
        let mut entries = self.entries();
        let score = |entry: &RecencyEntry| {
            let age_days = now_ms.saturating_sub(entry.last) as f64 / 86_400_000.0;
            entry.count as f64 + 1.0 / (1.0 + age_days)
        };
        entries.sort_by(|a, b| {
            score(&b.1)
                .partial_cmp(&score(&a.1))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        entries
            .into_iter()
            .take(limit)
            .map(|(glyph, _)| glyph)
            .collect()
    }

    /// Increment one glyph, cap the map by oldest timestamp and persist.
    pub fn record_glyph(&mut self, glyph: &str, max_entries: usize, now_ms: u64) -> bool {
        let cap = max_entries.max(1);
        let mut entries = self.entries();
        if let Some((_, entry)) = entries.iter_mut().find(|(g, _)| g == glyph) {
            entry.count += 1;
            entry.last = now_ms;
        } else {
            entries.push((
                glyph.to_string(),
                RecencyEntry {
                    count: 1,
                    last: now_ms,
                },
            ));
        }
        if entries.len() > cap {
            entries.sort_by_key(|entry| Reverse(entry.1.last));
            entries.truncate(cap);
        }
        self.store.set("emoji", Self::map_value(&entries))
    }

    /// Recent glyphs with the default strip limit.
    pub fn recents(&self) -> Vec<String> {
        self.recent_glyphs(16)
    }

    /// Replace the recency map with a sequence of glyphs. Later entries are
    /// newer, matching the recents-list migration.
    pub fn set_recents(&mut self, recents: Vec<String>) -> bool {
        let entries: Vec<(String, RecencyEntry)> = recents
            .into_iter()
            .enumerate()
            .map(|(index, glyph)| {
                (
                    glyph,
                    RecencyEntry {
                        count: 1,
                        last: index as u64,
                    },
                )
            })
            .collect();
        self.store.set("emoji", Self::map_value(&entries))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn temp_file(name: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "tinshell-launcher-state-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(format!("{name}.json"))
    }

    #[test]
    fn old_emoji_map_round_trips_count_and_timestamp() {
        let path = temp_file("oldmap");
        fs::write(
            &path,
            r#"{"version":1,"emoji":{"😀":{"count":2,"last":1000},"🚀":{"count":1,"last":2000}}}"#,
        )
        .unwrap();
        let mut state = LauncherState::at_path(path.clone());
        assert_eq!(state.recent_glyphs(10), vec!["🚀", "😀"]);
        assert!(state.record_glyph("😀", 50, 3000));
        assert_eq!(state.recent_glyphs(10), vec!["😀", "🚀"]);
        let parsed: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(parsed["version"], 1);
        assert_eq!(parsed["emoji"]["😀"]["count"], 3);
        assert_eq!(parsed["emoji"]["😀"]["last"], 3000);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn cap_drops_oldest_and_frecency_prefers_frequent_recent() {
        let path = temp_file("cap");
        let mut state = LauncherState::at_path(path.clone());
        assert!(state.record_glyph("a", 2, 100));
        assert!(state.record_glyph("b", 2, 200));
        assert!(state.record_glyph("a", 2, 300));
        assert!(state.record_glyph("c", 2, 400));
        let entries = state.entries();
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().any(|(glyph, _)| glyph == "a"));
        assert!(entries.iter().any(|(glyph, _)| glyph == "c"));
        assert_eq!(state.top_glyphs(2, 400), vec!["a", "c"]);
        assert_eq!(state.recent_glyphs(2), vec!["c", "a"]);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn legacy_recents_array_migrates_into_emoji_map() {
        let path = temp_file("migrate");
        fs::write(&path, r#"{"version":1,"recents":["😀","🚀"]}"#).unwrap();
        let state = LauncherState::at_path(path.clone());
        assert_eq!(state.recent_glyphs(10), vec!["🚀", "😀"]);
        let parsed: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert!(parsed["emoji"].is_object());
        assert_eq!(parsed["emoji"]["😀"]["count"], 1);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn invalid_entries_are_dropped() {
        let path = temp_file("invalid");
        fs::write(
            &path,
            r#"{"version":1,"emoji":{"😀":{"count":2,"last":"bad"},"🚀":{"count":1,"last":5}}}"#,
        )
        .unwrap();
        let state = LauncherState::at_path(path.clone());
        assert_eq!(state.recent_glyphs(10), vec!["🚀"]);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn query_history_uses_version_one_state_format_and_caps_entries() {
        let path = temp_file("history");
        let mut store = HistoryStore::at_path(path.clone());
        assert!(store.queries().is_empty());
        assert!(store.record("firefox"));
        assert!(!store.record("firefox"));
        assert!(store.record("1 cup to ml"));
        assert!(store.record("firefox"));
        assert_eq!(store.queries(), vec!["firefox", "1 cup to ml"]);
        assert!(store.record("1 cup to ml"));
        assert_eq!(store.queries(), vec!["1 cup to ml", "firefox"]);
        assert!(store.record("firefox"));
        assert!(store.record("1 cup to ml"));
        let parsed: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(parsed["version"], 1);
        assert_eq!(
            parsed["history"],
            serde_json::json!(["1 cup to ml", "firefox"])
        );

        let mut capped = HistoryStore::at_path(path.clone());
        let queries: Vec<String> = (0..60).map(|index| format!("query {index}")).collect();
        assert!(capped.set_queries(&queries));
        let reloaded = HistoryStore::at_path(path.clone());
        assert_eq!(reloaded.queries().len(), HISTORY_LIMIT);
        assert_eq!(reloaded.queries()[0], "query 0");
        assert_eq!(reloaded.queries()[HISTORY_LIMIT - 1], "query 19");
        assert!(!reloaded.queries().iter().any(|entry| entry == "query 20"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn persisted_history_over_limit_reads_newest_twenty_and_record_drops_oldest() {
        let path = temp_file("history-rolloff");
        let persisted: Vec<String> = (0..25).map(|index| format!("query {index}")).collect();
        fs::write(
            &path,
            serde_json::json!({"version": 1, "history": persisted}).to_string(),
        )
        .unwrap();
        let mut store = HistoryStore::at_path(path.clone());
        let loaded = store.queries();
        assert_eq!(loaded.len(), HISTORY_LIMIT);
        assert_eq!(loaded.first().map(String::as_str), Some("query 0"));
        assert_eq!(loaded.last().map(String::as_str), Some("query 19"));

        assert!(store.record("query 20"));
        let rolled = store.queries();
        assert_eq!(rolled.len(), HISTORY_LIMIT);
        assert_eq!(rolled.first().map(String::as_str), Some("query 20"));
        assert!(!rolled.iter().any(|entry| entry == "query 19"));
        assert_eq!(rolled.last().map(String::as_str), Some("query 18"));

        assert!(store.record("query 5"));
        let deduped = store.queries();
        assert_eq!(deduped.len(), HISTORY_LIMIT);
        assert_eq!(deduped.first().map(String::as_str), Some("query 5"));
        assert_eq!(
            deduped
                .iter()
                .filter(|entry| entry.as_str() == "query 5")
                .count(),
            1
        );

        let parsed: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(parsed["history"].as_array().unwrap().len(), HISTORY_LIMIT);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn invalid_history_value_is_dropped_on_load() {
        let path = temp_file("history-invalid");
        fs::write(&path, r#"{"version":1,"history":["ok", 4]}"#).unwrap();
        let store = HistoryStore::at_path(path.clone());
        assert!(store.queries().is_empty());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
