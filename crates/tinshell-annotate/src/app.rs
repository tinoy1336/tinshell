//! Annotate app state, editor registry and placement queue.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use cairo::ImageSurface;
use tinshell_app::{
    AppEnv, AppError, CommandRegistry, ConfigApp, LazyAppSpec, PointerKind, WindowApplication,
    WindowBinding, WindowEvent, register_config_commands,
};
use tinshell_config::ConfigStore;
use tinshell_log::{Logger, Sink};
use tinshell_paths::{Deployment, Paths};
use tinshell_ui::{Key, Modifiers};
use tinshell_window::WindowAppId;

use crate::commands;
use crate::config;
use crate::editor::{EditorAction, EditorWindow, KeyCommand, SaveResult};
use crate::effects::{SideEffects, SystemEffects};
use crate::hypr::{
    HyprSource, cascade_rule_code, cascade_target, monitor_box_from_json, monotonic_micros,
};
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
    pub editors: Vec<EditorWindow>,
    pending: VecDeque<PendingPlacement>,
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
            editors: Vec::new(),
            pending: VecDeque::new(),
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

    /// Lazy mount hook for resident hosts.
    pub fn mount_lazy(&mut self) -> Result<(), String> {
        Ok(())
    }

    /// Lazy unmount hook: tear down every open editor and re-arm placement.
    pub fn unmount_lazy(&mut self) {
        self.close_editors();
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

    /// Close one editor by id. Returns true when the registry is now empty.
    pub fn close_editor(&mut self, id: u64) -> bool {
        let Some(index) = self.editors.iter().position(|editor| editor.id == id) else {
            return self.editors.is_empty();
        };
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
        self.editors
            .iter()
            .filter(|editor| !editor.is_torn_down())
            .map(|editor| {
                WindowBinding::new(
                    format!("annotate-{}", editor.id),
                    editor.window_spec(identity),
                )
            })
            .collect()
    }

    fn window_event(&mut self, key: &str, event: &WindowEvent) {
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
            WindowEvent::Configure { .. } => {}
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
                    KeyCommand::SaveAs => {}
                }
            }
            WindowEvent::Pointer { kind, x, y, .. } => {
                let (width, height) = self.editors[index].mapped_size(&self.config);
                match kind {
                    PointerKind::Motion | PointerKind::Enter => {
                        self.editors[index].pointer_move(*x, *y, width, height);
                    }
                    PointerKind::Leave => self.editors[index].pointer_leave(),
                    PointerKind::Press(button) if *button == 0x110 => {
                        self.editors[index].click_pressed();
                        self.editors[index].drag_begin(*x, *y, width, height, &self.config);
                        if let Some(target) =
                            self.editors[index].pointer_down(*x, *y, width, height)
                            && let Some(action) = self.click_control(id, target)
                        {
                            let _ = action;
                        }
                    }
                    PointerKind::Release(button) if *button == 0x110 => {
                        let released = self.editors[index].pointer_up(*x, *y, width, height);
                        self.editors[index].drag_end();
                        if let Some(target) = released {
                            let _ = self.click_control(id, target);
                        } else {
                            self.editors[index].click_released(
                                *x,
                                *y,
                                width,
                                height,
                                &mut self.config,
                            );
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
}
