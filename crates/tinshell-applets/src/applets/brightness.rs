//! Brightness applet: screen-backlight ring, glyph and percentage readout.

use tinshell_draw::{Paint, RingSpec, TextStyleWeight};

use crate::applet::{Applet, AppletIcon};

use super::{BACKDROP_ALPHA, DISC_BASE, ICON_SIZE, LABEL_SIZE, PCT_TEXT, RING_THICKNESS, SHADOW};
const BRIGHTNESS_GLYPH: &str = "\u{f185}";

/// Default brightness ring colour.
pub fn brightness_ring_colour() -> Paint {
    Paint::new(0.98, 0.89, 0.33, 1.0)
}

/// Disc alpha with backdrop compensation.
pub fn compensated_disc_alpha(compensated: bool) -> f64 {
    if compensated {
        tinshell_draw::clamp01(DISC_BASE.a - BACKDROP_ALPHA)
    } else {
        tinshell_draw::clamp01(DISC_BASE.a)
    }
}

/// Percentage text shown while the panel is open.
pub fn format_brightness_readout(screen: f64) -> String {
    format!("{}", screen.round() as i64)
}

/// Clamp a level to 0..100.
pub fn clamp_brightness(screen: f64) -> f64 {
    if screen.is_finite() {
        screen.clamp(0.0, 100.0)
    } else {
        0.0
    }
}

/// Brightness applet state.
#[derive(Debug, Clone, PartialEq)]
pub struct BrightnessAppletState {
    pub screen: f64,
    pub ring_fill: f64,
    pub compensated_disc: bool,
}

impl Default for BrightnessAppletState {
    fn default() -> Self {
        Self {
            screen: 100.0,
            ring_fill: 1.0,
            compensated_disc: true,
        }
    }
}

impl BrightnessAppletState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_screen(&mut self, screen: f64) {
        self.screen = clamp_brightness(screen);
    }

    pub fn readout(&self) -> String {
        format_brightness_readout(self.screen)
    }
}

/// Draw one brightness icon from its state.
pub fn draw_brightness_icon(icon: &AppletIcon<'_>, state: &BrightnessAppletState) {
    let diameter = icon.size;
    let (cx, cy) = icon.center;
    let fill = tinshell_draw::clamp01(state.ring_fill);
    let disc_alpha = compensated_disc_alpha(state.compensated_disc);
    icon.canvas
        .fill_circle(cx, cy, diameter / 2.0, DISC_BASE.with_alpha(disc_alpha));
    let thickness = RING_THICKNESS;
    let radius = (diameter - thickness) / 2.0;
    if state.screen > 0.0 {
        icon.canvas.draw_rings(
            tinshell_draw::Point::new(cx, cy),
            radius,
            thickness,
            &[RingSpec {
                start: 0.0,
                end: state.screen,
                colour: brightness_ring_colour(),
            }],
            fill,
            tinshell_draw::LineCapStyle::Round,
        );
    }
    if fill > 0.001 {
        let colour = Paint::new(0.9, 0.9, 0.9, fill);
        let shadow = SHADOW.with_alpha(SHADOW.a * fill);
        let _ = icon.canvas.draw_glyph(
            cx,
            cy,
            BRIGHTNESS_GLYPH,
            &tinshell_draw::GlyphStyle {
                family: &icon.style.font_family,
                size_px: ICON_SIZE,
                colour,
                weight: TextStyleWeight::Normal,
                shadow: Some((shadow, 1.0)),
            },
        );
    }
    if 1.0 - fill > 0.001 {
        let colour = PCT_TEXT.with_alpha(PCT_TEXT.a * (1.0 - fill));
        let _ = icon.canvas.draw_glyph(
            cx,
            cy,
            &state.readout(),
            &tinshell_draw::GlyphStyle {
                family: &icon.style.font_family,
                size_px: LABEL_SIZE,
                colour,
                weight: TextStyleWeight::Normal,
                shadow: None,
            },
        );
    }
}

pub struct BrightnessApplet {
    state: BrightnessAppletState,
}

impl BrightnessApplet {
    pub fn new() -> Self {
        Self {
            state: BrightnessAppletState::new(),
        }
    }

    pub fn with_state(state: BrightnessAppletState) -> Self {
        Self { state }
    }

    pub fn state(&self) -> &BrightnessAppletState {
        &self.state
    }

    pub fn state_mut(&mut self) -> &mut BrightnessAppletState {
        &mut self.state
    }

    pub fn set_state(&mut self, state: BrightnessAppletState) {
        self.state = state;
    }

    pub fn draw(&self, icon: &AppletIcon<'_>) {
        draw_brightness_icon(icon, &self.state);
    }
}

impl Default for BrightnessApplet {
    fn default() -> Self {
        Self::new()
    }
}

impl Applet for BrightnessApplet {
    fn key(&self) -> &'static str {
        "brightness"
    }

    fn draw_icon(&self, icon: &AppletIcon<'_>) {
        draw_brightness_icon(icon, &self.state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_ui::{HeadlessSurface, RenderTarget, UiStyle};

    fn render(applet: &BrightnessApplet) -> Vec<u8> {
        let style = UiStyle::builtin();
        HeadlessSurface::render_png(RenderTarget::new(34.0, 34.0, 2.0), |canvas| {
            let icon = AppletIcon {
                canvas,
                style: &style,
                center: (17.0, 17.0),
                size: 34.0,
                colour: Paint::new(0.94, 0.94, 0.94, 0.92),
                glyph: None,
            };
            applet.draw(&icon);
        })
        .unwrap()
    }

    #[test]
    fn readout_rounds_and_clamps_levels() {
        assert_eq!(format_brightness_readout(44.4), "44");
        assert_eq!(format_brightness_readout(44.6), "45");
        assert_eq!(clamp_brightness(150.0), 100.0);
        assert_eq!(clamp_brightness(-1.0), 0.0);
        assert_eq!(clamp_brightness(f64::NAN), 0.0);
        assert!((compensated_disc_alpha(true) - 0.10).abs() < 1e-9);
        assert!((compensated_disc_alpha(false) - 0.45).abs() < 1e-9);
        assert_eq!(brightness_ring_colour(), Paint::new(0.98, 0.89, 0.33, 1.0));
    }

    #[test]
    fn state_defaults_to_placeholder_and_sets_clamped_value() {
        let mut state = BrightnessAppletState::new();
        assert_eq!(state.screen, 100.0);
        state.set_screen(220.0);
        assert_eq!(state.screen, 100.0);
        state.set_screen(33.0);
        assert_eq!(state.readout(), "33");
    }

    #[test]
    fn render_is_deterministic_and_level_or_ring_fill_changes_bytes() {
        let mut applet = BrightnessApplet::new();
        applet.state_mut().set_screen(50.0);
        let closed = render(&applet);
        assert_eq!(closed, render(&applet));
        applet.state_mut().set_screen(90.0);
        let brighter = render(&applet);
        assert_ne!(closed, brighter);
        applet.state_mut().ring_fill = 0.0;
        let open = render(&applet);
        assert_ne!(brighter, open);
    }
}
