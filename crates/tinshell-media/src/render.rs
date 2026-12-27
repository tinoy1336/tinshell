//! Cairo/Pango drawing for media windows: still/video output, footer,
//! transport controls and hit regions.

use cairo::{Format, ImageSurface};
use tinshell_draw::{Canvas, CornerRadii, GskShadow, Paint, Rect, TextStyle, TextStyleWeight};
use tinshell_ui::chrome::measure_status_text;
use tinshell_ui::file_picker_footer::{
    EMPTY_FOOTER_LABEL, FilePickerFooterLayout, draw_file_picker_footer, file_picker_footer_hit,
    layout_file_picker_footer,
};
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
        hits.push(file_picker_footer_hit(NAME_BUTTON, rect));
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

fn empty_footer_label(state: &MediaWindowState) -> Option<&'static str> {
    state.empty.then_some(EMPTY_FOOTER_LABEL)
}

/// Footer button text: `no media` on an empty window, else the loaded name.
pub fn footer_label_text(state: &MediaWindowState) -> Option<String> {
    if state.loading {
        return None;
    }
    if state.empty {
        return Some(EMPTY_FOOTER_LABEL.to_string());
    }
    (state.mode == MediaWindowMode::Viewer && !state.path.is_empty()).then(|| state.name_label())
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
        let size = loading::call_site_size(surface);
        let dots = loading::layout(&input.ui.font_family, size, surface, state.loading_frame);
        dots.paint(
            canvas,
            &input.ui.font_family,
            size,
            input.style.text.with_alpha(0.45),
            input.style.text,
        );
    } else if let Some(label) = empty_footer_label(state) {
        let footer = media_footer_layout(
            canvas,
            &input.ui.font_family,
            input.width,
            input.height,
            label,
            &[],
        );
        draw_file_picker_footer(
            canvas,
            &input.ui.font_family,
            &footer,
            input.style.text.with_alpha(0.5),
            input.ui.ink_emphasis,
            input.hover.name,
        );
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
        let footer = media_footer_layout(
            canvas,
            &input.ui.font_family,
            input.width,
            input.height,
            EMPTY_FOOTER_LABEL,
            &[],
        );
        layout.footer = Some(footer.bar);
        layout.name = Some(footer.name);
        return layout;
    }
    let muted = input.style.text.with_alpha(0.5);
    let body = style_text(input.ui, input.ui.body_size, muted, TextStyleWeight::Normal);
    match state.mode {
        MediaWindowMode::Viewer => {
            if !state.footer_visible() {
                return layout;
            }
            let label = footer_label_text(state).unwrap_or_default();
            let details = [state.dims_label(), state.zoom_label()];
            let footer = media_footer_layout(
                canvas,
                &input.ui.font_family,
                input.width,
                input.height,
                &label,
                &details,
            );
            layout.footer = Some(footer.bar);
            layout.name = Some(footer.name);
            layout.zoom = footer.details.last().map(|span| span.rect);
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
    let label = footer_label_text(state).unwrap_or_default();
    let details = [state.dims_label(), state.zoom_label()];
    let footer_layout = media_footer_layout(
        canvas,
        &input.ui.font_family,
        input.width,
        input.height,
        &label,
        &details,
    );
    draw_file_picker_footer(
        canvas,
        &input.ui.font_family,
        &footer_layout,
        muted,
        emphasis,
        input.hover.name,
    );
    if input.hover.zoom
        && let Some(zoom) = footer_layout.details.last()
    {
        let style = style_text(
            input.ui,
            input.ui.body_size,
            emphasis,
            TextStyleWeight::Bold,
        );
        draw_logical_text_with_glow(
            canvas,
            zoom.rect,
            &zoom.text,
            &style,
            TextAlign::Left,
            Some(HOVER_GLOW_COLOUR),
        );
    }
}

/// Lay out the shared file-picker footer with measured detail spans.
fn media_footer_layout(
    canvas: &Canvas,
    font_family: &str,
    width: f64,
    height: f64,
    label: &str,
    details: &[String],
) -> FilePickerFooterLayout {
    let details: Vec<(String, f64)> = details
        .iter()
        .map(|text| {
            let width = measure_status_text(canvas, font_family, text);
            (text.clone(), width)
        })
        .collect();
    layout_file_picker_footer(width, height, font_family, label, &details)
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
#[path = "render_tests.rs"]
mod tests;
