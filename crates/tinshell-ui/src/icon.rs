//! Nerd Font glyph drawing and icon-theme lookup.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use cairo::Error as CairoError;
use tinshell_draw::{Canvas, GlyphExtents, Paint, TextStyleWeight};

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
