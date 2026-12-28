//! Desktop entry index and application search.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::exec_fields::{ExecFields, expand_exec};
use crate::text::{fuzzy_score, rank};
use crate::text_tools::percent_encode;
use crate::types::{LauncherRow, LauncherSource, RowAction, RowCategory};

const APP_LIMIT: usize = 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppEntry {
    pub desktop_id: String,
    pub desktop_path: PathBuf,
    pub name: String,
    pub display: String,
    pub description: String,
    pub keywords: String,
    pub generic: String,
    pub mime_type: String,
    pub icon_name: Option<String>,
    pub exec: String,
    pub terminal: bool,
}

/// Indexed visible desktop entries and their configured default handlers.
#[derive(Debug, Clone, Default)]
pub struct AppIndex {
    pub entries: Vec<AppEntry>,
    pub defaults: HashMap<String, Vec<String>>,
}

fn parse_bool(value: &str) -> bool {
    value.trim().eq_ignore_ascii_case("true")
}

fn data_dirs() -> Vec<PathBuf> {
    match std::env::var("XDG_DATA_DIRS") {
        Ok(extra) if !extra.is_empty() => extra
            .split(':')
            .filter(|part| !part.is_empty())
            .map(PathBuf::from)
            .collect(),
        _ => vec![
            PathBuf::from("/usr/local/share"),
            PathBuf::from("/usr/share"),
        ],
    }
}

fn config_dirs() -> Vec<PathBuf> {
    match std::env::var("XDG_CONFIG_DIRS") {
        Ok(extra) if !extra.is_empty() => extra
            .split(':')
            .filter(|part| !part.is_empty())
            .map(PathBuf::from)
            .collect(),
        _ => vec![PathBuf::from("/etc/xdg")],
    }
}

fn desktop_dirs(paths: &tinshell_paths::Paths) -> Vec<PathBuf> {
    let mut dirs = vec![paths.data_home.join("applications")];
    for dir in data_dirs() {
        dirs.push(dir.join("applications"));
    }
    dirs
}

fn mimeapps_names(desktops: &[String]) -> Vec<String> {
    let mut names: Vec<String> = desktops
        .iter()
        .map(|desktop| format!("{}-mimeapps.list", desktop.to_lowercase()))
        .collect();
    names.push("mimeapps.list".to_string());
    names
}

fn mimeapps_paths(paths: &tinshell_paths::Paths, desktops: &[String]) -> Vec<PathBuf> {
    let names = mimeapps_names(desktops);
    let mut files = Vec::new();
    for dir in std::iter::once(paths.config_home.clone()).chain(config_dirs()) {
        for name in &names {
            files.push(dir.join(name));
        }
    }
    let applications = std::iter::once(paths.data_home.join("applications"))
        .chain(data_dirs().into_iter().map(|dir| dir.join("applications")));
    for dir in applications {
        for name in &names {
            files.push(dir.join(name));
        }
    }
    files
}

fn parse_mimeapps_into(text: &str, defaults: &mut HashMap<String, Vec<String>>) {
    let mut in_defaults = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_defaults = trimmed == "[Default Applications]";
            continue;
        }
        if !in_defaults || trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((mime, handlers)) = trimmed.split_once('=') else {
            continue;
        };
        let mime = mime.trim();
        if mime.is_empty() {
            continue;
        }
        let candidates = defaults.entry(mime.to_string()).or_default();
        for handler in handlers.split(';') {
            let handler = handler.trim();
            if !handler.is_empty() && !candidates.iter().any(|item| item == handler) {
                candidates.push(handler.to_string());
            }
        }
    }
}

fn load_default_handlers(
    paths: &tinshell_paths::Paths,
    desktops: &[String],
) -> HashMap<String, Vec<String>> {
    let mut defaults = HashMap::new();
    for file in mimeapps_paths(paths, desktops) {
        if let Ok(text) = fs::read_to_string(file) {
            parse_mimeapps_into(&text, &mut defaults);
        }
    }
    defaults
}

fn parse_desktop_values(text: &str) -> HashMap<String, String> {
    let mut in_entry = false;
    let mut values: HashMap<String, String> = HashMap::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_entry = trimmed == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((key, value)) = trimmed.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.contains('[') {
            continue;
        }
        values.insert(key.to_string(), value.trim().to_string());
    }
    values
}

fn desktop_entry_visible(values: &HashMap<String, String>, desktops: &[String]) -> bool {
    if values.get("Type").is_some_and(|kind| kind != "Application") {
        return false;
    }
    if values
        .get("NoDisplay")
        .is_some_and(|value| parse_bool(value))
        || values.get("Hidden").is_some_and(|value| parse_bool(value))
    {
        return false;
    }
    if let Some(only) = values.get("OnlyShowIn") {
        let listed: Vec<&str> = only.split(';').filter(|item| !item.is_empty()).collect();
        if !listed.is_empty() && !listed.iter().any(|item| desktops.iter().any(|d| d == item)) {
            return false;
        }
    }
    if let Some(not) = values.get("NotShowIn") {
        let listed: Vec<&str> = not.split(';').filter(|item| !item.is_empty()).collect();
        if listed.iter().any(|item| desktops.iter().any(|d| d == item)) {
            return false;
        }
    }
    true
}

fn parse_desktop_file(path: &Path, desktop_id: &str, desktops: &[String]) -> Option<AppEntry> {
    let text = fs::read_to_string(path).ok()?;
    let values = parse_desktop_values(&text);
    if !desktop_entry_visible(&values, desktops) {
        return None;
    }
    let name = values.get("Name").cloned().unwrap_or_default();
    if name.is_empty() {
        return None;
    }
    let display = values.get("Name").cloned().unwrap_or_else(|| name.clone());
    let icon_name = values
        .get("Icon")
        .cloned()
        .filter(|icon| !icon.is_empty() && !icon.starts_with('/'));
    Some(AppEntry {
        desktop_id: desktop_id.to_string(),
        desktop_path: path.to_path_buf(),
        name,
        display,
        description: values.get("Comment").cloned().unwrap_or_default(),
        keywords: values.get("Keywords").cloned().unwrap_or_default(),
        generic: values.get("GenericName").cloned().unwrap_or_default(),
        mime_type: values.get("MimeType").cloned().unwrap_or_default(),
        icon_name,
        exec: values.get("Exec").cloned().unwrap_or_default(),
        terminal: values
            .get("Terminal")
            .is_some_and(|value| parse_bool(value)),
    })
}

fn walk_desktop_dir(dir: &Path, prefix: &str, out: &mut Vec<(PathBuf, String)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut items: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    items.sort();
    for path in items {
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if path.is_dir() {
            walk_desktop_dir(&path, &format!("{prefix}{name}-"), out);
        } else if name.ends_with(".desktop") {
            let id = format!("{prefix}{name}");
            out.push((path, id));
        }
    }
}

impl AppIndex {
    /// Index desktop entries from the resolved data directories.
    pub fn load(paths: &tinshell_paths::Paths) -> Self {
        let desktops: Vec<String> = std::env::var("XDG_CURRENT_DESKTOP")
            .unwrap_or_else(|_| "Hyprland".to_string())
            .split(':')
            .filter(|part| !part.is_empty())
            .map(str::to_string)
            .collect();
        let mut files = Vec::new();
        for dir in desktop_dirs(paths) {
            walk_desktop_dir(&dir, "", &mut files);
        }
        let mut seen = std::collections::BTreeSet::new();
        let entries = files
            .into_iter()
            .filter(|(_, id)| seen.insert(id.clone()))
            .filter_map(|(path, id)| parse_desktop_file(&path, &id, &desktops))
            .collect();
        let defaults = load_default_handlers(paths, &desktops);
        Self { entries, defaults }
    }

    /// Index `.desktop` files under one directory, for isolated fixtures.
    pub fn from_dir(dir: &Path) -> Self {
        Self::from_dir_with_mimeapps(dir, &[])
    }

    /// Index isolated desktop fixtures and explicit mimeapps files.
    pub fn from_dir_with_mimeapps(dir: &Path, mimeapps: &[PathBuf]) -> Self {
        let desktops = vec!["Hyprland".to_string(), "GNOME".to_string()];
        let mut files = Vec::new();
        walk_desktop_dir(dir, "", &mut files);
        let entries = files
            .into_iter()
            .filter_map(|(path, id)| parse_desktop_file(&path, &id, &desktops))
            .collect();
        let mut defaults = HashMap::new();
        for file in mimeapps {
            if let Ok(text) = fs::read_to_string(file) {
                parse_mimeapps_into(&text, &mut defaults);
            }
        }
        Self { entries, defaults }
    }

    pub fn find(&self, desktop_id: &str) -> Option<&AppEntry> {
        self.entries
            .iter()
            .find(|entry| entry.desktop_id == desktop_id)
    }

    pub fn handler_for_mime(&self, mime: &str) -> Option<&AppEntry> {
        if let Some(candidates) = self.defaults.get(mime) {
            for desktop_id in candidates {
                if let Some(entry) = self.find(desktop_id) {
                    return Some(entry);
                }
            }
        }
        self.entries.iter().find(|entry| {
            entry
                .mime_type
                .split(';')
                .any(|candidate| candidate.trim() == mime)
        })
    }

    pub fn handler_for_scheme(&self, scheme: &str) -> Option<&AppEntry> {
        let needle = format!("x-scheme-handler/{scheme}");
        self.handler_for_mime(&needle)
    }
}

/// Shell parse one Exec command line into argv.
pub fn exec_argv(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in raw.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && quote != Some('\'') {
            escaped = true;
            continue;
        }
        if let Some(active) = quote {
            if ch == active {
                quote = None;
            } else {
                current.push(ch);
            }
            continue;
        }
        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            continue;
        }
        if ch.is_whitespace() {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
            continue;
        }
        current.push(ch);
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

fn file_uri(path: &str) -> String {
    let mut out = String::from("file://");
    for (index, ch) in path.chars().enumerate() {
        if ch == '/' {
            out.push('/');
        } else {
            let _ = index;
            let mut buffer = [0u8; 4];
            let encoded = ch.encode_utf8(&mut buffer);
            out.push_str(&percent_encode(encoded));
        }
    }
    out
}

pub fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Command line for an entry, or null when it declares no Exec.
pub fn command_for(entry: &AppEntry, file: Option<&str>) -> Option<String> {
    if entry.exec.trim().is_empty() {
        return None;
    }
    let argv = exec_argv(&entry.exec);
    let uri = file.map(file_uri);
    let fields = ExecFields {
        files: file.map(|path| vec![path.to_string()]).unwrap_or_default(),
        urls: uri.into_iter().collect(),
        name: Some(entry.name.clone()),
        icon_name: entry.icon_name.clone(),
        desktop_path: Some(entry.desktop_path.to_string_lossy().into_owned()),
    };
    let expanded = expand_exec(&argv, &fields);
    if expanded.is_empty() {
        return None;
    }
    Some(
        expanded
            .iter()
            .map(|arg| shell_quote(arg))
            .collect::<Vec<_>>()
            .join(" "),
    )
}

pub fn supports_files(entry: &AppEntry) -> bool {
    entry
        .exec
        .split_whitespace()
        .any(|token| token == "%f" || token == "%F" || token.contains("%f") || token.contains("%F"))
}

/// Shell apps that have file-specific suggestion rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShellFileApp {
    Annotate,
    Files,
    Media,
    Notes,
}

impl ShellFileApp {
    fn for_entry(entry: &AppEntry) -> Option<Self> {
        let id = entry.desktop_id.as_str();
        if id.ends_with("tinshell-annotate.desktop") {
            return Some(Self::Annotate);
        }
        if id.ends_with("tinshell-files.desktop") {
            return Some(Self::Files);
        }
        if id.ends_with("tinshell-media.desktop") {
            return Some(Self::Media);
        }
        if id.ends_with("tinshell-notes.desktop") {
            return Some(Self::Notes);
        }
        match entry.name.trim().to_ascii_lowercase().as_str() {
            "tinshell annotate" => Some(Self::Annotate),
            "tinshell files" => Some(Self::Files),
            "tinshell media" => Some(Self::Media),
            "tinshell notes" => Some(Self::Notes),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Annotate => "tinshell annotate",
            Self::Files => "tinshell files",
            Self::Media => "tinshell media",
            Self::Notes => "tinshell notes",
        }
    }

    fn handles(self, mime: &str) -> bool {
        match self {
            Self::Annotate => is_annotatable_image(mime),
            Self::Files => mime == "inode/directory",
            Self::Media => is_media_mime(mime),
            Self::Notes => is_note_mime(mime),
        }
    }
}

/// Display label for a desktop entry, keeping the tinshell brand lowercase.
pub fn display_name(entry: &AppEntry) -> String {
    if let Some(app) = ShellFileApp::for_entry(entry) {
        return app.label().to_string();
    }
    if entry.display.is_empty() {
        entry.name.clone()
    } else {
        entry.display.clone()
    }
}

fn entry_declares_mime(entry: &AppEntry, mime: &str) -> bool {
    entry
        .mime_type
        .split(';')
        .any(|candidate| candidate.trim() == mime)
}

fn is_note_mime(mime: &str) -> bool {
    matches!(mime, "text/markdown" | "text/x-markdown" | "text/plain")
}

fn is_annotatable_image(mime: &str) -> bool {
    matches!(
        mime,
        "image/png"
            | "image/jpeg"
            | "image/jpg"
            | "image/gif"
            | "image/webp"
            | "image/bmp"
            | "image/tiff"
            | "image/x-icon"
            | "image/vnd.microsoft.icon"
    )
}

fn is_media_mime(mime: &str) -> bool {
    mime.starts_with("image/")
        || mime.starts_with("audio/")
        || mime.starts_with("video/")
        || matches!(
            mime,
            "application/ogg" | "application/x-ogg" | "application/x-matroska"
        )
}

/// Whether an app genuinely handles this file's content type.
fn entry_handles_file(entry: &AppEntry, mime: &str) -> bool {
    if let Some(app) = ShellFileApp::for_entry(entry) {
        return app.handles(mime) || entry_declares_mime(entry, mime);
    }
    entry_declares_mime(entry, mime)
}

/// Rows for applications that accept a file, relevance sorted.
pub fn file_rows(index: &AppIndex, path: &str, content_type: Option<&str>) -> Vec<LauncherRow> {
    let Some(content_type) = content_type else {
        return Vec::new();
    };
    let default_handler = index
        .handler_for_mime(content_type)
        .map(|entry| entry.desktop_id.as_str());
    let relevance = |entry: &AppEntry| -> u8 {
        if entry_declares_mime(entry, content_type) {
            0
        } else {
            1
        }
    };
    let mut entries: Vec<&AppEntry> = index
        .entries
        .iter()
        .filter(|entry| supports_files(entry))
        .filter(|entry| entry_handles_file(entry, content_type))
        .filter(|entry| default_handler != Some(entry.desktop_id.as_str()))
        .collect();
    entries.sort_by_key(|entry| relevance(entry));
    entries
        .into_iter()
        .filter_map(|entry| {
            let command = command_for(entry, Some(path))?;
            let basename = Path::new(path)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string());
            let icon = entry
                .icon_name
                .clone()
                .unwrap_or_else(|| "application-x-executable".to_string());
            let mut row = LauncherRow::new(
                format!("file:{}:{}", entry.desktop_id, path),
                format!("Open with {}", display_name(entry)),
                RowCategory::App,
            )
            .description(basename)
            .icon(icon)
            .action(RowAction::Launch {
                command: command.clone(),
                desktop_id: entry.desktop_id.clone(),
                float: false,
                prime: false,
            });
            row.run_prime = Some(Box::new(RowAction::Launch {
                command,
                desktop_id: entry.desktop_id.clone(),
                float: false,
                prime: true,
            }));
            let stack_command = command_for(entry, Some(path))?;
            row.run_stack = Some(Box::new(RowAction::Launch {
                command: stack_command,
                desktop_id: entry.desktop_id.clone(),
                float: true,
                prime: false,
            }));
            Some(row)
        })
        .collect()
}

fn score_entry(entry: &AppEntry, query: &str) -> f64 {
    let name = fuzzy_score(query, &entry.name);
    let display = fuzzy_score(query, &entry.display);
    let keywords = fuzzy_score(query, &entry.keywords);
    let generic = fuzzy_score(query, &entry.generic);
    let description = fuzzy_score(query, &entry.description);
    name.max(display) * 10.0 + keywords + generic + description
}

impl AppIndex {
    /// Search visible entries, best-first, limited to 60 rows.
    pub fn search(&self, input: &str) -> Vec<LauncherRow> {
        let q = input.trim();
        if q.is_empty() {
            return Vec::new();
        }
        let ranked = rank(&self.entries, |entry| score_entry(entry, q));
        ranked
            .into_iter()
            .take(APP_LIMIT)
            .filter_map(|(index, _)| self.entry_row(&self.entries[index]))
            .collect()
    }

    fn entry_row(&self, entry: &AppEntry) -> Option<LauncherRow> {
        let command = command_for(entry, None)?;
        let icon = entry
            .icon_name
            .clone()
            .unwrap_or_else(|| "application-x-executable".to_string());
        let title = display_name(entry);
        let mut row =
            LauncherRow::new(format!("app:{}", entry.desktop_id), title, RowCategory::App)
                .with_description(
                    (!entry.description.is_empty()).then(|| entry.description.clone()),
                )
                .icon(icon)
                .action(RowAction::Launch {
                    command: command.clone(),
                    desktop_id: entry.desktop_id.clone(),
                    float: false,
                    prime: false,
                });
        row.run_prime = Some(Box::new(RowAction::Launch {
            command: command.clone(),
            desktop_id: entry.desktop_id.clone(),
            float: false,
            prime: true,
        }));
        row.run_stack = Some(Box::new(RowAction::Launch {
            command,
            desktop_id: entry.desktop_id.clone(),
            float: true,
            prime: false,
        }));
        Some(row)
    }
}

/// Applications source adapter.
pub struct ApplicationsSource;

impl LauncherSource for ApplicationsSource {
    fn name(&self) -> &'static str {
        "applications"
    }

    fn query(&self, query: &str, ctx: &crate::combiner::SourceContext<'_>) -> Vec<LauncherRow> {
        if !crate::config::bool_value(ctx.config, "sources.applications", true) {
            return Vec::new();
        }
        ctx.apps.search(query)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn fixture_dir() -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("tinshell-launcher-apps-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("applications")).unwrap();
        fs::write(
            dir.join("applications/firefox.desktop"),
            "[Desktop Entry]\nType=Application\nName=Firefox\nGenericName=Web Browser\nComment=Browse the web\nKeywords=internet;web;\nIcon=firefox\nMimeType=text/html;x-scheme-handler/https;\nExec=firefox %f %u\n",
        )
        .unwrap();
        fs::write(
            dir.join("applications/editor.desktop"),
            "[Desktop Entry]\nType=Application\nName=Text Editor\nComment=Edit text files\nExec=/usr/bin/editor --new-window %F\nMimeType=text/plain;\n",
        )
        .unwrap();
        fs::write(
            dir.join("applications/hidden.desktop"),
            "[Desktop Entry]\nType=Application\nName=Hidden App\nNoDisplay=true\nExec=hidden\n",
        )
        .unwrap();
        dir.join("applications")
    }

    #[test]
    fn index_filters_hidden_and_indexes_fields() {
        let dir = fixture_dir();
        let index = AppIndex::from_dir(&dir);
        assert_eq!(index.entries.len(), 2);
        let firefox = index.find("firefox.desktop").unwrap();
        assert_eq!(firefox.display, "Firefox");
        assert_eq!(firefox.description, "Browse the web");
        assert_eq!(firefox.icon_name.as_deref(), Some("firefox"));
        assert!(supports_files(firefox));
        let _ = fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn search_ranks_name_over_description_and_caps() {
        let dir = fixture_dir();
        let index = AppIndex::from_dir(&dir);
        let rows = index.search("fire");
        assert_eq!(rows[0].title, "Firefox");
        assert_eq!(rows[0].category, RowCategory::App);
        assert!(matches!(rows[0].action, RowAction::Launch { .. }));
        assert!(rows[0].run_prime.is_some());
        assert!(rows[0].run_stack.is_some());
        assert!(index.search("   ").is_empty());
        assert!(index.search("nope").is_empty());
        let editor = index.search("edit");
        assert!(!editor.is_empty());
        let _ = fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn exec_fields_expand_in_launch_command() {
        let dir = fixture_dir();
        let index = AppIndex::from_dir(&dir);
        let editor = index.find("editor.desktop").unwrap();
        let command = command_for(editor, Some("/tmp/a b.txt")).unwrap();
        assert!(command.contains("'/usr/bin/editor'"));
        assert!(command.contains("'--new-window'"));
        assert!(command.contains("'/tmp/a b.txt'"));
        let no_file = command_for(editor, None).unwrap();
        assert!(!no_file.contains("a b"));
        let rows = file_rows(&index, "/tmp/a b.txt", Some("text/plain"));
        assert!(rows.is_empty());
        let _ = fs::remove_dir_all(dir.parent().unwrap());
    }

    fn shell_file_fixture() -> (PathBuf, PathBuf) {
        let apps = fixture_dir();
        fs::write(
            apps.join("markdown-editor.desktop"),
            "[Desktop Entry]\nType=Application\nName=Markdown Editor\nExec=markdown-editor %f\nMimeType=text/markdown;\n",
        )
        .unwrap();
        fs::write(
            apps.join("other.desktop"),
            "[Desktop Entry]\nType=Application\nName=Text Viewer\nExec=text-viewer %f\nMimeType=text/plain;\n",
        )
        .unwrap();
        fs::write(
            apps.join("player.desktop"),
            "[Desktop Entry]\nType=Application\nName=Other Player\nExec=other-player %f\nMimeType=audio/mpeg;\n",
        )
        .unwrap();
        fs::write(
            apps.join("nautilus.desktop"),
            "[Desktop Entry]\nType=Application\nName=Other Files\nExec=nautilus %f\nMimeType=inode/directory;\n",
        )
        .unwrap();
        fs::write(
            apps.join("tinshell-annotate.desktop"),
            "[Desktop Entry]\nType=Application\nName=tinshell Annotate\nExec=/repo/scripts/ensure-annotate-open.sh %f\n",
        )
        .unwrap();
        fs::write(
            apps.join("tinshell-files.desktop"),
            "[Desktop Entry]\nType=Application\nName=tinshell Files\nExec=/repo/scripts/ensure-files-open.sh %f\nMimeType=inode/directory;\n",
        )
        .unwrap();
        fs::write(
            apps.join("tinshell-media.desktop"),
            "[Desktop Entry]\nType=Application\nName=tinshell Media\nExec=/repo/scripts/ensure-media-open.sh --new %f\nMimeType=image/png;audio/mpeg;video/mp4;\n",
        )
        .unwrap();
        fs::write(
            apps.join("tinshell-notes.desktop"),
            "[Desktop Entry]\nType=Application\nName=tinshell Notes\nExec=/repo/scripts/ensure-notes-open.sh %f\nMimeType=text/markdown;\n",
        )
        .unwrap();
        let mimeapps = apps.parent().unwrap().join("mimeapps.list");
        fs::write(
            &mimeapps,
            "[Default Applications]\ntext/html=firefox.desktop\ntext/plain=editor.desktop\ntext/markdown=markdown-editor.desktop\nimage/png=tinshell-media.desktop\naudio/mpeg=player.desktop\ninode/directory=nautilus.desktop\n",
        )
        .unwrap();
        (apps, mimeapps)
    }

    fn file_row_titles(index: &AppIndex, path: &str, content_type: Option<&str>) -> Vec<String> {
        file_rows(index, path, content_type)
            .into_iter()
            .map(|row| row.title)
            .collect()
    }

    #[test]
    fn file_rows_offer_only_apps_compatible_with_content_type() {
        let (apps, mimeapps) = shell_file_fixture();
        let index = AppIndex::from_dir_with_mimeapps(&apps, std::slice::from_ref(&mimeapps));
        assert!(file_row_titles(&index, "/tmp/page.html", Some("text/html")).is_empty());
        assert_eq!(
            file_row_titles(&index, "/tmp/note.md", Some("text/markdown")),
            vec!["Open with tinshell notes"]
        );
        assert_eq!(
            file_row_titles(&index, "/tmp/note.txt", Some("text/plain")),
            vec!["Open with Text Viewer", "Open with tinshell notes"]
        );
        assert_eq!(
            file_row_titles(&index, "/tmp/shot.png", Some("image/png")),
            vec!["Open with tinshell annotate"]
        );
        assert_eq!(
            file_row_titles(&index, "/tmp/song.mp3", Some("audio/mpeg")),
            vec!["Open with tinshell media"]
        );
        assert_eq!(
            file_row_titles(&index, "/tmp/folder", Some("inode/directory")),
            vec!["Open with tinshell files"]
        );
        assert!(
            file_row_titles(&index, "/tmp/blob.bin", Some("application/octet-stream")).is_empty()
        );
        assert!(file_row_titles(&index, "/tmp/plain", None).is_empty());

        fs::write(
            &mimeapps,
            "[Default Applications]\nimage/png=tinshell-media.desktop\ninode/directory=tinshell-files.desktop\n",
        )
        .unwrap();
        let index = AppIndex::from_dir_with_mimeapps(&apps, &[mimeapps]);
        assert_eq!(
            file_row_titles(&index, "/tmp/folder", Some("inode/directory")),
            vec!["Open with Other Files"]
        );
        assert_eq!(
            file_row_titles(&index, "/tmp/shot.png", Some("image/png")),
            vec!["Open with tinshell annotate"]
        );
        let _ = fs::remove_dir_all(apps.parent().unwrap());
    }

    #[test]
    fn annotate_desktop_entry_keeps_its_script_when_exec_has_no_file() {
        let dir = fixture_dir();
        fs::write(
            dir.join("annotate.desktop"),
            "[Desktop Entry]\nType=Application\nName=tinshell Annotate\nExec=/repo/scripts/ensure-annotate-open.sh %f\n",
        )
        .unwrap();
        let index = AppIndex::from_dir(&dir);
        let rows = index.search("annotate");
        let Some(RowAction::Launch {
            command,
            desktop_id,
            float: false,
            prime: false,
        }) = rows.first().map(|row| &row.action)
        else {
            panic!("annotate entry did not produce a Launch action");
        };
        assert_eq!(desktop_id, "annotate.desktop");
        assert_eq!(command, "'/repo/scripts/ensure-annotate-open.sh'");
        assert_eq!(rows[0].title, "tinshell annotate");
        let _ = fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn scheme_and_mime_handlers_resolve() {
        let dir = fixture_dir();
        let index = AppIndex::from_dir(&dir);
        assert_eq!(
            index.handler_for_scheme("https").unwrap().display,
            "Firefox"
        );
        assert_eq!(
            index.handler_for_mime("text/plain").unwrap().display,
            "Text Editor"
        );
        let _ = fs::remove_dir_all(dir.parent().unwrap());
    }

    fn default_fixture() -> (PathBuf, PathBuf) {
        let apps = fixture_dir();
        fs::write(
            apps.join("chromium.desktop"),
            "[Desktop Entry]\nType=Application\nName=Chromium\nGenericName=Web Browser\nIcon=chromium\nMimeType=text/html;x-scheme-handler/http;x-scheme-handler/https;\nExec=chromium %u\n",
        )
        .unwrap();
        fs::write(
            apps.join("generic.desktop"),
            "[Desktop Entry]\nType=Application\nName=Generic Viewer\nExec=generic %f\n",
        )
        .unwrap();
        let mimeapps = apps.parent().unwrap().join("mimeapps.list");
        (apps, mimeapps)
    }

    #[test]
    fn mimeapps_default_beats_mimetype_scan() {
        let (apps, mimeapps) = default_fixture();
        fs::write(
            &mimeapps,
            "[Added Associations]\ntext/html=chromium.desktop;firefox.desktop;\n\n[Default Applications]\ntext/html=firefox.desktop\nx-scheme-handler/https=firefox.desktop\n",
        )
        .unwrap();
        let index = AppIndex::from_dir_with_mimeapps(&apps, std::slice::from_ref(&mimeapps));
        assert_eq!(
            index.handler_for_mime("text/html").unwrap().display,
            "Firefox"
        );
        assert_eq!(
            index.handler_for_scheme("https").unwrap().display,
            "Firefox"
        );

        fs::write(
            &mimeapps,
            "[Default Applications]\ntext/html=chromium.desktop\n",
        )
        .unwrap();
        let index = AppIndex::from_dir_with_mimeapps(&apps, &[mimeapps]);
        assert_eq!(
            index.handler_for_mime("text/html").unwrap().display,
            "Chromium"
        );
        let _ = fs::remove_dir_all(apps.parent().unwrap());
    }

    #[test]
    fn mimeapps_default_handles_generic_mime_type() {
        let (apps, mimeapps) = default_fixture();
        fs::write(
            &mimeapps,
            "[Default Applications]\napplication/octet-stream=generic.desktop\n",
        )
        .unwrap();
        let index = AppIndex::from_dir_with_mimeapps(&apps, &[mimeapps]);
        assert_eq!(
            index
                .handler_for_mime("application/octet-stream")
                .unwrap()
                .display,
            "Generic Viewer"
        );
        let _ = fs::remove_dir_all(apps.parent().unwrap());
    }

    #[test]
    fn missing_mimeapps_default_falls_back_to_mimetype_scan() {
        let (apps, mimeapps) = default_fixture();
        fs::write(
            &mimeapps,
            "[Default Applications]\ntext/plain=editor.desktop\n",
        )
        .unwrap();
        let index = AppIndex::from_dir_with_mimeapps(&apps, std::slice::from_ref(&mimeapps));
        assert_eq!(
            index.handler_for_mime("text/html").unwrap().display,
            "Chromium"
        );
        assert_eq!(
            index.handler_for_mime("text/plain").unwrap().display,
            "Text Editor"
        );
        assert!(index.handler_for_mime("image/unknown").is_none());

        fs::write(
            &mimeapps,
            "[Default Applications]\ntext/html=missing.desktop;firefox.desktop\n",
        )
        .unwrap();
        let index = AppIndex::from_dir_with_mimeapps(&apps, std::slice::from_ref(&mimeapps));
        assert_eq!(
            index.handler_for_mime("text/html").unwrap().display,
            "Firefox"
        );

        fs::write(
            &mimeapps,
            "[Default Applications]\ntext/html=missing.desktop\n",
        )
        .unwrap();
        let index = AppIndex::from_dir_with_mimeapps(&apps, &[mimeapps]);
        assert_eq!(
            index.handler_for_mime("text/html").unwrap().display,
            "Chromium"
        );
        let _ = fs::remove_dir_all(apps.parent().unwrap());
    }
}
