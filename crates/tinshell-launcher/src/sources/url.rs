//! url launcher source.

use crate::types::{LauncherRow, LauncherSource};

pub struct UrlSource;

impl LauncherSource for UrlSource {
    fn name(&self) -> &'static str {
        "url"
    }

    fn query(&self, _query: &str) -> Vec<LauncherRow> {
        Vec::new()
    }
}
