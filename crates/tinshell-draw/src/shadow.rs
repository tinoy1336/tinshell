//! Gtk-compatible rounded-rectangle paths, borders, and nine-part shadows.

use std::f64::consts::PI;

use cairo::{Context, Format, ImageSurface};

use crate::{Canvas, CornerRadii, GskShadow, Paint, Rect};

impl<'a> Canvas<'a> {
    /// Append a rounded rectangle path using Gtk's elliptical arc construction.
    pub fn gsk_rounded_rect_path(&self, rect: Rect, radii: CornerRadii) {
        fn ellipsis(cr: &Context, xc: f64, yc: f64, xr: f64, yr: f64, a1: f64, a2: f64) {
            if xr <= 0.0 || yr <= 0.0 {
                cr.line_to(xc, yc);
                return;
            }
            let saved = cr.matrix();
            cr.translate(xc, yc);
            cr.scale(xr, yr);
            cr.arc(0.0, 0.0, 1.0, a1, a2);
            cr.set_matrix(saved);
        }
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        let max = rect.width.min(rect.height) / 2.0;
        let tl = radii.top_left.clamp(0.0, max);
        let tr = radii.top_right.clamp(0.0, max);
        let br = radii.bottom_right.clamp(0.0, max);
        let bl = radii.bottom_left.clamp(0.0, max);
        let (x, y, w, h) = (rect.x, rect.y, rect.width, rect.height);
        self.cr.new_sub_path();
        ellipsis(self.cr, x + tl, y + tl, tl, tl, PI, 1.5 * PI);
        ellipsis(self.cr, x + w - tr, y + tr, tr, tr, -PI / 2.0, 0.0);
        ellipsis(self.cr, x + w - br, y + h - br, br, br, 0.0, PI / 2.0);
        ellipsis(self.cr, x + bl, y + h - bl, bl, bl, PI / 2.0, PI);
        self.cr.close_path();
    }

    /// Fill the 1px (or uniform-width) border band between a rounded outline
    /// and the same outline shrunk by `width`, matching Gsk's border node.
    pub fn fill_gsk_border(
        &self,
        outline: Rect,
        radii: CornerRadii,
        width: f64,
        colour: impl Into<Paint>,
    ) {
        let paint = colour.into();
        let inside = shrink_rounded_rect(outline, radii, width, width, width, width);
        let cr = self.cr;
        let _ = cr.save();
        cr.set_fill_rule(cairo::FillRule::EvenOdd);
        cr.new_path();
        self.gsk_rounded_rect_path(outline, radii);
        self.gsk_rounded_rect_path(inside.0, inside.1);
        paint.apply(cr);
        let _ = cr.fill();
        let _ = cr.restore();
    }

    /// Fill a zero-blur inset shadow band, matching Gsk's Cairo inset-shadow
    /// path: the outline clipped to its rounded shape with the offset box cut
    /// out even-odd.
    pub fn fill_gsk_inset_shadow(&self, outline: Rect, radii: CornerRadii, shadow: &GskShadow) {
        if shadow.colour.a <= 0.0 {
            return;
        }
        let cr = self.cr;
        let box_rect = Rect::new(
            outline.x + shadow.offset_x,
            outline.y + shadow.offset_y,
            outline.width,
            outline.height,
        );
        let (box_rect, box_radii) = shrink_rounded_rect(
            box_rect,
            radii,
            shadow.spread,
            shadow.spread,
            shadow.spread,
            shadow.spread,
        );
        let _ = cr.save();
        cr.new_path();
        self.gsk_rounded_rect_path(outline, radii);
        cr.clip();
        cr.set_fill_rule(cairo::FillRule::EvenOdd);
        cr.new_path();
        self.gsk_rounded_rect_path(box_rect, box_radii);
        cr.rectangle(outline.x, outline.y, outline.width, outline.height);
        shadow.colour.apply(cr);
        let _ = cr.fill();
        let _ = cr.restore();
    }

    /// Draw an outset shadow behind a rounded rectangle, matching Gtk's
    /// Cairo renderer nine-part shadow with corner and side masks.
    pub fn fill_gsk_outset_shadow(&self, outline: Rect, radii: CornerRadii, shadow: &GskShadow) {
        const GAUSSIAN_SCALE: f64 = 1.879_971_205_973_250_4;
        if shadow.colour.a <= 0.0 {
            return;
        }
        let cr = self.cr;
        let radius = shadow.blur_radius / 2.0;
        let clip_radius = (radius * GAUSSIAN_SCALE * 1.5 + 0.5).floor();
        let box_rect = Rect::new(
            outline.x + shadow.offset_x - shadow.spread,
            outline.y + shadow.offset_y - shadow.spread,
            outline.width + 2.0 * shadow.spread,
            outline.height + 2.0 * shadow.spread,
        );
        let corner_radii = [
            radii.top_left + shadow.spread,
            radii.top_right + shadow.spread,
            radii.bottom_right + shadow.spread,
            radii.bottom_left + shadow.spread,
        ];
        let clip_box = Rect::new(
            outline.x - ((clip_radius + shadow.spread - shadow.offset_x).max(0.0)).ceil(),
            outline.y - ((clip_radius + shadow.spread - shadow.offset_y).max(0.0)).ceil(),
            outline.width
                + ((clip_radius + shadow.spread - shadow.offset_x).max(0.0)).ceil()
                + ((clip_radius + shadow.spread + shadow.offset_x).max(0.0)).ceil(),
            outline.height
                + ((clip_radius + shadow.spread - shadow.offset_y).max(0.0)).ceil()
                + ((clip_radius + shadow.spread + shadow.offset_y).max(0.0)).ceil(),
        );
        if radius <= 1.0 {
            let box_radii = CornerRadii {
                top_left: corner_radii[0],
                top_right: corner_radii[1],
                bottom_right: corner_radii[2],
                bottom_left: corner_radii[3],
            };
            let _ = cr.save();
            cr.set_fill_rule(cairo::FillRule::EvenOdd);
            cr.new_path();
            Canvas::new(cr).gsk_rounded_rect_path(outline, radii);
            cr.rectangle(clip_box.x, clip_box.y, clip_box.width, clip_box.height);
            cr.clip();
            cr.set_source_rgba(
                shadow.colour.r,
                shadow.colour.g,
                shadow.colour.b,
                shadow.colour.a,
            );
            cr.new_path();
            Canvas::new(cr).gsk_rounded_rect_path(box_rect, box_radii);
            let _ = cr.fill();
            let _ = cr.restore();
            return;
        }
        let _ = cr.save();
        cr.set_fill_rule(cairo::FillRule::EvenOdd);
        cr.new_path();
        Canvas::new(cr).gsk_rounded_rect_path(outline, radii);
        cr.rectangle(clip_box.x, clip_box.y, clip_box.width, clip_box.height);
        cr.clip();
        let base_x = (box_rect.x - clip_radius).floor() as i32;
        let base_y = (box_rect.y - clip_radius).floor() as i32;
        let base_w = (box_rect.x + box_rect.width + clip_radius).ceil() as i32 - base_x;
        let base_h = (box_rect.y + box_rect.height + clip_radius).ceil() as i32 - base_y;
        let mut remaining = vec![IRect {
            x: base_x,
            y: base_y,
            width: base_w,
            height: base_h,
        }];
        draw_outset_corners(
            cr,
            &box_rect,
            corner_radii,
            radius,
            clip_radius,
            shadow,
            &mut remaining,
        );
        for side in 0..4 {
            let (drawn, flags) = outset_side_region(box_rect, clip_radius, side);
            let _ = cr.save();
            clip_rects(cr, &remaining);
            cr.rectangle(
                f64::from(drawn.x),
                f64::from(drawn.y),
                drawn.width as f64,
                drawn.height as f64,
            );
            cr.clip();
            draw_gsk_shadow(cr, &box_rect, corner_radii, radius, shadow.colour, flags);
            let _ = cr.restore();
            remaining = subtract_rect(&remaining, drawn);
        }
        let _ = cr.save();
        clip_rects(cr, &remaining);
        draw_gsk_shadow(
            cr,
            &box_rect,
            corner_radii,
            radius,
            shadow.colour,
            BlurFlags::none(),
        );
        let _ = cr.restore();
        let _ = cr.restore();
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_outset_corners(
    cr: &Context,
    box_rect: &Rect,
    corner_radii: [f64; 4],
    radius: f64,
    clip_radius: f64,
    shadow: &GskShadow,
    remaining: &mut Vec<IRect>,
) {
    for (corner, &corner_radius) in corner_radii.iter().enumerate() {
        let geometry = outset_corner_geometry(*box_rect, corner, corner_radius, clip_radius);
        let drawn = geometry.drawn;
        let _ = cr.save();
        clip_rects(cr, remaining);
        if outset_corner_overlaps(*box_rect, corner_radii, corner, clip_radius, drawn) {
            cr.rectangle(
                f64::from(drawn.x),
                f64::from(drawn.y),
                drawn.width as f64,
                drawn.height as f64,
            );
            cr.clip();
            draw_gsk_shadow(
                cr,
                box_rect,
                corner_radii,
                radius,
                shadow.colour,
                BlurFlags::both(),
            );
        } else {
            draw_gsk_shadow_corner(
                cr,
                box_rect,
                corner_radii,
                radius,
                clip_radius as i32,
                geometry.radius,
                shadow.colour,
                &drawn,
                geometry.x,
                geometry.y,
                geometry.sx,
                geometry.sy,
            );
        }
        let _ = cr.restore();
        *remaining = subtract_rect(remaining, drawn);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct IRect {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

fn shrink_rounded_rect(
    rect: Rect,
    radii: CornerRadii,
    top: f64,
    right: f64,
    bottom: f64,
    left: f64,
) -> (Rect, CornerRadii) {
    let shrink = |radius: f64, horizontal: f64, vertical: f64| {
        if radius <= 0.0 {
            return 0.0;
        }
        let w = radius - horizontal;
        let h = radius - vertical;
        if w <= 0.0 || h <= 0.0 { 0.0 } else { w.min(h) }
    };
    let out = Rect::new(
        rect.x + left,
        rect.y + top,
        rect.width - left - right,
        rect.height - top - bottom,
    );
    let max = out.width.min(out.height) / 2.0;
    let clamp = |v: f64| v.clamp(0.0, max);
    let r = CornerRadii {
        top_left: clamp(shrink(radii.top_left, left, top)),
        top_right: clamp(shrink(radii.top_right, right, top)),
        bottom_right: clamp(shrink(radii.bottom_right, right, bottom)),
        bottom_left: clamp(shrink(radii.bottom_left, left, bottom)),
    };
    (out, r)
}

fn subtract_rect(region: &[IRect], cut: IRect) -> Vec<IRect> {
    let mut out = Vec::new();
    let cx1 = cut.x;
    let cy1 = cut.y;
    let cx2 = cut.x + cut.width;
    let cy2 = cut.y + cut.height;
    for r in region {
        let x1 = r.x;
        let y1 = r.y;
        let x2 = r.x + r.width;
        let y2 = r.y + r.height;
        if cx2 <= x1 || cx1 >= x2 || cy2 <= y1 || cy1 >= y2 {
            out.push(*r);
            continue;
        }
        if cy1 > y1 {
            out.push(IRect {
                x: x1,
                y: y1,
                width: x2 - x1,
                height: cy1 - y1,
            });
        }
        if cy2 < y2 {
            out.push(IRect {
                x: x1,
                y: cy2,
                width: x2 - x1,
                height: y2 - cy2,
            });
        }
        let my1 = y1.max(cy1);
        let my2 = y2.min(cy2);
        if my2 <= my1 {
            continue;
        }
        if cx1 > x1 {
            out.push(IRect {
                x: x1,
                y: my1,
                width: cx1 - x1,
                height: my2 - my1,
            });
        }
        if cx2 < x2 {
            out.push(IRect {
                x: cx2,
                y: my1,
                width: x2 - cx2,
                height: my2 - my1,
            });
        }
    }
    out.into_iter()
        .filter(|rect| rect.width > 0 && rect.height > 0)
        .collect()
}

fn clip_rects(cr: &Context, rects: &[IRect]) {
    cr.new_path();
    if rects.is_empty() {
        cr.rectangle(0.0, 0.0, 0.0, 0.0);
    } else {
        for rect in rects {
            cr.rectangle(
                f64::from(rect.x),
                f64::from(rect.y),
                f64::from(rect.width),
                f64::from(rect.height),
            );
        }
    }
    cr.clip();
}

#[derive(Clone, Copy)]
struct BlurFlags {
    x: bool,
    y: bool,
    repeat: bool,
}

impl BlurFlags {
    fn none() -> Self {
        Self {
            x: false,
            y: false,
            repeat: false,
        }
    }

    fn both() -> Self {
        Self {
            x: true,
            y: true,
            repeat: false,
        }
    }

    fn repeat_x() -> Self {
        Self {
            x: true,
            y: false,
            repeat: true,
        }
    }

    fn repeat_y() -> Self {
        Self {
            x: false,
            y: true,
            repeat: true,
        }
    }
}

fn blur_compute_pixels(radius: f64) -> f64 {
    const GAUSSIAN_SCALE: f64 = 1.879_971_205_973_250_4;
    (radius * GAUSSIAN_SCALE * 1.5 + 0.5).floor()
}

fn apply_current_scale(cr: &Context, x_scale: &mut f64, y_scale: &mut f64) {
    let matrix = cr.matrix();
    let (sx, sy) = if matrix.xx() != 0.0 || matrix.yx() != 0.0 {
        let xs = (matrix.xx() * matrix.xx() + matrix.yx() * matrix.yx()).sqrt();
        let ys = (matrix.xx() * matrix.yy() - matrix.yx() * matrix.xy()) / xs;
        (xs, ys)
    } else if matrix.xy() != 0.0 || matrix.yy() != 0.0 {
        let ys = (matrix.xy() * matrix.xy() + matrix.yy() * matrix.yy()).sqrt();
        let xs = (matrix.xx() * matrix.yy() - matrix.yx() * matrix.xy()) / ys;
        (xs, ys)
    } else {
        return;
    };
    *x_scale *= sx.abs();
    *y_scale *= sy.abs();
}

#[allow(clippy::too_many_arguments)]
fn draw_gsk_shadow_corner(
    cr: &Context,
    box_rect: &Rect,
    corner_radii: [f64; 4],
    radius: f64,
    _clip_radius: i32,
    corner_radius: f64,
    colour: Paint,
    drawn: &IRect,
    x: f64,
    y: f64,
    sx: f64,
    sy: f64,
) {
    let clip_radius = blur_compute_pixels(radius);
    cr.rectangle(
        f64::from(drawn.x),
        f64::from(drawn.y),
        drawn.width as f64,
        drawn.height as f64,
    );
    cr.clip();
    let mask_w = drawn.width + clip_radius as i32;
    let mask_h = drawn.height + clip_radius as i32;
    if mask_w <= 0 || mask_h <= 0 {
        return;
    }
    let Ok(mut mask) = ImageSurface::create(Format::A8, mask_w, mask_h) else {
        return;
    };
    {
        let Ok(mask_cr) = Context::new(&mask) else {
            return;
        };
        let corner_box = Rect::new(
            clip_radius,
            clip_radius,
            2.0 * drawn.width as f64,
            2.0 * drawn.height as f64,
        );
        let radii = CornerRadii {
            top_left: corner_radius,
            top_right: 0.0,
            bottom_right: 0.0,
            bottom_left: 0.0,
        };
        mask_cr.new_path();
        Canvas::new(&mask_cr).gsk_rounded_rect_path(corner_box, radii);
        mask_cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
        let _ = mask_cr.fill();
    }
    mask.flush();
    let int_radius = radius as i32;
    if int_radius > 1 {
        let stride = mask.stride() as usize;
        let height_px = mask.height() as usize;
        if let Ok(mut data) = mask.data() {
            box_blur(data.as_mut(), stride, height_px, int_radius);
        }
        mask.mark_dirty();
    }
    let pattern = cairo::SurfacePattern::create(&mask);
    let mut matrix = cairo::Matrix::identity();
    matrix.scale(sx, sy);
    matrix.translate(-x, -y);
    pattern.set_matrix(matrix);
    cr.set_source_rgba(colour.r, colour.g, colour.b, colour.a);
    let _ = cr.mask(&pattern);
    let _ = (box_rect, corner_radii);
}

fn draw_gsk_shadow(
    cr: &Context,
    box_rect: &Rect,
    corner_radii: [f64; 4],
    radius: f64,
    colour: Paint,
    flags: BlurFlags,
) {
    let radii = CornerRadii {
        top_left: corner_radii[0],
        top_right: corner_radii[1],
        bottom_right: corner_radii[2],
        bottom_left: corner_radii[3],
    };
    cr.set_source_rgba(colour.r, colour.g, colour.b, colour.a);
    if radius <= 1.0 || (!flags.x && !flags.y) {
        cr.set_fill_rule(cairo::FillRule::EvenOdd);
        cr.new_path();
        Canvas::new(cr).gsk_rounded_rect_path(*box_rect, radii);
        let _ = cr.fill();
        return;
    }
    let Ok((clip_x1, clip_y1, clip_x2, clip_y2)) = cr.clip_extents() else {
        return;
    };
    let clip_radius = blur_compute_pixels(radius);
    let (mut x_scale, mut y_scale) = cr.target().device_scale();
    apply_current_scale(cr, &mut x_scale, &mut y_scale);
    let mut clip_width =
        x_scale * (clip_x2 - clip_x1 + if flags.x { 2.0 * clip_radius } else { 0.0 });
    let mut clip_height =
        y_scale * (clip_y2 - clip_y1 + if flags.y { 2.0 * clip_radius } else { 0.0 });
    if flags.repeat {
        if !flags.x {
            clip_width = 1.0;
        }
        if !flags.y {
            clip_height = 1.0;
        }
    }
    let width = (clip_width as i32).max(1);
    let height = (clip_height as i32).max(1);
    let Ok(mut mask) = ImageSurface::create(Format::A8, width, height) else {
        return;
    };
    mask.set_device_scale(x_scale, y_scale);
    mask.set_device_offset(
        x_scale * (if flags.x { clip_radius } else { 0.0 } - clip_x1),
        y_scale * (if flags.y { clip_radius } else { 0.0 } - clip_y1),
    );
    {
        let Ok(mask_cr) = Context::new(&mask) else {
            return;
        };
        mask_cr.set_fill_rule(cairo::FillRule::EvenOdd);
        Canvas::new(&mask_cr).gsk_rounded_rect_path(*box_rect, radii);
        mask_cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
        let _ = mask_cr.fill();
    }
    mask.flush();
    let scaled_radius = ((x_scale + 0.0001) * radius).round() as i32;
    if scaled_radius > 1 {
        let stride = mask.stride() as usize;
        let height_px = mask.height() as usize;
        if let Ok(mut data) = mask.data() {
            box_blur_flags(
                data.as_mut(),
                stride,
                height_px,
                scaled_radius,
                flags.x,
                flags.y,
            );
        }
        mask.mark_dirty();
    }
    cr.set_source_rgba(colour.r, colour.g, colour.b, colour.a);
    if flags.repeat {
        let pattern = cairo::SurfacePattern::create(&mask);
        pattern.set_extend(cairo::Extend::Repeat);
        let _ = cr.mask(&pattern);
    } else {
        let _ = cr.mask_surface(&mask, 0.0, 0.0);
    }
}

fn box_blur(buffer: &mut [u8], stride: usize, height: usize, radius: i32) {
    box_blur_flags(buffer, stride, height, radius, true, true);
}

fn box_blur_flags(
    buffer: &mut [u8],
    stride: usize,
    height: usize,
    radius: i32,
    blur_x: bool,
    blur_y: bool,
) {
    if radius <= 1 || stride == 0 || height == 0 || (!blur_x && !blur_y) {
        return;
    }
    const GAUSSIAN_SCALE: f64 = 1.879_971_205_973_250_4;
    let d = (GAUSSIAN_SCALE * f64::from(radius)) as usize;
    if d == 0 {
        return;
    }
    let width = stride;
    let mut flipped = vec![0u8; width * height];
    if blur_y {
        flip_buffer(&mut flipped, buffer, width, height);
        blur_rows(&mut flipped, buffer, height, width, d);
        flip_buffer(buffer, &flipped, height, width);
    }
    if blur_x {
        blur_rows(buffer, &mut flipped, width, height, d);
    }
}

fn flip_buffer(dst: &mut [u8], src: &[u8], width: usize, height: usize) {
    for y in 0..height {
        for x in 0..width {
            dst[x * height + y] = src[y * width + x];
        }
    }
}

fn blur_rows(dst: &mut [u8], tmp: &mut [u8], width: usize, height: usize, d: usize) {
    for y in 0..height {
        let start = y * width;
        let row = &mut dst[start..start + width];
        let temp = &mut tmp[..width];
        if d % 2 == 1 {
            blur_xspan(row, temp, width, d, 0);
            blur_xspan(row, temp, width, d, 0);
            blur_xspan(row, temp, width, d, 0);
        } else {
            blur_xspan(row, temp, width, d, 1);
            blur_xspan(row, temp, width, d, -1);
            blur_xspan(row, temp, width, d + 1, 0);
        }
    }
}

fn blur_xspan(row: &mut [u8], tmp: &mut [u8], width: usize, d: usize, shift: i32) {
    let offset = if d % 2 == 1 {
        (d / 2) as i32
    } else {
        ((d as i32) - shift) / 2
    };
    let mut sum: i32 = 0;
    for i in (offset - d as i32)..(width as i32 + offset) {
        if i >= 0 && (i as usize) < width {
            sum += i32::from(row[i as usize]);
        }
        if i >= offset {
            if i >= d as i32 {
                sum -= i32::from(row[(i - d as i32) as usize]);
            }
            let idx = (i - offset) as usize;
            if idx < width {
                tmp[idx] = ((sum + (d as i32) / 2) / (d as i32)) as u8;
            }
        }
    }
    row.copy_from_slice(&tmp[..width]);
}

struct OutsetCornerGeometry {
    drawn: IRect,
    radius: f64,
    x: f64,
    y: f64,
    sx: f64,
    sy: f64,
}

fn outset_corner_geometry(
    box_rect: Rect,
    corner: usize,
    corner_radius: f64,
    clip_radius: f64,
) -> OutsetCornerGeometry {
    let left = corner == 0 || corner == 3;
    let top = corner == 0 || corner == 1;
    let mut radius = corner_radius;
    if radius > 0.0 {
        radius = radius.min(box_rect.width / 2.0).min(box_rect.height / 2.0);
    }
    let (x1, x2, x, sx) = if left {
        (
            (box_rect.x - clip_radius).floor() as i32,
            (box_rect.x + corner_radius + clip_radius).ceil() as i32,
            (box_rect.x - clip_radius).floor(),
            1.0,
        )
    } else {
        (
            (box_rect.x + box_rect.width - corner_radius - clip_radius).floor() as i32,
            (box_rect.x + box_rect.width + clip_radius).ceil() as i32,
            (box_rect.x + box_rect.width + clip_radius).ceil(),
            -1.0,
        )
    };
    let (y1, y2, y, sy) = if top {
        (
            (box_rect.y - clip_radius).floor() as i32,
            (box_rect.y + corner_radius + clip_radius).ceil() as i32,
            (box_rect.y - clip_radius).floor(),
            1.0,
        )
    } else {
        (
            (box_rect.y + box_rect.height - corner_radius - clip_radius).floor() as i32,
            (box_rect.y + box_rect.height + clip_radius).ceil() as i32,
            (box_rect.y + box_rect.height + clip_radius).ceil(),
            -1.0,
        )
    };
    OutsetCornerGeometry {
        drawn: IRect {
            x: x1,
            y: y1,
            width: x2 - x1,
            height: y2 - y1,
        },
        radius,
        x,
        y,
        sx,
        sy,
    }
}

fn outset_corner_overlaps(
    box_rect: Rect,
    corner_radii: [f64; 4],
    corner: usize,
    clip_radius: f64,
    drawn: IRect,
) -> bool {
    let left = corner == 0 || corner == 3;
    let top = corner == 0 || corner == 1;
    let max_other_width = if left {
        corner_radii[1].max(corner_radii[2])
    } else {
        corner_radii[0].max(corner_radii[3])
    };
    let max_other_height = if top {
        corner_radii[2].max(corner_radii[3])
    } else {
        corner_radii[0].max(corner_radii[1])
    };
    let overlap_x = if left {
        let x3 = (box_rect.x + box_rect.width - max_other_width - clip_radius).floor();
        f64::from(drawn.x + drawn.width) > x3
    } else {
        let x3 = (box_rect.x + max_other_width + clip_radius).ceil();
        x3 > f64::from(drawn.x)
    };
    let overlap_y = if top {
        let y3 = (box_rect.y + box_rect.height - max_other_height - clip_radius).floor();
        f64::from(drawn.y + drawn.height) > y3
    } else {
        let y3 = (box_rect.y + max_other_height + clip_radius).ceil();
        y3 > f64::from(drawn.y)
    };
    overlap_x || overlap_y
}

fn outset_side_region(box_rect: Rect, clip_radius: f64, side: usize) -> (IRect, BlurFlags) {
    let flags = match side {
        0 => BlurFlags::repeat_y(),
        2 => BlurFlags::repeat_y(),
        1 => BlurFlags::repeat_x(),
        _ => BlurFlags::repeat_x(),
    };
    let (x1, x2, y1, y2) = match side {
        0 => (
            (box_rect.x - clip_radius).floor() as i32,
            (box_rect.x + box_rect.width + clip_radius).ceil() as i32,
            (box_rect.y - clip_radius).floor() as i32,
            (box_rect.y + clip_radius).ceil() as i32,
        ),
        1 => (
            (box_rect.x + box_rect.width - clip_radius).floor() as i32,
            (box_rect.x + box_rect.width + clip_radius).ceil() as i32,
            (box_rect.y - clip_radius).floor() as i32,
            (box_rect.y + box_rect.height + clip_radius).ceil() as i32,
        ),
        2 => (
            (box_rect.x - clip_radius).floor() as i32,
            (box_rect.x + box_rect.width + clip_radius).ceil() as i32,
            (box_rect.y + box_rect.height - clip_radius).floor() as i32,
            (box_rect.y + box_rect.height + clip_radius).ceil() as i32,
        ),
        _ => (
            (box_rect.x - clip_radius).floor() as i32,
            (box_rect.x + clip_radius).ceil() as i32,
            (box_rect.y - clip_radius).floor() as i32,
            (box_rect.y + box_rect.height + clip_radius).ceil() as i32,
        ),
    };
    (
        IRect {
            x: x1,
            y: y1,
            width: x2 - x1,
            height: y2 - y1,
        },
        flags,
    )
}
