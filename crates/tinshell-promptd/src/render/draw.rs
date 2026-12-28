//! Cairo painting for promptd dialogs.
use super::*;

pub(super) fn draw_label(
    canvas: &Canvas,
    rect: Rect,
    text: &str,
    size: f64,
    colour: Paint,
    wrap: Option<f64>,
    vcenter: bool,
) {
    if text.is_empty() {
        return;
    }
    let mut style = text_style(size, colour, TextStyleWeight::Normal);
    if let Some(width) = wrap {
        style = style.with_wrap_width(width);
    }
    let layout = canvas.pango_layout_logical(text, &style);
    let metrics = canvas.layout_metrics(&layout);
    let offset = if vcenter {
        ((rect.height - metrics.logical_height.ceil()).max(0.0)) / 2.0
    } else {
        0.0
    };
    canvas.draw_layout(rect.x, rect.y + offset, &layout);
}

pub(super) fn text_prefix_width(
    canvas: &Canvas,
    chars: &[char],
    end: usize,
    style: &TextStyle,
) -> f64 {
    if end == 0 {
        return 0.0;
    }
    let prefix: String = chars[..end.min(chars.len())].iter().collect();
    let layout = canvas.pango_layout_logical(&prefix, style);
    canvas.layout_metrics(&layout).logical_width
}

pub(super) struct EntryTextSpec<'a, 'b> {
    canvas: &'a Canvas<'b>,
    rect: Rect,
    display: &'a str,
    placeholder: &'a str,
    size: f64,
    colour: Paint,
    selection: Option<(usize, usize)>,
    cursor: usize,
    focused: bool,
}

pub(super) fn draw_entry_text(spec: EntryTextSpec<'_, '_>) {
    let EntryTextSpec {
        canvas,
        rect,
        display,
        placeholder,
        size,
        colour,
        selection,
        cursor,
        focused,
    } = spec;
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(rect.x, rect.y, rect.width, rect.height);
    cr.clip();
    let is_placeholder = display.is_empty();
    let text = if is_placeholder { placeholder } else { display };
    let paint = if is_placeholder { ink_paint() } else { colour };
    let style = text_style(size, paint, TextStyleWeight::Normal);
    let layout = canvas.pango_layout_logical(text, &style);
    let metrics = canvas.layout_metrics(&layout);
    let chars: Vec<char> = text.chars().collect();
    let offset = if is_placeholder || !focused {
        0.0
    } else {
        let cursor_x = text_prefix_width(canvas, &chars, cursor.min(chars.len()), &style);
        let viewport = (rect.width - ENTRY_TEXT_VIEWPORT_INSET).max(0.0);
        entry_scroll_offset(metrics.logical_width, viewport, cursor_x)
    };
    if !text.is_empty() {
        let line_h = metrics.logical_height.ceil();
        let y = rect.y + (((rect.height - line_h).max(0.0)) / 2.0).floor();
        if is_placeholder {
            let matrix = cr.matrix();
            let clip_y = (matrix.y0() + matrix.yy() * (y + metrics.ink_y)).round();
            let clip_y = (clip_y - matrix.y0()) / matrix.yy() + 0.5 / matrix.yy();
            canvas.paint_group(0.55, |group| {
                group.draw_layout_clipped(
                    rect.x,
                    y,
                    tinshell_draw::Rect::new(rect.x, clip_y, rect.width, rect.height * 2.0),
                    &layout,
                );
            });
        } else {
            canvas.draw_layout(rect.x - offset, y, &layout);
        }
    }
    tinshell_ui::draw_text_caret_and_selection(
        canvas,
        &tinshell_ui::TextCaretSpec {
            text: if is_placeholder { "" } else { display },
            style: &style,
            inner: Rect::new(
                rect.x,
                rect.y,
                (rect.width - ENTRY_TEXT_VIEWPORT_INSET).max(0.0),
                rect.height,
            ),
            cursor: if is_placeholder { 0 } else { cursor },
            selection: if is_placeholder {
                None
            } else {
                display_selection(selection, display.chars().count())
            },
            scroll: offset,
            focused,
            caret_visible: true,
            caret_colour: accent_paint(),
            selection_colour: Paint::new(51.0 / 255.0, 131.0 / 255.0, 228.0 / 255.0, 76.0 / 255.0),
        },
    );
    let _ = cr.restore();
}

pub(super) fn display_selection(
    selection: Option<(usize, usize)>,
    len: usize,
) -> Option<(usize, usize)> {
    let (start, end) = selection?;
    let start = start.min(len);
    let end = end.min(len);
    if start >= end {
        None
    } else {
        Some((start, end))
    }
}

pub(super) fn draw_glyph(
    canvas: &Canvas,
    rect: Rect,
    kind: GlyphKind,
    colour: Paint,
    hovered: bool,
    disabled: bool,
) {
    let family = UiStyle::builtin().font_family;
    let draw = |painter: &Canvas| {
        if hovered && !disabled {
            let paint = Paint::from_rgb8(255, 255, 255, 1.0);
            let _ = draw_hover_glyph(painter, rect, kind.codepoint(), &family, paint);
        } else {
            let _ = painter.draw_glyph_boxed(
                rect,
                kind.codepoint(),
                &tinshell_draw::GlyphStyle::new(
                    &family,
                    GLYPH_FONT_SIZE,
                    colour,
                    TextStyleWeight::Normal,
                ),
            );
        }
    };
    if disabled {
        canvas.paint_group(0.35, draw);
    } else {
        draw(canvas);
    }
}

pub(super) fn draw_hover_glyph(
    canvas: &Canvas,
    rect: Rect,
    glyph: &str,
    family: &str,
    colour: Paint,
) -> Result<(), cairo::Error> {
    let (probe_surface, probe_cr) = Canvas::new_surface(1, 1)?;
    let probe = Canvas::new(&probe_cr);
    probe
        .context()
        .select_font_face(family, cairo::FontSlant::Normal, cairo::FontWeight::Normal);
    probe.context().set_font_size(GLYPH_FONT_SIZE);
    let extents = probe.context().text_extents(glyph)?;
    drop(probe_surface);
    let box_size = rect.width;
    let half = box_size / 2.0;
    let tx = half - extents.width() / 2.0 - extents.x_bearing();
    let ty = half - extents.height() / 2.0 - extents.y_bearing();
    let box_y = rect.y + rect.height / 2.0 - half;
    let recording = cairo::RecordingSurface::create(
        cairo::Content::ColorAlpha,
        Some(cairo::Rectangle::new(0.0, 0.0, box_size, box_size)),
    )?;
    {
        let cr = cairo::Context::new(&recording)?;
        let glow = cairo::RadialGradient::new(half, half, 0.5, half, half, half);
        glow.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.18);
        glow.add_color_stop_rgba(0.6, 1.0, 1.0, 1.0, 0.18 * 0.36);
        glow.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.0);
        cr.set_source(&glow)?;
        cr.arc(half, half, half, 0.0, std::f64::consts::TAU);
        cr.fill()?;
        cr.select_font_face(family, cairo::FontSlant::Normal, cairo::FontWeight::Normal);
        cr.set_font_size(GLYPH_FONT_SIZE);
        cr.set_source_rgba(colour.r, colour.g, colour.b, colour.a);
        cr.move_to(tx, ty);
        cr.show_text(glyph)?;
    }
    let cr = canvas.context();
    cr.set_source_surface(&recording, rect.x, box_y)?;
    cr.paint()?;
    Ok(())
}

/// Draw the dialog into a canvas.
pub fn draw_dialog(canvas: &Canvas, layout: &DialogLayout, state: &DialogState) {
    let content = to_content_rect;
    let cr = canvas.context();
    canvas.mark_backdrop_filter();
    let _ = cr.save();

    let card_rect = layout.card;
    for shadow in [
        GskShadow {
            offset_x: 0.0,
            offset_y: 0.0,
            spread: 1.0,
            blur_radius: 0.0,
            colour: Paint::new(0.0, 0.0, 0.0, 0.03),
        },
        GskShadow {
            offset_x: 0.0,
            offset_y: 1.0,
            spread: 1.0,
            blur_radius: 3.0,
            colour: Paint::new(0.0, 0.0, 0.0, 0.07),
        },
        GskShadow {
            offset_x: 0.0,
            offset_y: 2.0,
            spread: 2.0,
            blur_radius: 6.0,
            colour: Paint::new(0.0, 0.0, 0.0, 0.03),
        },
    ] {
        canvas.fill_gsk_outset_shadow(card_rect, CornerRadii::uniform(CARD_RADIUS), &shadow);
    }
    canvas.fill_rounded_rect_masked(card_rect, CornerRadii::uniform(CARD_RADIUS), panel_paint());
    cr.translate(CARD_PADDING, CARD_PADDING);

    let title_rect = content(layout.title);
    draw_label(
        canvas,
        title_rect,
        &state.title,
        TITLE_SIZE,
        ink_emphasis_paint(),
        None,
        false,
    );
    if let (Some(rect), Some(text)) = (layout.body, state.body.as_deref()) {
        let rect = content(rect);
        draw_label(
            canvas,
            rect,
            text,
            BODY_SIZE,
            body_paint(),
            Some(rect.width),
            false,
        );
    }
    if let (Some(rect), Some(text)) = (layout.approve_error, state.approve_error.as_deref()) {
        let rect = content(rect);
        draw_label(
            canvas,
            rect,
            text,
            NOTE_SIZE,
            error_paint(),
            Some(rect.width),
            false,
        );
    }
    if let (Some(rect), Some(line)) = (layout.note, state.note.as_ref()) {
        let rect = content(rect);
        let colour = if line.warn {
            warning_paint()
        } else {
            ink_muted_paint()
        };
        draw_label(
            canvas,
            rect,
            &line.text,
            NOTE_SIZE,
            colour,
            Some(rect.width),
            false,
        );
    }

    draw_dialog_list(canvas, layout, state);

    draw_dialog_inputs(canvas, layout, state);

    for glyph in &layout.glyphs {
        let rect = content(glyph.rect);
        let hovered = state.hovered_action == Some(glyph.id);
        if glyph.kind == GlyphKind::Spinner {
            let angle = state.spinner_angle();
            let cr = canvas.context();
            let rotated = angle.abs() > 0.005;
            if rotated {
                let cx = rect.x + rect.width / 2.0;
                let cy = rect.y + rect.height / 2.0;
                let _ = cr.save();
                cr.translate(cx, cy);
                cr.rotate(angle);
                cr.translate(-cx, -cy);
            }
            draw_glyph(canvas, rect, glyph.kind, accent_paint(), false, false);
            if rotated {
                let _ = cr.restore();
            }
        } else {
            draw_glyph(
                canvas,
                rect,
                glyph.kind,
                glyph_rest_paint(),
                hovered,
                state.validating || state.locked,
            );
        }
    }
    if let Some(spinner) = layout.spinner {
        let _ = content(spinner);
    }
    for (rect, text) in &layout.action_labels {
        let rect = content(*rect);
        draw_label(
            canvas,
            rect,
            text,
            ACTION_LABEL_SIZE,
            body_paint(),
            None,
            true,
        );
    }
    let _ = cr.restore();
    if let Some(menu) = crate::ui::dialog_context_menu(state, layout) {
        menu.draw(canvas);
    }
}

fn draw_dialog_list(canvas: &Canvas, layout: &DialogLayout, state: &DialogState) {
    let Some(list) = layout.list else {
        return;
    };
    let content = to_content_rect;
    let cr = canvas.context();
    let list_rect = content(list);
    canvas.fill_rounded_rect_masked(
        list_rect,
        CornerRadii::uniform(COMMANDS_RADIUS),
        wash_paint(),
    );
    let _ = cr.save();
    cr.rectangle(list_rect.x, list_rect.y, list_rect.width, list_rect.height);
    cr.clip();
    cr.translate(0.0, -layout.list_scroll);
    if state.kind == Some(DialogKind::Approve) {
        for (index, row) in layout.commands.iter().enumerate() {
            let Some(command) = state.commands.get(index) else {
                continue;
            };
            let rect = content(row.command);
            draw_label(
                canvas,
                rect,
                &command.command,
                COMMAND_SIZE,
                ink_paint(),
                Some(rect.width),
                false,
            );
            if let (Some(just), Some(why)) = (row.justification, command.justification.as_deref()) {
                let text = format!("Why: {why}");
                let rect = content(just);
                draw_label(
                    canvas,
                    rect,
                    &text,
                    JUSTIFICATION_SIZE,
                    body_paint(),
                    Some(rect.width),
                    false,
                );
            }
        }
    } else {
        for (index, option) in state.choice_options.iter().enumerate() {
            let Some(row) = layout.choice_rows.get(index) else {
                continue;
            };
            let rect = content(*row);
            let hovered = state.hovered_action == Some(ID_CHOICE_BASE + index as u64);
            if index == state.choice_selected {
                canvas.fill_rounded_rect_masked(
                    rect,
                    CornerRadii::uniform(CHOICE_RADIUS),
                    selected_paint(),
                );
            } else if hovered {
                canvas.fill_rounded_rect_masked(
                    rect,
                    CornerRadii::uniform(CHOICE_RADIUS),
                    hover_paint(),
                );
            }
            let colour = if index == state.choice_selected {
                ink_emphasis_paint()
            } else {
                ink_paint()
            };
            let text_rect = Rect::new(
                rect.x + 10.0,
                rect.y + 5.0,
                (rect.width - 20.0).max(0.0),
                (rect.height - 10.0).max(0.0),
            );
            draw_label(
                canvas,
                text_rect,
                option,
                CHOICE_SIZE,
                colour,
                Some(text_rect.width),
                false,
            );
        }
    }
    let _ = cr.restore();
}

fn draw_dialog_inputs(canvas: &Canvas, layout: &DialogLayout, state: &DialogState) {
    let content = to_content_rect;
    for row in &layout.form_rows {
        let field = content(row.field);
        canvas.fill_rounded_rect_masked(field, CornerRadii::uniform(FIELD_RADIUS), wash_paint());
        let label = content(row.label);
        draw_label(
            canvas,
            label,
            &state.form_fields[row.index].label,
            FORM_LABEL_SIZE,
            ink_muted_paint(),
            None,
            true,
        );
        let entry_rect = Rect::new(
            field.x + FORM_FIELD_PAD_X,
            field.y + FORM_FIELD_PAD_Y,
            (field.width - FORM_FIELD_PAD_X * 2.0).max(0.0),
            ENTRY_HEIGHT,
        );
        let display = state.field_display(row.index);
        draw_entry_text(EntryTextSpec {
            canvas,
            rect: entry_rect,
            display: &display,
            placeholder: "",
            size: FORM_ENTRY_SIZE,
            colour: ink_paint(),
            selection: state.field_visual_selection(row.index),
            cursor: state.form_fields[row.index].input.cursor(),
            focused: state.focus == crate::state::FocusTarget::FormField(row.index),
        });
    }

    if let Some(row) = layout.entry_row {
        let rect = content(row);
        canvas.fill_rounded_rect_masked(rect, CornerRadii::uniform(ENTRY_ROW_RADIUS), wash_paint());
    }
    if let Some(entry) = layout.entry {
        let rect = content(entry);
        let display = state.entry_display();
        let colour = if state.entry_red_error {
            error_paint()
        } else if state.locked {
            Paint::from_rgb8(230, 230, 230, 0.4)
        } else {
            ink_paint()
        };
        // Masked ask dialogs match the captured v1 prompt: the password field
        // paints no placeholder hint. Masked approvals still show theirs.
        let placeholder = if state.entry_masked && state.kind == Some(DialogKind::Ask) {
            ""
        } else {
            &state.placeholder
        };
        draw_entry_text(EntryTextSpec {
            canvas,
            rect,
            display: &display,
            placeholder,
            size: ENTRY_SIZE,
            colour,
            selection: state.entry_selection(),
            cursor: state.entry.cursor(),
            focused: state.focus == crate::state::FocusTarget::Entry,
        });
    }
}
