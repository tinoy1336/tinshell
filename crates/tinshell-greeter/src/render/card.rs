//! Greeter login card painting.
use super::*;

pub(super) fn draw_text_at(
    canvas: &Canvas,
    rect: Rect,
    text: &str,
    style: &TextStyle,
    align_center: bool,
) {
    let mut fitted = style.clone();
    fitted.wrap_width = Some(rect.width.max(0.0));
    let layout = canvas.pango_layout_logical(text, &fitted);
    let metrics = canvas.layout_metrics(&layout);
    let x = if align_center {
        rect.x + (rect.width - metrics.logical_width) / 2.0
    } else {
        rect.x
    };
    let y = rect.y;
    canvas.draw_layout(x, y, &layout);
}

pub(super) const TEXT_SHADOW_BLUR: f64 = 2.0;

pub(super) fn draw_shadowed_line(
    canvas: &Canvas,
    rect: Rect,
    text: &str,
    style: &TextStyle,
    shadow: Paint,
    shadow_offset: f64,
    align_center: bool,
) {
    let mut style_fit = style.clone();
    style_fit.wrap_width = Some(rect.width.max(0.0));
    let layout = canvas.pango_layout_logical(text, &style_fit);
    let metrics = canvas.layout_metrics(&layout);
    let x = if align_center {
        rect.x + (rect.width - metrics.logical_width.ceil()) / 2.0
    } else {
        rect.x
    };
    let y = rect.y - 1.0;
    let mut shadow_style = style_fit;
    shadow_style.colour = shadow;
    let shadow_layout = canvas.pango_layout_logical(text, &shadow_style);
    let shadow_metrics = canvas.layout_metrics(&shadow_layout);
    draw_text_shadow(
        canvas,
        &shadow_layout,
        x,
        y + shadow_offset,
        &shadow_metrics,
        shadow,
        TEXT_SHADOW_BLUR,
    );
    canvas.draw_layout(x, y, &layout);
}

pub(super) fn draw_field(
    canvas: &Canvas,
    rect: Rect,
    palette: &GreeterPalette,
    field_accent: Paint,
    focused: bool,
) {
    let radii = CornerRadii::uniform(12.0);
    canvas.fill_rounded_rect(rect, radii, palette.glass);
    let border = if focused { field_accent } else { palette.row };
    canvas.fill_gsk_border(rect, radii, 1.0, border);
}

pub(super) struct EntrySpec<'a> {
    text: &'a str,
    placeholder: &'a str,
    size: f64,
    colour: Paint,
    focused: bool,
    cursor_chars: usize,
    selection: Option<(usize, usize)>,
}

pub(super) fn entry_inner_rect(rect: Rect) -> Rect {
    let inner_x = rect.x + 1.0 + FIELD_PAD_X;
    let glyph_zone = rect.width - 2.0 * (1.0 + FIELD_PAD_X) - EYE_BOX - SUBMIT_BOX;
    Rect::new(
        inner_x,
        rect.y + 1.0,
        glyph_zone.max(0.0),
        (rect.height - 2.0).max(0.0),
    )
}

pub(super) fn entry_measure_style() -> TextStyle {
    body_text_style(
        ENTRY_SIZE,
        Paint::new(1.0, 1.0, 1.0, 1.0),
        TextStyleWeight::Normal,
    )
}

pub(super) fn measure_entry<R>(draw: impl FnOnce(&Canvas) -> R) -> R {
    measure_canvas(draw)
}

/// Character boundary under pointer x in a greeter entry field.
pub fn field_index_at_x(input: &TextInput, rect: Rect, x: f64) -> usize {
    let style = entry_measure_style();
    let inner = entry_inner_rect(rect);
    measure_entry(|canvas| input.index_at_x(canvas, inner, &style, x))
}

/// Place a greeter field caret at pointer x and anchor the drag there.
pub fn field_press_at_x(input: &mut TextInput, rect: Rect, x: f64) -> usize {
    let style = entry_measure_style();
    let inner = entry_inner_rect(rect);
    measure_entry(|canvas| input.pointer_press_x(canvas, inner, &style, x))
}

/// Extend an active greeter field drag selection to pointer x.
pub fn field_drag_to_x(input: &mut TextInput, rect: Rect, x: f64) -> usize {
    let style = entry_measure_style();
    let inner = entry_inner_rect(rect);
    measure_entry(|canvas| input.pointer_drag_x(canvas, inner, &style, x))
}

/// Surface x of one character boundary in a greeter entry field.
pub fn field_caret_x(input: &TextInput, rect: Rect, index: usize) -> f64 {
    let style = entry_measure_style();
    let inner = entry_inner_rect(rect);
    measure_entry(|canvas| input.char_x(canvas, inner, &style, index))
}

pub(super) fn entry_text(
    canvas: &Canvas,
    rect: Rect,
    palette: &GreeterPalette,
    spec: &EntrySpec<'_>,
) {
    let inner = entry_inner_rect(rect);
    let style = style_for(
        palette,
        spec.size,
        if spec.text.is_empty() {
            palette.text
        } else {
            spec.colour
        },
        TextStyleWeight::Normal,
    );
    let mut plain = style.clone();
    plain.wrap_width = None;
    let total = canvas.layout_metrics(&canvas.pango_layout_logical(spec.text, &plain));
    let prefix: String = spec.text.chars().take(spec.cursor_chars).collect();
    let prefix_metrics = canvas.layout_metrics(&canvas.pango_layout_logical(&prefix, &plain));
    let scroll = tinshell_ui::entry_scroll_offset(
        total.logical_width,
        inner.width,
        prefix_metrics.logical_width,
    );
    let _ = canvas.context().save();
    canvas
        .context()
        .rectangle(inner.x, inner.y, inner.width, inner.height);
    canvas.context().clip();
    if spec.text.is_empty() {
        if !spec.placeholder.is_empty() {
            let mut fitted = style.clone();
            fitted.wrap_width = Some(inner.width);
            let layout = canvas.pango_layout_logical(spec.placeholder, &fitted);
            let metrics = canvas.layout_metrics(&layout);
            // Gtk centres entry text using its integer pixel height.
            let text_height = metrics.logical_height.round();
            let y = inner.y + (inner.height - text_height) / 2.0;
            // Gtk draws placeholders with group opacity over the entry colour.
            canvas.paint_group(0.55, |group| {
                group.draw_layout(inner.x, y, &layout);
            });
        }
    } else {
        let mut fitted = style.clone();
        fitted.wrap_width = if scroll > 0.0 {
            None
        } else {
            Some(inner.width)
        };
        fitted.ellipsize = scroll <= 0.0;
        let layout = canvas.pango_layout_logical(spec.text, &fitted);
        let metrics = canvas.layout_metrics(&layout);
        // Gtk centres entry text using its integer pixel height.
        let text_height = metrics.logical_height.round();
        let y = inner.y + (inner.height - text_height) / 2.0;
        canvas.draw_layout(inner.x - scroll, y, &layout);
    }
    tinshell_ui::draw_text_caret_and_selection(
        canvas,
        &tinshell_ui::TextCaretSpec {
            text: spec.text,
            style: &style,
            inner,
            cursor: spec.cursor_chars,
            selection: spec.selection,
            scroll,
            focused: spec.focused,
            caret_visible: true,
            caret_colour: spec.colour,
            selection_colour: palette.accent.with_alpha(0.3),
        },
    );
    let _ = canvas.context().restore();
}

#[derive(Clone, Copy)]
pub(super) struct GlyphHover {
    colour: Paint,
    glow: Paint,
}

pub(super) fn draw_glyph_box(
    canvas: &Canvas,
    rect: Rect,
    glyph: &str,
    size: f64,
    colour: Paint,
    hover: Option<GlyphHover>,
    palette: &GreeterPalette,
) {
    let style = UiStyle::builtin();
    let mut options = cairo::FontOptions::new().expect("font options should be creatable");
    options.set_antialias(cairo::Antialias::Gray);
    options.set_hint_style(cairo::HintStyle::Slight);
    // Gtk's Cairo drawing areas hint metrics; toy text matches only with it on.
    options.set_hint_metrics(cairo::HintMetrics::On);
    let cr = canvas.context();
    let _ = cr.save();
    let colour = if let Some(hover) = hover {
        hover.colour.with_alpha(1.0)
    } else {
        colour
    };
    // Gtk snapshots Cairo drawing areas through a logical-resolution recording surface.
    if let Ok(recording) = cairo::RecordingSurface::create(
        cairo::Content::ColorAlpha,
        Some(cairo::Rectangle::new(
            rect.x,
            rect.y,
            rect.width,
            rect.height,
        )),
    ) && let Ok(rec_cr) = cairo::Context::new(&recording)
    {
        if let Some(hover) = hover {
            let glow_colour = hover.glow;
            let glow_radius = rect.width / 2.0;
            let cx = rect.x + rect.width / 2.0;
            let cy = rect.y + rect.height / 2.0;
            let glow = cairo::RadialGradient::new(cx, cy, 0.5, cx, cy, glow_radius);
            let alpha = palette.glow_alpha;
            glow.add_color_stop_rgba(0.0, glow_colour.r, glow_colour.g, glow_colour.b, alpha);
            glow.add_color_stop_rgba(
                0.6,
                glow_colour.r,
                glow_colour.g,
                glow_colour.b,
                alpha * 0.36,
            );
            glow.add_color_stop_rgba(1.0, glow_colour.r, glow_colour.g, glow_colour.b, 0.0);
            let _ = rec_cr.set_source(&glow);
            rec_cr.new_path();
            rec_cr.arc(cx, cy, glow_radius, 0.0, std::f64::consts::TAU);
            let _ = rec_cr.fill();
        }
        rec_cr.set_font_options(&options);
        rec_cr.select_font_face(
            &style.font_family,
            cairo::FontSlant::Normal,
            cairo::FontWeight::Normal,
        );
        rec_cr.set_font_size(size);
        if let Ok(extents) = rec_cr.text_extents(glyph) {
            let cx = rect.x + rect.width / 2.0;
            let cy = rect.y + rect.height / 2.0;
            rec_cr.move_to(
                cx - extents.width() / 2.0 - extents.x_bearing(),
                cy - extents.height() / 2.0 - extents.y_bearing(),
            );
            rec_cr.set_source_rgba(colour.r, colour.g, colour.b, colour.a.min(1.0));
            let _ = rec_cr.show_text(glyph);
        }
        let _ = cr.set_source_surface(&recording, 0.0, 0.0);
        let _ = cr.paint();
    }
    let _ = cr.restore();
}

pub(super) fn draw_session_row(
    canvas: &Canvas,
    layout: &CardLayout,
    state: &LoginCardState,
    palette: &GreeterPalette,
    hovered: Option<WidgetId>,
) {
    if let Some(rect) = layout.sessions_empty {
        let style = style_for(palette, STATUS_SIZE, palette.text, TextStyleWeight::Normal);
        draw_text_at(canvas, rect, "No sessions available", &style, false);
        return;
    }
    let style = style_for(palette, SESSION_SIZE, palette.text, TextStyleWeight::Bold);
    for (index, rect) in layout.session_buttons.iter().enumerate() {
        let selected = state.selected_session == Some(index);
        let hovered_button = hovered == Some(WidgetId(ID_SESSION_BASE + index as u64));
        let fill = if selected || hovered_button {
            crate::theme::blend(palette.row_active, palette.glass)
        } else {
            palette.glass
        };
        let radii = CornerRadii::uniform(SESSION_RADIUS);
        canvas.fill_rounded_rect(*rect, radii, fill);
        let border = if selected {
            palette.accent
        } else {
            palette.row
        };
        canvas.fill_gsk_border(*rect, radii, 1.0, border);
        if let Some(session) = state.sessions.get(index) {
            // Gtk centres the label inside the integer-pixel content box.
            let content_x = rect.x + 1.0 + SESSION_PAD_X;
            let content_y = rect.y + 1.0 + SESSION_PAD_Y;
            let content_w = (rect.width - 2.0 - SESSION_PAD_X * 2.0).max(0.0);
            let content_h = (rect.height - 2.0 - SESSION_PAD_Y * 2.0).max(0.0);
            let mut fitted = style.clone();
            fitted.wrap_width = Some(content_w);
            let layout = canvas.pango_layout_logical(&session.name, &fitted);
            let metrics = canvas.layout_metrics(&layout);
            let x = content_x + ((content_w - metrics.logical_width) / 2.0).floor().max(0.0);
            let y = content_y
                + ((content_h - metrics.logical_height) / 2.0)
                    .floor()
                    .max(0.0);
            canvas.draw_layout(x, y, &layout);
        }
    }
}

/// Paint one card into a scene positioned inside `screen`.
pub fn draw_card(canvas: &Canvas, scene: &ScreenScene<'_>, layout: &CardLayout) {
    draw_lock_background(canvas, scene);
    let card_scene = &scene.card;
    let state = card_scene.state;
    let palette = card_scene.palette;
    let settings = card_scene.settings;
    let shadow = palette.shadow;
    let shadow_offset = palette.shadow_offset;
    let reveal = card_scene.unlocking.clamp(0.0, 1.0);
    let body_alpha = 1.0 - reveal * 0.6;

    if let (Some(time_rect), Some(date_rect)) = (layout.clock_time, layout.clock_date) {
        let time_style = style_for(palette, TIME_SIZE, palette.text, TextStyleWeight::Bold);
        let date_style = style_for(
            palette,
            DATE_SIZE,
            Paint::new(230.0 / 255.0, 230.0 / 255.0, 230.0 / 255.0, 0.95),
            TextStyleWeight::Normal,
        );
        let draw_clock = |target: &Canvas| {
            draw_shadowed_line(
                target,
                time_rect,
                &card_scene.clock_time,
                &time_style,
                shadow,
                shadow_offset,
                true,
            );
            draw_shadowed_line(
                target,
                date_rect,
                &card_scene.clock_date,
                &date_style,
                shadow,
                shadow_offset,
                true,
            );
        };
        if body_alpha >= 1.0 {
            draw_clock(canvas);
        } else {
            canvas.paint_group(body_alpha, draw_clock);
        }
    }

    draw_card_fields(canvas, layout, card_scene, palette);

    if let Some(status) = &state.status {
        draw_card_status(canvas, layout, status, palette, shadow, shadow_offset);
    }

    if settings.session_picker_visible && !state.lock_mode {
        draw_session_row(canvas, layout, state, palette, card_scene.hovered);
    }

    if let Some(strip) = &scene.strip {
        let width = strip.row_width();
        let x = ((scene.width - width) / 2.0).max(0.0);
        let y = (scene.height - strip.margin_bottom - strip.height()).max(0.0);
        draw_strip(canvas, strip, x, y);
    }
}

fn draw_lock_background(canvas: &Canvas, scene: &ScreenScene<'_>) {
    if !scene.lock_background {
        return;
    }
    let glass = scene.card.palette.glass;
    let painted = scene.wallpaper_path.and_then(|path| {
        let surface = load_still(path).ok()?;
        let source_width = f64::from(surface.width());
        let source_height = f64::from(surface.height());
        if source_width <= 0.0 || source_height <= 0.0 {
            return None;
        }
        let scale = (scene.width / source_width).max(scene.height / source_height);
        let crop_width = (scene.width / scale).min(source_width);
        let crop_height = (scene.height / scale).min(source_height);
        let source = Rect::new(
            (source_width - crop_width) / 2.0,
            (source_height - crop_height) / 2.0,
            crop_width,
            crop_height,
        );
        paint_image_region(
            canvas,
            &surface,
            source,
            Rect::new(0.0, 0.0, scene.width, scene.height),
            1.0,
        );
        canvas.fill_rect(
            Rect::new(0.0, 0.0, scene.width, scene.height),
            Paint::new(0.0, 0.0, 0.0, 0.25),
        );
        Some(())
    });
    if painted.is_none() {
        let round = |value: f64| (value.clamp(0.0, 1.0) * 255.0).round() / 255.0;
        canvas.fill_rect(
            Rect::new(0.0, 0.0, scene.width, scene.height),
            Paint::new(round(glass.r), round(glass.g), round(glass.b), 1.0),
        );
    }
}

fn draw_card_fields(
    canvas: &Canvas,
    layout: &CardLayout,
    card_scene: &CardScene<'_>,
    palette: &GreeterPalette,
) {
    let state = card_scene.state;
    let field_accent = palette.field_accent();
    let focused = |focus: CardFocus, target: CardFocus| focus == target && !state.busy;
    if let Some(user_rect) = layout.user_field {
        draw_field(
            canvas,
            user_rect,
            palette,
            field_accent,
            focused(card_scene.focus, CardFocus::User),
        );
        entry_text(
            canvas,
            user_rect,
            palette,
            &EntrySpec {
                text: state.user.text(),
                placeholder: "Username",
                size: ENTRY_SIZE,
                colour: palette.text,
                focused: focused(card_scene.focus, CardFocus::User),
                cursor_chars: state.user.cursor(),
                selection: state.user.selection(),
            },
        );
    }
    draw_field(
        canvas,
        layout.password_field,
        palette,
        field_accent,
        focused(card_scene.focus, CardFocus::Password),
    );
    let password_text = if card_scene.password_visible {
        state.password.text().to_string()
    } else {
        state.password.visible_text()
    };
    let password_colour = if state.error_state {
        palette.danger
    } else {
        palette.text
    };
    entry_text(
        canvas,
        layout.password_field,
        palette,
        &EntrySpec {
            text: &password_text,
            placeholder: "Password",
            size: ENTRY_SIZE,
            colour: password_colour,
            focused: focused(card_scene.focus, CardFocus::Password),
            cursor_chars: state.password.cursor(),
            selection: state.password.selection(),
        },
    );
    let white = Paint::new(1.0, 1.0, 1.0, 1.0);
    draw_glyph_box(
        canvas,
        layout.eye,
        if card_scene.password_visible {
            EYE_SHOWN_GLYPH
        } else {
            EYE_HIDDEN_GLYPH
        },
        EYE_SIZE,
        palette.muted_text.with_alpha(0.9),
        (card_scene.hovered == Some(WidgetId(ID_EYE))).then_some(GlyphHover {
            colour: white,
            glow: white,
        }),
        palette,
    );
    draw_glyph_box(
        canvas,
        layout.submit,
        SUBMIT_GLYPH,
        SUBMIT_SIZE,
        palette.text.with_alpha(0.85),
        (card_scene.hovered == Some(WidgetId(ID_SUBMIT))).then_some(GlyphHover {
            colour: palette.text,
            glow: field_accent,
        }),
        palette,
    );
}

fn draw_card_status(
    canvas: &Canvas,
    layout: &CardLayout,
    status: &crate::login::StatusMessage,
    palette: &GreeterPalette,
    shadow: Paint,
    shadow_offset: f64,
) {
    let is_error = status.kind == StatusKind::Error;
    let colour = if is_error {
        palette.danger
    } else {
        palette.text.with_alpha(0.95)
    };
    let style = style_for(palette, STATUS_SIZE, colour, TextStyleWeight::Normal);
    let mut layout_text = status.text.clone();
    if let Some(detail) = &status.detail {
        layout_text.push('\n');
        layout_text.push_str(detail);
    }
    let text_height = measure_text(&layout_text, &style, Some(layout.status.width))
        .1
        .round();
    let offset_y = ((layout.status.height - text_height) / 2.0)
        .floor()
        .max(0.0);
    let status_rect = Rect::new(
        layout.status.x,
        layout.status.y + offset_y,
        layout.status.width,
        text_height,
    );
    draw_shadowed_line(
        canvas,
        status_rect,
        &layout_text,
        &style,
        shadow,
        shadow_offset,
        true,
    );
}
