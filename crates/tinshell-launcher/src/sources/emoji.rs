//! Emoji search, grid math and debug output.

use std::sync::OnceLock;

use serde_json::json;

use crate::config;
use crate::state::LauncherState;
use crate::text::{fuzzy_score, rank};
use crate::types::{EmojiEntry, LauncherRow, LauncherSource, RowAction, RowCategory};

const TABLE_JSON: &str = include_str!("../../assets/emoji.json");
const EXACT_KEYWORD_BONUS: f64 = 35_000.0;
const MIN_SCORE: f64 = 25.0;

/// Pitch of one grid row: cell min-height 34 plus 4px padding top and bottom
/// plus the grid row spacing 4.
pub const EMOJI_ROW_PITCH: f64 = 46.0;

pub fn table() -> &'static [EmojiEntry] {
    static TABLE: OnceLock<Vec<EmojiEntry>> = OnceLock::new();
    TABLE.get_or_init(|| serde_json::from_str(TABLE_JSON).expect("embedded emoji table parses"))
}

pub fn table_size() -> usize {
    table().len()
}

pub fn entry_for(glyph: &str) -> Option<&'static EmojiEntry> {
    table().iter().find(|entry| entry.glyph == glyph)
}

fn strip_colons(query: &str) -> &str {
    query.trim().trim_matches(':')
}

fn score_entry(entry: &EmojiEntry, query: &str) -> f64 {
    let name = fuzzy_score(query, &entry.name);
    let mut best = 0.0f64;
    let mut exact = 0.0f64;
    for keyword in &entry.keywords {
        if keyword == query {
            exact = EXACT_KEYWORD_BONUS;
        }
        let score = fuzzy_score(query, keyword);
        if score > best {
            best = score;
        }
    }
    name * 10.0 + best + exact
}

/// Rank the emoji table best-first, capped at `limit`.
pub fn search_entries(query: &str, limit: usize) -> Vec<EmojiEntry> {
    let q = strip_colons(query);
    if q.is_empty() {
        return Vec::new();
    }
    let table = table();
    let mut ranked = rank(table, |entry| score_entry(entry, q));
    ranked.retain(|(index, score)| *score >= MIN_SCORE && table.get(*index).is_some());
    ranked.truncate(limit.max(1));
    ranked
        .into_iter()
        .map(|(index, _)| table[index].clone())
        .collect()
}

/// Recents strip resolved to table entries, most recent first.
pub fn recent_entries(state: &LauncherState, limit: usize) -> Vec<EmojiEntry> {
    state
        .recent_glyphs(limit)
        .into_iter()
        .filter_map(|glyph| entry_for(&glyph).cloned())
        .collect()
}

/// Frecency strip resolved to table entries.
pub fn top_entries(state: &LauncherState, limit: usize, now_ms: u64) -> Vec<EmojiEntry> {
    state
        .top_glyphs(limit, now_ms)
        .into_iter()
        .filter_map(|glyph| entry_for(&glyph).cloned())
        .collect()
}

pub fn emoji_columns(store: &tinshell_config::ConfigStore) -> usize {
    config::emoji_columns(store)
}

pub fn emoji_visible_rows(store: &tinshell_config::ConfigStore) -> usize {
    config::emoji_visible_rows(store)
}

/// Visible grid height for the configured row count.
pub fn emoji_grid_height(visible_rows: usize) -> f64 {
    visible_rows.max(1) as f64 * EMOJI_ROW_PITCH
}

/// Minimal row scroll keeping the selected cell in view.
pub fn emoji_scroll_top(
    selected: usize,
    total: usize,
    columns: usize,
    visible_rows: usize,
    current_top: usize,
) -> usize {
    let cols = columns.max(1);
    let rows = total.div_ceil(cols);
    let visible_rows = visible_rows.max(1);
    let max_top = rows.saturating_sub(visible_rows);
    let row = selected / cols;
    let mut top = current_top.min(max_top);
    if row < top {
        top = row;
    } else if row > top + visible_rows - 1 {
        top = row - visible_rows + 1;
    }
    top.min(max_top)
}

/// Every matching glyph, uncapped. Empty query in emoji mode is the recents
/// strip; outside emoji mode it matches nothing.
pub fn emoji_entries_for(
    query: &str,
    emoji_mode: bool,
    state: &LauncherState,
    recents_limit: usize,
) -> Vec<EmojiEntry> {
    let q = query.trim();
    if !q.is_empty() {
        return search_entries(q, usize::MAX);
    }
    if !emoji_mode {
        return Vec::new();
    }
    recent_entries(state, recents_limit)
}

/// Label folded with the match or recent count.
pub fn emoji_label(query: &str, count: usize) -> String {
    let term = strip_colons(query);
    if term.is_empty() {
        format!(
            "Emoji - {count} recent{}",
            if count == 1 { "" } else { "s" }
        )
    } else {
        format!(
            "Emoji: {term} - {count} match{}",
            if count == 1 { "" } else { "es" }
        )
    }
}

/// Build the emoji section row when there is something to show.
pub fn emoji_row(
    query: &str,
    emoji_mode: bool,
    state: &LauncherState,
    store: &tinshell_config::ConfigStore,
) -> Option<LauncherRow> {
    if !config::bool_value(store, "sources.emoji", true) {
        return None;
    }
    let entries = emoji_entries_for(query, emoji_mode, state, config::recents_limit(store));
    if entries.is_empty() {
        return None;
    }
    let title = emoji_label(query, entries.len());
    let mut row =
        LauncherRow::new("emoji-section", title, RowCategory::Emoji).action(RowAction::Emoji);
    row.emoji_entries = entries;
    Some(row)
}

/// Settings needed by the insertion ladder.
pub fn emoji_insert_settings(
    store: &tinshell_config::ConfigStore,
) -> crate::insert::InsertSettings {
    crate::insert::InsertSettings {
        mode: crate::insert::InsertMode::parse(&config::insert_mode(store)),
        prefer_typer: crate::insert::Typer::parse(&config::insert_typer(store)),
        terminal_classes: config::terminal_classes(store),
        restore_clipboard: config::insert_restore_clipboard(store),
        delay_ms: config::insert_delay_ms(store),
        restore_delay_ms: config::insert_restore_delay_ms(store),
    }
}

/// JSON payload for `launcher emoji-debug`.
pub fn emoji_debug(
    store: &tinshell_config::ConfigStore,
    state: &LauncherState,
    now_ms: u64,
) -> String {
    let columns = emoji_columns(store);
    let visible_rows = emoji_visible_rows(store);
    let recents: Vec<String> = top_entries(state, 8, now_ms)
        .into_iter()
        .map(|entry| entry.glyph)
        .collect();
    json!({
        "table": table_size(),
        "mode": config::insert_mode(store),
        "typer": config::insert_typer(store),
        "columns": columns,
        "visibleRows": visible_rows,
        "gridHeight": emoji_grid_height(visible_rows),
        "recentsLimit": config::recents_limit(store),
        "recents": recents,
    })
    .to_string()
}

/// Emoji source adapter.
pub struct EmojiSource;

impl LauncherSource for EmojiSource {
    fn name(&self) -> &'static str {
        "emoji"
    }

    fn query(&self, query: &str, ctx: &crate::combiner::SourceContext<'_>) -> Vec<LauncherRow> {
        emoji_row(query, ctx.emoji_mode, ctx.emoji, ctx.config)
            .into_iter()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_scroll_and_label_math() {
        assert_eq!(emoji_scroll_top(9, 24, 1, 3, 0), 7);
        assert_eq!(emoji_scroll_top(1, 24, 1, 3, 0), 0);
        assert_eq!(emoji_scroll_top(23, 24, 1, 3, 0), 21);
        assert_eq!(emoji_grid_height(3), 3.0 * EMOJI_ROW_PITCH);
        assert_eq!(emoji_label("", 1), "Emoji - 1 recent");
        assert_eq!(emoji_label("", 2), "Emoji - 2 recents");
        assert_eq!(emoji_label(":emo:", 1), "Emoji: emo - 1 match");
        assert_eq!(emoji_label("emo", 43), "Emoji: emo - 43 matches");
    }

    #[test]
    fn ranking_puts_named_and_exact_keywords_first() {
        let first = |q: &str| {
            search_entries(q, 60)
                .first()
                .map(|entry| entry.glyph.clone())
        };
        assert_eq!(first("book").as_deref(), Some("📚"));
        assert_eq!(first("hello").as_deref(), Some("👋"));
        assert_eq!(first("thanks").as_deref(), Some("🙏"));
        assert_eq!(first(":cat:"), first("cat"));
        assert!(search_entries("", 10).is_empty());
        assert!(search_entries("qxzjv", 10).is_empty());
        assert!(
            !search_entries("book", 60)
                .iter()
                .any(|entry| entry.glyph == "🍾")
        );
        assert!(table_size() > 500);
    }

    #[test]
    fn empty_query_outside_emoji_mode_has_no_row() {
        let dir =
            std::env::temp_dir().join(format!("tinshell-launcher-emoji-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let state = LauncherState::at_path(dir.join("state.json"));
        assert!(emoji_entries_for("", false, &state, 16).is_empty());
    }
}
