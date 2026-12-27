//! Dock menu and capture overlay rendering.

use std::hash::{Hash, Hasher};

use cairo::{FontSlant, FontWeight};
use tinshell_draw::{Canvas, Paint, Rect, TextStyle};
use tinshell_ui::scroll::{ScrollState, Scrollbar};
use tinshell_ui::{HeadlessSurface, RenderTarget, TextBuffer, UiError};

use crate::config::{ConfigColour, DockConfig};

pub(crate) const SHELL_WIDTH: f64 = 560.0;
pub(crate) const SHELL_HEIGHT: f64 = 296.0;
const ROW_L: f64 = 14.0;
pub(crate) const ROW_R: f64 = 18.0;
pub(crate) const ACTION_BOX: f64 = 24.0;
#[cfg(test)]
const CAPTURE_WIDTH: f64 = 142.0;
#[cfg(test)]
const CAPTURE_HEIGHT: f64 = 40.0;
pub(crate) const OVERLAY_BUTTON: f64 = 32.0;
pub(crate) const OVERLAY_GAP: f64 = 2.0;
pub(crate) const OVERLAY_PAD: f64 = 4.0;
pub(crate) const ROW_HEIGHT: f64 = 40.0;
pub(crate) const MENU_PAD: f64 = 8.0;
const MENU_OVERFLOW_GUTTER: f64 = 2.0;

pub(crate) fn password_eye_rect(row_rect: Rect, config: &DockConfig) -> Rect {
    let size = config.appearance.menu.emoji_size;
    let content_right = row_rect.right() - ROW_R;
    Rect::new(
        content_right - size,
        row_rect.y + (row_rect.height - size) / 2.0,
        size,
        size,
    )
}

pub(crate) fn password_entry_field_rect(row_rect: Rect, config: &DockConfig) -> Rect {
    let eye_rect = password_eye_rect(row_rect, config);
    let entry_left = row_rect.x + ROW_L;
    let entry_right = eye_rect.x - 8.0 - ROW_R;
    Rect::new(
        entry_left,
        row_rect.y,
        (entry_right - entry_left).max(0.0),
        row_rect.height,
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    Text,
    Muted,
    Accent,
    Danger,
}

fn colour(config: &DockConfig, role: Role) -> ConfigColour {
    let menu = &config.appearance.menu;
    match role {
        Role::Text => menu.text,
        Role::Muted => menu.muted_text,
        Role::Accent => menu.accent,
        Role::Danger => menu.danger,
    }
}

fn paint(colour: ConfigColour, alpha: f64) -> Paint {
    Paint::new(colour.rgb[0], colour.rgb[1], colour.rgb[2], alpha)
}

fn rounded_path(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    if r <= 0.0 {
        cr.rectangle(x, y, w, h);
        return;
    }
    let rr = r.min(w / 2.0).min(h / 2.0);
    cr.new_path();
    cr.arc(
        x + rr,
        y + rr,
        rr,
        std::f64::consts::PI,
        1.5 * std::f64::consts::PI,
    );
    cr.arc(
        x + w - rr,
        y + rr,
        rr,
        1.5 * std::f64::consts::PI,
        2.0 * std::f64::consts::PI,
    );
    cr.arc(x + w - rr, y + h - rr, rr, 0.0, 0.5 * std::f64::consts::PI);
    cr.arc(
        x + rr,
        y + h - rr,
        rr,
        0.5 * std::f64::consts::PI,
        std::f64::consts::PI,
    );
    cr.close_path();
}

fn draw_recorded(
    canvas: &Canvas,
    origin_x: f64,
    origin_y: f64,
    width: f64,
    height: f64,
    draw: impl FnOnce(&cairo::Context),
) {
    let Ok(recording) = cairo::RecordingSurface::create(
        cairo::Content::ColorAlpha,
        Some(cairo::Rectangle::new(0.0, 0.0, width, height)),
    ) else {
        return;
    };
    let Ok(cr) = cairo::Context::new(&recording) else {
        return;
    };
    draw(&cr);
    let cr = canvas.context();
    let _ = cr.save();
    let _ = cr.set_source_surface(&recording, origin_x, origin_y);
    let _ = cr.paint();
    let _ = cr.restore();
}

fn fill_rounded(canvas: &Canvas, rect: Rect, radius: f64, colour: Paint) {
    draw_recorded(canvas, rect.x, rect.y, rect.width, rect.height, |cr| {
        rounded_path(cr, 0.0, 0.0, rect.width, rect.height, radius);
        cr.set_source_rgba(colour.r, colour.g, colour.b, colour.a);
        let _ = cr.fill();
    });
}

#[derive(Clone)]
pub(crate) enum Status {
    None,
    Glyph(String),
    Label(String),
}

#[derive(Clone)]
pub(crate) enum RowKind {
    Menu {
        emoji: Option<String>,
        text: String,
        status: Status,
        muted: bool,
        active: bool,
        action: Option<String>,
        status_role: Role,
    },
    Info {
        text: String,
        role: Role,
    },
    Spinner,
    Entry {
        label: String,
        label_is_emoji: bool,
        value: String,
        placeholder: Option<String>,
        hovered: bool,
        focused: bool,
        cursor: Option<usize>,
        selection: Option<(usize, usize)>,
    },
    PasswordEntry {
        placeholder: String,
        eye: String,
        value: String,
        focused: bool,
        visible: bool,
        cursor: Option<usize>,
        eye_hovered: bool,
    },
}

#[derive(Clone)]
pub(crate) struct Row {
    pub(crate) kind: RowKind,
    pub(crate) hovered: bool,
}

fn label_layout(
    canvas: &Canvas,
    config: &DockConfig,
    text: &str,
    size: f64,
    colour: Paint,
) -> tinshell_ui::pango::Layout {
    let mut style = TextStyle::new(size, colour);
    style.family = config.fonts.family.clone();
    canvas.pango_layout_logical(text, &style)
}

fn measure_text(canvas: &Canvas, config: &DockConfig, text: &str, size: f64) -> f64 {
    let layout = label_layout(
        canvas,
        config,
        text,
        size,
        Paint::from_rgb8(255, 255, 255, 1.0),
    );
    canvas.layout_metrics(&layout).logical_width.ceil()
}

fn text_advance_width(canvas: &Canvas, config: &DockConfig, text: &str, size: f64) -> f64 {
    let layout = label_layout(
        canvas,
        config,
        text,
        size,
        Paint::from_rgb8(255, 255, 255, 1.0),
    );
    canvas.layout_metrics(&layout).logical_width
}

fn right_aligned_label_x(
    canvas: &Canvas,
    config: &DockConfig,
    right_edge: f64,
    text: &str,
    size: f64,
) -> f64 {
    right_edge - text_advance_width(canvas, config, text, size)
}

#[allow(clippy::too_many_arguments)]
fn draw_label_centered(
    canvas: &Canvas,
    config: &DockConfig,
    x: f64,
    row: Rect,
    text: &str,
    size: f64,
    colour: Paint,
    max_width: Option<f64>,
    clip_runs: bool,
) -> f64 {
    let mut style = TextStyle::new(size, colour);
    style.family = config.fonts.family.clone();
    if let Some(width) = max_width {
        style.wrap_width = Some(width);
        style.ellipsize = true;
    }
    let layout = canvas.pango_layout_logical(text, &style);
    let (_, pixel_h) = canvas.layout_pixel_size(&layout);
    let y = row.y + ((row.height - f64::from(pixel_h)) / 2.0).floor();
    if clip_runs {
        draw_layout_by_runs(canvas, x, y, &layout);
    } else {
        canvas.draw_layout(x, y, &layout);
    }
    canvas.layout_metrics(&layout).logical_width
}

fn draw_glyph_box(
    canvas: &Canvas,
    config: &DockConfig,
    rect: Rect,
    text: &str,
    size: f64,
    colour: ConfigColour,
    alpha: f64,
) {
    draw_glyph_box_rotated(canvas, config, rect, text, size, colour, alpha, 0.0);
}

#[allow(clippy::too_many_arguments)]
fn draw_glyph_box_rotated(
    canvas: &Canvas,
    config: &DockConfig,
    rect: Rect,
    text: &str,
    size: f64,
    colour: ConfigColour,
    alpha: f64,
    angle: f64,
) {
    let family = config.fonts.family.clone();
    draw_recorded(canvas, rect.x, rect.y, rect.width, rect.height, |cr| {
        cr.select_font_face(&family, FontSlant::Normal, FontWeight::Normal);
        cr.set_font_size(size);
        let Ok(ext) = cr.text_extents(text) else {
            return;
        };
        let w = rect.width.min(rect.height);
        let h = w;
        let _ = cr.save();
        if angle.abs() > 0.005 {
            cr.translate(w / 2.0, h / 2.0);
            cr.rotate(angle);
            cr.translate(-w / 2.0, -h / 2.0);
        }
        cr.move_to(
            w / 2.0 - ext.width() / 2.0 - ext.x_bearing(),
            h / 2.0 - ext.height() / 2.0 - ext.y_bearing(),
        );
        cr.set_source_rgba(colour.rgb[0], colour.rgb[1], colour.rgb[2], alpha);
        let _ = cr.show_text(text);
        let _ = cr.restore();
    });
}

fn glyph_alpha(config: &DockConfig, role: Role, hovered: bool) -> f64 {
    if hovered {
        1.0
    } else {
        colour(config, role).alpha.min(1.0)
    }
}

fn status_box_width() -> f64 {
    15.0
}

fn row_trailing_widths(
    canvas: &Canvas,
    config: &DockConfig,
    status: &Status,
    action: bool,
) -> (f64, f64) {
    let font_size = config.appearance.menu.font_size;
    match status {
        Status::None => {
            if action {
                (ACTION_BOX, 0.0)
            } else {
                (0.0, 0.0)
            }
        }
        Status::Glyph(_) => {
            let margin_end = (12.0 - status_box_width() / 2.0).max(0.0).round();
            if action {
                (10.0 + ACTION_BOX + 8.0 + status_box_width(), margin_end)
            } else {
                (10.0 + status_box_width(), margin_end)
            }
        }
        Status::Label(text) => {
            let width = measure_text(canvas, config, text, font_size);
            if action {
                (10.0 + ACTION_BOX + 8.0 + width, 0.0)
            } else {
                (10.0 + width, 0.0)
            }
        }
    }
}

fn natural_row_width(canvas: &Canvas, config: &DockConfig, row: &Row) -> f64 {
    let menu = &config.appearance.menu;
    match &row.kind {
        RowKind::Menu {
            emoji,
            text,
            status,
            action,
            ..
        } => {
            let leading = if emoji.is_some() {
                menu.emoji_size + 14.0
            } else {
                0.0
            };
            let text_w = measure_text(canvas, config, text, menu.font_size);
            let (trailing, _) = row_trailing_widths(canvas, config, status, action.is_some());
            ROW_L + leading + text_w + trailing + ROW_R
        }
        RowKind::Info { text, .. } => ROW_L + measure_text(canvas, config, text, menu.font_size),
        RowKind::Spinner => ROW_L + 20.0,
        RowKind::Entry { label, value, .. } => {
            let leading = measure_text(canvas, config, label, menu.font_size) + 12.0;
            let entry = measure_text(canvas, config, value, menu.font_size);
            ROW_L + leading + entry + ROW_R
        }
        RowKind::PasswordEntry { .. } => ROW_L + 20.0 + 8.0 + 15.0 + ROW_R + 20.0,
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_menu_row(
    canvas: &Canvas,
    config: &DockConfig,
    row_rect: Rect,
    emoji: &Option<String>,
    text: &str,
    status: &Status,
    muted: bool,
    action: &Option<String>,
    status_role: Role,
    row_hovered: bool,
    row_active: bool,
    clip_runs: bool,
    spinner_angle: f64,
) {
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
            box_rect,
            emoji,
            glyph_size,
            text_colour,
            glyph_alpha(
                config,
                if muted { Role::Muted } else { Role::Text },
                row_hovered,
            ),
            angle,
        );
        cursor += glyph_size + 14.0;
    }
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
                box_rect,
                glyph,
                glyph_size,
                text_colour,
                glyph_alpha(
                    config,
                    if muted { Role::Muted } else { Role::Text },
                    row_hovered,
                ),
                angle,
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
                x,
                row_rect,
                value,
                menu.font_size,
                paint(status_colour, status_colour.alpha.min(1.0)),
                None,
                clip_runs,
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
    let max_width = (right - 10.0 - cursor).max(0.0);
    draw_label_centered(
        canvas,
        config,
        cursor,
        row_rect,
        text,
        menu.font_size,
        paint(text_colour, text_colour.alpha.min(1.0)),
        Some(max_width),
        clip_runs,
    );
}

#[allow(clippy::too_many_arguments)]
struct InlineEntryWindow {
    label_layout: tinshell_ui::pango::Layout,
    label_x: f64,
    field_x: f64,
    field_w: f64,
    content_right: f64,
}

fn inline_entry_window(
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

fn inline_entry_text_layout(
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
#[allow(clippy::too_many_arguments)]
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
#[allow(clippy::too_many_arguments)]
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

fn password_entry_text_layout(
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
#[allow(clippy::too_many_arguments)]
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

#[allow(clippy::too_many_arguments)]
fn draw_inline_entry_row(
    canvas: &Canvas,
    config: &DockConfig,
    row_rect: Rect,
    label: &str,
    _label_is_emoji: bool,
    value: &str,
    placeholder: Option<&str>,
    hovered: bool,
    focused: bool,
    cursor: Option<usize>,
    selection: Option<(usize, usize)>,
) {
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
                    x0,
                    value_y,
                    width,
                    sel_h,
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
fn draw_layout_by_runs(canvas: &Canvas, x: f64, y: f64, layout: &tinshell_ui::pango::Layout) {
    let scale = 1.0 / f64::from(tinshell_ui::pango::SCALE);
    let mut iter = layout.iter();
    loop {
        let (ink, _) = iter.run_extents();
        if ink.width() > 0 {
            let x0 = x + f64::from(ink.x()) * scale;
            let y0 = y + f64::from(ink.y()) * scale;
            let w = f64::from(ink.width()) * scale;
            let h = f64::from(ink.height()) * scale;
            canvas.draw_layout_clipped(x, y, x0, y0, w, h, layout);
        }
        if !iter.next_run() {
            break;
        }
    }
}

fn draw_glyph_glow(canvas: &Canvas, rect: Rect, colour: ConfigColour, core_alpha: f64) {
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

#[allow(clippy::too_many_arguments)]
fn draw_password_entry_row(
    canvas: &Canvas,
    config: &DockConfig,
    row_rect: Rect,
    placeholder: &str,
    eye: &str,
    value: &str,
    focused: bool,
    visible: bool,
    cursor: Option<usize>,
    eye_hovered: bool,
) {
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

fn draw_row(
    canvas: &Canvas,
    config: &DockConfig,
    row_rect: Rect,
    row: &Row,
    clip_runs: bool,
    spinner_angle: f64,
) {
    let menu = &config.appearance.menu;
    match &row.kind {
        RowKind::Menu {
            emoji,
            text,
            status,
            muted,
            active,
            action,
            status_role,
        } => {
            if *active || row.hovered {
                let fill = if *active {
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
            draw_menu_row(
                canvas,
                config,
                row_rect,
                emoji,
                text,
                status,
                *muted,
                action,
                *status_role,
                row.hovered,
                *active,
                clip_runs,
                spinner_angle,
            );
        }
        RowKind::Info { text, role } => {
            let col = colour(config, *role);
            draw_label_centered(
                canvas,
                config,
                row_rect.x + ROW_L,
                row_rect,
                text,
                menu.font_size,
                paint(col, col.alpha.min(1.0)),
                Some((row_rect.width - ROW_L).max(0.0)),
                clip_runs,
            );
        }
        RowKind::Spinner => {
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
                box_rect,
                &config.appearance.icons.menu_spinner,
                glyph_size,
                accent,
                accent.alpha.min(1.0),
                spinner_angle,
            );
        }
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
        } => {
            draw_inline_entry_row(
                canvas,
                config,
                row_rect,
                label,
                *label_is_emoji,
                value,
                placeholder.as_deref(),
                row.hovered || *hovered,
                *focused,
                *cursor,
                *selection,
            );
        }
        RowKind::PasswordEntry {
            placeholder,
            eye,
            value,
            focused,
            visible,
            cursor,
            eye_hovered,
        } => {
            draw_password_entry_row(
                canvas,
                config,
                row_rect,
                placeholder,
                eye,
                value,
                *focused,
                *visible,
                *cursor,
                *eye_hovered,
            );
        }
    }
}

/// Row width inside a menu panel, reserving the overflow gutter when rows exceed max_rows.
pub(crate) fn menu_row_width(config: &DockConfig, rows: usize, panel: Rect) -> f64 {
    let overflow = rows > config.appearance.menu.max_rows;
    (panel.width - 2.0 * MENU_PAD - if overflow { MENU_OVERFLOW_GUTTER } else { 0.0 }).max(0.0)
}

fn menu_natural_width(config: &DockConfig, rows: &[Row]) -> Result<f64, UiError> {
    let measure = |canvas: &Canvas| -> f64 {
        rows.iter()
            .map(|row| natural_row_width(canvas, config, row))
            .fold(0.0, f64::max)
    };
    let (_, cr) = Canvas::new_surface(8, 8).map_err(|e| UiError::Cairo(e.to_string()))?;
    let canvas = Canvas::new(&cr);
    Ok(measure(&canvas))
}

pub(crate) fn shell_menu_panel(config: &DockConfig, rows: &[Row]) -> Result<Rect, UiError> {
    let max_natural = menu_natural_width(config, rows)?;
    Ok(crate::panels::menu_panel_rect(
        config,
        rows.len(),
        max_natural,
    ))
}

pub(crate) fn menu_scroll_state(rows: &[Row], panel: Rect, scroll: f64) -> ScrollState {
    let inner_h = (panel.height - 2.0 * MENU_PAD).max(0.0);
    let content = rows.len() as f64 * ROW_HEIGHT;
    let mut state = ScrollState::new(content, inner_h);
    state.scroll_to(scroll);
    state
}

pub(crate) fn menu_scrollbar_overflows(rows: &[Row], panel: Rect) -> bool {
    let inner_h = (panel.height - 2.0 * MENU_PAD).max(0.0);
    rows.len() as f64 * ROW_HEIGHT > inner_h
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_shell_menu_content_rotated(
    canvas: &Canvas,
    config: &DockConfig,
    rows: &[Row],
    panel: Rect,
    scroll: f64,
    clip_runs: bool,
    spinner_angle: f64,
    scrollbar: &Scrollbar,
) {
    let menu = &config.appearance.menu;
    fill_rounded(
        canvas,
        panel,
        menu.corner_radius,
        paint(menu.bg, menu.bg.alpha),
    );
    let inner_h = (panel.height - 2.0 * MENU_PAD).max(0.0);
    let row_width = menu_row_width(config, rows.len(), panel);
    let clip_top = panel.y + MENU_PAD;
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(panel.x + MENU_PAD, clip_top, row_width, inner_h);
    cr.clip();
    for (index, row) in rows.iter().enumerate() {
        let y = clip_top + index as f64 * ROW_HEIGHT - scroll;
        if y + ROW_HEIGHT <= clip_top || y >= clip_top + inner_h {
            continue;
        }
        let row_rect = Rect::new(panel.x + MENU_PAD, y, row_width, ROW_HEIGHT);
        draw_row(canvas, config, row_rect, row, clip_runs, spinner_angle);
    }
    let _ = cr.restore();
    scrollbar.paint(canvas, panel, &menu_scroll_state(rows, panel, scroll));
}

fn draw_capture_overlay_oriented(canvas: &Canvas, config: &DockConfig, width: f64, height: f64) {
    let icons = &config.appearance.icons;
    let menu = &config.appearance.menu;
    let glyphs = [
        icons.screengrab_fullscreen.clone(),
        icons.screengrab_window.clone(),
        icons.screengrab_select.clone(),
        icons.screengrab_cancel.clone(),
    ];
    fill_rounded(
        canvas,
        Rect::new(0.0, 0.0, width, height),
        width.min(height) / 2.0,
        paint(menu.bg, menu.bg.alpha),
    );
    let vertical = height > width;
    let rest = config.appearance.glyph_colour;
    for (index, glyph) in glyphs.iter().enumerate() {
        let step = index as f64 * (OVERLAY_BUTTON + OVERLAY_GAP);
        let rect = if vertical {
            Rect::new(
                OVERLAY_PAD,
                OVERLAY_PAD + step,
                OVERLAY_BUTTON,
                OVERLAY_BUTTON,
            )
        } else {
            Rect::new(
                OVERLAY_PAD + step,
                OVERLAY_PAD,
                OVERLAY_BUTTON,
                OVERLAY_BUTTON,
            )
        };
        draw_glyph_box(
            canvas,
            config,
            rect,
            glyph,
            config.fonts.icon_size,
            rest,
            rest.alpha.min(1.0),
        );
    }
}

/// Index of a capture overlay button at surface-local `x`, `y`, if any.
pub(crate) fn capture_overlay_button_at_in(
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Option<usize> {
    let vertical = height > width;
    if vertical {
        if !(OVERLAY_PAD..=OVERLAY_PAD + OVERLAY_BUTTON).contains(&x) {
            return None;
        }
        (0..4).find(|index| {
            let top = OVERLAY_PAD + *index as f64 * (OVERLAY_BUTTON + OVERLAY_GAP);
            y >= top && y <= top + OVERLAY_BUTTON
        })
    } else {
        if !(OVERLAY_PAD..=OVERLAY_PAD + OVERLAY_BUTTON).contains(&y) {
            return None;
        }
        (0..4).find(|index| {
            let left = OVERLAY_PAD + *index as f64 * (OVERLAY_BUTTON + OVERLAY_GAP);
            x >= left && x <= left + OVERLAY_BUTTON
        })
    }
}

/// Index of the horizontal capture overlay button at surface-local `x`, `y`.
#[cfg(test)]
pub(crate) fn capture_overlay_button_at(x: f64, y: f64) -> Option<usize> {
    capture_overlay_button_at_in(x, y, CAPTURE_WIDTH, CAPTURE_HEIGHT)
}

/// Render the capture-mode overlay pill into a surface at `scale`.
pub(crate) fn render_capture_overlay_surface(
    config: &DockConfig,
    width: f64,
    height: f64,
    scale: f64,
    opacity: f64,
) -> Result<cairo::ImageSurface, UiError> {
    let target = RenderTarget::new(width.max(1.0), height.max(1.0), scale);
    HeadlessSurface::render(target, |canvas| {
        let opacity = opacity.clamp(0.0, 1.0);
        if opacity <= 0.001 {
            return;
        }
        if opacity < 0.999 {
            canvas.paint_group(opacity, |group| {
                draw_capture_overlay_oriented(group, config, width, height);
            });
        } else {
            draw_capture_overlay_oriented(canvas, config, width, height);
        }
    })
}

fn wifi_glyph(config: &DockConfig, signal: f64) -> String {
    let icons = &config.appearance.icons;
    if signal >= 75.0 {
        icons.menu_wifi_strong.clone()
    } else if signal >= 50.0 {
        icons.menu_wifi_good.clone()
    } else if signal >= 25.0 {
        icons.menu_wifi_fair.clone()
    } else {
        icons.menu_wifi_weak.clone()
    }
}

fn wifi_connected_glyph(config: &DockConfig, signal: f64) -> String {
    let icons = &config.appearance.icons;
    if signal >= 75.0 {
        icons.wifi_connected_strong.clone()
    } else if signal >= 50.0 {
        icons.wifi_connected_good.clone()
    } else if signal >= 25.0 {
        icons.wifi_connected_fair.clone()
    } else {
        icons.wifi_connected_weak.clone()
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn row_menu(
    emoji: Option<String>,
    text: &str,
    status: Status,
    muted: bool,
    active: bool,
    action: Option<String>,
    status_role: Role,
    hovered: bool,
) -> Row {
    Row {
        kind: RowKind::Menu {
            emoji,
            text: text.to_string(),
            status,
            muted,
            active,
            action,
            status_role,
        },
        hovered,
    }
}

/// One Wi-Fi network in the menu view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiNet {
    pub ssid: String,
    pub signal: i64,
    pub security: String,
    pub in_use: bool,
}

/// Live Wi-Fi menu view state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WifiMenuView {
    pub enabled: bool,
    pub connected: bool,
    pub networks: Vec<WifiNet>,
    pub connecting: Option<String>,
    pub password_for: Option<String>,
    pub password_text: String,
    pub password_visible: bool,
    pub password_cursor: usize,
    pub password_focused: bool,
    pub saved: Vec<String>,
    pub error: Option<String>,
    pub scanned: bool,
}

/// One Bluetooth device in the menu view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BtDevice {
    pub path: String,
    pub name: String,
    pub icon: String,
    pub connected: bool,
    pub paired: bool,
    pub trusted: bool,
}

/// Live Bluetooth menu view state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BluetoothMenuView {
    pub enabled: bool,
    pub discovering: bool,
    pub devices: Vec<BtDevice>,
    pub busy_path: Option<String>,
    pub error: Option<String>,
}

/// Editable fields of the screengrab settings menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreengrabField {
    Dir,
    JpegQuality,
    FrameRate,
    NameTemplate,
}

/// One dock menu text field that can own an active pointer drag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuTextTarget {
    Entry(ScreengrabField),
    Password,
}

/// Active pointer selection drag in an editable menu row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuTextDrag {
    pub target: MenuTextTarget,
    pub row: usize,
}

/// Active inline edit in the screengrab settings menu.
#[derive(Debug, Clone, PartialEq)]
pub struct MenuEdit {
    pub field: ScreengrabField,
    pub buffer: TextBuffer,
}

impl MenuEdit {
    pub fn new(field: ScreengrabField, text: &str) -> Self {
        Self {
            field,
            buffer: TextBuffer::with_text(text),
        }
    }
}

/// Action bound to a menu row body or its trailing button./// Action bound to a menu row body or its trailing button.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuAction {
    WifiClick {
        ssid: String,
        security: String,
    },
    WifiDisconnect,
    WifiForget {
        ssid: String,
    },
    WifiSubmit {
        ssid: String,
    },
    WifiCancelPassword,
    WifiTogglePassword,
    BtClick {
        path: String,
        connected: bool,
        paired: bool,
    },
    BtForget {
        path: String,
    },
    SgCycle {
        key: String,
    },
    SgToggle {
        key: String,
    },
    SgReset,
    SgEdit {
        field: ScreengrabField,
    },
    Capture {
        mode: String,
    },
}

/// One row's body and trailing-button bindings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MenuBinding {
    pub body: Option<MenuAction>,
    pub trailing: Option<MenuAction>,
}

/// Production menu rows and their actions.
pub(crate) struct MenuModel {
    pub(crate) rows: Vec<Row>,
    pub(crate) bindings: Vec<MenuBinding>,
    pub(crate) spinner_angle: f64,
}

impl MenuModel {
    /// Hash only painted row fields; click bindings stay out.
    pub(crate) fn painted_fingerprint(&self) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.rows.len().hash(&mut hasher);
        self.spinner_angle.to_bits().hash(&mut hasher);
        for row in &self.rows {
            row.hovered.hash(&mut hasher);
            hash_row_kind(&mut hasher, &row.kind);
        }
        hasher.finish()
    }
}

fn hash_role<H: Hasher>(hasher: &mut H, role: Role) {
    let tag = match role {
        Role::Text => 0u8,
        Role::Muted => 1u8,
        Role::Accent => 2u8,
        Role::Danger => 3u8,
    };
    tag.hash(hasher);
}

fn hash_status<H: Hasher>(hasher: &mut H, status: &Status) {
    match status {
        Status::None => 0u8.hash(hasher),
        Status::Glyph(text) => {
            1u8.hash(hasher);
            text.hash(hasher);
        }
        Status::Label(text) => {
            2u8.hash(hasher);
            text.hash(hasher);
        }
    }
}

fn hash_row_kind<H: Hasher>(hasher: &mut H, kind: &RowKind) {
    match kind {
        RowKind::Menu {
            emoji,
            text,
            status,
            muted,
            active,
            action,
            status_role,
        } => {
            0u8.hash(hasher);
            emoji.hash(hasher);
            text.hash(hasher);
            hash_status(hasher, status);
            muted.hash(hasher);
            active.hash(hasher);
            action.hash(hasher);
            hash_role(hasher, *status_role);
        }
        RowKind::Info { text, role } => {
            1u8.hash(hasher);
            text.hash(hasher);
            hash_role(hasher, *role);
        }
        RowKind::Spinner => 2u8.hash(hasher),
        RowKind::Entry {
            label,
            label_is_emoji,
            value,
            placeholder,
            hovered,
            focused,
            cursor,
            selection,
        } => {
            3u8.hash(hasher);
            label.hash(hasher);
            label_is_emoji.hash(hasher);
            value.hash(hasher);
            placeholder.hash(hasher);
            hovered.hash(hasher);
            focused.hash(hasher);
            cursor.hash(hasher);
            selection.hash(hasher);
        }
        RowKind::PasswordEntry {
            placeholder,
            eye,
            value,
            focused,
            visible,
            cursor,
            eye_hovered,
        } => {
            4u8.hash(hasher);
            placeholder.hash(hasher);
            eye.hash(hasher);
            value.hash(hasher);
            focused.hash(hasher);
            visible.hash(hasher);
            cursor.hash(hasher);
            eye_hovered.hash(hasher);
        }
    }
}

fn push_menu_row(
    model: &mut MenuModel,
    row: Row,
    body: Option<MenuAction>,
    trailing: Option<MenuAction>,
) {
    model.rows.push(row);
    model.bindings.push(MenuBinding { body, trailing });
}

fn bt_type_glyph(config: &DockConfig, icon: &str) -> String {
    let icons = &config.appearance.icons;
    let lower = icon.to_lowercase();
    if lower.contains("keyboard") {
        icons.menu_keyboard.clone()
    } else if lower.contains("mouse") {
        icons.menu_mouse.clone()
    } else if lower.contains("headset") || lower.contains("headphone") {
        icons.menu_headphones.clone()
    } else if lower.contains("audio") || lower.contains("speaker") {
        icons.menu_audio.clone()
    } else if lower.contains("phone") || lower.contains("cellular") {
        icons.menu_phone.clone()
    } else if lower.contains("watch") {
        icons.menu_watch.clone()
    } else {
        icons.menu_bluetooth.clone()
    }
}

/// Build Wi-Fi menu rows and bindings from live state.
#[cfg(test)]
pub(crate) fn wifi_menu_model(
    config: &DockConfig,
    view: &WifiMenuView,
    hovered_row: Option<usize>,
) -> MenuModel {
    wifi_menu_model_at(config, view, hovered_row, 0.0, None)
}

pub(crate) fn wifi_menu_model_at(
    config: &DockConfig,
    view: &WifiMenuView,
    hovered_row: Option<usize>,
    spinner_angle: f64,
    hovered_eye: Option<usize>,
) -> MenuModel {
    let icons = &config.appearance.icons;
    let mut model = MenuModel {
        rows: Vec::new(),
        bindings: Vec::new(),
        spinner_angle,
    };
    if let Some(error) = &view.error {
        push_menu_row(
            &mut model,
            Row {
                kind: RowKind::Info {
                    text: error.clone(),
                    role: Role::Danger,
                },
                hovered: false,
            },
            None,
            None,
        );
    }
    if !view.enabled {
        push_menu_row(
            &mut model,
            Row {
                kind: RowKind::Info {
                    text: "WiFi is off".into(),
                    role: Role::Muted,
                },
                hovered: false,
            },
            None,
            None,
        );
        return model;
    }
    let current = view.networks.iter().find(|network| network.in_use);
    if view.connected
        && let Some(network) = current
    {
        let index = model.rows.len();
        push_menu_row(
            &mut model,
            row_menu(
                Some(wifi_connected_glyph(config, network.signal as f64)),
                &network.ssid,
                Status::Glyph(icons.menu_check.clone()),
                false,
                true,
                Some(icons.menu_forget.clone()),
                Role::Accent,
                hovered_row == Some(index),
            ),
            Some(MenuAction::WifiDisconnect),
            Some(MenuAction::WifiForget {
                ssid: network.ssid.clone(),
            }),
        );
    }
    if view.connected && current.is_none() && view.networks.iter().all(|network| !network.in_use) {
        push_menu_row(
            &mut model,
            Row {
                kind: RowKind::Info {
                    text: "Connected".into(),
                    role: Role::Muted,
                },
                hovered: false,
            },
            None,
            None,
        );
    }
    let listed: Vec<&WifiNet> = view
        .networks
        .iter()
        .filter(|network| !network.in_use)
        .collect();
    if listed.is_empty() && !view.connected {
        push_menu_row(
            &mut model,
            Row {
                kind: RowKind::Info {
                    text: if view.scanned {
                        "No networks found".into()
                    } else {
                        "Scanning…".into()
                    },
                    role: Role::Muted,
                },
                hovered: false,
            },
            None,
            None,
        );
    }
    for network in listed {
        let index = model.rows.len();
        let connecting = view.connecting.as_deref() == Some(network.ssid.as_str());
        let emoji = if connecting {
            Some(icons.menu_spinner.clone())
        } else {
            Some(wifi_glyph(config, network.signal as f64))
        };
        let status = if network.security.is_empty() {
            Status::None
        } else {
            Status::Glyph(icons.menu_lock.clone())
        };
        let saved = view.saved.contains(&network.ssid);
        push_menu_row(
            &mut model,
            row_menu(
                emoji,
                &network.ssid,
                status,
                false,
                false,
                saved.then(|| icons.menu_forget.clone()),
                Role::Muted,
                hovered_row == Some(index),
            ),
            Some(MenuAction::WifiClick {
                ssid: network.ssid.clone(),
                security: network.security.clone(),
            }),
            saved.then(|| MenuAction::WifiForget {
                ssid: network.ssid.clone(),
            }),
        );
        if view.password_for.as_deref() == Some(network.ssid.as_str()) {
            let index = model.rows.len();
            let eye = if view.password_visible {
                icons.menu_eye.clone()
            } else {
                icons.menu_eye_off.clone()
            };
            push_menu_row(
                &mut model,
                Row {
                    kind: RowKind::PasswordEntry {
                        placeholder: format!("Password for {}", network.ssid),
                        eye,
                        value: view.password_text.clone(),
                        focused: view.password_focused,
                        visible: view.password_visible,
                        cursor: Some(view.password_cursor),
                        eye_hovered: hovered_eye == Some(index),
                    },
                    hovered: hovered_row == Some(index),
                },
                None,
                Some(MenuAction::WifiTogglePassword),
            );
        }
    }
    model
}

/// Build Bluetooth menu rows and bindings from live state.
#[cfg(test)]
pub(crate) fn bluetooth_menu_model(
    config: &DockConfig,
    view: &BluetoothMenuView,
    hovered_row: Option<usize>,
) -> MenuModel {
    bluetooth_menu_model_at(config, view, hovered_row, 0.0)
}

pub(crate) fn bluetooth_menu_model_at(
    config: &DockConfig,
    view: &BluetoothMenuView,
    hovered_row: Option<usize>,
    spinner_angle: f64,
) -> MenuModel {
    let icons = &config.appearance.icons;
    let mut model = MenuModel {
        rows: Vec::new(),
        bindings: Vec::new(),
        spinner_angle,
    };
    if !view.enabled {
        push_menu_row(
            &mut model,
            Row {
                kind: RowKind::Info {
                    text: "Bluetooth is off".into(),
                    role: Role::Muted,
                },
                hovered: false,
            },
            None,
            None,
        );
        return model;
    }
    if view.devices.is_empty() {
        if view.discovering {
            push_menu_row(
                &mut model,
                Row {
                    kind: RowKind::Spinner,
                    hovered: false,
                },
                None,
                None,
            );
        } else {
            push_menu_row(
                &mut model,
                Row {
                    kind: RowKind::Info {
                        text: "No devices found".into(),
                        role: Role::Muted,
                    },
                    hovered: false,
                },
                None,
                None,
            );
        }
    }
    for device in &view.devices {
        let index = model.rows.len();
        let busy = view.busy_path.as_deref() == Some(device.path.as_str());
        let status = if busy {
            Status::Glyph(icons.menu_spinner.clone())
        } else if device.connected || device.paired {
            Status::Glyph(icons.menu_check.clone())
        } else {
            Status::None
        };
        let muted = !device.paired && !device.connected && !device.trusted;
        let forget = device.paired || device.trusted || device.connected;
        let role = if device.connected {
            Role::Accent
        } else {
            Role::Muted
        };
        push_menu_row(
            &mut model,
            row_menu(
                Some(bt_type_glyph(config, &device.icon)),
                &device.name,
                status,
                muted,
                false,
                forget.then(|| icons.menu_forget.clone()),
                role,
                hovered_row == Some(index),
            ),
            Some(MenuAction::BtClick {
                path: device.path.clone(),
                connected: device.connected,
                paired: device.paired,
            }),
            forget.then(|| MenuAction::BtForget {
                path: device.path.clone(),
            }),
        );
    }
    if let Some(error) = &view.error {
        push_menu_row(
            &mut model,
            Row {
                kind: RowKind::Info {
                    text: error.clone(),
                    role: Role::Danger,
                },
                hovered: false,
            },
            None,
            None,
        );
    }
    model
}

fn screengrab_codec_label(codec: &str) -> String {
    match codec {
        "vp9" => "VP9 (.webm)".to_string(),
        "av1" => "AV1 (.mp4)".to_string(),
        _ => "H.264 (.mp4)".to_string(),
    }
}

fn screengrab_quality_label(quality: &str) -> String {
    let mut chars = quality.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// Build screengrab settings rows and bindings from live config.
pub(crate) fn screengrab_settings_model(
    config: &DockConfig,
    hovered_row: Option<usize>,
    edit: Option<&MenuEdit>,
) -> MenuModel {
    let icons = &config.appearance.icons;
    let sg = &config.screengrab;
    let mut model = MenuModel {
        rows: Vec::new(),
        bindings: Vec::new(),
        spinner_angle: 0.0,
    };
    let on_off = |value: bool| if value { "On" } else { "Off" }.to_string();
    let entry_row = |label: &str,
                     label_is_emoji: bool,
                     field: ScreengrabField,
                     value: String,
                     placeholder: &str|
     -> (RowKind, Option<MenuAction>) {
        let (value, focused, cursor, selection) = match edit.filter(|edit| edit.field == field) {
            Some(edit) => (
                edit.buffer.text().to_string(),
                true,
                Some(edit.buffer.cursor()),
                edit.buffer.selection(),
            ),
            None => (value, false, None, None),
        };
        (
            RowKind::Entry {
                label: label.to_string(),
                label_is_emoji,
                value,
                placeholder: Some(placeholder.to_string()),
                hovered: false,
                focused,
                cursor,
                selection,
            },
            Some(MenuAction::SgEdit { field }),
        )
    };
    let index = model.rows.len();
    let (kind, action) = entry_row(
        &icons.screengrab_storage,
        true,
        ScreengrabField::Dir,
        sg.dir.clone(),
        "~/Pictures/ScreenCaptures",
    );
    push_menu_row(
        &mut model,
        Row {
            kind,
            hovered: hovered_row == Some(index),
        },
        action,
        None,
    );
    let index = model.rows.len();
    push_menu_row(
        &mut model,
        row_menu(
            None,
            "Still format",
            Status::Label(sg.format.to_uppercase()),
            false,
            false,
            None,
            Role::Muted,
            hovered_row == Some(index),
        ),
        Some(MenuAction::SgCycle {
            key: "format".into(),
        }),
        None,
    );
    if sg.format.eq_ignore_ascii_case("jpg") || sg.format.eq_ignore_ascii_case("jpeg") {
        let index = model.rows.len();
        let (kind, action) = entry_row(
            "JPEG quality",
            false,
            ScreengrabField::JpegQuality,
            format!("{}", sg.jpeg_quality.round() as i64),
            "1-100",
        );
        push_menu_row(
            &mut model,
            Row {
                kind,
                hovered: hovered_row == Some(index),
            },
            action,
            None,
        );
    }
    let index = model.rows.len();
    push_menu_row(
        &mut model,
        row_menu(
            None,
            "Video codec",
            Status::Label(screengrab_codec_label(&sg.codec)),
            false,
            false,
            None,
            Role::Muted,
            hovered_row == Some(index),
        ),
        Some(MenuAction::SgCycle {
            key: "codec".into(),
        }),
        None,
    );
    let index = model.rows.len();
    let (kind, action) = entry_row(
        "Frame rate",
        false,
        ScreengrabField::FrameRate,
        format!("{}", sg.framerate.round() as i64),
        "fps",
    );
    push_menu_row(
        &mut model,
        Row {
            kind,
            hovered: hovered_row == Some(index),
        },
        action,
        None,
    );
    let index = model.rows.len();
    push_menu_row(
        &mut model,
        row_menu(
            None,
            "Video quality",
            Status::Label(screengrab_quality_label(&sg.video_quality)),
            false,
            false,
            None,
            Role::Muted,
            hovered_row == Some(index),
        ),
        Some(MenuAction::SgCycle {
            key: "videoQuality".into(),
        }),
        None,
    );
    let index = model.rows.len();
    push_menu_row(
        &mut model,
        row_menu(
            None,
            "Record audio",
            Status::Label(on_off(sg.audio)),
            false,
            false,
            None,
            Role::Muted,
            hovered_row == Some(index),
        ),
        Some(MenuAction::SgToggle {
            key: "audio".into(),
        }),
        None,
    );
    let index = model.rows.len();
    push_menu_row(
        &mut model,
        row_menu(
            None,
            "Hardware encode (VAAPI)",
            Status::Label(on_off(sg.hw_encode)),
            false,
            false,
            None,
            Role::Muted,
            hovered_row == Some(index),
        ),
        Some(MenuAction::SgToggle {
            key: "hwEncode".into(),
        }),
        None,
    );
    push_menu_row(
        &mut model,
        Row {
            kind: RowKind::Info {
                text: "H.264/VP9/AV1 encode on the AMD iGPU; CPU fallback if the device fails"
                    .into(),
                role: Role::Muted,
            },
            hovered: false,
        },
        None,
        None,
    );
    let index = model.rows.len();
    let (kind, action) = entry_row(
        "Filename",
        false,
        ScreengrabField::NameTemplate,
        sg.name_template.clone(),
        "capture-%Y%m%d-%H%M%S",
    );
    push_menu_row(
        &mut model,
        Row {
            kind,
            hovered: hovered_row == Some(index),
        },
        action,
        None,
    );
    push_menu_row(
        &mut model,
        Row {
            kind: RowKind::Info {
                text: "Example: capture-20260101-120000.png".into(),
                role: Role::Muted,
            },
            hovered: false,
        },
        None,
        None,
    );
    let index = model.rows.len();
    push_menu_row(
        &mut model,
        row_menu(
            None,
            "Capture cursor (stills)",
            Status::Label(on_off(sg.cursor)),
            false,
            false,
            None,
            Role::Muted,
            hovered_row == Some(index),
        ),
        Some(MenuAction::SgToggle {
            key: "cursor".into(),
        }),
        None,
    );
    push_menu_row(
        &mut model,
        Row {
            kind: RowKind::Info {
                text: "Cursor is stills-only — wf-recorder 0.6 has no cursor capture".into(),
                role: Role::Muted,
            },
            hovered: false,
        },
        None,
        None,
    );
    let index = model.rows.len();
    push_menu_row(
        &mut model,
        row_menu(
            None,
            "Notify on capture",
            Status::Label(on_off(sg.notify)),
            false,
            false,
            None,
            Role::Muted,
            hovered_row == Some(index),
        ),
        Some(MenuAction::SgToggle {
            key: "notify".into(),
        }),
        None,
    );
    let index = model.rows.len();
    push_menu_row(
        &mut model,
        row_menu(
            None,
            "Show dock",
            Status::Label(on_off(sg.show_dock)),
            false,
            false,
            None,
            Role::Muted,
            hovered_row == Some(index),
        ),
        Some(MenuAction::SgToggle {
            key: "showDock".into(),
        }),
        None,
    );
    let index = model.rows.len();
    push_menu_row(
        &mut model,
        row_menu(
            None,
            "Reset to defaults",
            Status::None,
            false,
            false,
            None,
            Role::Danger,
            hovered_row == Some(index),
        ),
        Some(MenuAction::SgReset),
        None,
    );
    model
}

/// Render a menu panel into a surface sized to the live layer extent.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_menu_surface_in(
    config: &DockConfig,
    rows: &[Row],
    panel: Rect,
    scroll: f64,
    scale: f64,
    spinner_angle: f64,
    scrollbar: &Scrollbar,
    opacity: f64,
) -> Result<cairo::ImageSurface, UiError> {
    let target = RenderTarget::new(SHELL_WIDTH, SHELL_HEIGHT, scale);
    HeadlessSurface::render(target, |canvas| {
        let opacity = opacity.clamp(0.0, 1.0);
        if opacity <= 0.001 {
            return;
        }
        let draw = |group: &Canvas| {
            draw_shell_menu_content_rotated(
                group,
                config,
                rows,
                panel,
                scroll,
                false,
                spinner_angle,
                scrollbar,
            );
        };
        if opacity < 0.999 {
            canvas.paint_group(opacity, draw);
        } else {
            draw(canvas);
        }
    })
}

/// Render one live menu panel with scroll offset into a surface.
#[cfg(test)]
pub(crate) fn render_menu_surface_rotated(
    config: &DockConfig,
    rows: &[Row],
    scroll: f64,
    scale: f64,
    spinner_angle: f64,
) -> Result<cairo::ImageSurface, UiError> {
    let panel = shell_menu_panel(config, rows)?;
    let scrollbar = Scrollbar::new(tinshell_ui::scroll::ScrollbarSpec::dock_menu());
    render_menu_surface_in(
        config,
        rows,
        panel,
        scroll,
        scale,
        spinner_angle,
        &scrollbar,
        1.0,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_rgba(bytes: &[u8]) -> (i32, i32, Vec<u8>) {
        let surface = tinshell_ui::image::decode_still(bytes).unwrap();
        let width = surface.width();
        let height = surface.height();
        let stride = surface.stride();
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        surface
            .with_data(|data| {
                for y in 0..height {
                    let row = (y * stride) as usize;
                    rgba.extend_from_slice(&data[row..row + (width * 4) as usize]);
                }
            })
            .unwrap();
        (width, height, rgba)
    }

    fn surface_rgba(surface: &cairo::ImageSurface) -> (i32, i32, Vec<u8>) {
        let mut png = Vec::new();
        surface.write_to_png(&mut png).unwrap();
        decode_rgba(&png)
    }

    fn row_diff_count(left: &[u8], right: &[u8]) -> usize {
        left.chunks_exact(4)
            .zip(right.chunks_exact(4))
            .filter(|(a, b)| a != b)
            .count()
    }

    fn long_wifi_view() -> WifiMenuView {
        WifiMenuView {
            enabled: true,
            networks: (0..10)
                .map(|index| WifiNet {
                    ssid: format!("Net{index}"),
                    signal: 50,
                    security: "wpa".into(),
                    in_use: false,
                })
                .collect(),
            scanned: true,
            ..WifiMenuView::default()
        }
    }

    #[test]
    fn screengrab_settings_every_option_glows_on_hover() {
        let config = DockConfig::default();
        let plain = screengrab_settings_model(&config, None, None);
        let clickable: Vec<usize> = plain
            .bindings
            .iter()
            .enumerate()
            .filter(|(_, binding)| binding.body.is_some() || binding.trailing.is_some())
            .map(|(index, _)| index)
            .collect();
        assert!(clickable.len() >= 10, "settings menu exposes option rows");
        for &index in &clickable {
            let model = screengrab_settings_model(&config, Some(index), None);
            assert!(model.rows[index].hovered, "row {index} tracks hover");
            for (other, row) in model.rows.iter().enumerate() {
                assert_eq!(row.hovered, other == index, "row {other} hover flag");
            }
            let scroll = index as f64 * ROW_HEIGHT;
            let base = render_menu_surface_rotated(&config, &plain.rows, scroll, 2.0, 0.0).unwrap();
            let base_pixels = surface_rgba(&base).2;
            let active = matches!(model.rows[index].kind, RowKind::Menu { active: true, .. });
            let hovered =
                render_menu_surface_rotated(&config, &model.rows, scroll, 2.0, 0.0).unwrap();
            let hovered_pixels = surface_rgba(&hovered).2;
            if active {
                assert_eq!(
                    row_diff_count(&base_pixels, &hovered_pixels),
                    0,
                    "active row {index} keeps its active paint on hover"
                );
            } else {
                assert!(
                    row_diff_count(&base_pixels, &hovered_pixels) > 0,
                    "row {index} hover changes painted pixels"
                );
            }
        }
    }

    #[test]
    fn screengrab_settings_status_labels_brighten_on_hover() {
        let mut config = DockConfig::default();
        config.appearance.menu.row_highlight.alpha = 0.0;
        let plain = screengrab_settings_model(&config, None, None);
        let save_folder = plain
            .rows
            .iter()
            .position(|row| matches!(row.kind, RowKind::Entry { .. }))
            .expect("save folder entry row");
        let option_after_save_folder = save_folder + 1;
        assert!(
            matches!(
                plain.rows[option_after_save_folder].kind,
                RowKind::Menu { .. }
            ),
            "clickable option row follows the save folder entry"
        );
        let panel = shell_menu_panel(&config, &plain.rows).unwrap();
        let mut labelled = Vec::new();
        for (index, (row, binding)) in plain.rows.iter().zip(&plain.bindings).enumerate() {
            if (binding.body.is_some() || binding.trailing.is_some())
                && matches!(
                    row.kind,
                    RowKind::Menu {
                        status: Status::Label(_),
                        ..
                    }
                )
            {
                labelled.push(index);
            }
        }
        assert!(labelled.contains(&option_after_save_folder));
        assert!(
            labelled.len() >= 8,
            "settings menu exposes labelled options"
        );
        for &index in &labelled {
            let model = screengrab_settings_model(&config, Some(index), None);
            assert!(model.rows[index].hovered, "row {index} tracks hover");
            let scroll = index as f64 * ROW_HEIGHT;
            let base = render_menu_surface_rotated(&config, &plain.rows, scroll, 2.0, 0.0).unwrap();
            let (width, _, base_pixels) = surface_rgba(&base);
            let hovered =
                render_menu_surface_rotated(&config, &model.rows, scroll, 2.0, 0.0).unwrap();
            let (_, _, hovered_pixels) = surface_rgba(&hovered);
            let x0 = ((panel.x + panel.width / 2.0) * 2.0).round().max(0.0) as usize;
            let x1 = ((panel.right() - MENU_PAD) * 2.0).round().max(0.0) as usize;
            let y0 = ((panel.y + MENU_PAD) * 2.0).round().max(0.0) as usize;
            let y1 = ((panel.y + MENU_PAD + ROW_HEIGHT) * 2.0).round().max(0.0) as usize;
            let mut differing = 0;
            for y in y0..y1.min(592) {
                for x in x0..x1.min(1120) {
                    let offset = (y * width as usize + x) * 4;
                    if base_pixels[offset..offset + 4] != hovered_pixels[offset..offset + 4] {
                        differing += 1;
                    }
                }
            }
            let active = matches!(model.rows[index].kind, RowKind::Menu { active: true, .. });
            if active {
                assert_eq!(
                    differing, 0,
                    "active row {index} keeps its active value paint on hover"
                );
            } else {
                assert!(
                    differing > 0,
                    "row {index} right-hand status value brightens on hover"
                );
            }
        }
    }

    fn long_bluetooth_view() -> BluetoothMenuView {
        BluetoothMenuView {
            enabled: true,
            devices: (0..10)
                .map(|index| BtDevice {
                    path: format!("/dev/device{index}"),
                    name: format!("Device{index}"),
                    icon: "audio-headset".into(),
                    connected: false,
                    paired: true,
                    trusted: true,
                })
                .collect(),
            ..BluetoothMenuView::default()
        }
    }

    #[test]
    fn overflowing_dock_menus_paint_shared_scrollbar_thumb_and_keep_scrolling() {
        let config = DockConfig::default();
        let cases = [
            (
                "wifi",
                wifi_menu_model(&config, &long_wifi_view(), None).rows,
            ),
            (
                "bluetooth",
                bluetooth_menu_model(&config, &long_bluetooth_view(), None).rows,
            ),
            (
                "screengrab-settings",
                screengrab_settings_model(&config, None, None).rows,
            ),
        ];
        for (name, rows) in cases {
            assert!(
                rows.len() > config.appearance.menu.max_rows,
                "{name} overflows"
            );
            let panel = shell_menu_panel(&config, &rows).unwrap();
            let clip_top = panel.y + MENU_PAD;
            let gutter_x = panel.x + panel.width - 8.0 - 1.0;
            let top = render_menu_surface_rotated(&config, &rows, 0.0, 2.0, 0.0).unwrap();
            let scrolled = render_menu_surface_rotated(&config, &rows, 40.0, 2.0, 0.0).unwrap();
            let (width, height, top_pixels) = surface_rgba(&top);
            let (_, _, scrolled_pixels) = surface_rgba(&scrolled);
            assert_eq!(
                (width, height),
                ((SHELL_WIDTH * 2.0) as i32, (SHELL_HEIGHT * 2.0) as i32),
                "{name} size"
            );
            assert!(
                row_diff_count(&top_pixels, &scrolled_pixels) > 0,
                "{name} scrolls"
            );
            let sample = |pixels: &[u8], logical_x: f64, logical_y: f64| -> [u8; 4] {
                let x = (logical_x * 2.0).round() as usize;
                let y = (logical_y * 2.0).round() as usize;
                let index = (y * width as usize + x) * 4;
                [
                    pixels[index],
                    pixels[index + 1],
                    pixels[index + 2],
                    pixels[index + 3],
                ]
            };
            let thumb_location = sample(&top_pixels, gutter_x, clip_top + 70.0);
            let below_thumb = sample(&top_pixels, gutter_x, clip_top + 235.0);
            assert_ne!(
                thumb_location, below_thumb,
                "{name} painted a scrollbar thumb in the gutter"
            );
            let scrolled_thumb_top = sample(&scrolled_pixels, gutter_x, clip_top + 10.0);
            assert_ne!(
                scrolled_thumb_top, thumb_location,
                "{name} scrollbar thumb moves with scroll"
            );
        }
    }

    #[test]
    fn dock_menu_scrollbar_hides_when_fitting_and_thumb_tracks_scroll() {
        let config = DockConfig::default();
        let fitting = wifi_menu_model(
            &config,
            &WifiMenuView {
                enabled: true,
                networks: vec![WifiNet {
                    ssid: "Home".into(),
                    signal: 70,
                    security: "wpa".into(),
                    in_use: true,
                }],
                scanned: true,
                ..WifiMenuView::default()
            },
            None,
        )
        .rows;
        let fitting_panel = shell_menu_panel(&config, &fitting).unwrap();
        let fitting_state = menu_scroll_state(&fitting, fitting_panel, 0.0);
        let spec = tinshell_ui::scroll::ScrollbarSpec::dock_menu();
        assert_eq!(
            spec.visibility,
            tinshell_ui::scroll::ScrollbarVisibility::OverflowOnly
        );
        assert!(!spec.retractible);
        assert!(!spec.interactive);
        let scrollbar = Scrollbar::new(spec);
        assert!(scrollbar.next_deadline_ms(0.0, 60.0).is_none());
        assert!(
            scrollbar.layout(fitting_panel, &fitting_state).is_none(),
            "scrollbar hidden when menu content fits"
        );
        assert!(!menu_scrollbar_overflows(&fitting, fitting_panel));
        let fitting_frame = render_menu_surface_rotated(&config, &fitting, 0.0, 2.0, 0.0).unwrap();
        let (width, _, pixels) = surface_rgba(&fitting_frame);
        let gutter_x = ((fitting_panel.x + fitting_panel.width - 8.0 - 1.0) * 2.0).round() as usize;
        let clip_top = ((fitting_panel.y + MENU_PAD) * 2.0).round() as usize;
        let sample = |pixels: &[u8], x: usize, y: usize| -> [u8; 4] {
            let index = (y * width as usize + x) * 4;
            [
                pixels[index],
                pixels[index + 1],
                pixels[index + 2],
                pixels[index + 3],
            ]
        };
        let top = sample(&pixels, gutter_x, clip_top + 10);
        let bottom = sample(&pixels, gutter_x, clip_top + 40);
        assert_eq!(top, bottom, "fitting menu paints no scrollbar thumb");

        let rows = long_wifi_view();
        let rows = wifi_menu_model(&config, &rows, None).rows;
        let panel = shell_menu_panel(&config, &rows).unwrap();
        assert!(menu_scrollbar_overflows(&rows, panel));
        let top_state = menu_scroll_state(&rows, panel, 0.0);
        let mid_state = menu_scroll_state(&rows, panel, top_state.max_offset() / 2.0);
        let max_state = menu_scroll_state(&rows, panel, top_state.max_offset());
        let top_layout = scrollbar
            .layout(panel, &top_state)
            .expect("overflow scrollbar visible");
        let mid_layout = scrollbar.layout(panel, &mid_state).unwrap();
        let max_layout = scrollbar.layout(panel, &max_state).unwrap();
        assert_eq!(top_layout.thumb.y, panel.y + MENU_PAD);
        assert!(mid_layout.thumb.y > top_layout.thumb.y);
        assert!(max_layout.thumb.y > mid_layout.thumb.y);
        assert!((max_layout.thumb.bottom() - (panel.bottom() - MENU_PAD)).abs() <= 0.001);
        assert_eq!(top_layout.thumb.height, mid_layout.thumb.height);
        assert_eq!(top_layout.thumb.height, max_layout.thumb.height);
        assert!(top_layout.thumb.x >= panel.x + MENU_PAD);
        assert!(top_layout.thumb.right() <= panel.right() - 8.0 + 0.001);
    }

    #[test]
    fn toggle_rows_use_normal_row_style_and_keep_values_and_actions() {
        let config = DockConfig::default();
        let model = screengrab_settings_model(&config, None, None);
        for (label, key) in [
            ("Hardware encode (VAAPI)", "hwEncode"),
            ("Notify on capture", "notify"),
            ("Show dock", "showDock"),
        ] {
            let index = model
                .rows
                .iter()
                .position(|row| matches!(&row.kind, RowKind::Menu { text, .. } if text == label))
                .unwrap_or_else(|| panic!("missing toggle row {label}"));
            match &model.rows[index].kind {
                RowKind::Menu { status, active, .. } => {
                    assert!(!active, "{label} paints as an ordinary row at rest");
                    assert!(
                        matches!(status, Status::Label(value) if value == "On"),
                        "{label} keeps its toggle readout"
                    );
                }
                _ => panic!("{label} is a menu row"),
            }
            assert!(matches!(
                model.bindings[index].body,
                Some(MenuAction::SgToggle { key: ref actual }) if actual == key
            ));
            let scroll = index as f64 * ROW_HEIGHT;
            let resting = surface_rgba(
                &render_menu_surface_rotated(&config, &model.rows, scroll, 2.0, 0.0).unwrap(),
            )
            .2;
            let mut active_rows = model.rows.clone();
            if let RowKind::Menu { active, .. } = &mut active_rows[index].kind {
                *active = true;
            }
            let active = surface_rgba(
                &render_menu_surface_rotated(&config, &active_rows, scroll, 2.0, 0.0).unwrap(),
            )
            .2;
            assert_ne!(
                row_diff_count(&resting, &active),
                0,
                "{label} resting row does not paint as active"
            );
        }
    }

    #[test]
    fn inline_entry_labels_paint_at_menu_font_size() {
        let config = DockConfig::default();
        let entry_row = |label_is_emoji: bool| Row {
            kind: RowKind::Entry {
                label: "Save folder".into(),
                label_is_emoji,
                value: "~/Pictures/ScreenCaptures".into(),
                placeholder: Some("~/Pictures/ScreenCaptures".into()),
                hovered: false,
                focused: false,
                cursor: None,
                selection: None,
            },
            hovered: false,
        };
        let emoji = vec![entry_row(true)];
        let text = vec![entry_row(false)];
        let emoji_image = render_menu_surface_rotated(&config, &emoji, 0.0, 2.0, 0.0).unwrap();
        let text_image = render_menu_surface_rotated(&config, &text, 0.0, 2.0, 0.0).unwrap();
        assert_eq!(
            surface_rgba(&emoji_image).2,
            surface_rgba(&text_image).2,
            "entry label size does not depend on label_is_emoji"
        );
        let (_, cr) = Canvas::new_surface(8, 8).unwrap();
        let canvas = Canvas::new(&cr);
        let menu = &config.appearance.menu;
        let expected = ROW_L
            + measure_text(&canvas, &config, "Save folder", menu.font_size)
            + 12.0
            + measure_text(
                &canvas,
                &config,
                "~/Pictures/ScreenCaptures",
                menu.font_size,
            )
            + ROW_R;
        assert_eq!(natural_row_width(&canvas, &config, &emoji[0]), expected);
    }

    #[test]
    fn right_hand_settings_values_share_one_right_edge() {
        let config = DockConfig::default();
        let (_, cr) = Canvas::new_surface(8, 8).unwrap();
        let canvas = Canvas::new(&cr);
        let value_size = config.appearance.menu.font_size;
        let right_edge = 320.0 - ROW_R;
        for value in ["PNG", "H.264 (.mp4)", "60", "Medium", "Off", "On"] {
            let x = right_aligned_label_x(&canvas, &config, right_edge, value, value_size);
            let width = text_advance_width(&canvas, &config, value, value_size);
            assert!((x + width - right_edge).abs() < 1e-6, "{value} right edge");
        }
        let entry_values = ["~/Pictures/ScreenCaptures", "capture-%Y%m%d-%H%M%S"];
        for value in entry_values {
            let x = right_aligned_label_x(&canvas, &config, right_edge, value, value_size);
            let width = text_advance_width(&canvas, &config, value, value_size);
            assert!(
                (x + width - right_edge).abs() < 1e-6,
                "{value} entry right edge"
            );
        }
    }

    #[test]
    fn spinner_row_paints_at_zero_angle_and_only_skips_tiny_rotation() {
        let config = DockConfig::default();
        let spinner = vec![Row {
            kind: RowKind::Spinner,
            hovered: false,
        }];
        let blank = vec![Row {
            kind: RowKind::Info {
                text: String::new(),
                role: Role::Text,
            },
            hovered: false,
        }];
        let render = |rows: &[Row], angle: f64| {
            render_menu_surface_rotated(&config, rows, 0.0, 2.0, angle).unwrap()
        };
        let zero = surface_rgba(&render(&spinner, 0.0));
        let empty = surface_rgba(&render(&blank, 0.0));
        assert!(
            row_diff_count(&zero.2, &empty.2) > 0,
            "spinner glyph paints at angle 0"
        );
        let tiny = surface_rgba(&render(&spinner, 0.004));
        assert_eq!(tiny.2, zero.2, "small angles skip rotation");
        let tilted = surface_rgba(&render(&spinner, 0.05));
        assert_ne!(tilted.2, zero.2);
    }

    #[test]
    fn password_entry_uses_tokens_and_draws_focused_empty_caret() {
        let base_config = DockConfig::default();
        let view = WifiMenuView {
            enabled: true,
            networks: vec![WifiNet {
                ssid: "OfficeNet".into(),
                signal: 55,
                security: "wpa".into(),
                in_use: false,
            }],
            password_for: Some("OfficeNet".into()),
            password_focused: true,
            scanned: true,
            ..WifiMenuView::default()
        };
        let render = |config: &DockConfig, focused: bool| {
            let mut view = view.clone();
            view.password_focused = focused;
            let model = wifi_menu_model(config, &view, None);
            let surface = render_menu_surface_rotated(config, &model.rows, 0.0, 2.0, 0.0).unwrap();
            surface_rgba(&surface)
        };
        let focused = render(&base_config, true);
        let unfocused = render(&base_config, false);
        assert!(
            row_diff_count(&focused.2, &unfocused.2) > 0,
            "empty focused entry draws a caret"
        );
        let mut custom = base_config.clone();
        custom.appearance.menu.text = ConfigColour {
            rgb: [0.2, 0.8, 0.3],
            alpha: 1.0,
        };
        let custom_render = render(&custom, false);
        assert!(
            row_diff_count(&custom_render.2, &unfocused.2) > 0,
            "entry text colour follows appearance.menu.text"
        );
        let mut invisible_text = base_config.clone();
        invisible_text.appearance.menu.text.alpha = 0.0;
        let caret_only = render(&invisible_text, true);
        let blank_entry = render(&invisible_text, false);
        assert!(
            row_diff_count(&caret_only.2, &blank_entry.2) > 0,
            "caret keeps its own colour when text is transparent"
        );
    }

    #[test]
    fn inline_entry_focused_caret_paints_and_selection_suppresses_it() {
        let config = DockConfig::default();
        let render = |focused: bool, cursor: Option<usize>, selection: Option<(usize, usize)>| {
            let rows = vec![Row {
                kind: RowKind::Entry {
                    label: "Save folder".into(),
                    label_is_emoji: false,
                    value: "abc".into(),
                    placeholder: None,
                    hovered: false,
                    focused,
                    cursor,
                    selection,
                },
                hovered: false,
            }];
            let surface = render_menu_surface_rotated(&config, &rows, 0.0, 2.0, 0.0).unwrap();
            surface_rgba(&surface).2
        };
        let unfocused = render(false, None, None);
        let focused = render(true, Some(1), None);
        assert!(
            row_diff_count(&focused, &unfocused) > 0,
            "focused inline entry draws its caret"
        );
        let selected_start = render(true, Some(0), Some((0, 2)));
        let selected_end = render(true, Some(2), Some((0, 2)));
        assert_eq!(
            selected_start, selected_end,
            "selection hides the caret so cursor position does not change pixels"
        );
    }

    #[test]
    fn menu_render_scales_alpha_with_opacity_and_suppresses_zero() {
        let config = DockConfig::default();
        let model = screengrab_settings_model(&config, None, None);
        let panel = shell_menu_panel(&config, &model.rows).unwrap();
        let scrollbar = Scrollbar::new(tinshell_ui::scroll::ScrollbarSpec::dock_menu());
        let render = |opacity: f64| {
            let surface = render_menu_surface_in(
                &config,
                &model.rows,
                panel,
                0.0,
                1.0,
                0.0,
                &scrollbar,
                opacity,
            )
            .unwrap();
            surface_rgba(&surface)
                .2
                .chunks_exact(4)
                .map(|pixel| u64::from(pixel[3]))
                .sum::<u64>()
        };
        let full = render(1.0);
        let half = render(0.5);
        let zero = render(0.0);
        assert!(full > 0);
        assert_eq!(zero, 0);
        assert!(half > 0 && half < full);
        let difference = (half * 2).abs_diff(full);
        assert!(
            difference <= full / 50 + 1_024,
            "half opacity alpha sum {half} should track half of {full}"
        );
    }

    #[test]
    fn capture_overlay_vertical_hits_and_render_dimensions() {
        let config = DockConfig::default();
        assert_eq!(
            capture_overlay_button_at_in(20.0, 4.0, 40.0, 142.0),
            Some(0)
        );
        assert_eq!(
            capture_overlay_button_at_in(20.0, 26.0, 40.0, 142.0),
            Some(0)
        );
        assert_eq!(capture_overlay_button_at_in(20.0, 37.0, 40.0, 142.0), None);
        assert_eq!(
            capture_overlay_button_at_in(20.0, 40.0, 40.0, 142.0),
            Some(1)
        );
        assert_eq!(
            capture_overlay_button_at_in(20.0, 138.0, 40.0, 142.0),
            Some(3)
        );
        let surface = render_capture_overlay_surface(&config, 40.0, 142.0, 2.0, 1.0).unwrap();
        assert_eq!((surface.width(), surface.height()), (80, 284));
    }

    #[test]
    fn capture_overlay_button_hits_skip_gaps_and_outside_points() {
        assert_eq!(capture_overlay_button_at(4.0, 4.0), Some(0));
        assert_eq!(capture_overlay_button_at(20.0, 20.0), Some(0));
        assert_eq!(capture_overlay_button_at(37.0, 20.0), None);
        assert_eq!(capture_overlay_button_at(40.0, 20.0), Some(1));
        assert_eq!(capture_overlay_button_at(108.0, 20.0), Some(3));
        assert_eq!(capture_overlay_button_at(20.0, 39.0), None);
    }

    fn click_canvas() -> (cairo::ImageSurface, cairo::Context) {
        let (surface, cr) = Canvas::new_surface(8, 8).unwrap();
        (surface, cr)
    }

    #[test]
    fn inline_entry_click_mapping_handles_boundaries_trailing_edge_and_scroll() {
        let config = DockConfig::default();
        let (_surface, cr) = click_canvas();
        let canvas = Canvas::new(&cr);
        let row_rect = Rect::new(0.0, 0.0, 420.0, ROW_HEIGHT);
        let label = "Save folder";
        let value = "abcdef";
        let field = inline_entry_field_rect(&canvas, &config, row_rect, label);
        assert!(field.width > 20.0);
        for index in [0usize, 1, 3, 5, 6] {
            let x = inline_entry_char_x(&canvas, &config, row_rect, label, value, None, index);
            assert_eq!(
                inline_entry_index_at_x(&canvas, &config, row_rect, label, value, None, x),
                index,
                "inline boundary {index} at x={x}"
            );
        }
        assert_eq!(
            inline_entry_index_at_x(
                &canvas,
                &config,
                row_rect,
                label,
                value,
                None,
                field.x - 4.0
            ),
            0
        );
        assert_eq!(
            inline_entry_index_at_x(
                &canvas,
                &config,
                row_rect,
                label,
                value,
                None,
                field.x + field.width + 8.0
            ),
            6
        );

        let long = "a".repeat(160);
        let end = inline_entry_char_x(&canvas, &config, row_rect, label, &long, Some(160), 160);
        assert!(end > field.x && end <= field.x + field.width + 1.0);
        assert_eq!(
            inline_entry_index_at_x(&canvas, &config, row_rect, label, &long, Some(160), end),
            160
        );
        let middle = inline_entry_index_at_x(
            &canvas,
            &config,
            row_rect,
            label,
            &long,
            Some(160),
            field.x + field.width / 2.0,
        );
        assert!(
            middle > 0 && middle < 160,
            "scrolled middle maps to {middle}"
        );
    }

    #[test]
    fn password_entry_click_mapping_tracks_mask_and_scroll_boundaries() {
        let config = DockConfig::default();
        let (_surface, cr) = click_canvas();
        let canvas = Canvas::new(&cr);
        let row_rect = Rect::new(0.0, 0.0, 420.0, ROW_HEIGHT);
        let value = "secret";
        let field = password_entry_field_rect(row_rect, &config);
        for visible in [false, true] {
            for index in [0usize, 1, 3, 6] {
                let x = password_entry_char_x(
                    &canvas,
                    &config,
                    row_rect,
                    value,
                    visible,
                    Some(6),
                    index,
                );
                assert_eq!(
                    password_entry_index_at_x(
                        &canvas,
                        &config,
                        row_rect,
                        value,
                        visible,
                        Some(6),
                        x
                    ),
                    index,
                    "password visible={visible} boundary {index} at x={x}"
                );
            }
            assert_eq!(
                password_entry_index_at_x(
                    &canvas,
                    &config,
                    row_rect,
                    value,
                    visible,
                    Some(6),
                    field.x - 4.0
                ),
                0
            );
            assert_eq!(
                password_entry_index_at_x(
                    &canvas,
                    &config,
                    row_rect,
                    value,
                    visible,
                    Some(6),
                    field.x + field.width + 8.0
                ),
                6
            );
        }
        assert_eq!(
            password_entry_index_at_x(
                &canvas,
                &config,
                row_rect,
                "",
                false,
                Some(0),
                field.x + field.width / 2.0
            ),
            0
        );

        let long = "z".repeat(160);
        let end = password_entry_char_x(&canvas, &config, row_rect, &long, false, Some(160), 160);
        assert!(end > field.x && end <= field.x + field.width + 1.0);
        assert_eq!(
            password_entry_index_at_x(&canvas, &config, row_rect, &long, false, Some(160), end),
            160
        );
        let middle = password_entry_index_at_x(
            &canvas,
            &config,
            row_rect,
            &long,
            false,
            Some(160),
            field.x + field.width / 2.0,
        );
        assert!(
            middle > 0 && middle < 160,
            "scrolled password maps to {middle}"
        );
    }
}
