//! Shared lowercase tooltip: delayed hover state, placement, bounds and paint.

use tinshell_draw::{Canvas, CornerRadii, Paint, Rect, TextStyle, TextStyleWeight};

use crate::pango::Layout;
use crate::popup_surface::place_popup_panel;

/// Tooltip font size in logical pixels.
pub const TOOLTIP_FONT_SIZE: f64 = 11.0;
/// Horizontal tooltip padding.
pub const TOOLTIP_PAD_X: f64 = 6.0;
/// Vertical tooltip padding.
pub const TOOLTIP_PAD_Y: f64 = 3.0;
/// Gap between the anchor and the tooltip box.
pub const TOOLTIP_GAP: f64 = 6.0;
/// Tooltip corner radius.
pub const TOOLTIP_RADIUS: f64 = 6.0;
/// Delay before a hovered target reveals its tooltip.
pub const TOOLTIP_DELAY_MS: u64 = 350;
/// Tooltip panel fill.
pub const TOOLTIP_FILL: Paint = Paint::new(10.0 / 255.0, 12.0 / 255.0, 17.0 / 255.0, 0.94);
/// Tooltip panel border.
pub const TOOLTIP_BORDER: Paint = Paint::new(1.0, 1.0, 1.0, 0.14);

/// Shared lowercase tooltip wording; every surface renders tooltips lowercase.
pub fn tooltip_label(text: &str) -> String {
    text.trim().to_lowercase()
}

/// Deterministic delayed tooltip state for one window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TooltipState {
    hovered: Option<u64>,
    since_ms: Option<u64>,
    visible: Option<u64>,
}

impl TooltipState {
    pub fn hovered(&self) -> Option<u64> {
        self.hovered
    }

    pub fn visible(&self) -> Option<u64> {
        self.visible
    }

    pub fn since_ms(&self) -> Option<u64> {
        self.since_ms
    }

    /// Track the hovered target; its tooltip reveals after `TOOLTIP_DELAY_MS`.
    pub fn hover(&mut self, target: Option<u64>, now_ms: u64) -> bool {
        if self.hovered != target {
            self.hovered = target;
            self.since_ms = target.map(|_| now_ms);
            self.visible = None;
            return true;
        }
        self.tick(now_ms)
    }

    pub fn clear(&mut self) -> bool {
        let changed = self.hovered.is_some() || self.visible.is_some();
        self.hovered = None;
        self.since_ms = None;
        self.visible = None;
        changed
    }

    /// Reveal the tooltip once the hover delay elapses.
    pub fn tick(&mut self, now_ms: u64) -> bool {
        let Some(target) = self.hovered else {
            return false;
        };
        if self.visible == Some(target) {
            return false;
        }
        let Some(since) = self.since_ms else {
            return false;
        };
        if now_ms.saturating_sub(since) >= TOOLTIP_DELAY_MS {
            self.visible = Some(target);
            return true;
        }
        false
    }
}

fn tooltip_text_style(font_family: &str, ink: Paint) -> TextStyle {
    let mut style = TextStyle::new(TOOLTIP_FONT_SIZE, ink);
    style.family = font_family.to_string();
    style.weight = TextStyleWeight::Normal;
    style
}

fn tooltip_text_metrics(
    font_family: &str,
    text: &str,
    ink: Paint,
) -> (Layout, tinshell_draw::LayoutMetrics) {
    let mut out = None;
    let _ = crate::HeadlessSurface::render(crate::RenderTarget::new(1.0, 1.0, 1.0), |canvas| {
        let style = tooltip_text_style(font_family, ink);
        let layout = canvas.pango_layout_logical(text, &style);
        let metrics = canvas.layout_metrics(&layout);
        out = Some((layout, metrics));
    });
    out.expect("tooltip measure")
}

/// Tooltip panel bounds for a lowercased `text` anchored to `anchor`.
pub fn tooltip_rect(
    font_family: &str,
    anchor: Rect,
    surface: Rect,
    text: &str,
    ink: Paint,
) -> Rect {
    let label = tooltip_label(text);
    let (_, metrics) = tooltip_text_metrics(font_family, &label, ink);
    let width = metrics.logical_width.ceil() + 2.0 * TOOLTIP_PAD_X;
    let height = metrics.logical_height.ceil() + 2.0 * TOOLTIP_PAD_Y;
    place_popup_panel(anchor, surface, width, height, TOOLTIP_GAP)
}

/// Paint a lowercase tooltip box anchored to `anchor` and return its bounds.
pub fn draw_tooltip(
    canvas: &Canvas,
    font_family: &str,
    anchor: Rect,
    surface: Rect,
    text: &str,
    ink: Paint,
) -> Rect {
    let label = tooltip_label(text);
    let style = tooltip_text_style(font_family, ink);
    let layout = canvas.pango_layout_logical(&label, &style);
    let metrics = canvas.layout_metrics(&layout);
    let width = metrics.logical_width.ceil() + 2.0 * TOOLTIP_PAD_X;
    let height = metrics.logical_height.ceil() + 2.0 * TOOLTIP_PAD_Y;
    let rect = place_popup_panel(anchor, surface, width, height, TOOLTIP_GAP);
    let radii = CornerRadii::uniform(TOOLTIP_RADIUS);
    canvas.fill_rounded_rect_masked(rect, radii, TOOLTIP_FILL);
    canvas.stroke_rounded_rect(rect, radii, TOOLTIP_BORDER, 1.0);
    let inner = Rect::new(
        rect.x + TOOLTIP_PAD_X,
        rect.y + TOOLTIP_PAD_Y,
        (rect.width - 2.0 * TOOLTIP_PAD_X).max(0.0),
        (rect.height - 2.0 * TOOLTIP_PAD_Y).max(0.0),
    );
    let x = inner.x + ((inner.width - metrics.logical_width.ceil()) * 0.5).floor();
    let y = inner.y + ((inner.height - metrics.logical_height.ceil()) * 0.5).floor();
    canvas.draw_layout(x, y, &layout);
    rect
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tooltip_labels_are_lowercase_and_state_reveals_after_the_delay() {
        assert_eq!(tooltip_label(" Back "), "back");
        assert_eq!(tooltip_label("New folder"), "new folder");
        let mut state = TooltipState::default();
        assert!(state.hover(Some(3), 100));
        assert_eq!(state.visible(), None);
        assert!(!state.tick(100 + TOOLTIP_DELAY_MS - 1));
        assert!(state.tick(100 + TOOLTIP_DELAY_MS));
        assert_eq!(state.visible(), Some(3));
        assert!(state.hover(None, 500));
        assert_eq!(state.visible(), None);
    }

    #[test]
    fn tooltip_placement_flips_above_and_stays_inside_the_surface() {
        let surface = Rect::new(0.0, 0.0, 300.0, 200.0);
        let anchor = Rect::new(260.0, 170.0, 32.0, 24.0);
        let rect = tooltip_rect(
            "monospace",
            anchor,
            surface,
            "Open file",
            Paint::new(1.0, 1.0, 1.0, 1.0),
        );
        assert!(rect.right() <= surface.right() - 4.0 + 0.001);
        assert!(rect.bottom() <= surface.bottom() - 4.0 + 0.001);
        assert!(rect.y < anchor.y);
    }
}
