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

mod model;

pub use model::*;

#[cfg(test)]
mod tests;
