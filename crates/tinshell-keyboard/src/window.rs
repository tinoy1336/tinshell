//! Window descriptor and input region for the keyboard layer window.

use tinshell_app::AppIdentity;
use tinshell_draw::{CornerRadii, Frost, Rect};
use tinshell_ui::geometry::input_region;
use tinshell_window::{
    Anchors, InputRegion, KeyboardInteractivity, Layer, LayerNamespace, LayerSurfaceSpec, Margins,
    SurfaceDimension, WindowSpec,
};

use crate::geometry::KeyboardFrame;
use crate::style::KeyboardStyle;

/// Compositor blur ignore-alpha threshold for the keyboard namespace rule.
pub const BLUR_IGNORE_ALPHA: f64 = 0.2;

/// Layer window descriptor for the keyboard at the given logical size.
pub fn keyboard_window_spec(identity: &AppIdentity, width: f64, height: f64) -> WindowSpec {
    let namespace = identity.layer_namespace(LayerNamespace::KeyboardMain);
    let width_dim = if width > 0.0 {
        SurfaceDimension::Px(width.round().max(1.0) as u32)
    } else {
        SurfaceDimension::Auto
    };
    let height_dim = if height > 0.0 {
        SurfaceDimension::Px(height.round().max(1.0) as u32)
    } else {
        SurfaceDimension::Auto
    };
    let exclusive_zone = height.round().max(0.0) as i32;
    let spec = LayerSurfaceSpec::new(namespace, Layer::Top)
        .anchors(Anchors::LEFT.union(Anchors::RIGHT).union(Anchors::BOTTOM))
        .keyboard(KeyboardInteractivity::None)
        .exclusive_zone(exclusive_zone)
        .margins(Margins::default())
        .size(width_dim, height_dim);
    WindowSpec::layer(spec)
}

/// Full-window input region for a frame anchored at the bottom.
pub fn keyboard_input_region(
    width: f64,
    surface_height: f64,
    frame_height: f64,
    scale: f64,
) -> InputRegion {
    let panel_top = (surface_height - frame_height).max(0.0);
    let panel = Rect::new(0.0, panel_top, width, frame_height);
    input_region(&[panel], scale)
}

/// Input region covering the panel of a prepared frame.
pub fn frame_input_region(frame: &KeyboardFrame, surface_height: f64, scale: f64) -> InputRegion {
    keyboard_input_region(frame.width, surface_height, frame.height, scale)
}

/// Compositor blur request behind the panel fill.
pub fn keyboard_frost(style: &KeyboardStyle) -> Frost {
    Frost {
        colour: style.panel,
        radius: style.panel_radius,
        ignore_alpha: BLUR_IGNORE_ALPHA,
    }
}

/// Panel corner radii: rounded on top, square along the bottom edge.
pub fn panel_radii(style: &KeyboardStyle) -> CornerRadii {
    CornerRadii {
        top_left: style.panel_radius,
        top_right: style.panel_radius,
        bottom_right: 0.0,
        bottom_left: 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_window::WindowKind;

    #[test]
    fn production_window_uses_keyboard_namespace_and_layer_properties() {
        let identity = AppIdentity::production("keyboard");
        let spec = keyboard_window_spec(&identity, 1440.0, 246.0);
        let WindowKind::Layer(layer) = spec.kind else {
            panic!("expected layer window");
        };
        assert_eq!(layer.namespace, "keyboard-main");
        assert_eq!(layer.layer, Layer::Top);
        assert_eq!(
            layer.anchors,
            Anchors::LEFT.union(Anchors::RIGHT).union(Anchors::BOTTOM)
        );
        assert!(!layer.anchors.contains(Anchors::TOP));
        assert_eq!(layer.keyboard, KeyboardInteractivity::None);
        assert_eq!(layer.exclusive_zone, 246);
        assert_eq!(layer.width, SurfaceDimension::Px(1440));
        assert_eq!(layer.height, SurfaceDimension::Px(246));
        assert_eq!(layer.wire_size(), (1440, 246));
    }

    #[test]
    fn development_window_namespace_is_distinct_and_auto_size_is_supported() {
        let identity = AppIdentity::development("keyboard", "keyboard");
        let spec = keyboard_window_spec(&identity, 0.0, 0.0);
        let WindowKind::Layer(layer) = spec.kind else {
            panic!("expected layer window");
        };
        assert!(layer.namespace.starts_with("tinshell-v2-dev-"));
        assert_ne!(layer.namespace, "keyboard-main");
        assert_eq!(layer.width, SurfaceDimension::Auto);
        assert_eq!(layer.height, SurfaceDimension::Auto);
        assert_eq!(layer.wire_size(), (0, 0));
    }

    #[test]
    fn input_region_covers_the_panel_and_frost_uses_style() {
        let style = KeyboardStyle::defaults();
        let region = keyboard_input_region(1440.0, 320.0, 246.0, 2.0);
        assert_eq!(region.rects().len(), 1);
        assert_eq!(region.rects()[0].width, 2880);
        assert_eq!(region.rects()[0].height, 492);
        assert_eq!(region.rects()[0].y, 148);
        assert!(region.contains(10, 200));
        assert!(!region.contains(10, 10));
        let frost = keyboard_frost(&style);
        assert_eq!(frost.colour, style.panel);
        assert_eq!(frost.radius, style.panel_radius);
        assert_eq!(frost.ignore_alpha, 0.2);
        let radii = panel_radii(&style);
        assert_eq!(radii.top_left, 14.0);
        assert_eq!(radii.bottom_left, 0.0);
    }
}
