//! Still-image decoding and drawing onto Cairo canvases.

use std::fs;
use std::io::Cursor;
use std::path::Path;

use cairo::{Format, ImageSurface};
use tinshell_draw::{Canvas, Rect};

/// Image decode or load failure.
#[derive(Debug, thiserror::Error)]
pub enum ImageError {
    #[error("image io failed: {0}")]
    Io(String),
    #[error("image decode failed: {0}")]
    Decode(String),
    #[error("unsupported image format")]
    Unsupported,
}

/// Decode a PNG, JPEG or GIF still image into an ARGB32 surface. PNG bytes go
/// through Cairo's decoder; other formats decode through the image crate.
pub fn decode_still(bytes: &[u8]) -> Result<ImageSurface, ImageError> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        return ImageSurface::create_from_png(&mut Cursor::new(bytes))
            .map_err(|error| ImageError::Decode(error.to_string()));
    }
    let decoded =
        image::load_from_memory(bytes).map_err(|error| ImageError::Decode(error.to_string()))?;
    surface_from_rgba(&decoded.to_rgba8())
}

/// Read and decode one still image file.
pub fn load_still(path: &Path) -> Result<ImageSurface, ImageError> {
    let bytes = fs::read(path).map_err(|error| ImageError::Io(error.to_string()))?;
    decode_still(&bytes)
}

fn surface_from_rgba(rgba: &image::RgbaImage) -> Result<ImageSurface, ImageError> {
    let (width, height) = rgba.dimensions();
    if width == 0 || height == 0 {
        return Err(ImageError::Decode("empty image".to_string()));
    }
    let stride = Format::ARgb32
        .stride_for_width(width)
        .map_err(|error| ImageError::Decode(error.to_string()))?;
    let mut data = vec![0u8; stride as usize * height as usize];
    for (index, pixel) in rgba.pixels().enumerate() {
        let [r, g, b, a] = pixel.0;
        let premultiply = |channel: u8| ((u32::from(channel) * u32::from(a) + 127) / 255) as u8;
        let (r, g, b) = (premultiply(r), premultiply(g), premultiply(b));
        let offset = index * 4;
        if cfg!(target_endian = "little") {
            data[offset] = b;
            data[offset + 1] = g;
            data[offset + 2] = r;
            data[offset + 3] = a;
        } else {
            data[offset] = a;
            data[offset + 1] = r;
            data[offset + 2] = g;
            data[offset + 3] = b;
        }
    }
    ImageSurface::create_for_data(data, Format::ARgb32, width as i32, height as i32, stride)
        .map_err(|error| ImageError::Decode(error.to_string()))
}

/// Fit a source aspect ratio inside `dest`, centring the result.
pub fn fit_rect(source_width: f64, source_height: f64, dest: Rect) -> Rect {
    if source_width <= 0.0 || source_height <= 0.0 || dest.width <= 0.0 || dest.height <= 0.0 {
        return Rect::new(dest.x, dest.y, 0.0, 0.0);
    }
    let scale = (dest.width / source_width).min(dest.height / source_height);
    let width = source_width * scale;
    let height = source_height * scale;
    Rect::new(
        dest.x + (dest.width - width) / 2.0,
        dest.y + (dest.height - height) / 2.0,
        width,
        height,
    )
}

/// Paint a decoded surface into `dest`, clipping to the destination and
/// scaling the full source image.
pub fn paint_image(canvas: &Canvas, surface: &ImageSurface, dest: Rect, alpha: f64) {
    let source = Rect::new(
        0.0,
        0.0,
        f64::from(surface.width()),
        f64::from(surface.height()),
    );
    paint_image_region(canvas, surface, source, dest, alpha);
}

/// Paint a source region of a decoded surface into `dest`.
pub fn paint_image_region(
    canvas: &Canvas,
    surface: &ImageSurface,
    source: Rect,
    dest: Rect,
    alpha: f64,
) {
    if source.width <= 0.0 || source.height <= 0.0 || dest.width <= 0.0 || dest.height <= 0.0 {
        return;
    }
    let cr = canvas.context();
    let _ = cr.save();
    let sx = source.width / dest.width;
    let sy = source.height / dest.height;
    let pattern = cairo::SurfacePattern::create(surface);
    pattern.set_extend(cairo::Extend::Pad);
    pattern.set_matrix(cairo::Matrix::new(
        sx,
        0.0,
        0.0,
        sy,
        source.x - dest.x * sx,
        source.y - dest.y * sy,
    ));
    let _ = cr.set_source(&pattern);
    cr.new_path();
    cr.rectangle(dest.x, dest.y, dest.width, dest.height);
    if alpha >= 1.0 {
        let _ = cr.fill();
    } else {
        cr.clip();
        let _ = cr.paint_with_alpha(alpha.clamp(0.0, 1.0));
    }
    let _ = cr.restore();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::headless::{HeadlessSurface, RenderTarget};
    use tinshell_draw::Paint;

    fn pixel(surface: &ImageSurface, x: i32, y: i32) -> (u8, u8, u8, u8) {
        let mut out = (0, 0, 0, 0);
        let stride = surface.stride();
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
    fn png_decodes_to_the_rendered_pixels() {
        let bytes = HeadlessSurface::render_png(RenderTarget::new(2.0, 2.0, 1.0), |canvas| {
            canvas.fill_rect(
                Rect::new(0.0, 0.0, 2.0, 2.0),
                Paint::new(1.0, 0.0, 0.0, 1.0),
            );
        })
        .unwrap();
        let surface = decode_still(&bytes).unwrap();
        assert_eq!((surface.width(), surface.height()), (2, 2));
        assert_eq!(pixel(&surface, 1, 1), (255, 0, 0, 255));
    }

    #[test]
    fn bad_bytes_and_missing_files_report_decode_and_io_errors() {
        assert!(matches!(
            decode_still(b"not an image"),
            Err(ImageError::Decode(_))
        ));
        let missing = Path::new("/tmp/tinshell-ui-no-such-still.png");
        assert!(matches!(load_still(missing), Err(ImageError::Io(_))));
    }

    #[test]
    fn fit_rect_centres_matching_aspect_ratio() {
        let fitted = fit_rect(200.0, 100.0, Rect::new(0.0, 0.0, 100.0, 100.0));
        assert_eq!(fitted, Rect::new(0.0, 25.0, 100.0, 50.0));
        let tall = fit_rect(100.0, 200.0, Rect::new(10.0, 10.0, 100.0, 100.0));
        assert_eq!(tall, Rect::new(35.0, 10.0, 50.0, 100.0));
    }
}
