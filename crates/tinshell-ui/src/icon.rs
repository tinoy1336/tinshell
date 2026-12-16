//! Nerd Font glyph drawing.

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
