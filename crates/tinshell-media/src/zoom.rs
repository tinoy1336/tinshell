//! Viewer and transport zoom and pan arithmetic.

use tinshell_draw::Rect;
use tinshell_ui::fit_rect;

/// Zoom factor one step applies.
pub const ZOOM_STEP: f64 = 1.25;
/// Manual zoom floor.
pub const ZOOM_MIN: f64 = 0.1;
/// Manual zoom ceiling.
pub const ZOOM_MAX: f64 = 8.0;
/// Pinch ratios within this distance of one keep Fit state unchanged.
const PINCH_FIT_EPSILON: f64 = 1e-4;

/// A surface's zoom: the explicit fit state or screen pixels per image pixel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Zoom {
    Fit,
    Scaled(f64),
}

/// Step direction shared by keys, wheel and touchpad.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZoomDirection {
    In,
    Out,
}

/// Pan offset in logical pixels from the centered picture position.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PanOffset {
    pub x: f64,
    pub y: f64,
}

/// Source extent, device scale and viewport for picture geometry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PictureSpace {
    pub source_w: f64,
    pub source_h: f64,
    pub device_scale: f64,
    pub viewport: Rect,
}

/// Initial two-finger pinch state: zoom, pan, midpoint and contact distance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PinchAnchor {
    pub zoom: Zoom,
    pub pan: PanOffset,
    pub midpoint: (f64, f64),
    pub distance: f64,
}

/// Readout label for a zoom state and optional fit scale.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoomLabel(pub String);

fn clamp_zoom(zoom: f64) -> f64 {
    zoom.clamp(ZOOM_MIN, ZOOM_MAX)
}

fn device_scale_or_one(device_scale: f64) -> f64 {
    if device_scale > 0.0 && device_scale.is_finite() {
        device_scale
    } else {
        1.0
    }
}

/// Largest scale that contains the whole image in the viewport.
pub fn fit_scale(img_w: f64, img_h: f64, view_w: f64, view_h: f64) -> Option<f64> {
    if img_w <= 0.0 || img_h <= 0.0 || view_w <= 0.0 || view_h <= 0.0 {
        return None;
    }
    Some((view_w / img_w).min(view_h / img_h))
}

/// Numeric scale for a zoom state, resolving Fit against `fit`.
pub fn zoom_scale(zoom: Zoom, fit: Option<f64>) -> Option<f64> {
    match zoom {
        Zoom::Fit => fit.filter(|scale| scale.is_finite() && *scale > 0.0),
        Zoom::Scaled(scale) => (scale.is_finite() && scale > 0.0).then_some(scale),
    }
}

/// One zoom step. Stepping out of fit continues below the fit scale; a step
/// the range cannot honour leaves the fit state unchanged.
pub fn stepped_zoom(current: Zoom, fit: Option<f64>, direction: ZoomDirection) -> Zoom {
    let base = match current {
        Zoom::Fit => fit.unwrap_or(1.0),
        Zoom::Scaled(scale) => scale,
    };
    let next = clamp_zoom(match direction {
        ZoomDirection::In => base * ZOOM_STEP,
        ZoomDirection::Out => base / ZOOM_STEP,
    });
    if matches!(current, Zoom::Fit) {
        let no_progress = match direction {
            ZoomDirection::In => next <= base,
            ZoomDirection::Out => next >= base,
        };
        if no_progress {
            return Zoom::Fit;
        }
    }
    Zoom::Scaled(next)
}

/// Parse the `zoom` command argument.
pub fn parse_zoom_action(text: &str) -> Option<ZoomAction> {
    match text {
        "fit" => Some(ZoomAction::Fit),
        "in" => Some(ZoomAction::In),
        "out" => Some(ZoomAction::Out),
        "100" => Some(ZoomAction::Actual),
        _ => None,
    }
}

/// One `media zoom` or key-driven action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZoomAction {
    Fit,
    In,
    Out,
    Actual,
}

/// Readout text for a zoom state.
pub fn zoom_label(zoom: Zoom, fit: Option<f64>) -> ZoomLabel {
    match zoom {
        Zoom::Scaled(scale) => ZoomLabel(format!("{}%", (scale * 100.0).round() as i64)),
        Zoom::Fit => match fit {
            Some(scale) if scale > 0.0 => {
                ZoomLabel(format!("fit {}%", (scale * 100.0).round() as i64))
            }
            _ => ZoomLabel("fit".to_string()),
        },
    }
}

/// Logical extent for `px` image pixels at `zoom` on a surface of `scale`.
pub fn zoomed_extent(px: f64, zoom: f64, device_scale: f64) -> f64 {
    ((px * zoom) / device_scale_or_one(device_scale))
        .round()
        .max(1.0)
}

/// Half-overflow pan range for a picture extent in a viewport.
pub fn pan_limits(content_w: f64, content_h: f64, view_w: f64, view_h: f64) -> PanOffset {
    PanOffset {
        x: ((content_w - view_w) / 2.0).max(0.0),
        y: ((content_h - view_h) / 2.0).max(0.0),
    }
}

/// Clamp a pan offset to the picture's half-overflow range. Non-finite input
/// falls back to centered.
pub fn clamp_pan(
    pan: PanOffset,
    content_w: f64,
    content_h: f64,
    view_w: f64,
    view_h: f64,
) -> PanOffset {
    let limits = pan_limits(content_w, content_h, view_w, view_h);
    PanOffset {
        x: if pan.x.is_finite() {
            pan.x.clamp(-limits.x, limits.x)
        } else {
            0.0
        },
        y: if pan.y.is_finite() {
            pan.y.clamp(-limits.y, limits.y)
        } else {
            0.0
        },
    }
}

/// Destination rectangle for a picture in `viewport`. Fit fills the fitted
/// rectangle centred; scaled zooms stay centred plus the clamped pan offset.
pub fn picture_rect(
    source_w: f64,
    source_h: f64,
    zoom: Zoom,
    device_scale: f64,
    viewport: Rect,
    pan: PanOffset,
) -> Rect {
    if source_w <= 0.0
        || source_h <= 0.0
        || viewport.width <= 0.0
        || viewport.height <= 0.0
        || !source_w.is_finite()
        || !source_h.is_finite()
    {
        return Rect::new(viewport.x, viewport.y, 0.0, 0.0);
    }
    match zoom {
        Zoom::Fit => fit_rect(source_w, source_h, viewport),
        Zoom::Scaled(scale) => {
            let device_scale = device_scale_or_one(device_scale);
            let width = zoomed_extent(source_w, scale, device_scale);
            let height = zoomed_extent(source_h, scale, device_scale);
            let pan = clamp_pan(pan, width, height, viewport.width, viewport.height);
            Rect::new(
                viewport.x + (viewport.width - width) / 2.0 + pan.x,
                viewport.y + (viewport.height - height) / 2.0 + pan.y,
                width,
                height,
            )
        }
    }
}

impl PictureSpace {
    pub fn rect(&self, zoom: Zoom, pan: PanOffset) -> Rect {
        picture_rect(
            self.source_w,
            self.source_h,
            zoom,
            self.device_scale,
            self.viewport,
            pan,
        )
    }
}

fn pan_for_anchors(
    space: PictureSpace,
    from_zoom: Zoom,
    from_pan: PanOffset,
    to_zoom: Zoom,
    from_anchor: (f64, f64),
    to_anchor: (f64, f64),
) -> PanOffset {
    if !matches!(to_zoom, Zoom::Scaled(_)) {
        return PanOffset::default();
    }
    if space.source_w <= 0.0
        || space.source_h <= 0.0
        || !space.source_w.is_finite()
        || !space.source_h.is_finite()
    {
        return PanOffset::default();
    }
    if !from_anchor.0.is_finite()
        || !from_anchor.1.is_finite()
        || !to_anchor.0.is_finite()
        || !to_anchor.1.is_finite()
    {
        return PanOffset::default();
    }
    let before = space.rect(from_zoom, from_pan);
    let (u, v) = if before.width > 0.0 && before.height > 0.0 {
        (
            ((from_anchor.0 - before.x) / before.width).clamp(0.0, 1.0),
            ((from_anchor.1 - before.y) / before.height).clamp(0.0, 1.0),
        )
    } else {
        (0.5, 0.5)
    };
    let centered = space.rect(to_zoom, PanOffset::default());
    if centered.width <= 0.0 || centered.height <= 0.0 {
        return PanOffset::default();
    }
    let pan = PanOffset {
        x: to_anchor.0 - u * centered.width - centered.x,
        y: to_anchor.1 - v * centered.height - centered.y,
    };
    clamp_pan(
        pan,
        centered.width,
        centered.height,
        space.viewport.width,
        space.viewport.height,
    )
}

/// Pan offset that keeps the image point under `anchor` fixed while zooming
/// to `to_zoom`. Fit returns to centered; scaled targets clamp the offset.
pub fn zoom_pan_for_anchor(
    space: PictureSpace,
    from_zoom: Zoom,
    from_pan: PanOffset,
    to_zoom: Zoom,
    anchor: (f64, f64),
) -> PanOffset {
    pan_for_anchors(space, from_zoom, from_pan, to_zoom, anchor, anchor)
}

/// One pinch step from the gesture start state. Scales by the contact
/// distance ratio about the start midpoint image point and follows midpoint
/// movement; a Fit start keeps Fit for a pure two-finger pan.
pub fn pinch_transform(
    space: PictureSpace,
    start: PinchAnchor,
    midpoint: (f64, f64),
    distance: f64,
) -> Option<(Zoom, PanOffset)> {
    if !start.distance.is_finite()
        || start.distance <= 0.0
        || !distance.is_finite()
        || distance < 0.0
    {
        return None;
    }
    let device_scale = device_scale_or_one(space.device_scale);
    let fit = fit_scale(
        space.source_w,
        space.source_h,
        space.viewport.width * device_scale,
        space.viewport.height * device_scale,
    );
    let start_scale = zoom_scale(start.zoom, fit)?;
    let ratio = distance / start.distance;
    if !ratio.is_finite() || ratio <= 0.0 {
        return None;
    }
    let target_scale = clamp_zoom(start_scale * ratio);
    let keep_fit = matches!(start.zoom, Zoom::Fit) && (ratio - 1.0).abs() < PINCH_FIT_EPSILON;
    let target_zoom = if keep_fit {
        Zoom::Fit
    } else {
        Zoom::Scaled(target_scale)
    };
    let pan = pan_for_anchors(
        PictureSpace {
            device_scale,
            ..space
        },
        start.zoom,
        start.pan,
        target_zoom,
        start.midpoint,
        midpoint,
    );
    Some((target_zoom, pan))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_and_steps_follow_the_old_model() {
        assert_eq!(fit_scale(0.0, 100.0, 100.0, 100.0), None);
        assert_eq!(fit_scale(200.0, 100.0, 100.0, 100.0), Some(0.5));
        assert_eq!(
            stepped_zoom(Zoom::Fit, Some(0.5), ZoomDirection::In),
            Zoom::Scaled(0.625)
        );
        assert_eq!(
            stepped_zoom(Zoom::Fit, Some(0.5), ZoomDirection::Out),
            Zoom::Scaled(0.4)
        );
        assert_eq!(
            stepped_zoom(Zoom::Fit, Some(0.1), ZoomDirection::Out),
            Zoom::Fit
        );
        assert_eq!(
            stepped_zoom(Zoom::Scaled(ZOOM_MAX), None, ZoomDirection::In),
            Zoom::Scaled(ZOOM_MAX)
        );
    }

    #[test]
    fn labels_and_extent_round_as_the_readout_prints() {
        assert_eq!(zoom_label(Zoom::Scaled(0.5), None).0, "50%");
        assert_eq!(zoom_label(Zoom::Fit, Some(0.5)).0, "fit 50%");
        assert_eq!(zoom_label(Zoom::Fit, None).0, "fit");
        assert_eq!(zoomed_extent(100.0, 2.0, 2.0), 100.0);
        assert_eq!(zoomed_extent(10.0, 1.0, 2.0), 5.0);
        assert_eq!(parse_zoom_action("fit"), Some(ZoomAction::Fit));
        assert_eq!(parse_zoom_action("50"), None);
    }

    #[test]
    fn scaled_picture_centres_and_pan_clamps_to_half_overflow() {
        let viewport = Rect::new(0.0, 0.0, 670.0, 380.0);
        let centered = picture_rect(
            320.0,
            200.0,
            Zoom::Scaled(2.375),
            1.0,
            viewport,
            PanOffset::default(),
        );
        assert_eq!(centered, Rect::new(-45.0, -47.5, 760.0, 475.0));

        let right = picture_rect(
            320.0,
            200.0,
            Zoom::Scaled(2.375),
            1.0,
            viewport,
            PanOffset {
                x: 1000.0,
                y: -1000.0,
            },
        );
        assert_eq!(right, Rect::new(0.0, -95.0, 760.0, 475.0));
        assert_eq!(
            clamp_pan(
                PanOffset {
                    x: f64::NAN,
                    y: 500.0
                },
                760.0,
                475.0,
                670.0,
                380.0
            ),
            PanOffset { x: 0.0, y: 47.5 }
        );
        let smaller = picture_rect(
            320.0,
            200.0,
            Zoom::Scaled(1.52),
            1.0,
            viewport,
            PanOffset { x: 80.0, y: -80.0 },
        );
        assert_eq!(smaller, Rect::new(92.0, 38.0, 486.0, 304.0));
    }

    #[test]
    fn zoom_anchor_keeps_the_image_point_under_the_cursor() {
        let viewport = Rect::new(0.0, 0.0, 670.0, 380.0);
        let anchor = (200.0, 100.0);
        let before = picture_rect(320.0, 200.0, Zoom::Fit, 1.0, viewport, PanOffset::default());
        let u = (anchor.0 - before.x) / before.width;
        let v = (anchor.1 - before.y) / before.height;
        let space = PictureSpace {
            source_w: 320.0,
            source_h: 200.0,
            device_scale: 1.0,
            viewport,
        };
        let pan = zoom_pan_for_anchor(
            space,
            Zoom::Fit,
            PanOffset::default(),
            Zoom::Scaled(2.375),
            anchor,
        );
        let after = picture_rect(320.0, 200.0, Zoom::Scaled(2.375), 1.0, viewport, pan);
        assert!((after.x + u * after.width - anchor.0).abs() < 1e-9);
        assert!((after.y + v * after.height - anchor.1).abs() < 1e-9);

        assert_eq!(
            zoom_pan_for_anchor(space, Zoom::Scaled(2.375), pan, Zoom::Fit, anchor,),
            PanOffset::default()
        );
    }

    #[test]
    fn pinch_scales_about_midpoint_and_pans_with_midpoint() {
        let viewport = Rect::new(0.0, 0.0, 670.0, 380.0);
        let start = PinchAnchor {
            zoom: Zoom::Fit,
            pan: PanOffset::default(),
            midpoint: (200.0, 100.0),
            distance: 100.0,
        };
        let space = PictureSpace {
            source_w: 320.0,
            source_h: 200.0,
            device_scale: 1.0,
            viewport,
        };
        let (zoom, pan) = pinch_transform(space, start, (200.0, 100.0), 200.0).unwrap();
        assert!(matches!(zoom, Zoom::Scaled(scale) if (scale - 3.8).abs() < 1e-9));
        let before = picture_rect(320.0, 200.0, Zoom::Fit, 1.0, viewport, PanOffset::default());
        let u = (200.0 - before.x) / before.width;
        let v = (100.0 - before.y) / before.height;
        let after = picture_rect(320.0, 200.0, zoom, 1.0, viewport, pan);
        assert!((after.x + u * after.width - 200.0).abs() < 1e-9);
        assert!((after.y + v * after.height - 100.0).abs() < 1e-9);

        let two_finger_pan = PinchAnchor {
            zoom: Zoom::Scaled(2.375),
            pan: PanOffset::default(),
            midpoint: (300.0, 180.0),
            distance: 100.0,
        };
        let (zoom, pan) = pinch_transform(space, two_finger_pan, (320.0, 170.0), 100.0).unwrap();
        assert_eq!(zoom, Zoom::Scaled(2.375));
        assert!((pan.x - 20.0).abs() < 1e-9);
        assert!((pan.y + 10.0).abs() < 1e-9);

        let (fit_zoom, fit_pan) = pinch_transform(space, start, (220.0, 110.0), 100.0).unwrap();
        assert_eq!(fit_zoom, Zoom::Fit);
        assert_eq!(fit_pan, PanOffset::default());
    }
}
