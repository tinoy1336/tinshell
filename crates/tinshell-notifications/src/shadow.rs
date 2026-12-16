//! CSS outset shadow painting for notification cards.

use tinshell_ui::{Canvas, CornerRadii, GskShadow, Paint, Rect};

/// Theme `.card` box-shadow layers: CSS offset, spread, blur and alpha.
pub const CARD_SHADOW_LAYERS: [((f64, f64), f64, f64, f64); 3] = [
    ((0.0, 0.0), 1.0, 0.0, 0.03),
    ((0.0, 1.0), 1.0, 3.0, 0.07),
    ((0.0, 2.0), 2.0, 6.0, 0.03),
];

/// Paint the theme card shadow.
pub fn draw_card_shadow(canvas: &Canvas, outline: Rect, radius: f64) {
    for ((dx, dy), spread, blur, alpha) in CARD_SHADOW_LAYERS {
        canvas.fill_gsk_outset_shadow(
            outline,
            CornerRadii::uniform(radius),
            &GskShadow {
                offset_x: dx,
                offset_y: dy,
                spread,
                blur_radius: blur,
                colour: Paint::new(0.0, 0.0, 0.0, alpha),
            },
        );
    }
}

/// Paint the critical card glow: a black elevation layer and an accent halo.
pub fn draw_critical_shadow(canvas: &Canvas, outline: Rect, radius: f64, accent: Paint) {
    canvas.fill_gsk_outset_shadow(
        outline,
        CornerRadii::uniform(radius),
        &GskShadow {
            offset_x: 0.0,
            offset_y: 0.0,
            spread: 0.0,
            blur_radius: 18.0,
            colour: Paint::new(0.0, 0.0, 0.0, 0.45),
        },
    );
    canvas.fill_gsk_outset_shadow(
        outline,
        CornerRadii::uniform(radius),
        &GskShadow {
            offset_x: 0.0,
            offset_y: 0.0,
            spread: 0.0,
            blur_radius: 16.0,
            colour: Paint::new(accent.r, accent.g, accent.b, 0.22),
        },
    );
}
