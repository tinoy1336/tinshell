//! Notification header icon resolution and painting over the shared icon lookup.

use std::path::{Path, PathBuf};

use tinshell_ui::icon::{
    SvgIcon, draw_svg_bytes, draw_svg_file, gtk_resource_bytes, lookup_svg_icon,
};
use tinshell_ui::{Canvas, CornerRadii, Paint, Rect};

const GENERIC_ICON_RESOURCE: &str = "/org/gtk/libgtk/icons/application-x-executable-symbolic.svg";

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
        if let Some(icon) = lookup_svg_icon(candidate, size) {
            return HeaderIcon::Svg(icon);
        }
        if let Some(icon) = lookup_svg_icon("image-missing", size) {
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
    match lookup_svg_icon("application-x-executable-symbolic", size) {
        Some(icon) => HeaderIcon::Svg(icon),
        None => HeaderIcon::None,
    }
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
        draw_svg_file(canvas, rect, &icon.path);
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
        let headset = svg_path(resolve_header_icon("audio-headphones", "", None, 18)).unwrap();
        assert_eq!(
            headset.file_name().and_then(|name| name.to_str()),
            Some("audio-headphones.svg")
        );
        let desktop = svg_path(resolve_header_icon("", "audio-headphones", None, 18)).unwrap();
        assert_eq!(
            desktop.file_name().and_then(|name| name.to_str()),
            Some("audio-headphones.svg")
        );
        let missing = svg_path(resolve_header_icon("missing-icon-name", "", None, 18)).unwrap();
        assert_eq!(
            missing.file_name().and_then(|name| name.to_str()),
            Some("image-missing.svg")
        );
        let file = format!("{}/testdata/fixture-image.png", env!("CARGO_MANIFEST_DIR"));
        match resolve_header_icon(&file, "", None, 18) {
            HeaderIcon::Raster(path) => assert_eq!(path, PathBuf::from(&file)),
            _ => panic!("existing app icon file should resolve as raster artwork"),
        }
        match resolve_header_icon(&file, "audio-headphones", Some(&file), 18) {
            HeaderIcon::Svg(icon) => {
                assert_eq!(
                    icon.path.file_name().and_then(|name| name.to_str()),
                    Some("audio-headphones.svg")
                );
            }
            _ => panic!("skipped image path should fall through to the desktop entry"),
        }
    }
}
