//! CSS outset shadow painting with the GTK blur kernel.

use cairo::{Context, FillRule, Format, ImageSurface};
use tinshell_ui::{Canvas, Paint, Rect};

const GAUSSIAN_SCALE: f64 = 2.819_96;

fn blur_compute_pixels(radius: f64) -> f64 {
    (radius * GAUSSIAN_SCALE + 0.5).floor()
}

fn compute_fraction(sigma: f32, iterations: i32) -> (i32, f32) {
    if sigma == 0.0 {
        return (0, 0.0);
    }
    let q = sigma * sigma / iterations as f32;
    let l = (((12.0 * q + 1.0).sqrt() - 1.0) / 2.0).floor() as i32;
    let a = (2 * l + 1) as f32 * ((l * (l + 1)) as f32 - 3.0 * q)
        / (6.0 * (q - ((l + 1) * (l + 1)) as f32));
    (l, a)
}

#[allow(clippy::too_many_arguments)]
fn blur_once(
    src: &mut [u8],
    dest: &mut [u8],
    width: usize,
    height: usize,
    stride: usize,
    hradius: i32,
    vradius: i32,
    ha: f32,
    va: f32,
) {
    let weight = 1.0 / (2.0 * hradius as f32 + 1.0 + 2.0 * ha);
    for y in 0..height {
        let row = y * stride;
        let mut v = 0.0f32;
        if ha > 0.0 {
            let c1 = src[row + (-hradius - 1).clamp(0, width as i32 - 1) as usize];
            let c2 = src[row + (hradius + 1).clamp(0, width as i32 - 1) as usize];
            v = (f32::from(c1) + f32::from(c2)) * ha;
        }
        for i in -hradius..=hradius {
            v += f32::from(src[row + i.clamp(0, width as i32 - 1) as usize]);
        }
        for x in 0..width {
            dest[row + x] = (v * weight).round() as u8;
            let i11 = (x as i32 + hradius + 2).min(width as i32 - 1) as usize;
            let i1 = (x as i32 + hradius + 1).min(width as i32 - 1) as usize;
            let i22 = (x as i32 - hradius - 1).max(0) as usize;
            let i2 = (x as i32 - hradius).max(0) as usize;
            v += f32::from(src[row + i11]) * ha + f32::from(src[row + i1]) * (1.0 - ha)
                - f32::from(src[row + i22]) * ha
                - f32::from(src[row + i2]) * (1.0 - ha);
        }
    }
    let weight = 1.0 / (2.0 * vradius as f32 + 1.0 + 2.0 * va);
    for x in 0..width {
        let mut v = 0.0f32;
        if va > 0.0 {
            let c1 = dest[(-vradius - 1).clamp(0, height as i32 - 1) as usize * stride + x];
            let c2 = dest[(vradius + 1).clamp(0, height as i32 - 1) as usize * stride + x];
            v = (f32::from(c1) + f32::from(c2)) * va;
        }
        for i in -vradius..=vradius {
            v += f32::from(dest[i.clamp(0, height as i32 - 1) as usize * stride + x]);
        }
        for y in 0..height {
            src[y * stride + x] = (v * weight).round() as u8;
            let i11 = (y as i32 + vradius + 2).min(height as i32 - 1) as usize;
            let i1 = (y as i32 + vradius + 1).min(height as i32 - 1) as usize;
            let i22 = (y as i32 - vradius - 1).max(0) as usize;
            let i2 = (y as i32 - vradius).max(0) as usize;
            v += f32::from(dest[i11 * stride + x]) * va
                + f32::from(dest[i1 * stride + x]) * (1.0 - va)
                - f32::from(dest[i22 * stride + x]) * va
                - f32::from(dest[i2 * stride + x]) * (1.0 - va);
        }
    }
}

fn blur_image_surface(surface: &mut ImageSurface, sigma_x: f32, sigma_y: f32) {
    let width = surface.width() as usize;
    let height = surface.height() as usize;
    let stride = surface.stride() as usize;
    let (hradius, ha) = compute_fraction(sigma_x, 3);
    let (vradius, va) = compute_fraction(sigma_y, 3);
    let mut tmp = vec![0u8; height * stride];
    let mut data = surface.data().expect("surface data");
    let mut rounds = 3;
    while rounds > 0 {
        blur_once(
            &mut data, &mut tmp, width, height, stride, hradius, vradius, ha, va,
        );
        rounds -= 1;
    }
}

fn rounded_rect_path(cr: &Context, rect: Rect, radius: f64) {
    let max = rect.width.min(rect.height) / 2.0;
    let r = radius.clamp(0.0, max);
    let (x, y, w, h) = (rect.x, rect.y, rect.width, rect.height);
    cr.new_sub_path();
    if r > 0.0 {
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
    } else {
        cr.rectangle(x, y, w, h);
    }
    cr.close_path();
}

/// Draw one CSS box-shadow layer behind `outline`.
///
/// `blur` is the CSS blur radius, `spread` the CSS spread, and `offset` the
/// CSS `(dx, dy)` in logical pixels.
pub fn draw_outset_shadow(
    canvas: &Canvas,
    outline: Rect,
    radius: f64,
    offset: (f64, f64),
    spread: f64,
    blur: f64,
    colour: Paint,
) {
    if colour.a <= 0.0 {
        return;
    }
    let cr = canvas.context();
    let scale = cr.matrix().xx();
    let extents_clip = blur_compute_pixels((blur / 2.0).ceil());
    let ext_top = (extents_clip + spread - offset.1).max(0.0).ceil();
    let ext_right = (extents_clip + spread + offset.0).max(0.0).ceil();
    let ext_bottom = (extents_clip + spread + offset.1).max(0.0).ceil();
    let ext_left = (extents_clip + spread - offset.0).max(0.0).ceil();
    let clip_box = Rect::new(
        outline.x - ext_left,
        outline.y - ext_top,
        outline.width + ext_left + ext_right,
        outline.height + ext_top + ext_bottom,
    );
    let box_rect = Rect::new(
        outline.x + offset.0 - spread,
        outline.y + offset.1 - spread,
        outline.width + 2.0 * spread,
        outline.height + 2.0 * spread,
    );
    let box_radius = (radius + spread).max(0.0);
    let _ = cr.save();
    cr.set_fill_rule(FillRule::EvenOdd);
    rounded_rect_path(cr, outline, radius);
    rounded_rect_path(cr, clip_box, 0.0);
    cr.clip();

    let blur_radius = blur / 2.0;
    if blur_radius <= 1.0 {
        cr.set_source_rgba(colour.r, colour.g, colour.b, colour.a);
        rounded_rect_path(cr, box_rect, box_radius);
        let _ = cr.fill();
        let _ = cr.restore();
        return;
    }

    let clip_radius = blur_compute_pixels(blur_radius);
    let surface_rect = Rect::new(
        (box_rect.x - clip_radius).floor(),
        (box_rect.y - clip_radius).floor(),
        (box_rect.right() + clip_radius).ceil() - (box_rect.x - clip_radius).floor(),
        (box_rect.bottom() + clip_radius).ceil() - (box_rect.y - clip_radius).floor(),
    );
    let px = (surface_rect.x * scale).floor() as i32;
    let py = (surface_rect.y * scale).floor() as i32;
    let pw = ((surface_rect.right() * scale).ceil() as i32 - px).max(1);
    let ph = ((surface_rect.bottom() * scale).ceil() as i32 - py).max(1);
    let mut mask = match ImageSurface::create(Format::A8, pw, ph) {
        Ok(surface) => surface,
        Err(_) => {
            let _ = cr.restore();
            return;
        }
    };
    {
        let mask_cr = Context::new(&mask).expect("mask context");
        mask_cr.scale(scale, scale);
        mask_cr.translate(-f64::from(px) / scale, -f64::from(py) / scale);
        mask_cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
        rounded_rect_path(&mask_cr, box_rect, box_radius);
        let _ = mask_cr.fill();
    }
    mask.flush();
    let sigma = (scale * blur_radius) as f32;
    blur_image_surface(&mut mask, sigma, sigma);
    mask.mark_dirty();

    cr.set_source_rgba(colour.r, colour.g, colour.b, colour.a);
    let _ = cr.save();
    cr.identity_matrix();
    let _ = cr.mask_surface(&mask, f64::from(px), f64::from(py));
    let _ = cr.restore();
    let _ = cr.restore();
}

/// Theme `.card` box-shadow layers.
pub const CARD_SHADOW_LAYERS: [((f64, f64), f64, f64, f64); 3] = [
    ((0.0, 0.0), 1.0, 0.0, 0.03),
    ((0.0, 1.0), 1.0, 3.0, 0.07),
    ((0.0, 2.0), 2.0, 6.0, 0.03),
];

/// Paint the theme card shadow.
pub fn draw_card_shadow(canvas: &Canvas, outline: Rect, radius: f64) {
    for ((dx, dy), spread, blur, alpha) in CARD_SHADOW_LAYERS {
        draw_outset_shadow(
            canvas,
            outline,
            radius,
            (dx, dy),
            spread,
            blur,
            Paint::new(0.0, 0.0, 0.0, alpha),
        );
    }
}

/// Paint the critical card glow shadows.
pub fn draw_critical_shadow(canvas: &Canvas, outline: Rect, radius: f64, accent: Paint) {
    draw_outset_shadow(
        canvas,
        outline,
        radius,
        (0.0, 0.0),
        0.0,
        18.0,
        Paint::new(0.0, 0.0, 0.0, 0.45),
    );
    draw_outset_shadow(
        canvas,
        outline,
        radius,
        (0.0, 0.0),
        0.0,
        16.0,
        Paint::new(accent.r, accent.g, accent.b, 0.22),
    );
}
