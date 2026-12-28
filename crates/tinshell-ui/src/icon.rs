//! Nerd Font glyph drawing and icon-theme lookup.

use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use cairo::Error as CairoError;
use tinshell_draw::{Canvas, GlyphExtents, Paint, Rect, TextStyleWeight};

use crate::style::UiStyle;

/// Draw one icon glyph centred at `(cx, cy)` using toy-text ink metrics.
pub fn draw_icon(
    canvas: &Canvas,
    cx: f64,
    cy: f64,
    glyph: &str,
    style: &UiStyle,
    size: f64,
    colour: impl Into<Paint>,
) -> Result<GlyphExtents, CairoError> {
    canvas.draw_glyph(
        cx,
        cy,
        glyph,
        &tinshell_draw::GlyphStyle {
            family: &style.font_family,
            size_px: size,
            colour: colour.into(),
            weight: TextStyleWeight::Normal,
            shadow: None,
        },
    )
}

/// Icon roots from XDG data directories and the user/home icon folders.
pub fn icon_search_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(data_home) = env::var("XDG_DATA_HOME") {
        roots.push(PathBuf::from(data_home).join("icons"));
    } else if let Ok(home) = env::var("HOME") {
        roots.push(PathBuf::from(&home).join(".local/share/icons"));
        roots.push(PathBuf::from(home).join(".icons"));
    }
    roots.push(PathBuf::from("/usr/local/share/icons"));
    roots.push(PathBuf::from("/usr/share/icons"));
    roots.push(PathBuf::from("/usr/share/pixmaps"));
    roots
}

#[allow(unsafe_code)]
mod svg_ffi {
    use std::ffi::c_void;

    // SAFETY: these declarations match the public GTK4 and Gsk C symbols the
    // linked libraries export; pointers are only passed from matching objects.
    #[link(name = "gtk-4")]
    unsafe extern "C" {
        pub fn gtk_init_check() -> i32;
        pub fn gtk_svg_new_from_bytes(bytes: *mut c_void) -> *mut c_void;
        pub fn gdk_paintable_snapshot(
            paintable: *mut c_void,
            snapshot: *mut c_void,
            width: f64,
            height: f64,
        );
        pub fn gtk_snapshot_new() -> *mut c_void;
        pub fn gtk_snapshot_free_to_node(snapshot: *mut c_void) -> *mut c_void;
        pub fn gsk_render_node_draw(node: *mut c_void, cr: *mut c_void);
        pub fn gsk_render_node_unref(node: *mut c_void);
    }
    // SAFETY: these declarations match the public Gio C symbols exported by
    // the linked library.
    #[link(name = "gio-2.0")]
    unsafe extern "C" {
        pub fn g_resources_lookup_data(
            path: *const std::ffi::c_char,
            lookup_flags: i32,
            error: *mut *mut c_void,
        ) -> *mut c_void;
    }
    // SAFETY: these declarations match the public GLib C symbols exported by
    // the linked library.
    #[link(name = "glib-2.0")]
    unsafe extern "C" {
        pub fn g_bytes_get_data(bytes: *mut c_void, size: *mut usize) -> *const c_void;
        pub fn g_bytes_new(data: *const c_void, size: usize) -> *mut c_void;
        pub fn g_bytes_unref(bytes: *mut c_void);
    }
    // SAFETY: these declarations match the public GObject C symbols exported
    // by the linked library.
    #[link(name = "gobject-2.0")]
    unsafe extern "C" {
        pub fn g_object_unref(object: *mut c_void);
    }
    #[repr(C)]
    pub struct RsvgRectangle {
        pub x: f64,
        pub y: f64,
        pub width: f64,
        pub height: f64,
    }
    // SAFETY: these declarations match the public librsvg C symbols exported
    // by the linked library.
    #[link(name = "rsvg-2")]
    unsafe extern "C" {
        pub fn rsvg_handle_new_from_file(
            filename: *const std::ffi::c_char,
            error: *mut *mut c_void,
        ) -> *mut c_void;
        pub fn rsvg_handle_new_from_data(
            data: *const u8,
            len: usize,
            error: *mut *mut c_void,
        ) -> *mut c_void;
        pub fn rsvg_handle_render_document(
            handle: *mut c_void,
            cr: *mut c_void,
            viewport: *const RsvgRectangle,
            error: *mut *mut c_void,
        ) -> i32;
    }
}

/// Serializes all Gtk and Gsk calls because GTK keeps process-global,
/// non-thread-safe state. Render threads from one process must not enter it
/// concurrently.
static GTK_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

static RESOURCE_CACHE: std::sync::OnceLock<std::sync::Mutex<HashMap<String, Option<Vec<u8>>>>> =
    std::sync::OnceLock::new();

#[allow(unsafe_code)]
fn gtk_ready() -> bool {
    static READY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *READY.get_or_init(|| {
        // SAFETY: gtk_init_check only initializes GTK state and reports whether
        // a display was available.
        unsafe { svg_ffi::gtk_init_check() != 0 }
    })
}

/// Look up bytes from Gtk's compiled-in resources under the shared Gtk lock.
/// Resources are readable without a display, but the lookup still shares the
/// Gtk lock so it cannot overlap Gtk initialization or rendering.
#[allow(unsafe_code)]
pub fn gtk_resource_bytes(path: &str) -> Option<Vec<u8>> {
    let cache = RESOURCE_CACHE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    if let Some(found) = cache
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(path)
    {
        return found.clone();
    }
    let output = match std::ffi::CString::new(path) {
        Ok(resource_path) => {
            let guard = GTK_LOCK.lock().unwrap_or_else(|error| error.into_inner());
            let _ = gtk_ready();
            // SAFETY: resource_path is a valid C string, a null error pointer
            // discards lookup failures, and GTK_LOCK serializes GTK state.
            let output = unsafe {
                let bytes = svg_ffi::g_resources_lookup_data(
                    resource_path.as_ptr(),
                    0,
                    std::ptr::null_mut(),
                );
                if bytes.is_null() {
                    None
                } else {
                    let mut size = 0usize;
                    let data = svg_ffi::g_bytes_get_data(bytes, &mut size);
                    let output = if data.is_null() || size == 0 {
                        None
                    } else {
                        Some(std::slice::from_raw_parts(data.cast::<u8>(), size).to_vec())
                    };
                    svg_ffi::g_bytes_unref(bytes);
                    output
                }
            };
            drop(guard);
            output
        }
        Err(_) => None,
    };
    cache
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(path.to_string(), output.clone());
    output
}

#[allow(unsafe_code)]
fn draw_rsvg_file(canvas: &Canvas, rect: Rect, path: &Path) {
    let Ok(filename) = std::ffi::CString::new(path.to_string_lossy().as_bytes()) else {
        return;
    };
    let cr = canvas.context();
    let _ = cr.save();
    cr.translate(rect.x, rect.y);
    let viewport = svg_ffi::RsvgRectangle {
        x: 0.0,
        y: 0.0,
        width: rect.width,
        height: rect.height,
    };
    // SAFETY: the handle path is a valid string and the context is alive for
    // the call; the handle is released before returning.
    unsafe {
        let handle = svg_ffi::rsvg_handle_new_from_file(filename.as_ptr(), std::ptr::null_mut());
        if !handle.is_null() {
            let _ = svg_ffi::rsvg_handle_render_document(
                handle,
                cr.to_raw_none().cast(),
                &viewport,
                std::ptr::null_mut(),
            );
            svg_ffi::g_object_unref(handle);
        }
    }
    let _ = cr.restore();
}

/// Draw an SVG icon file through Gtk's vector renderer into `rect`.
/// Gtk rasterizes SVG files as Gsk paths, so the node is built from the same
/// GtkSvg paintable and drawn under the canvas transform.
#[allow(unsafe_code)]
pub fn draw_svg_file(canvas: &Canvas, rect: Rect, path: &Path) {
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return;
    }
    let Ok(data) = fs::read(path) else {
        return;
    };
    let guard = GTK_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    if !gtk_ready() {
        drop(guard);
        draw_rsvg_file(canvas, rect, path);
        return;
    }
    let cr = canvas.context();
    let _ = cr.save();
    cr.translate(rect.x, rect.y);
    // SAFETY: the bytes stay alive for the GBytes, GtkSvg refs it during the
    // call, and each created object is released before returning. GTK_LOCK is
    // held across every GTK call so only one thread enters GTK state.
    unsafe {
        let bytes = svg_ffi::g_bytes_new(data.as_ptr().cast(), data.len());
        let svg = svg_ffi::gtk_svg_new_from_bytes(bytes);
        svg_ffi::g_bytes_unref(bytes);
        if !svg.is_null() {
            let snapshot = svg_ffi::gtk_snapshot_new();
            svg_ffi::gdk_paintable_snapshot(svg, snapshot, rect.width, rect.height);
            let node = svg_ffi::gtk_snapshot_free_to_node(snapshot);
            if !node.is_null() {
                svg_ffi::gsk_render_node_draw(node, cr.to_raw_none().cast());
                svg_ffi::gsk_render_node_unref(node);
            }
            svg_ffi::g_object_unref(svg);
        }
    }
    let _ = cr.restore();
    drop(guard);
}

/// One resolved SVG icon path with its intrinsic size.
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

fn svg_category_rank(path: &Path) -> i32 {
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

fn svg_size_of_dir(path: &Path) -> Option<i32> {
    for ancestor in path.ancestors().skip(1) {
        let Some(name) = ancestor.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if name == "scalable" || name == "symbolic" {
            return Some(0);
        }
        if let Ok(size) = name.parse::<u32>() {
            return Some(size as i32);
        }
        let digits: String = name.chars().take_while(char::is_ascii_digit).collect();
        if !digits.is_empty() {
            return digits.parse().ok();
        }
    }
    None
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

fn svg_theme_names(theme: &str) -> Vec<String> {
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

fn lookup_svg_uncached(name: &str, size: i32, theme: &str) -> Option<SvgIcon> {
    let mut candidates = Vec::new();
    if Path::new(name).extension().is_some() {
        candidates.push(PathBuf::from(name));
    } else {
        candidates.push(PathBuf::from(format!("{name}.svg")));
        candidates.push(PathBuf::from(format!("{name}.png")));
        candidates.push(PathBuf::from(format!("{name}-symbolic.svg")));
    }
    for theme_name in svg_theme_names(theme) {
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
        files.retain(|path| svg_size_of_dir(path).is_some());
        files.sort_by_key(|path| {
            let icon_size = svg_size_of_dir(path).unwrap_or(0);
            let size_score = if icon_size == 0 {
                500
            } else if icon_size >= size {
                icon_size - size
            } else {
                1000 + size - icon_size
            };
            let category = svg_category_rank(path);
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

/// Look up an icon file in the active icon theme.
pub fn lookup_svg_icon(name: &str, size: i32) -> Option<SvgIcon> {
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
    let found = lookup_svg_uncached(name, size, &theme);
    cache
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(key, found.clone());
    found
}

/// Build icon-theme indexes before the first lookup.
pub fn prewarm_svg_icons() {
    let theme = env::var("TINSHELL_ICON_THEME").unwrap_or_else(|_| "breeze-dark".to_string());
    for name in svg_theme_names(&theme) {
        let root = PathBuf::from("/usr/share/icons").join(&name);
        let _ = theme_index(&root);
    }
}

/// Render a looked-up SVG icon into `rect` through the shared SVG renderer.
pub fn draw_svg_icon(canvas: &Canvas, rect: Rect, icon: &SvgIcon) {
    if rect.width <= 0.0 || rect.height <= 0.0 || icon.width <= 0.0 || icon.height <= 0.0 {
        return;
    }
    draw_svg_file(canvas, rect, &icon.path);
}

/// Render SVG bytes into `rect` through librsvg.
#[allow(unsafe_code)]
pub fn draw_svg_bytes(canvas: &Canvas, rect: Rect, data: &[u8]) {
    let cr = canvas.context();
    let _ = cr.save();
    cr.translate(rect.x, rect.y);
    let viewport = svg_ffi::RsvgRectangle {
        x: 0.0,
        y: 0.0,
        width: rect.width,
        height: rect.height,
    };
    // SAFETY: the SVG bytes stay alive for the call and the handle is released
    // before returning.
    unsafe {
        let handle =
            svg_ffi::rsvg_handle_new_from_data(data.as_ptr(), data.len(), std::ptr::null_mut());
        if !handle.is_null() {
            let _ = svg_ffi::rsvg_handle_render_document(
                handle,
                cr.to_raw_none().cast(),
                &viewport,
                std::ptr::null_mut(),
            );
            svg_ffi::g_object_unref(handle);
        }
    }
    let _ = cr.restore();
}

/// Find an icon file in the process icon roots.
pub fn find_icon(name: &str, size: i32) -> Option<PathBuf> {
    find_icon_in(name, size, &icon_search_roots())
}

/// Find an icon file under explicit icon roots. Theme directories are scanned
/// for the requested size, then scalable and symbolic directories.
/// `hicolor` and `Adwaita` are checked before other themes.
pub fn find_icon_in(name: &str, size: i32, roots: &[PathBuf]) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if Path::new(name).extension().is_some() {
        candidates.push(name.to_string());
    } else {
        candidates.push(format!("{name}.png"));
        candidates.push(format!("{name}.svg"));
        candidates.push(format!("{name}-symbolic.svg"));
    }
    for root in roots {
        for candidate in &candidates {
            let direct = root.join(candidate);
            if direct.is_file() {
                return Some(direct);
            }
        }
        let mut themes: Vec<PathBuf> = fs::read_dir(root)
            .ok()
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        themes.sort_by_key(|path| {
            let name = path
                .file_name()
                .map(|value| value.to_string_lossy().to_string())
                .unwrap_or_default();
            match name.as_str() {
                "hicolor" => 0,
                "Adwaita" => 1,
                _ => 2,
            }
        });
        for theme in themes {
            let size_dir = format!("{size}x{size}");
            let dirs = [
                theme.join(&size_dir).join("apps"),
                theme.join(format!("{size}x{size}@2")).join("apps"),
                theme.join("scalable").join("apps"),
                theme.join("symbolic").join("apps"),
            ];
            for dir in dirs {
                for candidate in &candidates {
                    let path = dir.join(candidate);
                    if path.is_file() {
                        return Some(path);
                    }
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_hicolor_and_pixmap_icons_in_explicit_roots() {
        let dir = std::env::temp_dir().join(format!("tinshell-ui-icons-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let app_dir = dir.join("root/hicolor/48x48/apps");
        fs::create_dir_all(&app_dir).unwrap();
        let icon = app_dir.join("demo-app.png");
        fs::write(&icon, b"fixture").unwrap();
        assert_eq!(
            find_icon_in("demo-app", 48, &[dir.join("root")]),
            Some(icon)
        );
        assert_eq!(find_icon_in("missing-app", 48, &[dir.join("root")]), None);
        let _ = fs::remove_dir_all(&dir);
    }
}
