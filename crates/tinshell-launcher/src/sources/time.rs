//! time launcher source.

use crate::types::{LauncherRow, LauncherSource};

pub struct TimeSource;

impl LauncherSource for TimeSource {
    fn name(&self) -> &'static str {
        "time"
    }

    fn query(&self, _query: &str) -> Vec<LauncherRow> {
        Vec::new()
    }
}
