//! Media app state: window registry, active transport selection, pipeline
//! event delivery, MPRIS lifecycle and preview preference.

use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::rc::Rc;
#[cfg(test)]
use std::sync::Arc;
use tinshell_app::session::workspace_focus_dispatch;

use cairo::ImageSurface;
use tinshell_app::session::{
    CLOSED_STACK_MAX, CloseMode, PlacementConfig, PlacementContext, PlacementTracker,
    PlacementWindow, STATE_WRITE_DEBOUNCE_MS, WindowGeometry, WindowRecord, WindowSession,
    map_rule_code_named, resolve_placement, unique_restore_rule_name,
};
use tinshell_app::{
    AppEnv, AppError, CommandRegistry, ConfigApp, DragStartRequest, HyprlandBridge, OutputEvent,
    OutputInfo, PointerKind, RuntimeControl, RuntimeFdWatch, Service, ServiceError, ServiceHooks,
    SystemHyprland, TouchPhase, WindowApplication, WindowBinding, WindowEvent,
    register_config_commands,
};
use tinshell_config::ConfigStore;
use tinshell_draw::{Point, Rect};
use tinshell_ui::WidgetId;
use tinshell_window::WindowAppId;

use crate::active::ActiveMedia;
use crate::cache::StillCache;
use crate::classify::media_kind;
use crate::commands;
use crate::config;
use crate::gstreamer::default_backend;
use crate::media_load::{PendingMediaLoad, PreparedMedia, RestoreSpec};
use crate::mpris::{MprisCommand, MprisServer};
use crate::picker;
use crate::pipeline::{
    BackendEvent, MediaEvent, Pipeline, PipelineConfig, PlaybackBackend, is_stream_url,
    title_from_path,
};
use crate::state::{
    ClosedMediaWindow, MediaState, MediaWindowPayload, MediaZoomPayload, target_is_restorable,
};
use crate::types::{MediaStatus, MediaTransport, PlaylistEntry};
use crate::window::{
    KeyOutcome, MEDIA_TITLE_STEM, MediaWindowMode, MediaWindowSpec, MediaWindowState, RingLoad,
    Target, resolve_target, ring_for, window_title,
};
use crate::zoom::{PinchAnchor, Zoom};
use tinshell_services::media_preview::{PreviewMode, PreviewSettings, PreviewStore};
use tinshell_ui::{HeadlessSurface, Key, Modifiers, RenderTarget, UiStyle};

use crate::render::{
    MediaHover, MediaLayout, MediaRenderInput, NAME_BUTTON, SEEK_CATCHER, ZOOM_BUTTON,
    draw_media_window, media_hit_map, media_layout_for_state,
};
use tinshell_services::portal::{
    FileChooserPrompt, FileChooserPromptRequest, FileChooserPromptResult, spawn_file_chooser_prompt,
};
use tinshell_ui::style::CardStyle;

mod input;
mod lifecycle;
mod playback;
mod restore;
mod transport;
mod window_ops;

/// Factory for one window's playback backend. A window owns its backend from
/// creation until close.
pub type BackendFactory = Box<dyn FnMut() -> Box<dyn PlaybackBackend>>;

/// Backend wrapper that creates the real backend on first media load, so an
/// empty media window never initializes GStreamer on the host loop.
struct LazyBackend {
    factory: Rc<RefCell<BackendFactory>>,
    inner: Option<Box<dyn PlaybackBackend>>,
}

impl LazyBackend {
    fn new(factory: Rc<RefCell<BackendFactory>>) -> Self {
        Self {
            factory,
            inner: None,
        }
    }

    fn ensure(&mut self) -> &mut dyn PlaybackBackend {
        if self.inner.is_none() {
            let mut factory = self.factory.borrow_mut();
            self.inner = Some(factory());
        }
        self.inner
            .as_deref_mut()
            .expect("lazy backend initialized on load")
    }
}

impl PlaybackBackend for LazyBackend {
    fn load(&mut self, uri: &str) -> Result<(), String> {
        self.ensure().load(uri)
    }

    fn load_paused(&mut self, uri: &str) -> Result<(), String> {
        self.ensure().load_paused(uri)
    }

    fn set_playing(&mut self, playing: bool) {
        if let Some(inner) = &mut self.inner {
            inner.set_playing(playing);
        }
    }

    fn stop(&mut self) {
        if let Some(inner) = &mut self.inner {
            inner.stop();
        }
    }

    fn seek(&mut self, position_ns: u64, rate: f64) {
        if let Some(inner) = &mut self.inner {
            inner.seek(position_ns, rate);
        }
    }

    fn set_volume(&mut self, volume: f64) {
        if let Some(inner) = &mut self.inner {
            inner.set_volume(volume);
        }
    }

    fn set_mute(&mut self, muted: bool) {
        if let Some(inner) = &mut self.inner {
            inner.set_mute(muted);
        }
    }

    fn query_position_ns(&self) -> Option<u64> {
        self.inner.as_ref()?.query_position_ns()
    }

    fn query_duration_ns(&self) -> Option<u64> {
        self.inner.as_ref()?.query_duration_ns()
    }

    fn poll(&mut self) -> Vec<BackendEvent> {
        self.inner
            .as_mut()
            .map_or_else(Vec::new, |inner| inner.poll())
    }

    fn shutdown(&mut self) {
        if let Some(inner) = &mut self.inner {
            inner.shutdown();
        }
    }
}

const MEDIA_DRAG_THRESHOLD_PX: f64 = 8.0;
/// Frame-pump cadence while a transport window plays video.
const VIDEO_FRAME_DEADLINE_MS: u64 = 16;

#[derive(Debug, Clone)]
struct MediaDrag {
    window_id: usize,
    start_x: f64,
    start_y: f64,
    path: String,
    serial: u32,
    requested: bool,
}

/// Active pointer pan captured on primary press over a zoomed picture.
#[derive(Debug, Clone, Copy)]
struct MediaPanDrag {
    window_id: usize,
    last_x: f64,
    last_y: f64,
}

/// Single-contact touch action tracked until release or a second contact.
#[derive(Debug, Clone)]
enum SingleTouch {
    Content { last_x: f64, last_y: f64 },
    Scrub,
    Button { x: f64, y: f64, moved: bool },
}

/// One window's touch gesture arbitration state.
#[derive(Debug, Clone, Default)]
enum MediaTouchMode {
    #[default]
    Idle,
    Single {
        contact: i32,
        kind: SingleTouch,
    },
    Pinch {
        first: i32,
        second: i32,
        anchor: PinchAnchor,
    },
    Suppressed,
}

#[derive(Debug, Default)]
struct MediaTouchState {
    contacts: Vec<(i32, f64, f64)>,
    mode: MediaTouchMode,
}

/// One open media window: state, pipeline and the pipeline event queue.
pub struct MediaWindow {
    pub id: usize,
    pub state: MediaWindowState,
    pub pipeline: Pipeline,
    events: Rc<RefCell<Vec<MediaEvent>>>,
    still_surface: Option<(String, Rc<ImageSurface>)>,
    restore_payload: Option<MediaWindowPayload>,
}

struct PickerTask {
    window_id: usize,
    prompt: FileChooserPrompt,
}

struct RestoredWindowPlan {
    id: usize,
    key: String,
    title_index: usize,
    title: String,
    geometry: WindowGeometry,
    payload: MediaWindowPayload,
}

fn media_window_key(id: usize) -> String {
    format!("media-{id}")
}

fn media_id_from_key(key: &str) -> Option<usize> {
    key.strip_prefix("media-")
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|id| *id > 0)
}

fn title_index_from_title(title: &str) -> Option<usize> {
    if title == MEDIA_TITLE_STEM {
        return Some(0);
    }
    let number = title.strip_prefix("media-")?.parse::<usize>().ok()?;
    (number >= 2).then_some(number - 1)
}

fn rect_holds(rect: Rect, x: f64, y: f64) -> bool {
    x >= rect.x && x < rect.right() && y >= rect.y && y < rect.bottom()
}

/// True when a point falls on the viewer footer or visible transport controls.
fn media_point_on_overlay(layout: &MediaLayout, state: &MediaWindowState, x: f64, y: f64) -> bool {
    if layout.footer.is_some_and(|rect| rect_holds(rect, x, y)) {
        return true;
    }
    state.controls.visible && layout.controls.is_some_and(|rect| rect_holds(rect, x, y))
}

fn file_backed_path(path: &str) -> Option<String> {
    if path.is_empty() || is_stream_url(path) || !Path::new(path).is_absolute() {
        return None;
    }
    Some(path.to_string())
}

fn saved_geometry_with_workspace_name(mut geometry: WindowGeometry) -> WindowGeometry {
    if geometry.workspace_name.is_none()
        && let Some(id) = geometry.workspace_id.filter(|id| id.is_finite())
    {
        geometry.workspace_name = Some(if id.fract() == 0.0 {
            format!("{}", id as i64)
        } else {
            format!("{id}")
        });
    }
    geometry
}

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
            context
                .workspaces
                .push(tinshell_app::session::PlacementWorkspace {
                    id,
                    name: Some(name.to_string()),
                });
        }
    }
    context
}

fn fill_output_identity(geometry: &mut WindowGeometry, context: &PlacementContext) {
    let output = context
        .outputs
        .iter()
        .find(|output| output.center_inside(geometry))
        .or_else(|| {
            context
                .outputs
                .iter()
                .find(|output| output.contains(geometry))
        });
    let Some(output) = output else {
        return;
    };
    if output.name.is_some() {
        geometry.output_name = output.name.clone();
    }
    if output.description.is_some() {
        geometry.output_description = output.description.clone();
    }
}

fn restored_transport_playlist(
    payload: &MediaWindowPayload,
    path: &str,
) -> (Vec<PlaylistEntry>, isize) {
    let entry = |filename: &str| PlaylistEntry {
        filename: filename.to_string(),
        title: Some(title_from_path(filename)),
        current: false,
        playing: false,
    };
    let mut entries = Vec::new();
    let mut pos = -1isize;
    for (index, filename) in payload.playlist.iter().enumerate() {
        if filename.is_empty() || !target_is_restorable(filename) {
            continue;
        }
        if index as i64 == payload.playlist_pos {
            pos = entries.len() as isize;
        }
        entries.push(entry(filename));
    }
    if entries.is_empty() {
        if path.is_empty() {
            return (entries, -1);
        }
        entries.push(entry(path));
        return (entries, 0);
    }
    if !path.is_empty() && !entries.iter().any(|item| item.filename == path) {
        let insert = if pos < 0 {
            0
        } else {
            (pos as usize).min(entries.len())
        };
        entries.insert(insert, entry(path));
        pos = insert as isize;
    } else if pos < 0 || pos as usize >= entries.len() {
        pos = entries
            .iter()
            .position(|item| item.filename == path)
            .unwrap_or(0) as isize;
    }
    (entries, pos)
}

/// One media instance: config, windows, active transport and MPRIS.
pub struct MediaApp {
    pub env: AppEnv,
    pub config: ConfigStore,
    pub active: ActiveMedia,
    pub windows: Vec<MediaWindow>,
    pub preview: PreviewStore,
    pub still_cache: StillCache,
    pub mpris: Option<MprisServer>,
    mpris_watch: Option<RuntimeFdWatch>,
    control: Option<RuntimeControl>,
    last_focused: Option<usize>,
    last_transport: Option<usize>,
    mpris_gate: bool,
    factory: Rc<RefCell<BackendFactory>>,
    next_id: usize,
    pub now_ms: f64,
    last_tick_ms: f64,
    preloads: VecDeque<(usize, String, f64)>,
    loads: Vec<PendingMediaLoad>,
    load_frame_ms: Option<u64>,
    pickers: Vec<PickerTask>,
    picker_bus_address: Option<String>,
    picker_focus: Box<dyn FnMut(&FileChooserPrompt) -> bool>,
    pending_drag_start: Option<DragStartRequest>,
    media_drag: Option<MediaDrag>,
    pointer_pan: Option<MediaPanDrag>,
    touch: HashMap<usize, MediaTouchState>,
    poll_interval_ms: f64,
    next_poll_ms: f64,
    pending_mpris_state: bool,
    pending_mpris_metadata: bool,
    pending_mpris_volume: bool,
    unload_requested: bool,
    frame_counter: u64,
    pub state: MediaState,
    render_style: CardStyle,
    ui_style: UiStyle,
    pub placement: PlacementTracker,
    hypr: Box<dyn HyprlandBridge>,
    context: PlacementContext,
    outputs: Vec<OutputInfo>,
    state_deadline_ms: Option<u64>,
    restored: bool,
    warm_backend_on_worker: bool,
}

struct MediaPointerContext {
    id: usize,
    hit: Option<WidgetId>,
    x: f64,
    y: f64,
    now: f64,
    auto_hide: f64,
    seek: Option<Rect>,
    overlay: bool,
}

impl MediaApp {
    pub fn mount(env: AppEnv, args: &[String]) -> Result<Self, AppError> {
        Self::mount_with_options(env, args, Box::new(default_backend), true)
    }

    pub fn mount_with_factory(
        env: AppEnv,
        args: &[String],
        factory: BackendFactory,
    ) -> Result<Self, AppError> {
        Self::mount_with_options(env, args, factory, false)
    }

    fn mount_with_options(
        env: AppEnv,
        args: &[String],
        factory: BackendFactory,
        warm_backend_on_worker: bool,
    ) -> Result<Self, AppError> {
        let mut config = config::open(&env.paths);
        config::prune_removed_keys(&mut config);
        let poll = PipelineConfig::from_store(&config).poll_interval_ms;
        let preview = PreviewStore::for_paths(&env.paths);
        let app_id = env.identity.app_id(WindowAppId::Media);
        let portal_class = env.identity.app_id(WindowAppId::Portal);
        let state = MediaState::for_paths(&env.paths);
        let placement = PlacementTracker::new(PlacementConfig::new(app_id, "media-restore"));
        let render_style = CardStyle::from_store(&config);
        let ui_style = UiStyle::builtin();
        let mut app = Self {
            env,
            config,
            active: ActiveMedia::new(),
            windows: Vec::new(),
            preview,
            still_cache: StillCache::new(),
            mpris: None,
            mpris_watch: None,
            control: None,
            last_focused: None,
            last_transport: None,
            mpris_gate: false,
            factory: Rc::new(RefCell::new(factory)),
            next_id: 1,
            now_ms: 0.0,
            last_tick_ms: 0.0,
            preloads: VecDeque::new(),
            loads: Vec::new(),
            load_frame_ms: None,
            pickers: Vec::new(),
            picker_bus_address: None,
            picker_focus: Box::new(move |prompt| {
                prompt.focus_existing() || prompt.focus_existing_in_class(&portal_class)
            }),
            pending_drag_start: None,
            media_drag: None,
            pointer_pan: None,
            touch: HashMap::new(),
            poll_interval_ms: poll,
            next_poll_ms: poll,
            pending_mpris_state: false,
            pending_mpris_metadata: false,
            pending_mpris_volume: false,
            unload_requested: false,
            frame_counter: 0,
            state,
            render_style,
            ui_style,
            placement,
            hypr: Box::new(SystemHyprland::default()),
            context: PlacementContext::default(),
            outputs: Vec::new(),
            state_deadline_ms: None,
            restored: false,
            warm_backend_on_worker,
        };
        if let Some(action) = args.first() {
            match action.as_str() {
                "open" | "new" => {
                    let path = if args.len() > 1 {
                        Some(args[1..].join(" "))
                    } else {
                        None
                    };
                    let result = if action == "new" {
                        app.new_surface_deferred(path.as_deref())
                    } else {
                        app.open_path_deferred(path.as_deref())
                    };
                    let _ = result;
                }
                other => {
                    return Err(AppError::Config(format!(
                        "media accepts open/new startup arguments, got: {other}"
                    )));
                }
            }
        }
        Ok(app)
    }

    pub fn register_commands(&mut self) -> CommandRegistry<Self> {
        let mut registry = CommandRegistry::new("media");
        commands::register(&mut registry);
        register_config_commands(&mut registry, true);
        registry.register(&["config", "set"], commands::config_set_with_refresh);
        registry.register(&["config", "reload"], commands::config_reload_with_refresh);
        registry
    }

    /// Override the portal bus address for tests.
    pub fn set_picker_bus_address(&mut self, address: Option<String>) {
        self.picker_bus_address = address;
    }

    pub fn set_backend_factory(&mut self, factory: BackendFactory) {
        self.factory = Rc::new(RefCell::new(factory));
    }

    pub fn set_hyprland(&mut self, hypr: Box<dyn HyprlandBridge>) {
        self.hypr = hypr;
    }

    pub fn set_placement_context(&mut self, context: PlacementContext) {
        self.context = context;
    }

    pub fn restore_signal(&self) -> bool {
        self.state.restore_signal()
    }
}

impl WindowApplication for MediaApp {
    fn window_bindings(&self) -> Vec<WindowBinding> {
        let identity = self.env.identity.window_identity();
        self.windows
            .iter()
            .filter(|window| !window.state.torn)
            .map(|window| {
                WindowBinding::new(
                    format!("media-{}", window.id),
                    window.state.spec.window_spec(identity),
                )
            })
            .collect()
    }

    fn pointer_cursor(&self, key: &str, x: f64, y: f64) -> tinshell_ui::CursorRole {
        let Some(id) = key
            .strip_prefix("media-")
            .and_then(|value| value.parse::<usize>().ok())
        else {
            return tinshell_ui::CursorRole::Default;
        };
        if self.window(id).is_some_and(|window| window.state.loading) {
            return tinshell_ui::CursorRole::Default;
        }
        let Some(layout) = self.layout_for(id) else {
            return tinshell_ui::CursorRole::Default;
        };
        if self.pointer_pan.is_some_and(|pan| pan.window_id == id) {
            return tinshell_ui::CursorRole::Grabbing;
        }
        let hit = media_hit_map(&layout).hit(Point::new(x, y));
        if hit == Some(NAME_BUTTON) {
            return tinshell_ui::CursorRole::Grab;
        }
        let Some(window) = self.window(id) else {
            return tinshell_ui::CursorRole::Default;
        };
        if hit.is_none()
            && !media_point_on_overlay(&layout, &window.state, x, y)
            && window.state.can_pan()
        {
            tinshell_ui::CursorRole::Grab
        } else {
            tinshell_ui::CursorRole::Default
        }
    }

    fn window_event(&mut self, key: &str, event: &WindowEvent) {
        let target = media_id_from_key(key);
        if let WindowEvent::DndDrop { paths, .. } = event {
            self.media_drag = None;
            self.pending_drag_start = None;
            self.drop_paths(target, paths);
            return;
        }
        let Some(id) = target else {
            return;
        };
        if self.index_of(id).is_none() {
            return;
        }
        match event {
            WindowEvent::Configure { width, height, .. } => {
                if let Some(window) = self.window_mut(id) {
                    let scale = window.state.device_scale;
                    window
                        .state
                        .configure(f64::from(*width), f64::from(*height), scale);
                }
                self.mark_state_changed();
            }
            WindowEvent::Close(_) => {
                self.close_window(id);
            }
            WindowEvent::Focus { focused: true, .. } => {
                self.focus_window(id);
            }
            WindowEvent::Focus { .. } => {}
            WindowEvent::Key {
                keysym,
                utf8,
                pressed: true,
                modifiers,
                ..
            } => {
                if self.window(id).is_some_and(|window| window.state.loading) {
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
                let outcome = self
                    .window_mut(id)
                    .map(|window| window.state.handle_key(key, mods));
                match outcome {
                    Some(KeyOutcome::ToggleTransport) => {
                        if let Some(window) = self.window_mut(id) {
                            window.pipeline.toggle();
                        }
                        self.pump();
                    }
                    Some(KeyOutcome::Consumed) => {
                        self.refresh_active();
                    }
                    _ => {}
                }
            }
            WindowEvent::Pointer {
                kind, x, y, serial, ..
            } => {
                self.handle_media_pointer(id, *kind, *x, *y, *serial, true);
            }
            WindowEvent::Touch {
                phase,
                id: contact_id,
                x,
                y,
                ..
            } => {
                self.handle_media_touch(id, *phase, *contact_id, *x, *y);
            }
            WindowEvent::DragSourceFinished { .. } => {
                self.media_drag = None;
                self.pending_drag_start = None;
            }
            WindowEvent::Key { .. } => {}
            _ => {}
        }
    }

    fn take_drag_start(&mut self) -> Option<DragStartRequest> {
        self.pending_drag_start.take()
    }

    fn drag_start_failed(&mut self) {
        self.media_drag = None;
        self.pending_drag_start = None;
    }

    fn render_window(
        &mut self,
        key: &str,
        width: u32,
        height: u32,
        scale: f64,
    ) -> Result<ImageSurface, String> {
        let id = key
            .strip_prefix("media-")
            .and_then(|value| value.parse::<usize>().ok())
            .ok_or_else(|| format!("bad media window key '{key}'"))?;
        self.render_window_surface(id, width, height, scale)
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
        self.context = PlacementContext::from_outputs(&self.outputs);
    }
}

impl ConfigApp for MediaApp {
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
