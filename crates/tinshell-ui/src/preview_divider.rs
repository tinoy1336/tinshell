//! Shared preview divider geometry, painting and drag arithmetic used by the
//! Files browser and the portal chooser.

use tinshell_draw::{Canvas, Paint, Rect};

/// Thin handle strip between the listing and the preview pane.
pub const PANED_HANDLE_STRIP: f64 = 9.0;
/// Pointer hit width around the divider line.
pub const DIVIDER_HIT_WIDTH: f64 = 12.0;
/// Preview pane width floor.
pub const PREVIEW_MIN_WIDTH: f64 = 200.0;
/// Default preview pane width.
pub const DEFAULT_PREVIEW_WIDTH: f64 = 260.0;
/// Width below which the held divider folds the pane shut.
pub const PREVIEW_SNAP_SHUT_WIDTH: f64 = PREVIEW_MIN_WIDTH / 2.0;

/// Geometry of the shared listing/preview split.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreviewDividerLayout {
    pub list: Rect,
    pub outer: Rect,
    pub pane: Rect,
    pub divider_x: f64,
    pub hit: Rect,
}

/// Split `body` into listing and preview pane for the stored `width`, keeping
/// the listing columns at `list_min_width`. The divider line follows the live
/// window width one to one so configure resizes and drags share one mapping.
pub fn layout_preview_divider(
    body: Rect,
    stored_width: f64,
    list_min_width: f64,
) -> PreviewDividerLayout {
    let stored = stored_width.max(0.0);
    let min_position = body.x + list_min_width + PANED_HANDLE_STRIP;
    let mut position = (body.right() - stored - PANED_HANDLE_STRIP).max(min_position);
    position = position.clamp(
        (body.x + 1.0).min(body.right() - 1.0),
        (body.right() - 1.0).max(body.x + 1.0),
    );
    let outer = Rect::new(
        position,
        body.y,
        (body.right() - position).max(0.0),
        body.height,
    );
    let pane = Rect::new(
        outer.x + 1.0,
        outer.y,
        (outer.width - 1.0).max(0.0),
        outer.height,
    );
    let list = Rect::new(
        body.x,
        body.y,
        (position - PANED_HANDLE_STRIP - body.x).max(0.0),
        body.height,
    );
    let divider_x = position - 1.0;
    PreviewDividerLayout {
        list,
        outer,
        pane,
        divider_x,
        hit: Rect::new(
            divider_x - DIVIDER_HIT_WIDTH / 2.0,
            body.y,
            DIVIDER_HIT_WIDTH,
            body.height,
        ),
    }
}

/// Largest preview width that still leaves the listing columns at their floor.
pub fn preview_max_width(body_width: f64, list_min_width: f64) -> f64 {
    (body_width - list_min_width - 2.0 * PANED_HANDLE_STRIP).max(0.0)
}

/// Paint the Files divider line and pane hairline.
pub fn draw_preview_divider(canvas: &Canvas, layout: &PreviewDividerLayout, hairline: Paint) {
    draw_preview_divider_line(canvas, layout.outer, layout.divider_x, hairline);
}

/// Paint the 1 px divider line and pane hairline for an explicit split.
pub fn draw_preview_divider_line(canvas: &Canvas, outer: Rect, divider_x: f64, hairline: Paint) {
    canvas.fill_rect(
        Rect::new(divider_x, outer.y, 1.0, outer.height),
        Paint::new(1.0, 1.0, 1.0, 0.15),
    );
    canvas.fill_rect(Rect::new(outer.x, outer.y, 1.0, outer.height), hairline);
}

/// Live drag state for the preview divider. Files and Portal both clamp the
/// asked width to the listing floor and fold/reopen through the shared
/// service threshold using this arithmetic.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreviewDividerDrag {
    pub start_x: f64,
    pub start_width: f64,
    pub snapped: bool,
}

impl PreviewDividerDrag {
    pub fn begin(x: f64, start_width: f64) -> Self {
        Self {
            start_x: x,
            start_width,
            snapped: false,
        }
    }

    /// Width requested by holding the divider at pointer `x`.
    pub fn asked_width(&self, x: f64, max_width: f64) -> f64 {
        (self.start_width - (x - self.start_x)).clamp(0.0, max_width.max(0.0))
    }

    /// True when the held divider re-crosses the reopen threshold.
    pub fn reenable(&self, asked_width: f64) -> bool {
        self.snapped && asked_width >= PREVIEW_SNAP_SHUT_WIDTH
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_divider_split_matches_files_column_floor_and_drag_arithmetic() {
        let body = Rect::new(0.0, 45.0, 620.0, 319.0);
        let layout = layout_preview_divider(body, 260.0, 200.0);
        assert_eq!(layout.list.x, 0.0);
        assert_eq!(layout.outer.x, 620.0 - 260.0 - 9.0);
        assert_eq!(layout.pane.x, layout.outer.x + 1.0);
        assert_eq!(layout.divider_x, layout.outer.x - 1.0);
        assert_eq!(layout.hit.width, DIVIDER_HIT_WIDTH);
        let mut drag = PreviewDividerDrag::begin(layout.divider_x, 260.0);
        assert!((drag.asked_width(layout.divider_x - 40.0, 400.0) - 300.0).abs() < 1e-6);
        assert!((drag.asked_width(layout.divider_x + 200.0, 400.0) - 60.0).abs() < 1e-6);
        drag.snapped = true;
        assert!(!drag.reenable(60.0));
        assert!(drag.reenable(PREVIEW_SNAP_SHUT_WIDTH));
    }
}
