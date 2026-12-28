//! Volume applet: default-sink ring, glyph and percentage readout.

use std::collections::BTreeMap;

use tinshell_draw::{Paint, RingSpec, TextStyleWeight};

use crate::applet::{Applet, AppletIcon};
use crate::domains::volume::{SpeakerKind, VolumeState};

use super::{ICON_SIZE, LABEL_SIZE, PCT_TEXT, RING_THICKNESS, SHADOW};
const VOLUME_SILENT_GLYPH: &str = "\u{f026}";
const VOLUME_LOW_GLYPH: &str = "\u{f027}";
const VOLUME_HIGH_GLYPH: &str = "\u{f028}";
const VOLUME_MUTED_GLYPH: &str = "\u{eee8}";
use super::DISC_BASE;
const DISABLED_DISC: Paint = Paint::new(0.04, 0.05, 0.07, 0.3);
const DISABLED_GLYPH: Paint = Paint::new(0.6, 0.6, 0.6, 0.7);
use super::BACKDROP_ALPHA;
const VOLUME_HIGH_THRESHOLD: f64 = 50.0;

/// Default ring colour when the device class has no entry.
pub fn base_volume_ring_colour() -> Paint {
    Paint::new(0.54, 0.71, 0.97, 1.0)
}

/// Shipped per-device ring colours.
pub fn default_volume_by_type() -> BTreeMap<String, Paint> {
    let mut map = BTreeMap::new();
    map.insert("bluetooth".to_string(), Paint::new(0.54, 0.71, 0.97, 1.0));
    map.insert("usb".to_string(), Paint::new(1.0, 0.62, 0.15, 1.0));
    map.insert("speaker".to_string(), Paint::new(0.45, 0.78, 0.45, 1.0));
    map.insert("headset".to_string(), Paint::new(0.72, 0.55, 0.95, 1.0));
    map
}

/// Ring colour for one device class, falling back to the base colour.
pub fn volume_ring_colour(
    kind: SpeakerKind,
    base: Paint,
    by_type: &BTreeMap<String, Paint>,
) -> Paint {
    by_type.get(kind.as_str()).copied().unwrap_or(base)
}

/// Disc alpha after subtracting the shared backdrop when compensated.
pub fn compensated_alpha(alpha: f64, backdrop_alpha: f64, compensated: bool) -> f64 {
    if compensated {
        tinshell_draw::clamp01(alpha - backdrop_alpha)
    } else {
        tinshell_draw::clamp01(alpha)
    }
}

/// Glyph for a level and mute state.
pub fn volume_glyph(volume: f64, muted: bool, high_threshold: f64) -> &'static str {
    if muted {
        return VOLUME_MUTED_GLYPH;
    }
    if volume == 0.0 {
        return VOLUME_SILENT_GLYPH;
    }
    if volume < high_threshold {
        return VOLUME_LOW_GLYPH;
    }
    VOLUME_HIGH_GLYPH
}

/// Percentage text shown while the panel is open.
pub fn format_volume_readout(volume: f64) -> String {
    format!("{}", volume.round() as i64)
}

/// Clamp a requested level to the sink range.
pub fn clamp_volume(volume: f64) -> f64 {
    if volume.is_finite() {
        volume.clamp(0.0, 100.0)
    } else {
        0.0
    }
}

/// Volume applet state.
#[derive(Debug, Clone, PartialEq)]
pub struct VolumeAppletState {
    pub reading: VolumeState,
    pub ring_fill: f64,
    pub compensated_disc: bool,
    pub high_threshold: f64,
    pub kind_colours: BTreeMap<String, Paint>,
}

impl Default for VolumeAppletState {
    fn default() -> Self {
        Self {
            reading: VolumeState {
                available: false,
                volume: 0.0,
                muted: false,
                kind: SpeakerKind::Speaker,
            },
            ring_fill: 1.0,
            compensated_disc: true,
            high_threshold: VOLUME_HIGH_THRESHOLD,
            kind_colours: default_volume_by_type(),
        }
    }
}

impl VolumeAppletState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_reading(&mut self, reading: VolumeState) {
        self.reading = reading;
    }

    pub fn glyph(&self) -> &'static str {
        volume_glyph(self.reading.volume, self.reading.muted, self.high_threshold)
    }

    pub fn ring_colour(&self) -> Paint {
        volume_ring_colour(
            self.reading.kind,
            base_volume_ring_colour(),
            &self.kind_colours,
        )
    }

    pub fn readout(&self) -> String {
        format_volume_readout(self.reading.volume)
    }
}

/// Draw one volume icon from its state.
pub fn draw_volume_icon(icon: &AppletIcon<'_>, state: &VolumeAppletState) {
    let diameter = icon.size;
    let (cx, cy) = icon.center;
    let fill = tinshell_draw::clamp01(state.ring_fill);
    if !state.reading.available {
        let alpha = compensated_alpha(DISABLED_DISC.a, BACKDROP_ALPHA, state.compensated_disc);
        icon.canvas
            .fill_circle(cx, cy, diameter / 2.0, DISABLED_DISC.with_alpha(alpha));
        let shadow = SHADOW.with_alpha(0.31);
        let _ = icon.canvas.draw_glyph(
            cx,
            cy,
            VOLUME_SILENT_GLYPH,
            &tinshell_draw::GlyphStyle {
                family: &icon.style.font_family,
                size_px: ICON_SIZE,
                colour: DISABLED_GLYPH,
                weight: TextStyleWeight::Normal,
                shadow: Some((shadow, 1.0)),
            },
        );
        return;
    }
    let disc_alpha = compensated_alpha(DISC_BASE.a, BACKDROP_ALPHA, state.compensated_disc);
    icon.canvas
        .fill_circle(cx, cy, diameter / 2.0, DISC_BASE.with_alpha(disc_alpha));
    let thickness = RING_THICKNESS;
    let radius = (diameter - thickness) / 2.0;
    if state.reading.volume > 0.0 && !state.reading.muted {
        icon.canvas.draw_rings(
            tinshell_draw::Point::new(cx, cy),
            radius,
            thickness,
            &[RingSpec {
                start: 0.0,
                end: state.reading.volume,
                colour: state.ring_colour(),
            }],
            fill,
            tinshell_draw::LineCapStyle::Round,
        );
    }
    if fill > 0.001 {
        let glyph = icon.glyph.unwrap_or(state.glyph());
        let colour = Paint::new(0.9, 0.9, 0.9, fill);
        let shadow = SHADOW.with_alpha(SHADOW.a * fill);
        let _ = icon.canvas.draw_glyph(
            cx,
            cy,
            glyph,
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

pub struct VolumeApplet {
    state: VolumeAppletState,
}

impl VolumeApplet {
    pub fn new() -> Self {
        Self {
            state: VolumeAppletState::new(),
        }
    }

    pub fn with_state(state: VolumeAppletState) -> Self {
        Self { state }
    }

    pub fn state(&self) -> &VolumeAppletState {
        &self.state
    }

    pub fn state_mut(&mut self) -> &mut VolumeAppletState {
        &mut self.state
    }

    pub fn set_state(&mut self, state: VolumeAppletState) {
        self.state = state;
    }

    pub fn draw(&self, icon: &AppletIcon<'_>) {
        draw_volume_icon(icon, &self.state);
    }
}

impl Default for VolumeApplet {
    fn default() -> Self {
        Self::new()
    }
}

impl Applet for VolumeApplet {
    fn key(&self) -> &'static str {
        "volume"
    }

    fn draw_icon(&self, icon: &AppletIcon<'_>) {
        draw_volume_icon(icon, &self.state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_ui::{HeadlessSurface, RenderTarget, UiStyle};

    fn render(applet: &VolumeApplet) -> Vec<u8> {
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
    fn glyph_mapping_follows_mute_zero_and_threshold() {
        assert_eq!(volume_glyph(80.0, true, 50.0), VOLUME_MUTED_GLYPH);
        assert_eq!(volume_glyph(0.0, false, 50.0), VOLUME_SILENT_GLYPH);
        assert_eq!(volume_glyph(49.9, false, 50.0), VOLUME_LOW_GLYPH);
        assert_eq!(volume_glyph(50.0, false, 50.0), VOLUME_HIGH_GLYPH);
        assert_eq!(volume_glyph(100.0, false, 50.0), VOLUME_HIGH_GLYPH);
    }

    #[test]
    fn ring_colour_uses_kind_entry_or_base() {
        let map = default_volume_by_type();
        let base = base_volume_ring_colour();
        assert_eq!(
            volume_ring_colour(SpeakerKind::Bluetooth, base, &map),
            Paint::new(0.54, 0.71, 0.97, 1.0)
        );
        assert_eq!(
            volume_ring_colour(SpeakerKind::Usb, base, &map),
            Paint::new(1.0, 0.62, 0.15, 1.0)
        );
        assert_eq!(
            volume_ring_colour(SpeakerKind::Headset, base, &map),
            Paint::new(0.72, 0.55, 0.95, 1.0)
        );
        let empty = BTreeMap::new();
        assert_eq!(
            volume_ring_colour(SpeakerKind::Bluetooth, base, &empty),
            base
        );
        let speaker = volume_ring_colour(SpeakerKind::Speaker, base, &map);
        assert_eq!(speaker, Paint::new(0.45, 0.78, 0.45, 1.0));
        assert_ne!(
            volume_ring_colour(SpeakerKind::Bluetooth, base, &map),
            speaker,
            "bluetooth keeps the blue ring instead of the wired speaker green"
        );
    }

    #[test]
    fn readout_rounds_and_clamps() {
        assert_eq!(format_volume_readout(49.4), "49");
        assert_eq!(format_volume_readout(49.6), "50");
        assert_eq!(clamp_volume(150.0), 100.0);
        assert_eq!(clamp_volume(-3.0), 0.0);
        assert_eq!(clamp_volume(f64::NAN), 0.0);
        assert!((compensated_alpha(0.45, 0.35, true) - 0.10).abs() < 1e-9);
        assert_eq!(compensated_alpha(0.3, 0.35, true), 0.0);
        assert!((compensated_alpha(0.45, 0.35, false) - 0.45).abs() < 1e-9);
    }

    #[test]
    fn state_reports_unavailable_and_sink_reading() {
        let mut state = VolumeAppletState::new();
        assert!(!state.reading.available);
        assert_eq!(state.readout(), "0");
        state.set_reading(VolumeState {
            available: true,
            volume: 64.4,
            muted: false,
            kind: SpeakerKind::Bluetooth,
        });
        assert_eq!(state.readout(), "64");
        assert_eq!(state.glyph(), VOLUME_HIGH_GLYPH);
        assert_eq!(state.ring_colour(), base_volume_ring_colour());
    }

    #[test]
    fn render_is_deterministic_and_panel_open_changes_readout() {
        let mut applet = VolumeApplet::new();
        let disabled = render(&applet);
        applet.state_mut().set_reading(VolumeState {
            available: true,
            volume: 64.0,
            muted: false,
            kind: SpeakerKind::Usb,
        });
        let closed = render(&applet);
        assert_eq!(closed, render(&applet));
        assert_ne!(disabled, closed);
        applet.state_mut().ring_fill = 0.0;
        let open = render(&applet);
        assert_ne!(closed, open);
    }
}
