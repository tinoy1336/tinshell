//! path launcher source.

use crate::types::{LauncherRow, LauncherSource};

pub struct PathSource;

impl LauncherSource for PathSource {
    fn name(&self) -> &'static str {
        "path"
    }

    fn query(&self, _query: &str) -> Vec<LauncherRow> {
        Vec::new()
    }
}
