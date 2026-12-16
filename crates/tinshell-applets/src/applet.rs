//! Contract every dock applet module implements.

use tinshell_draw::{Canvas, Paint};
use tinshell_ui::UiStyle;

use crate::backend::BackendUpdate;

/// Per-icon drawing context passed to an applet.
pub struct AppletIcon<'a> {
    pub canvas: &'a Canvas<'a>,
    pub style: &'a UiStyle,
    pub center: (f64, f64),
    pub size: f64,
    pub colour: Paint,
    pub glyph: Option<&'a str>,
}

/// One applet icon and its interaction hooks.
pub trait Applet {
    /// Config and manifest key, matching the dock `applets` list.
    fn key(&self) -> &'static str;

    /// Draw the applet icon into the current frame.
    fn draw_icon(&self, icon: &AppletIcon<'_>);

    /// Optional applet click hook. Returning true requests a panel refresh.
    fn handle_click(&mut self, _x: f64, _y: f64) -> bool {
        false
    }

    /// Optional scroll hook over the icon.
    fn handle_scroll(&mut self, _dy: f64) -> bool {
        false
    }

    /// Apply one backend update for a domain member the applet reads.
    fn on_backend_update(&mut self, _update: &BackendUpdate) {}

    /// Advance timer-driven state. The clock is milliseconds since mount.
    fn tick(&mut self, _now_ms: u64) {}
}

/// Context shared by applet modules mounted on a dock or greeter strip.
#[derive(Debug, Clone, Default)]
pub struct AppletContext {
    pub tablet: bool,
    pub touch: bool,
}

impl AppletContext {
    pub fn new() -> Self {
        Self::default()
    }
}
