//! Mount, lazy restore, ticks, loading and path lookup.

use super::*;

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

    pub(super) fn sync_session_views(&mut self) {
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
            if let Some(deadline) = window.editor.context_menu_deadline(self.now) {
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

    pub(super) fn window_index(&self, path: &str) -> Option<usize> {
        self.windows
            .iter()
            .position(|window| window.path == path && !window.editor.is_torn())
    }

    pub(super) fn build_window(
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
        let editor_env = EditorEnv {
            paths: &self.env.paths,
            store: &self.config,
            state: &self.state,
            instance: &instance,
        };
        let mut editor = NoteEditor::begin_loading(editor_env, path, name, options, now_ms);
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
                let prepared = prepare_note(PrepareNoteInput {
                    paths: worker_paths,
                    store: worker_config,
                    instance: worker_instance,
                    path: worker_path,
                    initial: worker_initial,
                    now_ms,
                    style,
                    width,
                    height,
                });
                let _ = sender.send(prepared);
            });
        if spawned.is_ok() {
            loading = Some(NoteLoadJob { receiver });
        } else {
            let contents = initial.unwrap_or_else(|| store::read_note(std::path::Path::new(path)));
            editor = NoteEditor::create(editor_env, path, name, contents, options, now_ms);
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
            let editor_env = EditorEnv {
                paths: &self.env.paths,
                store: &self.config,
                state: &self.state,
                instance: &instance,
            };
            let mut editor = NoteEditor::from_prepared(
                editor_env,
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

    pub(super) fn advance_loading_frames(&mut self, now_ms: u64) {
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
}
