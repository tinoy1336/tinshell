//! Shared floating card window shape and lifecycle.

use tinshell_draw::{Canvas, Rect};
use tinshell_window::{WindowAppId, WindowIdentity, WindowSizeRules, WindowSpec};

use crate::card::header::CardHeaderSpec;
use crate::card::palette::CardPalette;

pub const CARD_MIN_WIDTH: f64 = 520.0;
pub const CARD_MIN_HEIGHT: f64 = 360.0;

pub const CARD_HEADER_PAD_TOP: f64 = 6.0;
pub const CARD_HEADER_PAD_SIDE: f64 = 10.0;
pub const CARD_HEADER_PAD_BOTTOM: f64 = 4.0;
pub const CARD_HEADER_CONTENT_HEIGHT: f64 = 34.0;
pub const CARD_HEADER_HEIGHT: f64 =
    CARD_HEADER_PAD_TOP + CARD_HEADER_CONTENT_HEIGHT + CARD_HEADER_PAD_BOTTOM + 1.0;

pub const CARD_BTN_WIDTH: f64 = 54.0;
pub const CARD_BTN_HEIGHT: f64 = 34.0;
pub const CARD_BTN_PAD_X: f64 = 10.0;
pub const CARD_BTN_PAD_Y: f64 = 3.0;
pub const CARD_BTN_RADIUS: f64 = 8.0;
pub const CARD_BTN_GAP: f64 = 2.0;
pub const CARD_GLYPH_SIZE: f64 = 14.0;

pub const CARD_STATUS_HEIGHT: f64 = 26.0;
pub const CARD_STATUS_PAD_TOP: f64 = 4.0;
pub const CARD_STATUS_PAD_BOTTOM: f64 = 6.0;
pub const CARD_STATUS_PAD_SIDE: f64 = 10.0;
pub const CARD_STATUS_FONT_SIZE: f64 = 12.0;

pub const CARD_ACTION_PAD_TOP: f64 = 8.0;
pub const CARD_ACTION_PAD_BOTTOM: f64 = 8.0;
pub const CARD_ACTION_PAD_SIDE: f64 = 10.0;
pub const CARD_ACTION_HEIGHT: f64 = 41.0;
pub const CARD_ACTION_BAR_HEIGHT: f64 =
    CARD_ACTION_PAD_TOP + CARD_ACTION_HEIGHT + CARD_ACTION_PAD_BOTTOM;

/// Fixed card window settings and optional header slots.
#[derive(Debug, Clone, PartialEq)]
pub struct CardFrameSpec {
    pub app: String,
    pub title: String,
    pub default_width: f64,
    pub default_height: f64,
    pub min_width: f64,
    pub min_height: f64,
    pub header: Option<CardHeaderSpec>,
}

impl CardFrameSpec {
    pub fn new(
        app: impl Into<String>,
        title: impl Into<String>,
        default_width: f64,
        default_height: f64,
    ) -> Self {
        Self {
            app: app.into(),
            title: title.into(),
            default_width,
            default_height,
            min_width: CARD_MIN_WIDTH,
            min_height: CARD_MIN_HEIGHT,
            header: None,
        }
    }

    pub fn header(mut self, header: CardHeaderSpec) -> Self {
        self.header = Some(header);
        self
    }

    pub fn min_size(mut self, width: f64, height: f64) -> Self {
        self.min_width = width;
        self.min_height = height;
        self
    }

    pub fn size_rules(&self) -> WindowSizeRules {
        WindowSizeRules::pinned(
            self.default_width.round().max(1.0) as u32,
            self.default_height.round().max(1.0) as u32,
        )
    }
}

/// Card toplevel lifecycle and window descriptor.
#[derive(Debug, Clone, PartialEq)]
pub struct CardFrame {
    spec: CardFrameSpec,
    title: String,
    presented: bool,
    closed: bool,
    destroyed: bool,
}

impl CardFrame {
    pub fn new(spec: CardFrameSpec) -> Self {
        let title = spec.title.clone();
        Self {
            spec,
            title,
            presented: false,
            closed: false,
            destroyed: false,
        }
    }

    pub fn spec(&self) -> &CardFrameSpec {
        &self.spec
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn set_title(&mut self, title: impl Into<String>) {
        self.title = title.into();
        self.spec.title = self.title.clone();
    }

    pub fn present(&mut self) {
        if !self.destroyed {
            self.presented = true;
            self.closed = false;
        }
    }

    pub fn close(&mut self) {
        if !self.destroyed {
            self.closed = true;
            self.presented = false;
        }
    }

    /// Mark the window destroyed and release its presentation state.
    pub fn destroy(&mut self) {
        self.destroyed = true;
        self.closed = true;
        self.presented = false;
    }

    pub fn is_presented(&self) -> bool {
        self.presented
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    pub fn is_destroyed(&self) -> bool {
        self.destroyed
    }

    /// Window descriptor for the card's resolved app id.
    pub fn window_spec(&self, identity: &WindowIdentity, app: WindowAppId) -> WindowSpec {
        WindowSpec::xdg(
            identity.app_id(app),
            self.title.clone(),
            self.spec.size_rules(),
        )
    }
}

/// Card regions in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CardGeometry {
    pub surface: Rect,
    pub header: Option<Rect>,
    pub hairline_y: Option<f64>,
    pub body: Rect,
    pub status: Option<Rect>,
    pub action_bar: Option<Rect>,
}

impl CardGeometry {
    pub fn compute(
        width: f64,
        height: f64,
        has_header: bool,
        has_status: bool,
        has_action_bar: bool,
    ) -> Self {
        let header_height = if has_header { CARD_HEADER_HEIGHT } else { 0.0 };
        let status_height = if has_status { CARD_STATUS_HEIGHT } else { 0.0 };
        let action_height = if has_action_bar {
            CARD_ACTION_BAR_HEIGHT
        } else {
            0.0
        };
        let header = has_header.then_some(Rect::new(0.0, 0.0, width, header_height));
        let hairline_y = has_header.then_some(header_height - 1.0);
        let status_y = (height - action_height - status_height).max(header_height);
        let status = has_status.then_some(Rect::new(0.0, status_y, width, CARD_STATUS_HEIGHT));
        let action_bar = has_action_bar.then_some(Rect::new(
            0.0,
            (height - action_height).max(header_height),
            width,
            CARD_ACTION_BAR_HEIGHT,
        ));
        let body_top = header_height;
        let body_bottom = if has_status || has_action_bar {
            status_y
        } else {
            height
        };
        let body = Rect::new(0.0, body_top, width, (body_bottom - body_top).max(0.0));
        Self {
            surface: Rect::new(0.0, 0.0, width, height),
            header,
            hairline_y,
            body,
            status,
            action_bar,
        }
    }
}

/// Fill the card window background.
pub fn draw_card_shell(canvas: &Canvas, surface: Rect, palette: &CardPalette) {
    canvas.fill_rect(surface, palette.card);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geometry_stacks_header_body_status_and_actions() {
        let geometry = CardGeometry::compute(620.0, 390.0, true, true, true);
        assert_eq!(geometry.surface, Rect::new(0.0, 0.0, 620.0, 390.0));
        assert_eq!(geometry.header, Some(Rect::new(0.0, 0.0, 620.0, 45.0)));
        assert_eq!(geometry.hairline_y, Some(44.0));
        assert_eq!(
            geometry.body,
            Rect::new(0.0, 45.0, 620.0, 390.0 - 57.0 - 26.0 - 45.0)
        );
        assert_eq!(
            geometry.status,
            Some(Rect::new(0.0, 390.0 - 57.0 - 26.0, 620.0, 26.0))
        );
        assert_eq!(
            geometry.action_bar,
            Some(Rect::new(0.0, 390.0 - 57.0, 620.0, 57.0))
        );
    }

    #[test]
    fn geometry_without_chrome_uses_the_whole_body() {
        let geometry = CardGeometry::compute(400.0, 300.0, false, false, false);
        assert_eq!(geometry.body, Rect::new(0.0, 0.0, 400.0, 300.0));
        assert_eq!(geometry.header, None);
        assert_eq!(geometry.status, None);
        assert_eq!(geometry.action_bar, None);
    }

    #[test]
    fn frame_lifecycle_and_window_descriptor_track_pinned_size() {
        let spec = CardFrameSpec::new("files", "files", 620.0, 390.0)
            .min_size(CARD_MIN_WIDTH, CARD_MIN_HEIGHT);
        let mut frame = CardFrame::new(spec);
        assert_eq!(frame.title(), "files");
        let spec = frame.window_spec(&WindowIdentity::production(), WindowAppId::Files);
        match spec.kind {
            tinshell_window::WindowKind::Xdg { app_id, title, .. } => {
                assert_eq!(app_id, "io.Astal.files");
                assert_eq!(title, "files");
            }
            other => panic!("expected xdg window, got {other:?}"),
        }
        frame.present();
        assert!(frame.is_presented());
        frame.set_title("folder");
        assert_eq!(frame.title(), "folder");
        frame.close();
        assert!(frame.is_closed());
        frame.destroy();
        assert!(frame.is_destroyed());
        frame.present();
        assert!(!frame.is_presented());
    }
}
