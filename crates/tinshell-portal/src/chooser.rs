//! FileChooser request options and filter matching.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Component, Path};

use crate::dbus::{DbusValue, DbusValueExt};

/// Validate one output file name as a single normal path component.
pub fn validate_file_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() {
        return Err("please enter a file name");
    }
    if name.contains('/') {
        return Err("a file name cannot contain a slash");
    }
    if name == "." || name == ".." {
        return Err("a file name cannot be . or ..");
    }
    if name.chars().any(|ch| ch == '\0' || ch.is_control()) {
        return Err("a file name cannot contain control characters");
    }
    let mut components = Path::new(name).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(part)), None) if part == OsStr::new(name) => Ok(()),
        _ => Err("a file name must be a single normal path component"),
    }
}

/// Validate every output file name in a SaveFiles request.
pub fn validate_file_names(names: &[String]) -> Result<(), &'static str> {
    for name in names {
        validate_file_name(name)?;
    }
    Ok(())
}

/// Backend method a chooser dialog serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChooserMode {
    OpenFile,
    SaveFile,
    SaveFiles,
}

impl ChooserMode {
    /// True for the two save dialogs.
    pub fn is_save(self) -> bool {
        matches!(self, ChooserMode::SaveFile | ChooserMode::SaveFiles)
    }

    /// The D-Bus method name for this mode.
    pub fn method_name(self) -> &'static str {
        match self {
            ChooserMode::OpenFile => "OpenFile",
            ChooserMode::SaveFile => "SaveFile",
            ChooserMode::SaveFiles => "SaveFiles",
        }
    }
}

/// Rule kind inside a file filter: glob over the file name, or MIME type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterRuleKind {
    Glob,
    Mime,
}

/// One pattern or MIME rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterRule {
    pub kind: FilterRuleKind,
    pub pattern: String,
}

/// One named file filter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    pub name: String,
    pub rules: Vec<FilterRule>,
}

impl Filter {
    /// Folders always pass. Files match any glob or MIME rule.
    pub fn matches(&self, name: &str, is_dir: bool, mut mime: impl FnMut() -> String) -> bool {
        if is_dir {
            return true;
        }
        if self.rules.is_empty() {
            return true;
        }
        let mut guessed: Option<String> = None;
        for rule in &self.rules {
            match rule.kind {
                FilterRuleKind::Glob => {
                    if glob_matches(&rule.pattern, name) {
                        return true;
                    }
                }
                FilterRuleKind::Mime => {
                    let guessed = guessed.get_or_insert_with(&mut mime);
                    if mime_matches(&rule.pattern, guessed) {
                        return true;
                    }
                }
            }
        }
        false
    }
}

/// MIME rule matching with `type/*` wildcards.
pub fn mime_matches(pattern: &str, content_type: &str) -> bool {
    if pattern.eq_ignore_ascii_case(content_type) {
        return true;
    }
    if let Some(prefix) = pattern.strip_suffix("/*") {
        return content_type
            .to_ascii_lowercase()
            .starts_with(&prefix.to_ascii_lowercase())
            && content_type.contains('/');
    }
    false
}

/// Case-sensitive glob matching with `*`, `?` and `[...]` classes. A leading
/// `!` or `^` negates the class.
pub fn glob_matches(pattern: &str, text: &str) -> bool {
    let pat: Vec<char> = pattern.chars().collect();
    let txt: Vec<char> = text.chars().collect();
    glob_chars(&pat, &txt)
}

fn glob_chars(pat: &[char], txt: &[char]) -> bool {
    let mut p = 0;
    let mut t = 0;
    let mut star: Option<(usize, usize)> = None;
    while t < txt.len() {
        if p < pat.len() && pat[p] == '?' {
            p += 1;
            t += 1;
        } else if p < pat.len() && pat[p] == '*' {
            star = Some((p, t));
            p += 1;
        } else if p < pat.len() && pat[p] == '[' {
            if let Some((matched, next)) = match_class(pat, p, txt[t]) {
                if matched {
                    p = next;
                    t += 1;
                    continue;
                }
                if let Some((star_p, star_t)) = star {
                    star = Some((star_p, star_t + 1));
                    p = star_p + 1;
                    t = star_t + 1;
                } else {
                    return false;
                }
            } else if pat[p] == txt[t] {
                p += 1;
                t += 1;
            } else if let Some((star_p, star_t)) = star {
                star = Some((star_p, star_t + 1));
                p = star_p + 1;
                t = star_t + 1;
            } else {
                return false;
            }
        } else if p < pat.len() && pat[p] == txt[t] {
            p += 1;
            t += 1;
        } else if let Some((star_p, star_t)) = star {
            star = Some((star_p, star_t + 1));
            p = star_p + 1;
            t = star_t + 1;
        } else {
            return false;
        }
    }
    while p < pat.len() && pat[p] == '*' {
        p += 1;
    }
    p == pat.len()
}

fn match_class(pat: &[char], start: usize, ch: char) -> Option<(bool, usize)> {
    let mut index = start + 1;
    if index >= pat.len() {
        return None;
    }
    let negate = matches!(pat[index], '!' | '^');
    if negate {
        index += 1;
    }
    let mut matched = false;
    let mut first = true;
    while index < pat.len() {
        if pat[index] == ']' && !first {
            return Some((matched != negate, index + 1));
        }
        first = false;
        if index + 2 < pat.len() && pat[index + 1] == '-' && pat[index + 2] != ']' {
            let low = pat[index];
            let high = pat[index + 2];
            if low <= ch && ch <= high {
                matched = true;
            }
            index += 3;
            continue;
        }
        if pat[index] == ch {
            matched = true;
        }
        index += 1;
    }
    None
}

/// Options unpacked from the portal request dictionary.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChooserOptions {
    pub title: String,
    pub accept_label: Option<String>,
    pub modal: bool,
    pub multiple: bool,
    pub directory: bool,
    pub filters: Vec<Filter>,
    pub active_filter: Option<Filter>,
    pub current_folder: Option<String>,
    pub current_name: Option<String>,
    pub current_file: Option<String>,
    pub input_files: Vec<String>,
}

impl ChooserOptions {
    /// Parse the `a{sv}` options dictionary. Values arrive with their variant
    /// wrapper already removed. Invalid SaveFiles names reject the request.
    pub fn parse(
        mode: ChooserMode,
        options: &BTreeMap<String, DbusValue>,
    ) -> Result<Self, &'static str> {
        let filters = options
            .get("filters")
            .and_then(parse_filters)
            .unwrap_or_default();
        let active_filter = options
            .get("current_filter")
            .and_then(parse_filter_value)
            .or_else(|| {
                options
                    .get("current_filter")
                    .and_then(parse_filters)
                    .and_then(|mut list| list.drain(..).next())
            });
        let current_folder = options
            .get("current_folder")
            .and_then(option_path)
            .or_else(|| string_option(options, "current_folder"))
            .or_else(|| string_option(options, "currentFolder"));
        let current_file = options
            .get("current_file")
            .and_then(option_path)
            .or_else(|| string_option(options, "current_file"));
        let current_name = string_option(options, "current_name")
            .or_else(|| string_option(options, "currentName"))
            .or_else(|| string_option(options, "suggested_name"))
            .or_else(|| string_option(options, "suggestedName"));
        let input_files = if mode == ChooserMode::SaveFiles {
            match options.get("files").and_then(|value| value.as_array()) {
                Some(items) => {
                    let mut names = Vec::with_capacity(items.len());
                    for item in items {
                        let name =
                            bytes_to_utf8(item).ok_or("save file name is not a byte array")?;
                        validate_file_name(&name)?;
                        names.push(name);
                    }
                    names
                }
                None => Vec::new(),
            }
        } else {
            Vec::new()
        };
        Ok(Self {
            title: string_option(options, "title").unwrap_or_default(),
            accept_label: string_option(options, "accept_label"),
            modal: options
                .get("modal")
                .and_then(DbusValueExt::as_bool)
                .unwrap_or(false),
            multiple: options
                .get("multiple")
                .and_then(DbusValueExt::as_bool)
                .unwrap_or(false),
            directory: options
                .get("directory")
                .and_then(DbusValueExt::as_bool)
                .unwrap_or(false),
            filters,
            active_filter,
            current_folder,
            current_name,
            current_file,
            input_files,
        })
    }

    /// Button text with a caller mnemonic stripped.
    pub fn accept_label(&self, mode: ChooserMode) -> String {
        let fallback = if mode.is_save() { "Save" } else { "Open" };
        let raw = self.accept_label.as_deref().unwrap_or(fallback);
        raw.strip_prefix('_').unwrap_or(raw).to_string()
    }
}

fn string_option(options: &BTreeMap<String, DbusValue>, key: &str) -> Option<String> {
    options
        .get(key)
        .and_then(DbusValueExt::as_str)
        .map(str::to_string)
}

fn option_path(value: &DbusValue) -> Option<String> {
    let bytes = value.as_bytes()?;
    bytes_to_utf8_slice(&bytes)
}

fn bytes_to_utf8(value: &DbusValue) -> Option<String> {
    let bytes = value.as_bytes()?;
    bytes_to_utf8_slice(&bytes)
}

fn bytes_to_utf8_slice(bytes: &[u8]) -> Option<String> {
    let mut end = bytes.len();
    while end > 0 && bytes[end - 1] == 0 {
        end -= 1;
    }
    Some(String::from_utf8_lossy(&bytes[..end]).into_owned())
}

fn parse_filters(value: &DbusValue) -> Option<Vec<Filter>> {
    let items = value.as_array()?;
    let mut filters = Vec::new();
    for item in items {
        if let Some(filter) = parse_filter_value(item) {
            filters.push(filter);
        }
    }
    Some(filters)
}

fn parse_filter_value(value: &DbusValue) -> Option<Filter> {
    let value = value.deep_unpack();
    let fields = match value {
        DbusValue::Struct(fields) => fields,
        other => other.as_array()?,
    };
    if fields.len() < 2 {
        return None;
    }
    let name = fields[0].as_str()?.to_string();
    let rules_raw = fields[1].as_array()?;
    let mut rules = Vec::new();
    for raw in rules_raw {
        let raw = raw.deep_unpack();
        let pair = match raw {
            DbusValue::Struct(pair) => pair,
            other => other.as_array()?,
        };
        if pair.len() < 2 {
            continue;
        }
        let code = pair[0].as_u32()?;
        let pattern = pair[1].as_str()?.to_string();
        let kind = if code == 0 {
            FilterRuleKind::Glob
        } else {
            FilterRuleKind::Mime
        };
        rules.push(FilterRule { kind, pattern });
    }
    Some(Filter { name, rules })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn variant(value: DbusValue) -> DbusValue {
        value
    }

    fn str_value(text: &str) -> DbusValue {
        DbusValue::String(text.to_string())
    }

    fn bytes_value(bytes: &[u8]) -> DbusValue {
        DbusValue::Array(bytes.iter().map(|byte| DbusValue::Byte(*byte)).collect())
    }

    #[test]
    fn glob_matches_wildcards_and_classes() {
        assert!(glob_matches("*.png", "photo.png"));
        assert!(!glob_matches("*.png", "photo.PNG"));
        assert!(glob_matches("file?.txt", "file1.txt"));
        assert!(!glob_matches("file?.txt", "file10.txt"));
        assert!(glob_matches("a[0-9].txt", "a5.txt"));
        assert!(!glob_matches("a[!0-9].txt", "a5.txt"));
        assert!(glob_matches("a[!0-9].txt", "ax.txt"));
        assert!(glob_matches("*", "anything"));
        assert!(glob_matches("literal[", "literal["));
    }

    #[test]
    fn filters_keep_folders_and_match_mimes() {
        let filter = Filter {
            name: "Images".to_string(),
            rules: vec![
                FilterRule {
                    kind: FilterRuleKind::Glob,
                    pattern: "*.png".to_string(),
                },
                FilterRule {
                    kind: FilterRuleKind::Mime,
                    pattern: "image/jpeg".to_string(),
                },
            ],
        };
        assert!(filter.matches("folder", true, || "inode/directory".into()));
        assert!(filter.matches("photo.png", false, || "image/png".into()));
        assert!(filter.matches("photo.jpg", false, || "image/jpeg".into()));
        assert!(!filter.matches("notes.txt", false, || "text/plain".into()));
        let wildcard = Filter {
            name: "Images".to_string(),
            rules: vec![FilterRule {
                kind: FilterRuleKind::Mime,
                pattern: "image/*".to_string(),
            }],
        };
        assert!(wildcard.matches("x.svg", false, || "image/svg+xml".into()));
        let empty = Filter {
            name: "All".to_string(),
            rules: Vec::new(),
        };
        assert!(empty.matches("anything", false, || "text/plain".into()));
    }

    #[test]
    fn options_unpack_every_known_portal_field() {
        let mut raw = BTreeMap::new();
        raw.insert("title".to_string(), variant(str_value("Pick")));
        raw.insert("accept_label".to_string(), variant(str_value("_Choose")));
        raw.insert("directory".to_string(), variant(DbusValue::Bool(true)));
        raw.insert("multiple".to_string(), variant(DbusValue::Bool(true)));
        raw.insert("modal".to_string(), variant(DbusValue::Bool(true)));
        raw.insert(
            "current_folder".to_string(),
            variant(bytes_value(b"/tmp/plain\0")),
        );
        raw.insert("current_name".to_string(), variant(str_value("notes.txt")));
        raw.insert(
            "current_file".to_string(),
            variant(bytes_value(b"/tmp/plain/old.txt")),
        );
        let filter = DbusValue::Struct(vec![
            str_value("Images"),
            DbusValue::Array(vec![
                DbusValue::Struct(vec![DbusValue::UInt32(0), str_value("*.png")]),
                DbusValue::Struct(vec![DbusValue::UInt32(1), str_value("image/*")]),
            ]),
        ]);
        raw.insert(
            "filters".to_string(),
            variant(DbusValue::Array(vec![filter.clone()])),
        );
        raw.insert("current_filter".to_string(), variant(filter));
        raw.insert(
            "files".to_string(),
            variant(DbusValue::Array(vec![
                bytes_value(b"one.txt"),
                bytes_value(b"two.txt\0"),
            ])),
        );
        let options = ChooserOptions::parse(ChooserMode::SaveFiles, &raw).unwrap();
        assert_eq!(options.title, "Pick");
        assert_eq!(options.accept_label(ChooserMode::SaveFiles), "Choose");
        assert!(options.directory && options.multiple && options.modal);
        assert_eq!(options.current_folder.as_deref(), Some("/tmp/plain"));
        assert_eq!(options.current_name.as_deref(), Some("notes.txt"));
        assert_eq!(options.current_file.as_deref(), Some("/tmp/plain/old.txt"));
        assert_eq!(options.filters.len(), 1);
        assert_eq!(options.filters[0].rules.len(), 2);
        assert_eq!(
            options
                .active_filter
                .as_ref()
                .map(|filter| filter.name.as_str()),
            Some("Images")
        );
        assert_eq!(options.input_files, vec!["one.txt", "two.txt"]);
        assert_eq!(options.accept_label(ChooserMode::OpenFile), "Choose");
        assert_eq!(
            ChooserOptions::default().accept_label(ChooserMode::SaveFile),
            "Save"
        );
        assert_eq!(
            ChooserOptions::default().accept_label(ChooserMode::OpenFile),
            "Open"
        );
    }

    #[test]
    fn save_files_options_reject_non_normal_names() {
        for bad in [
            &b""[..],
            b".",
            b"..",
            b"folder/file.txt",
            b"../escape.txt",
            b"nul\0name",
            b"line\nbreak",
        ] {
            assert!(validate_file_name(&String::from_utf8_lossy(bad)).is_err());
            let mut raw = BTreeMap::new();
            raw.insert(
                "files".to_string(),
                variant(DbusValue::Array(vec![bytes_value(bad)])),
            );
            assert!(
                ChooserOptions::parse(ChooserMode::SaveFiles, &raw).is_err(),
                "accepted {:?}",
                String::from_utf8_lossy(bad)
            );
        }
        for good in ["notes.txt", "a b.png", "...", ".hidden"] {
            assert!(validate_file_name(good).is_ok(), "rejected {good:?}");
        }
    }
}
