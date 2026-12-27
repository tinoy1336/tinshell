//! Media app state: window registry, active transport selection, pipeline
//! event delivery, MPRIS lifecycle and preview preference.

use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::rc::Rc;
#[cfg(test)]
use std::sync::Arc;

use cairo::ImageSurface;
use tinshell_app::session::{
    CloseMode, PlacementConfig, PlacementContext, PlacementTracker, PlacementWindow,
    STATE_WRITE_DEBOUNCE_MS, WindowGeometry, WindowRecord, WindowSession, map_rule_code_named,
    resolve_placement, unique_restore_rule_name,
};
use tinshell_app::{
    AppEnv, AppError, CommandRegistry, ConfigApp, DragStartRequest, HyprlandBridge, OutputEvent,
    OutputInfo, PointerKind, RuntimeControl, RuntimeFdWatch, Service, ServiceError, ServiceHooks,
    SystemHyprland, TouchPhase, WindowApplication, WindowBinding, WindowEvent,
    register_config_commands,
};
use tinshell_config::ConfigStore;
use tinshell_draw::Point;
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
    CLOSED_STACK_MAX, ClosedMediaWindow, MediaState, MediaWindowPayload, MediaZoomPayload,
    target_is_restorable,
};
use crate::types::{MediaStatus, MediaTransport, PlaylistEntry};
use crate::window::{
    KeyOutcome, MEDIA_TITLE_STEM, MediaWindowMode, MediaWindowSpec, MediaWindowState, RingLoad,
    Target, resolve_target, ring_for, window_title,
};
use tinshell_services::media_preview::{PreviewMode, PreviewSettings, PreviewStore};
use tinshell_ui::{HeadlessSurface, Key, Modifiers, RenderTarget, UiStyle};

use crate::render::{
    MediaHover, MediaLayout, MediaRenderInput, NAME_BUTTON, SEEK_CATCHER, ZOOM_BUTTON,
    draw_media_window, media_hit_map, media_layout_for_state,
};
use crate::style::MediaStyle;
use tinshell_services::portal::{
    FileChooserPrompt, FileChooserPromptRequest, FileChooserPromptResult, spawn_file_chooser_prompt,
};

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

fn file_backed_path(path: &str) -> Option<String> {
    if path.is_empty() || is_stream_url(path) || !Path::new(path).is_absolute() {
        return None;
    }
    Some(path.to_string())
}

fn workspace_focus_dispatch(workspace: f64) -> String {
    let number = if workspace.is_finite() && workspace.fract() == 0.0 {
        format!("{}", workspace as i64)
    } else {
        format!("{workspace}")
    };
    format!("hl.dsp.focus({{ workspace = {number} }})")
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
    poll_interval_ms: f64,
    next_poll_ms: f64,
    pending_mpris_state: bool,
    pending_mpris_metadata: bool,
    pending_mpris_volume: bool,
    unload_requested: bool,
    frame_counter: u64,
    pub state: MediaState,
    render_style: MediaStyle,
    ui_style: UiStyle,
    pub placement: PlacementTracker,
    hypr: Box<dyn HyprlandBridge>,
    context: PlacementContext,
    outputs: Vec<OutputInfo>,
    state_deadline_ms: Option<u64>,
    restored: bool,
    warm_backend_on_worker: bool,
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
        let render_style = MediaStyle::from_store(&config);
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

    pub(crate) fn mark_state_changed(&mut self) {
        self.mark_state_dirty(self.now_ms.max(0.0) as u64);
    }

    fn mark_state_dirty(&mut self, now_ms: u64) {
        let due = now_ms.saturating_add(STATE_WRITE_DEBOUNCE_MS);
        self.state_deadline_ms = match self.state_deadline_ms {
            Some(current) => Some(current.min(due)),
            None => Some(due),
        };
    }

    fn placement_poll_ms(&self) -> u64 {
        self.poll_interval_ms
            .max(crate::pipeline::MIN_POLL_MS)
            .round()
            .max(1.0) as u64
    }

    fn build_payload(&self, window: &MediaWindow) -> MediaWindowPayload {
        if let Some(saved) = &window.restore_payload {
            let mut payload = saved.clone();
            payload.paused = true;
            payload.width = window.state.view_w.max(1.0);
            payload.height = window.state.view_h.max(1.0);
            return payload;
        }
        let status = window.pipeline.status();
        let playlist: Vec<String> = if window.state.mode == MediaWindowMode::Transport {
            window
                .pipeline
                .playlist()
                .into_iter()
                .map(|entry| entry.filename)
                .collect()
        } else {
            Vec::new()
        };
        let playlist_pos = if playlist.is_empty() {
            -1
        } else {
            let mut pos = window.pipeline.playlist_position() as i64;
            if pos < 0 || pos >= playlist.len() as i64 {
                pos = playlist
                    .iter()
                    .position(|entry| entry == &window.state.path)
                    .map_or(0, |index| index as i64);
            }
            pos
        };
        let current_path = if window.state.mode == MediaWindowMode::Transport
            && playlist_pos >= 0
            && let Some(entry) = playlist.get(playlist_pos as usize)
        {
            entry.clone()
        } else {
            window.state.path.clone()
        };
        let time_pos = if window.state.mode == MediaWindowMode::Transport {
            status
                .time_pos
                .or(window.state.time_pos)
                .filter(|value| value.is_finite() && *value >= 0.0)
        } else {
            None
        };
        let paused = if window.state.mode == MediaWindowMode::Transport {
            status.pause
        } else {
            true
        };
        let ring_path = window
            .state
            .ring_path
            .clone()
            .filter(|path| !path.is_empty());
        let ring_index = if ring_path.is_some() {
            window.state.ring_index.max(0) as i64
        } else {
            -1
        };
        MediaWindowPayload {
            mode: window.state.mode,
            path: current_path,
            ring_path,
            ring_index,
            playlist,
            playlist_pos,
            volume: status.volume.clamp(0.0, 100.0),
            muted: status.mute,
            speed: if status.speed.is_finite() && status.speed > 0.0 {
                status.speed
            } else {
                1.0
            },
            zoom: MediaZoomPayload::from_zoom(window.state.zoom),
            animation_frame: window
                .state
                .animation
                .as_ref()
                .map(|animation| animation.current_index() as u64),
            time_pos,
            paused,
            width: window.state.view_w.max(1.0),
            height: window.state.view_h.max(1.0),
        }
    }

    fn build_session(&self) -> WindowSession {
        let mut session = WindowSession::default();
        for window in &self.windows {
            if window.state.torn {
                continue;
            }
            let key = media_window_key(window.id);
            let mut geometry = self.placement.geometry(&key).cloned().unwrap_or_else(|| {
                WindowGeometry::new(
                    0.0,
                    0.0,
                    window.state.view_w.max(1.0),
                    window.state.view_h.max(1.0),
                )
            });
            geometry.w = window.state.view_w.max(1.0);
            geometry.h = window.state.view_h.max(1.0);
            let payload = self.build_payload(window);
            let record = WindowRecord::new(key, window.state.spec.title(), geometry)
                .with_state(payload.to_value());
            session.windows.push(record);
        }
        session.active = self.active_window_id().map(media_window_key);
        session
    }

    fn write_state_now(&mut self) {
        let session = self.build_session();
        if self.state.session() == session {
            self.state_deadline_ms = None;
            return;
        }
        let _ = self.state.set_session(&session);
        self.state_deadline_ms = None;
    }

    fn record_closed_window(&mut self, payload: MediaWindowPayload, geometry: WindowGeometry) {
        let mut stack = self.state.closed();
        stack.retain(|entry| entry.payload.path != payload.path);
        stack.insert(0, ClosedMediaWindow { geometry, payload });
        stack.truncate(CLOSED_STACK_MAX);
        let _ = self.state.set_closed(&stack);
    }

    fn open_closed_window(&mut self, entry: ClosedMediaWindow, now_ms: u64) -> bool {
        let ClosedMediaWindow { geometry, payload } = entry;
        let geometry = saved_geometry_with_workspace_name(geometry);
        let mut context = self.context.clone();
        context.populate_from_hypr(self.hypr.as_mut());
        let context = with_saved_workspaces(context, std::slice::from_ref(&geometry));
        let resolved = resolve_placement(&geometry, &context);
        let used_indices: BTreeSet<usize> = self
            .windows
            .iter()
            .map(|window| window.state.spec.index)
            .collect();
        let mut title_index = 0usize;
        while used_indices.contains(&title_index) {
            title_index += 1;
        }
        let title = window_title(title_index);
        let id = self.next_id;
        self.next_id += 1;
        let key = media_window_key(id);
        let config = self.placement.config().clone();
        let seq = self.placement.next_rule_seq();
        let placement_window =
            PlacementWindow::new(key.clone(), title.clone(), resolved.geometry.clone());
        let rule_name = unique_restore_rule_name(&config.rule_prefix, seq);
        let code = map_rule_code_named(&rule_name, &placement_window, &config);
        let _ = self.hypr.eval(&code);
        if let Some(workspace) = resolved.geometry.workspace_id {
            let _ = self.hypr.dispatch(&workspace_focus_dispatch(workspace));
        }
        self.placement.set_geometry(&key, resolved.geometry.clone());
        let plan = RestoredWindowPlan {
            id,
            key,
            title_index,
            title,
            geometry: resolved.geometry,
            payload,
        };
        self.restore_plan_window(plan, now_ms);
        self.focus_id(id);
        self.refresh_preload_schedule(id);
        self.pump();
        self.mark_state_changed();
        true
    }

    /// Pop the newest restorable closed media window and place it on its saved
    /// workspace and geometry.
    pub fn reopen_last_closed(&mut self, now_ms: u64) -> bool {
        let mut stack = self.state.closed();
        while !stack.is_empty() {
            let entry = stack.remove(0);
            let _ = self.state.set_closed(&stack);
            if !entry.is_restorable() {
                continue;
            }
            if self.open_closed_window(entry, now_ms) {
                return true;
            }
        }
        false
    }

    /// Reopen the newest restorable closed media window, or open a blank one.
    pub fn reopen_or_open_window(&mut self, now_ms: u64) -> Result<(), String> {
        if self.reopen_last_closed(now_ms) {
            Ok(())
        } else {
            self.new_surface(None)
        }
    }

    /// Restore recorded media windows once, paused at their saved positions.
    pub fn restore_once(&mut self, now_ms: u64) {
        if self.restored {
            return;
        }
        self.restored = true;
        self.state.reload();
        let session = self.state.session();
        let mut kept: Vec<(WindowRecord, MediaWindowPayload)> = Vec::new();
        let mut pruned = false;
        for record in &session.windows {
            let Some(payload) = MediaWindowPayload::from_value(&record.state) else {
                pruned = true;
                continue;
            };
            if !payload.is_restorable() {
                pruned = true;
                continue;
            }
            kept.push((record.clone(), payload));
        }
        if pruned {
            let windows: Vec<WindowRecord> =
                kept.iter().map(|(record, _)| record.clone()).collect();
            let active = session
                .active
                .clone()
                .filter(|key| windows.iter().any(|record| &record.key == key));
            let _ = self.state.set_session(&WindowSession { windows, active });
        }
        if kept.is_empty() {
            return;
        }
        let mut used_ids: BTreeSet<usize> = self.windows.iter().map(|window| window.id).collect();
        let mut used_titles: BTreeSet<String> = self
            .windows
            .iter()
            .map(|window| window.state.spec.title())
            .collect();
        let mut next_id = self.next_id;
        let mut plans = Vec::new();
        for (record, payload) in kept {
            let saved_id = media_id_from_key(&record.key).filter(|id| !used_ids.contains(id));
            let id = match saved_id {
                Some(id) => id,
                None => {
                    while used_ids.contains(&next_id) {
                        next_id += 1;
                    }
                    let id = next_id;
                    next_id += 1;
                    id
                }
            };
            if id >= next_id {
                next_id = id + 1;
            }
            used_ids.insert(id);
            let key = media_window_key(id);
            let title_index = title_index_from_title(&record.title)
                .filter(|index| !used_titles.contains(&window_title(*index)))
                .unwrap_or_else(|| {
                    let mut index = 0;
                    while used_titles.contains(&window_title(index)) {
                        index += 1;
                    }
                    index
                });
            let title = window_title(title_index);
            used_titles.insert(title.clone());
            plans.push(RestoredWindowPlan {
                id,
                key,
                title_index,
                title,
                geometry: record.geometry.clone(),
                payload,
            });
        }
        let saved_placements: Vec<PlacementWindow> = plans
            .iter()
            .map(|plan| {
                PlacementWindow::new(plan.key.clone(), plan.title.clone(), plan.geometry.clone())
            })
            .collect();
        let _ =
            self.placement
                .restore_begin(saved_placements, true, self.hypr.as_mut(), &self.context);
        for plan in plans {
            self.restore_plan_window(plan, now_ms);
        }
        self.next_id = next_id;
        let active_id = session
            .active
            .as_deref()
            .and_then(|key| {
                self.windows
                    .iter()
                    .find(|window| media_window_key(window.id) == key)
                    .map(|window| window.id)
            })
            .or_else(|| self.windows.last().map(|window| window.id));
        self.last_focused = active_id;
        let active_transport = active_id.filter(|id| {
            self.window(*id)
                .is_some_and(|window| window.state.mode == MediaWindowMode::Transport)
        });
        self.last_transport = active_transport.or_else(|| {
            self.windows
                .iter()
                .rev()
                .find(|window| window.state.mode == MediaWindowMode::Transport)
                .map(|window| window.id)
        });
        self.refresh_active();
        self.pump();
        if !self.windows.is_empty() {
            let poll_ms = self.placement_poll_ms();
            self.placement.restore_started(now_ms, poll_ms);
        }
    }

    fn restore_plan_window(&mut self, plan: RestoredWindowPlan, now_ms: u64) {
        let width = plan.payload.width.max(1.0);
        let height = plan.payload.height.max(1.0);
        let mut spec = MediaWindowSpec::new(plan.title_index, width, height);
        spec.mode = plan.payload.mode;
        let mut state = MediaWindowState::new(spec, self.env.paths.home.clone());
        let backend = Box::new(LazyBackend::new(Rc::clone(&self.factory)));
        let events: Rc<RefCell<Vec<MediaEvent>>> = Rc::new(RefCell::new(Vec::new()));
        let queue = Rc::clone(&events);
        let mut pipeline = Pipeline::new(backend, self.env.paths.home.to_string_lossy());
        pipeline.on_event(move |event| queue.borrow_mut().push(event.clone()));
        let payload = &plan.payload;
        let mut deferred_restore: Option<MediaWindowPayload> = None;
        if payload.path.is_empty() {
            state.empty = true;
            state.path.clear();
            state.enter_mode(payload.mode);
            state.zoom = payload.zoom.to_zoom();
            pipeline.restore_deferred(
                Vec::new(),
                -1,
                None,
                payload.volume,
                payload.muted,
                payload.speed,
            );
        } else if payload.mode == MediaWindowMode::Viewer {
            state.empty = false;
            state.path = payload.path.clone();
            state.ring_path = payload.ring_path.clone().filter(|path| !path.is_empty());
            state.ring_index = if state.ring_path.is_some() {
                payload.ring_index.max(0) as isize
            } else {
                -1
            };
            state.enter_mode(MediaWindowMode::Viewer);
            state.zoom = payload.zoom.to_zoom();
            state.time_pos = None;
            state.duration = None;
            state.begin_loading();
            pipeline.restore_deferred(
                Vec::new(),
                -1,
                None,
                payload.volume,
                payload.muted,
                payload.speed,
            );
            deferred_restore = Some(payload.clone());
        } else {
            state.empty = false;
            state.path = payload.path.clone();
            state.enter_mode(MediaWindowMode::Transport);
            state.zoom = payload.zoom.to_zoom();
            let (playlist, pos) = restored_transport_playlist(payload, &payload.path);
            pipeline.restore_deferred(
                playlist,
                pos,
                payload.time_pos,
                payload.volume,
                payload.muted,
                payload.speed,
            );
            state.time_pos = payload
                .time_pos
                .filter(|value| value.is_finite())
                .map(|value| value.max(0.0));
            state.duration = None;
            state.begin_loading();
            deferred_restore = Some(payload.clone());
        }
        let gif_cap = state
            .still_cap()
            .map_or(u32::MAX, |(width, height)| width.max(height));
        let window = MediaWindow {
            id: plan.id,
            state,
            pipeline,
            events,
            still_surface: None,
            restore_payload: deferred_restore.clone(),
        };
        let id = window.id;
        self.windows.push(window);
        self.placement
            .track_window(&plan.key, plan.title, Some(plan.geometry), now_ms);
        if let Some(payload) = deferred_restore {
            match PendingMediaLoad::spawn_restore(id, payload, gif_cap, self.warm_backend_on_worker)
            {
                Ok(load) => {
                    self.loads.push(load);
                    let deadline = now_ms.saturating_add(tinshell_ui::loading::FRAME_MS);
                    self.load_frame_ms = Some(match self.load_frame_ms {
                        Some(current) => current.min(deadline),
                        None => deadline,
                    });
                }
                Err(_) => {
                    if let Some(window) = self.window_mut(id) {
                        window.state.end_loading();
                        window.restore_payload = None;
                    }
                }
            }
        }
        self.refresh_preload_schedule(id);
    }

    /// Attach transport ticking to the shared service loop. No window means
    /// no timer work.
    pub fn attach_service_hooks(service: &mut Service<Self>) {
        service.set_hooks(
            ServiceHooks::new().with_tick(|app: &mut Self, now_ms: u64| {
                if !app.windows.is_empty() {
                    app.tick(now_ms as f64);
                }
            }),
        );
    }

    /// Wrap the app in the shared service loop with transport ticking attached.
    pub fn service(mut self) -> Result<Service<Self>, ServiceError> {
        let registry = self.register_commands();
        let mut service = Service::new(self, registry)?;
        Self::attach_service_hooks(&mut service);
        Ok(service)
    }

    /// Next animation, control fade or position-poll deadline.
    pub fn next_deadline_ms(&self) -> Option<u64> {
        if self.windows.is_empty() && self.state_deadline_ms.is_none() && self.loads.is_empty() {
            return None;
        }
        let mut next = Some(self.next_poll_ms.max(0.0) as u64);
        let now_u64 = self.now_ms.max(0.0) as u64;
        for window in &self.windows {
            if let Some(deadline) = window.state.next_tick_deadline_ms(self.now_ms) {
                next = Some(next.map_or(deadline, |current| current.min(deadline)));
            }
            if window.pipeline.is_playing()
                && (window.state.video_frame.is_some() || window.state.controls.visible)
            {
                let deadline = now_u64.saturating_add(VIDEO_FRAME_DEADLINE_MS);
                next = Some(next.map_or(deadline, |current| current.min(deadline)));
            }
        }
        for deadline in [
            self.state_deadline_ms,
            self.load_frame_ms,
            self.placement.poll_deadline(),
            self.placement.write_deadline(),
            self.placement.failsafe_deadline(),
        ]
        .into_iter()
        .flatten()
        {
            next = Some(next.map_or(deadline, |current| current.min(deadline)));
        }
        next
    }

    /// Hash of rendered window state so frame and transport updates present
    /// without redrawing an idle window.
    pub fn render_fingerprint(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.frame_counter.hash(&mut hasher);
        self.preview.revision().hash(&mut hasher);
        for window in &self.windows {
            let state = &window.state;
            window.id.hash(&mut hasher);
            let mode = match state.mode {
                MediaWindowMode::Viewer => 0u8,
                MediaWindowMode::Transport => 1,
            };
            mode.hash(&mut hasher);
            state.empty.hash(&mut hasher);
            state.loading.hash(&mut hasher);
            state.loading_frame.hash(&mut hasher);
            state.path.hash(&mut hasher);
            state.ring.len().hash(&mut hasher);
            state.ring_index.hash(&mut hasher);
            state.zoom_label().hash(&mut hasher);
            state.img_w.hash(&mut hasher);
            state.img_h.hash(&mut hasher);
            state.vid_w.hash(&mut hasher);
            state.vid_h.hash(&mut hasher);
            state.time_pos.map(f64::to_bits).hash(&mut hasher);
            state.duration.map(f64::to_bits).hash(&mut hasher);
            state.controls.visible.hash(&mut hasher);
            state.controls.opacity.to_bits().hash(&mut hasher);
            state.scrubbing.hash(&mut hasher);
            state.scrub_fraction.to_bits().hash(&mut hasher);
            state.hover_name.hash(&mut hasher);
            state.hover_zoom.hash(&mut hasher);
            state.animation_frames().hash(&mut hasher);
            self.placement
                .is_sole_tiled(&media_window_key(window.id))
                .hash(&mut hasher);
            state.torn.hash(&mut hasher);
        }
        hasher.finish()
    }

    pub fn mount_lazy(&mut self) -> Result<(), String> {
        self.restore_once(self.now_ms.max(0.0) as u64);
        Ok(())
    }

    pub fn unmount_lazy(&mut self) {
        if !self.windows.is_empty() {
            self.placement.flush(self.hypr.as_mut());
            self.write_state_now();
        }
        self.destroy_windows();
        self.placement.reset();
        self.state_deadline_ms = None;
        self.restored = false;
        self.unload_requested = false;
        self.stop_mpris();
        for task in self.pickers.drain(..) {
            task.prompt.cancel();
        }
        self.loads.clear();
        self.load_frame_ms = None;
        self.windows.clear();
        self.active = ActiveMedia::new();
        self.preloads.clear();
    }

    /// True when the last media window closed and the host should arm idle
    /// unload.
    pub fn take_unload_request(&mut self) -> bool {
        std::mem::take(&mut self.unload_requested)
    }

    pub fn window_count(&self) -> usize {
        self.windows.len()
    }

    pub fn window_state(&self, id: usize) -> Option<&MediaWindowState> {
        self.window(id).map(|window| &window.state)
    }

    pub fn window_state_mut(&mut self, id: usize) -> Option<&mut MediaWindowState> {
        self.window_mut(id).map(|window| &mut window.state)
    }

    pub fn window_ids(&self) -> Vec<usize> {
        self.windows.iter().map(|window| window.id).collect()
    }

    pub fn active_window_id(&self) -> Option<usize> {
        self.active_index().map(|index| self.windows[index].id)
    }

    pub fn active_transport_id(&self) -> Option<usize> {
        self.active_transport_index()
            .map(|index| self.windows[index].id)
    }

    pub fn active_status(&self) -> Option<MediaStatus> {
        let index = self.active_transport_index()?;
        Some(self.windows[index].pipeline.status())
    }

    pub fn playlist(&self) -> Option<Vec<crate::types::PlaylistEntry>> {
        let index = self.active_transport_index()?;
        Some(self.windows[index].pipeline.playlist())
    }

    fn window(&self, id: usize) -> Option<&MediaWindow> {
        self.windows.iter().find(|window| window.id == id)
    }

    fn window_mut(&mut self, id: usize) -> Option<&mut MediaWindow> {
        self.windows.iter_mut().find(|window| window.id == id)
    }

    fn index_of(&self, id: usize) -> Option<usize> {
        self.windows.iter().position(|window| window.id == id)
    }

    fn active_index(&self) -> Option<usize> {
        if let Some(index) = self.last_focused.and_then(|id| self.index_of(id)) {
            return Some(index);
        }
        self.windows.len().checked_sub(1)
    }

    fn active_transport_index(&self) -> Option<usize> {
        let active = self.active_index()?;
        if self.windows[active].state.mode == MediaWindowMode::Transport {
            return Some(active);
        }
        let last = self.last_transport.and_then(|id| self.index_of(id))?;
        (self.windows[last].state.mode == MediaWindowMode::Transport).then_some(last)
    }

    fn active_viewer_index(&self) -> Option<usize> {
        let active = self.active_index()?;
        (self.windows[active].state.mode == MediaWindowMode::Viewer).then_some(active)
    }

    fn transport_fallback(&self) -> Option<usize> {
        self.windows
            .iter()
            .rposition(|window| window.state.mode == MediaWindowMode::Transport)
    }

    fn focus_id(&mut self, id: usize) {
        self.last_focused = Some(id);
        self.refresh_active();
    }

    fn refresh_active(&mut self) {
        let last_valid = self
            .last_transport
            .and_then(|id| self.index_of(id))
            .filter(|index| self.windows[*index].state.mode == MediaWindowMode::Transport);
        if last_valid.is_none() {
            self.last_transport = self
                .transport_fallback()
                .map(|index| self.windows[index].id);
        }
        if let Some(active) = self.active_index() {
            let id = self.windows[active].id;
            if self.windows[active].state.mode == MediaWindowMode::Transport {
                self.last_transport = Some(id);
            }
            self.active.set_focused(Some(id));
        } else {
            self.active.set_focused(None);
        }
        let transport = self
            .active_transport_index()
            .map(|index| self.windows[index].id);
        self.active.set_playing(transport);
        let playable = self
            .active_transport_index()
            .is_some_and(|index| !self.windows[index].state.empty);
        if playable && !self.mpris_gate {
            self.mpris_gate = true;
            self.start_mpris();
        } else if !playable && self.mpris_gate {
            self.mpris_gate = false;
            self.stop_mpris();
        }
    }

    /// Attach the host loop readiness handle so D-Bus calls wake the media
    /// MPRIS server immediately instead of waiting for the next poll tick.
    pub fn attach_wake(&mut self, control: RuntimeControl) {
        self.control = Some(control);
        self.ensure_mpris_watch();
    }

    fn ensure_mpris_watch(&mut self) {
        if self.mpris_watch.is_some() {
            return;
        }
        let (Some(control), Some(server)) = (&self.control, &self.mpris) else {
            return;
        };
        if let Ok(stream) = server.try_clone_stream() {
            self.mpris_watch = control.watch_readable(stream).ok();
        }
    }

    fn start_mpris(&mut self) {
        if self.mpris.is_some() {
            self.ensure_mpris_watch();
            return;
        }
        let bus_name = self.env.identity.service_names().mpris_bus.clone();
        if let Ok(server) = MprisServer::start(&bus_name) {
            self.mpris = Some(server);
            self.ensure_mpris_watch();
        }
    }

    fn stop_mpris(&mut self) {
        self.mpris_watch = None;
        self.mpris = None;
    }

    fn config_size(&self) -> (f64, f64) {
        let width = self
            .config
            .get("window.width")
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(670.0);
        let height = self
            .config
            .get("window.height")
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(380.0);
        (width, height)
    }

    pub fn auto_hide_ms(&self) -> f64 {
        self.config
            .get("timing.autoHideMs")
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(3000.0)
    }

    fn create_window(&mut self, path: Option<String>, ring: Option<RingLoad>) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        let used: BTreeSet<usize> = self
            .windows
            .iter()
            .map(|window| window.state.spec.index)
            .collect();
        let mut index = 0;
        while used.contains(&index) {
            index += 1;
        }
        let (width, height) = self.config_size();
        let mut spec = MediaWindowSpec::new(index, width, height);
        spec.mode = MediaWindowMode::Transport;
        let mut state = MediaWindowState::new(spec, self.env.paths.home.clone());
        let backend = Box::new(LazyBackend::new(Rc::clone(&self.factory)));
        let events: Rc<RefCell<Vec<MediaEvent>>> = Rc::new(RefCell::new(Vec::new()));
        let queue = Rc::clone(&events);
        let mut pipeline = Pipeline::new(backend, self.env.paths.home.to_string_lossy());
        pipeline.on_event(move |event| queue.borrow_mut().push(event.clone()));
        if let Some(load) = ring {
            state.load_ring("", Some(load));
        } else if let Some(path) = path {
            state.load(&path);
            if state.mode == MediaWindowMode::Transport {
                pipeline.open(&path);
            }
            state.show_controls(self.now_ms, self.auto_hide_ms());
        }
        self.windows.push(MediaWindow {
            id,
            state,
            pipeline,
            events,
            still_surface: None,
            restore_payload: None,
        });
        let title = self.windows[index].state.spec.title();
        let geometry = {
            let window = &self.windows[index];
            WindowGeometry::new(
                0.0,
                0.0,
                window.state.view_w.max(1.0),
                window.state.view_h.max(1.0),
            )
        };
        self.placement.track_window(
            &media_window_key(id),
            title,
            Some(geometry),
            self.now_ms.max(0.0) as u64,
        );
        self.focus_id(id);
        self.refresh_preload_schedule(id);
        self.pump();
        self.mark_state_changed();
        id
    }

    pub fn open_path(&mut self, path: Option<&str>) -> Result<(), String> {
        let resolved = match path {
            Some(target) => match resolve_target(target, &self.env.paths.home) {
                Target::Resolved(path) => Some(path),
                Target::Refused(reason) => return Err(reason),
            },
            None => None,
        };
        if let Some(index) = self.active_index() {
            let id = self.windows[index].id;
            self.focus_id(id);
            if let Some(path) = resolved {
                self.load_into(id, &path);
            }
            return Ok(());
        }
        self.create_window(resolved, None);
        Ok(())
    }

    fn load_into(&mut self, id: usize, path: &str) {
        self.loads.retain(|load| load.window_id != id);
        let transport = !crate::classify::is_still_image(path);
        let now = self.now_ms;
        let auto_hide = self.auto_hide_ms();
        if let Some(window) = self.window_mut(id) {
            window.state.end_loading();
            window.still_surface = None;
            window.restore_payload = None;
            window.state.load(path);
            if transport {
                window.pipeline.open(path);
                window.state.show_controls(now, auto_hide);
            } else {
                window.pipeline.clear_playlist();
                window.state.time_pos = None;
                window.state.duration = None;
            }
        }
        self.refresh_preload_schedule(id);
        self.refresh_active();
        self.pump();
        self.mark_state_changed();
    }

    /// Open a path through the deferred background loader used by commands
    /// and cold-start arguments.
    pub fn open_path_deferred(&mut self, path: Option<&str>) -> Result<(), String> {
        let resolved = match path {
            Some(target) => match resolve_target(target, &self.env.paths.home) {
                Target::Resolved(path) => Some(path),
                Target::Refused(reason) => return Err(reason),
            },
            None => None,
        };
        if let Some(index) = self.active_index() {
            let id = self.windows[index].id;
            self.focus_id(id);
            if let Some(path) = resolved {
                self.begin_media_load(id, path, false)?;
            }
            return Ok(());
        }
        let id = self.create_window(None, None);
        if let Some(path) = resolved {
            self.begin_media_load(id, path, false)?;
        }
        Ok(())
    }

    /// Create one window and start its deferred background load.
    pub fn new_surface_deferred(&mut self, path: Option<&str>) -> Result<(), String> {
        let resolved = match path {
            Some(target) => match resolve_target(target, &self.env.paths.home) {
                Target::Resolved(path) => Some(path),
                Target::Refused(reason) => return Err(reason),
            },
            None => None,
        };
        let id = self.create_window(None, None);
        if let Some(path) = resolved {
            self.begin_media_load(id, path, false)?;
        }
        Ok(())
    }

    fn begin_media_load(
        &mut self,
        id: usize,
        target: String,
        ring_request: bool,
    ) -> Result<(), String> {
        self.loads.retain(|load| load.window_id != id);
        let Some(window) = self.window_mut(id) else {
            return Err("media window is not open".to_string());
        };
        window.state.begin_loading();
        window.still_surface = None;
        window.restore_payload = None;
        let gif_cap = self
            .window(id)
            .and_then(|window| window.state.still_cap())
            .map_or(u32::MAX, |(width, height)| width.max(height));
        let now_u64 = self.now_ms.max(0.0) as u64;
        match PendingMediaLoad::spawn(
            id,
            target,
            ring_request,
            gif_cap,
            self.warm_backend_on_worker,
            self.env.paths.home.clone(),
        ) {
            Ok(load) => {
                self.loads.push(load);
                self.load_frame_ms = Some(now_u64.saturating_add(tinshell_ui::loading::FRAME_MS));
                self.refresh_active();
                self.mark_state_changed();
                self.pump();
                Ok(())
            }
            Err(error) => {
                if let Some(window) = self.window_mut(id) {
                    window.state.end_loading();
                }
                Err(error)
            }
        }
    }

    fn poll_media_loads(&mut self) {
        if self.loads.is_empty() {
            return;
        }
        let mut remaining = Vec::new();
        let mut completed = Vec::new();
        for load in self.loads.drain(..) {
            match load.poll() {
                Some(result) => completed.push((load.window_id, result)),
                None => remaining.push(load),
            }
        }
        self.loads = remaining;
        for (id, result) in completed {
            match result {
                Ok(prepared) => self.apply_prepared_media(id, prepared),
                Err(_) => self.fail_media_load(id),
            }
        }
        if self.loads.is_empty() && !self.windows.iter().any(|window| window.state.loading) {
            self.load_frame_ms = None;
        }
    }

    fn advance_loading_frames(&mut self, now_ms: u64) {
        if self.windows.iter().all(|window| !window.state.loading) && self.loads.is_empty() {
            self.load_frame_ms = None;
            return;
        }
        if self.load_frame_ms.is_none_or(|deadline| now_ms >= deadline) {
            for window in &mut self.windows {
                window.state.advance_loading_frame();
            }
            self.load_frame_ms = Some(now_ms.saturating_add(tinshell_ui::loading::FRAME_MS));
        }
    }

    fn apply_prepared_media(&mut self, id: usize, prepared: PreparedMedia) {
        let PreparedMedia {
            path,
            mode,
            ring,
            ring_path,
            ring_index,
            still,
            animation,
            img_w,
            img_h,
            art,
            restore,
        } = prepared;
        let prepared_surface = if mode == MediaWindowMode::Viewer {
            match still {
                Some(still) => still.into_surface().ok().map(|surface| {
                    let surface = Rc::new(surface);
                    self.still_cache.insert(path.clone(), Rc::clone(&surface));
                    (path.clone(), surface)
                }),
                None => None,
            }
        } else {
            None
        };
        let now = self.now_ms;
        let auto_hide = self.auto_hide_ms();
        let prepared_art = if mode == MediaWindowMode::Transport {
            art
        } else {
            None
        };
        if let Some(window) = self.window_mut(id) {
            match restore {
                Some(RestoreSpec::Viewer {
                    zoom,
                    animation_frame,
                }) => {
                    window.state.apply_prepared_viewer(
                        &path,
                        ring,
                        ring_path,
                        ring_index,
                        animation,
                        animation_frame,
                        img_w,
                        img_h,
                    );
                    window.state.zoom = zoom.to_zoom();
                    window.state.time_pos = None;
                    window.state.duration = None;
                    window.still_surface = prepared_surface;
                }
                Some(RestoreSpec::Transport) => {
                    window.state.end_loading();
                    window.pipeline.finish_restore();
                    window.state.show_controls(now, auto_hide);
                    window.still_surface = None;
                }
                None if mode == MediaWindowMode::Viewer => {
                    window.state.apply_prepared_viewer(
                        &path, ring, ring_path, ring_index, animation, None, img_w, img_h,
                    );
                    window.pipeline.clear_playlist();
                    window.state.time_pos = None;
                    window.state.duration = None;
                    window.still_surface = prepared_surface;
                }
                None => {
                    window.state.apply_prepared_transport(&path);
                    window.pipeline.open(&path);
                    window.state.show_controls(now, auto_hide);
                    window.still_surface = None;
                }
            }
            window.restore_payload = None;
        }
        self.refresh_preload_schedule(id);
        self.refresh_active();
        self.pump();
        if let Some(art) = prepared_art
            && let Some(window) = self.window_mut(id)
        {
            window.state.apply_art_frame(Some(art));
        }
        self.mark_state_changed();
    }

    fn fail_media_load(&mut self, id: usize) {
        if let Some(window) = self.window_mut(id) {
            window.state.end_loading();
            window.restore_payload = None;
        }
        self.refresh_active();
        self.mark_state_changed();
    }

    pub fn active_window_loading(&self) -> bool {
        self.active_index()
            .is_some_and(|index| self.windows[index].state.loading)
    }

    /// True while any window or background loader is preparing media.
    pub fn has_pending_loads(&self) -> bool {
        !self.loads.is_empty() || self.windows.iter().any(|window| window.state.loading)
    }

    /// Current file backing a window, if it is a local path rather than a stream URL.
    fn current_media_path(&self, id: usize) -> Option<String> {
        let window = self.window(id)?;
        if window.state.empty || window.state.loading {
            return None;
        }
        let path = if window.state.mode == MediaWindowMode::Transport {
            window.pipeline.current_path().unwrap_or(&window.state.path)
        } else {
            &window.state.path
        };
        file_backed_path(path)
    }

    /// First local media file in a dropped URI-list path set.
    fn dropped_media_path(&self, paths: &[String]) -> Option<String> {
        for raw in paths {
            if is_stream_url(raw) || media_kind(raw) == crate::classify::MediaKind::Other {
                continue;
            }
            if let Target::Resolved(path) = resolve_target(raw, &self.env.paths.home)
                && media_kind(&path) != crate::classify::MediaKind::Other
            {
                return Some(path);
            }
        }
        None
    }

    /// Replace the target window's media with a dropped file, or open a window
    /// when the media app has none. Non-media drops leave state unchanged.
    pub fn drop_paths(&mut self, target: Option<usize>, paths: &[String]) -> bool {
        let Some(path) = self.dropped_media_path(paths) else {
            return false;
        };
        let window_id = target
            .filter(|id| self.index_of(*id).is_some())
            .or_else(|| self.active_index().map(|index| self.windows[index].id));
        if let Some(id) = window_id {
            if self.window(id).is_some_and(|window| window.state.loading) {
                return true;
            }
            self.cancel_picker(id);
            if let Some(window) = self.window_mut(id) {
                window.state.scrubbing = false;
            }
            self.focus_id(id);
            return self.begin_media_load(id, path, false).is_ok();
        }
        let id = self.create_window(None, None);
        self.focus_id(id);
        self.begin_media_load(id, path, false).is_ok()
    }

    pub fn new_surface(&mut self, path: Option<&str>) -> Result<(), String> {
        let resolved = match path {
            Some(target) => match resolve_target(target, &self.env.paths.home) {
                Target::Resolved(path) => Some(path),
                Target::Refused(reason) => return Err(reason),
            },
            None => None,
        };
        self.create_window(resolved, None);
        Ok(())
    }

    pub fn ring_path(&mut self, target: &str) -> bool {
        let Some(load) = ring_for(target) else {
            return false;
        };
        if let Some(index) = self.active_index() {
            let id = self.windows[index].id;
            self.focus_id(id);
            let ok = self
                .window_mut(id)
                .is_some_and(|window| window.state.load_ring(target, Some(load)));
            if ok {
                self.refresh_preload_schedule(id);
            }
            self.pump();
            if ok {
                self.mark_state_changed();
            }
            return ok;
        }
        let id = self.create_window(None, Some(load));
        if let Some(window) = self.window_mut(id) {
            window.state.ring_path = Some(target.to_string());
        }
        true
    }

    pub fn ring_path_deferred(&mut self, target: &str) -> Result<(), String> {
        if ring_for(target).is_none() {
            return Err(format!("no still images at {target}"));
        }
        let id = if let Some(index) = self.active_index() {
            let id = self.windows[index].id;
            self.focus_id(id);
            id
        } else {
            self.create_window(None, None)
        };
        self.begin_media_load(id, target.to_string(), true)
    }

    pub fn append_to_active(&mut self, target: &str) -> Result<(), String> {
        let path = match resolve_target(target, &self.env.paths.home) {
            Target::Resolved(path) => path,
            Target::Refused(reason) => return Err(reason),
        };
        if self.active_window_loading() {
            return Ok(());
        }
        if let Some(index) = self.active_transport_index() {
            self.windows[index].pipeline.append(&path);
            self.pump();
            self.mark_state_changed();
            return Ok(());
        }
        let id = self.create_window(None, None);
        self.begin_media_load(id, path, false)
    }

    pub fn close_active(&mut self) -> bool {
        let Some(index) = self.active_index() else {
            return false;
        };
        let id = self.windows[index].id;
        self.close_window(id);
        true
    }

    pub fn close_window(&mut self, id: usize) {
        self.close_window_with_mode(id, CloseMode::User);
    }

    pub fn close_window_with_mode(&mut self, id: usize, mode: CloseMode) {
        let Some(index) = self.index_of(id) else {
            return;
        };
        let key = media_window_key(id);
        if mode.removes_record() {
            self.snapshot_live_position(index);
            let payload = self.build_payload(&self.windows[index]);
            let view_w = self.windows[index].state.view_w.max(1.0);
            let view_h = self.windows[index].state.view_h.max(1.0);
            let fallback = self
                .placement
                .geometry(&key)
                .cloned()
                .unwrap_or_else(|| WindowGeometry::new(0.0, 0.0, view_w, view_h));
            let sampled = self.placement.untrack_window(&key, self.hypr.as_mut());
            let mut geometry = sampled.unwrap_or(fallback);
            geometry.w = view_w;
            geometry.h = view_h;
            let mut context = self.context.clone();
            context.populate_from_hypr(self.hypr.as_mut());
            fill_output_identity(&mut geometry, &context);
            self.record_closed_window(payload, geometry);
        }
        self.loads.retain(|load| load.window_id != id);
        let mut window = self.windows.remove(index);
        window.state.torn = true;
        window.state.stop_animation();
        window.pipeline.shutdown();
        if self.last_focused == Some(id) {
            self.last_focused = self.windows.last().map(|window| window.id);
        }
        if self.last_transport == Some(id) {
            self.last_transport = None;
        }
        self.active.clear(id);
        self.cancel_preload(id);
        self.cancel_picker(id);
        self.refresh_active();
        if self.windows.is_empty() {
            self.unload_requested = true;
            self.preloads.clear();
            self.still_cache.clear();
        }
        if mode.removes_record() {
            self.write_state_now();
        }
    }

    /// Refresh a transport window's live playback position from its backend
    /// before a snapshot so an explicit close records the point actually
    /// reached rather than the last polled value.
    fn snapshot_live_position(&mut self, index: usize) {
        if let Some(window) = self.windows.get_mut(index)
            && window.state.mode == MediaWindowMode::Transport
            && !window.state.loading
        {
            window.pipeline.poll_position();
        }
        self.pump_events();
    }

    /// Focus one media window as the active window.
    pub fn focus_window(&mut self, id: usize) {
        if self.index_of(id).is_some() {
            self.focus_id(id);
            self.mark_state_changed();
        }
    }

    /// Render one media window into a Cairo surface.
    pub fn render_window_surface(
        &mut self,
        id: usize,
        width: u32,
        height: u32,
        scale: f64,
    ) -> Result<ImageSurface, String> {
        let index = self
            .index_of(id)
            .ok_or_else(|| format!("media window '{id}' is not open"))?;
        let still_path = {
            let state = &self.windows[index].state;
            (state.mode == MediaWindowMode::Viewer
                && !state.empty
                && !state.loading
                && !state.path.is_empty()
                && state.animation.is_none())
            .then(|| state.path.clone())
        };
        let square_corners = self.placement.is_sole_tiled(&media_window_key(id));
        let prepared_still = still_path.as_ref().and_then(|path| {
            self.windows[index]
                .still_surface
                .as_ref()
                .filter(|(cached, _)| cached == path)
                .map(|(_, surface)| Rc::clone(surface))
        });
        let still = match prepared_still {
            Some(surface) => Some(surface),
            None => still_path.and_then(|path| self.cached_still(&path).ok()),
        };
        let style = &self.render_style;
        let ui = &self.ui_style;
        let width_f = f64::from(width.max(1));
        let height_f = f64::from(height.max(1));
        let state = &self.windows[index].state;
        let input = MediaRenderInput {
            state,
            style,
            ui,
            still: still.as_deref(),
            hover: MediaHover {
                name: state.hover_name,
                zoom: state.hover_zoom,
            },
            width: width_f,
            height: height_f,
            square_corners,
        };
        HeadlessSurface::render(RenderTarget::new(width_f, height_f, scale), |canvas| {
            let _ = draw_media_window(canvas, &input);
        })
        .map_err(|error| error.to_string())
    }

    pub fn destroy_windows(&mut self) {
        let ids: Vec<usize> = self.windows.iter().map(|window| window.id).collect();
        for id in ids {
            self.close_window_with_mode(id, CloseMode::Unmount);
        }
    }

    /// Refresh config-derived footer and seek state on every open window.
    pub fn refresh_view(&mut self) {
        self.render_style = MediaStyle::from_store(&self.config);
        self.poll_interval_ms = PipelineConfig::from_store(&self.config).poll_interval_ms;
        self.next_poll_ms = self.now_ms + self.poll_interval_ms;
        self.frame_counter = self.frame_counter.wrapping_add(1);
        self.refresh_active();
    }

    fn layout_for(&self, id: usize) -> Option<MediaLayout> {
        let window = self.window(id)?;
        Some(media_layout_for_state(
            &window.state,
            &self.render_style,
            &self.ui_style,
            window.state.view_w,
            window.state.view_h,
        ))
    }

    fn handle_media_pointer(
        &mut self,
        id: usize,
        kind: PointerKind,
        x: f64,
        y: f64,
        serial: Option<u32>,
        allow_drag: bool,
    ) -> bool {
        if self.window(id).is_some_and(|window| window.state.loading) {
            return true;
        }
        let Some(layout) = self.layout_for(id) else {
            return false;
        };
        let hit = media_hit_map(&layout).hit(Point::new(x, y));
        let auto_hide = self.auto_hide_ms();
        let now = self.now_ms;
        let seek = layout.seek;
        match kind {
            PointerKind::Motion | PointerKind::Enter => {
                let mut seek_seconds = None;
                let mut rate = None;
                if let Some(window) = self.window_mut(id) {
                    window.state.hover_name = hit == Some(NAME_BUTTON);
                    window.state.hover_zoom = hit == Some(ZOOM_BUTTON);
                    window.state.on_motion(now, auto_hide);
                    if window.state.scrubbing
                        && let Some(seek) = seek
                    {
                        let update = window.state.update_scrub(
                            x - seek.x,
                            y - seek.y,
                            seek.width,
                            0.0,
                            seek.height,
                        );
                        seek_seconds = update.seek_seconds;
                        rate = update.rate;
                    }
                }
                if let Some(window) = self.window_mut(id) {
                    if let Some(seconds) = seek_seconds {
                        window.pipeline.seek_seconds(seconds);
                    }
                    if let Some(rate) = rate {
                        window.pipeline.set_speed(rate);
                    }
                }
                if seek_seconds.is_some() || rate.is_some() {
                    self.mark_state_changed();
                }
                self.update_media_drag(id, x, y);
                true
            }
            PointerKind::Leave => {
                if let Some(window) = self.window_mut(id) {
                    window.state.hover_name = false;
                    window.state.hover_zoom = false;
                }
                true
            }
            PointerKind::Press(0x110) => {
                if hit == Some(NAME_BUTTON) {
                    self.request_picker(id);
                    return true;
                }
                if hit == Some(ZOOM_BUTTON) {
                    if let Some(window) = self.window_mut(id) {
                        let action = if matches!(window.state.zoom, crate::zoom::Zoom::Fit) {
                            crate::zoom::ZoomAction::Actual
                        } else {
                            crate::zoom::ZoomAction::Fit
                        };
                        window.state.set_zoom(action);
                    }
                    self.mark_state_changed();
                    return true;
                }
                if hit == Some(SEEK_CATCHER)
                    && let Some(seek) = seek
                {
                    let speed = self
                        .window(id)
                        .map(|window| window.pipeline.status().speed)
                        .unwrap_or(1.0);
                    let mut seek_seconds = None;
                    if let Some(window) = self.window_mut(id) {
                        seek_seconds = window.state.begin_scrub(x - seek.x, seek.width, speed);
                    }
                    if let Some(seconds) = seek_seconds
                        && let Some(window) = self.window_mut(id)
                    {
                        window.pipeline.seek_seconds(seconds);
                    }
                    if seek_seconds.is_some() {
                        self.mark_state_changed();
                    }
                    return true;
                }
                if let Some(window) = self.window_mut(id) {
                    window.state.on_motion(now, auto_hide);
                }
                if allow_drag {
                    self.begin_media_drag(id, x, y, serial);
                }
                true
            }
            PointerKind::Release(0x110) => {
                let mut rate = None;
                if let Some(window) = self.window_mut(id)
                    && window.state.scrubbing
                {
                    rate = window.state.end_scrub();
                }
                if let Some(rate) = rate
                    && let Some(window) = self.window_mut(id)
                {
                    window.pipeline.set_speed(rate);
                }
                if rate.is_some() {
                    self.mark_state_changed();
                }
                if self
                    .media_drag
                    .as_ref()
                    .is_some_and(|drag| drag.window_id == id)
                {
                    self.media_drag = None;
                    self.pending_drag_start = None;
                }
                true
            }
            PointerKind::Axis { dy, .. } => {
                if let Some(window) = self.window_mut(id) {
                    let handled = window.state.apply_scroll(dy, false);
                    if handled {
                        self.mark_state_changed();
                    }
                    return handled;
                }
                false
            }
            PointerKind::ScrollAxis { dy, .. } => {
                if let Some(window) = self.window_mut(id) {
                    let handled = window.state.apply_scroll(dy, false);
                    if handled {
                        self.mark_state_changed();
                    }
                    return handled;
                }
                false
            }
            PointerKind::Press(_) | PointerKind::Release(_) => true,
        }
    }

    pub fn set_active_zoom(&mut self, action: crate::zoom::ZoomAction) -> bool {
        let Some(index) = self.active_index() else {
            return false;
        };
        if self.windows[index].state.loading {
            return false;
        }
        self.windows[index].state.set_zoom(action);
        self.pump();
        self.mark_state_changed();
        true
    }

    pub fn debug_viewer_json(&self) -> serde_json::Value {
        let Some(index) = self.active_viewer_index() else {
            return serde_json::json!({"error": "no viewer window"});
        };
        let state = &self.windows[index].state;
        serde_json::json!({
            "mode": state.mode.as_str(),
            "path": state.path,
            "frames": state.animation_frames(),
        })
    }

    pub fn poll_positions(&mut self) {
        for window in &mut self.windows {
            window.pipeline.poll_position();
        }
        self.pump_events();
    }

    /// Pump all window pipelines, apply events, and poll MPRIS calls.
    pub fn pump(&mut self) {
        for window in &mut self.windows {
            window.pipeline.pump();
        }
        self.pump_events();
    }

    fn pump_events(&mut self) {
        let mut focus_playing: Option<usize> = None;
        for index in 0..self.windows.len() {
            let events: Vec<MediaEvent> =
                self.windows[index].events.borrow_mut().drain(..).collect();
            if events.is_empty() || self.windows[index].state.loading {
                continue;
            }
            let id = self.windows[index].id;
            let mut playing_now = false;
            let mut position_changed = false;
            for event in events {
                match event {
                    MediaEvent::State { playing } => {
                        self.pending_mpris_state = true;
                        if playing {
                            playing_now = true;
                        }
                    }
                    MediaEvent::Position { time_pos, duration } => {
                        let previous = self.windows[index].state.time_pos;
                        self.windows[index].state.apply_position(time_pos, duration);
                        if self.windows[index].state.mode == MediaWindowMode::Transport
                            && previous != self.windows[index].state.time_pos
                        {
                            position_changed = true;
                        }
                    }
                    MediaEvent::Title(_) => {
                        self.pending_mpris_metadata = true;
                    }
                    MediaEvent::Volume { .. } => {
                        self.pending_mpris_volume = true;
                    }
                    MediaEvent::Playlist { .. } | MediaEvent::Ended => {}
                    MediaEvent::Error(_) => {}
                    MediaEvent::VideoFrame(frame) => {
                        if frame.is_some() {
                            self.frame_counter = self.frame_counter.wrapping_add(1);
                        }
                        self.windows[index].state.apply_video_frame(frame);
                    }
                    MediaEvent::Art(frame) => {
                        if frame.is_some() {
                            self.frame_counter = self.frame_counter.wrapping_add(1);
                        }
                        self.windows[index].state.apply_art_frame(frame);
                    }
                }
            }
            if playing_now {
                focus_playing = Some(id);
            }
            if position_changed {
                self.mark_state_changed();
            }
        }
        if let Some(id) = focus_playing {
            self.focus_id(id);
        }
        self.refresh_active();
        self.flush_mpris();
    }

    fn flush_mpris(&mut self) {
        let status = self.active_status();
        if let (Some(server), Some(status)) = (self.mpris.as_mut(), status) {
            if self.pending_mpris_state {
                server.emit_changed(&status, &["PlaybackStatus", "CanGoNext", "CanGoPrevious"]);
            }
            if self.pending_mpris_metadata {
                server.emit_changed(&status, &["Metadata"]);
            }
            if self.pending_mpris_volume {
                server.emit_changed(&status, &["Volume"]);
            }
        }
        self.pending_mpris_state = false;
        self.pending_mpris_metadata = false;
        self.pending_mpris_volume = false;
    }

    /// Advance timers, the animation clock, polling and MPRIS calls.
    pub fn tick(&mut self, now_ms: f64) {
        let elapsed = (now_ms - self.last_tick_ms).max(0.0);
        self.last_tick_ms = now_ms;
        self.now_ms = now_ms;
        self.poll_media_loads();
        self.drain_pickers();
        for window in &mut self.windows {
            window.state.tick_controls(now_ms);
            if !window.state.loading {
                window.state.advance_animation(elapsed.round() as u64);
            }
        }
        self.advance_loading_frames(now_ms.max(0.0) as u64);
        while let Some((_, target)) = self.take_preload_due(now_ms) {
            let _ = self.cached_still(&target);
        }
        if now_ms >= self.next_poll_ms {
            self.next_poll_ms = now_ms + self.poll_interval_ms;
            self.poll_positions();
        } else {
            self.pump();
        }
        let now_u64 = now_ms.max(0.0) as u64;
        let poll_ms = self.placement_poll_ms();
        let placement_tick =
            self.placement
                .tick(now_u64, self.hypr.as_mut(), poll_ms, &self.context);
        if placement_tick.dirty {
            self.write_state_now();
        }
        if self
            .state_deadline_ms
            .is_some_and(|deadline| deadline <= now_u64)
        {
            self.write_state_now();
        }
        self.poll_mpris();
    }

    fn take_preload_due(&mut self, now_ms: f64) -> Option<(usize, String)> {
        if let Some((_, _, due)) = self.preloads.front()
            && *due <= now_ms
        {
            return self
                .preloads
                .pop_front()
                .map(|(id, target, _)| (id, target));
        }
        None
    }

    fn request_picker(&mut self, id: usize) {
        let Some(window) = self.window(id) else {
            return;
        };
        if window.state.torn || window.state.loading {
            return;
        }
        let existing = self
            .pickers
            .iter()
            .find(|task| task.window_id == id)
            .or_else(|| self.pickers.first());
        if let Some(task) = existing {
            let _ = (self.picker_focus)(&task.prompt);
            return;
        }
        let wake = self.control.as_ref().map(|control| control.notifier());
        let prompt = spawn_file_chooser_prompt(
            self.picker_bus_address.clone(),
            FileChooserPromptRequest::Open(picker::media_open_request()),
            wake,
        );
        self.pickers.push(PickerTask {
            window_id: id,
            prompt,
        });
    }

    fn cancel_picker(&mut self, id: usize) {
        if let Some(index) = self.pickers.iter().position(|task| task.window_id == id) {
            let task = self.pickers.remove(index);
            task.prompt.cancel();
        }
    }

    fn drain_pickers(&mut self) {
        if self.pickers.is_empty() {
            return;
        }
        let mut remaining = Vec::new();
        let mut picked = Vec::new();
        for task in self.pickers.drain(..) {
            match task.prompt.poll() {
                Some(FileChooserPromptResult::Selected(path)) => {
                    picked.push((task.window_id, path));
                }
                Some(FileChooserPromptResult::Cancelled) => {}
                Some(FileChooserPromptResult::Failed(error)) => {
                    eprintln!("media: file prompt failed: {error}");
                }
                None => remaining.push(task),
            }
        }
        self.pickers = remaining;
        for (id, path) in picked {
            if self.window(id).is_none_or(|window| window.state.torn) {
                continue;
            }
            if media_kind(&path) == crate::classify::MediaKind::Other {
                eprintln!("media: ignored non-media file prompt selection: {path}");
                continue;
            }
            let _ = self.begin_media_load(id, path, false);
        }
    }

    fn refresh_preload_schedule(&mut self, id: usize) {
        let target = self
            .window(id)
            .filter(|window| {
                !window.state.torn
                    && window.state.mode == MediaWindowMode::Viewer
                    && !window.state.empty
            })
            .and_then(|window| window.state.preload_target());
        match target {
            Some(target) => self.schedule_preload(id, target),
            None => self.cancel_preload(id),
        }
    }

    fn cancel_preload(&mut self, id: usize) {
        self.preloads.retain(|(window_id, _, _)| *window_id != id);
    }

    fn begin_media_drag(&mut self, id: usize, x: f64, y: f64, serial: Option<u32>) {
        let Some(path) = self.current_media_path(id) else {
            return;
        };
        self.media_drag = Some(MediaDrag {
            window_id: id,
            start_x: x,
            start_y: y,
            path,
            serial: serial.unwrap_or(0),
            requested: false,
        });
    }

    fn update_media_drag(&mut self, id: usize, x: f64, y: f64) {
        let request = {
            let Some(drag) = self.media_drag.as_mut() else {
                return;
            };
            if drag.window_id != id || drag.requested {
                return;
            }
            let dx = x - drag.start_x;
            let dy = y - drag.start_y;
            if dx * dx + dy * dy < MEDIA_DRAG_THRESHOLD_PX * MEDIA_DRAG_THRESHOLD_PX {
                return;
            }
            drag.requested = true;
            Some((drag.serial, drag.path.clone()))
        };
        let Some((serial, path)) = request else {
            return;
        };
        match crate::render::render_drag_icon(&self.render_style) {
            Ok(icon) => {
                self.pending_drag_start = Some(DragStartRequest {
                    serial,
                    paths: vec![path],
                    text: None,
                    icon,
                });
            }
            Err(_) => {
                if let Some(drag) = self.media_drag.as_mut() {
                    drag.requested = false;
                }
            }
        }
    }

    fn handle_media_touch(&mut self, id: usize, phase: TouchPhase, x: f64, y: f64) -> bool {
        if self.window(id).is_some_and(|window| window.state.loading) {
            return true;
        }
        match phase {
            TouchPhase::Down => {
                self.handle_media_pointer(id, PointerKind::Press(0x110), x, y, None, false)
            }
            TouchPhase::Motion => {
                self.handle_media_pointer(id, PointerKind::Motion, x, y, None, false)
            }
            TouchPhase::Up => {
                self.handle_media_pointer(id, PointerKind::Release(0x110), x, y, None, false)
            }
            TouchPhase::Cancel => {
                let mut rate = None;
                if let Some(window) = self.window_mut(id) {
                    window.state.hover_name = false;
                    window.state.hover_zoom = false;
                    if window.state.scrubbing {
                        rate = window.state.end_scrub();
                    }
                }
                if let Some(rate) = rate
                    && let Some(window) = self.window_mut(id)
                {
                    window.pipeline.set_speed(rate);
                }
                if rate.is_some() {
                    self.mark_state_changed();
                }
                true
            }
        }
    }

    fn poll_mpris(&mut self) {
        let calls = match self.mpris.as_mut() {
            Some(server) => server.poll_calls(),
            None => return,
        };
        for call in calls {
            let status = self.active_status().unwrap_or_else(MediaStatus::empty);
            let reply = match self.mpris.as_mut() {
                Some(server) => server.reply_to(&call, &status),
                None => return,
            };
            let Some(reply) = reply else {
                continue;
            };
            let seeked_target = if let Some(seeked) = reply.seeked_us {
                let position = status.time_pos.unwrap_or(0.0) * 1_000_000.0;
                Some(match reply.command {
                    Some(MprisCommand::SetPosition(position)) => position,
                    Some(MprisCommand::SeekOffset(_)) => (position + seeked as f64).round() as i64,
                    _ => seeked,
                })
            } else {
                None
            };
            if let Some(command) = reply.command {
                self.apply_mpris_command(command);
            }
            if let Some(target) = seeked_target
                && let Some(server) = self.mpris.as_mut()
            {
                server.emit_seeked(target.max(0));
            }
        }
    }

    pub fn apply_mpris_command(&mut self, command: MprisCommand) {
        if self.active_window_loading() {
            return;
        }
        match command {
            MprisCommand::Play => self.transport_play(),
            MprisCommand::Pause => self.transport_pause(),
            MprisCommand::Toggle => self.transport_toggle(),
            MprisCommand::Next => self.transport_next(),
            MprisCommand::Previous => self.transport_prev(),
            MprisCommand::SeekOffset(offset) => {
                let Some(index) = self.active_transport_index() else {
                    return;
                };
                let status = self.windows[index].pipeline.status();
                let target = status.time_pos.unwrap_or(0.0) + offset as f64 / 1_000_000.0;
                self.windows[index].pipeline.seek_seconds(target);
                self.pump();
            }
            MprisCommand::SetPosition(position) => {
                if let Some(index) = self.active_transport_index() {
                    self.windows[index]
                        .pipeline
                        .seek_seconds(position as f64 / 1_000_000.0);
                    self.pump();
                }
            }
            MprisCommand::OpenUri(uri) => {
                if let Some(index) = self.active_transport_index() {
                    let id = self.windows[index].id;
                    let _ = self.begin_media_load(id, uri, false);
                } else {
                    let _ = self.open_path_deferred(Some(&uri));
                }
            }
            MprisCommand::SetSpeed(rate) => {
                if let Some(index) = self.active_transport_index() {
                    self.windows[index].pipeline.set_speed(rate);
                    self.pump();
                }
            }
            MprisCommand::SetVolume(volume) => {
                if let Some(index) = self.active_transport_index() {
                    self.windows[index].pipeline.set_volume(volume);
                    self.pump();
                }
            }
            MprisCommand::Raise | MprisCommand::Quit => {}
        }
        self.mark_state_changed();
    }

    pub fn transport_toggle(&mut self) {
        if self.active_window_loading() {
            return;
        }
        if let Some(index) = self.active_transport_index() {
            self.windows[index].pipeline.toggle();
            self.pump();
            self.mark_state_changed();
        }
    }

    pub fn transport_play(&mut self) {
        if self.active_window_loading() {
            return;
        }
        if let Some(index) = self.active_transport_index() {
            self.windows[index].pipeline.play();
            self.pump();
            self.mark_state_changed();
        }
    }

    pub fn transport_pause(&mut self) {
        if self.active_window_loading() {
            return;
        }
        if let Some(index) = self.active_transport_index() {
            self.windows[index].pipeline.pause();
            self.pump();
            self.mark_state_changed();
        }
    }

    pub fn transport_next(&mut self) {
        if self.active_window_loading() {
            return;
        }
        if let Some(index) = self.active_transport_index() {
            self.windows[index].pipeline.next();
            self.pump();
            self.mark_state_changed();
        }
    }

    pub fn transport_prev(&mut self) {
        if self.active_window_loading() {
            return;
        }
        if let Some(index) = self.active_transport_index() {
            self.windows[index].pipeline.prev();
            self.pump();
            self.mark_state_changed();
        }
    }

    pub fn active_pipeline_mut(&mut self) -> Option<&mut Pipeline> {
        if self.active_window_loading() {
            return None;
        }
        let index = self.active_transport_index()?;
        Some(&mut self.windows[index].pipeline)
    }

    pub fn active_viewer_id(&self) -> Option<usize> {
        self.active_viewer_index()
            .map(|index| self.windows[index].id)
    }

    pub fn active_viewer_has_ring(&self) -> bool {
        self.active_viewer_index()
            .is_some_and(|index| self.windows[index].state.has_ring())
    }

    pub fn step_active_viewer(&mut self, delta: isize) {
        if self.active_window_loading() {
            return;
        }
        if let Some(index) = self.active_viewer_index() {
            let id = self.windows[index].id;
            self.windows[index].state.step(delta);
            self.refresh_preload_schedule(id);
            self.refresh_active();
            self.mark_state_changed();
        }
    }

    /// Route one key press to the active window.
    pub fn handle_key(&mut self, key: tinshell_ui::Key, modifiers: tinshell_ui::Modifiers) -> bool {
        let Some(index) = self.active_index() else {
            return false;
        };
        if self.windows[index].state.loading {
            return false;
        }
        match self.windows[index].state.handle_key(key, modifiers) {
            KeyOutcome::Unhandled => false,
            KeyOutcome::Consumed => {
                self.refresh_active();
                self.mark_state_changed();
                true
            }
            KeyOutcome::ToggleTransport => {
                self.windows[index].pipeline.toggle();
                self.pump();
                self.mark_state_changed();
                true
            }
        }
    }

    /// Handle a pointer motion over the active window.
    pub fn handle_motion(&mut self) {
        let auto_hide = self.auto_hide_ms();
        let now = self.now_ms;
        if let Some(index) = self.active_index()
            && !self.windows[index].state.loading
        {
            self.windows[index].state.on_motion(now, auto_hide);
        }
    }

    pub fn handle_scroll(&mut self, dy: f64, touchpad_unit: bool) -> bool {
        let Some(index) = self.active_index() else {
            return false;
        };
        let handled = self.windows[index].state.apply_scroll(dy, touchpad_unit);
        if handled {
            self.mark_state_changed();
        }
        handled
    }

    pub fn preview_settings(&self) -> PreviewSettings {
        self.preview.settings()
    }

    pub fn preview_set_mode(&mut self, mode: PreviewMode) -> PreviewSettings {
        self.preview.set_mode(mode)
    }

    pub fn preview_toggle(&mut self) -> PreviewSettings {
        self.preview.toggle()
    }

    pub fn preview_set_enabled(&mut self, enabled: bool) -> PreviewSettings {
        self.preview.set_enabled(enabled)
    }

    pub fn preview_set_width(&mut self, width: i64) -> PreviewSettings {
        self.preview.set_width(width)
    }

    pub fn pipeline_volume(&self) -> f64 {
        self.active_transport_index()
            .map_or(100.0, |index| self.windows[index].pipeline.volume())
    }

    pub fn pipeline_set_volume(&mut self, volume: f64) {
        if let Some(index) = self.active_transport_index() {
            self.windows[index].pipeline.set_volume(volume);
        }
        self.pump();
        self.mark_state_changed();
    }

    pub fn schedule_preload(&mut self, id: usize, target: String) {
        self.preloads.retain(|(window_id, _, _)| *window_id != id);
        let due = self.now_ms + crate::window::PRELOAD_DELAY_MS as f64;
        self.preloads.push_back((id, target, due));
    }

    /// Return `path`'s decoded still, decoding and caching it on first use.
    pub fn cached_still(
        &mut self,
        path: &str,
    ) -> Result<Rc<cairo::ImageSurface>, crate::cache::StillCacheError> {
        if let Some(hit) = self.still_cache.get(path) {
            return Ok(hit);
        }
        let surface = tinshell_ui::load_still(std::path::Path::new(path))
            .map_err(|error| crate::cache::StillCacheError::Decode(error.to_string()))?;
        let surface = Rc::new(surface);
        self.still_cache.insert(path, Rc::clone(&surface));
        Ok(surface)
    }

    pub fn clear_still_cache(&mut self) {
        self.still_cache.clear();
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
        if media_hit_map(&layout).hit(Point::new(x, y)) == Some(NAME_BUTTON) {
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
            WindowEvent::Touch { phase, x, y, .. } => {
                self.handle_media_touch(id, *phase, *x, *y);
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
mod tests {
    use super::*;
    use crate::pipeline::SimulatedBackend;
    use crate::test_support::{NoopHyprland, ShortTempDir};
    use std::path::{Path, PathBuf};
    use std::sync::mpsc;
    use tinshell_app::AppIdentity;
    use tinshell_paths::{MapEnv, Paths};
    use tinshell_ui::{Key, Modifiers};

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tinshell-media-app-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn env(dir: &Path) -> AppEnv {
        let map = MapEnv::new()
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
        let paths = Paths::resolve(&map).unwrap();
        AppEnv {
            identity: AppIdentity::development("media", "media"),
            paths,
        }
    }

    fn app(dir: &Path) -> MediaApp {
        let mut app = MediaApp::mount_with_factory(
            env(dir),
            &[],
            Box::new(|| Box::new(SimulatedBackend::new(Some(60_000_000_000)))),
        )
        .unwrap();
        app.set_hyprland(Box::new(NoopHyprland));
        app
    }

    fn settle_media_loads(state: &mut MediaApp) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while state.has_pending_loads() {
            assert!(
                std::time::Instant::now() < deadline,
                "media load did not settle"
            );
            let next = state.now_ms.max(0.0) as u64 + 20;
            state.tick(next as f64);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    fn png_bytes() -> Vec<u8> {
        tinshell_ui::HeadlessSurface::render_png(
            tinshell_ui::RenderTarget::new(4.0, 2.0, 1.0),
            |canvas| {
                canvas.fill_rect(
                    tinshell_draw::Rect::new(0.0, 0.0, 4.0, 2.0),
                    tinshell_draw::Paint::new(1.0, 0.0, 0.0, 1.0),
                );
            },
        )
        .unwrap()
    }

    fn photo(dir: &Path) -> String {
        let path = dir.join("photo.png");
        std::fs::write(&path, png_bytes()).unwrap();
        path.to_string_lossy().into_owned()
    }

    fn surface_bytes(surface: &ImageSurface) -> Vec<u8> {
        surface.flush();
        let mut bytes = Vec::new();
        surface
            .with_data(|data| bytes.extend_from_slice(data))
            .unwrap();
        bytes
    }

    fn audio(dir: &Path, name: &str) -> String {
        let path = dir.join(name);
        std::fs::write(&path, b"fixture").unwrap();
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn active_transport_falls_back_when_the_active_window_is_a_viewer() {
        let dir = scratch("active");
        let track = audio(&dir, "a.mp3");
        let image = photo(&dir);
        let mut state = app(&dir);
        state.open_path(Some(&track)).unwrap();
        let transport = state.active_window_id().unwrap();
        state.new_surface(Some(&image)).unwrap();
        let viewer = state.active_window_id().unwrap();
        assert_ne!(transport, viewer);
        assert_eq!(state.active_viewer_id(), Some(viewer));
        assert_eq!(state.active_transport_id(), Some(transport));
        assert_eq!(state.active_status().unwrap().title, "a");

        assert!(state.close_active());
        assert_eq!(state.active_window_id(), Some(transport));
        assert_eq!(state.active_viewer_id(), None);
        assert_eq!(state.active_transport_id(), Some(transport));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn key_routing_zoom_scroll_motion_and_space_follow_the_window_mode() {
        let dir = scratch("input");
        let image = photo(&dir);
        let track = audio(&dir, "a.mp3");
        let mut state = app(&dir);
        state.open_path(Some(&image)).unwrap();
        let id = state.active_window_id().unwrap();
        state.window_state_mut(id).unwrap().configure(4.0, 2.0, 1.0);
        assert!(state.handle_key(Key::Character('+'), Modifiers::default()));
        assert_eq!(state.window_state(id).unwrap().zoom_label(), "125%");
        assert!(state.handle_key(Key::Right, Modifiers::default()));
        assert!(!state.handle_key(Key::Character(' '), Modifiers::default()));
        assert!(state.handle_scroll(-0.15, true));

        state.open_path(Some(&track)).unwrap();
        assert_eq!(
            state.window_state(id).unwrap().mode,
            MediaWindowMode::Transport
        );
        state.handle_motion();
        assert!(state.window_state(id).unwrap().controls.visible);
        assert!(state.handle_key(Key::Character(' '), Modifiers::default()));
        assert!(
            state
                .active_status()
                .map(|status| status.pause)
                .unwrap_or(false)
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn controls_tick_fades_out_after_the_auto_hide_timeout() {
        let dir = scratch("fade");
        let track = audio(&dir, "a.mp3");
        let mut state = app(&dir);
        state.open_path(Some(&track)).unwrap();
        let id = state.active_window_id().unwrap();
        state.now_ms = 0.0;
        state.handle_motion();
        state.tick(150.0);
        assert_eq!(state.window_state(id).unwrap().controls.opacity, 1.0);
        state.tick(3100.0);
        assert_eq!(
            state.window_state(id).unwrap().controls.hide_deadline_ms,
            None
        );
        state.tick(3300.0);
        state.tick(3350.0);
        assert!(!state.window_state(id).unwrap().controls.visible);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cached_still_decodes_once_and_last_close_clears_it() {
        let dir = scratch("cache");
        let image = photo(&dir);
        let mut state = app(&dir);
        let first = state.cached_still(&image).unwrap();
        let second = state.cached_still(&image).unwrap();
        assert!(Rc::ptr_eq(&first, &second));
        assert_eq!(state.still_cache.len(), 1);
        state.open_path(Some(&image)).unwrap();
        assert!(state.close_active());
        assert!(state.still_cache.is_empty());
        assert!(state.cached_still("/no/such/file.png").is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn mpris_commands_apply_to_the_active_transport() {
        let dir = scratch("mpris-cmd");
        let a = audio(&dir, "a.mp3");
        let b = audio(&dir, "b.mp3");
        let mut state = app(&dir);
        state.open_path(Some(&a)).unwrap();
        state.apply_mpris_command(MprisCommand::SetVolume(40.0));
        assert_eq!(state.active_status().unwrap().volume, 40.0);
        state.apply_mpris_command(MprisCommand::SetSpeed(1.25));
        assert_eq!(state.active_status().unwrap().speed, 1.25);
        state.apply_mpris_command(MprisCommand::Pause);
        assert!(state.active_status().unwrap().pause);
        state.apply_mpris_command(MprisCommand::Play);
        assert!(!state.active_status().unwrap().pause);
        state.apply_mpris_command(MprisCommand::SeekOffset(5_000_000));
        assert!((state.active_status().unwrap().time_pos.unwrap() - 5.0).abs() < 1e-9);
        state.apply_mpris_command(MprisCommand::SetPosition(7_000_000));
        assert!((state.active_status().unwrap().time_pos.unwrap() - 7.0).abs() < 1e-9);
        state.apply_mpris_command(MprisCommand::Next);
        assert_eq!(state.active_status().unwrap().playlist.len(), 1);
        state.apply_mpris_command(MprisCommand::OpenUri(format!("file://{b}")));
        settle_media_loads(&mut state);
        assert_eq!(state.active_status().unwrap().title, "b");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn sole_tiled_media_window_squares_corners_and_updates_on_poll() {
        struct SharedHypr(std::rc::Rc<std::cell::RefCell<Vec<tinshell_app::HyprClient>>>);
        impl tinshell_app::HyprlandBridge for SharedHypr {
            fn eval(&mut self, _code: &str) -> Result<(), String> {
                Ok(())
            }
            fn clients(&mut self) -> Result<Vec<tinshell_app::HyprClient>, String> {
                Ok(self.0.borrow().clone())
            }
            fn dispatch(&mut self, _lua: &str) -> Result<(), String> {
                Ok(())
            }
        }

        let dir = scratch("square-corners");
        let image = photo(&dir);
        let mut state = app(&dir);
        state.open_path(Some(&image)).unwrap();
        let id = state.active_window_id().unwrap();
        let key = format!("media-{id}");
        let title = state.window_state(id).unwrap().spec.title().to_string();
        let class = state
            .env
            .identity
            .app_id(tinshell_window::WindowAppId::Media);
        let own = tinshell_app::HyprClient {
            address: "0x1".into(),
            class,
            title,
            at: vec![0.0, 0.0],
            size: vec![670.0, 380.0],
            workspace: Some(tinshell_app::HyprWorkspace {
                id: Some(1.0),
                name: Some("1".into()),
            }),
            floating: false,
        };
        let clients = std::rc::Rc::new(std::cell::RefCell::new(vec![own.clone()]));
        state.set_hyprland(Box::new(SharedHypr(std::rc::Rc::clone(&clients))));
        let before = state.render_fingerprint();
        state.tick(250.0);
        assert!(state.placement.is_sole_tiled(&key));
        assert_ne!(state.render_fingerprint(), before);
        let square = state.render_window(&key, 670, 380, 1.0).unwrap();
        let corner_alpha = |surface: &ImageSurface| {
            let mut alpha = 0;
            let _ = surface.with_data(|data| alpha = data[3]);
            alpha
        };
        assert!(corner_alpha(&square) >= 100);

        let mut peer = own;
        peer.address = "0x2".into();
        peer.class = "other.app".into();
        peer.title = "peer".into();
        clients.borrow_mut().push(peer);
        let poll = state.placement.poll_deadline().unwrap() as f64;
        let before = state.render_fingerprint();
        state.tick(poll);
        assert!(!state.placement.is_sole_tiled(&key));
        assert_ne!(state.render_fingerprint(), before);
        let rounded = state.render_window(&key, 670, 380, 1.0).unwrap();
        assert!(corner_alpha(&rounded) < corner_alpha(&square));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn closing_the_last_window_signals_unload_and_windows_render() {
        let dir = scratch("window-app");
        let image = photo(&dir);
        let mut state = app(&dir);
        state.open_path(Some(&image)).unwrap();
        let bindings = state.window_bindings();
        assert_eq!(bindings.len(), 1);
        let key = bindings[0].key.clone();
        let surface = state.render_window(&key, 670, 380, 1.0).unwrap();
        assert_eq!((surface.width(), surface.height()), (670, 380));
        assert!(state.close_active());
        assert!(state.take_unload_request());
        assert!(!state.take_unload_request());
        let _ = std::fs::remove_dir_all(dir);
    }

    fn window_pointer(kind: PointerKind, x: f64, y: f64) -> WindowEvent {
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

    fn window_pointer_serial(kind: PointerKind, x: f64, y: f64, serial: u32) -> WindowEvent {
        WindowEvent::Pointer {
            window: tinshell_app::WindowId(1),
            kind,
            source: tinshell_app::InputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: Some(serial),
        }
    }

    fn window_drop(paths: Vec<String>) -> WindowEvent {
        WindowEvent::DndDrop {
            window: tinshell_app::WindowId(1),
            x: 0.0,
            y: 0.0,
            paths,
            action: tinshell_app::DragAction::Copy,
        }
    }

    fn center(rect: tinshell_draw::Rect) -> (f64, f64) {
        (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
    }

    #[test]
    fn pointer_hover_clicks_zoom_filename_and_scrub_transport() {
        let dir = scratch("pointer");
        let image = photo(&dir);
        let track = audio(&dir, "a.mp3");
        let mut state = app(&dir);
        state.open_path(Some(&image)).unwrap();
        let viewer_id = state.active_window_id().unwrap();
        let viewer_key = format!("media-{viewer_id}");
        let layout = state.layout_for(viewer_id).unwrap();
        let zoom = layout.zoom.unwrap();
        let (zx, zy) = center(zoom);
        state.window_event(&viewer_key, &window_pointer(PointerKind::Motion, zx, zy));
        assert!(state.window_state(viewer_id).unwrap().hover_zoom);
        state.window_event(
            &viewer_key,
            &window_pointer(PointerKind::Press(0x110), zx, zy),
        );
        state.window_event(
            &viewer_key,
            &window_pointer(PointerKind::Release(0x110), zx, zy),
        );
        assert_eq!(state.window_state(viewer_id).unwrap().zoom_label(), "100%");
        state.window_event(&viewer_key, &window_pointer(PointerKind::Leave, 0.0, 0.0));
        assert!(!state.window_state(viewer_id).unwrap().hover_zoom);

        let name = state.layout_for(viewer_id).unwrap().name.unwrap();
        let (nx, ny) = center(name);
        state.window_event(&viewer_key, &window_pointer(PointerKind::Motion, nx, ny));
        assert!(state.window_state(viewer_id).unwrap().hover_name);
        state.window_event(&viewer_key, &window_pointer(PointerKind::Leave, 0.0, 0.0));
        assert!(!state.window_state(viewer_id).unwrap().hover_name);

        state.open_path(Some(&track)).unwrap();
        let audio_id = state.active_window_id().unwrap();
        let audio_key = format!("media-{audio_id}");
        state.window_state_mut(audio_id).unwrap().duration = Some(60.0);
        state.window_state_mut(audio_id).unwrap().controls.visible = true;
        let layout = state.layout_for(audio_id).unwrap();
        let seek = layout.seek.unwrap();
        let y = seek.y + seek.height / 2.0;
        let x = seek.x + seek.width * 0.25;
        state.window_event(&audio_key, &window_pointer(PointerKind::Press(0x110), x, y));
        assert!(state.window_state(audio_id).unwrap().scrubbing);
        state.window_event(
            &audio_key,
            &window_pointer(PointerKind::Motion, seek.x + seek.width * 0.75, y),
        );
        state.window_event(
            &audio_key,
            &window_pointer(PointerKind::Release(0x110), seek.x + seek.width * 0.75, y),
        );
        assert!(!state.window_state(audio_id).unwrap().scrubbing);
        let position = state.active_status().unwrap().time_pos.unwrap();
        assert!((position - 45.0).abs() < 2.0, "position was {position}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn playing_video_schedules_frame_pump_deadline() {
        let dir = scratch("video-deadline");
        let track = audio(&dir, "a.mp3");
        let mut state = app(&dir);
        state.open_path(Some(&track)).unwrap();
        let id = state.active_window_id().unwrap();
        state.window_state_mut(id).unwrap().hide_controls();
        state.now_ms = 100.0;
        assert!(state.next_deadline_ms().unwrap() > 116);
        state
            .window_state_mut(id)
            .unwrap()
            .apply_video_frame(Some(crate::pipeline::Frame::solid(2, 2, [1, 2, 3, 255])));
        assert_eq!(state.next_deadline_ms(), Some(116));
        state.transport_pause();
        assert!(state.next_deadline_ms().unwrap() > 116);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn service_hook_ticks_controls_and_pipeline_only_when_windows_exist() {
        let dir = scratch("hook");
        let track = audio(&dir, "a.mp3");
        let mut state = app(&dir);
        state.open_path(Some(&track)).unwrap();
        let id = state.active_window_id().unwrap();
        state.window_state_mut(id).unwrap().controls.visible = true;
        state.window_state_mut(id).unwrap().controls.opacity = 1.0;
        state
            .window_state_mut(id)
            .unwrap()
            .controls
            .hide_deadline_ms = Some(0.0);
        let mut service = state.service().unwrap();
        assert_eq!(service.state.now_ms, 0.0);
        std::thread::sleep(std::time::Duration::from_millis(15));
        let _ = service.poll(Some(std::time::Duration::ZERO)).unwrap();
        assert!(service.state.now_ms > 0.0);
        assert!(
            service.state.window_state(id).unwrap().controls.opacity < 1.0
                || service
                    .state
                    .window_state(id)
                    .unwrap()
                    .controls
                    .hide_deadline_ms
                    .is_none()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn render_fingerprint_and_deadline_advance_with_controls_fade() {
        let dir = scratch("fingerprint");
        let track = audio(&dir, "a.mp3");
        let mut state = app(&dir);
        state.open_path(Some(&track)).unwrap();
        let id = state.active_window_id().unwrap();
        let mut service = state.service().unwrap();
        let now = service.runtime.now_ms() as f64;
        service.state.now_ms = now;
        service
            .state
            .window_state_mut(id)
            .unwrap()
            .show_controls(now, 60.0);
        assert!(service.state.next_deadline_ms().is_some());
        let first = service.state.render_fingerprint();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut changed = false;
        let mut clock = std::time::Instant::now();
        while clock < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
            let _ = service
                .poll(Some(std::time::Duration::from_millis(1)))
                .unwrap();
            if service.state.render_fingerprint() != first {
                changed = true;
                break;
            }
            clock = std::time::Instant::now();
        }
        assert!(
            changed,
            "controls fade did not change the render fingerprint"
        );
        assert!(service.state.next_deadline_ms().is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn animated_viewer_render_skips_static_still_decode_cache() {
        let dir = scratch("animated-viewer-cache");
        let path = dir.join("loop.gif");
        std::fs::write(&path, crate::animated::tests::two_frame_gif()).unwrap();
        let path_s = path.to_string_lossy().into_owned();
        let mut state = app(&dir);
        state.open_path(Some(&path_s)).unwrap();
        let id = state.active_window_id().unwrap();
        assert!(state.window_state(id).unwrap().animation.is_some());
        assert_eq!(state.window_state(id).unwrap().img_w, 2);
        assert_eq!(state.window_state(id).unwrap().img_h, 1);
        assert!(state.still_cache.get(&path_s).is_none());
        let key = format!("media-{id}");
        let _ = state.render_window(&key, 670, 380, 1.0).unwrap();
        assert!(state.still_cache.get(&path_s).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn animated_frame_advance_changes_fingerprint_and_deadline() {
        let dir = scratch("animated-fp");
        let path = dir.join("loop.gif");
        std::fs::write(&path, crate::animated::tests::two_frame_gif()).unwrap();
        let mut state = app(&dir);
        state.open_path(Some(&path.to_string_lossy())).unwrap();
        let id = state.active_window_id().unwrap();
        let first_frames = state.window_state(id).unwrap().animation_frames();
        assert!(state.next_deadline_ms().is_some());
        let first = state.render_fingerprint();
        let mut service = state.service().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut advanced = false;
        while std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(25));
            let _ = service
                .poll(Some(std::time::Duration::from_millis(1)))
                .unwrap();
            let frames = service.state.window_state(id).unwrap().animation_frames();
            if frames > first_frames && service.state.render_fingerprint() != first {
                advanced = true;
                break;
            }
        }
        assert!(advanced, "animation frames did not advance the fingerprint");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn neighbour_preload_schedules_after_delay_and_follows_ring_steps() {
        let dir = scratch("preload");
        let mut paths = Vec::new();
        for name in ["a.png", "b.png", "c.png"] {
            let path = dir.join(name);
            std::fs::write(&path, png_bytes()).unwrap();
            paths.push(path.to_string_lossy().into_owned());
        }
        let mut state = app(&dir);
        assert!(state.ring_path(&paths[0]));
        let id = state.active_window_id().unwrap();
        state.now_ms = 0.0;
        state.tick(100.0);
        assert!(state.still_cache.get(&paths[1]).is_none());
        state.tick(160.0);
        assert!(state.still_cache.get(&paths[1]).is_some());
        state.step_active_viewer(1);
        assert_eq!(state.window_state(id).unwrap().path, paths[1]);
        state.tick(320.0);
        assert!(state.still_cache.get(&paths[2]).is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn touch_scrub_updates_position_and_cancel_restores_rate() {
        let dir = scratch("touch");
        let track = audio(&dir, "a.mp3");
        let mut state = app(&dir);
        state.open_path(Some(&track)).unwrap();
        let id = state.active_window_id().unwrap();
        let key = format!("media-{id}");
        state.window_state_mut(id).unwrap().duration = Some(60.0);
        state.window_state_mut(id).unwrap().controls.visible = true;
        state.windows[0].pipeline.set_speed(1.5);
        let layout = state.layout_for(id).unwrap();
        let seek = layout.seek.unwrap();
        let touch = |phase: TouchPhase, x: f64, y: f64| WindowEvent::Touch {
            window: tinshell_app::WindowId(1),
            phase,
            id: 1,
            x,
            y,
        };
        let y = seek.y + seek.height / 2.0;
        state.window_event(
            &key,
            &touch(TouchPhase::Down, seek.x + seek.width * 0.25, y),
        );
        assert!(state.window_state(id).unwrap().scrubbing);
        state.window_event(
            &key,
            &touch(
                TouchPhase::Motion,
                seek.x + seek.width * 0.75,
                seek.y - 40.0,
            ),
        );
        assert!(state.windows[0].pipeline.status().speed < 1.5);
        state.window_event(
            &key,
            &touch(
                TouchPhase::Cancel,
                seek.x + seek.width * 0.75,
                seek.y - 40.0,
            ),
        );
        assert!(!state.window_state(id).unwrap().scrubbing);
        assert!((state.windows[0].pipeline.status().speed - 1.5).abs() < 1e-6);
        assert!(!state.window_state(id).unwrap().hover_name);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn refresh_view_marks_the_render_fingerprint_current() {
        let dir = scratch("refresh-view");
        let image = photo(&dir);
        let mut state = app(&dir);
        state.open_path(Some(&image)).unwrap();
        let before = state.render_fingerprint();
        state.refresh_view();
        assert_ne!(state.render_fingerprint(), before);
        let _ = std::fs::remove_dir_all(dir);
    }

    struct DbusFixture {
        child: std::process::Child,
        _dir: ShortTempDir,
        address: String,
    }

    impl Drop for DbusFixture {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    fn start_dbus_fixture(name: &str) -> DbusFixture {
        use std::process::{Command, Stdio};
        let dir = ShortTempDir::new(name);
        let sock = dir.join("bus.sock");
        let address = format!("unix:path={}", sock.display());
        let stderr_path = dir.join("dbus.stderr");
        let stderr = std::fs::File::create(&stderr_path).unwrap();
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
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            use std::io::{BufRead, BufReader};
            let mut line = String::new();
            let _ = BufReader::new(stdout).read_line(&mut line);
            let _ = sender.send(line.trim().to_string());
        });
        let printed = receiver
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap_or_default();
        if !printed.starts_with("unix:path=") {
            let _ = child.kill();
            let _ = child.wait();
            let detail = std::fs::read_to_string(&stderr_path).unwrap_or_default();
            drop(dir);
            panic!(
                "private dbus-daemon did not report an address (stderr: {})",
                detail.trim()
            );
        }
        DbusFixture {
            child,
            _dir: dir,
            address: printed,
        }
    }

    #[derive(Clone)]
    enum FakePortalResponse {
        Selected(String),
        Cancelled,
        Code(u32),
    }

    fn start_fake_portal_response(
        address: String,
        response: FakePortalResponse,
        release: Option<mpsc::Receiver<()>>,
        opens: Option<Arc<std::sync::atomic::AtomicUsize>>,
    ) -> mpsc::Receiver<()> {
        use tinshell_services::dbus::{
            DbusValue, HEADER_DESTINATION, HEADER_MEMBER, HEADER_SENDER, Message, SessionBus,
            TYPE_METHOD_CALL,
        };
        let (ready, ready_rx) = mpsc::channel();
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
                if message.msg_type != TYPE_METHOD_CALL
                    || message.header_string(HEADER_MEMBER) != Some("OpenFile")
                {
                    continue;
                }
                if let Some(opens) = &opens {
                    opens.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                assert_eq!(message.body_signature, "ssa{sv}");
                let sender = message
                    .header_string(HEADER_SENDER)
                    .unwrap_or_default()
                    .to_string();
                let values = message.body_values().unwrap();
                assert_eq!(values.len(), 3);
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
                let serial = bus.allocate_serial();
                let reply = Message::method_return(
                    serial,
                    message.serial,
                    "o",
                    &[DbusValue::ObjectPath(request.clone())],
                )
                .unwrap()
                .set_header(HEADER_DESTINATION, DbusValue::String(sender));
                bus.write_message(&reply).unwrap();
                if let Some(release) = &release {
                    let _ = release.recv_timeout(std::time::Duration::from_secs(5));
                }
                let (code, results) = match &response {
                    FakePortalResponse::Selected(uri) => (
                        0,
                        DbusValue::Dict(vec![(
                            DbusValue::String("uris".to_string()),
                            DbusValue::Variant(
                                "as".to_string(),
                                Box::new(DbusValue::Array(vec![DbusValue::String(uri.clone())])),
                            ),
                        )]),
                    ),
                    FakePortalResponse::Cancelled => (1, DbusValue::Dict(Vec::new())),
                    FakePortalResponse::Code(code) => (*code, DbusValue::Dict(Vec::new())),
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

    fn start_fake_portal_until_close(
        address: String,
        opened: mpsc::Sender<String>,
        closed: mpsc::Sender<String>,
    ) -> mpsc::Receiver<()> {
        use tinshell_services::dbus::{
            DbusValue, HEADER_DESTINATION, HEADER_MEMBER, HEADER_PATH, HEADER_SENDER, Message,
            SessionBus, TYPE_METHOD_CALL,
        };
        let (ready, ready_rx) = mpsc::channel();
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
                if member == "OpenFile" {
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
                    let request_path = tinshell_services::portal::request_path(&sender, &token);
                    let reply = Message::method_return(
                        bus.allocate_serial(),
                        message.serial,
                        "o",
                        &[DbusValue::ObjectPath(request_path.clone())],
                    )
                    .unwrap()
                    .set_header(HEADER_DESTINATION, DbusValue::String(sender));
                    bus.write_message(&reply).unwrap();
                    let _ = opened.send(request_path);
                    continue;
                }
                if member == "Close" {
                    let path = message
                        .header_string(HEADER_PATH)
                        .unwrap_or_default()
                        .to_string();
                    let _ = closed.send(path);
                    break;
                }
            }
        });
        ready_rx
    }

    fn wait_for_picker_load(
        state: &mut MediaApp,
        id: usize,
        done: impl Fn(&MediaWindowState) -> bool,
    ) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !done(state.window_state(id).unwrap()) && std::time::Instant::now() < deadline {
            state.tick(state.now_ms + 20.0);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    fn click_footer(state: &mut MediaApp, id: usize) {
        let key = format!("media-{id}");
        let name = state.layout_for(id).unwrap().name.unwrap();
        let (x, y) = center(name);
        state.window_event(&key, &window_pointer(PointerKind::Press(0x110), x, y));
        state.window_event(&key, &window_pointer(PointerKind::Release(0x110), x, y));
    }

    #[test]
    fn empty_footer_click_opens_portal_and_loads_the_picked_file() {
        let dir = scratch("portal-pick");
        let image = photo(&dir);
        let daemon = start_dbus_fixture("picker");
        let ready = start_fake_portal_response(
            daemon.address.clone(),
            FakePortalResponse::Selected(format!("file://{image}")),
            None,
            None,
        );
        ready
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        let mut state = app(&dir);
        state.set_picker_bus_address(Some(daemon.address.clone()));
        state.open_path(None).unwrap();
        let id = state.active_window_id().unwrap();
        assert!(state.window_state(id).unwrap().empty);
        let key = format!("media-{id}");
        state.window_event(
            &key,
            &WindowEvent::Configure {
                window: tinshell_app::WindowId(1),
                width: 670,
                height: 380,
            },
        );
        assert!(
            state.pickers.is_empty(),
            "configure must not open the chooser"
        );
        click_footer(&mut state, id);
        assert_eq!(state.pickers.len(), 1);
        wait_for_picker_load(&mut state, id, |window| !window.empty && !window.loading);
        assert!(
            !state.window_state(id).unwrap().empty,
            "picked file never loaded"
        );
        assert_eq!(state.window_state(id).unwrap().path, image);
        assert_eq!(
            state.window_state(id).unwrap().mode,
            MediaWindowMode::Viewer
        );
        drop(daemon);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn loaded_footer_click_replaces_the_file_and_ignores_duplicate_clicks() {
        let dir = scratch("portal-replace");
        let first = photo(&dir);
        let second = dir.join("second.png");
        std::fs::write(&second, png_bytes()).unwrap();
        let daemon = start_dbus_fixture("picker-replace");
        let opens = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (release, release_rx) = mpsc::channel();
        let ready = start_fake_portal_response(
            daemon.address.clone(),
            FakePortalResponse::Selected(format!("file://{}", second.display())),
            Some(release_rx),
            Some(Arc::clone(&opens)),
        );
        ready
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        static FOCUSED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        FOCUSED.store(0, std::sync::atomic::Ordering::Relaxed);
        let mut state = app(&dir);
        state.set_picker_bus_address(Some(daemon.address.clone()));
        state.picker_focus = Box::new(|prompt| {
            assert_eq!(prompt.title(), "Open media");
            FOCUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            true
        });
        state.open_path(Some(&first)).unwrap();
        let id = state.active_window_id().unwrap();
        assert_eq!(state.window_state(id).unwrap().path, first);
        click_footer(&mut state, id);
        click_footer(&mut state, id);
        assert_eq!(
            state.pickers.len(),
            1,
            "duplicate clicks must not spawn twice"
        );
        assert_eq!(
            FOCUSED.load(std::sync::atomic::Ordering::Relaxed),
            1,
            "second footer click focuses the open chooser"
        );
        state.window_event(
            &format!("media-{id}"),
            &WindowEvent::Key {
                window: tinshell_app::WindowId(1),
                keycode: 0,
                keysym: Some(u32::from('x')),
                utf8: Some("x".to_string()),
                pressed: true,
                modifiers: tinshell_app::KeyModifiers::default(),
            },
        );
        assert_eq!(state.window_state(id).unwrap().path, first);
        release.send(()).unwrap();
        wait_for_picker_load(&mut state, id, |window| {
            window.path == second && !window.loading
        });
        assert_eq!(state.window_state(id).unwrap().path, second);
        assert_eq!(
            state.window_state(id).unwrap().mode,
            MediaWindowMode::Viewer
        );
        assert_eq!(opens.load(std::sync::atomic::Ordering::Relaxed), 1);
        drop(daemon);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn empty_window_first_frame_is_static_with_no_app_fade_or_delay() {
        let dir = scratch("first-frame-empty");
        let mut state = app(&dir);
        state.new_surface_deferred(None).unwrap();
        let bindings = state.window_bindings();
        assert_eq!(bindings.len(), 1, "window exists before any tick");
        let key = bindings[0].key.clone();
        let id = state.active_window_id().unwrap();
        let window = state.window_state(id).unwrap();
        assert!(window.empty);
        assert!(!window.loading);
        assert!(!window.controls.visible);
        let first = surface_bytes(&state.render_window(&key, 670, 380, 1.0).unwrap());
        let visible = first.chunks_exact(4).filter(|pixel| pixel[3] > 0).count();
        assert!(
            visible > first.len() / 8,
            "first frame paints its card and footer"
        );
        state.tick(16.0);
        let later = surface_bytes(&state.render_window(&key, 670, 380, 1.0).unwrap());
        assert_eq!(
            first, later,
            "empty media first frame must not ramp opacity or delay behind a reveal fade"
        );
        state.tick(100.0);
        let settled = surface_bytes(&state.render_window(&key, 670, 380, 1.0).unwrap());
        assert_eq!(first, settled);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn loading_window_placeholder_presents_on_the_first_frame_without_delay() {
        let dir = scratch("first-frame-loading");
        let image = photo(&dir);
        let mut state = app(&dir);
        state.new_surface_deferred(Some(&image)).unwrap();
        let bindings = state.window_bindings();
        assert_eq!(bindings.len(), 1);
        let key = bindings[0].key.clone();
        let id = state.active_window_id().unwrap();
        assert!(state.window_state(id).unwrap().loading);
        assert!(state.has_pending_loads());
        let first = surface_bytes(&state.render_window(&key, 670, 380, 1.0).unwrap());
        let visible = first.chunks_exact(4).filter(|pixel| pixel[3] > 0).count();
        assert!(
            visible > first.len() / 8,
            "loading placeholder paints on the first frame"
        );
        settle_media_loads(&mut state);
        assert!(!state.window_state(id).unwrap().loading);
        let loaded = surface_bytes(&state.render_window(&key, 670, 380, 1.0).unwrap());
        assert_ne!(first, loaded, "prepared still replaces the placeholder");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn second_media_window_footer_click_focuses_the_existing_chooser() {
        let dir = scratch("portal-focus-second");
        let first = photo(&dir);
        let daemon = start_dbus_fixture("picker-focus-second");
        let (release, release_rx) = mpsc::channel();
        let opens = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let ready = start_fake_portal_response(
            daemon.address.clone(),
            FakePortalResponse::Selected(format!("file://{first}")),
            Some(release_rx),
            Some(Arc::clone(&opens)),
        );
        ready
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        static FOCUSED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        FOCUSED.store(0, std::sync::atomic::Ordering::Relaxed);
        let mut state = app(&dir);
        state.set_picker_bus_address(Some(daemon.address.clone()));
        state.picker_focus = Box::new(|prompt| {
            assert_eq!(prompt.title(), "Open media");
            FOCUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            true
        });
        state.open_path(None).unwrap();
        let first_id = state.active_window_id().unwrap();
        state.new_surface_deferred(None).unwrap();
        let second_id = state.active_window_id().unwrap();
        assert_ne!(first_id, second_id);
        click_footer(&mut state, first_id);
        assert_eq!(state.pickers.len(), 1);
        click_footer(&mut state, second_id);
        assert_eq!(
            state.pickers.len(),
            1,
            "another media footer reuses the open chooser"
        );
        assert_eq!(
            FOCUSED.load(std::sync::atomic::Ordering::Relaxed),
            1,
            "the existing chooser is focused instead of duplicated"
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while opens.load(std::sync::atomic::Ordering::Relaxed) == 0
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(
            opens.load(std::sync::atomic::Ordering::Relaxed),
            1,
            "second trigger sends no duplicate chooser request"
        );
        release.send(()).unwrap();
        wait_for_picker_load(&mut state, first_id, |window| {
            window.path == first && !window.loading
        });
        assert_eq!(state.window_state(first_id).unwrap().path, first);
        assert!(state.window_state(second_id).unwrap().empty);
        drop(daemon);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn closing_media_window_closes_the_portal_chooser_request() {
        let dir = scratch("portal-close-parent");
        let daemon = start_dbus_fixture("picker-close-parent");
        let (opened_tx, opened_rx) = mpsc::channel();
        let (closed_tx, closed_rx) = mpsc::channel();
        let ready = start_fake_portal_until_close(daemon.address.clone(), opened_tx, closed_tx);
        ready
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        let mut state = app(&dir);
        state.set_picker_bus_address(Some(daemon.address.clone()));
        state.open_path(None).unwrap();
        let id = state.active_window_id().unwrap();
        click_footer(&mut state, id);
        let request_path = opened_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("portal chooser request opened");
        assert_eq!(state.pickers.len(), 1);
        state.window_event(
            &format!("media-{id}"),
            &WindowEvent::Close(tinshell_app::WindowId(1)),
        );
        let closed_path = closed_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("closing the media window sends portal Request.Close");
        assert_eq!(closed_path, request_path);
        drop(daemon);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn portal_cancel_and_failure_leave_window_state_unchanged() {
        let dir = scratch("portal-cancel");
        let image = photo(&dir);
        for (index, response) in [FakePortalResponse::Cancelled, FakePortalResponse::Code(2)]
            .into_iter()
            .enumerate()
        {
            let daemon = start_dbus_fixture(&format!("picker-fail-{index}"));
            let ready = start_fake_portal_response(daemon.address.clone(), response, None, None);
            ready
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            let mut state = app(&dir);
            state.set_picker_bus_address(Some(daemon.address.clone()));
            state.open_path(Some(&image)).unwrap();
            let id = state.active_window_id().unwrap();
            click_footer(&mut state, id);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !state.pickers.is_empty() && std::time::Instant::now() < deadline {
                state.tick(state.now_ms + 20.0);
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(state.pickers.is_empty());
            assert_eq!(state.window_state(id).unwrap().path, image);
            assert!(!state.window_state(id).unwrap().loading);
            drop(daemon);
        }
        let mut state = app(&dir);
        state.set_picker_bus_address(Some("unix:path=/tmp/tinshell-no-such-bus".to_string()));
        state.open_path(Some(&image)).unwrap();
        let id = state.active_window_id().unwrap();
        click_footer(&mut state, id);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !state.pickers.is_empty() && std::time::Instant::now() < deadline {
            state.tick(state.now_ms + 20.0);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(state.window_state(id).unwrap().path, image);
        assert!(!state.window_state(id).unwrap().loading);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn non_media_picker_selection_is_refused_without_changing_state() {
        let dir = scratch("portal-nonmedia");
        let image = photo(&dir);
        let note = dir.join("notes.txt");
        std::fs::write(&note, b"not media").unwrap();
        let daemon = start_dbus_fixture("picker-nonmedia");
        let ready = start_fake_portal_response(
            daemon.address.clone(),
            FakePortalResponse::Selected(format!("file://{}", note.display())),
            None,
            None,
        );
        ready
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        let mut state = app(&dir);
        state.set_picker_bus_address(Some(daemon.address.clone()));
        state.open_path(Some(&image)).unwrap();
        let id = state.active_window_id().unwrap();
        click_footer(&mut state, id);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !state.pickers.is_empty() && std::time::Instant::now() < deadline {
            state.tick(state.now_ms + 20.0);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(state.pickers.is_empty());
        assert_eq!(state.window_state(id).unwrap().path, image);
        assert_eq!(
            state.window_state(id).unwrap().mode,
            MediaWindowMode::Viewer
        );
        drop(daemon);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn external_preview_store_change_updates_settings_and_render_fingerprint() {
        let dir = scratch("preview-sync");
        let state = app(&dir);
        let before = state.render_fingerprint();
        let mut external = PreviewStore::for_paths(&state.env.paths);
        external.set_width(340);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while state.preview_settings().width != 340 && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(state.preview_settings().width, 340);
        assert_ne!(state.render_fingerprint(), before);
        let _ = std::fs::remove_dir_all(dir);
    }

    struct RecordingHypr {
        eval: Rc<RefCell<Vec<String>>>,
        dispatches: Rc<RefCell<Vec<String>>>,
    }

    impl tinshell_app::HyprlandBridge for RecordingHypr {
        fn eval(&mut self, code: &str) -> Result<(), String> {
            self.eval.borrow_mut().push(code.to_string());
            Ok(())
        }

        fn clients(&mut self) -> Result<Vec<tinshell_app::HyprClient>, String> {
            Ok(Vec::new())
        }

        fn dispatch(&mut self, lua: &str) -> Result<(), String> {
            self.dispatches.borrow_mut().push(lua.to_string());
            Ok(())
        }
    }

    #[test]
    fn media_window_session_round_trip_restores_paused_at_saved_position() {
        let dir = scratch("restore-roundtrip");
        let a = audio(&dir, "a.mp3");
        let b = audio(&dir, "b.mp3");
        let photo1 = dir.join("one.png");
        let photo2 = dir.join("two.png");
        std::fs::write(&photo1, png_bytes()).unwrap();
        std::fs::write(&photo2, png_bytes()).unwrap();
        let photo1_s = photo1.to_string_lossy().into_owned();
        let photo2_s = photo2.to_string_lossy().into_owned();

        let mut state = app(&dir);
        state.open_path(Some(&a)).unwrap();
        state.append_to_active(&b).unwrap();
        state.pipeline_set_volume(42.0);
        state.active_pipeline_mut().unwrap().toggle_mute();
        state.active_pipeline_mut().unwrap().set_speed(1.5);
        state.active_pipeline_mut().unwrap().seek_seconds(12.5);
        state.pump();
        state.transport_pause();
        state.set_active_zoom(crate::zoom::ZoomAction::Actual);
        let transport_id = state.active_window_id().unwrap();

        state.new_surface(Some(&photo2_s)).unwrap();
        let viewer_id = state.active_window_id().unwrap();
        assert_ne!(transport_id, viewer_id);
        assert!(state.ring_path(&photo2_s));
        assert!(state.handle_key(Key::Right, Modifiers::default()));
        state.set_active_zoom(crate::zoom::ZoomAction::Actual);
        assert_eq!(
            state.window_state(viewer_id).unwrap().path,
            photo1_s,
            "viewer ring stepped to the first still"
        );

        state.tick(250.0);
        assert_eq!(state.state.session().windows.len(), 2);
        state.unmount_lazy();

        let mut restored = app(&dir);
        assert!(restored.restore_signal());
        restored.mount_lazy().unwrap();
        assert_eq!(restored.window_ids(), vec![transport_id, viewer_id]);
        assert!(
            restored.has_pending_loads(),
            "restore workers are deferred until the host ticks"
        );
        assert!(restored.window_state(transport_id).unwrap().loading);
        assert!(restored.window_state(viewer_id).unwrap().loading);
        let bindings = restored.window_bindings();
        assert_eq!(
            bindings
                .iter()
                .map(|binding| binding.key.as_str())
                .collect::<Vec<_>>(),
            vec!["media-1", "media-2"]
        );
        assert_eq!(
            restored.window_state(transport_id).unwrap().spec.title(),
            "media"
        );
        assert_eq!(
            restored.window_state(viewer_id).unwrap().spec.title(),
            "media-2"
        );

        let transport = restored.window_state(transport_id).unwrap();
        assert_eq!(transport.mode, MediaWindowMode::Transport);
        assert_eq!(transport.path, b);
        assert_eq!(transport.zoom, crate::zoom::Zoom::Scaled(1.0));
        assert!((transport.time_pos.unwrap() - 12.5).abs() < 1e-6);
        let window = restored
            .windows
            .iter()
            .find(|window| window.id == transport_id)
            .unwrap();
        let status = window.pipeline.status();
        assert!(!window.pipeline.is_playing());
        assert!(status.pause);
        assert!((status.time_pos.unwrap() - 12.5).abs() < 1e-6);
        assert!((status.volume - 42.0).abs() < 1e-6);
        assert!(status.mute);
        assert!((status.speed - 1.5).abs() < 1e-6);
        assert_eq!(window.pipeline.playlist_position(), 1);
        let playlist = window.pipeline.playlist();
        assert_eq!(
            playlist
                .iter()
                .map(|entry| entry.filename.as_str())
                .collect::<Vec<_>>(),
            vec![a.as_str(), b.as_str()]
        );
        assert!(playlist[1].current);
        settle_media_loads(&mut restored);
        assert!(!restored.window_state(transport_id).unwrap().loading);
        assert!(!restored.window_state(viewer_id).unwrap().loading);
        let status = restored
            .windows
            .iter()
            .find(|window| window.id == transport_id)
            .unwrap()
            .pipeline
            .status();
        assert!((status.time_pos.unwrap() - 12.5).abs() < 1e-6);
        assert!(status.pause);

        let viewer = restored.window_state(viewer_id).unwrap();
        assert_eq!(viewer.mode, MediaWindowMode::Viewer);
        assert_eq!(viewer.path, photo1_s);
        assert_eq!(viewer.ring.len(), 2);
        assert_eq!(viewer.ring_index, 0);
        assert_eq!(viewer.ring_path.as_deref(), Some(photo2_s.as_str()));
        assert_eq!(viewer.zoom, crate::zoom::Zoom::Scaled(1.0));

        restored.tick(1000.0);
        restored.tick(2000.0);
        let window = restored
            .windows
            .iter()
            .find(|window| window.id == transport_id)
            .unwrap();
        assert!(!window.pipeline.is_playing(), "restore never auto-plays");
        assert!(window.pipeline.status().pause);
        assert!((window.pipeline.status().time_pos.unwrap() - 12.5).abs() < 1e-6);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn animated_viewer_restores_its_saved_frame_index() {
        let dir = scratch("restore-animation");
        let path = dir.join("loop.gif");
        std::fs::write(&path, crate::animated::tests::two_frame_gif()).unwrap();
        let path_s = path.to_string_lossy().into_owned();
        let mut state = app(&dir);
        state.open_path(Some(&path_s)).unwrap();
        let id = state.active_window_id().unwrap();
        assert!(
            state
                .window_state_mut(id)
                .unwrap()
                .animation
                .as_mut()
                .unwrap()
                .seek_index(1)
        );
        state.unmount_lazy();

        let mut restored = app(&dir);
        restored.mount_lazy().unwrap();
        assert!(
            restored.window_state(id).unwrap().loading,
            "GIF frames decode off the host loop"
        );
        assert!(restored.window_state(id).unwrap().animation.is_none());
        settle_media_loads(&mut restored);
        let animation = restored
            .window_state(id)
            .unwrap()
            .animation
            .as_ref()
            .unwrap();
        assert_eq!(animation.current_index(), 1);
        assert_eq!(restored.window_state(id).unwrap().path, path_s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn restore_is_non_blocking_and_first_media_new_does_not_wait_on_restore_work() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = scratch("restore-nonblocking");
        let a = audio(&dir, "a.mp3");
        let b = audio(&dir, "b.mp3");
        let c = audio(&dir, "c.mp3");
        let photo = photo(&dir);
        let mut seed = app(&dir);
        seed.open_path(Some(&a)).unwrap();
        seed.append_to_active(&b).unwrap();
        seed.pipeline_set_volume(42.0);
        seed.active_pipeline_mut().unwrap().toggle_mute();
        seed.active_pipeline_mut().unwrap().set_speed(1.5);
        seed.active_pipeline_mut().unwrap().seek_seconds(12.5);
        seed.pump();
        seed.transport_pause();
        let transport_id = seed.active_window_id().unwrap();
        seed.new_surface(Some(&photo)).unwrap();
        let viewer_id = seed.active_window_id().unwrap();
        seed.tick(250.0);
        seed.unmount_lazy();

        let created = Arc::new(AtomicUsize::new(0));
        let factory_created = Arc::clone(&created);
        let mut restored = MediaApp::mount_with_factory(
            env(&dir),
            &[],
            Box::new(move || {
                factory_created.fetch_add(1, Ordering::SeqCst);
                Box::new(SimulatedBackend::new(Some(60_000_000_000)))
            }),
        )
        .unwrap();
        restored.set_hyprland(Box::new(NoopHyprland));
        restored.mount_lazy().unwrap();
        assert_eq!(restored.window_count(), 2);
        assert!(restored.has_pending_loads());
        assert_eq!(
            created.load(Ordering::SeqCst),
            0,
            "restore must not initialize playback backends on the host loop"
        );
        assert!(restored.window_state(transport_id).unwrap().loading);
        assert!(restored.window_state(viewer_id).unwrap().loading);
        let transport = restored.window(transport_id).unwrap();
        let status = transport.pipeline.status();
        assert!(!transport.pipeline.is_playing());
        assert!(status.pause);
        assert!((status.time_pos.unwrap() - 12.5).abs() < 1e-6);
        assert!((status.volume - 42.0).abs() < 1e-6);
        assert!(status.mute);
        assert!((status.speed - 1.5).abs() < 1e-6);
        assert_eq!(transport.pipeline.playlist_position(), 1);
        assert_eq!(transport.pipeline.playlist().len(), 2);

        restored.new_surface_deferred(Some(&c)).unwrap();
        assert_eq!(
            restored.window_count(),
            3,
            "first media new opens without waiting for restore work"
        );
        let new_id = restored.window_ids()[2];
        assert_ne!(new_id, transport_id);
        assert_ne!(new_id, viewer_id);
        assert!(restored.window_state(new_id).unwrap().loading);
        assert_eq!(
            created.load(Ordering::SeqCst),
            0,
            "new stays deferred until a host tick applies prepared work"
        );

        settle_media_loads(&mut restored);
        assert_eq!(created.load(Ordering::SeqCst), 2);
        let transport = restored.window(transport_id).unwrap();
        assert!(!transport.pipeline.is_playing());
        assert!(transport.pipeline.status().pause);
        assert!((transport.pipeline.status().time_pos.unwrap() - 12.5).abs() < 1e-6);
        assert!(restored.window_state(viewer_id).unwrap().img_w > 0);
        assert_eq!(restored.window_state(new_id).unwrap().path, c);
        assert_eq!(
            restored.window_state(new_id).unwrap().mode,
            MediaWindowMode::Transport
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn user_close_removes_records_while_unmount_preserves_them() {
        let dir = scratch("close-modes");
        let a = audio(&dir, "a.mp3");
        let b = audio(&dir, "b.mp3");
        let c = audio(&dir, "c.mp3");
        let mut state = app(&dir);
        state.open_path(Some(&a)).unwrap();
        state.new_surface(Some(&b)).unwrap();
        state.new_surface(Some(&c)).unwrap();
        assert_eq!(state.window_ids(), vec![1, 2, 3]);

        state.window_event("media-2", &WindowEvent::Close(tinshell_app::WindowId(1)));
        assert_eq!(state.window_ids(), vec![1, 3]);
        assert_eq!(state.state.session().windows.len(), 2);
        assert!(state.close_active());
        assert_eq!(state.window_ids(), vec![1]);
        assert_eq!(state.state.session().windows.len(), 1);

        state.unmount_lazy();
        assert_eq!(state.state.session().windows.len(), 1);
        let mut restored = app(&dir);
        restored.mount_lazy().unwrap();
        assert_eq!(restored.window_ids(), vec![1]);
        assert_eq!(restored.window_bindings()[0].key, "media-1");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn user_close_records_media_payload_geometry_and_unmount_keeps_stack() {
        let dir = scratch("closed-record");
        let a = audio(&dir, "a.mp3");
        let b = audio(&dir, "b.mp3");
        let mut state = app(&dir);
        state.open_path(Some(&a)).unwrap();
        state.append_to_active(&b).unwrap();
        state.pipeline_set_volume(42.0);
        state.active_pipeline_mut().unwrap().toggle_mute();
        state.active_pipeline_mut().unwrap().set_speed(1.5);
        state.active_pipeline_mut().unwrap().seek_seconds(12.5);
        state.pump();
        state.transport_pause();
        let id = state.active_window_id().unwrap();
        let mut geometry = WindowGeometry::new(120.0, 80.0, 670.0, 380.0);
        geometry.workspace_id = Some(4.0);
        geometry.workspace_name = Some("4".into());
        geometry.output_name = Some("eDP-1".into());
        state
            .placement
            .set_geometry(format!("media-{id}"), geometry);
        state.close_active();

        assert_eq!(state.window_count(), 0);
        assert!(state.state.session().windows.is_empty());
        let stack = state.state.closed();
        assert_eq!(stack.len(), 1);
        assert_eq!(stack[0].geometry.workspace_id, Some(4.0));
        assert_eq!(stack[0].geometry.workspace_name.as_deref(), Some("4"));
        assert_eq!(stack[0].geometry.output_name.as_deref(), Some("eDP-1"));
        assert_eq!(stack[0].payload.path, b);
        assert_eq!(stack[0].payload.playlist, vec![a, b]);
        assert_eq!(stack[0].payload.playlist_pos, 1);
        assert!((stack[0].payload.time_pos.unwrap() - 12.5).abs() < 1e-6);
        assert!((stack[0].payload.volume - 42.0).abs() < 1e-6);
        assert!(stack[0].payload.muted);
        assert!((stack[0].payload.speed - 1.5).abs() < 1e-6);
        assert!(stack[0].payload.paused);

        state.unmount_lazy();
        assert_eq!(state.state.closed().len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reopen_last_closed_restores_payload_placement_and_focuses_workspace() {
        use tinshell_app::session::{PlacementOutput, PlacementWorkspace};
        let dir = scratch("closed-reopen");
        let a = audio(&dir, "a.mp3");
        let b = audio(&dir, "b.mp3");
        let mut state = app(&dir);
        state.open_path(Some(&a)).unwrap();
        state.append_to_active(&b).unwrap();
        state.pipeline_set_volume(35.0);
        state.active_pipeline_mut().unwrap().seek_seconds(8.0);
        state.pump();
        state.transport_pause();
        let id = state.active_window_id().unwrap();
        let mut geometry = WindowGeometry::new(200.0, 100.0, 670.0, 380.0);
        geometry.workspace_id = Some(4.0);
        geometry.workspace_name = Some("4".into());
        geometry.output_name = Some("eDP-1".into());
        state
            .placement
            .set_geometry(format!("media-{id}"), geometry);
        state.set_placement_context(PlacementContext {
            outputs: vec![PlacementOutput {
                name: Some("eDP-1".into()),
                description: Some("builtin".into()),
                x: 0.0,
                y: 0.0,
                w: 1000.0,
                h: 800.0,
                primary: true,
            }],
            workspaces: vec![
                PlacementWorkspace {
                    id: 1.0,
                    name: Some("1".into()),
                },
                PlacementWorkspace {
                    id: 4.0,
                    name: Some("4".into()),
                },
            ],
            current_workspace: Some(1.0),
        });
        let eval = Rc::new(RefCell::new(Vec::new()));
        let dispatches = Rc::new(RefCell::new(Vec::new()));
        state.set_hyprland(Box::new(RecordingHypr {
            eval: Rc::clone(&eval),
            dispatches: Rc::clone(&dispatches),
        }));
        state.close_active();

        assert!(state.reopen_last_closed(500));
        assert!(state.state.closed().is_empty());
        assert_eq!(state.window_count(), 1);
        let reopened = state.active_window_id().unwrap();
        assert_ne!(reopened, id);
        assert_eq!(state.last_focused, Some(reopened));
        let window = state.window_state(reopened).unwrap();
        assert_eq!(window.path, b);
        assert_eq!(window.mode, MediaWindowMode::Transport);
        assert_eq!(window.spec.title(), "media");
        assert!((window.time_pos.unwrap() - 8.0).abs() < 1e-6);
        assert_eq!(state.active_status().unwrap().title, "b");
        assert!((state.active_status().unwrap().volume - 35.0).abs() < 1e-6);
        assert!((state.active_status().unwrap().time_pos.unwrap() - 8.0).abs() < 1e-6);
        let pipeline = &state.window(reopened).unwrap().pipeline;
        assert!(!pipeline.is_playing());
        assert_eq!(pipeline.playlist().len(), 2);
        assert_eq!(pipeline.playlist()[0].filename, a);
        assert_eq!(pipeline.playlist()[1].filename, b);
        assert!(pipeline.playlist()[1].current);
        assert_eq!(eval.borrow().len(), 1);
        assert!(eval.borrow()[0].contains("workspace = \"4 silent\""));
        assert!(eval.borrow()[0].contains("move = { 200, 100 }"));
        assert!(eval.borrow()[0].contains("size = { 670, 380 }"));
        assert_eq!(
            *dispatches.borrow(),
            vec!["hl.dsp.focus({ workspace = 4 })"]
        );
        let placed = state.placement.geometry("media-2").unwrap();
        assert_eq!(placed.workspace_id, Some(4.0));
        assert_eq!(placed.x, 200.0);
        assert_eq!(placed.y, 100.0);
        settle_media_loads(&mut state);
        let status = state.active_status().unwrap();
        assert!(status.pause);
        assert!((status.time_pos.unwrap() - 8.0).abs() < 1e-6);
        assert!(!state.window(reopened).unwrap().pipeline.is_playing());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reopen_last_restores_playing_window_paused_at_live_saved_position() {
        let dir = scratch("closed-playing");
        let a = audio(&dir, "a.mp3");
        let b = audio(&dir, "b.mp3");
        let mut state = app(&dir);
        state.open_path(Some(&a)).unwrap();
        state.append_to_active(&b).unwrap();
        state.pipeline_set_volume(44.0);
        state.active_pipeline_mut().unwrap().toggle_mute();
        state.active_pipeline_mut().unwrap().set_speed(1.25);
        state.active_pipeline_mut().unwrap().seek_seconds(33.5);
        assert!(
            state
                .window(state.active_window_id().unwrap())
                .unwrap()
                .pipeline
                .is_playing()
        );
        state.set_active_zoom(crate::zoom::ZoomAction::Actual);
        let id = state.active_window_id().unwrap();
        let key = format!("media-{id}");
        state.window_event(&key, &WindowEvent::Close(tinshell_app::WindowId(1)));
        assert_eq!(state.window_count(), 0);
        let stack = state.state.closed();
        assert_eq!(stack.len(), 1);
        let payload = &stack[0].payload;
        assert_eq!(payload.mode, MediaWindowMode::Transport);
        assert_eq!(payload.path, b);
        assert_eq!(payload.playlist, vec![a.clone(), b.clone()]);
        assert_eq!(payload.playlist_pos, 1);
        assert!((payload.time_pos.unwrap() - 33.5).abs() < 1e-6);
        assert!(!payload.paused, "closed window was playing");
        assert!((payload.volume - 44.0).abs() < 1e-6);
        assert!(payload.muted);
        assert!((payload.speed - 1.25).abs() < 1e-6);
        assert_eq!(payload.zoom, MediaZoomPayload::Scaled { scale: 1.0 });

        assert!(state.reopen_last_closed(750));
        let reopened = state.active_window_id().unwrap();
        assert!(state.window_state(reopened).unwrap().loading);
        settle_media_loads(&mut state);
        let window_state = state.window_state(reopened).unwrap();
        assert!(!window_state.loading);
        assert_eq!(window_state.mode, MediaWindowMode::Transport);
        assert_eq!(window_state.path, b);
        assert_eq!(window_state.zoom, crate::zoom::Zoom::Scaled(1.0));
        assert!((window_state.time_pos.unwrap() - 33.5).abs() < 1e-6);
        let window = state.window(reopened).unwrap();
        let status = window.pipeline.status();
        assert!(!window.pipeline.is_playing(), "reopen must not autoplay");
        assert!(status.pause);
        assert!((status.time_pos.unwrap() - 33.5).abs() < 1e-6);
        assert!((status.volume - 44.0).abs() < 1e-6);
        assert!(status.mute);
        assert!((status.speed - 1.25).abs() < 1e-6);
        assert_eq!(window.pipeline.playlist_position(), 1);
        let playlist = window.pipeline.playlist();
        assert_eq!(
            playlist
                .iter()
                .map(|entry| entry.filename.as_str())
                .collect::<Vec<_>>(),
            vec![a.as_str(), b.as_str()]
        );
        assert!(playlist[1].current);

        state.tick(1500.0);
        let status = state.active_status().unwrap();
        assert!(status.pause);
        assert!((status.time_pos.unwrap() - 33.5).abs() < 1e-6);
        assert!(!state.window(reopened).unwrap().pipeline.is_playing());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn playing_position_refreshes_in_session_snapshot() {
        let dir = scratch("playing-session-position");
        let a = audio(&dir, "a.mp3");
        let mut state = app(&dir);
        state.open_path(Some(&a)).unwrap();
        state.active_pipeline_mut().unwrap().seek_seconds(27.25);
        state.poll_positions();
        state.write_state_now();
        let session = state.state.session();
        let payload = MediaWindowPayload::from_value(&session.windows[0].state).unwrap();
        assert!((payload.time_pos.unwrap() - 27.25).abs() < 1e-6);
        assert!(!payload.paused);
        assert_eq!(payload.playlist, vec![a]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reopen_clamps_missing_output_and_keeps_missing_named_workspace() {
        use tinshell_app::session::{PlacementOutput, PlacementWorkspace};
        let dir = scratch("closed-clamp");
        let image = photo(&dir);
        let mut state = app(&dir);
        state.open_path(Some(&image)).unwrap();
        let id = state.active_window_id().unwrap();
        state
            .window_state_mut(id)
            .unwrap()
            .configure(300.0, 200.0, 1.0);
        let mut geometry = WindowGeometry::new(3000.0, 100.0, 300.0, 200.0);
        geometry.workspace_id = Some(9.0);
        geometry.workspace_name = Some("gone".into());
        geometry.output_name = Some("HDMI-A-9".into());
        state
            .placement
            .set_geometry(format!("media-{id}"), geometry);
        state.set_placement_context(PlacementContext {
            outputs: vec![PlacementOutput {
                name: Some("eDP-1".into()),
                description: Some("builtin".into()),
                x: 0.0,
                y: 0.0,
                w: 1000.0,
                h: 800.0,
                primary: true,
            }],
            workspaces: vec![PlacementWorkspace {
                id: 1.0,
                name: Some("1".into()),
            }],
            current_workspace: Some(1.0),
        });
        let eval = Rc::new(RefCell::new(Vec::new()));
        let dispatches = Rc::new(RefCell::new(Vec::new()));
        state.set_hyprland(Box::new(RecordingHypr {
            eval: Rc::clone(&eval),
            dispatches: Rc::clone(&dispatches),
        }));
        state.close_active();

        assert!(state.reopen_last_closed(0));
        let rule = &eval.borrow()[0];
        assert!(
            rule.contains("workspace = \"9 silent\", move = { 700, 100 }, size = { 300, 200 }"),
            "rule: {rule}"
        );
        assert!(!rule.contains("workspace = \"1 silent\""));
        assert_eq!(
            *dispatches.borrow(),
            vec!["hl.dsp.focus({ workspace = 9 })"]
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reopen_skips_missing_closed_windows_and_falls_back_to_blank_window() {
        let dir = scratch("closed-missing");
        let a = audio(&dir, "a.mp3");
        let b = audio(&dir, "b.mp3");
        let mut state = app(&dir);
        state.open_path(Some(&a)).unwrap();
        state.close_active();
        state.new_surface(Some(&b)).unwrap();
        state.close_active();
        assert_eq!(state.state.closed().len(), 2);
        std::fs::remove_file(&b).unwrap();

        assert!(state.reopen_last_closed(0));
        assert_eq!(state.window_count(), 1);
        let id = state.active_window_id().unwrap();
        assert_eq!(state.window_state(id).unwrap().path, a);
        assert!(state.state.closed().is_empty());

        assert!(state.close_active());
        std::fs::remove_file(&a).unwrap();
        assert!(!state.reopen_last_closed(0));
        assert_eq!(state.window_count(), 0);
        assert!(state.state.closed().is_empty());
        state.reopen_or_open_window(0).unwrap();
        assert_eq!(state.window_count(), 1);
        let id = state.active_window_id().unwrap();
        assert!(state.window_state(id).unwrap().empty);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn missing_paths_prune_records_and_playlist_entries() {
        let dir = scratch("missing-path");
        let a = audio(&dir, "a.mp3");
        let b = audio(&dir, "b.mp3");
        let image = photo(&dir);
        let mut state = app(&dir);
        state.open_path(Some(&a)).unwrap();
        state.append_to_active(&b).unwrap();
        state.new_surface(Some(&image)).unwrap();
        state.unmount_lazy();

        std::fs::remove_file(&a).unwrap();
        std::fs::remove_file(&image).unwrap();
        let mut restored = app(&dir);
        assert!(restored.restore_signal());
        restored.mount_lazy().unwrap();
        assert_eq!(restored.window_count(), 1);
        let id = restored.window_ids()[0];
        let window = restored.window_state(id).unwrap();
        assert_eq!(window.mode, MediaWindowMode::Transport);
        assert_eq!(window.path, b);
        let playlist = restored.windows[0].pipeline.playlist();
        assert_eq!(playlist.len(), 1);
        assert_eq!(playlist[0].filename, b);
        assert!(playlist[0].current);
        assert_eq!(restored.windows[0].pipeline.playlist_position(), 0);
        assert!(restored.windows[0].pipeline.status().pause);
        assert_eq!(restored.state.session().windows.len(), 1);

        std::fs::remove_file(&b).unwrap();
        let mut empty = app(&dir);
        assert!(!empty.restore_signal());
        empty.mount_lazy().unwrap();
        assert_eq!(empty.window_count(), 0);
        assert!(empty.state.session().windows.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn restore_clamps_missing_output_and_workspace_to_fallbacks() {
        use tinshell_app::session::{PlacementOutput, PlacementWorkspace};
        let dir = scratch("restore-clamp");
        let image = photo(&dir);
        let payload = MediaWindowPayload {
            mode: MediaWindowMode::Viewer,
            path: image,
            ring_path: None,
            ring_index: -1,
            playlist: Vec::new(),
            playlist_pos: -1,
            volume: 100.0,
            muted: false,
            speed: 1.0,
            zoom: MediaZoomPayload::Fit,
            animation_frame: None,
            time_pos: None,
            paused: true,
            width: 300.0,
            height: 200.0,
        };
        let mut geometry = WindowGeometry::new(3000.0, 100.0, 300.0, 200.0);
        geometry.workspace_id = Some(9.0);
        geometry.output_name = Some("HDMI-A-9".into());
        let mut session = WindowSession::default();
        session
            .windows
            .push(WindowRecord::new("media-1", "media", geometry).with_state(payload.to_value()));
        let mut seed = app(&dir);
        assert!(seed.state.set_session(&session));
        drop(seed);

        let eval = Rc::new(RefCell::new(Vec::new()));
        let dispatches = Rc::new(RefCell::new(Vec::new()));
        let mut restored = app(&dir);
        restored.set_hyprland(Box::new(RecordingHypr {
            eval: Rc::clone(&eval),
            dispatches: Rc::clone(&dispatches),
        }));
        restored.set_placement_context(PlacementContext {
            outputs: vec![PlacementOutput {
                name: Some("eDP-1".into()),
                description: Some("builtin".into()),
                x: 0.0,
                y: 0.0,
                w: 1000.0,
                h: 800.0,
                primary: true,
            }],
            workspaces: vec![
                PlacementWorkspace {
                    id: 1.0,
                    name: Some("one".into()),
                },
                PlacementWorkspace {
                    id: 2.0,
                    name: Some("two".into()),
                },
            ],
            current_workspace: Some(2.0),
        });
        restored.mount_lazy().unwrap();
        assert_eq!(restored.window_count(), 1);
        let rules = eval.borrow();
        assert!(
            rules.iter().any(|rule| {
                rule.contains("workspace = \"2 silent\"")
                    && rule.contains("move = { 700, 100 }")
                    && rule.contains("size = { 300, 200 }")
            }),
            "expected clamped placement rule, got {rules:?}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn restore_keeps_stable_unique_keys_and_titles() {
        let dir = scratch("restore-titles");
        let a = audio(&dir, "a.mp3");
        let b = audio(&dir, "b.mp3");
        let image = photo(&dir);
        let mut state = app(&dir);
        state.open_path(Some(&a)).unwrap();
        state.new_surface(Some(&b)).unwrap();
        assert_eq!(state.window_ids(), vec![1, 2]);
        state.focus_window(1);
        assert!(state.close_active());
        assert_eq!(state.window_ids(), vec![2]);
        state.unmount_lazy();

        let mut restored = app(&dir);
        restored.mount_lazy().unwrap();
        assert_eq!(restored.window_ids(), vec![2]);
        assert_eq!(restored.window_bindings()[0].key, "media-2");
        assert_eq!(restored.window_state(2).unwrap().spec.title(), "media-2");

        restored.new_surface(Some(&image)).unwrap();
        let ids = restored.window_ids();
        assert_eq!(ids.len(), 2);
        let keys: BTreeSet<String> = restored
            .window_bindings()
            .into_iter()
            .map(|binding| binding.key)
            .collect();
        let titles: BTreeSet<String> = ids
            .iter()
            .map(|id| restored.window_state(*id).unwrap().spec.title())
            .collect();
        assert_eq!(keys.len(), 2);
        assert_eq!(titles.len(), 2);
        assert!(keys.contains("media-2"));
        assert!(keys.contains("media-3"));
        assert!(titles.contains("media-2"));
        assert!(titles.contains("media"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pointer_cursor_reports_grab_over_empty_and_loaded_footers() {
        let dir = scratch("footer-cursor");
        let image = photo(&dir);
        let mut state = app(&dir);
        state.open_path(None).unwrap();
        let empty_id = state.active_window_id().unwrap();
        let empty_key = format!("media-{empty_id}");
        let footer = state.layout_for(empty_id).unwrap().name.unwrap();
        assert_eq!(
            state.pointer_cursor(
                &empty_key,
                footer.x + footer.width / 2.0,
                footer.y + footer.height / 2.0
            ),
            tinshell_ui::CursorRole::Grab
        );
        state.open_path(Some(&image)).unwrap();
        let id = state.active_window_id().unwrap();
        let key = format!("media-{id}");
        let name = state.layout_for(id).unwrap().name.unwrap();
        assert_eq!(
            state.pointer_cursor(&key, name.x + 4.0, name.y + name.height / 2.0),
            tinshell_ui::CursorRole::Grab
        );
        assert_eq!(
            state.pointer_cursor(&key, 1.0, 1.0),
            tinshell_ui::CursorRole::Default
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dropping_media_replaces_the_target_window_file_and_playlist() {
        let dir = scratch("drop-replace");
        let a = audio(&dir, "a.mp3");
        let b = audio(&dir, "b.mp3");
        let image = photo(&dir);
        let mut state = app(&dir);
        state.open_path(Some(&a)).unwrap();
        let transport_id = state.active_window_id().unwrap();
        let transport_key = format!("media-{transport_id}");
        state.new_surface(Some(&image)).unwrap();
        let viewer_id = state.active_window_id().unwrap();
        assert_ne!(transport_id, viewer_id);

        state.window_event(&transport_key, &window_drop(vec![b.clone()]));
        settle_media_loads(&mut state);

        assert_eq!(state.window_count(), 2);
        let replaced = state.window_state(transport_id).unwrap();
        assert_eq!(replaced.path, b);
        assert_eq!(replaced.mode, MediaWindowMode::Transport);
        assert_eq!(state.window_state(viewer_id).unwrap().path, image);
        let playlist = state.window(transport_id).unwrap().pipeline.playlist();
        assert_eq!(playlist.len(), 1);
        assert_eq!(playlist[0].filename, b);
        assert!(playlist[0].current);
        assert_eq!(state.active_status().unwrap().title, "b");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dropping_a_still_clears_the_replaced_transport_playlist() {
        let dir = scratch("drop-still");
        let track = audio(&dir, "a.mp3");
        let image = photo(&dir);
        let mut state = app(&dir);
        state.open_path(Some(&track)).unwrap();
        let id = state.active_window_id().unwrap();
        let key = format!("media-{id}");
        state.window_event(&key, &window_drop(vec![image.clone()]));
        settle_media_loads(&mut state);

        let replaced = state.window_state(id).unwrap();
        assert_eq!(replaced.path, image);
        assert_eq!(replaced.mode, MediaWindowMode::Viewer);
        let window = state.window(id).unwrap();
        assert!(window.pipeline.playlist().is_empty());
        assert_eq!(window.pipeline.title(), "");
        assert_eq!(state.window_count(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn non_media_drops_are_refused_without_changing_state() {
        let dir = scratch("drop-refuse");
        let track = audio(&dir, "a.mp3");
        let notes = dir.join("notes.txt");
        std::fs::write(&notes, b"plain text").unwrap();
        let notes = notes.to_string_lossy().into_owned();
        let missing = dir.join("missing.png").to_string_lossy().into_owned();
        let mut state = app(&dir);
        state.open_path(Some(&track)).unwrap();
        let id = state.active_window_id().unwrap();
        let key = format!("media-{id}");
        let before = state.window_state(id).unwrap().path.clone();

        state.window_event(&key, &window_drop(vec![notes.clone()]));
        state.window_event(&key, &window_drop(vec![missing]));
        state.window_event(&key, &window_drop(vec![dir.to_string_lossy().into_owned()]));
        state.window_event(&key, &window_drop(Vec::new()));

        assert_eq!(state.window_state(id).unwrap().path, before);
        assert_eq!(state.window_count(), 1);
        assert_eq!(state.active_status().unwrap().title, "a");
        assert!(!state.drop_paths(None, &[notes]));
        assert_eq!(state.window_count(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dropping_media_with_no_open_window_opens_one() {
        let dir = scratch("drop-open");
        let track = audio(&dir, "dropped.mp3");
        let mut state = app(&dir);
        assert_eq!(state.window_count(), 0);

        state.window_event("media-1", &window_drop(vec![track.clone()]));
        settle_media_loads(&mut state);

        assert_eq!(state.window_count(), 1);
        let id = state.active_window_id().unwrap();
        assert_eq!(state.window_state(id).unwrap().path, track);
        assert_eq!(
            state.window_state(id).unwrap().mode,
            MediaWindowMode::Transport
        );
        assert_eq!(state.active_status().unwrap().title, "dropped");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dragging_out_offers_current_file_uri_and_skips_stream_urls() {
        let dir = scratch("drag-source");
        let image = photo(&dir);
        let mut state = app(&dir);
        state.open_path(Some(&image)).unwrap();
        let id = state.active_window_id().unwrap();
        let key = format!("media-{id}");
        let x = 10.0;
        let y = 10.0;
        state.window_event(
            &key,
            &window_pointer_serial(PointerKind::Press(0x110), x, y, 42),
        );
        state.window_event(
            &key,
            &window_pointer_serial(PointerKind::Motion, x + 16.0, y + 16.0, 42),
        );
        let request = state.take_drag_start().expect("local media starts drag");
        assert_eq!(request.serial, 42);
        assert_eq!(request.paths, vec![image.clone()]);
        assert_eq!((request.icon.width(), request.icon.height()), (42, 42));
        assert_eq!(
            tinshell_app::clipboard::uri_list_payload(&request.paths),
            format!("{}\r\n", tinshell_app::clipboard::file_uri(&image))
        );
        state.window_event(
            &key,
            &WindowEvent::DragSourceFinished {
                window: tinshell_app::WindowId(1),
                action: tinshell_app::DragAction::Copy,
                dropped: true,
            },
        );

        let url = "https://example.com/clip.mp4".to_string();
        state.open_path(Some(&url)).unwrap();
        assert_eq!(state.window_state(id).unwrap().path, url);
        state.window_event(
            &key,
            &window_pointer_serial(PointerKind::Press(0x110), x, y, 43),
        );
        state.window_event(
            &key,
            &window_pointer_serial(PointerKind::Motion, x + 16.0, y + 16.0, 43),
        );
        assert!(state.take_drag_start().is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn deferred_transport_load_shows_placeholder_blocks_interaction_and_becomes_ready() {
        let dir = scratch("deferred-transport");
        let a = audio(&dir, "a.mp3");
        let b = audio(&dir, "b.mp3");
        let mut state = app(&dir);
        state.new_surface_deferred(Some(&a)).unwrap();
        let id = state.active_window_id().unwrap();
        let key = format!("media-{id}");
        assert!(state.window_state(id).unwrap().loading);
        assert!(state.window_state(id).unwrap().empty);
        let layout = state.layout_for(id).unwrap();
        assert_eq!(layout.footer, None);
        assert!(media_hit_map(&layout).regions().is_empty());
        let surface = state.render_window(&key, 670, 380, 1.0).unwrap();
        assert_eq!((surface.width(), surface.height()), (670, 380));

        state.window_event(
            &key,
            &window_pointer(PointerKind::Press(0x110), 100.0, 100.0),
        );
        state.window_event(&key, &window_pointer(PointerKind::Motion, 120.0, 120.0));
        state.window_event(&key, &window_drop(vec![b.clone()]));
        assert!(!state.handle_key(Key::Character(' '), Modifiers::default()));
        assert!(!state.handle_scroll(10.0, false));
        assert!(!state.set_active_zoom(crate::zoom::ZoomAction::In));
        assert_eq!(
            state.pointer_cursor(&key, 100.0, 100.0),
            tinshell_ui::CursorRole::Default
        );
        state.apply_mpris_command(MprisCommand::Play);
        assert!(state.window_state(id).unwrap().loading);
        assert!(state.window_state(id).unwrap().path.is_empty());
        assert!(!state.window_state(id).unwrap().controls.visible);

        settle_media_loads(&mut state);
        let state_now = state.window_state(id).unwrap();
        assert!(!state_now.loading);
        assert_eq!(state_now.path, a);
        assert_eq!(state_now.mode, MediaWindowMode::Transport);
        assert_eq!(state.active_status().unwrap().title, "a");
        let before = state.active_status().unwrap().pause;
        assert!(state.handle_key(Key::Character(' '), Modifiers::default()));
        assert_ne!(state.active_status().unwrap().pause, before);

        state.window_event(&key, &window_drop(vec![b.clone()]));
        assert!(state.window_state(id).unwrap().loading);
        settle_media_loads(&mut state);
        assert_eq!(state.window_state(id).unwrap().path, b);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn deferred_load_failure_clears_placeholder_and_keeps_previous_content() {
        let dir = scratch("deferred-fail");
        let image = photo(&dir);
        let broken = dir.join("broken.png");
        std::fs::write(&broken, b"not an image").unwrap();
        let broken = broken.to_string_lossy().into_owned();
        let mut state = app(&dir);
        state.new_surface_deferred(Some(&broken)).unwrap();
        let id = state.active_window_id().unwrap();
        assert!(state.window_state(id).unwrap().loading);
        settle_media_loads(&mut state);
        assert!(!state.window_state(id).unwrap().loading);
        assert!(state.window_state(id).unwrap().empty);
        let layout = state.layout_for(id).unwrap();
        assert_eq!(
            layout.footer,
            Some(tinshell_ui::chrome::status_bar_rect(670.0, 380.0))
        );

        state.open_path(Some(&image)).unwrap();
        assert_eq!(state.window_state(id).unwrap().path, image);
        assert_eq!(
            state.window_state(id).unwrap().mode,
            MediaWindowMode::Viewer
        );
        state.open_path_deferred(Some(&broken)).unwrap();
        assert!(state.window_state(id).unwrap().loading);
        settle_media_loads(&mut state);
        assert!(!state.window_state(id).unwrap().loading);
        assert_eq!(state.window_state(id).unwrap().path, image);
        assert_eq!(
            state.window_state(id).unwrap().mode,
            MediaWindowMode::Viewer
        );
        assert!(state.handle_key(Key::Character('+'), Modifiers::default()));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn deferred_animated_gif_load_becomes_ready_with_animation() {
        let dir = scratch("deferred-gif");
        let gif = dir.join("loop.gif");
        std::fs::write(&gif, crate::animated::tests::two_frame_gif()).unwrap();
        let gif_s = gif.to_string_lossy().into_owned();
        let mut state = app(&dir);
        state.new_surface_deferred(Some(&gif_s)).unwrap();
        settle_media_loads(&mut state);
        let id = state.active_window_id().unwrap();
        let state_now = state.window_state(id).unwrap();
        assert!(!state_now.loading);
        assert!(!state_now.empty);
        assert_eq!(state_now.mode, MediaWindowMode::Viewer);
        assert!(state_now.animation.is_some());
        assert!(state_now.img_w > 0 && state_now.img_h > 0);
        assert_eq!(
            state.layout_for(id).unwrap().footer.unwrap().height,
            tinshell_ui::chrome::STATUS_HEIGHT
        );
        assert!(state_now.animation_frames() > 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn deferred_audio_load_shows_folder_cover_art() {
        let dir = scratch("deferred-cover");
        let cover = dir.join("cover.png");
        std::fs::write(&cover, png_bytes()).unwrap();
        let track = dir.join("track.mp3");
        std::fs::write(&track, b"no embedded tags").unwrap();
        let track_s = track.to_string_lossy().into_owned();
        let mut state = app(&dir);
        state.new_surface_deferred(Some(&track_s)).unwrap();
        settle_media_loads(&mut state);
        let id = state.active_window_id().unwrap();
        let window_state = state.window_state(id).unwrap();
        assert_eq!(window_state.mode, MediaWindowMode::Transport);
        let art = window_state.art_frame.as_ref().expect("folder cover art");
        assert_eq!((art.width, art.height), (4, 2));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn empty_window_defers_backend_factory_and_mpris_gate() {
        use std::rc::Rc as TestRc;
        let dir = scratch("lazy-backend");
        let calls = TestRc::new(std::cell::Cell::new(0usize));
        let counter = TestRc::clone(&calls);
        let mut state = MediaApp::mount_with_factory(
            env(&dir),
            &[],
            Box::new(move || {
                counter.set(counter.get() + 1);
                Box::new(SimulatedBackend::new(Some(60_000_000_000)))
            }),
        )
        .unwrap();
        state.set_hyprland(Box::new(NoopHyprland));
        state.new_surface(None).unwrap();
        assert!(
            state
                .window_state(state.active_window_id().unwrap())
                .unwrap()
                .empty
        );
        assert_eq!(
            calls.get(),
            0,
            "empty media window must not create a backend"
        );
        assert!(
            state.mpris.is_none(),
            "empty media window must not claim MPRIS"
        );
        assert!(!state.mpris_gate);
        let track = audio(&dir, "a.mp3");
        state.open_path(Some(&track)).unwrap();
        assert_eq!(
            calls.get(),
            1,
            "loading media creates the backend on demand"
        );
        assert!(state.mpris_gate);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dragging_out_transport_offers_the_current_playlist_entry() {
        let dir = scratch("drag-transport");
        let a = audio(&dir, "a.mp3");
        let b = audio(&dir, "b.mp3");
        let mut state = app(&dir);
        state.open_path(Some(&a)).unwrap();
        state.append_to_active(&b).unwrap();
        let id = state.active_window_id().unwrap();
        let key = format!("media-{id}");
        state.window_event(
            &key,
            &window_pointer_serial(PointerKind::Press(0x110), 10.0, 10.0, 7),
        );
        state.window_event(
            &key,
            &window_pointer_serial(PointerKind::Motion, 26.0, 26.0, 7),
        );
        let request = state.take_drag_start().expect("transport starts drag");
        assert_eq!(request.serial, 7);
        assert_eq!(request.paths, vec![b]);
        let _ = std::fs::remove_dir_all(dir);
    }
}
