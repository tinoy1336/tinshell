//! Floating card shell, header and action bar rendering for the slice.

use tinshell_draw::{Canvas, CornerRadii, Paint, Rect, TextStyle, TextStyleWeight};
use tinshell_theme::Theme;
use tinshell_window::{WindowAppId, WindowIdentity, WindowSizeRules, WindowSpec};

use crate::config::SliceConfig;

pub const CARD_WIDTH: f64 = 320.0;
pub const CARD_HEIGHT: f64 = 165.0;
pub const CARD_HEADER_PAD_TOP: f64 = 6.0;
pub const CARD_HEADER_PAD_SIDE: f64 = 10.0;
pub const CARD_HEADER_PAD_BOTTOM: f64 = 4.0;
pub const CARD_BTN_WIDTH: f64 = 34.0;
pub const CARD_BTN_HEIGHT: f64 = 28.0;
pub const CARD_BTN_RADIUS: f64 = 8.0;
pub const CARD_BTN_GAP: f64 = 2.0;
pub const CARD_STATUS_PAD_TOP: f64 = 4.0;
pub const CARD_STATUS_PAD_SIDE: f64 = 10.0;
pub const CARD_ACTION_PAD_BOTTOM: f64 = 8.0;
pub const CARD_ACTION_PAD_SIDE: f64 = 10.0;
pub const CARD_ACTION_GAP: f64 = 8.0;
pub const CARD_ACTION_HEIGHT: f64 = 30.0;
pub const CARD_ACTION_PAD_X: f64 = 16.0;
pub const CARD_ACTION_FONT_SIZE: f64 = 14.0;
pub const CARD_TITLE_FONT_SIZE: f64 = 13.0;
pub const CARD_GLYPH_SIZE: f64 = 14.0;

pub const GLYPH_BACK: &str = "\u{f004d}"; // md-arrow_left
pub const GLYPH_FWD: &str = "\u{f0054}"; // md-arrow_right
pub const GLYPH_RELOAD: &str = "\u{f0453}"; // md-reload
pub const GLYPH_EYE: &str = "\u{f0208}"; // md-eye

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
    pub back_button: Rect,
    pub forward_button: Rect,
    pub reload_button: Rect,
    pub eye_button: Rect,
    pub title_origin: (f64, f64),
    pub title_max_width: f64,
    pub status_origin: (f64, f64),
    pub action_bar: Rect,
}

impl CardGeometry {
    pub fn new() -> Self {
        let header_height = CARD_HEADER_PAD_TOP + CARD_BTN_HEIGHT + CARD_HEADER_PAD_BOTTOM + 1.0;
        let button_y = CARD_HEADER_PAD_TOP;
        let back_x = CARD_HEADER_PAD_SIDE;
        let forward_x = back_x + CARD_BTN_WIDTH + CARD_BTN_GAP;
        let eye_x = CARD_WIDTH - CARD_HEADER_PAD_SIDE - CARD_BTN_WIDTH;
        let reload_x = eye_x - CARD_BTN_GAP - CARD_BTN_WIDTH;
        let title_x = forward_x + CARD_BTN_WIDTH + CARD_BTN_GAP;
        let title_max_width = reload_x - title_x - CARD_BTN_GAP;
        let action_bar = Rect::new(
            0.0,
            CARD_HEIGHT - CARD_ACTION_PAD_BOTTOM - CARD_ACTION_HEIGHT,
            CARD_WIDTH,
            CARD_ACTION_HEIGHT,
        );
        Self {
            surface: Rect::new(0.0, 0.0, CARD_WIDTH, CARD_HEIGHT),
            header: Rect::new(0.0, 0.0, CARD_WIDTH, header_height),
            hairline_y: header_height - 1.0,
            back_button: Rect::new(back_x, button_y, CARD_BTN_WIDTH, CARD_BTN_HEIGHT),
            forward_button: Rect::new(forward_x, button_y, CARD_BTN_WIDTH, CARD_BTN_HEIGHT),
            reload_button: Rect::new(reload_x, button_y, CARD_BTN_WIDTH, CARD_BTN_HEIGHT),
            eye_button: Rect::new(eye_x, button_y, CARD_BTN_WIDTH, CARD_BTN_HEIGHT),
            title_origin: (title_x, CARD_HEADER_PAD_TOP),
            title_max_width,
            status_origin: (CARD_STATUS_PAD_SIDE, header_height + CARD_STATUS_PAD_TOP),
            action_bar,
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

fn draw_card_button(canvas: &Canvas, rect: Rect, glyph: &str, theme: &Theme, family: &str) {
    canvas.fill_rounded_rect(
        rect,
        CornerRadii::uniform(CARD_BTN_RADIUS),
        Paint::new(0.0, 0.0, 0.0, 0.0),
    );
    let _ = canvas.draw_glyph(
        rect.x + rect.width / 2.0,
        rect.y + rect.height / 2.0,
        glyph,
        family,
        CARD_GLYPH_SIZE,
        theme.ink,
        TextStyleWeight::Normal,
        None,
    );
}

fn pango_size(canvas: &Canvas, text: &str, style: &TextStyle) -> (f64, f64) {
    let layout = canvas.pango_layout(text, style);
    let metrics = canvas.layout_metrics(&layout);
    (metrics.logical_width, metrics.logical_height)
}

fn draw_pango_centred(canvas: &Canvas, x: f64, centre_y: f64, text: &str, style: &TextStyle) {
    let (_, height) = pango_size(canvas, text, style);
    canvas.draw_text(x, centre_y - height / 2.0, text, style);
}

/// Draw the card window: panel fill, header controls, status line and action
/// bar.
pub fn draw_card(config: &SliceConfig, canvas: &Canvas, state: &CardState, theme: &Theme) {
    let geometry = CardGeometry::new();
    let family = &config.fonts.family;

    canvas.fill_rounded_rect(
        geometry.surface,
        CornerRadii::uniform(theme.panel_radius),
        theme.panel,
    );
    canvas.fill_rect(
        Rect::new(0.0, geometry.hairline_y, CARD_WIDTH, 1.0),
        theme.hairline,
    );

    draw_card_button(canvas, geometry.back_button, GLYPH_BACK, theme, family);
    draw_card_button(canvas, geometry.forward_button, GLYPH_FWD, theme, family);
    draw_card_button(canvas, geometry.reload_button, GLYPH_RELOAD, theme, family);
    draw_card_button(canvas, geometry.eye_button, GLYPH_EYE, theme, family);

    let header_centre_y = CARD_HEADER_PAD_TOP + CARD_BTN_HEIGHT / 2.0;
    let title_style = TextStyle::new(CARD_TITLE_FONT_SIZE, theme.ink_muted).ellipsized();
    let title_layout = canvas.pango_layout(&state.title, &title_style);
    title_layout.set_width((geometry.title_max_width * f64::from(pango::SCALE)).round() as i32);
    let title_metrics = canvas.layout_metrics(&title_layout);
    canvas.draw_text(
        geometry.title_origin.0,
        header_centre_y - title_metrics.logical_height / 2.0,
        &state.title,
        &title_style,
    );

    let status_style = TextStyle::new(theme.font_size_body, theme.ink_muted);
    let (_, status_height) = pango_size(canvas, &state.status, &status_style);
    canvas.draw_text(
        geometry.status_origin.0,
        geometry.status_origin.1,
        &state.status,
        &status_style,
    );
    let status_bottom = geometry.status_origin.1 + status_height;
    debug_assert!(status_bottom < geometry.action_bar.y);

    let cancel_style = TextStyle::new(CARD_ACTION_FONT_SIZE, theme.ink);
    let open_style = TextStyle::new(CARD_ACTION_FONT_SIZE, theme.surface).bold();
    let (cancel_text_w, _) = pango_size(canvas, &state.cancel, &cancel_style);
    let (open_text_w, _) = pango_size(canvas, &state.open, &open_style);
    let cancel_w = cancel_text_w.ceil() + 2.0 * CARD_ACTION_PAD_X;
    let open_w = open_text_w.ceil() + 2.0 * CARD_ACTION_PAD_X;
    let open_right = CARD_WIDTH - CARD_ACTION_PAD_SIDE;
    let open_rect = Rect::new(
        open_right - open_w,
        geometry.action_bar.y,
        open_w,
        CARD_ACTION_HEIGHT,
    );
    let cancel_rect = Rect::new(
        open_rect.x - CARD_ACTION_GAP - cancel_w,
        geometry.action_bar.y,
        cancel_w,
        CARD_ACTION_HEIGHT,
    );
    canvas.fill_rounded_rect(
        cancel_rect,
        CornerRadii::uniform(CARD_BTN_RADIUS),
        theme.wash,
    );
    draw_pango_centred(
        canvas,
        cancel_rect.x + CARD_ACTION_PAD_X,
        cancel_rect.y + CARD_ACTION_HEIGHT / 2.0,
        &state.cancel,
        &cancel_style,
    );
    canvas.fill_rounded_rect(
        open_rect,
        CornerRadii::uniform(CARD_BTN_RADIUS),
        theme.accent,
    );
    draw_pango_centred(
        canvas,
        open_rect.x + CARD_ACTION_PAD_X,
        open_rect.y + CARD_ACTION_HEIGHT / 2.0,
        &state.open,
        &open_style,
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
        assert_eq!(geometry.header, Rect::new(0.0, 0.0, 320.0, 39.0));
        assert_eq!(geometry.hairline_y, 38.0);
        assert_eq!(geometry.back_button, Rect::new(10.0, 6.0, 34.0, 28.0));
        assert_eq!(geometry.forward_button, Rect::new(46.0, 6.0, 34.0, 28.0));
        assert_eq!(geometry.eye_button, Rect::new(276.0, 6.0, 34.0, 28.0));
        assert_eq!(geometry.reload_button, Rect::new(240.0, 6.0, 34.0, 28.0));
        assert_eq!(geometry.title_origin, (82.0, 6.0));
        assert_eq!(geometry.title_max_width, 156.0);
        assert_eq!(geometry.action_bar, Rect::new(0.0, 127.0, 320.0, 30.0));
        assert_eq!(geometry.status_origin, (10.0, 43.0));
        let controls = geometry.header_controls();
        for (index, control) in controls.iter().enumerate() {
            assert!(control.x >= 0.0);
            assert!(control.right() <= CARD_WIDTH);
            assert!(control.bottom() <= geometry.header.bottom());
            for other in controls.iter().skip(index + 1) {
                assert!(control.right() <= other.x || other.right() <= control.x);
            }
        }
        assert!(geometry.back_button.right() < geometry.title_origin.0);
        assert!(geometry.title_origin.0 + geometry.title_max_width < geometry.reload_button.x);
        assert!(geometry.action_bar.y > geometry.status_origin.1);
        assert_eq!(
            geometry.action_bar.bottom(),
            CARD_HEIGHT - CARD_ACTION_PAD_BOTTOM
        );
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
    fn card_fill_corner_hairline_and_primary_action_tokens_land() {
        let config = SliceConfig::default();
        let state = CardState::sample();
        let theme = Theme::builtin();
        let (surface, _) = render_card(&config, &state);
        assert_eq!(surface_pixel(&surface, 0, 0).3, 0);
        let (pr, pg, pb, pa) = surface_pixel(&surface, 160, 80);
        assert!(
            (124..=132).contains(&pa),
            "panel fill should follow 0.5 alpha: alpha={pa}"
        );
        assert!(pr < 20 && pg < 20 && pb < 25, "panel base should be dark");
        let (_, _, _, above_hairline) = surface_pixel(&surface, 160, 37);
        let (hr, hg, hb, ha) = surface_pixel(&surface, 160, 38);
        assert!(ha > above_hairline);
        assert!(
            hr + hg + hb > 40,
            "hairline should brighten the pixel, got ({hr}, {hg}, {hb}, {ha})"
        );
        let target = theme.accent;
        assert!(target.b > target.r);
        let (or, og, ob, oa) = surface_pixel(&surface, 300, 142);
        assert!(
            oa > 180 && ob > or + 30 && ob > og + 10,
            "primary button should carry accent colour, got ({or}, {og}, {ob}, {oa})"
        );
    }

    #[test]
    fn status_line_is_painted_below_header() {
        let config = SliceConfig::default();
        let state = CardState::sample();
        let (surface, _) = render_card(&config, &state);
        let geometry = CardGeometry::new();
        let mut painted = 0usize;
        for y in 40..70 {
            for x in 10..120 {
                if surface_pixel(&surface, x, y).0 > 90 {
                    painted += 1;
                }
            }
        }
        assert!(
            painted > 20,
            "status text should paint below header, got {painted}"
        );
        assert!(geometry.status_origin.1 < geometry.action_bar.y);
    }
}
