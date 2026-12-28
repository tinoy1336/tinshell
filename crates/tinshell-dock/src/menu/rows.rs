//! Menu row layout and painting.
use super::*;

fn draw_menu_row_fill(
    canvas: &Canvas,
    config: &DockConfig,
    row_rect: Rect,
    active: bool,
    hovered: bool,
) {
    let menu = &config.appearance.menu;
    if active || hovered {
        let fill = if active {
            menu.row_active
        } else {
            menu.row_highlight
        };
        let col = paint(fill, fill.alpha.min(1.0));
        let cap_radius = 10.0_f64.min(menu.row_height / 2.0);
        draw_recorded(
            canvas,
            row_rect.x,
            row_rect.y,
            row_rect.width,
            row_rect.height,
            |cr| {
                rounded_path(
                    cr,
                    2.0,
                    2.0,
                    row_rect.width - 4.0,
                    row_rect.height - 4.0,
                    cap_radius,
                );
                cr.set_source_rgba(col.r, col.g, col.b, col.a);
                let _ = cr.fill();
            },
        );
    }
}

pub(super) struct MenuRowSpec<'a> {
    emoji: &'a Option<String>,
    text: &'a str,
    status: &'a Status,
    muted: bool,
    action: &'a Option<String>,
    status_role: Role,
    row_hovered: bool,
    row_active: bool,
    clip_runs: bool,
    spinner_angle: f64,
}

pub(super) fn draw_menu_row(
    canvas: &Canvas,
    config: &DockConfig,
    row_rect: Rect,
    spec: &MenuRowSpec<'_>,
) {
    let MenuRowSpec {
        emoji,
        text,
        muted,
        row_hovered,
        clip_runs,
        spinner_angle,
        ..
    } = *spec;
    let menu = &config.appearance.menu;
    let spinner_glyph = &config.appearance.icons.menu_spinner;
    let text_colour = colour(config, if muted { Role::Muted } else { Role::Text });
    let glyph_size = menu.emoji_size;
    let content_left = row_rect.x + ROW_L;
    let content_right = row_rect.right() - ROW_R;
    let mut cursor = content_left;
    if let Some(emoji) = emoji {
        let box_rect = Rect::new(
            cursor,
            row_rect.y + (row_rect.height - glyph_size) / 2.0,
            glyph_size,
            glyph_size,
        );
        let angle = if emoji == spinner_glyph {
            spinner_angle
        } else {
            0.0
        };
        draw_glyph_box_rotated(
            canvas,
            config,
            &GlyphBox {
                rect: box_rect,
                text: emoji,
                size: glyph_size,
                colour: text_colour,
                alpha: glyph_alpha(
                    config,
                    if muted { Role::Muted } else { Role::Text },
                    row_hovered,
                ),
                angle,
            },
        );
        cursor += glyph_size + 14.0;
    }
    let right = draw_menu_row_trailing(canvas, config, row_rect, content_right, spec);
    let max_width = (right - 10.0 - cursor).max(0.0);
    draw_label_centered(
        canvas,
        config,
        &CenteredLabel {
            x: cursor,
            row: row_rect,
            text,
            size: menu.font_size,
            colour: paint(text_colour, text_colour.alpha.min(1.0)),
            max_width: Some(max_width),
            clip_runs,
        },
    );
}

fn draw_menu_row_trailing(
    canvas: &Canvas,
    config: &DockConfig,
    row_rect: Rect,
    content_right: f64,
    spec: &MenuRowSpec<'_>,
) -> f64 {
    let MenuRowSpec {
        status,
        action,
        muted,
        row_hovered,
        row_active,
        status_role,
        clip_runs,
        spinner_angle,
        ..
    } = *spec;
    let menu = &config.appearance.menu;
    let spinner_glyph = &config.appearance.icons.menu_spinner;
    let text_colour = colour(config, if muted { Role::Muted } else { Role::Text });
    let glyph_size = menu.emoji_size;
    // Trailing layout is computed from the right edge inward.
    let mut right = content_right;
    match status {
        Status::None => {}
        Status::Glyph(glyph) => {
            let margin_end = (12.0 - status_box_width() / 2.0).max(0.0).round();
            let box_rect = Rect::new(
                right - margin_end - status_box_width(),
                row_rect.y + (row_rect.height - glyph_size) / 2.0,
                status_box_width(),
                glyph_size,
            );
            let angle = if glyph == spinner_glyph {
                spinner_angle
            } else {
                0.0
            };
            draw_glyph_box_rotated(
                canvas,
                config,
                &GlyphBox {
                    rect: box_rect,
                    text: glyph,
                    size: glyph_size,
                    colour: text_colour,
                    alpha: glyph_alpha(
                        config,
                        if muted { Role::Muted } else { Role::Text },
                        row_hovered,
                    ),
                    angle,
                },
            );
            right = box_rect.x;
        }
        Status::Label(value) => {
            let right_edge = right;
            let x = right_aligned_label_x(canvas, config, right_edge, value, menu.font_size);
            let status_colour = if row_hovered && !row_active && status_role == Role::Muted {
                colour(config, Role::Text)
            } else {
                colour(config, status_role)
            };
            draw_label_centered(
                canvas,
                config,
                &CenteredLabel {
                    x,
                    row: row_rect,
                    text: value,
                    size: menu.font_size,
                    colour: paint(status_colour, status_colour.alpha.min(1.0)),
                    max_width: None,
                    clip_runs,
                },
            );
            right = x;
        }
    }
    if let Some(glyph) = action {
        let margin_end = if matches!(status, Status::None) {
            0.0
        } else {
            8.0
        };
        let box_rect = Rect::new(
            right - margin_end - ACTION_BOX,
            row_rect.y + (row_rect.height - ACTION_BOX) / 2.0,
            ACTION_BOX,
            ACTION_BOX,
        );
        let rest = colour(config, Role::Muted);
        draw_glyph_box(
            canvas,
            config,
            box_rect,
            glyph,
            menu.emoji_size,
            rest,
            rest.alpha.min(1.0),
        );
        right = box_rect.x;
    }
    right
}

pub(super) struct InlineEntryWindow {
    label_layout: tinshell_ui::pango::Layout,
    label_x: f64,
    field_x: f64,
    field_w: f64,
    content_right: f64,
}

pub(super) fn inline_entry_window(
    canvas: &Canvas,
    config: &DockConfig,
    row_rect: Rect,
    label: &str,
) -> InlineEntryWindow {
    let menu = &config.appearance.menu;
    let content_left = row_rect.x + ROW_L;
    let content_right = row_rect.right() - ROW_R;
    let leading_paint = paint(menu.text, menu.text.alpha.min(1.0));
    let label_layout = label_layout(canvas, config, label, menu.font_size, leading_paint);
    let metrics = canvas.layout_metrics(&label_layout);
    let margin_start = (12.0 - metrics.ink_x - metrics.ink_width / 2.0)
        .max(0.0)
        .round();
    let label_x = content_left + margin_start;
    let field_x = label_x + metrics.logical_width + 12.0;
    let field_w = (content_right - field_x).max(0.0);
    InlineEntryWindow {
        label_layout,
        label_x,
        field_x,
        field_w,
        content_right,
    }
}

pub(super) fn inline_entry_text_layout(
    canvas: &Canvas,
    config: &DockConfig,
    row_rect: Rect,
    label: &str,
    value: &str,
    cursor: Option<usize>,
) -> (String, tinshell_ui::pango::Layout, f64, Rect) {
    let menu = &config.appearance.menu;
    let window = inline_entry_window(canvas, config, row_rect, label);
    let field = Rect::new(window.field_x, row_rect.y, window.field_w, row_rect.height);
    let shown = value.to_string();
    let mut plain_style =
        TextStyle::new(menu.font_size, paint(menu.text, menu.text.alpha.min(1.0)));
    plain_style.family = config.fonts.family.clone();
    let total_metrics = canvas.layout_metrics(&canvas.pango_layout_logical(&shown, &plain_style));
    let prefix_count = cursor
        .unwrap_or_else(|| shown.chars().count())
        .min(shown.chars().count());
    let prefix: String = shown.chars().take(prefix_count).collect();
    let prefix_width = canvas
        .layout_metrics(&canvas.pango_layout_logical(&prefix, &plain_style))
        .logical_width;
    let scroll =
        tinshell_ui::entry_scroll_offset(total_metrics.logical_width, window.field_w, prefix_width);
    let mut layout_style = plain_style;
    if scroll > 0.0 {
        layout_style.wrap_width = None;
    } else {
        layout_style.wrap_width = Some(window.field_w);
    }
    let layout = canvas.pango_layout_logical(&shown, &layout_style);
    let metrics = canvas.layout_metrics(&layout);
    let value_x = if scroll > 0.0 {
        window.field_x - scroll
    } else {
        (window.content_right - metrics.logical_width).max(window.field_x)
    };
    (shown, layout, value_x, field)
}

/// Field rectangle in surface coordinates for an inline entry row.
pub(crate) fn inline_entry_field_rect(
    canvas: &Canvas,
    config: &DockConfig,
    row_rect: Rect,
    label: &str,
) -> Rect {
    let window = inline_entry_window(canvas, config, row_rect, label);
    Rect::new(window.field_x, row_rect.y, window.field_w, row_rect.height)
}

/// Character index under a surface x for a screengrab inline entry.
pub(crate) fn inline_entry_index_at_x(
    canvas: &Canvas,
    config: &DockConfig,
    row_rect: Rect,
    label: &str,
    value: &str,
    cursor: Option<usize>,
    x: f64,
) -> usize {
    if value.is_empty() {
        return 0;
    }
    let (shown, layout, value_x, _) =
        inline_entry_text_layout(canvas, config, row_rect, label, value, cursor);
    tinshell_ui::layout_index_at_x(&layout, &shown, x - value_x)
}

/// Surface x of one character boundary in a screengrab inline entry.
#[cfg(test)]
pub(crate) fn inline_entry_char_x(
    canvas: &Canvas,
    config: &DockConfig,
    row_rect: Rect,
    label: &str,
    value: &str,
    cursor: Option<usize>,
    index: usize,
) -> f64 {
    let (shown, layout, value_x, _) =
        inline_entry_text_layout(canvas, config, row_rect, label, value, cursor);
    value_x + tinshell_ui::layout_caret_x(&layout, &shown, index.min(shown.chars().count()))
}

pub(super) fn password_entry_text_layout(
    canvas: &Canvas,
    config: &DockConfig,
    row_rect: Rect,
    value: &str,
    visible: bool,
    cursor: Option<usize>,
) -> (String, tinshell_ui::pango::Layout, f64) {
    let menu = &config.appearance.menu;
    let field = password_entry_field_rect(row_rect, config);
    let shown = if value.is_empty() {
        String::new()
    } else if visible {
        value.to_string()
    } else {
        "•".repeat(value.chars().count())
    };
    let mut plain_style =
        TextStyle::new(menu.font_size, paint(menu.text, menu.text.alpha.min(1.0)));
    plain_style.family = config.fonts.family.clone();
    plain_style.letter_spacing = 3.0;
    let total_metrics = canvas.layout_metrics(&canvas.pango_layout_logical(&shown, &plain_style));
    let prefix_count = cursor
        .unwrap_or_else(|| shown.chars().count())
        .min(shown.chars().count());
    let prefix: String = shown.chars().take(prefix_count).collect();
    let prefix_metrics = canvas.layout_metrics(&canvas.pango_layout_logical(&prefix, &plain_style));
    let scroll = tinshell_ui::entry_scroll_offset(
        total_metrics.logical_width,
        field.width,
        prefix_metrics.logical_width,
    );
    let mut style = plain_style;
    style.ellipsize = true;
    style.wrap_width = Some(field.width);
    if scroll > 0.0 {
        style.wrap_width = None;
        style.ellipsize = false;
    }
    let layout = canvas.pango_layout_logical(&shown, &style);
    (shown, layout, field.x - scroll)
}

/// Character index under a surface x for the wifi password entry.
pub(crate) fn password_entry_index_at_x(
    canvas: &Canvas,
    config: &DockConfig,
    row_rect: Rect,
    value: &str,
    visible: bool,
    cursor: Option<usize>,
    x: f64,
) -> usize {
    if value.is_empty() {
        return 0;
    }
    let (shown, layout, origin) =
        password_entry_text_layout(canvas, config, row_rect, value, visible, cursor);
    tinshell_ui::layout_index_at_x(&layout, &shown, x - origin)
}

/// Surface x of one character boundary in the wifi password entry.
#[cfg(test)]
pub(crate) fn password_entry_char_x(
    canvas: &Canvas,
    config: &DockConfig,
    row_rect: Rect,
    value: &str,
    visible: bool,
    cursor: Option<usize>,
    index: usize,
) -> f64 {
    let (shown, layout, origin) =
        password_entry_text_layout(canvas, config, row_rect, value, visible, cursor);
    origin + tinshell_ui::layout_caret_x(&layout, &shown, index.min(shown.chars().count()))
}

pub(super) struct InlineEntrySpec<'a> {
    label: &'a str,
    _label_is_emoji: bool,
    value: &'a str,
    placeholder: Option<&'a str>,
    hovered: bool,
    focused: bool,
    cursor: Option<usize>,
    selection: Option<(usize, usize)>,
}

pub(super) fn draw_inline_entry_row(
    canvas: &Canvas,
    config: &DockConfig,
    row_rect: Rect,
    spec: &InlineEntrySpec<'_>,
) {
    let InlineEntrySpec {
        label,
        _label_is_emoji,
        value,
        placeholder,
        hovered,
        focused,
        cursor,
        selection,
    } = *spec;
    let menu = &config.appearance.menu;
    let InlineEntryWindow {
        label_layout: layout,
        label_x,
        field_x,
        field_w,
        content_right,
    } = inline_entry_window(canvas, config, row_rect, label);
    let (_, pixel_h) = canvas.layout_pixel_size(&layout);
    let label_y = row_rect.y + ((row_rect.height - f64::from(pixel_h)) / 2.0).floor();
    canvas.draw_layout(label_x, label_y, &layout);
    let value_colour = if hovered { menu.text } else { menu.muted_text };
    let value_alpha = value_colour.alpha.min(1.0);
    let value_style =
        TextStyle::new(menu.font_size, paint(value_colour, value_alpha)).with_wrap_width(field_w);
    let mut value_style = value_style;
    value_style.family = config.fonts.family.clone();
    let empty = value.is_empty();
    let shown = if empty {
        placeholder.unwrap_or("")
    } else {
        value
    };
    let mut plain_style = value_style.clone();
    plain_style.wrap_width = None;
    let total_metrics = canvas.layout_metrics(&canvas.pango_layout_logical(shown, &plain_style));
    let prefix_count = cursor.unwrap_or_else(|| shown.chars().count());
    let prefix: String = shown.chars().take(prefix_count).collect();
    let prefix_width = canvas
        .layout_metrics(&canvas.pango_layout_logical(&prefix, &plain_style))
        .logical_width;
    let scroll = if empty {
        0.0
    } else {
        tinshell_ui::entry_scroll_offset(total_metrics.logical_width, field_w, prefix_width)
    };
    let mut layout_style = value_style.clone();
    if scroll > 0.0 {
        layout_style.wrap_width = None;
    }
    let value_layout = canvas.pango_layout_logical(shown, &layout_style);
    let metrics = canvas.layout_metrics(&value_layout);
    let (_, pixel_h) = canvas.layout_pixel_size(&value_layout);
    let value_y = row_rect.y + ((row_rect.height - f64::from(pixel_h)) / 2.0).floor();
    let value_x = if scroll > 0.0 {
        field_x - scroll
    } else {
        (content_right - metrics.logical_width).max(field_x)
    };
    let cr = canvas.context();
    let _ = cr.save();
    if scroll > 0.0 {
        cr.rectangle(field_x, row_rect.y, field_w, row_rect.height);
        cr.clip();
    }
    // Gtk paints the value, then the selection band over it, then the value
    // again inside the selection clip.
    canvas.draw_layout(value_x, value_y, &value_layout);
    if focused {
        let sel_h = (metrics.logical_height - 0.2).ceil();
        let band = Paint::new(51.0 / 255.0, 131.0 / 255.0, 228.0 / 255.0, 76.0 / 255.0);
        if !empty && let Some((start, end)) = selection {
            if start == 0 && end == value.chars().count() {
                canvas.fill_rect(
                    Rect::new(value_x, value_y, metrics.logical_width.round(), sel_h),
                    band,
                );
                canvas.draw_layout(value_x, value_y, &value_layout);
            } else {
                let prefix_width = |count: usize| {
                    let prefix: String = value.chars().take(count).collect();
                    let prefix_layout = canvas.pango_layout_logical(&prefix, &layout_style);
                    canvas.layout_metrics(&prefix_layout).logical_width
                };
                let x0 = value_x + prefix_width(start);
                let x1 = value_x + prefix_width(end);
                let width = (x1 - x0).max(0.0);
                canvas.fill_rect(Rect::new(x0, value_y, width, sel_h), band);
                canvas.draw_layout_clipped(
                    value_x,
                    value_y,
                    tinshell_draw::Rect::new(x0, value_y, width, sel_h),
                    &value_layout,
                );
            }
        } else if !empty && let Some(index) = cursor {
            let prefix: String = value.chars().take(index).collect();
            let prefix_layout = canvas.pango_layout_logical(&prefix, &value_style);
            let caret_x = value_x + canvas.layout_metrics(&prefix_layout).logical_width;
            tinshell_draw::caret::draw(
                canvas,
                Rect::new(caret_x, value_y, 1.0, metrics.logical_height),
                paint(menu.text, menu.text.alpha.min(1.0)),
                1.0,
            );
        }
    }
    let _ = cr.restore();
}

/// Draws a layout one glyph run at a time, each clipped to its ink box, so
/// each run keeps the rounded box edge Gtk's text node bounds give it.
pub(super) fn draw_layout_by_runs(
    canvas: &Canvas,
    x: f64,
    y: f64,
    layout: &tinshell_ui::pango::Layout,
) {
    let scale = 1.0 / f64::from(tinshell_ui::pango::SCALE);
    let mut iter = layout.iter();
    loop {
        let (ink, _) = iter.run_extents();
        if ink.width() > 0 {
            let x0 = x + f64::from(ink.x()) * scale;
            let y0 = y + f64::from(ink.y()) * scale;
            let w = f64::from(ink.width()) * scale;
            let h = f64::from(ink.height()) * scale;
            canvas.draw_layout_clipped(x, y, tinshell_draw::Rect::new(x0, y0, w, h), layout);
        }
        if !iter.next_run() {
            break;
        }
    }
}

pub(super) fn draw_glyph_glow(canvas: &Canvas, rect: Rect, colour: ConfigColour, core_alpha: f64) {
    draw_recorded(canvas, rect.x, rect.y, rect.width, rect.height, |cr| {
        let radius = rect.width / 2.0;
        let gradient = cairo::RadialGradient::new(radius, radius, 0.5, radius, radius, radius);
        gradient.add_color_stop_rgba(0.0, colour.rgb[0], colour.rgb[1], colour.rgb[2], core_alpha);
        gradient.add_color_stop_rgba(
            0.6,
            colour.rgb[0],
            colour.rgb[1],
            colour.rgb[2],
            core_alpha * 0.36,
        );
        gradient.add_color_stop_rgba(1.0, colour.rgb[0], colour.rgb[1], colour.rgb[2], 0.0);
        let _ = cr.set_source(&gradient);
        cr.arc(radius, radius, radius, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
    });
}

pub(super) struct PasswordEntrySpec<'a> {
    placeholder: &'a str,
    eye: &'a str,
    value: &'a str,
    focused: bool,
    visible: bool,
    cursor: Option<usize>,
    eye_hovered: bool,
}

pub(super) fn draw_password_entry_row(
    canvas: &Canvas,
    config: &DockConfig,
    row_rect: Rect,
    spec: &PasswordEntrySpec<'_>,
) {
    let PasswordEntrySpec {
        placeholder,
        eye,
        value,
        focused,
        visible,
        cursor,
        eye_hovered,
    } = *spec;
    let menu = &config.appearance.menu;
    let eye_rect = password_eye_rect(row_rect, config);
    let entry_left = row_rect.x + ROW_L;
    let entry_right = eye_rect.x - 8.0 - ROW_R;
    let entry_width = (entry_right - entry_left).max(0.0);
    let text_colour = paint(menu.text, menu.text.alpha.min(1.0));
    let mut style = TextStyle::new(menu.font_size, text_colour).with_wrap_width(entry_width);
    style.family = config.fonts.family.clone();
    style.ellipsize = true;
    style.letter_spacing = 3.0;
    let shown: String = if value.is_empty() {
        placeholder.to_string()
    } else if visible {
        value.to_string()
    } else {
        "•".repeat(value.chars().count())
    };
    let mut plain_style = style.clone();
    plain_style.wrap_width = None;
    plain_style.ellipsize = false;
    let total_metrics = canvas.layout_metrics(&canvas.pango_layout_logical(&shown, &plain_style));
    let prefix_count = cursor.unwrap_or_else(|| shown.chars().count());
    let prefix: String = shown.chars().take(prefix_count).collect();
    let prefix_metrics = canvas.layout_metrics(&canvas.pango_layout_logical(&prefix, &plain_style));
    let scroll = tinshell_ui::entry_scroll_offset(
        total_metrics.logical_width,
        entry_width,
        prefix_metrics.logical_width,
    );
    let mut layout_style = style.clone();
    if scroll > 0.0 {
        layout_style.wrap_width = None;
        layout_style.ellipsize = false;
    }
    let layout = canvas.pango_layout_logical(&shown, &layout_style);
    let (_, pixel_h) = canvas.layout_pixel_size(&layout);
    let y = row_rect.y + ((row_rect.height - f64::from(pixel_h)) / 2.0).floor();
    let placeholder_alpha = if value.is_empty() { 0.55 } else { 1.0 };
    let cr = canvas.context();
    let _ = cr.save();
    if scroll > 0.0 {
        cr.rectangle(entry_left, row_rect.y, entry_width, row_rect.height);
        cr.clip();
    }
    canvas.paint_group(placeholder_alpha, |group| {
        draw_layout_by_runs(group, entry_left - scroll, y, &layout);
    });
    if focused {
        let metrics = canvas.layout_metrics(&layout);
        let caret_x = entry_left + prefix_metrics.logical_width - scroll + 1.0;
        tinshell_draw::caret::draw(
            canvas,
            Rect::new(caret_x, y, 1.0, metrics.logical_height),
            Paint::new(1.0, 1.0, 1.0, 0.85),
            1.0,
        );
    }
    let _ = cr.restore();
    let rest = colour(config, Role::Muted);
    let (eye_colour, eye_alpha) = if eye_hovered {
        draw_glyph_glow(
            canvas,
            eye_rect,
            colour(config, Role::Accent),
            menu.glow_alpha,
        );
        (colour(config, Role::Text), 1.0)
    } else {
        (rest, rest.alpha.min(1.0))
    };
    draw_glyph_box(
        canvas,
        config,
        eye_rect,
        eye,
        menu.emoji_size,
        eye_colour,
        eye_alpha,
    );
}

pub(super) fn draw_row(
    canvas: &Canvas,
    config: &DockConfig,
    row_rect: Rect,
    row: &Row,
    clip_runs: bool,
    spinner_angle: f64,
) {
    match &row.kind {
        RowKind::Menu {
            emoji,
            text,
            status,
            muted,
            active,
            action,
            status_role,
        } => draw_menu_kind_row(
            canvas,
            config,
            row_rect,
            &MenuRowSpec {
                emoji,
                text,
                status,
                muted: *muted,
                action,
                status_role: *status_role,
                row_hovered: row.hovered,
                row_active: *active,
                clip_runs,
                spinner_angle,
            },
        ),
        RowKind::Info { text, role } => {
            draw_info_row(canvas, config, row_rect, text, *role, clip_runs)
        }
        RowKind::Spinner => draw_spinner_row(canvas, config, row_rect, spinner_angle),
        RowKind::Entry {
            label,
            label_is_emoji,
            value,
            placeholder,
            hovered,
            focused,
            cursor,
            selection,
            ..
        } => draw_inline_entry_row(
            canvas,
            config,
            row_rect,
            &InlineEntrySpec {
                label,
                _label_is_emoji: *label_is_emoji,
                value,
                placeholder: placeholder.as_deref(),
                hovered: row.hovered || *hovered,
                focused: *focused,
                cursor: *cursor,
                selection: *selection,
            },
        ),
        RowKind::PasswordEntry {
            placeholder,
            eye,
            value,
            focused,
            visible,
            cursor,
            eye_hovered,
        } => draw_password_entry_row(
            canvas,
            config,
            row_rect,
            &PasswordEntrySpec {
                placeholder,
                eye,
                value,
                focused: *focused,
                visible: *visible,
                cursor: *cursor,
                eye_hovered: *eye_hovered,
            },
        ),
    }
}

fn draw_menu_kind_row(
    canvas: &Canvas,
    config: &DockConfig,
    row_rect: Rect,
    spec: &MenuRowSpec<'_>,
) {
    draw_menu_row_fill(canvas, config, row_rect, spec.row_active, spec.row_hovered);
    draw_menu_row(canvas, config, row_rect, spec);
}

fn draw_info_row(
    canvas: &Canvas,
    config: &DockConfig,
    row_rect: Rect,
    text: &str,
    role: Role,
    clip_runs: bool,
) {
    let menu = &config.appearance.menu;
    let col = colour(config, role);
    draw_label_centered(
        canvas,
        config,
        &CenteredLabel {
            x: row_rect.x + ROW_L,
            row: row_rect,
            text,
            size: menu.font_size,
            colour: paint(col, col.alpha.min(1.0)),
            max_width: Some((row_rect.width - ROW_L).max(0.0)),
            clip_runs,
        },
    );
}

fn draw_spinner_row(canvas: &Canvas, config: &DockConfig, row_rect: Rect, spinner_angle: f64) {
    let glyph_size = 20.0;
    let box_rect = Rect::new(
        row_rect.x + ROW_L,
        row_rect.y + (row_rect.height - glyph_size) / 2.0,
        glyph_size,
        glyph_size,
    );
    let accent = colour(config, Role::Accent);
    draw_glyph_box_rotated(
        canvas,
        config,
        &GlyphBox {
            rect: box_rect,
            text: &config.appearance.icons.menu_spinner,
            size: glyph_size,
            colour: accent,
            alpha: accent.alpha.min(1.0),
            angle: spinner_angle,
        },
    );
}
