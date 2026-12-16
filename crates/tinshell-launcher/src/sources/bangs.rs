//! bangs launcher source.

use crate::types::{LauncherRow, LauncherSource};

pub struct BangsSource;

impl LauncherSource for BangsSource {
    fn name(&self) -> &'static str {
        "bangs"
    }

    fn query(&self, _query: &str) -> Vec<LauncherRow> {
        Vec::new()
    }
}
