//! Launcher source contract and result row.

/// One row produced by a launcher source.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LauncherRow {
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub glyph: Option<String>,
}

impl LauncherRow {
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            subtitle: None,
            glyph: None,
        }
    }
}

/// Query source run by the launcher combiner.
pub trait LauncherSource {
    /// Source name used by config gates and debug output.
    fn name(&self) -> &'static str;

    /// Produce rows for `query`.
    fn query(&self, query: &str) -> Vec<LauncherRow>;
}
