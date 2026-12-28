//! Dock menu and capture overlay rendering.

use std::hash::{Hash, Hasher};

use cairo::{FontSlant, FontWeight};
use tinshell_draw::{Canvas, Paint, Rect, TextStyle};
use tinshell_ui::scroll::{ScrollState, Scrollbar};
use tinshell_ui::{HeadlessSurface, RenderTarget, TextBuffer, UiError};

use crate::config::{ConfigColour, DockConfig};

mod rows;
use rows::*;
#[cfg(test)]
pub(crate) use rows::{inline_entry_char_x, password_entry_char_x};
pub(crate) use rows::{
    inline_entry_field_rect, inline_entry_index_at_x, password_entry_index_at_x,
};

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

struct CenteredLabel<'a> {
    x: f64,
    row: Rect,
    text: &'a str,
    size: f64,
    colour: Paint,
    max_width: Option<f64>,
    clip_runs: bool,
}

fn draw_label_centered(canvas: &Canvas, config: &DockConfig, label: &CenteredLabel<'_>) -> f64 {
    let CenteredLabel {
        x,
        row,
        text,
        size,
        colour,
        max_width,
        clip_runs,
    } = *label;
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
    draw_glyph_box_rotated(
        canvas,
        config,
        &GlyphBox {
            rect,
            text,
            size,
            colour,
            alpha,
            angle: 0.0,
        },
    );
}

struct GlyphBox<'a> {
    rect: Rect,
    text: &'a str,
    size: f64,
    colour: ConfigColour,
    alpha: f64,
    angle: f64,
}

fn draw_glyph_box_rotated(canvas: &Canvas, config: &DockConfig, glyph: &GlyphBox<'_>) {
    let GlyphBox {
        rect,
        text,
        size,
        colour,
        alpha,
        angle,
    } = *glyph;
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

pub(crate) struct MenuContent<'a> {
    pub rows: &'a [Row],
    pub panel: Rect,
    pub scroll: f64,
    pub clip_runs: bool,
    pub spinner_angle: f64,
    pub scrollbar: &'a Scrollbar,
}

pub(crate) fn draw_shell_menu_content_rotated(
    canvas: &Canvas,
    config: &DockConfig,
    content: &MenuContent<'_>,
) {
    let MenuContent {
        rows,
        panel,
        scroll,
        clip_runs,
        spinner_angle,
        scrollbar,
    } = *content;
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
pub(crate) struct MenuSurface<'a> {
    pub rows: &'a [Row],
    pub panel: Rect,
    pub scroll: f64,
    pub scale: f64,
    pub spinner_angle: f64,
    pub scrollbar: &'a Scrollbar,
    pub opacity: f64,
}

pub(crate) fn render_menu_surface_in(
    config: &DockConfig,
    surface: &MenuSurface<'_>,
) -> Result<cairo::ImageSurface, UiError> {
    let MenuSurface {
        rows,
        panel,
        scroll,
        scale,
        spinner_angle,
        scrollbar,
        opacity,
    } = *surface;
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
                &MenuContent {
                    rows,
                    panel,
                    scroll,
                    clip_runs: false,
                    spinner_angle,
                    scrollbar,
                },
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
        &MenuSurface {
            rows,
            panel,
            scroll,
            scale,
            spinner_angle,
            scrollbar: &scrollbar,
            opacity: 1.0,
        },
    )
}

mod model;

pub use model::*;

#[cfg(test)]
mod tests;
