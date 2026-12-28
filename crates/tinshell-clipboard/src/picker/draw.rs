//! Cairo painting for the clipboard picker frame.
use super::*;

fn unscale(rect: Rect, sx: f64, sy: f64) -> Rect {
    Rect::new(rect.x / sx, rect.y / sy, rect.width / sx, rect.height / sy)
}

struct TextDrawSpec<'a, 'b> {
    canvas: &'a Canvas<'b>,
    text: &'a str,
    size: f64,
    colour: Paint,
    family: &'a str,
    width: Option<f64>,
    ellipsize: bool,
    x: f64,
    y: f64,
}

fn draw_text_layout(spec: TextDrawSpec<'_, '_>) -> LayoutMetrics {
    let TextDrawSpec {
        canvas,
        text,
        size,
        colour,
        family,
        width,
        ellipsize,
        x,
        y,
    } = spec;
    let mut style = TextStyle::new(size, colour);
    style.family = family.to_string();
    if ellipsize || width.is_some() {
        style.wrap_width = width;
        style.ellipsize = ellipsize;
    }
    let layout = canvas.pango_layout_logical(text, &style);
    let metrics = canvas.layout_metrics(&layout);
    canvas.draw_layout(x, y, &layout);
    metrics
}

fn measure_layout(
    canvas: &Canvas,
    text: &str,
    size: f64,
    colour: Paint,
    family: &str,
    width: Option<f64>,
    ellipsize: bool,
) -> LayoutMetrics {
    cached_metrics(
        TextMetricSpec {
            text,
            family,
            size,
            width,
            ellipsize,
        },
        || {
            let mut style = TextStyle::new(size, colour);
            style.family = family.to_string();
            if ellipsize || width.is_some() {
                style.wrap_width = width;
                style.ellipsize = ellipsize;
            }
            let layout = canvas.pango_layout_logical(text, &style);
            canvas.layout_metrics(&layout)
        },
    )
}

fn build_text_layout(
    canvas: &Canvas,
    text: &str,
    size: f64,
    colour: Paint,
    family: &str,
    width: Option<f64>,
    ellipsize: bool,
) -> Layout {
    let mut style = TextStyle::new(size, colour);
    style.family = family.to_string();
    if ellipsize || width.is_some() {
        style.wrap_width = width;
        style.ellipsize = ellipsize;
    }
    canvas.pango_layout_logical(text, &style)
}

fn draw_centered_glyph(
    canvas: &Canvas,
    rect: Rect,
    glyph: &str,
    style: &ClipboardStyle,
    size: f64,
    colour: Paint,
    ink_shift: f64,
) {
    let layout = build_text_layout(canvas, glyph, size, colour, &style.font_family, None, false);
    let metrics = canvas.layout_metrics(&layout);
    let effective_width = (rect.width - ink_shift * 2.0).max(0.0);
    let x = rect.x + ((effective_width - metrics.logical_width.round()) / 2.0).floor();
    let y = rect.y + ((rect.height - metrics.logical_height.round()) / 2.0).floor();
    canvas.draw_layout(x, y, &layout);
}

fn draw_label_at(
    canvas: &Canvas,
    rect: Rect,
    text: &str,
    style: &ClipboardStyle,
    size: f64,
    colour: Paint,
    ellipsize: bool,
) {
    let layout = build_text_layout(
        canvas,
        text,
        size,
        colour,
        &style.font_family,
        Some(rect.width),
        ellipsize,
    );
    let metrics = canvas.layout_metrics(&layout);
    let x = rect.x;
    let y = rect.y + ((rect.height - metrics.logical_height.round()) / 2.0).floor();
    canvas.draw_layout(x, y, &layout);
}

fn draw_thumbnail(canvas: &Canvas, rect: Rect, surface: &cairo::ImageSurface, radius: f64) {
    if rect.width <= 0.0 || rect.height <= 0.0 || surface.width() <= 0 || surface.height() <= 0 {
        return;
    }
    let cr = canvas.context();
    let _ = cr.save();
    canvas.rounded_rect_path(rect, CornerRadii::uniform(radius));
    cr.clip();
    let scale_x = rect.width / f64::from(surface.width());
    let scale_y = rect.height / f64::from(surface.height());
    let scale = scale_x.min(scale_y);
    let width = f64::from(surface.width()) * scale;
    let height = f64::from(surface.height()) * scale;
    let x = rect.x + (rect.width - width) / 2.0;
    let y = rect.y + (rect.height - height) / 2.0;
    cr.translate(x, y);
    cr.scale(scale, scale);
    cr.rectangle(
        0.0,
        0.0,
        f64::from(surface.width()),
        f64::from(surface.height()),
    );
    cr.clip();
    let pattern = cairo::SurfacePattern::create(surface);
    pattern.set_extend(cairo::Extend::Pad);
    let _ = cr.set_source(&pattern);
    let _ = cr.paint();
    let _ = cr.restore();
}

fn fill_gtk_rounded_rect(canvas: &Canvas, rect: Rect, radii: CornerRadii, colour: Paint) {
    canvas.fill_rounded_rect_masked(rect, radii, colour);
}

/// Paint the card backdrop and search entry field.
fn draw_picker_entry(canvas: &Canvas, state: &PickerRenderState<'_>, layout: &PickerLayout) {
    let style = state.style;
    let sx = layout.scale_x;
    let sy = layout.scale_y;

    let card_natural = Rect::new(0.0, 0.0, layout.card.width / sx, layout.card.height / sy);
    fill_gtk_rounded_rect(
        canvas,
        card_natural,
        CornerRadii::uniform(style.radius),
        style.card,
    );

    let entry_natural = unscale(layout.entry_rect, sx, sy);
    fill_gtk_rounded_rect(
        canvas,
        entry_natural,
        CornerRadii::uniform(style.row_radius),
        style.hover_bg,
    );
    draw_picker_entry_field(canvas, state, style, entry_natural);
}

struct RowControlsSpec<'a, 'b> {
    canvas: &'a Canvas<'b>,
    state: &'a PickerRenderState<'a>,
    index: usize,
    row_layout: &'a PickerRowLayout,
    sx: f64,
    sy: f64,
    selected: bool,
    preview_dx: f64,
}

fn draw_row_controls(spec: RowControlsSpec<'_, '_>) {
    let RowControlsSpec {
        canvas,
        state,
        index,
        row_layout,
        sx,
        sy,
        selected,
        preview_dx,
    } = spec;
    let style = state.style;
    let control_colour = |control: RowControl| {
        if state.hovered_control == Some((index, control))
            || state.focused_control == Some((index, control))
        {
            style.ink
        } else {
            style.muted
        }
    };
    let delete_natural = unscale(row_layout.delete_rect, sx, sy);
    draw_centered_glyph(
        canvas,
        delete_natural,
        DELETE_GLYPH,
        style,
        CONTROL_FONT_SIZE,
        control_colour(RowControl::Delete),
        0.0,
    );
    if let Some(annotate) = row_layout.annotate_rect {
        let annotate_natural = unscale(annotate, sx, sy);
        draw_centered_glyph(
            canvas,
            annotate_natural,
            PAINTBRUSH_GLYPH,
            style,
            CONTROL_FONT_SIZE,
            control_colour(RowControl::Annotate),
            0.0,
        );
    }
    if let Some(preview) = row_layout.preview_rect {
        let preview_natural = unscale(preview, sx, sy);
        draw_centered_glyph(
            canvas,
            preview_natural,
            PREVIEW_GLYPH,
            style,
            CONTROL_FONT_SIZE,
            control_colour(RowControl::Preview),
            preview_dx,
        );
    }
    if let Some(pin) = row_layout.pin_rect {
        let pin_natural = unscale(pin, sx, sy);
        let colour = if selected {
            style.ink_emphasis
        } else {
            style.pin_badge
        };
        draw_centered_glyph(
            canvas,
            pin_natural,
            PIN_GLYPH,
            style,
            PIN_FONT_SIZE,
            colour,
            0.0,
        );
    }
}

fn draw_picker_entry_field(
    canvas: &Canvas,
    state: &PickerRenderState<'_>,
    style: &crate::style::ClipboardStyle,
    entry_natural: Rect,
) {
    let icon_box = Rect::new(
        entry_natural.x + ROW_PADDING_H,
        entry_natural.y + ROW_PADDING_V,
        9.0,
        22.0,
    );
    let icon_metrics = measure_layout(
        canvas,
        PIN_GLYPH,
        ENTRY_ICON_SIZE,
        style.accent,
        &style.font_family,
        None,
        false,
    );
    let _ = draw_text_layout(TextDrawSpec {
        canvas,
        text: PIN_GLYPH,
        size: ENTRY_ICON_SIZE,
        colour: style.accent,
        family: &style.font_family,
        width: None,
        ellipsize: false,
        x: icon_box.x,
        y: icon_box.y + ((icon_box.height - icon_metrics.logical_height.round()) / 2.0).floor(),
    });
    let field_x = icon_box.right() + ENTRY_SPACING;
    let field = Rect::new(
        field_x,
        entry_natural.y + ROW_PADDING_V,
        (entry_natural.right() - ROW_PADDING_H - field_x).max(0.0),
        22.0,
    );
    let total_metrics = measure_layout(
        canvas,
        state.query,
        ENTRY_FONT_SIZE,
        style.ink,
        &style.font_family,
        None,
        false,
    );
    let prefix: String = state.query.chars().take(state.query_cursor).collect();
    let prefix_metrics = measure_layout(
        canvas,
        &prefix,
        ENTRY_FONT_SIZE,
        style.ink,
        &style.font_family,
        None,
        false,
    );
    let query_scroll = tinshell_ui::entry_scroll_offset(
        total_metrics.logical_width,
        field.width,
        prefix_metrics.logical_width,
    );
    let cr = canvas.context();
    if query_scroll > 0.0 {
        let _ = cr.save();
        cr.rectangle(field.x, field.y, field.width, field.height);
        cr.clip();
    }
    if !state.query.is_empty() {
        let query_metrics = measure_layout(
            canvas,
            state.query,
            ENTRY_FONT_SIZE,
            style.ink,
            &style.font_family,
            if query_scroll > 0.0 {
                None
            } else {
                Some(field.width)
            },
            false,
        );
        let _ = draw_text_layout(TextDrawSpec {
            canvas,
            text: state.query,
            size: ENTRY_FONT_SIZE,
            colour: style.ink,
            family: &style.font_family,
            width: if query_scroll > 0.0 {
                None
            } else {
                Some(field.width)
            },
            ellipsize: false,
            x: field.x - query_scroll,
            y: field.y + ((field.height - query_metrics.logical_height.round()) / 2.0).floor(),
        });
    }
    let mut query_style = TextStyle::new(ENTRY_FONT_SIZE, style.ink);
    query_style.family = style.font_family.clone();
    query_style.weight = TextStyleWeight::Normal;
    tinshell_ui::draw_text_caret_and_selection(
        canvas,
        &tinshell_ui::TextCaretSpec {
            text: state.query,
            style: &query_style,
            inner: field,
            cursor: state.query_cursor,
            selection: state.query_selection,
            scroll: query_scroll,
            focused: state.search_focused,
            caret_visible: true,
            caret_colour: style.accent,
            selection_colour: style.accent.with_alpha(0.3),
        },
    );
    if query_scroll > 0.0 {
        let _ = cr.restore();
    }
}

/// Paint one picker row: selection fill, controls, thumbnail, snippet and
/// timestamp.
fn draw_picker_row(
    canvas: &Canvas,
    state: &mut PickerRenderState<'_>,
    layout: &PickerLayout,
    index: usize,
    row_layout: &PickerRowLayout,
    row: &ClipboardEntry,
    preview_dx: f64,
) {
    let style = state.style;
    let sx = layout.scale_x;
    let sy = layout.scale_y;
    let selected = state.selected == Some(index);
    let background = if selected {
        style.focus_bg
    } else {
        style.hover_bg
    };
    let row_natural = unscale(row_layout.rect, sx, sy);
    fill_gtk_rounded_rect(
        canvas,
        row_natural,
        CornerRadii::uniform(style.row_radius),
        background,
    );
    draw_row_controls(RowControlsSpec {
        canvas,
        state,
        index,
        row_layout,
        sx,
        sy,
        selected,
        preview_dx,
    });
    let snippet_colour = if selected {
        style.ink_emphasis
    } else {
        style.ink
    };
    let snippet_text = match row.mime {
        crate::store::EntryMime::Text | crate::store::EntryMime::Files => {
            snippet(row.text.as_deref().unwrap_or(""), 120)
        }
        crate::store::EntryMime::Image => row.image_path.clone().unwrap_or_else(|| "image".into()),
    };
    if let Some(thumb_rect) = row_layout.thumb_rect {
        let gif_frame = state.gifs.and_then(|gifs| gifs.current_frame(&row.id));
        let thumb_surface = gif_frame.or_else(|| {
            state
                .thumbs
                .as_deref_mut()
                .and_then(|thumbs| thumbs.texture(&row.id))
        });
        if let Some(surface) = thumb_surface {
            let thumb_natural = unscale(thumb_rect, sx, sy);
            draw_thumbnail(canvas, thumb_natural, surface, THUMB_RADIUS);
        }
    }
    let snippet_natural = unscale(row_layout.snippet_rect, sx, sy);
    draw_label_at(
        canvas,
        snippet_natural,
        &snippet_text,
        style,
        style.body_size,
        snippet_colour,
        row.mime.is_text_like(),
    );
    let timestamp_colour = if selected {
        style.selected_timestamp
    } else {
        style.timestamp
    };
    let timestamp_natural = unscale(row_layout.timestamp_rect, sx, sy);
    draw_label_at(
        canvas,
        timestamp_natural,
        &layout.timestamp_labels[index],
        style,
        TIMESTAMP_FONT_SIZE,
        timestamp_colour,
        false,
    );
}

fn draw_picker(
    canvas: &Canvas,
    state: &mut PickerRenderState<'_>,
    layout: &PickerLayout,
    rows: &[ClipboardEntry],
) {
    let style = state.style;
    let sx = layout.scale_x;
    let sy = layout.scale_y;
    let cr = canvas.context();
    let _ = cr.save();
    cr.scale(sx, sy);

    draw_picker_entry(canvas, state, layout);

    let preview_dx = measure_layout(
        canvas,
        PREVIEW_GLYPH,
        CONTROL_FONT_SIZE,
        style.muted,
        &style.font_family,
        None,
        false,
    )
    .ink_center_offset_x()
    .max(0.0);
    let viewport_natural = unscale(layout.rows_viewport, sx, sy);
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(
        viewport_natural.x,
        viewport_natural.y,
        viewport_natural.width,
        viewport_natural.height,
    );
    cr.clip();

    for (index, row_layout) in layout.rows.iter().enumerate() {
        if !row_layout.visible {
            continue;
        }
        draw_picker_row(
            canvas,
            state,
            layout,
            index,
            row_layout,
            &rows[index],
            preview_dx,
        );
    }
    let _ = cr.restore();

    if let Some(scrollbar) = state.scrollbar {
        let _ = scrollbar.paint(canvas, viewport_natural, &layout.scroll);
    } else {
        let mut fallback = Scrollbar::new(picker_scrollbar_spec());
        fallback.note_activity(state.now_ms as f64);
        let _ = fallback.paint(canvas, viewport_natural, &layout.scroll);
    }
    let _ = cr.restore();
}

/// Render the picker frame as a PNG at `scale`.
pub fn render_picker_png(
    state: &mut PickerRenderState<'_>,
    scale: f64,
) -> Result<Vec<u8>, PickerRenderError> {
    let (layout, rows) = compute_layout_with_rows(state);
    if layout.card.width <= 0.0 || layout.card.height <= 0.0 {
        return Err(PickerRenderError::InvalidSize);
    }
    let target = RenderTarget::new(layout.card.width, layout.card.height, scale);
    Ok(HeadlessSurface::render_png(target, |canvas| {
        draw_picker(canvas, state, &layout, &rows);
    })?)
}

/// Render the picker frame into an ARGB32 surface at `scale`.
pub fn render_picker_surface(
    state: &mut PickerRenderState<'_>,
    scale: f64,
) -> Result<cairo::ImageSurface, PickerRenderError> {
    let (layout, rows) = compute_layout_with_rows(state);
    if layout.card.width <= 0.0 || layout.card.height <= 0.0 {
        return Err(PickerRenderError::InvalidSize);
    }
    let target = RenderTarget::new(layout.card.width, layout.card.height, scale);
    Ok(HeadlessSurface::render(target, |canvas| {
        draw_picker(canvas, state, &layout, &rows);
    })?)
}
