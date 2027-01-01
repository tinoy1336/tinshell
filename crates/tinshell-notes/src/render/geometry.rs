//! Geometry, caret/selection rects, hit testing and editor view helpers.

use super::*;

pub(crate) fn checkbox_rect_for_line(line: &LineMetric) -> Rect {
    let size = CHECKBOX_SIZE;
    let first_line_height = if line.first_line_height > 0.0 {
        line.first_line_height
    } else {
        line.height
    };
    Rect::new(
        line.spec.marker_x + CHECKBOX_X_INSET,
        line.top + ((first_line_height - size) / 2.0).max(0.0),
        size,
        size,
    )
}

/// Pointer hit result for a note viewport point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteHit {
    Caret(usize),
    Image {
        start: usize,
        end: usize,
    },
    Link {
        destination: String,
        caret: usize,
    },
    Checkbox {
        toggle_char: usize,
        checked: bool,
        caret: usize,
    },
}

/// Character-range edit used to patch the cached layout incrementally.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NoteEdit {
    pub start_char: usize,
    pub removed_chars: usize,
    pub inserted_chars: usize,
}

pub(crate) struct RenderFrame<'a> {
    pub(crate) text: &'a str,
    pub(crate) cursor: usize,
    pub(crate) selection: Option<(usize, usize)>,
    pub(crate) focused: bool,
    pub(crate) restoring: bool,
    pub(crate) pad_opacity: f64,
    pub(crate) scroll_offset: f64,
    pub(crate) scrollbar: Scrollbar,
    pub(crate) now_ms: u64,
    pub(crate) blink_origin_ms: u64,
    pub(crate) context_menu: Option<&'a crate::context_menu::NoteContextMenu>,
    pub(crate) note_path: Option<&'a Path>,
    pub(crate) revision: Option<u64>,
    pub(crate) edit: Option<NoteEdit>,
    pub(crate) editor: Option<&'a NoteEditor>,
}

impl<'a> RenderFrame<'a> {
    pub(crate) fn from_input(input: &'a NoteRenderInput) -> Self {
        Self {
            text: &input.text,
            cursor: input.cursor,
            selection: input.selection,
            focused: input.focused,
            restoring: input.restoring,
            pad_opacity: input.pad_opacity,
            scroll_offset: input.scroll_offset,
            scrollbar: {
                let mut scrollbar = Scrollbar::new(ScrollbarSpec::notes());
                if input.scroll_indicator_visible {
                    scrollbar.note_activity(input.now_ms as f64);
                }
                scrollbar
            },
            now_ms: input.now_ms,
            blink_origin_ms: input.blink_origin_ms,
            context_menu: input.context_menu.as_ref(),
            note_path: input.note_path.as_deref(),
            revision: None,
            edit: None,
            editor: None,
        }
    }

    pub(crate) fn from_editor(editor: &'a NoteEditor, now_ms: u64) -> Self {
        Self {
            text: editor.text(),
            cursor: editor.buffer().cursor(),
            selection: editor.buffer().selection(),
            focused: editor.is_focused(),
            restoring: editor.is_restoring(),
            pad_opacity: editor.pad_opacity(now_ms),
            scroll_offset: editor.scroll_offset(),
            scrollbar: editor.scrollbar().clone(),
            now_ms,
            blink_origin_ms: editor.blink_origin_ms(),
            context_menu: editor.context_menu(),
            note_path: Some(Path::new(editor.path())),
            revision: Some(editor.text_revision()),
            edit: editor.take_layout_edit(),
            editor: Some(editor),
        }
    }
}

pub(crate) struct NoteGeomCtx<'a, 'c, 'f> {
    pub(crate) canvas: &'a Canvas<'c>,
    pub(crate) layouts: &'a mut LayoutLru,
    pub(crate) layout_cap: usize,
    pub(crate) frame: &'a RenderFrame<'f>,
    pub(crate) style: &'a NotesStyle,
    pub(crate) wrap_width: f64,
}

impl NoteGeomCtx<'_, '_, '_> {
    fn ensure_layout(&mut self, model: &LayoutModel, index: usize) -> tinshell_ui::pango::Layout {
        ensure_layout(
            self.layouts,
            self.layout_cap,
            self.canvas,
            self.style,
            model,
            index,
        )
    }
}

/// Window-local pointer query for hit testing.
#[derive(Clone, Copy)]
pub(crate) struct HitTestQuery {
    pub(crate) width: f64,
    pub(crate) height: f64,
    pub(crate) scroll_offset: f64,
    pub(crate) x: f64,
    pub(crate) y: f64,
}

thread_local! {
    static SCRATCH_LAYOUT_CACHE: RefCell<NoteLayoutCache> =
        RefCell::new(NoteLayoutCache::default());
}

pub(crate) fn with_scratch_cache<R>(draw: impl FnOnce(&mut NoteLayoutCache) -> R) -> R {
    SCRATCH_LAYOUT_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        draw(&mut cache)
    })
}

pub(crate) fn viewport_rects(width: f64, height: f64, padding: f64) -> (Rect, Rect) {
    let pad = padding.max(0.0);
    let content_width = (width - 2.0 * pad).max(0.0);
    let content_height = (height - 2.0 * pad).max(0.0);
    let pad_rect = Rect::new(pad, pad, content_width, content_height);
    let viewport = Rect::new(pad, pad, content_width, content_height);
    (pad_rect, viewport)
}

/// Inner content radius stays concentric with the card radius at this padding.
pub(crate) fn content_clip_radius(style: &NotesStyle) -> f64 {
    (style.panel_radius - style.padding.max(0.0)).max(0.0)
}

/// Rectangular text viewport inside the card padding.
pub(crate) fn notes_viewport(style: &NotesStyle, width: f64, height: f64) -> Rect {
    viewport_rects(width, height, style.padding).1
}

/// Viewport handed to the shared notes scrollbar. The notes spec carries the
/// canonical 8 px inset/margin; translating the viewport centres the thin rail
/// in the right padding gutter so it never consumes text width.
pub(crate) fn notes_scrollbar_viewport(style: &NotesStyle, width: f64, height: f64) -> Rect {
    let pad = style.padding.max(0.0);
    let gutter_left = (width - pad).max(0.0);
    let slack = (pad - SCROLLBAR_THIN_WIDTH).max(0.0);
    let track_x = (gutter_left + slack / 2.0)
        .min((width - SCROLLBAR_THIN_WIDTH).max(0.0))
        .max(0.0);
    let min_x = pad - SCROLLBAR_RIGHT_INSET;
    let right = track_x + SCROLLBAR_RIGHT_INSET + SCROLLBAR_THIN_WIDTH;
    Rect::new(
        min_x,
        pad - SCROLLBAR_RIGHT_INSET,
        (right - min_x).max(0.0),
        (height - 2.0 * pad + 2.0 * SCROLLBAR_RIGHT_INSET).max(0.0),
    )
}

pub(crate) fn notes_scrollbar_track(style: &NotesStyle, width: f64, height: f64) -> Rect {
    let viewport = notes_scrollbar_viewport(style, width, height);
    let mut spec = ScrollbarSpec::notes();
    spec.visibility = ScrollbarVisibility::AlwaysVisible;
    spec.retractible = false;
    let bar = Scrollbar::new(spec);
    let state = ScrollState {
        offset: 0.0,
        content: 1.0,
        viewport: 1.0,
    };
    bar.layout(viewport, &state)
        .map(|layout| layout.track)
        .unwrap_or(Rect::new(
            viewport.x,
            viewport.y,
            SCROLLBAR_WIDTH,
            viewport.height,
        ))
}

/// Right-edge strip where the thin shared scrollbar reacts to pointer hover.
pub fn scrollbar_hit_rect(style: &NotesStyle, width: f64, height: f64) -> Rect {
    let viewport = notes_scrollbar_viewport(style, width, height);
    Scrollbar::new(ScrollbarSpec::notes()).hover_rect(viewport)
}

pub(crate) fn selection_rects_model(
    ctx: &mut NoteGeomCtx<'_, '_, '_>,
    model: &LayoutModel,
    selection: (usize, usize),
    visible: std::ops::Range<usize>,
) -> Vec<Rect> {
    let _ = (ctx.frame, ctx.style);
    let wrap_width = ctx.wrap_width;
    let (start_char, end_char) = selection;
    if start_char >= end_char {
        return Vec::new();
    }
    let scale = f64::from(tinshell_ui::pango::SCALE);
    let mut rects = Vec::new();
    for index in visible {
        let line = &model.lines[index];
        if end_char <= line.start_char || start_char > line.end_char {
            continue;
        }
        if let Some(image) = &line.image {
            if start_char < line.end_char && end_char > line.start_char {
                rects.push(Rect::new(
                    0.0,
                    line.top,
                    image.rect.width.max(0.0),
                    line.height.max(0.0),
                ));
            }
            continue;
        }
        let local_start_char = start_char.max(line.start_char) - line.start_char;
        let local_end_char = end_char.min(line.end_char) - line.start_char;
        if local_end_char <= local_start_char {
            continue;
        }
        let Some(display) = line.display.as_ref() else {
            continue;
        };
        let seg_start_disp = raw_to_display_local(line, local_start_char);
        let seg_end_disp = raw_to_display_local(line, local_end_char);
        let seg_start = display_char_to_byte(&display.text, seg_start_disp) as i32;
        let seg_end = display_char_to_byte(&display.text, seg_end_disp) as i32;
        if seg_end <= seg_start {
            continue;
        }
        let layout = ctx.ensure_layout(model, index);
        for layout_line in layout.lines().iter() {
            let line_start = layout_line.start_index();
            let line_length = layout_line.length();
            let line_end = line_start + line_length;
            if line_end <= seg_start || line_start >= seg_end {
                continue;
            }
            let part_start = seg_start.max(line_start);
            let part_end = seg_end.min(line_end);
            if part_end <= part_start {
                continue;
            }
            let start_pos = layout.index_to_pos(part_start);
            let last_pos = layout.index_to_pos(part_end - 1);
            let x_start = line.spec.indent + f64::from(start_pos.x()) / scale;
            let mut x_end = line.spec.indent + f64::from(last_pos.x() + last_pos.width()) / scale;
            if seg_end > line_end {
                x_end = x_end.max(wrap_width.max(x_start));
            }
            let y = line.top + f64::from(start_pos.y()) / scale;
            let height = f64::from(start_pos.height()) / scale;
            let width = (x_end - x_start).max(0.0);
            if width > 0.0 && height > 0.0 {
                rects.push(Rect::new(x_start, y, width, height));
            }
        }
    }
    rects
}

pub(crate) fn caret_rect_model(
    ctx: &mut NoteGeomCtx<'_, '_, '_>,
    model: &LayoutModel,
    cursor_char: usize,
    line_height: f64,
) -> Rect {
    let scale = f64::from(tinshell_ui::pango::SCALE);
    let index = model.line_for_char(cursor_char);
    let line = &model.lines[index];
    if let Some(image) = &line.image
        && cursor_char >= line.start_char
        && cursor_char <= line.end_char
    {
        let x = if cursor_char <= line.start_char {
            0.0
        } else {
            image.rect.width.max(0.0)
        };
        return Rect::new(x, image.rect.y, CARET_WIDTH, line_height);
    }
    let local_char = cursor_char
        .saturating_sub(line.start_char)
        .min(line.end_char - line.start_char);
    let display_char = raw_to_display_local(line, local_char);
    let Some(display) = line.display.as_ref() else {
        return Rect::new(line.spec.indent, line.top, CARET_WIDTH, line_height);
    };
    let local_byte = display_char_to_byte(&display.text, display_char);
    let layout = ctx.ensure_layout(model, index);
    let pos = layout.index_to_pos(local_byte as i32);
    let x = if local_char == 0 && line.spec.marker_hidden {
        0.0
    } else {
        line.spec.indent + f64::from(pos.x()) / scale
    };
    let y = line.top + f64::from(pos.y()) / scale;
    let height = f64::from(pos.height()) / scale;
    Rect::new(x, y, CARET_WIDTH, line_height.max(height))
}

pub(crate) fn metrics_with_model(
    ctx: &mut NoteGeomCtx<'_, '_, '_>,
    viewport: Rect,
    model: &LayoutModel,
) -> TextMetrics {
    let frame = ctx.frame;
    let natural_line_height = model.line_height;
    let caret_height = natural_line_height.ceil();
    let has_selection = frame.selection.is_some_and(|(start, end)| start < end);
    let selection = if frame.restoring || !has_selection {
        Vec::new()
    } else if let Some(selection) = frame.selection {
        let visible = model.visible_range(frame.scroll_offset, viewport.height, 2.0);
        selection_rects_model(ctx, model, selection, visible)
    } else {
        Vec::new()
    };
    let caret = (frame.focused && !frame.restoring && !has_selection)
        .then(|| caret_rect_model(ctx, model, frame.cursor, caret_height));
    TextMetrics {
        content_height: model.content_height,
        line_height: natural_line_height,
        line_count: model.line_count.max(1),
        caret,
        selection,
    }
}

pub(crate) fn geometry_inner(
    ctx: &mut NoteGeomCtx<'_, '_, '_>,
    model: &LayoutModel,
    width: f64,
    height: f64,
) -> NoteRenderGeometry {
    let frame = ctx.frame;
    let style = ctx.style;
    let (pad_rect, viewport) = viewport_rects(width, height, style.padding);
    let metrics = metrics_with_model(ctx, viewport, model);
    let max_scroll = (metrics.content_height - viewport.height).max(0.0);
    let scroll = frame.scroll_offset.clamp(0.0, max_scroll);
    let card = Rect::new(0.0, 0.0, width, height);
    let scrollbar_track = notes_scrollbar_track(style, width, height);
    let scroll_state = ScrollState {
        offset: scroll,
        content: metrics.content_height,
        viewport: viewport.height,
    };
    let scrollbar_visible = frame
        .scrollbar
        .layout(
            notes_scrollbar_viewport(style, width, height),
            &scroll_state,
        )
        .is_some();
    let transform = |rect: Rect| {
        Rect::new(
            viewport.x + rect.x,
            viewport.y - scroll + rect.y,
            rect.width,
            rect.height,
        )
    };
    let has_selection = frame.selection.is_some_and(|(start, end)| start < end);
    let caret_opacity = if !frame.focused || frame.restoring || has_selection {
        0.0
    } else {
        tinshell_draw::caret::blink_alpha(frame.now_ms, frame.blink_origin_ms)
    };
    let caret =
        (frame.focused && !frame.restoring && !has_selection && caret_opacity > 0.0).then(|| {
            transform(metrics.caret.unwrap_or(Rect::new(
                0.0,
                0.0,
                CARET_WIDTH,
                metrics.line_height,
            )))
        });
    let menu = if frame.restoring {
        None
    } else {
        frame.context_menu.map(|state| {
            state
                .layout(Rect::new(0.0, 0.0, width, height), style)
                .rect()
        })
    };
    let selection = if frame.restoring {
        Vec::new()
    } else {
        metrics.selection.into_iter().map(transform).collect()
    };
    let frost = (!frame.restoring).then_some(Frost {
        colour: style.card,
        radius: style.blur,
        ignore_alpha: 0.2,
    });
    let pad_opacity = if frame.restoring {
        0.0
    } else {
        frame.pad_opacity.clamp(0.0, 1.0)
    };
    NoteRenderGeometry {
        card,
        pad: pad_rect,
        viewport,
        scrollbar_track,
        scrollbar_visible,
        content_height: metrics.content_height,
        max_scroll,
        scroll,
        caret,
        selection,
        line_count: metrics.line_count,
        line_height: metrics.line_height,
        frost,
        pad_opacity,
        caret_opacity,
        menu,
    }
}

pub(crate) fn empty_note_geometry(
    frame: &RenderFrame<'_>,
    style: &NotesStyle,
    width: f64,
    height: f64,
) -> NoteRenderGeometry {
    let (pad_rect, viewport) = viewport_rects(width, height, style.padding);
    let card = Rect::new(0.0, 0.0, width, height);
    let scrollbar_track = notes_scrollbar_track(style, width, height);
    NoteRenderGeometry {
        card,
        pad: pad_rect,
        viewport,
        scrollbar_track,
        scrollbar_visible: false,
        content_height: viewport.height,
        max_scroll: 0.0,
        scroll: frame.scroll_offset.max(0.0),
        caret: None,
        selection: Vec::new(),
        line_count: 1,
        line_height: style.font_size,
        frost: None,
        pad_opacity: 0.0,
        caret_opacity: 0.0,
        menu: None,
    }
}

pub(crate) fn hidden_restoring_geometry(
    frame: &RenderFrame<'_>,
    style: &NotesStyle,
    width: f64,
    height: f64,
) -> NoteRenderGeometry {
    empty_note_geometry(frame, style, width, height)
}

pub(crate) fn geometry_with_cache(
    cache: &mut NoteLayoutCache,
    frame: &RenderFrame<'_>,
    style: &NotesStyle,
    width: f64,
    height: f64,
) -> NoteRenderGeometry {
    if frame.restoring {
        return hidden_restoring_geometry(frame, style, width, height);
    }
    let (_, viewport) = viewport_rects(width, height, style.padding);
    measure_canvas(|canvas| {
        let Some((model, layouts, cap)) =
            cache_parts(cache, frame, style, viewport.width, viewport.height)
        else {
            return empty_note_geometry(frame, style, width, height);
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
    })
}

pub(crate) fn clamp_scroll_offset_with_cache(
    cache: &mut NoteLayoutCache,
    frame: &RenderFrame<'_>,
    style: &NotesStyle,
    width: f64,
    height: f64,
    scroll_offset: f64,
) -> f64 {
    let (_, viewport) = viewport_rects(width, height, style.padding);
    let max_scroll = match cache_parts(cache, frame, style, viewport.width, viewport.height) {
        Some((model, _, _)) => (model.content_height - viewport.height).max(0.0),
        None => 0.0,
    };
    scroll_offset.clamp(0.0, max_scroll)
}

pub(crate) fn reveal_caret_offset_with_cache(
    cache: &mut NoteLayoutCache,
    frame: &RenderFrame<'_>,
    style: &NotesStyle,
    width: f64,
    height: f64,
    scroll_offset: f64,
) -> f64 {
    let (_, viewport) = viewport_rects(width, height, style.padding);
    measure_canvas(|canvas| {
        let Some((model, layouts, cap)) =
            cache_parts(cache, frame, style, viewport.width, viewport.height)
        else {
            return 0.0;
        };
        let line_height = model.line_height;
        let mut ctx = NoteGeomCtx {
            canvas,
            layouts,
            layout_cap: cap,
            frame,
            style,
            wrap_width: viewport.width,
        };
        let caret = caret_rect_model(&mut ctx, model, frame.cursor, line_height.ceil());
        let max_scroll = (model.content_height - viewport.height).max(0.0);
        let mut scroll = scroll_offset.clamp(0.0, max_scroll);
        if caret.y < scroll {
            scroll = caret.y;
        } else if caret.y + caret.height > scroll + viewport.height {
            scroll = caret.y + caret.height - viewport.height;
        }
        scroll.clamp(0.0, max_scroll)
    })
}

pub(crate) fn line_visual_count(line: &LineMetric) -> usize {
    if line.image.is_some() {
        1
    } else {
        line.wrapped_lines.max(1)
    }
}

pub(crate) fn visual_move_with_cache(
    cache: &mut NoteLayoutCache,
    frame: &RenderFrame<'_>,
    style: &NotesStyle,
    width: f64,
    height: f64,
    up: bool,
) -> Option<usize> {
    let (_, viewport) = viewport_rects(width, height, style.padding);
    measure_canvas(|canvas| {
        let (model, layouts, cap) =
            cache_parts(cache, frame, style, viewport.width, viewport.height)?;
        let mut ctx = NoteGeomCtx {
            canvas,
            layouts,
            layout_cap: cap,
            frame,
            style,
            wrap_width: viewport.width,
        };
        if model.lines.is_empty() {
            return None;
        }
        let line_index = model.line_for_char(frame.cursor);
        let line = &model.lines[line_index];
        let (current_visual, x) = current_visual_position(&mut ctx, model, line_index);
        let current_count = line_visual_count(line);
        let target = if up {
            if current_visual > 0 {
                (line_index, current_visual - 1)
            } else if line_index > 0 {
                let previous = line_index - 1;
                let last_visual = line_visual_count(&model.lines[previous]).saturating_sub(1);
                (previous, last_visual)
            } else {
                return Some(line.start_char);
            }
        } else if current_visual + 1 < current_count {
            (line_index, current_visual + 1)
        } else if line_index + 1 < model.lines.len() {
            (line_index + 1, 0)
        } else {
            return Some(line.end_char);
        };
        visual_target_char(&mut ctx, model, target, x)
    })
}

fn current_visual_position(
    ctx: &mut NoteGeomCtx<'_, '_, '_>,
    model: &LayoutModel,
    line_index: usize,
) -> (usize, f64) {
    let frame = ctx.frame;
    let line = &model.lines[line_index];
    if line.image.is_some() {
        return (0, 0.0);
    }
    let scale = f64::from(tinshell_ui::pango::SCALE);
    let local_char = frame
        .cursor
        .saturating_sub(line.start_char)
        .min(line.end_char - line.start_char);
    if local_char == 0 && line.spec.marker_hidden {
        return (0, 0.0);
    }
    let display_char = raw_to_display_local(line, local_char);
    let Some(display) = line.display.as_ref() else {
        return (0, line.spec.indent * scale);
    };
    let local_byte = display_char_to_byte(&display.text, display_char);
    let layout = ctx.ensure_layout(model, line_index);
    let mut visual = 0usize;
    for (index, layout_line) in layout.lines().iter().enumerate() {
        if layout_line.start_index().max(0) as usize <= local_byte {
            visual = index;
        }
    }
    let pos = layout.index_to_pos(local_byte as i32);
    (visual, line.spec.indent * scale + f64::from(pos.x()))
}

fn visual_target_char(
    ctx: &mut NoteGeomCtx<'_, '_, '_>,
    model: &LayoutModel,
    target: (usize, usize),
    x: f64,
) -> Option<usize> {
    let scale = f64::from(tinshell_ui::pango::SCALE);
    let (target_line_index, target_visual) = target;
    let target_line = &model.lines[target_line_index];
    if let Some(image) = &target_line.image {
        return Some(image_start_char(target_line, image));
    }
    if target_line.spec.marker_hidden && x < target_line.spec.indent * scale {
        return Some(target_line.start_char);
    }
    let Some(target_display) = target_line.display.as_ref() else {
        return Some(target_line.start_char);
    };
    let target_layout = ctx.ensure_layout(model, target_line_index);
    let target_lines = target_layout.lines();
    let (target_start, target_len) = match target_lines
        .get(target_visual)
        .or_else(|| target_lines.iter().last())
    {
        Some(visual_line) => (
            visual_line.start_index().max(0) as usize,
            visual_line.length().max(0) as usize,
        ),
        None => (0usize, 0usize),
    };
    let target_pos = target_layout.index_to_pos(target_start as i32);
    let target_y = target_pos.y() + target_pos.height() / 2;
    let target_x = (x - target_line.spec.indent * scale).max(0.0);
    let (_inside, index, trailing) = target_layout.xy_to_index(target_x.round() as i32, target_y);
    let mut display_char = display_byte_to_char(&target_display.text, index.max(0) as usize);
    if trailing != 0 {
        display_char = (display_char + 1).min(target_display.display_char_len());
    }
    let local = display_to_raw_local(target_line, display_char);
    let target_start_char = display_to_raw_local(
        target_line,
        display_byte_to_char(&target_display.text, target_start),
    );
    let target_end_char = display_to_raw_local(
        target_line,
        display_byte_to_char(
            &target_display.text,
            target_start.saturating_add(target_len),
        ),
    );
    let local_char = local.clamp(target_start_char, target_end_char.max(target_start_char));
    let max_local = target_line.end_char.saturating_sub(target_line.start_char);
    Some(target_line.start_char + local_char.min(max_local))
}

pub(crate) fn image_start_char(line: &LineMetric, _image: &ImageLine) -> usize {
    line.start_char
}

pub(crate) fn hit_test_with_cache(
    cache: &mut NoteLayoutCache,
    frame: &RenderFrame<'_>,
    style: &NotesStyle,
    query: HitTestQuery,
) -> Option<NoteHit> {
    let HitTestQuery {
        width,
        height,
        scroll_offset,
        x,
        y,
    } = query;
    let (_, viewport) = viewport_rects(width, height, style.padding);
    measure_canvas(|canvas| {
        let (model, layouts, cap) =
            cache_parts(cache, frame, style, viewport.width, viewport.height)?;
        let mut ctx = NoteGeomCtx {
            canvas,
            layouts,
            layout_cap: cap,
            frame,
            style,
            wrap_width: viewport.width,
        };
        if model.lines.is_empty() {
            return None;
        }
        let max_scroll = (model.content_height - viewport.height).max(0.0);
        let scroll = scroll_offset.clamp(0.0, max_scroll);
        let local_x = (x - viewport.x).max(0.0);
        let local_y = y - viewport.y + scroll;
        let index = model
            .lines
            .partition_point(|line| line.top + line.height <= local_y)
            .min(model.lines.len() - 1);
        let line = &model.lines[index];
        if let Some(_image) = &line.image {
            return Some(NoteHit::Image {
                start: line.start_char,
                end: line.end_char,
            });
        }
        let Some(display) = line.display.as_ref() else {
            return Some(NoteHit::Caret(line.start_char));
        };
        if let Some(info) = display.checkbox {
            let rect = checkbox_rect_for_line(line);
            if local_x >= rect.x
                && local_x <= rect.right()
                && local_y >= rect.y
                && local_y <= rect.bottom()
            {
                return Some(NoteHit::Checkbox {
                    toggle_char: line.start_char + info.toggle_char,
                    checked: info.checked,
                    caret: line.start_char,
                });
            }
        }
        let scale = f64::from(tinshell_ui::pango::SCALE);
        let rel_y = ((local_y - line.top).max(0.0) * scale) as i32;
        let rel_x = (((local_x - line.spec.indent).max(0.0)) * scale) as i32;
        let layout = ctx.ensure_layout(model, index);
        let (_inside, hit_index, trailing) = layout.xy_to_index(rel_x, rel_y);
        let mut hit_display_char = display_byte_to_char(&display.text, hit_index.max(0) as usize);
        if trailing != 0 {
            hit_display_char = (hit_display_char + 1).min(display.display_char_len());
        }
        let hit_caret = line.start_char + display_to_raw_local(line, hit_display_char);
        for link in &display.links {
            let seg_start = display_char_to_byte(&display.text, link.disp_start) as i32;
            let seg_end = display_char_to_byte(&display.text, link.disp_end) as i32;
            if seg_end <= seg_start {
                continue;
            }
            for layout_line in layout.lines().iter() {
                let line_start = layout_line.start_index();
                let line_end = line_start + layout_line.length();
                if line_end <= seg_start || line_start >= seg_end {
                    continue;
                }
                let part_start = seg_start.max(line_start);
                let part_end = seg_end.min(line_end);
                if part_end <= part_start {
                    continue;
                }
                let start_pos = layout.index_to_pos(part_start);
                let last_pos = layout.index_to_pos(part_end - 1);
                let x_start = line.spec.indent + f64::from(start_pos.x()) / scale;
                let x_end = line.spec.indent + f64::from(last_pos.x() + last_pos.width()) / scale;
                let y_start = line.top + f64::from(start_pos.y()) / scale;
                let y_end = y_start + f64::from(start_pos.height()) / scale;
                if local_x >= x_start && local_x <= x_end && local_y >= y_start && local_y <= y_end
                {
                    return Some(NoteHit::Link {
                        destination: link.destination.clone(),
                        caret: hit_caret,
                    });
                }
            }
        }
        Some(NoteHit::Caret(hit_caret))
    })
}

/// Clamp a scroll offset to the current wrapped content bounds.
pub fn clamp_scroll_offset(
    style: &NotesStyle,
    text: &str,
    width: f64,
    height: f64,
    scroll_offset: f64,
) -> f64 {
    clamp_scroll_offset_in(style, text, None, width, height, scroll_offset)
}

pub(crate) fn clamp_scroll_offset_in(
    style: &NotesStyle,
    text: &str,
    note_path: Option<&Path>,
    width: f64,
    height: f64,
    scroll_offset: f64,
) -> f64 {
    let frame = RenderFrame {
        text,
        cursor: 0,
        selection: None,
        focused: false,
        restoring: false,
        pad_opacity: 1.0,
        scroll_offset,
        scrollbar: Scrollbar::new(ScrollbarSpec::notes()),
        now_ms: 0,
        blink_origin_ms: 0,
        context_menu: None,
        note_path,
        revision: None,
        edit: None,
        editor: None,
    };
    with_scratch_cache(|cache| {
        clamp_scroll_offset_with_cache(cache, &frame, style, width, height, scroll_offset)
    })
}

/// Scroll offset that keeps the caret inside the viewport.
pub fn reveal_caret_offset(
    style: &NotesStyle,
    text: &str,
    cursor: usize,
    width: f64,
    height: f64,
    scroll_offset: f64,
) -> f64 {
    reveal_caret_offset_in(style, text, None, cursor, width, height, scroll_offset)
}

pub(crate) fn reveal_caret_offset_in(
    style: &NotesStyle,
    text: &str,
    note_path: Option<&Path>,
    cursor: usize,
    width: f64,
    height: f64,
    scroll_offset: f64,
) -> f64 {
    let frame = RenderFrame {
        text,
        cursor,
        selection: None,
        focused: true,
        restoring: false,
        pad_opacity: 1.0,
        scroll_offset,
        scrollbar: Scrollbar::new(ScrollbarSpec::notes()),
        now_ms: 0,
        blink_origin_ms: 0,
        context_menu: None,
        note_path,
        revision: None,
        edit: None,
        editor: None,
    };
    with_scratch_cache(|cache| {
        reveal_caret_offset_with_cache(cache, &frame, style, width, height, scroll_offset)
    })
}

/// Move the caret one visual line up or down, preserving its horizontal
/// offset where the target line reaches it.
pub fn visual_caret_move(
    style: &NotesStyle,
    text: &str,
    cursor: usize,
    width: f64,
    height: f64,
    up: bool,
) -> Option<usize> {
    visual_caret_move_in(style, text, None, cursor, width, height, up)
}

pub(crate) fn visual_caret_move_in(
    style: &NotesStyle,
    text: &str,
    note_path: Option<&Path>,
    cursor: usize,
    width: f64,
    height: f64,
    up: bool,
) -> Option<usize> {
    let frame = RenderFrame {
        text,
        cursor,
        selection: None,
        focused: true,
        restoring: false,
        pad_opacity: 1.0,
        scroll_offset: 0.0,
        scrollbar: Scrollbar::new(ScrollbarSpec::notes()),
        now_ms: 0,
        blink_origin_ms: 0,
        context_menu: None,
        note_path,
        revision: None,
        edit: None,
        editor: None,
    };
    with_scratch_cache(|cache| visual_move_with_cache(cache, &frame, style, width, height, up))
}

/// Map one window-local pointer point to a buffer character index.
pub fn caret_index_for_point(
    style: &NotesStyle,
    text: &str,
    width: f64,
    height: f64,
    scroll_offset: f64,
    x: f64,
    y: f64,
) -> Option<usize> {
    let frame = RenderFrame {
        text,
        cursor: 0,
        selection: None,
        focused: false,
        restoring: false,
        pad_opacity: 1.0,
        scroll_offset,
        scrollbar: Scrollbar::new(ScrollbarSpec::notes()),
        now_ms: 0,
        blink_origin_ms: 0,
        context_menu: None,
        note_path: None,
        revision: None,
        edit: None,
        editor: None,
    };
    with_scratch_cache(|cache| {
        let query = HitTestQuery {
            width,
            height,
            scroll_offset,
            x,
            y,
        };
        match hit_test_with_cache(cache, &frame, style, query) {
            Some(NoteHit::Caret(index)) => Some(index),
            _ => None,
        }
    })
}

/// Hit-test a window-local pointer point, returning an image block selection
/// or a text caret index.
#[cfg(test)]
pub(crate) fn hit_test_point_in(
    style: &NotesStyle,
    text: &str,
    note_path: Option<&Path>,
    query: HitTestQuery,
) -> Option<NoteHit> {
    let HitTestQuery { scroll_offset, .. } = query;
    let frame = RenderFrame {
        text,
        cursor: 0,
        selection: None,
        focused: false,
        restoring: false,
        pad_opacity: 1.0,
        scroll_offset,
        scrollbar: Scrollbar::new(ScrollbarSpec::notes()),
        now_ms: 0,
        blink_origin_ms: 0,
        context_menu: None,
        note_path,
        revision: None,
        edit: None,
        editor: None,
    };
    with_scratch_cache(|cache| hit_test_with_cache(cache, &frame, style, query))
}

/// Compute geometry and text metrics without drawing.
pub fn note_geometry(
    style: &NotesStyle,
    input: &NoteRenderInput,
    width: f64,
    height: f64,
) -> NoteRenderGeometry {
    let frame = RenderFrame::from_input(input);
    with_scratch_cache(|cache| geometry_with_cache(cache, &frame, style, width, height))
}

/// Compute note geometry through the editor's cached layout.
pub(crate) fn editor_note_geometry(
    editor: &NoteEditor,
    style: &NotesStyle,
    width: f64,
    height: f64,
    now_ms: u64,
) -> NoteRenderGeometry {
    let frame = RenderFrame::from_editor(editor, now_ms);
    let mut cache = editor.layout_cache().borrow_mut();
    geometry_with_cache(&mut cache, &frame, style, width, height)
}

/// Content height and viewport height for scroll clamping without caret work.
pub(crate) fn editor_scroll_extent(
    editor: &NoteEditor,
    style: &NotesStyle,
    width: f64,
    height: f64,
) -> (f64, f64) {
    let frame = RenderFrame::from_editor(editor, 0);
    let (_, viewport) = viewport_rects(width, height, style.padding);
    let mut cache = editor.layout_cache().borrow_mut();
    let content_height = cache_parts(&mut cache, &frame, style, viewport.width, viewport.height)
        .map(|(model, _, _)| model.content_height)
        .unwrap_or(viewport.height);
    (content_height, viewport.height)
}

pub(crate) fn editor_clamp_scroll(
    editor: &NoteEditor,
    style: &NotesStyle,
    width: f64,
    height: f64,
    scroll_offset: f64,
) -> f64 {
    let frame = RenderFrame::from_editor(editor, 0);
    let mut cache = editor.layout_cache().borrow_mut();
    clamp_scroll_offset_with_cache(&mut cache, &frame, style, width, height, scroll_offset)
}

pub(crate) fn editor_reveal_caret(
    editor: &NoteEditor,
    style: &NotesStyle,
    width: f64,
    height: f64,
    scroll_offset: f64,
) -> f64 {
    let frame = RenderFrame::from_editor(editor, 0);
    let mut cache = editor.layout_cache().borrow_mut();
    reveal_caret_offset_with_cache(&mut cache, &frame, style, width, height, scroll_offset)
}

pub(crate) fn editor_visual_caret_move(
    editor: &NoteEditor,
    style: &NotesStyle,
    width: f64,
    height: f64,
    up: bool,
) -> Option<usize> {
    let frame = RenderFrame::from_editor(editor, 0);
    let mut cache = editor.layout_cache().borrow_mut();
    visual_move_with_cache(&mut cache, &frame, style, width, height, up)
}

/// True unless the current revision's cached model proves no image lines.
pub(crate) fn editor_visible_animated_paths(
    editor: &NoteEditor,
    style: &NotesStyle,
    width: f64,
    height: f64,
) -> Option<Vec<PathBuf>> {
    let (_, viewport) = viewport_rects(width, height, style.padding);
    let cache = editor.layout_cache().borrow();
    let key = cache.key.as_ref()?;
    if key.revision != Some(editor.text_revision())
        || key.wrap_bits != viewport.width.max(1.0).to_bits()
        || &key.style != style
    {
        return None;
    }
    let model = cache.model.as_ref()?;
    let max_scroll = (model.content_height - viewport.height).max(0.0);
    let scroll = editor.scroll_offset().clamp(0.0, max_scroll);
    let visible = model.visible_range(scroll, viewport.height, 0.0);
    let mut paths = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for line in &model.lines[visible] {
        if let Some(image) = &line.image
            && image.animated
            && seen.insert(image.path.as_path())
        {
            paths.push(image.path.clone());
        }
    }
    Some(paths)
}

pub(crate) fn editor_may_have_images(editor: &NoteEditor) -> bool {
    let cache = editor.layout_cache().borrow();
    match cache.key.as_ref() {
        Some(key) if key.revision == Some(editor.text_revision()) => cache
            .model
            .as_ref()
            .is_some_and(|model| model.lines.iter().any(|line| line.image.is_some())),
        _ => true,
    }
}

pub(crate) fn editor_hit_test(
    editor: &NoteEditor,
    style: &NotesStyle,
    width: f64,
    height: f64,
    scroll_offset: f64,
    x: f64,
    y: f64,
) -> Option<NoteHit> {
    let frame = RenderFrame::from_editor(editor, 0);
    let mut cache = editor.layout_cache().borrow_mut();
    hit_test_with_cache(
        &mut cache,
        &frame,
        style,
        HitTestQuery {
            width,
            height,
            scroll_offset,
            x,
            y,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn malformed_lines(count: usize) -> Vec<LineMetric> {
        (0..count)
            .map(|index| LineMetric {
                start_byte: index * 4,
                end_byte: (index + 1) * 4,
                start_char: index * 4,
                end_char: (index + 1) * 4,
                top: index as f64 * 18.0,
                height: 18.0,
                first_line_height: 18.0,
                render_raw_len: 4,
                wrapped_lines: 1,
                image: None,
                parsed: None,
                reveal: LineReveal::default(),
                display: None,
                spec: LineSpec::default(),
                layout_hash: 0,
                context_after: BlockContext::default(),
            })
            .collect()
    }

    fn malformed_model(count: usize) -> LayoutModel {
        let lines = malformed_lines(count);
        let content_height = lines
            .last()
            .map(|line| line.top + line.height)
            .unwrap_or(18.0);
        LayoutModel {
            lines,
            content_height,
            line_count: count.max(1),
            line_height: 18.0,
            view_cursor: 0,
            view_selection: None,
        }
    }

    fn frame_for<'a>(text: &'a str) -> RenderFrame<'a> {
        RenderFrame {
            text,
            cursor: 0,
            selection: None,
            focused: true,
            restoring: false,
            pad_opacity: 1.0,
            scroll_offset: 0.0,
            scrollbar: Scrollbar::new(ScrollbarSpec::notes()),
            now_ms: 0,
            blink_origin_ms: 0,
            context_menu: None,
            note_path: None,
            revision: None,
            edit: None,
            editor: None,
        }
    }

    fn malformed_cache(
        frame: &RenderFrame<'_>,
        style: &NotesStyle,
        wrap_width: f64,
        lines: usize,
    ) -> NoteLayoutCache {
        let mut model = malformed_model(lines);
        model.view_cursor = frame.cursor;
        model.view_selection = frame.selection;
        NoteLayoutCache {
            key: Some(LayoutKey {
                revision: frame.revision,
                content_len: frame.text.len(),
                content_hash: fnv1a_str(frame.text),
                wrap_bits: wrap_width.to_bits(),
                style: style.clone(),
                note_path: frame.note_path.map(Path::to_path_buf),
            }),
            model: Some(model),
            ..NoteLayoutCache::default()
        }
    }

    fn cache_without_model(
        frame: &RenderFrame<'_>,
        style: &NotesStyle,
        wrap_width: f64,
    ) -> NoteLayoutCache {
        NoteLayoutCache {
            key: Some(LayoutKey {
                revision: frame.revision,
                content_len: frame.text.len(),
                content_hash: fnv1a_str(frame.text),
                wrap_bits: wrap_width.to_bits(),
                style: style.clone(),
                note_path: frame.note_path.map(Path::to_path_buf),
            }),
            model: None,
            ..NoteLayoutCache::default()
        }
    }

    #[test]
    fn missing_layout_model_uses_empty_fallbacks_without_panicking() {
        let style = NotesStyle::default();
        let (_, viewport) = viewport_rects(250.0, 250.0, style.padding);
        let frame = frame_for("line");
        let mut cache = cache_without_model(&frame, &style, viewport.width);
        assert!(cache_parts(&mut cache, &frame, &style, viewport.width, viewport.height).is_none());
        let geometry = geometry_with_cache(&mut cache, &frame, &style, 250.0, 250.0);
        assert_eq!(geometry.content_height, viewport.height);
        assert_eq!(geometry.pad_opacity, 0.0);
        assert!(geometry.caret.is_none());
        assert!(geometry.selection.is_empty());
        assert_eq!(
            clamp_scroll_offset_with_cache(&mut cache, &frame, &style, 250.0, 250.0, 80.0),
            0.0
        );
        assert_eq!(
            reveal_caret_offset_with_cache(&mut cache, &frame, &style, 250.0, 250.0, 80.0),
            0.0
        );
        assert_eq!(
            visual_move_with_cache(&mut cache, &frame, &style, 250.0, 250.0, false),
            None
        );
        let hit = hit_test_with_cache(
            &mut cache,
            &frame,
            &style,
            HitTestQuery {
                width: 250.0,
                height: 250.0,
                scroll_offset: 0.0,
                x: 20.0,
                y: 10.0,
            },
        );
        assert_eq!(hit, None);
        let target = RenderTarget::new(250.0, 250.0, 1.0);
        let rendered = HeadlessSurface::render(target, |canvas| {
            let _ = render_with_cache(canvas, &mut cache, &frame, &style, 250.0, 250.0);
        });
        assert!(rendered.is_ok());
    }

    #[test]
    fn malformed_line_model_render_uses_empty_layout_fallback() {
        let style = NotesStyle::default();
        let (_, viewport) = viewport_rects(250.0, 250.0, style.padding);
        let frame = frame_for("line");
        let mut cache = malformed_cache(&frame, &style, viewport.width, 1);
        let target = RenderTarget::new(250.0, 250.0, 1.0);
        let rendered = HeadlessSurface::render(target, |canvas| {
            let _ = render_with_cache(canvas, &mut cache, &frame, &style, 250.0, 250.0);
        });
        assert!(rendered.is_ok());
    }

    #[test]
    fn malformed_line_model_renders_fallback_geometry_without_panicking() {
        let style = NotesStyle::default();
        let (_, viewport) = viewport_rects(250.0, 250.0, style.padding);
        let mut frame = frame_for("line");
        frame.selection = Some((0, 2));
        let mut cache = malformed_cache(&frame, &style, viewport.width, 1);
        let geometry = geometry_with_cache(&mut cache, &frame, &style, 250.0, 250.0);
        assert!(geometry.selection.is_empty());
        assert!(geometry.caret.is_none());
        assert_eq!(geometry.content_height, 18.0);

        frame.selection = None;
        let mut cache = malformed_cache(&frame, &style, viewport.width, 1);
        let geometry = geometry_with_cache(&mut cache, &frame, &style, 250.0, 250.0);
        let caret = geometry.caret.expect("fallback caret");
        assert_eq!(caret.width, CARET_WIDTH);
        assert_eq!(caret.height, 18.0);
        let scroll = reveal_caret_offset_with_cache(&mut cache, &frame, &style, 250.0, 250.0, 0.0);
        assert_eq!(scroll, 0.0);
    }

    #[test]
    fn malformed_line_model_hit_test_and_visual_move_use_fallbacks() {
        let style = NotesStyle::default();
        let (_, viewport) = viewport_rects(250.0, 250.0, style.padding);
        let frame = frame_for("line\nline");
        let mut cache = malformed_cache(&frame, &style, viewport.width, 2);
        let hit = hit_test_with_cache(
            &mut cache,
            &frame,
            &style,
            HitTestQuery {
                width: 250.0,
                height: 250.0,
                scroll_offset: 0.0,
                x: 20.0,
                y: 10.0,
            },
        );
        assert_eq!(hit, Some(NoteHit::Caret(0)));
        let moved = visual_move_with_cache(&mut cache, &frame, &style, 250.0, 250.0, false);
        assert_eq!(moved, Some(4));
    }
}
