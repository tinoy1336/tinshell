use super::*;

pub(crate) fn preview_detail_label_width(
    ui_style: &UiStyle,
    note_size: f64,
    _details: &[crate::preview::DetailRow],
    available_width: f64,
) -> f64 {
    let advance = (text_width(ui_style, note_size, "000000", TextStyleWeight::Normal) / 6.0).ceil();
    let min_label = advance * 6.0;
    let natural_label = PREVIEW_DETAIL_LABELS
        .iter()
        .map(|label| text_width(ui_style, note_size, label, TextStyleWeight::Normal).ceil())
        .fold(0.0_f64, f64::max);
    let min_value = advance * PREVIEW_DETAIL_VALUE_MIN_CHARS;
    let available_for_label =
        (available_width - PANE_DETAILS_COLUMN_SPACING - min_value).max(min_label);
    natural_label.min(available_for_label)
}

pub(crate) fn draw_preview(
    canvas: &Canvas,
    window: &BrowserWindow,
    layout: &BrowserLayout,
    outer: Rect,
    preview_layout: &PreviewLayout,
    ui_style: &UiStyle,
) {
    if window.preview.mode == PreviewMode::Pane
        && let Some(divider) = layout.divider_x
    {
        preview_divider::draw_preview_divider_line(canvas, outer, divider, window.style.hairline);
    }
    let note_size = (window.style.font_size - 3.0).max(10.0);
    draw_preview_view(canvas, window, preview_layout, note_size, ui_style);
    if let (Some(details), Some(_content)) =
        (preview_layout.details, preview_layout.details_content)
    {
        let cr = canvas.context();
        let _ = cr.save();
        cr.rectangle(details.x, details.y, details.width, details.height);
        cr.clip();
        for (index, row) in window.preview.details.iter().enumerate() {
            let Some((label_rect, value_rect)) = preview_layout.details_row_geometry(index) else {
                break;
            };
            let (label_layout, label_metrics) = styled_layout(
                canvas,
                ui_style,
                &row.label,
                LayoutSpec {
                    size: note_size,
                    colour: window.style.ink.with_alpha(0.45),
                    weight: TextStyleWeight::Normal,
                    wrap_width: Some(label_rect.width),
                    ellipsize: true,
                },
            );
            draw_aligned(canvas, label_rect, &label_layout, &label_metrics, 0.0, 0.5);
            let (value_layout, value_metrics) = styled_layout(
                canvas,
                ui_style,
                &row.value,
                LayoutSpec {
                    size: note_size,
                    colour: window.style.ink.with_alpha(0.75),
                    weight: TextStyleWeight::Normal,
                    wrap_width: Some(value_rect.width),
                    ellipsize: true,
                },
            );
            draw_aligned(canvas, value_rect, &value_layout, &value_metrics, 0.0, 0.5);
        }
        let _ = cr.restore();
    }
    if preview_layout.details_scrollbar.is_some()
        && let Some(details) = preview_layout.details
    {
        let state = ScrollState {
            offset: preview_layout.details_scroll_offset,
            content: preview_layout.details_content_height,
            viewport: details.height,
        };
        let _ = Scrollbar::new(PREVIEW_DETAILS_SCROLLBAR_SPEC).paint(canvas, details, &state);
    }
    if let Some(button) = preview_layout.open_button {
        canvas.fill_rounded_rect_masked(button, CornerRadii::uniform(8.0), window.style.accent);
        let (button_layout, metrics) = text_layout(
            canvas,
            ui_style,
            ACTION_FONT_SIZE,
            PRIMARY_INK,
            TextStyleWeight::SemiBold,
            "open",
        );
        let label = Rect::new(button.x, button.y, button.width, button.height);
        draw_aligned(canvas, label, &button_layout, &metrics, 0.5, 0.5);
    }
}

pub(crate) fn placeholder_text(
    canvas: &Canvas,
    ui_style: &UiStyle,
    glyph: &str,
    note: &str,
    note_size: f64,
    window: &BrowserWindow,
    inks: (Rect, Rect),
) {
    let (glyph_ink, label_ink) = inks;
    let glyph_colour = window.style.ink.with_alpha(0.4);
    let note_colour = window.style.ink.with_alpha(0.5);
    let (glyph_layout, glyph_metrics) = text_layout(
        canvas,
        ui_style,
        window.style.icon_size * 2.0,
        glyph_colour,
        TextStyleWeight::Normal,
        glyph,
    );
    let (note_layout, note_metrics) = text_layout(
        canvas,
        ui_style,
        note_size,
        note_colour,
        TextStyleWeight::Normal,
        note,
    );
    let glyph_x = (glyph_ink.x - glyph_metrics.ink_x).round();
    let glyph_y = (glyph_ink.y - glyph_metrics.ink_y).round();
    draw_layout_hclip(canvas, glyph_x, glyph_y, &glyph_layout);
    let note_x = (label_ink.x - note_metrics.ink_x).round();
    let note_y = (label_ink.y - note_metrics.ink_y).round();
    draw_layout_hclip(canvas, note_x, note_y, &note_layout);
}

pub(crate) fn still_preview_dest(source_width: f64, source_height: f64, view: Rect) -> Rect {
    let fitted = fit_rect(source_width, source_height, view);
    if fitted.width <= 0.0 || fitted.height <= 0.0 {
        return fitted;
    }
    let width = fitted.width.round().max(1.0).min(view.width);
    let height = fitted.height.round().max(1.0).min(view.height);
    let x = (view.x + (view.width - width) / 2.0).round();
    let y = (view.y + (view.height - height) / 2.0).round();
    Rect::new(
        x.clamp(view.x, (view.right() - width).max(view.x)),
        y.clamp(view.y, (view.bottom() - height).max(view.y)),
        width,
        height,
    )
}

pub(crate) fn draw_preview_view(
    canvas: &Canvas,
    window: &BrowserWindow,
    preview_layout: &PreviewLayout,
    note_size: f64,
    ui_style: &UiStyle,
) {
    let view = preview_layout.view;
    match &window.preview.content {
        PreviewContent::Empty => {
            if let (Some(glyph_ink), Some(label_ink)) = (
                preview_layout.placeholder_glyph_ink,
                preview_layout.placeholder_label_ink,
            ) {
                placeholder_text(
                    canvas,
                    ui_style,
                    crate::preview::PREVIEW_GLYPH_FILE,
                    "nothing selected",
                    note_size,
                    window,
                    (glyph_ink, label_ink),
                );
            }
        }
        PreviewContent::Loading { .. } => {
            let Some(dots) = preview_layout.loading_dots else {
                return;
            };
            dots.paint(
                canvas,
                &ui_style.font_family,
                note_size,
                window.style.ink.with_alpha(0.45),
                window.style.ink,
            );
        }
        PreviewContent::Placeholder { .. } => {
            let (glyph, note) = preview_placeholder_content(&window.preview);
            if let (Some(glyph_ink), Some(label_ink)) = (
                preview_layout.placeholder_glyph_ink,
                preview_layout.placeholder_label_ink,
            ) {
                placeholder_text(
                    canvas,
                    ui_style,
                    glyph,
                    note,
                    note_size,
                    window,
                    (glyph_ink, label_ink),
                );
            }
        }
        PreviewContent::Still {
            surface,
            width,
            height,
        } => {
            if *width > 0 && *height > 0 {
                let dest = still_preview_dest(f64::from(*width), f64::from(*height), view);
                paint_image(canvas, surface.as_ref(), dest, 1.0);
            }
        }
        PreviewContent::Animated { player, .. } => {
            let frame = player.current();
            if frame.width > 0 && frame.height > 0 {
                let dest =
                    still_preview_dest(f64::from(frame.width), f64::from(frame.height), view);
                paint_animation_preview_frame(
                    canvas,
                    window,
                    player.identity(),
                    player.current_index(),
                    frame,
                    dest,
                );
            }
        }
    }
}

pub(crate) fn premultiplied_preview_surface(
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Option<ImageSurface> {
    if width == 0 || height == 0 {
        return None;
    }
    let stride = cairo::Format::ARgb32.stride_for_width(width).ok()?;
    let mut data = vec![0u8; stride as usize * height as usize];
    let pixel_count = (width as usize).saturating_mul(height as usize);
    let little = cfg!(target_endian = "little");
    for (dst, source) in data
        .chunks_exact_mut(4)
        .take(pixel_count)
        .zip(rgba.chunks_exact(4))
    {
        let alpha = source[3];
        if alpha == 0 {
            continue;
        }
        let (red, green, blue) = if alpha == 255 {
            (source[0], source[1], source[2])
        } else {
            let premultiply =
                |channel: u8| ((u32::from(channel) * u32::from(alpha) + 127) / 255) as u8;
            (
                premultiply(source[0]),
                premultiply(source[1]),
                premultiply(source[2]),
            )
        };
        if little {
            dst[0] = blue;
            dst[1] = green;
            dst[2] = red;
            dst[3] = alpha;
        } else {
            dst[0] = alpha;
            dst[1] = red;
            dst[2] = green;
            dst[3] = blue;
        }
    }
    ImageSurface::create_for_data(
        data,
        cairo::Format::ARgb32,
        width as i32,
        height as i32,
        stride,
    )
    .ok()
}

pub(crate) fn paint_animation_preview_frame(
    canvas: &Canvas,
    window: &BrowserWindow,
    owner: u64,
    index: usize,
    frame: &AnimationFrame,
    dest: Rect,
) {
    if try_paint_rgba_gpu(canvas, frame.width, frame.height, &frame.rgba, dest, 1.0) {
        return;
    }
    let surface = {
        let mut cache = window.render_cache.borrow_mut();
        let hit = cache.preview_frame.as_ref().is_some_and(|entry| {
            entry.owner == owner
                && entry.index == index
                && entry.width == frame.width
                && entry.height == frame.height
        });
        if !hit {
            let Some(surface) =
                premultiplied_preview_surface(frame.width, frame.height, &frame.rgba)
            else {
                return;
            };
            cache.preview_frame = Some(PreviewFrameCache {
                owner,
                index,
                width: frame.width,
                height: frame.height,
                surface: Rc::new(surface),
            });
        }
        cache
            .preview_frame
            .as_ref()
            .map(|entry| Rc::clone(&entry.surface))
    };
    if let Some(surface) = surface {
        paint_image(canvas, surface.as_ref(), dest, 1.0);
    }
}
