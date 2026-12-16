//! Icon-theme lookup and svg rendering through librsvg.

use std::env;
use std::ffi::{CString, c_char, c_void};
use std::fs;
use std::path::{Path, PathBuf};

use tinshell_ui::{Canvas, Rect};

#[repr(C)]
struct RsvgRectangle {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[allow(unsafe_code)]
mod ffi {
    use super::{RsvgRectangle, c_char, c_void};
    #[link(name = "rsvg-2")]
    unsafe extern "C" {
        pub fn rsvg_handle_new_from_file(
            filename: *const c_char,
            error: *mut *mut c_void,
        ) -> *mut c_void;
        pub fn rsvg_handle_render_document(
            handle: *mut c_void,
            cr: *mut c_void,
            viewport: *const RsvgRectangle,
            error: *mut *mut c_void,
        ) -> i32;
    }
    #[link(name = "gobject-2.0")]
    unsafe extern "C" {
        pub fn g_object_unref(object: *mut c_void);
    }
}

pub struct SvgIcon {
    pub path: PathBuf,
    pub width: f64,
    pub height: f64,
}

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

fn collect_files(root: &Path, names: &[String], out: &mut Vec<PathBuf>) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if let Some(name) = path.file_name().and_then(|n| n.to_str())
                && names.iter().any(|candidate| candidate == name)
            {
                out.push(path.clone());
            }
        }
    }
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

/// Look up an icon file in the active icon theme.
pub fn lookup(name: &str, size: i32) -> Option<SvgIcon> {
    let theme = env::var("TINSHELL_ICON_THEME").unwrap_or_else(|_| "breeze-dark".to_string());
    let mut candidates = Vec::new();
    if Path::new(name).extension().is_some() {
        candidates.push(name.to_string());
    } else {
        candidates.push(format!("{name}.svg"));
        candidates.push(format!("{name}.png"));
        candidates.push(format!("{name}-symbolic.svg"));
    }
    let theme_dirs = theme_names(&theme);
    let roots = theme_dirs
        .iter()
        .map(|theme| PathBuf::from("/usr/share/icons").join(theme));
    for root in roots {
        let mut files = Vec::new();
        collect_files(&root, &candidates, &mut files);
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
        for path in files {
            if path.extension().and_then(|value| value.to_str()) == Some("svg") {
                let (width, height) = intrinsic_size(&path);
                return Some(SvgIcon {
                    path,
                    width,
                    height,
                });
            }
        }
    }
    None
}

/// Render a looked-up icon into `rect`.
#[allow(unsafe_code)]
pub fn draw_icon(canvas: &Canvas, rect: Rect, icon: &SvgIcon) {
    if rect.width <= 0.0 || rect.height <= 0.0 || icon.width <= 0.0 || icon.height <= 0.0 {
        return;
    }
    let Ok(filename) = CString::new(icon.path.to_string_lossy().as_bytes()) else {
        return;
    };
    let cr = canvas.context();
    let _ = cr.save();
    cr.translate(rect.x, rect.y);
    cr.scale(rect.width / icon.width, rect.height / icon.height);
    let viewport = RsvgRectangle {
        x: 0.0,
        y: 0.0,
        width: icon.width,
        height: icon.height,
    };
    let raw_cr = cr.to_raw_none().cast::<c_void>();
    // SAFETY: the handle is loaded from a valid path, the cairo context stays
    // alive for the call and the handle is unref'd before returning.
    unsafe {
        let handle = ffi::rsvg_handle_new_from_file(filename.as_ptr(), std::ptr::null_mut());
        if !handle.is_null() {
            let _ =
                ffi::rsvg_handle_render_document(handle, raw_cr, &viewport, std::ptr::null_mut());
            ffi::g_object_unref(handle);
        }
    }
    let _ = cr.restore();
}
