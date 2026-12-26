//! Deterministic Cairo/Pango rendering for the login, lock and preview screens
//! and the applet strip.

use std::collections::BTreeMap;
use std::path::Path;

use crate::image_cache::load_still;
use cairo::ImageSurface;
use tinshell_dock::clock::{ClockState, DialTime};
use tinshell_dock::config::DockConfig;
use tinshell_dock::layout::dock_geometry;
use tinshell_dock::live::LiveSample;
use tinshell_dock::render::{AppletSample, DockScene, LiveVisual, SceneEntry, draw_scene};
use tinshell_draw::{Canvas, CornerRadii, Paint, Point, Rect, TextStyle, TextStyleWeight};
use tinshell_ui::image::paint_image_region;
use tinshell_ui::{
    HeadlessSurface, HitMap, HitRegion, RenderTarget, TextInput, UiError, UiStyle, WidgetId,
};

use crate::config::GreeterSettings;
use crate::login::{CardFocus, LoginCardState, StatusKind};
use crate::strip::StripIconSample;
use crate::theme::GreeterPalette;

/// Query path for the username entry.
pub const ID_USER: u64 = 1;
/// Query path for the password entry.
pub const ID_PASSWORD: u64 = 2;
/// Query path for the password visibility glyph.
pub const ID_EYE: u64 = 3;
/// Query path for the submit glyph.
pub const ID_SUBMIT: u64 = 4;
/// First query path in the session button row.
pub const ID_SESSION_BASE: u64 = 100;

/// Root padding from the card stylesheet.
pub const ROOT_PADDING: f64 = 60.0;
/// Card padding top and bottom.
pub const CARD_PAD_V: f64 = 26.0;
/// Card padding left and right.
pub const CARD_PAD_H: f64 = 30.0;
/// Clock bottom margin.
pub const CLOCK_MARGIN_BOTTOM: f64 = 18.0;
/// Gap between clock time and date labels.
pub const CLOCK_LABEL_GAP: f64 = 4.0;
/// Field bottom margin.
pub const FIELD_MARGIN_BOTTOM: f64 = 14.0;
/// Field minimum height including its one-pixel border.
pub const FIELD_HEIGHT: f64 = 36.0;
/// Field horizontal padding.
pub const FIELD_PAD_X: f64 = 12.0;
/// Password eye glyph box.
pub const EYE_BOX: f64 = 28.0;
/// Submit glyph box.
pub const SUBMIT_BOX: f64 = 24.0;
/// Status bottom margin.
pub const STATUS_MARGIN_BOTTOM: f64 = 12.0;
/// Session row bottom margin.
pub const SESSIONS_MARGIN_BOTTOM: f64 = 22.0;
/// Session button gap.
pub const SESSION_GAP: f64 = 8.0;
/// Session button horizontal padding.
pub const SESSION_PAD_X: f64 = 16.0;
/// Session button vertical padding.
pub const SESSION_PAD_Y: f64 = 8.0;
/// Session button corner radius.
pub const SESSION_RADIUS: f64 = 10.0;

/// Time label size.
pub const TIME_SIZE: f64 = 56.0;
/// Date label size.
pub const DATE_SIZE: f64 = 16.0;
/// Entry and placeholder size.
pub const ENTRY_SIZE: f64 = 18.0;
/// Status label size.
pub const STATUS_SIZE: f64 = 13.0;
/// Session button label size.
pub const SESSION_SIZE: f64 = 14.0;
/// Eye glyph size.
pub const EYE_SIZE: f64 = 15.0;
/// Submit glyph size.
pub const SUBMIT_SIZE: f64 = 13.0;
/// Eye glyph while the password is masked.
pub const EYE_HIDDEN_GLYPH: &str = "\u{f070}";
/// Eye glyph while the password is visible.
pub const EYE_SHOWN_GLYPH: &str = "\u{f06e}";
/// Submit glyph inside the password field.
pub const SUBMIT_GLYPH: &str = "\u{f0cdf}";

/// One stripped applet cell for a deterministic render.
#[derive(Debug, Clone, PartialEq)]
pub struct StripRenderCell {
    pub name: String,
    pub sample: StripIconSample,
    pub visible: bool,
    pub visual: Option<LiveVisual>,
    pub live: Option<LiveSample>,
    pub appear: f64,
    pub panel_open: bool,
    pub growth: f64,
}

/// Strip render input.
#[derive(Debug, Clone, PartialEq)]
pub struct StripRenderScene {
    pub config: DockConfig,
    pub cells: Vec<StripRenderCell>,
    pub margin_bottom: f64,
}

impl StripRenderScene {
    /// Width of the visible icon row in logical pixels.
    pub fn row_width(&self) -> f64 {
        let count = self.cells.iter().filter(|cell| cell.visible).count();
        if count == 0 {
            return 0.0;
        }
        let icon_size = self.config.layout.icon_size;
        let spacing = self.config.layout.spacing;
        count as f64 * icon_size + (count as f64 - 1.0) * spacing
    }

    /// Height of the strip's dock band.
    pub fn height(&self) -> f64 {
        self.config.layout.pill_height
    }

    /// Visible cells paired with their side-by-side slots.
    pub fn slots(&self) -> Vec<(usize, &StripRenderCell, f64)> {
        let icon_size = self.config.layout.icon_size;
        let spacing = self.config.layout.spacing;
        let mut slot = 0.0;
        let mut out = Vec::new();
        for (index, cell) in self.cells.iter().enumerate() {
            if !cell.visible {
                continue;
            }
            out.push((index, cell, slot));
            slot += icon_size + spacing;
        }
        out
    }
}

/// Login, lock or preview card scene.
#[derive(Debug, Clone, PartialEq)]
pub struct CardScene<'a> {
    pub state: &'a LoginCardState,
    pub settings: &'a GreeterSettings,
    pub palette: &'a GreeterPalette,
    pub clock_time: String,
    pub clock_date: String,
    pub focus: CardFocus,
    pub hovered: Option<WidgetId>,
    pub password_visible: bool,
    pub unlocking: f64,
}

/// Full screen scene with optional strip.
#[derive(Debug, Clone, PartialEq)]
pub struct ScreenScene<'a> {
    pub card: CardScene<'a>,
    pub width: f64,
    pub height: f64,
    pub lock_background: bool,
    pub wallpaper_path: Option<&'a Path>,
    pub strip: Option<StripRenderScene>,
}

/// Logic geometry of one card frame.
#[derive(Debug, Clone, PartialEq)]
pub struct CardLayout {
    pub surface: Rect,
    pub card: Rect,
    pub clock_time: Option<Rect>,
    pub clock_date: Option<Rect>,
    pub user_field: Option<Rect>,
    pub password_field: Rect,
    pub eye: Rect,
    pub submit: Rect,
    pub status: Rect,
    pub session_buttons: Vec<Rect>,
    pub sessions_empty: Option<Rect>,
    pub field_width: f64,
}

fn body_text_style(size: f64, colour: Paint, weight: TextStyleWeight) -> TextStyle {
    let style = UiStyle::builtin();
    let mut text = TextStyle::new(size, colour);
    text.family = style.font_family;
    text.weight = weight;
    text
}

fn measure_text(text: &str, style: &TextStyle, wrap_width: Option<f64>) -> (f64, f64) {
    let (_surface, cr) = Canvas::new_surface(1, 1).expect("measure surface should be creatable");
    let canvas = Canvas::new(&cr);
    let mut fitted = style.clone();
    fitted.wrap_width = wrap_width;
    let layout = canvas.pango_layout_logical(text, &fitted);
    let metrics = canvas.layout_metrics(&layout);
    (metrics.logical_width, metrics.logical_height)
}

fn style_for(
    palette: &GreeterPalette,
    size: f64,
    colour: Paint,
    weight: TextStyleWeight,
) -> TextStyle {
    let style = body_text_style(size, colour, weight);
    let _ = palette;
    style
}

/// Measure the two-line status reserve at the field width.
pub fn status_reserve_height(palette: &GreeterPalette, field_width: f64) -> f64 {
    let style = style_for(palette, STATUS_SIZE, palette.text, TextStyleWeight::Normal);
    measure_text("Ag\nAg", &style, Some(field_width)).1.ceil()
}

/// Compute the card and field rectangles for one screen.
pub fn card_layout(scene: &CardScene<'_>) -> CardLayout {
    let state = scene.state;
    let settings = scene.settings;
    let palette = scene.palette;
    let width = settings.card_width;
    let field_width = settings.field_width;
    let content_width = (width - CARD_PAD_H * 2.0).max(0.0);
    let mut cursor_y = CARD_PAD_V;

    let (clock_time, clock_date) = if settings.clock_visible {
        let time_style = style_for(palette, TIME_SIZE, palette.text, TextStyleWeight::Bold);
        let date_style = style_for(palette, DATE_SIZE, palette.text, TextStyleWeight::Normal);
        let (_, time_h) = measure_text("00:00", &time_style, None);
        let time_h = time_h.round();
        let (_, date_h) = measure_text("Ag", &date_style, None);
        let date_h = date_h.round();
        let time = Rect::new(0.0, cursor_y, content_width, time_h);
        cursor_y += time_h + CLOCK_LABEL_GAP;
        let date = Rect::new(0.0, cursor_y, content_width, date_h);
        cursor_y += date_h + CLOCK_MARGIN_BOTTOM;
        (Some(time), Some(date))
    } else {
        (None, None)
    };

    let user_field = if state.lock_mode || settings.user_field_visible {
        let rect = Rect::new(0.0, cursor_y, field_width, FIELD_HEIGHT);
        cursor_y += FIELD_HEIGHT + FIELD_MARGIN_BOTTOM;
        Some(rect)
    } else {
        None
    };
    let password_field = Rect::new(0.0, cursor_y, field_width, FIELD_HEIGHT);
    cursor_y += FIELD_HEIGHT + FIELD_MARGIN_BOTTOM;
    let submit = Rect::new(
        field_width - 1.0 - FIELD_PAD_X - SUBMIT_BOX,
        password_field.y + (FIELD_HEIGHT - SUBMIT_BOX) / 2.0,
        SUBMIT_BOX,
        SUBMIT_BOX,
    );
    let eye = Rect::new(
        submit.x - EYE_BOX,
        password_field.y + (FIELD_HEIGHT - EYE_BOX) / 2.0,
        EYE_BOX,
        EYE_BOX,
    );

    let status_height = status_reserve_height(palette, content_width);
    let status = Rect::new(0.0, cursor_y, content_width, status_height);
    cursor_y += status_height + STATUS_MARGIN_BOTTOM;

    let picker_visible =
        !state.lock_mode && settings.session_picker_visible && state.sessions.len() != 1;
    let mut session_buttons = Vec::new();
    let mut sessions_empty = None;
    if picker_visible {
        if state.sessions.is_empty() {
            let style = style_for(palette, STATUS_SIZE, palette.text, TextStyleWeight::Normal);
            let (_, empty_h) = measure_text("No sessions available", &style, None);
            sessions_empty = Some(Rect::new(0.0, cursor_y, content_width, empty_h));
            cursor_y += empty_h + SESSIONS_MARGIN_BOTTOM;
        } else {
            let style = style_for(palette, SESSION_SIZE, palette.text, TextStyleWeight::Bold);
            let button_h =
                measure_text("Ag", &style, None).1.ceil().max(24.0) + SESSION_PAD_Y * 2.0 + 2.0;
            let widths: Vec<f64> = state
                .sessions
                .iter()
                .map(|session| {
                    measure_text(&session.name, &style, None).0.ceil() + SESSION_PAD_X * 2.0 + 2.0
                })
                .collect();
            let total: f64 =
                widths.iter().sum::<f64>() + SESSION_GAP * (widths.len().saturating_sub(1) as f64);
            let mut x = ((content_width - total) / 2.0).max(0.0);
            for width in widths {
                session_buttons.push(Rect::new(x, cursor_y, width, button_h));
                x += width + SESSION_GAP;
            }
            cursor_y += button_h + SESSIONS_MARGIN_BOTTOM;
        }
    }

    let card_height = cursor_y + CARD_PAD_V;
    let screen_w = width;
    let screen_h = card_height + ROOT_PADDING * 2.0;
    CardLayout {
        surface: Rect::new(0.0, 0.0, screen_w, screen_h),
        card: Rect::new(0.0, 0.0, width, card_height),
        clock_time,
        clock_date,
        user_field,
        password_field,
        eye,
        submit,
        status,
        session_buttons,
        sessions_empty,
        field_width,
    }
}

/// Place a card in its containing screen rectangle, centred.
pub fn place_card(
    layout: &mut CardLayout,
    screen_w: f64,
    screen_h: f64,
    offset_x: f64,
    offset_y: f64,
) {
    layout.surface = Rect::new(offset_x, offset_y, screen_w, screen_h);
    let card_w = layout.card.width;
    let card_h = layout.card.height;
    let x = offset_x + ((screen_w - card_w) / 2.0).round();
    let y = offset_y + ((screen_h - card_h) / 2.0).round();
    layout.card = Rect::new(x, y, card_w, card_h);
    let field_x = x + (card_w - layout.field_width) / 2.0;
    let content_x = x + CARD_PAD_H;
    let shift = |rect: &mut Rect, new_x: f64| {
        rect.x = new_x;
    };
    if let Some(rect) = layout.clock_time.as_mut() {
        shift(rect, content_x);
        rect.y += y;
    }
    if let Some(rect) = layout.clock_date.as_mut() {
        shift(rect, content_x);
        rect.y += y;
    }
    if let Some(rect) = layout.user_field.as_mut() {
        shift(rect, field_x);
        rect.y += y;
    }
    layout.password_field.x = field_x;
    layout.password_field.y += y;
    layout.eye.x += field_x;
    layout.eye.y += y;
    layout.submit.x += field_x;
    layout.submit.y += y;
    layout.status.x = content_x;
    layout.status.y += y;
    for rect in &mut layout.session_buttons {
        rect.x += content_x;
        rect.y += y;
    }
    if let Some(rect) = layout.sessions_empty.as_mut() {
        rect.x = content_x;
        rect.y += y;
    }
}

/// Layout for a card placed inside a screen of the given size.
pub fn layout_for_screen(scene: &CardScene<'_>, screen_w: f64, screen_h: f64) -> CardLayout {
    let mut layout = card_layout(scene);
    place_card(&mut layout, screen_w, screen_h, 0.0, 0.0);
    layout
}

/// Hit regions for the current card layout.
pub fn hit_map(layout: &CardLayout, state: &LoginCardState) -> HitMap {
    let mut map = HitMap::new();
    if let Some(user) = layout.user_field
        && !state.lock_mode
    {
        map.push(
            HitRegion::new(WidgetId(ID_USER), user)
                .focusable()
                .cursor(tinshell_ui::text_input_cursor()),
        );
    }
    map.push(
        HitRegion::new(WidgetId(ID_PASSWORD), layout.password_field)
            .focusable()
            .cursor(tinshell_ui::text_input_cursor()),
    );
    map.push(HitRegion::new(WidgetId(ID_EYE), layout.eye));
    map.push(HitRegion::new(WidgetId(ID_SUBMIT), layout.submit));
    for (index, rect) in layout.session_buttons.iter().enumerate() {
        map.push(HitRegion::new(
            WidgetId(ID_SESSION_BASE + index as u64),
            *rect,
        ));
    }
    map
}

fn draw_text_at(canvas: &Canvas, rect: Rect, text: &str, style: &TextStyle, align_center: bool) {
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

const TEXT_SHADOW_BLUR: f64 = 2.0;

fn draw_shadowed_line(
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

const GAUSSIAN_SCALE: f64 = 1.879_971_205_973_250_4;

/// Gsk draws text shadows as a blurred logical-resolution glyph node.
fn draw_text_shadow(
    canvas: &Canvas,
    layout: &tinshell_ui::pango::Layout,
    x: f64,
    y: f64,
    metrics: &tinshell_draw::LayoutMetrics,
    shadow: Paint,
    blur: f64,
) {
    if shadow.a <= 0.0 {
        return;
    }
    let cr = canvas.context();
    let radius = blur as i32;
    let clip_radius = (0.5 * blur * GAUSSIAN_SCALE * 1.5 + 0.5).floor();
    let child_x = x + metrics.ink_x;
    let child_y = y + metrics.ink_y;
    let child_w = metrics.ink_width;
    let child_h = metrics.ink_height;
    let origin_x = child_x - clip_radius;
    let origin_y = child_y - clip_radius;
    let bounds_w = child_w + clip_radius * 2.0;
    let bounds_h = child_h + clip_radius * 2.0;
    let width = bounds_w.ceil().max(1.0) as i32;
    let height = bounds_h.ceil().max(1.0) as i32;
    let mut surface = match ImageSurface::create(cairo::Format::ARgb32, width, height) {
        Ok(surface) => surface,
        Err(_) => return,
    };
    surface.set_device_offset(-origin_x, -origin_y);
    {
        let Ok(mask_cr) = cairo::Context::new(&surface) else {
            return;
        };
        mask_cr.translate(x, y);
        tinshell_ui::pangocairo::functions::show_layout(&mask_cr, layout);
    }
    surface.flush();
    if radius > 1 {
        let width_px = width as usize;
        let height_px = height as usize;
        let blur_radius = ((0.5 * radius as f64).ceil().max(1.0)) as usize;
        if let Ok(mut data) = surface.data() {
            blur_argb32(&mut data, width_px, height_px, blur_radius, 3);
        }
        surface.mark_dirty();
    }
    let _ = cr.save();
    let _ = cr.set_source_surface(&surface, 0.0, 0.0);
    cr.new_path();
    cr.rectangle(origin_x, origin_y, bounds_w, bounds_h);
    let _ = cr.fill();
    let _ = cr.restore();
}

fn blur_argb32(buffer: &mut [u8], width: usize, height: usize, radius: usize, iterations: usize) {
    if width == 0 || height == 0 {
        return;
    }
    let kernel = 2 * radius + 1;
    let stride = width * 4;
    let mut tmp = vec![0u8; stride * height];
    for _ in 0..iterations {
        for y in 0..height {
            let row = y * stride;
            for x in 0..width {
                let mut sum = [0usize; 4];
                for i in 0..kernel {
                    let sx = (x + i).saturating_sub(radius).min(width - 1);
                    let offset = row + sx * 4;
                    for c in 0..4 {
                        sum[c] += usize::from(buffer[offset + c]);
                    }
                }
                let dest = row + x * 4;
                for c in 0..4 {
                    tmp[dest + c] = (sum[c] / kernel) as u8;
                }
            }
        }
        for x in 0..width {
            for y in 0..height {
                let mut sum = [0usize; 4];
                for i in 0..kernel {
                    let sy = (y + i).saturating_sub(radius).min(height - 1);
                    let offset = sy * stride + x * 4;
                    for c in 0..4 {
                        sum[c] += usize::from(tmp[offset + c]);
                    }
                }
                let dest = y * stride + x * 4;
                for c in 0..4 {
                    buffer[dest + c] = (sum[c] / kernel) as u8;
                }
            }
        }
    }
}

fn draw_field(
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

struct EntrySpec<'a> {
    text: &'a str,
    placeholder: &'a str,
    size: f64,
    colour: Paint,
    focused: bool,
    cursor_chars: usize,
    selection: Option<(usize, usize)>,
}

fn entry_inner_rect(rect: Rect) -> Rect {
    let inner_x = rect.x + 1.0 + FIELD_PAD_X;
    let glyph_zone = rect.width - 2.0 * (1.0 + FIELD_PAD_X) - EYE_BOX - SUBMIT_BOX;
    Rect::new(
        inner_x,
        rect.y + 1.0,
        glyph_zone.max(0.0),
        (rect.height - 2.0).max(0.0),
    )
}

fn entry_measure_style() -> TextStyle {
    body_text_style(
        ENTRY_SIZE,
        Paint::new(1.0, 1.0, 1.0, 1.0),
        TextStyleWeight::Normal,
    )
}

fn measure_entry<R>(draw: impl FnOnce(&Canvas) -> R) -> R {
    let (_surface, cr) = Canvas::new_surface(1, 1).expect("measure surface should be creatable");
    let canvas = Canvas::new(&cr);
    draw(&canvas)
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

fn entry_text(canvas: &Canvas, rect: Rect, palette: &GreeterPalette, spec: &EntrySpec<'_>) {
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
struct GlyphHover {
    colour: Paint,
    glow: Paint,
}

fn draw_glyph_box(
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

fn draw_session_row(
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
    if scene.lock_background {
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

    if let Some(status) = &state.status {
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

/// Paint a strip at its top-left origin using the shared dock renderer.
pub fn draw_strip(canvas: &Canvas, strip: &StripRenderScene, origin_x: f64, origin_y: f64) {
    let width = strip.row_width();
    if width <= 0.0 {
        return;
    }
    let geometry = dock_geometry("bottom-middle", &strip.config.layout);
    let mut entries = Vec::new();
    let mut samples = BTreeMap::new();
    for (_, cell, slot) in strip.slots() {
        entries.push(SceneEntry {
            name: cell.name.clone(),
            slot,
            hidden: false,
            suppressed: false,
            appear: cell.appear.clamp(0.0, 1.0),
            panel_open: cell.panel_open,
            panel_oh: tinshell_dock::live::growth_oh(&strip.config, cell.growth),
        });
        if let Some(visual) = &cell.visual {
            samples.insert(cell.name.clone(), AppletSample::visual(visual.clone()));
            continue;
        }
        if let Some(live) = &cell.live {
            samples.insert(cell.name.clone(), AppletSample::live(live.clone()));
            continue;
        }
        if !cell.sample.available {
            continue;
        }
        let sample = if cell.name == "workspaces" {
            let workspace = cell.sample.percent.unwrap_or(1.0).round() as i64;
            AppletSample::label(workspace.clamp(1, 11).to_string())
        } else if let Some(percent) = cell.sample.percent {
            AppletSample::percent(percent)
        } else {
            AppletSample::default()
        };
        samples.insert(cell.name.clone(), sample);
    }
    let clock = ClockState::resting(DialTime::fixed(0, 0, 0));
    let scene = DockScene::manual(&strip.config, &geometry, entries, &clock, &samples);
    let cr = canvas.context();
    let _ = cr.save();
    cr.translate(origin_x, origin_y);
    draw_scene(canvas, &scene);
    let _ = cr.restore();
}

/// Draw the minimal locked surface used when a lock card fails to render.
pub fn draw_lock_fallback(canvas: &Canvas, width: f64, height: f64, palette: &GreeterPalette) {
    let glass = palette.glass;
    canvas.fill_rect(
        Rect::new(0.0, 0.0, width, height),
        Paint::new(glass.r, glass.g, glass.b, 1.0),
    );
    let title_style = style_for(palette, 28.0, palette.text, TextStyleWeight::Bold);
    let hint_style = style_for(palette, 14.0, palette.muted_text, TextStyleWeight::Normal);
    let text_width = (width - 40.0).max(1.0);
    let (_, title_height) = measure_text(
        crate::lock::LOCK_MINIMAL_TITLE,
        &title_style,
        Some(text_width),
    );
    let (_, hint_height) = measure_text(
        crate::lock::LOCK_MINIMAL_HINT,
        &hint_style,
        Some(text_width),
    );
    let total = title_height + 10.0 + hint_height;
    let top = ((height - total) / 2.0).max(0.0);
    draw_text_at(
        canvas,
        Rect::new(20.0, top, text_width, title_height),
        crate::lock::LOCK_MINIMAL_TITLE,
        &title_style,
        true,
    );
    draw_text_at(
        canvas,
        Rect::new(20.0, top + title_height + 10.0, text_width, hint_height),
        crate::lock::LOCK_MINIMAL_HINT,
        &hint_style,
        true,
    );
}

/// Render the minimal locked surface into a Cairo surface at `scale`.
pub fn render_lock_fallback_surface(
    width: f64,
    height: f64,
    scale: f64,
    palette: &GreeterPalette,
) -> Result<ImageSurface, UiError> {
    HeadlessSurface::render(RenderTarget::new(width, height, scale), |canvas| {
        draw_lock_fallback(canvas, width, height, palette);
    })
}

/// Render the minimal locked surface to PNG bytes at `scale`.
pub fn render_lock_fallback_png(
    width: f64,
    height: f64,
    scale: f64,
    palette: &GreeterPalette,
) -> Result<Vec<u8>, UiError> {
    HeadlessSurface::render_png(RenderTarget::new(width, height, scale), |canvas| {
        draw_lock_fallback(canvas, width, height, palette);
    })
}

/// Render one full screen into a Cairo surface at `scale`.
pub fn render_screen_surface(scene: &ScreenScene<'_>, scale: f64) -> Result<ImageSurface, UiError> {
    let layout = layout_for_screen(&scene.card, scene.width, scene.height);
    HeadlessSurface::render(
        RenderTarget::new(scene.width, scene.height, scale),
        |canvas| {
            draw_card(canvas, scene, &layout);
        },
    )
}

/// Render one full screen to PNG bytes at `scale`.
pub fn render_screen_png(scene: &ScreenScene<'_>, scale: f64) -> Result<Vec<u8>, UiError> {
    let layout = layout_for_screen(&scene.card, scene.width, scene.height);
    HeadlessSurface::render_png(
        RenderTarget::new(scene.width, scene.height, scale),
        |canvas| {
            draw_card(canvas, scene, &layout);
        },
    )
}

/// Render the card alone to PNG bytes at a screen size.
pub fn render_card_png(scene: &ScreenScene<'_>, scale: f64) -> Result<Vec<u8>, UiError> {
    render_screen_png(scene, scale)
}

/// Render a strip alone to PNG bytes at its row size.
pub fn render_strip_png(scene: &StripRenderScene, scale: f64) -> Result<Vec<u8>, UiError> {
    let width = scene.row_width();
    let height = scene.height();
    HeadlessSurface::render_png(RenderTarget::new(width, height, scale), |canvas| {
        draw_strip(canvas, scene, 0.0, 0.0);
    })
}

/// Decode a rendered PNG and count differing pixels against a reference.
pub fn differing_pixels(expected: &[u8], actual: &[u8]) -> Option<(usize, (i32, i32))> {
    let left = tinshell_ui::image::decode_still(expected).ok()?;
    let right = tinshell_ui::image::decode_still(actual).ok()?;
    if left.width() != right.width() || left.height() != right.height() {
        return None;
    }
    let width = left.width();
    let height = left.height();
    let mut left_data = Vec::new();
    let mut right_data = Vec::new();
    left.with_data(|data| left_data.extend_from_slice(data))
        .ok()?;
    right
        .with_data(|data| right_data.extend_from_slice(data))
        .ok()?;
    let mut differing = 0usize;
    for y in 0..height {
        for x in 0..width {
            let offset = (y * left.stride() + x * 4) as usize;
            let other = (y * right.stride() + x * 4) as usize;
            if left_data[offset..offset + 4] != right_data[other..other + 4] {
                differing += 1;
            }
        }
    }
    Some((differing, (width, height)))
}

/// Count pixels in a rendered PNG matching a colour predicate.
pub fn count_pixels(bytes: &[u8], predicate: impl Fn(u8, u8, u8, u8) -> bool) -> Option<usize> {
    let surface = tinshell_ui::image::decode_still(bytes).ok()?;
    let width = surface.width();
    let height = surface.height();
    let stride = surface.stride();
    let mut data = Vec::new();
    surface.with_data(|raw| data.extend_from_slice(raw)).ok()?;
    let mut count = 0usize;
    for y in 0..height {
        for x in 0..width {
            let offset = (y * stride + x * 4) as usize;
            let (b, g, r, a) = (
                data[offset],
                data[offset + 1],
                data[offset + 2],
                data[offset + 3],
            );
            if predicate(r, g, b, a) {
                count += 1;
            }
        }
    }
    Some(count)
}

/// Point at the centre of a widget from a card layout.
pub fn widget_centre(layout: &CardLayout, id: WidgetId) -> Option<Point> {
    let rect = match id.0 {
        ID_USER => layout.user_field?,
        ID_PASSWORD => layout.password_field,
        ID_EYE => layout.eye,
        ID_SUBMIT => layout.submit,
        value if value >= ID_SESSION_BASE => *layout
            .session_buttons
            .get((value - ID_SESSION_BASE) as usize)?,
        _ => return None,
    };
    Some(Point::new(
        rect.x + rect.width / 2.0,
        rect.y + rect.height / 2.0,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::{SessionEntry, SessionType};
    use crate::theme::GreeterPalette;

    fn settings() -> GreeterSettings {
        GreeterSettings::default()
    }

    fn sessions() -> Vec<SessionEntry> {
        vec![
            SessionEntry::new(
                "hyprland.desktop",
                "Hyprland",
                vec!["Hyprland".into()],
                "Hyprland",
                SessionType::Wayland,
            ),
            SessionEntry::new(
                "sway.desktop",
                "Sway",
                vec!["sway".into()],
                "sway",
                SessionType::Wayland,
            ),
        ]
    }

    fn card_state(lock: bool) -> LoginCardState {
        LoginCardState::new(lock, "", "alice", sessions(), Some(0))
    }

    fn scene<'a>(
        state: &'a LoginCardState,
        settings: &'a GreeterSettings,
        palette: &'a GreeterPalette,
    ) -> ScreenScene<'a> {
        ScreenScene {
            card: CardScene {
                state,
                settings,
                palette,
                clock_time: "12:00".into(),
                clock_date: "Sat, Aug 8".into(),
                focus: CardFocus::Password,
                hovered: None,
                password_visible: false,
                unlocking: 0.0,
            },
            width: 1440.0,
            height: 900.0,
            lock_background: state.lock_mode,
            wallpaper_path: None,
            strip: None,
        }
    }

    fn raw_pixel(surface: &ImageSurface, x: i32, y: i32) -> [u8; 4] {
        let mut out = [0u8; 4];
        let stride = surface.stride();
        let _ = surface.with_data(|data| {
            let offset = (y * stride + x * 4) as usize;
            let raw = u32::from_ne_bytes([
                data[offset],
                data[offset + 1],
                data[offset + 2],
                data[offset + 3],
            ]);
            out = [
                ((raw >> 16) & 0xff) as u8,
                ((raw >> 8) & 0xff) as u8,
                (raw & 0xff) as u8,
                ((raw >> 24) & 0xff) as u8,
            ];
        });
        out
    }

    fn halo_ring_diff(
        rest: &ImageSurface,
        hover: &ImageSurface,
        rect: Rect,
        lo: f64,
        hi: f64,
    ) -> (f64, [f64; 3]) {
        let cx = rect.x + rect.width / 2.0;
        let cy = rect.y + rect.height / 2.0;
        let radius = rect.width / 2.0;
        let mut total = 0.0;
        let mut channels = [0.0; 3];
        let mut count = 0usize;
        for y in rect.y.round() as i32..(rect.y + rect.height).round() as i32 {
            for x in rect.x.round() as i32..(rect.x + rect.width).round() as i32 {
                let dx = f64::from(x) + 0.5 - cx;
                let dy = f64::from(y) + 0.5 - cy;
                let distance = (dx * dx + dy * dy).sqrt() / radius;
                if !(lo..hi).contains(&distance) {
                    continue;
                }
                let left = raw_pixel(rest, x, y);
                let right = raw_pixel(hover, x, y);
                for (index, channel) in channels.iter_mut().enumerate() {
                    let delta = f64::from(right[index]) - f64::from(left[index]);
                    *channel += delta;
                    total += delta.abs();
                }
                total += (f64::from(right[3]) - f64::from(left[3])).abs();
                count += 1;
            }
        }
        if count == 0 {
            (0.0, [0.0; 3])
        } else {
            let n = count as f64;
            (
                total / n,
                [channels[0] / n, channels[1] / n, channels[2] / n],
            )
        }
    }

    fn max_channel(surface: &ImageSurface, rect: Rect) -> u8 {
        let mut max = 0u8;
        for y in rect.y.round() as i32..(rect.y + rect.height).round() as i32 {
            for x in rect.x.round() as i32..(rect.x + rect.width).round() as i32 {
                let pixel = raw_pixel(surface, x, y);
                max = max.max(pixel[0]).max(pixel[1]).max(pixel[2]);
            }
        }
        max
    }

    fn strip_scene() -> StripRenderScene {
        let config = DockConfig::default();
        let cells = [
            "battery",
            "performance",
            "media",
            "volume",
            "brightness",
            "power",
        ]
        .into_iter()
        .map(|name| StripRenderCell {
            name: name.to_string(),
            sample: StripIconSample::default(),
            visible: true,
            visual: None,
            live: None,
            appear: 1.0,
            panel_open: false,
            growth: 0.0,
        })
        .collect();
        StripRenderScene {
            config,
            cells,
            margin_bottom: 8.0,
        }
    }

    #[test]
    fn card_layout_centres_fields_and_reserves_two_status_lines() {
        let state = card_state(false);
        let settings = settings();
        let palette = GreeterPalette::mirrored_defaults();
        let scene = scene(&state, &settings, &palette);
        let layout = layout_for_screen(&scene.card, 1440.0, 900.0);
        assert_eq!(layout.card.width, 440.0);
        assert_eq!(layout.card.x, 500.0);
        let user = layout.user_field.unwrap();
        assert_eq!(user.width, 320.0);
        assert_eq!(layout.password_field.width, 320.0);
        assert_eq!(user.x, layout.password_field.x);
        assert!(user.y < layout.password_field.y);
        assert!(layout.status.height > STATUS_SIZE);
        assert_eq!(layout.session_buttons.len(), 2);
        let first = layout.session_buttons[0];
        let second = layout.session_buttons[1];
        assert!(first.x + first.width <= second.x);
        assert!(
            layout.submit.x + layout.submit.width
                <= layout.password_field.x + layout.password_field.width
        );
        let map = hit_map(&layout, &state);
        let user_point = widget_centre(&layout, WidgetId(ID_USER)).unwrap();
        assert_eq!(map.hit(user_point), Some(WidgetId(ID_USER)));
    }

    #[test]
    fn login_render_is_deterministic_and_dimensions_follow_target() {
        let state = card_state(false);
        let settings = settings();
        let palette = GreeterPalette::mirrored_defaults();
        let scene = scene(&state, &settings, &palette);
        let first = render_screen_png(&scene, 1.0).unwrap();
        let second = render_screen_png(&scene, 1.0).unwrap();
        assert_eq!(first, second);
        let (_, (width, height)) = differing_pixels(&first, &second).expect("rendered PNG decodes");
        assert_eq!((width, height), (1440, 900));
        let preview = render_screen_png(&scene, 0.5).unwrap();
        let decoded = tinshell_ui::image::decode_still(&preview).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (720, 450));
    }

    #[test]
    fn error_state_draws_red_mask_and_typing_clears_it() {
        let mut state = card_state(false);
        state.password.set_text("secret");
        let settings = settings();
        let palette = GreeterPalette::mirrored_defaults();
        let clean_scene = scene(&state, &settings, &palette);
        let clean = render_screen_png(&clean_scene, 1.0).unwrap();
        state.auth_failed("Wrong username or password. Try again.", None);
        let error_scene = scene(&state, &settings, &palette);
        let error = render_screen_png(&error_scene, 1.0).unwrap();
        assert_ne!(clean, error);
        let red_pixels = count_pixels(&error, |r, g, b, a| {
            a > 200 && r > 150 && g < 120 && b < 120
        })
        .unwrap();
        assert!(red_pixels > 0);
        let clean_red = count_pixels(&clean, |r, g, b, a| {
            a > 200 && r > 150 && g < 120 && b < 120
        })
        .unwrap();
        assert_eq!(clean_red, 0);
    }

    #[test]
    fn session_row_picker_changes_with_selection_and_empty_state() {
        let mut state = card_state(false);
        let settings = settings();
        let palette = GreeterPalette::mirrored_defaults();
        let selected_first = render_screen_png(&scene(&state, &settings, &palette), 1.0).unwrap();
        state.selected_session = Some(1);
        let selected_second = render_screen_png(&scene(&state, &settings, &palette), 1.0).unwrap();
        assert_ne!(selected_first, selected_second);
        let mut empty = LoginCardState::new(false, "", "", Vec::new(), None);
        let layout = layout_for_screen(&scene(&empty, &settings, &palette).card, 1440.0, 900.0);
        assert!(layout.sessions_empty.is_some());
        assert!(layout.session_buttons.is_empty());
        empty.set_status("No session selected", StatusKind::Error);
        let empty_render = render_screen_png(&scene(&empty, &settings, &palette), 1.0).unwrap();
        assert!(
            count_pixels(&empty_render, |r, g, b, a| {
                a > 200 && r > 150 && g < 120 && b < 120
            })
            .unwrap()
                > 0
        );
    }

    #[test]
    fn lock_screen_draws_opaque_backdrop_and_hides_user_input() {
        let state = card_state(true);
        let settings = settings();
        let palette = GreeterPalette::mirrored_defaults();
        let lock_scene = scene(&state, &settings, &palette);
        let lock_png = render_screen_png(&lock_scene, 1.0).unwrap();
        let layout = layout_for_screen(&lock_scene.card, 1440.0, 900.0);
        assert!(layout.user_field.is_some());
        assert!(layout.session_buttons.is_empty());
        let corner =
            count_pixels(&lock_png, |r, g, b, a| a == 255 && (r, g, b) != (0, 0, 0)).unwrap();
        assert!(corner > 1440 * 900 / 2);
        let login_state = card_state(false);
        let login_scene = scene(&login_state, &settings, &palette);
        let login_png = render_screen_png(&login_scene, 1.0).unwrap();
        let login_transparent = count_pixels(&login_png, |_, _, _, a| a == 0).unwrap();
        assert!(login_transparent > 0);
    }

    #[test]
    fn lock_wallpaper_paints_cover_and_dims_it_when_readable() {
        let state = card_state(true);
        let settings = settings();
        let palette = GreeterPalette::mirrored_defaults();
        let base = render_screen_png(&scene(&state, &settings, &palette), 1.0).unwrap();
        let path = std::env::temp_dir().join(format!(
            "tinshell-greeter-wallpaper-render-{}.png",
            std::process::id()
        ));
        let fixture = HeadlessSurface::render_png(RenderTarget::new(16.0, 9.0, 1.0), |canvas| {
            canvas.fill_rect(
                Rect::new(0.0, 0.0, 16.0, 9.0),
                Paint::new(0.2, 0.5, 0.8, 1.0),
            );
        })
        .unwrap();
        std::fs::write(&path, fixture).unwrap();
        let mut with_wallpaper = scene(&state, &settings, &palette);
        with_wallpaper.wallpaper_path = Some(&path);
        let walled = render_screen_png(&with_wallpaper, 1.0).unwrap();
        assert_ne!(base, walled);
        let blue = count_pixels(&walled, |r, g, b, a| a == 255 && b > r && b > g).unwrap();
        assert!(blue > 1440 * 900 / 2);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn preview_window_size_scales_the_same_card() {
        let state = card_state(false);
        let settings = settings();
        let palette = GreeterPalette::mirrored_defaults();
        let mut preview = scene(&state, &settings, &palette);
        preview.width = 620.0;
        preview.height = 420.0;
        let png = render_screen_png(&preview, 1.0).unwrap();
        let (_, (width, height)) = differing_pixels(&png, &png).unwrap();
        assert_eq!((width, height), (620, 420));
    }

    #[test]
    fn strip_renders_deterministic_cells_and_values_change_pixels() {
        let mut strip = strip_scene();
        let default_png = render_strip_png(&strip, 2.0).unwrap();
        let again = render_strip_png(&strip, 2.0).unwrap();
        assert_eq!(default_png, again);
        let (_, (width, height)) = differing_pixels(&default_png, &again).unwrap();
        assert_eq!(height, 280);
        assert_eq!(width, (strip.row_width() * 2.0) as i32);
        for cell in &mut strip.cells {
            if cell.name == "volume" {
                cell.sample.percent = Some(40.0);
                cell.sample.available = true;
            }
            if cell.name == "battery" {
                cell.sample.percent = Some(70.0);
                cell.sample.available = true;
            }
        }
        let valued_png = render_strip_png(&strip, 2.0).unwrap();
        assert_ne!(default_png, valued_png);
        for cell in &mut strip.cells {
            if cell.name == "volume" {
                cell.visible = false;
            }
        }
        let hidden_png = render_strip_png(&strip, 2.0).unwrap();
        assert_ne!(valued_png, hidden_png);
        assert!(strip.row_width() < 480.0);
    }

    #[test]
    fn unlocking_progress_dims_the_card_and_preview_lock_stays_transparent() {
        let state = card_state(true);
        let settings = settings();
        let palette = GreeterPalette::mirrored_defaults();
        let mut preview = scene(&state, &settings, &palette);
        preview.width = 620.0;
        preview.height = 420.0;
        preview.lock_background = false;
        let png = render_screen_png(&preview, 1.0).unwrap();
        let transparent = count_pixels(&png, |_, _, _, a| a == 0).unwrap();
        assert!(transparent > 0);
        let clean = render_screen_png(&preview, 1.0).unwrap();
        preview.card.unlocking = 0.5;
        let fading = render_screen_png(&preview, 1.0).unwrap();
        assert_ne!(clean, fading);
    }

    #[test]
    fn hovered_eye_halo_falls_off_radially_and_glyph_turns_white() {
        let state = card_state(false);
        let settings = settings();
        let palette = GreeterPalette::mirrored_defaults();
        let rest = render_screen_surface(&scene(&state, &settings, &palette), 1.0).unwrap();
        let mut hover_scene = scene(&state, &settings, &palette);
        hover_scene.card.hovered = Some(WidgetId(ID_EYE));
        let hover = render_screen_surface(&hover_scene, 1.0).unwrap();
        let layout = layout_for_screen(&hover_scene.card, 1440.0, 900.0);
        let eye = layout.eye;
        let (inner_magnitude, inner_channels) = halo_ring_diff(&rest, &hover, eye, 0.7, 0.85);
        let edge = halo_ring_diff(&rest, &hover, eye, 0.93, 1.0);
        assert!(
            inner_magnitude > 0.5,
            "inner halo should be visible: {inner_magnitude}"
        );
        let inner_spread = inner_channels
            .iter()
            .cloned()
            .fold(f64::NEG_INFINITY, f64::max)
            - inner_channels.iter().cloned().fold(f64::INFINITY, f64::min);
        assert!(
            inner_spread < 2.0 && inner_channels[0] > 0.0,
            "eye halo should be white, channel deltas {inner_channels:?}"
        );
        assert!(
            inner_magnitude > edge.0 * 2.5,
            "halo should fade toward the edge: inner={inner_magnitude} edge={edge:?}"
        );
        assert!(max_channel(&rest, eye) < 200);
        assert!(
            max_channel(&hover, eye) >= 245,
            "hovered eye glyph should render white"
        );
    }

    #[test]
    fn hovered_submit_halo_uses_off_white_field_accent() {
        let state = card_state(false);
        let settings = settings();
        let palette = GreeterPalette::mirrored_defaults();
        let rest = render_screen_surface(&scene(&state, &settings, &palette), 1.0).unwrap();
        let mut hover_scene = scene(&state, &settings, &palette);
        hover_scene.card.hovered = Some(WidgetId(ID_SUBMIT));
        let hover = render_screen_surface(&hover_scene, 1.0).unwrap();
        let layout = layout_for_screen(&hover_scene.card, 1440.0, 900.0);
        let (magnitude, channels) = halo_ring_diff(&rest, &hover, layout.submit, 0.65, 0.95);
        assert!(
            magnitude > 0.2,
            "submit halo should be visible: {magnitude}"
        );
        let spread = channels.iter().cloned().fold(f64::NEG_INFINITY, f64::max)
            - channels.iter().cloned().fold(f64::INFINITY, f64::min);
        assert!(
            spread < 2.0,
            "submit glow should be off-white, channel deltas {channels:?}"
        );
        assert!(channels[0] > 0.0 && channels[1] > 0.0 && channels[2] > 0.0);
    }

    #[test]
    fn full_login_with_strip_paints_bottom_centre_icons() {
        let state = card_state(false);
        let settings = settings();
        let palette = GreeterPalette::mirrored_defaults();
        let mut login = scene(&state, &settings, &palette);
        login.strip = Some(strip_scene());
        let png = render_screen_png(&login, 1.0).unwrap();
        let (_, (width, height)) = differing_pixels(&png, &png).unwrap();
        assert_eq!((width, height), (1440, 900));
        let bottom = count_pixels(&png, |_, _, _, a| a > 0).unwrap();
        assert!(bottom > 1000);
    }

    fn render_login_focus(state: &LoginCardState, focus: CardFocus) -> ImageSurface {
        let settings = settings();
        let palette = GreeterPalette::mirrored_defaults();
        let scene = ScreenScene {
            card: CardScene {
                state,
                settings: &settings,
                palette: &palette,
                clock_time: "12:00".into(),
                clock_date: "Sat, Aug 8".into(),
                focus,
                hovered: None,
                password_visible: false,
                unlocking: 0.0,
            },
            width: 1440.0,
            height: 900.0,
            lock_background: state.lock_mode,
            wallpaper_path: None,
            strip: None,
        };
        render_screen_surface(&scene, 1.0).unwrap()
    }

    fn differing_columns(left: &ImageSurface, right: &ImageSurface, rect: Rect) -> Vec<i32> {
        let mut columns = Vec::new();
        for y in rect.y.ceil() as i32..rect.bottom().floor() as i32 {
            for x in rect.x.ceil() as i32..rect.right().floor() as i32 {
                if raw_pixel(left, x, y) != raw_pixel(right, x, y) {
                    columns.push(x);
                }
            }
        }
        columns
    }

    #[test]
    fn focused_fields_paint_visible_caret_selection_and_hide_unfocused() {
        let mut state = card_state(false);
        state.user.set_text("alice");
        state.user.set_cursor(0);
        let settings = settings();
        let palette = GreeterPalette::mirrored_defaults();
        let focused_scene = scene(&state, &settings, &palette);
        let layout = layout_for_screen(&focused_scene.card, 1440.0, 900.0);
        let fields = [
            (
                layout.user_field.unwrap(),
                CardFocus::User,
                CardFocus::Password,
            ),
            (layout.password_field, CardFocus::Password, CardFocus::User),
        ];
        for (field, focus, other) in fields {
            let focused = render_login_focus(&state, focus);
            let unfocused = render_login_focus(&state, other);
            let inner = entry_inner_rect(field);
            let columns = differing_columns(&focused, &unfocused, inner);
            assert!(!columns.is_empty(), "focused {focus:?} field paints caret");
            let min = *columns.iter().min().unwrap();
            assert!(
                (min as f64 - inner.x).abs() <= 3.0,
                "empty/start caret at {min}, field starts {}",
                inner.x
            );
        }
        state.password.set_text("secret");
        state.password.set_cursor(3);
        let focused = render_login_focus(&state, CardFocus::Password);
        let unfocused = render_login_focus(&state, CardFocus::User);
        let inner = entry_inner_rect(layout.password_field);
        let expected = field_caret_x(&state.password, layout.password_field, 3);
        let columns = differing_columns(&focused, &unfocused, inner);
        assert!(!columns.is_empty());
        let min = *columns.iter().min().unwrap() as f64;
        assert!(
            (min - expected).abs() <= 3.0,
            "masked caret at {min}, expected {expected}"
        );
        state.password.set_selection(0, 3);
        let selected = render_login_focus(&state, CardFocus::Password);
        let columns = differing_columns(&selected, &focused, inner);
        assert!(!columns.is_empty(), "selection highlight paints");
    }

    fn rect_center(rect: Rect) -> Point {
        Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
    }

    #[test]
    fn greeter_fields_report_text_cursor_and_controls_default() {
        let settings = settings();
        let state = card_state(false);
        let palette = GreeterPalette::mirrored_defaults();
        let render_scene = scene(&state, &settings, &palette);
        let layout = layout_for_screen(&render_scene.card, 1440.0, 900.0);
        let hits = hit_map(&layout, &state);
        assert_eq!(
            hits.cursor_at(rect_center(layout.user_field.unwrap())),
            tinshell_ui::CursorRole::Text
        );
        assert_eq!(
            hits.cursor_at(rect_center(layout.password_field)),
            tinshell_ui::CursorRole::Text
        );
        assert_eq!(
            hits.cursor_at(rect_center(layout.eye)),
            tinshell_ui::CursorRole::Default
        );
        assert_eq!(
            hits.cursor_at(rect_center(layout.submit)),
            tinshell_ui::CursorRole::Default
        );
        assert_eq!(
            hits.cursor_at(Point::new(2.0, 2.0)),
            tinshell_ui::CursorRole::Default
        );
        let lock = card_state(true);
        let lock_layout = layout_for_screen(&scene(&lock, &settings, &palette).card, 1440.0, 900.0);
        let lock_hits = hit_map(&lock_layout, &lock);
        assert_eq!(
            lock_hits.cursor_at(rect_center(lock_layout.password_field)),
            tinshell_ui::CursorRole::Text
        );
        assert_eq!(
            lock_hits.cursor_at(rect_center(lock_layout.submit)),
            tinshell_ui::CursorRole::Default
        );
    }
}
