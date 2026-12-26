//! Shared path completion, inline Tab cycling and name completion state.

use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

/// Default candidate limit for prefix completion.
pub const COMPLETE_MAX_RESULTS: usize = 12;

/// Default candidate limit for glob completion.
pub const GLOB_MAX_RESULTS: usize = 50;

/// One completion candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathSuggestion {
    /// Expanded path without a trailing slash.
    pub path: String,
    pub name: String,
    pub is_dir: bool,
}

/// Result shown in the entry after a completion key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutofillResult {
    pub text: String,
    /// Character count of the committed prefix; the rest is the ghost fill.
    pub committed_len: usize,
}

/// Glob completion result and hidden match count.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GlobResult {
    pub suggestions: Vec<PathSuggestion>,
    pub hidden: usize,
}

/// True when text names a path explicitly by `/`, `~`, `./` or `../`.
pub fn is_path_shaped(input: &str) -> bool {
    let trimmed = input.trim();
    trimmed.starts_with('/')
        || trimmed.starts_with('~')
        || trimmed.starts_with("./")
        || trimmed.starts_with("../")
}

/// True when the last path segment contains a `*` or `?` pattern.
pub fn is_glob_query(input: &str) -> bool {
    let raw = input.trim();
    let base = raw.rsplit('/').next().unwrap_or(raw);
    base.contains('*') || base.contains('?')
}

fn home_string(home: &Path) -> String {
    let text = home.to_string_lossy().into_owned();
    if text.len() > 1 {
        text.trim_end_matches('/').to_string()
    } else {
        text
    }
}

fn lexical_normalize(path: &str, home: &str) -> String {
    let absolute = path.starts_with('/');
    let mut parts: Vec<String> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if let Some(last) = parts.last() {
                    if last != ".." {
                        parts.pop();
                    } else if !absolute {
                        parts.push("..".into());
                    }
                } else if !absolute {
                    parts.push("..".into());
                }
            }
            other => parts.push(other.to_string()),
        }
    }
    let joined = parts.join("/");
    if absolute {
        format!("/{joined}")
    } else if joined.is_empty() {
        home.to_string()
    } else {
        joined
    }
}

/// Expand a leading `~` to the home directory.
pub fn expand_tilde(input: &str, home: &str) -> String {
    if let Some(rest) = input.strip_prefix('~') {
        format!("{home}{rest}")
    } else {
        input.to_string()
    }
}

/// Lexically normalize an absolute path, collapsing `.` and `..`.
pub fn normalize_path(input: &Path) -> std::path::PathBuf {
    use std::path::Component;
    let mut out = std::path::PathBuf::new();
    for component in input.components() {
        match component {
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
            Component::RootDir => out.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(part) => out.push(part),
        }
    }
    if out.as_os_str().is_empty() {
        std::path::PathBuf::from("/")
    } else {
        out
    }
}

/// Expand a typed path relative to `cwd`.
pub fn expand_path_in(input: &str, home: &Path, cwd: &Path) -> String {
    let home = home_string(home);
    let trimmed = input.trim();
    let expanded = if trimmed.is_empty() {
        home.clone()
    } else {
        expand_tilde(trimmed, &home)
    };
    let path = std::path::PathBuf::from(&expanded);
    let absolute = if path.is_absolute() {
        path
    } else {
        cwd.join(path)
    };
    normalize_path(&absolute).to_string_lossy().into_owned()
}

/// Expand a typed path to an absolute normalized form.
pub fn expand_path(input: &str, home: &Path) -> String {
    let home = home_string(home);
    let trimmed = input.trim();
    let expanded = if trimmed.is_empty() {
        home.clone()
    } else if let Some(rest) = trimmed.strip_prefix('~') {
        format!("{home}{rest}")
    } else if trimmed.starts_with('/') {
        trimmed.to_string()
    } else {
        format!("{home}/{trimmed}")
    };
    lexical_normalize(&expanded, &home)
}

fn list_children(dir: &str) -> Vec<(String, bool, u64)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut children = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let is_dir = path.is_dir();
        let mtime = entry
            .metadata()
            .ok()
            .and_then(|meta| meta.modified().ok())
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_secs())
            .unwrap_or(0);
        children.push((name, is_dir, mtime));
    }
    children
}

fn join_child(dir: &str, name: &str) -> String {
    if dir == "/" {
        format!("/{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// Prefix-match directory children for a typed path, dirs first.
pub fn complete_path(input: &str, home: &Path, max_results: usize) -> Vec<PathSuggestion> {
    complete_path_filtered(input, home, max_results, false)
}

/// Prefix-match directory children, optionally directories only.
pub fn complete_path_filtered(
    input: &str,
    home: &Path,
    max_results: usize,
    dirs_only: bool,
) -> Vec<PathSuggestion> {
    let expanded = expand_path(input, home);
    let raw = input.trim();
    let trailing_slash = raw.ends_with('/') || raw == "~" || raw.trim().is_empty();
    let (dir_part, partial) = if raw.ends_with("/.") {
        (expand_path(&raw[..raw.len() - 1], home), ".".to_string())
    } else if trailing_slash {
        let trimmed = expanded.trim_end_matches('/');
        (
            if trimmed.is_empty() {
                "/".to_string()
            } else {
                trimmed.to_string()
            },
            String::new(),
        )
    } else {
        match expanded.rfind('/') {
            Some(0) | None => (
                "/".to_string(),
                expanded
                    .strip_prefix('/')
                    .map(ToString::to_string)
                    .unwrap_or_else(|| expanded.clone()),
            ),
            Some(index) => (
                expanded[..index].to_string(),
                expanded[index + 1..].to_string(),
            ),
        }
    };
    let children = list_children(&dir_part);
    if children.is_empty() {
        return Vec::new();
    }
    let want_hidden = partial.starts_with('.');
    let lower_partial = partial.to_lowercase();
    let mut suggestions: Vec<PathSuggestion> = children
        .into_iter()
        .filter(|(name, _, _)| want_hidden || !name.starts_with('.'))
        .filter(|(name, _, _)| name.to_lowercase().starts_with(&lower_partial))
        .filter(|(_, is_dir, _)| !dirs_only || *is_dir)
        .map(|(name, is_dir, _)| PathSuggestion {
            path: join_child(&dir_part, &name),
            name,
            is_dir,
        })
        .collect();
    suggestions.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    suggestions.truncate(max_results.max(1));
    suggestions
}

/// Prefix-match child names in one directory for inline rename completion.
pub fn complete_names(input: &str, directory: &Path, max_results: usize) -> Vec<PathSuggestion> {
    let dir = directory.to_string_lossy();
    let partial = input.trim();
    let want_hidden = partial.starts_with('.');
    let lower_partial = partial.to_lowercase();
    let mut suggestions: Vec<PathSuggestion> = list_children(&dir)
        .into_iter()
        .filter(|(name, _, _)| want_hidden || !name.starts_with('.'))
        .filter(|(name, _, _)| name.to_lowercase().starts_with(&lower_partial))
        .map(|(name, is_dir, _)| PathSuggestion {
            path: name.clone(),
            name,
            is_dir,
        })
        .collect();
    suggestions.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    suggestions.truncate(max_results.max(1));
    suggestions
}

pub fn glob_match(pattern: &str, text: &str) -> bool {
    wildcard_match(pattern, text)
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let (mut p, mut t) = (0usize, 0usize);
    let (mut star, mut mark) = (None::<usize>, 0usize);
    while t < text.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some(p);
            p += 1;
            mark = t;
        } else if let Some(star_index) = star {
            p = star_index + 1;
            mark += 1;
            t = mark;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == '*' {
        p += 1;
    }
    p == pattern.len()
}

/// Match the last path segment as a glob, newest matches first.
pub fn glob_path(input: &str, home: &Path, max_results: usize) -> GlobResult {
    let expanded = expand_path(input, home);
    let last_slash = expanded.rfind('/');
    let (dir_part, pattern) = match last_slash {
        Some(0) => ("/".to_string(), expanded[1..].to_string()),
        Some(index) => (
            expanded[..index].to_string(),
            expanded[index + 1..].to_string(),
        ),
        None => ("/".to_string(), expanded.clone()),
    };
    let want_hidden = pattern.starts_with('.');
    let mut matches: Vec<(String, bool, u64)> = list_children(&dir_part)
        .into_iter()
        .filter(|(name, _, _)| want_hidden || !name.starts_with('.'))
        .filter(|(name, _, _)| wildcard_match(&pattern, name))
        .collect();
    matches.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
    });
    let cap = max_results.max(1);
    let hidden = matches.len().saturating_sub(cap);
    matches.truncate(cap);
    GlobResult {
        suggestions: matches
            .into_iter()
            .map(|(name, is_dir, _)| PathSuggestion {
                path: join_child(&dir_part, &name),
                name,
                is_dir,
            })
            .collect(),
        hidden,
    }
}

/// Glob the basename relative to `cwd`, optionally filtering to directories.
pub fn glob_path_in(
    input: &str,
    home: &Path,
    cwd: &Path,
    max_results: usize,
    dirs_only: bool,
) -> GlobResult {
    let expanded = expand_path_in(input, home, cwd);
    let Some(last_slash) = expanded.rfind('/') else {
        return GlobResult::default();
    };
    let dir_part = if last_slash == 0 {
        "/".to_string()
    } else {
        expanded[..last_slash].to_string()
    };
    let pattern = &expanded[last_slash + 1..];
    let want_hidden = pattern.starts_with('.');
    let mut matches: Vec<(String, bool, u64)> = list_children(&dir_part)
        .into_iter()
        .filter(|(name, _, _)| want_hidden || !name.starts_with('.'))
        .filter(|(_, is_dir, _)| !dirs_only || *is_dir)
        .filter(|(name, _, _)| glob_match(pattern, name))
        .collect();
    matches.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
    });
    let cap = max_results.max(1);
    let hidden = matches.len().saturating_sub(cap);
    matches.truncate(cap);
    GlobResult {
        suggestions: matches
            .into_iter()
            .map(|(name, is_dir, _)| PathSuggestion {
                path: join_child(&dir_part, &name),
                name,
                is_dir,
            })
            .collect(),
        hidden,
    }
}

/// Tab-cycling completion state for one entry.
#[derive(Debug, Clone)]
pub struct PathAutofill {
    home: std::path::PathBuf,
    base_dir: Option<std::path::PathBuf>,
    enabled: bool,
    base_text: Option<String>,
    candidates: Vec<PathSuggestion>,
    index: isize,
    last_applied: Option<String>,
    pattern_mode: bool,
    hidden: usize,
}

impl PathAutofill {
    pub fn new(home: std::path::PathBuf) -> Self {
        Self {
            home,
            base_dir: None,
            enabled: true,
            base_text: None,
            candidates: Vec::new(),
            index: -1,
            last_applied: None,
            pattern_mode: false,
            hidden: 0,
        }
    }

    /// Autofill sibling basenames in `directory` (inline rename).
    pub fn for_directory(home: std::path::PathBuf, directory: std::path::PathBuf) -> Self {
        let mut autofill = Self::new(home);
        autofill.base_dir = Some(directory);
        autofill
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    pub fn set_home(&mut self, home: std::path::PathBuf) {
        self.home = home;
    }

    pub fn set_base_dir(&mut self, directory: Option<std::path::PathBuf>) {
        if self.base_dir != directory {
            self.base_dir = directory;
            self.reset();
        }
    }

    pub fn hidden(&self) -> usize {
        self.hidden
    }

    pub fn last_applied(&self) -> Option<&str> {
        self.last_applied.as_deref()
    }

    pub fn base_text(&self) -> Option<&str> {
        self.base_text.as_deref()
    }

    fn fill_names(&self, entry_text: &str, candidate: &PathSuggestion) -> AutofillResult {
        let committed = entry_text.chars().count();
        let text = candidate.name.clone();
        AutofillResult {
            committed_len: committed.min(text.chars().count()),
            text,
        }
    }

    /// Reset the cycle after close or a real user edit.
    pub fn reset(&mut self) {
        self.base_text = None;
        self.candidates.clear();
        self.index = -1;
        self.last_applied = None;
        self.pattern_mode = false;
        self.hidden = 0;
    }

    /// Observe a user edit; the editor's own fills do not invalidate the cycle.
    pub fn on_input(&mut self, text: &str) {
        if self.last_applied.as_deref() == Some(text) || text.is_empty() {
            return;
        }
        self.reset();
    }

    fn fill_for(
        &self,
        entry_text: &str,
        committed_path: &str,
        candidate: &PathSuggestion,
    ) -> AutofillResult {
        let full = format!(
            "{}{}",
            candidate.path,
            if candidate.is_dir { "/" } else { "" }
        );
        let start = if committed_path.is_empty() {
            None
        } else {
            entry_text.find(committed_path)
        };
        let prefix = match start {
            Some(index) if index > 0 => &entry_text[..index],
            _ => "",
        };
        let display = if start.is_some() {
            committed_path
        } else {
            entry_text
        };
        if display.trim().is_empty() {
            return AutofillResult {
                text: format!("{prefix}{full}"),
                committed_len: prefix.chars().count(),
            };
        }
        let expanded = expand_path(display, &self.home);
        let committed_expanded = if display.ends_with('/') && !expanded.ends_with('/') {
            format!("{expanded}/")
        } else {
            expanded
        };
        if full
            .to_lowercase()
            .starts_with(&committed_expanded.to_lowercase())
        {
            let full_chars: Vec<char> = full.chars().collect();
            let committed_chars: Vec<char> = committed_expanded.chars().collect();
            let mut common = 0usize;
            while common < committed_chars.len()
                && common < full_chars.len()
                && committed_chars[common] == full_chars[common]
            {
                common += 1;
            }
            let display_chars: Vec<char> = display.chars().collect();
            let cut = display_chars
                .len()
                .saturating_sub(committed_chars.len().saturating_sub(common));
            let mut text: String = prefix.to_string();
            text.extend(display_chars.iter().take(cut));
            text.extend(full_chars.iter().skip(common));
            return AutofillResult {
                text,
                committed_len: prefix.chars().count() + cut,
            };
        }
        AutofillResult {
            text: format!(
                "{prefix}{display}{}{}",
                candidate.name,
                if candidate.is_dir { "/" } else { "" }
            ),
            committed_len: prefix.chars().count() + display.chars().count(),
        }
    }

    fn pattern_preview(
        &self,
        committed: &str,
        candidate: &PathSuggestion,
        extract: &dyn Fn(&str) -> Option<String>,
    ) -> AutofillResult {
        let extracted = extract(committed).unwrap_or_default();
        let start = if extracted.is_empty() {
            None
        } else {
            committed.find(&extracted)
        };
        let prefix = match start {
            Some(index) => &committed[..index],
            None => committed,
        };
        AutofillResult {
            text: format!(
                "{prefix}{}{}",
                candidate.path,
                if candidate.is_dir { "/" } else { "" }
            ),
            committed_len: prefix.chars().count(),
        }
    }

    /// Cycle completion candidates on Tab or Shift+Tab.
    pub fn on_tab(&mut self, text: &str, shift: bool) -> Option<AutofillResult> {
        if self.base_dir.is_some() {
            self.on_tab_internal(text, shift, &|value| {
                if value.is_empty() {
                    None
                } else {
                    Some(value.to_string())
                }
            })
        } else {
            self.on_tab_internal(text, shift, &|value| {
                if is_path_shaped(value) {
                    Some(value.trim().to_string())
                } else {
                    None
                }
            })
        }
    }

    /// Cycle completion for an embedded path token (launcher bangs etc.).
    pub fn on_tab_with(
        &mut self,
        text: &str,
        shift: bool,
        extract: &dyn Fn(&str) -> Option<String>,
    ) -> Option<AutofillResult> {
        self.on_tab_internal(text, shift, extract)
    }

    fn on_tab_internal(
        &mut self,
        text: &str,
        shift: bool,
        extract: &dyn Fn(&str) -> Option<String>,
    ) -> Option<AutofillResult> {
        if !self.enabled {
            return None;
        }
        let extracted = extract(text)?;
        let cycled = self.last_applied.as_deref() == Some(text);
        let committed = if cycled {
            self.base_text.clone().unwrap_or_else(|| text.to_string())
        } else {
            text.to_string()
        };
        let path_to_complete = if cycled {
            extract(self.base_text.as_deref().unwrap_or(text)).unwrap_or_default()
        } else {
            extracted
        };
        if self.base_text.as_deref() != Some(committed.as_str()) {
            self.base_text = Some(committed.clone());
            if let Some(directory) = &self.base_dir {
                self.pattern_mode = false;
                self.candidates =
                    complete_names(&path_to_complete, directory, COMPLETE_MAX_RESULTS);
                self.hidden = 0;
            } else {
                self.pattern_mode = is_glob_query(&path_to_complete);
                if self.pattern_mode {
                    let glob = glob_path(&path_to_complete, &self.home, GLOB_MAX_RESULTS);
                    self.candidates = glob.suggestions;
                    self.hidden = glob.hidden;
                } else {
                    self.candidates =
                        complete_path(&path_to_complete, &self.home, COMPLETE_MAX_RESULTS);
                    self.hidden = 0;
                }
            }
            self.index = -1;
        }
        if self.candidates.is_empty() {
            return None;
        }
        let len = self.candidates.len() as isize;
        self.index = ((self.index + if shift { -1 } else { 1 }) % len + len) % len;
        let candidate = self.candidates[self.index as usize].clone();
        let result = if self.base_dir.is_some() {
            self.fill_names(&committed, &candidate)
        } else if self.pattern_mode {
            self.pattern_preview(&committed, &candidate, extract)
        } else {
            let committed_path = extract(&committed).unwrap_or_default();
            self.fill_for(&committed, &committed_path, &candidate)
        };
        self.last_applied = Some(result.text.clone());
        Some(result)
    }

    /// Lock the current ghost fill in with Right Arrow.
    pub fn on_accept(&mut self, text: &str) -> Option<AutofillResult> {
        if self.base_dir.is_some() {
            self.on_accept_internal(text, &|value| {
                if value.is_empty() {
                    None
                } else {
                    Some(value.to_string())
                }
            })
        } else {
            self.on_accept_internal(text, &|value| {
                if is_path_shaped(value) {
                    Some(value.trim().to_string())
                } else {
                    None
                }
            })
        }
    }

    /// Accept an embedded-token completion with the same extractor as Tab.
    pub fn on_accept_with(
        &mut self,
        text: &str,
        extract: &dyn Fn(&str) -> Option<String>,
    ) -> Option<AutofillResult> {
        self.on_accept_internal(text, extract)
    }

    fn on_accept_internal(
        &mut self,
        text: &str,
        extract: &dyn Fn(&str) -> Option<String>,
    ) -> Option<AutofillResult> {
        if !self.enabled {
            return None;
        }
        extract(text)?;
        if self.last_applied.as_deref() != Some(text) || self.index < 0 {
            return None;
        }
        let index = self.index as usize;
        if index >= self.candidates.len() {
            return None;
        }
        let candidate = self.candidates[index].clone();
        if self.base_dir.is_some() || self.pattern_mode {
            self.base_text = None;
            self.candidates.clear();
            self.index = -1;
            self.pattern_mode = false;
            self.hidden = 0;
            self.last_applied = Some(text.to_string());
            return Some(AutofillResult {
                text: text.to_string(),
                committed_len: text.chars().count(),
            });
        }
        let committed = self.base_text.clone().unwrap_or_else(|| text.to_string());
        let committed_path = extract(&committed).unwrap_or_default();
        let new_committed = self.fill_for(&committed, &committed_path, &candidate).text;
        self.base_text = None;
        self.candidates.clear();
        self.index = -1;
        self.last_applied = Some(new_committed.clone());
        Some(AutofillResult {
            committed_len: new_committed.chars().count(),
            text: new_committed,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn fixture() -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let root =
            std::env::temp_dir().join(format!("tinshell-ui-path-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("Alpha")).unwrap();
        fs::create_dir_all(root.join("beta")).unwrap();
        fs::write(root.join("apple.txt"), b"a").unwrap();
        root
    }

    #[test]
    fn path_completion_and_tab_cycle_shared_contract() {
        let root = fixture();
        let mut autofill = PathAutofill::new(root.clone());
        autofill.set_enabled(true);
        let input = format!("{}/", root.display());
        let first = autofill.on_tab(&input, false).unwrap();
        assert!(first.text.ends_with("Alpha/"));
        let second = autofill.on_tab(&first.text, false).unwrap();
        assert!(second.text.ends_with("beta/"));
        let back = autofill.on_tab(&second.text, true).unwrap();
        assert!(back.text.ends_with("Alpha/"));
        let accepted = autofill.on_accept(&back.text).unwrap();
        assert_eq!(accepted.text, back.text);
        assert_eq!(accepted.committed_len, accepted.text.chars().count());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn directory_name_completion_cycles_siblings() {
        let root = fixture();
        let mut autofill = PathAutofill::for_directory(root.clone(), root.clone());
        let first = autofill.on_tab("a", false).unwrap();
        assert_eq!(first.text, "Alpha");
        assert_eq!(first.committed_len, 1);
        let second = autofill.on_tab(&first.text, false).unwrap();
        assert_eq!(second.text, "apple.txt");
        let accepted = autofill.on_accept(&second.text).unwrap();
        assert_eq!(accepted.text, "apple.txt");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn embedded_extractor_reuses_path_completion() {
        let root = fixture();
        let mut autofill = PathAutofill::new(root.clone());
        let extract = |text: &str| text.strip_prefix("!p ").map(|rest| rest.trim().to_string());
        let text = format!("!p {}/Al", root.display());
        let filled = autofill.on_tab_with(&text, false, &extract).unwrap();
        assert!(filled.text.starts_with("!p "));
        assert!(filled.text.ends_with("Alpha/"));
        let accepted = autofill.on_accept_with(&filled.text, &extract).unwrap();
        assert_eq!(accepted.text, filled.text);
        let _ = fs::remove_dir_all(root);
    }
}
