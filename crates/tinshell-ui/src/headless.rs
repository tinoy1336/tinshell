//! Deterministic headless Cairo/Pango rendering.

use std::io::Cursor;

use cairo::ImageSurface;
use tinshell_draw::{Canvas, Paint};

/// Logical size and pixel scale of a headless frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RenderTarget {
    pub width: f64,
    pub height: f64,
    pub scale: f64,
}

impl RenderTarget {
    pub const fn new(width: f64, height: f64, scale: f64) -> Self {
        Self {
            width,
            height,
            scale,
        }
    }

    /// Pixel dimensions at the target scale.
    pub fn pixels(&self) -> (i32, i32) {
        (
            (self.width * self.scale).round().max(1.0) as i32,
            (self.height * self.scale).round().max(1.0) as i32,
        )
    }
}

/// Render or encoding failure.
#[derive(Debug, thiserror::Error)]
pub enum UiError {
    #[error("invalid render target: {0}")]
    Target(String),
    #[error("cairo failed: {0}")]
    Cairo(String),
    #[error("png encoding failed: {0}")]
    Png(String),
}

/// Offscreen ARGB32 surface for deterministic frame rendering.
pub struct HeadlessSurface;

impl HeadlessSurface {
    /// Render one frame into a fresh ARGB32 surface. Drawing coordinates stay
    /// in logical pixels; the Cairo scale transform applies `target.scale`.
    pub fn render<F>(target: RenderTarget, draw: F) -> Result<ImageSurface, UiError>
    where
        F: FnOnce(&Canvas),
    {
        if target.scale <= 0.0 || target.width <= 0.0 || target.height <= 0.0 {
            return Err(UiError::Target(
                "width, height and scale must be positive".to_string(),
            ));
        }
        let (width, height) = target.pixels();
        let (surface, cr) = Canvas::new_surface(width, height)
            .map_err(|error| UiError::Cairo(error.to_string()))?;
        {
            let canvas = Canvas::new(&cr);
            canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
            let _ = cr.save();
            cr.scale(target.scale, target.scale);
            draw(&canvas);
            let _ = cr.restore();
        }
        surface.flush();
        Ok(surface)
    }

    /// Render one frame and encode it as PNG bytes.
    pub fn render_png<F>(target: RenderTarget, draw: F) -> Result<Vec<u8>, UiError>
    where
        F: FnOnce(&Canvas),
    {
        let surface = Self::render(target, draw)?;
        let mut bytes = Vec::new();
        let mut cursor = Cursor::new(&mut bytes);
        surface
            .write_to_png(&mut cursor)
            .map_err(|error| UiError::Png(error.to_string()))?;
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_draw::Rect;

    #[test]
    fn render_png_is_deterministic_and_scales_geometry() {
        let target = RenderTarget::new(20.0, 10.0, 2.0);
        assert_eq!(target.pixels(), (40, 20));
        let bytes = HeadlessSurface::render_png(target, |canvas| {
            canvas.fill_rect(
                Rect::new(0.0, 0.0, 10.0, 10.0),
                Paint::new(1.0, 0.0, 0.0, 1.0),
            );
        })
        .unwrap();
        let again = HeadlessSurface::render_png(target, |canvas| {
            canvas.fill_rect(
                Rect::new(0.0, 0.0, 10.0, 10.0),
                Paint::new(1.0, 0.0, 0.0, 1.0),
            );
        })
        .unwrap();
        assert_eq!(bytes, again);
        assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G']));
    }

    #[test]
    fn invalid_target_is_rejected() {
        let error = HeadlessSurface::render(RenderTarget::new(10.0, 10.0, 0.0), |_| {})
            .err()
            .unwrap();
        assert!(matches!(error, UiError::Target(_)));
    }
}
