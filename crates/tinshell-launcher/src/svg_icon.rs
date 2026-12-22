//! Icon-theme lookup and svg rendering through librsvg.

use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use tinshell_ui::icon::draw_svg_file;
use tinshell_ui::{Canvas, Rect};

#[derive(Clone)]
pub struct SvgIcon {
    pub path: PathBuf,
    pub width: f64,
    pub height: f64,
}

type ThemeIndex = Arc<HashMap<PathBuf, Vec<PathBuf>>>;
type LookupCache = HashMap<(String, String, i32), Option<SvgIcon>>;

static THEME_INDEXES: OnceLock<Mutex<HashMap<PathBuf, ThemeIndex>>> = OnceLock::new();
static LOOKUP_CACHE: OnceLock<Mutex<LookupCache>> = OnceLock::new();

fn category_rank(path: &Path) -> i32 {
    let parts: Vec<String> = path
        .components()
        .filter_map(|part| part.as_os_str().to_str().map(ToString::to_string))
        .collect();
    let category = parts.iter().rev().nth(1).cloned().unwrap_or_default();
    match category.as_str() {
        "apps" => 0,
        "actions" => 1,
        "status" => 2,
        "mimetypes" => 3,
        _ => 4,
    }
}

fn size_of_dir(path: &Path) -> Option<i32> {
    let parent = path.parent()?.file_name()?.to_str()?;
    if parent == "scalable" || parent == "symbolic" {
        return Some(0);
    }
    if parent.contains('@') {
        return None;
    }
    let digits: String = parent.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

fn collect_theme_files(root: &Path, out: &mut HashMap<PathBuf, Vec<PathBuf>>) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().and_then(|value| value.to_str()) == Some("svg")
                && let Some(name) = path.file_name().map(PathBuf::from)
            {
                out.entry(name).or_default().push(path);
            }
        }
    }
}

fn theme_index(root: &Path) -> Option<ThemeIndex> {
    if !root.is_dir() {
        return None;
    }
    let cache = THEME_INDEXES.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = cache.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(index) = guard.get(root) {
        return Some(Arc::clone(index));
    }
    let mut map = HashMap::new();
    collect_theme_files(root, &mut map);
    let index = Arc::new(map);
    guard.insert(root.to_path_buf(), Arc::clone(&index));
    Some(index)
}

fn theme_names(theme: &str) -> Vec<String> {
    let mut names = vec![theme.to_string()];
    if theme == "breeze-dark" || theme == "breeze" {
        names.push("breeze".to_string());
    }
    for fallback in ["hicolor", "Adwaita"] {
        if !names.iter().any(|name| name == fallback) {
            names.push(fallback.to_string());
        }
    }
    names
}

fn parse_dimension(source: &str, key: &str) -> Option<f64> {
    let index = source.find(key)?;
    let rest = &source[index + key.len()..];
    let end = rest.find('"')?;
    rest[..end].trim().parse().ok()
}

fn intrinsic_size(path: &Path) -> (f64, f64) {
    let Ok(source) = fs::read_to_string(path) else {
        return (16.0, 16.0);
    };
    let head: String = source.chars().take(4096).collect();
    if let Some(index) = head.find("viewBox=\"") {
        let rest = &head[index + 9..];
        if let Some(end) = rest.find('"') {
            let numbers: Vec<f64> = rest[..end]
                .split_whitespace()
                .filter_map(|part| part.parse().ok())
                .collect();
            if numbers.len() == 4 && numbers[2] > 0.0 && numbers[3] > 0.0 {
                return (numbers[2], numbers[3]);
            }
        }
    }
    let width = parse_dimension(&head, "width=\"").unwrap_or(16.0);
    let height = parse_dimension(&head, "height=\"").unwrap_or(16.0);
    (width, height)
}

fn lookup_uncached(name: &str, size: i32, theme: &str) -> Option<SvgIcon> {
    let mut candidates = Vec::new();
    if Path::new(name).extension().is_some() {
        candidates.push(PathBuf::from(name));
    } else {
        candidates.push(PathBuf::from(format!("{name}.svg")));
        candidates.push(PathBuf::from(format!("{name}.png")));
        candidates.push(PathBuf::from(format!("{name}-symbolic.svg")));
    }
    for theme_name in theme_names(theme) {
        let root = PathBuf::from("/usr/share/icons").join(&theme_name);
        let Some(index) = theme_index(&root) else {
            continue;
        };
        let mut files: Vec<PathBuf> = Vec::new();
        for candidate in &candidates {
            if let Some(paths) = index.get(candidate) {
                files.extend(paths.iter().cloned());
            }
        }
        if files.is_empty() {
            continue;
        }
        files.sort();
        files.retain(|path| size_of_dir(path).is_some());
        files.sort_by_key(|path| {
            let icon_size = size_of_dir(path).unwrap_or(0);
            let size_score = if icon_size == 0 {
                500
            } else if icon_size >= size {
                icon_size - size
            } else {
                1000 + size - icon_size
            };
            let category = category_rank(path);
            let symbolic = path
                .file_name()
                .and_then(|value| value.to_str())
                .map(|value| value.ends_with("-symbolic.svg"))
                .unwrap_or(false);
            (symbolic, size_score, category, icon_size)
        });
        if let Some(path) = files.into_iter().next() {
            let (width, height) = intrinsic_size(&path);
            return Some(SvgIcon {
                path,
                width,
                height,
            });
        }
    }
    None
}

/// Look up an icon file in the active icon theme.
pub fn lookup(name: &str, size: i32) -> Option<SvgIcon> {
    let theme = env::var("TINSHELL_ICON_THEME").unwrap_or_else(|_| "breeze-dark".to_string());
    let cache = LOOKUP_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = (theme.clone(), name.to_string(), size);
    if let Some(found) = cache
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(&key)
    {
        return found.clone();
    }
    let found = lookup_uncached(name, size, &theme);
    cache
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(key, found.clone());
    found
}

/// Render a looked-up icon into `rect`.
pub fn draw_icon(canvas: &Canvas, rect: Rect, icon: &SvgIcon) {
    if rect.width <= 0.0 || rect.height <= 0.0 || icon.width <= 0.0 || icon.height <= 0.0 {
        return;
    }
    draw_svg_file(canvas, rect, &icon.path);
}
