//! Icon-theme lookup and svg rendering through librsvg.

use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use tinshell_ui::icon::draw_svg_file;
use tinshell_ui::{Canvas, CornerRadii, Paint, Rect};

const GENERIC_ICON_RESOURCE: &str = "/org/gtk/libgtk/icons/application-x-executable-symbolic.svg";

#[allow(unsafe_code)]
mod resource_ffi {
    use std::ffi::c_void;

    #[repr(C)]
    pub struct RsvgRectangle {
        pub x: f64,
        pub y: f64,
        pub width: f64,
        pub height: f64,
    }
    #[link(name = "gio-2.0")]
    unsafe extern "C" {
        pub fn g_resources_lookup_data(
            path: *const std::ffi::c_char,
            lookup_flags: i32,
            error: *mut *mut c_void,
        ) -> *mut c_void;
    }
    #[link(name = "glib-2.0")]
    unsafe extern "C" {
        pub fn g_bytes_get_data(bytes: *mut c_void, size: *mut usize) -> *const c_void;
        pub fn g_bytes_unref(bytes: *mut c_void);
    }
    #[link(name = "rsvg-2")]
    unsafe extern "C" {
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
    #[link(name = "gobject-2.0")]
    unsafe extern "C" {
        pub fn g_object_unref(object: *mut c_void);
    }
    #[link(name = "gtk-4")]
    unsafe extern "C" {
        pub fn gtk_init_check() -> i32;
    }
}

#[allow(unsafe_code)]
fn ensure_gtk_resources() {
    static READY: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    READY.get_or_init(|| {
        // SAFETY: gtk_init_check registers Gtk's embedded icon resources; a
        // missing display makes it return false without side effects.
        let _ = unsafe { resource_ffi::gtk_init_check() };
    });
}

type ThemeIndex = Arc<HashMap<PathBuf, Vec<PathBuf>>>;
type LookupCache = HashMap<(String, String, i32), Option<SvgIcon>>;
static RESOURCE_CACHE: OnceLock<Mutex<HashMap<String, Option<Vec<u8>>>>> = OnceLock::new();
static THEME_INDEXES: OnceLock<Mutex<HashMap<PathBuf, ThemeIndex>>> = OnceLock::new();
static LOOKUP_CACHE: OnceLock<Mutex<LookupCache>> = OnceLock::new();

#[allow(unsafe_code)]
fn gtk_resource_bytes(path: &str) -> Option<Vec<u8>> {
    let cache = RESOURCE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(found) = cache
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(path)
    {
        return found.clone();
    }
    let resource_path = std::ffi::CString::new(path).ok()?;
    // SAFETY: path is a valid C string and a null error pointer discards
    // lookup failures with a null result.
    ensure_gtk_resources();
    let output = unsafe {
        let bytes =
            resource_ffi::g_resources_lookup_data(resource_path.as_ptr(), 0, std::ptr::null_mut());
        if bytes.is_null() {
            None
        } else {
            let mut size = 0usize;
            let data = resource_ffi::g_bytes_get_data(bytes, &mut size);
            let output = if data.is_null() || size == 0 {
                None
            } else {
                Some(std::slice::from_raw_parts(data.cast::<u8>(), size).to_vec())
            };
            resource_ffi::g_bytes_unref(bytes);
            output
        }
    };
    cache
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(path.to_string(), output.clone());
    output
}

#[allow(unsafe_code)]
fn draw_svg_bytes(canvas: &Canvas, rect: Rect, data: &[u8]) {
    let cr = canvas.context();
    let _ = cr.save();
    cr.translate(rect.x, rect.y);
    let viewport = resource_ffi::RsvgRectangle {
        x: 0.0,
        y: 0.0,
        width: rect.width,
        height: rect.height,
    };
    // SAFETY: the SVG bytes stay alive for the call and the handle is released
    // before returning.
    unsafe {
        let handle = resource_ffi::rsvg_handle_new_from_data(
            data.as_ptr(),
            data.len(),
            std::ptr::null_mut(),
        );
        if !handle.is_null() {
            let _ = resource_ffi::rsvg_handle_render_document(
                handle,
                cr.to_raw_none().cast(),
                &viewport,
                std::ptr::null_mut(),
            );
            resource_ffi::g_object_unref(handle);
        }
    }
    let _ = cr.restore();
}

#[derive(Clone)]
pub struct SvgIcon {
    pub path: PathBuf,
    pub width: f64,
    pub height: f64,
}

/// Resolved header indicator icon for one notification card.
pub enum HeaderIcon {
    Svg(SvgIcon),
    Raster(PathBuf),
    None,
}

/// Resolve the card header icon the way v1 does: app_icon then desktop_entry
/// as theme names or existing files, a missing-icon fallback for a named but
/// unresolved icon, and the generic executable icon when no name is supplied.
pub fn resolve_header_icon(
    app_icon: &str,
    desktop_entry: &str,
    skip_path: Option<&str>,
    size: i32,
) -> HeaderIcon {
    let candidates = [app_icon, desktop_entry]
        .into_iter()
        .filter(|candidate| !candidate.is_empty() && Some(*candidate) != skip_path);
    for candidate in candidates {
        let path = Path::new(candidate);
        if path.is_file() {
            return HeaderIcon::Raster(path.to_path_buf());
        }
        if let Some(icon) = lookup(candidate, size) {
            return HeaderIcon::Svg(icon);
        }
        if let Some(icon) = lookup("image-missing", size) {
            return HeaderIcon::Svg(icon);
        }
    }
    if gtk_resource_bytes(GENERIC_ICON_RESOURCE).is_some() {
        return HeaderIcon::Svg(SvgIcon {
            path: PathBuf::from(GENERIC_ICON_RESOURCE),
            width: 16.0,
            height: 16.0,
        });
    }
    match lookup("application-x-executable-symbolic", size) {
        Some(icon) => HeaderIcon::Svg(icon),
        None => HeaderIcon::None,
    }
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
    for ancestor in path.ancestors().skip(1) {
        let Some(name) = ancestor.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if name == "scalable" || name == "symbolic" {
            return Some(0);
        }
        if name.parse::<u32>().is_ok() {
            return name.parse().ok();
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
    let theme_dirs = theme_names(theme);
    let roots = theme_dirs
        .iter()
        .map(|theme| PathBuf::from("/usr/share/icons").join(theme));
    for root in roots {
        let Some(index) = theme_index(&root) else {
            continue;
        };
        let mut files = Vec::new();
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

/// Build icon-theme indexes in the background before the first centre frame.
pub(crate) fn prewarm() {
    let theme = env::var("TINSHELL_ICON_THEME").unwrap_or_else(|_| "breeze-dark".to_string());
    for name in theme_names(&theme) {
        let root = PathBuf::from("/usr/share/icons").join(&name);
        let _ = theme_index(&root);
    }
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

fn symbolic_tint(icon: &SvgIcon) -> Option<Paint> {
    if icon.path.to_str() == Some(GENERIC_ICON_RESOURCE) {
        return Some(Paint::new(190.0 / 255.0, 190.0 / 255.0, 190.0 / 255.0, 1.0));
    }
    let name = icon.path.file_name()?.to_str()?;
    if name.contains("-symbolic") {
        Some(Paint::new(190.0 / 255.0, 190.0 / 255.0, 190.0 / 255.0, 1.0))
    } else {
        None
    }
}

/// Render a looked-up icon into `rect`.
pub fn draw_icon(canvas: &Canvas, rect: Rect, icon: &SvgIcon) {
    if rect.width <= 0.0 || rect.height <= 0.0 || icon.width <= 0.0 || icon.height <= 0.0 {
        return;
    }
    let resource = icon
        .path
        .to_str()
        .filter(|path| path.starts_with("/org/gtk/"))
        .and_then(gtk_resource_bytes);
    if let Some(data) = resource.as_deref() {
        let source = String::from_utf8_lossy(data)
            .replace("rgb(0,0,0)", "rgb(190,190,190)")
            .replace(" gpa:stroke=\"foreground\"", "");
        draw_svg_bytes(canvas, rect, source.as_bytes());
        return;
    }
    if let Some(tint) = symbolic_tint(icon) {
        let cr = canvas.context();
        let _ = cr.save();
        cr.push_group();
        if let Some(data) = resource.as_deref() {
            draw_svg_bytes(canvas, rect, data);
        } else {
            draw_svg_file(canvas, rect, &icon.path);
        }
        if let Ok(pattern) = cr.pop_group() {
            cr.set_source_rgba(tint.r, tint.g, tint.b, tint.a);
            let _ = cr.mask(&pattern);
        }
        let _ = cr.restore();
        return;
    }
    draw_svg_file(canvas, rect, &icon.path);
}

/// Draw a resolved header icon clipped to a circle.
pub fn draw_header_icon(canvas: &Canvas, rect: Rect, icon: &HeaderIcon) {
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return;
    }
    let cr = canvas.context();
    let _ = cr.save();
    canvas.gsk_rounded_rect_path(rect, CornerRadii::uniform(rect.width / 2.0));
    cr.clip();
    match icon {
        HeaderIcon::Svg(svg) => draw_icon(canvas, rect, svg),
        HeaderIcon::Raster(path) => {
            if let Ok(surface) = crate::image_cache::load_still_capped(path, 36, 36) {
                let width = f64::from(surface.width());
                let height = f64::from(surface.height());
                let side = width.min(height);
                let source =
                    tinshell_ui::Rect::new((width - side) / 2.0, (height - side) / 2.0, side, side);
                tinshell_ui::image::paint_image_region(canvas, &surface, source, rect, 1.0);
            }
        }
        HeaderIcon::None => {}
    }
    let _ = cr.restore();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svg_path(icon: HeaderIcon) -> Option<PathBuf> {
        match icon {
            HeaderIcon::Svg(icon) => Some(icon.path),
            HeaderIcon::Raster(path) => Some(path),
            HeaderIcon::None => None,
        }
    }

    #[test]
    fn header_icons_resolve_theme_desktop_file_and_fallbacks() {
        assert_eq!(
            svg_path(resolve_header_icon("", "", None, 18)),
            Some(PathBuf::from(GENERIC_ICON_RESOURCE))
        );
        let firefox = svg_path(resolve_header_icon("firefox", "", None, 18)).unwrap();
        assert_eq!(
            firefox.file_name().and_then(|name| name.to_str()),
            Some("firefox.svg")
        );
        let desktop = svg_path(resolve_header_icon("", "firefox", None, 18)).unwrap();
        assert_eq!(
            desktop.file_name().and_then(|name| name.to_str()),
            Some("firefox.svg")
        );
        let missing = svg_path(resolve_header_icon("missing-icon-name", "", None, 18)).unwrap();
        assert_eq!(
            missing.file_name().and_then(|name| name.to_str()),
            Some("image-missing.svg")
        );
        let file = format!(
            "{}/../../harness/fixtures/clipboard/fixture-image.png",
            env!("CARGO_MANIFEST_DIR")
        );
        match resolve_header_icon(&file, "", None, 18) {
            HeaderIcon::Raster(path) => assert_eq!(path, PathBuf::from(&file)),
            _ => panic!("existing app icon file should resolve as raster artwork"),
        }
        match resolve_header_icon(&file, "firefox", Some(&file), 18) {
            HeaderIcon::Svg(icon) => {
                assert_eq!(
                    icon.path.file_name().and_then(|name| name.to_str()),
                    Some("firefox.svg")
                );
            }
            _ => panic!("skipped image path should fall through to the desktop entry"),
        }
    }
}
