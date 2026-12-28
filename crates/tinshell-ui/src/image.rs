//! Still-image decoding and drawing onto Cairo canvases.

use std::fs;
use std::io::Cursor;
use std::path::Path;

use cairo::{Format, ImageSurface, Matrix};
use tinshell_draw::{Canvas, Rect};

pub use crate::gpu_image::warm_gpu_images;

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

/// Scale a surface to fit `max_width` by `max_height`, preserving aspect.
/// Mirrors the capped still loader: the input scales up to the bound as well as
/// down, so later display scaling samples the capped surface.
pub fn scale_to_fit(
    surface: &ImageSurface,
    max_width: i32,
    max_height: i32,
) -> Result<ImageSurface, ImageError> {
    let width = surface.width();
    let height = surface.height();
    if width <= 0 || height <= 0 || max_width <= 0 || max_height <= 0 {
        return Err(ImageError::Decode("empty image".to_string()));
    }
    let ratio =
        (f64::from(max_width) / f64::from(width)).min(f64::from(max_height) / f64::from(height));
    let new_width = (f64::from(width) * ratio).round().max(1.0) as i32;
    let new_height = (f64::from(height) * ratio).round().max(1.0) as i32;
    if new_width == width && new_height == height {
        return Ok(surface.clone());
    }
    let out = ImageSurface::create(Format::ARgb32, new_width, new_height)
        .map_err(|error| ImageError::Decode(error.to_string()))?;
    {
        let cr =
            cairo::Context::new(&out).map_err(|error| ImageError::Decode(error.to_string()))?;
        let pattern = cairo::SurfacePattern::create(surface);
        pattern.set_extend(cairo::Extend::Pad);
        pattern.set_filter(cairo::Filter::Bilinear);
        pattern.set_matrix(cairo::Matrix::new(
            f64::from(width) / f64::from(new_width),
            0.0,
            0.0,
            f64::from(height) / f64::from(new_height),
            0.0,
            0.0,
        ));
        let _ = cr.set_source(&pattern);
        let _ = cr.paint();
    }
    out.flush();
    Ok(out)
}

#[allow(unsafe_code)]
mod pixbuf {
    use std::ffi::{c_char, c_int, c_void};

    // SAFETY: these declarations match the public gdk-pixbuf C symbols
    // exported by the linked library.
    #[link(name = "gdk_pixbuf-2.0")]
    unsafe extern "C" {
        pub fn gdk_pixbuf_new_from_file_at_scale(
            filename: *const c_char,
            width: c_int,
            height: c_int,
            preserve_aspect_ratio: c_int,
            error: *mut *mut c_void,
        ) -> *mut c_void;
        pub fn gdk_pixbuf_get_width(pixbuf: *const c_void) -> c_int;
        pub fn gdk_pixbuf_get_height(pixbuf: *const c_void) -> c_int;
        pub fn gdk_pixbuf_get_rowstride(pixbuf: *const c_void) -> c_int;
        pub fn gdk_pixbuf_get_n_channels(pixbuf: *const c_void) -> c_int;
        pub fn gdk_pixbuf_get_pixels(pixbuf: *const c_void) -> *const u8;
    }
    // SAFETY: these declarations match the public GObject C symbols exported
    // by the linked library.
    #[link(name = "gobject-2.0")]
    unsafe extern "C" {
        pub fn g_object_unref(object: *mut c_void);
    }
}

/// Read one still image file capped to a bounding box, like the shared loader
/// the notification card uses for artwork slots.
#[allow(unsafe_code)]
pub fn load_still_capped(
    path: &Path,
    max_width: i32,
    max_height: i32,
) -> Result<ImageSurface, ImageError> {
    let filename = std::ffi::CString::new(path.to_string_lossy().as_bytes())
        .map_err(|error| ImageError::Io(error.to_string()))?;
    // SAFETY: the path is a valid C string for the call, and the borrow of the
    // returned pixbuf ends after its pixels are copied below.
    unsafe {
        let handle = pixbuf::gdk_pixbuf_new_from_file_at_scale(
            filename.as_ptr(),
            max_width,
            max_height,
            1,
            std::ptr::null_mut(),
        );
        if !handle.is_null() {
            let width = pixbuf::gdk_pixbuf_get_width(handle) as i32;
            let height = pixbuf::gdk_pixbuf_get_height(handle) as i32;
            let stride_in = pixbuf::gdk_pixbuf_get_rowstride(handle) as usize;
            let channels = pixbuf::gdk_pixbuf_get_n_channels(handle) as usize;
            // SAFETY: handle is a non-null pixbuf from the call above and the
            // getter only reads its dimensions, stride and pixel pointer.
            let pixels = pixbuf::gdk_pixbuf_get_pixels(handle);
            let result = (|| -> Result<ImageSurface, ImageError> {
                if width <= 0 || height <= 0 || pixels.is_null() {
                    return Err(ImageError::Decode("empty pixbuf".to_string()));
                }
                let stride = Format::ARgb32
                    .stride_for_width(width as u32)
                    .map_err(|error| ImageError::Decode(error.to_string()))?;
                let mut data = vec![0u8; stride as usize * height as usize];
                let source = std::slice::from_raw_parts(pixels, stride_in * height as usize);
                let width_usize = width as usize;
                let dst_stride = stride as usize;
                for y in 0..height as usize {
                    let src_row = &source[y * stride_in..y * stride_in + width_usize * channels];
                    let dst_row = &mut data[y * dst_stride..y * dst_stride + width_usize * 4];
                    for (src, dst) in src_row
                        .chunks_exact(channels)
                        .take(width_usize)
                        .zip(dst_row.chunks_exact_mut(4))
                    {
                        let (r, g, b, a) = if channels >= 4 {
                            (src[0], src[1], src[2], src[3])
                        } else {
                            (src[0], src[1], src[2], 255)
                        };
                        let (r, g, b) = if a == 255 {
                            (r, g, b)
                        } else if a == 0 {
                            (0, 0, 0)
                        } else {
                            (
                                premultiply_channel(r, a),
                                premultiply_channel(g, a),
                                premultiply_channel(b, a),
                            )
                        };
                        if cfg!(target_endian = "little") {
                            dst[0] = b;
                            dst[1] = g;
                            dst[2] = r;
                            dst[3] = a;
                        } else {
                            dst[0] = a;
                            dst[1] = r;
                            dst[2] = g;
                            dst[3] = b;
                        }
                    }
                }
                ImageSurface::create_for_data(data, Format::ARgb32, width, height, stride)
                    .map_err(|error| ImageError::Decode(error.to_string()))
            })();
            pixbuf::g_object_unref(handle);
            return result;
        }
    }
    let surface = load_still(path)?;
    scale_to_fit(&surface, max_width, max_height)
}

/// Premultiply one 8-bit colour channel by an alpha value.
pub fn premultiply_channel(channel: u8, alpha: u8) -> u8 {
    ((u32::from(channel) * u32::from(alpha) + 127) / 255) as u8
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
    for (src, dst) in rgba.as_raw().chunks_exact(4).zip(data.chunks_exact_mut(4)) {
        let (r, g, b, a) = (src[0], src[1], src[2], src[3]);
        let (r, g, b) = if a == 255 {
            (r, g, b)
        } else if a == 0 {
            (0, 0, 0)
        } else {
            (
                premultiply_channel(r, a),
                premultiply_channel(g, a),
                premultiply_channel(b, a),
            )
        };
        if cfg!(target_endian = "little") {
            dst[0] = b;
            dst[1] = g;
            dst[2] = r;
            dst[3] = a;
        } else {
            dst[0] = a;
            dst[1] = r;
            dst[2] = g;
            dst[3] = b;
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
    if crate::gpu_image::try_paint_region(canvas, surface, source, dest, alpha) {
        return;
    }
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
    paint_pattern(canvas, &pattern, dest, alpha);
}

/// Paint a decoded surface with an explicit user-space pattern matrix into
/// `dest`, clipping to the destination and any active Cairo clip.
pub fn paint_image_with_matrix(
    canvas: &Canvas,
    surface: &ImageSurface,
    matrix: Matrix,
    dest: Rect,
    alpha: f64,
) {
    if dest.width <= 0.0 || dest.height <= 0.0 {
        return;
    }
    if crate::gpu_image::try_paint_region_matrix(canvas, surface, matrix, dest, alpha) {
        return;
    }
    let pattern = cairo::SurfacePattern::create(surface);
    pattern.set_extend(cairo::Extend::Pad);
    pattern.set_filter(cairo::Filter::Good);
    pattern.set_matrix(matrix);
    paint_pattern(canvas, &pattern, dest, alpha);
}

/// Paint straight RGBA pixels through the GPU image path when it is enabled
/// and the frame qualifies. Returns false when the caller must paint on CPU.
pub fn try_paint_rgba_gpu(
    canvas: &Canvas,
    width: u32,
    height: u32,
    rgba: &[u8],
    dest: Rect,
    alpha: f64,
) -> bool {
    crate::gpu_image::try_paint_straight_region(canvas, width, height, rgba, dest, alpha)
}

pub(crate) fn paint_pattern(
    canvas: &Canvas,
    pattern: &cairo::SurfacePattern,
    dest: Rect,
    alpha: f64,
) {
    let cr = canvas.context();
    let _ = cr.save();
    let _ = cr.set_source(pattern);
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
    fn surface_from_rgba_premultiplies_opaque_transparent_and_mid_alpha() {
        let image = image::RgbaImage::from_raw(
            3,
            1,
            vec![255, 128, 64, 255, 255, 128, 64, 0, 255, 128, 64, 128],
        )
        .unwrap();
        let surface = surface_from_rgba(&image).unwrap();
        surface.flush();
        let mut pixels = [0u32; 3];
        surface
            .with_data(|data| {
                for (index, pixel) in pixels.iter_mut().enumerate() {
                    let offset = index * 4;
                    *pixel = u32::from_ne_bytes(data[offset..offset + 4].try_into().unwrap());
                }
            })
            .unwrap();
        assert_eq!(pixels, [0xFF_FF_80_40, 0x00_00_00_00, 0x80_80_40_20]);
    }

    #[test]
    fn fit_rect_centres_matching_aspect_ratio() {
        let fitted = fit_rect(200.0, 100.0, Rect::new(0.0, 0.0, 100.0, 100.0));
        assert_eq!(fitted, Rect::new(0.0, 25.0, 100.0, 50.0));
        let tall = fit_rect(100.0, 200.0, Rect::new(10.0, 10.0, 100.0, 100.0));
        assert_eq!(tall, Rect::new(35.0, 10.0, 50.0, 100.0));
    }
}
