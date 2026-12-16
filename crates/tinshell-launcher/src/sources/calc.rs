//! calc launcher source.

use crate::types::{LauncherRow, LauncherSource};

pub struct CalcSource;

impl LauncherSource for CalcSource {
    fn name(&self) -> &'static str {
        "calc"
    }

    fn query(&self, _query: &str) -> Vec<LauncherRow> {
        Vec::new()
    }
}
