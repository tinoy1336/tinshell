//! Annotate app state, editor registry and placement queue.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use cairo::ImageSurface;
use tinshell_app::session::{
    CloseMode, HYPR_COMMAND_TIMEOUT, HyprlandBridge, PlacementConfig, PlacementContext,
    PlacementTracker, PlacementWindow, PlacementWorkspace, STATE_WRITE_DEBOUNCE_MS, SystemHyprland,
    WindowGeometry, WindowRecord, WindowSession, map_rule_code_named, path_exists,
    resolve_placement, run_bounded, unique_restore_rule_name,
};
use tinshell_app::{
    AppEnv, AppError, AxisSource, CommandRegistry, ConfigApp, DragStartRequest, LazyAppSpec,
    OutputEvent, OutputInfo, PointerKind, Service, ServiceError, ServiceHooks, WindowApplication,
    WindowBinding, WindowEvent, register_config_commands,
};
use tinshell_config::ConfigStore;
use tinshell_log::{Logger, Sink};
use tinshell_paths::{Deployment, Paths};
use tinshell_services::portal::{
    FileChooserPrompt, FileChooserPromptRequest, FileChooserPromptResult, FileFilter,
    FileFilterRule, OpenFileRequest, SaveFileRequest, spawn_file_chooser_prompt,
};
use tinshell_ui::scroll::ScrollSource;
use tinshell_ui::{Key, Modifiers};
use tinshell_window::WindowAppId;

use crate::clipboard::{ImageClipboard, SystemClipboard};
use crate::commands;
use crate::config;
use crate::config::AnnotateConfig;
use crate::dialogs::{ColourAction, ColourDialog};
use crate::editor::{EditorAction, EditorWindow, KeyCommand, SaveResult};
use crate::effects::{NoopEffects, SideEffects};
use crate::export::export_path_for;
use crate::hypr::{
    HyprSource, SystemHypr, cascade_rule_code, cascade_target, monitor_box_from_json,
    monotonic_micros,
};
use crate::layout::ids;
use crate::load::PendingImageLoad;
use crate::state::{AnnotateClosedWindow, AnnotateState, AnnotateWindowPayload};
use crate::tools::ToolMode;
use crate::window::resolve_target;

/// Cadence for sampling compositor window geometry while editors are open.
const SESSION_POLL_MS: u64 = 2000;
/// Closed-window reopen stack cap.
const CLOSED_STACK_MAX: usize = 20;
/// Poll cadence while a portal file prompt is open.
const PROMPT_POLL_MS: u64 = 20;

struct PendingPlacement {
    editor_id: u64,
    slot: usize,
}

/// Pointer distance before a Ctrl+drag on the canvas becomes a Wayland drag.
const IMAGE_DRAG_THRESHOLD_PX: f64 = 8.0;

struct ImageDragSource {
    editor_id: u64,
    serial: u32,
    start_x: f64,
    start_y: f64,
    path: String,
    started: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PromptKind {
    OpenImage,
    SaveAs,
}

struct PendingFilePrompt {
    editor_id: u64,
    kind: PromptKind,
    prompt: FileChooserPrompt,
}

/// Portal OpenFile filters for image documents.
fn image_chooser_filters() -> Vec<FileFilter> {
    vec![FileFilter {
        name: "Images".to_string(),
        rules: vec![FileFilterRule::Mime("image/*".to_string())],
    }]
}

/// Portal SaveFile filters offering PNG and GIF output.
fn save_chooser_filters(animated: bool) -> Vec<FileFilter> {
    let png = FileFilter {
        name: "PNG image".to_string(),
        rules: vec![
            FileFilterRule::Mime("image/png".to_string()),
            FileFilterRule::Glob("*.png".to_string()),
        ],
    };
    let gif = FileFilter {
        name: "GIF image".to_string(),
        rules: vec![
            FileFilterRule::Mime("image/gif".to_string()),
            FileFilterRule::Glob("*.gif".to_string()),
        ],
    };
    if animated {
        vec![gif, png]
    } else {
        vec![png, gif]
    }
}

enum PendingLoadKind {
    Open {
        path: PathBuf,
    },
    Paste {
        name: String,
    },
    Drop,
    Restore {
        payload: Box<AnnotateWindowPayload>,
        base: String,
        title: String,
        width: f64,
        reopen: bool,
    },
}

struct PendingLoad {
    job: PendingImageLoad,
    kind: PendingLoadKind,
}

fn drop_error_flash(error: &str) -> &'static str {
    if error.starts_with("file not found") {
        "file not found"
    } else if error.contains("frame limit")
        || error.contains("edge limit")
        || error.contains("pixel limit")
    {
        "animation refused"
    } else {
        "not an image"
    }
}

/// Focus the workspace a reopened editor was placed on.
fn workspace_focus_dispatch(workspace: f64) -> String {
    let number = if workspace.is_finite() && workspace.fract() == 0.0 {
        format!("{}", workspace as i64)
    } else {
        format!("{workspace}")
    };
    format!("hl.dsp.focus({{ workspace = {number} }})")
}

/// Declare saved workspaces missing from the compositor so a reopened editor
/// keeps its own workspace instead of clamping to the active one.
fn with_saved_workspaces(
    mut context: PlacementContext,
    geometries: &[WindowGeometry],
) -> PlacementContext {
    for geometry in geometries {
        let Some(id) = geometry.workspace_id.filter(|id| id.is_finite()) else {
            continue;
        };
        let Some(name) = geometry
            .workspace_name
            .as_deref()
            .filter(|name| !name.is_empty())
        else {
            continue;
        };
        let known = context.workspaces.iter().any(|workspace| {
            (workspace.id - id).abs() < f64::EPSILON || workspace.name.as_deref() == Some(name)
        });
        if !known {
            context.workspaces.push(PlacementWorkspace {
                id,
                name: Some(name.to_string()),
            });
        }
    }
    context
}

fn map_axis_source(source: AxisSource) -> ScrollSource {
    match source {
        AxisSource::Wheel => ScrollSource::Wheel,
        AxisSource::Finger => ScrollSource::Finger,
        AxisSource::Continuous => ScrollSource::Continuous,
        AxisSource::Unknown => ScrollSource::Unknown,
    }
}

fn parse_workspaces(raw: &str) -> Vec<PlacementWorkspace> {
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str(raw) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let id = item.get("id")?.as_f64()?;
            let name = item.get("name").and_then(serde_json::Value::as_str);
            Some(PlacementWorkspace {
                id,
                name: name.map(str::to_string),
            })
        })
        .collect()
}

fn parse_active_workspace(raw: &str) -> Option<f64> {
    serde_json::from_str::<serde_json::Value>(raw)
        .ok()?
        .get("id")?
        .as_f64()
}

fn query_workspace_context() -> (Vec<PlacementWorkspace>, Option<f64>) {
    let workspaces = run_bounded("hyprctl", &["-j", "workspaces"], HYPR_COMMAND_TIMEOUT)
        .ok()
        .filter(|output| output.status == Some(0))
        .map(|output| parse_workspaces(&String::from_utf8_lossy(&output.stdout)))
        .unwrap_or_default();
    let current = run_bounded("hyprctl", &["-j", "activeworkspace"], HYPR_COMMAND_TIMEOUT)
        .ok()
        .filter(|output| output.status == Some(0))
        .and_then(|output| parse_active_workspace(&String::from_utf8_lossy(&output.stdout)));
    (workspaces, current)
}

fn resolve_restore_image(payload: &AnnotateWindowPayload) -> Option<(PathBuf, bool)> {
    if let Some(path) = payload
        .source_path
        .as_deref()
        .filter(|path| path_exists(path))
    {
        return Some((PathBuf::from(path), false));
    }
    if let Some(path) = payload
        .image_path
        .as_deref()
        .filter(|path| path_exists(path))
    {
        return Some((PathBuf::from(path), false));
    }
    if let Some(path) = payload
        .working_path
        .as_deref()
        .filter(|path| path_exists(path))
    {
        return Some((PathBuf::from(path), true));
    }
    None
}

fn unique_title_from(used: &[String], base: &str) -> String {
    let base = if base.is_empty() { "annotate" } else { base };
    if !used.iter().any(|title| title == base) {
        return base.to_string();
    }
    for index in 2..=9999u32 {
        let candidate = format!("{base} ({index})");
        if !used.iter().any(|title| title == &candidate) {
            return candidate;
        }
    }
    format!("{base} (2)")
}

fn hash_geometry(hasher: &mut impl Hasher, geometry: &WindowGeometry) {
    geometry.x.to_bits().hash(hasher);
    geometry.y.to_bits().hash(hasher);
    geometry.workspace_id.map(f64::to_bits).hash(hasher);
    geometry.workspace_name.hash(hasher);
    geometry.output_name.hash(hasher);
    geometry.output_description.hash(hasher);
}

/// Effects for one deployment: development instances and unit tests use a
/// no-op stub so saves never spawn notify-send or wl-copy.
#[cfg(test)]
fn default_effects(_deployment: Deployment) -> Box<dyn SideEffects> {
    Box::new(NoopEffects)
}

#[cfg(not(test))]
fn default_effects(deployment: Deployment) -> Box<dyn SideEffects> {
    match deployment {
        Deployment::Development => Box::new(NoopEffects),
        Deployment::Production => Box::new(crate::effects::SystemEffects),
    }
}

/// One annotate instance: config, colour history, editors and side effects.
pub struct AnnotateApp {
    pub env: AppEnv,
    pub config: ConfigStore,
    pub state: AnnotateState,
    pub logger: Logger,
    pub effects: Box<dyn SideEffects>,
    pub clipboard: Box<dyn ImageClipboard>,
    pub hypr_source: Option<Box<dyn HyprSource>>,
    pub editors: Vec<EditorWindow>,
    pub colour_dialogs: Vec<ColourDialog>,
    picker_bus_address: Option<String>,
    prompts: Vec<PendingFilePrompt>,
    loads: HashMap<u64, PendingLoad>,
    load_frame_ms: Option<u64>,
    pending: VecDeque<PendingPlacement>,
    now_ms: u64,
    next_id: u64,
    cascade_slot: usize,
    unload_requested: bool,
    placement: PlacementTracker,
    placement_hypr: Box<dyn HyprlandBridge>,
    placement_context: PlacementContext,
    outputs: Vec<OutputInfo>,
    workspace_context: Option<(Vec<PlacementWorkspace>, Option<f64>)>,
    session_dirty: bool,
    session_write_at: Option<u64>,
    last_session_hash: Option<u64>,
    last_written_signature: Option<u64>,
    active_key: Option<String>,
    restored_once: bool,
    pending_drag_start: Option<DragStartRequest>,
    image_drag: Option<ImageDragSource>,
    canvas_drag_press: bool,
    #[cfg(test)]
    pub(crate) session_builds: std::cell::Cell<u64>,
}

impl AnnotateApp {
    fn handle_loading_editor_event(&mut self, id: u64, index: usize, event: &WindowEvent) {
        match event {
            WindowEvent::Close(_) => {
                self.close_editor(id);
            }
            WindowEvent::Configure { width, height, .. } => {
                self.editors[index].configure(*width, *height);
                self.mark_session_dirty();
            }
            WindowEvent::Focus { focused, .. } => {
                if *focused {
                    self.active_key = Some(format!("annotate-{id}"));
                    for (other, editor) in self.editors.iter_mut().enumerate() {
                        if other != index {
                            editor.set_window_focused(false, self.now_ms);
                            editor.clear_tooltip();
                        }
                    }
                } else {
                    self.editors[index].clear_tooltip();
                }
                self.editors[index].set_window_focused(*focused, self.now_ms);
            }
            WindowEvent::Pointer {
                kind: PointerKind::Leave,
                ..
            } => {
                self.editors[index].pointer_leave();
            }
            _ => {}
        }
    }

    fn handle_editor_key_event(
        &mut self,
        id: u64,
        index: usize,
        keysym: Option<u32>,
        utf8: Option<&str>,
        modifiers: &tinshell_app::KeyModifiers,
    ) {
        if !modifiers.ctrl
            && !modifiers.alt
            && !modifiers.super_key
            && let Some(text) = utf8
            && text.chars().count() > 1
            && text.chars().all(|ch| !ch.is_control())
            && self.editors[index].text_popover.is_some()
        {
            self.editors[index].text_push_str(text);
            return;
        }
        let key = utf8
            .and_then(|text| text.chars().next())
            .filter(|ch| !ch.is_control())
            .map(Key::Character)
            .or_else(|| keysym.and_then(Key::from_keysym));
        let Some(key) = key else {
            return;
        };
        let mods = Modifiers {
            shift: modifiers.shift,
            ctrl: modifiers.ctrl,
            alt: modifiers.alt,
            super_key: modifiers.super_key,
        };
        let command = {
            let editor = &mut self.editors[index];
            editor.key_down(key, mods, &mut self.config)
        };
        match command {
            KeyCommand::None => {}
            KeyCommand::Save => {
                let editor = &mut self.editors[index];
                let _ = editor.save(&self.config, self.effects.as_ref());
                self.mark_session_dirty();
            }
            KeyCommand::Copy => {
                let editor = &mut self.editors[index];
                let _ = editor.copy_image(&self.env.paths, self.effects.as_ref());
            }
            KeyCommand::SaveAs => {
                self.request_save_as_chooser(id);
            }
            KeyCommand::Paste => {
                self.paste_image_into(id);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_editor_pointer_event(
        &mut self,
        id: u64,
        index: usize,
        kind: PointerKind,
        x: f64,
        y: f64,
        modifiers: &tinshell_app::KeyModifiers,
        serial: Option<u32>,
    ) {
        let (width, height) = self.editors[index].mapped_size(&self.config);

        match kind {
            PointerKind::Motion | PointerKind::Enter => {
                if let Some(drag) = self.image_drag.as_ref().filter(|drag| drag.editor_id == id) {
                    if !drag.started {
                        let dx = x - drag.start_x;
                        let dy = y - drag.start_y;
                        if dx * dx + dy * dy >= IMAGE_DRAG_THRESHOLD_PX * IMAGE_DRAG_THRESHOLD_PX
                            && let Ok(icon) = self.editors[index].drag_icon()
                        {
                            let serial = drag.serial;
                            let path = drag.path.clone();
                            self.pending_drag_start = Some(DragStartRequest {
                                serial,
                                paths: vec![path],
                                text: None,
                                icon,
                            });
                            if let Some(drag) = &mut self.image_drag {
                                drag.started = true;
                            }
                        }
                    }
                    return;
                }
                self.editors[index].pointer_move(x, y, width, height);
                self.editors[index].drag_to(x, y, width, height);
                if self.editors[index].pressed == Some(ids::WIDTH_SLIDER) {
                    self.editors[index].drag_width_slider(x, width, height, &mut self.config);
                }
            }
            PointerKind::Leave => self.editors[index].pointer_leave(),
            PointerKind::Press(0x110) => {
                self.image_drag = None;
                self.pending_drag_start = None;
                self.canvas_drag_press = false;
                self.editors[index].click_pressed();
                if let Some(target) = self.editors[index].pointer_down(x, y, width, height) {
                    match target {
                        ids::CANVAS => {
                            let drag_gesture =
                                modifiers.ctrl || self.editors[index].mode == ToolMode::Cursor;
                            if drag_gesture {
                                self.canvas_drag_press = true;
                                if let Some(path) = self.editors[index].drag_source_path() {
                                    self.image_drag = Some(ImageDragSource {
                                        editor_id: id,
                                        serial: serial.unwrap_or(0),
                                        start_x: x,
                                        start_y: y,
                                        path: path.to_string_lossy().into_owned(),
                                        started: false,
                                    });
                                }
                            } else {
                                self.editors[index].drag_begin(x, y, width, height, &self.config);
                            }
                        }
                        ids::WIDTH_SLIDER => {
                            self.editors[index].drag_width_slider(
                                x,
                                width,
                                height,
                                &mut self.config,
                            );
                        }
                        _ => {}
                    }
                }
            }
            PointerKind::Release(0x110) => {
                let active_image_drag = self.image_drag.take().filter(|drag| drag.editor_id == id);
                let canvas_drag_press = std::mem::take(&mut self.canvas_drag_press);
                let released = self.editors[index].pointer_up(x, y, width, height);
                self.editors[index].drag_end();
                if active_image_drag.is_some() || canvas_drag_press {
                    self.pending_drag_start = None;
                } else if released == Some(ids::CANVAS) {
                    self.editors[index].click_released(x, y, width, height, &mut self.config);
                } else if let Some(target) = released
                    && let Some(action) = self.click_control(id, target)
                {
                    self.apply_editor_action(id, action);
                }
            }
            PointerKind::Axis { dy, .. } => {
                self.editors[index].cancel_flick();
                self.editors[index].scroll_tools(dy, width);
            }
            PointerKind::ScrollAxis {
                dx,
                dy,
                source,
                stop,
                timestamp_ms,
            } => {
                self.editors[index].flick_scroll_tools(
                    dx,
                    dy,
                    map_axis_source(source),
                    stop,
                    timestamp_ms,
                    width,
                );
            }
            PointerKind::Press(_) | PointerKind::Release(_) => {}
        }
    }

    /// Mount the app. A cold start with `open <image-path>` opens that image;
    /// an `open` with no path opens an empty editor. An empty argv mounts no
    /// window so a lazy shell load waits for its first request.
    pub fn mount(env: AppEnv, args: &[String]) -> Result<Self, AppError> {
        let config = config::open(&env.paths);
        let state = AnnotateState::for_paths(&env.paths);
        let logger = match env.paths.deployment {
            Deployment::Production if env.identity.instance() != "shell" => Logger::with_sink(
                "[annotate]",
                Sink::File(PathBuf::from("/tmp/tinshell-annotate-debug.log")),
            ),
            Deployment::Development => Logger::with_sink(
                "[annotate]",
                Sink::File(env.paths.runtime_dir.join("v2-dev-annotate-debug.log")),
            ),
            Deployment::Production => Logger::new("[annotate]"),
        };
        let app_id = env.identity.app_id(WindowAppId::Annotate);
        let deployment = env.paths.deployment;
        let clipboard = Box::new(SystemClipboard::new(deployment));
        let mut app = Self {
            env,
            config,
            state,
            logger,
            effects: default_effects(deployment),
            clipboard,
            hypr_source: None,
            editors: Vec::new(),
            colour_dialogs: Vec::new(),
            picker_bus_address: None,
            prompts: Vec::new(),
            loads: HashMap::new(),
            load_frame_ms: None,
            pending: VecDeque::new(),
            now_ms: 0,
            next_id: 1,
            cascade_slot: 0,
            unload_requested: false,
            placement: PlacementTracker::new(PlacementConfig::new(app_id, "annotate-restore")),
            placement_hypr: Box::new(SystemHyprland::default()),
            placement_context: PlacementContext::default(),
            outputs: Vec::new(),
            workspace_context: None,
            session_dirty: false,
            session_write_at: None,
            last_session_hash: None,
            last_written_signature: None,
            active_key: None,
            restored_once: false,
            pending_drag_start: None,
            image_drag: None,
            canvas_drag_press: false,
            #[cfg(test)]
            session_builds: std::cell::Cell::new(0),
        };
        if !args.is_empty() {
            let action = args[0].as_str();
            if action == "open" && args.len() >= 2 {
                let target = args[1..].join(" ");
                let _ = app.open_editor(Some(&target), None);
            } else {
                app.open_empty();
            }
        }
        Ok(app)
    }

    pub fn register_commands(&mut self) -> CommandRegistry<Self> {
        let mut registry = CommandRegistry::new("annotate");
        commands::register(&mut registry);
        register_config_commands(&mut registry, true);
        registry
    }

    /// Override the portal bus address for tests.
    pub fn set_picker_bus_address(&mut self, address: Option<String>) {
        self.picker_bus_address = address;
    }

    /// Attach pending window placement to the shared service loop. The hook
    /// does nothing when no editor waits for a cascade rule.
    pub fn attach_service_hooks(service: &mut Service<Self>) {
        service.set_hooks(
            ServiceHooks::new()
                .with_deadline(|app: &Self| app.next_deadline_ms())
                .with_tick(|app: &mut Self, now_ms: u64| {
                    app.now_ms = now_ms;
                    if app.pending_placements() > 0 {
                        let source: Box<dyn HyprSource> = app
                            .hypr_source
                            .take()
                            .unwrap_or_else(|| Box::new(SystemHypr));
                        app.place_pending(source.as_ref());
                        app.hypr_source = Some(source);
                    }
                    app.tick(now_ms);
                }),
        );
    }

    /// Wrap the app in the shared service loop with placement attached.
    pub fn service(mut self) -> Result<Service<Self>, ServiceError> {
        let registry = self.register_commands();
        let mut service = Service::new(self, registry)?;
        Self::attach_service_hooks(&mut service);
        Ok(service)
    }

    /// Earliest pending placement, session snapshot or geometry-poll deadline.
    pub fn next_deadline_ms(&self) -> Option<u64> {
        let mut next = if self.pending.is_empty() {
            None
        } else {
            Some(0)
        };
        for deadline in [
            self.session_write_at,
            self.placement.poll_deadline(),
            self.placement.write_deadline(),
            self.placement.failsafe_deadline(),
        ]
        .into_iter()
        .flatten()
        {
            next = Some(next.map_or(deadline, |current: u64| current.min(deadline)));
        }
        for editor in &self.editors {
            if let Some(deadline) = editor.flick_deadline_ms(self.now_ms) {
                next = Some(next.map_or(deadline, |current: u64| current.min(deadline)));
            }
            if let Some(deadline) = editor.animation_deadline_ms(self.now_ms) {
                next = Some(next.map_or(deadline, |current: u64| current.min(deadline)));
            }
            if let Some(deadline) = editor.tooltip_deadline_ms(self.now_ms) {
                next = Some(next.map_or(deadline, |current: u64| current.min(deadline)));
            }
            if let Some(deadline) = editor.popup_deadline_ms(self.now_ms) {
                next = Some(next.map_or(deadline, |current: u64| current.min(deadline)));
            }
        }
        if !self.prompts.is_empty() {
            let deadline = self.now_ms.saturating_add(PROMPT_POLL_MS);
            next = Some(next.map_or(deadline, |current: u64| current.min(deadline)));
        }
        if self.editors.iter().any(|editor| editor.loading) {
            let deadline = self.load_frame_ms.unwrap_or(0);
            next = Some(next.map_or(deadline, |current: u64| current.min(deadline)));
        }
        next
    }

    /// Hash of editor render state so placement and editor updates present
    /// without redrawing unchanged frames.
    pub fn render_fingerprint(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        for editor in &self.editors {
            editor.id.hash(&mut hasher);
            editor.is_presented().hash(&mut hasher);
            editor.is_torn_down().hash(&mut hasher);
            editor.window_focused().hash(&mut hasher);
            editor.animation_frame_index().hash(&mut hasher);
            editor.strokes.len().hash(&mut hasher);
            editor.redo_depth().hash(&mut hasher);
            editor.colour.hash(&mut hasher);
            (editor.mode as u8).hash(&mut hasher);
            editor.dirty.hash(&mut hasher);
            editor.error.hash(&mut hasher);
            editor.loading.hash(&mut hasher);
            editor.loading_frame.hash(&mut hasher);
            editor.colour_popover_open.hash(&mut hasher);
            editor.popup_animation_state().hash(&mut hasher);
            editor.width_popover_open.hash(&mut hasher);
            editor.width_live.hash(&mut hasher);
            editor.recent_chips.hash(&mut hasher);
            editor.tools_scroll.to_bits().hash(&mut hasher);
            editor.hovered.map(|id| id.0).hash(&mut hasher);
            editor.tooltip.map(|id| id.0).hash(&mut hasher);
            editor.pressed.map(|id| id.0).hash(&mut hasher);
            editor.focused.map(|id| id.0).hash(&mut hasher);
            let (width, height) = editor.mapped_size(&self.config);
            width.to_bits().hash(&mut hasher);
            height.to_bits().hash(&mut hasher);
            editor
                .text_popover
                .as_ref()
                .map(|popover| {
                    (
                        popover.input.text(),
                        popover.input.cursor(),
                        popover.input.selection(),
                    )
                })
                .hash(&mut hasher);
            editor
                .image
                .as_ref()
                .map(|image| {
                    (
                        image.path.as_path(),
                        image.width() as u32,
                        image.height() as u32,
                    )
                })
                .hash(&mut hasher);
            editor.flash.hash(&mut hasher);
        }
        for dialog in &self.colour_dialogs {
            dialog.editor_id.hash(&mut hasher);
            dialog.input.text().hash(&mut hasher);
            dialog.error.hash(&mut hasher);
        }
        hasher.finish()
    }

    /// Lazy mount hook: restore recorded editors at their saved placement.
    pub fn mount_lazy(&mut self) -> Result<(), String> {
        self.restore_once(self.now_ms);
        Ok(())
    }

    /// Lazy unmount hook: snapshot open editors, then tear down windows while
    /// keeping their session records for restart restore.
    pub fn unmount_lazy(&mut self) {
        if !self.editors.is_empty() {
            self.write_session_now();
        }
        let ids: Vec<u64> = self.editors.iter().map(|editor| editor.id).collect();
        for id in ids {
            if let Some(index) = self.editors.iter().position(|editor| editor.id == id) {
                let _ = self.remove_editor_at(index);
            }
        }
        for task in self.prompts.drain(..) {
            task.prompt.cancel();
        }
        for mut dialog in self.colour_dialogs.drain(..) {
            dialog.close();
        }
        self.loads.clear();
        self.load_frame_ms = None;
        self.unload_requested = false;
        self.cascade_slot = 0;
        self.pending.clear();
        self.placement.reset();
        self.restored_once = false;
        self.session_dirty = false;
        self.session_write_at = None;
    }

    /// Durable restore predicate used by the host before mounting the app.
    pub fn restore_wanted(paths: &Paths) -> bool {
        AnnotateState::for_paths(paths).restore_signal()
    }

    pub fn restore_signal(&self) -> bool {
        self.state.restore_signal()
    }

    pub fn app_id(&self) -> String {
        self.env.identity.app_id(WindowAppId::Annotate)
    }

    /// Replace the compositor bridge used for shared placement polls.
    pub fn set_hyprland_bridge(&mut self, hypr: Box<dyn HyprlandBridge>) {
        self.placement_hypr = hypr;
    }

    /// Test and host override for the workspace list used in placement clamps.
    pub fn set_workspace_context(
        &mut self,
        workspaces: Vec<PlacementWorkspace>,
        current: Option<f64>,
    ) {
        self.workspace_context = Some((workspaces, current));
        self.refresh_placement_context();
    }

    fn refresh_placement_context(&mut self) {
        let mut context = PlacementContext::from_outputs(&self.outputs);
        if let Some((workspaces, current)) = &self.workspace_context {
            context.workspaces = workspaces.clone();
            context.current_workspace = *current;
        }
        self.placement_context = context;
    }

    fn mark_session_dirty(&mut self) {
        self.session_dirty = true;
        self.session_write_at = Some(self.now_ms.saturating_add(STATE_WRITE_DEBOUNCE_MS));
    }

    pub(crate) fn mark_session_changed(&mut self) {
        self.mark_session_dirty();
    }

    fn write_session_now(&mut self) {
        let signature = self.session_signature();
        let session = self.build_session();
        self.last_session_hash = Some(signature);
        self.last_written_signature = Some(signature);
        let _ = self.state.set_windows(&session);
        self.session_dirty = false;
        self.session_write_at = None;
    }

    /// Cheap signature of every field that contributes to the persisted
    /// session, without cloning strokes or serializing payloads.
    fn session_signature(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        let mut count = 0usize;
        for editor in &self.editors {
            if editor.is_torn_down() || !editor.has_session_paths() {
                continue;
            }
            count += 1;
            let key = format!("annotate-{}", editor.id);
            let (width, height) = editor.mapped_size(&self.config);
            editor.hash_session_fields(&mut hasher, width, height);
            match self.placement.geometry(&key) {
                Some(geometry) => {
                    1u8.hash(&mut hasher);
                    hash_geometry(&mut hasher, geometry);
                }
                None => 0u8.hash(&mut hasher),
            }
        }
        count.hash(&mut hasher);
        self.active_key.hash(&mut hasher);
        hasher.finish()
    }

    fn build_session(&self) -> WindowSession {
        #[cfg(test)]
        self.session_builds.set(self.session_builds.get() + 1);
        let mut windows = Vec::new();
        for editor in &self.editors {
            if editor.is_torn_down() {
                continue;
            }
            let payload = self
                .pending_restore_payload(editor.id)
                .cloned()
                .unwrap_or_else(|| editor.snapshot_payload(&self.config));
            if payload.source_path.is_none()
                && payload.image_path.is_none()
                && payload.working_path.is_none()
            {
                continue;
            }
            let key = format!("annotate-{}", editor.id);
            let (width, height) = editor.mapped_size(&self.config);
            let mut geometry = self
                .placement
                .geometry(&key)
                .cloned()
                .unwrap_or_else(|| WindowGeometry::new(0.0, 0.0, width, height));
            geometry.w = width;
            geometry.h = height;
            windows.push(
                WindowRecord::new(key, editor.title().to_string(), geometry)
                    .with_state(payload.to_value()),
            );
        }
        let active = self
            .active_key
            .clone()
            .filter(|key| windows.iter().any(|window| &window.key == key));
        WindowSession { windows, active }
    }

    fn pending_restore_payload(&self, editor_id: u64) -> Option<&AnnotateWindowPayload> {
        self.loads
            .get(&editor_id)
            .and_then(|pending| match &pending.kind {
                PendingLoadKind::Restore { payload, .. } => Some(payload.as_ref()),
                _ => None,
            })
    }

    fn arm_loading_clock(&mut self) {
        if self.editors.iter().any(|editor| editor.loading) && self.load_frame_ms.is_none() {
            self.load_frame_ms = Some(self.now_ms.saturating_add(tinshell_ui::loading::FRAME_MS));
        }
    }

    fn prepare_loading_interaction_ui(&mut self, editor_id: u64) {
        if self
            .image_drag
            .as_ref()
            .is_some_and(|drag| drag.editor_id == editor_id)
        {
            self.image_drag = None;
        }
        self.pending_drag_start = None;
        self.canvas_drag_press = false;
        self.close_dialogs_for(editor_id);
        self.arm_loading_clock();
    }

    /// Start one portal OpenFile prompt for an editor's footer name.
    pub fn request_image_picker(&mut self, editor_id: u64) -> bool {
        let Some(editor) = self.editors.iter().find(|editor| editor.id == editor_id) else {
            return false;
        };
        if editor.loading {
            return false;
        }
        self.spawn_prompt(
            editor_id,
            PromptKind::OpenImage,
            FileChooserPromptRequest::Open(OpenFileRequest::new(
                "",
                "Open image",
                image_chooser_filters(),
            )),
        )
    }

    /// Suggested file name for the save-as chooser.
    pub fn save_as_suggested_name(&self, editor_id: u64) -> Option<String> {
        let editor = self.editors.iter().find(|editor| editor.id == editor_id)?;
        let image = editor.image.as_ref()?;
        let animated = image.animation.is_some();
        let suffix = AnnotateConfig::from_store(&self.config).suffix;
        let target = editor
            .working_path
            .clone()
            .unwrap_or_else(|| export_path_for(&image.path, &suffix, animated));
        Some(
            target
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| {
                    if animated {
                        "annotated.gif".to_string()
                    } else {
                        "annotated.png".to_string()
                    }
                }),
        )
    }

    /// Start one portal SaveFile prompt for an editor's save-as action.
    pub fn request_save_as_chooser(&mut self, editor_id: u64) -> bool {
        let Some(editor) = self.editors.iter().find(|editor| editor.id == editor_id) else {
            return false;
        };
        if editor.loading {
            return false;
        }
        let Some(image) = editor.image.as_ref() else {
            return false;
        };
        let Some(current_name) = self.save_as_suggested_name(editor_id) else {
            return false;
        };
        let animated = image.animation.is_some();
        let mut request = SaveFileRequest::new(
            "",
            "save annotation as",
            current_name,
            save_chooser_filters(animated),
        );
        let suffix = AnnotateConfig::from_store(&self.config).suffix;
        let target = editor
            .working_path
            .clone()
            .unwrap_or_else(|| export_path_for(&image.path, &suffix, animated));
        if let Some(parent) = target
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            request = request.with_folder(parent.to_string_lossy().into_owned());
        }
        self.spawn_prompt(
            editor_id,
            PromptKind::SaveAs,
            FileChooserPromptRequest::Save(request),
        )
    }

    fn spawn_prompt(
        &mut self,
        editor_id: u64,
        kind: PromptKind,
        request: FileChooserPromptRequest,
    ) -> bool {
        if let Some(existing) = self
            .prompts
            .iter()
            .find(|task| task.editor_id == editor_id && task.kind == kind)
        {
            let _ = existing.prompt.focus_existing();
            return false;
        }
        let prompt = spawn_file_chooser_prompt(self.picker_bus_address.clone(), request, None);
        self.prompts.push(PendingFilePrompt {
            editor_id,
            kind,
            prompt,
        });
        true
    }

    fn cancel_prompts_for(&mut self, editor_id: u64) {
        let mut remaining = Vec::new();
        for task in self.prompts.drain(..) {
            if task.editor_id == editor_id {
                task.prompt.cancel();
            } else {
                remaining.push(task);
            }
        }
        self.prompts = remaining;
    }

    fn drain_prompts(&mut self) {
        if self.prompts.is_empty() {
            return;
        }
        let mut remaining = Vec::new();
        let mut results = Vec::new();
        for task in self.prompts.drain(..) {
            match task.prompt.poll() {
                Some(result) => results.push((task.editor_id, task.kind, result)),
                None => {
                    remaining.push(PendingFilePrompt {
                        editor_id: task.editor_id,
                        kind: task.kind,
                        prompt: task.prompt,
                    });
                }
            }
        }
        self.prompts = remaining;
        for (editor_id, kind, result) in results {
            match (kind, result) {
                (PromptKind::OpenImage, FileChooserPromptResult::Selected(path)) => {
                    self.drop_image_into(editor_id, std::slice::from_ref(&path));
                }
                (PromptKind::SaveAs, FileChooserPromptResult::Selected(path)) => {
                    self.finish_save_as(editor_id, PathBuf::from(path));
                }
                (_, FileChooserPromptResult::Cancelled) => {}
                (_, FileChooserPromptResult::Failed(error)) => {
                    self.logger.log(&format!("file prompt failed — {error}"));
                }
            }
        }
    }

    fn finish_save_as(&mut self, editor_id: u64, path: PathBuf) {
        let Some(index) = self
            .editors
            .iter()
            .position(|editor| editor.id == editor_id)
        else {
            return;
        };
        if self.editors[index].loading {
            return;
        }
        let result = self.editors[index].save_as(path, &self.config, self.effects.as_ref());
        if !result.ok {
            self.editors[index].set_flash("save failed");
        } else {
            self.assign_unique_title(index);
            self.mark_session_dirty();
        }
    }

    /// Poll finished background image decodes and apply them to editors.
    pub fn poll_loads(&mut self) {
        let ids: Vec<u64> = self.loads.keys().copied().collect();
        for id in ids {
            let Some(result) = self.loads.get(&id).and_then(|pending| pending.job.poll()) else {
                continue;
            };
            let Some(pending) = self.loads.remove(&id) else {
                continue;
            };
            let Some(index) = self.editors.iter().position(|editor| editor.id == id) else {
                continue;
            };
            match pending.kind {
                PendingLoadKind::Open { path } => {
                    let result = result.map(|(_, surface, animation)| (surface, animation));
                    self.editors[index].finish_loading(&path, result);
                    if self.editors[index].image.is_some() {
                        self.assign_unique_title(index);
                    }
                    self.mark_session_dirty();
                }
                PendingLoadKind::Paste { name } => match result {
                    Ok((_, surface, animation)) => {
                        self.editors[index].load_pasted_animation(surface, animation, &name);
                        self.mark_session_dirty();
                    }
                    Err(error) => {
                        self.logger.log(&format!("paste refused — {error}"));
                        self.editors[index].finish_transient_loading();
                        self.editors[index].set_flash("cannot paste image");
                        self.mark_session_dirty();
                    }
                },
                PendingLoadKind::Drop => match result {
                    Ok((path, surface, animation)) => {
                        self.editors[index]
                            .finish_replace_image_from_path(&path, surface, animation);
                        self.assign_unique_title(index);
                        self.mark_session_dirty();
                    }
                    Err(error) => {
                        self.logger.log(&format!("drop refused — {error}"));
                        self.editors[index].finish_transient_loading();
                        self.editors[index].set_flash(drop_error_flash(&error));
                        self.mark_session_dirty();
                    }
                },
                PendingLoadKind::Restore {
                    payload,
                    base,
                    title,
                    width,
                    reopen,
                } => match result {
                    Ok((path, surface, animation)) => {
                        self.editors[index].finish_loading(&path, Ok((surface, animation)));
                        self.editors[index].set_title_base(base);
                        self.editors[index].set_display_title(title);
                        self.editors[index].restore_snapshot(payload.as_ref(), width);
                        self.mark_session_dirty();
                    }
                    Err(error) => {
                        self.logger.log(&format!("restore load refused — {error}"));
                        let _ = self.remove_editor_at(index);
                        if reopen {
                            if !self.reopen_last_closed() {
                                self.open_empty();
                            }
                        } else {
                            self.write_session_now();
                        }
                    }
                },
            }
        }
        if !self.editors.iter().any(|editor| editor.loading) {
            self.load_frame_ms = None;
        }
    }

    fn advance_loading_frames(&mut self, now_ms: u64) {
        if !self.editors.iter().any(|editor| editor.loading) {
            self.load_frame_ms = None;
            return;
        }
        if self.load_frame_ms.is_none_or(|next| now_ms >= next) {
            for editor in &mut self.editors {
                if editor.loading {
                    editor.loading_frame =
                        (editor.loading_frame + 1) % tinshell_ui::loading::FRAME_COUNT;
                }
            }
            self.load_frame_ms = Some(now_ms.saturating_add(tinshell_ui::loading::FRAME_MS));
        }
    }

    /// Drive debounced snapshots and compositor geometry polling.
    pub fn tick(&mut self, now_ms: u64) {
        self.now_ms = now_ms;
        self.poll_loads();
        self.advance_loading_frames(now_ms);
        for editor in &mut self.editors {
            let (width, _) = editor.mapped_size(&self.config);
            editor.advance_popups(now_ms);
            editor.advance_flick(now_ms, width);
            editor.advance_animation(now_ms);
            editor.update_tooltip();
        }
        self.drain_prompts();
        self.placement
            .set_config(PlacementConfig::new(self.app_id(), "annotate-restore"));
        let tick = self.placement.tick(
            now_ms,
            self.placement_hypr.as_mut(),
            SESSION_POLL_MS,
            &self.placement_context,
        );
        if tick.dirty {
            self.mark_session_dirty();
        }
        let signature = self.session_signature();
        if self.last_session_hash != Some(signature) {
            let first = self.last_session_hash.is_none();
            self.last_session_hash = Some(signature);
            if !first && !self.session_dirty {
                self.mark_session_dirty();
            }
        }
        if self.session_dirty && self.session_write_at.is_some_and(|at| at <= now_ms) {
            if self.last_written_signature == Some(signature) {
                self.session_dirty = false;
                self.session_write_at = None;
            } else {
                self.write_session_now();
            }
        }
    }

    fn unique_title(&self, base: &str, exclude: Option<u64>) -> String {
        let used: Vec<String> = self
            .editors
            .iter()
            .filter(|editor| Some(editor.id) != exclude && !editor.is_torn_down())
            .map(|editor| editor.title().to_string())
            .collect();
        unique_title_from(&used, base)
    }

    fn assign_unique_title(&mut self, index: usize) {
        if index >= self.editors.len() {
            return;
        }
        let base = self.editors[index].base_title().to_string();
        let id = self.editors[index].id;
        let title = self.unique_title(&base, Some(id));
        self.editors[index].set_display_title(title);
    }

    fn allocate_restore_id(&mut self, key: &str) -> u64 {
        let parsed = key
            .strip_prefix("annotate-")
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|id| *id > 0 && self.editors.iter().all(|editor| editor.id != *id));
        let id = match parsed {
            Some(id) => id,
            None => {
                let mut candidate = self.next_id;
                while self.editors.iter().any(|editor| editor.id == candidate) {
                    candidate += 1;
                }
                candidate
            }
        };
        if id >= self.next_id {
            self.next_id = id + 1;
        }
        id
    }

    /// Restore recorded editors once. Missing images are pruned; saved
    /// placement clamps through the shared output and workspace context.
    pub fn restore_once(&mut self, now_ms: u64) {
        if self.restored_once {
            return;
        }
        self.restored_once = true;
        self.now_ms = now_ms;
        self.state.reload();
        self.refresh_placement_context();
        let session = self.state.windows();
        if session.windows.is_empty() {
            let _ = self.placement.restore_begin(
                Vec::new(),
                true,
                self.placement_hypr.as_mut(),
                &self.placement_context,
            );
            return;
        }
        let active = session.active.clone();
        let mut retained: Vec<(WindowRecord, AnnotateWindowPayload)> = Vec::new();
        let mut pruned = false;
        for record in session.windows {
            let Some(payload) = AnnotateWindowPayload::from_record(&record) else {
                pruned = true;
                continue;
            };
            if resolve_restore_image(&payload).is_some() {
                retained.push((record, payload));
            } else {
                pruned = true;
            }
        }
        if retained.is_empty() {
            let _ = self.placement.restore_begin(
                Vec::new(),
                true,
                self.placement_hypr.as_mut(),
                &self.placement_context,
            );
            if pruned {
                let empty = WindowSession::default();
                let _ = self.state.set_windows(&empty);
                let signature = self.session_signature();
                self.last_session_hash = Some(signature);
                self.last_written_signature = Some(signature);
            }
            return;
        }
        if self.workspace_context.is_none() {
            let (workspaces, current) = query_workspace_context();
            self.placement_context.workspaces = workspaces;
            self.placement_context.current_workspace = current;
        }
        self.placement
            .set_config(PlacementConfig::new(self.app_id(), "annotate-restore"));
        let mut used_titles: Vec<String> = Vec::new();
        let prepared: Vec<(WindowRecord, AnnotateWindowPayload, String, String)> = retained
            .into_iter()
            .map(|(record, payload)| {
                let base = payload
                    .title_base
                    .clone()
                    .filter(|title| !title.is_empty())
                    .unwrap_or_else(|| record.title.clone());
                let title = unique_title_from(&used_titles, &base);
                used_titles.push(title.clone());
                (record, payload, base, title)
            })
            .collect();
        let saved: Vec<PlacementWindow> = prepared
            .iter()
            .map(|(record, _, _, title)| {
                PlacementWindow::new(record.key.clone(), title.clone(), record.geometry.clone())
            })
            .collect();
        let _ = self.placement.restore_begin(
            saved,
            true,
            self.placement_hypr.as_mut(),
            &self.placement_context,
        );
        for (record, payload, base, title) in prepared {
            let Some((load_path, from_working)) = resolve_restore_image(&payload) else {
                pruned = true;
                continue;
            };
            let id = self.allocate_restore_id(&record.key);
            let mut payload = payload;
            if from_working {
                let path_text = load_path.to_string_lossy().into_owned();
                payload.source_path = Some(path_text.clone());
                payload.image_path = Some(path_text.clone());
                payload.working_path = Some(path_text);
                payload.strokes.clear();
                payload.redo_stack.clear();
                payload.undo_steps.clear();
                payload.redo_steps.clear();
                payload.dirty = false;
            }
            let job = match PendingImageLoad::spawn_path(id, load_path.clone()) {
                Ok(job) => job,
                Err(error) => {
                    self.logger.log(&format!("restore load refused — {error}"));
                    pruned = true;
                    continue;
                }
            };
            let width = payload.width.unwrap_or(record.geometry.w).max(1.0);
            let height = payload.height.unwrap_or(record.geometry.h).max(1.0);
            let mut editor = EditorWindow::new(id, &self.config, &mut self.state);
            editor.begin_loading(&load_path);
            editor.configure(width.round() as u32, height.round() as u32);
            editor.set_title_base(base.clone());
            editor.set_display_title(title.clone());
            editor.present();
            let key = format!("annotate-{id}");
            self.editors.push(editor);
            self.placement
                .track_window(&key, title.clone(), None, now_ms);
            if let Some(mut geometry) = self.placement.geometry(&key).cloned() {
                geometry.w = width;
                geometry.h = height;
                self.placement.set_geometry(key, geometry);
            } else {
                self.placement.set_geometry(
                    key,
                    WindowGeometry::new(record.geometry.x, record.geometry.y, width, height),
                );
            }
            self.prepare_loading_interaction_ui(id);
            self.loads.insert(
                id,
                PendingLoad {
                    job,
                    kind: PendingLoadKind::Restore {
                        payload: Box::new(payload),
                        base,
                        title,
                        width,
                        reopen: false,
                    },
                },
            );
            self.arm_loading_clock();
        }
        self.active_key = active.filter(|key| {
            self.editors
                .iter()
                .any(|editor| format!("annotate-{}", editor.id) == *key)
        });
        self.placement.restore_started(now_ms, SESSION_POLL_MS);
        if pruned || !self.editors.is_empty() {
            self.write_session_now();
        }
    }

    /// True when the last editor closed and the host should arm idle unload.
    pub fn take_unload_request(&mut self) -> bool {
        std::mem::take(&mut self.unload_requested)
    }

    /// Lazy lifecycle description for a resident host.
    pub fn lazy_spec() -> LazyAppSpec<Self> {
        LazyAppSpec::new("annotate", Self::mount_lazy, Self::unmount_lazy)
    }

    /// Resolve and open a named target through a lazy background decode, or
    /// open an empty editor for `None`.
    pub fn open_editor(&mut self, target: Option<&str>, cwd: Option<&Path>) -> Result<u64, String> {
        match target {
            Some(target) => {
                let current = cwd
                    .map(Path::to_path_buf)
                    .or_else(|| std::env::current_dir().ok())
                    .unwrap_or_else(|| self.env.paths.home.clone());
                let resolved = match resolve_target(target, &self.env.paths.home, &current) {
                    Ok(path) => path,
                    Err(reason) => {
                        self.logger.log(&format!("open refused — {reason}"));
                        return Err(reason);
                    }
                };
                Ok(self.create_loading_editor(resolved))
            }
            None => Ok(self.open_empty()),
        }
    }

    /// Open an editor for an already resolved image path, decoding synchronously.
    pub fn open_resolved(&mut self, path: &Path) -> u64 {
        self.create_editor(Some(path.to_path_buf()))
    }

    /// Open an empty editor window.
    pub fn open_empty(&mut self) -> u64 {
        self.create_editor(None)
    }

    /// Reopen the newest closed editor, or open a blank editor when none remain.
    pub fn reopen_or_blank(&mut self) {
        if !self.restored_once {
            self.restore_once(self.now_ms);
        }
        if !self.reopen_last_closed() {
            self.open_empty();
        }
    }

    /// Pop the newest restorable closed editor, register its placement rule on
    /// the saved workspace, map it there and focus that workspace.
    pub fn reopen_last_closed(&mut self) -> bool {
        self.state.reload();
        let mut stack = self.state.closed();
        while !stack.is_empty() {
            let entry = stack.remove(0);
            let _ = self.state.set_closed(&stack);
            let Some((load_path, from_working)) = resolve_restore_image(&entry.state) else {
                continue;
            };
            let mut payload = entry.state;
            if from_working {
                let path_text = load_path.to_string_lossy().into_owned();
                payload.source_path = Some(path_text.clone());
                payload.image_path = Some(path_text.clone());
                payload.working_path = Some(path_text);
                payload.strokes.clear();
                payload.redo_stack.clear();
                payload.undo_steps.clear();
                payload.redo_steps.clear();
                payload.dirty = false;
            }
            let id = self.allocate_restore_id(entry.key.as_deref().unwrap_or("annotate-0"));
            let geometry = entry.geometry.unwrap_or_else(|| {
                let width = payload.width.unwrap_or(630.0);
                let height = payload.height.unwrap_or(450.0);
                WindowGeometry::new(0.0, 0.0, width, height)
            });
            let width = payload.width.unwrap_or(geometry.w).max(1.0);
            let height = payload.height.unwrap_or(geometry.h).max(1.0);
            let base = payload
                .title_base
                .clone()
                .filter(|title| !title.is_empty())
                .unwrap_or_else(|| {
                    load_path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "annotate".to_string())
                });
            let title = self.unique_title(&base, Some(id));
            let job = match PendingImageLoad::spawn_path(id, load_path.clone()) {
                Ok(job) => job,
                Err(error) => {
                    self.logger.log(&format!("restore load refused — {error}"));
                    continue;
                }
            };
            let mut editor = EditorWindow::new(id, &self.config, &mut self.state);
            editor.begin_loading(&load_path);
            editor.configure(width.round() as u32, height.round() as u32);
            editor.set_title_base(base.clone());
            editor.set_display_title(title.clone());

            let key = format!("annotate-{id}");
            self.placement
                .set_config(PlacementConfig::new(self.app_id(), "annotate-restore"));
            let mut context = self.placement_context.clone();
            if self.workspace_context.is_none() {
                context.populate_from_hypr(self.placement_hypr.as_mut());
            }
            let context = with_saved_workspaces(context, std::slice::from_ref(&geometry));
            let resolved = resolve_placement(&geometry, &context);
            let seq = self.placement.next_rule_seq();
            let config = self.placement.config().clone();
            let window =
                PlacementWindow::new(key.clone(), title.clone(), resolved.geometry.clone());
            let name = unique_restore_rule_name(&config.rule_prefix, seq);
            let code = map_rule_code_named(&name, &window, &config);
            let _ = self.placement_hypr.eval(&code);
            if let Some(workspace) = resolved.geometry.workspace_id {
                let _ = self
                    .placement_hypr
                    .dispatch(&workspace_focus_dispatch(workspace));
            }
            editor.present();
            self.editors.push(editor);
            self.placement
                .track_window(&key, title.clone(), None, self.now_ms);
            let mut placed = resolved.geometry;
            placed.w = width;
            placed.h = height;
            self.placement.set_geometry(key.clone(), placed);
            self.prepare_loading_interaction_ui(id);
            self.loads.insert(
                id,
                PendingLoad {
                    job,
                    kind: PendingLoadKind::Restore {
                        payload: Box::new(payload),
                        base,
                        title,
                        width,
                        reopen: true,
                    },
                },
            );
            self.arm_loading_clock();
            self.active_key = Some(key);
            self.mark_session_dirty();
            return true;
        }
        false
    }

    fn create_editor(&mut self, path: Option<PathBuf>) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let mut editor = EditorWindow::new(id, &self.config, &mut self.state);
        editor.load(path.as_deref());
        self.register_editor(editor)
    }

    fn create_loading_editor(&mut self, path: PathBuf) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let mut editor = EditorWindow::new(id, &self.config, &mut self.state);
        editor.begin_loading(&path);
        let id = self.register_editor(editor);
        self.prepare_loading_interaction_ui(id);
        match PendingImageLoad::spawn_path(id, path.clone()) {
            Ok(job) => {
                self.loads.insert(
                    id,
                    PendingLoad {
                        job,
                        kind: PendingLoadKind::Open { path },
                    },
                );
                self.arm_loading_clock();
            }
            Err(error) => {
                if let Some(index) = self.editors.iter().position(|editor| editor.id == id) {
                    self.editors[index].finish_loading(&path, Err(error));
                }
                if !self.editors.iter().any(|editor| editor.loading) {
                    self.load_frame_ms = None;
                }
            }
        }
        id
    }

    fn register_editor(&mut self, mut editor: EditorWindow) -> u64 {
        let id = editor.id;
        let base = editor.base_title().to_string();
        let title = self.unique_title(&base, Some(id));
        editor.set_display_title(title.clone());
        let slot = self.cascade_slot;
        self.editors.push(editor);
        let key = format!("annotate-{id}");
        self.placement.track_window(&key, title, None, self.now_ms);
        self.active_key = Some(key);
        self.pending.push_back(PendingPlacement {
            editor_id: id,
            slot,
        });
        self.cascade_slot += 1;
        self.mark_session_dirty();
        id
    }

    pub fn editor_count(&self) -> usize {
        self.editors.len()
    }

    pub fn editor(&self, id: u64) -> Option<&EditorWindow> {
        self.editors.iter().find(|editor| editor.id == id)
    }

    pub fn editor_mut(&mut self, id: u64) -> Option<&mut EditorWindow> {
        self.editors.iter_mut().find(|editor| editor.id == id)
    }

    /// The most recently opened editor, which a save request acts on.
    pub fn newest(&self) -> Option<&EditorWindow> {
        self.editors.last()
    }

    pub fn newest_mut(&mut self) -> Option<&mut EditorWindow> {
        self.editors.last_mut()
    }

    pub fn pending_placements(&self) -> usize {
        self.pending.len()
    }

    /// Replace the compositor placement source for tests and custom hosts.
    pub fn set_hypr_source(&mut self, source: Box<dyn HyprSource>) {
        self.hypr_source = Some(source);
    }

    /// Run one control click on an editor and apply colour history updates.
    pub fn click_control(
        &mut self,
        editor_id: u64,
        control: tinshell_ui::WidgetId,
    ) -> Option<EditorAction> {
        let index = self
            .editors
            .iter()
            .position(|editor| editor.id == editor_id)?;
        if self.editors[index].loading {
            return None;
        }
        self.editors[index].clock_ms = self.now_ms;
        let mut editor = self.editors.remove(index);
        let action = editor.click_control(control, &mut self.config, &mut self.state);
        self.editors.insert(index, editor);
        self.mark_session_dirty();
        Some(action)
    }

    /// Open the custom-colour dialog for one editor.
    pub fn open_colour_dialog(&mut self, editor_id: u64) -> bool {
        let Some(editor) = self.editors.iter().find(|editor| editor.id == editor_id) else {
            return false;
        };
        if editor.loading {
            return false;
        }
        let dialog = ColourDialog::new(editor);
        self.remove_colour_dialog(editor_id);
        self.colour_dialogs.push(dialog);
        true
    }

    fn remove_colour_dialog(&mut self, editor_id: u64) {
        if let Some(index) = self
            .colour_dialogs
            .iter()
            .position(|dialog| dialog.editor_id == editor_id)
        {
            let mut dialog = self.colour_dialogs.remove(index);
            dialog.close();
        }
    }

    fn close_dialogs_for(&mut self, editor_id: u64) {
        self.cancel_prompts_for(editor_id);
        self.remove_colour_dialog(editor_id);
    }

    /// Apply a custom colour picked from the colour dialog.
    pub fn apply_custom_colour(&mut self, editor_id: u64, colour: &str) -> bool {
        let Some(index) = self
            .editors
            .iter()
            .position(|editor| editor.id == editor_id)
        else {
            return false;
        };
        if self.editors[index].loading {
            return false;
        }
        let mut editor = self.editors.remove(index);
        editor.apply_custom_colour(colour, &mut self.config, &mut self.state);
        self.editors.insert(index, editor);
        self.mark_session_dirty();
        true
    }

    /// Save the most recently opened editor.
    pub fn save_newest(&mut self, effects: &dyn SideEffects) -> Option<SaveResult> {
        let result = {
            let editor = self.editors.last_mut()?;
            editor.save(&self.config, effects)
        };
        self.mark_session_dirty();
        Some(result)
    }

    /// Copy the most recently opened editor image to the clipboard.
    pub fn copy_newest(&mut self, paths: &Paths, effects: &dyn SideEffects) -> Option<SaveResult> {
        let editor = self.editors.last_mut()?;
        Some(editor.copy_image(paths, effects))
    }

    /// Paste a clipboard image into an editor as an in-memory document,
    /// replacing its current image and clearing annotations and history.
    pub fn paste_image_into(&mut self, editor_id: u64) {
        let Some(index) = self
            .editors
            .iter()
            .position(|editor| editor.id == editor_id)
        else {
            return;
        };
        if self.editors[index].loading {
            return;
        }
        let pasted = match self.clipboard.read_pasted_image() {
            Ok(Some(pasted)) => pasted,
            Ok(None) => {
                self.editors[index].set_flash("nothing to paste");
                return;
            }
            Err(error) => {
                self.logger.log(&format!("paste refused — {error}"));
                self.editors[index].set_flash("paste failed");
                return;
            }
        };
        let name = pasted.name;
        self.editors[index].begin_transient_loading();
        self.prepare_loading_interaction_ui(editor_id);
        match PendingImageLoad::spawn_bytes(editor_id, name.clone(), pasted.bytes) {
            Ok(job) => {
                self.loads.remove(&editor_id);
                self.loads.insert(
                    editor_id,
                    PendingLoad {
                        job,
                        kind: PendingLoadKind::Paste { name },
                    },
                );
                self.arm_loading_clock();
            }
            Err(error) => {
                self.logger.log(&format!("paste refused — {error}"));
                if let Some(index) = self.editors.iter().position(|e| e.id == editor_id) {
                    self.editors[index].finish_transient_loading();
                    self.editors[index].set_flash("cannot paste image");
                }
                if !self.editors.iter().any(|editor| editor.loading) {
                    self.load_frame_ms = None;
                }
            }
        }
    }

    /// Replace one editor's image from dropped paths as an undoable step.
    /// Non-image paths are refused without changing the document.
    pub fn drop_image_into(&mut self, editor_id: u64, paths: &[String]) {
        let Some(index) = self
            .editors
            .iter()
            .position(|editor| editor.id == editor_id)
        else {
            return;
        };
        if self.editors[index].loading {
            return;
        }
        if paths.is_empty() {
            let error = "not an image";
            self.logger.log(&format!("drop refused — {error}"));
            self.editors[index].set_flash(drop_error_flash(error));
            return;
        }
        let paths = paths.to_vec();
        self.editors[index].begin_transient_loading();
        self.prepare_loading_interaction_ui(editor_id);
        match PendingImageLoad::spawn_paths(editor_id, paths) {
            Ok(job) => {
                self.loads.remove(&editor_id);
                self.loads.insert(
                    editor_id,
                    PendingLoad {
                        job,
                        kind: PendingLoadKind::Drop,
                    },
                );
                self.arm_loading_clock();
            }
            Err(error) => {
                self.logger.log(&format!("drop refused — {error}"));
                if let Some(index) = self.editors.iter().position(|e| e.id == editor_id) {
                    self.editors[index].finish_transient_loading();
                    self.editors[index].set_flash(drop_error_flash(&error));
                }
                if !self.editors.iter().any(|editor| editor.loading) {
                    self.load_frame_ms = None;
                }
            }
        }
    }

    fn apply_editor_action(&mut self, editor_id: u64, action: EditorAction) {
        let Some(index) = self
            .editors
            .iter()
            .position(|editor| editor.id == editor_id)
        else {
            return;
        };
        if self.editors[index].loading {
            return;
        }
        match action {
            EditorAction::Save => {
                let _ = self.editors[index].save(&self.config, self.effects.as_ref());
                self.mark_session_dirty();
            }
            EditorAction::Copy => {
                let _ = self.editors[index].copy_image(&self.env.paths, self.effects.as_ref());
            }
            EditorAction::SaveAs => {
                self.request_save_as_chooser(editor_id);
            }
            EditorAction::PickFile => {
                self.request_image_picker(editor_id);
            }
            EditorAction::PickCustomColour => {
                self.open_colour_dialog(editor_id);
            }
            EditorAction::ColourSelected(_) | EditorAction::None => {}
        }
    }

    /// Close one editor by id as an explicit user close. Returns true when the
    /// registry is now empty.
    pub fn close_editor(&mut self, id: u64) -> bool {
        self.close_editor_with_mode(id, CloseMode::User)
    }

    /// Close one editor using the shared close contract: user closes remove
    /// the session record, unmount and restart closes preserve it.
    pub fn close_editor_with_mode(&mut self, id: u64, mode: CloseMode) -> bool {
        let Some(index) = self.editors.iter().position(|editor| editor.id == id) else {
            return self.editors.is_empty();
        };
        let snapshot = if mode.removes_record() && !self.editors[index].is_torn_down() {
            Some({
                let (width, height) = self.editors[index].mapped_size(&self.config);
                let mut payload = self.editors[index].snapshot_payload(&self.config);
                if payload.width.is_none() {
                    payload.width = Some(width);
                }
                if payload.height.is_none() {
                    payload.height = Some(height);
                }
                payload
            })
        } else {
            None
        };
        let key_before = format!("annotate-{id}");
        if mode.preserves_record() {
            self.write_session_now();
        }
        let (key, removed_geometry) = self.remove_editor_at(index);
        if mode.removes_record() {
            if let Some(payload) = snapshot {
                let geometry = removed_geometry.unwrap_or_else(|| {
                    let width = payload.width.unwrap_or(630.0);
                    let height = payload.height.unwrap_or(450.0);
                    WindowGeometry::new(0.0, 0.0, width, height)
                });
                self.record_closed(&key_before, payload, Some(geometry));
            }
            self.write_session_now();
        } else if self.active_key.as_deref() == Some(&key) {
            self.active_key = self
                .editors
                .last()
                .map(|editor| format!("annotate-{}", editor.id));
        }
        if self.editors.is_empty() {
            self.cascade_slot = 0;
            self.pending.clear();
            self.unload_requested = true;
            true
        } else {
            false
        }
    }

    /// Record a user close at the top of the reopen stack. In-memory or empty
    /// documents have no backing image path and are skipped.
    fn record_closed(
        &mut self,
        key: &str,
        payload: AnnotateWindowPayload,
        geometry: Option<WindowGeometry>,
    ) {
        if payload.source_path.is_none()
            && payload.image_path.is_none()
            && payload.working_path.is_none()
        {
            return;
        }
        let mut stack = self.state.closed();
        stack.retain(|entry| entry.key.as_deref() != Some(key));
        stack.insert(
            0,
            AnnotateClosedWindow {
                key: Some(key.to_string()),
                state: payload,
                geometry,
            },
        );
        stack.truncate(CLOSED_STACK_MAX);
        let _ = self.state.set_closed(&stack);
    }

    fn remove_editor_at(&mut self, index: usize) -> (String, Option<WindowGeometry>) {
        let id = self.editors[index].id;
        let key = format!("annotate-{id}");
        self.close_dialogs_for(id);
        self.loads.remove(&id);
        let mut editor = self.editors.remove(index);
        editor.teardown(&mut self.config);
        if !self.editors.iter().any(|editor| editor.loading) {
            self.load_frame_ms = None;
        }
        let geometry = self.untrack_placement(&key);
        if self.active_key.as_deref() == Some(&key) {
            self.active_key = self
                .editors
                .last()
                .map(|editor| format!("annotate-{}", editor.id));
        }
        (key, geometry)
    }

    fn untrack_placement(&mut self, key: &str) -> Option<WindowGeometry> {
        if self.placement.address_for(key).is_some() {
            return self
                .placement
                .untrack_window(key, self.placement_hypr.as_mut());
        }
        let entries: std::collections::BTreeMap<String, WindowGeometry> =
            self.placement.entries().into_iter().collect();
        let removed = entries.get(key).cloned();
        let active: Vec<(String, String, Option<WindowGeometry>)> = self
            .editors
            .iter()
            .map(|editor| {
                let key = format!("annotate-{}", editor.id);
                let geometry = entries.get(&key).cloned();
                (key, editor.title().to_string(), geometry)
            })
            .collect();
        let config = self.placement.config().clone();
        self.placement = PlacementTracker::new(config);
        for (candidate, title, geometry) in active {
            if let Some(geometry) = geometry {
                self.placement.set_geometry(candidate.clone(), geometry);
            }
            self.placement
                .track_window(&candidate, title, None, self.now_ms);
        }
        removed
    }

    fn colour_dialog_event(&mut self, editor_id: u64, event: &WindowEvent) {
        let Some(index) = self
            .colour_dialogs
            .iter()
            .position(|dialog| dialog.editor_id == editor_id)
        else {
            return;
        };
        let action = match event {
            WindowEvent::Configure { width, height, .. } => {
                self.colour_dialogs[index].configure(*width, *height);
                ColourAction::None
            }
            WindowEvent::Close(_) => ColourAction::Cancel,
            WindowEvent::Key {
                keysym,
                utf8,
                pressed: true,
                modifiers,
                ..
            } => {
                let mods = Modifiers {
                    shift: modifiers.shift,
                    ctrl: modifiers.ctrl,
                    alt: modifiers.alt,
                    super_key: modifiers.super_key,
                };
                if !mods.ctrl
                    && !mods.alt
                    && !mods.super_key
                    && let Some(text) = utf8.as_deref()
                    && text.chars().count() > 1
                    && text.chars().all(|ch| !ch.is_control())
                {
                    self.colour_dialogs[index].insert_text(text);
                    ColourAction::None
                } else {
                    let key = utf8
                        .as_deref()
                        .and_then(|text| text.chars().next())
                        .filter(|ch| !ch.is_control())
                        .map(Key::Character)
                        .or_else(|| keysym.and_then(Key::from_keysym));
                    match key {
                        Some(key) => self.colour_dialogs[index].handle_key(key, mods, self.now_ms),
                        None => ColourAction::None,
                    }
                }
            }
            WindowEvent::Pointer { kind, x, y, .. } => {
                self.colour_dialogs[index].handle_pointer(*kind, *x, *y, self.now_ms)
            }
            _ => ColourAction::None,
        };
        match action {
            ColourAction::None => {}
            ColourAction::Cancel => self.remove_colour_dialog(editor_id),
            ColourAction::Pick(colour) => {
                self.remove_colour_dialog(editor_id);
                self.apply_custom_colour(editor_id, &colour);
            }
        }
    }

    /// Close every open editor as explicit user closes.
    pub fn close_editors(&mut self) {
        let ids: Vec<u64> = self.editors.iter().map(|editor| editor.id).collect();
        for id in ids {
            self.close_editor(id);
        }
        self.write_session_now();
    }

    /// Present each queued editor at its cascade slot through `source`.
    /// Membership is checked before the compositor calls and presenting, so a
    /// close during rule registration leaves no stale entry or zombie window.
    pub fn place_pending(&mut self, source: &dyn HyprSource) {
        while let Some(task) = self.pending.pop_front() {
            if !self
                .editors
                .iter()
                .any(|editor| editor.id == task.editor_id)
            {
                continue;
            }
            let size = self
                .editors
                .iter()
                .find(|editor| editor.id == task.editor_id)
                .map(|editor| editor.mapped_size(&self.config))
                .unwrap_or((630.0, 450.0));
            let monitors = source
                .monitors_json()
                .and_then(|text| monitor_box_from_json(&text));
            let mut placed_at: Option<(i64, i64)> = None;
            if let Some(monitor) = monitors {
                let target = cascade_target(task.slot, monitor, size);
                placed_at = Some(target);
                let app_id = self.env.identity.app_id(WindowAppId::Annotate);
                let code = cascade_rule_code(task.slot, monotonic_micros(), &app_id, size, target);
                if let Err(error) = source.eval_rule(&code) {
                    self.logger
                        .log(&format!("cascade rule rejected: {}", error.trim()));
                }
            }
            if let Some(editor) = self
                .editors
                .iter_mut()
                .find(|editor| editor.id == task.editor_id)
            {
                editor.present();
            }
            if let Some((x, y)) = placed_at {
                let key = format!("annotate-{}", task.editor_id);
                let geometry = WindowGeometry::new(x as f64, y as f64, size.0, size.1);
                self.placement.set_geometry(key, geometry);
                self.mark_session_dirty();
            }
        }
    }
}

impl WindowApplication for AnnotateApp {
    fn window_bindings(&self) -> Vec<WindowBinding> {
        let identity = self.env.identity.window_identity();
        let mut bindings: Vec<WindowBinding> = self
            .editors
            .iter()
            .filter(|editor| !editor.is_torn_down())
            .map(|editor| {
                WindowBinding::new(
                    format!("annotate-{}", editor.id),
                    editor.window_spec(identity),
                )
            })
            .collect();
        for dialog in &self.colour_dialogs {
            bindings.push(WindowBinding::new(
                dialog.window_key(),
                dialog.window_spec(identity),
            ));
        }
        bindings
    }

    fn pointer_cursor(&self, key: &str, x: f64, y: f64) -> tinshell_ui::CursorRole {
        let default = tinshell_ui::CursorRole::Default;
        if let Some(id) = key
            .strip_prefix("annotate-colour-")
            .and_then(|value| value.parse::<u64>().ok())
        {
            return self
                .colour_dialogs
                .iter()
                .find(|dialog| dialog.editor_id == id)
                .map(|dialog| dialog.pointer_cursor(x, y))
                .unwrap_or(default);
        }
        let Some(id) = key
            .strip_prefix("annotate-")
            .and_then(|value| value.parse::<u64>().ok())
        else {
            return default;
        };
        let Some(editor) = self.editors.iter().find(|editor| editor.id == id) else {
            return default;
        };
        if editor.loading {
            return tinshell_ui::CursorRole::Default;
        }
        let (width, height) = editor.mapped_size(&self.config);
        let point = tinshell_draw::Point::new(x, y);
        let hit_map = editor.hit_map(width, height);
        if editor.mode == ToolMode::Cursor && hit_map.hit(point) == Some(ids::CANVAS) {
            return if self
                .image_drag
                .as_ref()
                .is_some_and(|drag| drag.editor_id == id)
            {
                tinshell_ui::CursorRole::Grabbing
            } else {
                tinshell_ui::CursorRole::Grab
            };
        }
        hit_map.cursor_at(point)
    }

    fn window_event(&mut self, key: &str, event: &WindowEvent) {
        if key.starts_with("annotate-colour-") {
            if let Some(id) = key
                .strip_prefix("annotate-colour-")
                .and_then(|value| value.parse::<u64>().ok())
            {
                self.colour_dialog_event(id, event);
            }
            return;
        }
        let Some(id) = key
            .strip_prefix("annotate-")
            .and_then(|value| value.parse::<u64>().ok())
        else {
            return;
        };
        let Some(index) = self.editors.iter().position(|editor| editor.id == id) else {
            return;
        };
        self.editors[index].clock_ms = self.now_ms;
        if self.editors[index].loading {
            self.handle_loading_editor_event(id, index, event);
            return;
        }
        self.mark_session_dirty();
        if matches!(
            event,
            WindowEvent::Key { pressed: true, .. }
                | WindowEvent::Pointer {
                    kind: PointerKind::Press(_),
                    ..
                }
                | WindowEvent::Touch {
                    phase: tinshell_app::TouchPhase::Down,
                    ..
                }
        ) {
            self.editors[index].cancel_flick();
        }
        match event {
            WindowEvent::Configure { width, height, .. } => {
                self.editors[index].configure(*width, *height);
            }
            WindowEvent::Close(_) => {
                self.close_editor(id);
            }
            WindowEvent::Focus { focused, .. } => {
                if *focused {
                    self.active_key = Some(format!("annotate-{id}"));
                    for (other, editor) in self.editors.iter_mut().enumerate() {
                        if other != index {
                            editor.set_window_focused(false, self.now_ms);
                            editor.clear_tooltip();
                        }
                    }
                } else {
                    self.editors[index].clear_tooltip();
                }
                self.editors[index].set_window_focused(*focused, self.now_ms);
            }
            WindowEvent::Key {
                keysym,
                utf8,
                pressed: true,
                modifiers,
                ..
            } => {
                self.handle_editor_key_event(id, index, *keysym, utf8.as_deref(), modifiers);
            }
            WindowEvent::Pointer {
                kind,
                x,
                y,
                modifiers,
                serial,
                ..
            } => {
                self.handle_editor_pointer_event(id, index, *kind, *x, *y, modifiers, *serial);
            }
            WindowEvent::DndDrop { paths, .. } => {
                self.pending_drag_start = None;
                self.image_drag = None;
                self.canvas_drag_press = false;
                self.drop_image_into(id, paths);
            }
            WindowEvent::DragSourceFinished { .. } => {
                self.pending_drag_start = None;
                self.image_drag = None;
            }
            WindowEvent::DndEnter { .. }
            | WindowEvent::DndMotion { .. }
            | WindowEvent::DndLeave { .. } => {}
            WindowEvent::Touch { .. } | WindowEvent::Key { .. } => {}
        }
    }

    fn take_drag_start(&mut self) -> Option<DragStartRequest> {
        self.pending_drag_start.take()
    }

    fn drag_start_failed(&mut self) {
        self.pending_drag_start = None;
        self.image_drag = None;
        self.canvas_drag_press = false;
    }

    fn output_event(&mut self, event: &OutputEvent) {
        if event.change == tinshell_app::event::OutputChange::Removed {
            self.outputs.retain(|output| output.id != event.output.id);
        } else if let Some(existing) = self
            .outputs
            .iter_mut()
            .find(|output| output.id == event.output.id)
        {
            *existing = event.output.clone();
        } else {
            self.outputs.push(event.output.clone());
        }
        self.refresh_placement_context();
    }

    fn render_window(
        &mut self,
        key: &str,
        _width: u32,
        _height: u32,
        scale: f64,
    ) -> Result<ImageSurface, String> {
        if let Some(editor_id) = key
            .strip_prefix("annotate-colour-")
            .and_then(|value| value.parse::<u64>().ok())
        {
            let dialog = self
                .colour_dialogs
                .iter()
                .find(|dialog| dialog.editor_id == editor_id)
                .ok_or_else(|| format!("annotate colour dialog '{key}' is not open"))?;
            return dialog
                .render(scale, &self.config)
                .map_err(|error| error.to_string());
        }
        let id = key
            .strip_prefix("annotate-")
            .and_then(|value| value.parse::<u64>().ok())
            .ok_or_else(|| format!("bad annotate window key '{key}'"))?;
        let index = self
            .editors
            .iter()
            .position(|editor| editor.id == id)
            .ok_or_else(|| format!("annotate window '{key}' is not open"))?;
        let (width, height) = self.editors[index].mapped_size(&self.config);
        let (editors, config) = (&mut self.editors, &self.config);
        editors[index]
            .render(width, height, scale, config)
            .map_err(|error| error.to_string())
    }
}

impl ConfigApp for AnnotateApp {
    fn config_store(&self) -> &ConfigStore {
        &self.config
    }

    fn config_store_mut(&mut self) -> &mut ConfigStore {
        &mut self.config
    }
}

#[cfg(test)]
#[path = "app_tests.rs"]
mod tests;
