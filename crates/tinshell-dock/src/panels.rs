//! Geometry for applet panels, centred menus and the capture overlay pill.

use tinshell_draw::Rect;
use tinshell_window::{Anchors, InputRegion, LayerSurfaceSpec};

use crate::config::DockConfig;
use crate::layout::{Axis, DockGeometry};

pub const MENU_PAD: f64 = 8.0;
pub const OVERLAY_BUTTON: f64 = 32.0;
pub const OVERLAY_GAP: f64 = 2.0;
pub const OVERLAY_PAD: f64 = 4.0;
pub const CORNER_SIZE: f64 = 160.0;

/// Applet panel pill for one value and open progress.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PanelPillGeometry {
    pub window_width: f64,
    pub window_height: f64,
    pub oh: f64,
    pub top_y: f64,
    pub icon_centre_y: f64,
    pub icon_top_y: f64,
}

fn value_range_centre(
    config: &DockConfig,
    geometry: &DockGeometry,
    value: f64,
    min: f64,
    max: f64,
) -> f64 {
    let icon_size = config.layout.icon_size;
    let pill_height = config.layout.pill_height;
    let centre_at_min = if geometry.grow_dir < 0 {
        pill_height - icon_size / 2.0
    } else {
        icon_size / 2.0
    };
    let centre_at_max = if geometry.grow_dir < 0 {
        icon_size / 2.0
    } else {
        pill_height - icon_size / 2.0
    };
    if (max - min).abs() < f64::EPSILON {
        return centre_at_min;
    }
    let clamped = value.clamp(min, max);
    centre_at_min + ((clamped - min) / (max - min)) * (centre_at_max - centre_at_min)
}

/// Compute the open pill geometry for a value in `[min, max]`.
pub fn panel_pill_geometry(
    config: &DockConfig,
    geometry: &DockGeometry,
    pill_growth: f64,
    value: f64,
    min: f64,
    max: f64,
) -> PanelPillGeometry {
    panel_pill_geometry_at(config, geometry, pill_growth, value, min, max, true)
}

/// Drag frames keep the pill fill boundary and icon fractional; settled frames
/// keep the pixel-snapped geometry the reference images pin.
pub fn panel_pill_geometry_dragging(
    config: &DockConfig,
    geometry: &DockGeometry,
    pill_growth: f64,
    value: f64,
    min: f64,
    max: f64,
) -> PanelPillGeometry {
    panel_pill_geometry_at(config, geometry, pill_growth, value, min, max, false)
}

fn panel_pill_geometry_at(
    config: &DockConfig,
    geometry: &DockGeometry,
    pill_growth: f64,
    value: f64,
    min: f64,
    max: f64,
    snap: bool,
) -> PanelPillGeometry {
    let icon_size = config.layout.icon_size;
    let pill_height = config.layout.pill_height;
    let growth = pill_growth.clamp(0.0, 1.0);
    let oh = (icon_size + growth * (pill_height - icon_size)).round();
    let centre_y = value_range_centre(config, geometry, value, min, max);
    let target_iy = if snap {
        (centre_y - icon_size / 2.0).round()
    } else {
        centre_y - icon_size / 2.0
    };
    let top_y = if geometry.grow_dir < 0 {
        pill_height - oh
    } else {
        0.0
    };
    let lead = if geometry.grow_dir < 0 {
        top_y
    } else {
        top_y + oh - icon_size
    };
    let iy140 = if geometry.grow_dir < 0 {
        target_iy.max(lead)
    } else {
        target_iy.min(lead)
    };
    let iy = if snap {
        if geometry.grow_dir < 0 {
            (iy140 - lead).round()
        } else {
            iy140.round()
        }
    } else if geometry.grow_dir < 0 {
        iy140 - lead
    } else {
        iy140
    };
    let icon_top_y = top_y + iy;
    let (window_width, window_height) = match geometry.grow_axis {
        Axis::Y => (icon_size, oh),
        Axis::X => (oh, icon_size),
    };
    PanelPillGeometry {
        window_width,
        window_height,
        oh,
        top_y,
        icon_centre_y: icon_top_y + icon_size / 2.0,
        icon_top_y,
    }
}

/// Convert a value to the icon centre Y within pill space.
pub fn value_to_icon_centre_y(
    config: &DockConfig,
    geometry: &DockGeometry,
    value: f64,
    min: f64,
    max: f64,
) -> f64 {
    value_range_centre(config, geometry, value, min, max)
}

/// Inverse mapping used by continuous pill drags.
pub fn icon_centre_y_to_value(
    config: &DockConfig,
    geometry: &DockGeometry,
    y: f64,
    min: f64,
    max: f64,
) -> f64 {
    let icon_size = config.layout.icon_size;
    let pill_height = config.layout.pill_height;
    let centre_at_min = if geometry.grow_dir < 0 {
        pill_height - icon_size / 2.0
    } else {
        icon_size / 2.0
    };
    let centre_at_max = if geometry.grow_dir < 0 {
        icon_size / 2.0
    } else {
        pill_height - icon_size / 2.0
    };
    let lo = centre_at_min.min(centre_at_max);
    let hi = centre_at_min.max(centre_at_max);
    let clamped = y.clamp(lo, hi);
    if (centre_at_max - centre_at_min).abs() < f64::EPSILON {
        return min;
    }
    min + ((clamped - centre_at_min) / (centre_at_max - centre_at_min)) * (max - min)
}

/// Centred menu shell and panel geometry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MenuShellGeometry {
    pub shell_width: f64,
    pub shell_height: f64,
    pub corner_radius: f64,
    pub pad: f64,
    pub row_height: f64,
    pub max_rows: usize,
}

impl MenuShellGeometry {
    pub fn for_config(config: &DockConfig) -> Self {
        let menu = &config.appearance.menu;
        let shell_width = menu.width.max(menu.max_width);
        let shell_height = content_height(config, menu.max_rows);
        Self {
            shell_width,
            shell_height,
            corner_radius: menu.corner_radius,
            pad: MENU_PAD,
            row_height: menu.row_height,
            max_rows: menu.max_rows,
        }
    }

    pub fn list_height(&self, rows: usize) -> f64 {
        rows.min(self.max_rows) as f64 * self.row_height
    }
}

/// Height of a menu panel holding `rows` rows; padding is on both ends.
pub fn content_height(config: &DockConfig, rows: usize) -> f64 {
    let menu = &config.appearance.menu;
    2.0 * MENU_PAD + rows.min(menu.max_rows) as f64 * menu.row_height
}

/// Panel width for the widest measured row, floored at `appearance.menu.width`
/// and capped at `maxWidth`.
pub fn menu_panel_width(config: &DockConfig, max_natural_width: f64) -> f64 {
    let menu = &config.appearance.menu;
    let floor = menu.width;
    let shell_width = menu.width.max(menu.max_width);
    let cap = menu.max_width.min(shell_width);
    floor.max(cap.min((max_natural_width + 2.0 * MENU_PAD).round()))
}

/// Painted menu panel rect centred inside the fixed maximum shell used by
/// fixed-size reference renders.
pub fn menu_panel_rect(config: &DockConfig, rows: usize, max_natural_width: f64) -> Rect {
    let shell = MenuShellGeometry::for_config(config);
    let width = menu_panel_width(config, max_natural_width);
    let height = content_height(config, rows);
    Rect::new(
        ((shell.shell_width - width) / 2.0).round(),
        ((shell.shell_height - height) / 2.0).round(),
        width,
        height,
    )
}

/// Smallest layer extent kept for a closed or empty menu surface.
pub const MENU_EMPTY_EXTENT: f64 = 1.0;

/// Content-driven menu layer extent bounded by the configured maximum shell.
pub fn menu_content_size(config: &DockConfig, rows: usize, max_natural_width: f64) -> (f64, f64) {
    if rows == 0 {
        return (MENU_EMPTY_EXTENT, MENU_EMPTY_EXTENT);
    }
    let shell = MenuShellGeometry::for_config(config);
    let width = menu_panel_width(config, max_natural_width).min(shell.shell_width);
    let height = content_height(config, rows).min(shell.shell_height);
    (
        width.max(MENU_EMPTY_EXTENT).round(),
        height.max(MENU_EMPTY_EXTENT).round(),
    )
}

/// Painted menu panel rect filling the content-driven menu layer.
pub fn menu_content_rect(config: &DockConfig, rows: usize, max_natural_width: f64) -> Rect {
    let (width, height) = menu_content_size(config, rows, max_natural_width);
    Rect::new(0.0, 0.0, width, height)
}

/// Capture overlay pill for the screengrab mode picker.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlayGeometry {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub radius: f64,
    pub anchors: Anchors,
    pub margin_top: i32,
    pub margin_bottom: i32,
    pub margin_left: i32,
}

fn overlay_dimensions(buttons: usize, vertical: bool) -> (f64, f64) {
    let count = buttons.max(1) as f64;
    let strip = count * OVERLAY_BUTTON + (count - 1.0) * OVERLAY_GAP + 2.0 * OVERLAY_PAD;
    let thickness = OVERLAY_BUTTON + 2.0 * OVERLAY_PAD;
    if vertical {
        (thickness, strip)
    } else {
        (strip, thickness)
    }
}

/// Placement of the capture overlay; vertical docks stack the buttons vertically.
pub fn screengrab_overlay_geometry_for_dock(
    config: &DockConfig,
    dock: &DockGeometry,
    screen_width: f64,
    screen_height: f64,
    buttons: usize,
) -> OverlayGeometry {
    let vertical = dock.row_axis == Axis::Y;
    let (width, height) = overlay_dimensions(buttons, vertical);
    let offset = config.screengrab.overlay_offset.max(0.0).round() as i32;
    let margin_left = ((screen_width - width) / 2.0).round().max(0.0) as i32;
    let top = config.screengrab.overlay_pos == "top";
    let anchors = if top {
        Anchors::TOP.union(Anchors::LEFT)
    } else {
        Anchors::BOTTOM.union(Anchors::LEFT)
    };
    let y = if top {
        offset as f64
    } else {
        screen_height - height - offset as f64
    };
    OverlayGeometry {
        x: margin_left as f64,
        y,
        width,
        height,
        radius: width.min(height) / 2.0,
        anchors,
        margin_top: if top { offset } else { 0 },
        margin_bottom: if top { 0 } else { offset },
        margin_left,
    }
}

/// Placement of the horizontal four-button capture overlay for the configured edge.
pub fn screengrab_overlay_geometry(
    config: &DockConfig,
    screen_width: f64,
    screen_height: f64,
    buttons: usize,
) -> OverlayGeometry {
    let (width, height) = overlay_dimensions(buttons, false);
    let offset = config.screengrab.overlay_offset.max(0.0).round() as i32;
    let margin_left = ((screen_width - width) / 2.0).round().max(0.0) as i32;
    let top = config.screengrab.overlay_pos == "top";
    let anchors = if top {
        Anchors::TOP.union(Anchors::LEFT)
    } else {
        Anchors::BOTTOM.union(Anchors::LEFT)
    };
    let y = if top {
        offset as f64
    } else {
        screen_height - height - offset as f64
    };
    OverlayGeometry {
        x: margin_left as f64,
        y,
        width,
        height,
        radius: height / 2.0,
        anchors,
        margin_top: if top { offset } else { 0 },
        margin_bottom: if top { 0 } else { offset },
        margin_left,
    }
}

/// Layer-surface descriptor for the applet panel window.
pub fn panel_layer_spec(
    namespace: String,
    geometry: &DockGeometry,
    pill: PanelPillGeometry,
) -> LayerSurfaceSpec {
    use tinshell_window::{KeyboardInteractivity, Layer, SurfaceDimension};
    let width = match geometry.grow_axis {
        Axis::Y => SurfaceDimension::Px(pill.window_width.round() as u32),
        Axis::X => SurfaceDimension::Px(pill.window_width.round() as u32),
    };
    let height = SurfaceDimension::Px(pill.window_height.round() as u32);
    let mut margins = tinshell_window::Margins::default();
    match geometry.grow_axis {
        Axis::Y => {
            if geometry.grow_dir < 0 {
                margins.bottom = geometry.margin.bottom.round() as i32;
            } else {
                margins.top = geometry.margin.top.round() as i32;
            }
        }
        Axis::X => {
            if geometry.grow_dir < 0 {
                margins.right = geometry.margin.right.round() as i32;
            } else {
                margins.left = geometry.margin.left.round() as i32;
            }
        }
    }
    LayerSurfaceSpec::new(namespace, Layer::Overlay)
        .anchors(geometry.anchor)
        .keyboard(KeyboardInteractivity::OnDemand)
        .size(width, height)
        .margins(margins)
        .exclusive_zone(-1)
}

/// Input region for a centred menu shell: only the painted panel captures.
pub fn menu_input_region(rect: Rect) -> InputRegion {
    let mut region = InputRegion::new();
    region.add(tinshell_window::RectI::new(
        rect.x.round() as i32,
        rect.y.round() as i32,
        rect.width.round() as i32,
        rect.height.round() as i32,
    ));
    region
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DockConfig;
    use crate::layout::dock_geometry;

    #[test]
    fn pill_growth_tracks_value_and_direction() {
        let config = DockConfig::default();
        let bottom = dock_geometry("bottom-middle", &config.layout);
        let closed = panel_pill_geometry(&config, &bottom, 0.0, 0.0, 0.0, 100.0);
        assert_eq!(closed.oh, 34.0);
        assert_eq!(closed.top_y, 106.0);
        assert_eq!(closed.icon_centre_y, 123.0);
        let open = panel_pill_geometry(&config, &bottom, 1.0, 0.0, 0.0, 100.0);
        assert_eq!(open.oh, 140.0);
        assert_eq!(open.top_y, 0.0);
        assert_eq!(open.icon_centre_y, 123.0);
        let full = panel_pill_geometry(&config, &bottom, 1.0, 100.0, 0.0, 100.0);
        assert_eq!(full.icon_centre_y, 17.0);
        assert_eq!(full.icon_top_y, 0.0);

        let top = dock_geometry("top-middle", &config.layout);
        let top_closed = panel_pill_geometry(&config, &top, 0.0, 0.0, 0.0, 100.0);
        assert_eq!(top_closed.top_y, 0.0);
        assert_eq!(top_closed.icon_centre_y, 17.0);
        let top_open = panel_pill_geometry(&config, &top, 1.0, 100.0, 0.0, 100.0);
        assert_eq!(top_open.icon_centre_y, 123.0);
    }

    #[test]
    fn icon_centre_and_value_are_inverse() {
        let config = DockConfig::default();
        let bottom = dock_geometry("bottom-middle", &config.layout);
        for value in [0.0, 25.0, 50.0, 75.0, 100.0] {
            let y = value_to_icon_centre_y(&config, &bottom, value, 0.0, 100.0);
            let back = icon_centre_y_to_value(&config, &bottom, y, 0.0, 100.0);
            assert!((back - value).abs() < 1e-9);
        }
        assert_eq!(
            icon_centre_y_to_value(&config, &bottom, -100.0, 0.0, 100.0),
            100.0
        );
        assert_eq!(
            icon_centre_y_to_value(&config, &bottom, 999.0, 0.0, 100.0),
            0.0
        );
    }

    #[test]
    fn menu_shell_and_panel_geometry_follow_config_limits() {
        let config = DockConfig::default();
        let shell = MenuShellGeometry::for_config(&config);
        assert_eq!(shell.shell_width, 560.0);
        assert_eq!(shell.row_height, 40.0);
        assert_eq!(shell.max_rows, 7);
        assert_eq!(content_height(&config, 1), 56.0);
        assert_eq!(content_height(&config, 7), 296.0);
        assert_eq!(content_height(&config, 20), 296.0);
        assert_eq!(menu_panel_width(&config, 40.0), 320.0);
        assert_eq!(menu_panel_width(&config, 400.0), 416.0);
        assert_eq!(menu_panel_width(&config, 5000.0), 560.0);
        let rect = menu_panel_rect(&config, 3, 400.0);
        assert_eq!(rect.x, 72.0);
        assert_eq!(rect.width, 416.0);
        assert_eq!(rect.height, 136.0);
        assert_eq!(rect.y, 80.0);
        assert_eq!(menu_content_size(&config, 0, 0.0), (1.0, 1.0));
        assert_eq!(menu_content_size(&config, 3, 400.0), (416.0, 136.0));
        assert_eq!(menu_content_size(&config, 20, 5000.0), (560.0, 296.0));
        let content = menu_content_rect(&config, 3, 400.0);
        assert_eq!((content.x, content.y), (0.0, 0.0));
        assert_eq!((content.width, content.height), (416.0, 136.0));
        let region = menu_input_region(rect);
        assert!(region.contains(100, 100));
        assert!(!region.contains(0, 0));
    }

    #[test]
    fn capture_overlay_follows_vertical_dock_and_portrait_screen() {
        let config = DockConfig::default();
        let vertical = dock_geometry("left-middle", &config.layout);
        let overlay = screengrab_overlay_geometry_for_dock(&config, &vertical, 900.0, 1440.0, 4);
        assert_eq!((overlay.width, overlay.height), (40.0, 142.0));
        assert_eq!(overlay.margin_left, 430);
        assert_eq!(overlay.margin_top, 40);
        assert_eq!(overlay.y, 40.0);
        assert!(overlay.anchors.contains(Anchors::TOP));
        assert!(overlay.anchors.contains(Anchors::LEFT));

        let horizontal = dock_geometry("top-right", &config.layout);
        let top = screengrab_overlay_geometry_for_dock(&config, &horizontal, 900.0, 1440.0, 4);
        assert_eq!((top.width, top.height), (142.0, 40.0));
        assert_eq!(top.margin_left, 379);
        assert_eq!(top.y, 40.0);
    }

    #[test]
    fn capture_overlay_pill_dimensions_and_edges() {
        let config = DockConfig::default();
        let top = screengrab_overlay_geometry(&config, 1440.0, 900.0, 4);
        assert_eq!(top.width, 142.0);
        assert_eq!(top.height, 40.0);
        assert_eq!(top.margin_left, 649);
        assert_eq!(top.margin_top, 40);
        assert_eq!(top.margin_bottom, 0);
        assert!(top.anchors.contains(Anchors::TOP));
        assert!(top.anchors.contains(Anchors::LEFT));
        assert_eq!(top.y, 40.0);

        let mut bottom_config = config.clone();
        bottom_config.screengrab.overlay_pos = "bottom".to_string();
        bottom_config.screengrab.overlay_offset = 10.0;
        let bottom = screengrab_overlay_geometry(&bottom_config, 1440.0, 900.0, 4);
        assert!(bottom.anchors.contains(Anchors::BOTTOM));
        assert_eq!(bottom.margin_bottom, 10);
        assert_eq!(bottom.margin_top, 0);
        assert_eq!(bottom.y, 850.0);
    }

    #[test]
    fn panel_layer_spec_uses_device_namespace_and_grow_margin() {
        let config = DockConfig::default();
        let geometry = dock_geometry("bottom-middle", &config.layout);
        let pill = panel_pill_geometry(&config, &geometry, 1.0, 0.0, 0.0, 100.0);
        let spec = panel_layer_spec("dock-pill".into(), &geometry, pill);
        assert_eq!(spec.namespace, "dock-pill");
        assert_eq!(spec.wire_size(), (34, 140));
        assert_eq!(spec.margins.bottom, 8);
        assert_eq!(spec.exclusive_zone, -1);
    }
}
