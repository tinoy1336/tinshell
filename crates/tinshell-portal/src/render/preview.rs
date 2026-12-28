use super::*;

/// Geometry of the shared media pane inside the chooser preview slot.
#[derive(Debug, Clone, PartialEq)]
pub struct PreviewLayout {
    pub pane: Rect,
    pub view: Rect,
    pub caption: Option<Rect>,
    pub details: Option<Rect>,
    pub open_button: Option<Rect>,
}

pub(crate) fn preview_style() -> UiStyle {
    let mut style = UiStyle::builtin();
    style.font_family = FONT_FAMILY.to_string();
    style
}

pub(crate) fn preview_text_metrics(
    style: &UiStyle,
    size: f64,
    text: &str,
    weight: TextStyleWeight,
) -> tinshell_draw::LayoutMetrics {
    measure_canvas(|canvas| {
        let text_style = style_text(style, size, Paint::new(1.0, 1.0, 1.0, 1.0), weight);
        let layout = canvas.pango_layout_logical(text, &text_style);
        canvas.layout_metrics(&layout)
    })
}

/// Compute media pane child rectangles inside `pane`.
pub fn compute_preview_layout(window: &ChooserWindow, pane: Rect) -> PreviewLayout {
    let style = preview_style();
    let note_size = (window.settings.appearance.font_size - 3.0).max(10.0);
    let row_metrics = preview_text_metrics(&style, note_size, "Ag", TextStyleWeight::Normal);
    let caption_height = row_metrics.logical_height.ceil();
    let details_height = if window.preview.details.is_empty() {
        0.0
    } else {
        let rows = window.preview.details.len() as f64;
        rows * caption_height + (rows - 1.0) * PREVIEW_DETAILS_ROW_SPACING
    };
    let (button_width, button_height) =
        if window.preview.openable && window.preview.current_path.is_some() {
            let metrics = preview_text_metrics(
                &style,
                PREVIEW_ACTION_FONT_SIZE,
                "open",
                TextStyleWeight::SemiBold,
            );
            (
                metrics.logical_width.ceil() + 2.0 * PREVIEW_BUTTON_PAD_X,
                (metrics.logical_height.ceil() + 2.0 * PREVIEW_BUTTON_PAD_Y)
                    .max(PREVIEW_BUTTON_MIN_HEIGHT),
            )
        } else {
            (0.0, 0.0)
        };
    let mut child_heights = vec![0.0];
    if caption_height > 0.0 {
        child_heights.push(caption_height);
    }
    if details_height > 0.0 {
        child_heights.push(details_height);
    }
    if button_height > 0.0 {
        child_heights.push(button_height);
    }
    let gaps = (child_heights.len() as f64 - 1.0).max(0.0) * PREVIEW_SPACING;
    let fixed: f64 = child_heights.iter().sum::<f64>() + gaps;
    let view_height = (pane.height - fixed).max(0.0);
    let view = Rect::new(pane.x, pane.y, pane.width, view_height);
    let mut y = view.bottom();
    if caption_height > 0.0 {
        y += PREVIEW_SPACING;
    }
    let caption = (caption_height > 0.0).then(|| {
        let rect = Rect::new(pane.x, y, pane.width, caption_height);
        y += caption_height;
        rect
    });
    if details_height > 0.0 {
        y += PREVIEW_SPACING;
    }
    let details = (details_height > 0.0).then(|| {
        let rect = Rect::new(pane.x, y, pane.width, details_height);
        y += details_height;
        rect
    });
    if button_height > 0.0 {
        y += PREVIEW_SPACING;
    }
    let open_button = (button_height > 0.0).then(|| {
        Rect::new(
            pane.x + ((pane.width - button_width) / 2.0).floor(),
            y,
            button_width,
            button_height,
        )
    });
    PreviewLayout {
        pane,
        view,
        caption,
        details,
        open_button,
    }
}

/// Open-button hit box inside the preview pane, matching `draw_preview`.
pub fn preview_open_box(window: &ChooserWindow, pane: Rect) -> Option<Rect> {
    window.preview_path.as_ref()?;
    compute_preview_layout(window, pane).open_button
}

pub(crate) struct PreviewPlaceholder<'a> {
    pub(crate) glyph: &'a str,
    pub(crate) note: &'a str,
    pub(crate) note_size: f64,
    pub(crate) icon_size: f64,
}

/// Popup panel for the open filter list.
pub(crate) fn draw_preview_placeholder(
    canvas: &Canvas,
    style: &UiStyle,
    palette: ChooserPalette,
    view: Rect,
    placeholder: PreviewPlaceholder<'_>,
) {
    let PreviewPlaceholder {
        glyph,
        note,
        note_size,
        icon_size,
    } = placeholder;
    let glyph_size = icon_size * 2.0;
    let glyph_style = style_text(
        style,
        glyph_size,
        palette.ink.with_alpha(0.4),
        TextStyleWeight::Normal,
    );
    let note_style = style_text(
        style,
        note_size,
        palette.ink.with_alpha(0.5),
        TextStyleWeight::Normal,
    );
    let glyph_metrics = preview_text_metrics(style, glyph_size, glyph, TextStyleWeight::Normal);
    let note_metrics = preview_text_metrics(style, note_size, note, TextStyleWeight::Normal);
    let glyph_h = glyph_metrics.logical_height.ceil();
    let note_h = note_metrics.logical_height.ceil();
    let total = glyph_h + 8.0 + note_h;
    let top = view.y + ((view.height - total) / 2.0).floor();
    draw_text(
        canvas,
        Rect::new(view.x, top, view.width, glyph_h),
        glyph,
        &glyph_style,
        TextAlign::Center,
    );
    draw_text(
        canvas,
        Rect::new(view.x, top + glyph_h + 8.0, view.width, note_h),
        note,
        &note_style,
        TextAlign::Center,
    );
}

pub(crate) fn draw_preview_view(
    canvas: &Canvas,
    window: &ChooserWindow,
    view: Rect,
    style: &UiStyle,
    palette: ChooserPalette,
    note_size: f64,
    icon_size: f64,
) {
    match &window.preview.content {
        PreviewContent::Empty => draw_preview_placeholder(
            canvas,
            style,
            palette,
            view,
            PreviewPlaceholder {
                glyph: GLYPH_PREVIEW_FILE,
                note: "nothing selected",
                note_size,
                icon_size,
            },
        ),
        PreviewContent::Placeholder { glyph, note } => draw_preview_placeholder(
            canvas,
            style,
            palette,
            view,
            PreviewPlaceholder {
                glyph,
                note,
                note_size,
                icon_size,
            },
        ),
        PreviewContent::Still {
            surface,
            width,
            height,
        } => {
            if *width > 0 && *height > 0 {
                let fitted = fit_rect(f64::from(*width), f64::from(*height), view);
                let top = Rect::new(
                    fitted.x.floor(),
                    view.y,
                    fitted.width.round().max(1.0),
                    fitted.height.round().min(view.height),
                );
                paint_image(canvas, surface.as_ref(), top, 1.0);
            }
        }
    }
}

pub(crate) fn preview_detail_label_width(
    style: &UiStyle,
    note_size: f64,
    details: &[crate::preview::DetailRow],
) -> f64 {
    let advance = (preview_text_metrics(style, note_size, "000000", TextStyleWeight::Normal)
        .logical_width
        .ceil()
        / 6.0)
        .ceil();
    let cap = advance * 6.0;
    details
        .iter()
        .map(|row| {
            preview_text_metrics(style, note_size, &row.label, TextStyleWeight::Normal)
                .logical_width
                .ceil()
                .min(cap)
        })
        .fold(0.0_f64, f64::max)
}

pub(crate) fn draw_preview(
    canvas: &Canvas,
    window: &ChooserWindow,
    pane: Rect,
    style: &mut UiStyle,
    palette: ChooserPalette,
    body_size: f64,
    icon_size: f64,
) {
    let outer = Rect::new(pane.x - 1.0, pane.y, pane.width + 1.0, pane.height);
    preview_divider::draw_preview_divider_line(canvas, outer, pane.x - 2.0, palette.hairline);
    let note_size = (body_size - 3.0).max(10.0);
    let preview = compute_preview_layout(window, pane);
    draw_preview_view(
        canvas,
        window,
        preview.view,
        style,
        palette,
        note_size,
        icon_size,
    );
    if let (Some(caption), Some(path)) = (&preview.caption, &window.preview.current_path) {
        let caption_style = style_text(
            style,
            note_size,
            palette.ink.with_alpha(0.65),
            TextStyleWeight::Normal,
        );
        draw_text(
            canvas,
            Rect::new(caption.x, caption.y, caption.width, caption.height),
            &basename(path),
            &caption_style,
            TextAlign::Left,
        );
    }
    if let Some(details) = &preview.details {
        let row_metrics = preview_text_metrics(style, note_size, "Ag", TextStyleWeight::Normal);
        let row_height = row_metrics.logical_height.ceil();
        let label_width = preview_detail_label_width(style, note_size, &window.preview.details);
        let value_x = details.x + label_width + PREVIEW_DETAILS_COLUMN_SPACING;
        let value_width = (details.right() - value_x).max(0.0);
        let label_style = style_text(
            style,
            note_size,
            palette.ink.with_alpha(0.45),
            TextStyleWeight::Normal,
        );
        let value_style = style_text(
            style,
            note_size,
            palette.ink.with_alpha(0.75),
            TextStyleWeight::Normal,
        );
        for (index, row) in window.preview.details.iter().enumerate() {
            let y = details.y + index as f64 * (row_height + PREVIEW_DETAILS_ROW_SPACING);
            draw_text(
                canvas,
                Rect::new(details.x, y, label_width, row_height),
                &row.label,
                &label_style,
                TextAlign::Left,
            );
            draw_text(
                canvas,
                Rect::new(value_x, y, value_width, row_height),
                &row.value,
                &value_style,
                TextAlign::Left,
            );
        }
    }
    if let Some(button) = preview.open_button {
        canvas.fill_rounded_rect(button, CornerRadii::uniform(8.0), palette.accent);
        let label_style = style_text(
            style,
            PREVIEW_ACTION_FONT_SIZE,
            PRIMARY_INK,
            TextStyleWeight::SemiBold,
        );
        draw_text(canvas, button, "open", &label_style, TextAlign::Center);
    }
}
