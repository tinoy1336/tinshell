//! Notes app state, window registry, restore entry and host hooks.

use std::sync::mpsc::{self, Receiver, TryRecvError};
use tinshell_ui::scroll::ScrollSource;

use cairo::ImageSurface;
use tinshell_app::session::PlacementContext;
use tinshell_app::{
    AppEnv, AppError, CommandRegistry, ConfigApp, DragStartRequest, OutputEvent, OutputInfo,
    PointerKind, Service, ServiceError, ServiceHooks, WindowApplication, WindowBinding,
    WindowEvent, register_config_commands,
};
use tinshell_config::ConfigStore;
use tinshell_paths::{Deployment, Paths};
use tinshell_ui::card::{CardFrame, CardFrameSpec};
use tinshell_ui::{
    Key, Modifiers, RenderTarget, TextClipboard, TextEditCommand, is_secondary_button,
};
use tinshell_window::{WindowAppId, WindowSpec};

use crate::clipboard::{ImageClipboard, SystemClipboard};
use crate::commands;
use crate::config;
use crate::editor::{
    EditorEnv, EditorOptions, HistoryInfo, NoteEditor, NoteKeyAction, NoteLinkOpener, NotePrompter,
    PrepareNoteInput, PreparedNote, RoutePrompter, SaveAsOutcome, SystemNoteLinkOpener,
    prepare_note,
};
use crate::history_store;
use crate::notes::{ColdStart, NoteRegistry, OpenNote, file_basename};
use crate::session::{HyprlandBridge, SessionTracker, SystemHyprland};
use crate::state::{NotesState, OpenNoteEntry};
use crate::store;
use crate::style::{NOTE_MIN_HEIGHT, NOTE_MIN_WIDTH};

mod context;
mod input;
mod session;
mod windows;

const NOTE_DRAG_THRESHOLD_PX: f64 = 8.0;

/// How a note window is being closed.
pub use tinshell_app::CloseMode;

struct NoteLoadJob {
    receiver: Receiver<PreparedNote>,
}

/// One live note window and its frame descriptor.
pub struct OpenWindow {
    pub path: String,
    pub editor: NoteEditor,
    pub frame: CardFrame,
    pub width: f64,
    pub height: f64,
    /// True while the note is the sole tiled window in its workspace.
    pub square_corners: bool,
    pub(crate) rendered_square_corners: bool,
    loading: Option<NoteLoadJob>,
    loading_reveal: Option<u64>,
}

struct SaveAsInflight {
    path: String,
    token: u64,
    receiver: Receiver<Option<String>>,
}

struct NoteDragState {
    path: String,
    start_x: f64,
    start_y: f64,
    serial: Option<u32>,
    text: String,
    image_path: Option<std::path::PathBuf>,
    started: bool,
}

struct PendingNoteDragStart {
    paths: Vec<String>,
    text: Option<String>,
    icon: ImageSurface,
    serial: u32,
}

enum NoteDropItem {
    Image(crate::images::ClipboardImage),
    Link { label: String, destination: String },
}

/// One notes instance: config, session state and open-note registry.
pub struct NotesApp {
    pub env: AppEnv,
    pub config: ConfigStore,
    pub state: NotesState,
    pub session: SessionTracker,
    pub notes: NoteRegistry,
    pub windows: Vec<OpenWindow>,
    pub cold_start: ColdStart,
    pub hypr: Box<dyn HyprlandBridge>,
    pub prompter: Box<dyn NotePrompter>,
    pub link_opener: Box<dyn NoteLinkOpener>,
    pub clipboard: Box<dyn TextClipboard>,
    image_clipboard: Box<dyn ImageClipboard>,
    pub quit_when_empty: bool,
    pub quit_requested: bool,
    unload_requested: bool,
    app_id: String,
    now: u64,
    save_as_inflight: Vec<SaveAsInflight>,
    outputs: Vec<OutputInfo>,
    note_drag: Option<NoteDragState>,
    pending_drag_start: Option<PendingNoteDragStart>,
    load_frame_ms: Option<u64>,
}

impl NotesApp {
    /// Metadata for an open window's editor.
    pub fn editor_for(&self, path: &str) -> Option<&NoteEditor> {
        self.windows
            .iter()
            .find(|window| window.path == path)
            .map(|window| &window.editor)
    }

    pub fn editor_for_mut(&mut self, path: &str) -> Option<&mut NoteEditor> {
        self.windows
            .iter_mut()
            .find(|window| window.path == path)
            .map(|window| &mut window.editor)
    }

    /// Paths used by this instance.
    pub fn paths(&self) -> &Paths {
        &self.env.paths
    }

    /// Save targets for tests and debug views.
    pub fn named_targets(&self) -> Vec<(String, String)> {
        self.state.named_pairs()
    }

    /// Open-note entries currently tracked by the session.
    pub fn session_entries(&self) -> Vec<OpenNoteEntry> {
        self.session.entries()
    }
}

pub(super) struct NoteAxisSample {
    pub(super) width: f64,
    pub(super) height: f64,
    pub(super) dx: f64,
    pub(super) dy: f64,
    pub(super) source: ScrollSource,
    pub(super) stop: bool,
    pub(super) timestamp_ms: u64,
}

impl NotesApp {
    fn handle_note_axis(&mut self, path: &str, sample: NoteAxisSample) {
        let NoteAxisSample {
            width,
            height,
            dx,
            dy,
            source,
            stop,
            timestamp_ms,
        } = sample;
        let style = crate::style::NotesStyle::from_store(&self.config);
        let Some(index) = self.window_index(path) else {
            return;
        };
        let (content_height, viewport_height) =
            crate::render::editor_scroll_extent(&self.windows[index].editor, &style, width, height);
        self.windows[index].editor.flick_input(
            crate::editor::FlickSample {
                dx,
                dy,
                source,
                stop,
                timestamp_ms,
            },
            content_height,
            viewport_height,
            self.now,
        );
    }
}

fn note_uri_path(path: &str) -> String {
    let path_ref = std::path::Path::new(path);
    if path_ref.is_absolute() {
        return path.to_string();
    }
    std::fs::canonicalize(path_ref)
        .map(|canonical| canonical.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.to_string())
}

fn note_drag_payload(
    path: &str,
    selection: &str,
    image_path: Option<&std::path::Path>,
) -> (Vec<String>, Option<String>) {
    if let Some(image_path) = image_path {
        let resolved = note_uri_path(&image_path.to_string_lossy());
        return (vec![resolved], None);
    }
    let paths = vec![note_uri_path(path)];
    let text = (!selection.is_empty()).then(|| selection.to_string());
    (paths, text)
}

fn render_note_drag_icon() -> Result<ImageSurface, String> {
    let surface =
        ImageSurface::create(cairo::Format::ARgb32, 42, 42).map_err(|error| error.to_string())?;
    {
        let context = cairo::Context::new(&surface).map_err(|error| error.to_string())?;
        context.set_source_rgba(0.04, 0.05, 0.07, 0.85);
        context.arc(21.0, 21.0, 18.0, 0.0, std::f64::consts::TAU);
        let _ = context.fill();
        context.set_source_rgba(0.94, 0.94, 0.94, 0.95);
        context.rectangle(12.0, 9.0, 18.0, 24.0);
        let _ = context.fill();
        context.set_source_rgba(0.04, 0.05, 0.07, 0.85);
        for y in [15.0, 20.0, 25.0] {
            context.rectangle(15.0, y, 12.0, 2.0);
            let _ = context.fill();
        }
    }
    surface.flush();
    Ok(surface)
}

fn prepare_note_drop(note_path: &str, paths: &[String]) -> Result<Vec<NoteDropItem>, String> {
    if paths.is_empty() {
        return Err("empty drop".to_string());
    }
    let note = std::path::Path::new(note_path);
    let mut items = Vec::with_capacity(paths.len());
    for raw in paths {
        if raw.is_empty() || raw.contains('\0') {
            return Err("invalid drop path".to_string());
        }
        let path = std::path::Path::new(raw);
        if !path.is_absolute()
            || path
                .components()
                .any(|component| matches!(component, std::path::Component::ParentDir))
        {
            return Err(format!("drop path refused: {raw}"));
        }
        let metadata = std::fs::symlink_metadata(path)
            .map_err(|error| format!("missing drop path {raw}: {error}"))?;
        if !metadata.file_type().is_file() {
            return Err(format!("unsupported drop path: {raw}"));
        }
        match crate::images::read_dropped_image(path)
            .map_err(|error| format!("drop image refused: {error}"))?
        {
            Some(image) => items.push(NoteDropItem::Image(image)),
            None => {
                let label = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("file")
                    .replace('\\', "\\\\")
                    .replace('[', "\\[")
                    .replace(']', "\\]");
                let destination = crate::images::markdown_link_destination(note, path);
                items.push(NoteDropItem::Link { label, destination });
            }
        }
    }
    Ok(items)
}

impl WindowApplication for NotesApp {
    fn window_bindings(&self) -> Vec<WindowBinding> {
        self.windows
            .iter()
            .filter_map(|window| {
                self.window_spec_for(&window.path)
                    .map(|spec| WindowBinding::new(window.path.clone(), spec))
            })
            .collect()
    }

    fn window_event(&mut self, path: &str, event: &WindowEvent) {
        if self
            .editor_for(path)
            .is_some_and(|editor| editor.is_loading())
            && !matches!(
                event,
                WindowEvent::Configure { .. } | WindowEvent::Focus { .. } | WindowEvent::Close(_)
            )
        {
            return;
        }
        if let Some(window) = self.windows.iter_mut().find(|window| window.path == path)
            && matches!(
                event,
                WindowEvent::Key { pressed: true, .. }
                    | WindowEvent::Touch {
                        phase: tinshell_app::TouchPhase::Down,
                        ..
                    }
                    | WindowEvent::Pointer {
                        kind: PointerKind::Press(_),
                        ..
                    }
            )
        {
            window.editor.cancel_flick();
        }
        match event {
            WindowEvent::Configure { width, height, .. } => {
                if let Some(window) = self.windows.iter_mut().find(|window| window.path == path)
                    && (*width > 0 && *height > 0)
                {
                    window.width = f64::from(*width);
                    window.height = f64::from(*height);
                }
            }
            WindowEvent::Close(_) => {
                self.close_window(path, CloseMode::User, self.now);
            }
            WindowEvent::Focus { focused, .. } => {
                if *focused {
                    self.focus_note(path);
                } else {
                    self.focus_lost(path, self.now);
                }
            }
            WindowEvent::Key {
                keysym,
                utf8,
                pressed: true,
                modifiers,
                ..
            } => {
                self.handle_key_event(path, *keysym, utf8.as_deref(), modifiers);
            }
            WindowEvent::Pointer {
                kind, x, y, serial, ..
            } => {
                self.handle_pointer_event(path, *kind, *x, *y, *serial);
            }
            WindowEvent::DndDrop { x, y, paths, .. } => {
                let _ = self.handle_note_drop(path, *x, *y, paths);
            }
            WindowEvent::DragSourceFinished { .. } => {
                if self
                    .note_drag
                    .as_ref()
                    .is_some_and(|drag| drag.path == path)
                {
                    self.note_drag = None;
                }
            }
            WindowEvent::DndEnter { .. }
            | WindowEvent::DndMotion { .. }
            | WindowEvent::DndLeave { .. } => {}
            WindowEvent::Touch { .. } | WindowEvent::Key { .. } => {}
        }
    }

    fn pointer_cursor(&self, path: &str, x: f64, y: f64) -> tinshell_ui::CursorRole {
        let Some(editor) = self.editor_for(path) else {
            return tinshell_ui::CursorRole::Default;
        };
        if editor.is_loading() {
            return tinshell_ui::CursorRole::Default;
        }
        if editor
            .context_menu()
            .is_some_and(|menu| menu.is_interactive())
        {
            return tinshell_ui::CursorRole::Default;
        }
        let (width, height) = self.window_dimensions(path);
        let style = crate::style::NotesStyle::from_store(&self.config);
        let pad = style.padding.max(0.0);
        let viewport = tinshell_draw::Rect::new(
            pad,
            pad,
            (width - 2.0 * pad).max(0.0),
            (height - 2.0 * pad).max(0.0),
        );
        let scrollbar = crate::render::notes_scrollbar_viewport(&style, width, height);
        let zone = editor.scrollbar().hover_rect(scrollbar);
        if x >= zone.x && x < zone.right() && y >= zone.y && y < zone.bottom() {
            return tinshell_ui::CursorRole::Default;
        }
        if x < viewport.x || x >= viewport.right() || y < viewport.y || y >= viewport.bottom() {
            return tinshell_ui::CursorRole::Default;
        }
        match crate::render::editor_hit_test(
            editor,
            &style,
            width,
            height,
            editor.scroll_offset(),
            x,
            y,
        ) {
            Some(crate::render::NoteHit::Checkbox { .. })
            | Some(crate::render::NoteHit::Link { .. }) => tinshell_ui::CursorRole::Pointer,
            _ => tinshell_ui::CursorRole::Text,
        }
    }

    fn render_window(
        &mut self,
        key: &str,
        width: u32,
        height: u32,
        scale: f64,
    ) -> Result<ImageSurface, String> {
        let Some(index) = self.window_index(key) else {
            return Err(format!("note window '{key}' is not open"));
        };
        let style = crate::style::NotesStyle::from_store(&self.config);
        let target = RenderTarget::new(f64::from(width.max(1)), f64::from(height.max(1)), scale);
        let square_corners = self.windows[index].square_corners;
        let result = if self.windows[index].editor.is_loading() {
            crate::render::render_loading_surface_with_corners(
                &style,
                target,
                self.windows[index].editor.loading_frame(),
                square_corners,
            )
        } else {
            crate::render::render_editor_surface_with_corners(
                &self.windows[index].editor,
                &style,
                target,
                self.now,
                square_corners,
            )
        };
        if result.is_ok() {
            self.windows[index].rendered_square_corners = square_corners;
        }
        result.map_err(|error| error.to_string())
    }

    fn take_drag_start(&mut self) -> Option<DragStartRequest> {
        let pending = self.pending_drag_start.take()?;
        Some(DragStartRequest {
            serial: pending.serial,
            paths: pending.paths,
            text: pending.text,
            icon: pending.icon,
        })
    }

    fn drag_start_failed(&mut self) {
        self.note_drag = None;
        self.pending_drag_start = None;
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
        self.session
            .set_context(PlacementContext::from_outputs(&self.outputs));
    }
}

impl ConfigApp for NotesApp {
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
