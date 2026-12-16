//! Query history source.

use crate::text::fuzzy_score;
use crate::types::{LauncherRow, LauncherSource, RowAction, RowCategory};

const HISTORY_LIMIT: usize = 20;

/// Rows for past queries matching the current input.
pub fn history_rows(query: &str, history: &[String]) -> Vec<LauncherRow> {
    let q = query.trim();
    if q.is_empty() {
        return Vec::new();
    }
    history
        .iter()
        .enumerate()
        .filter(|(_, entry)| fuzzy_score(q, entry) > 0.0)
        .take(HISTORY_LIMIT)
        .map(|(index, entry)| {
            LauncherRow::new(
                format!("history:{index}:{entry}"),
                entry.clone(),
                RowCategory::History,
            )
            .description("recent query")
            .icon("document-open-recent")
            .action(RowAction::SetQuery(entry.clone()))
        })
        .collect()
}

/// History source adapter.
pub struct HistorySource;

impl LauncherSource for HistorySource {
    fn name(&self) -> &'static str {
        "history"
    }

    fn query(&self, query: &str, ctx: &crate::combiner::SourceContext<'_>) -> Vec<LauncherRow> {
        history_rows(query, ctx.history)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_matches_queries_and_sets_entry_text() {
        let history = vec!["firefox".to_string(), "1 cup to ml".to_string()];
        let rows = history_rows("fire", &history);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "firefox");
        assert_eq!(rows[0].action, RowAction::SetQuery("firefox".into()));
        assert_eq!(rows[0].category, RowCategory::History);
        assert!(history_rows("", &history).is_empty());
        assert!(history_rows("zzz", &history).is_empty());
    }
}
