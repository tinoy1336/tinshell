//! FileChooser request options.

use std::collections::BTreeMap;

use serde_json::Value;

/// Backend method a chooser dialog serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChooserMode {
    OpenFile,
    SaveFile,
    SaveFiles,
}

/// Options unpacked from the portal request dictionary.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChooserOptions {
    pub title: String,
    pub directory: bool,
    pub multiple: bool,
    pub modal: bool,
    pub suggested_name: Option<String>,
    pub current_folder: Option<String>,
    pub current_filter: Option<String>,
    pub filters: Vec<(String, Vec<String>)>,
}

impl ChooserOptions {
    /// Parse the option dictionary. Variant values are plain JSON values in
    /// the new IPC layer.
    pub fn parse(options: &BTreeMap<String, Value>) -> Self {
        Self {
            title: string_option(options, "title").unwrap_or_default(),
            directory: bool_option(options, "directory").unwrap_or(false),
            multiple: bool_option(options, "multiple").unwrap_or(false),
            modal: bool_option(options, "modal").unwrap_or(false),
            suggested_name: string_option(options, "suggested_name")
                .or_else(|| string_option(options, "suggestedName")),
            current_folder: string_option(options, "current_folder")
                .or_else(|| string_option(options, "currentFolder")),
            current_filter: string_option(options, "current_filter")
                .or_else(|| string_option(options, "currentFilter")),
            filters: Vec::new(),
        }
    }
}

fn string_option(options: &BTreeMap<String, Value>, key: &str) -> Option<String> {
    options.get(key).and_then(Value::as_str).map(str::to_string)
}

fn bool_option(options: &BTreeMap<String, Value>, key: &str) -> Option<bool> {
    options.get(key).and_then(Value::as_bool)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn options_unpack_known_flags_and_name() {
        let mut raw = BTreeMap::new();
        raw.insert("title".into(), json!("Pick a file"));
        raw.insert("directory".into(), json!(true));
        raw.insert("multiple".into(), json!(false));
        raw.insert("suggested_name".into(), json!("notes.txt"));
        let options = ChooserOptions::parse(&raw);
        assert_eq!(options.title, "Pick a file");
        assert!(options.directory);
        assert!(!options.multiple);
        assert_eq!(options.suggested_name.as_deref(), Some("notes.txt"));
    }
}
