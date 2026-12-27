//! Annotated export path, composite rendering and PNG writing.

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};

use cairo::ImageSurface;
use tinshell_draw::{Canvas, Paint};
use tinshell_ui::ImageError;

use crate::tools::{Stroke, render_stroke};

/// Append `suffix` to the source file's stem and use the `.png` extension.
pub fn export_path(source: &Path, suffix: &str) -> PathBuf {
    export_path_for(source, suffix, false)
}

/// Append `suffix` to the source file's stem, using `.gif` for an animated
/// GIF document and `.png` otherwise.
pub fn export_path_for(source: &Path, suffix: &str, animated: bool) -> PathBuf {
    let base = source
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let stem = strip_extension(&base);
    let extension = if animated { "gif" } else { "png" };
    let name = format!("{stem}{suffix}.{extension}");
    match source.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(name),
        _ => PathBuf::from(name),
    }
}

fn strip_extension(name: &str) -> &str {
    match name.rfind('.') {
        Some(index) if index + 1 < name.len() => &name[..index],
        _ => name,
    }
}

/// Failures while rendering or writing an annotated image.
#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    #[error("{0}")]
    NoImage(String),
    #[error("cannot render composite: {0}")]
    Cairo(String),
    #[error("io failed: {0}")]
    Io(String),
}

/// Draw strokes directly over an existing premultiplied image surface.
pub fn render_strokes_over_surface(
    surface: &ImageSurface,
    strokes: &[Stroke],
) -> Result<(), ExportError> {
    if surface.width() <= 0 || surface.height() <= 0 {
        return Err(ExportError::Cairo("empty image surface".to_string()));
    }
    let cr = cairo::Context::new(surface).map_err(|error| ExportError::Cairo(error.to_string()))?;
    let canvas = Canvas::new(&cr);
    for stroke in strokes {
        render_stroke(&canvas, stroke, 1.0);
    }
    surface.flush();
    Ok(())
}

/// Render the source image with every stroke at full resolution.
pub fn render_composite(
    image: &ImageSurface,
    strokes: &[Stroke],
) -> Result<ImageSurface, ExportError> {
    let width = image.width();
    let height = image.height();
    if width <= 0 || height <= 0 {
        return Err(ExportError::Cairo("empty image surface".to_string()));
    }
    if strokes.is_empty() {
        return Ok(image.clone());
    }
    let (surface, cr) = Canvas::new_surface(width, height)
        .map_err(|error| ExportError::Cairo(error.to_string()))?;
    {
        let canvas = Canvas::new(&cr);
        canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
        let _ = cr.set_source_surface(image, 0.0, 0.0);
        let _ = cr.paint();
        for stroke in strokes {
            render_stroke(&canvas, stroke, 1.0);
        }
    }
    surface.flush();
    Ok(surface)
}

/// Encode a surface as PNG bytes.
pub fn encode_png(surface: &ImageSurface) -> Result<Vec<u8>, ExportError> {
    let mut bytes = Vec::new();
    surface
        .write_to_png(&mut bytes)
        .map_err(|error| ExportError::Cairo(error.to_string()))?;
    Ok(bytes)
}

/// Write a surface to `path` as PNG.
pub fn write_png(surface: &ImageSurface, path: &Path) -> Result<(), ExportError> {
    let mut file = File::create(path).map_err(|error| ExportError::Io(error.to_string()))?;
    surface
        .write_to_png(&mut file)
        .map_err(|error| ExportError::Cairo(error.to_string()))?;
    file.flush()
        .map_err(|error| ExportError::Io(error.to_string()))
}

/// Decode a still image file for one editor window.
pub fn load_image(path: &Path) -> Result<ImageSurface, ImageError> {
    tinshell_ui::load_still(path)
}

/// Render and write the annotated composite to `path`.
pub fn write_composite(
    image: &ImageSurface,
    strokes: &[Stroke],
    path: &Path,
) -> Result<(), ExportError> {
    let composite = render_composite(image, strokes)?;
    write_png(&composite, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_draw::{Paint, Rect};
    use tinshell_ui::{HeadlessSurface, RenderTarget};

    #[test]
    fn export_path_for_uses_gif_for_animated_documents() {
        assert_eq!(
            export_path_for(Path::new("/tmp/loop.gif"), "-annotated", true),
            PathBuf::from("/tmp/loop-annotated.gif")
        );
        assert_eq!(
            export_path_for(Path::new("/tmp/shot.png"), "-annotated", false),
            PathBuf::from("/tmp/shot-annotated.png")
        );
    }

    #[test]
    fn export_path_replaces_extension_with_annotated_png() {
        assert_eq!(
            export_path(Path::new("/tmp/shot.jpg"), "-annotated"),
            PathBuf::from("/tmp/shot-annotated.png")
        );
        assert_eq!(
            export_path(Path::new("capture.png"), "-annotated"),
            PathBuf::from("capture-annotated.png")
        );
        assert_eq!(
            export_path(Path::new("/tmp/photo.v2.webp"), "-x"),
            PathBuf::from("/tmp/photo.v2-x.png")
        );
        assert_eq!(
            export_path(Path::new("/tmp/.bashrc"), "-a"),
            PathBuf::from("/tmp/-a.png")
        );
        assert_eq!(
            export_path(Path::new("/tmp/name."), "-a"),
            PathBuf::from("/tmp/name.-a.png")
        );
    }

    fn fixture(width: f64, height: f64) -> ImageSurface {
        HeadlessSurface::render(RenderTarget::new(width, height, 1.0), |canvas| {
            canvas.fill_rect(
                Rect::new(0.0, 0.0, width, height),
                Paint::from_rgb8(20, 40, 60, 1.0),
            );
            canvas.fill_rect(
                Rect::new(2.0, 2.0, 4.0, 4.0),
                Paint::from_rgb8(200, 100, 50, 1.0),
            );
        })
        .unwrap()
    }

    fn pixel(surface: &ImageSurface, x: i32, y: i32) -> (u8, u8, u8, u8) {
        let stride = surface.stride();
        let mut out = (0, 0, 0, 0);
        let _ = surface.with_data(|data| {
            let offset = (y * stride + x * 4) as usize;
            out = (
                data[offset + 2],
                data[offset + 1],
                data[offset],
                data[offset + 3],
            );
        });
        out
    }

    #[test]
    fn composite_preserves_image_and_draws_strokes() {
        let image = fixture(16.0, 12.0);
        let strokes = vec![Stroke::Rect {
            colour: "#ff0000".into(),
            width: 2.0,
            from: [2.0, 2.0],
            to: [10.0, 10.0],
            ellipse: false,
        }];
        let composite = render_composite(&image, &strokes).unwrap();
        assert_eq!((composite.width(), composite.height()), (16, 12));
        assert_eq!(pixel(&composite, 6, 2), (255, 0, 0, 255));
        assert_eq!(pixel(&composite, 6, 6), (20, 40, 60, 255));
        assert_eq!(pixel(&composite, 3, 3), (200, 100, 50, 255));
    }

    #[test]
    fn png_round_trip_preserves_pixels_and_composited_strokes() {
        let dir =
            std::env::temp_dir().join(format!("tinshell-annotate-export-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("source.png");
        write_png(&fixture(16.0, 12.0), &source).unwrap();
        let loaded = load_image(&source).unwrap();
        assert_eq!((loaded.width(), loaded.height()), (16, 12));
        let out = dir.join("source-annotated.png");
        write_composite(
            &loaded,
            &[Stroke::Freehand {
                colour: "#00ff00".into(),
                width: 2.0,
                points: vec![[1.0, 10.0], [14.0, 10.0]],
                highlighter: false,
            }],
            &out,
        )
        .unwrap();
        let written = load_image(&out).unwrap();
        assert_eq!(pixel(&written, 8, 10), (0, 255, 0, 255));
        assert_eq!(pixel(&written, 3, 3), (200, 100, 50, 255));
        let bytes = std::fs::read(&out).unwrap();
        assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G']));
        let reencoded = encode_png(&written).unwrap();
        assert!(reencoded.starts_with(&[0x89, b'P', b'N', b'G']));
        let _ = std::fs::remove_dir_all(dir);
    }
}
