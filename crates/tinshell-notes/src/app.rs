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
                    let _ = self.type_note_text(path, text, self.now);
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
                let _ = self.handle_note_key(path, key, mods, self.now);
            }
            WindowEvent::Pointer {
                kind, x, y, serial, ..
            } => {
                let (width, height) = self.window_dimensions(path);
                let menu_open = self
                    .editor_for(path)
                    .is_some_and(|editor| editor.context_menu().is_some());
                if menu_open {
                    match kind {
                        PointerKind::Motion | PointerKind::Enter => {
                            let style = crate::style::NotesStyle::from_store(&self.config);
                            let Some(index) = self.window_index(path) else {
                                return;
                            };
                            let hovered = self.windows[index]
                                .editor
                                .context_menu_layout(&style, width, height)
                                .and_then(|menu| {
                                    menu.command_at(tinshell_draw::Point::new(*x, *y))
                                });
                            if let Some(state) = self.windows[index].editor.context_menu_mut() {
                                state.hovered = hovered;
                            }
                            return;
                        }
                        PointerKind::Press(button) if *button == 0x110 => {
                            let inside = self.menu_contains(path, *x, *y);
                            if !inside && let Some(index) = self.window_index(path) {
                                self.windows[index].editor.close_context_menu();
                            }
                            if !inside {
                                return;
                            }
                            let command = self.menu_command_at(path, *x, *y);
                            if let Some(index) = self.window_index(path)
                                && let Some(state) = self.windows[index].editor.context_menu_mut()
                            {
                                state.pressed = command
                                    .and_then(|(command, enabled)| enabled.then_some(command));
                                state.hovered = state.pressed;
                            }
                            return;
                        }
                        PointerKind::Release(button) if *button == 0x110 => {
                            let command = self.menu_command_at(path, *x, *y);
                            let pressed = self
                                .editor_for(path)
                                .and_then(|editor| editor.context_menu())
                                .and_then(|state| state.pressed);
                            let chosen = match (pressed, command) {
                                (Some(pressed), Some((command, true))) if pressed == command => {
                                    Some(command)
                                }
                                _ => None,
                            };
                            if let Some(command) = chosen {
                                self.invoke_context_command(path, command, self.now);
                            } else if let Some(index) = self.window_index(path)
                                && let Some(state) = self.windows[index].editor.context_menu_mut()
                            {
                                state.pressed = None;
                            }
                            return;
                        }
                        PointerKind::Axis { dx, dy } => {
                            self.handle_note_axis(
                                path,
                                width,
                                height,
                                *dx,
                                *dy,
                                ScrollSource::Wheel,
                                false,
                                self.now,
                            );
                            return;
                        }
                        PointerKind::ScrollAxis {
                            dx,
                            dy,
                            source,
                            stop,
                            timestamp_ms,
                        } => {
                            let source = map_axis_source(*source);
                            self.handle_note_axis(
                                path,
                                width,
                                height,
                                *dx,
                                *dy,
                                source,
                                *stop,
                                *timestamp_ms,
                            );
                            return;
                        }
                        _ => {}
                    }
                }
                if let Some(index) = self.window_index(path) {
                    match kind {
                        PointerKind::Press(button) if is_secondary_button(*button) => {
                            let can_paste = self.clipboard.read_text().is_some()
                                || self.image_clipboard.has_image();
                            self.windows[index]
                                .editor
                                .open_context_menu(width, height, *x, *y, can_paste);
                        }
                        PointerKind::Press(button) if *button == 0x110 => {
                            if self.windows[index].editor.context_menu().is_some() {
                                self.windows[index].editor.close_context_menu();
                                return;
                            }
                            let style = crate::style::NotesStyle::from_store(&self.config);
                            if let Some(destination) = self.windows[index]
                                .editor
                                .link_at(&style, width, height, *x, *y)
                            {
                                if crate::markdown::safe_link_target(&destination).is_some() {
                                    let _ = self.link_opener.open(&destination);
                                }
                                self.focus_note(path);
                                self.windows[index].editor.reset_blink(self.now);
                                return;
                            }
                            let image_path =
                                self.windows[index].editor.selected_image_path_for_drag();
                            if let Some(text) = self.windows[index]
                                .editor
                                .begin_selection_drag(&style, width, height, *x, *y, self.now)
                            {
                                self.note_drag = Some(NoteDragState {
                                    path: path.to_string(),
                                    start_x: *x,
                                    start_y: *y,
                                    serial: *serial,
                                    text,
                                    image_path,
                                    started: false,
                                });
                                self.focus_note(path);
                                return;
                            }
                            self.windows[index]
                                .editor
                                .begin_drag_select(&style, width, height, *x, *y, self.now);
                            self.focus_note(path);
                            self.windows[index].editor.reset_blink(self.now);
                        }
                        PointerKind::Motion | PointerKind::Enter => {
                            let style = crate::style::NotesStyle::from_store(&self.config);
                            let viewport = crate::render::notes_viewport(&style, width, height);
                            let inside_viewport = *x >= viewport.x
                                && *x < viewport.right()
                                && *y >= viewport.y
                                && *y < viewport.bottom();
                            let mut pending = None;
                            let mut fallback_selection = None;
                            if let Some(drag) = self.note_drag.as_mut()
                                && drag.path == path
                                && !drag.started
                            {
                                let dx = *x - drag.start_x;
                                let dy = *y - drag.start_y;
                                if dx * dx + dy * dy
                                    >= NOTE_DRAG_THRESHOLD_PX * NOTE_DRAG_THRESHOLD_PX
                                {
                                    if inside_viewport {
                                        drag.started = true;
                                        let (paths, text) = note_drag_payload(
                                            path,
                                            &drag.text,
                                            drag.image_path.as_deref(),
                                        );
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
                                .scrollbar_pointer_at(&style, width, height, *x, *y, self.now);
                            if self.windows[index].editor.is_dragging_text() {
                                self.windows[index]
                                    .editor
                                    .drag_select_to(&style, width, height, *x, *y, self.now);
                                self.windows[index].editor.reset_blink(self.now);
                            }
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
                        PointerKind::Release(button) if *button == 0x110 => {
                            if let Some(drag) = self.note_drag.take_if(|drag| drag.path == path) {
                                if !drag.started {
                                    let style = crate::style::NotesStyle::from_store(&self.config);
                                    let _ = self.windows[index]
                                        .editor
                                        .place_drop_caret(&style, width, height, *x, *y);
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
                                *dx,
                                *dy,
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
                            let source = map_axis_source(*source);
                            self.handle_note_axis(
                                path,
                                width,
                                height,
                                *dx,
                                *dy,
                                source,
                                *stop,
                                *timestamp_ms,
                            );
                        }
                        _ => {}
                    }
                }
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
mod tests {
    use super::*;

    fn settle_note_loads(app: &mut NotesApp) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            app.poll_loads();
            if !app.windows.iter().any(|window| window.editor.is_loading()) {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "note load timed out");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
    use std::path::{Path, PathBuf};
    use tinshell_app::AppIdentity;
    use tinshell_paths::MapEnv;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tinshell-notes-app-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("home")).unwrap();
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
        AppEnv {
            identity: AppIdentity::development("notes", "notes"),
            paths: Paths::resolve(&map).unwrap(),
        }
    }

    fn pointer_event(kind: PointerKind, x: f64, y: f64) -> WindowEvent {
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

    #[test]
    fn sole_tiled_note_squares_corners_and_updates_on_poll() {
        struct SharedHypr(std::rc::Rc<std::cell::RefCell<Vec<tinshell_app::HyprClient>>>);
        impl HyprlandBridge for SharedHypr {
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
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        let title = app.windows[0].editor.title().to_string();
        let class = app.app_id();
        let own = tinshell_app::HyprClient {
            address: "0x1".into(),
            class,
            title,
            at: vec![0.0, 0.0],
            size: vec![300.0, 250.0],
            workspace: Some(tinshell_app::HyprWorkspace {
                id: Some(1.0),
                name: Some("1".into()),
            }),
            floating: false,
        };
        let clients = std::rc::Rc::new(std::cell::RefCell::new(vec![own.clone()]));
        app.set_hyprland(Box::new(SharedHypr(std::rc::Rc::clone(&clients))));
        let (width, height) = config::window_size(&app.config);
        app.tick(250);
        assert!(app.windows[0].square_corners);
        assert!(
            app.next_deadline()
                .is_some_and(|deadline| deadline <= app.now)
        );
        let square =
            WindowApplication::render_window(&mut app, &path, width as u32, height as u32, 1.0)
                .unwrap();
        assert!(app.windows[0].rendered_square_corners);
        let corner_alpha = |surface: &ImageSurface| {
            let mut alpha = 0;
            let _ = surface.with_data(|data| alpha = data[3]);
            alpha
        };
        assert!(corner_alpha(&square) >= 120);

        let mut peer = own;
        peer.address = "0x2".into();
        peer.class = "other.app".into();
        peer.title = "peer".into();
        clients.borrow_mut().push(peer);
        let poll = app.session.poll_deadline().unwrap();
        app.tick(poll);
        assert!(!app.windows[0].square_corners);
        assert!(
            app.next_deadline()
                .is_some_and(|deadline| deadline <= app.now)
        );
        let rounded =
            WindowApplication::render_window(&mut app, &path, width as u32, height as u32, 1.0)
                .unwrap();
        assert_eq!(corner_alpha(&rounded), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn configure_resizes_window_dimensions_and_renders_full_card_background() {
        let dir = scratch("resize-card");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        for (width, height) in [(640u32, 480u32), (320, 260), (900, 300)] {
            app.window_event(
                &path,
                &WindowEvent::Configure {
                    window: tinshell_app::WindowId(1),
                    width,
                    height,
                },
            );
            assert_eq!(
                app.window_dimensions(&path),
                (f64::from(width), f64::from(height))
            );
            let mut surface = app.render_window(&path, width, height, 1.0).unwrap();
            assert_eq!(
                (surface.width() as u32, surface.height() as u32),
                (width, height)
            );
            let stride = surface.stride() as usize;
            let data = surface.data().unwrap();
            let card_alpha = |x: usize, y: usize| data[y * stride + x * 4 + 3];
            assert!(card_alpha(width as usize - 2, (height / 2) as usize) >= 120);
            assert!(card_alpha((width / 2) as usize, height as usize - 2) >= 120);
            assert_eq!(card_alpha(0, 0), 0);
            assert!(card_alpha((width - 1) as usize, (height / 2) as usize) >= 120);
            assert!(card_alpha((width / 2) as usize, height as usize - 1) >= 120);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn window_events_insert_multi_character_text_move_the_caret_and_scroll() {
        let dir = scratch("input");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        app.window_event(
            &path,
            &WindowEvent::Key {
                window: tinshell_app::WindowId(1),
                keycode: 0,
                keysym: None,
                utf8: Some("héllo".to_string()),
                pressed: true,
                modifiers: tinshell_app::KeyModifiers::default(),
            },
        );
        assert_eq!(app.editor_for(&path).unwrap().text(), "héllo");
        assert_eq!(app.editor_for(&path).unwrap().title(), "héllo");

        let (width, height) = config::window_size(&app.config);
        app.window_event(
            &path,
            &pointer_event(PointerKind::Press(0x110), width - 2.0, height - 2.0),
        );
        let caret = app.editor_for(&path).unwrap().buffer().cursor();
        assert!(caret > 0, "caret stayed at start");

        let long = (0..60)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        app.type_note_text(&path, &long, 1);
        app.window_event(
            &path,
            &pointer_event(PointerKind::Axis { dx: 0.0, dy: 96.0 }, 50.0, 50.0),
        );
        assert!(app.editor_for(&path).unwrap().scroll_offset() > 0.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn holding_enter_inserts_repeated_newlines() {
        let dir = scratch("enter-repeat");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        let enter = |pressed: bool, modifiers| WindowEvent::Key {
            window: tinshell_app::WindowId(1),
            keycode: 28,
            keysym: Some(0xff0d),
            utf8: Some("\r".to_string()),
            pressed,
            modifiers,
        };
        app.window_event(&path, &enter(true, tinshell_app::KeyModifiers::default()));
        for _ in 0..3 {
            app.window_event(&path, &enter(true, tinshell_app::KeyModifiers::default()));
        }
        assert_eq!(app.editor_for(&path).unwrap().text(), "\n\n\n\n");
        assert_eq!(app.editor_for(&path).unwrap().buffer().cursor(), 4);
        app.window_event(&path, &enter(false, tinshell_app::KeyModifiers::default()));
        assert_eq!(app.editor_for(&path).unwrap().text(), "\n\n\n\n");
        app.window_event(
            &path,
            &enter(
                true,
                tinshell_app::KeyModifiers {
                    ctrl: true,
                    ..tinshell_app::KeyModifiers::default()
                },
            ),
        );
        assert_eq!(app.editor_for(&path).unwrap().text(), "\n\n\n\n");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn typing_sixty_characters_keeps_one_window_and_clamps_title() {
        let dir = scratch("typing-churn");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        let mut titles = Vec::new();
        for index in 0..60usize {
            let ch = char::from(b'a' + (index % 26) as u8);
            app.window_event(
                &path,
                &WindowEvent::Key {
                    window: tinshell_app::WindowId(1),
                    keycode: 0,
                    keysym: None,
                    utf8: Some(ch.to_string()),
                    pressed: true,
                    modifiers: tinshell_app::KeyModifiers::default(),
                },
            );
            app.tick((index as u64 + 1) * 200);
            assert_eq!(app.windows.len(), 1, "character {index} duplicated window");
            assert!(app.is_open(&path), "character {index} closed note");
            let bindings = app.window_bindings();
            assert_eq!(bindings.len(), 1);
            assert_eq!(bindings[0].key, path);
            titles.push(app.editor_for(&path).unwrap().title().to_string());
        }
        assert_eq!(titles[0], "a");
        assert_eq!(titles[47].chars().count(), 48);
        assert_eq!(titles[48], titles[47]);
        assert_eq!(titles[59], titles[47]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn modifier_keys_do_not_insert_text_and_shift_selection_still_works() {
        let dir = scratch("modifiers");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        let key = |keysym: u32, utf8: Option<&str>, pressed: bool, modifiers| WindowEvent::Key {
            window: tinshell_app::WindowId(1),
            keycode: 0,
            keysym: Some(keysym),
            utf8: utf8.map(str::to_string),
            pressed,
            modifiers,
        };
        for keysym in [0xffe1, 0xffe3, 0xffe5, 0xffe9, 0xffeb, 0xfe03, 0xff7e] {
            app.window_event(
                &path,
                &key(keysym, None, true, tinshell_app::KeyModifiers::default()),
            );
            app.window_event(
                &path,
                &key(keysym, None, false, tinshell_app::KeyModifiers::default()),
            );
        }
        assert_eq!(app.editor_for(&path).unwrap().text(), "");
        app.window_event(
            &path,
            &key(
                u32::from('a'),
                None,
                true,
                tinshell_app::KeyModifiers::default(),
            ),
        );
        app.window_event(
            &path,
            &key(
                u32::from('b'),
                None,
                true,
                tinshell_app::KeyModifiers::default(),
            ),
        );
        let shift = tinshell_app::KeyModifiers {
            shift: true,
            ..tinshell_app::KeyModifiers::default()
        };
        app.window_event(&path, &key(0xff51, None, true, shift));
        assert_eq!(app.editor_for(&path).unwrap().text(), "ab");
        assert_eq!(
            app.editor_for(&path).unwrap().buffer().selection(),
            Some((1, 2))
        );
        app.window_event(
            &path,
            &key(0xff53, None, true, tinshell_app::KeyModifiers::default()),
        );
        assert_eq!(app.editor_for(&path).unwrap().text(), "ab");
        let _ = std::fs::remove_dir_all(dir);
    }

    struct StubHyprland;

    impl HyprlandBridge for StubHyprland {
        fn eval(&mut self, _code: &str) -> Result<(), String> {
            Ok(())
        }

        fn clients(&mut self) -> Result<Vec<crate::session::HyprClient>, String> {
            Ok(Vec::new())
        }

        fn dispatch(&mut self, _lua: &str) -> Result<(), String> {
            Ok(())
        }
    }

    fn long_note_lines(count: usize) -> String {
        (0..count)
            .map(|index| format!("line {index} with enough words to fill the row"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn pointer_drag_selects_text_between_anchor_and_pointer() {
        let dir = scratch("drag");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        app.type_note_text(&path, "first line\nsecond line", 1);
        let (width, height) = config::window_size(&app.config);
        let caret_point = |app: &mut NotesApp, index: usize| -> (f64, f64) {
            let style = crate::style::NotesStyle::from_store(&app.config);
            let editor = app.editor_for_mut(&path).unwrap();
            editor.buffer_mut().set_cursor(index);
            let input = crate::render::NoteRenderInput::from_editor(editor, 1);
            let geometry = crate::render::note_geometry(&style, &input, width, height);
            let caret = geometry.caret.expect("caret geometry");
            (caret.x + caret.width / 2.0, caret.y + caret.height / 2.0)
        };
        let (sx, sy) = caret_point(&mut app, 2);
        let (ex, ey) = caret_point(&mut app, 11);
        app.window_event(&path, &pointer_event(PointerKind::Press(0x110), sx, sy));
        assert!(app.editor_for(&path).unwrap().is_dragging_text());
        app.window_event(&path, &pointer_event(PointerKind::Motion, ex, ey));
        assert_eq!(
            app.editor_for(&path).unwrap().buffer().selection(),
            Some((2, 11))
        );
        app.window_event(&path, &pointer_event(PointerKind::Release(0x110), ex, ey));
        assert!(!app.editor_for(&path).unwrap().is_dragging_text());
        assert_eq!(
            app.editor_for(&path).unwrap().buffer().selection(),
            Some((2, 11))
        );
        let (sx, sy) = caret_point(&mut app, 8);
        let (ex, ey) = caret_point(&mut app, 3);
        app.window_event(&path, &pointer_event(PointerKind::Press(0x110), sx, sy));
        app.window_event(&path, &pointer_event(PointerKind::Motion, ex, ey));
        app.window_event(&path, &pointer_event(PointerKind::Release(0x110), ex, ey));
        assert_eq!(
            app.editor_for(&path).unwrap().buffer().selection(),
            Some((3, 8))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn drag_select_past_bottom_edge_autoscrolls_extends_selection_and_clamps() {
        let dir = scratch("drag-bottom");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.set_hyprland(Box::new(StubHyprland));
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        let text = long_note_lines(80);
        app.type_note_text(&path, &text, 1);
        app.editor_for_mut(&path)
            .unwrap()
            .buffer_mut()
            .set_cursor(0);
        app.editor_for_mut(&path).unwrap().set_scroll_offset(0.0);
        app.set_now_ms(100);
        let style = crate::style::NotesStyle::from_store(&app.config);
        let (width, height) = config::window_size(&app.config);
        let viewport = crate::render::notes_viewport(&style, width, height);
        let start_x = viewport.x + 24.0;
        let start_y = viewport.y + 12.0;
        app.window_event(
            &path,
            &pointer_event(PointerKind::Press(0x110), start_x, start_y),
        );
        assert!(app.editor_for(&path).unwrap().is_dragging_text());
        let anchor = app.editor_for(&path).unwrap().buffer().cursor();
        let below_y = height + 48.0;
        app.window_event(&path, &pointer_event(PointerKind::Motion, start_x, below_y));
        let after_motion = app.editor_for(&path).unwrap().scroll_offset();
        assert!(after_motion > 0.0, "pointer motion past bottom scrolls");
        let first_end = app
            .editor_for(&path)
            .unwrap()
            .buffer()
            .selection()
            .map(|(_, end)| end)
            .unwrap_or(anchor);
        assert!(first_end > anchor);
        let deadline = app
            .editor_for(&path)
            .unwrap()
            .drag_scroll_deadline()
            .expect("pending drag scroll frame");
        assert_eq!(deadline, 116);
        app.tick(deadline);
        let after_tick = app.editor_for(&path).unwrap().scroll_offset();
        assert!(after_tick > after_motion);
        let second_end = app
            .editor_for(&path)
            .unwrap()
            .buffer()
            .selection()
            .map(|(_, end)| end)
            .unwrap_or(anchor);
        assert!(
            second_end > first_end,
            "selection extends as content scrolls"
        );
        let (content_height, viewport_height) = crate::render::editor_scroll_extent(
            app.editor_for(&path).unwrap(),
            &style,
            width,
            height,
        );
        let max_scroll = (content_height - viewport_height).max(0.0);
        for _ in 0..1000 {
            let Some(deadline) = app.editor_for(&path).unwrap().drag_scroll_deadline() else {
                break;
            };
            app.tick(deadline);
        }
        let clamped = app.editor_for(&path).unwrap().scroll_offset();
        assert!(clamped <= max_scroll + 0.001);
        assert!((clamped - max_scroll).abs() < 0.001);
        assert!(
            app.editor_for(&path)
                .unwrap()
                .drag_scroll_deadline()
                .is_none()
        );
        app.tick(app.now_ms() + 100);
        assert_eq!(app.editor_for(&path).unwrap().scroll_offset(), clamped);
        app.window_event(
            &path,
            &pointer_event(PointerKind::Release(0x110), start_x, below_y),
        );
        assert!(!app.editor_for(&path).unwrap().is_dragging_text());
        assert!(
            app.editor_for(&path)
                .unwrap()
                .buffer()
                .selection()
                .is_some()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn drag_select_past_top_edge_autoscrolls_up_and_clamps_to_zero() {
        let dir = scratch("drag-top");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.set_hyprland(Box::new(StubHyprland));
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        let text = long_note_lines(80);
        app.type_note_text(&path, &text, 1);
        app.set_now_ms(200);
        let style = crate::style::NotesStyle::from_store(&app.config);
        let (width, height) = config::window_size(&app.config);
        let viewport = crate::render::notes_viewport(&style, width, height);
        let (content_height, viewport_height) = crate::render::editor_scroll_extent(
            app.editor_for(&path).unwrap(),
            &style,
            width,
            height,
        );
        let max_scroll = (content_height - viewport_height).max(0.0);
        assert!(max_scroll > 0.0);
        app.editor_for_mut(&path)
            .unwrap()
            .set_scroll_offset(max_scroll);
        let x = viewport.x + 24.0;
        let start_y = viewport.bottom() - 12.0;
        app.window_event(&path, &pointer_event(PointerKind::Press(0x110), x, start_y));
        let anchor = app.editor_for(&path).unwrap().buffer().cursor();
        let above_y = -40.0;
        app.window_event(&path, &pointer_event(PointerKind::Motion, x, above_y));
        let after_motion = app.editor_for(&path).unwrap().scroll_offset();
        assert!(after_motion < max_scroll);
        for _ in 0..1000 {
            let Some(deadline) = app.editor_for(&path).unwrap().drag_scroll_deadline() else {
                break;
            };
            app.tick(deadline);
        }
        assert_eq!(app.editor_for(&path).unwrap().scroll_offset(), 0.0);
        assert!(
            app.editor_for(&path)
                .unwrap()
                .drag_scroll_deadline()
                .is_none()
        );
        let selection = app.editor_for(&path).unwrap().buffer().selection();
        assert!(selection.is_some_and(|(start, end)| start < anchor && end == anchor));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn drag_autoscroll_stops_on_release_leave_blur_and_inside_motion() {
        let dir = scratch("drag-stop");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.set_hyprland(Box::new(StubHyprland));
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        app.type_note_text(&path, &long_note_lines(80), 1);
        app.editor_for_mut(&path)
            .unwrap()
            .buffer_mut()
            .set_cursor(0);
        app.editor_for_mut(&path).unwrap().set_scroll_offset(0.0);
        app.set_now_ms(300);
        let style = crate::style::NotesStyle::from_store(&app.config);
        let (width, height) = config::window_size(&app.config);
        let viewport = crate::render::notes_viewport(&style, width, height);
        let x = viewport.x + 24.0;
        let inside_y = viewport.y + 20.0;
        let below_y = height + 40.0;

        app.window_event(
            &path,
            &pointer_event(PointerKind::Press(0x110), x, inside_y),
        );
        app.window_event(&path, &pointer_event(PointerKind::Motion, x, below_y));
        assert!(
            app.editor_for(&path)
                .unwrap()
                .drag_scroll_deadline()
                .is_some()
        );
        app.window_event(&path, &pointer_event(PointerKind::Motion, x, inside_y));
        assert!(
            app.editor_for(&path)
                .unwrap()
                .drag_scroll_deadline()
                .is_none()
        );
        let inside_scroll = app.editor_for(&path).unwrap().scroll_offset();
        app.tick(app.now_ms() + 100);
        assert_eq!(
            app.editor_for(&path).unwrap().scroll_offset(),
            inside_scroll
        );

        app.window_event(&path, &pointer_event(PointerKind::Motion, x, below_y));
        assert!(
            app.editor_for(&path)
                .unwrap()
                .drag_scroll_deadline()
                .is_some()
        );
        app.window_event(&path, &pointer_event(PointerKind::Leave, 0.0, 0.0));
        assert!(!app.editor_for(&path).unwrap().is_dragging_text());
        assert!(
            app.editor_for(&path)
                .unwrap()
                .drag_scroll_deadline()
                .is_none()
        );
        let left_scroll = app.editor_for(&path).unwrap().scroll_offset();
        app.tick(app.now_ms() + 100);
        assert_eq!(app.editor_for(&path).unwrap().scroll_offset(), left_scroll);

        app.window_event(
            &path,
            &pointer_event(PointerKind::Press(0x110), x, inside_y),
        );
        app.window_event(&path, &pointer_event(PointerKind::Motion, x, below_y));
        assert!(
            app.editor_for(&path)
                .unwrap()
                .drag_scroll_deadline()
                .is_some()
        );
        app.window_event(
            &path,
            &WindowEvent::Focus {
                window: tinshell_app::WindowId(1),
                focused: false,
            },
        );
        assert!(!app.editor_for(&path).unwrap().is_dragging_text());
        assert!(
            app.editor_for(&path)
                .unwrap()
                .drag_scroll_deadline()
                .is_none()
        );
        let blurred_scroll = app.editor_for(&path).unwrap().scroll_offset();
        app.tick(app.now_ms() + 100);
        assert_eq!(
            app.editor_for(&path).unwrap().scroll_offset(),
            blurred_scroll
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pointer_cursor_marks_only_clickable_checkbox_and_link_interiors() {
        let dir = scratch("cursor-clickable");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        let storage = store::storage_dir(&app.env.paths, &app.config);
        std::fs::create_dir_all(&storage).unwrap();
        let text = "- [ ] task\nsee [docs](https://example.com) now";
        std::fs::write(storage.join("cursor-click.md"), text).unwrap();
        app.open_note_by_name("cursor-click", 0).unwrap();
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        let style = crate::style::NotesStyle::from_store(&app.config);
        let (width, height) = config::window_size(&app.config);
        let viewport = crate::render::notes_viewport(&style, width, height);
        let mut checkbox = None;
        let mut link = None;
        let mut y = viewport.y;
        while y < viewport.bottom() && (checkbox.is_none() || link.is_none()) {
            let mut x = viewport.x;
            while x < viewport.right() {
                match crate::render::hit_test_point_in(&style, text, None, width, height, 0.0, x, y)
                {
                    Some(crate::render::NoteHit::Checkbox { .. }) if checkbox.is_none() => {
                        checkbox = Some((x, y));
                    }
                    Some(crate::render::NoteHit::Link { .. }) if link.is_none() => {
                        link = Some((x, y));
                    }
                    _ => {}
                }
                x += 2.0;
            }
            y += 1.0;
        }
        let (cx, cy) = checkbox.expect("checkbox hit point");
        assert_eq!(
            app.pointer_cursor(&path, cx, cy),
            tinshell_ui::CursorRole::Pointer,
            "checkbox interior shows finger pointer cursor"
        );
        let edge_hit = crate::render::hit_test_point_in(
            &style,
            text,
            None,
            width,
            height,
            0.0,
            viewport.x + 0.5,
            cy,
        );
        assert!(matches!(edge_hit, Some(crate::render::NoteHit::Caret(_))));
        assert_eq!(
            app.pointer_cursor(&path, viewport.x + 0.5, cy),
            tinshell_ui::CursorRole::Text,
            "checkbox edge stays text cursor"
        );
        let (lx, ly) = link.expect("link hit point");
        assert_eq!(
            app.pointer_cursor(&path, lx, ly),
            tinshell_ui::CursorRole::Pointer,
            "link interior shows finger pointer cursor"
        );
        let link_edge_hit = crate::render::hit_test_point_in(
            &style,
            text,
            None,
            width,
            height,
            0.0,
            viewport.x + 0.5,
            ly,
        );
        assert!(matches!(
            link_edge_hit,
            Some(crate::render::NoteHit::Caret(_))
        ));
        assert_eq!(
            app.pointer_cursor(&path, viewport.x + 0.5, ly),
            tinshell_ui::CursorRole::Text,
            "outside link stays text cursor"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn fresh_note_opens_immediately_with_unique_window_while_note_open() {
        let dir = scratch("fresh-while-open");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        let storage = store::storage_dir(&app.env.paths, &app.config);
        std::fs::create_dir_all(&storage).unwrap();
        std::fs::write(storage.join("existing.md"), "existing body").unwrap();
        app.open_note_by_name("existing", 0).unwrap();
        settle_note_loads(&mut app);
        let existing = app.windows[0].path.clone();
        app.open_fresh_note(1_000);
        assert_eq!(
            app.windows.len(),
            2,
            "fresh opens immediately while another note is open"
        );
        assert_ne!(app.windows[1].path, existing);
        assert!(app.window_spec_for(&app.windows[1].path).is_some());
        settle_note_loads(&mut app);
        app.open_fresh_note(1_000);
        assert_eq!(app.windows.len(), 3);
        let mut paths: Vec<String> = app
            .windows
            .iter()
            .map(|window| window.path.clone())
            .collect();
        paths.sort();
        paths.dedup();
        assert_eq!(
            paths.len(),
            3,
            "fresh notes get unique paths within one second"
        );
        let bindings = WindowApplication::window_bindings(&app);
        let mut keys: Vec<String> = bindings.iter().map(|binding| binding.key.clone()).collect();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), 3, "every open window has a unique binding key");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pointer_cursor_marks_note_text_surface_and_respects_scrollbar_and_menu() {
        let dir = scratch("cursor");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        let style = crate::style::NotesStyle::from_store(&app.config);
        let (width, height) = config::window_size(&app.config);
        let pad = style.padding.max(0.0);
        let viewport = tinshell_draw::Rect::new(
            pad,
            pad,
            (width - 2.0 * pad).max(0.0),
            (height - 2.0 * pad).max(0.0),
        );
        assert_eq!(
            app.pointer_cursor(&path, viewport.x + 20.0, viewport.y + 20.0),
            tinshell_ui::CursorRole::Text
        );
        assert_eq!(
            app.pointer_cursor(&path, 0.0, 0.0),
            tinshell_ui::CursorRole::Default
        );
        assert_eq!(
            app.pointer_cursor("missing-note", viewport.x + 20.0, viewport.y + 20.0),
            tinshell_ui::CursorRole::Default
        );
        let zone = app.editor_for(&path).unwrap().scrollbar().hover_rect(
            crate::render::notes_scrollbar_viewport(&style, width, height),
        );
        assert_eq!(
            app.pointer_cursor(&path, zone.x + zone.width / 2.0, zone.y + zone.height / 2.0,),
            tinshell_ui::CursorRole::Default
        );
        app.window_event(
            &path,
            &pointer_event(
                PointerKind::Press(0x111),
                viewport.x + 20.0,
                viewport.y + 20.0,
            ),
        );
        assert!(app.editor_for(&path).unwrap().context_menu().is_some());
        assert_eq!(
            app.pointer_cursor(&path, viewport.x + 20.0, viewport.y + 20.0),
            tinshell_ui::CursorRole::Default
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    struct FakeClipboard(std::rc::Rc<std::cell::RefCell<Option<String>>>);

    impl TextClipboard for FakeClipboard {
        fn read_text(&mut self) -> Option<String> {
            self.0.borrow().clone()
        }

        fn write_text(&mut self, text: &str) {
            *self.0.borrow_mut() = Some(text.to_string());
        }
    }

    #[test]
    fn context_menu_opens_on_secondary_click_and_runs_clipboard_commands() {
        let dir = scratch("menu");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        let clipboard = std::rc::Rc::new(std::cell::RefCell::new(Some("paste".to_string())));
        app.set_clipboard(Box::new(FakeClipboard(std::rc::Rc::clone(&clipboard))));
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        app.type_note_text(&path, "alpha beta", 1);
        let (width, height) = config::window_size(&app.config);
        app.window_event(&path, &pointer_event(PointerKind::Press(0x111), 60.0, 40.0));
        let style = crate::style::NotesStyle::from_store(&app.config);
        let menu = app.windows[0]
            .editor
            .context_menu_layout(&style, width, height)
            .expect("menu open");
        assert_eq!(menu.rows.len(), 6);
        assert!(!menu.rows[0].enabled);
        assert!(menu.rows[2].enabled);
        assert!(menu.rows[5].enabled);

        let command = tinshell_ui::TextEditCommand::SelectAll;
        let row = menu
            .rows
            .iter()
            .find(
                |row| matches!(row.kind, tinshell_ui::TextEditRowKind::Command(c) if c == command),
            )
            .unwrap();
        let point = (row.hit.x + 4.0, row.hit.y + row.hit.height / 2.0);
        app.window_event(
            &path,
            &pointer_event(PointerKind::Press(0x110), point.0, point.1),
        );
        app.window_event(
            &path,
            &pointer_event(PointerKind::Release(0x110), point.0, point.1),
        );
        assert_eq!(
            app.editor_for(&path).unwrap().buffer().selection(),
            Some((0, 10))
        );

        app.window_event(&path, &pointer_event(PointerKind::Press(0x111), 60.0, 40.0));
        assert!(app.invoke_context_command(&path, tinshell_ui::TextEditCommand::Copy, 2));
        assert_eq!(clipboard.borrow().as_deref(), Some("alpha beta"));
        assert!(app.editor_for(&path).unwrap().context_menu().is_none());

        app.window_event(&path, &pointer_event(PointerKind::Press(0x111), 60.0, 40.0));
        assert!(app.invoke_context_command(&path, tinshell_ui::TextEditCommand::Delete, 3));
        assert_eq!(app.editor_for(&path).unwrap().text(), "");

        app.window_event(&path, &pointer_event(PointerKind::Press(0x111), 60.0, 40.0));
        assert!(app.invoke_context_command(&path, tinshell_ui::TextEditCommand::Paste, 4));
        assert_eq!(app.editor_for(&path).unwrap().text(), "alpha beta");

        *clipboard.borrow_mut() = None;
        app.window_event(&path, &pointer_event(PointerKind::Press(0x111), 60.0, 40.0));
        let menu = app.windows[0]
            .editor
            .context_menu_layout(&style, width, height)
            .unwrap();
        assert!(!menu.rows[2].enabled);
        app.window_event(&path, &pointer_event(PointerKind::Press(0x110), 1.0, 1.0));
        assert!(app.editor_for(&path).unwrap().context_menu().is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn word_edit_shortcuts_and_clipboard_chords_edit_note_text() {
        let dir = scratch("note-shortcuts");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        let clipboard = std::rc::Rc::new(std::cell::RefCell::new(Some("paste".to_string())));
        app.set_clipboard(Box::new(FakeClipboard(std::rc::Rc::clone(&clipboard))));
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        app.type_note_text(&path, "alpha beta", 0);
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        app.handle_note_key(&path, Key::Backspace, ctrl, 1);
        assert_eq!(app.editor_for(&path).unwrap().text(), "alpha ");
        app.handle_note_key(&path, Key::Character('a'), ctrl, 2);
        assert_eq!(
            app.editor_for(&path).unwrap().buffer().selection(),
            Some((0, 6))
        );
        app.handle_note_key(&path, Key::Character('c'), ctrl, 3);
        assert_eq!(clipboard.borrow().as_deref(), Some("alpha "));
        app.handle_note_key(&path, Key::Character('x'), ctrl, 4);
        assert_eq!(app.editor_for(&path).unwrap().text(), "");
        app.handle_note_key(&path, Key::Character('v'), ctrl, 5);
        assert_eq!(app.editor_for(&path).unwrap().text(), "alpha ");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn caret_blink_schedules_frames_and_stops_with_selection_or_timeout() {
        let dir = scratch("blink");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        app.type_note_text(&path, "abc", 0);
        app.tick(100);
        assert_eq!(
            app.editor_for(&path).unwrap().blink_deadline(100),
            Some(900)
        );
        app.editor_for_mut(&path).unwrap().buffer_mut().select_all();
        assert!(app.editor_for(&path).unwrap().blink_deadline(100).is_none());
        app.editor_for_mut(&path)
            .unwrap()
            .buffer_mut()
            .clear_selection();
        assert_eq!(
            app.editor_for(&path).unwrap().blink_deadline(100),
            Some(900)
        );
        app.tick(10_200);
        assert!(
            app.editor_for(&path)
                .unwrap()
                .blink_deadline(10_200)
                .is_none()
        );
        assert!(
            app.next_deadline().is_none(),
            "idle note still arms a redraw deadline"
        );
        assert!(app.session.poll_deadline().is_some());
        assert!(app.wake_deadline().is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn overlay_scrollbar_shows_on_scroll_and_hover_and_times_out() {
        let dir = scratch("scrollbar");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        let long = (0..40)
            .map(|index| format!("line {index}"))
            .collect::<Vec<_>>()
            .join("\n");
        app.type_note_text(&path, &long, 0);
        let (width, height) = config::window_size(&app.config);
        assert!(!app.editor_for(&path).unwrap().scroll_indicator_visible(0));

        app.window_event(
            &path,
            &pointer_event(
                PointerKind::Axis { dx: 0.0, dy: -48.0 },
                width / 2.0,
                height / 2.0,
            ),
        );
        let editor = app.editor_for(&path).unwrap();
        assert!(editor.scroll_offset() > 0.0);
        assert!(editor.scroll_indicator_visible(0));
        assert_eq!(editor.scroll_indicator_deadline(0), Some(1000));
        app.tick(1000);
        assert!(
            app.editor_for(&path)
                .unwrap()
                .scroll_indicator_visible(1000),
            "idle deadline starts the shared scrollbar fade"
        );
        assert_eq!(
            app.editor_for(&path)
                .unwrap()
                .scroll_indicator_deadline(1000),
            Some(1017)
        );
        app.tick(1160);
        assert!(
            !app.editor_for(&path)
                .unwrap()
                .scroll_indicator_visible(1160)
        );

        app.window_event(
            &path,
            &pointer_event(PointerKind::Motion, width - 10.0, height / 2.0),
        );
        assert!(app.editor_for(&path).unwrap().scrollbar_hovered());
        assert!(
            app.editor_for(&path)
                .unwrap()
                .scroll_indicator_visible(1160)
        );
        assert_eq!(
            app.editor_for(&path)
                .unwrap()
                .scroll_indicator_deadline(1160),
            Some(1177)
        );
        app.tick(1320);
        assert_eq!(
            app.editor_for(&path)
                .unwrap()
                .scroll_indicator_deadline(1320),
            None
        );
        assert!(
            app.editor_for(&path)
                .unwrap()
                .scroll_indicator_visible(1320)
        );
        app.window_event(
            &path,
            &pointer_event(PointerKind::Motion, width / 2.0, height / 2.0),
        );
        assert!(!app.editor_for(&path).unwrap().scrollbar_hovered());
        assert_eq!(
            app.editor_for(&path)
                .unwrap()
                .scroll_indicator_deadline(1320),
            Some(1337)
        );
        app.tick(1480);
        assert_eq!(
            app.editor_for(&path)
                .unwrap()
                .scroll_indicator_deadline(1480),
            Some(2320)
        );
        app.window_event(
            &path,
            &pointer_event(PointerKind::Leave, width - 10.0, height / 2.0),
        );
        assert!(!app.editor_for(&path).unwrap().scrollbar_hovered());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn double_click_selects_the_word_under_the_pointer() {
        let dir = scratch("double-click");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        app.type_note_text(&path, "alpha beta gamma", 0);
        let (width, height) = config::window_size(&app.config);
        let style = crate::style::NotesStyle::from_store(&app.config);
        app.editor_for_mut(&path)
            .unwrap()
            .buffer_mut()
            .set_cursor(8);
        let input = crate::render::NoteRenderInput::from_editor(app.editor_for(&path).unwrap(), 0);
        let geometry = crate::render::note_geometry(&style, &input, width, height);
        let caret = geometry.caret.expect("caret geometry");
        let y = caret.y + caret.height / 2.0;
        let x = caret.x;
        app.window_event(&path, &pointer_event(PointerKind::Press(0x110), x, y));
        app.window_event(&path, &pointer_event(PointerKind::Release(0x110), x, y));
        app.window_event(&path, &pointer_event(PointerKind::Press(0x110), x, y));
        assert_eq!(
            app.editor_for(&path).unwrap().buffer().selection(),
            Some((6, 10))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn typing_autoscrolls_to_keep_the_caret_visible() {
        let dir = scratch("autoscroll");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        let long = (0..80)
            .map(|index| format!("line {index}"))
            .collect::<Vec<_>>()
            .join("\n");
        app.type_note_text(&path, &long, 0);
        let (width, height) = config::window_size(&app.config);
        let style = crate::style::NotesStyle::from_store(&app.config);
        let editor = app.editor_for(&path).unwrap();
        assert!(editor.scroll_offset() > 0.0, "caret stayed below viewport");
        let input = crate::render::NoteRenderInput::from_editor(editor, 0);
        let geometry = crate::render::note_geometry(&style, &input, width, height);
        let caret = geometry.caret.expect("visible caret");
        assert!(caret.y >= geometry.viewport.y - 0.01);
        assert!(caret.y + caret.height <= geometry.viewport.bottom() + 1.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn wheel_scroll_uses_raw_pointer_delta_pixels() {
        let dir = scratch("scroll-rate");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        let long = (0..80)
            .map(|index| format!("line {index}"))
            .collect::<Vec<_>>()
            .join("\n");
        app.type_note_text(&path, &long, 0);
        app.editor_for_mut(&path).unwrap().set_scroll_offset(0.0);
        let (width, height) = config::window_size(&app.config);
        app.window_event(
            &path,
            &pointer_event(
                PointerKind::Axis { dx: 0.0, dy: 15.0 },
                width / 2.0,
                height / 2.0,
            ),
        );
        assert_eq!(app.editor_for(&path).unwrap().scroll_offset(), 15.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn touchpad_flick_glides_note_scroll_and_cancels_on_press_and_wheel() {
        let dir = scratch("flick-scroll");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        let long = (0..120)
            .map(|index| format!("line {index}"))
            .collect::<Vec<_>>()
            .join("\n");
        app.type_note_text(&path, &long, 0);
        app.editor_for_mut(&path).unwrap().set_scroll_offset(0.0);
        let (width, height) = config::window_size(&app.config);
        let touchpad = |dy: f64, stop: bool, timestamp_ms: u64| WindowEvent::Pointer {
            window: tinshell_app::WindowId(1),
            kind: PointerKind::ScrollAxis {
                dx: 0.0,
                dy,
                source: AxisSource::Finger,
                stop,
                timestamp_ms,
            },
            source: tinshell_app::InputSource::Pointer,
            x: width / 2.0,
            y: height / 2.0,
            modifiers: Default::default(),
            serial: None,
        };
        app.window_event(&path, &touchpad(16.0, false, 100));
        app.window_event(&path, &touchpad(16.0, false, 116));
        let immediate = app.editor_for(&path).unwrap().scroll_offset();
        assert!(immediate >= 31.0, "immediate {immediate}");
        app.window_event(&path, &touchpad(0.0, true, 132));
        app.tick(148);
        let glided = app.editor_for(&path).unwrap().scroll_offset();
        assert!(glided > immediate, "flick glided {glided} from {immediate}");
        let held = glided;
        app.window_event(
            &path,
            &pointer_event(PointerKind::Press(0x110), width / 2.0, height / 2.0),
        );
        app.tick(164);
        assert!((app.editor_for(&path).unwrap().scroll_offset() - held).abs() < 1e-6);

        app.window_event(&path, &touchpad(20.0, false, 200));
        app.window_event(&path, &touchpad(0.0, true, 216));
        let before_wheel = app.editor_for(&path).unwrap().scroll_offset();
        app.window_event(
            &path,
            &pointer_event(
                PointerKind::Axis { dx: 0.0, dy: 15.0 },
                width / 2.0,
                height / 2.0,
            ),
        );
        let stepped = app.editor_for(&path).unwrap().scroll_offset();
        assert!(stepped > before_wheel);
        app.tick(232);
        assert!((app.editor_for(&path).unwrap().scroll_offset() - stepped).abs() < 1e-6);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn touchpad_drag_timeline_follows_raw_deltas_and_coasts_monotonically() {
        let dir = scratch("flick-timeline");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        let long = (0..160)
            .map(|index| format!("line {index}"))
            .collect::<Vec<_>>()
            .join("\n");
        app.type_note_text(&path, &long, 0);
        app.editor_for_mut(&path).unwrap().set_scroll_offset(0.0);
        let (width, height) = config::window_size(&app.config);
        let touchpad = |dy: f64, stop: bool, timestamp_ms: u64| WindowEvent::Pointer {
            window: tinshell_app::WindowId(1),
            kind: PointerKind::ScrollAxis {
                dx: 0.0,
                dy,
                source: AxisSource::Finger,
                stop,
                timestamp_ms,
            },
            source: tinshell_app::InputSource::Pointer,
            x: width / 2.0,
            y: height / 2.0,
            modifiers: Default::default(),
            serial: None,
        };
        let mut raw = 0.0;
        let mut timestamp = 1_000u64;
        let frame_delta = 7.25;
        for _ in 0..12 {
            app.window_event(&path, &touchpad(frame_delta, false, timestamp));
            raw += frame_delta;
            let offset = app.editor_for(&path).unwrap().scroll_offset();
            assert!(
                (offset - raw).abs() < 1e-6,
                "drag offset {offset} diverged from raw {raw}"
            );
            timestamp += 16;
        }
        let release = timestamp + 8;
        app.window_event(&path, &touchpad(0.0, true, release));
        let at_lift = app.editor_for(&path).unwrap().scroll_offset();
        assert!((at_lift - raw).abs() < 1e-6, "stop frame moved offset");
        app.tick(release);
        assert!((app.editor_for(&path).unwrap().scroll_offset() - at_lift).abs() < 1e-6);
        let mut steps = Vec::new();
        let mut now = release;
        let mut previous = at_lift;
        while let Some(deadline) = app.editor_for(&path).unwrap().flick_deadline(now) {
            if deadline > now + 5_000 || steps.len() > 300 {
                break;
            }
            now = deadline;
            app.tick(now);
            let offset = app.editor_for(&path).unwrap().scroll_offset();
            steps.push(offset - previous);
            previous = offset;
        }
        assert!(steps.len() > 8, "coast settled too fast: {steps:?}");
        let per_frame = (frame_delta / 16.0) * (1000.0 / 60.0);
        assert!(
            steps[0] > 0.0 && steps[0] <= per_frame + 1e-6,
            "first post-lift step {} exceeds {per_frame} per frame",
            steps[0]
        );
        for pair in steps.windows(2) {
            assert!(
                pair[1] <= pair[0] + 1e-9,
                "notes coast accelerated after lift: {pair:?}"
            );
        }
        assert!(app.editor_for(&path).unwrap().flick_deadline(now).is_none());

        let before_reversal = app.editor_for(&path).unwrap().scroll_offset();
        let reverse_ts = now + 100;
        app.window_event(&path, &touchpad(-6.0, false, reverse_ts));
        assert_eq!(
            app.editor_for(&path).unwrap().scroll_offset(),
            before_reversal - 6.0
        );
        app.window_event(
            &path,
            &pointer_event(PointerKind::Press(0x110), width / 2.0, height / 2.0),
        );
        app.tick(reverse_ts + 80);
        assert_eq!(
            app.editor_for(&path).unwrap().scroll_offset(),
            before_reversal - 6.0,
            "press did not cancel the new touch gesture"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn click_maps_through_current_wrap_after_lines_shrink() {
        let dir = scratch("stale-click");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        app.type_note_text(
            &path,
            &(0..80)
                .map(|i| format!("line {i}"))
                .collect::<Vec<_>>()
                .join("\n"),
            0,
        );
        let (width, height) = config::window_size(&app.config);
        let style = crate::style::NotesStyle::from_store(&app.config);
        let editor = app.editor_for_mut(&path).unwrap();
        editor.buffer_mut().set_text("alpha\nbeta\ngamma");
        editor.buffer_mut().set_cursor(6);
        editor.set_scroll_offset(9999.0);
        let input = crate::render::NoteRenderInput::from_editor(editor, 0);
        let geometry = crate::render::note_geometry(&style, &input, width, height);
        let caret = geometry.caret.expect("caret geometry");
        app.window_event(
            &path,
            &pointer_event(
                PointerKind::Press(0x110),
                caret.x,
                caret.y + caret.height / 2.0,
            ),
        );
        assert_eq!(app.editor_for(&path).unwrap().buffer().cursor(), 6);
        assert_eq!(app.editor_for(&path).unwrap().scroll_offset(), 0.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn up_and_down_move_through_wrapped_visual_lines() {
        let dir = scratch("visual-lines");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        let text = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau";
        app.type_note_text(&path, text, 0);
        app.editor_for_mut(&path)
            .unwrap()
            .buffer_mut()
            .set_cursor(0);
        let mods = Modifiers::default();
        assert_eq!(
            app.handle_note_key(&path, Key::Down, mods, 1),
            NoteKeyAction::Handled
        );
        let down = app.editor_for(&path).unwrap().buffer().cursor();
        assert!(down > 0, "down did not leave the first line");
        assert_eq!(
            app.handle_note_key(&path, Key::Up, mods, 2),
            NoteKeyAction::Handled
        );
        assert_eq!(app.editor_for(&path).unwrap().buffer().cursor(), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn focus_loss_flushes_pending_note_edits() {
        let dir = scratch("focus-loss");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        app.type_note_text(&path, "pending body", 5);
        assert!(app.editor_for(&path).unwrap().save_deadline().is_some());
        app.window_event(
            &path,
            &WindowEvent::Focus {
                window: tinshell_app::WindowId(1),
                focused: false,
            },
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "pending body");
        assert!(app.editor_for(&path).unwrap().save_deadline().is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    struct SharedImageClipboard(
        std::rc::Rc<std::cell::RefCell<crate::clipboard::FakeImageClipboard>>,
    );

    impl crate::clipboard::ImageClipboard for SharedImageClipboard {
        fn has_image(&mut self) -> bool {
            self.0.borrow_mut().has_image()
        }

        fn read_image(&mut self) -> Option<crate::images::ClipboardImage> {
            self.0.borrow_mut().read_image()
        }

        fn write_image(&mut self, image: &crate::images::ClipboardImage) -> bool {
            self.0.borrow_mut().write_image(image)
        }
    }

    fn fixture_png(width: i32, height: i32) -> Vec<u8> {
        let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, width, height).unwrap();
        surface.flush();
        let mut bytes = Vec::new();
        surface.write_to_png(&mut bytes).unwrap();
        bytes
    }

    fn gif_lzw(indices: &[u8], min_code_size: u8) -> Vec<u8> {
        let clear = 1u16 << min_code_size;
        let end = clear + 1;
        let code_size = min_code_size + 1;
        let mut bits = Vec::new();
        let emit = |code: u16, bits: &mut Vec<u8>| {
            for bit in 0..code_size {
                bits.push(((code >> bit) & 1) as u8);
            }
        };
        for index in indices {
            emit(clear, &mut bits);
            emit(u16::from(*index), &mut bits);
        }
        emit(clear, &mut bits);
        emit(end, &mut bits);
        let mut out = Vec::new();
        for chunk in bits.chunks(8) {
            let mut byte = 0u8;
            for (bit, value) in chunk.iter().enumerate() {
                byte |= value << bit;
            }
            out.push(byte);
        }
        out
    }

    fn gif_sub_blocks(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for chunk in data.chunks(255) {
            out.push(chunk.len() as u8);
            out.extend_from_slice(chunk);
        }
        out.push(0);
        out
    }

    fn fixture_gif(width: u16, height: u16) -> Vec<u8> {
        let mut gif = Vec::new();
        gif.extend_from_slice(b"GIF89a");
        gif.extend_from_slice(&width.to_le_bytes());
        gif.extend_from_slice(&height.to_le_bytes());
        gif.push(0x80);
        gif.extend_from_slice(&[0, 0]);
        gif.extend_from_slice(&[255, 0, 0, 0, 0, 255]);
        for (index, delay_cs) in [(0u8, 10u16), (1u8, 20u16)] {
            gif.extend_from_slice(&[0x21, 0xf9, 0x04, 0x00]);
            gif.extend_from_slice(&delay_cs.to_le_bytes());
            gif.extend_from_slice(&[0x00, 0x00]);
            gif.extend_from_slice(&[0x2c, 0, 0, 0, 0]);
            gif.extend_from_slice(&width.to_le_bytes());
            gif.extend_from_slice(&height.to_le_bytes());
            gif.push(0);
            gif.push(2);
            let pixels = vec![index; usize::from(width) * usize::from(height)];
            gif.extend_from_slice(&gif_sub_blocks(&gif_lzw(&pixels, 2)));
        }
        gif.push(0x3b);
        gif
    }

    fn image_colour_pixels(surface: &mut cairo::ImageSurface) -> (usize, usize) {
        surface.flush();
        let mut red = 0usize;
        let mut blue = 0usize;
        surface
            .with_data(|data| {
                for pixel in data.chunks_exact(4) {
                    if pixel[3] < 200 {
                        continue;
                    }
                    let blue_channel = u16::from(pixel[0]);
                    let green_channel = u16::from(pixel[1]);
                    let red_channel = u16::from(pixel[2]);
                    if red_channel > 200 && green_channel < 60 && blue_channel < 60 {
                        red += 1;
                    } else if blue_channel > 200 && red_channel < 60 && green_channel < 60 {
                        blue += 1;
                    }
                }
            })
            .unwrap();
        (red, blue)
    }

    #[test]
    fn image_paste_copy_cut_delete_and_text_precedence_use_injected_clipboard() {
        use crate::clipboard::FakeImageClipboard;
        use crate::images::{ClipboardImage, ImageFormat, MAX_PASTE_BYTES};
        use std::cell::RefCell;
        use std::rc::Rc;

        let dir = scratch("image-clipboard");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        let text_clipboard = Rc::new(RefCell::new(None::<String>));
        struct FakeText(Rc<RefCell<Option<String>>>);
        impl TextClipboard for FakeText {
            fn read_text(&mut self) -> Option<String> {
                self.0.borrow().clone()
            }
            fn write_text(&mut self, text: &str) {
                *self.0.borrow_mut() = Some(text.to_string());
            }
        }
        app.set_clipboard(Box::new(FakeText(Rc::clone(&text_clipboard))));
        let image_state = Rc::new(RefCell::new(FakeImageClipboard {
            available: Some(ClipboardImage {
                bytes: fixture_png(8, 4),
                format: ImageFormat::Png,
            }),
            writes: Vec::new(),
            allow_writes: true,
        }));
        app.set_image_clipboard(Box::new(SharedImageClipboard(Rc::clone(&image_state))));
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();

        // Text wins when both flavours are offered.
        *text_clipboard.borrow_mut() = Some("hello".to_string());
        assert!(app.invoke_context_command(&path, tinshell_ui::TextEditCommand::Paste, 10));
        assert_eq!(app.editor_for(&path).unwrap().text(), "hello");
        assert!(image_state.borrow().writes.is_empty());

        // Image-only selection pastes a markdown block and writes the asset.
        *text_clipboard.borrow_mut() = None;
        app.type_note_text(&path, "", 11);
        assert!(app.invoke_context_command(&path, tinshell_ui::TextEditCommand::Paste, 20));
        let patched = app.editor_for(&path).unwrap().text().to_string();
        assert!(
            patched.starts_with("hello\n![image]("),
            "patched: {patched}"
        );
        let image_line = patched.lines().nth(1).unwrap();
        let start = "hello\n".chars().count();
        let end = start + image_line.chars().count();
        let assets = crate::images::assets_dir_for_note(Path::new(&path));
        assert_eq!(std::fs::read_dir(&assets).unwrap().count(), 1);

        // Right-click Paste is enabled for image-only selection.
        app.window_event(&path, &pointer_event(PointerKind::Press(0x111), 60.0, 40.0));
        let (width, height) = config::window_size(&app.config);
        let style = crate::style::NotesStyle::from_store(&app.config);
        let menu = app.windows[0]
            .editor
            .context_menu_layout(&style, width, height)
            .expect("menu open");
        assert!(menu.rows[2].enabled);
        app.window_event(&path, &pointer_event(PointerKind::Press(0x110), 1.0, 1.0));

        // Pointer press on the image block selects its token.
        let mut input =
            crate::render::NoteRenderInput::from_editor(app.editor_for(&path).unwrap(), 21);
        input.selection = Some((start, end));
        let geometry = crate::render::note_geometry(&style, &input, width, height);
        let rect = geometry.selection[0];
        app.window_event(
            &path,
            &pointer_event(
                PointerKind::Press(0x110),
                rect.x + 4.0,
                rect.y + rect.height / 2.0,
            ),
        );
        assert_eq!(
            app.editor_for(&path).unwrap().buffer().selection(),
            Some((start, end))
        );
        app.window_event(
            &path,
            &pointer_event(
                PointerKind::Release(0x110),
                rect.x + 4.0,
                rect.y + rect.height / 2.0,
            ),
        );

        // Copy and Cut of an exact image selection write image bytes, not text.
        assert!(app.invoke_context_command(&path, tinshell_ui::TextEditCommand::Copy, 22));
        assert_eq!(image_state.borrow().writes.len(), 1);
        assert!(text_clipboard.borrow().is_none());
        assert_eq!(
            image_state.borrow().writes[0].bytes,
            image_state.borrow().available.as_ref().unwrap().bytes
        );
        assert!(app.invoke_context_command(&path, tinshell_ui::TextEditCommand::Cut, 23));
        assert_eq!(image_state.borrow().writes.len(), 2);
        assert!(text_clipboard.borrow().is_none());
        assert_eq!(app.editor_for(&path).unwrap().text(), "hello\n");
        assert!(std::fs::read_dir(&assets).unwrap().count() == 1);
        assert!(app.editor_for_mut(&path).unwrap().undo(24));
        assert_eq!(app.editor_for(&path).unwrap().text(), patched);

        // A mixed text+image selection still copies markdown text.
        app.editor_for_mut(&path)
            .unwrap()
            .buffer_mut()
            .select_range(start - 1, end);
        assert!(app.invoke_context_command(&path, tinshell_ui::TextEditCommand::Copy, 241));
        assert_eq!(image_state.borrow().writes.len(), 2);
        assert!(
            text_clipboard
                .borrow()
                .as_deref()
                .unwrap()
                .starts_with('\n')
        );
        *text_clipboard.borrow_mut() = None;

        // Delete and large/corrupt payload rejection leave assets intact.
        app.editor_for_mut(&path)
            .unwrap()
            .buffer_mut()
            .select_range(start, end);
        assert!(app.invoke_context_command(&path, tinshell_ui::TextEditCommand::Delete, 25));
        assert_eq!(app.editor_for(&path).unwrap().text(), "hello\n");
        assert!(std::fs::read_dir(&assets).unwrap().count() == 1);

        image_state.borrow_mut().available = Some(ClipboardImage {
            bytes: b"not an image".to_vec(),
            format: ImageFormat::Png,
        });
        let before = app.editor_for(&path).unwrap().text().to_string();
        assert!(!app.invoke_context_command(&path, tinshell_ui::TextEditCommand::Paste, 26));
        assert_eq!(app.editor_for(&path).unwrap().text(), before);
        image_state.borrow_mut().available = Some(ClipboardImage {
            bytes: vec![0u8; MAX_PASTE_BYTES + 1],
            format: ImageFormat::Png,
        });
        assert!(!app.invoke_context_command(&path, tinshell_ui::TextEditCommand::Paste, 27));
        assert_eq!(app.editor_for(&path).unwrap().text(), before);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn production_image_paste_writes_asset_and_image_markdown_line() {
        use crate::clipboard::SystemClipboard;
        use crate::clipboard::test_support::install;
        use tinshell_paths::Deployment;

        let dir = scratch("production-image-paste");
        let png = fixture_png(8, 4);
        let programs = install(&dir.join("fake-image"), "image/png", &[("image/png", &png)]);
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.set_clipboard(Box::new(SystemClipboard::with_programs(
            Deployment::Production,
            &programs.paste,
            &programs.copy,
        )));
        app.set_image_clipboard(Box::new(SystemClipboard::with_programs(
            Deployment::Production,
            &programs.paste,
            &programs.copy,
        )));
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();

        assert!(app.invoke_context_command(&path, tinshell_ui::TextEditCommand::Paste, 10));
        let text = app.editor_for(&path).unwrap().text().to_string();
        assert!(text.starts_with("![image]("), "text: {text:?}");
        assert!(!text.contains('\u{FFFD}'), "binary text inserted: {text:?}");
        let parsed = crate::images::parse_image_line(text.trim_end()).expect("markdown image");
        assert_eq!(parsed.alt, "image");
        let asset = crate::images::resolve_image_path(Path::new(&path), &parsed.destination)
            .expect("resolved asset path");
        assert_eq!(std::fs::read(&asset).unwrap(), png);
        let calls = std::fs::read_to_string(&programs.marker).unwrap();
        assert!(calls.contains("--list-types"), "calls: {calls}");
        assert!(calls.contains("--type image/png"), "calls: {calls}");
        assert!(!calls.contains("--type text/plain"), "calls: {calls}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn production_text_paste_wins_over_image_flavour() {
        use crate::clipboard::SystemClipboard;
        use crate::clipboard::test_support::install;
        use tinshell_paths::Deployment;

        let dir = scratch("production-text-paste");
        let png = fixture_png(8, 4);
        let programs = install(
            &dir.join("fake-text"),
            "text/plain;charset=utf-8\nimage/png",
            &[
                ("text/plain;charset=utf-8", b"hello text"),
                ("image/png", &png),
            ],
        );
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.set_clipboard(Box::new(SystemClipboard::with_programs(
            Deployment::Production,
            &programs.paste,
            &programs.copy,
        )));
        app.set_image_clipboard(Box::new(SystemClipboard::with_programs(
            Deployment::Production,
            &programs.paste,
            &programs.copy,
        )));
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();

        assert!(app.invoke_context_command(&path, tinshell_ui::TextEditCommand::Paste, 10));
        assert_eq!(app.editor_for(&path).unwrap().text(), "hello text");
        let assets = crate::images::assets_dir_for_note(Path::new(&path));
        assert!(!assets.exists());
        let calls = std::fs::read_to_string(&programs.marker).unwrap();
        assert!(
            calls.contains("--type text/plain;charset=utf-8 --no-newline"),
            "calls: {calls}"
        );
        assert!(!calls.contains("--type image/png"), "calls: {calls}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn production_file_uri_image_paste_embeds_image_not_path_text() {
        use crate::clipboard::SystemClipboard;
        use crate::clipboard::test_support::install;
        use tinshell_app::clipboard::{URI_LIST_MIME, file_uri};
        use tinshell_paths::Deployment;

        for (case, types, with_plain_text) in [
            ("uri-only", URI_LIST_MIME, false),
            (
                "uri-with-plain",
                "text/plain;charset=utf-8\ntext/uri-list",
                true,
            ),
        ] {
            let dir = scratch(&format!("production-uri-image-paste-{case}"));
            let png = fixture_png(9, 5);
            let image_path = dir.join("Pasted Picture.png");
            std::fs::write(&image_path, &png).unwrap();
            let uri = file_uri(&image_path.to_string_lossy());
            let payload = format!("{uri}\r\n");
            let mut payloads: Vec<(&str, &[u8])> = vec![(URI_LIST_MIME, payload.as_bytes())];
            if with_plain_text {
                payloads.push(("text/plain;charset=utf-8", uri.as_bytes()));
            }
            let programs = install(&dir.join("fake"), types, &payloads);
            let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
            app.set_clipboard(Box::new(SystemClipboard::with_programs(
                Deployment::Production,
                &programs.paste,
                &programs.copy,
            )));
            app.set_image_clipboard(Box::new(SystemClipboard::with_programs(
                Deployment::Production,
                &programs.paste,
                &programs.copy,
            )));
            app.open_fresh_note(0);
            settle_note_loads(&mut app);
            let path = app.windows[0].path.clone();

            assert!(app.invoke_context_command(&path, tinshell_ui::TextEditCommand::Paste, 10));
            let text = app.editor_for(&path).unwrap().text().to_string();
            assert!(text.starts_with("![image]("), "{case}: {text:?}");
            assert!(!text.contains("file://"), "{case}: {text:?}");
            let parsed = crate::images::parse_image_line(text.trim_end()).expect("markdown");
            let asset = crate::images::resolve_image_path(Path::new(&path), &parsed.destination)
                .expect("resolved asset");
            assert_eq!(std::fs::read(&asset).unwrap(), png, "{case}");
            let calls = std::fs::read_to_string(&programs.marker).unwrap();
            assert!(calls.contains("--type text/uri-list"), "{case}: {calls}");
            assert!(!calls.contains("--type text/plain"), "{case}: {calls}");
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn production_non_image_file_list_pastes_uri_text_fallback() {
        use crate::clipboard::SystemClipboard;
        use crate::clipboard::test_support::install;
        use tinshell_app::clipboard::{URI_LIST_MIME, file_uri};
        use tinshell_paths::Deployment;

        let dir = scratch("production-uri-text-fallback");
        let file_path = dir.join("notes.txt");
        std::fs::write(&file_path, "plain file").unwrap();
        let uri = file_uri(&file_path.to_string_lossy());
        let payload = format!("{uri}\r\n");
        let programs = install(
            &dir.join("fake"),
            URI_LIST_MIME,
            &[(URI_LIST_MIME, payload.as_bytes())],
        );
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.set_clipboard(Box::new(SystemClipboard::with_programs(
            Deployment::Production,
            &programs.paste,
            &programs.copy,
        )));
        app.set_image_clipboard(Box::new(SystemClipboard::with_programs(
            Deployment::Production,
            &programs.paste,
            &programs.copy,
        )));
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();

        assert!(app.invoke_context_command(&path, tinshell_ui::TextEditCommand::Paste, 10));
        assert_eq!(app.editor_for(&path).unwrap().text(), uri);
        assert!(!crate::images::assets_dir_for_note(Path::new(&path)).exists());
        let calls = std::fs::read_to_string(&programs.marker).unwrap();
        assert!(calls.contains("--type text/uri-list"), "calls: {calls}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn production_invalid_utf8_clipboard_payload_never_becomes_note_text() {
        use crate::clipboard::SystemClipboard;
        use crate::clipboard::test_support::install;
        use tinshell_paths::Deployment;

        let dir = scratch("production-binary-paste");
        let png = fixture_png(8, 4);
        let programs = install(
            &dir.join("fake-binary"),
            "text/plain\nimage/png",
            &[("text/plain", &png), ("image/png", &png)],
        );
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.set_clipboard(Box::new(SystemClipboard::with_programs(
            Deployment::Production,
            &programs.paste,
            &programs.copy,
        )));
        app.set_image_clipboard(Box::new(SystemClipboard::with_programs(
            Deployment::Production,
            &programs.paste,
            &programs.copy,
        )));
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();

        assert!(!app.invoke_context_command(&path, tinshell_ui::TextEditCommand::Paste, 10));
        assert_eq!(app.editor_for(&path).unwrap().text(), "");
        let assets = crate::images::assets_dir_for_note(Path::new(&path));
        assert!(!assets.exists());
        let calls = std::fs::read_to_string(&programs.marker).unwrap();
        assert!(calls.contains("--type text/plain"), "calls: {calls}");
        assert!(!calls.contains("--type image/png"), "calls: {calls}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn drop_embeds_image_asset_and_inserts_markdown_link_for_plain_file() {
        let dir = scratch("drop-embed-link");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        let note_parent = Path::new(&path).parent().unwrap().to_path_buf();
        let image_path = note_parent.join("dropped image.png");
        let image_bytes = fixture_png(11, 7);
        std::fs::write(&image_path, &image_bytes).unwrap();
        let text_path = note_parent.join("hello world.txt");
        std::fs::write(&text_path, "plain").unwrap();

        app.window_event(
            &path,
            &WindowEvent::DndDrop {
                window: tinshell_app::WindowId(1),
                x: 20.0,
                y: 20.0,
                paths: vec![
                    image_path.to_string_lossy().into_owned(),
                    text_path.to_string_lossy().into_owned(),
                ],
                action: tinshell_app::DragAction::Copy,
            },
        );
        let text = app.editor_for(&path).unwrap().text().to_string();
        let image_line = text
            .lines()
            .find(|line| line.starts_with("![image]("))
            .expect("image markdown inserted");
        let parsed = crate::images::parse_image_line(image_line).unwrap();
        let asset = crate::images::resolve_image_path(Path::new(&path), &parsed.destination)
            .expect("asset resolves");
        assert_eq!(std::fs::read(asset).unwrap(), image_bytes);
        assert!(
            text.contains("[hello world.txt](hello%20world.txt)"),
            "link markdown: {text:?}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn drop_rejects_missing_escaping_and_corrupt_image_paths_without_changing_note() {
        let dir = scratch("drop-reject");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        app.type_note_text(&path, "keep", 1);
        let note_parent = Path::new(&path).parent().unwrap().to_path_buf();
        let corrupt = note_parent.join("corrupt.png");
        std::fs::write(&corrupt, b"not a png").unwrap();
        let escaping = format!("{}/../outside.txt", note_parent.to_string_lossy());
        let directory = note_parent.join("folder");
        std::fs::create_dir_all(&directory).unwrap();
        for paths in [
            Vec::new(),
            vec![
                note_parent
                    .join("missing.txt")
                    .to_string_lossy()
                    .into_owned(),
            ],
            vec![escaping],
            vec![corrupt.to_string_lossy().into_owned()],
            vec![directory.to_string_lossy().into_owned()],
        ] {
            app.window_event(
                &path,
                &WindowEvent::DndDrop {
                    window: tinshell_app::WindowId(1),
                    x: 20.0,
                    y: 20.0,
                    paths,
                    action: tinshell_app::DragAction::Copy,
                },
            );
            assert_eq!(app.editor_for(&path).unwrap().text(), "keep");
            assert!(
                !crate::images::assets_dir_for_note(Path::new(&path)).exists(),
                "rejected drop must not create assets"
            );
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn drag_source_offers_note_uri_and_selection_text_payload() {
        let dir = scratch("drag-source-payload");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        app.type_note_text(&path, "hello world", 1);
        let (width, height) = config::window_size(&app.config);
        let style = crate::style::NotesStyle::from_store(&app.config);
        let caret_point = |app: &mut NotesApp, index: usize| -> (f64, f64) {
            let editor = app.editor_for_mut(&path).unwrap();
            editor.buffer_mut().set_cursor(index);
            let input = crate::render::NoteRenderInput::from_editor(editor, 1);
            let geometry = crate::render::note_geometry(&style, &input, width, height);
            let caret = geometry.caret.expect("caret geometry");
            (caret.x + caret.width / 2.0, caret.y + caret.height / 2.0)
        };
        let (sx, sy) = caret_point(&mut app, 2);
        app.editor_for_mut(&path)
            .unwrap()
            .buffer_mut()
            .select_range(0, 5);
        app.window_event(
            &path,
            &WindowEvent::Pointer {
                window: tinshell_app::WindowId(1),
                kind: PointerKind::Press(0x110),
                source: tinshell_app::InputSource::Pointer,
                x: sx,
                y: sy,
                modifiers: Default::default(),
                serial: Some(7),
            },
        );
        app.window_event(
            &path,
            &WindowEvent::Pointer {
                window: tinshell_app::WindowId(1),
                kind: PointerKind::Motion,
                source: tinshell_app::InputSource::Pointer,
                x: sx + 24.0,
                y: sy + 12.0,
                modifiers: Default::default(),
                serial: None,
            },
        );
        let request = WindowApplication::take_drag_start(&mut app).expect("drag start");
        assert_eq!(request.serial, 7);
        assert_eq!(request.paths, vec![path.clone()]);
        assert_eq!(request.text.as_deref(), Some("hello"));
        assert_eq!((request.icon.width(), request.icon.height()), (42, 42));
        assert_eq!(
            note_drag_payload(&path, "", None),
            (vec![path.clone()], None)
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn drag_source_offers_image_uri_without_markdown_for_exact_image_block_selection() {
        let dir = scratch("drag-image-uri");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        let asset =
            crate::images::save_image_asset(Path::new(&path), &fixture_png(40, 20)).unwrap();
        let markdown = crate::images::image_markdown("pic", &asset.relative_link);
        app.type_note_text(&path, &markdown, 1);
        app.flush_all(1000);
        let markdown_chars = markdown.chars().count();
        app.editor_for_mut(&path)
            .unwrap()
            .buffer_mut()
            .select_range(0, markdown_chars);
        let (width, height) = config::window_size(&app.config);
        let style = crate::style::NotesStyle::from_store(&app.config);
        let viewport = crate::render::notes_viewport(&style, width, height);
        let (sx, sy) = (viewport.x + 20.0, viewport.y + 20.0);
        app.window_event(
            &path,
            &WindowEvent::Pointer {
                window: tinshell_app::WindowId(1),
                kind: PointerKind::Press(0x110),
                source: tinshell_app::InputSource::Pointer,
                x: sx,
                y: sy,
                modifiers: Default::default(),
                serial: Some(9),
            },
        );
        app.window_event(
            &path,
            &WindowEvent::Pointer {
                window: tinshell_app::WindowId(1),
                kind: PointerKind::Motion,
                source: tinshell_app::InputSource::Pointer,
                x: sx + 24.0,
                y: sy + 12.0,
                modifiers: Default::default(),
                serial: None,
            },
        );
        let request = WindowApplication::take_drag_start(&mut app).expect("image drag start");
        assert_eq!(request.serial, 9);
        assert_eq!(
            request.paths,
            vec![note_uri_path(&asset.path.to_string_lossy())]
        );
        assert_eq!(request.text, None, "image drag must not send markdown text");
        let uri_list = tinshell_app::clipboard::uri_list_payload(&request.paths);
        assert!(uri_list.starts_with("file://"));
        assert!(uri_list.ends_with("\r\n"));
        assert!(uri_list.contains(&asset.file_name));
        assert!(!uri_list.contains("!["));
        app.window_event(
            &path,
            &WindowEvent::Pointer {
                window: tinshell_app::WindowId(1),
                kind: PointerKind::Release(0x110),
                source: tinshell_app::InputSource::Pointer,
                x: sx + 24.0,
                y: sy + 12.0,
                modifiers: Default::default(),
                serial: None,
            },
        );

        let mixed_text = format!("{markdown}\nplain");
        app.editor_for_mut(&path)
            .unwrap()
            .buffer_mut()
            .set_text(mixed_text.clone());
        let selection_len = mixed_text.chars().count();
        app.editor_for_mut(&path)
            .unwrap()
            .buffer_mut()
            .select_range(0, selection_len);
        app.window_event(
            &path,
            &WindowEvent::Pointer {
                window: tinshell_app::WindowId(1),
                kind: PointerKind::Press(0x110),
                source: tinshell_app::InputSource::Pointer,
                x: sx,
                y: sy,
                modifiers: Default::default(),
                serial: Some(10),
            },
        );
        app.window_event(
            &path,
            &WindowEvent::Pointer {
                window: tinshell_app::WindowId(1),
                kind: PointerKind::Motion,
                source: tinshell_app::InputSource::Pointer,
                x: sx + 24.0,
                y: sy + 12.0,
                modifiers: Default::default(),
                serial: None,
            },
        );
        let mixed = WindowApplication::take_drag_start(&mut app).expect("mixed drag start");
        assert_eq!(mixed.paths, vec![path.clone()]);
        assert_eq!(mixed.text.as_deref(), Some(mixed_text.as_str()));
        app.window_event(
            &path,
            &WindowEvent::Pointer {
                window: tinshell_app::WindowId(1),
                kind: PointerKind::Release(0x110),
                source: tinshell_app::InputSource::Pointer,
                x: sx + 24.0,
                y: sy + 12.0,
                modifiers: Default::default(),
                serial: None,
            },
        );

        let missing = "![pic](missing.png)";
        app.editor_for_mut(&path)
            .unwrap()
            .buffer_mut()
            .set_text(missing);
        app.editor_for_mut(&path)
            .unwrap()
            .buffer_mut()
            .select_range(0, missing.chars().count());
        let (mx, my) = (viewport.x + 10.0, viewport.y + 8.0);
        app.window_event(
            &path,
            &WindowEvent::Pointer {
                window: tinshell_app::WindowId(1),
                kind: PointerKind::Press(0x110),
                source: tinshell_app::InputSource::Pointer,
                x: mx,
                y: my,
                modifiers: Default::default(),
                serial: Some(11),
            },
        );
        app.window_event(
            &path,
            &WindowEvent::Pointer {
                window: tinshell_app::WindowId(1),
                kind: PointerKind::Motion,
                source: tinshell_app::InputSource::Pointer,
                x: mx + 24.0,
                y: my + 12.0,
                modifiers: Default::default(),
                serial: None,
            },
        );
        let missing_request =
            WindowApplication::take_drag_start(&mut app).expect("missing image fallback drag");
        assert_eq!(missing_request.paths, vec![path.clone()]);
        assert_eq!(missing_request.text.as_deref(), Some(missing));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn gif_paste_and_drop_preserve_gif_assets_and_markdown_blocks() {
        use crate::clipboard::FakeImageClipboard;
        use crate::images::{ClipboardImage, ImageFormat};
        use std::cell::RefCell;
        use std::rc::Rc;

        let dir = scratch("gif-paste-drop");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        let gif = fixture_gif(20, 20);
        let state = Rc::new(RefCell::new(FakeImageClipboard {
            available: Some(ClipboardImage {
                bytes: gif.clone(),
                format: ImageFormat::Gif,
            }),
            writes: Vec::new(),
            allow_writes: true,
        }));
        app.set_image_clipboard(Box::new(SharedImageClipboard(Rc::clone(&state))));
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        assert!(app.invoke_context_command(&path, tinshell_ui::TextEditCommand::Paste, 10));
        let pasted = app.editor_for(&path).unwrap().text().to_string();
        assert!(pasted.contains(".gif)"), "{pasted:?}");
        let parsed = crate::images::parse_image_line(pasted.lines().next().unwrap()).unwrap();
        let asset = crate::images::resolve_image_path(Path::new(&path), &parsed.destination)
            .expect("gif asset resolves");
        assert_eq!(asset.extension().and_then(|ext| ext.to_str()), Some("gif"));
        assert_eq!(std::fs::read(&asset).unwrap(), gif);

        let dropped_gif = fixture_gif(20, 20);
        let dropped = Path::new(&path).parent().unwrap().join("dropped.gif");
        std::fs::write(&dropped, &dropped_gif).unwrap();
        app.window_event(
            &path,
            &WindowEvent::DndDrop {
                window: tinshell_app::WindowId(1),
                x: 20.0,
                y: 20.0,
                paths: vec![dropped.to_string_lossy().into_owned()],
                action: tinshell_app::DragAction::Copy,
            },
        );
        let dropped_text = app.editor_for(&path).unwrap().text().to_string();
        let gif_lines: Vec<&str> = dropped_text
            .lines()
            .filter(|line| line.starts_with("![image](") && line.ends_with(".gif)"))
            .collect();
        assert_eq!(
            gif_lines.len(),
            2,
            "both GIF embeds present: {dropped_text:?}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn animated_gif_advances_on_note_deadline_and_pauses_unfocused() {
        let dir = scratch("gif-animation");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        let gif = fixture_gif(20, 20);
        let asset = crate::images::save_image_asset(Path::new(&path), &gif).unwrap();
        let markdown = crate::images::image_markdown("gif", &asset.relative_link);
        app.type_note_text(&path, &markdown, 1);
        app.flush_all(1000);
        app.set_now_ms(1000);
        app.focus_note(&path);
        assert_eq!(
            app.editor_for(&path)
                .unwrap()
                .image_animation_deadline(1000),
            Some(1100)
        );
        let (width, height) = config::window_size(&app.config);
        let mut first = <NotesApp as WindowApplication>::render_window(
            &mut app,
            &path,
            width as u32,
            height as u32,
            1.0,
        )
        .unwrap();
        let (red_first, blue_first) = image_colour_pixels(&mut first);
        assert!(red_first > 0 && blue_first == 0, "first frame red");
        app.tick(1100);
        let mut second = <NotesApp as WindowApplication>::render_window(
            &mut app,
            &path,
            width as u32,
            height as u32,
            1.0,
        )
        .unwrap();
        let (red_second, blue_second) = image_colour_pixels(&mut second);
        assert!(blue_second > 0 && red_second == 0, "second frame blue");
        assert!(
            app.editor_for(&path)
                .unwrap()
                .animation_cached_surface_count()
                <= 1,
            "animated frame surfaces must stay bounded to the current frame"
        );
        assert_eq!(
            app.editor_for(&path)
                .unwrap()
                .image_animation_deadline(1100),
            Some(1300)
        );
        app.window_event(
            &path,
            &WindowEvent::Focus {
                window: tinshell_app::WindowId(1),
                focused: false,
            },
        );
        assert!(
            app.editor_for(&path)
                .unwrap()
                .image_animation_deadline(1100)
                .is_none(),
            "unfocused note must pause animation deadlines"
        );
        app.window_event(
            &path,
            &WindowEvent::Focus {
                window: tinshell_app::WindowId(1),
                focused: true,
            },
        );
        assert!(
            app.editor_for(&path)
                .unwrap()
                .image_animation_deadline(1100)
                .is_some(),
            "refocused note resumes animation deadlines"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn offscreen_gif_does_not_schedule_animation_deadline_in_view() {
        let dir = scratch("gif-offscreen-deadline");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        let gif = fixture_gif(20, 20);
        let asset = crate::images::save_image_asset(Path::new(&path), &gif).unwrap();
        let markdown = crate::images::image_markdown("gif", &asset.relative_link);
        let text = format!("{markdown}\n{}", "line\n".repeat(80));
        app.type_note_text(&path, &text, 1);
        app.flush_all(1000);
        app.set_now_ms(1000);
        app.focus_note(&path);
        app.editor_for_mut(&path).unwrap().set_scroll_offset(0.0);
        let (width, height) = config::window_size(&app.config);
        let style = crate::style::NotesStyle::from_store(&app.config);
        let _ = <NotesApp as WindowApplication>::render_window(
            &mut app,
            &path,
            width as u32,
            height as u32,
            1.0,
        )
        .unwrap();
        assert!(
            app.editor_for(&path)
                .unwrap()
                .image_animation_deadline_in_view(1000, &style, width, height)
                .is_some(),
            "visible gif must arm a deadline"
        );
        app.editor_for_mut(&path)
            .unwrap()
            .set_scroll_offset(100_000.0);
        assert!(
            app.editor_for(&path)
                .unwrap()
                .image_animation_deadline_in_view(1000, &style, width, height)
                .is_none(),
            "offscreen gif must not arm a deadline"
        );
        app.editor_for_mut(&path).unwrap().set_scroll_offset(0.0);
        assert!(
            app.editor_for(&path)
                .unwrap()
                .image_animation_deadline_in_view(1000, &style, width, height)
                .is_some(),
            "scrolling gif back into view rearms the deadline"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn static_png_and_corrupt_gif_do_not_schedule_animation_deadlines() {
        let dir = scratch("gif-static-corrupt");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        let png_asset =
            crate::images::save_image_asset(Path::new(&path), &fixture_png(20, 20)).unwrap();
        let png_markdown = crate::images::image_markdown("png", &png_asset.relative_link);
        app.type_note_text(&path, &png_markdown, 1);
        app.flush_all(1000);
        app.set_now_ms(1000);
        app.focus_note(&path);
        assert!(
            app.editor_for(&path)
                .unwrap()
                .image_animation_deadline(1000)
                .is_none(),
            "static PNG must not arm animation deadlines"
        );

        let corrupt = Path::new(&path).parent().unwrap().join("corrupt.gif");
        std::fs::write(&corrupt, b"GIF89a\x01\x00").unwrap();
        assert!(
            crate::images::resolve_image_line(Some(Path::new(&path)), "![bad](corrupt.gif)", 0)
                .is_none(),
            "corrupt GIF falls back to literal markdown"
        );
        app.type_note_text(&path, "\n![bad](corrupt.gif)", 2);
        assert!(
            app.editor_for(&path)
                .unwrap()
                .image_animation_deadline(1000)
                .is_none(),
            "corrupt GIF must not arm animation deadlines"
        );
        let (width, height) = config::window_size(&app.config);
        assert!(
            <NotesApp as WindowApplication>::render_window(
                &mut app,
                &path,
                width as u32,
                height as u32,
                1.0,
            )
            .is_ok()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn large_note_render_is_cached_visible_bounded_and_idle_arms_no_redraw() {
        let dir = scratch("large-note-cache");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        let text: String = (0..3000)
            .map(|index| format!("line {index} sample body text for wrapping measurement"))
            .collect::<Vec<_>>()
            .join("\n");
        app.type_note_text(&path, &text, 0);
        let (width, height) = config::window_size(&app.config);
        let style = crate::style::NotesStyle::from_store(&app.config);
        let target = tinshell_ui::RenderTarget::new(width, height, 1.0);
        let editor = app.editor_for(&path).unwrap();
        let _ = editor.note_geometry(&style, width, height, 0);
        let _ = crate::render::render_editor_surface(editor, &style, target, 0).unwrap();
        let (lines, retained, builds, misses) = editor.layout_cache().borrow().test_stats();
        assert_eq!(lines, 3000);
        assert_eq!(misses, 3000);
        assert!(retained > 0 && retained < 200, "retained {retained}");
        assert!(builds > 0 && builds < 200, "builds {builds}");
        let _ = crate::render::render_editor_surface(editor, &style, target, 0).unwrap();
        let (_, retained_repeat, builds_repeat, _) = editor.layout_cache().borrow().test_stats();
        assert_eq!(builds_repeat, builds);
        assert_eq!(retained_repeat, retained);
        let _ = editor.note_geometry(&style, width, height, 0);
        let (_, _, builds_geometry, _) = editor.layout_cache().borrow().test_stats();
        assert_eq!(builds_geometry, builds);
        let full_builds_before = editor.layout_cache().borrow().test_full_builds();
        assert!(app.editor_for_mut(&path).unwrap().type_text("z", 1));
        let editor = app.editor_for(&path).unwrap();
        let _ = crate::render::render_editor_surface(editor, &style, target, 1).unwrap();
        let (edited_lines, _, _, edit_misses) = editor.layout_cache().borrow().test_stats();
        assert_eq!(edited_lines, 3000);
        assert!(edit_misses <= 2, "typing remeasured {edit_misses} lines");
        assert_eq!(
            editor.layout_cache().borrow().test_full_builds(),
            full_builds_before
        );

        app.tick(10_200);
        assert!(app.next_deadline().is_none());
        assert!(app.session.poll_deadline().is_some());
        assert!(app.wake_deadline().is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn link_click_routes_through_link_opener_and_refuses_unsafe_urls() {
        struct Recorder(std::sync::Arc<std::sync::Mutex<Vec<String>>>);
        impl NoteLinkOpener for Recorder {
            fn open(&mut self, target: &str) -> Result<(), String> {
                self.0.lock().unwrap().push(target.to_string());
                Ok(())
            }
        }
        let dir = scratch("link-click");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        let opened = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        app.set_link_opener(Box::new(Recorder(opened.clone())));
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        app.type_note_text(&path, "see [docs](https://example.com) now", 1);
        let (width, height) = app.window_dimensions(&path);
        let style = crate::style::NotesStyle::from_store(&app.config);
        let geometry = app.windows[0]
            .editor
            .note_geometry(&style, width, height, 1);
        let text = app.editor_for(&path).unwrap().text().to_string();
        let mut point = None;
        let mut x = geometry.viewport.x;
        while x < geometry.viewport.right() {
            let y = geometry.viewport.y + geometry.line_height / 2.0;
            if let Some(crate::render::NoteHit::Link { .. }) =
                crate::render::hit_test_point_in(&style, &text, None, width, height, 0.0, x, y)
            {
                point = Some((x, y));
                break;
            }
            x += 0.5;
        }
        let (link_x, link_y) = point.expect("rendered link hit region");
        app.window_event(
            &path,
            &pointer_event(PointerKind::Press(0x110), link_x, link_y),
        );
        assert_eq!(opened.lock().unwrap().as_slice(), ["https://example.com"]);

        app.type_note_text(&path, " [bad](javascript:alert(1))", 2);
        let text = app.editor_for(&path).unwrap().text().to_string();
        let mut bad_point = None;
        let mut bad_x = geometry.viewport.x;
        while bad_x < geometry.viewport.right() {
            let y = geometry.viewport.y + geometry.line_height / 2.0;
            if let Some(crate::render::NoteHit::Link { destination, .. }) =
                crate::render::hit_test_point_in(&style, &text, None, width, height, 0.0, bad_x, y)
                && destination == "javascript:alert(1)"
            {
                bad_point = Some((bad_x, y));
                break;
            }
            bad_x += 0.5;
        }
        let (bad_x, bad_y) = bad_point.expect("unsafe link styled region");
        app.window_event(
            &path,
            &pointer_event(PointerKind::Press(0x110), bad_x, bad_y),
        );
        assert_eq!(opened.lock().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn checkbox_click_toggles_raw_marker_and_undo_restores_it() {
        let dir = scratch("checkbox-click");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        app.open_fresh_note(0);
        settle_note_loads(&mut app);
        let path = app.windows[0].path.clone();
        app.type_note_text(&path, "- [ ] task", 1);
        let (width, height) = app.window_dimensions(&path);
        let style = crate::style::NotesStyle::from_store(&app.config);
        let geometry = app.windows[0]
            .editor
            .note_geometry(&style, width, height, 1);
        let text = app.editor_for(&path).unwrap().text().to_string();
        let mut point = None;
        let mut x = geometry.viewport.x;
        while x < geometry.viewport.x + 40.0 {
            let y = geometry.viewport.y + geometry.line_height / 2.0;
            if let Some(crate::render::NoteHit::Checkbox { .. }) =
                crate::render::hit_test_point_in(&style, &text, None, width, height, 0.0, x, y)
            {
                point = Some((x, y));
                break;
            }
            x += 0.5;
        }
        let (check_x, check_y) = point.expect("checkbox hit region");
        app.window_event(
            &path,
            &pointer_event(PointerKind::Press(0x110), check_x, check_y),
        );
        assert_eq!(app.editor_for(&path).unwrap().text(), "- [x] task");
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        assert_eq!(
            app.handle_note_key(&path, Key::Character('z'), ctrl, 2),
            NoteKeyAction::Handled
        );
        assert_eq!(app.editor_for(&path).unwrap().text(), "- [ ] task");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn deferred_loading_placeholder_blocks_interactions_then_applies_content() {
        let dir = scratch("deferred-load");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        let storage = store::storage_dir(&app.env.paths, &app.config);
        std::fs::create_dir_all(&storage).unwrap();
        let path = storage.join("deferred.md").to_string_lossy().into_owned();
        std::fs::write(&path, "loaded body").unwrap();
        app.open_note_by_name("deferred", 0).unwrap();
        assert_eq!(app.windows.len(), 1);
        assert!(app.windows[0].editor.is_loading());
        assert!(
            app.next_deadline()
                .is_some_and(|deadline| deadline <= app.now + 16)
        );
        app.advance_loading_frames(140);
        assert_eq!(app.windows[0].editor.loading_frame(), 1);

        let (width, height) = config::window_size(&app.config);
        let placeholder =
            WindowApplication::render_window(&mut app, &path, width as u32, height as u32, 1.0)
                .unwrap();
        let mut placeholder_center_alpha = 0u8;
        let stride = placeholder.stride() as usize;
        placeholder
            .with_data(|data| {
                let offset = (height as usize / 2) * stride + (width as usize / 2) * 4;
                placeholder_center_alpha = data[offset + 3];
            })
            .unwrap();
        assert!(placeholder_center_alpha > 0);

        assert!(!app.type_note_text(&path, "blocked", 1));
        assert_eq!(
            app.handle_note_key(&path, Key::Character('x'), Modifiers::default(), 2),
            NoteKeyAction::Ignored
        );
        assert!(!app.invoke_context_command(&path, TextEditCommand::SelectAll, 3));
        app.window_event(&path, &pointer_event(PointerKind::Press(0x110), 30.0, 30.0));
        app.window_event(
            &path,
            &WindowEvent::DndDrop {
                window: tinshell_app::WindowId(1),
                x: 30.0,
                y: 30.0,
                paths: vec!["/tmp/not-allowed.png".into()],
                action: tinshell_app::DragAction::Copy,
            },
        );
        assert_eq!(
            WindowApplication::pointer_cursor(&app, &path, 10.0, 10.0),
            tinshell_ui::CursorRole::Default
        );
        assert!(app.windows[0].editor.text().is_empty());
        assert!(app.windows[0].editor.context_menu().is_none());
        assert!(WindowApplication::take_drag_start(&mut app).is_none());

        settle_note_loads(&mut app);
        assert!(!app.windows[0].editor.is_loading());
        assert_eq!(app.windows[0].editor.text(), "loaded body");
        assert!(app.type_note_text(&path, "!", 4));
        assert_eq!(app.windows[0].editor.text(), "!loaded body");
        let loaded =
            WindowApplication::render_window(&mut app, &path, width as u32, height as u32, 1.0)
                .unwrap();
        let mut placeholder_bytes = Vec::new();
        placeholder
            .with_data(|data| placeholder_bytes.extend_from_slice(data))
            .unwrap();
        let mut loaded_bytes = Vec::new();
        loaded
            .with_data(|data| loaded_bytes.extend_from_slice(data))
            .unwrap();
        assert_ne!(placeholder_bytes, loaded_bytes);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn deferred_restore_keeps_geometry_and_view_then_reveals_on_load() {
        let dir = scratch("deferred-restore");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        let storage = store::storage_dir(&app.env.paths, &app.config);
        std::fs::create_dir_all(&storage).unwrap();
        let path = storage.join("restored.md").to_string_lossy().into_owned();
        std::fs::write(&path, "restored body text").unwrap();
        app.state.set_notes(&[OpenNoteEntry {
            path: path.clone(),
            ws: 3.0,
            x: 10.0,
            y: 20.0,
            w: 320.0,
            h: 260.0,
            cursor: Some(7),
            selection: Some((2, 7)),
            scroll_offset: Some(14.0),
            ..OpenNoteEntry::default()
        }]);
        app.open_note_silent("restored", 0);
        assert_eq!(app.windows.len(), 1);
        assert!(app.windows[0].editor.is_loading());
        app.window_event(
            &path,
            &WindowEvent::Configure {
                window: tinshell_app::WindowId(1),
                width: 360,
                height: 280,
            },
        );
        assert_eq!(
            (app.windows[0].width, app.windows[0].height),
            (360.0, 280.0)
        );
        settle_note_loads(&mut app);
        assert!(!app.windows[0].editor.is_loading());
        assert!(app.windows[0].editor.is_restoring());
        assert_eq!(
            (app.windows[0].width, app.windows[0].height),
            (360.0, 280.0)
        );
        assert_eq!(app.windows[0].editor.buffer().cursor(), 7);
        assert_eq!(app.windows[0].editor.buffer().selection(), Some((2, 7)));
        assert_eq!(app.windows[0].editor.scroll_offset(), 14.0);
        app.reveal_note(&path, 500);
        assert!(!app.windows[0].editor.is_restoring());
        assert_eq!(app.windows[0].editor.reveal_deadline(500), Some(516));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn close_while_loading_keeps_window_file_unchanged() {
        let dir = scratch("deferred-close");
        let mut app = NotesApp::mount(env(&dir), &[]).unwrap();
        let storage = store::storage_dir(&app.env.paths, &app.config);
        std::fs::create_dir_all(&storage).unwrap();
        let path = storage.join("keep.md").to_string_lossy().into_owned();
        std::fs::write(&path, "untouched").unwrap();
        app.open_note_by_name("keep", 0).unwrap();
        assert!(app.windows[0].editor.is_loading());
        app.close_window(&path, CloseMode::User, 10);
        assert!(app.windows.is_empty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "untouched");
        let _ = std::fs::remove_dir_all(dir);
    }
}
