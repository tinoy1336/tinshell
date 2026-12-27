//! Launcher result rows, source contract and shared data shapes.

use serde::{Deserialize, Serialize};

/// One emoji table entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmojiEntry {
    pub glyph: String,
    pub name: String,
    pub keywords: Vec<String>,
}

/// Result category. The order matches the combiner priority table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RowCategory {
    Url,
    Path,
    Bang,
    History,
    Time,
    Calc,
    App,
    Emoji,
}

impl RowCategory {
    pub fn priority(self) -> u8 {
        match self {
            Self::Url | Self::Path | Self::Bang => 0,
            Self::History => 1,
            Self::Time => 1,
            Self::Calc => 2,
            Self::App => 3,
            Self::Emoji => 4,
        }
    }
}

/// What Enter does for a row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowAction {
    /// Row does nothing and keeps the card open.
    Refuse,
    /// Display-only calculation or conversion result; activation keeps the card open unchanged.
    Preview,
    /// Copy the text and close.
    Copy(String),
    /// Open a path or URL with the desktop handler.
    Open(String),
    /// Launch a desktop entry command line.
    Launch {
        command: String,
        desktop_id: String,
        float: bool,
        prime: bool,
    },
    /// Spawn an argv without a shell.
    Spawn(Vec<String>),
    /// Rewrite the leading bang token and keep the card open.
    ApplyBang(String),
    /// Create the path if absent, then open it.
    CreateOpen { path: String, directory: bool },
    /// Put this text back in the entry and keep the card open.
    SetQuery(String),
    /// Run the query's committed Enter action directly.
    CommitQuery(String),
    /// Emoji section; handled by the grid.
    Emoji,
}

/// One row produced by a launcher source.
#[derive(Debug, Clone, PartialEq)]
pub struct LauncherRow {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    pub icon: Option<String>,
    pub category: RowCategory,
    pub preview: bool,
    pub emoji_entries: Vec<EmojiEntry>,
    pub action: RowAction,
    pub run_prime: Option<Box<RowAction>>,
    pub run_stack: Option<Box<RowAction>>,
    pub recent_rank: Option<usize>,
}

impl LauncherRow {
    pub fn new(id: impl Into<String>, title: impl Into<String>, category: RowCategory) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            description: None,
            icon: None,
            category,
            preview: false,
            emoji_entries: Vec::new(),
            action: RowAction::Refuse,
            run_prime: None,
            run_stack: None,
            recent_rank: None,
        }
    }

    pub fn description(mut self, text: impl Into<String>) -> Self {
        self.description = Some(text.into());
        self
    }

    pub fn icon(mut self, name: impl Into<String>) -> Self {
        self.icon = Some(name.into());
        self
    }

    pub fn preview(mut self) -> Self {
        self.preview = true;
        self
    }

    pub fn action(mut self, action: RowAction) -> Self {
        self.action = action;
        self
    }

    pub fn with_description(mut self, text: Option<String>) -> Self {
        self.description = text;
        self
    }

    pub fn with_icon(mut self, name: Option<String>) -> Self {
        self.icon = name;
        self
    }
}

/// Query source run by the launcher combiner.
pub trait LauncherSource {
    /// Source name used by config gates and debug output.
    fn name(&self) -> &'static str;

    /// Produce rows for `query`.
    fn query(&self, query: &str, ctx: &crate::combiner::SourceContext<'_>) -> Vec<LauncherRow>;
}
