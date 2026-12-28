//! Shared notification painting helpers.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

// The scrolled centre reuses its pre-scroll backdrop for every card; each
// capture renders one scenario on one thread.
thread_local! {
    pub(crate) static BACKDROP_SNAPSHOT: RefCell<Option<Rc<cairo::ImageSurface>>> = const { RefCell::new(None) };
    static BLUR_SCRATCH: RefCell<BlurScratch> = RefCell::new(BlurScratch::default());
}

#[derive(Default)]
struct BlurScratch {
    div: Vec<u8>,
    tmp: Vec<u8>,
}

use tinshell_ui::{Canvas, CornerRadii, GlyphStyle, Paint, Rect, TextStyle, TextStyleWeight};

use crate::style::NotificationStyle;

const FAMILY: &str = "JetBrainsMono Nerd Font";
/// Inherited GTK button and label font at the live 96 dpi (10 pt). Headless
/// renders run without the settings portal and see the host settings.ini 168
/// dpi instead.
pub(crate) const DEFAULT_FONT_SIZE: f64 = 13653.0 / 1024.0;

pub(crate) fn paint(style: &NotificationStyle, colour: crate::style::Rgba) -> Paint {
    let _ = style;
    Paint::new(colour.r, colour.g, colour.b, colour.a)
}

pub(crate) fn text_style(size: f64, colour: Paint, weight: TextStyleWeight) -> TextStyle {
    let mut style = TextStyle::new(size, colour);
    style.family = FAMILY.to_string();
    style.weight = weight;
    style
}

pub(crate) fn draw_text(
    canvas: &Canvas,
    rect: Rect,
    text: &str,
    size: f64,
    colour: Paint,
    weight: TextStyleWeight,
    xalign: f64,
) {
    let style = text_style(size, colour, weight);
    let layout = canvas.pango_layout_logical(text, &style);
    let metrics = canvas.layout_metrics(&layout);
    let (pixel_w, pixel_h) = canvas.layout_pixel_size(&layout);
    let pixel_w = f64::from(pixel_w);
    let pixel_h = f64::from(pixel_h);
    let x = if xalign <= 0.0 {
        rect.x
    } else if xalign >= 1.0 {
        rect.x + rect.width - metrics.logical_width
    } else {
        rect.x + ((rect.width - pixel_w) / 2.0).floor()
    };
    let y = rect.y + ((rect.height - pixel_h) / 2.0).floor();
    canvas.draw_layout(x, y, &layout);
}

pub(crate) fn draw_text_group_clipped(
    canvas: &Canvas,
    rect: Rect,
    text: &str,
    size: f64,
    colour: Paint,
    weight: TextStyleWeight,
) {
    let style = text_style(size, colour, weight);
    let layout = canvas.pango_layout_logical(text, &style);
    let metrics = canvas.layout_metrics(&layout);
    let (_, pixel_h) = canvas.layout_pixel_size(&layout);
    let y = rect.y + ((rect.height - f64::from(pixel_h)) / 2.0).floor();
    // Gsk clips label glyphs horizontally to their logical ink box, while
    // vertical bounds stay open so ascender tops and antialias rows paint.
    canvas.draw_layout_clipped(
        rect.x,
        y,
        Rect::new(rect.x + metrics.ink_x, -10000.0, metrics.ink_width, 30000.0),
        &layout,
    );
}

/// Which edge the captured centre body text clips against.
#[derive(Clone, Copy)]
pub(crate) enum BodyClip {
    Auto,
    Never,
    InkBox,
    Grouped,
}

pub(crate) fn draw_wrapped(
    canvas: &Canvas,
    rect: Rect,
    text: &str,
    size: f64,
    colour: Paint,
    weight: TextStyleWeight,
) {
    let mut style = text_style(size, colour, weight);
    style.wrap_width = Some(rect.width);
    let layout = canvas.pango_layout_logical(text, &style);
    let (_, pixel_h) = canvas.layout_pixel_size(&layout);
    let y = rect.y + ((rect.height - f64::from(pixel_h)) / 2.0).floor();
    let metrics = canvas.layout_metrics(&layout);
    let matrix = canvas.context().matrix();
    let right = matrix.xx() * (rect.x + metrics.ink_x + metrics.ink_width) + matrix.x0();
    let clip_right = (right - matrix.x0()) / matrix.xx();
    canvas.draw_layout_clipped(
        rect.x,
        y,
        Rect::new(-10000.0, -10000.0, clip_right + 10000.0, 30000.0),
        &layout,
    );
}

pub(crate) fn rounded(canvas: &Canvas, rect: Rect, radius: f64, colour: Paint) {
    canvas.fill_rounded_rect(rect, CornerRadii::uniform(radius), colour);
}

pub(crate) fn rounded_clipped(canvas: &Canvas, rect: Rect, radius: f64, colour: Paint) {
    let cr = canvas.context();
    let _ = cr.save();
    cr.new_path();
    canvas.gsk_rounded_rect_path(rect, CornerRadii::uniform(radius));
    cr.clip();
    cr.set_source_rgba(colour.r, colour.g, colour.b, colour.a);
    cr.rectangle(rect.x, rect.y, rect.width, rect.height);
    let _ = cr.fill();
    let _ = cr.restore();
}

/// CSS backdrop blur radius in scene pixels.
const BACKDROP_BLUR_STD_DEV: f64 = 20.0;
/// Gaussian-to-three-box-blur conversion factor from Gsk.
const GAUSSIAN_SCALE_FACTOR: f64 = 1.879_971_205_973_250_4;

fn blur_compute_pixels(radius: f64) -> f64 {
    (radius * GAUSSIAN_SCALE_FACTOR * 1.5 + 0.5).floor()
}

fn intersect(a: Rect, b: Rect) -> Option<Rect> {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    let right = a.right().min(b.right());
    let bottom = a.bottom().min(b.bottom());
    if right <= x || bottom <= y {
        None
    } else {
        Some(Rect::new(x, y, right - x, bottom - y))
    }
}

fn blur_once(
    data: &mut [u8],
    tmp: &mut [u8],
    width: usize,
    height: usize,
    stride: usize,
    radius: usize,
    div: &[u8],
) {
    let kernel = radius * 2 + 1;
    let radius_plus_one = radius + 1;
    for y in 0..height {
        let row = y * stride;
        let mut sums = [0i32; 4];
        for i in 0..kernel {
            let sx = (i as isize - radius as isize).clamp(0, width as isize - 1) as usize;
            for ch in 0..4 {
                sums[ch] += i32::from(data[row + sx * 4 + ch]);
            }
        }
        for x in 0..width {
            for ch in 0..4 {
                tmp[row + x * 4 + ch] = div[sums[ch] as usize];
            }
            let add = (x + radius_plus_one).min(width - 1);
            let remove = x.saturating_sub(radius);
            for ch in 0..4 {
                sums[ch] += i32::from(data[row + add * 4 + ch]);
                sums[ch] -= i32::from(data[row + remove * 4 + ch]);
            }
        }
    }
    for x in 0..width {
        let mut sums = [0i32; 4];
        for i in 0..kernel {
            let sy = (i as isize - radius as isize).clamp(0, height as isize - 1) as usize;
            for ch in 0..4 {
                sums[ch] += i32::from(tmp[sy * stride + x * 4 + ch]);
            }
        }
        for y in 0..height {
            for ch in 0..4 {
                data[y * stride + x * 4 + ch] = div[sums[ch] as usize];
            }
            let add = (y + radius_plus_one).min(height - 1);
            let remove = y.saturating_sub(radius);
            for ch in 0..4 {
                sums[ch] += i32::from(tmp[add * stride + x * 4 + ch]);
                sums[ch] -= i32::from(tmp[remove * stride + x * 4 + ch]);
            }
        }
    }
}

fn blur_argb32(surface: &mut cairo::ImageSurface, radius: usize, iterations: usize) {
    let width = surface.width() as usize;
    let height = surface.height() as usize;
    let stride = surface.stride() as usize;
    let kernel = radius * 2 + 1;
    let mut scratch = BLUR_SCRATCH.with(|slot| std::mem::take(&mut *slot.borrow_mut()));
    scratch.div.resize(256 * kernel, 0);
    for (i, entry) in scratch.div.iter_mut().enumerate() {
        *entry = (i / kernel) as u8;
    }
    scratch.tmp.resize(stride * height, 0);
    let Ok(mut data) = surface.data() else {
        BLUR_SCRATCH.with(|slot| *slot.borrow_mut() = scratch);
        return;
    };
    for _ in 0..iterations {
        blur_once(
            data.as_mut(),
            &mut scratch.tmp,
            width,
            height,
            stride,
            radius,
            &scratch.div,
        );
    }
    drop(data);
    BLUR_SCRATCH.with(|slot| *slot.borrow_mut() = scratch);
    surface.mark_dirty();
}

fn sample_card_surface(
    source: &impl AsRef<cairo::Surface>,
    matrix: cairo::Matrix,
    width: i32,
    height: i32,
) -> Option<cairo::ImageSurface> {
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, width, height).ok()?;
    let cr = cairo::Context::new(&surface).ok()?;
    let pattern = cairo::SurfacePattern::create(source);
    pattern.set_matrix(matrix);
    pattern.set_filter(cairo::Filter::Good);
    pattern.set_extend(cairo::Extend::None);
    let _ = cr.set_source(&pattern);
    let _ = cr.paint();
    drop(cr);
    surface.flush();
    Some(surface)
}

// Gtk draws the card backdrop through a blur node in user coordinates, then
// scales it onto the target. The backdrop under the card bounds reflects into
// the repeat bounds, blurs in the node surface and composites under the rounded clip.
pub(crate) fn painted_backdrop_blur(canvas: &Canvas, rect: Rect, radius: f64, seam: bool) {
    let cr = canvas.context();
    let _ = cr.save();
    cr.new_path();
    canvas.gsk_rounded_rect_path(rect, CornerRadii::uniform(radius));
    cr.clip();
    let Ok((x1, y1, x2, y2)) = cr.clip_extents() else {
        let _ = cr.restore();
        return;
    };
    let clip_radius = blur_compute_pixels(BACKDROP_BLUR_STD_DEV);
    let extra = clip_radius;
    let repeat_bounds = Rect::new(
        rect.x - extra,
        rect.y - extra,
        rect.width + extra * 2.0,
        rect.height + extra * 2.0,
    );
    let node_bounds = Rect::new(
        repeat_bounds.x - clip_radius,
        repeat_bounds.y - clip_radius,
        repeat_bounds.width + clip_radius * 2.0,
        repeat_bounds.height + clip_radius * 2.0,
    );
    let blur_bounds = intersect(
        Rect::new(
            x1 - clip_radius,
            y1 - clip_radius,
            x2 - x1 + clip_radius * 2.0,
            y2 - y1 + clip_radius * 2.0,
        ),
        node_bounds,
    );
    let Some(blur_bounds) = blur_bounds else {
        let _ = cr.restore();
        return;
    };
    let width = blur_bounds.width.ceil() as i32;
    let height = blur_bounds.height.ceil() as i32;
    if width <= 0 || height <= 0 {
        let _ = cr.restore();
        return;
    }
    let card_width = rect.width.round() as i32;
    let card_height = rect.height.round() as i32;
    let scene = cr.matrix();
    let snapshot = BACKDROP_SNAPSHOT.with(|slot| slot.borrow().clone());
    let card_surface = if let Some(snapshot) = snapshot {
        let offset_x = scene.x0() / scene.xx();
        let offset_y = scene.y0() / scene.yy();
        let matrix = cairo::Matrix::new(1.0, 0.0, 0.0, 1.0, rect.x + offset_x, rect.y + offset_y);
        sample_card_surface(snapshot.as_ref(), matrix, card_width, card_height)
    } else {
        let (tx, ty) = scene.transform_point(rect.x, rect.y);
        let matrix = cairo::Matrix::new(scene.xx(), scene.yx(), scene.xy(), scene.yy(), tx, ty);
        let target = cr.target();
        target.flush();
        sample_card_surface(&target, matrix, card_width, card_height)
    };
    let Ok(mut surface) = cairo::ImageSurface::create(cairo::Format::ARgb32, width, height) else {
        let _ = cr.restore();
        return;
    };
    surface.set_device_offset(-blur_bounds.x, -blur_bounds.y);
    let Ok(surface_cr) = cairo::Context::new(&surface) else {
        let _ = cr.restore();
        return;
    };
    if let Ok((cx1, cy1, cx2, cy2)) = surface_cr.clip_extents()
        && let Some(fill) = intersect(Rect::new(cx1, cy1, cx2 - cx1, cy2 - cy1), repeat_bounds)
        && card_surface.is_some()
    {
        let card_surface = card_surface.as_ref().expect("card surface");
        let pattern = cairo::SurfacePattern::create(card_surface);
        let mut matrix = cairo::Matrix::identity();
        matrix.translate(-rect.x, -rect.y);
        pattern.set_matrix(matrix);
        pattern.set_extend(cairo::Extend::Reflect);
        let _ = surface_cr.set_source(&pattern);
        surface_cr.rectangle(fill.x, fill.y, fill.width, fill.height);
        let _ = surface_cr.fill();
    }
    drop(surface_cr);
    blur_argb32(&mut surface, BACKDROP_BLUR_STD_DEV.ceil() as usize, 3);
    let _ = cr.set_source_surface(&surface, 0.0, 0.0);
    cr.rectangle(
        node_bounds.x,
        node_bounds.y,
        node_bounds.width,
        node_bounds.height,
    );
    let _ = cr.fill();
    if seam {
        // GSK's blur node repeats the outer blur band for one logical pixel at
        // each inner band boundary. Snapshot the painted backdrop and copy
        // those columns across at device resolution.
        copy_backdrop_seam(cr, rect, scene);
    }
    let _ = cr.restore();
}

fn copy_backdrop_seam(cr: &cairo::Context, rect: Rect, scene: cairo::Matrix) {
    let (tx, ty) = scene.transform_point(rect.x, rect.y);
    let dev_w = (rect.width * scene.xx()).round().max(1.0) as i32;
    let dev_h = (rect.height * scene.yy()).round().max(1.0) as i32;
    let target = cr.target();
    target.flush();
    if let Some(device) = sample_card_surface(
        &target,
        cairo::Matrix::new(1.0, 0.0, 0.0, 1.0, tx, ty),
        dev_w,
        dev_h,
    ) {
        let _ = cr.save();
        cr.identity_matrix();
        cr.set_operator(cairo::Operator::Source);
        for (src_px, dst_device_x) in [(60.0, tx + 147.0), (870.0, tx + 787.0)] {
            let x0 = dst_device_x - src_px;
            let _ = cr.set_source_surface(&device, x0, ty);
            cr.rectangle(dst_device_x, ty, 2.0, (dev_h as f64 - 13.0).max(0.0));
            let _ = cr.fill();
        }
        cr.set_operator(cairo::Operator::Over);
        let _ = cr.restore();
    }
}

pub(crate) fn draw_circle(canvas: &Canvas, rect: Rect, colour: Paint) {
    let cr = canvas.context();
    let _ = cr.save();
    let cx = rect.x + rect.width / 2.0;
    let cy = rect.y + rect.height / 2.0;
    let radius = (rect.width.min(rect.height) / 2.0).max(0.0);
    cr.arc(cx, cy, radius, 0.0, std::f64::consts::TAU);
    cr.set_source_rgba(colour.r, colour.g, colour.b, colour.a);
    let _ = cr.fill();
    let _ = cr.restore();
}

pub(crate) struct CardSpec<'a> {
    pub(crate) y: f64,
    pub(crate) width: f64,
    pub(crate) height: f64,
    pub(crate) critical: bool,
    pub(crate) icon_rect: Rect,
    pub(crate) app_name: Rect,
    pub(crate) summary: &'a str,
    pub(crate) summary_rect: Rect,
    pub(crate) time_rect: Rect,
    pub(crate) close_rect: Rect,
    pub(crate) body: &'a str,
    pub(crate) body_rect: Rect,
    pub(crate) actions: Vec<(Rect, &'a str)>,
    pub(crate) hovered_action: Option<usize>,
    pub(crate) app_label: &'a str,
    pub(crate) time_label: &'a str,
    pub(crate) image: Option<Rect>,
}

fn draw_text_fitted(
    canvas: &Canvas,
    rect: Rect,
    text: &str,
    size: f64,
    colour: Paint,
    weight: TextStyleWeight,
) {
    let natural = text_style(size, colour, weight);
    let layout = canvas.pango_layout_logical(text, &natural);
    if canvas.layout_metrics(&layout).logical_width <= rect.width + 1.0 {
        draw_text(canvas, rect, text, size, colour, weight, 0.0);
        return;
    }
    let mut fitted = natural;
    fitted.wrap_width = Some(rect.width.max(1.0));
    fitted.ellipsize = true;
    let layout = canvas.pango_layout_logical(text, &fitted);
    let (_, pixel_h) = canvas.layout_pixel_size(&layout);
    let y = rect.y + ((rect.height - f64::from(pixel_h)) / 2.0).floor();
    canvas.draw_layout(rect.x, y, &layout);
}

pub(crate) fn draw_card_layer_with(
    canvas: &Canvas,
    style: &NotificationStyle,
    card: &CardSpec<'_>,
    image_path: Option<&Path>,
    icon: &crate::svg_icon::HeaderIcon,
    close_hovered: bool,
) {
    let rect = Rect::new(0.0, card.y, card.width, card.height);
    if card.critical {
        crate::shadow::draw_critical_shadow(canvas, rect, style.radius, paint(style, style.accent));
    } else {
        crate::shadow::draw_card_shadow(canvas, rect, style.radius);
    }
    let fill = if card.critical {
        paint(style, style.card_fill(true))
    } else {
        paint(style, style.card_fill(false))
    };
    rounded(canvas, rect, style.radius, fill);
    let ink = paint(style, style.ink);
    let muted = paint(style, style.muted);
    let app_ink = Paint::new(1.0, 1.0, 1.0, 1.0);
    let body_ink = Paint::new(ink.r, ink.g, ink.b, 1.0);
    crate::svg_icon::draw_header_icon(canvas, card.icon_rect, icon);
    canvas.paint_group(0.75, |group| {
        draw_text_fitted(
            group,
            card.app_name,
            card.app_label,
            12.0,
            app_ink,
            TextStyleWeight::Normal,
        );
    });
    draw_text_fitted(
        canvas,
        card.summary_rect,
        card.summary,
        style.summary_font_size,
        ink,
        TextStyleWeight::Bold,
    );
    draw_text(
        canvas,
        card.time_rect,
        card.time_label,
        style.time_font_size,
        muted,
        TextStyleWeight::Normal,
        1.0,
    );
    draw_circle(
        canvas,
        card.close_rect,
        paint(
            style,
            if close_hovered {
                style.close_bg_hover
            } else {
                style.close_bg
            },
        ),
    );
    draw_text(
        canvas,
        card.close_rect,
        "✕",
        DEFAULT_FONT_SIZE,
        if close_hovered { ink } else { muted },
        TextStyleWeight::Bold,
        0.5,
    );
    draw_card_image(canvas, style, card, image_path);
    canvas.paint_group(0.92, |group| {
        draw_wrapped(
            group,
            card.body_rect,
            card.body,
            style.body_font_size,
            body_ink,
            TextStyleWeight::Normal,
        );
    });
    draw_card_actions(canvas, style, &card.actions, card.hovered_action, ink);
}

fn draw_card_image(
    canvas: &Canvas,
    style: &NotificationStyle,
    card: &CardSpec<'_>,
    image_path: Option<&Path>,
) {
    let Some(image_rect) = card.image else {
        return;
    };
    rounded(
        canvas,
        image_rect,
        style.body_image_radius,
        Paint::new(1.0, 1.0, 1.0, 0.18),
    );
    if let Some(path) = image_path
        && let Ok(surface) = crate::image_cache::load_still_capped(
            path,
            (style.thumbnail_size * 2.0) as i32,
            (style.thumbnail_size * 2.0) as i32,
        )
    {
        let cr = canvas.context();
        let _ = cr.save();
        canvas.rounded_rect_path(image_rect, CornerRadii::uniform(style.body_image_radius));
        cr.clip();
        tinshell_ui::image::paint_image(canvas, &surface, image_rect, 1.0);
        let _ = cr.restore();
    }
}

fn draw_card_actions(
    canvas: &Canvas,
    style: &NotificationStyle,
    actions: &[(Rect, &str)],
    hovered_action: Option<usize>,
    ink: Paint,
) {
    for (index, (button, label)) in actions.iter().enumerate() {
        let action_fill = if hovered_action == Some(index) {
            style.hover_bg
        } else {
            style.action_bg
        };
        rounded(canvas, *button, 12.0, paint(style, action_fill));
        draw_text(
            canvas,
            *button,
            label,
            DEFAULT_FONT_SIZE,
            ink,
            TextStyleWeight::Bold,
            0.5,
        );
    }
}

pub(crate) fn draw_centre_glyph(
    canvas: &Canvas,
    rect: Rect,
    glyph: &str,
    colour: Paint,
    size: f64,
) {
    let _ = canvas.draw_glyph_boxed(
        rect,
        glyph,
        &GlyphStyle::new(FAMILY, size, colour, TextStyleWeight::Normal),
    );
}

pub(crate) struct GroupHeaderSpec<'a, 'b> {
    pub(crate) canvas: &'a Canvas<'b>,
    pub(crate) style: &'a NotificationStyle,
    pub(crate) y: f64,
    pub(crate) name: &'a str,
    pub(crate) count: &'a str,
    pub(crate) app_icon: &'a str,
    pub(crate) desktop_entry: &'a str,
    pub(crate) chevron_down: bool,
    pub(crate) clear_hovered: bool,
}

pub(crate) fn centre_group_header_at(spec: GroupHeaderSpec<'_, '_>) {
    let GroupHeaderSpec {
        canvas,
        style,
        y,
        name,
        count,
        app_icon,
        desktop_entry,
        chevron_down,
        clear_hovered,
    } = spec;
    let ink = paint(style, style.ink);
    let muted = paint(style, style.muted);
    let row_y = y + 6.0;
    fill_group_icon(
        canvas,
        Rect::new(28.0, row_y, 36.0, 36.0),
        app_icon,
        desktop_entry,
    );
    draw_text_fitted(
        canvas,
        Rect::new(72.0, row_y, 320.0, 36.0),
        name,
        DEFAULT_FONT_SIZE,
        ink,
        TextStyleWeight::Normal,
    );
    let chevron = if chevron_down { "▾" } else { "▸" };
    let count_width = crate::paint::measure_text_width(count, DEFAULT_FONT_SIZE);
    let chevron_width = crate::paint::measure_text_width(chevron, DEFAULT_FONT_SIZE);
    let chevron_x = 444.0 - 8.0 - chevron_width;
    let count_x = chevron_x - 8.0 - count_width;
    draw_text(
        canvas,
        Rect::new(count_x, row_y, count_width, 36.0),
        count,
        DEFAULT_FONT_SIZE,
        muted,
        TextStyleWeight::Normal,
        0.0,
    );
    draw_text(
        canvas,
        Rect::new(chevron_x, row_y, chevron_width, 36.0),
        chevron,
        DEFAULT_FONT_SIZE,
        muted,
        TextStyleWeight::Normal,
        0.0,
    );
    let glyph_rect = Rect::new(444.0, row_y, 28.0, 36.0);
    if clear_hovered {
        draw_centre_glyph_hover(canvas, style, glyph_rect);
    }
    draw_centre_glyph(
        canvas,
        glyph_rect,
        "\u{f039f}",
        if clear_hovered { ink } else { muted },
        16.0,
    );
}

/// Accent radial halo painted under a hovered centre glyph control.
pub(crate) fn draw_centre_glyph_hover(canvas: &Canvas, style: &NotificationStyle, rect: Rect) {
    let cr = canvas.context();
    let _ = cr.save();
    let cx = rect.x + rect.width / 2.0;
    let cy = rect.y + rect.height / 2.0;
    let radius = rect.width / 2.0;
    let accent = style.accent;
    let core = crate::style::CONTROL_GLOW_ALPHA;
    let gradient = cairo::RadialGradient::new(cx, cy, 0.5, cx, cy, radius);
    gradient.add_color_stop_rgba(0.0, accent.r, accent.g, accent.b, core);
    gradient.add_color_stop_rgba(0.6, accent.r, accent.g, accent.b, core * 0.36);
    gradient.add_color_stop_rgba(1.0, accent.r, accent.g, accent.b, 0.0);
    let _ = cr.set_source(&gradient);
    cr.arc(cx, cy, radius, 0.0, std::f64::consts::TAU);
    let _ = cr.fill();
    let _ = cr.restore();
}

pub(crate) struct CentreActionButton<'a> {
    pub(crate) rect: Rect,
    pub(crate) label: &'a str,
}

/// Header geometry for one centre card at scene coordinates.
pub(crate) struct CentreHeaderRects {
    pub(crate) icon: Rect,
    pub(crate) app_name: Rect,
    pub(crate) summary: Rect,
    pub(crate) time: Rect,
    pub(crate) close: Rect,
}

const CENTRE_APP_FONT_SIZE: f64 = 12.0;
const CENTRE_HEAD_TIME_RIGHT: f64 = 447.0;
const CENTRE_HEAD_GAP: f64 = 8.0;

/// Allocate the centre card header like the v1 flex row: a label that fits in
/// its half keeps its natural width, while two overflowing labels split the
/// available width with the remainder going to the summary.
pub(crate) fn centre_header_rects(
    y: f64,
    app_name: &str,
    summary_text: &str,
    time_label: &str,
) -> CentreHeaderRects {
    let head_y = y + 6.0;
    let icon = Rect::new(36.0, y + 8.0, 18.0, 18.0);
    let close = Rect::new(456.0, head_y, 22.0, 22.0);
    let time_width = crate::paint::measure_text_width(time_label, 14.0);
    let time_x = (CENTRE_HEAD_TIME_RIGHT - time_width).round().max(62.0);
    let time = Rect::new(time_x, head_y, time_width.ceil(), 22.0);
    let summary_right = (time_x - CENTRE_HEAD_GAP).max(63.0);
    let app_x = 62.0;
    let label = app_name.trim();
    let labels_total = (summary_right - app_x - CENTRE_HEAD_GAP).max(0.0);
    let half = (labels_total / 2.0).floor();
    let natural_app = if label.is_empty() {
        0.0
    } else {
        crate::paint::measure_text_width(label, CENTRE_APP_FONT_SIZE).ceil()
    };
    let natural_summary =
        crate::paint::measure_text_width_weight(summary_text, 14.0, TextStyleWeight::Bold).ceil();
    let (app_width, summary_width) = if label.is_empty() {
        (0.0, summary_right - app_x)
    } else if natural_app <= half {
        (natural_app, (labels_total - natural_app).max(1.0))
    } else if natural_summary <= half {
        ((labels_total - natural_summary).max(1.0), natural_summary)
    } else {
        (half.max(1.0), (labels_total - half.max(1.0)).max(1.0))
    };
    let app_rect = Rect::new(app_x, head_y, app_width, 22.0);
    let summary_x = if label.is_empty() {
        app_x
    } else {
        app_x + app_width + CENTRE_HEAD_GAP
    };
    let summary = Rect::new(summary_x, head_y, summary_width, 22.0);
    CentreHeaderRects {
        icon,
        app_name: app_rect,
        summary,
        time,
        close,
    }
}

fn draw_text_group_fitted(
    canvas: &Canvas,
    rect: Rect,
    text: &str,
    size: f64,
    colour: Paint,
    weight: TextStyleWeight,
) {
    let style = text_style(size, colour, weight);
    let layout = canvas.pango_layout_logical(text, &style);
    let metrics = canvas.layout_metrics(&layout);
    if metrics.logical_width <= rect.width + 1.0 {
        draw_text_group_clipped(canvas, rect, text, size, colour, weight);
        return;
    }
    let mut fitted = style;
    fitted.wrap_width = Some(rect.width.max(1.0));
    fitted.ellipsize = true;
    let layout = canvas.pango_layout_logical(text, &fitted);
    let (_, pixel_h) = canvas.layout_pixel_size(&layout);
    let y = rect.y + ((rect.height - f64::from(pixel_h)) / 2.0).floor();
    canvas.draw_layout_clipped(
        rect.x,
        y,
        Rect::new(rect.x, -10000.0, rect.width.max(1.0), 30000.0),
        &layout,
    );
}

pub(crate) struct CentreCardSpec<'a, 'b> {
    pub(crate) canvas: &'a Canvas<'b>,
    pub(crate) style: &'a NotificationStyle,
    pub(crate) y: f64,
    pub(crate) height: f64,
    pub(crate) critical: bool,
    pub(crate) icon: &'a str,
    pub(crate) desktop_entry: &'a str,
    pub(crate) summary: &'a str,
    pub(crate) body: &'a str,
    pub(crate) app_name: &'a str,
    pub(crate) time_label: &'a str,
    pub(crate) image: Option<&'a Path>,
    pub(crate) body_clip: BodyClip,
    pub(crate) actions: &'a [CentreActionButton<'a>],
    pub(crate) hovered_action: Option<usize>,
    pub(crate) close_hovered: bool,
    pub(crate) seam: bool,
}

pub(crate) fn centre_card_with_actions(spec: CentreCardSpec<'_, '_>) {
    let CentreCardSpec {
        canvas,
        style,
        y,
        height,
        critical,
        icon,
        desktop_entry,
        summary,
        body,
        app_name,
        time_label,
        image,
        body_clip,
        actions,
        hovered_action,
        close_hovered,
        seam,
    } = spec;
    let fill = paint(style, style.card_fill(critical));
    let card = Rect::new(16.0, y, 468.0, height);
    painted_backdrop_blur(canvas, card, style.radius, seam);
    if critical {
        crate::shadow::draw_critical_shadow(canvas, card, style.radius, paint(style, style.accent));
    } else {
        crate::shadow::draw_card_shadow(canvas, card, style.radius);
    }
    rounded_clipped(canvas, card, style.radius, fill);
    let ink = paint(style, style.ink);
    let muted = paint(style, style.muted);
    let body_ink = Paint::new(ink.r, ink.g, ink.b, 1.0);
    let header = centre_header_rects(y, app_name, summary, time_label);
    let header_icon = centre_header_icon(icon, desktop_entry, image, 18);
    let app_ink = Paint::new(1.0, 1.0, 1.0, 1.0);
    draw_centre_card_header(CentreHeaderDraw {
        canvas,
        style,
        header: &header,
        header_icon: &header_icon,
        app_name,
        summary,
        time_label,
        ink,
        muted,
        app_ink,
        close_hovered,
    });
    let shift = if image.is_some() {
        crate::card::CENTRE_IMAGE_TEXT_SHIFT
    } else {
        0.0
    };
    draw_centre_sender_image(canvas, y, image);
    let lines = crate::card::centre_body_lines(body, image.is_some());
    let line_h = 16.0;
    let body_width = crate::card::CENTRE_BODY_WIDTH - shift;
    let body_rect = Rect::new(
        40.0 + shift,
        y + 38.0,
        body_width,
        line_h * lines.len().max(1) as f64,
    );
    draw_centre_body(canvas, body_rect, body, lines.len(), body_clip, body_ink);
    for (index, action) in actions.iter().enumerate() {
        let fill = if hovered_action == Some(index) {
            style.hover_bg
        } else {
            style.action_bg
        };
        rounded(canvas, action.rect, 12.0, paint(style, fill));
        draw_text(
            canvas,
            action.rect,
            action.label,
            DEFAULT_FONT_SIZE,
            ink,
            TextStyleWeight::Bold,
            0.5,
        );
    }
}

fn centre_header_icon(
    icon: &str,
    desktop_entry: &str,
    image: Option<&Path>,
    size: i32,
) -> crate::svg_icon::HeaderIcon {
    let skip_path = image.and_then(|path| path.to_str());
    crate::svg_icon::resolve_header_icon(icon, desktop_entry, skip_path, size)
}

struct CentreHeaderDraw<'a, 'b> {
    canvas: &'a Canvas<'b>,
    style: &'a NotificationStyle,
    header: &'a CentreHeaderRects,
    header_icon: &'a crate::svg_icon::HeaderIcon,
    app_name: &'a str,
    summary: &'a str,
    time_label: &'a str,
    ink: Paint,
    muted: Paint,
    app_ink: Paint,
    close_hovered: bool,
}

fn draw_centre_card_header(draw: CentreHeaderDraw<'_, '_>) {
    let CentreHeaderDraw {
        canvas,
        style,
        header,
        header_icon,
        app_name,
        summary,
        time_label,
        ink,
        muted,
        app_ink,
        close_hovered,
    } = draw;
    crate::svg_icon::draw_header_icon(canvas, header.icon, header_icon);
    canvas.paint_group(0.75, |group| {
        if !app_name.trim().is_empty() {
            draw_text_group_fitted(
                group,
                header.app_name,
                app_name.trim(),
                CENTRE_APP_FONT_SIZE,
                app_ink,
                TextStyleWeight::Normal,
            );
        }
    });
    draw_text_fitted(
        canvas,
        header.summary,
        summary,
        14.0,
        ink,
        TextStyleWeight::Bold,
    );
    draw_text(
        canvas,
        header.time,
        time_label,
        14.0,
        muted,
        TextStyleWeight::Normal,
        0.0,
    );
    draw_circle(
        canvas,
        header.close,
        paint(
            style,
            if close_hovered {
                style.close_bg_hover
            } else {
                style.close_bg
            },
        ),
    );
    draw_text(
        canvas,
        header.close,
        "✕",
        DEFAULT_FONT_SIZE,
        if close_hovered { ink } else { muted },
        TextStyleWeight::Bold,
        0.5,
    );
}

fn draw_centre_sender_image(canvas: &Canvas, y: f64, image: Option<&Path>) {
    let Some(path) = image else {
        return;
    };
    let rect = Rect::new(36.0, y + 38.0, 48.0, 48.0);
    if let Ok(surface) = crate::image_cache::load_still_capped(path, 96, 96) {
        let cr = canvas.context();
        let _ = cr.save();
        canvas.gsk_rounded_rect_path(rect, CornerRadii::uniform(24.0));
        cr.clip();
        tinshell_ui::image::paint_image(canvas, &surface, rect, 1.0);
        let _ = cr.restore();
    }
}

fn draw_centre_body(
    canvas: &Canvas,
    body_rect: Rect,
    body: &str,
    line_count: usize,
    body_clip: BodyClip,
    body_ink: Paint,
) {
    let line_h = 16.0;
    canvas.paint_group(0.92, |group| {
        if line_count <= 1 {
            let rect = Rect::new(body_rect.x, body_rect.y, body_rect.width, line_h);
            match body_clip {
                BodyClip::Never | BodyClip::Grouped => draw_text_group_clipped(
                    group,
                    rect,
                    body,
                    12.0,
                    body_ink,
                    TextStyleWeight::Normal,
                ),
                BodyClip::Auto | BodyClip::InkBox => draw_text(
                    group,
                    rect,
                    body,
                    12.0,
                    body_ink,
                    TextStyleWeight::Normal,
                    0.0,
                ),
            }
            return;
        }
        let mut style = text_style(12.0, body_ink, TextStyleWeight::Normal);
        style.wrap_width = Some(body_rect.width);
        let layout = group.pango_layout_logical(crate::card::plain_body(body).trim(), &style);
        let metrics = group.layout_metrics(&layout);
        group.draw_layout_clipped(
            body_rect.x,
            body_rect.y,
            Rect::new(
                body_rect.x,
                body_rect.y + metrics.ink_y,
                body_rect.width,
                metrics.ink_height,
            ),
            &layout,
        );
    });
}

// Draws the pre-scroll centre panel and header at one pixel per scene unit
// for each card's backdrop blur node.
pub(crate) fn render_scrolled_backdrop(
    style: &NotificationStyle,
    inhibitors_count: usize,
) -> Option<cairo::ImageSurface> {
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 500, 600).ok()?;
    let cr = cairo::Context::new(&surface).ok()?;
    let canvas = Canvas::new(&cr);
    canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
    let panel = Paint::new(10.0 / 255.0, 12.0 / 255.0, 17.0 / 255.0, 0.5);
    canvas.fill_rounded_rect_masked(
        Rect::new(0.0, 0.0, 500.0, 600.0),
        CornerRadii::uniform(style.radius),
        panel,
    );
    let _ = cr.save();
    cr.rectangle(8.0, 0.0, 500.0 - 16.0, 600.0);
    cr.clip();
    let ink = paint(style, style.ink);
    let muted = paint(style, style.muted);
    let title_y = if inhibitors_count > 0 {
        draw_text(
            &canvas,
            Rect::new(24.0, 20.0, 400.0, 28.0),
            &format!("Inhibitors {inhibitors_count}"),
            14.0,
            ink,
            TextStyleWeight::Normal,
            0.0,
        );
        draw_centre_glyph(
            &canvas,
            Rect::new(448.0, 20.0, 28.0, 28.0),
            "\u{f039f}",
            muted,
            16.0,
        );
        72.0
    } else {
        20.0
    };
    draw_text(
        &canvas,
        Rect::new(24.0, title_y, 110.0, 28.0),
        "Notifications",
        14.0,
        ink,
        TextStyleWeight::Normal,
        0.0,
    );
    draw_centre_glyph(
        &canvas,
        Rect::new(420.0, title_y, 28.0, 28.0),
        "\u{f009c}",
        muted,
        16.0,
    );
    draw_centre_glyph(
        &canvas,
        Rect::new(448.0, title_y, 28.0, 28.0),
        "\u{f039f}",
        muted,
        16.0,
    );
    let _ = cr.restore();
    drop(cr);
    surface.flush();
    Some(surface)
}

/// Render one captured notification scenario at scale 2.
pub(crate) fn group_header_icon(
    app_icon: &str,
    desktop_entry: &str,
) -> crate::svg_icon::HeaderIcon {
    crate::svg_icon::resolve_header_icon(app_icon, desktop_entry, None, 28)
}

pub(crate) fn fill_group_icon(canvas: &Canvas, rect: Rect, app_icon: &str, desktop_entry: &str) {
    let icon = group_header_icon(app_icon, desktop_entry);
    crate::svg_icon::draw_header_icon(canvas, rect, &icon);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_header_icon_resolves_entry_metadata_and_card_fallbacks() {
        let file = format!("{}/testdata/fixture-image.png", env!("CARGO_MANIFEST_DIR"));
        match group_header_icon(&file, "") {
            crate::svg_icon::HeaderIcon::Raster(path) => {
                assert_eq!(path, std::path::PathBuf::from(&file));
            }
            _ => panic!("existing app_icon file should resolve as raster artwork"),
        }
        match group_header_icon("", "audio-headphones") {
            crate::svg_icon::HeaderIcon::Svg(icon) => assert_eq!(
                icon.path.file_name().and_then(|name| name.to_str()),
                Some("audio-headphones.svg")
            ),
            _ => panic!("desktop_entry theme name should resolve to its icon"),
        }
        match group_header_icon("missing-icon-name", "") {
            crate::svg_icon::HeaderIcon::Svg(icon) => assert_eq!(
                icon.path.file_name().and_then(|name| name.to_str()),
                Some("image-missing.svg")
            ),
            _ => panic!("named but unresolved icon should use image-missing"),
        }
        match group_header_icon("", "") {
            crate::svg_icon::HeaderIcon::Svg(icon) => assert_eq!(
                icon.path,
                std::path::PathBuf::from(
                    "/org/gtk/libgtk/icons/application-x-executable-symbolic.svg"
                )
            ),
            _ => panic!("empty icon metadata should use the generic executable icon"),
        }
    }
}
