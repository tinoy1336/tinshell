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
use tinshell_ui::glow::draw_text_shadow;
use tinshell_ui::image::paint_image_region;
use tinshell_ui::text::measure_canvas;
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

/// Width of the visible icon row in logical pixels.
pub(crate) fn visible_row_width(
    visible: impl Iterator<Item = bool>,
    icon_size: f64,
    spacing: f64,
) -> f64 {
    let count = visible.filter(|visible| *visible).count();
    if count == 0 {
        return 0.0;
    }
    count as f64 * icon_size + (count as f64 - 1.0) * spacing
}

impl StripRenderScene {
    /// Width of the visible icon row in logical pixels.
    pub fn row_width(&self) -> f64 {
        visible_row_width(
            self.cells.iter().map(|cell| cell.visible),
            self.config.layout.icon_size,
            self.config.layout.spacing,
        )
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
    measure_canvas(|canvas| {
        let mut fitted = style.clone();
        fitted.wrap_width = wrap_width;
        let layout = canvas.pango_layout_logical(text, &fitted);
        let metrics = canvas.layout_metrics(&layout);
        (metrics.logical_width, metrics.logical_height)
    })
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

mod card;
use card::*;
pub use card::{draw_card, field_caret_x, field_drag_to_x, field_index_at_x, field_press_at_x};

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
#[path = "render_tests.rs"]
mod tests;
