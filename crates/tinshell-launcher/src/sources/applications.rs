//! applications launcher source.

use crate::types::{LauncherRow, LauncherSource};

pub struct ApplicationsSource;

impl LauncherSource for ApplicationsSource {
    fn name(&self) -> &'static str {
        "applications"
    }

    fn query(&self, _query: &str) -> Vec<LauncherRow> {
        Vec::new()
    }
}
