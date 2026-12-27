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
    ///
    /// Membership is checked before the compositor calls and again before
    /// presenting, so closing an editor while its rule is being registered
    /// leaves neither a stale registry entry nor a zombie window.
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
                if !modifiers.ctrl
                    && !modifiers.alt
                    && !modifiers.super_key
                    && let Some(text) = utf8.as_deref()
                    && text.chars().count() > 1
                    && text.chars().all(|ch| !ch.is_control())
                    && self.editors[index].text_popover.is_some()
                {
                    self.editors[index].text_push_str(text);
                    return;
                }
                let key = utf8
                    .as_deref()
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
            WindowEvent::Pointer {
                kind,
                x,
                y,
                modifiers,
                serial,
                ..
            } => {
                let (width, height) = self.editors[index].mapped_size(&self.config);
                match kind {
                    PointerKind::Motion | PointerKind::Enter => {
                        if let Some(drag) =
                            self.image_drag.as_ref().filter(|drag| drag.editor_id == id)
                        {
                            if !drag.started {
                                let dx = *x - drag.start_x;
                                let dy = *y - drag.start_y;
                                if dx * dx + dy * dy
                                    >= IMAGE_DRAG_THRESHOLD_PX * IMAGE_DRAG_THRESHOLD_PX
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
                        self.editors[index].pointer_move(*x, *y, width, height);
                        self.editors[index].drag_to(*x, *y, width, height);
                        if self.editors[index].pressed == Some(ids::WIDTH_SLIDER) {
                            self.editors[index].drag_width_slider(
                                *x,
                                width,
                                height,
                                &mut self.config,
                            );
                        }
                    }
                    PointerKind::Leave => self.editors[index].pointer_leave(),
                    PointerKind::Press(button) if *button == 0x110 => {
                        self.image_drag = None;
                        self.pending_drag_start = None;
                        self.canvas_drag_press = false;
                        self.editors[index].click_pressed();
                        if let Some(target) =
                            self.editors[index].pointer_down(*x, *y, width, height)
                        {
                            match target {
                                ids::CANVAS => {
                                    let drag_gesture = modifiers.ctrl
                                        || self.editors[index].mode == ToolMode::Cursor;
                                    if drag_gesture {
                                        self.canvas_drag_press = true;
                                        if let Some(path) = self.editors[index].drag_source_path() {
                                            self.image_drag = Some(ImageDragSource {
                                                editor_id: id,
                                                serial: serial.unwrap_or(0),
                                                start_x: *x,
                                                start_y: *y,
                                                path: path.to_string_lossy().into_owned(),
                                                started: false,
                                            });
                                        }
                                    } else {
                                        self.editors[index].drag_begin(
                                            *x,
                                            *y,
                                            width,
                                            height,
                                            &self.config,
                                        );
                                    }
                                }
                                ids::WIDTH_SLIDER => {
                                    self.editors[index].drag_width_slider(
                                        *x,
                                        width,
                                        height,
                                        &mut self.config,
                                    );
                                }
                                _ => {}
                            }
                        }
                    }
                    PointerKind::Release(button) if *button == 0x110 => {
                        let active_image_drag =
                            self.image_drag.take().filter(|drag| drag.editor_id == id);
                        let canvas_drag_press = std::mem::take(&mut self.canvas_drag_press);
                        let released = self.editors[index].pointer_up(*x, *y, width, height);
                        self.editors[index].drag_end();
                        if active_image_drag.is_some() || canvas_drag_press {
                            self.pending_drag_start = None;
                        } else if released == Some(ids::CANVAS) {
                            self.editors[index].click_released(
                                *x,
                                *y,
                                width,
                                height,
                                &mut self.config,
                            );
                        } else if let Some(target) = released
                            && let Some(action) = self.click_control(id, target)
                        {
                            self.apply_editor_action(id, action);
                        }
                    }
                    PointerKind::Axis { dy, .. } => {
                        self.editors[index].cancel_flick();
                        self.editors[index].scroll_tools(*dy, width);
                    }
                    PointerKind::ScrollAxis {
                        dx,
                        dy,
                        source,
                        stop,
                        timestamp_ms,
                    } => {
                        self.editors[index].flick_scroll_tools(
                            *dx,
                            *dy,
                            map_axis_source(*source),
                            *stop,
                            *timestamp_ms,
                            width,
                        );
                    }
                    PointerKind::Press(_) | PointerKind::Release(_) => {}
                }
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
mod tests {
    use super::*;
    use crate::clipboard::{FakeImageClipboard, PastedImage};
    use crate::tools::Stroke;
    use std::cell::RefCell;
    use std::sync::{Arc, Mutex};

    struct FakeHypr {
        monitors: Option<String>,
        eval_error: Option<String>,
        codes: RefCell<Vec<String>>,
    }

    impl HyprSource for FakeHypr {
        fn monitors_json(&self) -> Option<String> {
            self.monitors.clone()
        }

        fn eval_rule(&self, code: &str) -> Result<(), String> {
            self.codes.borrow_mut().push(code.to_string());
            match &self.eval_error {
                Some(error) => Err(error.clone()),
                None => Ok(()),
            }
        }
    }

    #[derive(Default)]
    struct Recorded {
        notified: Vec<PathBuf>,
        copied_images: Vec<PathBuf>,
        copied_texts: Vec<String>,
    }

    struct FakeEffects(Arc<Mutex<Recorded>>);

    impl SideEffects for FakeEffects {
        fn notify_saved(&self, path: &Path) {
            self.0.lock().unwrap().notified.push(path.to_path_buf());
        }

        fn copy_image_file(&self, path: &Path) {
            self.0
                .lock()
                .unwrap()
                .copied_images
                .push(path.to_path_buf());
        }

        fn copy_text(&self, text: &str) {
            self.0.lock().unwrap().copied_texts.push(text.to_string());
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-annotate-app-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn env(dir: &Path) -> AppEnv {
        std::fs::create_dir_all(dir.join("runtime")).unwrap();
        let map = tinshell_paths::MapEnv::new()
            .with("HOME", dir.join("home").to_string_lossy())
            .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
            .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
            .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
            .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
            .with("XDG_RUNTIME_DIR", dir.join("runtime").to_string_lossy())
            .with("TINSHELL_DEV", "1")
            .with("TINSHELL_VAR_DIR", dir.join("var").to_string_lossy())
            .with("TINSHELL_RUN_DIR", dir.join("run").to_string_lossy())
            .with(
                "TINSHELL_GREETER_DIR",
                dir.join("greeter").to_string_lossy(),
            )
            .with("TINSHELL_SPLASH_DIR", dir.join("splash").to_string_lossy())
            .with(
                "TINSHELL_CRASH_LOG",
                dir.join("crash.log").to_string_lossy(),
            );
        AppEnv {
            identity: tinshell_app::AppIdentity::development("annotate", "annotate"),
            paths: Paths::resolve(&map).unwrap(),
        }
    }

    fn fixture(dir: &Path, name: &str) -> PathBuf {
        let bytes = tinshell_ui::HeadlessSurface::render_png(
            tinshell_ui::RenderTarget::new(24.0, 12.0, 1.0),
            |canvas| {
                canvas.fill_rect(
                    tinshell_draw::Rect::new(0.0, 0.0, 24.0, 12.0),
                    tinshell_draw::Paint::from_rgb8(10, 20, 30, 1.0),
                );
            },
        )
        .unwrap();
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn gif_bytes_with(width: u32, height: u32, frames: &[([u8; 4], u32)]) -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
            encoder
                .set_repeat(image::codecs::gif::Repeat::Infinite)
                .unwrap();
            for (colour, delay_ms) in frames {
                let image = image::RgbaImage::from_pixel(width, height, image::Rgba(*colour));
                encoder
                    .encode_frame(image::Frame::from_parts(
                        image,
                        0,
                        0,
                        image::Delay::from_numer_denom_ms(*delay_ms, 1),
                    ))
                    .unwrap();
            }
        }
        bytes
    }

    fn fixture_gif(dir: &Path, name: &str) -> PathBuf {
        let bytes = gif_bytes_with(4, 4, &[([255, 0, 0, 255], 100), ([0, 0, 255, 255], 200)]);
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn monitor_json() -> String {
        r#"[{"x":0,"y":0,"width":1920,"height":1080,"scale":1,"transform":0,"focused":true}]"#
            .to_string()
    }

    #[test]
    fn open_queues_placement_and_presents_with_cascade_rule() {
        let dir = scratch("placement");
        let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
        let image = fixture(&dir, "shot.png");
        let id = app.open_resolved(&image);
        assert_eq!(app.pending_placements(), 1);
        assert!(!app.editor(id).unwrap().is_presented());
        let hypr = FakeHypr {
            monitors: Some(monitor_json()),
            eval_error: None,
            codes: RefCell::new(Vec::new()),
        };
        app.place_pending(&hypr);
        assert_eq!(app.pending_placements(), 0);
        assert!(app.editor(id).unwrap().is_presented());
        let codes = hypr.codes.borrow();
        assert_eq!(codes.len(), 1);
        assert!(codes[0].contains("annotate-cascade-0-"));
        assert!(codes[0].contains("class = [[^(io\\.Astal\\.annotate\\.v2dev\\.annotate)$]]"));
        assert!(codes[0].contains("size = { 630, 450 }"));
        assert!(codes[0].contains("move = { 645, 315 }"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn closed_editor_is_skipped_before_presentation() {
        let dir = scratch("race");
        let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
        let image = fixture(&dir, "shot.png");
        let first = app.open_resolved(&image);
        assert!(app.close_editor(first));
        assert_eq!(app.editor_count(), 0);
        assert_eq!(app.pending_placements(), 0);
        let hypr = FakeHypr {
            monitors: Some(monitor_json()),
            eval_error: None,
            codes: RefCell::new(Vec::new()),
        };
        app.place_pending(&hypr);
        assert!(hypr.codes.borrow().is_empty());

        let one = app.open_resolved(&image);
        let two = app.open_resolved(&image);
        assert_eq!(app.pending_placements(), 2);
        assert!(!app.close_editor(one));
        app.place_pending(&hypr);
        assert_eq!(hypr.codes.borrow().len(), 1);
        assert!(hypr.codes.borrow()[0].contains("annotate-cascade-1-"));
        assert!(!app.editor(one).is_some_and(|editor| editor.is_presented()));
        assert!(app.editor(two).unwrap().is_presented());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn placement_fallbacks_present_without_monitors_and_log_rule_failure() {
        let dir = scratch("fallback");
        let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
        let image = fixture(&dir, "shot.png");
        let id = app.open_resolved(&image);
        let no_monitors = FakeHypr {
            monitors: None,
            eval_error: None,
            codes: RefCell::new(Vec::new()),
        };
        app.place_pending(&no_monitors);
        assert!(app.editor(id).unwrap().is_presented());
        assert!(no_monitors.codes.borrow().is_empty());

        let rejected = app.open_resolved(&image);
        let failing = FakeHypr {
            monitors: Some(monitor_json()),
            eval_error: Some("rule rejected".to_string()),
            codes: RefCell::new(Vec::new()),
        };
        app.place_pending(&failing);
        assert!(app.editor(rejected).unwrap().is_presented());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn closing_the_last_editor_resets_the_cascade_origin_and_unmount_clears_state() {
        let dir = scratch("reset");
        let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
        let image = fixture(&dir, "shot.png");
        let first = app.open_resolved(&image);
        let _ = first;
        app.close_editors();
        let second = app.open_resolved(&image);
        let hypr = FakeHypr {
            monitors: Some(monitor_json()),
            eval_error: None,
            codes: RefCell::new(Vec::new()),
        };
        app.place_pending(&hypr);
        assert!(hypr.codes.borrow()[0].contains("annotate-cascade-0-"));
        assert!(app.editor(second).is_some());
        app.mount_lazy().unwrap();
        settle_loading(&mut app);
        app.unmount_lazy();
        assert_eq!(app.editor_count(), 0);
        assert_eq!(app.pending_placements(), 0);
        let spec = AnnotateApp::lazy_spec();
        assert_eq!(spec.name, "annotate");
        assert_eq!(spec.grace_ms, tinshell_app::DEFAULT_GRACE_MS);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn app_control_helpers_record_colour_save_copy_and_refuse_bad_targets() {
        let dir = scratch("helpers");
        let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
        let recorded = Arc::new(Mutex::new(Recorded::default()));
        app.effects = Box::new(FakeEffects(Arc::clone(&recorded)));
        let image = fixture(&dir, "shot.png");
        let id = app.open_resolved(&image);
        app.click_control(id, crate::layout::ids::WIDTH);
        assert!(app.editor(id).unwrap().width_popover_open);
        assert!(app.apply_custom_colour(id, "#abcdef"));
        assert_eq!(app.editor(id).unwrap().colour, "#abcdef");
        assert!(!app.apply_custom_colour(999, "#abcdef"));
        assert!(
            app.save_newest(&FakeEffects(Arc::clone(&recorded)))
                .is_some()
        );
        let paths = app.env.paths.clone();
        assert!(
            app.copy_newest(&paths, &FakeEffects(Arc::clone(&recorded)))
                .is_some()
        );
        assert_eq!(recorded.lock().unwrap().copied_images.len(), 1);
        let missing = dir.join("missing.png");
        assert!(
            app.open_editor(Some(&missing.to_string_lossy()), Some(&dir))
                .is_err()
        );
        assert_eq!(app.editor_count(), 1);
        assert!(
            app.save_newest(&FakeEffects(Arc::clone(&recorded)))
                .is_some()
        );
        app.close_editors();
        assert!(
            app.save_newest(&FakeEffects(Arc::clone(&recorded)))
                .is_none()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cold_start_refusal_logs_and_mounts_nothing_while_unknown_actions_open_empty() {
        let dir = scratch("cold");
        let base = AnnotateApp::mount(env(&dir), &[]).unwrap();
        let env = base.env.clone();
        let missing = dir.join("missing.png");
        let refused = AnnotateApp::mount(
            env.clone(),
            &["open".to_string(), missing.to_string_lossy().into_owned()],
        )
        .unwrap();
        assert_eq!(refused.editor_count(), 0);
        let other = AnnotateApp::mount(env, &["something".to_string()]).unwrap();
        assert_eq!(other.editor_count(), 1);
        assert!(other.newest().unwrap().image.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn closing_the_last_editor_signals_unload_and_windows_render() {
        let dir = scratch("window-app");
        let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
        let id = app.open_empty();
        let bindings = app.window_bindings();
        assert_eq!(bindings.len(), 1);
        assert_eq!(bindings[0].key, format!("annotate-{id}"));
        let surface = app.render_window(&bindings[0].key, 630, 450, 1.0).unwrap();
        assert!(surface.width() > 0 && surface.height() > 0);
        assert!(app.close_editor(id));
        assert!(app.take_unload_request());
        assert!(!app.take_unload_request());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn configure_resize_updates_editor_geometry_render_and_hit_testing() {
        let dir = scratch("editor-configure");
        let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
        let recorded = Arc::new(Mutex::new(Recorded::default()));
        app.effects = Box::new(FakeEffects(Arc::clone(&recorded)));
        let image = fixture(&dir, "shot.png");
        let id = app.open_resolved(&image);
        let key = format!("annotate-{id}");
        let initial_spec = app.window_bindings()[0].spec.clone();
        app.window_event(
            &key,
            &WindowEvent::Configure {
                window: tinshell_app::WindowId(1),
                width: 820,
                height: 560,
            },
        );
        assert_eq!(
            app.editor(id).unwrap().mapped_size(&app.config),
            (820.0, 560.0)
        );
        assert_eq!(app.window_bindings()[0].spec, initial_spec);
        let surface = app.render_window(&key, 820, 560, 1.0).unwrap();
        assert_eq!((surface.width(), surface.height()), (820, 560));
        let body = app.editor(id).unwrap().layout(820.0, 560.0).body;
        assert_eq!(body.width, 820.0);
        let (bx, by) = center(body);
        app.window_event(&key, &pointer(PointerKind::Press(0x110), bx, by));
        app.window_event(&key, &pointer(PointerKind::Release(0x110), bx, by));
        assert_eq!(app.editor(id).unwrap().strokes.len(), 1);
        let save = header_rect(&app, id, crate::layout::ids::SAVE);
        let (sx, sy) = center(save);
        app.window_event(&key, &pointer(PointerKind::Press(0x110), sx, sy));
        app.window_event(&key, &pointer(PointerKind::Release(0x110), sx, sy));
        assert_eq!(recorded.lock().unwrap().notified.len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    fn pointer(kind: PointerKind, x: f64, y: f64) -> WindowEvent {
        WindowEvent::Pointer {
            window: tinshell_app::WindowId(1),
            kind,
            source: tinshell_app::InputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        }
    }

    fn key_event(utf8: &str, keysym: Option<u32>) -> WindowEvent {
        WindowEvent::Key {
            window: tinshell_app::WindowId(1),
            keycode: 0,
            keysym,
            utf8: Some(utf8.to_string()),
            pressed: true,
            modifiers: tinshell_app::KeyModifiers::default(),
        }
    }

    fn center(rect: tinshell_draw::Rect) -> (f64, f64) {
        (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
    }

    fn header_rect(
        app: &AnnotateApp,
        id: u64,
        target: tinshell_ui::WidgetId,
    ) -> tinshell_draw::Rect {
        let (width, height) = app.editor(id).unwrap().mapped_size(&app.config);
        let layout = app.editor(id).unwrap().layout(width, height);
        layout
            .header
            .leading
            .iter()
            .chain(layout.header.trailing.iter())
            .find(|placement| placement.id == target)
            .map(|placement| placement.rect)
            .unwrap()
    }

    #[test]
    fn pressing_and_holding_tool_paints_no_rectangular_fill_and_release_selects_blue() {
        let dir = scratch("tool-press-flat");
        let mut app = test_app(&dir);
        let id = app.open_empty();
        let key = format!("annotate-{id}");
        let arrow = header_rect(&app, id, ids::ARROW);
        let (ax, ay) = center(arrow);
        let pixel = |surface: &ImageSurface, x: i32, y: i32| {
            let stride = surface.stride() as usize;
            let mut out = (0u8, 0u8, 0u8, 0u8);
            let _ = surface.with_data(|data| {
                let offset = y as usize * stride + x as usize * 4;
                out = (
                    data[offset + 2],
                    data[offset + 1],
                    data[offset],
                    data[offset + 3],
                );
            });
            out
        };
        let blue_pixels = |surface: &ImageSurface| -> usize {
            let mut count = 0;
            for y in arrow.y as i32..arrow.bottom() as i32 {
                for x in arrow.x as i32..arrow.right() as i32 {
                    let (r, g, b, a) = pixel(surface, x, y);
                    if a > 0 && b > r.saturating_add(20) && b > g {
                        count += 1;
                    }
                }
            }
            count
        };

        app.window_event(&key, &pointer(PointerKind::Press(0x110), ax, ay));
        assert_eq!(app.editor(id).unwrap().pressed, Some(ids::ARROW));
        assert_eq!(app.editor(id).unwrap().mode, ToolMode::Freehand);
        let held = app.render_window(&key, 630, 450, 1.0).unwrap();
        let card = pixel(&held, 300, 200);
        assert_eq!(
            pixel(&held, (arrow.x + 3.0) as i32, (arrow.y + 3.0) as i32),
            card,
            "held unselected tool paints no rectangular pressed fill"
        );
        assert_eq!(blue_pixels(&held), 0);

        app.window_event(&key, &pointer(PointerKind::Release(0x110), ax, ay));
        assert_eq!(app.editor(id).unwrap().mode, ToolMode::Arrow);
        assert!(app.editor(id).unwrap().pressed.is_none());
        let selected = app.render_window(&key, 630, 450, 1.0).unwrap();
        assert_eq!(
            pixel(&selected, (arrow.x + 3.0) as i32, (arrow.y + 3.0) as i32),
            pixel(&selected, 300, 200),
            "selected tool paints no rectangular highlight fill"
        );
        assert!(blue_pixels(&selected) > 20);

        app.window_event(&key, &pointer(PointerKind::Press(0x110), ax, ay));
        assert_eq!(app.editor(id).unwrap().pressed, Some(ids::ARROW));
        let held_selected = app.render_window(&key, 630, 450, 1.0).unwrap();
        assert_eq!(
            pixel(
                &held_selected,
                (arrow.x + 3.0) as i32,
                (arrow.y + 3.0) as i32
            ),
            pixel(&held_selected, 300, 200),
            "held selected tool paints no rectangular fill"
        );
        assert!(blue_pixels(&held_selected) > 20);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pressing_and_holding_header_action_paints_no_rectangular_fill() {
        let dir = scratch("action-press-flat");
        let image = fixture(&dir, "shot.png");
        let mut app = test_app(&dir);
        let id = app.open_resolved(&image);
        let key = format!("annotate-{id}");
        app.editor_mut(id).unwrap().push_stroke(Stroke::Rect {
            colour: "#ff0000".into(),
            width: 2.0,
            from: [0.0, 0.0],
            to: [5.0, 5.0],
            ellipse: false,
        });
        assert!(app.editor(id).unwrap().can_undo());
        let undo = header_rect(&app, id, ids::UNDO);
        let (ux, uy) = center(undo);
        let pixel = |surface: &ImageSurface, x: i32, y: i32| {
            let stride = surface.stride() as usize;
            let mut out = (0u8, 0u8, 0u8, 0u8);
            let _ = surface.with_data(|data| {
                let offset = y as usize * stride + x as usize * 4;
                out = (
                    data[offset + 2],
                    data[offset + 1],
                    data[offset],
                    data[offset + 3],
                );
            });
            out
        };
        let rest = app.render_window(&key, 630, 450, 1.0).unwrap();
        app.window_event(&key, &pointer(PointerKind::Press(0x110), ux, uy));
        assert_eq!(app.editor(id).unwrap().pressed, Some(ids::UNDO));
        let held = app.render_window(&key, 630, 450, 1.0).unwrap();
        assert_eq!(
            pixel(&held, (undo.x + 3.0) as i32, (undo.y + 3.0) as i32),
            pixel(&rest, (undo.x + 3.0) as i32, (undo.y + 3.0) as i32),
            "held action button paints no rectangular pressed fill"
        );
        assert_ne!(
            pixel(&held, (undo.x + 16.0) as i32, (undo.y + 8.0) as i32),
            pixel(&rest, (undo.x + 16.0) as i32, (undo.y + 8.0) as i32),
            "pressed action button keeps glyph glow only"
        );
        app.window_event(&key, &pointer(PointerKind::Release(0x110), ux, uy));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn header_tooltips_show_after_delay_and_clear_on_leave_press_focus_and_close() {
        let dir = scratch("tooltip-hover");
        let image = fixture(&dir, "shot.png");
        let mut app = test_app(&dir);
        let id = app.open_resolved(&image);
        let key = format!("annotate-{id}");
        let freehand = header_rect(&app, id, ids::FREEHAND);
        let (fx, fy) = center(freehand);
        let arrow = header_rect(&app, id, ids::ARROW);
        let (ax, ay) = center(arrow);
        let backdate = |editor: &mut crate::editor::EditorWindow| {
            editor.tooltip_since = Some(
                std::time::Instant::now()
                    - std::time::Duration::from_millis(crate::editor::TOOLTIP_DELAY_MS + 50),
            );
        };

        app.window_event(&key, &pointer(PointerKind::Motion, fx, fy));
        {
            let editor = app.editor(id).unwrap();
            assert_eq!(editor.hovered, Some(ids::FREEHAND));
            assert!(editor.tooltip.is_none());
            assert!(editor.tooltip_since.is_some());
            let deadline = editor.tooltip_deadline_ms(0).unwrap();
            assert!(deadline > 0 && deadline <= crate::editor::TOOLTIP_DELAY_MS);
        }
        app.editor_mut(id).unwrap().tooltip_since = Some(std::time::Instant::now());
        app.tick(100);
        assert!(app.editor(id).unwrap().tooltip.is_none());
        let before = app.render_fingerprint();
        backdate(app.editor_mut(id).unwrap());
        app.tick(110);
        assert_eq!(app.editor(id).unwrap().tooltip, Some(ids::FREEHAND));
        assert_ne!(app.render_fingerprint(), before);

        app.window_event(&key, &pointer(PointerKind::Motion, ax, ay));
        {
            let editor = app.editor(id).unwrap();
            assert_eq!(editor.hovered, Some(ids::ARROW));
            assert!(editor.tooltip.is_none());
            assert!(editor.tooltip_since.is_some());
        }
        app.window_event(&key, &pointer(PointerKind::Leave, ax, ay));
        {
            let editor = app.editor(id).unwrap();
            assert!(editor.hovered.is_none());
            assert!(editor.tooltip.is_none());
            assert!(editor.tooltip_since.is_none());
        }

        app.window_event(&key, &pointer(PointerKind::Motion, ax, ay));
        backdate(app.editor_mut(id).unwrap());
        app.tick(120);
        assert_eq!(app.editor(id).unwrap().tooltip, Some(ids::ARROW));
        app.window_event(&key, &pointer(PointerKind::Press(0x110), ax, ay));
        {
            let editor = app.editor(id).unwrap();
            assert!(editor.tooltip.is_none());
            assert!(editor.tooltip_since.is_none());
        }
        app.window_event(&key, &pointer(PointerKind::Release(0x110), ax, ay));
        app.tick(130);
        assert!(app.editor(id).unwrap().tooltip.is_none());

        app.window_event(&key, &pointer(PointerKind::Leave, ax, ay));
        app.window_event(&key, &pointer(PointerKind::Motion, ax, ay));
        backdate(app.editor_mut(id).unwrap());
        app.tick(140);
        assert_eq!(app.editor(id).unwrap().tooltip, Some(ids::ARROW));
        app.window_event(
            &key,
            &WindowEvent::Focus {
                window: tinshell_app::WindowId(1),
                focused: false,
            },
        );
        {
            let editor = app.editor(id).unwrap();
            assert!(editor.tooltip.is_none());
            assert!(editor.tooltip_since.is_none());
        }

        app.window_event(&key, &pointer(PointerKind::Leave, ax, ay));
        app.window_event(&key, &pointer(PointerKind::Motion, ax, ay));
        backdate(app.editor_mut(id).unwrap());
        app.tick(150);
        assert_eq!(app.editor(id).unwrap().tooltip, Some(ids::ARROW));
        app.window_event(&key, &WindowEvent::Close(tinshell_app::WindowId(1)));
        assert_eq!(app.editor_count(), 0);
        assert_eq!(app.state.closed().len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn live_pointer_events_draw_strokes_place_text_and_run_save_copy_actions() {
        let dir = scratch("live-pointer");
        let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
        let recorded = Arc::new(Mutex::new(Recorded::default()));
        app.effects = Box::new(FakeEffects(Arc::clone(&recorded)));
        let image = fixture(&dir, "shot.png");
        let id = app.open_resolved(&image);
        let key = format!("annotate-{id}");
        let (width, height) = app.editor(id).unwrap().mapped_size(&app.config);
        let save = header_rect(&app, id, crate::layout::ids::SAVE);
        let (sx, sy) = center(save);
        app.window_event(&key, &pointer(PointerKind::Press(0x110), sx, sy));
        app.window_event(&key, &pointer(PointerKind::Release(0x110), sx, sy));
        assert_eq!(app.editor(id).unwrap().strokes.len(), 0);
        assert_eq!(recorded.lock().unwrap().notified.len(), 1);

        let body = app.editor(id).unwrap().layout(width, height).body;
        let (bx, by) = center(body);
        app.window_event(&key, &pointer(PointerKind::Press(0x110), bx, by));
        app.window_event(&key, &pointer(PointerKind::Motion, bx + 20.0, by + 10.0));
        app.window_event(
            &key,
            &pointer(PointerKind::Release(0x110), bx + 20.0, by + 10.0),
        );
        let strokes = &app.editor(id).unwrap().strokes;
        assert_eq!(strokes.len(), 1);
        match &strokes[0] {
            crate::tools::Stroke::Freehand { points, .. } => assert!(points.len() >= 2),
            other => panic!("expected freehand stroke, got {other:?}"),
        }

        let copy = header_rect(&app, id, crate::layout::ids::COPY);
        let (cx, cy) = center(copy);
        app.window_event(&key, &pointer(PointerKind::Press(0x110), cx, cy));
        app.window_event(&key, &pointer(PointerKind::Release(0x110), cx, cy));
        assert_eq!(recorded.lock().unwrap().copied_images.len(), 1);

        app.window_event(&key, &key_event("t", Some(u32::from('t'))));
        app.window_event(&key, &pointer(PointerKind::Press(0x110), bx, by));
        app.window_event(&key, &pointer(PointerKind::Release(0x110), bx, by));
        assert!(app.editor(id).unwrap().text_popover.is_some());
        let popover = app.editor(id).unwrap().popover_layout(width, height);
        let text_box = popover.text.unwrap().rect;
        assert_eq!(
            app.pointer_cursor(
                &key,
                text_box.x + text_box.width / 2.0,
                text_box.y + text_box.height / 2.0
            ),
            tinshell_ui::CursorRole::Text
        );
        assert_eq!(
            app.pointer_cursor(&key, 1.0, 1.0),
            tinshell_ui::CursorRole::Default
        );
        app.window_event(
            &key,
            &WindowEvent::Key {
                window: tinshell_app::WindowId(1),
                keycode: 0,
                keysym: None,
                utf8: Some("hé".to_string()),
                pressed: true,
                modifiers: tinshell_app::KeyModifiers::default(),
            },
        );
        app.window_event(&key, &key_event("\r", Some(0xff0d)));
        assert!(matches!(
            app.editor(id).unwrap().strokes.last(),
            Some(crate::tools::Stroke::Text { text, .. }) if text == "hé"
        ));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn text_popover_ignores_modifier_keys_and_keeps_typing_and_enter() {
        let dir = scratch("text-modifiers");
        let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
        let image = fixture(&dir, "shot.png");
        let id = app.open_resolved(&image);
        let key = format!("annotate-{id}");
        let (width, height) = app.editor(id).unwrap().mapped_size(&app.config);
        let body = app.editor(id).unwrap().layout(width, height).body;
        let (bx, by) = center(body);
        app.window_event(&key, &key_event("t", Some(u32::from('t'))));
        app.window_event(&key, &pointer(PointerKind::Press(0x110), bx, by));
        app.window_event(&key, &pointer(PointerKind::Release(0x110), bx, by));
        assert!(app.editor(id).unwrap().text_popover.is_some());
        for keysym in [0xffe1, 0xffe3, 0xffe5, 0xffe9, 0xffeb, 0xfe03, 0xff7e] {
            app.window_event(&key, &key_event("", Some(keysym)));
            app.window_event(
                &key,
                &WindowEvent::Key {
                    window: tinshell_app::WindowId(1),
                    keycode: 0,
                    keysym: Some(keysym),
                    utf8: None,
                    pressed: false,
                    modifiers: tinshell_app::KeyModifiers::default(),
                },
            );
        }
        assert_eq!(
            app.editor(id)
                .unwrap()
                .text_popover
                .as_ref()
                .unwrap()
                .input
                .text(),
            ""
        );
        app.window_event(&key, &key_event("", Some(0xff51)));
        app.window_event(&key, &key_event("", Some(0xff53)));
        app.window_event(&key, &key_event("a", Some(u32::from('a'))));
        assert_eq!(
            app.editor(id)
                .unwrap()
                .text_popover
                .as_ref()
                .unwrap()
                .input
                .text(),
            "a"
        );
        app.window_event(&key, &key_event("\r", Some(0xff0d)));
        assert!(matches!(
            app.editor(id).unwrap().strokes.last(),
            Some(crate::tools::Stroke::Text { text, .. }) if text == "a"
        ));
        let _ = std::fs::remove_dir_all(dir);
    }

    struct SharedHypr {
        codes: Arc<Mutex<Vec<String>>>,
    }

    impl HyprSource for SharedHypr {
        fn monitors_json(&self) -> Option<String> {
            Some(monitor_json())
        }
        fn eval_rule(&self, code: &str) -> Result<(), String> {
            self.codes.lock().unwrap().push(code.to_string());
            Ok(())
        }
    }

    #[derive(Default)]
    struct BridgeLog {
        eval: Vec<String>,
        dispatch: Vec<String>,
        clients: Vec<tinshell_app::session::HyprClient>,
    }

    struct FakePlacementBridge {
        log: Arc<Mutex<BridgeLog>>,
    }

    impl FakePlacementBridge {
        fn new() -> (Self, Arc<Mutex<BridgeLog>>) {
            let log = Arc::new(Mutex::new(BridgeLog::default()));
            (
                Self {
                    log: Arc::clone(&log),
                },
                log,
            )
        }
    }

    impl HyprlandBridge for FakePlacementBridge {
        fn eval(&mut self, code: &str) -> Result<(), String> {
            self.log.lock().unwrap().eval.push(code.to_string());
            Ok(())
        }

        fn clients(&mut self) -> Result<Vec<tinshell_app::session::HyprClient>, String> {
            Ok(self.log.lock().unwrap().clients.clone())
        }

        fn dispatch(&mut self, lua: &str) -> Result<(), String> {
            self.log.lock().unwrap().dispatch.push(lua.to_string());
            Ok(())
        }
    }

    fn test_app(dir: &Path) -> AnnotateApp {
        let (bridge, _log) = FakePlacementBridge::new();
        let mut app = AnnotateApp::mount(env(dir), &[]).unwrap();
        app.set_hyprland_bridge(Box::new(bridge));
        app.set_workspace_context(Vec::new(), None);
        app
    }

    fn test_app_with_bridge(dir: &Path) -> (AnnotateApp, Arc<Mutex<BridgeLog>>) {
        let (bridge, log) = FakePlacementBridge::new();
        let mut app = AnnotateApp::mount(env(dir), &[]).unwrap();
        app.set_hyprland_bridge(Box::new(bridge));
        app.set_workspace_context(Vec::new(), None);
        (app, log)
    }

    fn ctrl_key(letter: &str) -> WindowEvent {
        WindowEvent::Key {
            window: tinshell_app::WindowId(1),
            keycode: 0,
            keysym: Some(u32::from(letter.chars().next().unwrap())),
            utf8: Some(letter.to_string()),
            pressed: true,
            modifiers: tinshell_app::KeyModifiers {
                ctrl: true,
                ..tinshell_app::KeyModifiers::default()
            },
        }
    }

    fn settle_loading(app: &mut AnnotateApp) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut now = 0u64;
        while app.editors.iter().any(|editor| editor.loading) {
            assert!(
                std::time::Instant::now() < deadline,
                "background image load did not finish"
            );
            app.tick(now);
            now = now.saturating_add(20);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn path_open_maps_loading_window_blocks_events_until_ready() {
        let dir = scratch("lazy-open");
        let image = fixture(&dir, "shot.png");
        let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
        let id = app
            .open_editor(Some(&image.to_string_lossy()), Some(&dir))
            .unwrap();
        assert_eq!(app.editor_count(), 1);
        let key = format!("annotate-{id}");
        assert!(
            app.window_bindings()
                .iter()
                .any(|binding| binding.key == key)
        );
        let editor = app.editor(id).unwrap();
        assert!(editor.loading);
        assert!(editor.image.is_none());
        assert_eq!(editor.status_text(), "loading");
        let surface = app.render_window(&key, 630, 450, 1.0).unwrap();
        assert_eq!((surface.width(), surface.height()), (630, 450));
        app.window_event(&key, &key_event("h", Some(u32::from('h'))));
        assert_eq!(
            app.editor(id).unwrap().mode,
            crate::tools::ToolMode::Freehand,
            "loading ignores tool shortcuts"
        );
        assert!(app.editor(id).unwrap().loading);

        settle_loading(&mut app);
        let editor = app.editor(id).unwrap();
        assert!(!editor.loading);
        let loaded = editor.image.as_ref().expect("image loaded in background");
        assert_eq!((loaded.width(), loaded.height()), (24.0, 12.0));
        assert_eq!(editor.title(), "shot.png");
        assert!(editor.status_text().contains("shot.png"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn loading_state_ignores_all_interaction_until_content_is_ready() {
        let dir = scratch("loading-block");
        let image = fixture(&dir, "shot.png");
        let mut app = test_app(&dir);
        let id = app
            .open_editor(Some(&image.to_string_lossy()), Some(&dir))
            .unwrap();
        let key = format!("annotate-{id}");
        let (width, height) = app.editor(id).unwrap().mapped_size(&app.config);
        let body = app.editor(id).unwrap().layout(width, height).body;
        let (bx, by) = center(body);
        let save = header_rect(&app, id, ids::SAVE);
        let (sx, sy) = center(save);
        assert!(app.editor(id).unwrap().loading);
        assert!(app.editor(id).unwrap().image.is_none());
        assert!(app.load_frame_ms.is_some());

        app.window_event(&key, &pointer(PointerKind::Motion, bx, by));
        app.window_event(&key, &pointer(PointerKind::Press(0x110), bx, by));
        app.window_event(&key, &pointer(PointerKind::Motion, bx + 20.0, by + 10.0));
        app.window_event(
            &key,
            &pointer(PointerKind::Release(0x110), bx + 20.0, by + 10.0),
        );
        app.window_event(
            &key,
            &pointer(PointerKind::Axis { dx: 0.0, dy: 15.0 }, bx, by),
        );
        app.window_event(&key, &key_event("h", Some(u32::from('h'))));
        app.window_event(&key, &ctrl_key("z"));
        app.window_event(&key, &ctrl_key("s"));
        app.window_event(&key, &ctrl_key("c"));
        app.window_event(&key, &ctrl_key("v"));
        app.window_event(&key, &pointer(PointerKind::Press(0x110), sx, sy));
        app.window_event(&key, &pointer(PointerKind::Release(0x110), sx, sy));
        app.window_event(
            &key,
            &WindowEvent::DndDrop {
                window: tinshell_app::WindowId(1),
                x: bx,
                y: by,
                paths: vec![image.to_string_lossy().into_owned()],
                action: tinshell_app::DragAction::Copy,
            },
        );
        {
            let editor = app.editor(id).unwrap();
            assert!(editor.loading);
            assert_eq!(editor.mode, ToolMode::Freehand);
            assert!(editor.image.is_none());
            assert!(editor.strokes.is_empty());
            assert!(editor.hovered.is_none());
            assert!(editor.pressed.is_none());
            assert!(editor.tooltip.is_none());
            assert_eq!(editor.tools_scroll, 0.0);
            assert!(editor.working_path.is_none());
            assert!(app.render_fingerprint() > 0);
        }

        settle_loading(&mut app);
        {
            let editor = app.editor(id).unwrap();
            assert!(!editor.loading);
            assert_eq!(editor.title(), "shot.png");
            assert_eq!(editor.image.as_ref().unwrap().path, image);
            assert_eq!(editor.loading_frame, 0);
            assert!(app.load_frame_ms.is_none());
        }
        app.window_event(&key, &key_event("h", Some(u32::from('h'))));
        assert_eq!(app.editor(id).unwrap().mode, ToolMode::Highlight);
        app.window_event(&key, &pointer(PointerKind::Press(0x110), bx, by));
        app.window_event(&key, &pointer(PointerKind::Motion, bx + 20.0, by + 10.0));
        app.window_event(
            &key,
            &pointer(PointerKind::Release(0x110), bx + 20.0, by + 10.0),
        );
        assert_eq!(app.editor(id).unwrap().strokes.len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn restore_placeholders_block_interaction_until_content_and_history_apply() {
        let dir = scratch("restore-loading");
        let image = fixture(&dir, "shot.png");
        let mut app = test_app(&dir);
        let id = app.open_resolved(&image);
        let key = format!("annotate-{id}");
        draw_stroke(&mut app, &key, 630.0, 450.0);
        app.editor_mut(id).unwrap().set_mode(ToolMode::Arrow);
        app.tick(300);
        app.unmount_lazy();

        let mut restored = test_app(&dir);
        restored.mount_lazy().unwrap();
        let restored_id = restored.editors[0].id;
        let restored_key = format!("annotate-{restored_id}");
        assert!(restored.editor(restored_id).unwrap().loading);
        assert!(restored.load_frame_ms.is_some());
        let body = restored
            .editor(restored_id)
            .unwrap()
            .layout(630.0, 450.0)
            .body;
        let (bx, by) = center(body);
        restored.window_event(&restored_key, &key_event("h", Some(u32::from('h'))));
        restored.window_event(&restored_key, &pointer(PointerKind::Press(0x110), bx, by));
        restored.window_event(&restored_key, &pointer(PointerKind::Release(0x110), bx, by));
        {
            let editor = restored.editor(restored_id).unwrap();
            assert!(editor.loading);
            assert_eq!(editor.mode, ToolMode::Freehand);
            assert!(editor.image.is_none());
            assert!(editor.strokes.is_empty());
        }
        settle_loading(&mut restored);
        {
            let editor = restored.editor(restored_id).unwrap();
            assert!(!editor.loading);
            assert_eq!(editor.image.as_ref().unwrap().path, image);
            assert_eq!(editor.strokes.len(), 1);
            assert_eq!(editor.mode, ToolMode::Arrow);
            assert!(editor.can_undo());
            assert!(editor.dirty);
            assert_eq!(editor.loading_frame, 0);
            assert!(restored.load_frame_ms.is_none());
        }
        restored.window_event(&restored_key, &key_event("h", Some(u32::from('h'))));
        assert_eq!(
            restored.editor(restored_id).unwrap().mode,
            ToolMode::Highlight
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn background_decode_failure_surfaces_an_error_and_keeps_the_window() {
        let dir = scratch("lazy-failure");
        let bad = dir.join("bad.png");
        std::fs::write(&bad, b"not a png").unwrap();
        let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
        let id = app
            .open_editor(Some(&bad.to_string_lossy()), Some(&dir))
            .unwrap();
        assert!(app.editor(id).unwrap().loading);
        settle_loading(&mut app);
        let editor = app.editor(id).unwrap();
        assert!(!editor.loading);
        assert!(editor.image.is_none());
        assert!(
            editor
                .error
                .as_deref()
                .is_some_and(|error| error.starts_with("cannot load image:"))
        );
        assert!(
            editor
                .status_text()
                .starts_with("error: cannot load image:")
        );
        let key = format!("annotate-{id}");
        assert!(
            app.window_bindings()
                .iter()
                .any(|binding| binding.key == key)
        );
        assert!(app.close_editor(id));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn loading_animation_advances_on_host_deadlines() {
        let dir = scratch("lazy-animation");
        let image = fixture(&dir, "shot.png");
        let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
        let id = app.open_empty();
        app.pending.clear();
        let editor = app.editor_mut(id).unwrap();
        editor.begin_loading(&image);
        assert_eq!(editor.loading_frame, 0);
        app.load_frame_ms = Some(100);
        assert_eq!(app.next_deadline_ms(), Some(100));
        app.tick(99);
        assert_eq!(app.editor(id).unwrap().loading_frame, 0);
        app.tick(100);
        assert_eq!(app.editor(id).unwrap().loading_frame, 1);
        assert!(
            app.next_deadline_ms()
                .is_some_and(|deadline| deadline <= 240),
            "loading animation deadline participates in host wakeups"
        );
        app.tick(239);
        assert_eq!(app.editor(id).unwrap().loading_frame, 1);
        app.tick(240);
        assert_eq!(app.editor(id).unwrap().loading_frame, 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    fn pasted_png(width: f64, height: f64) -> Vec<u8> {
        tinshell_ui::HeadlessSurface::render_png(
            tinshell_ui::RenderTarget::new(width, height, 1.0),
            |canvas| {
                canvas.fill_rect(
                    tinshell_draw::Rect::new(0.0, 0.0, width, height),
                    tinshell_draw::Paint::from_rgb8(90, 120, 150, 1.0),
                );
            },
        )
        .unwrap()
    }

    #[test]
    fn unchanged_hover_events_skip_session_snapshot_builds_and_rewrites() {
        let dir = scratch("session-skip");
        let image = fixture(&dir, "shot.png");
        let mut app = test_app(&dir);
        let id = app.open_resolved(&image);
        let key = format!("annotate-{id}");
        app.tick(300);
        assert_eq!(app.state.windows().windows.len(), 1);
        let builds = app.session_builds.get();
        let persisted = app.state.windows();

        app.window_event(&key, &pointer(PointerKind::Motion, 300.0, 200.0));
        assert!(app.session_dirty, "hovering marks the session debounce");
        app.tick(1000);
        assert_eq!(
            app.session_builds.get(),
            builds,
            "unchanged session state is not snapshotted or serialized"
        );
        assert!(!app.session_dirty);
        assert_eq!(app.state.windows(), persisted);

        app.editor_mut(id).unwrap().push_stroke(Stroke::Arrow {
            colour: "#ffffff".into(),
            width: 2.0,
            from: [1.0, 1.0],
            to: [4.0, 4.0],
        });
        app.tick(1100);
        assert_eq!(
            app.session_builds.get(),
            builds,
            "signature detection does not snapshot the session"
        );
        assert!(app.session_dirty);
        app.tick(1300);
        assert_eq!(app.session_builds.get(), builds + 1);
        let session = app.state.windows();
        let payload = AnnotateWindowPayload::from_record(&session.windows[0]).unwrap();
        assert_eq!(payload.strokes.len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn ctrl_v_pastes_in_memory_image_into_empty_and_open_documents() {
        let dir = scratch("paste-in-memory");
        let image = fixture(&dir, "shot.png");
        let original_bytes = std::fs::read(&image).unwrap();
        let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
        let id = app.open_resolved(&image);
        app.editor_mut(id)
            .unwrap()
            .strokes
            .push(crate::tools::Stroke::Arrow {
                colour: "#ffffff".into(),
                width: 2.0,
                from: [1.0, 1.0],
                to: [4.0, 4.0],
            });
        app.editor_mut(id).unwrap().dirty = true;
        app.clipboard = Box::new(FakeImageClipboard {
            result: Some(Ok(Some(PastedImage {
                bytes: pasted_png(18.0, 10.0),
                name: "pasted-image.png".into(),
            }))),
        });
        let key = format!("annotate-{id}");
        app.window_event(&key, &ctrl_key("v"));
        assert!(app.editor(id).unwrap().loading);
        settle_loading(&mut app);
        let editor = app.editor(id).unwrap();
        assert!(editor.in_memory);
        assert_eq!(editor.title(), "pasted-image.png");
        assert_eq!(editor.image.as_ref().unwrap().width(), 18.0);
        assert_eq!(editor.image.as_ref().unwrap().height(), 10.0);
        assert!(editor.source_path.is_none());
        assert!(editor.working_path.is_none());
        assert!(editor.strokes.is_empty());
        assert!(!editor.dirty);
        assert_eq!(std::fs::read(&image).unwrap(), original_bytes);
        let payload = editor.snapshot_payload(&app.config);
        assert!(payload.source_path.is_none());
        assert!(payload.image_path.is_none());
        assert!(payload.working_path.is_none());
        assert!(app.build_session().windows.is_empty());

        let empty = app.open_empty();
        assert!(app.editor(empty).unwrap().image.is_none());
        app.clipboard = Box::new(FakeImageClipboard {
            result: Some(Ok(Some(PastedImage {
                bytes: pasted_png(9.0, 7.0),
                name: "pasted-image.png".into(),
            }))),
        });
        let empty_key = format!("annotate-{empty}");
        app.window_event(&empty_key, &ctrl_key("v"));
        settle_loading(&mut app);
        let editor = app.editor(empty).unwrap();
        assert!(editor.in_memory);
        assert_eq!(editor.image.as_ref().unwrap().width(), 9.0);
        assert_eq!(editor.image.as_ref().unwrap().height(), 7.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn ctrl_v_keeps_document_on_missing_invalid_or_failed_clipboard() {
        let dir = scratch("paste-failures");
        let image = fixture(&dir, "shot.png");
        let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
        let id = app.open_resolved(&image);
        let key = format!("annotate-{id}");

        app.clipboard = Box::new(FakeImageClipboard {
            result: Some(Ok(None)),
        });
        app.window_event(&key, &ctrl_key("v"));
        let editor = app.editor(id).unwrap();
        assert_eq!(editor.flash.as_deref(), Some("nothing to paste"));
        assert!(editor.image.is_some());
        assert!(!editor.in_memory);

        app.clipboard = Box::new(FakeImageClipboard {
            result: Some(Ok(Some(PastedImage {
                bytes: b"not an image".to_vec(),
                name: "bad.png".into(),
            }))),
        });
        app.window_event(&key, &ctrl_key("v"));
        assert!(app.editor(id).unwrap().loading);
        settle_loading(&mut app);
        let editor = app.editor(id).unwrap();
        assert_eq!(editor.flash.as_deref(), Some("cannot paste image"));
        assert!(editor.image.is_some());
        assert!(!editor.in_memory);
        assert!(!editor.loading);
        app.window_event(&key, &key_event("h", Some(u32::from('h'))));
        assert_eq!(app.editor(id).unwrap().mode, ToolMode::Highlight);

        app.clipboard = Box::new(FakeImageClipboard {
            result: Some(Err("development-isolation".into())),
        });
        app.window_event(&key, &ctrl_key("v"));
        let editor = app.editor(id).unwrap();
        assert_eq!(editor.flash.as_deref(), Some("paste failed"));
        assert!(editor.image.is_some());
        assert!(!editor.in_memory);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn service_hook_places_new_editors_without_a_manual_drain() {
        let dir = scratch("hook-placement");
        let mut app = test_app(&dir);
        let codes = Arc::new(Mutex::new(Vec::new()));
        app.set_hypr_source(Box::new(SharedHypr {
            codes: Arc::clone(&codes),
        }));
        let image = fixture(&dir, "shot.png");
        let id = app.open_resolved(&image);
        let first_fingerprint = app.render_fingerprint();
        assert_eq!(app.next_deadline_ms(), Some(0));
        let mut service = app.service().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            let _ = service
                .poll(Some(std::time::Duration::from_millis(5)))
                .unwrap();
            if service
                .state
                .editor(id)
                .is_some_and(|editor| editor.is_presented())
            {
                break;
            }
        }
        assert!(service.state.editor(id).unwrap().is_presented());
        assert_eq!(codes.lock().unwrap().len(), 1);
        assert_eq!(service.state.pending_placements(), 0);
        assert!(service.state.next_deadline_ms().is_some());
        assert_ne!(service.state.render_fingerprint(), first_fingerprint);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn service_loop_drives_background_image_load_deadline() {
        let dir = scratch("service-load");
        let mut app = test_app(&dir);
        app.set_hypr_source(Box::new(SharedHypr {
            codes: Arc::new(Mutex::new(Vec::new())),
        }));
        let image = fixture(&dir, "shot.png");
        let id = app
            .open_editor(Some(&image.to_string_lossy()), Some(&dir))
            .unwrap();
        assert!(app.editor(id).unwrap().loading);
        let mut service = app.service().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            let _ = service
                .poll(Some(std::time::Duration::from_millis(5)))
                .unwrap();
            if service
                .state
                .editor(id)
                .is_some_and(|editor| !editor.loading)
            {
                break;
            }
        }
        let editor = service.state.editor(id).unwrap();
        assert!(!editor.loading);
        assert!(editor.image.is_some());
        assert!(editor.is_presented());
        let _ = std::fs::remove_dir_all(dir);
    }

    fn surface_differs(left: &ImageSurface, right: &ImageSurface) -> bool {
        if left.width() != right.width() || left.height() != right.height() {
            return true;
        }
        let stride = left.stride() as usize;
        let len = stride * left.height() as usize;
        let mut differs = false;
        let left_data = std::cell::RefCell::new(Vec::new());
        let right_data = std::cell::RefCell::new(Vec::new());
        let _ = left.with_data(|data| *left_data.borrow_mut() = data[..len].to_vec());
        let _ = right.with_data(|data| *right_data.borrow_mut() = data[..len].to_vec());
        differs |= *left_data.borrow() != *right_data.borrow();
        differs
    }

    fn dialog_click(app: &mut AnnotateApp, key: &str, x: f64, y: f64) {
        app.window_event(key, &pointer(PointerKind::Press(0x110), x, y));
        app.window_event(key, &pointer(PointerKind::Release(0x110), x, y));
    }

    fn dialog_text(app: &mut AnnotateApp, key: &str, text: &str) {
        app.window_event(
            key,
            &WindowEvent::Key {
                window: tinshell_app::WindowId(1),
                keycode: 0,
                keysym: None,
                utf8: Some(text.to_string()),
                pressed: true,
                modifiers: tinshell_app::KeyModifiers::default(),
            },
        );
    }

    fn flick_pointer(dy: f64, stop: bool, timestamp_ms: u64, x: f64, y: f64) -> WindowEvent {
        WindowEvent::Pointer {
            window: tinshell_app::WindowId(1),
            kind: PointerKind::ScrollAxis {
                dx: 0.0,
                dy,
                source: tinshell_app::AxisSource::Finger,
                stop,
                timestamp_ms,
            },
            source: tinshell_app::InputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        }
    }

    fn start_flick(app: &mut AnnotateApp, key: &str, base: u64, x: f64, y: f64, dy: f64) {
        app.window_event(key, &flick_pointer(dy, false, base, x, y));
        app.window_event(key, &flick_pointer(dy, false, base + 16, x, y));
        app.window_event(key, &flick_pointer(0.0, true, base + 32, x, y));
    }

    #[test]
    fn annotate_tools_fit_without_scrolling_at_the_minimum_width() {
        let dir = scratch("tools-fit");
        let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
        let id = app.open_empty();
        let key = format!("annotate-{id}");
        app.window_event(
            &key,
            &WindowEvent::Configure {
                window: tinshell_app::WindowId(1),
                width: 520,
                height: 450,
            },
        );
        assert_eq!(crate::layout::clamp_tools_scroll(0.0, 520.0), (0.0, 0.0));
        start_flick(&mut app, &key, 100, 10.0, 60.0, 3.0);
        assert_eq!(app.editor(id).unwrap().tools_scroll, 0.0);
        app.window_event(
            &key,
            &pointer(PointerKind::Axis { dx: 0.0, dy: 15.0 }, 10.0, 60.0),
        );
        assert_eq!(app.editor(id).unwrap().tools_scroll, 0.0);
        start_flick(&mut app, &key, 300, 10.0, 60.0, 3.0);
        app.window_event(
            &key,
            &pointer(PointerKind::Axis { dx: 0.0, dy: 15.0 }, 10.0, 60.0),
        );
        assert_eq!(app.editor(id).unwrap().tools_scroll, 0.0);
        start_flick(&mut app, &key, 700, 10.0, 60.0, 3.0);
        app.window_event(&key, &pointer(PointerKind::Press(0x110), 10.0, 60.0));
        assert_eq!(app.editor(id).unwrap().tools_scroll, 0.0);
        app.window_event(&key, &pointer(PointerKind::Release(0x110), 10.0, 60.0));
        start_flick(&mut app, &key, 1_100, 10.0, 60.0, 3.0);
        app.window_event(&key, &key_event("", Some(0xfe63)));
        assert_eq!(app.editor(id).unwrap().tools_scroll, 0.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn colour_dialog_validates_hex_applies_pick_and_cancels() {
        let dir = scratch("colour-dialog");
        let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
        let image = fixture(&dir, "shot.png");
        let id = app.open_resolved(&image);
        let initial = app.editor(id).unwrap().colour.clone();
        assert!(app.open_colour_dialog(id));
        let key = format!("annotate-colour-{id}");
        assert!(
            app.window_bindings()
                .iter()
                .any(|binding| binding.key == key)
        );
        let surface = app.render_window(&key, 620, 420, 1.0).unwrap();
        assert_eq!(surface.width(), 620);
        assert_eq!(surface.height(), 420);

        app.colour_dialogs[0].input.clear();
        dialog_text(&mut app, &key, "#12");
        app.window_event(
            &key,
            &WindowEvent::Key {
                window: tinshell_app::WindowId(1),
                keycode: 0,
                keysym: Some(0xff0d),
                utf8: Some("\r".to_string()),
                pressed: true,
                modifiers: tinshell_app::KeyModifiers::default(),
            },
        );
        assert_eq!(app.colour_dialogs.len(), 1);
        assert!(app.colour_dialogs[0].error.is_some());
        assert_eq!(app.editor(id).unwrap().colour, initial);

        app.colour_dialogs[0].input.clear();
        dialog_text(&mut app, &key, "#12AB34");
        let (_apply_x, _apply_y, cancel_x, cancel_y, _input_x, _input_y) =
            app.colour_dialogs[0].button_points();
        dialog_click(&mut app, &key, cancel_x, cancel_y);
        assert!(app.colour_dialogs.is_empty());
        assert_eq!(app.editor(id).unwrap().colour, initial);

        assert!(app.open_colour_dialog(id));
        app.colour_dialogs[0].input.clear();
        dialog_text(&mut app, &key, "#12AB34");
        let (apply_x, apply_y, _cancel_x, _cancel_y, _input_x, _input_y) =
            app.colour_dialogs[0].button_points();
        dialog_click(&mut app, &key, apply_x, apply_y);
        assert!(app.colour_dialogs.is_empty());
        assert_eq!(app.editor(id).unwrap().colour, "#12ab34");
        assert!(app.state.stored_colours().iter().any(|c| c == "#12ab34"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn colour_dialog_toolkit_plane_hue_palette_hex_and_error_states() {
        let dir = scratch("colour-toolkit");
        let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
        let image = fixture(&dir, "shot.png");
        let id = app.open_resolved(&image);
        assert!(app.open_colour_dialog(id));
        let key = format!("annotate-colour-{id}");
        let base = app.render_window(&key, 620, 420, 1.0).unwrap();
        assert_eq!((base.width(), base.height()), (620, 420));

        let (px, py) = app.colour_dialogs[0].plane_point();
        app.window_event(&key, &pointer(PointerKind::Press(0x110), px, py));
        app.window_event(&key, &pointer(PointerKind::Motion, px + 40.0, py + 30.0));
        app.window_event(
            &key,
            &pointer(PointerKind::Release(0x110), px + 40.0, py - 20.0),
        );
        let after_plane = app.render_window(&key, 620, 420, 1.0).unwrap();
        assert!(surface_differs(&base, &after_plane));
        let plane_hex = app.colour_dialogs[0].input.text().to_string();
        assert!(plane_hex.starts_with('#') && plane_hex.len() == 7);

        if let Some((pal_x, pal_y)) = app.colour_dialogs[0].palette_point(8) {
            dialog_click(&mut app, &key, pal_x, pal_y);
            assert_ne!(app.colour_dialogs[0].input.text(), plane_hex);
        }
        let hue = crate::dialogs::colour_hue_rect_for_test(620.0, 420.0);
        app.window_event(
            &key,
            &pointer(PointerKind::Press(0x110), hue.x + 5.0, hue.y + 10.0),
        );
        app.window_event(
            &key,
            &pointer(PointerKind::Motion, hue.x + 5.0, hue.y + hue.height - 5.0),
        );
        app.window_event(
            &key,
            &pointer(
                PointerKind::Release(0x110),
                hue.x + 5.0,
                hue.y + hue.height - 5.0,
            ),
        );
        let after_hue = app.render_window(&key, 620, 420, 1.0).unwrap();
        assert!(surface_differs(&after_plane, &after_hue));

        app.colour_dialogs[0].input.clear();
        dialog_text(&mut app, &key, "nope");
        let (select_x, select_y, _cancel_x, _cancel_y, _input_x, _input_y) =
            app.colour_dialogs[0].button_points();
        dialog_click(&mut app, &key, select_x, select_y);
        assert_eq!(app.colour_dialogs[0].error.as_deref(), Some("use #rrggbb"));
        let errored = app.render_window(&key, 620, 420, 1.0).unwrap();
        assert!(surface_differs(&base, &errored));

        app.colour_dialogs[0].input.set_text("#0f80ff");
        let (select_x, select_y, _cancel_x, _cancel_y, _input_x, _input_y) =
            app.colour_dialogs[0].button_points();
        dialog_click(&mut app, &key, select_x, select_y);
        assert!(app.colour_dialogs.is_empty());
        assert_eq!(app.editor(id).unwrap().colour, "#0f80ff");
        let _ = std::fs::remove_dir_all(dir);
    }

    fn draw_stroke(app: &mut AnnotateApp, key: &str, width: f64, height: f64) {
        let id = key
            .strip_prefix("annotate-")
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap();
        let body = app.editor(id).unwrap().layout(width, height).body;
        let (bx, by) = center(body);
        app.window_event(key, &pointer(PointerKind::Press(0x110), bx, by));
        app.window_event(key, &pointer(PointerKind::Motion, bx + 20.0, by + 10.0));
        app.window_event(
            key,
            &pointer(PointerKind::Release(0x110), bx + 20.0, by + 10.0),
        );
    }

    #[test]
    fn session_roundtrip_restores_multiple_editors_strokes_redo_tool_colour_width_and_titles() {
        let dir = scratch("restore-roundtrip");
        let image = fixture(&dir, "shot.png");
        let mut app = test_app(&dir);
        let id1 = app.open_resolved(&image);
        let id2 = app.open_resolved(&image);
        assert_eq!(app.editor(id1).unwrap().title(), "shot.png");
        assert_eq!(app.editor(id2).unwrap().title(), "shot.png (2)");
        let key1 = format!("annotate-{id1}");
        let key2 = format!("annotate-{id2}");
        app.window_event(
            &key1,
            &WindowEvent::Configure {
                window: tinshell_app::WindowId(1),
                width: 520,
                height: 450,
            },
        );
        let body1 = app.editor(id1).unwrap().layout(520.0, 450.0).body;
        let (bx, by) = center(body1);
        for _ in 0..2 {
            app.window_event(&key1, &pointer(PointerKind::Press(0x110), bx, by));
            app.window_event(&key1, &pointer(PointerKind::Motion, bx + 20.0, by + 10.0));
            app.window_event(
                &key1,
                &pointer(PointerKind::Release(0x110), bx + 20.0, by + 10.0),
            );
        }
        app.window_event(&key1, &ctrl_key("z"));
        app.window_event(&key1, &key_event("a", Some(u32::from('a'))));
        assert!(app.apply_custom_colour(id1, "#123456"));
        let mut config = app.config.clone();
        app.editor_mut(id1).unwrap().set_width_live(16, &mut config);
        app.editor_mut(id1).unwrap().scroll_tools(15.0, 520.0);
        assert_eq!(app.editor(id1).unwrap().tools_scroll, 0.0);

        let body2 = app.editor(id2).unwrap().layout(630.0, 450.0).body;
        let (bx2, by2) = center(body2);
        app.window_event(&key2, &pointer(PointerKind::Press(0x110), bx2, by2));
        app.window_event(&key2, &pointer(PointerKind::Motion, bx2 + 20.0, by2 + 10.0));
        app.window_event(
            &key2,
            &pointer(PointerKind::Release(0x110), bx2 + 20.0, by2 + 10.0),
        );
        app.window_event(&key2, &key_event("h", Some(u32::from('h'))));
        assert!(app.apply_custom_colour(id2, "#abcdef"));
        let recorded = Arc::new(Mutex::new(Recorded::default()));
        let result = app
            .save_newest(&FakeEffects(Arc::clone(&recorded)))
            .unwrap();
        assert!(result.ok);
        assert!(!app.editor(id2).unwrap().dirty);
        let working = app.editor(id2).unwrap().working_path.clone().unwrap();
        assert!(working.exists());

        app.tick(300);
        let session = app.state.windows();
        assert_eq!(session.windows.len(), 2);
        assert_eq!(
            session
                .windows
                .iter()
                .map(|record| record.key.as_str())
                .collect::<Vec<_>>(),
            vec![key1.as_str(), key2.as_str()]
        );
        let payload1 = AnnotateWindowPayload::from_record(&session.windows[0]).unwrap();
        assert_eq!(payload1.strokes.len(), 1);
        assert_eq!(payload1.redo_stack.len(), 1);
        assert_eq!(payload1.mode, "arrow");
        assert_eq!(payload1.colour, "#123456");
        assert_eq!(payload1.line_width, 16.0);
        assert!(payload1.dirty);
        assert_eq!(payload1.tools_scroll, 0.0);
        let payload2 = AnnotateWindowPayload::from_record(&session.windows[1]).unwrap();
        assert_eq!(payload2.strokes.len(), 1);
        assert!(payload2.redo_stack.is_empty());
        assert_eq!(payload2.mode, "highlight");
        assert!(!payload2.dirty);
        assert_eq!(
            payload2.working_path.as_deref(),
            Some(working.to_string_lossy().as_ref())
        );
        assert_ne!(session.windows[0].title, session.windows[1].title);

        app.unmount_lazy();
        assert_eq!(app.editor_count(), 0);
        assert_eq!(app.state.windows().windows.len(), 2);

        let mut restored = test_app(&dir);
        restored.mount_lazy().unwrap();
        settle_loading(&mut restored);
        assert_eq!(restored.editor_count(), 2);
        let restored1 = restored.editor(id1).unwrap();
        assert_eq!(restored1.strokes.len(), 1);
        assert_eq!(restored1.redo_depth(), 1);
        assert!(restored1.dirty);
        assert_eq!(restored1.mode.as_str(), "arrow");
        assert_eq!(restored1.colour, "#123456");
        assert_eq!(restored1.width_live, 16);
        assert_eq!(restored1.tools_scroll, 0.0);
        assert_eq!(restored1.mapped_size(&restored.config), (520.0, 450.0));
        let restored2 = restored.editor(id2).unwrap();
        assert_eq!(restored2.strokes.len(), 1);
        assert_eq!(restored2.redo_depth(), 0);
        assert!(!restored2.dirty);
        assert_eq!(restored2.mode.as_str(), "highlight");
        assert_eq!(restored2.colour, "#abcdef");
        assert_eq!(restored2.working_path.as_deref(), Some(working.as_path()));
        assert_eq!(restored.active_key.as_deref(), Some(key2.as_str()));
        restored.editor_mut(id1).unwrap().redo();
        assert_eq!(restored.editor(id1).unwrap().strokes.len(), 2);
        assert_eq!(restored.editor(id1).unwrap().redo_depth(), 0);

        let bindings = restored.window_bindings();
        assert_eq!(
            bindings
                .iter()
                .map(|binding| binding.key.as_str())
                .collect::<Vec<_>>(),
            vec![key1.as_str(), key2.as_str()]
        );
        let titles: Vec<String> = bindings
            .iter()
            .filter_map(|binding| match &binding.spec.kind {
                tinshell_window::WindowKind::Xdg { title, .. } => Some(title.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(titles.len(), 2);
        assert_ne!(titles[0], titles[1]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn explicit_close_records_closed_stack_while_unmount_and_restart_keep_open_records() {
        let dir = scratch("closed-record");
        let image = fixture(&dir, "shot.png");
        let mut app = test_app(&dir);
        let id = app.open_resolved(&image);
        let key = format!("annotate-{id}");
        draw_stroke(&mut app, &key, 630.0, 450.0);
        app.tick(300);
        assert_eq!(app.state.closed().len(), 0);
        assert!(app.close_editor(id));
        assert_eq!(app.state.windows().windows.len(), 0);
        let closed = app.state.closed();
        assert_eq!(closed.len(), 1);
        assert_eq!(closed[0].key.as_deref(), Some("annotate-1"));
        assert_eq!(closed[0].state.strokes.len(), 1);
        assert!(
            closed[0]
                .state
                .source_path
                .as_deref()
                .is_some_and(|path| path.ends_with("shot.png"))
        );
        assert!(
            closed[0]
                .geometry
                .as_ref()
                .is_some_and(|geometry| geometry.w == 630.0 && geometry.h == 450.0)
        );
        assert_eq!(app.editor_count(), 0);

        // Lazy unmount preserves open records and does not add closed entries.
        let id2 = app.open_resolved(&image);
        let key2 = format!("annotate-{id2}");
        draw_stroke(&mut app, &key2, 630.0, 450.0);
        app.tick(600);
        app.unmount_lazy();
        assert_eq!(app.editor_count(), 0);
        assert_eq!(app.state.windows().windows.len(), 1);
        assert_eq!(app.state.closed().len(), 1);

        let mut restored = test_app(&dir);
        restored.mount_lazy().unwrap();
        settle_loading(&mut restored);
        assert_eq!(restored.editor_count(), 1);
        let restored_id = restored.editors[0].id;
        assert!(restored.close_editor_with_mode(restored_id, CloseMode::Unmount));
        assert_eq!(restored.editor_count(), 0);
        assert_eq!(restored.state.windows().windows.len(), 1);
        assert_eq!(restored.state.closed().len(), 1);

        let restart_id = restored.open_resolved(&image);
        restored.tick(700);
        let open_before = restored.state.windows().windows.len();
        let _ = restored.close_editor_with_mode(restart_id, CloseMode::Restart);
        assert_eq!(restored.state.windows().windows.len(), open_before);
        assert_eq!(restored.state.closed().len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reopen_last_restores_image_strokes_history_dirty_and_saved_workspace() {
        let dir = scratch("reopen-state");
        let image = fixture(&dir, "shot.png");
        let (mut app, log) = test_app_with_bridge(&dir);
        app.set_workspace_context(
            vec![
                PlacementWorkspace {
                    id: 1.0,
                    name: Some("one".into()),
                },
                PlacementWorkspace {
                    id: 4.0,
                    name: Some("4".into()),
                },
            ],
            Some(1.0),
        );
        app.output_event(&OutputEvent {
            output: OutputInfo {
                id: tinshell_app::OutputId(1),
                mode_width: 1920,
                mode_height: 1080,
                scale: 1,
                ..OutputInfo::default()
            },
            change: tinshell_app::event::OutputChange::Added,
        });
        let id = app.open_resolved(&image);
        let key = format!("annotate-{id}");
        app.placement.set_geometry(
            key.clone(),
            WindowGeometry {
                x: 200.0,
                y: 100.0,
                w: 630.0,
                h: 450.0,
                workspace_id: Some(4.0),
                workspace_name: Some("4".into()),
                output_name: None,
                output_description: None,
            },
        );
        app.editor_mut(id)
            .unwrap()
            .push_stroke(crate::tools::Stroke::Arrow {
                colour: "#fff".into(),
                width: 2.0,
                from: [0.0, 0.0],
                to: [4.0, 4.0],
            });
        app.editor_mut(id)
            .unwrap()
            .push_stroke(crate::tools::Stroke::Freehand {
                colour: "#fff".into(),
                width: 2.0,
                points: vec![[1.0, 1.0], [2.0, 2.0]],
                highlighter: false,
            });
        app.editor_mut(id).unwrap().undo();
        assert_eq!(app.editor(id).unwrap().strokes.len(), 1);
        assert_eq!(app.editor(id).unwrap().redo_depth(), 1);
        assert!(app.editor(id).unwrap().dirty);
        assert!(app.close_editor(id));
        assert_eq!(app.editor_count(), 0);
        {
            let mut captured = log.lock().unwrap();
            captured.eval.clear();
            captured.dispatch.clear();
        }

        app.reopen_or_blank();
        settle_loading(&mut app);
        assert_eq!(app.editor_count(), 1);
        let restored_id = app.editors[0].id;
        let editor = app.editor(restored_id).unwrap();
        assert_eq!(editor.image.as_ref().unwrap().path, image);
        assert_eq!(editor.strokes.len(), 1);
        assert_eq!(editor.redo_depth(), 1);
        assert!(editor.dirty);
        assert_eq!(editor.title(), "shot.png");
        assert!(app.state.closed().is_empty());
        {
            let captured = log.lock().unwrap();
            assert_eq!(captured.eval.len(), 1);
            assert!(
                captured.eval[0].contains("workspace = \"4 silent\""),
                "{}",
                captured.eval[0]
            );
            assert!(
                captured.eval[0].contains("move = { 200, 100 }"),
                "{}",
                captured.eval[0]
            );
            assert!(
                captured.eval[0].contains("size = { 630, 450 }"),
                "{}",
                captured.eval[0]
            );
            assert_eq!(captured.dispatch, vec!["hl.dsp.focus({ workspace = 4 })"]);
        }
        let restored_key = format!("annotate-{restored_id}");
        let placed = app.placement.geometry(&restored_key).unwrap();
        assert_eq!(placed.workspace_id, Some(4.0));
        assert_eq!((placed.x, placed.y), (200.0, 100.0));
        app.editor_mut(restored_id).unwrap().redo();
        assert_eq!(app.editor(restored_id).unwrap().strokes.len(), 2);
        app.editor_mut(restored_id).unwrap().undo();
        assert_eq!(app.editor(restored_id).unwrap().strokes.len(), 1);
        assert_eq!(app.editor(restored_id).unwrap().redo_depth(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reopen_last_restores_full_edit_history_through_state_file() {
        let dir = scratch("reopen-full-history");
        let image = fixture(&dir, "shot.png");
        let mut app = test_app(&dir);
        let id = app.open_resolved(&image);
        let key = format!("annotate-{id}");
        draw_stroke(&mut app, &key, 630.0, 450.0);
        draw_stroke(&mut app, &key, 630.0, 450.0);
        app.editor_mut(id).unwrap().undo();
        assert_eq!(app.editor(id).unwrap().strokes.len(), 1);
        assert_eq!(app.editor(id).unwrap().redo_depth(), 1);
        assert!(app.editor(id).unwrap().can_undo());
        assert!(app.editor(id).unwrap().dirty);
        app.editor_mut(id)
            .unwrap()
            .set_mode(crate::tools::ToolMode::Arrow);
        app.editor_mut(id).unwrap().set_colour("#123456");
        let mut config = app.config.clone();
        app.editor_mut(id).unwrap().set_width_live(19, &mut config);
        assert!(app.close_editor(id));
        let closed = app.state.closed();
        assert_eq!(closed.len(), 1);
        assert_eq!(closed[0].state.strokes.len(), 1);
        assert_eq!(closed[0].state.redo_stack.len(), 1);
        assert_eq!(closed[0].state.undo_steps.len(), 1);
        assert_eq!(closed[0].state.redo_steps.len(), 1);
        assert!(closed[0].state.dirty);

        let mut fresh = test_app(&dir);
        fresh.reopen_or_blank();
        settle_loading(&mut fresh);
        assert_eq!(fresh.editor_count(), 1);
        let restored = fresh.newest().unwrap();
        assert_eq!(restored.strokes.len(), 1);
        assert_eq!(restored.redo_depth(), 1);
        assert!(restored.can_undo());
        assert!(restored.can_redo());
        assert!(restored.dirty);
        assert_eq!(restored.mode, crate::tools::ToolMode::Arrow);
        assert_eq!(restored.colour, "#123456");
        assert_eq!(restored.width_live, 19);
        assert_eq!(restored.image.as_ref().unwrap().path, image);
        let restored_id = restored.id;
        fresh.editor_mut(restored_id).unwrap().undo();
        assert_eq!(fresh.editor(restored_id).unwrap().strokes.len(), 0);
        assert_eq!(fresh.editor(restored_id).unwrap().redo_depth(), 2);
        fresh.editor_mut(restored_id).unwrap().redo();
        assert_eq!(fresh.editor(restored_id).unwrap().strokes.len(), 1);
        fresh.editor_mut(restored_id).unwrap().redo();
        assert_eq!(fresh.editor(restored_id).unwrap().strokes.len(), 2);
        for index in 0..2 {
            match &fresh.editor(restored_id).unwrap().strokes[index] {
                crate::tools::Stroke::Freehand { points, .. } => {
                    assert_eq!(points.len(), 2, "stroke {index} keeps its dragged points");
                }
                other => panic!("expected freehand stroke, got {other:?}"),
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reopen_last_preserves_working_path_and_dirty_unsaved_edits() {
        let dir = scratch("reopen-working-dirty");
        let image = fixture(&dir, "shot.png");
        let mut app = test_app(&dir);
        let id = app.open_resolved(&image);
        let key = format!("annotate-{id}");
        draw_stroke(&mut app, &key, 630.0, 450.0);
        let recorded = Arc::new(Mutex::new(Recorded::default()));
        let saved = app
            .save_newest(&FakeEffects(Arc::clone(&recorded)))
            .unwrap();
        assert!(saved.ok);
        let working = app.editor(id).unwrap().working_path.clone().unwrap();
        assert!(working.exists());
        assert!(!app.editor(id).unwrap().dirty);
        draw_stroke(&mut app, &key, 630.0, 450.0);
        assert!(app.editor(id).unwrap().dirty);
        assert!(app.close_editor(id));
        let closed = app.state.closed();
        assert_eq!(closed.len(), 1);
        assert!(closed[0].state.dirty);
        assert_eq!(
            closed[0].state.working_path.as_deref(),
            Some(working.to_string_lossy().as_ref())
        );

        let mut fresh = test_app(&dir);
        fresh.reopen_or_blank();
        settle_loading(&mut fresh);
        let restored = fresh.newest().unwrap();
        assert_eq!(restored.working_path.as_deref(), Some(working.as_path()));
        assert!(restored.dirty);
        assert_eq!(restored.strokes.len(), 2);
        assert!(restored.can_undo());
        assert_eq!(restored.redo_depth(), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reopen_last_skips_missing_images_and_falls_back_to_blank_when_exhausted() {
        let dir = scratch("reopen-missing");
        let first = fixture(&dir, "first.png");
        let second = fixture(&dir, "second.png");
        let mut app = test_app(&dir);
        let a = app.open_resolved(&first);
        assert!(app.close_editor(a));
        let b = app.open_resolved(&second);
        assert!(app.close_editor(b));
        assert_eq!(app.state.closed().len(), 2);
        std::fs::remove_file(&second).unwrap();
        app.reopen_or_blank();
        settle_loading(&mut app);
        assert_eq!(app.editor_count(), 1);
        assert_eq!(
            app.editor(app.editors[0].id)
                .unwrap()
                .image
                .as_ref()
                .unwrap()
                .path,
            first
        );
        assert!(app.state.closed().is_empty());

        let rid = app.editors[0].id;
        assert!(app.close_editor(rid));
        std::fs::remove_file(&first).unwrap();
        app.reopen_or_blank();
        settle_loading(&mut app);
        assert_eq!(app.editor_count(), 1);
        assert!(app.editor(app.editors[0].id).unwrap().image.is_none());
        assert!(app.state.closed().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reopen_clamps_missing_output_and_restores_saved_workspace() {
        let dir = scratch("reopen-clamp");
        let image = fixture(&dir, "shot.png");
        let (mut app, log) = test_app_with_bridge(&dir);
        app.set_workspace_context(
            vec![
                PlacementWorkspace {
                    id: 1.0,
                    name: Some("one".into()),
                },
                PlacementWorkspace {
                    id: 5.0,
                    name: Some("five".into()),
                },
            ],
            Some(5.0),
        );
        app.output_event(&OutputEvent {
            output: OutputInfo {
                id: tinshell_app::OutputId(1),
                mode_width: 1920,
                mode_height: 1080,
                scale: 1,
                ..OutputInfo::default()
            },
            change: tinshell_app::event::OutputChange::Added,
        });
        let id = app.open_resolved(&image);
        let key = format!("annotate-{id}");
        app.placement.set_geometry(
            key.clone(),
            WindowGeometry {
                x: 3000.0,
                y: 1400.0,
                w: 630.0,
                h: 450.0,
                workspace_id: Some(9.0),
                workspace_name: Some("far".into()),
                output_name: Some("MISSING".into()),
                output_description: None,
            },
        );
        assert!(app.close_editor(id));
        {
            let mut captured = log.lock().unwrap();
            captured.eval.clear();
            captured.dispatch.clear();
        }
        app.reopen_or_blank();
        settle_loading(&mut app);
        assert_eq!(app.editor_count(), 1);
        {
            let captured = log.lock().unwrap();
            assert_eq!(captured.eval.len(), 1);
            assert!(
                captured.eval[0].contains("workspace = \"9 silent\""),
                "{}",
                captured.eval[0]
            );
            assert!(
                captured.eval[0].contains("move = { 1290, 630 }"),
                "{}",
                captured.eval[0]
            );
            assert_eq!(captured.dispatch, vec!["hl.dsp.focus({ workspace = 9 })"]);
        }
        let _ = std::fs::remove_dir_all(dir);

        let dir2 = scratch("reopen-clamp-unnamed");
        let image2 = fixture(&dir2, "shot.png");
        let (mut app2, log2) = test_app_with_bridge(&dir2);
        app2.set_workspace_context(
            vec![
                PlacementWorkspace {
                    id: 1.0,
                    name: Some("one".into()),
                },
                PlacementWorkspace {
                    id: 5.0,
                    name: Some("five".into()),
                },
            ],
            Some(5.0),
        );
        app2.output_event(&OutputEvent {
            output: OutputInfo {
                id: tinshell_app::OutputId(1),
                mode_width: 1920,
                mode_height: 1080,
                scale: 1,
                ..OutputInfo::default()
            },
            change: tinshell_app::event::OutputChange::Added,
        });
        let id2 = app2.open_resolved(&image2);
        let key2 = format!("annotate-{id2}");
        app2.placement.set_geometry(
            key2.clone(),
            WindowGeometry {
                x: 40.0,
                y: 50.0,
                w: 630.0,
                h: 450.0,
                workspace_id: Some(9.0),
                workspace_name: None,
                output_name: None,
                output_description: None,
            },
        );
        assert!(app2.close_editor(id2));
        {
            let mut captured = log2.lock().unwrap();
            captured.eval.clear();
            captured.dispatch.clear();
        }
        app2.reopen_or_blank();
        settle_loading(&mut app2);
        assert_eq!(app2.editor_count(), 1);
        {
            let captured = log2.lock().unwrap();
            assert_eq!(captured.eval.len(), 1);
            assert!(
                captured.eval[0].contains("workspace = \"5 silent\""),
                "{}",
                captured.eval[0]
            );
            assert_eq!(captured.dispatch, vec!["hl.dsp.focus({ workspace = 5 })"]);
        }
        let _ = std::fs::remove_dir_all(dir2);
    }

    #[test]
    fn reopen_with_empty_closed_stack_opens_a_blank_editor() {
        let dir = scratch("reopen-empty");
        let mut app = test_app(&dir);
        app.reopen_or_blank();
        assert_eq!(app.editor_count(), 1);
        assert!(app.editor(app.editors[0].id).unwrap().image.is_none());
        assert_eq!(app.pending_placements(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn user_close_removes_record_while_unmount_preserves_records() {
        let dir = scratch("close-record");
        let image = fixture(&dir, "shot.png");
        let mut app = test_app(&dir);
        let id = app.open_resolved(&image);
        app.tick(300);
        assert_eq!(app.state.windows().windows.len(), 1);
        assert!(app.close_editor(id));
        assert!(app.state.windows().windows.is_empty());
        assert_eq!(app.editor_count(), 0);

        let mut empty = test_app(&dir);
        empty.mount_lazy().unwrap();
        settle_loading(&mut empty);
        assert_eq!(empty.editor_count(), 0);

        let id = app.open_resolved(&image);
        app.tick(600);
        assert_eq!(app.state.windows().windows.len(), 1);
        app.unmount_lazy();
        assert_eq!(app.editor_count(), 0);
        assert_eq!(app.state.windows().windows.len(), 1);

        let mut restored = test_app(&dir);
        restored.mount_lazy().unwrap();
        settle_loading(&mut restored);
        assert_eq!(restored.editor_count(), 1);
        let restored_id = restored.editors[0].id;
        assert_eq!(restored_id, id);
        assert!(restored.close_editor_with_mode(restored_id, CloseMode::Unmount));
        assert_eq!(restored.editor_count(), 0);
        assert_eq!(restored.state.windows().windows.len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn debounced_snapshots_wait_for_deadline_and_write_on_change() {
        let dir = scratch("snapshot-debounce");
        let image = fixture(&dir, "shot.png");
        let mut app = test_app(&dir);
        let id = app.open_resolved(&image);
        assert!(!app.state.path().exists());
        app.tick(100);
        assert!(!app.state.path().exists());
        app.tick(300);
        assert!(app.state.path().exists());
        let first = AnnotateWindowPayload::from_record(&app.state.windows().windows[0]).unwrap();
        assert_eq!(first.colour, "#8ab5f7");

        assert!(app.apply_custom_colour(id, "#010203"));
        app.tick(350);
        app.tick(450);
        let before = AnnotateWindowPayload::from_record(&app.state.windows().windows[0]).unwrap();
        assert_eq!(before.colour, "#8ab5f7");
        app.tick(600);
        let after = AnnotateWindowPayload::from_record(&app.state.windows().windows[0]).unwrap();
        assert_eq!(after.colour, "#010203");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn missing_image_records_prune_and_working_target_is_a_fallback() {
        let dir = scratch("missing-image");
        let image = fixture(&dir, "shot.png");
        let mut app = test_app(&dir);
        let id = app.open_resolved(&image);
        let key = format!("annotate-{id}");
        draw_stroke(&mut app, &key, 630.0, 450.0);
        app.tick(300);
        assert_eq!(app.state.windows().windows.len(), 1);
        std::fs::remove_file(&image).unwrap();
        assert!(!app.restore_signal());
        app.unmount_lazy();

        let mut pruned = test_app(&dir);
        pruned.mount_lazy().unwrap();
        assert_eq!(pruned.editor_count(), 0);
        assert!(pruned.state.windows().windows.is_empty());

        let source = fixture(&dir, "source.png");
        let mut saved_app = test_app(&dir);
        let saved_id = saved_app.open_resolved(&source);
        let saved_key = format!("annotate-{saved_id}");
        draw_stroke(&mut saved_app, &saved_key, 630.0, 450.0);
        let recorded = Arc::new(Mutex::new(Recorded::default()));
        let result = saved_app
            .save_newest(&FakeEffects(Arc::clone(&recorded)))
            .unwrap();
        assert!(result.ok);
        let working = saved_app
            .editor(saved_id)
            .unwrap()
            .working_path
            .clone()
            .unwrap();
        saved_app.tick(600);
        std::fs::remove_file(&source).unwrap();
        saved_app.unmount_lazy();

        let mut fallback = test_app(&dir);
        fallback.mount_lazy().unwrap();
        settle_loading(&mut fallback);
        assert_eq!(fallback.editor_count(), 1);
        let editor = fallback.editor(saved_id).unwrap();
        assert!(editor.strokes.is_empty());
        assert!(!editor.dirty);
        assert_eq!(
            editor.image.as_ref().map(|image| image.path.as_path()),
            Some(working.as_path())
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn restore_clamps_saved_geometry_to_primary_output_and_current_workspace() {
        let dir = scratch("restore-clamp");
        let image = fixture(&dir, "shot.png");
        let env = env(&dir);
        let paths = env.paths.clone();
        let image_text = image.to_string_lossy().into_owned();
        let payload = AnnotateWindowPayload {
            source_path: Some(image_text.clone()),
            image_path: Some(image_text),
            dirty: true,
            title_base: Some("shot.png".into()),
            ..AnnotateWindowPayload::default()
        };
        let geometry = WindowGeometry {
            x: 2500.0,
            y: 1400.0,
            w: 630.0,
            h: 450.0,
            workspace_id: Some(9.0),
            workspace_name: Some("far".into()),
            output_name: Some("MISSING".into()),
            output_description: None,
        };
        let session = WindowSession {
            windows: vec![
                WindowRecord::new("annotate-1", "shot.png", geometry.clone())
                    .with_state(payload.to_value()),
                WindowRecord::new("annotate-2", "shot.png", geometry)
                    .with_state(payload.to_value()),
            ],
            active: Some("annotate-2".into()),
        };
        let mut state = AnnotateState::for_paths(&paths);
        assert!(state.set_windows(&session));

        let (mut app, log) = test_app_with_bridge(&dir);
        app.set_workspace_context(
            vec![
                PlacementWorkspace {
                    id: 1.0,
                    name: Some("one".into()),
                },
                PlacementWorkspace {
                    id: 5.0,
                    name: Some("five".into()),
                },
            ],
            Some(5.0),
        );
        app.output_event(&OutputEvent {
            output: OutputInfo {
                id: tinshell_app::OutputId(1),
                mode_width: 1920,
                mode_height: 1080,
                scale: 1,
                ..OutputInfo::default()
            },
            change: tinshell_app::event::OutputChange::Added,
        });
        app.mount_lazy().unwrap();
        settle_loading(&mut app);
        assert_eq!(app.editor_count(), 2);
        let codes = log.lock().unwrap().eval.clone();
        assert_eq!(codes.len(), 2);
        for code in &codes {
            assert!(code.contains("workspace = \"5 silent\""), "{code}");
            assert!(code.contains("move = { 1290, 630 }"), "{code}");
            assert!(code.contains("size = { 630, 450 }"), "{code}");
        }
        assert_ne!(codes[0], codes[1]);
        let bindings = app.window_bindings();
        assert_eq!(
            bindings
                .iter()
                .map(|binding| binding.key.as_str())
                .collect::<Vec<_>>(),
            vec!["annotate-1", "annotate-2"]
        );
        let titles: Vec<String> = bindings
            .iter()
            .filter_map(|binding| match &binding.spec.kind {
                tinshell_window::WindowKind::Xdg { title, .. } => Some(title.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(titles.len(), 2);
        assert_ne!(titles[0], titles[1]);
        assert_eq!(app.active_key.as_deref(), Some("annotate-2"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn annotate_colour_dialog_clicks_place_caret_in_hex_entry() {
        use tinshell_app::PointerKind;
        let dir = scratch("dialog-click-caret");
        let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
        let image = fixture(&dir, "shot.png");
        let id = app.open_resolved(&image);
        let editor = app.editor(id).unwrap();
        let mut colour = ColourDialog::new(editor);
        let len = colour.input.char_count();
        let y = 274.0 + 16.0;
        for target in [0usize, 3, len] {
            colour.input.set_cursor(target);
            let x = colour.input_caret_x(target) + 0.5;
            colour.handle_pointer(PointerKind::Press(0x110), x, y, 0);
            assert_eq!(colour.input.cursor(), target);
            colour.handle_pointer(PointerKind::Release(0x110), x, y, 0);
        }
        colour.input.set_cursor(0);
        let start = colour.input_caret_x(1) + 0.5;
        let end = colour.input_caret_x(5) + 0.5;
        colour.handle_pointer(PointerKind::Press(0x110), start, y, 0);
        colour.handle_pointer(PointerKind::Motion, end, y, 0);
        assert_eq!(colour.input.selection(), Some((1, 5)));
        colour.handle_pointer(PointerKind::Release(0x110), end, y, 0);
        let selected_colour = colour.render(1.0, &app.config).unwrap();
        colour.input.clear_selection();
        let plain_colour = colour.render(1.0, &app.config).unwrap();
        assert!(surface_differs(&selected_colour, &plain_colour));
        let (_, _, _, _, hex_x, hex_y) = colour.button_points();
        assert_eq!(
            colour.pointer_cursor(hex_x, hex_y),
            tinshell_ui::CursorRole::Text
        );
        assert_eq!(
            colour.pointer_cursor(1.0, 1.0),
            tinshell_ui::CursorRole::Default
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn ctrl_drag_on_canvas_offers_file_backed_image_and_plain_drag_still_draws() {
        let dir = scratch("drag-out");
        let mut app = test_app(&dir);
        let image = fixture(&dir, "shot.png");
        let id = app.open_resolved(&image);
        let key = format!("annotate-{id}");
        let (width, height) = app.editor(id).unwrap().mapped_size(&app.config);
        let body = app.editor(id).unwrap().layout(width, height).body;
        let (cx, cy) = center(body);
        let with_ctrl =
            |kind: PointerKind, x: f64, y: f64, serial: Option<u32>| WindowEvent::Pointer {
                window: tinshell_app::WindowId(1),
                kind,
                source: tinshell_app::InputSource::Pointer,
                x,
                y,
                modifiers: tinshell_app::KeyModifiers {
                    ctrl: true,
                    ..tinshell_app::KeyModifiers::default()
                },
                serial,
            };

        // A plain drag stays a stroke drawing gesture.
        app.window_event(&key, &pointer(PointerKind::Press(0x110), cx, cy));
        app.window_event(&key, &pointer(PointerKind::Motion, cx + 20.0, cy + 10.0));
        app.window_event(
            &key,
            &pointer(PointerKind::Release(0x110), cx + 20.0, cy + 10.0),
        );
        assert_eq!(app.editor(id).unwrap().strokes.len(), 1);
        assert!(app.take_drag_start().is_none());

        // Ctrl+drag on the canvas requests one file URI-list drag of the source
        // image and draws nothing.
        let id2 = app.open_resolved(&image);
        let key2 = format!("annotate-{id2}");
        app.window_event(
            &key2,
            &with_ctrl(PointerKind::Press(0x110), cx, cy, Some(55)),
        );
        app.window_event(
            &key2,
            &with_ctrl(
                PointerKind::Motion,
                cx + IMAGE_DRAG_THRESHOLD_PX + 4.0,
                cy,
                None,
            ),
        );
        let request = app.take_drag_start().expect("image drag request");
        assert_eq!(request.serial, 55);
        assert_eq!(request.paths, vec![image.to_string_lossy().into_owned()]);
        assert!(request.text.is_none());
        assert_eq!((request.icon.width(), request.icon.height()), (42, 42));
        assert!(app.editor(id2).unwrap().strokes.is_empty());
        assert!(!app.editor(id2).unwrap().dirty);
        app.window_event(
            &key2,
            &with_ctrl(PointerKind::Release(0x110), cx + 20.0, cy, None),
        );
        assert!(app.take_drag_start().is_none());
        assert!(app.editor(id2).unwrap().strokes.is_empty());

        // An in-memory document offers no file payload and draws no stray stroke.
        let surface = tinshell_ui::HeadlessSurface::render(
            tinshell_ui::RenderTarget::new(12.0, 8.0, 1.0),
            |_| {},
        )
        .unwrap();
        app.editor_mut(id2)
            .unwrap()
            .load_pasted_image(surface, "pasted.png");
        app.window_event(
            &key2,
            &with_ctrl(PointerKind::Press(0x110), cx, cy, Some(61)),
        );
        app.window_event(
            &key2,
            &with_ctrl(
                PointerKind::Motion,
                cx + IMAGE_DRAG_THRESHOLD_PX + 4.0,
                cy,
                None,
            ),
        );
        assert!(app.take_drag_start().is_none());
        assert!(app.editor(id2).unwrap().strokes.is_empty());
        app.window_event(
            &key2,
            &with_ctrl(PointerKind::Release(0x110), cx + 20.0, cy, None),
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dropping_an_image_replaces_the_target_editor_undoably_and_refuses_non_images() {
        use crate::tools::Stroke;

        let dir = scratch("drop-events");
        let mut app = test_app(&dir);
        let first = fixture(&dir, "first.png");
        let second = fixture(&dir, "second.png");
        let text = dir.join("note.txt");
        std::fs::write(&text, b"not an image").unwrap();
        let missing = dir.join("absent.png");
        let id1 = app.open_resolved(&first);
        let id2 = app.open_resolved(&first);
        let key2 = format!("annotate-{id2}");
        app.editor_mut(id2).unwrap().push_stroke(Stroke::Arrow {
            colour: "#fff".into(),
            width: 2.0,
            from: [0.0, 0.0],
            to: [4.0, 4.0],
        });
        assert!(app.editor(id2).unwrap().dirty);

        let drop = |paths: Vec<String>| WindowEvent::DndDrop {
            window: tinshell_app::WindowId(1),
            x: 20.0,
            y: 80.0,
            paths,
            action: tinshell_app::DragAction::Copy,
        };
        app.window_event(&key2, &drop(vec![second.to_string_lossy().into_owned()]));
        assert!(app.editor(id2).unwrap().loading);
        settle_loading(&mut app);
        let editor = app.editor(id2).unwrap();
        assert_eq!(editor.image.as_ref().unwrap().path, second);
        assert_eq!(editor.source_path.as_deref(), Some(second.as_path()));
        assert!(editor.working_path.is_none());
        assert!(!editor.in_memory);
        assert!(!editor.dirty);
        assert!(editor.strokes.is_empty());
        assert_eq!(editor.title(), "second.png");
        assert_eq!(app.editor(id1).unwrap().image.as_ref().unwrap().path, first);

        app.editor_mut(id2).unwrap().undo();
        let editor = app.editor(id2).unwrap();
        assert_eq!(editor.image.as_ref().unwrap().path, first);
        assert_eq!(editor.source_path.as_deref(), Some(first.as_path()));
        assert_eq!(editor.strokes.len(), 1);
        assert!(editor.dirty);
        assert_eq!(editor.title(), "first.png");

        app.window_event(&key2, &drop(vec![text.to_string_lossy().into_owned()]));
        assert!(app.editor(id2).unwrap().loading);
        settle_loading(&mut app);
        let editor = app.editor(id2).unwrap();
        assert_eq!(editor.image.as_ref().unwrap().path, first);
        assert_eq!(editor.strokes.len(), 1);
        assert!(editor.dirty);
        assert_eq!(editor.flash.as_deref(), Some("not an image"));

        app.window_event(&key2, &drop(vec![missing.to_string_lossy().into_owned()]));
        settle_loading(&mut app);
        let editor = app.editor(id2).unwrap();
        assert_eq!(editor.image.as_ref().unwrap().path, first);
        assert_eq!(editor.strokes.len(), 1);
        assert_eq!(editor.flash.as_deref(), Some("file not found"));
        assert!(!editor.loading);
        app.window_event(&key2, &key_event("h", Some(u32::from('h'))));
        assert_eq!(app.editor(id2).unwrap().mode, ToolMode::Highlight);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cursor_mode_plain_drag_starts_image_drag_and_shows_grab_cursor() {
        let dir = scratch("cursor-drag");
        let mut app = test_app(&dir);
        let image = fixture(&dir, "shot.png");
        let id = app.open_resolved(&image);
        let key = format!("annotate-{id}");
        let (width, height) = app.editor(id).unwrap().mapped_size(&app.config);
        let body = app.editor(id).unwrap().layout(width, height).body;
        let (cx, cy) = center(body);
        let plain = |kind: PointerKind, x: f64, y: f64, serial: Option<u32>| WindowEvent::Pointer {
            window: tinshell_app::WindowId(1),
            kind,
            source: tinshell_app::InputSource::Pointer,
            x,
            y,
            modifiers: tinshell_app::KeyModifiers::default(),
            serial,
        };

        // With a selected tool a plain drag still draws a stroke.
        app.window_event(&key, &plain(PointerKind::Press(0x110), cx, cy, Some(10)));
        app.window_event(
            &key,
            &plain(PointerKind::Motion, cx + 20.0, cy + 10.0, None),
        );
        app.window_event(
            &key,
            &plain(PointerKind::Release(0x110), cx + 20.0, cy + 10.0, None),
        );
        assert_eq!(app.editor(id).unwrap().strokes.len(), 1);
        assert!(app.take_drag_start().is_none());

        // Cursor mode: plain drag starts the Wayland drag-out, draws nothing,
        // and shows Grab/Grabbing over the canvas.
        app.editor_mut(id).unwrap().set_mode(ToolMode::Cursor);
        assert_eq!(
            app.pointer_cursor(&key, cx, cy),
            tinshell_ui::CursorRole::Grab
        );
        app.window_event(&key, &plain(PointerKind::Press(0x110), cx, cy, Some(71)));
        app.window_event(
            &key,
            &plain(
                PointerKind::Motion,
                cx + IMAGE_DRAG_THRESHOLD_PX + 4.0,
                cy,
                None,
            ),
        );
        assert_eq!(
            app.pointer_cursor(&key, cx + 12.0, cy),
            tinshell_ui::CursorRole::Grabbing
        );
        let request = app.take_drag_start().expect("cursor-mode image drag");
        assert_eq!(request.serial, 71);
        assert_eq!(request.paths, vec![image.to_string_lossy().into_owned()]);
        assert!(request.text.is_none());
        assert_eq!((request.icon.width(), request.icon.height()), (42, 42));
        assert_eq!(app.editor(id).unwrap().strokes.len(), 1);
        app.window_event(
            &key,
            &plain(PointerKind::Release(0x110), cx + 12.0, cy, None),
        );
        assert!(app.take_drag_start().is_none());
        assert_eq!(
            app.pointer_cursor(&key, cx, cy),
            tinshell_ui::CursorRole::Grab
        );
        assert_eq!(app.editor(id).unwrap().strokes.len(), 1);

        // Escape in the editor window deselects the tool into cursor mode.
        app.editor_mut(id).unwrap().set_mode(ToolMode::Freehand);
        app.window_event(
            &key,
            &WindowEvent::Key {
                window: tinshell_app::WindowId(1),
                keycode: 0,
                keysym: Some(0xff1b),
                utf8: None,
                pressed: true,
                modifiers: tinshell_app::KeyModifiers::default(),
            },
        );
        assert_eq!(app.editor(id).unwrap().mode, ToolMode::Cursor);

        // Ctrl+drag remains a harmless fallback with a tool selected.
        app.editor_mut(id).unwrap().set_mode(ToolMode::Freehand);
        let with_ctrl =
            |kind: PointerKind, x: f64, y: f64, serial: Option<u32>| WindowEvent::Pointer {
                window: tinshell_app::WindowId(1),
                kind,
                source: tinshell_app::InputSource::Pointer,
                x,
                y,
                modifiers: tinshell_app::KeyModifiers {
                    ctrl: true,
                    ..tinshell_app::KeyModifiers::default()
                },
                serial,
            };
        app.window_event(
            &key,
            &with_ctrl(PointerKind::Press(0x110), cx, cy, Some(72)),
        );
        app.window_event(
            &key,
            &with_ctrl(
                PointerKind::Motion,
                cx + IMAGE_DRAG_THRESHOLD_PX + 4.0,
                cy,
                None,
            ),
        );
        let fallback = app.take_drag_start().expect("ctrl drag fallback");
        assert_eq!(fallback.serial, 72);
        assert_eq!(app.editor(id).unwrap().strokes.len(), 1);
        app.window_event(
            &key,
            &with_ctrl(PointerKind::Release(0x110), cx + 12.0, cy, None),
        );

        // Cursor mode on an in-memory document draws nothing and starts no drag.
        app.editor_mut(id).unwrap().set_mode(ToolMode::Cursor);
        let surface = tinshell_ui::HeadlessSurface::render(
            tinshell_ui::RenderTarget::new(12.0, 8.0, 1.0),
            |_| {},
        )
        .unwrap();
        app.editor_mut(id)
            .unwrap()
            .load_pasted_image(surface, "pasted.png");
        app.window_event(&key, &plain(PointerKind::Press(0x110), cx, cy, Some(73)));
        app.window_event(
            &key,
            &plain(
                PointerKind::Motion,
                cx + IMAGE_DRAG_THRESHOLD_PX + 4.0,
                cy,
                None,
            ),
        );
        assert!(app.take_drag_start().is_none());
        assert!(app.editor(id).unwrap().strokes.is_empty());
        app.window_event(
            &key,
            &plain(PointerKind::Release(0x110), cx + 12.0, cy, None),
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn status_name_hovers_and_click_opens_portal_image_picker() {
        let dir = scratch("status-name");
        let mut app = test_app(&dir);
        let image = fixture(&dir, "shot.png");
        let id = app.open_resolved(&image);
        let key = format!("annotate-{id}");
        let (width, height) = app.editor(id).unwrap().mapped_size(&app.config);
        let name = app
            .editor(id)
            .unwrap()
            .status_name_rect(width, height)
            .unwrap();
        let (x, y) = (name.x + 2.0, name.y + 2.0);
        app.window_event(&key, &pointer(PointerKind::Motion, x, y));
        assert_eq!(
            app.editor(id).unwrap().hovered,
            Some(crate::layout::ids::STATUS_NAME)
        );
        assert_eq!(
            app.pointer_cursor(&key, x, y),
            tinshell_ui::CursorRole::Grab
        );
        app.window_event(&key, &pointer(PointerKind::Press(0x110), x, y));
        app.window_event(&key, &pointer(PointerKind::Release(0x110), x, y));
        assert_eq!(app.prompts.len(), 1);
        assert_eq!(app.prompts[0].kind, PromptKind::OpenImage);

        let status = app.editor(id).unwrap().layout(width, height).status;
        let blank_x = status.right() - 4.0;
        app.window_event(&key, &pointer(PointerKind::Motion, blank_x, y));
        assert_eq!(
            app.editor(id).unwrap().hovered,
            Some(crate::layout::ids::STATUS)
        );
        app.window_event(&key, &pointer(PointerKind::Press(0x110), blank_x, y));
        app.window_event(&key, &pointer(PointerKind::Release(0x110), blank_x, y));
        assert_eq!(app.prompts.len(), 1);
        for task in app.prompts.drain(..) {
            task.prompt.cancel();
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn gif_open_decodes_animation_off_thread_and_defaults_save_as_to_gif() {
        let dir = scratch("gif-open");
        let mut app = test_app(&dir);
        let gif = fixture_gif(&dir, "loop.gif");
        let id = app
            .open_editor(Some(&gif.to_string_lossy()), Some(&dir))
            .unwrap();
        settle_loading(&mut app);
        let editor = app.editor(id).unwrap();
        assert_eq!(editor.title(), "loop.gif");
        let animation = editor.image.as_ref().unwrap().animation.as_ref().unwrap();
        assert_eq!(animation.frames.len(), 2);
        assert_eq!(animation.loop_count, Some(0));
        assert_eq!((animation.width, animation.height), (4, 4));
        assert_eq!(
            app.save_as_suggested_name(id).as_deref(),
            Some("loop-annotated.gif")
        );
        assert_eq!(
            save_chooser_filters(true)[0].name,
            "GIF image",
            "animated documents offer the GIF filter first"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn paste_gif_keeps_animation_in_memory_and_offers_gif_default() {
        let dir = scratch("gif-paste");
        let mut app = test_app(&dir);
        let id = app.open_empty();
        app.clipboard = Box::new(FakeImageClipboard {
            result: Some(Ok(Some(PastedImage {
                bytes: gif_bytes_with(4, 4, &[([255, 0, 0, 255], 100), ([0, 0, 255, 255], 200)]),
                name: "pasted-image.gif".into(),
            }))),
        });
        let key = format!("annotate-{id}");
        app.window_event(&key, &ctrl_key("v"));
        settle_loading(&mut app);
        let editor = app.editor(id).unwrap();
        assert!(editor.in_memory);
        assert_eq!(editor.title(), "pasted-image.gif");
        assert!(editor.source_path.is_none());
        assert!(editor.working_path.is_none());
        assert!(!editor.dirty);
        let animation = editor.image.as_ref().unwrap().animation.as_ref().unwrap();
        assert_eq!(animation.frames.len(), 2);
        assert_eq!(animation.loop_count, Some(0));
        assert!(app.build_session().windows.is_empty());
        assert_eq!(
            app.save_as_suggested_name(id).as_deref(),
            Some("pasted-image-annotated.gif")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dropping_a_gif_keeps_animation_and_refuses_an_oversized_gif() {
        let dir = scratch("gif-app-drop");
        let mut app = test_app(&dir);
        let png = fixture(&dir, "shot.png");
        let gif = fixture_gif(&dir, "loop.gif");
        let big = dir.join("big.gif");
        std::fs::write(&big, gif_bytes_with(4097, 1, &[([10, 20, 30, 255], 100)])).unwrap();
        let id = app.open_resolved(&png);
        let key = format!("annotate-{id}");
        app.editor_mut(id)
            .unwrap()
            .push_stroke(crate::tools::Stroke::Arrow {
                colour: "#ffffff".into(),
                width: 2.0,
                from: [0.0, 0.0],
                to: [4.0, 4.0],
            });
        let drop = |paths: Vec<String>| WindowEvent::DndDrop {
            window: tinshell_app::WindowId(1),
            x: 10.0,
            y: 70.0,
            paths,
            action: tinshell_app::DragAction::Copy,
        };
        app.window_event(&key, &drop(vec![gif.to_string_lossy().into_owned()]));
        settle_loading(&mut app);
        let editor = app.editor(id).unwrap();
        assert_eq!(editor.image.as_ref().unwrap().path, gif);
        let animation = editor.image.as_ref().unwrap().animation.as_ref().unwrap();
        assert_eq!(animation.frames.len(), 2);
        assert!(editor.strokes.is_empty());
        assert!(!editor.dirty);
        app.editor_mut(id).unwrap().undo();
        let editor = app.editor(id).unwrap();
        assert_eq!(editor.image.as_ref().unwrap().path, png);
        assert!(editor.image.as_ref().unwrap().animation.is_none());
        assert_eq!(editor.strokes.len(), 1);
        assert!(editor.dirty);
        app.window_event(&key, &drop(vec![big.to_string_lossy().into_owned()]));
        settle_loading(&mut app);
        let editor = app.editor(id).unwrap();
        assert_eq!(editor.flash.as_deref(), Some("animation refused"));
        assert_eq!(editor.image.as_ref().unwrap().path, png);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn gif_preview_advances_on_deadlines_and_pauses_unfocused_hidden_or_static() {
        let dir = scratch("gif-preview");
        let gif = fixture_gif(&dir, "loop.gif");
        let mut app = test_app(&dir);
        let id = app.open_resolved(&gif);
        let key = format!("annotate-{id}");
        app.editor_mut(id)
            .unwrap()
            .push_stroke(crate::tools::Stroke::Rect {
                colour: "#00ff00".into(),
                width: 0.5,
                from: [0.0, 0.0],
                to: [4.0, 4.0],
                ellipse: false,
            });
        assert!(!app.editor(id).unwrap().animation_active());
        app.window_event(
            &key,
            &WindowEvent::Focus {
                window: tinshell_app::WindowId(1),
                focused: true,
            },
        );
        assert!(
            !app.editor(id).unwrap().animation_active(),
            "hidden/unmapped window does not animate"
        );
        assert_eq!(app.editor(id).unwrap().animation_deadline_ms(0), None);
        app.tick(10);
        assert_eq!(app.editor(id).unwrap().animation_frame_index(), 0);

        let hypr = FakeHypr {
            monitors: Some(monitor_json()),
            eval_error: None,
            codes: RefCell::new(Vec::new()),
        };
        app.place_pending(&hypr);
        assert!(app.editor(id).unwrap().animation_active());
        app.tick(10);
        assert_eq!(app.editor(id).unwrap().animation_deadline_ms(10), Some(110));
        let body = app.editor(id).unwrap().layout(630.0, 450.0).body;
        let colour_counts = |surface: &ImageSurface| -> (usize, usize, usize) {
            let stride = surface.stride() as usize;
            let mut counts = (0usize, 0usize, 0usize);
            let _ = surface.with_data(|data| {
                for y in body.y as usize..body.bottom() as usize {
                    for x in body.x as usize..body.right() as usize {
                        let offset = y * stride + x * 4;
                        let (b, g, r, a) = (
                            data[offset],
                            data[offset + 1],
                            data[offset + 2],
                            data[offset + 3],
                        );
                        if a < 200 {
                            continue;
                        }
                        if r > 200 && g < 80 && b < 80 {
                            counts.0 += 1;
                        } else if b > 200 && r < 80 && g < 80 {
                            counts.1 += 1;
                        } else if g > 200 && r < 80 && b < 80 {
                            counts.2 += 1;
                        }
                    }
                }
            });
            counts
        };
        let first = app.render_window(&key, 630, 450, 1.0).unwrap();
        let first_colours = colour_counts(&first);
        assert!(first_colours.0 > 0, "first frame is red");
        assert_eq!(first_colours.1, 0, "first frame has no blue yet");
        assert!(
            first_colours.2 > 0,
            "strokes composite over the first frame"
        );

        app.tick(50);
        assert_eq!(app.editor(id).unwrap().animation_frame_index(), 0);
        app.tick(110);
        assert_eq!(app.editor(id).unwrap().animation_frame_index(), 1);
        assert_eq!(
            app.editor(id).unwrap().animation_deadline_ms(110),
            Some(310)
        );
        let second = app.render_window(&key, 630, 450, 1.0).unwrap();
        let second_colours = colour_counts(&second);
        assert!(second_colours.1 > 0, "second frame is blue");
        assert_eq!(second_colours.0, 0, "red frame is replaced");
        assert!(
            second_colours.2 > 0,
            "strokes composite over the second frame"
        );

        app.tick(310);
        assert_eq!(app.editor(id).unwrap().animation_frame_index(), 0);
        app.window_event(
            &key,
            &WindowEvent::Focus {
                window: tinshell_app::WindowId(1),
                focused: false,
            },
        );
        assert!(!app.editor(id).unwrap().animation_active());
        assert_eq!(app.editor(id).unwrap().animation_deadline_ms(310), None);
        app.tick(1000);
        assert_eq!(
            app.editor(id).unwrap().animation_frame_index(),
            0,
            "unfocused window pauses on its current frame"
        );
        app.window_event(
            &key,
            &WindowEvent::Focus {
                window: tinshell_app::WindowId(1),
                focused: true,
            },
        );
        assert_eq!(
            app.editor(id).unwrap().animation_deadline_ms(1000),
            Some(1100)
        );
        app.tick(1100);
        assert_eq!(app.editor(id).unwrap().animation_frame_index(), 1);

        let image = fixture(&dir, "shot.png");
        let mut static_app = test_app(&dir);
        let static_id = static_app.open_resolved(&image);
        let static_key = format!("annotate-{static_id}");
        let hypr = FakeHypr {
            monitors: Some(monitor_json()),
            eval_error: None,
            codes: RefCell::new(Vec::new()),
        };
        static_app.place_pending(&hypr);
        static_app.window_event(
            &static_key,
            &WindowEvent::Focus {
                window: tinshell_app::WindowId(1),
                focused: true,
            },
        );
        static_app.tick(10);
        assert!(!static_app.editor(static_id).unwrap().animation_active());
        assert_eq!(
            static_app
                .editor(static_id)
                .unwrap()
                .animation_deadline_ms(10),
            None,
            "static images schedule no animation deadline"
        );

        let single_gif = dir.join("single.gif");
        std::fs::write(
            &single_gif,
            gif_bytes_with(4, 4, &[([255, 0, 0, 255], 100)]),
        )
        .unwrap();
        let mut single_app = test_app(&dir);
        let single_id = single_app.open_resolved(&single_gif);
        let single_key = format!("annotate-{single_id}");
        let hypr = FakeHypr {
            monitors: Some(monitor_json()),
            eval_error: None,
            codes: RefCell::new(Vec::new()),
        };
        single_app.place_pending(&hypr);
        single_app.window_event(
            &single_key,
            &WindowEvent::Focus {
                window: tinshell_app::WindowId(1),
                focused: true,
            },
        );
        single_app.tick(10);
        assert!(!single_app.editor(single_id).unwrap().animation_active());
        assert_eq!(
            single_app
                .editor(single_id)
                .unwrap()
                .animation_deadline_ms(10),
            None,
            "single-frame GIFs schedule no animation deadline"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    struct PortalBus {
        child: std::process::Child,
        dir: PathBuf,
        address: String,
    }

    impl Drop for PortalBus {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn start_portal_bus(name: &str) -> PortalBus {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};
        let dir = PathBuf::from("/tmp").join(format!(
            "ts-pella-{}-{}-{}",
            std::process::id(),
            name,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("bus.sock");
        let address = format!("unix:path={}", sock.display());
        let stderr = std::fs::File::create(dir.join("dbus.stderr")).unwrap();
        let mut child = Command::new("dbus-daemon")
            .args([
                "--session",
                "--nofork",
                "--print-address=1",
                "--nopidfile",
                &format!("--address={address}"),
            ])
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .stdout(Stdio::piped())
            .stderr(Stdio::from(stderr))
            .spawn()
            .expect("private dbus-daemon starts");
        let stdout = child.stdout.take().unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = BufReader::new(stdout).read_line(&mut line);
            let _ = sender.send(line.trim().to_string());
        });
        let printed = receiver
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap_or_default();
        assert!(printed.starts_with("unix:path="), "dbus daemon address");
        PortalBus {
            child,
            dir,
            address: printed,
        }
    }

    #[derive(Clone)]
    enum FakeChooserResponse {
        Selected(String),
        Cancelled,
        Code(u32),
    }

    fn start_fake_portal(
        address: String,
        response: FakeChooserResponse,
        seen: Arc<Mutex<Vec<(String, String)>>>,
    ) -> std::sync::mpsc::Receiver<()> {
        use tinshell_services::dbus::{
            DbusValue, HEADER_DESTINATION, HEADER_MEMBER, HEADER_SENDER, Message, SessionBus,
            TYPE_METHOD_CALL,
        };
        let (ready, ready_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut bus = SessionBus::connect_address(&address).unwrap();
            bus.request_name(tinshell_services::portal::PORTAL_BUS)
                .unwrap();
            let _ = ready.send(());
            loop {
                let message = match bus.read_message() {
                    Ok(Some(message)) => message,
                    Ok(None) => continue,
                    Err(_) => break,
                };
                if message.msg_type != TYPE_METHOD_CALL {
                    continue;
                }
                let member = message
                    .header_string(HEADER_MEMBER)
                    .unwrap_or_default()
                    .to_string();
                if !matches!(member.as_str(), "OpenFile" | "SaveFile") {
                    continue;
                }
                let sender = message
                    .header_string(HEADER_SENDER)
                    .unwrap_or_default()
                    .to_string();
                let values = message.body_values().unwrap();
                let mut token = String::new();
                let mut current_name = String::new();
                if let Some(DbusValue::Dict(entries)) = values.get(2) {
                    for (key, value) in entries {
                        let DbusValue::String(key) = key else {
                            continue;
                        };
                        if key == "handle_token"
                            && let DbusValue::Variant(_, inner) = value
                            && let DbusValue::String(text) = inner.as_ref()
                        {
                            token = text.clone();
                        }
                        if key == "current_name"
                            && let DbusValue::Variant(_, inner) = value
                            && let DbusValue::String(text) = inner.as_ref()
                        {
                            current_name = text.clone();
                        }
                    }
                }
                seen.lock().unwrap().push((member.clone(), current_name));
                let request = tinshell_services::portal::request_path(&sender, &token);
                let reply = Message::method_return(
                    bus.allocate_serial(),
                    message.serial,
                    "o",
                    &[DbusValue::ObjectPath(request.clone())],
                )
                .unwrap()
                .set_header(HEADER_DESTINATION, DbusValue::String(sender));
                bus.write_message(&reply).unwrap();
                let (code, results) = match &response {
                    FakeChooserResponse::Selected(uri) => (
                        0,
                        DbusValue::Dict(vec![(
                            DbusValue::String("uris".to_string()),
                            DbusValue::Variant(
                                "as".to_string(),
                                Box::new(DbusValue::Array(vec![DbusValue::String(uri.clone())])),
                            ),
                        )]),
                    ),
                    FakeChooserResponse::Cancelled => (1, DbusValue::Dict(Vec::new())),
                    FakeChooserResponse::Code(code) => (*code, DbusValue::Dict(Vec::new())),
                };
                let signal = Message::signal_message(
                    bus.allocate_serial(),
                    &request,
                    tinshell_services::portal::REQUEST_IFACE,
                    "Response",
                    "ua{sv}",
                    &[DbusValue::UInt32(code), results],
                )
                .unwrap();
                bus.write_message(&signal).unwrap();
                break;
            }
        });
        ready_rx
    }

    fn start_fake_portal_expect_close(
        address: String,
        opened: std::sync::mpsc::Sender<String>,
        closed: std::sync::mpsc::Sender<String>,
    ) -> std::sync::mpsc::Receiver<()> {
        use tinshell_services::dbus::{
            DbusValue, HEADER_DESTINATION, HEADER_MEMBER, HEADER_PATH, HEADER_SENDER, Message,
            SessionBus, TYPE_METHOD_CALL,
        };
        let (ready, ready_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut bus = SessionBus::connect_address(&address).unwrap();
            bus.request_name(tinshell_services::portal::PORTAL_BUS)
                .unwrap();
            let _ = ready.send(());
            loop {
                let message = match bus.read_message() {
                    Ok(Some(message)) => message,
                    Ok(None) => continue,
                    Err(_) => break,
                };
                if message.msg_type != TYPE_METHOD_CALL {
                    continue;
                }
                let member = message
                    .header_string(HEADER_MEMBER)
                    .unwrap_or_default()
                    .to_string();
                if member == "Close" {
                    let _ = closed.send(
                        message
                            .header_string(HEADER_PATH)
                            .unwrap_or_default()
                            .to_string(),
                    );
                    break;
                }
                if !matches!(member.as_str(), "OpenFile" | "SaveFile") {
                    continue;
                }
                let sender = message
                    .header_string(HEADER_SENDER)
                    .unwrap_or_default()
                    .to_string();
                let values = message.body_values().unwrap();
                let token = match values.get(2) {
                    Some(DbusValue::Dict(entries)) => entries
                        .iter()
                        .find_map(|(key, value)| match (key, value) {
                            (DbusValue::String(key), DbusValue::Variant(_, inner))
                                if key == "handle_token" =>
                            {
                                match inner.as_ref() {
                                    DbusValue::String(token) => Some(token.clone()),
                                    _ => None,
                                }
                            }
                            _ => None,
                        })
                        .unwrap_or_default(),
                    _ => String::new(),
                };
                let request = tinshell_services::portal::request_path(&sender, &token);
                let reply = Message::method_return(
                    bus.allocate_serial(),
                    message.serial,
                    "o",
                    &[DbusValue::ObjectPath(request.clone())],
                )
                .unwrap()
                .set_header(HEADER_DESTINATION, DbusValue::String(sender));
                bus.write_message(&reply).unwrap();
                let _ = opened.send(request);
            }
        });
        ready_rx
    }

    fn wait_for_prompt(app: &mut AnnotateApp, id: u64) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut now = app.now_ms + 20;
        while (!app.prompts.is_empty() || app.editor(id).is_some_and(|editor| editor.loading))
            && std::time::Instant::now() < deadline
        {
            app.tick(now);
            now += 20;
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(app.prompts.is_empty(), "portal prompt finished");
        assert!(
            app.editor(id).is_none_or(|editor| !editor.loading),
            "editor load settled"
        );
    }

    #[test]
    fn footer_portal_picker_replaces_the_editor_image_and_cancel_keeps_it() {
        let dir = scratch("portal-open");
        let first = fixture(&dir, "first.png");
        let second = fixture(&dir, "second.png");

        let bus = start_portal_bus("open");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let ready = start_fake_portal(
            bus.address.clone(),
            FakeChooserResponse::Selected(format!("file://{}", second.display())),
            Arc::clone(&seen),
        );
        ready
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        let mut app = test_app(&dir);
        app.set_picker_bus_address(Some(bus.address.clone()));
        let id = app.open_resolved(&first);
        assert!(app.request_image_picker(id));
        assert!(!app.request_image_picker(id), "duplicate prompt ignored");
        wait_for_prompt(&mut app, id);
        assert_eq!(app.editor(id).unwrap().image.as_ref().unwrap().path, second);
        assert_eq!(seen.lock().unwrap()[0].0, "OpenFile");

        let bus_cancel = start_portal_bus("open-cancel");
        let ready = start_fake_portal(
            bus_cancel.address.clone(),
            FakeChooserResponse::Cancelled,
            Arc::new(Mutex::new(Vec::new())),
        );
        ready
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        app.set_picker_bus_address(Some(bus_cancel.address.clone()));
        assert!(app.request_image_picker(id));
        wait_for_prompt(&mut app, id);
        assert_eq!(app.editor(id).unwrap().image.as_ref().unwrap().path, second);

        let bus_fail = start_portal_bus("open-fail");
        let ready = start_fake_portal(
            bus_fail.address.clone(),
            FakeChooserResponse::Code(2),
            Arc::new(Mutex::new(Vec::new())),
        );
        ready
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        app.set_picker_bus_address(Some(bus_fail.address.clone()));
        assert!(app.request_image_picker(id));
        wait_for_prompt(&mut app, id);
        assert_eq!(app.editor(id).unwrap().image.as_ref().unwrap().path, second);
    }

    #[test]
    fn closing_annotate_editor_closes_the_portal_chooser_request() {
        let dir = scratch("portal-close-editor");
        let source = fixture(&dir, "shot.png");
        let bus = start_portal_bus("close-editor");
        let (opened_tx, opened_rx) = std::sync::mpsc::channel();
        let (closed_tx, closed_rx) = std::sync::mpsc::channel();
        let ready = start_fake_portal_expect_close(bus.address.clone(), opened_tx, closed_tx);
        ready
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        let mut app = test_app(&dir);
        app.set_picker_bus_address(Some(bus.address.clone()));
        let id = app.open_resolved(&source);
        assert!(app.request_image_picker(id));
        let request_path = opened_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("portal chooser request opened");
        assert!(app.close_editor(id));
        let closed_path = closed_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("closing the editor sends portal Request.Close");
        assert_eq!(closed_path, request_path);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn save_as_uses_the_portal_savefile_chooser_and_its_selected_path() {
        let dir = scratch("portal-save");
        let source = fixture(&dir, "shot.png");
        let exports = dir.join("exports");
        std::fs::create_dir_all(&exports).unwrap();
        let target = exports.join("chosen.png");
        let bus = start_portal_bus("save");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let ready = start_fake_portal(
            bus.address.clone(),
            FakeChooserResponse::Selected(format!("file://{}", target.display())),
            Arc::clone(&seen),
        );
        ready
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        let mut app = test_app(&dir);
        let recorded = Arc::new(Mutex::new(Recorded::default()));
        app.effects = Box::new(FakeEffects(Arc::clone(&recorded)));
        app.set_picker_bus_address(Some(bus.address.clone()));
        let id = app.open_resolved(&source);
        assert_eq!(
            app.save_as_suggested_name(id).as_deref(),
            Some("shot-annotated.png")
        );
        assert!(app.request_save_as_chooser(id));
        wait_for_prompt(&mut app, id);
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0].0, "SaveFile");
        assert_eq!(seen[0].1, "shot-annotated.png");
        drop(seen);
        assert!(target.is_file());
        assert_eq!(
            app.editor(id).unwrap().working_path.as_deref(),
            Some(target.as_path())
        );
        assert_eq!(app.editor(id).unwrap().title(), "chosen.png");
        assert_eq!(recorded.lock().unwrap().notified, vec![target.clone()]);
        assert!(!app.effects.is_noop());
    }

    #[test]
    fn test_harness_effects_are_noop_and_save_copy_keys_never_spawn_external_tools() {
        let dir = scratch("noop-effects");
        let mut app = test_app(&dir);
        assert!(
            app.effects.is_noop(),
            "test harness must default to no-op side effects"
        );
        let image = fixture(&dir, "shot.png");
        let id = app.open_resolved(&image);
        let key = format!("annotate-{id}");
        app.window_event(&key, &ctrl_key("s"));
        let saved = dir.join("shot-annotated.png");
        assert!(saved.is_file(), "save key must still write the composite");
        app.window_event(&key, &ctrl_key("c"));
        assert!(app.effects.is_noop());
        let _ = std::fs::remove_dir_all(dir);
    }
}
