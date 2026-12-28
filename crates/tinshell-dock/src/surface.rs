//! Layer-surface descriptors for the dock pill, menus and corner surface.

use tinshell_app::AppIdentity;
use tinshell_window::{
    Anchors, InputRegion, KeyboardInteractivity, Layer, LayerNamespace, LayerSurfaceSpec, Margins,
    SurfaceDimension,
};

use crate::config::DockConfig;
use crate::input::SurfaceRouter;
use crate::layout::{Axis, DockGeometry};
use crate::panels::{CORNER_SIZE, MenuShellGeometry, OverlayGeometry, PanelPillGeometry};
use crate::row::DockRow;

fn row_len_floor(config: &DockConfig, band_len: f64) -> f64 {
    band_len.max(config.layout.icon_size).round()
}

/// Margins for the dock band: the row-axis start margin follows the live band
/// start so the layer box matches the painted band on every placement.
pub fn dock_band_margins(geometry: &DockGeometry, band_start: f64, band_len: f64) -> Margins {
    let mut margins = Margins::default();
    let margin = geometry.margin;
    let grow = match (geometry.grow_axis, geometry.grow_dir < 0) {
        (Axis::Y, true) => margin.bottom,
        (Axis::Y, false) => margin.top,
        (Axis::X, true) => margin.right,
        (Axis::X, false) => margin.left,
    }
    .round() as i32;
    match geometry.grow_axis {
        Axis::Y => {
            if geometry.grow_dir < 0 {
                margins.bottom = grow;
            } else {
                margins.top = grow;
            }
        }
        Axis::X => {
            if geometry.grow_dir < 0 {
                margins.right = grow;
            } else {
                margins.left = grow;
            }
        }
    }
    let _ = band_len;
    let row_start = band_start.round() as i32;
    match geometry.row_axis {
        Axis::X => margins.left = row_start,
        Axis::Y => margins.top = row_start,
    }
    margins
}

/// Layer shell descriptor for one monitor's dock pill band.
pub fn dock_layer_spec(
    identity: &AppIdentity,
    config: &DockConfig,
    geometry: &DockGeometry,
    band_start: f64,
    band_len: f64,
    panel_open: bool,
) -> LayerSurfaceSpec {
    let axes = crate::region::CaptureAxes::from_geometry(geometry);
    let band = crate::region::band_capture_shape(
        axes,
        geometry.grow_dir,
        config.layout.pill_height,
        0.0,
        band_len,
        config.layout.icon_size,
    );
    let blur = crate::region::compile_capture_region(&[band], axes).input_region();
    let _ = band_start;
    dock_layer_spec_for_margins(
        identity,
        config,
        geometry,
        band_len,
        panel_open,
        dock_band_margins(geometry, band_start, band_len),
        blur,
    )
}

/// Layer shell descriptor for the dock pill, honoring move-mode free margins.
pub fn dock_layer_spec_for_row(
    identity: &AppIdentity,
    config: &DockConfig,
    row: &DockRow,
    band_start: f64,
    band_len: f64,
    panel_open: bool,
) -> LayerSurfaceSpec {
    let geometry = row.geometry();
    let margins = if row.is_move_mode() {
        let mut margins = Margins {
            top: geometry.margin.top.round() as i32,
            bottom: geometry.margin.bottom.round() as i32,
            left: geometry.margin.left.round() as i32,
            right: geometry.margin.right.round() as i32,
        };
        let (x_value, y_value) = row.free_margins();
        let (x_key, y_key) = row.free_margin_keys();
        for (key, value) in [(x_key, x_value), (y_key, y_value)] {
            let rounded = value.round() as i32;
            match key {
                "left" => margins.left = rounded,
                "right" => margins.right = rounded,
                "top" => margins.top = rounded,
                _ => margins.bottom = rounded,
            }
        }
        margins
    } else {
        dock_band_margins(geometry, band_start, band_len)
    };
    let mut probe = SurfaceRouter::new(crate::region::CaptureAxes::from_geometry(geometry));
    probe.band_start = band_start;
    probe.band_len = band_len;
    let blur = probe.input_region(row, config);
    dock_layer_spec_for_margins(
        identity, config, geometry, band_len, panel_open, margins, blur,
    )
}

fn dock_layer_spec_for_margins(
    identity: &AppIdentity,
    config: &DockConfig,
    geometry: &DockGeometry,
    band_len: f64,
    panel_open: bool,
    margins: Margins,
    blur_region: InputRegion,
) -> LayerSurfaceSpec {
    let pill_height = config.layout.pill_height.round().max(1.0) as u32;
    let row_len = row_len_floor(config, band_len) as u32;
    let (width, height) = match geometry.grow_axis {
        Axis::Y => (row_len, pill_height),
        Axis::X => (pill_height, row_len),
    };
    LayerSurfaceSpec::new(
        identity.layer_namespace(LayerNamespace::DockPill),
        Layer::Overlay,
    )
    .anchors(geometry.anchor)
    .keyboard(if panel_open {
        KeyboardInteractivity::OnDemand
    } else {
        KeyboardInteractivity::None
    })
    .size(SurfaceDimension::Px(width), SurfaceDimension::Px(height))
    .margins(margins)
    .exclusive_zone(-1)
    .blur_region(blur_region)
}

/// Layer shell descriptor for the pre-created centred menu shell.
pub fn menu_layer_spec(
    identity: &AppIdentity,
    config: &DockConfig,
    open: bool,
) -> LayerSurfaceSpec {
    let shell = MenuShellGeometry::for_config(config);
    LayerSurfaceSpec::new(
        identity.layer_namespace(LayerNamespace::DockMenu),
        Layer::Overlay,
    )
    .anchors(Anchors::NONE)
    .keyboard(if open {
        KeyboardInteractivity::OnDemand
    } else {
        KeyboardInteractivity::None
    })
    .size(
        SurfaceDimension::Px(shell.shell_width.round() as u32),
        SurfaceDimension::Px(shell.shell_height.round() as u32),
    )
    .exclusive_zone(-1)
}

/// Layer shell descriptor for an applet panel window.
pub fn panel_layer_spec(
    identity: &AppIdentity,
    geometry: &DockGeometry,
    pill: PanelPillGeometry,
) -> LayerSurfaceSpec {
    let mut margins = Margins::default();
    let margin = geometry.margin;
    match geometry.grow_axis {
        Axis::Y => {
            if geometry.grow_dir < 0 {
                margins.bottom = margin.bottom.round() as i32;
            } else {
                margins.top = margin.top.round() as i32;
            }
        }
        Axis::X => {
            if geometry.grow_dir < 0 {
                margins.right = margin.right.round() as i32;
            } else {
                margins.left = margin.left.round() as i32;
            }
        }
    }
    LayerSurfaceSpec::new(
        identity.layer_namespace(LayerNamespace::DockPill),
        Layer::Overlay,
    )
    .anchors(geometry.anchor)
    .keyboard(KeyboardInteractivity::OnDemand)
    .size(
        SurfaceDimension::Px(pill.window_width.round().max(1.0) as u32),
        SurfaceDimension::Px(pill.window_height.round().max(1.0) as u32),
    )
    .margins(margins)
    .exclusive_zone(-1)
}

/// Layer shell descriptor for the invisible corner-cancel surface.
pub fn corner_layer_spec(identity: &AppIdentity) -> LayerSurfaceSpec {
    LayerSurfaceSpec::new(
        identity.layer_namespace(LayerNamespace::DockCorner),
        Layer::Overlay,
    )
    .anchors(Anchors::TOP.union(Anchors::LEFT))
    .keyboard(KeyboardInteractivity::None)
    .size(
        SurfaceDimension::Px(CORNER_SIZE as u32),
        SurfaceDimension::Px(CORNER_SIZE as u32),
    )
    .exclusive_zone(-1)
}

/// Layer shell descriptor for the screengrab capture overlay pill.
pub fn capture_overlay_spec(identity: &AppIdentity, overlay: OverlayGeometry) -> LayerSurfaceSpec {
    LayerSurfaceSpec::new(
        identity.layer_namespace(LayerNamespace::DockMenu),
        Layer::Overlay,
    )
    .anchors(overlay.anchors)
    .keyboard(KeyboardInteractivity::OnDemand)
    .size(
        SurfaceDimension::Px(overlay.width.round() as u32),
        SurfaceDimension::Px(overlay.height.round() as u32),
    )
    .margins(Margins {
        top: overlay.margin_top,
        right: 0,
        bottom: overlay.margin_bottom,
        left: overlay.margin_left,
    })
    .exclusive_zone(-1)
}

/// Current wl_surface input region for a row surface.
pub fn surface_input_region(
    router: &SurfaceRouter,
    row: &DockRow,
    config: &DockConfig,
) -> tinshell_window::InputRegion {
    router.input_region(row, config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DockConfig;
    use crate::input::SurfaceRouter;
    use crate::layout::dock_geometry;
    use crate::panels::{OverlayGeometry, panel_pill_geometry, screengrab_overlay_geometry};
    use crate::region::CaptureAxes;
    use crate::row::DockRow;
    use crate::state::OverflowMode;

    #[test]
    fn dock_spec_anchors_grow_and_row_edges_with_live_row_start() {
        let config = DockConfig::default();
        let identity = AppIdentity::development("dock", "dock");
        let geometry = dock_geometry("bottom-middle", &config.layout);
        let spec = dock_layer_spec(&identity, &config, &geometry, 663.0, 114.0, false);
        assert_eq!(spec.namespace, "tinshell-v2-dev-dock-dock-pill");
        assert_eq!(spec.layer, Layer::Overlay);
        assert_eq!(spec.keyboard, KeyboardInteractivity::None);
        assert_eq!(spec.wire_size(), (114, 140));
        assert_eq!(spec.margins.bottom, 8);
        assert_eq!(spec.margins.left, 663);
        assert_eq!(spec.margins.right, 0);
        assert_eq!(spec.exclusive_zone, -1);
        assert!(spec.anchors.contains(Anchors::BOTTOM));
        assert!(spec.anchors.contains(Anchors::LEFT));

        let open = dock_layer_spec(&identity, &config, &geometry, 663.0, 114.0, true);
        assert_eq!(open.keyboard, KeyboardInteractivity::OnDemand);
    }

    #[test]
    fn end_aligned_dock_uses_live_start_margin_and_production_namespace() {
        let config = DockConfig::default();
        let identity = AppIdentity::production("dock");
        let geometry = dock_geometry("bottom-right", &config.layout);
        let spec = dock_layer_spec(&identity, &config, &geometry, 1200.0, 114.0, false);
        assert_eq!(spec.namespace, "dock-pill");
        assert_eq!(spec.margins.right, 0);
        assert_eq!(spec.margins.left, 1200);
        assert_eq!(spec.margins.bottom, 8);
        assert!(spec.anchors.contains(Anchors::LEFT));
        assert!(!spec.anchors.contains(Anchors::RIGHT));
    }

    #[test]
    fn vertical_dock_spec_swaps_axes_and_uses_top_or_bottom_margin() {
        let config = DockConfig::default();
        let identity = AppIdentity::development("dock", "island");
        let geometry = dock_geometry("left-top", &config.layout);
        let spec = dock_layer_spec(&identity, &config, &geometry, 8.0, 114.0, false);
        assert_eq!(spec.wire_size(), (140, 114));
        assert_eq!(spec.margins.left, 8);
        assert_eq!(spec.margins.top, 8);
        assert!(spec.anchors.contains(Anchors::LEFT));
        assert!(spec.anchors.contains(Anchors::TOP));
    }

    #[test]
    fn menu_corner_and_overlay_specs_use_frozen_sizes() {
        let config = DockConfig::default();
        let identity = AppIdentity::development("dock", "dock");
        let menu = menu_layer_spec(&identity, &config, false);
        assert_eq!(menu.namespace, "tinshell-v2-dev-dock-dock-menu");
        assert_eq!(menu.anchors, Anchors::NONE);
        assert_eq!(menu.wire_size(), (560, 296));
        assert_eq!(menu.keyboard, KeyboardInteractivity::None);
        let open = menu_layer_spec(&identity, &config, true);
        assert_eq!(open.keyboard, KeyboardInteractivity::OnDemand);

        let corner = corner_layer_spec(&identity);
        assert_eq!(corner.namespace, "tinshell-v2-dev-dock-dock-corner");
        assert_eq!(corner.wire_size(), (160, 160));
        assert!(corner.anchors.contains(Anchors::TOP));
        assert!(corner.anchors.contains(Anchors::LEFT));

        let overlay = screengrab_overlay_geometry(&config, 1440.0, 900.0, 4);
        let spec = capture_overlay_spec(&identity, overlay);
        assert_eq!(spec.wire_size(), (142, 40));
        assert_eq!(spec.margins.top, 40);
        assert_eq!(spec.margins.left, 649);
        assert_eq!(spec.keyboard, KeyboardInteractivity::OnDemand);
        let _ = OverlayGeometry {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
            radius: 0.5,
            anchors: Anchors::NONE,
            margin_top: 0,
            margin_bottom: 0,
            margin_left: 0,
        };
    }

    #[test]
    fn panel_spec_keeps_device_namespace_and_pill_extent() {
        let config = DockConfig::default();
        let identity = AppIdentity::development("dock", "dock");
        let geometry = dock_geometry("bottom-middle", &config.layout);
        let pill = panel_pill_geometry(&config, &geometry, 0.5, 50.0, 0.0, 100.0);
        let spec = panel_layer_spec(&identity, &geometry, pill);
        assert_eq!(spec.namespace, "tinshell-v2-dev-dock-dock-pill");
        assert_eq!(spec.wire_size(), (34, 87));
        assert_eq!(spec.margins.bottom, 8);
        assert_eq!(spec.keyboard, KeyboardInteractivity::OnDemand);
    }

    #[test]
    fn input_region_wraps_capture_region() {
        let config = DockConfig::default();
        let mut row = DockRow::with_applets(
            config.clone(),
            vec!["volume".into()],
            "bottom-middle",
            OverflowMode::Show,
            1440.0,
            900.0,
        );
        row.initial_layout();
        let mut router = SurfaceRouter::new(CaptureAxes::from_geometry(row.geometry()));
        router.attach(&row, &config, 0.0);
        let region = surface_input_region(&router, &row, &config);
        assert!(!region.is_empty());
        let slot = row.entry("volume").unwrap().slot - router.band_start;
        let cx = slot + config.layout.icon_size / 2.0;
        let cy = config.layout.pill_height - config.layout.icon_size / 2.0;
        assert!(region.contains(cx.round() as i32, cy.round() as i32));
        let corner_x = (cx - config.layout.icon_size / 2.0 + 2.0).round() as i32;
        let corner_y = (cy - config.layout.icon_size / 2.0 + 2.0).round() as i32;
        assert!(!region.contains(corner_x, corner_y));
    }

    #[test]
    fn surface_input_region_absorbs_gap_corners_for_horizontal_and_vertical_docks() {
        for position in ["bottom-middle", "left-middle"] {
            let config = DockConfig::default();
            let mut row = DockRow::with_applets(
                config.clone(),
                vec!["volume".into(), "wifi".into(), "workspaces".into()],
                position,
                OverflowMode::Show,
                1440.0,
                900.0,
            );
            row.initial_layout();
            let mut router = SurfaceRouter::new(CaptureAxes::from_geometry(row.geometry()));
            router.attach(&row, &config, 0.0);
            let icon = config.layout.icon_size;
            let flush = if row.geometry().grow_dir < 0 {
                config.layout.pill_height - icon
            } else {
                0.0
            };
            let mut slots: Vec<f64> = row
                .entries()
                .iter()
                .filter(|entry| !entry.hidden && !entry.suppressed && entry.appear > 0.001)
                .map(|entry| entry.slot - router.band_start)
                .collect();
            slots.sort_by(|a, b| a.total_cmp(b));
            let gap_row = (slots[0] + icon + slots[1]) / 2.0;
            let corner_row = slots[1] + 2.0;
            let point = |row_coord: f64, grow_coord: f64| match row.geometry().row_axis {
                crate::layout::Axis::X => (row_coord, grow_coord),
                crate::layout::Axis::Y => (grow_coord, row_coord),
            };
            let region = surface_input_region(&router, &row, &config);
            for (row_coord, grow_coord) in [
                (gap_row, flush),
                (gap_row, flush + icon / 2.0),
                (gap_row, flush + icon - 1.0),
                (corner_row, flush + 2.0),
            ] {
                let (x, y) = point(row_coord, grow_coord);
                assert!(
                    region.contains(x.floor() as i32, y.floor() as i32),
                    "{position}: {x},{y} outside surface input region"
                );
                assert_eq!(router.hit(&row, &config, x, y), None);
            }
            let (x, y) = point(2.0, flush + 2.0);
            assert!(!region.contains(x.floor() as i32, y.floor() as i32));
            let (x, y) = point(
                router.band_len / 2.0,
                if row.geometry().grow_dir < 0 {
                    4.0
                } else {
                    config.layout.pill_height - 4.0
                },
            );
            assert!(!region.contains(x.floor() as i32, y.floor() as i32));
        }
    }
}
