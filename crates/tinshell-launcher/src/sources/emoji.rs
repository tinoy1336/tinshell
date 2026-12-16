//! emoji launcher source.

use crate::types::{LauncherRow, LauncherSource};

pub struct EmojiSource;

impl LauncherSource for EmojiSource {
    fn name(&self) -> &'static str {
        "emoji"
    }

    fn query(&self, _query: &str) -> Vec<LauncherRow> {
        Vec::new()
    }
}
