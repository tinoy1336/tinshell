//! Deterministic layout and Cairo/Pango rendering for note windows.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};

use cairo::ImageSurface;
use tinshell_draw::{
    Canvas, CornerRadii, Frost, Paint, Rect, TextSpan, TextStyle, TextStyleWeight,
};
use tinshell_ui::image::paint_image;
use tinshell_ui::scroll::{
    SCROLLBAR_RIGHT_INSET, SCROLLBAR_THIN_WIDTH, ScrollState, Scrollbar, ScrollbarSpec,
    ScrollbarVisibility,
};
use tinshell_ui::text::measure_canvas;
use tinshell_ui::{HeadlessSurface, RenderTarget, UiError};

use crate::context_menu::{NoteContextMenu, NoteContextMenuLayout};

use crate::editor::NoteEditor;
use crate::images::{self, IMAGE_BLOCK_MARGIN};
use crate::markdown::{
    BlockContext, BlockKind, DisplayLine, FenceKind, InlineStyle, LineReveal, ParsedLine,
};
use crate::style::NotesStyle;

mod geometry;
mod layout;

pub use self::geometry::*;
pub(crate) use self::layout::*;

/// Scrollbar track width in logical pixels.
pub const SCROLLBAR_WIDTH: f64 = SCROLLBAR_THIN_WIDTH;
/// Scrollbar corner radius in logical pixels.
pub const SCROLLBAR_RADIUS: f64 = 1.0;
/// Caret width in logical pixels.
pub const CARET_WIDTH: f64 = 1.0;
/// Longest logical line handed to Pango; longer lines render a clipped prefix
/// with an ellipsis so corrupted binary text stays cheap to lay out.
const MAX_LAYOUT_LINE_BYTES: usize = 4096;

/// Text and interaction inputs for one rendered note frame.
#[derive(Debug, Clone, PartialEq)]
pub struct NoteRenderInput {
    pub text: String,
    pub cursor: usize,
    pub selection: Option<(usize, usize)>,
    pub focused: bool,
    pub restoring: bool,
    pub pad_opacity: f64,
    pub scroll_offset: f64,
    pub scroll_indicator_visible: bool,
    pub now_ms: u64,
    pub blink_origin_ms: u64,
    pub context_menu: Option<NoteContextMenu>,
    pub note_path: Option<PathBuf>,
}

impl NoteRenderInput {
    pub fn from_editor(editor: &NoteEditor, now_ms: u64) -> Self {
        Self {
            text: editor.text().to_string(),
            cursor: editor.buffer().cursor(),
            selection: editor.buffer().selection(),
            focused: editor.is_focused(),
            restoring: editor.is_restoring(),
            pad_opacity: editor.pad_opacity(now_ms),
            scroll_offset: editor.scroll_offset(),
            scroll_indicator_visible: editor.scroll_indicator_visible(now_ms),
            now_ms,
            blink_origin_ms: editor.blink_origin_ms(),
            context_menu: editor.context_menu().cloned(),
            note_path: Some(PathBuf::from(editor.path())),
        }
    }
}

/// Computed note window geometry in logical pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct NoteRenderGeometry {
    pub card: Rect,
    pub pad: Rect,
    pub viewport: Rect,
    pub scrollbar_track: Rect,
    pub scrollbar_visible: bool,
    pub content_height: f64,
    pub max_scroll: f64,
    pub scroll: f64,
    pub caret: Option<Rect>,
    pub selection: Vec<Rect>,
    pub line_count: usize,
    pub line_height: f64,
    pub frost: Option<Frost>,
    pub pad_opacity: f64,
    pub caret_opacity: f64,
    pub menu: Option<Rect>,
}

pub(crate) struct TextMetrics {
    content_height: f64,
    line_height: f64,
    line_count: usize,
    caret: Option<Rect>,
    selection: Vec<Rect>,
}

fn text_style(style: &NotesStyle, wrap_width: f64) -> TextStyle {
    let mut text_style = TextStyle::new(style.font_size, style.text).with_ligatures();
    text_style.family = style.font_family.clone();
    text_style.weight = TextStyleWeight::Normal;
    text_style.wrap_width = Some(wrap_width.max(1.0));
    text_style
}

fn line_height_for(canvas: &Canvas, style: &NotesStyle) -> f64 {
    let layout = canvas.pango_layout_logical("M", &text_style(style, 0.0));
    canvas
        .layout_metrics(&layout)
        .logical_height
        .max(style.font_size)
}

fn bounded_layout_line(line: &str) -> Cow<'_, str> {
    if line.len() <= MAX_LAYOUT_LINE_BYTES {
        return Cow::Borrowed(line);
    }
    let mut end = MAX_LAYOUT_LINE_BYTES;
    while end > 0 && !line.is_char_boundary(end) {
        end -= 1;
    }
    let mut clipped = String::with_capacity(end + '…'.len_utf8());
    clipped.push_str(&line[..end]);
    clipped.push('…');
    Cow::Owned(clipped)
}

fn draw_selection(canvas: &Canvas, rect: Rect, colour: Paint) {
    let x0 = rect.x.round();
    let x1 = (rect.x + rect.width).round();
    let y0 = rect.y.round();
    let y1 = (rect.y + rect.height).round();
    canvas.fill_rect(
        Rect::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)),
        colour,
    );
}

fn marker_text_style(style: &NotesStyle, scale: f64) -> TextStyle {
    let mut text_style = TextStyle::new(
        style.font_size * scale,
        style.text.with_alpha(style.text.a * 0.8),
    )
    .with_ligatures();
    text_style.family = style.font_family.clone();
    text_style.weight = TextStyleWeight::Normal;
    text_style
}

fn paint_line_decoration(
    canvas: &Canvas,
    line: &LineMetric,
    style: &NotesStyle,
    viewport: Rect,
    scroll: f64,
    layouts: &mut LayoutLru,
) {
    let top = viewport.y + line.top - scroll;
    match line.spec.marker {
        LineMarker::None => {}
        LineMarker::Bullet => {
            let layout = layouts.marker_layout(canvas, LineMarker::Bullet, style);
            canvas.draw_layout(viewport.x + line.spec.marker_x, top, &layout);
        }
        LineMarker::Ordered(_) => {
            let layout = layouts.marker_layout(canvas, line.spec.marker, style);
            canvas.draw_layout(viewport.x + line.spec.marker_x, top, &layout);
        }
        LineMarker::Checkbox { checked } => {
            let rect = checkbox_rect_for_line(line);
            let translated = Rect::new(
                viewport.x + rect.x,
                viewport.y + rect.y - scroll,
                rect.width,
                rect.height,
            );
            let colour = if checked {
                link_colour(style)
            } else {
                style.text.with_alpha(style.text.a * 0.72)
            };
            canvas.stroke_rounded_rect(translated, CornerRadii::uniform(2.0), colour, 1.2);
            if checked {
                canvas.fill_rounded_rect(
                    Rect::new(
                        translated.x + 3.0,
                        translated.y + 3.0,
                        (translated.width - 6.0).max(0.0),
                        (translated.height - 6.0).max(0.0),
                    ),
                    CornerRadii::uniform(1.0),
                    colour,
                );
            }
        }
        LineMarker::QuoteBar { .. } => {
            let x = viewport.x + line.spec.marker_x;
            canvas.fill_rect(
                Rect::new(x, top + 2.0, 2.0, (line.height - 4.0).max(0.0)),
                quote_colour(style).with_alpha(style.text.a * 0.45),
            );
        }
    }
}

fn render_with_cache(
    canvas: &Canvas,
    cache: &mut NoteLayoutCache,
    frame: &RenderFrame<'_>,
    style: &NotesStyle,
    width: f64,
    height: f64,
) -> NoteRenderGeometry {
    render_with_cache_corners(canvas, cache, frame, style, width, height, false)
}

struct NotePaintRequest<'a, 'c, 'f> {
    group: &'a Canvas<'c>,
    cache: &'a mut NoteLayoutCache,
    frame: &'a RenderFrame<'f>,
    style: &'a NotesStyle,
    width: f64,
    height: f64,
    viewport: Rect,
    geometry: &'a NoteRenderGeometry,
    square_corners: bool,
}

fn paint_note_content(request: NotePaintRequest<'_, '_, '_>) {
    let NotePaintRequest {
        group,
        cache,
        frame,
        style,
        width,
        height,
        viewport,
        geometry,
        square_corners,
    } = request;
    let content_radius = if square_corners {
        0.0
    } else {
        content_clip_radius(style)
    };

    let context = group.context();
    let _ = context.save();
    context.new_path();
    if square_corners {
        context.rectangle(viewport.x, viewport.y, viewport.width, viewport.height);
    } else {
        group.rounded_rect_path(viewport, CornerRadii::uniform(content_radius));
    }
    context.clip();
    if let Some((model, layouts, cap)) =
        cache_parts(cache, frame, style, viewport.width, viewport.height)
    {
        let visible = model.visible_range(geometry.scroll, viewport.height, 2.0);
        for index in visible {
            let line = &model.lines[index];
            if let Some(image) = &line.image {
                let dest = Rect::new(
                    viewport.x + image.rect.x,
                    viewport.y + image.rect.y - geometry.scroll,
                    image.rect.width,
                    image.rect.height,
                );
                let painted_animated = image.animated
                    && frame.editor.is_some_and(|editor| {
                        editor.paint_animated_image(group, &image.path, dest)
                    });
                if !painted_animated && let Ok(surface) = images::load_image(&image.path) {
                    paint_image(group, &surface, dest, 1.0);
                }
            } else {
                let layout = ensure_layout(layouts, cap, group, style, model, index);
                paint_line_decoration(group, line, style, viewport, geometry.scroll, layouts);
                group.draw_layout(
                    viewport.x + line.spec.indent,
                    viewport.y + line.top - geometry.scroll,
                    &layout,
                );
            }
        }
    }
    if !geometry.selection.is_empty() {
        for rect in &geometry.selection {
            draw_selection(group, *rect, style.selection);
        }
    }
    if let Some(caret) = geometry.caret {
        tinshell_draw::caret::draw(group, caret, style.caret, geometry.caret_opacity);
    }
    let _ = context.restore();
    let scroll_state = ScrollState {
        offset: geometry.scroll,
        content: geometry.content_height,
        viewport: geometry.viewport.height,
    };
    frame.scrollbar.paint(
        group,
        notes_scrollbar_viewport(style, width, height),
        &scroll_state,
    );
}

fn render_with_cache_corners(
    canvas: &Canvas,
    cache: &mut NoteLayoutCache,
    frame: &RenderFrame<'_>,
    style: &NotesStyle,
    width: f64,
    height: f64,
    square_corners: bool,
) -> NoteRenderGeometry {
    let fill_card = |canvas: &Canvas, rect: Rect| {
        if square_corners {
            canvas.fill_rect(rect, style.card);
        } else {
            canvas.fill_rounded_rect(rect, CornerRadii::uniform(style.panel_radius), style.card);
        }
    };
    if frame.restoring {
        let geometry = hidden_restoring_geometry(frame, style, width, height);
        fill_card(canvas, geometry.card);
        return geometry;
    }
    let (_, viewport) = viewport_rects(width, height, style.padding);
    let geometry = {
        let Some((model, layouts, cap)) =
            cache_parts(cache, frame, style, viewport.width, viewport.height)
        else {
            let geometry = empty_note_geometry(frame, style, width, height);
            fill_card(canvas, geometry.card);
            return geometry;
        };
        let mut ctx = NoteGeomCtx {
            canvas,
            layouts,
            layout_cap: cap,
            frame,
            style,
            wrap_width: viewport.width,
        };
        geometry_inner(&mut ctx, model, width, height)
    };
    let bounds = Rect::new(0.0, 0.0, width, height);
    let menu_layout = frame.context_menu.map(|state| state.layout(bounds, style));
    fill_card(canvas, geometry.card);
    if geometry.pad_opacity <= 0.0
        || geometry.viewport.width <= 0.0
        || geometry.viewport.height <= 0.0
    {
        paint_context_menu(canvas, menu_layout.as_ref(), frame, style, bounds);
        return geometry;
    }
    let mut draw_content = |group: &Canvas| {
        paint_note_content(NotePaintRequest {
            group,
            cache,
            frame,
            style,
            width,
            height,
            viewport,
            geometry: &geometry,
            square_corners,
        });
    };

    if geometry.pad_opacity >= 0.999 {
        draw_content(canvas);
    } else {
        canvas.paint_group(geometry.pad_opacity, draw_content);
    }
    paint_context_menu(canvas, menu_layout.as_ref(), frame, style, bounds);
    geometry
}

fn context_menu_cache_key(
    menu: &NoteContextMenuLayout,
    bounds: Rect,
    scale: (f64, f64),
    frame: &RenderFrame<'_>,
    style: &NotesStyle,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    frame.revision.unwrap_or(0).hash(&mut hasher);
    frame.scroll_offset.to_bits().hash(&mut hasher);
    style.card.r.to_bits().hash(&mut hasher);
    style.card.g.to_bits().hash(&mut hasher);
    style.card.b.to_bits().hash(&mut hasher);
    style.card.a.to_bits().hash(&mut hasher);
    tinshell_ui::frosted_popup_cache_key(menu.rect(), bounds, scale.0, scale.1, hasher.finish())
}

fn canvas_scale(canvas: &Canvas) -> (f64, f64) {
    canvas
        .context()
        .user_to_device_distance(1.0, 1.0)
        .map(|(sx, sy)| (sx.abs(), sy.abs()))
        .unwrap_or((1.0, 1.0))
}

fn paint_context_menu(
    canvas: &Canvas,
    menu: Option<&NoteContextMenuLayout>,
    frame: &RenderFrame<'_>,
    style: &NotesStyle,
    bounds: Rect,
) {
    let (Some(menu), Some(state)) = (menu, frame.context_menu) else {
        return;
    };
    let opacity = state.opacity(frame.now_ms);
    if opacity <= 0.0 {
        return;
    }
    let key = context_menu_cache_key(menu, bounds, canvas_scale(canvas), frame, style);
    if let Some(editor) = frame.editor {
        let mut cache = editor.context_menu_frost().borrow_mut();
        menu.paint(canvas, style, opacity, &mut cache, key);
    } else {
        let mut cache = None;
        menu.paint(canvas, style, opacity, &mut cache, key);
    }
}

/// Paint one note frame into `canvas` and return its geometry.
pub fn render_note(
    canvas: &Canvas,
    style: &NotesStyle,
    input: &NoteRenderInput,
    width: f64,
    height: f64,
) -> NoteRenderGeometry {
    let frame = RenderFrame::from_input(input);
    with_scratch_cache(|cache| render_with_cache(canvas, cache, &frame, style, width, height))
}

/// Render one note frame with square card corners when the window is the sole
/// tiled window in its workspace.
pub fn render_note_with_corners(
    canvas: &Canvas,
    style: &NotesStyle,
    input: &NoteRenderInput,
    width: f64,
    height: f64,
    square_corners: bool,
) -> NoteRenderGeometry {
    let frame = RenderFrame::from_input(input);
    with_scratch_cache(|cache| {
        render_with_cache_corners(canvas, cache, &frame, style, width, height, square_corners)
    })
}

/// Render one note frame into a Cairo surface.
pub fn render_note_surface(
    style: &NotesStyle,
    input: &NoteRenderInput,
    target: RenderTarget,
) -> Result<ImageSurface, UiError> {
    HeadlessSurface::render(target, |canvas| {
        render_note(canvas, style, input, target.width, target.height);
    })
}

/// Render the current state of a note editor into a Cairo surface.
pub fn render_editor_surface(
    editor: &NoteEditor,
    style: &NotesStyle,
    target: RenderTarget,
    now_ms: u64,
) -> Result<ImageSurface, UiError> {
    render_editor_surface_with_corners(editor, style, target, now_ms, false)
}

/// Render the current editor state with square card corners when the window is
/// the sole tiled window in its workspace.
/// Render the shared centred loading placeholder while a note loads.
pub fn render_loading_surface_with_corners(
    style: &NotesStyle,
    target: RenderTarget,
    frame: u8,
    square_corners: bool,
) -> Result<ImageSurface, UiError> {
    HeadlessSurface::render(target, |canvas| {
        if square_corners {
            canvas.fill_rect(Rect::new(0.0, 0.0, target.width, target.height), style.card);
        } else {
            canvas.fill_rounded_rect(
                Rect::new(0.0, 0.0, target.width, target.height),
                CornerRadii::uniform(style.panel_radius),
                style.card,
            );
        }
        let (_, viewport) = viewport_rects(target.width, target.height, style.padding);
        if viewport.width <= 0.0 || viewport.height <= 0.0 {
            return;
        }
        let size = tinshell_ui::loading::call_site_size(viewport);
        let dots = tinshell_ui::loading::layout(&style.font_family, size, viewport, frame);
        dots.paint(
            canvas,
            &style.font_family,
            size,
            style.text.with_alpha(0.45),
            style.text,
        );
    })
}

pub fn render_editor_surface_with_corners(
    editor: &NoteEditor,
    style: &NotesStyle,
    target: RenderTarget,
    now_ms: u64,
    square_corners: bool,
) -> Result<ImageSurface, UiError> {
    let frame = RenderFrame::from_editor(editor, now_ms);
    HeadlessSurface::render(target, |canvas| {
        let mut cache = editor.layout_cache().borrow_mut();
        render_with_cache_corners(
            canvas,
            &mut cache,
            &frame,
            style,
            target.width,
            target.height,
            square_corners,
        );
    })
}

/// Render one note frame and encode it as deterministic PNG bytes.
pub fn render_note_png(
    style: &NotesStyle,
    input: &NoteRenderInput,
    target: RenderTarget,
) -> Result<Vec<u8>, UiError> {
    HeadlessSurface::render_png(target, |canvas| {
        render_note(canvas, style, input, target.width, target.height);
    })
}

/// Render the current state of a note editor.
pub fn render_editor_png(
    editor: &NoteEditor,
    style: &NotesStyle,
    target: RenderTarget,
    now_ms: u64,
) -> Result<Vec<u8>, UiError> {
    let frame = RenderFrame::from_editor(editor, now_ms);
    HeadlessSurface::render_png(target, |canvas| {
        let mut cache = editor.layout_cache().borrow_mut();
        render_with_cache(
            canvas,
            &mut cache,
            &frame,
            style,
            target.width,
            target.height,
        );
    })
}

#[cfg(test)]
#[path = "render_tests.rs"]
mod tests;
