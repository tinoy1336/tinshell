//! Annotate app state, editor registry and placement queue.

use std::collections::VecDeque;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use cairo::ImageSurface;
use tinshell_app::{
    AppEnv, AppError, CommandRegistry, ConfigApp, LazyAppSpec, PointerKind, Service, ServiceError,
    ServiceHooks, WindowApplication, WindowBinding, WindowEvent, register_config_commands,
};
use tinshell_config::ConfigStore;
use tinshell_log::{Logger, Sink};
use tinshell_paths::{Deployment, Paths};
use tinshell_ui::{Key, Modifiers};
use tinshell_window::WindowAppId;

use crate::commands;
use crate::config;
use crate::dialogs::{ColourAction, ColourDialog, SaveAsAction, SaveAsDialog};
use crate::editor::{EditorAction, EditorWindow, KeyCommand, SaveResult};
use crate::effects::{SideEffects, SystemEffects};
use crate::hypr::{
    HyprSource, SystemHypr, cascade_rule_code, cascade_target, monitor_box_from_json,
    monotonic_micros,
};
use crate::layout::ids;
use crate::state::AnnotateState;
use crate::window::resolve_target;

struct PendingPlacement {
    editor_id: u64,
    slot: usize,
}

/// One annotate instance: config, colour history, editors and side effects.
pub struct AnnotateApp {
    pub env: AppEnv,
    pub config: ConfigStore,
    pub state: AnnotateState,
    pub logger: Logger,
    pub effects: Box<dyn SideEffects>,
    pub hypr_source: Option<Box<dyn HyprSource>>,
    pub editors: Vec<EditorWindow>,
    pub save_dialogs: Vec<SaveAsDialog>,
    pub colour_dialogs: Vec<ColourDialog>,
    pending: VecDeque<PendingPlacement>,
    now_ms: u64,
    next_id: u64,
    cascade_slot: usize,
    unload_requested: bool,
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
        let mut app = Self {
            env,
            config,
            state,
            logger,
            effects: Box::new(SystemEffects),
            hypr_source: None,
            editors: Vec::new(),
            save_dialogs: Vec::new(),
            colour_dialogs: Vec::new(),
            pending: VecDeque::new(),
            now_ms: 0,
            next_id: 1,
            cascade_slot: 0,
            unload_requested: false,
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

    /// Attach pending window placement to the shared service loop. The hook
    /// does nothing when no editor waits for a cascade rule.
    pub fn attach_service_hooks(service: &mut Service<Self>) {
        service.set_hooks(
            ServiceHooks::new().with_tick(|app: &mut Self, now_ms: u64| {
                app.now_ms = now_ms;
                if app.pending_placements() > 0 {
                    let source: Box<dyn HyprSource> = app
                        .hypr_source
                        .take()
                        .unwrap_or_else(|| Box::new(SystemHypr));
                    app.place_pending(source.as_ref());
                    app.hypr_source = Some(source);
                }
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

    /// Pending placement is the only background work that changes a frame.
    pub fn next_deadline_ms(&self) -> Option<u64> {
        if self.pending.is_empty() {
            None
        } else {
            Some(0)
        }
    }

    /// Hash of editor render state so placement and editor updates present
    /// without redrawing unchanged frames.
    pub fn render_fingerprint(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        for editor in &self.editors {
            editor.id.hash(&mut hasher);
            editor.is_presented().hash(&mut hasher);
            editor.is_torn_down().hash(&mut hasher);
            editor.strokes.len().hash(&mut hasher);
            editor.redo_depth().hash(&mut hasher);
            editor.colour.hash(&mut hasher);
            (editor.mode as u8).hash(&mut hasher);
            editor.dirty.hash(&mut hasher);
            editor.error.hash(&mut hasher);
            editor.colour_popover_open.hash(&mut hasher);
            editor.width_popover_open.hash(&mut hasher);
            editor.width_live.hash(&mut hasher);
            editor.recent_chips.hash(&mut hasher);
            editor.tools_scroll.to_bits().hash(&mut hasher);
            editor.hovered.map(|id| id.0).hash(&mut hasher);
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
        for dialog in &self.save_dialogs {
            dialog.editor_id.hash(&mut hasher);
            dialog.directory.hash(&mut hasher);
            dialog.name.text().hash(&mut hasher);
            dialog.selected.hash(&mut hasher);
            dialog.list_focus.hash(&mut hasher);
            dialog.scroll.hash(&mut hasher);
            dialog.error.hash(&mut hasher);
        }
        for dialog in &self.colour_dialogs {
            dialog.editor_id.hash(&mut hasher);
            dialog.input.text().hash(&mut hasher);
            dialog.error.hash(&mut hasher);
        }
        hasher.finish()
    }

    /// Lazy mount hook for resident hosts.
    pub fn mount_lazy(&mut self) -> Result<(), String> {
        Ok(())
    }

    /// Lazy unmount hook: tear down every open editor and re-arm placement.
    pub fn unmount_lazy(&mut self) {
        self.close_editors();
        for mut dialog in self.save_dialogs.drain(..) {
            dialog.close();
        }
        for mut dialog in self.colour_dialogs.drain(..) {
            dialog.close();
        }
        self.unload_requested = false;
        self.cascade_slot = 0;
        self.pending.clear();
    }

    /// True when the last editor closed and the host should arm idle unload.
    pub fn take_unload_request(&mut self) -> bool {
        std::mem::take(&mut self.unload_requested)
    }

    /// Lazy lifecycle description for a resident host.
    pub fn lazy_spec() -> LazyAppSpec<Self> {
        LazyAppSpec::new("annotate", Self::mount_lazy, Self::unmount_lazy)
    }

    /// Resolve and open a named target, or open an empty editor for `None`.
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
                Ok(self.open_resolved(&resolved))
            }
            None => Ok(self.open_empty()),
        }
    }

    /// Open an editor for an already resolved image path.
    pub fn open_resolved(&mut self, path: &Path) -> u64 {
        self.create_editor(Some(path.to_path_buf()))
    }

    /// Open an empty editor window.
    pub fn open_empty(&mut self) -> u64 {
        self.create_editor(None)
    }

    fn create_editor(&mut self, path: Option<PathBuf>) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let mut editor = EditorWindow::new(id, &self.config, &mut self.state);
        editor.load(path.as_deref());
        let slot = self.cascade_slot;
        self.editors.push(editor);
        self.pending.push_back(PendingPlacement {
            editor_id: id,
            slot,
        });
        self.cascade_slot += 1;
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
        let mut editor = self.editors.remove(index);
        let action = editor.click_control(control, &mut self.config, &mut self.state);
        self.editors.insert(index, editor);
        Some(action)
    }

    /// Open the save-as chooser for one editor with an image loaded.
    pub fn open_save_as_dialog(&mut self, editor_id: u64) -> bool {
        let Some(editor) = self.editors.iter().find(|editor| editor.id == editor_id) else {
            return false;
        };
        let Some(dialog) = SaveAsDialog::new(
            editor,
            &self.config,
            self.env.paths.home.clone(),
            self.now_ms,
        ) else {
            return false;
        };
        self.remove_save_dialog(editor_id);
        self.save_dialogs.push(dialog);
        true
    }

    /// Open the custom-colour dialog for one editor.
    pub fn open_colour_dialog(&mut self, editor_id: u64) -> bool {
        let Some(editor) = self.editors.iter().find(|editor| editor.id == editor_id) else {
            return false;
        };
        let dialog = ColourDialog::new(editor);
        self.remove_colour_dialog(editor_id);
        self.colour_dialogs.push(dialog);
        true
    }

    fn remove_save_dialog(&mut self, editor_id: u64) {
        if let Some(index) = self
            .save_dialogs
            .iter()
            .position(|dialog| dialog.editor_id == editor_id)
        {
            let mut dialog = self.save_dialogs.remove(index);
            dialog.close();
        }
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
        self.remove_save_dialog(editor_id);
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
        let mut editor = self.editors.remove(index);
        editor.apply_custom_colour(colour, &mut self.config, &mut self.state);
        self.editors.insert(index, editor);
        true
    }

    /// Save the most recently opened editor.
    pub fn save_newest(&mut self, effects: &dyn SideEffects) -> Option<SaveResult> {
        let editor = self.editors.last_mut()?;
        Some(editor.save(&self.config, effects))
    }

    /// Copy the most recently opened editor image to the clipboard.
    pub fn copy_newest(&mut self, paths: &Paths, effects: &dyn SideEffects) -> Option<SaveResult> {
        let editor = self.editors.last_mut()?;
        Some(editor.copy_image(paths, effects))
    }

    fn apply_editor_action(&mut self, editor_id: u64, action: EditorAction) {
        let Some(index) = self
            .editors
            .iter()
            .position(|editor| editor.id == editor_id)
        else {
            return;
        };
        match action {
            EditorAction::Save => {
                let _ = self.editors[index].save(&self.config, self.effects.as_ref());
            }
            EditorAction::Copy => {
                let _ = self.editors[index].copy_image(&self.env.paths, self.effects.as_ref());
            }
            EditorAction::SaveAs => {
                self.open_save_as_dialog(editor_id);
            }
            EditorAction::PickCustomColour => {
                self.open_colour_dialog(editor_id);
            }
            EditorAction::ColourSelected(_) | EditorAction::None => {}
        }
    }

    /// Close one editor by id. Returns true when the registry is now empty.
    pub fn close_editor(&mut self, id: u64) -> bool {
        let Some(index) = self.editors.iter().position(|editor| editor.id == id) else {
            return self.editors.is_empty();
        };
        self.close_dialogs_for(id);
        let mut editor = self.editors.remove(index);
        editor.teardown(&mut self.config);
        if self.editors.is_empty() {
            self.cascade_slot = 0;
            self.pending.clear();
            self.unload_requested = true;
            true
        } else {
            false
        }
    }

    fn save_dialog_event(&mut self, editor_id: u64, event: &WindowEvent) {
        let Some(index) = self
            .save_dialogs
            .iter()
            .position(|dialog| dialog.editor_id == editor_id)
        else {
            return;
        };
        let action = match event {
            WindowEvent::Configure { width, height, .. } => {
                self.save_dialogs[index].configure(*width, *height);
                SaveAsAction::None
            }
            WindowEvent::Close(_) => SaveAsAction::Cancel,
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
                    self.save_dialogs[index].insert_text(text);
                    SaveAsAction::None
                } else {
                    let key = utf8
                        .as_deref()
                        .and_then(|text| text.chars().next())
                        .filter(|ch| !ch.is_control())
                        .map(Key::Character)
                        .or_else(|| keysym.and_then(Key::from_keysym));
                    match key {
                        Some(key) => self.save_dialogs[index].handle_key(key, mods, self.now_ms),
                        None => SaveAsAction::None,
                    }
                }
            }
            WindowEvent::Pointer { kind, x, y, .. } => {
                self.save_dialogs[index].handle_pointer(*kind, *x, *y, self.now_ms)
            }
            _ => SaveAsAction::None,
        };
        match action {
            SaveAsAction::None => {}
            SaveAsAction::Cancel => self.remove_save_dialog(editor_id),
            SaveAsAction::Save(path) => {
                self.remove_save_dialog(editor_id);
                if let Some(index) = self.editors.iter().position(|e| e.id == editor_id) {
                    let result =
                        self.editors[index].save_as(path, &self.config, self.effects.as_ref());
                    if !result.ok {
                        self.editors[index].set_flash("save failed");
                    }
                }
            }
        }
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

    /// Close every open editor.
    pub fn close_editors(&mut self) {
        let ids: Vec<u64> = self.editors.iter().map(|editor| editor.id).collect();
        for id in ids {
            self.close_editor(id);
        }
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
            if let Some(monitor) = monitors {
                let target = cascade_target(task.slot, monitor, size);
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
        for dialog in &self.save_dialogs {
            bindings.push(WindowBinding::new(
                dialog.window_key(),
                dialog.window_spec(identity),
            ));
        }
        for dialog in &self.colour_dialogs {
            bindings.push(WindowBinding::new(
                dialog.window_key(),
                dialog.window_spec(identity),
            ));
        }
        bindings
    }

    fn window_event(&mut self, key: &str, event: &WindowEvent) {
        if key.starts_with("annotate-save-") {
            if let Some(id) = key
                .strip_prefix("annotate-save-")
                .and_then(|value| value.parse::<u64>().ok())
            {
                self.save_dialog_event(id, event);
            }
            return;
        }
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
        match event {
            WindowEvent::Configure { width, height, .. } => {
                self.editors[index].configure(*width, *height);
            }
            WindowEvent::Close(_) => {
                self.close_editor(id);
            }
            WindowEvent::Focus { .. } => {}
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
                    }
                    KeyCommand::Copy => {
                        let editor = &mut self.editors[index];
                        let _ = editor.copy_image(&self.env.paths, self.effects.as_ref());
                    }
                    KeyCommand::SaveAs => {
                        self.open_save_as_dialog(id);
                    }
                }
            }
            WindowEvent::Pointer { kind, x, y, .. } => {
                let (width, height) = self.editors[index].mapped_size(&self.config);
                match kind {
                    PointerKind::Motion | PointerKind::Enter => {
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
                        self.editors[index].click_pressed();
                        if let Some(target) =
                            self.editors[index].pointer_down(*x, *y, width, height)
                        {
                            match target {
                                ids::CANVAS => {
                                    self.editors[index].drag_begin(
                                        *x,
                                        *y,
                                        width,
                                        height,
                                        &self.config,
                                    );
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
                        let released = self.editors[index].pointer_up(*x, *y, width, height);
                        self.editors[index].drag_end();
                        if released == Some(ids::CANVAS) {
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
                        self.editors[index].scroll_tools(*dy, width);
                    }
                    PointerKind::Press(_) | PointerKind::Release(_) => {}
                }
            }
            WindowEvent::Touch { .. } | WindowEvent::Key { .. } => {}
        }
    }

    fn render_window(
        &mut self,
        key: &str,
        _width: u32,
        _height: u32,
        scale: f64,
    ) -> Result<ImageSurface, String> {
        if let Some(editor_id) = key
            .strip_prefix("annotate-save-")
            .and_then(|value| value.parse::<u64>().ok())
        {
            let dialog = self
                .save_dialogs
                .iter()
                .find(|dialog| dialog.editor_id == editor_id)
                .ok_or_else(|| format!("annotate save dialog '{key}' is not open"))?;
            return dialog
                .render(scale, &self.config)
                .map_err(|error| error.to_string());
        }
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
        let config = self.config.clone();
        self.editors[index]
            .render(width, height, scale, &config)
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

    #[test]
    fn service_hook_places_new_editors_without_a_manual_drain() {
        let dir = scratch("hook-placement");
        let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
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
        assert_eq!(service.state.next_deadline_ms(), None);
        assert_ne!(service.state.render_fingerprint(), first_fingerprint);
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

    #[test]
    fn save_as_dialog_navigates_accepts_and_cancels_without_touching_the_derived_path() {
        let dir = scratch("save-as-dialog");
        let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
        let recorded = Arc::new(Mutex::new(Recorded::default()));
        app.effects = Box::new(FakeEffects(Arc::clone(&recorded)));
        let images = dir.join("images");
        let sub = images.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let image = fixture(&images, "shot.png");
        let id = app.open_resolved(&image);
        let empty = app.open_empty();
        assert!(!app.open_save_as_dialog(empty));
        assert!(app.save_dialogs.is_empty());

        assert!(app.open_save_as_dialog(id));
        let key = format!("annotate-save-{id}");
        assert!(
            app.window_bindings()
                .iter()
                .any(|binding| binding.key == key)
        );
        let dialog = &app.save_dialogs[0];
        assert_eq!(dialog.directory, images);
        assert_eq!(dialog.name.text(), "shot-annotated.png");
        let surface = app.render_window(&key, 600, 420, 1.0).unwrap();
        assert_eq!(surface.width(), 600);
        assert_eq!(surface.height(), 420);

        let (row_x, row_y) = app.save_dialogs[0].row_point(0).unwrap();
        dialog_click(&mut app, &key, row_x, row_y);
        dialog_click(&mut app, &key, row_x, row_y);
        assert_eq!(app.save_dialogs[0].directory, sub);
        let (up_x, up_y, _save_x, _save_y, _cancel_x, _cancel_y) =
            app.save_dialogs[0].button_points();
        dialog_click(&mut app, &key, up_x, up_y);
        assert_eq!(app.save_dialogs[0].directory, images);

        let (name_x, name_y) = app.save_dialogs[0].name_point();
        dialog_click(&mut app, &key, name_x, name_y);
        app.window_event(
            &key,
            &WindowEvent::Key {
                window: tinshell_app::WindowId(1),
                keycode: 0,
                keysym: Some(u32::from('a')),
                utf8: Some("a".to_string()),
                pressed: true,
                modifiers: tinshell_app::KeyModifiers {
                    ctrl: true,
                    ..tinshell_app::KeyModifiers::default()
                },
            },
        );
        dialog_text(&mut app, &key, "out.png");
        assert_eq!(app.save_dialogs[0].name.text(), "out.png");
        let (_up_x, _up_y, save_x, save_y, _cancel_x, _cancel_y) =
            app.save_dialogs[0].button_points();
        dialog_click(&mut app, &key, save_x, save_y);
        assert!(app.save_dialogs.is_empty());
        let target = images.join("out.png");
        assert!(target.exists());
        assert!(!images.join("shot-annotated.png").exists());
        assert_eq!(
            app.editor(id).unwrap().working_path.as_deref(),
            Some(target.as_path())
        );
        assert_eq!(app.editor(id).unwrap().title(), "out.png");
        assert_eq!(
            recorded.lock().unwrap().notified,
            vec![target.to_string_lossy().into_owned()]
        );

        assert!(app.open_save_as_dialog(id));
        let (_up_x, _up_y, _save_x, _save_y, cancel_x, cancel_y) =
            app.save_dialogs[0].button_points();
        dialog_click(&mut app, &key, cancel_x, cancel_y);
        assert!(app.save_dialogs.is_empty());
        assert_eq!(
            app.editor(id).unwrap().working_path.as_deref(),
            Some(target.as_path())
        );

        assert!(app.open_save_as_dialog(id));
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
        assert!(app.save_dialogs.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn save_as_dialog_wheel_steps_rows_from_raw_logical_delta() {
        let dir = scratch("save-as-wheel");
        let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
        let images = dir.join("images");
        std::fs::create_dir_all(&images).unwrap();
        for index in 0..40 {
            std::fs::write(images.join(format!("row-{index:02}.txt")), b"x").unwrap();
        }
        let image = fixture(&images, "shot.png");
        let id = app.open_resolved(&image);
        assert!(app.open_save_as_dialog(id));
        let key = format!("annotate-save-{id}");
        let wheel = |dy: f64| WindowEvent::Pointer {
            window: tinshell_app::WindowId(1),
            kind: PointerKind::Axis { dx: 0.0, dy },
            source: tinshell_app::InputSource::Pointer,
            x: 300.0,
            y: 200.0,
        };
        app.window_event(&key, &wheel(15.0));
        assert_eq!(app.save_dialogs[0].scroll, 1);
        app.window_event(&key, &wheel(90.0));
        assert_eq!(app.save_dialogs[0].scroll, 4);
        app.window_event(&key, &wheel(-15.0));
        assert_eq!(app.save_dialogs[0].scroll, 3);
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
    fn save_as_toolkit_layout_exposes_places_breadcrumbs_columns_and_states() {
        let dir = scratch("save-as-layout");
        let mut app = AnnotateApp::mount(env(&dir), &[]).unwrap();
        let images = dir.join("images");
        let sub = images.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(images.join("readme.txt"), b"hello").unwrap();
        let image = fixture(&images, "shot.png");
        let id = app.open_resolved(&image);
        assert!(app.open_save_as_dialog(id));
        std::fs::create_dir_all(&app.save_dialogs[0].home).unwrap();
        let key = format!("annotate-save-{id}");
        let base = app.render_window(&key, 600, 420, 1.0).unwrap();
        assert_eq!((base.width(), base.height()), (600, 420));

        let (place_x, place_y) = app.save_dialogs[0].place_point(0).unwrap();
        dialog_click(&mut app, &key, place_x, place_y);
        assert_eq!(
            app.save_dialogs[0].directory,
            app.save_dialogs[0].home.clone()
        );
        let (breadcrumb_x, breadcrumb_y) = app.save_dialogs[0]
            .breadcrumb_point(1)
            .unwrap_or((300.0, 67.0));
        dialog_click(&mut app, &key, breadcrumb_x, breadcrumb_y);

        assert!(app.open_save_as_dialog(id));
        let dialog = &app.save_dialogs[0];
        assert_eq!(dialog.directory, images);
        let (row_x, row_y) = dialog.row_point(0).unwrap();
        dialog_click(&mut app, &key, row_x, row_y);
        let selected = app.render_window(&key, 600, 420, 1.0).unwrap();
        assert!(surface_differs(&base, &selected));
        app.window_event(
            &key,
            &WindowEvent::Key {
                window: tinshell_app::WindowId(1),
                keycode: 0,
                keysym: Some(0xffff),
                utf8: None,
                pressed: true,
                modifiers: tinshell_app::KeyModifiers::default(),
            },
        );
        app.save_dialogs[0].name.set_text("missing-dir/out.png");
        let (up_x, up_y, save_x, save_y, _cancel_x, _cancel_y) =
            app.save_dialogs[0].button_points();
        let _ = (up_x, up_y);
        dialog_click(&mut app, &key, save_x, save_y);
        assert!(app.save_dialogs.is_empty());

        assert!(app.open_save_as_dialog(id));
        app.save_dialogs[0].name.set_text("");
        let (_up_x, _up_y, save_x, save_y, _cancel_x, _cancel_y) =
            app.save_dialogs[0].button_points();
        dialog_click(&mut app, &key, save_x, save_y);
        assert_eq!(
            app.save_dialogs[0].error.as_deref(),
            Some("enter a file name")
        );
        let errored = app.render_window(&key, 600, 420, 1.0).unwrap();
        assert!(surface_differs(&base, &errored));
        let (_up_x, _up_y, _save_x, _save_y, cancel_x, cancel_y) =
            app.save_dialogs[0].button_points();
        dialog_click(&mut app, &key, cancel_x, cancel_y);
        assert!(app.save_dialogs.is_empty());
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
}
