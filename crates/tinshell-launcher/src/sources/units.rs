//! units launcher source.

use crate::types::{LauncherRow, LauncherSource};

pub struct UnitsSource;

impl LauncherSource for UnitsSource {
    fn name(&self) -> &'static str {
        "units"
    }

    fn query(&self, _query: &str) -> Vec<LauncherRow> {
        Vec::new()
    }
}
