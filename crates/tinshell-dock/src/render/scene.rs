//! Render scene inputs for the dock pill and applet entries.
use super::*;

/// Battery icon and panel inputs.
#[derive(Debug, Clone, PartialEq)]
pub struct BatterySample {
    pub value: f64,
    pub text_value: f64,
    pub percentage: f64,
    pub status: String,
    pub ac_online: Option<bool>,
    pub wattage: Option<f64>,
    pub wattage_readout: Option<f64>,
    pub cap: Option<f64>,
    pub counter: Option<String>,
    pub watt_colour: String,
    pub growth: f64,
    pub ring_fill: f64,
    pub level_fade: Vec<(crate::config::ConfigColour, f64)>,
}

/// Workspaces icon and panel inputs.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkspacesSample {
    pub value: f64,
    pub text_value: f64,
    pub workspace: i64,
    pub growth: f64,
    pub ring_fill: f64,
}

/// How a step panel paints its option glyphs while the pill grows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepGlyphReveal {
    /// Reference frames: opacity follows growth under a flat reveal edge.
    V1Reference,
    /// Live panels: glyphs stay opaque and uncover through the rounded pill cap.
    Curved,
}

/// Step applet icon and panel inputs.
#[derive(Debug, Clone, PartialEq)]
pub struct StepSample {
    pub key: String,
    pub steps: Vec<String>,
    pub display: f64,
    pub growth: f64,
    pub ring_fill: f64,
    pub skip_step0: bool,
    pub spin_index: Option<usize>,
    pub spin_angle: f64,
    pub icon: crate::live::StepIcon,
    pub glyph_reveal: StepGlyphReveal,
}

/// Live visual data for one applet entry.
#[derive(Debug, Clone, PartialEq)]
pub enum LiveVisual {
    Battery(BatterySample),
    Workspaces(WorkspacesSample),
    Step(StepSample),
}

/// Fixture value fed into one applet draw for renders and previews.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AppletSample {
    pub percent: Option<f64>,
    pub label: Option<String>,
    pub live: Option<LiveSample>,
    pub visual: Option<LiveVisual>,
}

impl AppletSample {
    pub fn percent(value: f64) -> Self {
        Self {
            percent: Some(value),
            label: None,
            live: None,
            visual: None,
        }
    }

    pub fn label(value: impl Into<String>) -> Self {
        Self {
            percent: None,
            label: Some(value.into()),
            live: None,
            visual: None,
        }
    }

    pub fn live(sample: LiveSample) -> Self {
        Self {
            percent: Some(sample.value),
            label: None,
            live: Some(sample),
            visual: None,
        }
    }

    pub fn visual(visual: LiveVisual) -> Self {
        let percent = match &visual {
            LiveVisual::Battery(sample) => Some(sample.value),
            LiveVisual::Workspaces(sample) => Some(sample.value),
            LiveVisual::Step(_) => None,
        };
        Self {
            percent,
            label: None,
            live: None,
            visual: Some(visual),
        }
    }
}

/// Overflow disc masking applet paint during a crescent reveal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RevealOccluder {
    /// Surface-local row-axis slot of the overflow applet's disc.
    pub slot: f64,
}

/// One entry of a dock render in surface-local row coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct SceneEntry {
    pub name: String,
    pub slot: f64,
    pub hidden: bool,
    pub suppressed: bool,
    pub appear: f64,
    pub panel_open: bool,
    pub panel_oh: f64,
}

/// Complete input for one dock frame.
pub struct DockScene<'a> {
    pub config: &'a DockConfig,
    pub geometry: &'a DockGeometry,
    pub width: f64,
    pub height: f64,
    pub band_len: f64,
    pub entries: Vec<SceneEntry>,
    pub clock: &'a ClockState,
    pub row_active: bool,
    pub revealed: bool,
    pub caret_angle: f64,
    pub samples: &'a BTreeMap<String, AppletSample>,
    pub opacity: f64,
    pub pill_span: Option<(f64, f64)>,
    pub reveal_occluder: Option<RevealOccluder>,
}

impl<'a> DockScene<'a> {
    /// Build a frame from a row state; entry slots become surface-local.
    pub fn from_row(
        config: &'a DockConfig,
        row: &'a DockRow,
        clock: &'a ClockState,
        samples: &'a BTreeMap<String, AppletSample>,
    ) -> Self {
        let icon_size = config.layout.icon_size;
        let mut min = f64::INFINITY;
        let mut max = f64::NEG_INFINITY;
        for entry in row.entries() {
            if entry.hidden {
                continue;
            }
            min = min.min(entry.slot);
            max = max.max(entry.slot + icon_size);
        }
        if let Some((start, end)) = row.hide_show_pill_span() {
            min = min.min(start);
            max = max.max(end);
        }
        let (band_start, band_len) = if min.is_finite() {
            (min, max - min)
        } else {
            (0.0, icon_size)
        };
        Self::from_row_in_band(config, row, clock, samples, band_start, band_len)
    }

    /// Build a frame from a row state against an explicit surface band.
    pub fn from_row_in_band(
        config: &'a DockConfig,
        row: &'a DockRow,
        clock: &'a ClockState,
        samples: &'a BTreeMap<String, AppletSample>,
        band_start: f64,
        band_len: f64,
    ) -> Self {
        let entries: Vec<SceneEntry> = row
            .entries()
            .iter()
            .map(|entry| SceneEntry {
                name: entry.name.clone(),
                slot: entry.slot - band_start,
                hidden: entry.hidden,
                suppressed: entry.suppressed,
                appear: entry.appear,
                panel_open: entry.panel_open,
                panel_oh: entry.panel_oh,
            })
            .collect();
        let band_len = band_len.max(config.layout.icon_size);
        let pill_height = config.layout.pill_height;
        let (width, height) = match row.geometry().grow_axis {
            Axis::Y => (band_len, pill_height),
            Axis::X => (pill_height, band_len),
        };
        let pill_span = row.hide_show_pill_span().map(|(start, end)| {
            let a = (start - band_start).clamp(0.0, band_len);
            let b = (end - band_start).clamp(a, band_len);
            (a, b)
        });
        let reveal_occluder = row.hide_show_occluder_slot().map(|slot| RevealOccluder {
            slot: slot - band_start,
        });
        Self {
            config,
            geometry: row.geometry(),
            width,
            height,
            band_len,
            entries,
            clock,
            row_active: row.is_move_mode() || row.is_revealed(),
            revealed: row.is_revealed(),
            caret_angle: row.overflow_caret_rot(),
            samples,
            opacity: 1.0,
            pill_span,
            reveal_occluder,
        }
    }

    /// Build a frame from explicit local slots and dimensions.
    pub fn manual(
        config: &'a DockConfig,
        geometry: &'a DockGeometry,
        entries: Vec<SceneEntry>,
        clock: &'a ClockState,
        samples: &'a BTreeMap<String, AppletSample>,
    ) -> Self {
        let icon_size = config.layout.icon_size;
        let pill_height = config.layout.pill_height;
        let mut max = 0.0f64;
        for entry in &entries {
            if !entry.hidden {
                max = max.max(entry.slot + icon_size);
            }
        }
        let band_len = if max > 0.0 { max } else { icon_size };
        let (width, height) = match geometry.grow_axis {
            Axis::Y => (band_len, pill_height),
            Axis::X => (pill_height, band_len),
        };
        Self {
            config,
            geometry,
            width,
            height,
            band_len,
            entries,
            clock,
            row_active: false,
            revealed: false,
            caret_angle: crate::layout::overflow_caret_angles(geometry).0,
            samples,
            opacity: 1.0,
            pill_span: None,
            reveal_occluder: None,
        }
    }
}
