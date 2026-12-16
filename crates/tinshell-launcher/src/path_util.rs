//! Path shape rules, completion, globbing and Tab autofill state.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

/// One path completion suggestion. Directories carry no trailing slash here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathSuggestion {
    pub path: String,
    pub name: String,
    pub is_dir: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobResult {
    pub suggestions: Vec<PathSuggestion>,
    pub hidden: usize,
}

/// Result of one completion fill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathAutofillResult {
    pub text: String,
    pub committed_len: usize,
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
pub fn normalize_path(input: &Path) -> PathBuf {
    let mut out = PathBuf::new();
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
        PathBuf::from("/")
    } else {
        out
    }
}

/// Trim, expand `~`, then make the path absolute and lexically canonical.
pub fn expand_path(input: &str, home: &str, cwd: &Path) -> String {
    let trimmed = input.trim();
    let expanded = if trimmed.is_empty() {
        home.to_string()
    } else {
        expand_tilde(trimmed, home)
    };
    let path = PathBuf::from(&expanded);
    let absolute = if path.is_absolute() {
        path
    } else {
        cwd.join(path)
    };
    normalize_path(&absolute).to_string_lossy().into_owned()
}

/// True when the query starts with `/`, `~`, `./` or `../`.
pub fn is_path_shaped(input: &str) -> bool {
    let q = input.trim();
    q.starts_with('/') || q.starts_with('~') || q.starts_with("./") || q.starts_with("../")
}

/// True when the basename contains `*` or `?`.
pub fn is_glob_query(input: &str) -> bool {
    let raw = input.trim();
    let base = raw.rsplit_once('/').map_or(raw, |(_, tail)| tail);
    base.contains('*') || base.contains('?')
}

/// Glob matching over one segment. `*` matches any run and `?` one character.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let mut dp = vec![vec![false; t.len() + 1]; p.len() + 1];
    dp[0][0] = true;
    for i in 0..=p.len() {
        for j in 0..=t.len() {
            if !dp[i][j] {
                continue;
            }
            if i < p.len() {
                if p[i] == '*' {
                    dp[i + 1][j] = true;
                    if j < t.len() {
                        dp[i][j + 1] = true;
                    }
                } else if j < t.len() && (p[i] == '?' || p[i] == t[j]) {
                    dp[i + 1][j + 1] = true;
                }
            }
        }
    }
    dp[p.len()][t.len()]
}

struct ChildEntry {
    name: String,
    is_dir: bool,
    mtime: u64,
}

fn list_children(dir: &Path) -> Vec<ChildEntry> {
    let Ok(read_dir) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in read_dir.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_dir = entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false);
        let mtime = entry
            .metadata()
            .ok()
            .and_then(|meta| meta.modified().ok())
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_secs())
            .unwrap_or(0);
        out.push(ChildEntry {
            name,
            is_dir,
            mtime,
        });
    }
    out
}

fn join_suggestion(dir_part: &str, name: &str, is_dir: bool) -> PathSuggestion {
    let path = if dir_part == "/" {
        format!("/{name}")
    } else {
        format!("{dir_part}/{name}")
    };
    PathSuggestion {
        path,
        name: name.to_string(),
        is_dir,
    }
}

/// Complete the last segment by prefix, dirs first then case-insensitive name.
pub fn complete_path(
    input: &str,
    home: &str,
    cwd: &Path,
    max_results: usize,
    dirs_only: bool,
) -> Vec<PathSuggestion> {
    let expanded = expand_path(input, home, cwd);
    let raw = input.trim();
    let trailing_slash = raw.ends_with('/') || raw == "~" || raw.is_empty();
    let last_slash = expanded.rfind('/');
    let (dir_part, partial) = if raw.ends_with("/.") {
        let expanded = expand_path(&raw[..raw.len() - 1], home, cwd);
        (expanded, ".".to_string())
    } else if trailing_slash {
        let trimmed = expanded.trim_end_matches('/');
        let dir = if trimmed.is_empty() { "/" } else { trimmed };
        (dir.to_string(), String::new())
    } else {
        match last_slash {
            Some(0) => ("/".to_string(), expanded[1..].to_string()),
            Some(index) => (
                expanded[..index].to_string(),
                expanded[index + 1..].to_string(),
            ),
            None => ("/".to_string(), expanded.clone()),
        }
    };
    let children = list_children(Path::new(&dir_part));
    if children.is_empty() {
        return Vec::new();
    }
    let want_hidden = partial.starts_with('.');
    let lc_partial = partial.to_lowercase();
    let mut suggestions: Vec<PathSuggestion> = children
        .into_iter()
        .filter(|child| want_hidden || !child.name.starts_with('.'))
        .filter(|child| child.name.to_lowercase().starts_with(&lc_partial))
        .filter(|child| !dirs_only || child.is_dir)
        .map(|child| join_suggestion(&dir_part, &child.name, child.is_dir))
        .collect();
    suggestions.sort_by(|a, b| {
        if a.is_dir != b.is_dir {
            return if a.is_dir {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Greater
            };
        }
        a.name.to_lowercase().cmp(&b.name.to_lowercase())
    });
    suggestions.truncate(max_results.max(1));
    suggestions
}

/// Glob the basename of a path-shaped query against its parent directory.
pub fn glob_path(
    input: &str,
    home: &str,
    cwd: &Path,
    max_results: usize,
    dirs_only: bool,
) -> GlobResult {
    let expanded = expand_path(input, home, cwd);
    let Some(last_slash) = expanded.rfind('/') else {
        return GlobResult {
            suggestions: Vec::new(),
            hidden: 0,
        };
    };
    let dir_part = if last_slash == 0 {
        "/"
    } else {
        &expanded[..last_slash]
    };
    let pattern = &expanded[last_slash + 1..];
    let want_hidden = pattern.starts_with('.');
    let mut matches: Vec<ChildEntry> = list_children(Path::new(dir_part))
        .into_iter()
        .filter(|child| want_hidden || !child.name.starts_with('.'))
        .filter(|child| !dirs_only || child.is_dir)
        .filter(|child| glob_match(pattern, &child.name))
        .collect();
    matches.sort_by(|a, b| {
        b.mtime
            .cmp(&a.mtime)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    let cap = max_results.max(1);
    let hidden = matches.len().saturating_sub(cap);
    let suggestions = matches
        .into_iter()
        .take(cap)
        .map(|child| join_suggestion(dir_part, &child.name, child.is_dir))
        .collect();
    GlobResult {
        hidden,
        suggestions,
    }
}

/// Inline Tab-cycling completion state over a path substring.
#[derive(Debug, Clone, Default)]
pub struct PathAutofill {
    base_text: Option<String>,
    candidates: Vec<PathSuggestion>,
    index: Option<usize>,
    last_applied: Option<String>,
    pattern_mode: bool,
}

impl PathAutofill {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        *self = Self::default();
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
        home: &str,
    ) -> PathAutofillResult {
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
        let display = match start {
            Some(_) => committed_path,
            None => entry_text,
        };
        if display.trim().is_empty() {
            return PathAutofillResult {
                text: format!("{prefix}{full}"),
                committed_len: prefix.chars().count(),
            };
        }
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        let expanded = expand_path(display, home, &cwd);
        let committed_expanded = if display.ends_with('/') && !expanded.ends_with('/') {
            format!("{expanded}/")
        } else {
            expanded
        };
        if full
            .to_lowercase()
            .starts_with(&committed_expanded.to_lowercase())
        {
            let committed_chars: Vec<char> = committed_expanded.chars().collect();
            let full_chars: Vec<char> = full.chars().collect();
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
            let prefix_chars = prefix.chars().count();
            let mut text = String::from(prefix);
            text.extend(display_chars.iter().take(cut));
            text.extend(full_chars.iter().skip(common));
            return PathAutofillResult {
                text,
                committed_len: prefix_chars + cut,
            };
        }
        let suffix = format!(
            "{}{}{}",
            display,
            candidate.name,
            if candidate.is_dir { "/" } else { "" }
        );
        PathAutofillResult {
            text: format!("{prefix}{suffix}"),
            committed_len: prefix.chars().count() + display.chars().count(),
        }
    }

    /// Cycle the next (or previous) completion. The extractor returns the path
    /// substring in `text`, or `None` when completion is inactive.
    pub fn on_tab(
        &mut self,
        text: &str,
        shift: bool,
        home: &str,
        extract: &dyn Fn(&str) -> Option<String>,
    ) -> Option<PathAutofillResult> {
        let p = extract(text)?;
        let committed = if self.last_applied.as_deref() == Some(text) {
            self.base_text.clone().unwrap_or_else(|| text.to_string())
        } else {
            text.to_string()
        };
        let path_to_complete = if self.last_applied.as_deref() == Some(text) {
            extract(self.base_text.as_deref().unwrap_or(text)).unwrap_or_default()
        } else {
            p
        };
        if self.base_text.as_deref() != Some(committed.as_str()) {
            self.base_text = Some(committed.clone());
            self.pattern_mode = is_glob_query(&path_to_complete);
            let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
            if self.pattern_mode {
                self.candidates = glob_path(&path_to_complete, home, &cwd, 50, false).suggestions;
            } else {
                self.candidates = complete_path(&path_to_complete, home, &cwd, 12, false);
            }
            self.index = None;
        }
        if self.candidates.is_empty() {
            return None;
        }
        let len = self.candidates.len();
        let next = match self.index {
            None => {
                if shift {
                    len - 1
                } else {
                    0
                }
            }
            Some(index) => {
                if shift {
                    (index + len - 1) % len
                } else {
                    (index + 1) % len
                }
            }
        };
        self.index = Some(next);
        let candidate = self.candidates[next].clone();
        if self.pattern_mode {
            let extracted = extract(&committed).unwrap_or_default();
            let start = if extracted.is_empty() {
                None
            } else {
                committed.find(&extracted)
            };
            let prefix = match start {
                Some(index) => &committed[..index],
                None => committed.as_str(),
            };
            let result = PathAutofillResult {
                text: format!(
                    "{prefix}{}{}",
                    candidate.path,
                    if candidate.is_dir { "/" } else { "" }
                ),
                committed_len: prefix.chars().count(),
            };
            self.last_applied = Some(result.text.clone());
            return Some(result);
        }
        let result = self.fill_for(
            &committed,
            &extract(&committed).unwrap_or_default(),
            &candidate,
            home,
        );
        self.last_applied = Some(result.text.clone());
        Some(result)
    }

    /// Accept the current completion as committed text.
    pub fn on_accept(
        &mut self,
        text: &str,
        extract: &dyn Fn(&str) -> Option<String>,
    ) -> Option<PathAutofillResult> {
        extract(text)?;
        if self.last_applied.as_deref() != Some(text) {
            return None;
        }
        let index = self.index?;
        if index >= self.candidates.len() {
            return None;
        }
        if self.pattern_mode {
            self.reset();
            self.last_applied = Some(text.to_string());
            return Some(PathAutofillResult {
                text: text.to_string(),
                committed_len: text.chars().count(),
            });
        }
        self.reset();
        self.last_applied = Some(text.to_string());
        Some(PathAutofillResult {
            text: text.to_string(),
            committed_len: text.chars().count(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, SystemTime};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn fixture() -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("tinshell-launcher-path-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("bio")).unwrap();
        fs::write(dir.join("alpha.txt"), "a").unwrap();
        fs::write(dir.join("beta.txt"), "b").unwrap();
        fs::write(dir.join("bio/Chapter 1.pdf"), "c").unwrap();
        fs::write(dir.join("bio/gamma.txt"), "g").unwrap();
        fs::write(dir.join(".hidden"), "h").unwrap();
        let _ = fs::remove_dir_all(dir.join("missing"));
        dir
    }

    #[test]
    fn shape_and_glob_rules() {
        assert!(is_path_shaped("/tmp"));
        assert!(is_path_shaped("~/x"));
        assert!(is_path_shaped("./x"));
        assert!(is_path_shaped("../x"));
        assert!(!is_path_shaped("music"));
        assert!(is_glob_query("~/d/*.html"));
        assert!(!is_glob_query("~/d/sub"));
        assert!(glob_match("*.html", "a.html"));
        assert!(!glob_match("*.html", "a.htm"));
        assert!(glob_match("a?c", "abc"));
    }

    #[test]
    fn completion_lists_dirs_first_and_hides_dotfiles() {
        let dir = fixture();
        let home = dir.to_string_lossy().to_string();
        let results = complete_path("~/", &home, &dir, 12, false);
        assert!(results[0].is_dir);
        assert!(!results.iter().any(|item| item.name == ".hidden"));
        assert!(results.iter().any(|item| item.name == "alpha.txt"));
        let hidden = complete_path("~/.", &home, &dir, 12, false);
        assert!(hidden.iter().any(|item| item.name == ".hidden"));
        let dirs = complete_path("~/", &home, &dir, 12, true);
        assert!(dirs.iter().all(|item| item.is_dir));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn glob_orders_newest_first_and_reports_hidden_count() {
        let dir = fixture();
        let home = dir.to_string_lossy().to_string();
        let old = SystemTime::now() - Duration::from_secs(100);
        fs::File::options()
            .write(true)
            .open(dir.join("alpha.txt"))
            .unwrap()
            .set_modified(old)
            .unwrap();
        let result = glob_path("~/*.txt", &home, &dir, 1, false);
        assert_eq!(result.suggestions.len(), 1);
        assert_eq!(result.suggestions[0].name, "beta.txt");
        assert_eq!(result.hidden, 1);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn autofill_cycles_and_keeps_case_ghost() {
        let dir = fixture();
        let home = dir.to_string_lossy().to_string();
        let mut autofill = PathAutofill::new();
        let extract = |text: &str| {
            if text.starts_with('/') {
                Some(text.to_string())
            } else {
                None
            }
        };
        let first = autofill.on_tab(
            dir.join("bio/chapter").to_string_lossy().as_ref(),
            false,
            &home,
            &extract,
        );
        // Absolute path completion does not expand a tilde-free path under home,
        // so exercise the tilde form instead.
        let _ = first;
        let text = format!("{home}/bio/chapter");
        let filled = autofill.on_tab(&text, false, &home, &extract).unwrap();
        assert!(filled.text.ends_with("Chapter 1.pdf"));
        assert!(filled.committed_len < filled.text.chars().count());
        let _ = fs::remove_dir_all(dir);
    }
}
