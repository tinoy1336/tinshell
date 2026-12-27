//! Viewer and transport zoom arithmetic.

/// Zoom factor one step applies.
pub const ZOOM_STEP: f64 = 1.25;
/// Manual zoom floor.
pub const ZOOM_MIN: f64 = 0.1;
/// Manual zoom ceiling.
pub const ZOOM_MAX: f64 = 8.0;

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

/// Readout label for a zoom state and optional fit scale.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoomLabel(pub String);

fn clamp_zoom(zoom: f64) -> f64 {
    zoom.clamp(ZOOM_MIN, ZOOM_MAX)
}

/// Smallest scale that fills the viewport edge to edge without distortion.
pub fn fit_scale(img_w: f64, img_h: f64, view_w: f64, view_h: f64) -> Option<f64> {
    if img_w <= 0.0 || img_h <= 0.0 || view_w <= 0.0 || view_h <= 0.0 {
        return None;
    }
    Some((view_w / img_w).max(view_h / img_h))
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
    let scale = if device_scale > 0.0 {
        device_scale
    } else {
        1.0
    };
    ((px * zoom) / scale).round().max(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_and_steps_follow_the_old_model() {
        assert_eq!(fit_scale(0.0, 100.0, 100.0, 100.0), None);
        assert_eq!(fit_scale(200.0, 100.0, 100.0, 100.0), Some(1.0));
        assert_eq!(fit_scale(100.0, 200.0, 100.0, 100.0), Some(1.0));
        assert_eq!(fit_scale(200.0, 100.0, 100.0, 200.0), Some(2.0));
        assert_eq!(
            stepped_zoom(Zoom::Fit, Some(1.0), ZoomDirection::In),
            Zoom::Scaled(1.25)
        );
        assert_eq!(
            stepped_zoom(Zoom::Fit, Some(1.0), ZoomDirection::Out),
            Zoom::Scaled(0.8)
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
}
