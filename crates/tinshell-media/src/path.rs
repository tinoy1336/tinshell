//! Path expansion, completion and inline Tab cycling for the filename editor.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Default candidate limit for prefix completion.
pub const COMPLETE_MAX_RESULTS: usize = 12;
/// Default candidate limit for glob completion.
pub const GLOB_MAX_RESULTS: usize = 50;

/// One completion candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathSuggestion {
    pub path: String,
    pub name: String,
    pub is_dir: bool,
}

/// Result shown in the entry after a completion key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutofillResult {
    pub text: String,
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

/// Expand a typed path: trim, empty or `~` becomes home, then normalize.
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
    let expanded = expand_path(input, home);
    let raw = input.trim();
    let trailing_slash = raw.ends_with('/') || raw == "~" || raw.trim().is_empty();
    let (dir_part, partial) = if trailing_slash {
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

/// Tab-cycling completion state for one filename entry.
#[derive(Debug, Clone)]
pub struct PathAutofill {
    home: PathBuf,
    base_text: Option<String>,
    candidates: Vec<PathSuggestion>,
    index: isize,
    last_applied: Option<String>,
    pattern_mode: bool,
    hidden: usize,
}

impl PathAutofill {
    pub fn new(home: PathBuf) -> Self {
        Self {
            home,
            base_text: None,
            candidates: Vec::new(),
            index: -1,
            last_applied: None,
            pattern_mode: false,
            hidden: 0,
        }
    }

    pub fn hidden(&self) -> usize {
        self.hidden
    }

    fn extract(&self, text: &str) -> Option<String> {
        if !is_path_shaped(text) {
            return None;
        }
        Some(text.trim().to_string())
    }

    pub fn reset(&mut self) {
        self.base_text = None;
        self.candidates.clear();
        self.index = -1;
        self.last_applied = None;
        self.pattern_mode = false;
        self.hidden = 0;
    }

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

    fn pattern_preview(&self, committed: &str, candidate: &PathSuggestion) -> AutofillResult {
        let extracted = self.extract(committed).unwrap_or_default();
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

    pub fn on_tab(&mut self, text: &str, shift: bool) -> Option<AutofillResult> {
        let extracted = self.extract(text)?;
        let cycled = self.last_applied.as_deref() == Some(text);
        let committed = if cycled {
            self.base_text.clone().unwrap_or_else(|| text.to_string())
        } else {
            text.to_string()
        };
        let path_to_complete = if cycled {
            self.extract(self.base_text.as_deref().unwrap_or(text))
                .unwrap_or_default()
        } else {
            extracted
        };
        if self.base_text.as_deref() != Some(committed.as_str()) {
            self.base_text = Some(committed.clone());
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
            self.index = -1;
        }
        if self.candidates.is_empty() {
            return None;
        }
        let len = self.candidates.len() as isize;
        self.index = ((self.index + if shift { -1 } else { 1 }) % len + len) % len;
        let candidate = self.candidates[self.index as usize].clone();
        let result = if self.pattern_mode {
            self.pattern_preview(&committed, &candidate)
        } else {
            let committed_path = self.extract(&committed).unwrap_or_default();
            self.fill_for(&committed, &committed_path, &candidate)
        };
        self.last_applied = Some(result.text.clone());
        Some(result)
    }

    pub fn on_accept(&mut self, text: &str) -> Option<AutofillResult> {
        self.extract(text)?;
        if self.last_applied.as_deref() != Some(text) || self.index < 0 {
            return None;
        }
        let index = self.index as usize;
        if index >= self.candidates.len() {
            return None;
        }
        let candidate = self.candidates[index].clone();
        if self.pattern_mode {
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
        let committed_path = self.extract(&committed).unwrap_or_default();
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

    fn fixture(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tinshell-media-path-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("pictures")).unwrap();
        fs::create_dir_all(dir.join("Documents")).unwrap();
        fs::write(dir.join("pictures/a.png"), b"x").unwrap();
        fs::write(dir.join("pictures/b.gif"), b"x").unwrap();
        fs::write(dir.join(".hidden"), b"x").unwrap();
        dir
    }

    #[test]
    fn path_shapes_expand_and_complete() {
        let home = fixture("complete");
        assert!(is_path_shaped("/tmp"));
        assert!(is_path_shaped("~/x"));
        assert!(is_path_shaped("./x"));
        assert!(is_path_shaped("../x"));
        assert!(!is_path_shaped("music"));
        assert_eq!(expand_path("", &home), home.to_string_lossy());
        assert_eq!(expand_path("~", &home), home.to_string_lossy());
        assert_eq!(
            expand_path("~/pictures/./a.png", &home),
            format!("{}/pictures/a.png", home.display())
        );

        let suggestions = complete_path("~/", &home, 12);
        assert_eq!(suggestions.len(), 2);
        assert_eq!(suggestions[0].name, "Documents");
        assert!(suggestions[0].is_dir);
        assert!(!suggestions.iter().any(|s| s.name == ".hidden"));
        let hidden = complete_path("~/.", &home, 12);
        assert_eq!(hidden.len(), 1);
        assert!(hidden[0].is_dir);
        let _ = fs::remove_dir_all(home);
    }

    #[test]
    fn glob_and_tab_cycling_fill_ghost_text() {
        let home = fixture("autofill");
        let mut autofill = PathAutofill::new(home.clone());
        let typed = "~/pictures/";
        let first = autofill.on_tab(typed, false).unwrap();
        assert_eq!(first.text, "~/pictures/a.png");
        assert_eq!(first.committed_len, typed.chars().count());
        autofill.on_input(&first.text);
        let second = autofill.on_tab(&first.text, false).unwrap();
        assert_eq!(second.text, "~/pictures/b.gif");
        autofill.on_input(&second.text);
        let accepted = autofill.on_accept(&second.text).unwrap();
        assert_eq!(accepted.text, "~/pictures/b.gif");
        assert_eq!(accepted.committed_len, accepted.text.chars().count());

        let glob = glob_path("~/pictures/*.png", &home, 50);
        assert_eq!(glob.suggestions.len(), 1);
        assert_eq!(glob.suggestions[0].name, "a.png");
        let _ = fs::remove_dir_all(home);
    }
}
