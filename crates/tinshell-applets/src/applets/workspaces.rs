//! Workspaces dock applet module.
//!
//! Continuous slider from workspace 1 to 11 in 10% steps. The icon shows the
//! active workspace number, or the workspace under the cursor while dragging.
//! The workspace dispatch happens once on release.

use serde_json::Value;
use tinshell_draw::{Canvas, Paint, TextStyleWeight};

use crate::applet::{Applet, AppletIcon};
use crate::backend::BackendUpdate;
use crate::domains::workspaces::event_workspace_id;

pub const MAX_WS: i64 = 11;
pub const STEP: f64 = 10.0;
pub const DEFAULT_POLL_MS: u64 = 30_000;

/// Workspace 1 starts at 0 and workspace 11 at 100.
pub fn value_from_ws(ws: i64) -> f64 {
    (ws - 1) as f64 * STEP
}

/// Nearest workspace for a continuous slider value, clamped to 1..=11.
pub fn ws_from_value(value: f64) -> i64 {
    let rounded = (value / STEP).round();
    (1.0 + rounded).clamp(1.0, MAX_WS as f64) as i64
}

/// Text shown on the icon: the step-quantized value when present, else the raw
/// slider value.
pub fn displayed_workspace(value: f64, text_value: Option<f64>) -> i64 {
    ws_from_value(text_value.unwrap_or(value))
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorkspacesConfig {
    pub layout_icon_size: f64,
    pub font_family: String,
    pub font_label_size: f64,
    pub disc: Paint,
    pub backdrop_alpha: f64,
    pub disc_over_backdrop: bool,
    pub glyph_colour: Paint,
    pub text_shadow: Paint,
    pub text_shadow_offset: f64,
    pub workspace_poll_ms: u64,
}

impl Default for WorkspacesConfig {
    fn default() -> Self {
        Self {
            layout_icon_size: 34.0,
            font_family: "JetBrainsMono Nerd Font".into(),
            font_label_size: 11.0,
            disc: Paint::new(0.04, 0.05, 0.07, 0.45),
            backdrop_alpha: 0.35,
            disc_over_backdrop: true,
            glyph_colour: Paint::new(0.94, 0.94, 0.94, 0.92),
            text_shadow: Paint::new(0.0, 0.0, 0.0, 0.44),
            text_shadow_offset: 1.0,
            workspace_poll_ms: DEFAULT_POLL_MS,
        }
    }
}

fn number_at(value: Option<&Value>, fallback: f64) -> f64 {
    value.and_then(Value::as_f64).unwrap_or(fallback)
}

fn string_at(value: Option<&Value>, fallback: &str) -> String {
    value
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| fallback.to_string())
}

fn parse_paint(value: Option<&Value>, fallback: Paint) -> Paint {
    let Some(object) = value.and_then(Value::as_object) else {
        return fallback;
    };
    let items = object.get("rgb").and_then(Value::as_array);
    let channels = items.and_then(|items| {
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

impl WorkspacesConfig {
    pub fn from_dock_config(root: &Value) -> Self {
        let defaults = Self::default();
        let layout = root.get("layout");
        let fonts = root.get("fonts");
        let timing = root.get("timing");
        let appearance = root.get("appearance");
        Self {
            layout_icon_size: number_at(
                layout.and_then(|value| value.get("iconSize")),
                defaults.layout_icon_size,
            ),
            font_family: string_at(
                fonts.and_then(|value| value.get("family")),
                &defaults.font_family,
            ),
            font_label_size: number_at(
                fonts.and_then(|value| value.get("labelSize")),
                defaults.font_label_size,
            ),
            disc: parse_paint(
                appearance.and_then(|value| value.get("disc")),
                defaults.disc,
            ),
            backdrop_alpha: number_at(
                appearance
                    .and_then(|value| value.get("backdrop"))
                    .and_then(|value| value.get("alpha")),
                defaults.backdrop_alpha,
            ),
            disc_over_backdrop: true,
            glyph_colour: parse_paint(
                appearance.and_then(|value| value.get("glyphColour")),
                defaults.glyph_colour,
            ),
            text_shadow: parse_paint(
                appearance.and_then(|value| value.get("textShadow")),
                defaults.text_shadow,
            ),
            text_shadow_offset: number_at(
                appearance
                    .and_then(|value| value.get("textShadow"))
                    .and_then(|value| value.get("offset")),
                defaults.text_shadow_offset,
            ),
            workspace_poll_ms: number_at(
                timing.and_then(|value| value.get("workspacePoll")),
                defaults.workspace_poll_ms as f64,
            )
            .max(0.0) as u64,
        }
    }

    /// Poll cadence with the old 200 ms floor.
    pub fn poll_interval_ms(&self) -> u64 {
        self.workspace_poll_ms.max(200)
    }

    fn effective_disc_alpha(&self) -> f64 {
        if self.disc_over_backdrop {
            (self.disc.a - self.backdrop_alpha).clamp(0.0, 1.0)
        } else {
            self.disc.a
        }
    }

    fn disc_paint(&self) -> Paint {
        self.disc.with_alpha(self.effective_disc_alpha())
    }

    fn shadow_paint(&self) -> Paint {
        self.text_shadow.with_alpha(self.text_shadow.a)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceEventEffect {
    pub applied: Option<i64>,
    pub fetch_needed: bool,
}

pub struct WorkspacesApplet {
    config: WorkspacesConfig,
    active: i64,
    pub tablet_active: bool,
    pub poll_running: bool,
}

impl WorkspacesApplet {
    pub fn new() -> Self {
        Self::with_config(WorkspacesConfig::default())
    }

    pub fn with_config(config: WorkspacesConfig) -> Self {
        Self {
            config,
            active: 0,
            tablet_active: false,
            poll_running: false,
        }
    }

    pub fn config(&self) -> &WorkspacesConfig {
        &self.config
    }

    pub fn active(&self) -> i64 {
        self.active
    }

    /// Apply one polled active workspace. Returns true when it changed.
    pub fn apply_active(&mut self, id: i64) -> bool {
        if id == self.active {
            return false;
        }
        self.active = id;
        true
    }

    /// Slider value of the active workspace, seeded at workspace 1.
    pub fn value(&self) -> f64 {
        value_from_ws(self.active.max(1))
    }

    pub fn initial_value(&self) -> f64 {
        self.value()
    }

    /// Workspace dispatched when the drag releases.
    pub fn commit_workspace(&self, value: f64) -> i64 {
        ws_from_value(value)
    }

    /// Tablet deactivation hides the applet and parks the safety poll.
    pub fn set_tablet_active(&mut self, tablet: bool) {
        self.tablet_active = tablet;
        self.poll_running = tablet;
    }

    pub fn deactivated(&self) -> bool {
        !self.tablet_active
    }

    /// Apply one socket2 event line. Hidden applets ignore events; a line with
    /// no numeric id requests a fetch instead.
    pub fn apply_event_line(&mut self, line: &str, hidden: bool) -> WorkspaceEventEffect {
        let mut effect = WorkspaceEventEffect {
            applied: None,
            fetch_needed: false,
        };
        if hidden {
            return effect;
        }
        match event_workspace_id(line) {
            Some(Some(id)) => {
                let changed = self.apply_active(id);
                effect.applied = changed.then_some(id);
            }
            Some(None) => effect.fetch_needed = true,
            None => {}
        }
        effect
    }

    /// Draw the icon. `skip_disc` leaves the disc unpainted for the panel's
    /// foreground pass.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_at(
        &self,
        canvas: &Canvas,
        cx: f64,
        cy: f64,
        size: f64,
        value: f64,
        text_value: Option<f64>,
        skip_disc: bool,
    ) {
        if !skip_disc {
            canvas.fill_circle(cx, cy, size / 2.0, self.config.disc_paint());
        }
        let number = displayed_workspace(value, text_value);
        let glyph = self.config.glyph_colour;
        let shadow = (self.config.shadow_paint(), self.config.text_shadow_offset);
        let _ = canvas.draw_glyph(
            cx,
            cy,
            &number.to_string(),
            &self.config.font_family,
            self.config.font_label_size,
            glyph,
            TextStyleWeight::Normal,
            Some(shadow),
        );
    }
}

impl Default for WorkspacesApplet {
    fn default() -> Self {
        Self::new()
    }
}

impl Applet for WorkspacesApplet {
    fn key(&self) -> &'static str {
        "workspaces"
    }

    fn draw_icon(&self, icon: &AppletIcon<'_>) {
        self.draw_at(
            icon.canvas,
            icon.center.0,
            icon.center.1,
            icon.size,
            self.value(),
            None,
            false,
        );
    }

    fn on_backend_update(&mut self, update: &BackendUpdate) {
        if update.domain == "workspaces" {
            if update.member == "fetchWorkspaceState" {
                let active = update
                    .value
                    .get("event")
                    .and_then(Value::as_array)
                    .and_then(|items| items.first())
                    .and_then(|item| item.get("active"))
                    .or_else(|| update.value.get("active"))
                    .and_then(Value::as_i64);
                if let Some(active) = active {
                    self.apply_active(active);
                }
            } else if update.member == "onWorkspaceEvents" {
                let id = update
                    .value
                    .get("event")
                    .and_then(Value::as_array)
                    .and_then(|items| items.first())
                    .and_then(Value::as_i64)
                    .or_else(|| update.value.as_i64());
                if let Some(id) = id {
                    self.apply_active(id);
                }
            }
        } else if update.domain == "tablet"
            && update.member == "onTabletChange"
            && let Some(tablet) = parse_event_bool(&update.value)
        {
            self.set_tablet_active(tablet);
        }
    }
}

fn parse_event_bool(value: &Value) -> Option<bool> {
    value.as_bool().or_else(|| {
        value
            .get("event")
            .and_then(Value::as_array)
            .and_then(|items| items.first())
            .and_then(Value::as_bool)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_ui::headless::{HeadlessSurface, RenderTarget};

    #[test]
    fn workspace_value_and_step_mapping_bound_to_one_through_eleven() {
        assert_eq!(value_from_ws(1), 0.0);
        assert_eq!(value_from_ws(11), 100.0);
        assert_eq!(ws_from_value(0.0), 1);
        assert_eq!(ws_from_value(4.9), 1);
        assert_eq!(ws_from_value(5.0), 2);
        assert_eq!(ws_from_value(25.0), 4);
        assert_eq!(ws_from_value(100.0), 11);
        assert_eq!(ws_from_value(250.0), 11);
        assert_eq!(ws_from_value(-30.0), 1);
        assert_eq!(displayed_workspace(35.0, Some(40.0)), 5);
        assert_eq!(displayed_workspace(35.0, None), 5);
    }

    #[test]
    fn default_config_and_parsing_follow_dock_defaults() {
        let config = WorkspacesConfig::default();
        assert_eq!(config.layout_icon_size, 34.0);
        assert_eq!(config.font_label_size, 11.0);
        assert_eq!(config.workspace_poll_ms, 30_000);
        assert_eq!(config.poll_interval_ms(), 30_000);
        assert!((config.effective_disc_alpha() - 0.1).abs() < 1e-12);

        let root = serde_json::json!({
            "layout": {"iconSize": 40},
            "fonts": {"family": "Mono", "labelSize": 13},
            "appearance": {"glyphColour": {"rgb": [1, 0, 0], "alpha": 0.5}, "disc": {"rgb": [0.2, 0.2, 0.2], "alpha": 0.6}, "backdrop": {"alpha": 0.1}},
            "timing": {"workspacePoll": 50}
        });
        let parsed = WorkspacesConfig::from_dock_config(&root);
        assert_eq!(parsed.layout_icon_size, 40.0);
        assert_eq!(parsed.font_family, "Mono");
        assert_eq!(parsed.font_label_size, 13.0);
        assert_eq!(parsed.glyph_colour, Paint::new(1.0, 0.0, 0.0, 0.5));
        assert_eq!(parsed.disc, Paint::new(0.2, 0.2, 0.2, 0.6));
        assert_eq!(parsed.poll_interval_ms(), 200);
        let fast = serde_json::json!({"timing": {"workspacePoll": 1234}});
        assert_eq!(
            WorkspacesConfig::from_dock_config(&fast).poll_interval_ms(),
            1234
        );
    }

    #[test]
    fn active_workspace_transitions_seed_and_deduplicate() {
        let mut applet = WorkspacesApplet::new();
        assert_eq!(applet.active(), 0);
        assert_eq!(applet.value(), 0.0);
        assert!(applet.apply_active(3));
        assert!(!applet.apply_active(3));
        assert_eq!(applet.value(), 20.0);
        assert!(applet.apply_active(11));
        assert_eq!(applet.value(), 100.0);
        assert!(applet.apply_active(0));
        // Active 0 degrades to workspace 1.
        assert_eq!(applet.value(), 0.0);
    }

    #[test]
    fn commit_maps_slider_release_to_workspace() {
        let applet = WorkspacesApplet::new();
        for (value, expected) in [(0.0, 1), (10.0, 2), (55.0, 7), (100.0, 11), (140.0, 11)] {
            assert_eq!(applet.commit_workspace(value), expected);
        }
    }

    #[test]
    fn tablet_deactivation_hides_and_parks_poll() {
        let mut applet = WorkspacesApplet::new();
        assert!(applet.deactivated());
        assert!(!applet.poll_running);
        applet.set_tablet_active(true);
        assert!(!applet.deactivated());
        assert!(applet.poll_running);
        applet.set_tablet_active(false);
        assert!(applet.deactivated());
        assert!(!applet.poll_running);
    }

    #[test]
    fn event_lines_apply_ids_or_request_fetch_and_ignore_when_hidden() {
        let mut applet = WorkspacesApplet::new();
        let applied = applet.apply_event_line("workspace>>4", false);
        assert_eq!(applied.applied, Some(4));
        assert!(!applied.fetch_needed);
        assert_eq!(applet.active(), 4);
        let same = applet.apply_event_line("workspace>>4", false);
        assert_eq!(same.applied, None);
        let fetch = applet.apply_event_line("workspace>>special", false);
        assert!(fetch.fetch_needed);
        let ignored = applet.apply_event_line("workspace>>9", true);
        assert_eq!(ignored.applied, None);
        assert!(!ignored.fetch_needed);
        assert_eq!(applet.active(), 4);
        let unrelated = applet.apply_event_line("activewindow>>kitty", false);
        assert_eq!(unrelated.applied, None);
        assert!(!unrelated.fetch_needed);
    }

    #[test]
    fn draw_number_is_deterministic_and_tracks_active_or_hover_workspace() {
        let mut applet = WorkspacesApplet::new();
        let target = RenderTarget::new(34.0, 34.0, 2.0);
        let png = |applet: &WorkspacesApplet, value: f64, skip_disc: bool| {
            HeadlessSurface::render_png(target, |canvas| {
                applet.draw_at(canvas, 17.0, 17.0, 34.0, value, None, skip_disc);
            })
            .unwrap()
        };
        applet.apply_active(3);
        let three = png(&applet, applet.value(), false);
        assert_eq!(three, png(&applet, applet.value(), false));
        assert_ne!(three, png(&applet, value_from_ws(4), false));
        assert_ne!(three, png(&applet, applet.value(), true));
        // Hover during drag: integer workspaces decide the glyph.
        assert_eq!(
            png(&applet, 55.0, false),
            png(&applet, value_from_ws(7) - 5.0, false)
        );
    }

    #[test]
    fn backend_updates_drive_workspace_and_tablet_state() {
        let mut applet = WorkspacesApplet::new();
        applet.on_backend_update(&BackendUpdate::new(
            "workspaces",
            "fetchWorkspaceState",
            serde_json::json!({"event": [{"active": 6}]}),
        ));
        assert_eq!(applet.active(), 6);
        applet.on_backend_update(&BackendUpdate::new(
            "workspaces",
            "onWorkspaceEvents",
            serde_json::json!({"event": [8]}),
        ));
        assert_eq!(applet.active(), 8);
        applet.on_backend_update(&BackendUpdate::new(
            "tablet",
            "onTabletChange",
            serde_json::json!({"event": [true]}),
        ));
        assert!(!applet.deactivated());
        assert!(applet.poll_running);
    }
}
