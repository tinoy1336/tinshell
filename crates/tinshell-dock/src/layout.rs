//! Dock placement geometry: anchors, row offsets and caret orientation.

use tinshell_window::Anchors;

use crate::config::{DockConfig, LayoutConfig};

/// Axis along which applets stack or the pill grows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    X,
    Y,
}

/// Row alignment for a dock placement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowAlign {
    Center,
    Start,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EdgeMargins {
    pub top: f64,
    pub bottom: f64,
    pub left: f64,
    pub right: f64,
}

/// Full geometry for one dock placement.
#[derive(Debug, Clone, PartialEq)]
pub struct DockGeometry {
    pub position: String,
    /// Pill rotation in degrees: 0 for top/bottom, +90 left, -90 right.
    pub rotation: i32,
    pub grow_dir: i8,
    pub row_axis: Axis,
    pub grow_axis: Axis,
    pub anchor: Anchors,
    pub row_align: RowAlign,
    pub margin: EdgeMargins,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Primary {
    Top,
    Bottom,
    Left,
    Right,
}

fn parts(position: &str) -> (Option<Primary>, Option<RowAlign>) {
    let mut split = position.split('-');
    let first = split.next().unwrap_or("");
    let second = split.next().unwrap_or("");
    match first {
        "top" | "bottom" => {
            let primary = if first == "top" {
                Primary::Top
            } else {
                Primary::Bottom
            };
            let corner = match second {
                "left" => Some(RowAlign::Start),
                "right" => Some(RowAlign::End),
                _ => None,
            };
            (Some(primary), corner)
        }
        "left" | "right" => {
            let primary = if first == "left" {
                Primary::Left
            } else {
                Primary::Right
            };
            let corner = match second {
                "top" => Some(RowAlign::Start),
                "bottom" => Some(RowAlign::End),
                _ => None,
            };
            (Some(primary), corner)
        }
        _ => (None, None),
    }
}

/// Derive placement geometry from a position name and layout margins.
/// Unknown names fall back to a bottom dock.
pub fn dock_geometry(position: &str, layout: &LayoutConfig) -> DockGeometry {
    let margin = EdgeMargins {
        top: layout.margin_top,
        bottom: layout.margin_bottom,
        left: layout.margin_left,
        right: layout.margin_right,
    };
    let (primary, corner) = parts(position);
    let row_align = corner.unwrap_or(RowAlign::Center);
    // The row axis always anchors at its start edge: the live start margin
    // places the band, and a reveal grows the surface toward the other edge
    // before the margin moves with the matching new-size buffer.
    let row_anchor_x = Anchors::LEFT;
    let row_anchor_y = Anchors::TOP;
    match primary.unwrap_or(Primary::Bottom) {
        Primary::Bottom => DockGeometry {
            position: position.to_string(),
            rotation: 0,
            grow_dir: -1,
            row_axis: Axis::X,
            grow_axis: Axis::Y,
            anchor: Anchors::BOTTOM.union(row_anchor_x),
            row_align,
            margin,
        },
        Primary::Top => DockGeometry {
            position: position.to_string(),
            rotation: 0,
            grow_dir: 1,
            row_axis: Axis::X,
            grow_axis: Axis::Y,
            anchor: Anchors::TOP.union(row_anchor_x),
            row_align,
            margin,
        },
        Primary::Left => DockGeometry {
            position: position.to_string(),
            rotation: 90,
            grow_dir: 1,
            row_axis: Axis::Y,
            grow_axis: Axis::X,
            anchor: Anchors::LEFT.union(row_anchor_y),
            row_align,
            margin,
        },
        Primary::Right => DockGeometry {
            position: position.to_string(),
            rotation: -90,
            grow_dir: -1,
            row_axis: Axis::Y,
            grow_axis: Axis::X,
            anchor: Anchors::RIGHT.union(row_anchor_y),
            row_align,
            margin,
        },
    }
}

/// True when the row axis is anchored at its end edge.
pub fn row_end_anchored(geometry: &DockGeometry) -> bool {
    let end = match geometry.row_axis {
        Axis::X => Anchors::RIGHT,
        Axis::Y => Anchors::BOTTOM,
    };
    geometry.anchor.contains(end)
}

/// Per-applet row offset from the screen's row-start edge.
pub fn row_offsets(
    geometry: &DockGeometry,
    count: usize,
    screen_w: f64,
    screen_h: f64,
    layout: &LayoutConfig,
) -> Vec<f64> {
    if count == 0 {
        return Vec::new();
    }
    let size = layout.icon_size;
    let spacing = layout.spacing;
    let screen_len = match geometry.row_axis {
        Axis::X => screen_w,
        Axis::Y => screen_h,
    };
    let total_len = count as f64 * size + (count as f64 - 1.0) * spacing;
    let start_margin = match geometry.row_axis {
        Axis::X => geometry.margin.left,
        Axis::Y => geometry.margin.top,
    };
    let end_margin = match geometry.row_axis {
        Axis::X => geometry.margin.right,
        Axis::Y => geometry.margin.bottom,
    };
    let start = match geometry.row_align {
        RowAlign::Center => ((screen_len - total_len) / 2.0).round(),
        RowAlign::Start => start_margin,
        RowAlign::End => (screen_len - total_len - end_margin).round(),
    };
    (0..count)
        .map(|index| start + index as f64 * (size + spacing))
        .collect()
}

/// Resting and reveal caret angles in radians. Resting points into the screen
/// along the grow direction; reveal faces the direction hidden icons fan out.
pub fn overflow_caret_angles(geometry: &DockGeometry) -> (f64, f64) {
    let primary = geometry.position.split('-').next().unwrap_or("");
    let resting = match primary {
        "top" => std::f64::consts::PI,
        "left" => std::f64::consts::PI / 2.0,
        "right" => -std::f64::consts::PI / 2.0,
        _ => 0.0,
    };
    let reveal_dir = match (geometry.row_axis, geometry.row_align) {
        (Axis::X, RowAlign::End) => -std::f64::consts::PI / 2.0,
        (Axis::X, _) => std::f64::consts::PI / 2.0,
        (Axis::Y, RowAlign::End) => 0.0,
        (Axis::Y, _) => std::f64::consts::PI,
    };
    let mut reveal = reveal_dir;
    while reveal - resting > std::f64::consts::PI {
        reveal -= 2.0 * std::f64::consts::PI;
    }
    while resting - reveal > std::f64::consts::PI {
        reveal += 2.0 * std::f64::consts::PI;
    }
    (resting, reveal)
}

/// Single-applet window extent: one slot on the row axis, full pill on the
/// grow axis.
pub fn window_dims(geometry: &DockGeometry, config: &DockConfig) -> (f64, f64) {
    let size = config.layout.icon_size;
    let height = config.layout.pill_height;
    match geometry.grow_axis {
        Axis::Y => (size, height),
        Axis::X => (height, size),
    }
}

/// Disc top-left within a single-applet surface.
pub fn disc_origin(geometry: &DockGeometry, config: &DockConfig, w: f64, h: f64) -> (f64, f64) {
    let size = config.layout.icon_size;
    match geometry.grow_axis {
        Axis::Y => (0.0, if geometry.grow_dir < 0 { h - size } else { 0.0 }),
        Axis::X => (if geometry.grow_dir < 0 { w - size } else { 0.0 }, 0.0),
    }
}

/// All 12 dock placements in the order used by move-mode snapping.
pub const POSITIONS: [&str; 12] = [
    "bottom-middle",
    "bottom-left",
    "bottom-right",
    "top-middle",
    "top-left",
    "top-right",
    "left-middle",
    "left-top",
    "left-bottom",
    "right-middle",
    "right-top",
    "right-bottom",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> LayoutConfig {
        DockConfig::default().layout
    }

    #[test]
    fn every_position_derives_axis_direction_and_anchor() {
        let l = layout();
        let bottom = dock_geometry("bottom-middle", &l);
        assert_eq!(bottom.rotation, 0);
        assert_eq!(bottom.grow_dir, -1);
        assert_eq!(bottom.row_axis, Axis::X);
        assert_eq!(bottom.grow_axis, Axis::Y);
        assert_eq!(bottom.row_align, RowAlign::Center);
        assert!(bottom.anchor.contains(Anchors::BOTTOM));
        assert!(bottom.anchor.contains(Anchors::LEFT));
        assert!(!bottom.anchor.contains(Anchors::TOP));

        let top = dock_geometry("top-right", &l);
        assert_eq!(top.grow_dir, 1);
        assert_eq!(top.row_align, RowAlign::End);
        assert!(top.anchor.contains(Anchors::TOP));
        assert!(top.anchor.contains(Anchors::LEFT));
        assert!(!top.anchor.contains(Anchors::RIGHT));

        let left = dock_geometry("left-bottom", &l);
        assert_eq!(left.rotation, 90);
        assert_eq!(left.row_axis, Axis::Y);
        assert_eq!(left.grow_axis, Axis::X);
        assert_eq!(left.row_align, RowAlign::End);
        assert!(left.anchor.contains(Anchors::LEFT));
        assert!(left.anchor.contains(Anchors::TOP));
        assert!(!left.anchor.contains(Anchors::BOTTOM));

        let right = dock_geometry("right-top", &l);
        assert_eq!(right.rotation, -90);
        assert_eq!(right.grow_dir, -1);
        assert!(right.anchor.contains(Anchors::RIGHT));
        assert!(right.anchor.contains(Anchors::TOP));

        let unknown = dock_geometry("nowhere", &l);
        assert_eq!(unknown.grow_dir, -1);
        assert_eq!(unknown.row_axis, Axis::X);
    }

    #[test]
    fn row_offsets_centre_flush_and_end_align() {
        let l = layout();
        let g = dock_geometry("bottom-middle", &l);
        assert_eq!(
            row_offsets(&g, 3, 1440.0, 900.0, &l),
            vec![663.0, 703.0, 743.0]
        );
        let start = dock_geometry("bottom-left", &l);
        assert_eq!(row_offsets(&start, 2, 1440.0, 900.0, &l), vec![8.0, 48.0]);
        let end = dock_geometry("bottom-right", &l);
        assert_eq!(
            row_offsets(&end, 2, 1440.0, 900.0, &l),
            vec![1358.0, 1398.0]
        );
        let vertical = dock_geometry("right-bottom", &l);
        assert_eq!(
            row_offsets(&vertical, 2, 1440.0, 900.0, &l),
            vec![818.0, 858.0]
        );
        assert!(row_offsets(&g, 0, 1440.0, 900.0, &l).is_empty());
    }

    #[test]
    fn caret_angles_point_inward_and_toward_reveal() {
        let l = layout();
        let bottom = overflow_caret_angles(&dock_geometry("bottom-middle", &l));
        assert!((bottom.0 - 0.0).abs() < 1e-12);
        assert!((bottom.1 - std::f64::consts::PI / 2.0).abs() < 1e-12);
        let top = overflow_caret_angles(&dock_geometry("top-middle", &l));
        assert!((top.0 - std::f64::consts::PI).abs() < 1e-12);
        assert!((top.1 - (std::f64::consts::PI / 2.0)).abs() < 1e-12);
        let right_top = overflow_caret_angles(&dock_geometry("right-top", &l));
        assert!((right_top.0 + std::f64::consts::PI / 2.0).abs() < 1e-12);
        assert!((right_top.1 + std::f64::consts::PI).abs() < 1e-12);
        let bottom_right = overflow_caret_angles(&dock_geometry("bottom-right", &l));
        assert!((bottom_right.1 - (-std::f64::consts::PI / 2.0)).abs() < 1e-12);
    }

    #[test]
    fn window_dims_and_disc_origin_follow_grow_axis() {
        let config = DockConfig::default();
        let bottom = dock_geometry("bottom-middle", &config.layout);
        assert_eq!(window_dims(&bottom, &config), (34.0, 140.0));
        assert_eq!(disc_origin(&bottom, &config, 34.0, 140.0), (0.0, 106.0));
        let top = dock_geometry("top-middle", &config.layout);
        assert_eq!(disc_origin(&top, &config, 34.0, 140.0), (0.0, 0.0));
        let left = dock_geometry("left-middle", &config.layout);
        assert_eq!(window_dims(&left, &config), (140.0, 34.0));
        assert_eq!(disc_origin(&left, &config, 140.0, 34.0), (0.0, 0.0));
        let right = dock_geometry("right-middle", &config.layout);
        assert_eq!(disc_origin(&right, &config, 140.0, 34.0), (106.0, 0.0));
    }
}
