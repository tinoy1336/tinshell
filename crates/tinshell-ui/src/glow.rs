//! Shared glow extents and painters for text shadows and hover glyphs.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use tinshell_draw::{Canvas, LayoutMetrics, Paint, Rect};

use crate::pango::Layout;

#[derive(Default)]
struct BlurScratch {
    tmp: Vec<u8>,
    div: Vec<u8>,
}

thread_local! {
    static BLUR_SCRATCH: RefCell<BlurScratch> = RefCell::new(BlurScratch::default());
    static GLYPH_GLOW_CACHE: RefCell<HashMap<GlyphGlowKey, Rc<cairo::RecordingSurface>>> =
        RefCell::new(HashMap::new());
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct GlyphGlowKey {
    glyph: String,
    family: String,
    size_bits: u64,
    colour: [u64; 4],
    box_bits: u64,
}

const GLYPH_GLOW_CACHE_CAP: usize = 64;

const GAUSSIAN_SCALE: f64 = 1.879_971_205_973_250_4;

/// Default hover text glow blur in logical pixels.
pub const HOVER_GLOW_BLUR: f64 = 10.0;
/// Default hover glow peak alpha.
pub const HOVER_GLOW_PEAK_ALPHA: f64 = 0.32;
/// Blur margin for the default hover glow.
pub const HOVER_GLOW_EXTENT: f64 = 14.0;
/// Neutral hover glow colour shared by text shadows.
pub const HOVER_GLOW_COLOUR: Paint = Paint::new(1.0, 1.0, 1.0, 0.9);

/// Blur margin reserved around a glow surface for its blur radius.
pub fn glow_extent(blur: f64) -> f64 {
    (0.5 * blur * GAUSSIAN_SCALE * 1.5 + 0.5).floor()
}

/// Layout and clip padding needed to keep a glow fully visible.
pub fn glow_padding(blur: f64) -> f64 {
    glow_extent(blur)
}

/// Expand a clip bounds by the glow padding on every side.
pub fn glow_clip_rect(rect: Rect, blur: f64) -> Rect {
    let padding = glow_padding(blur);
    Rect::new(
        rect.x - padding,
        rect.y - padding,
        rect.width + 2.0 * padding,
        rect.height + 2.0 * padding,
    )
}

/// Exact painted surface bounds for a text glow at `(x, y)`.
pub fn text_glow_bounds(x: f64, y: f64, metrics: &LayoutMetrics, blur: f64) -> Rect {
    let extent = glow_extent(blur);
    let child_x = x + metrics.ink_x;
    let child_y = y + metrics.ink_y;
    Rect::new(
        child_x - extent,
        child_y - extent,
        metrics.ink_width + 2.0 * extent,
        metrics.ink_height + 2.0 * extent,
    )
}

/// Draw a Gsk-style blurred logical-resolution text shadow.
pub fn draw_text_shadow(
    canvas: &Canvas,
    layout: &Layout,
    x: f64,
    y: f64,
    metrics: &LayoutMetrics,
    shadow: Paint,
    blur: f64,
) {
    if shadow.a <= 0.0 {
        return;
    }
    let cr = canvas.context();
    let radius = blur as i32;
    let clip_radius = glow_extent(blur);
    let child_x = x + metrics.ink_x;
    let child_y = y + metrics.ink_y;
    let child_w = metrics.ink_width;
    let child_h = metrics.ink_height;
    let origin_x = child_x - clip_radius;
    let origin_y = child_y - clip_radius;
    let bounds_w = child_w + clip_radius * 2.0;
    let bounds_h = child_h + clip_radius * 2.0;
    let width = bounds_w.ceil().max(1.0) as i32;
    let height = bounds_h.ceil().max(1.0) as i32;
    let mut surface = match cairo::ImageSurface::create(cairo::Format::ARgb32, width, height) {
        Ok(surface) => surface,
        Err(_) => return,
    };
    surface.set_device_offset(-origin_x, -origin_y);
    {
        let Ok(mask_cr) = cairo::Context::new(&surface) else {
            return;
        };
        mask_cr.translate(x, y);
        crate::pangocairo::functions::show_layout(&mask_cr, layout);
    }
    surface.flush();
    if radius > 1 {
        let width_px = width as usize;
        let height_px = height as usize;
        let blur_radius = ((0.5 * radius as f64).ceil().max(1.0)) as usize;
        if let Ok(mut data) = surface.data() {
            blur_argb32(&mut data, width_px, height_px, blur_radius, 3);
        }
        surface.mark_dirty();
    }
    let _ = cr.save();
    let _ = cr.set_source_surface(&surface, 0.0, 0.0);
    cr.new_path();
    cr.rectangle(origin_x, origin_y, bounds_w, bounds_h);
    let _ = cr.fill();
    let _ = cr.restore();
}

/// Draw a blurred text shadow and return the bounds it paints into.
pub fn draw_text_glow(
    canvas: &Canvas,
    layout: &Layout,
    x: f64,
    y: f64,
    metrics: &LayoutMetrics,
    colour: Paint,
    blur: f64,
) -> Option<Rect> {
    if colour.a <= 0.0 {
        return None;
    }
    let radius = blur as i32;
    let bounds = text_glow_bounds(x, y, metrics, blur);
    let origin_x = bounds.x;
    let origin_y = bounds.y;
    let width = bounds.width.ceil().max(1.0) as i32;
    let height = bounds.height.ceil().max(1.0) as i32;
    let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, width, height).ok()?;
    surface.set_device_offset(-origin_x, -origin_y);
    {
        let mask_cr = cairo::Context::new(&surface).ok()?;
        mask_cr.translate(x, y);
        crate::pangocairo::functions::show_layout(&mask_cr, layout);
    }
    surface.flush();
    if radius > 1 {
        let width_px = width as usize;
        let height_px = height as usize;
        let blur_radius = ((0.5 * radius as f64).ceil().max(1.0)) as usize;
        if let Ok(mut data) = surface.data() {
            blur_argb32(&mut data, width_px, height_px, blur_radius, 3);
            let max_alpha = data
                .chunks_exact(4)
                .map(|pixel| pixel[3])
                .max()
                .unwrap_or(0);
            if max_alpha > 0 {
                let target = (HOVER_GLOW_PEAK_ALPHA * 255.0).round() as f32;
                let scale = target / f32::from(max_alpha);
                if (scale - 1.0).abs() > 0.01 {
                    for pixel in data.chunks_exact_mut(4) {
                        for channel in pixel.iter_mut() {
                            *channel =
                                (f32::from(*channel) * scale).round().clamp(0.0, 255.0) as u8;
                        }
                    }
                }
            }
        }
        surface.mark_dirty();
    }
    let cr = canvas.context();
    let _ = cr.save();
    let _ = cr.set_source_surface(&surface, 0.0, 0.0);
    cr.new_path();
    cr.rectangle(bounds.x, bounds.y, bounds.width, bounds.height);
    let _ = cr.fill();
    let _ = cr.restore();
    Some(bounds)
}

fn build_glyph_glow_recording(
    glyph: &str,
    family: &str,
    size_px: f64,
    colour: Paint,
    box_size: f64,
) -> Option<Rc<cairo::RecordingSurface>> {
    let half = box_size / 2.0;
    let (probe_surface, probe_cr) = Canvas::new_surface(1, 1).ok()?;
    let probe = Canvas::new(&probe_cr);
    probe
        .context()
        .select_font_face(family, cairo::FontSlant::Normal, cairo::FontWeight::Normal);
    probe.context().set_font_size(size_px);
    let extents = probe.context().text_extents(glyph).ok()?;
    drop(probe_cr);
    drop(probe_surface);
    let tx = half - extents.width() / 2.0 - extents.x_bearing();
    let ty = half - extents.height() / 2.0 - extents.y_bearing();
    let recording = cairo::RecordingSurface::create(
        cairo::Content::ColorAlpha,
        Some(cairo::Rectangle::new(0.0, 0.0, box_size, box_size)),
    )
    .ok()?;
    {
        let cr = cairo::Context::new(&recording).ok()?;
        let glow = cairo::RadialGradient::new(half, half, 0.5, half, half, half);
        glow.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.18);
        glow.add_color_stop_rgba(0.6, 1.0, 1.0, 1.0, 0.18 * 0.36);
        glow.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.0);
        let _ = cr.set_source(&glow);
        cr.arc(half, half, half, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
        cr.select_font_face(family, cairo::FontSlant::Normal, cairo::FontWeight::Normal);
        cr.set_font_size(size_px);
        cr.set_source_rgba(colour.r, colour.g, colour.b, colour.a);
        cr.move_to(tx, ty);
        let _ = cr.show_text(glyph);
    }
    Some(Rc::new(recording))
}

/// Draw a hovered glyph with the shared radial glow inside its hit box.
pub fn draw_glyph_hover_glow(
    canvas: &Canvas,
    rect: Rect,
    glyph: &str,
    family: &str,
    size_px: f64,
    colour: Paint,
) {
    let box_size = rect.width;
    let key = GlyphGlowKey {
        glyph: glyph.to_string(),
        family: family.to_string(),
        size_bits: size_px.to_bits(),
        colour: [
            colour.r.to_bits(),
            colour.g.to_bits(),
            colour.b.to_bits(),
            colour.a.to_bits(),
        ],
        box_bits: box_size.to_bits(),
    };
    let recording = GLYPH_GLOW_CACHE.with(|cache| {
        if let Some(recording) = cache.borrow().get(&key) {
            return Some(Rc::clone(recording));
        }
        let recording = build_glyph_glow_recording(glyph, family, size_px, colour, box_size)?;
        let mut cache = cache.borrow_mut();
        if cache.len() >= GLYPH_GLOW_CACHE_CAP {
            cache.clear();
        }
        cache.insert(key, Rc::clone(&recording));
        Some(recording)
    });
    let Some(recording) = recording else {
        return;
    };
    let box_y = rect.y + rect.height / 2.0 - box_size / 2.0;
    let cr = canvas.context();
    let _ = cr.set_source_surface(recording.as_ref(), rect.x, box_y);
    let _ = cr.paint();
}

/// Box blur an ARGB32 buffer with separable box passes.
pub fn blur_argb32(
    buffer: &mut [u8],
    width: usize,
    height: usize,
    radius: usize,
    iterations: usize,
) {
    if width == 0 || height == 0 || radius == 0 {
        return;
    }
    let kernel = 2 * radius + 1;
    let stride = width * 4;
    let needed = stride * height;
    let mut scratch = BLUR_SCRATCH.with(|slot| std::mem::take(&mut *slot.borrow_mut()));
    if scratch.tmp.len() < needed {
        scratch.tmp.resize(needed, 0);
    } else {
        scratch.tmp.truncate(needed);
    }
    let div_len = 255 * kernel + 1;
    if scratch.div.len() < div_len {
        scratch.div.resize(div_len, 0);
    } else {
        scratch.div.truncate(div_len);
    }
    for (value, out) in scratch.div.iter_mut().enumerate() {
        *out = (value / kernel) as u8;
    }
    let tmp = &mut scratch.tmp;
    let div = &scratch.div;
    let max_x = width.saturating_sub(1) as isize;
    let max_y = height.saturating_sub(1) as isize;
    for _ in 0..iterations {
        for y in 0..height {
            let row = y * stride;
            let mut sums = [0usize; 4];
            for offset in -(radius as isize)..=(radius as isize) {
                let sx = offset.clamp(0, max_x) as usize;
                let index = row + sx * 4;
                for c in 0..4 {
                    sums[c] += usize::from(buffer[index + c]);
                }
            }
            for c in 0..4 {
                tmp[row + c] = div[sums[c]];
            }
            for x in 1..width {
                let out_x = (x as isize - radius as isize - 1).clamp(0, max_x) as usize;
                let in_x = (x as isize + radius as isize).clamp(0, max_x) as usize;
                let out_index = row + out_x * 4;
                let in_index = row + in_x * 4;
                let dest = row + x * 4;
                for c in 0..4 {
                    sums[c] -= usize::from(buffer[out_index + c]);
                    sums[c] += usize::from(buffer[in_index + c]);
                    tmp[dest + c] = div[sums[c]];
                }
            }
        }
        for x in 0..width {
            let mut sums = [0usize; 4];
            for offset in -(radius as isize)..=(radius as isize) {
                let sy = offset.clamp(0, max_y) as usize;
                let index = sy * stride + x * 4;
                for c in 0..4 {
                    sums[c] += usize::from(tmp[index + c]);
                }
            }
            for c in 0..4 {
                buffer[x * 4 + c] = div[sums[c]];
            }
            for y in 1..height {
                let out_y = (y as isize - radius as isize - 1).clamp(0, max_y) as usize;
                let in_y = (y as isize + radius as isize).clamp(0, max_y) as usize;
                let out_index = out_y * stride + x * 4;
                let in_index = in_y * stride + x * 4;
                let dest = y * stride + x * 4;
                for c in 0..4 {
                    sums[c] -= usize::from(tmp[out_index + c]);
                    sums[c] += usize::from(tmp[in_index + c]);
                    buffer[dest + c] = div[sums[c]];
                }
            }
        }
    }
    BLUR_SCRATCH.with(|slot| {
        *slot.borrow_mut() = scratch;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::style_text;
    use crate::{HeadlessSurface, RenderTarget, UiStyle};
    use tinshell_draw::TextStyleWeight;

    #[test]
    fn glow_extent_and_padding_cover_blur_surface_bounds() {
        let extent = glow_extent(HOVER_GLOW_BLUR);
        assert_eq!(extent, HOVER_GLOW_EXTENT);
        assert!(extent >= HOVER_GLOW_BLUR);
        assert_eq!(glow_padding(HOVER_GLOW_BLUR), extent);
        let bounds = Rect::new(20.0, 30.0, 100.0, 24.0);
        let clip = glow_clip_rect(bounds, HOVER_GLOW_BLUR);
        assert_eq!(clip.x, bounds.x - extent);
        assert_eq!(clip.y, bounds.y - extent);
        assert_eq!(clip.right(), bounds.right() + extent);
        assert_eq!(clip.bottom(), bounds.bottom() + extent);
        assert!(glow_clip_rect(bounds, 0.0) == bounds);
    }

    #[test]
    fn text_glow_paints_full_symmetric_margin_without_edge_clipping() {
        let style = UiStyle::builtin();
        let text_style = style_text(&style, 14.0, HOVER_GLOW_COLOUR, TextStyleWeight::Normal);
        let (layout, metrics) = {
            let (surface, cr) = Canvas::new_surface(1, 1).unwrap();
            let canvas = Canvas::new(&cr);
            let layout = canvas.pango_layout_logical("Hover", &text_style);
            let metrics = canvas.layout_metrics(&layout);
            drop(cr);
            drop(surface);
            (layout, metrics)
        };
        let x = 40.0;
        let y = 40.0;
        let bounds = text_glow_bounds(x, y, &metrics, HOVER_GLOW_BLUR);
        let surface = HeadlessSurface::render(
            RenderTarget::new(bounds.right() + 40.0, bounds.bottom() + 40.0, 1.0),
            |canvas| {
                draw_text_glow(
                    canvas,
                    &layout,
                    x,
                    y,
                    &metrics,
                    HOVER_GLOW_COLOUR,
                    HOVER_GLOW_BLUR,
                );
            },
        )
        .unwrap();
        let mut min_x = i32::MAX;
        let mut max_x = i32::MIN;
        let mut min_y = i32::MAX;
        let mut max_y = i32::MIN;
        surface
            .with_data(|data| {
                let stride = surface.stride() as usize;
                for py in 0..surface.height() as usize {
                    for px in 0..surface.width() as usize {
                        if data[py * stride + px * 4 + 3] > 0 {
                            min_x = min_x.min(px as i32);
                            max_x = max_x.max(px as i32);
                            min_y = min_y.min(py as i32);
                            max_y = max_y.max(py as i32);
                        }
                    }
                }
            })
            .unwrap();
        assert!(max_x > min_x && max_y > min_y);
        let ink_left = x + metrics.ink_x;
        let ink_right = ink_left + metrics.ink_width;
        let ink_top = y + metrics.ink_y;
        let ink_bottom = ink_top + metrics.ink_height;
        assert!(min_x as f64 >= bounds.x - 1.0 && max_x as f64 <= bounds.right() + 1.0);
        assert!(min_y as f64 >= bounds.y - 1.0 && max_y as f64 <= bounds.bottom() + 1.0);
        assert!(min_x as f64 <= ink_left - 1.0, "left glow paints");
        assert!(max_x as f64 >= ink_right, "right glow paints");
        assert!(min_y as f64 <= ink_top - 1.0, "top glow paints");
        assert!(max_y as f64 >= ink_bottom, "bottom glow paints");
        assert!(min_x > 0 && min_y > 0, "glow keeps outer canvas margin");
    }

    #[test]
    fn radial_glyph_glow_fades_inside_button_bounds_without_clipping() {
        let rect = Rect::new(30.0, 30.0, 24.0, 24.0);
        let family = UiStyle::builtin().font_family;
        GLYPH_GLOW_CACHE.with(|cache| cache.borrow_mut().clear());
        let mut surface = HeadlessSurface::render(RenderTarget::new(90.0, 90.0, 1.0), |canvas| {
            draw_glyph_hover_glow(
                canvas,
                rect,
                "\u{f00c}",
                &family,
                14.0,
                Paint::new(1.0, 1.0, 1.0, 1.0),
            );
        })
        .unwrap();
        let mut repeat = HeadlessSurface::render(RenderTarget::new(90.0, 90.0, 1.0), |canvas| {
            draw_glyph_hover_glow(
                canvas,
                rect,
                "\u{f00c}",
                &family,
                14.0,
                Paint::new(1.0, 1.0, 1.0, 1.0),
            );
        })
        .unwrap();
        assert_eq!(
            GLYPH_GLOW_CACHE.with(|cache| cache.borrow().len()),
            1,
            "repeated glyph hover glow must reuse the cached recording"
        );
        assert_eq!(
            surface.data().map(|data| data.to_vec()).ok(),
            repeat.data().map(|data| data.to_vec()).ok()
        );
        let mut stroke = [false; 4];
        surface
            .with_data(|data| {
                let stride = surface.stride() as usize;
                for py in 0..surface.height() as usize {
                    for px in 0..surface.width() as usize {
                        let alpha = data[py * stride + px * 4 + 3];
                        if alpha == 0 {
                            continue;
                        }
                        assert!(
                            px as f64 >= rect.x - 1.0
                                && px as f64 <= rect.right() + 1.0
                                && py as f64 >= rect.y - 1.0
                                && py as f64 <= rect.bottom() + 1.0,
                            "glow stays inside the button box"
                        );
                        let dx = px as f64 - (rect.x + rect.width / 2.0);
                        let dy = py as f64 - (rect.y + rect.height / 2.0);
                        if dx.abs() >= 7.0 && dx.abs() > dy.abs() {
                            if dx < 0.0 {
                                stroke[0] = true;
                            } else {
                                stroke[1] = true;
                            }
                        }
                        if dy.abs() >= 7.0 && dy.abs() > dx.abs() {
                            if dy < 0.0 {
                                stroke[2] = true;
                            } else {
                                stroke[3] = true;
                            }
                        }
                    }
                }
            })
            .unwrap();
        assert_eq!(stroke, [true; 4], "glow paints on every side");
    }
}
