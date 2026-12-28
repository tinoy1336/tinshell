use super::*;

pub(super) fn regex_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(
            ch,
            '.' | '*' | '+' | '?' | '^' | '$' | '{' | '}' | '(' | ')' | '|' | '[' | ']' | '\\'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Escape a title for a Lua window-rule string.
pub fn lua_escape(text: &str) -> String {
    regex_escape(text)
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
}

pub(super) fn js_number(value: f64) -> String {
    if value == 0.0 {
        return "0".to_string();
    }
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 1e15 {
        return format!("{}", value as i64);
    }
    format!("{value}")
}

/// App identity and rule name prefix for one placement tracker.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PlacementConfig {
    pub app_id: String,
    pub rule_prefix: String,
}

impl PlacementConfig {
    pub fn new(app_id: impl Into<String>, rule_prefix: impl Into<String>) -> Self {
        Self {
            app_id: app_id.into(),
            rule_prefix: rule_prefix.into(),
        }
    }
}

/// One window to track or place.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacementWindow {
    pub key: String,
    pub title: String,
    pub geometry: WindowGeometry,
}

impl PlacementWindow {
    pub fn new(key: impl Into<String>, title: impl Into<String>, geometry: WindowGeometry) -> Self {
        Self {
            key: key.into(),
            title: title.into(),
            geometry,
        }
    }
}

pub(super) fn unique_rule_token() -> String {
    static BASE: OnceLock<u128> = OnceLock::new();
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let base = *BASE.get_or_init(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_micros())
            .unwrap_or(0)
    });
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("{:x}-{:x}-{}", base, next, std::process::id())
}

/// A unique restore rule name for a registration stamp and sequence.
pub fn unique_restore_rule_name(prefix: &str, seq: u64) -> String {
    format!("{prefix}-{seq}-{}", unique_rule_token())
}

/// Build one map-time window rule matching app id and title with an explicit name.
/// Hyprland updates a named rule in place, so each restore registration uses a
/// unique name.
pub fn map_rule_code_named(
    name: &str,
    window: &PlacementWindow,
    config: &PlacementConfig,
) -> String {
    let title = lua_escape(&window.title);
    let class = lua_escape(&config.app_id);
    let workspace = window
        .geometry
        .workspace_id
        .map(|ws| format!("workspace = \"{} silent\", ", js_number(ws)))
        .unwrap_or_default();
    format!(
        "hl.window_rule({{ name = \"{name}\", match = {{ class = \"^{class}$\", title = \"^{title}$\" }}, float = true, {workspace}move = {{ {}, {} }}, size = {{ {}, {} }} }})",
        js_number(window.geometry.x),
        js_number(window.geometry.y),
        js_number(window.geometry.w),
        js_number(window.geometry.h)
    )
}

/// Build one map-time window rule matching app id and title.
pub fn map_rule_code(seq: u64, window: &PlacementWindow, config: &PlacementConfig) -> String {
    map_rule_code_named(&format!("{}-{seq}", config.rule_prefix), window, config)
}

/// Build the three geometry dispatch statements for one window address.
pub fn geometry_dispatches(geometry: &WindowGeometry, address: &str) -> [String; 3] {
    let workspace = geometry.workspace_id.unwrap_or(1.0);
    [
        format!(
            "hl.dsp.window.move({{ workspace = {}, follow = false, window = 'address:{address}' }})",
            js_number(workspace)
        ),
        format!(
            "hl.dsp.window.resize({{ x = {}, y = {}, window = 'address:{address}' }})",
            js_number(geometry.w),
            js_number(geometry.h)
        ),
        format!(
            "hl.dsp.window.move({{ x = {}, y = {}, window = 'address:{address}' }})",
            js_number(geometry.x),
            js_number(geometry.y)
        ),
    ]
}

/// One compositor output usable for placement clamping.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacementOutput {
    pub name: Option<String>,
    pub description: Option<String>,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub primary: bool,
}

impl PlacementOutput {
    pub fn contains(&self, geometry: &WindowGeometry) -> bool {
        geometry.x >= self.x
            && geometry.y >= self.y
            && geometry.x + geometry.w <= self.x + self.w
            && geometry.y + geometry.h <= self.y + self.h
    }

    pub fn center_inside(&self, geometry: &WindowGeometry) -> bool {
        let cx = geometry.x + geometry.w / 2.0;
        let cy = geometry.y + geometry.h / 2.0;
        cx >= self.x && cx <= self.x + self.w && cy >= self.y && cy <= self.y + self.h
    }
}

/// One available workspace.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacementWorkspace {
    pub id: f64,
    pub name: Option<String>,
}

/// Output and workspace state used to validate a restored rectangle.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlacementContext {
    pub outputs: Vec<PlacementOutput>,
    pub workspaces: Vec<PlacementWorkspace>,
    pub current_workspace: Option<f64>,
}

impl PlacementContext {
    /// Build a context from runtime outputs. Runtime outputs carry no wl_output
    /// name, so make and model identify the output.
    pub fn from_outputs(outputs: &[OutputInfo]) -> Self {
        let list: Vec<PlacementOutput> = outputs
            .iter()
            .map(|output| {
                let scale = if output.scale > 0 {
                    f64::from(output.scale)
                } else {
                    1.0
                };
                let mode_w = if output.mode_width == 0 {
                    f64::from(output.physical_width)
                } else {
                    f64::from(output.mode_width) / scale
                };
                let mode_h = if output.mode_height == 0 {
                    f64::from(output.physical_height)
                } else {
                    f64::from(output.mode_height) / scale
                };
                let (w, h) = match output.transform {
                    crate::OutputTransform::Rotate90
                    | crate::OutputTransform::Rotate270
                    | crate::OutputTransform::Flipped90
                    | crate::OutputTransform::Flipped270 => (mode_h, mode_w),
                    _ => (mode_w, mode_h),
                };
                PlacementOutput {
                    name: output.name.clone(),
                    description: match (&output.make, &output.model) {
                        (Some(make), Some(model)) if !make.is_empty() || !model.is_empty() => {
                            Some(format!("{make} {model}").trim().to_string())
                        }
                        (None, Some(model)) if !model.is_empty() => Some(model.clone()),
                        (Some(make), None) if !make.is_empty() => Some(make.clone()),
                        _ => None,
                    },
                    x: f64::from(output.x),
                    y: f64::from(output.y),
                    w,
                    h,
                    primary: outputs[0].id == output.id,
                }
            })
            .collect();
        Self {
            outputs: list,
            workspaces: Vec::new(),
            current_workspace: None,
        }
    }

    /// Build a context from runtime outputs plus Hyprland workspace and monitor data.
    pub fn from_outputs_and_hypr(outputs: &[OutputInfo], hypr: &mut dyn HyprlandBridge) -> Self {
        let mut context = Self::from_outputs(outputs);
        context.populate_from_hypr(hypr);
        context
    }

    /// Fill missing workspace, current-workspace and monitor identity data from
    /// Hyprland. Non-Hyprland bridges return empty answers and leave the context
    /// unchanged.
    pub fn populate_from_hypr(&mut self, hypr: &mut dyn HyprlandBridge) {
        if self.workspaces.is_empty()
            && let Ok(workspaces) = hypr.workspaces()
        {
            self.workspaces = workspaces;
        }
        if self.current_workspace.is_none()
            && let Ok(current) = hypr.active_workspace()
        {
            self.current_workspace = current;
        }
        let monitors = hypr.monitors().unwrap_or_default();
        merge_hypr_outputs(&mut self.outputs, monitors);
    }
}

pub(super) fn merge_hypr_outputs(
    outputs: &mut Vec<PlacementOutput>,
    monitors: Vec<PlacementOutput>,
) {
    if monitors.is_empty() {
        return;
    }
    if outputs.is_empty() {
        *outputs = monitors;
        return;
    }
    for output in outputs.iter_mut() {
        let matched = monitors
            .iter()
            .find(|monitor| {
                (monitor.x - output.x).abs() < 1.0
                    && (monitor.y - output.y).abs() < 1.0
                    && (monitor.w - output.w).abs() <= 1.0
                    && (monitor.h - output.h).abs() <= 1.0
            })
            .or_else(|| {
                output.description.as_ref().and_then(|description| {
                    monitors.iter().find(|monitor| {
                        monitor.description.as_deref() == Some(description.as_str())
                    })
                })
            });
        if let Some(monitor) = matched {
            if output.name.is_none() {
                output.name = monitor.name.clone();
            }
            if output.description.is_none() {
                output.description = monitor.description.clone();
            }
            if monitor.primary {
                output.primary = true;
            }
        }
    }
}

pub(super) fn effective_context(
    context: &PlacementContext,
    hypr_context: &PlacementContext,
) -> PlacementContext {
    let mut effective = context.clone();
    if effective.workspaces.is_empty() {
        effective.workspaces = hypr_context.workspaces.clone();
    }
    if effective.current_workspace.is_none() {
        effective.current_workspace = hypr_context.current_workspace;
    }
    let mut outputs = std::mem::take(&mut effective.outputs);
    merge_hypr_outputs(&mut outputs, hypr_context.outputs.clone());
    effective.outputs = outputs;
    effective
}

/// Result of validating geometry against a placement context.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedPlacement {
    pub geometry: WindowGeometry,
    pub clamped_output: bool,
    pub clamped_workspace: bool,
}

pub(super) fn containing_output<'a>(
    geometry: &WindowGeometry,
    context: &'a PlacementContext,
) -> Option<&'a PlacementOutput> {
    context
        .outputs
        .iter()
        .find(|output| output.center_inside(geometry))
        .or_else(|| {
            context
                .outputs
                .iter()
                .find(|output| output.contains(geometry))
        })
}

pub(super) fn resolve_output<'a>(
    geometry: &WindowGeometry,
    context: &'a PlacementContext,
) -> Option<(&'a PlacementOutput, bool)> {
    if context.outputs.is_empty() {
        return None;
    }
    if geometry.output_name.is_some() || geometry.output_description.is_some() {
        if let Some(name) = &geometry.output_name
            && let Some(found) = context
                .outputs
                .iter()
                .find(|output| output.name.as_deref() == Some(name.as_str()))
        {
            return Some((found, false));
        }
        if let Some(desc) = &geometry.output_description
            && let Some(found) = context
                .outputs
                .iter()
                .find(|output| output.description.as_deref() == Some(desc.as_str()))
        {
            return Some((found, false));
        }
        // App-side contexts may carry runtime outputs without monitor names.
        // If no output name is available, keep the saved rectangle when it
        // still fits an output instead of clamping to primary on identity gap.
        if context.outputs.iter().all(|output| output.name.is_none())
            && let Some(found) = containing_output(geometry, context)
        {
            return Some((found, false));
        }
        let primary = context
            .outputs
            .iter()
            .find(|output| output.primary)
            .unwrap_or(&context.outputs[0]);
        return Some((primary, true));
    }
    if let Some(found) = containing_output(geometry, context) {
        return Some((found, false));
    }
    let primary = context
        .outputs
        .iter()
        .find(|output| output.primary)
        .unwrap_or(&context.outputs[0]);
    Some((primary, true))
}

/// Resolve saved geometry against available outputs and workspaces.
/// A missing output clamps to primary and a missing workspace to the current
/// workspace; with neither, geometry passes through unchanged.
pub fn resolve_placement(
    geometry: &WindowGeometry,
    context: &PlacementContext,
) -> ResolvedPlacement {
    let mut resolved = geometry.clone();
    let mut clamped_output = false;
    let mut clamped_workspace = false;

    if let Some((output, clamped)) = resolve_output(geometry, context) {
        let saved_output_name = geometry.output_name.clone();
        let saved_output_description = geometry.output_description.clone();
        let identity_known = output.name.is_some() || output.description.is_some();
        resolved.output_name = output.name.clone().or(saved_output_name.clone());
        resolved.output_description = output.description.clone().or(saved_output_description);
        clamped_output = clamped
            || (identity_known
                && output.name.is_some()
                && saved_output_name.is_some()
                && resolved.output_name != saved_output_name);
        if output.w > 0.0 && output.h > 0.0 {
            resolved.w = resolved.w.min(output.w);
            resolved.h = resolved.h.min(output.h);
            if resolved.x < output.x || resolved.x + resolved.w > output.x + output.w {
                resolved.x = resolved.x.clamp(output.x, output.x + output.w - resolved.w);
                clamped_output = true;
            }
            if resolved.y < output.y || resolved.y + resolved.h > output.y + output.h {
                resolved.y = resolved.y.clamp(output.y, output.y + output.h - resolved.h);
                clamped_output = true;
            }
        }
    }

    if !context.workspaces.is_empty() || context.current_workspace.is_some() {
        let saved_id = geometry.workspace_id;
        let saved_name = geometry.workspace_name.as_deref();
        let matched = saved_id.and_then(|id| {
            context
                .workspaces
                .iter()
                .find(|workspace| (workspace.id - id).abs() < f64::EPSILON)
        });
        let matched = matched.or_else(|| {
            saved_name.and_then(|name| {
                context
                    .workspaces
                    .iter()
                    .find(|workspace| workspace.name.as_deref() == Some(name))
            })
        });
        if let Some(workspace) = matched {
            resolved.workspace_id = Some(workspace.id);
            resolved.workspace_name = workspace.name.clone();
        } else {
            // An empty numeric workspace disappears from hyprctl, so preserve
            // it for restart; missing custom named workspaces clamp to current.
            let numeric_name = saved_name.filter(|name| !name.is_empty()).and_then(|name| {
                name.parse::<f64>()
                    .ok()
                    .filter(|id| id.is_finite())
                    .map(|id| (name.to_string(), id))
            });
            if let Some((name, id)) = numeric_name {
                resolved.workspace_id = Some(id);
                resolved.workspace_name = Some(name);
            } else {
                let fallback = context.current_workspace.or_else(|| {
                    context
                        .workspaces
                        .iter()
                        .find(|workspace| workspace.id > 0.0)
                        .map(|workspace| workspace.id)
                });
                if let Some(current) = fallback {
                    let changed =
                        resolved.workspace_id != Some(current) || resolved.workspace_name.is_some();
                    resolved.workspace_id = Some(current);
                    resolved.workspace_name = context
                        .workspaces
                        .iter()
                        .find(|workspace| (workspace.id - current).abs() < f64::EPSILON)
                        .and_then(|workspace| workspace.name.clone());
                    clamped_workspace = changed || clamped_workspace;
                }
            }
        }
    }

    ResolvedPlacement {
        geometry: resolved,
        clamped_output,
        clamped_workspace,
    }
}

pub(super) fn saved_geometry_is_placement(geometry: &WindowGeometry) -> bool {
    geometry.x != 0.0
        || geometry.y != 0.0
        || geometry.workspace_id.is_some()
        || geometry.output_name.is_some()
        || geometry.output_description.is_some()
}

/// Hyprland Lua focus dispatch for a saved workspace id.
pub fn workspace_focus_dispatch(workspace: f64) -> String {
    let number = if workspace.is_finite() && workspace.fract() == 0.0 {
        format!("{}", workspace as i64)
    } else {
        format!("{workspace}")
    };
    format!("hl.dsp.focus({{ workspace = {number} }})")
}
