//! Notes app state, window registry, restore entry and host hooks.

use std::sync::mpsc::{self, Receiver, TryRecvError};

use cairo::ImageSurface;
use tinshell_app::session::PlacementContext;
use tinshell_app::{
    AppEnv, AppError, AxisSource, CommandRegistry, ConfigApp, DragStartRequest, OutputEvent,
    OutputInfo, PointerKind, Service, ServiceError, ServiceHooks, WindowApplication, WindowBinding,
    WindowEvent, register_config_commands,
};
use tinshell_config::ConfigStore;
use tinshell_paths::{Deployment, Paths};
use tinshell_ui::card::{CardFrame, CardFrameSpec};
use tinshell_ui::scroll::ScrollSource;
use tinshell_ui::{
    Key, Modifiers, RenderTarget, TextClipboard, TextEditCommand, is_secondary_button,
};
use tinshell_window::{WindowAppId, WindowSpec};

use crate::clipboard::{ImageClipboard, SystemClipboard};
use crate::commands;
use crate::config;
use crate::editor::{
    EditorOptions, HistoryInfo, NoteEditor, NoteKeyAction, NoteLinkOpener, NotePrompter,
    PreparedNote, RoutePrompter, SaveAsOutcome, SystemNoteLinkOpener, prepare_note,
};
use crate::history_store;
use crate::notes::{ColdStart, NoteRegistry, OpenNote, file_basename};
use crate::session::{HyprlandBridge, SessionTracker, SystemHyprland};
use crate::state::{NotesState, OpenNoteEntry};
use crate::store;
use crate::style::{NOTE_MIN_HEIGHT, NOTE_MIN_WIDTH};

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
    fn handle_key_event(
        &mut self,
        path: &str,
        keysym: Option<u32>,
        utf8: Option<&str>,
        modifiers: &tinshell_app::KeyModifiers,
    ) {
        let mods = Modifiers {
            shift: modifiers.shift,
            ctrl: modifiers.ctrl,
            alt: modifiers.alt,
            super_key: modifiers.super_key,
        };
        if !mods.ctrl
            && !mods.alt
            && !mods.super_key
            && let Some(text) = utf8
            && text.chars().count() > 1
            && text.chars().all(|ch| !ch.is_control())
        {
            let _ = self.type_note_text(path, text, self.now);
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
        let _ = self.handle_note_key(path, key, mods, self.now);
    }

    fn handle_pointer_event(
        &mut self,
        path: &str,
        kind: PointerKind,
        x: f64,
        y: f64,
        serial: Option<u32>,
    ) {
        let (width, height) = self.window_dimensions(path);
        let menu_open = self
            .editor_for(path)
            .is_some_and(|editor| editor.context_menu().is_some());
        if menu_open && self.handle_context_menu_pointer(path, kind, x, y, width, height) {
            return;
        }
        if let Some(index) = self.window_index(path) {
            self.handle_editor_pointer(index, path, kind, x, y, serial, width, height);
        }
    }

    fn handle_context_menu_pointer(
        &mut self,
        path: &str,
        kind: PointerKind,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) -> bool {
        match kind {
            PointerKind::Motion | PointerKind::Enter => {
                let style = crate::style::NotesStyle::from_store(&self.config);
                let Some(index) = self.window_index(path) else {
                    return true;
                };
                let hovered = self.windows[index]
                    .editor
                    .context_menu_layout(&style, width, height)
                    .and_then(|menu| menu.command_at(tinshell_draw::Point::new(x, y)));
                if let Some(state) = self.windows[index].editor.context_menu_mut() {
                    state.hovered = hovered;
                }
                return true;
            }
            PointerKind::Press(0x110) => {
                let inside = self.menu_contains(path, x, y);
                if !inside && let Some(index) = self.window_index(path) {
                    self.windows[index].editor.close_context_menu();
                }
                if !inside {
                    return true;
                }
                let command = self.menu_command_at(path, x, y);
                if let Some(index) = self.window_index(path)
                    && let Some(state) = self.windows[index].editor.context_menu_mut()
                {
                    state.pressed =
                        command.and_then(|(command, enabled)| enabled.then_some(command));
                    state.hovered = state.pressed;
                }
                return true;
            }
            PointerKind::Release(0x110) => {
                let command = self.menu_command_at(path, x, y);
                let pressed = self
                    .editor_for(path)
                    .and_then(|editor| editor.context_menu())
                    .and_then(|state| state.pressed);
                let chosen = match (pressed, command) {
                    (Some(pressed), Some((command, true))) if pressed == command => Some(command),
                    _ => None,
                };
                if let Some(command) = chosen {
                    self.invoke_context_command(path, command, self.now);
                } else if let Some(index) = self.window_index(path)
                    && let Some(state) = self.windows[index].editor.context_menu_mut()
                {
                    state.pressed = None;
                }
                return true;
            }
            PointerKind::Axis { dx, dy } => {
                self.handle_note_axis(
                    path,
                    width,
                    height,
                    dx,
                    dy,
                    ScrollSource::Wheel,
                    false,
                    self.now,
                );
                return true;
            }
            PointerKind::ScrollAxis {
                dx,
                dy,
                source,
                stop,
                timestamp_ms,
            } => {
                let source = map_axis_source(source);
                self.handle_note_axis(path, width, height, dx, dy, source, stop, timestamp_ms);
                return true;
            }
            _ => {}
        }

        false
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_editor_pointer(
        &mut self,
        index: usize,
        path: &str,
        kind: PointerKind,
        x: f64,
        y: f64,
        serial: Option<u32>,
        width: f64,
        height: f64,
    ) {
        match kind {
            PointerKind::Press(button) if is_secondary_button(button) => {
                let can_paste =
                    self.clipboard.read_text().is_some() || self.image_clipboard.has_image();
                self.windows[index]
                    .editor
                    .open_context_menu(width, height, x, y, can_paste);
            }
            PointerKind::Press(0x110) => {
                self.handle_note_primary_press(index, path, x, y, serial, width, height);
            }
            PointerKind::Motion | PointerKind::Enter => {
                self.handle_note_pointer_motion(index, path, x, y, width, height);
            }
            PointerKind::Leave => {
                if self
                    .note_drag
                    .as_ref()
                    .is_some_and(|drag| drag.path == path)
                {
                    self.note_drag = None;
                }
                self.windows[index]
                    .editor
                    .set_scrollbar_pointer(false, self.now);
                self.windows[index].editor.end_drag_select();
            }
            PointerKind::Release(0x110) => {
                if let Some(drag) = self.note_drag.take_if(|drag| drag.path == path) {
                    if !drag.started {
                        let style = crate::style::NotesStyle::from_store(&self.config);
                        let _ = self.windows[index]
                            .editor
                            .place_drop_caret(&style, width, height, x, y);
                    }
                    self.windows[index].editor.end_drag_select();
                    return;
                }
                self.windows[index].editor.end_drag_select();
            }
            PointerKind::Axis { dx, dy } => {
                self.handle_note_axis(
                    path,
                    width,
                    height,
                    dx,
                    dy,
                    ScrollSource::Wheel,
                    false,
                    self.now,
                );
            }
            PointerKind::ScrollAxis {
                dx,
                dy,
                source,
                stop,
                timestamp_ms,
            } => {
                let source = map_axis_source(source);
                self.handle_note_axis(path, width, height, dx, dy, source, stop, timestamp_ms);
            }
            _ => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_note_primary_press(
        &mut self,
        index: usize,
        path: &str,
        x: f64,
        y: f64,
        serial: Option<u32>,
        width: f64,
        height: f64,
    ) {
        if self.windows[index].editor.context_menu().is_some() {
            self.windows[index].editor.close_context_menu();
            return;
        }
        let style = crate::style::NotesStyle::from_store(&self.config);
        if let Some(destination) = self.windows[index]
            .editor
            .link_at(&style, width, height, x, y)
        {
            if crate::markdown::safe_link_target(&destination).is_some() {
                let _ = self.link_opener.open(&destination);
            }
            self.focus_note(path);
            self.windows[index].editor.reset_blink(self.now);
            return;
        }
        let image_path = self.windows[index].editor.selected_image_path_for_drag();
        if let Some(text) = self.windows[index]
            .editor
            .begin_selection_drag(&style, width, height, x, y, self.now)
        {
            self.note_drag = Some(NoteDragState {
                path: path.to_string(),
                start_x: x,
                start_y: y,
                serial,
                text,
                image_path,
                started: false,
            });
            self.focus_note(path);
            return;
        }
        self.windows[index]
            .editor
            .begin_drag_select(&style, width, height, x, y, self.now);
        self.focus_note(path);
        self.windows[index].editor.reset_blink(self.now);
    }

    fn handle_note_pointer_motion(
        &mut self,
        index: usize,
        path: &str,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) {
        let style = crate::style::NotesStyle::from_store(&self.config);
        let viewport = crate::render::notes_viewport(&style, width, height);
        let inside_viewport =
            x >= viewport.x && x < viewport.right() && y >= viewport.y && y < viewport.bottom();
        let mut pending = None;
        let mut fallback_selection = None;
        if let Some(drag) = self.note_drag.as_mut()
            && drag.path == path
            && !drag.started
        {
            let dx = x - drag.start_x;
            let dy = y - drag.start_y;
            if dx * dx + dy * dy >= NOTE_DRAG_THRESHOLD_PX * NOTE_DRAG_THRESHOLD_PX {
                if inside_viewport {
                    drag.started = true;
                    let (paths, text) =
                        note_drag_payload(path, &drag.text, drag.image_path.as_deref());
                    if let Ok(icon) = render_note_drag_icon() {
                        pending = Some(PendingNoteDragStart {
                            paths,
                            text,
                            icon,
                            serial: drag.serial.unwrap_or(0),
                        });
                    }
                } else {
                    fallback_selection = Some((drag.start_x, drag.start_y));
                }
            }
        }
        if let Some((sx, sy)) = fallback_selection {
            self.note_drag = None;
            let _ = self.windows[index]
                .editor
                .begin_drag_select(&style, width, height, sx, sy, self.now);
        }
        if let Some(pending) = pending {
            self.pending_drag_start = Some(pending);
        }
        if self
            .note_drag
            .as_ref()
            .is_some_and(|drag| drag.path == path && drag.started)
        {
            return;
        }
        self.windows[index]
            .editor
            .scrollbar_pointer_at(&style, width, height, x, y, self.now);
        if self.windows[index].editor.is_dragging_text() {
            self.windows[index]
                .editor
                .drag_select_to(&style, width, height, x, y, self.now);
            self.windows[index].editor.reset_blink(self.now);
        }
    }

    pub fn mount(env: AppEnv, args: &[String]) -> Result<Self, AppError> {
        let config = config::open(&env.paths);
        let state = NotesState::for_paths(&env.paths);
        let prompter = RoutePrompter::new(env.paths.home.clone());
        let clipboard_deployment = if env.paths.deployment == Deployment::Production
            && env.identity.deployment() == Deployment::Production
        {
            Deployment::Production
        } else {
            Deployment::Development
        };
        if clipboard_deployment != Deployment::Production {
            eprintln!("tinshell-notes: image clipboard disabled (development-isolation)");
        }
        let clipboard_backend = SystemClipboard::new(clipboard_deployment);
        let app_id = env.identity.app_id(WindowAppId::Notes);
        let mut app = Self {
            env,
            config,
            state,
            session: SessionTracker::new(),
            notes: NoteRegistry::new(),
            windows: Vec::new(),
            cold_start: ColdStart::new(),
            hypr: Box::new(SystemHyprland::default()),
            prompter: Box::new(prompter),
            link_opener: Box::new(SystemNoteLinkOpener),
            clipboard: Box::new(clipboard_backend.clone()),
            image_clipboard: Box::new(clipboard_backend),
            quit_when_empty: false,
            quit_requested: false,
            unload_requested: false,
            app_id,
            now: 0,
            save_as_inflight: Vec::new(),
            outputs: Vec::new(),
            note_drag: None,
            pending_drag_start: None,
            load_frame_ms: None,
        };
        let action = args.first().map(String::as_str);
        let name = args.get(1).map(String::as_str);
        if action == Some("open") && name.is_some_and(|value| !value.is_empty()) {
            let _ = app.open_note_by_name(name.unwrap_or_default(), 0);
        } else {
            app.cold_start.arm(0);
        }
        Ok(app)
    }

    pub fn register_commands(&mut self) -> CommandRegistry<Self> {
        let mut registry = CommandRegistry::new("notes");
        commands::register(&mut registry);
        register_config_commands(&mut registry, true);
        registry
    }

    /// Attach deadline and tick callbacks to the shared service loop.
    pub fn host_hooks() -> ServiceHooks<Self> {
        ServiceHooks::new()
            .with_deadline(|app: &Self| app.wake_deadline())
            .with_tick(|app, now_ms| {
                app.tick(now_ms);
            })
    }

    /// Wrap the app in the shared service loop.
    pub fn service(mut self) -> Result<Service<Self>, ServiceError> {
        let registry = self.register_commands();
        let mut service = Service::new(self, registry)?;
        service.set_hooks(Self::host_hooks());
        Ok(service)
    }

    pub fn now_ms(&self) -> u64 {
        self.now
    }

    pub fn set_now_ms(&mut self, now_ms: u64) {
        self.now = now_ms;
    }

    pub fn set_hyprland(&mut self, hypr: Box<dyn HyprlandBridge>) {
        self.hypr = hypr;
    }

    pub fn set_prompter(&mut self, prompter: Box<dyn NotePrompter>) {
        self.prompter = prompter;
    }

    pub fn set_link_opener(&mut self, opener: Box<dyn NoteLinkOpener>) {
        self.link_opener = opener;
    }

    pub fn set_clipboard(&mut self, clipboard: Box<dyn TextClipboard>) {
        self.clipboard = clipboard;
    }

    #[cfg(test)]
    pub(crate) fn set_image_clipboard(&mut self, image_clipboard: Box<dyn ImageClipboard>) {
        self.image_clipboard = image_clipboard;
    }

    pub fn app_id(&self) -> String {
        self.app_id.clone()
    }

    /// True when session state records an existing note for restore.
    pub fn restore_signal(&self) -> bool {
        self.state.restore_signal()
    }

    /// Lazy mount hook: restore recorded notes at their saved placement.
    pub fn mount_lazy(&mut self) -> Result<(), String> {
        self.restore_once(self.now);
        Ok(())
    }

    /// Restore recorded notes once. Focus-free and gated until geometry lands.
    pub fn restore_once(&mut self, now_ms: u64) {
        let enabled = config::session_enabled(&self.config);
        let app_id = self.app_id.clone();
        self.session.set_app_id(&app_id);
        let plan = self
            .session
            .restore_begin(&mut self.state, self.hypr.as_mut(), enabled);
        if plan.entries.is_empty() {
            return;
        }
        let poll_ms = config::session_poll_ms(&self.config);
        self.session.restore_started(now_ms, poll_ms);
        for entry in &plan.entries {
            self.open_note_silent(&entry.path, now_ms);
        }
        if let Some(active) = self.session.active().map(str::to_string) {
            self.present_note(&active);
        }
    }

    fn sync_session_views(&mut self) {
        for window in &self.windows {
            if window.editor.is_loading() {
                continue;
            }
            let (cursor, selection, scroll) = window.editor.view_state();
            self.session
                .set_view(&window.path, cursor, selection, scroll);
        }
    }

    /// Earliest pending frame-redraw deadline in monotonic milliseconds.
    /// Session poll and state-write deadlines are wake-only so an idle note
    /// does not repaint when a placement poll or debounced write fires.
    pub fn next_deadline(&self) -> Option<u64> {
        let mut next = self.cold_start.deadline();
        let style = crate::style::NotesStyle::from_store(&self.config);
        for window in &self.windows {
            if let Some(deadline) = window.editor.save_deadline() {
                next = Some(next.map_or(deadline, |current| current.min(deadline)));
            }
            if let Some(deadline) = window.editor.blink_deadline(self.now) {
                next = Some(next.map_or(deadline, |current| current.min(deadline)));
            }
            if let Some(deadline) = window.editor.scroll_indicator_deadline(self.now) {
                next = Some(next.map_or(deadline, |current| current.min(deadline)));
            }
            if let Some(deadline) = window.editor.flick_deadline(self.now) {
                next = Some(next.map_or(deadline, |current| current.min(deadline)));
            }
            if let Some(deadline) = window.editor.reveal_deadline(self.now) {
                next = Some(next.map_or(deadline, |current| current.min(deadline)));
            }
            if let Some(deadline) = window.editor.drag_scroll_deadline() {
                next = Some(next.map_or(deadline, |current| current.min(deadline)));
            }
            if let Some(deadline) = window.editor.image_animation_deadline_in_view(
                self.now,
                &style,
                window.width,
                window.height,
            ) {
                next = Some(next.map_or(deadline, |current| current.min(deadline)));
            }
        }
        if self.windows.iter().any(|window| window.editor.is_loading()) {
            let poll = self.now.saturating_add(16);
            next = Some(next.map_or(poll, |current| current.min(poll)));
            if let Some(frame) = self.load_frame_ms {
                next = Some(next.map_or(frame, |current| current.min(frame)));
            }
        }
        if !self.save_as_inflight.is_empty() {
            let poll = self.now.saturating_add(16);
            next = Some(next.map_or(poll, |current| current.min(poll)));
        }
        if self
            .windows
            .iter()
            .any(|window| window.square_corners != window.rendered_square_corners)
        {
            next = Some(next.map_or(self.now, |current| current.min(self.now)));
        }
        next
    }

    /// Earliest wake deadline including placement polls and state writes.
    pub fn wake_deadline(&self) -> Option<u64> {
        let mut next = self.next_deadline();
        for deadline in [
            self.session.poll_deadline(),
            self.session.write_deadline(),
            self.session.failsafe_deadline(),
        ]
        .into_iter()
        .flatten()
        {
            next = Some(next.map_or(deadline, |current| current.min(deadline)));
        }
        next
    }

    /// Drive timers: cold-start default, auto-saves, polls and reveal failsafe.
    pub fn tick(&mut self, now_ms: u64) {
        self.now = now_ms;
        self.poll_loads();
        self.advance_loading_frames(now_ms);
        self.process_save_as(now_ms);
        if self.cold_start.tick(now_ms) {
            self.open_blank_note(now_ms);
        }
        let mut title_updates: Vec<(String, String)> = Vec::new();
        let style = crate::style::NotesStyle::from_store(&self.config);
        for window in &mut self.windows {
            if window.editor.is_loading() {
                continue;
            }
            let _ = window
                .editor
                .advance_flick(now_ms, &style, window.width, window.height);
            let _ = window
                .editor
                .advance_drag_scroll(now_ms, &style, window.width, window.height);
            let _ = window.editor.tick(now_ms, &mut self.state, &self.config);
            if window.frame.title() != window.editor.title() {
                let title = window.editor.title().to_string();
                window.frame.set_title(title.clone());
                title_updates.push((window.path.clone(), title));
            }
        }
        for (path, title) in title_updates {
            self.session.update_title(&path, &title);
        }
        self.sync_session_views();
        let app_id = &self.app_id;
        let poll_ms = config::session_poll_ms(&self.config);
        let session_tick =
            self.session
                .tick(now_ms, &mut self.state, self.hypr.as_mut(), app_id, poll_ms);
        for path in session_tick.revealed {
            self.reveal_note(&path, now_ms);
        }
        for window in &mut self.windows {
            window.square_corners = self.session.is_sole_tiled(&window.path);
        }
    }

    /// Flush every open note synchronously and stop its auto-save timer.
    pub fn flush_all(&mut self, now_ms: u64) {
        for window in &mut self.windows {
            window.editor.flush(&mut self.state, now_ms);
        }
    }

    /// Lazy unmount hook: flush, close every window without dropping session
    /// entries, then reset in-process session state.
    pub fn unmount_lazy(&mut self) {
        self.sync_session_views();
        let paths: Vec<String> = self
            .windows
            .iter()
            .map(|window| window.path.clone())
            .collect();
        for path in paths {
            self.close_window(&path, CloseMode::Unmount, self.now);
        }
        self.windows.clear();
        self.notes.clear();
        self.save_as_inflight.clear();
        self.cold_start.reset();
        self.flush_all(self.now);
        self.session.flush(&mut self.state, self.hypr.as_mut());
        self.session
            .reset_session(&mut self.state, self.hypr.as_mut());
    }

    /// True when a closed note asked the host to arm the idle unload timer.
    pub fn take_unload_request(&mut self) -> bool {
        std::mem::take(&mut self.unload_requested)
    }

    /// True when an island asks its process to quit after the last close.
    pub fn take_quit_request(&mut self) -> bool {
        std::mem::take(&mut self.quit_requested)
    }

    /// Window descriptor for one open note.
    pub fn window_spec_for(&self, path: &str) -> Option<WindowSpec> {
        let window = self.windows.iter().find(|window| window.path == path)?;
        Some(
            window
                .frame
                .window_spec(self.env.identity.window_identity(), WindowAppId::Notes),
        )
    }

    pub fn is_open(&self, path: &str) -> bool {
        self.windows
            .iter()
            .any(|window| window.path == path && !window.editor.is_torn())
    }

    fn window_index(&self, path: &str) -> Option<usize> {
        self.windows
            .iter()
            .position(|window| window.path == path && !window.editor.is_torn())
    }

    fn build_window(
        &mut self,
        name: &str,
        initial: Option<String>,
        path: &str,
        options: EditorOptions,
        now_ms: u64,
    ) -> OpenWindow {
        let instance = self.env.identity.instance().to_string();
        let (width, height) = config::window_size(&self.config);
        let style = crate::style::NotesStyle::from_store(&self.config);
        let mut editor = NoteEditor::begin_loading(
            &self.env.paths,
            &self.config,
            &self.state,
            &instance,
            path,
            name,
            options,
            now_ms,
        );
        let mut loading = None;
        let (sender, receiver) = mpsc::channel();
        let worker_paths = self.env.paths.clone();
        let worker_config = self.config.clone();
        let worker_instance = instance.clone();
        let worker_path = path.to_string();
        let worker_initial = initial.clone();
        let spawned = std::thread::Builder::new()
            .name("tinshell-notes-load".to_string())
            .spawn(move || {
                let prepared = prepare_note(
                    &worker_paths,
                    &worker_config,
                    &worker_instance,
                    &worker_path,
                    worker_initial,
                    now_ms,
                    &style,
                    width,
                    height,
                );
                let _ = sender.send(prepared);
            });
        if spawned.is_ok() {
            loading = Some(NoteLoadJob { receiver });
        } else {
            let contents = initial.unwrap_or_else(|| store::read_note(std::path::Path::new(path)));
            editor = NoteEditor::create(
                &self.env.paths,
                &self.config,
                &self.state,
                &instance,
                path,
                name,
                contents,
                options,
                now_ms,
            );
        }
        let frame = CardFrame::new(
            CardFrameSpec::new("notes", editor.title(), width, height)
                .min_size(NOTE_MIN_WIDTH, NOTE_MIN_HEIGHT),
        );
        OpenWindow {
            path: path.to_string(),
            editor,
            frame,
            width,
            height,
            square_corners: false,
            rendered_square_corners: false,
            loading,
            loading_reveal: None,
        }
    }

    /// Poll prepared note payloads and replace loading placeholders.
    pub fn poll_loads(&mut self) {
        let instance = self.env.identity.instance().to_string();
        let mut outcomes: Vec<(usize, Option<PreparedNote>)> = Vec::new();
        for (index, window) in self.windows.iter().enumerate() {
            let Some(job) = window.loading.as_ref() else {
                continue;
            };
            match job.receiver.try_recv() {
                Ok(prepared) => outcomes.push((index, Some(prepared))),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => outcomes.push((index, None)),
            }
        }
        for (index, prepared) in outcomes {
            let (path, name, restoring, focused, reveal) = {
                let window = &self.windows[index];
                (
                    window.path.clone(),
                    file_basename(&window.path),
                    window.editor.is_restoring(),
                    window.editor.is_focused(),
                    window.loading_reveal,
                )
            };
            let prepared = prepared.unwrap_or_else(|| PreparedNote {
                contents: String::new(),
                history: history_store::load_for_note(
                    &self.env.paths,
                    &instance,
                    &path,
                    "",
                    self.now,
                ),
                layout: None,
            });
            let mut editor = NoteEditor::from_prepared(
                &self.env.paths,
                &self.config,
                &self.state,
                &instance,
                &path,
                &name,
                prepared,
                EditorOptions {
                    grab_focus: false,
                    restoring,
                },
                self.now,
            );
            if focused {
                editor.focus_text_at(self.now);
            }
            if let Some(reveal) = reveal {
                editor.reveal(reveal);
            }
            let window = &mut self.windows[index];
            window.editor = editor;
            window.loading = None;
            window.loading_reveal = None;
            let title = window.editor.title().to_string();
            if window.frame.title() != title {
                window.frame.set_title(title.clone());
                self.session.update_title(&path, &title);
            }
        }
        if !self.windows.iter().any(|window| window.editor.is_loading()) {
            self.load_frame_ms = None;
        }
    }

    fn advance_loading_frames(&mut self, now_ms: u64) {
        if !self.windows.iter().any(|window| window.editor.is_loading()) {
            self.load_frame_ms = None;
            return;
        }
        if self.load_frame_ms.is_none_or(|next| now_ms >= next) {
            for window in &mut self.windows {
                if window.editor.is_loading() {
                    window.editor.advance_loading_frame();
                }
            }
            self.load_frame_ms = Some(now_ms.saturating_add(tinshell_ui::loading::FRAME_MS));
        }
    }

    fn register_window(&mut self, window: OpenWindow, now_ms: u64) {
        let path = window.path.clone();
        let title = window.editor.title().to_string();
        self.notes.insert(OpenNote {
            path: path.clone(),
            geometry: None,
        });
        self.session
            .track_window(&path, title, &mut self.state, now_ms);
        self.windows.push(window);
    }

    pub fn present_note(&mut self, path: &str) {
        if let Some(window) = self.windows.iter_mut().find(|window| window.path == path) {
            window.frame.present();
        }
    }

    pub fn focus_note(&mut self, path: &str) {
        let now = self.now;
        if let Some(window) = self.windows.iter_mut().find(|window| window.path == path) {
            window.editor.focus_text_at(now);
            self.session.set_active(Some(path));
        }
    }

    fn reveal_note(&mut self, path: &str, now_ms: u64) {
        if let Some(window) = self.windows.iter_mut().find(|window| window.path == path) {
            if window.editor.is_loading() {
                window.loading_reveal = Some(now_ms);
            } else {
                window.editor.reveal(now_ms);
            }
        }
    }

    /// Cancel the deferred cold-start default.
    pub fn cancel_cold_start_default(&mut self) {
        self.cold_start.resolve();
    }

    /// Open a brand-new empty note, focused; the closed stack is ignored.
    pub fn open_fresh_note(&mut self, now_ms: u64) {
        self.cancel_cold_start_default();
        self.open_blank_note(now_ms);
    }

    fn open_blank_note(&mut self, now_ms: u64) {
        let storage = store::storage_dir(&self.env.paths, &self.config);
        let base_ms = if now_ms == 0 {
            store::now_ms()
        } else {
            now_ms as i64
        };
        let mut delta_seconds = 0i64;
        let (name, path_string) = loop {
            let name = store::new_note_name(base_ms.saturating_add(delta_seconds * 1000));
            let path = storage.join(&name);
            let path_string = path.to_string_lossy().into_owned();
            if self.window_index(&path_string).is_none() && !path.exists() {
                break (name, path_string);
            }
            delta_seconds += 1;
        };
        let window = self.build_window(
            &name,
            Some(String::new()),
            &path_string,
            EditorOptions::default(),
            now_ms,
        );
        self.register_window(window, now_ms);
        self.present_note(&path_string);
        self.focus_note(&path_string);
    }

    /// Reopen the newest closed note, or open a blank note when none remain.
    pub fn reopen_or_blank_note(&mut self, now_ms: u64) {
        self.cancel_cold_start_default();
        if !self.reopen_last_closed(now_ms) {
            self.open_blank_note(now_ms);
        }
    }

    /// Create or focus a note by name or path.
    pub fn open_note_by_name(&mut self, name_or_path: &str, now_ms: u64) -> Result<(), String> {
        let Some(path) = store::resolve_note_path(&self.env.paths, &self.config, name_or_path)
        else {
            return Err("empty note name".to_string());
        };
        let path_string = path.to_string_lossy().into_owned();
        self.cancel_cold_start_default();
        if self.window_index(&path_string).is_some() {
            self.present_note(&path_string);
            return Ok(());
        }
        let name = file_basename(&path_string);
        let window = self.build_window(&name, None, &path_string, EditorOptions::default(), now_ms);
        self.register_window(window, now_ms);
        self.present_note(&path_string);
        self.focus_note(&path_string);
        Ok(())
    }

    /// Reopen a note without focusing it (session restore).
    pub fn open_note_silent(&mut self, name_or_path: &str, now_ms: u64) {
        let Some(path) = store::resolve_note_path(&self.env.paths, &self.config, name_or_path)
        else {
            return;
        };
        let path_string = path.to_string_lossy().into_owned();
        if self.window_index(&path_string).is_some() {
            return;
        }
        let name = file_basename(&path_string);
        let window = self.build_window(
            &name,
            None,
            &path_string,
            EditorOptions {
                grab_focus: false,
                restoring: true,
            },
            now_ms,
        );
        self.register_window(window, now_ms);
        self.present_note(&path_string);
    }

    /// Close an open note by name or path. The file stays on disk.
    pub fn close_note(&mut self, name_or_path: &str, now_ms: u64) -> Result<(), String> {
        let Some(path) = store::resolve_note_path(&self.env.paths, &self.config, name_or_path)
        else {
            return Err("empty note name".to_string());
        };
        let path_string = path.to_string_lossy().into_owned();
        if self.window_index(&path_string).is_none() {
            return Err(format!("not open: {name_or_path}"));
        }
        self.close_window(&path_string, CloseMode::User, now_ms);
        Ok(())
    }

    /// Single close path: teardown, registry drop, session bookkeeping, destroy.
    pub fn close_window(&mut self, path: &str, mode: CloseMode, now_ms: u64) {
        let Some(index) = self.window_index(path) else {
            return;
        };
        if self.windows[index].editor.is_torn() {
            return;
        }
        self.windows[index].editor.teardown(&mut self.state, now_ms);
        let mut window = self.windows.remove(index);
        window.frame.destroy();
        self.notes.remove(path);
        match mode {
            CloseMode::User => {
                let geometry =
                    self.session
                        .untrack_window(path, &mut self.state, self.hypr.as_mut(), now_ms);
                self.session
                    .record_closed(path, geometry.as_ref(), &mut self.state);
                history_store::prune_history_files(&self.env.paths);
                if self.windows.is_empty() {
                    self.unload_requested = true;
                }
            }
            CloseMode::Unmount | CloseMode::Restart => {}
        }
        if self.windows.is_empty() && self.quit_when_empty {
            self.quit_requested = true;
        }
    }

    /// Drop a window destroyed outside the close path, without recording it
    /// in the closed stack.
    pub fn destroy_backstop(&mut self, path: &str, now_ms: u64) {
        let Some(index) = self.window_index(path) else {
            return;
        };
        let mut window = self.windows.remove(index);
        window.frame.destroy();
        self.notes.remove(path);
        let _ = self
            .session
            .untrack_window(path, &mut self.state, self.hypr.as_mut(), now_ms);
        if self.windows.is_empty() {
            self.unload_requested = true;
            if self.quit_when_empty {
                self.quit_requested = true;
            }
        }
    }

    /// Pop the newest restorable closed note and focus it.
    pub fn reopen_last_closed(&mut self, now_ms: u64) -> bool {
        let Some(path) = self
            .session
            .reopen_last_closed(&mut self.state, self.hypr.as_mut())
        else {
            return false;
        };
        let _ = self.open_note_by_name(&path, now_ms);
        self.present_note(&path);
        self.focus_note(&path);
        true
    }

    /// Names of note files in the storage directory, sorted.
    pub fn note_names(&self) -> Vec<String> {
        store::list_notes(&store::storage_dir(&self.env.paths, &self.config))
    }

    /// Edit chains of open notes as compact JSON, or the no-notes text.
    pub fn history_dump(&self) -> String {
        if self.windows.is_empty() {
            return "no open notes".to_string();
        }
        let infos: Vec<HistoryInfo> = self
            .windows
            .iter()
            .map(|window| window.editor.history_info())
            .collect();
        serde_json::to_string(&infos).unwrap_or_else(|_| "[]".to_string())
    }

    /// Session debug JSON.
    pub fn session_debug_state(&self) -> String {
        self.session.debug_state()
    }

    /// Apply one edit context-menu command to an open note.
    pub fn invoke_context_command(
        &mut self,
        path: &str,
        command: TextEditCommand,
        now_ms: u64,
    ) -> bool {
        let Some(index) = self.window_index(path) else {
            return false;
        };
        if self.windows[index].editor.is_loading() {
            return false;
        }
        let mut changed = false;
        let mut handled = false;
        match command {
            TextEditCommand::Cut => {
                if let Some(image) = self.windows[index].editor.selected_image_for_copy() {
                    let _ = self.image_clipboard.write_image(&image);
                    changed = self.windows[index].editor.delete_selection(now_ms);
                    handled = changed;
                } else if let Some(text) = self.windows[index].editor.cut_selection(now_ms) {
                    self.clipboard.write_text(&text);
                    changed = true;
                    handled = true;
                }
            }
            TextEditCommand::Copy => {
                if let Some(image) = self.windows[index].editor.selected_image_for_copy() {
                    let _ = self.image_clipboard.write_image(&image);
                    handled = true;
                } else if let Some(text) = self.windows[index].editor.selected_text() {
                    self.clipboard.write_text(&text);
                    handled = true;
                }
            }
            TextEditCommand::Paste => {
                let file_images = self.image_clipboard.read_file_images();
                for image in &file_images {
                    changed = self.windows[index].editor.paste_image(image, now_ms) || changed;
                }
                handled = changed;
                if !handled {
                    if let Some(text) = self.clipboard.read_text() {
                        changed = self.windows[index].editor.paste_text(&text, now_ms);
                        handled = changed;
                    } else if let Some(image) = self.image_clipboard.read_image() {
                        changed = self.windows[index].editor.paste_image(&image, now_ms);
                        handled = changed;
                    }
                }
            }
            TextEditCommand::Delete => {
                changed = self.windows[index].editor.delete_selection(now_ms);
                handled = changed;
            }
            TextEditCommand::SelectAll => {
                self.windows[index].editor.select_all_text();
                handled = true;
            }
        }
        self.windows[index].editor.close_context_menu();
        if changed {
            let title = self.windows[index].editor.title().to_string();
            if self.windows[index].frame.title() != title {
                self.windows[index].frame.set_title(title.clone());
                self.session.update_title(path, &title);
            }
            self.reveal_caret(path);
        }
        handled
    }

    fn handle_note_drop(&mut self, path: &str, x: f64, y: f64, paths: &[String]) -> bool {
        if self
            .editor_for(path)
            .is_some_and(|editor| editor.is_loading())
        {
            return false;
        }
        let items = match prepare_note_drop(path, paths) {
            Ok(items) => items,
            Err(error) => {
                eprintln!("tinshell-notes: drop rejected: {error}");
                return false;
            }
        };
        let Some(index) = self.window_index(path) else {
            return false;
        };
        if self.windows[index].editor.is_torn() {
            return false;
        }
        let (width, height) = self.window_dimensions(path);
        let style = crate::style::NotesStyle::from_store(&self.config);
        if self.windows[index].editor.context_menu().is_some() {
            self.windows[index].editor.close_context_menu();
        }
        let _ = self.windows[index]
            .editor
            .place_drop_caret(&style, width, height, x, y);
        let mut changed = false;
        for item in items {
            let inserted = match item {
                NoteDropItem::Image(image) => {
                    self.windows[index].editor.paste_image(&image, self.now)
                }
                NoteDropItem::Link { label, destination } => {
                    let markdown = format!("[{label}]({destination})");
                    self.windows[index].editor.paste_text(&markdown, self.now)
                }
            };
            changed = inserted || changed;
        }
        if changed {
            let title = self.windows[index].editor.title().to_string();
            if self.windows[index].frame.title() != title {
                self.windows[index].frame.set_title(title.clone());
                self.session.update_title(path, &title);
            }
            self.reveal_caret(path);
        }
        changed
    }

    fn reveal_caret(&mut self, path: &str) {
        let (width, height) = self.window_dimensions(path);
        let style = crate::style::NotesStyle::from_store(&self.config);
        if let Some(window) = self
            .windows
            .iter_mut()
            .find(|window| window.path == path && !window.editor.is_torn())
        {
            window.editor.reveal_caret(&style, width, height);
        }
    }

    fn window_dimensions(&self, path: &str) -> (f64, f64) {
        self.windows
            .iter()
            .find(|window| window.path == path && !window.editor.is_torn())
            .map(|window| (window.width, window.height))
            .unwrap_or_else(|| config::window_size(&self.config))
    }

    fn menu_command_at(&self, path: &str, x: f64, y: f64) -> Option<(TextEditCommand, bool)> {
        let window = self.windows.iter().find(|window| window.path == path)?;
        let style = crate::style::NotesStyle::from_store(&self.config);
        let (width, height) = self.window_dimensions(path);
        let menu = window.editor.context_menu_layout(&style, width, height)?;
        let row = menu.row_at(tinshell_draw::Point::new(x, y))?;
        Some((
            row,
            menu.command_at(tinshell_draw::Point::new(x, y)) == Some(row),
        ))
    }

    fn menu_contains(&self, path: &str, x: f64, y: f64) -> bool {
        let Some(window) = self.windows.iter().find(|window| window.path == path) else {
            return false;
        };
        let style = crate::style::NotesStyle::from_store(&self.config);
        let (width, height) = self.window_dimensions(path);
        window
            .editor
            .context_menu_layout(&style, width, height)
            .is_some_and(|menu| menu.contains(tinshell_draw::Point::new(x, y)))
    }

    fn context_menu_key(&mut self, path: &str, key: Key, now_ms: u64) -> Option<NoteKeyAction> {
        let has_menu = self
            .editor_for(path)
            .is_some_and(|editor| editor.context_menu().is_some());
        if !has_menu {
            return None;
        }
        match key {
            Key::Escape => {
                self.editor_for_mut(path)?.close_context_menu();
                Some(NoteKeyAction::Handled)
            }
            Key::Up | Key::Down => {
                let style = crate::style::NotesStyle::from_store(&self.config);
                let (width, height) = self.window_dimensions(path);
                let editor = self.editor_for_mut(path)?;
                let layout = editor.context_menu_layout(&style, width, height)?;
                let enabled: Vec<TextEditCommand> = layout
                    .rows
                    .iter()
                    .filter(|row| row.enabled)
                    .filter_map(|row| match row.kind {
                        tinshell_ui::TextEditRowKind::Command(command) => Some(command),
                        tinshell_ui::TextEditRowKind::Separator => None,
                    })
                    .collect();
                if enabled.is_empty() {
                    return Some(NoteKeyAction::Handled);
                }
                let current = editor
                    .context_menu()
                    .and_then(|state| state.hovered)
                    .and_then(|hovered| enabled.iter().position(|item| *item == hovered));
                let next = match (key, current) {
                    (Key::Down, Some(index)) => (index + 1) % enabled.len(),
                    (Key::Down, None) => 0,
                    (Key::Up, Some(index)) => (index + enabled.len() - 1) % enabled.len(),
                    (Key::Up, None) => enabled.len() - 1,
                    _ => 0,
                };
                if let Some(state) = editor.context_menu_mut() {
                    state.hovered = Some(enabled[next]);
                }
                Some(NoteKeyAction::Handled)
            }
            Key::Enter => {
                let command = self
                    .editor_for(path)
                    .and_then(|editor| editor.context_menu())
                    .and_then(|state| state.hovered);
                if let Some(command) = command {
                    self.invoke_context_command(path, command, now_ms);
                } else {
                    self.editor_for_mut(path)?.close_context_menu();
                }
                Some(NoteKeyAction::Handled)
            }
            _ => {
                self.editor_for_mut(path)?.close_context_menu();
                None
            }
        }
    }

    /// Route one key press into an open note and run its chord actions.
    pub fn handle_note_key(
        &mut self,
        path: &str,
        key: Key,
        modifiers: Modifiers,
        now_ms: u64,
    ) -> NoteKeyAction {
        if self
            .editor_for(path)
            .is_some_and(|editor| editor.is_loading())
        {
            return NoteKeyAction::Ignored;
        }
        if let Some(action) = self.context_menu_key(path, key, now_ms) {
            return action;
        }
        if modifiers.ctrl
            && !modifiers.alt
            && !modifiers.super_key
            && let Key::Character(ch) = key
        {
            match ch.to_ascii_lowercase() {
                'c' => {
                    self.invoke_context_command(path, TextEditCommand::Copy, now_ms);
                    return NoteKeyAction::Handled;
                }
                'x' => {
                    self.invoke_context_command(path, TextEditCommand::Cut, now_ms);
                    return NoteKeyAction::Handled;
                }
                'v' => {
                    self.invoke_context_command(path, TextEditCommand::Paste, now_ms);
                    return NoteKeyAction::Handled;
                }
                _ => {}
            }
        }
        let Some(index) = self.window_index(path) else {
            return NoteKeyAction::Ignored;
        };
        let (width, height) = self.window_dimensions(path);
        let style = crate::style::NotesStyle::from_store(&self.config);
        let action = self.windows[index]
            .editor
            .handle_key_in_view(key, modifiers, now_ms, &style, width, height);
        let title = self.windows[index].editor.title().to_string();
        if self.windows[index].frame.title() != title {
            self.windows[index].frame.set_title(title.clone());
            self.session.update_title(path, &title);
        }
        if action != NoteKeyAction::Ignored {
            self.reveal_caret(path);
        }
        match action {
            NoteKeyAction::SaveAs => {
                self.start_save_as(path, now_ms);
            }
            NoteKeyAction::Reopen => {
                self.reopen_last_closed(now_ms);
            }
            _ => {}
        }
        action
    }

    /// Insert committed multi-character text into one note.
    pub fn type_note_text(&mut self, path: &str, text: &str, now_ms: u64) -> bool {
        let Some(index) = self.window_index(path) else {
            return false;
        };
        if self.windows[index].editor.is_loading() {
            return false;
        }
        let Some(index) = self.window_index(path) else {
            return false;
        };
        let changed = self.windows[index].editor.type_text(text, now_ms);
        if !changed {
            return false;
        }
        let title = self.windows[index].editor.title().to_string();
        if self.windows[index].frame.title() != title {
            self.windows[index].frame.set_title(title.clone());
            self.session.update_title(path, &title);
        }
        self.reveal_caret(path);
        true
    }

    /// Run the save-as prompt for one open note synchronously.
    pub fn save_as_for(&mut self, path: &str, now_ms: u64) -> SaveAsOutcome {
        let Some(index) = self.window_index(path) else {
            return SaveAsOutcome::Skipped;
        };
        self.windows[index].editor.save_as_with(
            &mut self.state,
            &self.config,
            self.prompter.as_mut(),
            now_ms,
        )
    }

    /// Start the save-as prompt off the event loop and apply any ready answer.
    pub fn start_save_as(&mut self, path: &str, now_ms: u64) -> bool {
        let Some(index) = self.window_index(path) else {
            return false;
        };
        let Some(token) = self.windows[index].editor.begin_save_as() else {
            return false;
        };
        let prompt = self.windows[index].editor.save_as_prompt(&self.config);
        let receiver = self.prompter.ask_input_async(&prompt);
        self.save_as_inflight.push(SaveAsInflight {
            path: path.to_string(),
            token,
            receiver,
        });
        self.process_save_as(now_ms);
        true
    }

    /// Drain completed save-as prompts and apply their answers.
    pub fn process_save_as(&mut self, now_ms: u64) {
        if self.save_as_inflight.is_empty() {
            return;
        }
        let mut pending = Vec::new();
        let mut ready = Vec::new();
        for entry in self.save_as_inflight.drain(..) {
            match entry.receiver.try_recv() {
                Ok(answer) => ready.push((entry.path, entry.token, answer)),
                Err(TryRecvError::Empty) => pending.push(entry),
                Err(TryRecvError::Disconnected) => ready.push((entry.path, entry.token, None)),
            }
        }
        self.save_as_inflight = pending;
        for (path, token, answer) in ready {
            self.finish_save_as(&path, token, answer, now_ms);
        }
    }

    fn finish_save_as(&mut self, path: &str, token: u64, answer: Option<String>, _now_ms: u64) {
        let Some(index) = self.window_index(path) else {
            return;
        };
        let outcome =
            self.windows[index]
                .editor
                .apply_save_as(&mut self.state, &self.config, token, answer);
        if let SaveAsOutcome::Saved(target) = outcome {
            self.prompter.notify_saved(&target);
        }
    }

    /// Flush pending edits and settle history when a note loses focus.
    pub fn focus_lost(&mut self, path: &str, now_ms: u64) {
        let Some(index) = self.window_index(path) else {
            return;
        };
        let before = self.windows[index].editor.title().to_string();
        self.windows[index]
            .editor
            .focus_lost(now_ms, &mut self.state, &self.config);
        if self.windows[index].editor.title() != before {
            let title = self.windows[index].editor.title().to_string();
            self.windows[index].frame.set_title(title);
        }
    }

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

fn map_axis_source(source: AxisSource) -> ScrollSource {
    match source {
        AxisSource::Wheel => ScrollSource::Wheel,
        AxisSource::Finger => ScrollSource::Finger,
        AxisSource::Continuous => ScrollSource::Continuous,
        AxisSource::Unknown => ScrollSource::Unknown,
    }
}

impl NotesApp {
    #[allow(clippy::too_many_arguments)]
    fn handle_note_axis(
        &mut self,
        path: &str,
        width: f64,
        height: f64,
        dx: f64,
        dy: f64,
        source: ScrollSource,
        stop: bool,
        timestamp_ms: u64,
    ) {
        let style = crate::style::NotesStyle::from_store(&self.config);
        let Some(index) = self.window_index(path) else {
            return;
        };
        let (content_height, viewport_height) =
            crate::render::editor_scroll_extent(&self.windows[index].editor, &style, width, height);
        self.windows[index].editor.flick_input(
            dx,
            dy,
            source,
            stop,
            timestamp_ms,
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
        if editor.context_menu().is_some() {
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
