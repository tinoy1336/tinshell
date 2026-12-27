//! Persisted chooser state shared across portal requests.

use serde_json::{Value, json};
use tinshell_paths::Paths;
use tinshell_state::{StateKey, StateStore};
use tinshell_ui::file_browser::ColumnWidths;

const STATE_APP: &str = "portal";

fn clean_width(width: Option<f64>) -> Option<f64> {
    width.filter(|width| width.is_finite() && *width > 0.0)
}

fn parse_widths(value: &Value) -> Option<ColumnWidths> {
    let object = value.as_object()?;
    let size = object.get("size").and_then(Value::as_f64);
    let modified = object.get("modified").and_then(Value::as_f64);
    let valid = |width: Option<f64>| width.is_none_or(|width| width.is_finite() && width > 0.0);
    (valid(size) && valid(modified)).then_some(ColumnWidths {
        size: clean_width(size),
        modified: clean_width(modified),
    })
}

/// Versioned state store wrapper for chooser column widths.
pub struct PortalState {
    store: StateStore,
}

impl PortalState {
    pub fn for_paths(paths: &Paths) -> Self {
        let keys = vec![StateKey::new("columnWidths", |value| {
            parse_widths(value).is_some()
        })];
        Self {
            store: StateStore::for_app(paths, STATE_APP, "state.json", 1, keys),
        }
    }

    pub fn column_widths(&self) -> ColumnWidths {
        self.store
            .get("columnWidths")
            .and_then(parse_widths)
            .unwrap_or_default()
    }

    pub fn set_column_widths(&mut self, widths: ColumnWidths) -> bool {
        let size = clean_width(widths.size);
        let modified = clean_width(widths.modified);
        let next = ColumnWidths { size, modified };
        if self.column_widths() == next {
            return false;
        }
        let mut map = serde_json::Map::new();
        if let Some(size) = size {
            map.insert("size".to_string(), json!(size));
        }
        if let Some(modified) = modified {
            map.insert("modified".to_string(), json!(modified));
        }
        self.store.set("columnWidths", Value::Object(map))
    }
}
