//! Canvas fit transform, image presentation and stroke overlay rendering.

use std::path::PathBuf;

use cairo::{ImageSurface, Matrix, SurfacePattern};
use tinshell_draw::{Canvas, Rect};

use crate::animation::Animation;
use crate::tools::Stroke;

/// A decoded source image bound to its file path.
#[derive(Clone)]
pub struct LoadedImage {
    pub path: PathBuf,
    pub surface: ImageSurface,
    /// Decoded GIF frames when the source is an animated GIF.
    pub animation: Option<Animation>,
}

impl LoadedImage {
    pub fn width(&self) -> f64 {
        f64::from(self.surface.width())
    }

    pub fn height(&self) -> f64 {
        f64::from(self.surface.height())
    }
}

/// Scaling and centring applied to an image inside the canvas body.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FitTransform {
    pub scale: f64,
    pub offset_x: f64,
    pub offset_y: f64,
}

/// Fit an image inside the canvas viewport with its aspect ratio preserved.
pub fn fit_transform(image_width: f64, image_height: f64, viewport: Rect) -> FitTransform {
    if image_width <= 0.0 || image_height <= 0.0 || viewport.width <= 0.0 || viewport.height <= 0.0
    {
        return FitTransform {
            scale: 0.0,
            offset_x: 0.0,
            offset_y: 0.0,
        };
    }
    let scale = (viewport.width / image_width).min(viewport.height / image_height);
    FitTransform {
        scale,
        offset_x: (viewport.width - image_width * scale) / 2.0,
        offset_y: (viewport.height - image_height * scale) / 2.0,
    }
}

/// Convert a window-local point into clamped image coordinates.
pub fn window_to_image(
    image_width: f64,
    image_height: f64,
    viewport: Rect,
    window_x: f64,
    window_y: f64,
) -> Option<[f64; 2]> {
    if image_width <= 0.0 || image_height <= 0.0 || viewport.width <= 0.0 || viewport.height <= 0.0
    {
        return None;
    }
    let transform = fit_transform(image_width, image_height, viewport);
    if transform.scale <= 0.0 {
        return None;
    }
    let local_x = window_x - viewport.x;
    let local_y = window_y - viewport.y;
    let ix = (local_x - transform.offset_x) / transform.scale;
    let iy = (local_y - transform.offset_y) / transform.scale;
    Some([ix.clamp(0.0, image_width), iy.clamp(0.0, image_height)])
}

/// Cached logical-coordinate recording of the bounds outline and strokes.
pub struct StrokeOverlayCache {
    key: OverlayKey,
    recording: cairo::RecordingSurface,
}

impl StrokeOverlayCache {
    pub fn recording(&self) -> &cairo::RecordingSurface {
        &self.recording
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct OverlayKey {
    viewport: [u64; 4],
    image: [u64; 2],
    scale: u64,
    strokes: u64,
}

fn strokes_hash(strokes: &[Stroke]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for stroke in strokes {
        match stroke {
            Stroke::Freehand {
                colour,
                width,
                points,
                highlighter,
            } => {
                0_u8.hash(&mut hasher);
                colour.hash(&mut hasher);
                width.to_bits().hash(&mut hasher);
                highlighter.hash(&mut hasher);
                points.len().hash(&mut hasher);
                for point in points {
                    point[0].to_bits().hash(&mut hasher);
                    point[1].to_bits().hash(&mut hasher);
                }
            }
            Stroke::Arrow {
                colour,
                width,
                from,
                to,
            } => {
                1_u8.hash(&mut hasher);
                colour.hash(&mut hasher);
                width.to_bits().hash(&mut hasher);
                for value in [from[0], from[1], to[0], to[1]] {
                    value.to_bits().hash(&mut hasher);
                }
            }
            Stroke::Rect {
                colour,
                width,
                from,
                to,
                ellipse,
            } => {
                2_u8.hash(&mut hasher);
                colour.hash(&mut hasher);
                width.to_bits().hash(&mut hasher);
                ellipse.hash(&mut hasher);
                for value in [from[0], from[1], to[0], to[1]] {
                    value.to_bits().hash(&mut hasher);
                }
            }
            Stroke::Text {
                colour,
                width,
                pos,
                text,
                font_size,
            } => {
                3_u8.hash(&mut hasher);
                colour.hash(&mut hasher);
                width.to_bits().hash(&mut hasher);
                pos[0].to_bits().hash(&mut hasher);
                pos[1].to_bits().hash(&mut hasher);
                text.hash(&mut hasher);
                font_size.to_bits().hash(&mut hasher);
            }
        }
    }
    hasher.finish()
}

fn build_overlay_recording(
    viewport: Rect,
    image_width: f64,
    image_height: f64,
    strokes: &[Stroke],
    transform: FitTransform,
) -> cairo::RecordingSurface {
    // Gtk.DrawingArea records its Cairo overlay at logical size and Gsk scales
    // the recording, so paths rasterize with those coordinates.
    let recording = cairo::RecordingSurface::create(cairo::Content::ColorAlpha, None)
        .expect("recording surface");
    let rec_cr = cairo::Context::new(&recording).expect("recording context");
    let overlay = Canvas::new(&rec_cr);
    rec_cr.rectangle(viewport.x, viewport.y, viewport.width, viewport.height);
    rec_cr.clip();
    rec_cr.translate(
        viewport.x + transform.offset_x,
        viewport.y + transform.offset_y,
    );
    rec_cr.scale(transform.scale, transform.scale);
    rec_cr.set_source_rgba(0.0, 0.0, 0.0, 0.12);
    rec_cr.set_line_width(1.0 / transform.scale);
    rec_cr.new_path();
    rec_cr.rectangle(0.0, 0.0, image_width, image_height);
    let _ = rec_cr.stroke();
    for stroke in strokes {
        crate::tools::render_stroke_with_context_scale(&overlay, stroke, 1.0, transform.scale);
    }
    recording
}

/// Rebuild the cached overlay only when the viewport, image size, fit scale or
/// stroke content changed. Returns true when a new recording was built.
pub fn ensure_overlay(
    cache: &mut Option<StrokeOverlayCache>,
    viewport: Rect,
    image_width: f64,
    image_height: f64,
    strokes: &[Stroke],
) -> bool {
    let transform = fit_transform(image_width, image_height, viewport);
    let key = OverlayKey {
        viewport: [
            viewport.x.to_bits(),
            viewport.y.to_bits(),
            viewport.width.to_bits(),
            viewport.height.to_bits(),
        ],
        image: [image_width.to_bits(), image_height.to_bits()],
        scale: transform.scale.to_bits(),
        strokes: strokes_hash(strokes),
    };
    if cache.as_ref().is_some_and(|entry| entry.key == key) {
        return false;
    }
    let recording =
        build_overlay_recording(viewport, image_width, image_height, strokes, transform);
    *cache = Some(StrokeOverlayCache { key, recording });
    true
}

/// Draw the image and its strokes into `viewport`.
///
/// The image pixels render through the fitted destination, while the bounds
/// outline and strokes replay under the same fit transform.
pub fn render_canvas(
    canvas: &Canvas,
    viewport: Rect,
    image: Option<&LoadedImage>,
    strokes: &[Stroke],
) -> f64 {
    render_canvas_with_overlay(canvas, viewport, image, strokes, None)
}

/// Draw the image and replay a prepared overlay recording when supplied.
pub fn render_canvas_with_overlay(
    canvas: &Canvas,
    viewport: Rect,
    image: Option<&LoadedImage>,
    strokes: &[Stroke],
    overlay: Option<&cairo::RecordingSurface>,
) -> f64 {
    render_canvas_with_frame(canvas, viewport, image, None, strokes, overlay)
}

/// Draw the displayed animation frame (or the still image when `frame_surface`
/// is absent) and replay a prepared stroke overlay recording.
pub fn render_canvas_with_frame(
    canvas: &Canvas,
    viewport: Rect,
    image: Option<&LoadedImage>,
    frame_surface: Option<&ImageSurface>,
    strokes: &[Stroke],
    overlay: Option<&cairo::RecordingSurface>,
) -> f64 {
    let Some(image) = image else {
        return 1.0;
    };
    let transform = fit_transform(image.width(), image.height(), viewport);
    if transform.scale <= 0.0 {
        return 1.0;
    }
    let picture_width = (image.width() * transform.scale).ceil().min(viewport.width);
    let picture_height = (image.height() * transform.scale)
        .ceil()
        .min(viewport.height);
    let dest = Rect::new(
        viewport.x + ((viewport.width - picture_width) / 2.0).floor(),
        viewport.y + ((viewport.height - picture_height) / 2.0).floor(),
        picture_width,
        picture_height,
    );
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(viewport.x, viewport.y, viewport.width, viewport.height);
    cr.clip();
    paint_fitted_image(cr, frame_surface.unwrap_or(&image.surface), dest);
    let fresh;
    let recording = match overlay {
        Some(recording) => recording,
        None => {
            fresh = build_overlay_recording(
                viewport,
                image.width(),
                image.height(),
                strokes,
                transform,
            );
            &fresh
        }
    };
    let _ = cr.set_source_surface(recording, 0.0, 0.0);
    let _ = cr.paint();
    let _ = cr.restore();
    transform.scale
}

/// Draw the fitted picture node: Gtk.Picture clips the texture to the
/// integer-rounded device bounds and extends the edge texels inside it.
fn paint_fitted_image(cr: &cairo::Context, surface: &ImageSurface, dest: Rect) {
    let device_scale = cr.matrix().xx();
    let clip_x = (dest.x * device_scale).floor() / device_scale;
    let clip_y = (dest.y * device_scale).floor() / device_scale;
    let clip_right = (dest.right() * device_scale).ceil() / device_scale;
    let clip_bottom = (dest.bottom() * device_scale).ceil() / device_scale;
    let _ = cr.save();
    cr.rectangle(clip_x, clip_y, clip_right - clip_x, clip_bottom - clip_y);
    cr.clip();
    let sx = f64::from(surface.width()) / dest.width;
    let sy = f64::from(surface.height()) / dest.height;
    let pattern = SurfacePattern::create(surface);
    pattern.set_extend(cairo::Extend::Pad);
    pattern.set_filter(cairo::Filter::Bilinear);
    pattern.set_matrix(Matrix::new(sx, 0.0, 0.0, sy, -dest.x * sx, -dest.y * sy));
    let _ = cr.set_source(&pattern);
    let _ = cr.paint();
    let _ = cr.restore();
}

fn rounded_path(cr: &cairo::Context, rect: Rect, radius: f64) {
    let r = radius.min(rect.width / 2.0).min(rect.height / 2.0);
    let x = rect.x;
    let y = rect.y;
    let w = rect.width;
    let h = rect.height;
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -std::f64::consts::FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, std::f64::consts::FRAC_PI_2);
    cr.arc(
        x + r,
        y + h - r,
        r,
        std::f64::consts::FRAC_PI_2,
        std::f64::consts::PI,
    );
    cr.arc(
        x + r,
        y + r,
        r,
        std::f64::consts::PI,
        3.0 * std::f64::consts::FRAC_PI_2,
    );
    cr.close_path();
}

/// Paint a `width` box-shadow-style ring flush inside a rounded box.
pub fn paint_inset_ring(
    canvas: &Canvas,
    rect: Rect,
    radius: f64,
    width: f64,
    colour: impl Into<tinshell_draw::Paint>,
) {
    let paint: tinshell_draw::Paint = colour.into();
    let cr = canvas.context();
    let _ = cr.save();
    cr.set_fill_rule(cairo::FillRule::EvenOdd);
    cr.set_source_rgba(paint.r, paint.g, paint.b, paint.a);
    rounded_path(cr, rect, radius);
    rounded_path(
        cr,
        Rect::new(
            rect.x + width,
            rect.y + width,
            (rect.width - 2.0 * width).max(0.0),
            (rect.height - 2.0 * width).max(0.0),
        ),
        (radius - width).max(0.0),
    );
    let _ = cr.fill();
    let _ = cr.restore();
}

/// Circle radius inscribed in a square swatch box.
pub fn swatch_radius(rect: Rect) -> f64 {
    rect.width.min(rect.height) / 2.0
}

/// Draw a circular swatch used by the toolbar well, colour chips and palette.
pub fn paint_swatch(canvas: &Canvas, rect: Rect, hex: &str) {
    let [r, g, b] = crate::tools::hex_to_rgb(hex);
    let radius = swatch_radius(rect);
    canvas.fill_circle(
        rect.x + rect.width / 2.0,
        rect.y + rect.height / 2.0,
        radius,
        tinshell_draw::Paint::new(r, g, b, 1.0),
    );
}

/// Circular ring flush inside a square swatch box edge.
pub fn paint_circle_ring(
    canvas: &Canvas,
    rect: Rect,
    width: f64,
    colour: impl Into<tinshell_draw::Paint>,
) {
    let half = width / 2.0;
    canvas.stroke_circle(
        rect.x + rect.width / 2.0,
        rect.y + rect.height / 2.0,
        (swatch_radius(rect) - half).max(0.0),
        colour,
        width,
    );
}

/// Soft circular glow behind a swatch or control blob, matching the shared
/// hover/selection glow.
pub fn paint_round_glow(canvas: &Canvas, rect: Rect, colour: impl Into<tinshell_draw::Paint>) {
    let radius = swatch_radius(rect);
    canvas.fill_gsk_outset_shadow(
        rect,
        tinshell_draw::CornerRadii::uniform(radius),
        &tinshell_draw::GskShadow {
            offset_x: 0.0,
            offset_y: 0.0,
            spread: 0.0,
            blur_radius: 12.0,
            colour: colour.into(),
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::load_image;
    use tinshell_draw::Paint;
    use tinshell_ui::{HeadlessSurface, RenderTarget};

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
    fn fit_transform_centres_and_clamps_pointer_coordinates() {
        let viewport = Rect::new(0.0, 45.0, 630.0, 379.0);
        let transform = fit_transform(1000.0, 500.0, viewport);
        let expected = (630.0_f64 / 1000.0).min(379.0 / 500.0);
        assert!((transform.scale - expected).abs() < 1e-12);
        let width = 1000.0 * expected;
        assert!((transform.offset_x - (630.0 - width) / 2.0).abs() < 1e-12);
        let point = window_to_image(1000.0, 500.0, viewport, 0.0, 45.0).unwrap();
        assert_eq!(point, [0.0, 0.0]);
        let top_right = window_to_image(1000.0, 500.0, viewport, 2000.0, -50.0).unwrap();
        assert_eq!(top_right, [1000.0, 0.0]);
        assert!(window_to_image(0.0, 10.0, viewport, 1.0, 1.0).is_none());
    }

    #[test]
    fn canvas_draws_image_fitted_and_strokes_in_image_space() {
        let surface = HeadlessSurface::render(RenderTarget::new(24.0, 12.0, 1.0), |canvas| {
            canvas.fill_rect(
                Rect::new(0.0, 0.0, 24.0, 12.0),
                Paint::from_rgb8(20, 40, 60, 1.0),
            );
        })
        .unwrap();
        let image = LoadedImage {
            path: PathBuf::from("/tmp/fixture.png"),
            surface,
            animation: None,
        };
        let stroke = Stroke::Freehand {
            colour: "#ff0000".into(),
            width: 10.0,
            points: vec![[0.0, 0.0], [24.0, 12.0]],
            highlighter: false,
        };
        let rendered = HeadlessSurface::render(RenderTarget::new(24.0, 24.0, 1.0), |canvas| {
            let scale = render_canvas(
                canvas,
                Rect::new(0.0, 0.0, 24.0, 24.0),
                Some(&image),
                std::slice::from_ref(&stroke),
            );
            assert_eq!(scale, 1.0);
        })
        .unwrap();
        assert_eq!(pixel(&rendered, 2, 8), (255, 0, 0, 255));
        assert!(pixel(&rendered, 12, 11).3 > 0);
        assert_eq!(pixel(&rendered, 0, 0).3, 0);
    }

    #[test]
    fn loaded_image_reports_surface_dimensions() {
        let bytes = HeadlessSurface::render_png(RenderTarget::new(3.0, 2.0, 1.0), |canvas| {
            canvas.fill_rect(
                Rect::new(0.0, 0.0, 3.0, 2.0),
                Paint::from_rgb8(1, 2, 3, 1.0),
            );
        })
        .unwrap();
        let dir =
            std::env::temp_dir().join(format!("tinshell-annotate-canvas-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("fixture.png");
        std::fs::write(&path, bytes).unwrap();
        let surface = load_image(&path).unwrap();
        let image = LoadedImage {
            path,
            surface,
            animation: None,
        };
        assert_eq!(image.width(), 3.0);
        assert_eq!(image.height(), 2.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn swatch_paints_a_circle_inside_the_square_box() {
        let surface = HeadlessSurface::render(RenderTarget::new(18.0, 18.0, 1.0), |canvas| {
            paint_swatch(canvas, Rect::new(0.0, 0.0, 18.0, 18.0), "#ff8000");
        })
        .unwrap();
        assert_eq!(pixel(&surface, 9, 9), (255, 128, 0, 255));
        assert_eq!(pixel(&surface, 0, 0).3, 0);
        assert_eq!(
            pixel(&surface, 1, 1).3,
            0,
            "corner stays outside the circle"
        );
        assert_eq!(
            pixel(&surface, 9, 1).3,
            255,
            "circle reaches the edge midpoint"
        );
    }

    #[test]
    fn round_glow_paints_outside_the_circle_without_filling_the_centre() {
        let surface = HeadlessSurface::render(RenderTarget::new(40.0, 40.0, 1.0), |canvas| {
            paint_round_glow(
                canvas,
                Rect::new(12.0, 12.0, 16.0, 16.0),
                Paint::from_rgb8(255, 255, 255, 0.9),
            );
            paint_swatch(canvas, Rect::new(12.0, 12.0, 16.0, 16.0), "#ff0000");
        })
        .unwrap();
        assert_eq!(pixel(&surface, 20, 20), (255, 0, 0, 255));
        let halo = pixel(&surface, 20, 9);
        assert!(halo.3 > 0, "glow paints outside the circle: {halo:?}");
    }

    #[test]
    fn inset_ring_is_flush_at_the_rounded_box_edge() {
        let surface = HeadlessSurface::render(RenderTarget::new(20.0, 20.0, 1.0), |canvas| {
            paint_inset_ring(
                canvas,
                Rect::new(0.0, 0.0, 20.0, 20.0),
                6.0,
                2.0,
                Paint::from_rgb8(255, 255, 255, 1.0),
            );
        })
        .unwrap();
        assert_eq!(
            pixel(&surface, 0, 10).3,
            255,
            "outer edge flush with box edge"
        );
        assert_eq!(pixel(&surface, 1, 10).3, 255);
        assert_eq!(pixel(&surface, 2, 10).3, 0, "ring is two pixels wide");
        assert_eq!(pixel(&surface, 5, 10).3, 0);
    }
}
