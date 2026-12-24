//! Fixture scenes for captured dock and applet pixel references.
//!
//! Each scenario builds live dock structures and renders through the
//! production scene and menu paths.

use std::collections::BTreeMap;

use tinshell_ui::UiError;

use crate::clock::{ClockState, DialTime, NotchBand, battery_ring_bands};
use crate::config::{ClockLayout, ClockMode, DockConfig};
use crate::layout::{Axis, DockGeometry, RowAlign, dock_geometry};
use crate::live::{LiveApplet, StepIcon};
use crate::menu::{
    BluetoothMenuView, BtDevice, MenuEdit, ScreengrabField, WifiMenuView, WifiNet,
    bluetooth_menu_model, render_capture_overlay_png, render_menu_png, screengrab_settings_model,
    wifi_menu_model,
};
use crate::panels::value_to_icon_centre_y;
use crate::render::{
    AppletSample, BatterySample, DockScene, LiveVisual, SceneEntry, StepSample, WorkspacesSample,
    render_scene_png,
};

const SCALE: f64 = 2.0;
const APP_ORDER: [&str; 12] = [
    "performance",
    "battery",
    "media",
    "volume",
    "brightness",
    "screengrab",
    "wifi",
    "bluetooth",
    "workspaces",
    "keyboard",
    "lockSession",
    "power",
];

#[derive(Debug, Clone)]
struct State {
    volume: f64,
    muted: bool,
    kind: String,
    volume_available: bool,
    brightness: f64,
    workspace: u32,
    inhibit: bool,
    cpu: f64,
    ram: f64,
    temp: Option<f64>,
    gpu_colour: String,
    percentage: f64,
    status: String,
    wattage: Option<f64>,
    cap: f64,
    counter: Option<String>,
    playback: String,
    player: String,
    progress: f64,
    wifi_icon: String,
    wifi_rate: String,
    bluetooth_icon: String,
    recording: bool,
    blink: f64,
    ring_fill: f64,
}

impl State {
    fn new(_name: &str) -> Self {
        Self {
            volume: 72.0,
            muted: false,
            kind: "speaker".to_string(),
            volume_available: true,
            brightness: 60.0,
            workspace: 3,
            inhibit: false,
            cpu: 35.0,
            ram: 60.0,
            temp: Some(52.0),
            gpu_colour: "none".to_string(),
            percentage: 60.0,
            status: "Discharging".to_string(),
            wattage: Some(8.0),
            cap: 80.0,
            counter: None,
            playback: "Paused".to_string(),
            player: "fixture".to_string(),
            progress: 0.25,
            wifi_icon: String::new(),
            wifi_rate: String::new(),
            bluetooth_icon: String::new(),
            recording: false,
            blink: 0.0,
            ring_fill: 1.0,
        }
    }
}

#[derive(Clone)]
struct EntrySpec {
    name: String,
    slot: f64,
    state: State,
    intro: f64,
    suppressed: bool,
}

fn entry(name: &str, slot: f64, state: State) -> EntrySpec {
    EntrySpec {
        name: name.to_string(),
        slot,
        state,
        intro: 1.0,
        suppressed: false,
    }
}

#[derive(Clone, Copy)]
struct OverflowIconState {
    clock_fade: f64,
    caret_angle: f64,
}

#[derive(Clone, Copy)]
struct PanelSpec<'a> {
    name: &'a str,
    growth: f64,
    overflow_icon: OverflowIconState,
}

impl<'a> PanelSpec<'a> {
    fn settled(name: &'a str) -> Self {
        Self {
            name,
            growth: 1.0,
            overflow_icon: OverflowIconState {
                clock_fade: 0.0,
                caret_angle: 0.0,
            },
        }
    }

    fn animated(name: &'a str, growth: f64) -> Self {
        Self {
            name,
            growth,
            overflow_icon: OverflowIconState {
                clock_fade: 0.0,
                caret_angle: 0.0,
            },
        }
    }

    fn with_overflow_icon(mut self, clock_fade: f64, caret_angle: f64) -> Self {
        self.overflow_icon = OverflowIconState {
            clock_fade,
            caret_angle,
        };
        self
    }
}

#[derive(Clone)]
enum OverflowVisual {
    Clock,
    NotchClock,
    Caret(f64),
    State(ClockState),
    Panel { clock_fade: f64, caret_angle: f64 },
}

fn overflow_clock_state(config: &DockConfig, fade: f64) -> ClockState {
    let bands = battery_ring_bands(
        60.0,
        "Discharging",
        &config.appearance.thresholds,
        &config.appearance.ring_colours,
        Some(80.0),
    );
    let mut state = ClockState::resting(DialTime::fixed(12, 0, 0)).with_notch(60.0, bands);
    state.fade = fade.clamp(0.0, 1.0);
    state
}

fn closed_panel_for(name: &str) -> usize {
    match name {
        "performance" => 2,
        "wifi" | "bluetooth" => 1,
        "overflow" => 2,
        _ => 0,
    }
}

fn step_emojis(config: &DockConfig, name: &str, state: &State) -> Vec<String> {
    let icons = &config.appearance.icons;
    let list: Vec<&str> = match name {
        "performance" => vec![
            &icons.auto_profile,
            &icons.power_saver,
            &icons.balanced,
            &icons.performance_profile,
        ],
        "media" => vec![
            &icons.media_playing,
            &icons.media_open,
            &icons.media_prev,
            &icons.media_next,
        ],
        "wifi" => vec![
            &icons.wifi_off,
            &icons.wifi_on,
            &icons.wifi_reconnect,
            &icons.wifi_open,
        ],
        "bluetooth" => vec![
            &icons.bluetooth_off,
            &icons.bluetooth_on,
            &icons.bluetooth_reconnect,
            &icons.bluetooth_open,
        ],
        "keyboard" => vec![
            &icons.keyboard_hide,
            &icons.keyboard_show,
            &icons.keyboard_show,
            &icons.keyboard_cycle,
        ],
        "lockSession" => vec![
            if state.inhibit {
                &icons.sleep_blocked
            } else {
                &icons.sleep_allowed
            },
            &icons.notifications,
            &icons.lock,
            &icons.logout,
        ],
        "power" => vec![
            &icons.sleep,
            &icons.hibernate,
            &icons.restart,
            &icons.shutdown,
        ],
        "screengrab" => vec![
            &icons.screengrab_still,
            &icons.screengrab_video,
            &icons.screengrab_files,
            &icons.screengrab_settings,
        ],
        "overflow" => vec![
            &icons.overflow_hide_all,
            &icons.overflow_show_all,
            &icons.overflow_auto,
            &icons.overflow_move,
        ],
        _ => Vec::new(),
    };
    list.into_iter().map(str::to_string).collect()
}

fn step_icon(
    config: &DockConfig,
    name: &str,
    state: &State,
    _growth: f64,
    overflow: Option<(OverflowVisual, OverflowIconState)>,
) -> StepIcon {
    match name {
        "performance" => StepIcon::Performance {
            cpu: state.cpu,
            ram: state.ram,
            temp: state.temp,
            gpu_colour: state.gpu_colour.clone(),
        },
        "media" => StepIcon::Media {
            progress: state.progress,
            player: state.player.clone(),
            playing: state.playback == "Playing",
        },
        "wifi" => {
            let (down, up) = match state.wifi_rate.as_str() {
                "down" => (60.0, 10.0),
                "up" => (10.0, 60.0),
                _ => (20.0, 10.0),
            };
            StepIcon::Wifi {
                glyph: state.wifi_icon.clone(),
                down_ring: down,
                up_ring: up,
            }
        }
        "bluetooth" => StepIcon::Bluetooth {
            glyph: state.bluetooth_icon.clone(),
        },
        "screengrab" => StepIcon::Screengrab {
            recording: state.recording,
            blink_ms: state.blink,
            elapsed: "1:05".to_string(),
        },
        "keyboard" => StepIcon::Keyboard,
        "lockSession" => StepIcon::LockSession {
            inhibit: state.inhibit,
        },
        "power" => StepIcon::Power {
            uptime: Some("1h".to_string()),
        },
        "overflow" => {
            let (clock_fade, caret_angle, clock) = match overflow {
                Some((OverflowVisual::Clock, _)) => {
                    (1.0, 0.0, ClockState::resting(DialTime::fixed(12, 0, 0)))
                }
                Some((OverflowVisual::NotchClock, _)) => {
                    (1.0, 0.0, overflow_clock_state(config, 1.0))
                }
                Some((OverflowVisual::Caret(angle), _)) => {
                    (0.0, angle, ClockState::resting(DialTime::fixed(12, 0, 0)))
                }
                Some((OverflowVisual::State(state), _)) => (1.0, 0.0, state),
                Some((
                    OverflowVisual::Panel {
                        clock_fade,
                        caret_angle,
                    },
                    _,
                )) => (clock_fade, caret_angle, overflow_clock_state(config, 1.0)),
                None => {
                    let icon = overflow_icon_or_default();
                    (
                        icon.clock_fade,
                        icon.caret_angle,
                        overflow_clock_state(config, 1.0),
                    )
                }
            };
            StepIcon::Overflow {
                clock_fade,
                caret_angle,
                clock,
                recording_pulse: None,
            }
        }
        _ => StepIcon::None,
    }
}

fn overflow_icon_or_default() -> OverflowIconState {
    OverflowIconState {
        clock_fade: 0.0,
        caret_angle: 0.0,
    }
}

fn sample_for(
    config: &DockConfig,
    geometry: &DockGeometry,
    name: &str,
    state: &State,
    panel_open: bool,
    growth: f64,
    overflow: Option<(OverflowVisual, OverflowIconState)>,
) -> AppletSample {
    let growth = if panel_open { growth } else { 0.0 };
    match name {
        "volume" | "brightness" => {
            let reading = if name == "volume" {
                state.volume
            } else {
                state.brightness
            };
            let live = LiveApplet::new(
                name,
                reading,
                state.muted,
                state.volume_available,
                &state.kind,
                0.0,
                config,
            );
            let oh = crate::live::growth_oh(config, growth);
            let mut sample = live.sample(panel_open, growth, oh, config, geometry);
            if !panel_open {
                sample.ring_fill = state.ring_fill;
                sample.growth = 0.0;
            }
            AppletSample::live(sample)
        }
        "battery" => {
            let growth = growth.clamp(0.0, 1.0);
            let value = (config.layout.icon_size
                + growth * (config.layout.pill_height - config.layout.icon_size))
                .round();
            let ring_fill = if panel_open {
                crate::live::ring_fill_for(config, geometry, value, 80.0)
            } else {
                state.ring_fill
            };
            AppletSample::visual(LiveVisual::Battery(BatterySample {
                value: 80.0,
                text_value: 80.0,
                percentage: state.percentage,
                status: state.status.clone(),
                wattage: state.wattage,
                wattage_readout: state.wattage,
                cap: Some(state.cap),
                counter: state.counter.clone(),
                watt_colour: "none".to_string(),
                growth,
                ring_fill,
                level_fade: Vec::new(),
            }))
        }
        "workspaces" => {
            let value = (state.workspace as f64 - 1.0) * 10.0;
            let growth = growth.clamp(0.0, 1.0);
            let oh = (config.layout.icon_size
                + growth * (config.layout.pill_height - config.layout.icon_size))
                .round();
            let ring_fill = if panel_open {
                crate::live::ring_fill_for(config, geometry, oh, value)
            } else {
                state.ring_fill
            };
            AppletSample::visual(LiveVisual::Workspaces(WorkspacesSample {
                value,
                text_value: value,
                workspace: state.workspace as i64,
                growth,
                ring_fill,
            }))
        }
        other => {
            let step_index = closed_panel_for(other);
            let steps = step_emojis(config, other, state);
            let icon = step_icon(config, other, state, growth, overflow);
            let display = if panel_open { step_index as f64 } else { 0.0 };
            let same_as_step0 = matches!(other, "media" | "lockSession");
            AppletSample::visual(LiveVisual::Step(StepSample {
                key: other.to_string(),
                steps,
                display,
                growth,
                ring_fill: state.ring_fill,
                skip_step0: panel_open
                    && same_as_step0
                    && step_index == 0
                    && geometry.grow_axis == Axis::Y,
                spin_index: None,
                spin_angle: 0.0,
                icon,
                glyph_reveal: crate::render::StepGlyphReveal::V1Reference,
            }))
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_frame(
    config: &DockConfig,
    geometry: &DockGeometry,
    width: f64,
    height: f64,
    band_len: f64,
    entries: &[EntrySpec],
    panel: Option<PanelSpec<'_>>,
    overflow: Option<OverflowVisual>,
) -> Result<Vec<u8>, UiError> {
    let mut samples = BTreeMap::new();
    let mut scene_entries = Vec::new();
    for spec in entries {
        let is_panel = panel.is_some_and(|panel| panel.name == spec.name);
        let growth = if is_panel {
            panel.map(|panel| panel.growth).unwrap_or(0.0)
        } else {
            0.0
        };
        let overflow_for = if spec.name == "overflow" {
            let icon = panel.map(|panel| panel.overflow_icon);
            let visual = if is_panel {
                let icon = icon.unwrap_or(overflow_icon_or_default());
                Some(OverflowVisual::Panel {
                    clock_fade: icon.clock_fade,
                    caret_angle: icon.caret_angle,
                })
            } else {
                overflow.clone()
            };
            visual.map(|visual| (visual, icon.unwrap_or(overflow_icon_or_default())))
        } else {
            None
        };
        let sample = sample_for(
            config,
            geometry,
            &spec.name,
            &spec.state,
            is_panel,
            growth,
            overflow_for,
        );
        samples.insert(spec.name.clone(), sample);
        let panel_oh = if is_panel {
            (config.layout.icon_size
                + growth.clamp(0.0, 1.0) * (config.layout.pill_height - config.layout.icon_size))
                .round()
        } else {
            config.layout.icon_size
        };
        scene_entries.push(SceneEntry {
            name: spec.name.clone(),
            slot: spec.slot,
            hidden: false,
            suppressed: spec.suppressed,
            appear: spec.intro,
            panel_open: is_panel,
            panel_oh,
        });
    }
    let clock = ClockState::resting(DialTime::fixed(12, 0, 0));
    let scene = DockScene {
        config,
        geometry,
        width,
        height,
        band_len,
        entries: scene_entries,
        clock: &clock,
        row_active: false,
        revealed: false,
        caret_angle: 0.0,
        samples: &samples,
        opacity: 1.0,
    };
    render_scene_png(&scene, SCALE)
}

fn auto_hidden(name: &str) -> bool {
    matches!(
        name,
        "battery" | "volume" | "brightness" | "screengrab" | "lockSession" | "power"
    )
}

fn visible_for() -> Vec<&'static str> {
    APP_ORDER
        .iter()
        .copied()
        .filter(|name| !auto_hidden(name))
        .collect()
}

fn hidden_for() -> Vec<&'static str> {
    APP_ORDER
        .iter()
        .copied()
        .filter(|name| auto_hidden(name))
        .collect()
}

fn geometry_reveal_angle(geometry: &DockGeometry) -> f64 {
    crate::layout::overflow_caret_angles(geometry).1
}

fn render_position(
    config: &DockConfig,
    position: &str,
    revealed: bool,
) -> Result<Vec<u8>, UiError> {
    let icon = config.layout.icon_size;
    let pill = config.layout.pill_height;
    let spacing = config.layout.spacing;
    let geometry = dock_geometry(position, &config.layout);
    let visible = visible_for();
    let hidden = hidden_for();
    let count = if revealed { 13.0 } else { 7.0 };
    let band = count * icon + (count - 1.0) * spacing;
    let (width, height) = match geometry.grow_axis {
        Axis::Y => (band, pill),
        Axis::X => (pill, band),
    };
    let band_len = match geometry.grow_axis {
        Axis::Y => width,
        Axis::X => height,
    };
    let mut entries = Vec::new();
    if !revealed {
        let mut names = Vec::new();
        if geometry.row_align == RowAlign::End {
            names.push("overflow");
            names.extend(visible.iter().copied());
        } else {
            names.extend(visible.iter().copied());
            names.push("overflow");
        }
        for (index, name) in names.iter().enumerate() {
            entries.push(entry(
                name,
                index as f64 * (icon + spacing),
                State::new(name),
            ));
        }
        render_frame(
            config,
            &geometry,
            width,
            height,
            band_len,
            &entries,
            None,
            Some(OverflowVisual::NotchClock),
        )
    } else {
        let mut names = Vec::new();
        if geometry.row_align == RowAlign::End {
            names.extend(hidden.iter().rev().copied());
            names.push("overflow");
            names.extend(visible.iter().copied());
        } else {
            names.extend(visible.iter().copied());
            names.push("overflow");
            names.extend(hidden.iter().copied());
        }
        for (index, name) in names.iter().enumerate() {
            entries.push(entry(
                name,
                index as f64 * (icon + spacing),
                State::new(name),
            ));
        }
        if geometry.row_align != RowAlign::End {
            render_frame(
                config,
                &geometry,
                width,
                height,
                band_len,
                &entries,
                Some(PanelSpec::settled("overflow")),
                None,
            )
        } else {
            render_frame(
                config,
                &geometry,
                width,
                height,
                band_len,
                &entries,
                None,
                Some(OverflowVisual::Caret(geometry_reveal_angle(&geometry))),
            )
        }
    }
}

fn render_clock_transient(config: &DockConfig, kind: &str) -> Result<Vec<u8>, UiError> {
    let icon = config.layout.icon_size;
    let pill = config.layout.pill_height;
    let spacing = config.layout.spacing;
    let time = DialTime::fixed(12, 0, 0);
    let state = match kind {
        "volume" => {
            let colours = &config.appearance.ring_colours;
            let colour = colours
                .volume_by_type
                .get("speaker")
                .copied()
                .unwrap_or(colours.volume);
            ClockState::resting(time)
                .with_notch(
                    45.0,
                    vec![NotchBand {
                        start: 0.0,
                        end: 100.0,
                        colour,
                    }],
                )
                .with_readout("45")
        }
        "brightness" => {
            let colour = config.appearance.ring_colours.brightness;
            ClockState::resting(time)
                .with_notch(
                    80.0,
                    vec![NotchBand {
                        start: 0.0,
                        end: 100.0,
                        colour,
                    }],
                )
                .with_readout("80")
        }
        "battery" => {
            let bands = battery_ring_bands(
                65.0,
                "Charging",
                &config.appearance.thresholds,
                &config.appearance.ring_colours,
                Some(80.0),
            );
            ClockState::resting(time)
                .with_notch(65.0, bands)
                .with_readout("65")
        }
        _ => ClockState::resting(time),
    };
    let geometry = dock_geometry("bottom-middle", &config.layout);
    let visible = visible_for();
    let mut names = visible;
    names.push("overflow");
    let count = names.len() as f64;
    let width = count * icon + (count - 1.0) * spacing;
    let entries: Vec<EntrySpec> = names
        .iter()
        .enumerate()
        .map(|(index, name)| entry(name, index as f64 * (icon + spacing), State::new(name)))
        .collect();
    render_frame(
        config,
        &geometry,
        width,
        pill,
        width,
        &entries,
        None,
        Some(OverflowVisual::State(state)),
    )
}

fn render_hide_expanded(config: &DockConfig) -> Result<Vec<u8>, UiError> {
    let icon = config.layout.icon_size;
    let pill = config.layout.pill_height;
    let spacing = config.layout.spacing;
    let geometry = dock_geometry("bottom-middle", &config.layout);
    let mut names: Vec<&str> = vec!["overflow"];
    names.extend(APP_ORDER.iter().copied());
    let count = names.len() as f64;
    let width = count * icon + (count - 1.0) * spacing;
    let entries: Vec<EntrySpec> = names
        .iter()
        .enumerate()
        .map(|(index, name)| entry(name, index as f64 * (icon + spacing), State::new(name)))
        .collect();
    render_frame(
        config,
        &geometry,
        width,
        pill,
        width,
        &entries,
        None,
        Some(OverflowVisual::Caret(geometry_reveal_angle(&geometry))),
    )
}

fn render_move_collapsed(config: &DockConfig) -> Result<Vec<u8>, UiError> {
    let icon = config.layout.icon_size;
    let pill = config.layout.pill_height;
    let geometry = dock_geometry("left-middle", &config.layout);
    let entries = vec![entry("overflow", 0.0, State::new("overflow"))];
    let angle = crate::layout::overflow_caret_angles(&geometry).0;
    render_frame(
        config,
        &geometry,
        pill,
        icon,
        icon,
        &entries,
        None,
        Some(OverflowVisual::Caret(angle)),
    )
}

fn render_move_snapped(config: &DockConfig) -> Result<Vec<u8>, UiError> {
    let icon = config.layout.icon_size;
    let pill = config.layout.pill_height;
    let spacing = config.layout.spacing;
    let geometry = dock_geometry("left-middle", &config.layout);
    let mut names = visible_for();
    names.push("overflow");
    let count = names.len() as f64;
    let height = count * icon + (count - 1.0) * spacing;
    let entries: Vec<EntrySpec> = names
        .iter()
        .enumerate()
        .map(|(index, name)| entry(name, index as f64 * (icon + spacing), State::new(name)))
        .collect();
    let angle = crate::layout::overflow_caret_angles(&geometry).0;
    render_frame(
        config,
        &geometry,
        pill,
        height,
        height,
        &entries,
        None,
        Some(OverflowVisual::Caret(angle)),
    )
}

fn render_show_expanded(config: &DockConfig) -> Result<Vec<u8>, UiError> {
    let icon = config.layout.icon_size;
    let pill = config.layout.pill_height;
    let spacing = config.layout.spacing;
    let geometry = dock_geometry("bottom-middle", &config.layout);
    let mut names: Vec<&str> = APP_ORDER.to_vec();
    names.push("overflow");
    let count = names.len() as f64;
    let width = count * icon + (count - 1.0) * spacing;
    let entries: Vec<EntrySpec> = names
        .iter()
        .enumerate()
        .map(|(index, name)| entry(name, index as f64 * (icon + spacing), State::new(name)))
        .collect();
    render_frame(
        config,
        &geometry,
        width,
        pill,
        width,
        &entries,
        None,
        Some(OverflowVisual::Clock),
    )
}

fn render_dock_pill_default(config: &DockConfig) -> Result<Vec<u8>, UiError> {
    let icon = config.layout.icon_size;
    let pill = config.layout.pill_height;
    let spacing = config.layout.spacing;
    let geometry = dock_geometry("bottom-middle", &config.layout);
    let mut samples = BTreeMap::new();
    samples.insert("volume".to_string(), AppletSample::percent(72.0));
    samples.insert("brightness".to_string(), AppletSample::percent(60.0));
    samples.insert("workspaces".to_string(), AppletSample::label("3"));
    let clock = ClockState::resting(DialTime::fixed(12, 0, 0));
    let entries = vec![
        SceneEntry {
            name: "volume".into(),
            slot: 0.0,
            hidden: false,
            suppressed: false,
            appear: 1.0,
            panel_open: false,
            panel_oh: icon,
        },
        SceneEntry {
            name: "brightness".into(),
            slot: icon + spacing,
            hidden: false,
            suppressed: false,
            appear: 1.0,
            panel_open: false,
            panel_oh: icon,
        },
        SceneEntry {
            name: "workspaces".into(),
            slot: 2.0 * (icon + spacing),
            hidden: false,
            suppressed: false,
            appear: 1.0,
            panel_open: false,
            panel_oh: icon,
        },
    ];
    let scene = DockScene::manual(config, &geometry, entries, &clock, &samples);
    let _ = pill;
    render_scene_png(&scene, SCALE)
}

fn ease_out_cubic(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

fn ease_quad_in_out(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        2.0 * t * t
    } else {
        -1.0 + (4.0 - 2.0 * t) * t
    }
}

fn ease_cubic_in(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * t
}

fn parse_phase_ms(rest: &str) -> f64 {
    rest.rsplit_once("-t")
        .and_then(|(_, tail)| tail.strip_suffix("ms"))
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or(0.0)
}

fn render_dock_panel(config: &DockConfig, rest: &str) -> Result<Vec<u8>, UiError> {
    let icon = config.layout.icon_size;
    let pill = config.layout.pill_height;
    let geometry = dock_geometry("bottom-middle", &config.layout);
    let phase = parse_phase_ms(rest);
    let pill_anim = config.timing.pill_anim;
    let growth = if rest.starts_with("open-") {
        (phase / pill_anim).clamp(0.0, 1.0)
    } else if phase >= pill_anim {
        0.0
    } else {
        1.0 - ease_cubic_in(phase / pill_anim)
    };
    let entries = vec![entry("volume", 0.0, State::new("volume"))];
    if rest.starts_with("close-") && phase >= pill_anim {
        return render_frame(config, &geometry, icon, pill, icon, &entries, None, None);
    }
    render_frame(
        config,
        &geometry,
        icon,
        pill,
        icon,
        &entries,
        Some(PanelSpec::animated("volume", growth)),
        None,
    )
}

fn render_overflow_reveal(config: &DockConfig, rest: &str) -> Result<Vec<u8>, UiError> {
    let icon = config.layout.icon_size;
    let pill = config.layout.pill_height;
    let spacing = config.layout.spacing;
    let phase = parse_phase_ms(rest);
    let t = (phase / config.timing.pill_anim).clamp(0.0, 1.0);
    let geometry = dock_geometry("bottom-middle", &config.layout);
    let step = icon + spacing;
    let width = 13.0 * icon + 12.0 * spacing;
    let overflow_slot = 6.0 * step;
    let visible = [
        "performance",
        "media",
        "wifi",
        "bluetooth",
        "workspaces",
        "keyboard",
    ];
    let hidden = [
        "battery",
        "volume",
        "brightness",
        "screengrab",
        "lockSession",
        "power",
    ];
    let mut entries: Vec<EntrySpec> = visible
        .iter()
        .enumerate()
        .map(|(index, name)| entry(name, index as f64 * step, State::new(name)))
        .collect();
    entries.push(entry("overflow", overflow_slot, State::new("overflow")));
    let spread = ease_out_cubic(t);
    let intro = ease_cubic_in(t);
    for (index, name) in hidden.iter().enumerate() {
        let target = overflow_slot + step * (index as f64 + 1.0);
        let slot = overflow_slot + (target - overflow_slot) * spread;
        let mut e = entry(name, slot, State::new(name));
        e.intro = intro;
        entries.push(e);
    }
    let max_end = entries.iter().map(|e| e.slot + icon).fold(icon, f64::max);
    let (resting, reveal_angle) = crate::layout::overflow_caret_angles(&geometry);
    let caret_angle = resting + (reveal_angle - resting) * spread;
    let clock_fade = 1.0 - ease_quad_in_out(t);
    render_frame(
        config,
        &geometry,
        width,
        pill,
        max_end.min(width),
        &entries,
        Some(PanelSpec::animated("overflow", t).with_overflow_icon(clock_fade, caret_angle)),
        None,
    )
}

fn render_overflow_collapse(config: &DockConfig, id: &str) -> Result<Vec<u8>, UiError> {
    let icon = config.layout.icon_size;
    let pill = config.layout.pill_height;
    let spacing = config.layout.spacing;
    let phase = parse_phase_ms(id);
    let slide_ms = config.timing.appear_out_anim.max(config.timing.pill_anim);
    let t = (phase / slide_ms).clamp(0.0, 1.0);
    let geometry = dock_geometry("bottom-middle", &config.layout);
    let step = icon + spacing;
    let width = 13.0 * icon + 12.0 * spacing;
    let overflow_slot = 6.0 * step;
    let hide_mode = id.starts_with("dock-overflow-hide-");
    let ease = ease_out_cubic(t);
    let intro = 1.0 - ease;
    let (resting, reveal_angle) = crate::layout::overflow_caret_angles(&geometry);
    let caret_t = (phase / config.timing.appear_anim).clamp(0.0, 1.0);
    let caret_angle = reveal_angle + (resting - reveal_angle) * ease_cubic_in(caret_t);
    let mut entries: Vec<EntrySpec> = Vec::new();
    if hide_mode {
        for (index, name) in APP_ORDER.iter().enumerate() {
            let to = step * (index as f64 + 1.0);
            let slot = to * (1.0 - ease);
            let mut e = entry(name, slot, State::new(name));
            e.intro = intro;
            e.suppressed = true;
            entries.push(e);
        }
        entries.push(entry("overflow", 0.0, State::new("overflow")));
    } else {
        let visible = [
            "performance",
            "media",
            "wifi",
            "bluetooth",
            "workspaces",
            "keyboard",
        ];
        entries.extend(
            visible
                .iter()
                .enumerate()
                .map(|(index, name)| entry(name, index as f64 * step, State::new(name))),
        );
        let hidden = [
            "battery",
            "volume",
            "brightness",
            "screengrab",
            "lockSession",
            "power",
        ];
        for (index, name) in hidden.iter().enumerate() {
            let from = overflow_slot + step * (index as f64 + 1.0);
            let slot = from + (overflow_slot - from) * ease;
            let mut e = entry(name, slot, State::new(name));
            e.intro = intro;
            e.suppressed = true;
            entries.push(e);
        }
        entries.push(entry("overflow", overflow_slot, State::new("overflow")));
    }
    let max_end = entries.iter().map(|e| e.slot + icon).fold(icon, f64::max);
    render_frame(
        config,
        &geometry,
        width,
        pill,
        max_end.min(width),
        &entries,
        None,
        Some(OverflowVisual::Caret(caret_angle)),
    )
}

fn render_applet_scenario(config: &DockConfig, rest: &str) -> Result<Vec<u8>, UiError> {
    let icon = config.layout.icon_size;
    let pill = config.layout.pill_height;
    let geometry = dock_geometry("bottom-middle", &config.layout);
    if let Some(name) = rest.strip_suffix("-panel-opening") {
        let entries = vec![entry(name, 0.0, State::new(name))];
        let growth = 150.0 / config.timing.pill_anim;
        return render_frame(
            config,
            &geometry,
            icon,
            pill,
            icon,
            &entries,
            Some(PanelSpec::animated(name, growth)),
            None,
        );
    }
    if let Some(name) = rest.strip_suffix("-panel-closing") {
        let entries = vec![entry(name, 0.0, State::new(name))];
        let growth = 1.0 - ease_cubic_in(150.0 / config.timing.pill_anim);
        return render_frame(
            config,
            &geometry,
            icon,
            pill,
            icon,
            &entries,
            Some(PanelSpec::animated(name, growth)),
            None,
        );
    }
    let (name, panel_open, state) = parse_applet(rest);
    let entries = vec![entry(&name, 0.0, state)];
    if panel_open {
        render_frame(
            config,
            &geometry,
            icon,
            pill,
            icon,
            &entries,
            Some(PanelSpec::settled(&name)),
            None,
        )
    } else {
        render_frame(config, &geometry, icon, pill, icon, &entries, None, None)
    }
}

fn parse_applet(rest: &str) -> (String, bool, State) {
    let names = [
        "performance",
        "battery",
        "media",
        "volume",
        "brightness",
        "screengrab",
        "wifi",
        "bluetooth",
        "workspaces",
        "keyboard",
        "lockSession",
        "power",
    ];
    for name in names {
        if let Some(suffix) = rest.strip_prefix(name) {
            if suffix == "-resting" {
                return (name.to_string(), false, State::new(name));
            }
            if suffix == "-panel-open" {
                return (name.to_string(), true, State::new(name));
            }
            if suffix == "-hover" || suffix == "-pressed" {
                return (name.to_string(), true, State::new(name));
            }
            if name == "performance" {
                let mut state = State::new(name);
                match suffix {
                    "-cpu-0" => state.cpu = 20.0,
                    "-cpu-1" => state.cpu = 60.0,
                    "-cpu-2" => state.cpu = 92.0,
                    "-ram-3" => state.ram = 61.0,
                    "-temperature-4" => {
                        state.temp = Some(55.0);
                        state.gpu_colour = "green".to_string();
                    }
                    "-temperature-5" => {
                        state.temp = None;
                        state.gpu_colour = "none".to_string();
                    }
                    "-readout-10" => {
                        state.temp = Some(67.0);
                        state.gpu_colour = "yellow".to_string();
                    }
                    "-profile-6" | "-profile-7" | "-profile-8" | "-profile-9" => {}
                    _ => return (name.to_string(), false, State::new(name)),
                }
                if suffix.starts_with("-cpu-")
                    || suffix.starts_with("-ram-")
                    || suffix.starts_with("-temperature-")
                    || suffix.starts_with("-readout-")
                    || suffix.starts_with("-profile-")
                {
                    return (name.to_string(), false, state);
                }
            }
            if name == "battery"
                && let Some(index) = suffix.strip_prefix("-variant-")
            {
                let mut state = State::new(name);
                match index {
                    "0" => {
                        state.percentage = 42.0;
                        state.status = "Charging".to_string();
                        state.wattage = Some(45.0);
                    }
                    "1" => {}
                    "2" => {
                        state.percentage = 25.0;
                        state.wattage = Some(7.0);
                    }
                    "3" => {
                        state.percentage = 10.0;
                        state.wattage = Some(6.0);
                    }
                    "4" => {
                        state.percentage = 80.0;
                        state.status = "Full".to_string();
                        state.wattage = Some(0.0);
                    }
                    "5" => {
                        state.percentage = 90.0;
                        state.status = "Charging".to_string();
                        state.wattage = Some(30.0);
                        state.cap = 80.0;
                    }
                    "7" => {
                        state.percentage = 50.0;
                        state.wattage = None;
                    }
                    "8" => {
                        state.percentage = 50.0;
                        state.status = "Discharging".to_string();
                        state.wattage = Some(9.0);
                        state.ring_fill = 0.0;
                    }
                    _ => return (name.to_string(), false, State::new(name)),
                }
                return (name.to_string(), false, state);
            }
            if name == "media"
                && let Some(index) = suffix.strip_prefix("-variant-")
            {
                let mut state = State::new(name);
                let mut panel_open = false;
                match index {
                    "0" => {
                        state.playback = "Stopped".to_string();
                        state.progress = 0.0;
                    }
                    "1" => {
                        state.playback = "Playing".to_string();
                        state.player = "chromium".to_string();
                        state.progress = 0.25;
                    }
                    "2" => {
                        state.playback = "Playing".to_string();
                        state.player = "mpv".to_string();
                        state.progress = 0.72;
                    }
                    "3" => {
                        state.playback = "Paused".to_string();
                        state.player = "chromium".to_string();
                        state.progress = 0.5;
                    }
                    "4" => {
                        state.playback = "Playing".to_string();
                        state.progress = 0.0;
                    }
                    "5" => {
                        state.playback = "Playing".to_string();
                        state.progress = 1.0;
                    }
                    "8" => panel_open = true,
                    _ => return (name.to_string(), false, State::new(name)),
                }
                return (name.to_string(), panel_open, state);
            }
            if name == "wifi" && suffix.starts_with("-wifi") {
                let mut state = State::new(name);
                let trimmed = suffix.trim_start_matches('-');
                let icon = trimmed
                    .rsplit_once('-')
                    .map(|(icon, _)| icon)
                    .unwrap_or(trimmed);
                state.wifi_icon = icon.to_string();
                state.wifi_rate = match trimmed {
                    "wifiConnectedWeak-5" => "down".to_string(),
                    "wifiConnectedFair-6" => "up".to_string(),
                    _ => String::new(),
                };
                return (name.to_string(), false, state);
            }
            if name == "bluetooth" && suffix.starts_with("-bluetooth") {
                let mut state = State::new(name);
                let trimmed = suffix.trim_start_matches('-');
                let icon = trimmed
                    .rsplit_once('-')
                    .map(|(icon, _)| icon)
                    .unwrap_or(trimmed);
                state.bluetooth_icon = icon.to_string();
                return (name.to_string(), false, state);
            }
            if name == "keyboard" {
                match suffix {
                    "-off-0" | "-on-1" => {
                        return (name.to_string(), false, State::new(name));
                    }
                    "-hover-4" => return (name.to_string(), true, State::new(name)),
                    _ => {}
                }
            }
            if name == "lockSession" {
                match suffix {
                    "-resting-0" => {
                        return (name.to_string(), false, State::new(name));
                    }
                    "-hover-1" | "-pressed-2" => {
                        return (name.to_string(), true, State::new(name));
                    }
                    _ => {}
                }
            }
            if name == "power" {
                match suffix {
                    "-resting-0" => {
                        return (name.to_string(), false, State::new(name));
                    }
                    "-hover-1" | "-menu-open-4" => {
                        return (name.to_string(), true, State::new(name));
                    }
                    _ => {}
                }
            }
            if name == "screengrab" {
                if suffix == "-hover-1" {
                    return (name.to_string(), true, State::new(name));
                }
                if suffix == "-idle-0" {
                    return (name.to_string(), false, State::new(name));
                }
                if let Some(index) = suffix.strip_prefix("-recording-") {
                    let mut state = State::new(name);
                    state.recording = true;
                    state.blink = match index {
                        "5" => 0.0,
                        "6" => 600.0,
                        "7" => 1200.0,
                        _ => 0.0,
                    };
                    return (name.to_string(), false, state);
                }
            }
            if name == "volume"
                && let Some(index) = suffix.strip_prefix("-variant-")
            {
                let mut state = State::new(name);
                match index {
                    "9" => state.volume_available = false,
                    "0" => state.volume = 0.0,
                    "1" => state.volume = 25.0,
                    "2" => state.volume = 72.0,
                    "3" => {
                        state.volume = 80.0;
                        state.muted = true;
                    }
                    "4" => {
                        state.volume = 30.0;
                        state.kind = "headset".to_string();
                    }
                    "5" => {
                        state.volume = 45.0;
                        state.kind = "bluetooth".to_string();
                    }
                    "6" => {
                        state.volume = 55.0;
                        state.kind = "usb".to_string();
                    }
                    "7" => {
                        state.volume = 50.0;
                        state.ring_fill = 0.0;
                    }
                    "8" => {
                        state.volume = 64.0;
                        state.ring_fill = 0.0;
                    }
                    _ => {}
                }
                return (name.to_string(), false, state);
            }
            if name == "brightness"
                && let Some(index) = suffix.strip_prefix("-variant-")
            {
                let mut state = State::new(name);
                state.brightness = match index {
                    "0" => 0.0,
                    "1" => 25.0,
                    "2" => 60.0,
                    "3" => 100.0,
                    "4" => {
                        state.ring_fill = 0.0;
                        50.0
                    }
                    "5" => {
                        state.ring_fill = 0.0;
                        80.0
                    }
                    _ => 60.0,
                };
                return (name.to_string(), false, state);
            }
            if name == "workspaces" {
                if suffix == "-variant-11" {
                    return (name.to_string(), false, State::new(name));
                }
                if let Some(pair) = suffix.strip_prefix('-')
                    && let Some((ws, _prev)) = pair.split_once('-')
                    && let Ok(ws) = ws.parse::<u32>()
                {
                    let mut state = State::new(name);
                    state.workspace = ws.clamp(1, 11);
                    return (name.to_string(), false, state);
                }
            }
        }
    }
    (rest.to_string(), false, State::new("performance"))
}

fn render_menu_scenario(id: &str) -> Option<Result<Vec<u8>, UiError>> {
    let config = DockConfig::default();
    match id {
        "dock-menu-screengrab-capture-open" => Some(render_capture_overlay_png(&config)),
        "dock-menu-fade-f0-t0ms" => Some(render_menu_fade(&config, 0.0)),
        "dock-menu-fade-f5-t90ms" => Some(render_menu_fade(&config, 90.0)),
        "dock-menu-fade-f11-t180ms" => Some(render_menu_fade(&config, 180.0)),
        "dock-menu-screengrab-settings-open" => Some(render_menu_png(
            &config,
            &screengrab_settings_model(&config, None, Some(&focused_dir_edit(&config))).rows,
            0.0,
            None,
        )),
        "dock-menu-screengrab-settings-row-hover" => Some(render_menu_png(
            &config,
            &screengrab_settings_model(&config, Some(0), Some(&focused_dir_edit(&config))).rows,
            0.0,
            None,
        )),
        _ if id.starts_with("dock-menu-wifi-") => {
            let view = fixture_wifi_view(id);
            let hovered = id.ends_with("row-hover").then_some(0);
            let model = wifi_menu_model(&config, &view, hovered);
            Some(render_menu_png(&config, &model.rows, 0.0, None))
        }
        _ if id.starts_with("dock-menu-bluetooth-") => {
            let view = fixture_bluetooth_view(id);
            let hovered = id.ends_with("row-hover").then_some(0);
            let mut config = config.clone();
            if id == "dock-menu-bluetooth-scanning" {
                config.appearance.icons.menu_spinner.clear();
            }
            let model = bluetooth_menu_model(&config, &view, hovered);
            Some(render_menu_png(&config, &model.rows, 0.0, None))
        }
        _ => None,
    }
}

fn render_menu_fade(config: &DockConfig, phase_ms: f64) -> Result<Vec<u8>, UiError> {
    let view = fixture_wifi_view("dock-menu-wifi-open");
    let model = wifi_menu_model(config, &view, None);
    render_menu_png(config, &model.rows, 0.0, Some(phase_ms))
}

fn focused_dir_edit(config: &DockConfig) -> MenuEdit {
    let mut edit = MenuEdit::new(ScreengrabField::Dir, &config.screengrab.dir);
    edit.buffer.select_all();
    edit
}

fn fixture_wifi_view(id: &str) -> WifiMenuView {
    let state = id.strip_prefix("dock-menu-wifi-").unwrap_or_default();
    match state {
        "scanning" => WifiMenuView {
            enabled: true,
            scanned: false,
            ..WifiMenuView::default()
        },
        "empty" => WifiMenuView {
            enabled: true,
            scanned: true,
            ..WifiMenuView::default()
        },
        "connected" => WifiMenuView {
            enabled: true,
            connected: true,
            networks: vec![WifiNet {
                ssid: "FixtureNet".into(),
                signal: 80,
                security: String::new(),
                in_use: true,
            }],
            saved: vec!["FixtureNet".into()],
            scanned: true,
            ..WifiMenuView::default()
        },
        "password-entry" => WifiMenuView {
            enabled: true,
            connected: false,
            networks: vec![WifiNet {
                ssid: "OfficeNet".into(),
                signal: 55,
                security: "wpa".into(),
                in_use: false,
            }],
            password_for: Some("OfficeNet".into()),
            scanned: true,
            ..WifiMenuView::default()
        },
        _ => WifiMenuView {
            enabled: true,
            connected: true,
            networks: vec![
                WifiNet {
                    ssid: "FixtureNet".into(),
                    signal: 80,
                    security: String::new(),
                    in_use: true,
                },
                WifiNet {
                    ssid: "OfficeNet".into(),
                    signal: 55,
                    security: "wpa".into(),
                    in_use: false,
                },
                WifiNet {
                    ssid: "GuestNet".into(),
                    signal: 30,
                    security: String::new(),
                    in_use: false,
                },
            ],
            saved: vec!["FixtureNet".into(), "OfficeNet".into()],
            scanned: true,
            ..WifiMenuView::default()
        },
    }
}

fn fixture_bluetooth_view(id: &str) -> BluetoothMenuView {
    let state = id.strip_prefix("dock-menu-bluetooth-").unwrap_or_default();
    let device = |path: &str, name: &str, icon: &str, connected: bool, paired: bool| BtDevice {
        path: path.into(),
        name: name.into(),
        icon: icon.into(),
        connected,
        paired,
        trusted: paired || connected,
    };
    match state {
        "off" => BluetoothMenuView {
            enabled: false,
            ..BluetoothMenuView::default()
        },
        "scanning" => BluetoothMenuView {
            enabled: true,
            discovering: true,
            ..BluetoothMenuView::default()
        },
        "connected" => BluetoothMenuView {
            enabled: true,
            devices: vec![
                device(
                    "/dev/headset",
                    "Fixture Headset",
                    "audio-headset",
                    true,
                    true,
                ),
                device(
                    "/dev/speaker",
                    "Fixture Speaker",
                    "audio-speakers",
                    false,
                    true,
                ),
            ],
            ..BluetoothMenuView::default()
        },
        "row-hover" => BluetoothMenuView {
            enabled: true,
            devices: vec![
                device(
                    "/dev/keyboard",
                    "Fixture Keyboard",
                    "input-keyboard",
                    true,
                    true,
                ),
                device("/dev/phone", "Fixture Phone", "phone", false, false),
            ],
            ..BluetoothMenuView::default()
        },
        _ => BluetoothMenuView {
            enabled: true,
            devices: vec![
                device(
                    "/dev/keyboard",
                    "Fixture Keyboard",
                    "input-keyboard",
                    true,
                    true,
                ),
                device("/dev/phone", "Fixture Phone", "phone", false, false),
            ],
            ..BluetoothMenuView::default()
        },
    }
}

/// Render one captured dock scenario through production drawing.
pub fn render_scenario(id: &str) -> Option<Result<Vec<u8>, UiError>> {
    if id.starts_with("dock-menu-") {
        return render_menu_scenario(id);
    }
    let config = DockConfig::default();
    if id == "dock-pill-default" {
        return Some(render_dock_pill_default(&config));
    }
    if id == "dock-clock-analogue-stacked" {
        let mut config = config.clone();
        config.appearance.clock.mode = ClockMode::Analogue;
        return Some(render_position(&config, "bottom-middle", false));
    }
    if id == "dock-clock-clean-stacked" {
        let mut config = config.clone();
        config.appearance.clock.mode = ClockMode::Clean;
        return Some(render_position(&config, "bottom-middle", false));
    }
    if id == "dock-clock-digital-one-line" {
        let mut config = config.clone();
        config.appearance.clock.digital_layout = ClockLayout::OneLine;
        return Some(render_position(&config, "bottom-middle", false));
    }
    if id == "dock-clock-digital-stacked" || id == "dock-clock-overflow-auto" {
        return Some(render_position(&config, "bottom-middle", false));
    }
    if id == "dock-clock-overflow-show" {
        return Some(render_show_expanded(&config));
    }
    if let Some(kind) = id.strip_prefix("dock-clock-transient-") {
        return Some(render_clock_transient(&config, kind));
    }
    if id == "dock-clock-overflow-hide" {
        let icon = config.layout.icon_size;
        let pill = config.layout.pill_height;
        let geometry = dock_geometry("bottom-middle", &config.layout);
        let entries = vec![entry("overflow", 0.0, State::new("overflow"))];
        return Some(render_frame(
            &config,
            &geometry,
            icon,
            pill,
            icon,
            &entries,
            None,
            Some(OverflowVisual::NotchClock),
        ));
    }
    if let Some(rest) = id.strip_prefix("dock-panel-") {
        return Some(render_dock_panel(&config, rest));
    }
    if let Some(rest) = id.strip_prefix("dock-overflow-reveal-") {
        return Some(render_overflow_reveal(&config, rest));
    }
    if id.starts_with("dock-overflow-auto-collapsed-")
        || id.starts_with("dock-overflow-hide-collapsed-")
    {
        return Some(render_overflow_collapse(&config, id));
    }
    if let Some(rest) = id.strip_prefix("applet-") {
        return Some(render_applet_scenario(&config, rest));
    }
    match id {
        "dock-overflow-auto-expanded" | "dock-pill-bottom-middle-overflow-revealed" => {
            return Some(render_position(&config, "bottom-middle", true));
        }
        "dock-overflow-show-expanded" => return Some(render_show_expanded(&config)),
        "dock-overflow-hide-expanded" => return Some(render_hide_expanded(&config)),
        "dock-move-idle" | "dock-move-handle-collapsed" => {
            return Some(render_move_collapsed(&config));
        }
        "dock-move-snapped-resting" => return Some(render_move_snapped(&config)),
        _ => {}
    }
    if let Some(rest) = id.strip_prefix("dock-pill-") {
        if let Some(position) = rest.strip_suffix("-closed") {
            return Some(render_position(&config, position, false));
        }
        if let Some(position) = rest.strip_suffix("-overflow-revealed") {
            return Some(render_position(&config, position, true));
        }
    }
    None
}

/// Draw a sample using a production step position helper for a captured fixture render.
pub fn step_position(
    config: &DockConfig,
    geometry: &DockGeometry,
    value: f64,
    count: usize,
) -> f64 {
    value_to_icon_centre_y(
        config,
        geometry,
        value,
        0.0,
        count.saturating_sub(1).max(1) as f64,
    )
}

const SCENARIOS: [&str; 232] = [
    "dock-pill-default",
    "applet-battery-hover",
    "applet-battery-panel-closing",
    "applet-battery-panel-open",
    "applet-battery-panel-opening",
    "applet-battery-pressed",
    "applet-battery-resting",
    "applet-battery-variant-0",
    "applet-battery-variant-1",
    "applet-battery-variant-2",
    "applet-battery-variant-3",
    "applet-battery-variant-4",
    "applet-battery-variant-5",
    "applet-battery-variant-7",
    "applet-battery-variant-8",
    "applet-bluetooth-bluetoothConnected-2",
    "applet-bluetooth-bluetoothDisabled-0",
    "applet-bluetooth-bluetoothIdle-1",
    "applet-bluetooth-hover",
    "applet-bluetooth-panel-closing",
    "applet-bluetooth-panel-open",
    "applet-bluetooth-panel-opening",
    "applet-bluetooth-pressed",
    "applet-bluetooth-resting",
    "applet-brightness-hover",
    "applet-brightness-panel-closing",
    "applet-brightness-panel-open",
    "applet-brightness-panel-opening",
    "applet-brightness-pressed",
    "applet-brightness-resting",
    "applet-brightness-variant-0",
    "applet-brightness-variant-1",
    "applet-brightness-variant-2",
    "applet-brightness-variant-3",
    "applet-brightness-variant-4",
    "applet-brightness-variant-5",
    "applet-keyboard-hover",
    "applet-keyboard-hover-4",
    "applet-keyboard-off-0",
    "applet-keyboard-on-1",
    "applet-keyboard-panel-closing",
    "applet-keyboard-panel-open",
    "applet-keyboard-panel-opening",
    "applet-keyboard-pressed",
    "applet-keyboard-resting",
    "applet-lockSession-hover",
    "applet-lockSession-hover-1",
    "applet-lockSession-panel-closing",
    "applet-lockSession-panel-open",
    "applet-lockSession-panel-opening",
    "applet-lockSession-pressed",
    "applet-lockSession-pressed-2",
    "applet-lockSession-resting",
    "applet-lockSession-resting-0",
    "applet-media-hover",
    "applet-media-panel-closing",
    "applet-media-panel-open",
    "applet-media-panel-opening",
    "applet-media-pressed",
    "applet-media-resting",
    "applet-media-variant-0",
    "applet-media-variant-1",
    "applet-media-variant-2",
    "applet-media-variant-3",
    "applet-media-variant-4",
    "applet-media-variant-5",
    "applet-media-variant-8",
    "applet-performance-cpu-0",
    "applet-performance-cpu-1",
    "applet-performance-cpu-2",
    "applet-performance-hover",
    "applet-performance-panel-closing",
    "applet-performance-panel-open",
    "applet-performance-panel-opening",
    "applet-performance-pressed",
    "applet-performance-profile-6",
    "applet-performance-profile-7",
    "applet-performance-profile-8",
    "applet-performance-profile-9",
    "applet-performance-ram-3",
    "applet-performance-readout-10",
    "applet-performance-resting",
    "applet-performance-temperature-4",
    "applet-performance-temperature-5",
    "applet-power-hover",
    "applet-power-hover-1",
    "applet-power-menu-open-4",
    "applet-power-panel-closing",
    "applet-power-panel-open",
    "applet-power-panel-opening",
    "applet-power-pressed",
    "applet-power-resting",
    "applet-power-resting-0",
    "applet-screengrab-hover",
    "applet-screengrab-hover-1",
    "applet-screengrab-idle-0",
    "applet-screengrab-panel-closing",
    "applet-screengrab-panel-open",
    "applet-screengrab-panel-opening",
    "applet-screengrab-pressed",
    "applet-screengrab-recording-5",
    "applet-screengrab-recording-6",
    "applet-screengrab-recording-7",
    "applet-screengrab-resting",
    "applet-volume-hover",
    "applet-volume-panel-closing",
    "applet-volume-panel-open",
    "applet-volume-panel-opening",
    "applet-volume-pressed",
    "applet-volume-resting",
    "applet-volume-variant-0",
    "applet-volume-variant-1",
    "applet-volume-variant-2",
    "applet-volume-variant-3",
    "applet-volume-variant-4",
    "applet-volume-variant-5",
    "applet-volume-variant-6",
    "applet-volume-variant-7",
    "applet-volume-variant-8",
    "applet-volume-variant-9",
    "applet-wifi-hover",
    "applet-wifi-panel-closing",
    "applet-wifi-panel-open",
    "applet-wifi-panel-opening",
    "applet-wifi-pressed",
    "applet-wifi-resting",
    "applet-wifi-wifiConnectedFair-6",
    "applet-wifi-wifiConnectedGood-7",
    "applet-wifi-wifiConnectedStrong-8",
    "applet-wifi-wifiConnectedWeak-5",
    "applet-wifi-wifiDisabled-0",
    "applet-wifi-wifiNoInternetFair-10",
    "applet-wifi-wifiNoInternetGood-11",
    "applet-wifi-wifiNoInternetStrong-12",
    "applet-wifi-wifiNoInternetWeak-9",
    "applet-wifi-wifiScanningFair-2",
    "applet-wifi-wifiScanningGood-3",
    "applet-wifi-wifiScanningStrong-4",
    "applet-wifi-wifiScanningWeak-1",
    "applet-workspaces-1-0",
    "applet-workspaces-10-9",
    "applet-workspaces-11-10",
    "applet-workspaces-2-1",
    "applet-workspaces-3-2",
    "applet-workspaces-4-3",
    "applet-workspaces-5-4",
    "applet-workspaces-6-5",
    "applet-workspaces-7-6",
    "applet-workspaces-8-7",
    "applet-workspaces-9-8",
    "applet-workspaces-hover",
    "applet-workspaces-panel-closing",
    "applet-workspaces-panel-open",
    "applet-workspaces-panel-opening",
    "applet-workspaces-pressed",
    "applet-workspaces-resting",
    "applet-workspaces-variant-11",
    "dock-clock-analogue-stacked",
    "dock-clock-clean-stacked",
    "dock-clock-digital-one-line",
    "dock-clock-digital-stacked",
    "dock-clock-overflow-auto",
    "dock-clock-overflow-hide",
    "dock-clock-overflow-show",
    "dock-clock-transient-battery",
    "dock-clock-transient-brightness",
    "dock-clock-transient-volume",
    "dock-move-handle-collapsed",
    "dock-move-idle",
    "dock-move-snapped-resting",
    "dock-overflow-auto-collapsed-t0ms",
    "dock-overflow-auto-collapsed-t150ms",
    "dock-overflow-auto-collapsed-t300ms",
    "dock-overflow-auto-expanded",
    "dock-overflow-hide-collapsed-t0ms",
    "dock-overflow-hide-collapsed-t150ms",
    "dock-overflow-hide-collapsed-t300ms",
    "dock-overflow-hide-expanded",
    "dock-overflow-reveal-f0-t0ms",
    "dock-overflow-reveal-f12-t200ms",
    "dock-overflow-reveal-f18-t300ms",
    "dock-overflow-reveal-f6-t100ms",
    "dock-overflow-show-expanded",
    "dock-panel-close-f0-t0ms",
    "dock-panel-close-f18-t300ms",
    "dock-panel-close-f9-t150ms",
    "dock-panel-open-f0-t0ms",
    "dock-panel-open-f14-t225ms",
    "dock-panel-open-f18-t300ms",
    "dock-panel-open-f4-t75ms",
    "dock-panel-open-f9-t150ms",
    "dock-pill-bottom-left-closed",
    "dock-pill-bottom-left-overflow-revealed",
    "dock-pill-bottom-middle-closed",
    "dock-pill-bottom-middle-overflow-revealed",
    "dock-pill-bottom-right-closed",
    "dock-pill-bottom-right-overflow-revealed",
    "dock-pill-left-bottom-closed",
    "dock-pill-left-bottom-overflow-revealed",
    "dock-pill-left-middle-closed",
    "dock-pill-left-middle-overflow-revealed",
    "dock-pill-left-top-closed",
    "dock-pill-left-top-overflow-revealed",
    "dock-pill-right-bottom-closed",
    "dock-pill-right-bottom-overflow-revealed",
    "dock-pill-right-middle-closed",
    "dock-pill-right-middle-overflow-revealed",
    "dock-pill-right-top-closed",
    "dock-pill-right-top-overflow-revealed",
    "dock-pill-top-left-closed",
    "dock-pill-top-left-overflow-revealed",
    "dock-pill-top-middle-closed",
    "dock-pill-top-middle-overflow-revealed",
    "dock-pill-top-right-closed",
    "dock-pill-top-right-overflow-revealed",
    "dock-menu-bluetooth-connected",
    "dock-menu-bluetooth-off",
    "dock-menu-bluetooth-open",
    "dock-menu-bluetooth-row-hover",
    "dock-menu-bluetooth-scanning",
    "dock-menu-fade-f0-t0ms",
    "dock-menu-fade-f5-t90ms",
    "dock-menu-fade-f11-t180ms",
    "dock-menu-screengrab-capture-open",
    "dock-menu-screengrab-settings-open",
    "dock-menu-screengrab-settings-row-hover",
    "dock-menu-wifi-connected",
    "dock-menu-wifi-empty",
    "dock-menu-wifi-open",
    "dock-menu-wifi-password-entry",
    "dock-menu-wifi-row-hover",
    "dock-menu-wifi-scanning",
];

/// Every captured dock and applet scenario rendered here.
pub fn captured_scenarios() -> &'static [&'static str] {
    &SCENARIOS
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn decode(bytes: &[u8]) -> (i32, i32, Vec<u8>) {
        let surface = cairo::ImageSurface::create_from_png(&mut Cursor::new(bytes)).unwrap();
        let width = surface.width();
        let height = surface.height();
        let stride = surface.stride();
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        surface
            .with_data(|data| {
                for y in 0..height {
                    let row = (y * stride) as usize;
                    rgba.extend_from_slice(&data[row..row + (width * 4) as usize]);
                }
            })
            .unwrap();
        (width, height, rgba)
    }

    fn compare(id: &str, actual: &[u8]) {
        let expected = std::fs::read(format!(
            "{}/../../harness/expected/v1/{id}.png",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap_or_else(|_| panic!("missing expected {id}"));
        let (ew, eh, ep) = decode(&expected);
        let (aw, ah, ap) = decode(actual);
        assert_eq!((aw, ah), (ew, eh), "{id}: dimensions");
        let differing = ep
            .chunks_exact(4)
            .zip(ap.chunks_exact(4))
            .filter(|(left, right)| left != right)
            .count();
        assert_eq!(differing, 0, "{id}: differing pixels");
    }

    #[test]
    fn production_dock_fixtures_match_v1_pixels() {
        for id in SCENARIOS {
            let bytes = render_scenario(id).unwrap().unwrap();
            compare(id, &bytes);
        }
    }
}
