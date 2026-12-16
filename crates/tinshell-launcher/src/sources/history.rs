//! history launcher source.

use crate::types::{LauncherRow, LauncherSource};

pub struct HistorySource;

impl LauncherSource for HistorySource {
    fn name(&self) -> &'static str {
        "history"
    }

    fn query(&self, _query: &str) -> Vec<LauncherRow> {
        Vec::new()
    }
}
