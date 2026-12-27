//! Cairo/Pango drawing for media windows: still/video output, footer,
//! transport controls and hit regions.

use cairo::{Format, ImageSurface};
use tinshell_draw::{Canvas, CornerRadii, GskShadow, Paint, Rect, TextStyle, TextStyleWeight};
use tinshell_ui::chrome::{draw_status_fallback_line, status_bar_rect};
use tinshell_ui::loading;
use tinshell_ui::text::style_text;
use tinshell_ui::{
    HeadlessSurface, HitMap, HitRegion, LayoutMetrics, RenderTarget, TextAlign, UiError, UiStyle,
    WidgetId, fit_rect, paint_image, paint_image_with_matrix, try_paint_rgba_gpu,
};

use crate::animated::AnimationFrame;
use crate::cache::{FrameKey, FrameSlot};
use crate::pipeline::Frame;
use crate::style::MediaStyle;
use crate::window::{MediaWindowMode, MediaWindowState};
use crate::zoom::{Zoom, zoomed_extent};

/// Hit id for the viewer filename button.
pub const NAME_BUTTON: WidgetId = WidgetId(1);
/// Hit id for the zoom readout button in either mode.
pub const ZOOM_BUTTON: WidgetId = WidgetId(2);
/// Hit id for the transport scrub area.
pub const SEEK_CATCHER: WidgetId = WidgetId(3);

/// Pointer hover state for one rendered frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MediaHover {
    pub name: bool,
    pub zoom: bool,
}

/// Inputs for one media window frame.
pub struct MediaRenderInput<'a> {
    pub state: &'a MediaWindowState,
    pub style: &'a MediaStyle,
    pub ui: &'a UiStyle,
    pub still: Option<&'a ImageSurface>,
    pub hover: MediaHover,
    pub width: f64,
    pub height: f64,
    /// Square the card corners when the window is the sole tiled window in its
    /// workspace.
    pub square_corners: bool,
}

/// Geometry of one rendered media window in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MediaLayout {
    pub surface: Rect,
    pub footer: Option<Rect>,
    pub name: Option<Rect>,
    pub zoom: Option<Rect>,
    pub controls: Option<Rect>,
    pub seek: Option<Rect>,
    pub picture: Option<Rect>,
}

impl Default for MediaLayout {
    fn default() -> Self {
        Self {
            surface: Rect::new(0.0, 0.0, 0.0, 0.0),
            footer: None,
            name: None,
            zoom: None,
            controls: None,
            seek: None,
            picture: None,
        }
    }
}

/// Compute the layout for a live window without painting pixels.
pub fn media_layout_for_state(
    state: &MediaWindowState,
    style: &MediaStyle,
    ui: &UiStyle,
    width: f64,
    height: f64,
) -> MediaLayout {
    let input = MediaRenderInput {
        state,
        style,
        ui,
        still: None,
        hover: MediaHover::default(),
        width,
        height,
        square_corners: false,
    };
    let mut layout = MediaLayout::default();
    let _ = HeadlessSurface::render(
        RenderTarget::new(width.max(1.0), height.max(1.0), 1.0),
        |canvas| {
            layout = compute_media_layout(canvas, &input);
        },
    );
    layout
}

/// Build interactive regions for a rendered layout.
pub fn media_hit_map(layout: &MediaLayout) -> HitMap {
    let mut hits = HitMap::new();
    if let Some(rect) = layout.name {
        hits.push(HitRegion::new(NAME_BUTTON, rect).focusable());
    }
    if let Some(rect) = layout.zoom {
        hits.push(HitRegion::new(ZOOM_BUTTON, rect).focusable());
    }
    if let Some(rect) = layout.seek {
        hits.push(HitRegion::new(SEEK_CATCHER, rect));
    }
    hits
}

/// Window corner radius from the GTK CSD theme.
pub const WINDOW_RADIUS: f64 = 12.0;
/// Centred loading dots size in logical pixels.
const LOADING_DOTS_SIZE: f64 = 18.0;
/// Filename editor font size from the media stylesheet.
const EDIT_FONT_SIZE: f64 = 12.0;
/// Gtk.Entry selection fill from the Adwaita theme: accent at 0.3 alpha.
const EDIT_SELECTION: Paint = Paint::new(53.0 / 255.0, 132.0 / 255.0, 228.0 / 255.0, 0.3);
/// Hover text-shadow blur from `.media-name:hover label`.
const HOVER_GLOW_BLUR: f64 = 10.0;
/// Hover text-shadow colour from `.media-name:hover label`.
const HOVER_GLOW_COLOUR: Paint = Paint::new(1.0, 1.0, 1.0, 0.9);
/// Gsk Gaussian blur constant for text shadows.
const GAUSSIAN_SCALE: f64 = 1.879_971_205_973_250_4;
const OUTLINE_ALPHA: f64 = 17.0 / 255.0;
/// Outset window shadows as `(offset_y, blur, spread, alpha)`.
const WINDOW_SHADOWS: [(f64, f64, f64, f64); 4] = [
    (2.0, 8.0, 2.0, 0.13),
    (3.0, 20.0, 10.0, 0.09),
    (6.0, 32.0, 16.0, 0.04),
    (0.0, 0.0, 1.0, 0.05),
];

// Gsk divides the texture and bounds sizes as f32 when it builds a texture
// node's pattern matrix, so scale ratios use f32 precision.
fn paint_still(canvas: &Canvas, surface: &ImageSurface, dest: Rect) {
    let source_width = surface.width();
    let source_height = surface.height();
    if source_width <= 0 || source_height <= 0 || dest.width <= 0.0 || dest.height <= 0.0 {
        return;
    }
    let scale_x = f64::from(source_width as f32 / dest.width as f32);
    let scale_y = f64::from(source_height as f32 / dest.height as f32);
    let origin_x = f64::from(dest.x as f32);
    let origin_y = f64::from(dest.y as f32);
    paint_image_with_matrix(
        canvas,
        surface,
        cairo::Matrix::new(
            scale_x,
            0.0,
            0.0,
            scale_y,
            -origin_x * scale_x,
            -origin_y * scale_y,
        ),
        dest,
        1.0,
    );
}

fn logical_metrics(canvas: &Canvas, text: &str, style: &TextStyle) -> LayoutMetrics {
    let layout = canvas.pango_layout_logical(text, style);
    canvas.layout_metrics(&layout)
}

// GTK measures labels at logical scale, rounds their pixel extents, and
// centers the layout inside the allocation before the snapshot scale applies.
fn draw_logical_text(
    canvas: &Canvas,
    rect: Rect,
    text: &str,
    style: &TextStyle,
    align: TextAlign,
) -> LayoutMetrics {
    draw_logical_text_with_glow(canvas, rect, text, style, align, None)
}

fn draw_logical_text_with_glow(
    canvas: &Canvas,
    rect: Rect,
    text: &str,
    style: &TextStyle,
    align: TextAlign,
    glow: Option<Paint>,
) -> LayoutMetrics {
    let mut fitted = style.clone();
    fitted.wrap_width = Some(rect.width.max(0.0));
    fitted.ellipsize = true;
    let layout = canvas.pango_layout_logical(text, &fitted);
    let metrics = canvas.layout_metrics(&layout);
    let pixel_width = metrics.logical_width.ceil();
    let x = match align {
        TextAlign::Left => rect.x,
        TextAlign::Center => rect.x + (rect.width - pixel_width) / 2.0,
        TextAlign::Right => rect.right() - pixel_width,
    };
    let y = rect.y + (rect.height - metrics.logical_height.ceil()) / 2.0;
    if let Some(colour) = glow {
        let mut shadow_style = fitted;
        shadow_style.colour = colour;
        let shadow_layout = canvas.pango_layout_logical(text, &shadow_style);
        let shadow_metrics = canvas.layout_metrics(&shadow_layout);
        draw_text_shadow(
            canvas,
            &shadow_layout,
            x,
            y,
            &shadow_metrics,
            colour,
            HOVER_GLOW_BLUR,
        );
    }
    canvas.draw_layout(x, y, &layout);
    metrics
}

/// Empty-window footer label shown when no media is loaded.
pub const EMPTY_FOOTER_LABEL: &str = "no media";

fn empty_footer_label(state: &MediaWindowState) -> Option<&'static str> {
    state.empty.then_some(EMPTY_FOOTER_LABEL)
}

/// Gtk entry content box inside the footer name slot.
pub fn edit_inner_rect(name_rect: Rect) -> Rect {
    Rect::new(
        name_rect.x + 6.0,
        name_rect.y,
        (name_rect.width - 12.0).max(0.0),
        name_rect.height,
    )
}

fn edit_char_x(
    layout: &tinshell_ui::pango::Layout,
    text: &str,
    _metrics: &LayoutMetrics,
    index: usize,
) -> f64 {
    tinshell_ui::layout_caret_x(layout, text, index)
}

fn edit_scroll_offset(total_width: f64, inner_width: f64, cursor_x: f64) -> f64 {
    if total_width <= inner_width || inner_width <= 0.0 {
        return 0.0;
    }
    // Gtk keeps the caret inside the content box, so the last pixel column
    // stays reserved for the caret and the text scrolls one column past fit.
    let cursor_box = (inner_width - 1.0).max(0.0);
    (cursor_x - cursor_box)
        .clamp(0.0, (total_width - cursor_box).max(0.0))
        .round()
}

/// Character boundary under a logical x coordinate in the filename entry.
pub fn media_edit_cursor_at_x(
    state: &MediaWindowState,
    style: &MediaStyle,
    ui: &UiStyle,
    layout: &MediaLayout,
    x: f64,
) -> usize {
    let Some(name_rect) = layout.name else {
        return state.edit_cursor;
    };
    let inner = edit_inner_rect(name_rect);
    let entry_style = style_text(ui, EDIT_FONT_SIZE, style.text, TextStyleWeight::Normal);
    let (_surface, cr) = Canvas::new_surface(1, 1).expect("measure surface should be creatable");
    let canvas = Canvas::new(&cr);
    let layout_text = canvas.pango_layout_logical(&state.edit_text, &entry_style);
    let metrics = canvas.layout_metrics(&layout_text);
    let chars = state.edit_text.chars().count();
    let cursor = state.edit_cursor.min(chars);
    let cursor_x = edit_char_x(&layout_text, &state.edit_text, &metrics, cursor);
    let scroll = edit_scroll_offset(metrics.logical_width, inner.width, cursor_x);
    let target = x - inner.x + scroll;
    tinshell_ui::layout_index_at_x(&layout_text, &state.edit_text, target)
}

/// Surface x of one character boundary in the filename entry.
pub fn media_edit_caret_x(
    state: &MediaWindowState,
    style: &MediaStyle,
    ui: &UiStyle,
    layout: &MediaLayout,
    index: usize,
) -> Option<f64> {
    let name_rect = layout.name?;
    let inner = edit_inner_rect(name_rect);
    let entry_style = style_text(ui, EDIT_FONT_SIZE, style.text, TextStyleWeight::Normal);
    let (_surface, cr) = Canvas::new_surface(1, 1).ok()?;
    let canvas = Canvas::new(&cr);
    let layout_text = canvas.pango_layout_logical(&state.edit_text, &entry_style);
    let metrics = canvas.layout_metrics(&layout_text);
    let chars = state.edit_text.chars().count();
    let cursor = state.edit_cursor.min(chars);
    let cursor_x = edit_char_x(&layout_text, &state.edit_text, &metrics, cursor);
    let scroll = edit_scroll_offset(metrics.logical_width, inner.width, cursor_x);
    Some(inner.x + edit_char_x(&layout_text, &state.edit_text, &metrics, index.min(chars)) - scroll)
}

/// Gsk draws text shadows as a blurred logical-resolution glyph node.
fn draw_text_shadow(
    canvas: &Canvas,
    layout: &tinshell_ui::pango::Layout,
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
    let clip_radius = (0.5 * blur * GAUSSIAN_SCALE * 1.5 + 0.5).floor();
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
    let mut surface = match ImageSurface::create(Format::ARgb32, width, height) {
        Ok(surface) => surface,
        Err(_) => return,
    };
    surface.set_device_offset(-origin_x, -origin_y);
    {
        let Ok(mask_cr) = cairo::Context::new(&surface) else {
            return;
        };
        mask_cr.translate(x, y);
        tinshell_ui::pangocairo::functions::show_layout(&mask_cr, layout);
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

fn blur_argb32(buffer: &mut [u8], width: usize, height: usize, radius: usize, iterations: usize) {
    if width == 0 || height == 0 {
        return;
    }
    let kernel = 2 * radius + 1;
    let stride = width * 4;
    let mut tmp = vec![0u8; stride * height];
    for _ in 0..iterations {
        for y in 0..height {
            let row = y * stride;
            for x in 0..width {
                let mut sum = [0usize; 4];
                for i in 0..kernel {
                    let sx = (x + i).saturating_sub(radius).min(width - 1);
                    let offset = row + sx * 4;
                    for c in 0..4 {
                        sum[c] += usize::from(buffer[offset + c]);
                    }
                }
                let dest = row + x * 4;
                for c in 0..4 {
                    tmp[dest + c] = (sum[c] / kernel) as u8;
                }
            }
        }
        for x in 0..width {
            for y in 0..height {
                let mut sum = [0usize; 4];
                for i in 0..kernel {
                    let sy = (y + i).saturating_sub(radius).min(height - 1);
                    let offset = sy * stride + x * 4;
                    for c in 0..4 {
                        sum[c] += usize::from(tmp[offset + c]);
                    }
                }
                let dest = y * stride + x * 4;
                for c in 0..4 {
                    buffer[dest + c] = (sum[c] / kernel) as u8;
                }
            }
        }
    }
}

/// Deterministic PNG entry point for rendered media window frames.
pub fn render_media_png(
    input: &MediaRenderInput<'_>,
    target: RenderTarget,
) -> Result<Vec<u8>, UiError> {
    tinshell_ui::HeadlessSurface::render_png(target, |canvas| {
        draw_media_window(canvas, input);
    })
}

/// Render the 42 px Wayland drag icon for a file dragged out of Media.
pub fn render_drag_icon(style: &MediaStyle) -> Result<ImageSurface, UiError> {
    HeadlessSurface::render(RenderTarget::new(42.0, 42.0, 1.0), |canvas| {
        canvas.fill_rounded_rect(
            Rect::new(3.0, 3.0, 36.0, 36.0),
            CornerRadii::uniform(10.0),
            style.card.with_alpha(1.0),
        );
        let cr = canvas.context();
        cr.set_source_rgba(
            style.accent.r,
            style.accent.g,
            style.accent.b,
            style.accent.a,
        );
        cr.move_to(17.0, 12.0);
        cr.line_to(30.0, 21.0);
        cr.line_to(17.0, 30.0);
        cr.close_path();
        let _ = cr.fill();
    })
}

/// Paint one media window frame and return its layout.
pub fn draw_media_window(canvas: &Canvas, input: &MediaRenderInput<'_>) -> MediaLayout {
    let mut layout = compute_media_layout(canvas, input);
    let radius = if input.square_corners {
        0.0
    } else {
        WINDOW_RADIUS
    };
    let radii = CornerRadii::uniform(radius);
    let surface = layout.surface;
    if !input.square_corners {
        for (offset_y, blur, spread, alpha) in WINDOW_SHADOWS {
            canvas.fill_gsk_outset_shadow(
                surface,
                radii,
                &GskShadow {
                    offset_x: 0.0,
                    offset_y,
                    spread,
                    blur_radius: blur,
                    colour: Paint::new(0.0, 0.0, 0.0, alpha),
                },
            );
        }
    }
    let context = canvas.context();
    let _ = context.save();
    if input.square_corners {
        context.rectangle(surface.x, surface.y, surface.width, surface.height);
    } else {
        canvas.gsk_rounded_rect_path(surface, radii);
    }
    context.clip();
    canvas.fill_rect(surface, input.style.card);

    let state = input.state;
    if state.loading {
        let dots = loading::layout(
            &input.ui.font_family,
            LOADING_DOTS_SIZE,
            surface,
            state.loading_frame,
        );
        dots.paint(
            canvas,
            &input.ui.font_family,
            LOADING_DOTS_SIZE,
            input.style.text.with_alpha(0.45),
            input.style.text,
        );
    } else if let Some(label) = empty_footer_label(state) {
        if let Some(footer) = layout.footer {
            let muted = input.style.text.with_alpha(0.5);
            draw_status_fallback_line(canvas, &input.ui.font_family, footer, label, muted);
        }
    } else {
        match state.mode {
            MediaWindowMode::Viewer => draw_viewer(canvas, input, &mut layout),
            MediaWindowMode::Transport => draw_transport(canvas, input, &mut layout),
        }
    }
    let _ = context.restore();
    canvas.fill_gsk_border(
        surface,
        radii,
        1.0,
        Paint::new(1.0, 1.0, 1.0, OUTLINE_ALPHA),
    );
    layout
}

/// Compute layout geometry without painting. Uses the same text metrics as
/// the drawing pass so hit regions match the painted pixels.
pub fn compute_media_layout(canvas: &Canvas, input: &MediaRenderInput<'_>) -> MediaLayout {
    let state = input.state;
    let surface = Rect::new(0.0, 0.0, input.width, input.height);
    let mut layout = MediaLayout {
        surface,
        ..MediaLayout::default()
    };
    if state.loading {
        return layout;
    }
    if state.empty {
        layout.footer = Some(status_bar_rect(input.width, input.height));
        return layout;
    }
    let muted = input.style.text.with_alpha(0.5);
    let body = style_text(input.ui, input.ui.body_size, muted, TextStyleWeight::Normal);
    let button_body = style_text(input.ui, input.ui.body_size, muted, TextStyleWeight::Bold);
    match state.mode {
        MediaWindowMode::Viewer => {
            if !state.footer_visible() {
                return layout;
            }
            let line = logical_metrics(canvas, "Ag", &button_body)
                .logical_height
                .ceil()
                .max(1.0);
            let button_h = line + 2.0;
            let footer_h = button_h + 6.0;
            let footer = Rect::new(0.0, input.height - footer_h, input.width, footer_h);
            layout.footer = Some(footer);
            let zoom_text = state.zoom_label();
            let zoom_w = logical_metrics(canvas, &zoom_text, &button_body)
                .logical_width
                .ceil()
                + 12.0;
            let zoom_rect = Rect::new(input.width - 6.0 - zoom_w, footer.y + 3.0, zoom_w, button_h);
            layout.zoom = Some(zoom_rect);
            if state.editing {
                let name_rect = Rect::new(
                    6.0,
                    footer.y + 3.0,
                    (zoom_rect.x - 6.0 - 6.0).max(0.0),
                    button_h,
                );
                layout.name = Some(name_rect);
            } else {
                let dims = state.dims_label();
                let dims_w = logical_metrics(canvas, &dims, &body).logical_width.ceil();
                let dims_x = zoom_rect.x - 6.0 - dims_w;
                let name_rect =
                    Rect::new(6.0, footer.y + 3.0, (dims_x - 6.0 - 6.0).max(0.0), button_h);
                layout.name = Some(name_rect);
            }
        }
        MediaWindowMode::Transport => {
            // GtkScale: 16px minimum content height inside 12px vertical
            // padding, so the controls row is 40px tall.
            let row_h = 40.0;
            let controls = Rect::new(0.0, input.height - row_h, input.width, row_h);
            layout.controls = Some(controls);
            let zoom_text = state.zoom_label();
            let zoom_w = logical_metrics(canvas, &zoom_text, &body)
                .logical_width
                .ceil()
                + 12.0;
            let zoom_rect = Rect::new(input.width - 2.0 - zoom_w, controls.y, zoom_w, row_h);
            layout.zoom = Some(zoom_rect);
            let time_text = state.time_label();
            let time_w = logical_metrics(canvas, &time_text, &body)
                .logical_width
                .ceil()
                + 2.0;
            let time_x = zoom_rect.x - 2.0 - time_w;
            let seek_w = (time_x - 2.0 - 2.0).max(0.0);
            layout.seek = Some(Rect::new(2.0, controls.y, seek_w, row_h));
        }
    }
    layout
}

fn draw_viewer(canvas: &Canvas, input: &MediaRenderInput<'_>, layout: &mut MediaLayout) {
    let state = input.state;
    let surface_rect = layout.surface;
    if let Some(animation) = &state.animation {
        let frame = animation.current();
        let dest = picture_dest(
            f64::from(frame.width),
            f64::from(frame.height),
            state,
            surface_rect,
        );
        layout.picture = Some(dest);
        paint_animation_frame(
            canvas,
            state,
            animation.identity(),
            animation.current_index(),
            frame,
            dest,
            surface_rect,
        );
    } else if let Some(still) = input.still {
        let dest = picture_dest(
            f64::from(state.img_w),
            f64::from(state.img_h),
            state,
            surface_rect,
        );
        layout.picture = Some(dest);
        let _ = canvas.context().save();
        canvas.context().rectangle(
            surface_rect.x,
            surface_rect.y,
            surface_rect.width,
            surface_rect.height,
        );
        canvas.context().clip();
        paint_still(canvas, still, dest);
        let _ = canvas.context().restore();
    } else if state.img_w > 0 && state.img_h > 0 {
        let dest = picture_dest(
            f64::from(state.img_w),
            f64::from(state.img_h),
            state,
            surface_rect,
        );
        layout.picture = Some(dest);
    }

    let Some(footer) = layout.footer else {
        return;
    };
    canvas.fill_rect(footer, Paint::new(0.0, 0.0, 0.0, 0.35));
    let muted = input.style.text.with_alpha(0.5);
    let emphasis = input.ui.ink_emphasis;
    let body = style_text(input.ui, input.ui.body_size, muted, TextStyleWeight::Normal);

    if state.editing {
        if let Some(name_rect) = layout.name {
            let entry_style = style_text(
                input.ui,
                EDIT_FONT_SIZE,
                input.style.text,
                TextStyleWeight::Normal,
            );
            let inner = edit_inner_rect(name_rect);
            let text = state.edit_text.as_str();
            let text_layout = canvas.pango_layout_logical(text, &entry_style);
            let metrics = canvas.layout_metrics(&text_layout);
            let line_height = metrics.logical_height.ceil();
            let y = inner.y + (inner.height - line_height) / 2.0;
            let chars = text.chars().count();
            let cursor = state.edit_cursor.min(chars);
            let cursor_x = edit_char_x(&text_layout, text, &metrics, cursor);
            let scroll = edit_scroll_offset(metrics.logical_width, inner.width, cursor_x);
            let _ = canvas.context().save();
            canvas
                .context()
                .rectangle(inner.x, inner.y, inner.width, inner.height);
            canvas.context().clip();
            canvas.draw_layout(inner.x - scroll, y, &text_layout);
            let _ = (chars, cursor_x, line_height, y);
            tinshell_ui::draw_text_caret_and_selection(
                canvas,
                &tinshell_ui::TextCaretSpec {
                    text,
                    style: &entry_style,
                    inner,
                    cursor,
                    selection: state.edit_selection(),
                    scroll,
                    focused: true,
                    caret_visible: true,
                    caret_colour: entry_style.colour,
                    selection_colour: EDIT_SELECTION,
                },
            );
            let _ = canvas.context().restore();
        }
    } else {
        if let Some(name_rect) = layout.name {
            let colour = if input.hover.name { emphasis } else { muted };
            let style = style_text(input.ui, input.ui.body_size, colour, TextStyleWeight::Bold);
            let inner = Rect::new(
                name_rect.x + 6.0,
                name_rect.y,
                (name_rect.width - 12.0).max(0.0),
                name_rect.height,
            );
            let label = state.name_label();
            let glow = input.hover.name.then_some(HOVER_GLOW_COLOUR);
            draw_logical_text_with_glow(canvas, inner, &label, &style, TextAlign::Left, glow);
        }
        let dims = state.dims_label();
        let dims_w = logical_metrics(canvas, &dims, &body).logical_width.ceil();
        if let Some(zoom_rect) = layout.zoom {
            let dims_x = zoom_rect.x - 6.0 - dims_w;
            let dims_rect = Rect::new(dims_x, footer.y + 3.0, dims_w, footer.height - 6.0);
            draw_logical_text(canvas, dims_rect, &dims, &body, TextAlign::Right);
        }
    }
    if let Some(zoom_rect) = layout.zoom {
        let colour = if input.hover.zoom { emphasis } else { muted };
        let style = style_text(input.ui, input.ui.body_size, colour, TextStyleWeight::Bold);
        let inner = Rect::new(
            zoom_rect.x + 6.0,
            zoom_rect.y,
            (zoom_rect.width - 12.0).max(0.0),
            zoom_rect.height,
        );
        let label = state.zoom_label();
        let glow = input.hover.zoom.then_some(HOVER_GLOW_COLOUR);
        draw_logical_text_with_glow(canvas, inner, &label, &style, TextAlign::Center, glow);
    }
}

fn draw_transport(canvas: &Canvas, input: &MediaRenderInput<'_>, layout: &mut MediaLayout) {
    let state = input.state;
    let surface_rect = layout.surface;
    let frame = state.video_frame.as_ref().or(state.art_frame.as_ref());
    if let Some(frame) = frame {
        let (source_w, source_h) = match state.mode {
            MediaWindowMode::Transport => (f64::from(state.vid_w), f64::from(state.vid_h)),
            MediaWindowMode::Viewer => (f64::from(frame.width), f64::from(frame.height)),
        };
        let dest = picture_dest(source_w, source_h, state, surface_rect);
        layout.picture = Some(dest);
        let slot = if state.video_frame.is_some() {
            FrameSlot::Video
        } else {
            FrameSlot::Art
        };
        let _ = canvas.context().save();
        canvas.context().rectangle(
            surface_rect.x,
            surface_rect.y,
            surface_rect.width,
            surface_rect.height,
        );
        canvas.context().clip();
        paint_frame(canvas, state, slot, frame, dest);
        let _ = canvas.context().restore();
    } else if state.placeholder_visible() {
        let placeholder = style_text(input.ui, 56.0, input.style.text, TextStyleWeight::Normal);
        let layout = canvas.pango_layout_logical("▶", &placeholder);
        let metrics = canvas.layout_metrics(&layout);
        let width = metrics.logical_width.ceil();
        let height = metrics.logical_height.ceil();
        let x = (surface_rect.width - width) / 2.0;
        let y = (surface_rect.height - height) / 2.0;
        canvas.draw_layout(x, y, &layout);
    }

    if !state.controls.visible || state.controls.opacity <= 0.0 {
        return;
    }
    let Some(controls) = layout.controls else {
        return;
    };
    let opacity = state.controls.opacity.clamp(0.0, 1.0);
    let draw_controls = |canvas: &Canvas| {
        canvas.fill_rect(controls, input.style.card);
        let muted = input.style.text.with_alpha(0.5);
        let emphasis = input.ui.ink_emphasis;
        let body = style_text(input.ui, input.ui.body_size, muted, TextStyleWeight::Normal);
        if let Some(seek_rect) = layout.seek {
            // GtkScale content box sits inside 12px padding.
            let left = seek_rect.x + 12.0;
            let right = seek_rect.x + seek_rect.width - 12.0;
            let seek_w = right - left;
            let trough_y = seek_rect.y + 18.0;
            let trough = Rect::new(left, trough_y, seek_w, 3.0);
            canvas.fill_rounded_rect(
                trough,
                CornerRadii::uniform(1.5),
                Paint::new(0.0, 0.0, 0.0, 0.12),
            );
            let fraction = if state.scrubbing {
                (state.scrub_fraction / 100.0).clamp(0.0, 1.0)
            } else {
                (state.slider_fraction() / 100.0).clamp(0.0, 1.0)
            };
            let highlight_w = seek_w * fraction;
            if highlight_w > 0.0 {
                let highlight = Rect::new(left, trough_y, highlight_w, 3.0);
                canvas.fill_rounded_rect(
                    highlight,
                    CornerRadii::uniform(1.5),
                    Paint::new(0.0, 0.0, 0.0, 0.25),
                );
            }
            let knob_x = left + seek_w * fraction;
            let knob_y = seek_rect.y + 19.0;
            let knob_r = 8.0;
            canvas.fill_gsk_outset_shadow(
                Rect::new(knob_x - knob_r, knob_y - knob_r, knob_r * 2.0, knob_r * 2.0),
                CornerRadii::uniform(knob_r),
                &GskShadow {
                    offset_x: 0.0,
                    offset_y: 1.0,
                    spread: 0.0,
                    blur_radius: 3.0,
                    colour: Paint::new(0.0, 0.0, 0.0, 0.4),
                },
            );
            canvas.fill_circle(knob_x, knob_y, knob_r, Paint::new(1.0, 1.0, 1.0, 1.0));
        }
        if let Some(zoom_rect) = layout.zoom {
            let time_text = state.time_label();
            let time_w = logical_metrics(canvas, &time_text, &body)
                .logical_width
                .ceil()
                + 2.0;
            let time_x = zoom_rect.x - 2.0 - time_w;
            let time_rect = Rect::new(time_x, controls.y, time_w, controls.height);
            let inner = Rect::new(
                time_rect.x,
                time_rect.y,
                (time_rect.width - 2.0).max(0.0),
                time_rect.height,
            );
            draw_logical_text(canvas, inner, &time_text, &body, TextAlign::Left);

            let colour = if input.hover.zoom { emphasis } else { muted };
            let style = style_text(input.ui, input.ui.body_size, colour, TextStyleWeight::Bold);
            let inner = Rect::new(
                zoom_rect.x + 6.0,
                zoom_rect.y,
                (zoom_rect.width - 12.0).max(0.0),
                zoom_rect.height,
            );
            let label = state.zoom_label();
            let glow = input.hover.zoom.then_some(HOVER_GLOW_COLOUR);
            draw_logical_text_with_glow(canvas, inner, &label, &style, TextAlign::Center, glow);
        }
    };
    if opacity >= 1.0 {
        draw_controls(canvas);
    } else {
        canvas.paint_group(opacity, draw_controls);
    }
}

fn picture_dest(source_w: f64, source_h: f64, state: &MediaWindowState, viewport: Rect) -> Rect {
    match state.zoom {
        Zoom::Fit => fit_rect(source_w, source_h, viewport),
        Zoom::Scaled(scale) => {
            let scale_factor = if state.device_scale > 0.0 {
                state.device_scale
            } else {
                1.0
            };
            let width = zoomed_extent(source_w, scale, scale_factor);
            let height = zoomed_extent(source_h, scale, scale_factor);
            let x = if width >= viewport.width {
                viewport.x
            } else {
                viewport.x + (viewport.width - width) / 2.0
            };
            let y = if height >= viewport.height {
                viewport.y
            } else {
                viewport.y + (viewport.height - height) / 2.0
            };
            Rect::new(x, y, width, height)
        }
    }
}

fn premultiplied_surface(width: u32, height: u32, rgba: &[u8]) -> Option<ImageSurface> {
    if width == 0 || height == 0 {
        return None;
    }
    let stride = Format::ARgb32.stride_for_width(width).ok()?;
    let mut data = vec![0u8; stride as usize * height as usize];
    for index in 0..(width * height) as usize {
        let source = index * 4;
        if source + 3 >= rgba.len() {
            break;
        }
        let a = rgba[source + 3];
        let premultiply = |channel: u8| ((u32::from(channel) * u32::from(a) + 127) / 255) as u8;
        let (r, g, b) = (
            premultiply(rgba[source]),
            premultiply(rgba[source + 1]),
            premultiply(rgba[source + 2]),
        );
        let offset = index * 4;
        if cfg!(target_endian = "little") {
            data[offset] = b;
            data[offset + 1] = g;
            data[offset + 2] = r;
            data[offset + 3] = a;
        } else {
            data[offset] = a;
            data[offset + 1] = r;
            data[offset + 2] = g;
            data[offset + 3] = b;
        }
    }
    ImageSurface::create_for_data(data, Format::ARgb32, width as i32, height as i32, stride).ok()
}

fn paint_pixels(
    canvas: &Canvas,
    state: &MediaWindowState,
    slot: FrameSlot,
    key: FrameKey,
    rgba: &[u8],
    dest: Rect,
) {
    if try_paint_rgba_gpu(canvas, key.width, key.height, rgba, dest, 1.0) {
        return;
    }
    let Some(surface) = state.cached_frame_surface(slot, key, || {
        premultiplied_surface(key.width, key.height, rgba)
    }) else {
        return;
    };
    paint_image(canvas, surface.as_ref(), dest, 1.0);
}

fn paint_frame(
    canvas: &Canvas,
    state: &MediaWindowState,
    slot: FrameSlot,
    frame: &Frame,
    dest: Rect,
) {
    let key = FrameKey {
        source: frame.rgba.as_ptr() as usize,
        len: frame.rgba.len(),
        width: frame.width,
        height: frame.height,
        owner: state.frame_serial(slot),
        index: 0,
    };
    paint_pixels(canvas, state, slot, key, &frame.rgba, dest);
}

fn paint_animation_frame(
    canvas: &Canvas,
    state: &MediaWindowState,
    owner: u64,
    index: usize,
    frame: &AnimationFrame,
    dest: Rect,
    viewport: Rect,
) {
    let _ = canvas.context().save();
    canvas
        .context()
        .rectangle(viewport.x, viewport.y, viewport.width, viewport.height);
    canvas.context().clip();
    let key = FrameKey {
        source: frame.rgba.as_ptr() as usize,
        len: frame.rgba.len(),
        width: frame.width,
        height: frame.height,
        owner,
        index: index as u32,
    };
    paint_pixels(canvas, state, FrameSlot::Animation, key, &frame.rgba, dest);
    let _ = canvas.context().restore();
}

/// Convenience text style matching the shared body tokens.
pub fn body_text(ui: &UiStyle, colour: Paint) -> TextStyle {
    style_text(ui, ui.body_size, colour, TextStyleWeight::Normal)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window::MediaWindowSpec;
    use std::path::PathBuf;
    use tinshell_ui::{HeadlessSurface, RenderTarget};

    fn state_with_viewer() -> MediaWindowState {
        let mut state =
            MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), PathBuf::from("/tmp"));
        state.configure(670.0, 380.0, 1.0);
        state.load("/tmp/photo.png");
        state.img_w = 200;
        state.img_h = 100;
        state.path = "/tmp/user/photo.png".into();
        state
    }

    fn render(state: &MediaWindowState, hover: MediaHover) -> (MediaLayout, ImageSurface) {
        let style = MediaStyle::default();
        let ui = UiStyle::builtin();
        let input = MediaRenderInput {
            state,
            style: &style,
            ui: &ui,
            still: None,
            hover,
            width: 670.0,
            height: 380.0,
            square_corners: false,
        };
        let mut layout = MediaLayout::default();
        let surface = HeadlessSurface::render(RenderTarget::new(670.0, 380.0, 1.0), |canvas| {
            layout = draw_media_window(canvas, &input);
        })
        .unwrap();
        (layout, surface)
    }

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
    fn empty_window_paints_card_and_no_media_footer() {
        let state =
            MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), PathBuf::from("/tmp"));
        let (layout, surface) = render(&state, MediaHover::default());
        let footer = layout.footer.expect("empty footer status bar");
        assert_eq!(footer, status_bar_rect(670.0, 380.0));
        assert_eq!(footer.height, tinshell_ui::chrome::STATUS_HEIGHT);
        assert_eq!(layout.controls, None);
        assert_eq!(layout.name, None);
        assert_eq!(layout.zoom, None);
        assert_eq!(layout.seek, None);
        assert_eq!(layout.picture, None);
        assert!(media_hit_map(&layout).regions().is_empty());
        let card = pixel(&surface, 300, 300);
        let (r, g, b, a) = card;
        assert_eq!((r, g, b), (5, 6, 8));
        assert!(a == 127 || a == 128);
        let painted = (footer.y as i32 + 2..footer.bottom() as i32 - 2)
            .flat_map(|y| (5..200).map(move |x| (x, y)))
            .filter(|&(x, y)| pixel(&surface, x, y) != card)
            .count();
        assert!(painted > 0, "empty footer must paint the no media label");
        assert_eq!(empty_footer_label(&state), Some("no media"));
    }

    #[test]
    fn loading_window_paints_centred_dots_without_footer_or_hits() {
        let mut state =
            MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), PathBuf::from("/tmp"));
        state.begin_loading();
        state.loading_frame = 2;
        let (layout, surface) = render(&state, MediaHover::default());
        assert_eq!(layout.footer, None);
        assert_eq!(layout.controls, None);
        assert_eq!(layout.name, None);
        assert_eq!(layout.zoom, None);
        assert_eq!(layout.seek, None);
        assert_eq!(layout.picture, None);
        assert!(media_hit_map(&layout).regions().is_empty());
        let card = pixel(&surface, 300, 300);
        let dots = loading::layout(
            &UiStyle::builtin().font_family,
            LOADING_DOTS_SIZE,
            layout.surface,
            2,
        );
        let mut painted = 0usize;
        for rect in dots.rects {
            for y in rect.y.floor() as i32..=rect.bottom().ceil() as i32 {
                for x in rect.x.floor() as i32..=rect.right().ceil() as i32 {
                    if x >= 0 && y >= 0 && pixel(&surface, x, y) != card {
                        painted += 1;
                    }
                }
            }
        }
        assert!(
            painted > 0,
            "loading placeholder must paint its centred dots"
        );
        let centre_x = dots.bounds.x + dots.bounds.width / 2.0;
        let centre_y = dots.bounds.y + dots.bounds.height / 2.0;
        assert!((centre_x - 335.0).abs() <= 1.5);
        assert!((centre_y - 190.0).abs() <= 1.5);
    }

    #[test]
    fn loaded_media_does_not_paint_the_empty_footer() {
        let viewer = state_with_viewer();
        assert_eq!(empty_footer_label(&viewer), None);
        let (layout, _) = render(&viewer, MediaHover::default());
        let footer = layout.footer.expect("viewer footer");
        assert_eq!(footer.height, 24.0);
        assert_ne!(footer, status_bar_rect(670.0, 380.0));

        let mut transport =
            MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), PathBuf::from("/tmp"));
        transport.configure(670.0, 380.0, 1.0);
        transport.load("/tmp/song.mp3");
        assert!(!transport.empty);
        assert_eq!(empty_footer_label(&transport), None);
        let (layout, _) = render(&transport, MediaHover::default());
        assert_eq!(layout.footer, None);
    }

    #[test]
    fn viewer_footer_layout_matches_spec_and_hover_changes_pixels() {
        let state = state_with_viewer();
        let (layout, surface) = render(&state, MediaHover::default());
        let footer = layout.footer.unwrap();
        assert_eq!(footer.width, 670.0);
        assert!(footer.y > 0.0 && footer.height > 0.0);
        let name = layout.name.unwrap();
        let zoom = layout.zoom.unwrap();
        assert!(name.x < zoom.x);
        assert!(zoom.x + zoom.width <= 670.0);
        assert_eq!(footer.y, 380.0 - footer.height);
        let footer_px = pixel(&surface, 1, footer.y as i32 + 1);
        let card_px = pixel(&surface, 1, 0);
        assert_ne!(footer_px, card_px);

        let (_, hovered) = render(
            &state,
            MediaHover {
                name: true,
                zoom: true,
            },
        );
        let mut differing = 0usize;
        let stride = surface.stride();
        let _ = surface.with_data(|left| {
            let _ = hovered.with_data(|right| {
                for y in footer.y as usize..380 {
                    for x in 0..670 {
                        let offset = y * stride as usize + x * 4;
                        if left[offset..offset + 4] != right[offset..offset + 4] {
                            differing += 1;
                        }
                    }
                }
            });
        });
        assert!(differing > 0);
    }

    #[test]
    fn transport_controls_seek_geometry_tracks_fraction_and_zoom() {
        let mut state =
            MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), PathBuf::from("/tmp"));
        state.configure(670.0, 380.0, 1.0);
        state.load("/tmp/song.mp3");
        state.apply_position(Some(30.0), Some(60.0));
        state.show_controls(0.0, 0.0);
        state.tick_controls(150.0);
        assert_eq!(state.controls.opacity, 1.0);
        let (layout, surface) = render(&state, MediaHover::default());
        let controls = layout.controls.unwrap();
        assert_eq!(controls.height, 40.0);
        let seek = layout.seek.unwrap();
        let zoom = layout.zoom.unwrap();
        assert!(seek.x < zoom.x);
        assert_eq!(seek.height, controls.height);
        let centre_y = (seek.y + seek.height / 2.0) as i32;
        let knob_x = (seek.x + seek.width * 0.5).round() as i32;
        let knob = pixel(&surface, knob_x, centre_y);
        assert_eq!(knob, (255, 255, 255, 255));
        let trough = pixel(&surface, (seek.x + 4.0) as i32, centre_y);
        assert_ne!(trough, (255, 255, 255, 255));
        let zoom_fit = state.zoom_label();
        assert_eq!(zoom_fit, "fit");
    }

    #[test]
    fn transport_hidden_controls_leave_the_picture_clear() {
        let mut state =
            MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), PathBuf::from("/tmp"));
        state.load("/tmp/song.mp3");
        assert!(!state.controls.visible);
        let (layout, surface) = render(&state, MediaHover::default());
        let seek = layout.seek.unwrap();
        let y = (seek.y + seek.height / 2.0) as i32;
        let under = pixel(&surface, 300, y);
        let card = pixel(&surface, 300, 10);
        assert_eq!(under, card);
    }

    #[test]
    fn transport_video_frame_fits_within_the_window_without_stretching() {
        let mut state =
            MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), PathBuf::from("/tmp"));
        state.load("/tmp/clip.mp4");
        state.apply_video_frame(Some(Frame::solid(200, 100, [255, 0, 0, 255])));
        let (layout, surface) = render(&state, MediaHover::default());
        let picture = layout.picture.unwrap();
        assert_eq!(picture.width / picture.height, 2.0);
        assert!(picture.width <= 670.0 && picture.height <= 380.0);
        let px = pixel(
            &surface,
            (picture.x + 10.0) as i32,
            (picture.y + 10.0) as i32,
        );
        assert_eq!(px, (255, 0, 0, 255));
    }

    #[test]
    fn scaled_zoom_boxes_anchor_oversized_boxes_and_center_smaller_ones() {
        let mut state = state_with_viewer();
        state.img_w = 320;
        state.img_h = 200;
        state.path = "/tmp/user/still.png".into();
        state.set_zoom(crate::zoom::ZoomAction::In);
        let (layout, _) = render(&state, MediaHover::default());
        assert_eq!(layout.picture, Some(Rect::new(0.0, 0.0, 760.0, 475.0)));
        state.set_zoom(crate::zoom::ZoomAction::Fit);
        state.set_zoom(crate::zoom::ZoomAction::Out);
        let (layout, _) = render(&state, MediaHover::default());
        assert_eq!(layout.picture, Some(Rect::new(92.0, 38.0, 486.0, 304.0)));
    }

    #[test]
    fn viewer_footer_uses_gtk_button_metrics_and_a_bare_fit_readout() {
        let mut state = state_with_viewer();
        state.img_w = 320;
        state.img_h = 200;
        state.path = "/tmp/user/still.png".into();
        state.view_w = 0.0;
        let (layout, _) = render(&state, MediaHover::default());
        assert_eq!(layout.footer, Some(Rect::new(0.0, 356.0, 670.0, 24.0)));
        let zoom = layout.zoom.unwrap();
        assert_eq!(zoom.y, 359.0);
        assert_eq!(zoom.height, 18.0);
        assert_eq!(zoom.right(), 664.0);
        let name = layout.name.unwrap();
        assert_eq!(name.x, 6.0);
        assert_eq!(name.bottom(), 377.0);
    }

    #[test]
    fn window_frame_paints_corner_shadow_and_outline_over_content() {
        let state = state_with_viewer();
        let (_, surface) = render(&state, MediaHover::default());
        let corner = pixel(&surface, 0, 0);
        assert_eq!((corner.0, corner.1, corner.2), (0, 0, 0));
        assert!(corner.3 > 0 && corner.3 < 128);
        let card = pixel(&surface, 300, 300);
        let edge = pixel(&surface, 0, 100);
        assert_ne!(edge, card);
        assert!(edge.3 > card.3);
    }

    #[test]
    fn sole_tiled_square_corners_fill_the_card_corner() {
        let state = state_with_viewer();
        let style = MediaStyle::default();
        let ui = UiStyle::builtin();
        let input = MediaRenderInput {
            state: &state,
            style: &style,
            ui: &ui,
            still: None,
            hover: MediaHover::default(),
            width: 670.0,
            height: 380.0,
            square_corners: true,
        };
        let rounded_input = MediaRenderInput {
            square_corners: false,
            ..input
        };
        let mut layout = MediaLayout::default();
        let square = HeadlessSurface::render(RenderTarget::new(670.0, 380.0, 1.0), |canvas| {
            layout = draw_media_window(canvas, &input);
        })
        .unwrap();
        let rounded = HeadlessSurface::render(RenderTarget::new(670.0, 380.0, 1.0), |canvas| {
            let _ = draw_media_window(canvas, &rounded_input);
        })
        .unwrap();
        assert!(pixel(&square, 0, 0).3 >= 100);
        assert!(pixel(&rounded, 0, 0).3 < pixel(&square, 0, 0).3);
        assert_eq!(layout.surface, Rect::new(0.0, 0.0, 670.0, 380.0));
    }

    #[test]
    fn render_media_png_entry_point_is_deterministic() {
        let state = state_with_viewer();
        let style = MediaStyle::default();
        let ui = UiStyle::builtin();
        let input = MediaRenderInput {
            state: &state,
            style: &style,
            ui: &ui,
            still: None,
            hover: MediaHover::default(),
            width: 670.0,
            height: 380.0,
            square_corners: false,
        };
        let target = RenderTarget::new(670.0, 380.0, 2.0);
        let first = render_media_png(&input, target).unwrap();
        let second = render_media_png(&input, target).unwrap();
        assert_eq!(first, second);
        assert!(first.starts_with(&[0x89, b'P', b'N', b'G']));
    }

    #[test]
    fn renders_are_byte_identical_across_runs() {
        let state = state_with_viewer();
        let style = MediaStyle::default();
        let ui = UiStyle::builtin();
        let input = MediaRenderInput {
            state: &state,
            style: &style,
            ui: &ui,
            still: None,
            hover: MediaHover::default(),
            width: 670.0,
            height: 380.0,
            square_corners: false,
        };
        let target = RenderTarget::new(670.0, 380.0, 2.0);
        let first = HeadlessSurface::render_png(target, |canvas| {
            draw_media_window(canvas, &input);
        })
        .unwrap();
        let second = HeadlessSurface::render_png(target, |canvas| {
            draw_media_window(canvas, &input);
        })
        .unwrap();
        assert_eq!(first, second);
        assert!(first.starts_with(&[0x89, b'P', b'N', b'G']));
    }

    #[test]
    fn hit_map_matches_painted_regions() {
        let state = state_with_viewer();
        let (layout, _) = render(&state, MediaHover::default());
        let hits = media_hit_map(&layout);
        assert_eq!(hits.regions().len(), 2);
        let name = layout.name.unwrap();
        assert_eq!(
            hits.hit(tinshell_draw::Point::new(name.x + 1.0, name.y + 1.0)),
            Some(NAME_BUTTON)
        );
        let zoom = layout.zoom.unwrap();
        assert_eq!(
            hits.hit(tinshell_draw::Point::new(
                zoom.x + zoom.width - 1.0,
                zoom.y + 1.0
            )),
            Some(ZOOM_BUTTON)
        );
    }

    fn red_png() -> Vec<u8> {
        HeadlessSurface::render_png(RenderTarget::new(200.0, 100.0, 1.0), |canvas| {
            canvas.fill_rect(
                Rect::new(0.0, 0.0, 200.0, 100.0),
                Paint::new(1.0, 0.0, 0.0, 1.0),
            );
        })
        .unwrap()
    }

    fn render_with_still(
        state: &MediaWindowState,
        still: Option<&ImageSurface>,
    ) -> (MediaLayout, ImageSurface) {
        let style = MediaStyle::default();
        let ui = UiStyle::builtin();
        let input = MediaRenderInput {
            state,
            style: &style,
            ui: &ui,
            still,
            hover: MediaHover::default(),
            width: 670.0,
            height: 380.0,
            square_corners: false,
        };
        let mut layout = MediaLayout::default();
        let surface = HeadlessSurface::render(RenderTarget::new(670.0, 380.0, 1.0), |canvas| {
            layout = draw_media_window(canvas, &input);
        })
        .unwrap();
        (layout, surface)
    }

    #[test]
    fn viewer_paints_a_still_fitted_and_zoomed_at_one_to_one() {
        let bytes = red_png();
        let still = tinshell_ui::decode_still(&bytes).unwrap();
        let mut state = state_with_viewer();
        state.configure(670.0, 380.0, 1.0);
        let (layout, surface) = render_with_still(&state, Some(&still));
        let picture = layout.picture.unwrap();
        assert_eq!(picture.width, 670.0);
        assert_eq!(picture.height, 335.0);
        assert_eq!(pixel(&surface, 335, 100), (255, 0, 0, 255));
        let footer = layout.footer.unwrap();
        let outside = pixel(&surface, 335, (footer.y + footer.height / 2.0) as i32);
        assert_ne!(outside, (255, 0, 0, 255));

        state.set_zoom(crate::zoom::ZoomAction::Actual);
        let (layout, surface) = render_with_still(&state, Some(&still));
        let picture = layout.picture.unwrap();
        assert_eq!((picture.width, picture.height), (200.0, 100.0));
        assert_eq!(pixel(&surface, 335, 190), (255, 0, 0, 255));
        let corner = pixel(&surface, 20, 20);
        assert_ne!(corner, (255, 0, 0, 255));
    }

    #[test]
    fn animation_frames_paint_through_the_viewer_picture() {
        use crate::animated::{AnimatedPlayer, AnimationFrame};
        let mut state = state_with_viewer();
        state.configure(670.0, 380.0, 1.0);
        let frames = vec![
            AnimationFrame {
                delay_ms: 100,
                width: 2,
                height: 1,
                rgba: vec![255, 0, 0, 255, 255, 0, 0, 255],
            },
            AnimationFrame {
                delay_ms: 100,
                width: 2,
                height: 1,
                rgba: vec![0, 255, 0, 255, 0, 255, 0, 255],
            },
        ];
        let mut player = AnimatedPlayer::from_frames(frames, u32::MAX).unwrap();
        player.start();
        state.animation = Some(player);
        state.img_w = 2;
        state.img_h = 1;
        let (_, first) = render_with_still(&state, None);
        assert_eq!(pixel(&first, 335, 190), (255, 0, 0, 255));
        state.advance_animation(100);
        let (_, second) = render_with_still(&state, None);
        assert_eq!(pixel(&second, 335, 190), (0, 255, 0, 255));
    }

    fn diff_bounds(left: &ImageSurface, right: &ImageSurface) -> Option<(i32, i32, i32, i32)> {
        let width = left.width().min(right.width());
        let height = left.height().min(right.height());
        let mut min_x = i32::MAX;
        let mut min_y = i32::MAX;
        let mut max_x = i32::MIN;
        let mut max_y = i32::MIN;
        let mut found = false;
        let left_stride = left.stride();
        let right_stride = right.stride();
        let _ = left.with_data(|left_data| {
            let _ = right.with_data(|right_data| {
                for y in 0..height {
                    for x in 0..width {
                        let lo = (y * left_stride + x * 4) as usize;
                        let ro = (y * right_stride + x * 4) as usize;
                        if left_data[lo..lo + 4] != right_data[ro..ro + 4] {
                            found = true;
                            min_x = min_x.min(x);
                            max_x = max_x.max(x);
                            min_y = min_y.min(y);
                            max_y = max_y.max(y);
                        }
                    }
                }
            });
        });
        found.then_some((min_x, min_y, max_x, max_y))
    }

    #[test]
    fn hover_glow_spreads_beyond_the_footer_label_bounds() {
        let state = state_with_viewer();
        let (layout, rest) = render(&state, MediaHover::default());
        let footer = layout.footer.unwrap();
        let (_, hover_name) = render(
            &state,
            MediaHover {
                name: true,
                zoom: false,
            },
        );
        let bounds = diff_bounds(&rest, &hover_name).expect("hover should paint");
        assert!(
            bounds.0 < layout.name.unwrap().x as i32,
            "name glow should extend left of the name button: {bounds:?}"
        );
        assert!(
            bounds.1 < footer.y as i32,
            "name glow should spill above the footer: {bounds:?}"
        );
        let (_, hover_zoom) = render(
            &state,
            MediaHover {
                name: false,
                zoom: true,
            },
        );
        let zoom_bounds = diff_bounds(&rest, &hover_zoom).expect("zoom hover should paint");
        assert!(
            zoom_bounds.1 < footer.y as i32,
            "zoom glow should spill above the footer: {zoom_bounds:?}"
        );

        let mut transport =
            MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), PathBuf::from("/tmp"));
        transport.configure(670.0, 380.0, 1.0);
        transport.load("/tmp/song.mp3");
        transport.show_controls(0.0, 0.0);
        transport.tick_controls(150.0);
        let (transport_layout, transport_rest) = render(&transport, MediaHover::default());
        let (_, transport_hover) = render(
            &transport,
            MediaHover {
                name: false,
                zoom: true,
            },
        );
        let zoom = transport_layout.zoom.unwrap();
        let transport_bounds =
            diff_bounds(&transport_rest, &transport_hover).expect("transport zoom hover paints");
        assert!(
            transport_bounds.1 < (zoom.y + 10.0) as i32,
            "transport zoom glow should extend above the label text: {transport_bounds:?}"
        );
    }

    #[test]
    fn filename_editor_paints_selection_and_caret_without_a_glow() {
        let mut state = state_with_viewer();
        state.path = "/tmp/fixtures/media/still.png".into();
        let (_, rest) = render(&state, MediaHover::default());
        assert!(state.begin_edit());
        assert_eq!(
            state.edit_selection(),
            Some((0, state.edit_text.chars().count()))
        );
        let (edited_layout, edited) = render(&state, MediaHover::default());
        let inner = edit_inner_rect(edited_layout.name.unwrap());
        let selection_bounds = diff_bounds(&rest, &edited).expect("selection highlight paints");
        assert_eq!(selection_bounds.0, inner.x as i32);
        let selection_column = (inner.y as i32..(inner.y + inner.height) as i32)
            .filter(|y| pixel(&edited, inner.x as i32, *y) == (230, 230, 230, 255))
            .count();
        assert_eq!(
            selection_column, 0,
            "the caret is hidden while the selection is active"
        );
        state.edit_move_home(false);
        assert_eq!(state.edit_selection(), None);
        let (_, careted) = render(&state, MediaHover::default());
        let caret_column = (inner.y as i32..(inner.y + inner.height) as i32)
            .filter(|y| pixel(&careted, inner.x as i32, *y) == (230, 230, 230, 255))
            .count();
        assert!(
            caret_column >= 14,
            "focused caret should paint at the cursor: {caret_column}"
        );
    }

    #[test]
    fn filename_editor_scrolls_a_long_path_to_the_caret() {
        let mut state = state_with_viewer();
        state.path = "/tmp/fixtures/media/a-very-long-media-file-name-for-footer-ellipsis-checks-that-scrolls-past-the-editor-slot-overflow.png".into();
        assert!(state.begin_edit());
        let (layout, _) = render(&state, MediaHover::default());
        let inner = edit_inner_rect(layout.name.unwrap());
        let ui = UiStyle::builtin();
        let style = MediaStyle::default();
        let entry_style = style_text(&ui, EDIT_FONT_SIZE, style.text, TextStyleWeight::Normal);
        let (_surface, cr) =
            Canvas::new_surface(1, 1).expect("measure surface should be creatable");
        let canvas = Canvas::new(&cr);
        let text_layout = canvas.pango_layout_logical(&state.edit_text, &entry_style);
        let metrics = canvas.layout_metrics(&text_layout);
        let chars = state.edit_text.chars().count();
        let cursor_x = edit_char_x(&text_layout, &state.edit_text, &metrics, chars);
        assert!(metrics.logical_width > inner.width);
        let scroll = edit_scroll_offset(metrics.logical_width, inner.width, cursor_x);
        assert!(scroll > 0.0);
        assert_eq!(
            cursor_x.round() - scroll,
            inner.width - 1.0,
            "the caret stays inside the reserved last column"
        );
        assert_eq!(
            edit_scroll_offset(metrics.logical_width, inner.width, 0.0),
            0.0
        );
        let selection_end =
            edit_char_x(&text_layout, &state.edit_text, &metrics, chars).round() - scroll;
        assert!(selection_end <= inner.width && selection_end >= inner.width - 1.0);
    }

    #[test]
    fn editing_the_filename_swaps_the_footer_slot_and_keeps_height() {
        let mut state = state_with_viewer();
        let (layout, before) = render_with_still(&state, None);
        let footer = layout.footer.unwrap();
        assert!(state.begin_edit());
        state.edit_input("/tmp/user/very-long-name.png");
        let (edited_layout, after) = render_with_still(&state, None);
        assert_eq!(edited_layout.footer.unwrap(), footer);
        assert_ne!(rendered_bytes(&before), rendered_bytes(&after));
        assert!(state.end_edit(false) == crate::window::EditOutcome::Unchanged);
    }

    #[test]
    fn transport_placeholder_paints_and_album_art_fills_the_frame() {
        let mut state =
            MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), PathBuf::from("/tmp"));
        state.load("/tmp/song.mp3");
        let (_, placeholder) = render_with_still(&state, None);
        assert!(state.placeholder_visible());
        state.apply_art_frame(Some(Frame::solid(100, 100, [0, 0, 255, 255])));
        assert!(!state.placeholder_visible());
        let (layout, art) = render_with_still(&state, None);
        let picture = layout.picture.unwrap();
        assert_eq!(picture.width, picture.height);
        assert_eq!(
            pixel(
                &art,
                (picture.x + picture.width / 2.0) as i32,
                (picture.y + 10.0) as i32
            ),
            (0, 0, 255, 255)
        );
        let mut placeholder_pixels = 0usize;
        let stride = placeholder.stride();
        let _ = placeholder.with_data(|data| {
            for y in 0..380 {
                for x in 0..670 {
                    let offset = y * stride as usize + x * 4;
                    if data[offset + 2] != 5 {
                        placeholder_pixels += 1;
                    }
                }
            }
        });
        assert!(placeholder_pixels > 0);
    }

    #[test]
    fn partial_controls_opacity_alpha_blends_the_overlay() {
        let mut state =
            MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), PathBuf::from("/tmp"));
        state.load("/tmp/song.mp3");
        state.show_controls(0.0, 0.0);
        state.tick_controls(150.0);
        let (_, full) = render_with_still(&state, None);
        state.controls.opacity = 0.5;
        let (_, half) = render_with_still(&state, None);
        state.controls.visible = false;
        let (_, hidden) = render_with_still(&state, None);
        let full_px = pixel(&full, 300, 372);
        let half_px = pixel(&half, 300, 372);
        let hidden_px = pixel(&hidden, 300, 372);
        assert_ne!(full_px, hidden_px);
        assert_ne!(half_px, hidden_px);
        assert_ne!(full_px, half_px);
    }

    fn rendered_bytes(surface: &ImageSurface) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut cursor = std::io::Cursor::new(&mut bytes);
        surface.write_to_png(&mut cursor).unwrap();
        bytes
    }

    #[test]
    fn premultiplied_surface_uses_integer_premultiply_formula() {
        let frame = Frame {
            width: 2,
            height: 1,
            rgba: vec![200, 100, 50, 128, 10, 20, 30, 0],
        };
        let surface = premultiplied_surface(frame.width, frame.height, &frame.rgba).unwrap();
        assert_eq!(pixel(&surface, 0, 0), (100, 50, 25, 128));
        assert_eq!(pixel(&surface, 1, 0), (0, 0, 0, 0));

        let partial = premultiplied_surface(1, 1, &[255, 128, 7, 200]).unwrap();
        let expected = |channel: u8| ((u32::from(channel) * 200 + 127) / 255) as u8;
        assert_eq!(
            pixel(&partial, 0, 0),
            (expected(255), expected(128), expected(7), 200)
        );
    }

    #[test]
    fn frame_premultiply_cache_reuses_matching_frame_and_rebuilds_after_apply() {
        use std::cell::Cell;
        use std::rc::Rc;

        let mut state =
            MediaWindowState::new(MediaWindowSpec::new(0, 670.0, 380.0), PathBuf::from("/tmp"));
        state.apply_video_frame(Some(Frame::solid(8, 6, [100, 150, 200, 128])));
        let builds = Cell::new(0);
        let key = |state: &MediaWindowState, frame: &Frame| FrameKey {
            source: frame.rgba.as_ptr() as usize,
            len: frame.rgba.len(),
            width: frame.width,
            height: frame.height,
            owner: state.frame_serial(FrameSlot::Video),
            index: 0,
        };
        let frame = state.video_frame.as_ref().unwrap();
        let first_key = key(&state, frame);
        let build = |frame: &Frame| {
            builds.set(builds.get() + 1);
            premultiplied_surface(frame.width, frame.height, &frame.rgba)
        };
        let first = state
            .cached_frame_surface(FrameSlot::Video, first_key, || build(frame))
            .unwrap();
        let second = state
            .cached_frame_surface(FrameSlot::Video, first_key, || build(frame))
            .unwrap();
        assert_eq!(builds.get(), 1);
        assert!(Rc::ptr_eq(&first, &second));

        state.apply_video_frame(Some(Frame::solid(8, 6, [1, 2, 3, 255])));
        let frame = state.video_frame.as_ref().unwrap();
        let second_key = key(&state, frame);
        let third = state
            .cached_frame_surface(FrameSlot::Video, second_key, || build(frame))
            .unwrap();
        assert_eq!(builds.get(), 2);
        assert!(!Rc::ptr_eq(&first, &third));
        assert_ne!(pixel(&first, 0, 0), pixel(&third, 0, 0));
    }

    fn matte_still(width: i32, height: i32) -> ImageSurface {
        let stride = Format::ARgb32.stride_for_width(width as u32).unwrap();
        let mut data = vec![0u8; stride as usize * height as usize];
        for y in 0..height {
            for x in 0..width {
                let a = if (x * 3 + y * 5) % 13 == 0 {
                    0u8
                } else if (x + y) % 7 == 0 {
                    128
                } else {
                    255
                };
                let r = ((x * 7 + y * 11) % 256) as u8;
                let g = ((x * 13 + y * 3) % 256) as u8;
                let b = (((x * 17) ^ (y * 5)) % 256) as u8;
                let premultiply = |c: u8| ((u32::from(c) * u32::from(a) + 127) / 255) as u8;
                let offset = y as usize * stride as usize + x as usize * 4;
                data[offset] = premultiply(b);
                data[offset + 1] = premultiply(g);
                data[offset + 2] = premultiply(r);
                data[offset + 3] = a;
            }
        }
        ImageSurface::create_for_data(data, Format::ARgb32, width, height, stride).unwrap()
    }

    #[test]
    fn still_matrix_and_clip_match_the_cpu_pattern_path() {
        let still = matte_still(600, 600);
        let dest = Rect::new(2.5, 1.25, 163.3, 107.7);
        let paint = |cpu: bool| -> Vec<u8> {
            let (target, cr) = Canvas::new_surface(320, 200).unwrap();
            let canvas = Canvas::new(&cr);
            canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
            cr.scale(2.0, 2.0);
            cr.rectangle(0.0, 0.0, 160.0, 100.0);
            cr.clip();
            if cpu {
                let scale_x = f64::from(still.width() as f32 / dest.width as f32);
                let scale_y = f64::from(still.height() as f32 / dest.height as f32);
                let origin_x = f64::from(dest.x as f32);
                let origin_y = f64::from(dest.y as f32);
                let pattern = cairo::SurfacePattern::create(&still);
                pattern.set_extend(cairo::Extend::Pad);
                pattern.set_filter(cairo::Filter::Good);
                pattern.set_matrix(cairo::Matrix::new(
                    scale_x,
                    0.0,
                    0.0,
                    scale_y,
                    -origin_x * scale_x,
                    -origin_y * scale_y,
                ));
                let _ = cr.save();
                let _ = cr.set_source(&pattern);
                cr.new_path();
                cr.rectangle(dest.x, dest.y, dest.width, dest.height);
                let _ = cr.fill();
                let _ = cr.restore();
            } else {
                paint_still(&canvas, &still, dest);
            }
            target.flush();
            let mut bytes = Vec::new();
            target
                .with_data(|data| bytes.extend_from_slice(data))
                .unwrap();
            bytes
        };
        assert_eq!(paint(true), paint(false));
    }

    fn bright_column_pixels(surface: &ImageSurface, x: i32, rect: Rect) -> usize {
        let mut count = 0usize;
        for y in rect.y.ceil() as i32..rect.bottom().floor() as i32 {
            let (r, g, b, a) = pixel(surface, x, y);
            if a > 120 && r > 80 && g > 80 && b > 80 {
                count += 1;
            }
        }
        count
    }

    #[test]
    fn filename_editor_paints_caret_selection_and_clipped_scroll_caret() {
        let style = MediaStyle::default();
        let ui = UiStyle::builtin();
        let mut state = state_with_viewer();
        state.path = String::new();
        state.editing = true;
        state.edit_text = String::new();
        state.edit_cursor = 0;
        state.edit_anchor = None;
        let (layout, focused) = render(&state, MediaHover::default());
        let name = layout.name.unwrap();
        let inner = edit_inner_rect(name);
        let caret_x = media_edit_caret_x(&state, &style, &ui, &layout, 0).unwrap();
        let focused_bright = bright_column_pixels(&focused, caret_x.floor() as i32, inner);
        state.editing = false;
        let (layout, unfocused) = render(&state, MediaHover::default());
        let name = layout.name.unwrap();
        let inner = edit_inner_rect(name);
        let unfocused_bright = bright_column_pixels(&unfocused, caret_x.floor() as i32, inner);
        assert!(focused_bright > unfocused_bright);
        assert!(focused_bright > 0);

        state.editing = true;
        state.edit_text = "hello".into();
        state.edit_cursor = 4;
        state.edit_anchor = None;
        let (layout, plain) = render(&state, MediaHover::default());
        state.edit_anchor = Some(0);
        state.edit_cursor = 4;
        let (_, selected) = render(&state, MediaHover::default());
        let name = layout.name.unwrap();
        let inner = edit_inner_rect(name);
        let mut diff = 0usize;
        for y in inner.y.ceil() as i32..inner.bottom().floor() as i32 {
            for x in inner.x.ceil() as i32..inner.right().floor() as i32 {
                if pixel(&plain, x, y) != pixel(&selected, x, y) {
                    diff += 1;
                }
            }
        }
        assert!(diff > 0, "selection paints over the filename entry");

        let long = format!("/tmp/{}.png", "long-artwork-name-".repeat(8));
        state.edit_text = long;
        state.edit_cursor = state.edit_text.chars().count();
        state.edit_anchor = None;
        let (layout, scrolled) = render(&state, MediaHover::default());
        let name = layout.name.unwrap();
        let inner = edit_inner_rect(name);
        let caret_x = media_edit_caret_x(&state, &style, &ui, &layout, state.edit_cursor).unwrap();
        assert!(caret_x >= inner.x && caret_x <= inner.right());
        assert!(bright_column_pixels(&scrolled, caret_x.floor() as i32, inner) > 0);
    }
}
