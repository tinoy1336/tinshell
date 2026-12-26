//! Nerd Font glyph drawing and icon-theme lookup.

use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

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
        &style.font_family,
        size,
        colour,
        TextStyleWeight::Normal,
        None,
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
        pub fn g_bytes_new(data: *const c_void, size: usize) -> *mut c_void;
        pub fn g_bytes_unref(bytes: *mut c_void);
    }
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
    #[link(name = "rsvg-2")]
    unsafe extern "C" {
        pub fn rsvg_handle_new_from_file(
            filename: *const std::ffi::c_char,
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
///
/// Gtk 4.24 rasterizes SVG files as Gsk paths, so the node is built from the
/// same GtkSvg paintable and drawn under the canvas transform.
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
