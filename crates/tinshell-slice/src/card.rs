//! Floating card shell, header and action bar rendering for the slice.

use tinshell_draw::{Canvas, CornerRadii, Paint, Rect, TextStyle};
use tinshell_theme::Theme;
use tinshell_window::{WindowAppId, WindowIdentity, WindowSizeRules, WindowSpec};

use crate::config::SliceConfig;

pub const CARD_WIDTH: f64 = 320.0;
pub const CARD_HEIGHT: f64 = 165.0;
pub const CARD_HEADER_HEIGHT: f64 = 45.0;
pub const CARD_HEADER_PAD_TOP: f64 = 6.0;
pub const CARD_HEADER_PAD_SIDE: f64 = 10.0;
pub const CARD_HEADER_PAD_BOTTOM: f64 = 4.0;
pub const CARD_HEADER_CONTENT_HEIGHT: f64 = 34.0;
pub const CARD_BTN_WIDTH: f64 = 54.0;
pub const CARD_BTN_HEIGHT: f64 = 34.0;
pub const CARD_BTN_PAD_X: f64 = 10.0;
pub const CARD_BTN_PAD_Y: f64 = 3.0;
pub const CARD_BTN_RADIUS: f64 = 8.0;
pub const CARD_BTN_GAP: f64 = 2.0;
pub const CARD_STATUS_TOP: f64 = 45.0;
pub const CARD_STATUS_PAD_TOP: f64 = 4.0;
pub const CARD_STATUS_PAD_BOTTOM: f64 = 6.0;
pub const CARD_STATUS_PAD_SIDE: f64 = 10.0;
pub const CARD_STATUS_HEIGHT: f64 = 26.0;
pub const CARD_ACTION_TOP: f64 = 71.0;
pub const CARD_ACTION_PAD_TOP: f64 = 8.0;
pub const CARD_ACTION_PAD_BOTTOM: f64 = 8.0;
pub const CARD_ACTION_PAD_SIDE: f64 = 10.0;
pub const CARD_ACTION_GAP: f64 = 8.0;
pub const CARD_ACTION_HEIGHT: f64 = 41.0;
pub const CARD_ACTION_PAD_X: f64 = 16.0;
pub const CARD_ACTION_PAD_Y: f64 = 5.0;
// Inherited GTK button font: 10 pt at the pinned 168 dpi, in Pango units.
pub const CARD_ACTION_FONT_SIZE: f64 = 23893.0 / 1024.0;
pub const CARD_TITLE_FONT_SIZE: f64 = 13.0;
pub const CARD_STATUS_FONT_SIZE: f64 = 12.0;
pub const CARD_GLYPH_SIZE: f64 = 14.0;

pub const GLYPH_BACK: &str = "\u{f004d}"; // md-arrow_left
pub const GLYPH_FWD: &str = "\u{f0054}"; // md-arrow_right
pub const GLYPH_RELOAD: &str = "\u{f0453}"; // md-reload
pub const GLYPH_EYE: &str = "\u{f0208}"; // md-eye

// `.card-primary` sets colour #1a1a1a.
const PRIMARY_ACTION_INK: Paint = Paint::new(26.0 / 255.0, 26.0 / 255.0, 26.0 / 255.0, 1.0);

#[derive(Debug, Clone, PartialEq)]
pub struct CardState {
    pub title: String,
    pub status: String,
    pub cancel: String,
    pub open: String,
}

impl CardState {
    pub fn sample() -> Self {
        Self {
            title: "harness".to_string(),
            status: "3 items".to_string(),
            cancel: "Cancel".to_string(),
            open: "Open".to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CardGeometry {
    pub surface: Rect,
    pub header: Rect,
    pub hairline_y: f64,
    pub header_content: Rect,
    pub back_button: Rect,
    pub forward_button: Rect,
    pub reload_button: Rect,
    pub eye_button: Rect,
    pub title_box: Rect,
    pub status_box: Rect,
    pub action_bar: Rect,
}

impl CardGeometry {
    pub fn new() -> Self {
        let content_x = CARD_HEADER_PAD_SIDE;
        let content_y = CARD_HEADER_PAD_TOP;
        let content_width = CARD_WIDTH - 2.0 * CARD_HEADER_PAD_SIDE;
        let back_x = content_x;
        let forward_x = back_x + CARD_BTN_WIDTH + CARD_BTN_GAP;
        let eye_x = CARD_WIDTH - CARD_HEADER_PAD_SIDE - CARD_BTN_WIDTH;
        let reload_x = eye_x - CARD_BTN_GAP - CARD_BTN_WIDTH;
        let title_x = forward_x + CARD_BTN_WIDTH + CARD_BTN_GAP;
        let title_width = reload_x - CARD_BTN_GAP - title_x;
        Self {
            surface: Rect::new(0.0, 0.0, CARD_WIDTH, CARD_HEIGHT),
            header: Rect::new(0.0, 0.0, CARD_WIDTH, CARD_HEADER_HEIGHT),
            hairline_y: CARD_HEADER_HEIGHT - 1.0,
            header_content: Rect::new(
                content_x,
                content_y,
                content_width,
                CARD_HEADER_CONTENT_HEIGHT,
            ),
            back_button: Rect::new(back_x, content_y, CARD_BTN_WIDTH, CARD_BTN_HEIGHT),
            forward_button: Rect::new(forward_x, content_y, CARD_BTN_WIDTH, CARD_BTN_HEIGHT),
            reload_button: Rect::new(reload_x, content_y, CARD_BTN_WIDTH, CARD_BTN_HEIGHT),
            eye_button: Rect::new(eye_x, content_y, CARD_BTN_WIDTH, CARD_BTN_HEIGHT),
            title_box: Rect::new(title_x, content_y, title_width, CARD_HEADER_CONTENT_HEIGHT),
            status_box: Rect::new(
                CARD_STATUS_PAD_SIDE,
                CARD_STATUS_TOP + CARD_STATUS_PAD_TOP,
                CARD_WIDTH - 2.0 * CARD_STATUS_PAD_SIDE,
                CARD_STATUS_HEIGHT - CARD_STATUS_PAD_TOP - CARD_STATUS_PAD_BOTTOM,
            ),
            action_bar: Rect::new(
                0.0,
                CARD_ACTION_TOP,
                CARD_WIDTH,
                CARD_ACTION_HEIGHT + CARD_ACTION_PAD_TOP + CARD_ACTION_PAD_BOTTOM,
            ),
        }
    }

    pub fn header_controls(&self) -> [Rect; 4] {
        [
            self.back_button,
            self.forward_button,
            self.reload_button,
            self.eye_button,
        ]
    }
}

impl Default for CardGeometry {
    fn default() -> Self {
        Self::new()
    }
}

/// Window descriptor for the floating card in `identity`'s deployment.
pub fn card_window_spec(identity: &WindowIdentity) -> WindowSpec {
    WindowSpec::xdg(
        identity.app_id(WindowAppId::Files),
        "files",
        WindowSizeRules::pinned(CARD_WIDTH as u32, CARD_HEIGHT as u32),
    )
}

fn layout_natural_width(canvas: &Canvas, text: &str, style: &TextStyle) -> f64 {
    let layout = canvas.pango_layout_logical(text, style);
    canvas.layout_metrics(&layout).logical_width.ceil()
}

fn centred_origin(
    box_rect: Rect,
    logical_width: f64,
    logical_height: f64,
    align_left: bool,
) -> (f64, f64) {
    let x = if align_left {
        box_rect.x
    } else {
        box_rect.x + ((box_rect.width - logical_width) / 2.0).floor()
    };
    let y = box_rect.y + ((box_rect.height - logical_height) / 2.0).floor();
    (x, y)
}

fn draw_glyph_button(canvas: &Canvas, button: Rect, glyph: &str, family: &str, colour: Paint) {
    let style = TextStyle::new(CARD_GLYPH_SIZE, colour).bold();
    let mut style = style;
    style.family = family.to_string();
    let layout = canvas.pango_layout_logical(glyph, &style);
    let metrics = canvas.layout_metrics(&layout);
    let dx = ((metrics.ink_x + metrics.ink_width / 2.0)
        - (metrics.logical_x + metrics.logical_width / 2.0))
        .round();
    let margin_end = if dx > 0.0 { dx * 2.0 } else { 0.0 };
    let content = Rect::new(
        button.x + CARD_BTN_PAD_X,
        button.y + CARD_BTN_PAD_Y,
        button.width - 2.0 * CARD_BTN_PAD_X,
        button.height - 2.0 * CARD_BTN_PAD_Y,
    );
    let label = Rect::new(
        content.x,
        content.y,
        content.width - margin_end,
        content.height,
    );
    let (x, y) = centred_origin(label, metrics.logical_width, metrics.logical_height, false);
    canvas.draw_layout(x, y, &layout);
}

fn draw_action_button(canvas: &Canvas, rect: Rect, text: &str, style: &TextStyle, fill: Paint) {
    canvas.fill_rounded_rect(rect, CornerRadii::uniform(CARD_BTN_RADIUS), fill);
    let layout = canvas.pango_layout_logical(text, style);
    let metrics = canvas.layout_metrics(&layout);
    let content = Rect::new(
        rect.x + CARD_ACTION_PAD_X,
        rect.y + CARD_ACTION_PAD_Y,
        rect.width - 2.0 * CARD_ACTION_PAD_X,
        rect.height - 2.0 * CARD_ACTION_PAD_Y,
    );
    let (x, y) = centred_origin(
        content,
        metrics.logical_width,
        metrics.logical_height,
        false,
    );
    canvas.draw_layout(x, y, &layout);
}

/// Draw the card window: panel fill, header controls, status line and action
/// bar.
pub fn draw_card(config: &SliceConfig, canvas: &Canvas, state: &CardState, theme: &Theme) {
    let geometry = CardGeometry::new();
    let family = config.fonts.family.as_str();

    canvas.fill_rect(geometry.surface, theme.panel);
    canvas.fill_rect(
        Rect::new(0.0, geometry.hairline_y, CARD_WIDTH, 1.0),
        theme.hairline,
    );

    for (rect, glyph) in [
        (geometry.back_button, GLYPH_BACK),
        (geometry.forward_button, GLYPH_FWD),
        (geometry.reload_button, GLYPH_RELOAD),
        (geometry.eye_button, GLYPH_EYE),
    ] {
        draw_glyph_button(canvas, rect, glyph, family, theme.ink.into());
    }

    let muted = Paint::new(
        f64::from(theme.ink.r) / 255.0,
        f64::from(theme.ink.g) / 255.0,
        f64::from(theme.ink.b) / 255.0,
        0.5,
    );
    let title_style = TextStyle::new(CARD_TITLE_FONT_SIZE, muted);
    let title_layout = canvas.pango_layout_logical(&state.title, &title_style);
    let title_metrics = canvas.layout_metrics(&title_layout);
    let (title_x, title_y) = centred_origin(
        geometry.title_box,
        title_metrics.logical_width,
        title_metrics.logical_height,
        true,
    );
    canvas.draw_layout(title_x, title_y, &title_layout);

    let status_style = TextStyle::new(CARD_STATUS_FONT_SIZE, muted);
    let status_layout = canvas.pango_layout_logical(&state.status, &status_style);
    let status_metrics = canvas.layout_metrics(&status_layout);
    let (status_x, status_y) = centred_origin(
        geometry.status_box,
        status_metrics.logical_width,
        status_metrics.logical_height,
        true,
    );
    canvas.draw_layout(status_x, status_y, &status_layout);

    let cancel_style = TextStyle::new(CARD_ACTION_FONT_SIZE, theme.ink).bold();
    let open_style = TextStyle::new(CARD_ACTION_FONT_SIZE, PRIMARY_ACTION_INK).semi_bold();
    let cancel_w =
        layout_natural_width(canvas, &state.cancel, &cancel_style) + 2.0 * CARD_ACTION_PAD_X;
    let open_w = layout_natural_width(canvas, &state.open, &open_style) + 2.0 * CARD_ACTION_PAD_X;
    let open_right = CARD_WIDTH - CARD_ACTION_PAD_SIDE;
    let button_y = CARD_ACTION_TOP + CARD_ACTION_PAD_TOP;
    let open_rect = Rect::new(open_right - open_w, button_y, open_w, CARD_ACTION_HEIGHT);
    let cancel_rect = Rect::new(
        open_rect.x - CARD_ACTION_GAP - cancel_w,
        button_y,
        cancel_w,
        CARD_ACTION_HEIGHT,
    );
    let secondary_fill = Paint::new(
        f64::from(theme.ink.r) / 255.0,
        f64::from(theme.ink.g) / 255.0,
        f64::from(theme.ink.b) / 255.0,
        0.1,
    );
    draw_action_button(
        canvas,
        cancel_rect,
        &state.cancel,
        &cancel_style,
        secondary_fill,
    );
    draw_action_button(
        canvas,
        open_rect,
        &state.open,
        &open_style,
        theme.accent.into(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SliceConfig;

    fn surface_pixel(surface: &cairo::ImageSurface, x: i32, y: i32) -> (u8, u8, u8, u8) {
        let stride = surface.stride();
        let mut pixel = (0, 0, 0, 0);
        surface
            .with_data(|data| {
                let offset = (y * stride + x * 4) as usize;
                pixel = (
                    data[offset + 2],
                    data[offset + 1],
                    data[offset],
                    data[offset + 3],
                );
            })
            .unwrap();
        pixel
    }

    fn render_card(config: &SliceConfig, state: &CardState) -> (cairo::ImageSurface, Vec<u8>) {
        let theme = Theme::builtin();
        let (surface, cr) = Canvas::new_surface(CARD_WIDTH as i32, CARD_HEIGHT as i32).unwrap();
        let canvas = Canvas::new(&cr);
        canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
        draw_card(config, &canvas, state, &theme);
        surface.flush();
        let mut bytes = Vec::new();
        surface
            .with_data(|data| bytes.extend_from_slice(data))
            .unwrap();
        (surface, bytes)
    }

    #[test]
    fn header_and_action_geometry_do_not_overlap() {
        let geometry = CardGeometry::new();
        assert_eq!(geometry.header.height, CARD_HEADER_HEIGHT);
        assert_eq!(geometry.hairline_y, CARD_HEADER_HEIGHT - 1.0);
        assert_eq!(
            geometry.back_button,
            Rect::new(10.0, 6.0, CARD_BTN_WIDTH, CARD_BTN_HEIGHT)
        );
        assert_eq!(geometry.forward_button.x, 66.0);
        assert_eq!(geometry.reload_button.x, 200.0);
        assert_eq!(geometry.eye_button.x, 256.0);
        assert_eq!(geometry.title_box, Rect::new(122.0, 6.0, 76.0, 34.0));
        assert_eq!(geometry.status_box, Rect::new(10.0, 49.0, 300.0, 16.0));
        assert_eq!(geometry.action_bar.y, 71.0);
        assert_eq!(geometry.action_bar.height, 57.0);
        let controls = geometry.header_controls();
        for (index, control) in controls.iter().enumerate() {
            assert!(control.x >= 0.0);
            assert!(control.right() <= CARD_WIDTH);
            assert!(control.bottom() <= geometry.header.bottom());
            for other in controls.iter().skip(index + 1) {
                assert!(control.right() <= other.x || other.right() <= control.x);
            }
        }
        assert!(geometry.back_button.right() < geometry.title_box.x);
        assert!(geometry.title_box.right() < geometry.reload_button.x);
        assert_eq!(geometry.action_bar.bottom(), 128.0);
    }

    #[test]
    fn card_window_descriptor_uses_dev_app_id_and_pinned_size() {
        let identity = WindowIdentity::development("slice");
        let spec = card_window_spec(&identity);
        match spec.kind {
            tinshell_window::WindowKind::Xdg {
                app_id,
                title,
                size,
            } => {
                assert_eq!(app_id, "io.Astal.files.v2dev.slice");
                assert_eq!(title, "files");
                assert_eq!(size.resolve(None, None), (320, 165));
                assert_eq!(size.resolve(Some(1440), Some(1800)), (320, 165));
            }
            other => panic!("expected xdg window, got {other:?}"),
        }
        let production = card_window_spec(&WindowIdentity::production());
        match production.kind {
            tinshell_window::WindowKind::Xdg { app_id, .. } => assert_eq!(app_id, "io.Astal.files"),
            other => panic!("expected xdg window, got {other:?}"),
        }
    }

    #[test]
    fn card_fill_hairline_and_primary_action_tokens_land() {
        let config = SliceConfig::default();
        let state = CardState::sample();
        let (surface, _) = render_card(&config, &state);
        let (_, _, _, corner_alpha) = surface_pixel(&surface, 0, 0);
        assert_eq!(corner_alpha, 128);
        let (pr, pg, pb, pa) = surface_pixel(&surface, 160, 70);
        assert_eq!((pr, pg, pb, pa), (5, 6, 8, 128));
        let (_, _, _, above_hairline) = surface_pixel(&surface, 160, 43);
        let (hr, hg, hb, ha) = surface_pixel(&surface, 160, 44);
        assert_eq!(above_hairline, 128);
        assert!(ha > above_hairline);
        assert!(
            hr + hg + hb > 40,
            "hairline should brighten the pixel, got ({hr}, {hg}, {hb}, {ha})"
        );
        let (or, og, ob, oa) = surface_pixel(&surface, 300, 100);
        assert_eq!((or, og, ob, oa), (138, 181, 247, 255));
    }

    #[test]
    fn status_line_sits_between_header_and_action_bar() {
        let config = SliceConfig::default();
        let state = CardState::sample();
        let (surface, _) = render_card(&config, &state);
        let mut painted = 0usize;
        for y in 49..65 {
            for x in 10..120 {
                if surface_pixel(&surface, x, y).0 > 20 {
                    painted += 1;
                }
            }
        }
        assert!(
            painted > 20,
            "status text should paint below header, got {painted}"
        );
        let geometry = CardGeometry::new();
        assert!(geometry.status_box.bottom() <= geometry.action_bar.y);
    }
}
