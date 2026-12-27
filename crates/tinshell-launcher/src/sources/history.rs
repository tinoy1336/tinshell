//! Query history source.

use std::collections::HashSet;

use crate::sources::applications::AppIndex;
use crate::text::fuzzy_score;
use crate::types::{LauncherRow, LauncherSource, RowAction, RowCategory};

const HISTORY_LIMIT: usize = 20;
const RECENT_ON_EMPTY_LIMIT: usize = 5;

/// Rows for past queries matching the current input. An empty query shows the
/// most recent five lookups. App queries resolve to the app's normal result
/// row so activation launches it; other queries commit directly when their
/// query has an executable result.
/// Entries echoing the current query and duplicate entries are dropped.
pub fn history_rows(query: &str, history: &[String], apps: &AppIndex) -> Vec<LauncherRow> {
    let q = query.trim();
    let limit = if q.is_empty() {
        RECENT_ON_EMPTY_LIMIT
    } else {
        HISTORY_LIMIT
    };
    let mut seen = HashSet::new();
    let mut rows: Vec<LauncherRow> = Vec::new();
    for (index, entry) in history.iter().enumerate() {
        let trimmed = entry.trim();
        if trimmed.is_empty() || !seen.insert(trimmed.to_string()) {
            continue;
        }
        if !q.is_empty() && (trimmed.eq_ignore_ascii_case(q) || fuzzy_score(q, trimmed) <= 0.0) {
            continue;
        }
        let mut row = if let Some(row) = apps.search(trimmed).into_iter().next() {
            row
        } else {
            LauncherRow::new(
                format!("history:{index}:{trimmed}"),
                trimmed.to_string(),
                RowCategory::History,
            )
            .description("recent query")
            .icon("document-open-recent")
            .action(RowAction::CommitQuery(trimmed.to_string()))
        };
        if rows.iter().any(|existing| existing.id == row.id) {
            continue;
        }
        row.recent_rank = Some(rows.len());
        rows.push(row);
        if rows.len() == limit {
            break;
        }
    }
    rows
}

/// History source adapter.
pub struct HistorySource;

impl LauncherSource for HistorySource {
    fn name(&self) -> &'static str {
        "history"
    }

    fn query(&self, query: &str, ctx: &crate::combiner::SourceContext<'_>) -> Vec<LauncherRow> {
        history_rows(query, ctx.history, ctx.apps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_matches_queries_and_sets_entry_text() {
        let history = vec!["firefox".to_string(), "1 cup to ml".to_string()];
        let apps = AppIndex::default();
        let rows = history_rows("fire", &history, &apps);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "firefox");
        assert_eq!(rows[0].action, RowAction::CommitQuery("firefox".into()));
        assert_eq!(rows[0].category, RowCategory::History);
        assert_eq!(history_rows("", &history, &apps).len(), 2);
        assert!(history_rows("zzz", &history, &apps).is_empty());
        assert!(history_rows("", &[], &apps).is_empty());
    }

    #[test]
    fn empty_query_shows_most_recent_five_unique_lookups() {
        let apps = AppIndex::default();
        let history = vec![
            "one".to_string(),
            "two".to_string(),
            "two".to_string(),
            "three".to_string(),
            "four".to_string(),
            "five".to_string(),
            "six".to_string(),
        ];
        let rows = history_rows("  ", &history, &apps);
        assert_eq!(rows.len(), 5);
        let titles: Vec<&str> = rows.iter().map(|row| row.title.as_str()).collect();
        assert_eq!(titles, vec!["one", "two", "three", "four", "five"]);
        assert!(
            rows.iter()
                .all(|row| row.action == RowAction::CommitQuery(row.title.clone()))
        );
    }

    #[test]
    fn history_dedupes_entries_and_suppresses_exact_query_echo() {
        let apps = AppIndex::default();
        let history = vec![
            "firefox".to_string(),
            "other".to_string(),
            "firefox".to_string(),
        ];
        let rows = history_rows("fire", &history, &apps);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "firefox");
        assert!(history_rows("firefox", &history, &apps).is_empty());
    }

    #[test]
    fn history_app_query_resolves_to_the_app_row() {
        let fixture = crate::combiner::test_support::Fixture::new("history-app");
        std::fs::write(
            fixture.dir.join("apps/annotate.desktop"),
            "[Desktop Entry]\nType=Application\nName=Annotate\nComment=Annotate screenshots\nIcon=annotate\nExec=annotate\n",
        )
        .unwrap();
        let apps = AppIndex::from_dir(&fixture.dir.join("apps"));
        let history = vec!["annotate".to_string()];
        let rows = history_rows("ann", &history, &apps);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "app:annotate.desktop");
        assert_eq!(rows[0].title, "Annotate");
        assert_eq!(rows[0].category, RowCategory::App);
        assert_eq!(rows[0].icon.as_deref(), Some("annotate"));
        assert!(matches!(rows[0].action, RowAction::Launch { .. }));
        assert!(history_rows("annotate", &history, &apps).is_empty());
        let recent = history_rows("", &history, &apps);
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].id, "app:annotate.desktop");
    }
}
