//! Canvas fit transform, image presentation and stroke overlay rendering.

use std::path::PathBuf;

use cairo::ImageSurface;
use tinshell_draw::{Canvas, Rect};
use tinshell_ui::paint_image;

use crate::tools::{Stroke, render_stroke};

/// A decoded source image bound to its file path.
pub struct LoadedImage {
    pub path: PathBuf,
    pub surface: ImageSurface,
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
    let Some(image) = image else {
        return 1.0;
    };
    let transform = fit_transform(image.width(), image.height(), viewport);
    if transform.scale <= 0.0 {
        return 1.0;
    }
    let dest = Rect::new(
        viewport.x + transform.offset_x,
        viewport.y + transform.offset_y,
        image.width() * transform.scale,
        image.height() * transform.scale,
    );
    paint_image(canvas, &image.surface, dest, 1.0);

    let cr = canvas.context();
    let _ = cr.save();
    cr.translate(
        viewport.x + transform.offset_x,
        viewport.y + transform.offset_y,
    );
    cr.scale(transform.scale, transform.scale);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.12);
    cr.set_line_width(1.0 / transform.scale);
    cr.new_path();
    cr.rectangle(0.0, 0.0, image.width(), image.height());
    let _ = cr.stroke();
    for stroke in strokes {
        render_stroke(canvas, stroke, 1.0);
    }
    let _ = cr.restore();
    transform.scale
}

/// Draw a rounded swatch used by the toolbar well and colour chips.
pub fn paint_swatch(canvas: &Canvas, rect: Rect, hex: &str) {
    let [r, g, b] = crate::tools::hex_to_rgb(hex);
    let radius = 5.0_f64.min(rect.width / 3.0).min(rect.height / 3.0);
    let cr = canvas.context();
    let _ = cr.save();
    cr.set_source_rgba(r, g, b, 1.0);
    cr.new_path();
    let w = rect.width;
    let h = rect.height;
    let x = rect.x;
    let y = rect.y;
    cr.move_to(x + radius, y);
    cr.arc(
        x + w - radius,
        y + radius,
        radius,
        -std::f64::consts::FRAC_PI_2,
        0.0,
    );
    cr.arc(
        x + w - radius,
        y + h - radius,
        radius,
        0.0,
        std::f64::consts::FRAC_PI_2,
    );
    cr.arc(
        x + radius,
        y + h - radius,
        radius,
        std::f64::consts::FRAC_PI_2,
        std::f64::consts::PI,
    );
    cr.arc(
        x + radius,
        y + radius,
        radius,
        std::f64::consts::PI,
        3.0 * std::f64::consts::FRAC_PI_2,
    );
    cr.close_path();
    let _ = cr.fill();
    let _ = cr.restore();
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
        let image = LoadedImage { path, surface };
        assert_eq!(image.width(), 3.0);
        assert_eq!(image.height(), 2.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn swatch_paints_inside_rounded_corners() {
        let surface = HeadlessSurface::render(RenderTarget::new(18.0, 18.0, 1.0), |canvas| {
            paint_swatch(canvas, Rect::new(0.0, 0.0, 18.0, 18.0), "#ff8000");
        })
        .unwrap();
        assert_eq!(pixel(&surface, 9, 9), (255, 128, 0, 255));
        assert_eq!(pixel(&surface, 0, 0).3, 0);
    }
}
