//! Dock pill geometry, backdrop painting and applet drawing for the slice.

use cairo::FillRule;
use tinshell_draw::{Canvas, CornerRadii, LineCapStyle, Paint, Rect, RingSpec, TextStyleWeight};
use tinshell_window::{
    Anchors, KeyboardInteractivity, Layer, LayerNamespace, LayerSurfaceSpec, SurfaceDimension,
    WindowIdentity,
};

use crate::clock::{ClockState, DialTime, draw_clock_applet};
use crate::config::SliceConfig;

pub const DOCK_SLOTS: usize = 3;

#[derive(Debug, Clone, PartialEq)]
pub enum DockApplet {
    Clock,
    Volume { percent: f64 },
    Brightness { percent: f64 },
    Workspaces { current: u32 },
}

#[derive(Debug, Clone, PartialEq)]
pub struct DockState {
    pub applets: Vec<DockApplet>,
    pub clock: ClockState,
}

impl DockState {
    /// Three representative applets with volume, clock and workspace count.
    pub fn sample() -> Self {
        Self {
            applets: vec![
                DockApplet::Volume { percent: 72.0 },
                DockApplet::Clock,
                DockApplet::Workspaces { current: 3 },
            ],
            clock: ClockState::resting(DialTime::fixed(12, 0, 0)),
        }
    }

    /// The manifest dock pill default: volume, brightness and workspaces.
    pub fn sample_brightness() -> Self {
        Self {
            applets: vec![
                DockApplet::Volume { percent: 72.0 },
                DockApplet::Brightness { percent: 60.0 },
                DockApplet::Workspaces { current: 3 },
            ],
            clock: ClockState::resting(DialTime::fixed(12, 0, 0)),
        }
    }
}

/// Surface rectangle of one applet disc in dock-local coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SlotRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl SlotRect {
    pub fn centre_x(self) -> f64 {
        self.x + self.width / 2.0
    }

    pub fn centre_y(self) -> f64 {
        self.y + self.height / 2.0
    }
}

/// Layout of the dock pill for one applet count.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DockGeometry {
    pub width: f64,
    pub height: f64,
    pub icon_size: f64,
    pub spacing: f64,
    pub strip_y: f64,
}

impl DockGeometry {
    pub fn for_count(config: &SliceConfig, count: usize) -> Self {
        let icon_size = config.layout.icon_size;
        let height = config.layout.pill_height;
        Self {
            width: config.layout.strip_width(count),
            height,
            icon_size,
            spacing: config.layout.spacing,
            strip_y: height - icon_size,
        }
    }

    pub fn slot(self, index: usize) -> SlotRect {
        SliceSlot::at(self, index)
    }
}

struct SliceSlot;

impl SliceSlot {
    fn at(geometry: DockGeometry, index: usize) -> SlotRect {
        let x = index as f64 * (geometry.icon_size + geometry.spacing);
        SlotRect {
            x,
            y: geometry.strip_y,
            width: geometry.icon_size,
            height: geometry.icon_size,
        }
    }
}

/// Layer-shell descriptor for the dock pill in `identity`'s deployment.
pub fn dock_surface_spec(
    identity: &WindowIdentity,
    config: &SliceConfig,
    width: f64,
) -> LayerSurfaceSpec {
    LayerSurfaceSpec::new(
        identity.layer_namespace(LayerNamespace::DockPill),
        Layer::Overlay,
    )
    .anchors(Anchors::BOTTOM.union(Anchors::LEFT))
    .keyboard(KeyboardInteractivity::None)
    .size(
        SurfaceDimension::Px(width.round() as u32),
        SurfaceDimension::Px(config.layout.pill_height.round() as u32),
    )
    .margins(tinshell_window::Margins {
        top: 0,
        right: 0,
        bottom: config.layout.margin_bottom.round() as i32,
        left: config.layout.margin_left.round() as i32,
    })
    .exclusive_zone(-1)
}

fn stadium_path(canvas: &Canvas, rect: Rect) {
    canvas.rounded_rect_path(
        rect,
        CornerRadii::uniform(rect.width.min(rect.height) / 2.0),
    );
}

/// Paint the pill backdrop: the icon strip, open-panel stadiums and the lift
/// with holes at each disc.
pub fn draw_backdrop(
    config: &SliceConfig,
    canvas: &Canvas,
    geometry: DockGeometry,
    panels: &[(usize, f64)],
    disc_slots: &[usize],
) {
    let strip = Rect::new(0.0, geometry.strip_y, geometry.width, geometry.icon_size);
    let mut stadiums = Vec::new();
    for (slot, panel_height) in panels {
        let open = panel_height.clamp(geometry.icon_size, geometry.height);
        let rect = Rect::new(
            geometry.slot(*slot).x,
            geometry.height - open,
            geometry.icon_size,
            open,
        );
        if rect.width > 0.0 && rect.height > 0.0 {
            stadiums.push(rect);
        }
    }

    let cr = canvas.context();
    let colour = config.backdrop_paint();
    let _ = cr.save();
    cr.set_fill_rule(FillRule::Winding);
    cr.set_source_rgba(colour.r, colour.g, colour.b, colour.a);
    if strip.width > 0.0 && strip.height > 0.0 {
        stadium_path(canvas, strip);
    }
    for stadium in &stadiums {
        stadium_path(canvas, *stadium);
    }
    let _ = cr.fill();

    let lift = config.backdrop_lift();
    if lift.a > 0.0 && strip.width > 0.0 && strip.height > 0.0 {
        let _ = cr.save();
        cr.new_path();
        stadium_path(canvas, strip);
        cr.clip();
        cr.new_path();
        stadium_path(canvas, strip);
        for slot in disc_slots {
            let rect = geometry.slot(*slot);
            if rect.width <= 0.0 || rect.height <= 0.0 {
                continue;
            }
            cr.new_sub_path();
            cr.arc(
                rect.centre_x(),
                rect.centre_y(),
                geometry.icon_size / 2.0 + 0.5,
                0.0,
                std::f64::consts::TAU,
            );
        }
        for stadium in &stadiums {
            stadium_path(canvas, *stadium);
        }
        cr.set_fill_rule(FillRule::EvenOdd);
        cr.set_source_rgba(lift.r, lift.g, lift.b, lift.a);
        let _ = cr.fill();
        let _ = cr.restore();
    }
    let _ = cr.restore();
}

fn draw_strip_applet(config: &SliceConfig, canvas: &Canvas, cx: f64, cy: f64, applet: &DockApplet) {
    let radius = config.layout.icon_size / 2.0;
    canvas.fill_circle(cx, cy, radius, config.disc_paint());
    let shadow = (
        config
            .appearance
            .text_shadow
            .paint(config.appearance.text_shadow.alpha),
        config.appearance.text_shadow.offset,
    );
    match applet {
        DockApplet::Clock => {}
        DockApplet::Volume { percent } => {
            let thickness = config.appearance.ring_thickness;
            let ring_radius = (config.layout.icon_size - thickness) / 2.0;
            let ring = RingSpec {
                start: 0.0,
                end: percent.clamp(0.0, 100.0),
                colour: config.appearance.ring_colours.volume.paint(),
            };
            canvas.draw_rings(
                cx,
                cy,
                ring_radius,
                thickness,
                &[ring],
                1.0,
                LineCapStyle::Round,
            );
            let _ = canvas.draw_glyph(
                cx,
                cy,
                &config.appearance.icons.volume_high,
                &config.fonts.family,
                config.fonts.icon_size,
                Paint::new(0.9, 0.9, 0.9, 1.0),
                TextStyleWeight::Normal,
                Some(shadow),
            );
        }
        DockApplet::Brightness { percent } => {
            let thickness = config.appearance.ring_thickness;
            let ring_radius = (config.layout.icon_size - thickness) / 2.0;
            let ring = RingSpec {
                start: 0.0,
                end: percent.clamp(0.0, 100.0),
                colour: config.appearance.ring_colours.brightness.paint(),
            };
            canvas.draw_rings(
                cx,
                cy,
                ring_radius,
                thickness,
                &[ring],
                1.0,
                LineCapStyle::Round,
            );
            let _ = canvas.draw_glyph(
                cx,
                cy,
                &config.appearance.icons.brightness,
                &config.fonts.family,
                config.fonts.icon_size,
                Paint::new(0.9, 0.9, 0.9, 1.0),
                TextStyleWeight::Normal,
                Some(shadow),
            );
        }
        DockApplet::Workspaces { current } => {
            let glyph = config.appearance.glyph_colour.paint();
            let _ = canvas.draw_glyph(
                cx,
                cy,
                &current.to_string(),
                &config.fonts.family,
                config.fonts.label_size,
                glyph,
                TextStyleWeight::Normal,
                Some(shadow),
            );
        }
    }
}

/// Draw the full dock pill, including the clock applet.
pub fn draw_dock(config: &SliceConfig, canvas: &Canvas, state: &DockState) {
    let geometry = DockGeometry::for_count(config, state.applets.len());
    let disc_slots: Vec<usize> = (0..state.applets.len()).collect();
    draw_backdrop(config, canvas, geometry, &[], &disc_slots);
    for (index, applet) in state.applets.iter().enumerate() {
        let slot = geometry.slot(index);
        let cx = slot.centre_x();
        let cy = slot.centre_y();
        match applet {
            DockApplet::Clock => {
                let radius = config.layout.icon_size / 2.0;
                canvas.fill_circle(cx, cy, radius, config.disc_paint());
                draw_clock_applet(config, canvas, cx, cy, &state.clock);
            }
            other => draw_strip_applet(config, canvas, cx, cy, other),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_draw::Canvas;

    fn surface_pixel(surface: &cairo::ImageSurface, x: i32, y: i32) -> (u8, u8, u8, u8) {
        let stride = surface.stride();
        let mut pixel = (0, 0, 0, 0);
        surface
            .with_data(|data| {
                let offset = (y * stride + x * 4) as usize;
                pixel = (
                    data[offset + 2],
                    data[offset + 1],
                    data[offset],
                    data[offset + 3],
                );
            })
            .unwrap();
        pixel
    }

    fn render_dock(config: &SliceConfig, state: &DockState) -> (cairo::ImageSurface, Vec<u8>) {
        let geometry = DockGeometry::for_count(config, state.applets.len());
        let (surface, cr) =
            Canvas::new_surface(geometry.width as i32, geometry.height as i32).unwrap();
        let canvas = Canvas::new(&cr);
        canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
        draw_dock(config, &canvas, state);
        surface.flush();
        let mut bytes = Vec::new();
        surface
            .with_data(|data| bytes.extend_from_slice(data))
            .unwrap();
        (surface, bytes)
    }

    fn differing_pixels(a: &[u8], b: &[u8]) -> usize {
        a.chunks_exact(4)
            .zip(b.chunks_exact(4))
            .filter(|(left, right)| left != right)
            .count()
    }

    #[test]
    fn geometry_places_three_slots_at_expected_centres() {
        let config = SliceConfig::default();
        let geometry = DockGeometry::for_count(&config, DOCK_SLOTS);
        assert_eq!(geometry.width, 114.0);
        assert_eq!(geometry.height, 140.0);
        assert_eq!(geometry.strip_y, 106.0);
        let first = geometry.slot(0);
        assert_eq!(
            first,
            SlotRect {
                x: 0.0,
                y: 106.0,
                width: 34.0,
                height: 34.0
            }
        );
        assert_eq!(geometry.slot(1).x, 40.0);
        assert_eq!(geometry.slot(2).x, 80.0);
        assert_eq!(first.centre_x(), 17.0);
        assert_eq!(first.centre_y(), 123.0);
        assert_eq!(geometry.slot(2).centre_x(), 97.0);
        let mut prev_right = 0.0;
        for index in 0..DOCK_SLOTS {
            let slot = geometry.slot(index);
            if index > 0 {
                assert!(slot.x >= prev_right, "slots must not overlap");
            }
            prev_right = slot.x + slot.width;
        }
        assert!(prev_right <= geometry.width);
    }

    #[test]
    fn three_slot_strip_stays_inside_backdrop_width() {
        let config = SliceConfig::default();
        let geometry = DockGeometry::for_count(&config, 3);
        let last = geometry.slot(2);
        assert_eq!(last.x + last.width, geometry.width);
        assert_eq!(geometry.slot(1).x + geometry.slot(1).width, 74.0);
        assert_eq!(last.x - (geometry.slot(1).x + geometry.slot(1).width), 6.0);
    }

    #[test]
    fn development_layer_namespace_and_margins_are_distinct() {
        let config = SliceConfig::default();
        let dev = WindowIdentity::development("slice");
        let spec = dock_surface_spec(&dev, &config, 114.0);
        assert_eq!(spec.namespace, "tinshell-v2-dev-slice-dock-pill");
        assert_eq!(spec.layer, Layer::Overlay);
        assert_eq!(spec.keyboard, KeyboardInteractivity::None);
        assert_eq!(spec.wire_size(), (114, 140));
        assert_eq!(spec.exclusive_zone, -1);
        assert_eq!(spec.margins.bottom, 8);
        assert_eq!(spec.margins.left, 8);
        assert!(spec.anchors.contains(Anchors::BOTTOM));
        assert!(spec.anchors.contains(Anchors::LEFT));
        assert!(!spec.anchors.contains(Anchors::TOP));
        let prod = WindowIdentity::production();
        assert_eq!(
            dock_surface_spec(&prod, &config, 114.0).namespace,
            "dock-pill"
        );
    }

    #[test]
    fn backdrop_base_and_lift_land_on_expected_pixels() {
        let config = SliceConfig::default();
        let geometry = DockGeometry::for_count(&config, DOCK_SLOTS);
        let (surface, cr) =
            Canvas::new_surface(geometry.width as i32, geometry.height as i32).unwrap();
        let canvas = Canvas::new(&cr);
        canvas.clear(Paint::new(0.0, 0.0, 0.0, 0.0));
        draw_backdrop(&config, &canvas, geometry, &[], &[0, 1, 2]);
        surface.flush();
        let (_, _, _, gap_alpha) = surface_pixel(&surface, 37, 123);
        assert!(
            (93..=101).contains(&gap_alpha),
            "backdrop plus lift should follow 0.35 and 0.05 tokens, got {gap_alpha}"
        );
        let (_, _, _, hole_alpha) = surface_pixel(&surface, 17, 123);
        assert!(
            (84..=94).contains(&hole_alpha),
            "disc hole should stay at the 0.35 backdrop alpha, got {hole_alpha}"
        );
        assert!(gap_alpha > hole_alpha + 4);
        let (_, _, _, outside_alpha) = surface_pixel(&surface, 0, 0);
        assert_eq!(outside_alpha, 0);
    }

    #[test]
    fn default_dock_renders_clock_in_middle_slot() {
        let config = SliceConfig::default();
        let state = DockState::sample();
        let (surface, _) = render_dock(&config, &state);
        let (red, green, blue, alpha) = surface_pixel(&surface, 57, 112);
        assert!(
            alpha > 60,
            "clock face should paint pixels, got alpha {alpha}"
        );
        assert!(
            red >= green && red >= blue,
            "upper clock pixels expected warm or neutral, got ({red}, {green}, {blue}, {alpha})"
        );
    }

    #[test]
    fn clock_readout_and_hover_change_dock_pixels() {
        let config = SliceConfig::default();
        let state = DockState::sample();
        let (_, base) = render_dock(&config, &state);

        let mut readout = state.clone();
        readout.clock.readout = Some("72".to_string());
        let (_, readout_bytes) = render_dock(&config, &readout);
        assert!(differing_pixels(&base, &readout_bytes) > 20);

        let mut hovered = state.clone();
        hovered.clock.hovered = true;
        let (_, hovered_bytes) = render_dock(&config, &hovered);
        assert!(differing_pixels(&base, &hovered_bytes) > 20);

        let mut active = state.clone();
        active.clock.active = true;
        let (_, active_bytes) = render_dock(&config, &active);
        assert!(differing_pixels(&hovered_bytes, &active_bytes) > 10);
    }
}
