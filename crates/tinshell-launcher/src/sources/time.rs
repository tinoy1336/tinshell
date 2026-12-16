//! Time conversion source adapter.

use crate::types::{LauncherRow, LauncherSource};

/// Time source adapter.
pub struct TimeSource;

impl LauncherSource for TimeSource {
    fn name(&self) -> &'static str {
        "time"
    }

    fn query(&self, query: &str, ctx: &crate::combiner::SourceContext<'_>) -> Vec<LauncherRow> {
        if !crate::config::bool_value(ctx.config, "sources.time", true) {
            return Vec::new();
        }
        if query.trim_start().starts_with('!') {
            return Vec::new();
        }
        crate::time::time_convert_at(query.trim(), ctx.now_ms as i64)
    }
}
