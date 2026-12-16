//! Keyboard layout state.

use serde_json::Value;
use tinshell_paths::Paths;
use tinshell_state::{StateKey, StateStore};

/// Active keyboard layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Standard,
    Thumbs,
}

impl Layout {
    pub fn as_str(self) -> &'static str {
        match self {
            Layout::Standard => "standard",
            Layout::Thumbs => "thumbs",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "standard" => Some(Layout::Standard),
            "thumbs" => Some(Layout::Thumbs),
            _ => None,
        }
    }

    pub fn next(self) -> Self {
        match self {
            Layout::Standard => Layout::Thumbs,
            Layout::Thumbs => Layout::Standard,
        }
    }
}

fn is_layout(value: &Value) -> bool {
    value.as_str().and_then(Layout::parse).is_some()
}

/// Persisted keyboard layout.
pub struct KeyboardState {
    pub store: StateStore,
}

impl KeyboardState {
    pub fn open(paths: &Paths) -> Self {
        Self::at_path(paths.state_file("keyboard", "state.json"))
    }

    pub fn at_path(path: impl Into<std::path::PathBuf>) -> Self {
        Self {
            store: StateStore::new(path, 1, vec![StateKey::new("layout", is_layout)]),
        }
    }

    pub fn layout(&self) -> Layout {
        self.store
            .get("layout")
            .and_then(Value::as_str)
            .and_then(Layout::parse)
            .unwrap_or(Layout::Standard)
    }

    pub fn set_layout(&mut self, layout: Layout) -> bool {
        self.store
            .set("layout", Value::from(layout.as_str().to_string()))
    }

    pub fn next_layout(&mut self) -> Layout {
        let next = self.layout().next();
        let _ = self.set_layout(next);
        next
    }
}
