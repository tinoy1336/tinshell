//! Contract every dock applet module implements.

use serde_json::Value;
use tinshell_draw::{Canvas, Paint};
use tinshell_ui::UiStyle;

use crate::backend::BackendUpdate;

/// Per-icon drawing context passed to an applet.
pub struct AppletIcon<'a> {
    pub canvas: &'a Canvas<'a>,
    pub style: &'a UiStyle,
    pub center: (f64, f64),
    pub size: f64,
    pub colour: Paint,
    pub glyph: Option<&'a str>,
}

/// One applet icon and its interaction hooks.
pub trait Applet {
    /// Config and manifest key, matching the dock `applets` list.
    fn key(&self) -> &'static str;

    /// Draw the applet icon into the current frame.
    fn draw_icon(&self, icon: &AppletIcon<'_>);

    /// Optional applet click hook. Returning true requests a panel refresh.
    fn handle_click(&mut self, _x: f64, _y: f64) -> bool {
        false
    }

    /// Optional scroll hook over the icon.
    fn handle_scroll(&mut self, _dy: f64) -> bool {
        false
    }

    /// Apply one backend update for a domain member the applet reads.
    fn on_backend_update(&mut self, _update: &BackendUpdate) {}

    /// Advance timer-driven state. The clock is milliseconds since mount.
    fn tick(&mut self, _now_ms: u64) {}
}

/// Context shared by applet modules mounted on a dock or greeter strip.
#[derive(Debug, Clone, Default)]
pub struct AppletContext {
    pub tablet: bool,
    pub touch: bool,
}

impl AppletContext {
    pub fn new() -> Self {
        Self::default()
    }
}

/// Read a dock config number, keeping the fallback when the value is absent
/// or not numeric.
pub(crate) fn number_at(value: Option<&Value>, fallback: f64) -> f64 {
    value.and_then(Value::as_f64).unwrap_or(fallback)
}

/// Read a dock config string, keeping the fallback when the value is absent
/// or not a string.
pub(crate) fn string_at(value: Option<&Value>, fallback: &str) -> String {
    value
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| fallback.to_string())
}

/// Read a dock config paint from `{rgb: [r, g, b], alpha}`, keeping the
/// fallback when the shape does not match.
pub(crate) fn parse_paint(value: Option<&Value>, fallback: Paint) -> Paint {
    let Some(object) = value.and_then(Value::as_object) else {
        return fallback;
    };
    let rgb = object.get("rgb").and_then(Value::as_array);
    let channels = rgb.and_then(|items| {
        if items.len() == 3 {
            Some((items[0].as_f64()?, items[1].as_f64()?, items[2].as_f64()?))
        } else {
            None
        }
    });
    match channels {
        Some((red, green, blue)) => {
            Paint::new(red, green, blue, number_at(object.get("alpha"), fallback.a))
        }
        None => fallback,
    }
}

/// Disc alpha after subtracting the backdrop alpha when the disc draws over
/// the faint backdrop.
pub(crate) fn step_disc_alpha(disc: Paint, backdrop_alpha: f64, disc_over_backdrop: bool) -> f64 {
    if disc_over_backdrop {
        (disc.a - backdrop_alpha).clamp(0.0, 1.0)
    } else {
        disc.a
    }
}

/// Paint for a step applet disc with its effective backdrop alpha applied.
pub(crate) fn step_disc_paint(disc: Paint, backdrop_alpha: f64, disc_over_backdrop: bool) -> Paint {
    disc.with_alpha(step_disc_alpha(disc, backdrop_alpha, disc_over_backdrop))
}

/// Paint for a step applet text shadow at the given alpha.
pub(crate) fn step_shadow_paint(text_shadow: Paint, alpha: f64) -> Paint {
    text_shadow.with_alpha(alpha)
}
/// Step colour at `index`, falling back to the first configured colour.
pub(crate) fn step_colour_at(step_colours: &[Paint; 4], index: usize) -> Paint {
    step_colours.get(index).copied().unwrap_or(step_colours[0])
}
