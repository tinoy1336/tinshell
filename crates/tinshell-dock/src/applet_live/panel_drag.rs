//! Shared panel drag state transitions for the dock host and applet engine.

use super::*;
use crate::config::{APPLET_BATTERY, APPLET_BRIGHTNESS, APPLET_VOLUME, APPLET_WORKSPACES};
use crate::input::PanelOrigin;
use crate::layout::DockGeometry;
use crate::live::LiveState;
use crate::panels::{icon_centre_y_to_value, value_to_icon_centre_y};

/// Backend write requested when a drag or click settles.
pub(crate) enum DragCommit {
    Live { key: String, value: f64 },
    Value { key: String, value: f64 },
}

/// State changes produced by finishing a panel drag.
pub(crate) struct DragFinish {
    pub commits: Vec<DragCommit>,
    pub step_target: Option<(String, usize)>,
}

/// Mutable live state shared by panel drag transitions.
pub(crate) struct DragState<'a> {
    pub live: &'a mut LiveState,
    pub models: &'a mut LiveModels,
    pub live_commits: &'a mut LiveCommitQueue,
}

/// Apply a volume or brightness commit to the live applet state.
pub(crate) fn apply_live_commit_state(live: &mut LiveState, key: &str, value: f64) {
    let value = value.clamp(0.0, 100.0);
    if !value.is_finite() {
        return;
    }
    match key {
        APPLET_VOLUME => {
            if let Some(applet) = live.applet_mut(APPLET_VOLUME) {
                applet.reading = value;
                if value > 0.0 {
                    applet.muted = false;
                }
            }
        }
        APPLET_BRIGHTNESS => {
            if let Some(applet) = live.applet_mut(APPLET_BRIGHTNESS) {
                applet.reading = value;
            }
        }
        _ => {}
    }
}

fn step_drag_anchor(
    name: &str,
    geometry: &DockGeometry,
    config: &DockConfig,
    models: &LiveModels,
) -> (f64, f64, f64) {
    let count = models.step_emojis(name, config).len().max(2);
    let display = models
        .step_live(name)
        .map(|step| step.display)
        .unwrap_or(0.0);
    (
        display,
        crate::applet_live::step_coord_for_value(config, geometry, display, count),
        display,
    )
}

fn drag_anchor(
    name: &str,
    geometry: &DockGeometry,
    config: &DockConfig,
    live: &LiveState,
    models: &LiveModels,
) -> (f64, f64, f64) {
    match name {
        APPLET_VOLUME | APPLET_BRIGHTNESS => {
            let applet = live.applet(name);
            let target = applet.map(|applet| applet.target).unwrap_or(0.0);
            let display = applet.map(|applet| applet.display).unwrap_or(0.0);
            (
                target,
                value_to_icon_centre_y(config, geometry, target, 0.0, 100.0),
                display,
            )
        }
        APPLET_BATTERY => {
            let slider = &models.battery.slider;
            (
                slider.target,
                value_to_icon_centre_y(config, geometry, slider.target, 0.0, 100.0),
                slider.display,
            )
        }
        other => step_drag_anchor(other, geometry, config, models),
    }
}

fn build_pointer(
    name: &str,
    coord: f64,
    anchor: (f64, f64, f64),
    origin: PanelOrigin,
    from_touch: bool,
    live: &LiveState,
) -> PanelPointer {
    let start_muted = if name == APPLET_VOLUME {
        live.applet(APPLET_VOLUME)
            .is_some_and(|applet| applet.muted)
    } else {
        false
    };
    let (anchor_value, anchor_centre, start_display) = anchor;
    PanelPointer {
        name: name.to_string(),
        press_coord: coord,
        anchor_value,
        anchor_centre,
        start_display,
        start_muted,
        dragging: false,
        from_touch,
        origin,
    }
}

pub(crate) fn begin_panel_drag_state(
    name: &str,
    coord: f64,
    geometry: &DockGeometry,
    config: &DockConfig,
    origin: PanelOrigin,
    from_touch: bool,
    state: &mut DragState<'_>,
) {
    let anchor = drag_anchor(name, geometry, config, state.live, state.models);
    let pointer = build_pointer(name, coord, anchor, origin, from_touch, state.live);
    if matches!(name, APPLET_VOLUME | APPLET_BRIGHTNESS)
        && let Some(applet) = state.live.applet_mut(name)
    {
        applet.begin_drag();
    }
    state.models.pointer_drag = Some(pointer);
}

pub(crate) fn begin_workspace_panel_drag_state(
    name: &str,
    coord: f64,
    geometry: &DockGeometry,
    config: &DockConfig,
    origin: PanelOrigin,
    from_touch: bool,
    state: &mut DragState<'_>,
) {
    let slider = &state.models.workspaces.slider;
    let anchor = (
        slider.target,
        value_to_icon_centre_y(config, geometry, slider.target, 0.0, 100.0),
        slider.display,
    );
    let pointer = build_pointer(name, coord, anchor, origin, from_touch, state.live);
    state.models.pointer_drag = Some(pointer);
}

pub(crate) fn update_panel_drag_state(
    coord: f64,
    geometry: &DockGeometry,
    config: &DockConfig,
    state: &mut DragState<'_>,
    now_ms: u64,
) -> bool {
    let Some(drag) = state.models.pointer_drag.clone() else {
        return false;
    };
    let off = coord - drag.press_coord;
    if !drag.dragging && off.abs() <= config.appearance.thresholds.drag_dead_zone.max(0.0) {
        return false;
    }
    if let Some(pointer) = state.models.pointer_drag.as_mut() {
        pointer.dragging = true;
    }
    let range = (config.layout.pill_height - config.layout.icon_size).max(1.0) / 100.0;
    match drag.name.as_str() {
        APPLET_VOLUME | APPLET_BRIGHTNESS => {
            let raw =
                (drag.anchor_value + geometry.grow_dir as f64 * off / range).clamp(0.0, 100.0);
            let target = raw.round().clamp(0.0, 100.0);
            if let Some(applet) = state.live.applet_mut(&drag.name) {
                applet.display = raw;
                applet.target = target;
            }
            apply_live_commit_state(state.live, &drag.name, target);
            state.live_commits.schedule(&drag.name, target, now_ms);
        }
        APPLET_BATTERY => {
            let raw = drag.anchor_value + geometry.grow_dir as f64 * off / range;
            state.models.battery.slider.drag_to(raw);
        }
        other => {
            let count = state.models.step_emojis(other, config).len().max(2);
            let display = crate::applet_live::step_value_from_coord(
                config,
                geometry,
                drag.anchor_centre + off,
                count,
            );
            if let Some(step) = state.models.step_live_mut(other) {
                step.drag_to(display.clamp(0.0, (count - 1) as f64));
            }
        }
    }
    true
}

pub(crate) fn update_workspace_panel_drag_state(
    coord: f64,
    geometry: &DockGeometry,
    config: &DockConfig,
    models: &mut LiveModels,
) -> bool {
    let Some(drag) = models.pointer_drag.clone() else {
        return false;
    };
    let off = coord - drag.press_coord;
    if !drag.dragging && off.abs() <= config.appearance.thresholds.drag_dead_zone.max(0.0) {
        return false;
    }
    if let Some(pointer) = models.pointer_drag.as_mut() {
        pointer.dragging = true;
    }
    let range = (config.layout.pill_height - config.layout.icon_size).max(1.0) / 100.0;
    let raw = drag.anchor_value + geometry.grow_dir as f64 * off / range;
    models.workspaces.slider.drag_to(raw);
    true
}

pub(crate) fn finish_panel_drag_state(
    drag: &PanelPointer,
    coord: f64,
    geometry: &DockGeometry,
    config: &DockConfig,
    now: f64,
    state: &mut DragState<'_>,
) -> DragFinish {
    let mut commits = Vec::new();
    let mut step_target = None;
    match drag.name.as_str() {
        APPLET_VOLUME | APPLET_BRIGHTNESS => {
            let value = if drag.dragging {
                state
                    .live
                    .applet(&drag.name)
                    .map(|applet| applet.target)
                    .unwrap_or(drag.start_display)
            } else {
                icon_centre_y_to_value(config, geometry, coord, 0.0, 100.0)
                    .round()
                    .clamp(0.0, 100.0)
            };
            let opening = state.live.panel_opening(&drag.name);
            if let Some(applet) = state.live.applet_mut(&drag.name) {
                applet.end_drag();
                if drag.dragging {
                    applet.target = value;
                    applet.start_settle(now, config, opening);
                } else {
                    applet.display = value;
                    applet.target = value;
                    applet.start_settle(now, config, false);
                }
            }
            if let Some(commit_value) =
                state
                    .live_commits
                    .take_final(&drag.name, value, now.max(0.0) as u64)
            {
                commits.push(DragCommit::Live {
                    key: drag.name.clone(),
                    value: commit_value,
                });
            }
        }
        APPLET_BATTERY => {
            let opening = state.live.panel_opening(APPLET_BATTERY);
            let slider = &mut state.models.battery.slider;
            if drag.dragging {
                slider.start_settle(now, config, opening);
            } else {
                let value = icon_centre_y_to_value(config, geometry, coord, 0.0, 100.0);
                slider.click_value(value);
            }
            commits.push(DragCommit::Value {
                key: APPLET_BATTERY.to_string(),
                value: slider.target,
            });
        }
        other => {
            let count = state.models.step_emojis(other, config).len().max(2);
            let target = if drag.dragging {
                state
                    .models
                    .step_live(other)
                    .map(|step| step.display)
                    .unwrap_or(0.0)
            } else {
                crate::applet_live::step_value_from_coord(config, geometry, coord, count)
            }
            .round()
            .clamp(0.0, (count - 1) as f64) as usize;
            if let Some(step) = state.models.step_live_mut(other) {
                step.start_snap(target, now, config.timing.step_snap.max(0.0));
            }
            step_target = Some((other.to_string(), target));
        }
    }
    DragFinish {
        commits,
        step_target,
    }
}

pub(crate) fn finish_workspace_panel_drag_state(
    drag: &PanelPointer,
    coord: f64,
    geometry: &DockGeometry,
    config: &DockConfig,
    now: f64,
    live: &LiveState,
    models: &mut LiveModels,
) -> f64 {
    let opening = live.panel_opening(APPLET_WORKSPACES);
    let slider = &mut models.workspaces.slider;
    if drag.dragging {
        slider.start_settle(now, config, opening);
    } else {
        let value = icon_centre_y_to_value(config, geometry, coord, 0.0, 100.0);
        slider.click_value(value);
    }
    slider.target
}

pub(crate) fn cancel_panel_drag_state(drag: &PanelPointer, state: &mut DragState<'_>) {
    match drag.name.as_str() {
        APPLET_VOLUME | APPLET_BRIGHTNESS => {
            state.live_commits.cancel(&drag.name);
            if let Some(applet) = state.live.applet_mut(&drag.name) {
                applet.end_drag();
                applet.display = drag.start_display;
                applet.target = drag.anchor_value;
                applet.reading = drag.anchor_value;
                if drag.name == APPLET_VOLUME {
                    applet.muted = drag.start_muted;
                }
            }
        }
        APPLET_BATTERY => {
            let slider = &mut state.models.battery.slider;
            slider.display = drag.start_display;
            slider.target = (drag.start_display / slider.step).round() * slider.step;
        }
        other => {
            if let Some(step) = state.models.step_live_mut(other) {
                step.drag_to(drag.start_display);
            }
        }
    }
}

pub(crate) fn cancel_workspace_panel_drag_state(drag: &PanelPointer, models: &mut LiveModels) {
    let slider = &mut models.workspaces.slider;
    slider.display = drag.start_display;
    slider.target = (drag.start_display / slider.step).round() * slider.step;
}
