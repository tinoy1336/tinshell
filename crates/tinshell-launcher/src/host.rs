//! Window input routing for the launcher.

use tinshell_app::{
    AxisSource, InputSource, KeyModifiers, PointerKind, RuntimeEvent, TouchPhase, WindowEvent,
};
use tinshell_draw::Point;
use tinshell_ui::input::{Key, Modifiers};
use tinshell_ui::scroll::ScrollSource;

use crate::app::LauncherApp;
use crate::scroll::ScrollUnit;
use crate::window::KeyOutcome;

const PRIMARY_POINTER_BUTTON: u32 = 0x110;

/// Map a keysym and UTF-8 text into the launcher key identity.
pub fn map_window_key(keysym: Option<u32>, utf8: Option<&str>) -> Option<Key> {
    match keysym.and_then(Key::from_keysym) {
        Some(Key::Character(keysym_char)) => {
            if let Some(text) = utf8
                && !text.is_empty()
            {
                let mut chars = text.chars();
                if let (Some(ch), None) = (chars.next(), chars.next())
                    && !ch.is_control()
                {
                    return Some(Key::Character(ch));
                }
            }
            Some(Key::Character(keysym_char))
        }
        Some(key) => Some(key),
        None => {
            let text = utf8?;
            let ch = text.chars().next()?;
            match ch {
                '\r' => Some(Key::Enter),
                '\t' => Some(Key::Tab),
                '\u{8}' | '\u{7f}' => Some(Key::Backspace),
                '\u{1b}' => Some(Key::Escape),
                other if !other.is_control() => Some(Key::Character(other)),
                _ => None,
            }
        }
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

/// Map runtime key modifiers to the UI input modifiers.
pub fn map_modifiers(modifiers: &KeyModifiers) -> Modifiers {
    Modifiers {
        shift: modifiers.shift,
        ctrl: modifiers.ctrl,
        alt: modifiers.alt,
        super_key: modifiers.super_key,
    }
}

impl LauncherApp {
    pub fn consume_runtime_events(&mut self, events: Vec<RuntimeEvent>) -> bool {
        let mut changed = false;
        for event in events {
            if let RuntimeEvent::Window(event) = event {
                changed |= self.handle_window_event(&event);
            }
        }
        changed
    }

    /// Route one window event into the launcher window model.
    pub fn handle_window_event(&mut self, event: &WindowEvent) -> bool {
        if matches!(
            event,
            WindowEvent::Key { pressed: true, .. }
                | WindowEvent::Pointer {
                    kind: PointerKind::Press(_),
                    ..
                }
                | WindowEvent::Touch {
                    phase: TouchPhase::Down,
                    ..
                }
        ) {
            self.window.cancel_flicks();
        }
        match event {
            WindowEvent::Configure {
                window,
                width,
                height,
            } => {
                self.window_id = Some(*window);
                if *width > 0 && *height > 0 {
                    self.surface_size = (*width as f64, *height as f64);
                }
                true
            }
            WindowEvent::Close(_) => {
                self.window.focused = false;
                self.pressed_pointer = None;
                self.hide();
                self.persist_history();
                true
            }
            WindowEvent::Focus { focused, .. } => {
                self.window.focused = *focused;
                if *focused {
                    self.window.reset_cursor_blink(self.host_now_ms);
                }
                if !*focused {
                    self.pressed_pointer = None;
                    self.window_context(|window, _| window.pointer_leave());
                    if self.window.visible {
                        self.hide();
                        self.persist_history();
                        return true;
                    }
                }
                true
            }
            WindowEvent::Key {
                keysym,
                utf8,
                pressed,
                modifiers,
                ..
            } => {
                let mapped = map_modifiers(modifiers);
                self.modifiers = mapped;
                if !*pressed {
                    return false;
                }
                let text = utf8.as_deref();
                let printable = !mapped.ctrl && !mapped.alt && !mapped.super_key;
                if printable
                    && let Some(text) = text
                    && text.chars().count() > 1
                    && text.chars().all(|ch| !ch.is_control())
                {
                    for ch in text.chars() {
                        let outcome = self.key(Key::Character(ch), mapped);
                        if matches!(outcome, KeyOutcome::Hide) {
                            break;
                        }
                    }
                    return true;
                }
                let Some(key) = map_window_key(*keysym, text) else {
                    return false;
                };
                let _ = self.key(key, mapped);
                true
            }
            WindowEvent::Pointer {
                kind, source, x, y, ..
            } => {
                if *source == InputSource::Touch && !matches!(kind, PointerKind::Motion) {
                    return false;
                }
                let point = Point::new(*x, *y);
                match kind {
                    PointerKind::Enter | PointerKind::Motion => {
                        if !self.window.visible {
                            return false;
                        }
                        let size = self.surface_size;
                        let dragging = self.window_context(|window, ctx| {
                            if window.pointer_drag_text(point, size.0, size.1, ctx.config) {
                                return true;
                            }
                            window.pointer_move(point, size.0, size.1, ctx.config);
                            false
                        });
                        if dragging {
                            self.flush_pending_effects();
                            self.persist_history();
                        }
                        true
                    }
                    PointerKind::Leave => {
                        self.pressed_pointer = None;
                        self.window_context(|window, _| window.pointer_leave());
                        true
                    }
                    PointerKind::Press(button) if *button == PRIMARY_POINTER_BUTTON => {
                        self.pressed_pointer = Some((*x, *y));
                        if self.window.visible {
                            let size = self.surface_size;
                            self.window_context(|window, ctx| {
                                window.pointer_press_text(point, size.0, size.1, ctx.config);
                            });
                        }
                        true
                    }
                    PointerKind::Release(button) if *button == PRIMARY_POINTER_BUTTON => {
                        let press = self.pressed_pointer.take();
                        let dragged =
                            self.window_context(|window, _| window.pointer_release_text());
                        if dragged {
                            self.flush_pending_effects();
                            self.persist_history();
                            return true;
                        }
                        if press.is_none() || !self.window.visible {
                            return false;
                        }
                        self.click_at(point, self.modifiers.shift)
                    }
                    PointerKind::Axis { dy, .. } => {
                        if !self.window.visible || *dy == 0.0 {
                            return false;
                        }
                        self.window.cancel_flicks();
                        let size = self.surface_size;
                        self.window_context(|window, ctx| {
                            window.handle_scroll(
                                point,
                                *dy,
                                ScrollUnit::Wheel,
                                size.0,
                                size.1,
                                ctx.config,
                            )
                        });
                        true
                    }
                    PointerKind::ScrollAxis {
                        dx,
                        dy,
                        source,
                        stop,
                        timestamp_ms,
                    } => {
                        if !self.window.visible {
                            return false;
                        }
                        let source = map_axis_source(*source);
                        let size = self.surface_size;
                        self.window.anim_clock_ms = *timestamp_ms;
                        self.window.touchpad_scroll(
                            point,
                            *dx,
                            *dy,
                            source,
                            *stop,
                            *timestamp_ms,
                            size.0,
                            size.1,
                            &self.config,
                        );
                        true
                    }
                    _ => false,
                }
            }
            WindowEvent::Touch { phase, x, y, .. } => {
                let point = Point::new(*x, *y);
                match phase {
                    TouchPhase::Down => {
                        self.pressed_pointer = Some((*x, *y));
                        true
                    }
                    TouchPhase::Motion => {
                        if !self.window.visible {
                            return false;
                        }
                        let size = self.surface_size;
                        self.window_context(|window, ctx| {
                            window.pointer_move(point, size.0, size.1, ctx.config)
                        });
                        true
                    }
                    TouchPhase::Up => {
                        if self.pressed_pointer.take().is_none() || !self.window.visible {
                            return false;
                        }
                        self.click_at(point, self.modifiers.shift)
                    }
                    TouchPhase::Cancel => {
                        self.pressed_pointer = None;
                        self.window_context(|window, _| window.pointer_leave());
                        true
                    }
                }
            }
            _ => false,
        }
    }

    fn click_at(&mut self, point: Point, shift: bool) -> bool {
        let size = self.surface_size;
        let activation =
            self.window_context(|window, ctx| window.click(point, shift, size.0, size.1, ctx));
        if let Some(activation) = activation {
            self.execute_activation(&activation);
        } else {
            self.flush_pending_effects();
            self.persist_history();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keysym_and_utf8_mapping_handles_named_and_printable_keys() {
        assert_eq!(map_window_key(Some(0xff0d), Some("\r")), Some(Key::Enter));
        assert_eq!(map_window_key(Some(0xff1b), None), Some(Key::Escape));
        assert_eq!(map_window_key(Some(0xff51), None), Some(Key::Left));
        assert_eq!(
            map_window_key(Some(u32::from('a')), Some("é")),
            Some(Key::Character('é'))
        );
        assert_eq!(map_window_key(None, Some("\t")), Some(Key::Tab));
        assert_eq!(map_window_key(None, Some("\u{7f}")), Some(Key::Backspace));
        assert_eq!(map_window_key(None, Some("ab")), Some(Key::Character('a')));
        assert_eq!(map_window_key(None, None), None);
    }
}

#[cfg(test)]
mod integration_tests {
    use super::*;
    use crate::app::{LauncherApp, LauncherExecutor};
    use crate::combiner::ResultBatch;
    use crate::config as launcher_config;
    use crate::insert::{InsertSettings, TargetInfo};
    use crate::sources::applications::AppIndex;
    use crate::state::LauncherState;
    use crate::text_tools::parse_services;
    use crate::types::{LauncherRow, RowAction, RowCategory};
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::time::{Duration, Instant};
    use tinshell_app::{AppEnv, AppIdentity, WindowId};
    use tinshell_paths::{MapEnv, Paths};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    #[derive(Default)]
    struct Calls {
        opens: Vec<String>,
        copies: Vec<String>,
        launches: Vec<(String, String, bool, bool)>,
        spawns: Vec<Vec<String>>,
        inserts: Vec<(String, Option<TargetInfo>)>,
        picks: usize,
        resets: usize,
    }

    struct StubExecutor {
        calls: Rc<RefCell<Calls>>,
    }

    impl LauncherExecutor for StubExecutor {
        fn copy(&mut self, text: &str) -> Result<(), String> {
            self.calls.borrow_mut().copies.push(text.to_string());
            Ok(())
        }
        fn open(&mut self, target: &str) -> Result<(), String> {
            self.calls.borrow_mut().opens.push(target.to_string());
            Ok(())
        }
        fn launch(
            &mut self,
            command: &str,
            desktop_id: &str,
            float: bool,
            prime: bool,
        ) -> Result<(), String> {
            self.calls.borrow_mut().launches.push((
                command.to_string(),
                desktop_id.to_string(),
                float,
                prime,
            ));
            Ok(())
        }
        fn spawn(&mut self, argv: &[String]) -> Result<(), String> {
            self.calls.borrow_mut().spawns.push(argv.to_vec());
            Ok(())
        }
        fn create_open(&mut self, path: &str, _directory: bool) -> Result<(), String> {
            self.calls.borrow_mut().opens.push(path.to_string());
            Ok(())
        }
        fn active_window(&mut self) -> Option<TargetInfo> {
            None
        }
        fn begin_pick(&mut self) -> Option<TargetInfo> {
            self.calls.borrow_mut().picks += 1;
            None
        }
        fn reset_target(&mut self) {
            self.calls.borrow_mut().resets += 1;
        }
        fn insert(
            &mut self,
            glyphs: &str,
            _settings: &InsertSettings,
            target_before: Option<TargetInfo>,
        ) {
            self.calls
                .borrow_mut()
                .inserts
                .push((glyphs.to_string(), target_before));
        }
    }

    struct Fixture {
        dir: std::path::PathBuf,
        paths: Paths,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let dir = std::env::temp_dir().join(format!(
                "tinshell-launcher-host-{}-{name}-{n}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let env = MapEnv::new()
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
            let paths = Paths::resolve(&env).unwrap();
            Self { dir, paths }
        }

        fn app(&self, name: &str) -> (LauncherApp, Rc<RefCell<Calls>>) {
            self.app_with_apps(
                name,
                AppIndex::from_dir(std::path::Path::new("/nonexistent")),
            )
        }

        fn app_with_apps(&self, name: &str, apps: AppIndex) -> (LauncherApp, Rc<RefCell<Calls>>) {
            let calls = Rc::new(RefCell::new(Calls::default()));
            let app_env = AppEnv {
                identity: AppIdentity::development("launcher", "launcher"),
                paths: self.paths.clone(),
            };
            let config = launcher_config::open(&app_env.paths);
            let state = LauncherState::open(&app_env.paths);
            let mut app = LauncherApp::with_parts(
                app_env,
                config,
                state,
                apps,
                parse_services("ssh 22/tcp\n"),
                Box::new(StubExecutor {
                    calls: Rc::clone(&calls),
                }),
            );
            app.now_ms = Some(1_700_000_000_000);
            app.tree_root = Some(self.dir.clone());
            let _ = name;
            (app, calls)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    struct SlowAsyncRunner {
        started: Arc<AtomicBool>,
        cancelled: Arc<AtomicBool>,
        delay_ms: u64,
        row_title: String,
        fail: bool,
    }

    impl SlowAsyncRunner {
        fn new(
            started: Arc<AtomicBool>,
            cancelled: Arc<AtomicBool>,
            delay_ms: u64,
            row_title: &str,
        ) -> Self {
            Self {
                started,
                cancelled,
                delay_ms,
                row_title: row_title.to_string(),
                fail: false,
            }
        }
    }

    impl crate::async_job::AsyncTaskRunner for SlowAsyncRunner {
        fn run(
            &self,
            task: crate::async_job::AsyncTask,
            cancelled: Arc<AtomicBool>,
        ) -> crate::async_job::AsyncResult {
            self.started.store(true, Ordering::SeqCst);
            let deadline = Instant::now() + Duration::from_millis(self.delay_ms);
            while Instant::now() < deadline {
                if cancelled.load(Ordering::SeqCst) {
                    self.cancelled.store(true, Ordering::SeqCst);
                    return crate::async_job::AsyncResult::Cancelled;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            if self.fail {
                return crate::async_job::AsyncResult::Failed("stub failure".into());
            }
            let mut result = crate::async_job::AsyncTaskResult::default();
            if task.preview.is_some() {
                result.preview = Some(vec![
                    LauncherRow::new("preview:stub", self.row_title.clone(), RowCategory::Bang)
                        .action(RowAction::Open("https://example.test".into())),
                ]);
            }
            crate::async_job::AsyncResult::Done(Box::new(result))
        }
    }

    fn poll_until_started(service: &mut tinshell_app::Service<LauncherApp>, started: &AtomicBool) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && !started.load(Ordering::SeqCst) {
            let call = Instant::now();
            let _ = service.poll(Some(Duration::from_millis(10))).unwrap();
            assert!(
                call.elapsed() < Duration::from_millis(200),
                "event loop blocked for {:?} while starting background work",
                call.elapsed()
            );
        }
        assert!(
            started.load(Ordering::SeqCst),
            "background task did not start"
        );
    }

    fn key_event(keysym: u32, utf8: &str, pressed: bool) -> WindowEvent {
        WindowEvent::Key {
            window: WindowId(1),
            keycode: 0,
            keysym: Some(keysym),
            utf8: Some(utf8.to_string()),
            pressed,
            modifiers: KeyModifiers::default(),
        }
    }

    #[test]
    fn copy_row_activation_executes_one_copy() {
        let fixture = Fixture::new("copy-once");
        let (mut app, calls) = fixture.app("copy-once");
        app.show();
        app.window.results = vec![
            LauncherRow::new("bang:b64", "Answer", RowCategory::Bang)
                .action(RowAction::Copy("answer".into())),
        ];
        app.window.selected = 0;
        let activation = app.activate_selected();
        assert!(activation.ran);
        assert_eq!(calls.borrow().copies, vec!["answer"]);
        assert!(!app.window.visible);
    }

    #[test]
    fn plain_annotate_entry_launches_and_bang_keeps_spawning_the_image() {
        let fixture = Fixture::new("annotate-dispatch");
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let script = repo.join("scripts/ensure-annotate-open.sh");
        let apps_dir = fixture.dir.join("apps");
        std::fs::create_dir_all(&apps_dir).unwrap();
        std::fs::write(
            apps_dir.join("tinshell-annotate.desktop"),
            format!(
                "[Desktop Entry]\nType=Application\nName=TINSHELL Annotate\nExec={} %f\n",
                script.display()
            ),
        )
        .unwrap();
        let image = fixture.dir.join("home/shot.png");
        std::fs::create_dir_all(image.parent().unwrap()).unwrap();
        std::fs::write(&image, b"x").unwrap();
        let (mut app, calls) = fixture.app_with_apps("annotate", AppIndex::from_dir(&apps_dir));

        app.show();
        for ch in "annotate".chars() {
            app.handle_window_event(&key_event(0, &ch.to_string(), true));
        }
        app.handle_window_event(&key_event(0xff0d, "\r", true));
        assert_eq!(
            calls.borrow().launches,
            vec![(
                format!("'{}'", script.display()),
                "tinshell-annotate.desktop".to_string(),
                false,
                false
            )]
        );
        assert!(calls.borrow().spawns.is_empty());
        assert!(!app.window.visible);

        app.show();
        app.set_query(&format!("!a {}", image.display()));
        assert_eq!(
            app.window.results[0].title,
            format!("Annotate: {}", image.display())
        );
        app.handle_window_event(&key_event(0xff0d, "\r", true));
        assert_eq!(
            calls.borrow().spawns,
            vec![vec![
                fixture
                    .dir
                    .join("scripts/ensure-annotate-open.sh")
                    .to_string_lossy()
                    .into_owned(),
                image.to_string_lossy().into_owned()
            ]]
        );
    }

    #[test]
    fn configured_list_height_keeps_selection_in_view() {
        let fixture = Fixture::new("list-height");
        let (mut app, _) = fixture.app("list-height");
        app.config.set("listHeight", serde_json::json!(2)).unwrap();
        app.show();
        app.window.results = (0..6)
            .map(|index| {
                LauncherRow::new(
                    format!("row:{index}"),
                    format!("Row {index}"),
                    RowCategory::App,
                )
                .action(RowAction::Spawn(vec!["app".into()]))
            })
            .collect();
        app.window.selected = 0;
        app.window.scroll_offset = 0.0;
        app.handle_window_event(&key_event(0xff54, "", true));
        assert_eq!(app.window.selected, 1);
        assert_eq!(app.window.scroll_offset, 0.0);
        let mut before = app
            .window
            .render_surface(
                tinshell_ui::RenderTarget::new(456.0, 276.0, 1.0),
                &app.config,
            )
            .unwrap();
        app.handle_window_event(&key_event(0xff54, "", true));
        assert_eq!(app.window.selected, 2);
        assert_eq!(app.window.scroll_offset, 1.0);
        let mut after = app
            .window
            .render_surface(
                tinshell_ui::RenderTarget::new(456.0, 276.0, 1.0),
                &app.config,
            )
            .unwrap();
        assert_ne!(
            before.data().unwrap().to_vec(),
            after.data().unwrap().to_vec()
        );
    }

    #[test]
    fn hiding_a_launcher_session_persists_pending_glyph_records() {
        let fixture = Fixture::new("glyph-records");
        let (mut app, _) = fixture.app("glyph-records");
        app.show();
        let mut row =
            LauncherRow::new("emoji-section", "Emoji", RowCategory::Emoji).action(RowAction::Emoji);
        row.emoji_entries = vec![crate::types::EmojiEntry {
            glyph: "😀".into(),
            name: "grinning face".into(),
            keywords: vec![],
        }];
        app.window.results = vec![row];
        app.window.selected = 0;
        app.key(
            Key::Enter,
            tinshell_ui::input::Modifiers {
                shift: true,
                ..Default::default()
            },
        );
        assert_eq!(app.window.pending_records.len(), 1);
        app.hide();
        assert_eq!(app.state.recent_glyphs(4), vec!["😀"]);
    }

    #[test]
    fn show_pick_hide_reset_and_emoji_insert_use_pick_generation_hooks() {
        let fixture = Fixture::new("generation-hooks");
        let (mut app, calls) = fixture.app("generation-hooks");
        app.show();
        assert_eq!(calls.borrow().picks, 1);
        app.hide();
        assert_eq!(calls.borrow().resets, 1);
        app.emoji_insert("😀");
        assert_eq!(calls.borrow().picks, 2);
        assert_eq!(calls.borrow().inserts.len(), 1);
        let mut executor = crate::app::SystemExecutor::default();
        let generation = executor.bump_generation();
        assert!(!executor.is_stale(generation));
        executor.reset_target();
        assert!(executor.is_stale(generation));
    }

    #[test]
    fn modifier_keys_do_not_insert_text_while_arrows_and_ctrl_a_work() {
        let fixture = Fixture::new("modifiers");
        let (mut app, _) = fixture.app("modifiers");
        app.show();
        app.window.input.set_text("zzz");
        for keysym in [
            0xffe1, 0xffe2, 0xffe3, 0xffe4, 0xffe5, 0xffe7, 0xffe9, 0xffeb, 0xffed, 0xfe03, 0xff7e,
            0xff7f,
        ] {
            app.handle_window_event(&key_event(keysym, "", true));
            app.handle_window_event(&key_event(keysym, "", false));
        }
        assert_eq!(app.window.input.text(), "zzz");
        app.handle_window_event(&key_event(0xff51, "", true));
        app.handle_window_event(&key_event(0xff53, "", true));
        assert_eq!(app.window.input.text(), "zzz");
        app.handle_window_event(&WindowEvent::Key {
            window: WindowId(1),
            keycode: 0,
            keysym: Some(u32::from('a')),
            utf8: Some("\u{1}".to_string()),
            pressed: true,
            modifiers: KeyModifiers {
                ctrl: true,
                ..KeyModifiers::default()
            },
        });
        assert_eq!(app.window.entry_selection(), Some((0, 3)));
        app.handle_window_event(&key_event(0xffeb, "", true));
        app.handle_window_event(&key_event(0xffeb, "", false));
        assert_eq!(app.window.input.text(), "zzz");
        assert_eq!(app.window.entry_selection(), Some((0, 3)));
        app.handle_window_event(&key_event(u32::from('d'), "d", true));
        assert_eq!(app.window.input.text(), "d");
    }

    #[test]
    fn iso_left_tab_moves_list_selection_back() {
        let fixture = Fixture::new("iso-left-tab");
        let (mut app, _) = fixture.app("iso-left-tab");
        app.show();
        app.window.results = (0..3)
            .map(|index| {
                LauncherRow::new(
                    format!("row:{index}"),
                    format!("Row {index}"),
                    RowCategory::App,
                )
                .action(RowAction::Spawn(vec!["app".into()]))
            })
            .collect();
        app.window.selected = 0;
        app.handle_window_event(&WindowEvent::Key {
            window: WindowId(1),
            keycode: 0,
            keysym: Some(0xfe20),
            utf8: None,
            pressed: true,
            modifiers: KeyModifiers {
                shift: true,
                ..KeyModifiers::default()
            },
        });
        assert_eq!(app.window.selected, 2);
        assert!(app.window.input.text().is_empty());
    }

    #[test]
    fn touchpad_flick_advances_launcher_rows_and_wheel_cancels_glide() {
        let fixture = Fixture::new("flick-scroll");
        let (mut app, _) = fixture.app("flick-scroll");
        app.show();
        app.handle_window_event(&WindowEvent::Configure {
            window: WindowId(1),
            width: 620,
            height: 420,
        });
        app.window.results = (0..20)
            .map(|index| {
                LauncherRow::new(
                    format!("row:{index}"),
                    format!("Row {index}"),
                    RowCategory::App,
                )
                .action(RowAction::Copy(format!("copy {index}")))
            })
            .collect();
        app.window.selected = 0;
        let list = app.window.layout(620.0, 420.0, &app.config).list;
        let touchpad = |dy: f64, stop: bool, timestamp_ms: u64| WindowEvent::Pointer {
            window: WindowId(1),
            kind: PointerKind::ScrollAxis {
                dx: 0.0,
                dy,
                source: AxisSource::Finger,
                stop,
                timestamp_ms,
            },
            source: InputSource::Pointer,
            x: list.x + 5.0,
            y: list.y + 5.0,
            modifiers: Default::default(),
            serial: None,
        };
        app.handle_window_event(&touchpad(50.0, false, 100));
        app.handle_window_event(&touchpad(50.0, false, 116));
        let immediate = app.window.selected;
        assert!(immediate >= 2, "immediate {immediate}");
        app.handle_window_event(&touchpad(0.0, true, 132));
        app.tick(148);
        let glided = app.window.selected;
        assert!(glided > immediate, "flick glided {glided} from {immediate}");
        let held = glided;
        app.handle_window_event(&WindowEvent::Pointer {
            window: WindowId(1),
            kind: PointerKind::Axis { dx: 0.0, dy: 15.0 },
            source: InputSource::Pointer,
            x: list.x + 5.0,
            y: list.y + 5.0,
            modifiers: Default::default(),
            serial: None,
        });
        let stepped = app.window.selected;
        assert_ne!(stepped, held);
        app.tick(164);
        assert_eq!(app.window.selected, stepped);
    }

    #[test]
    fn touchpad_fractional_drag_tracks_during_gesture_and_coasts_smoothly() {
        let fixture = Fixture::new("flick-timeline");
        let (mut app, _) = fixture.app("flick-timeline");
        app.show();
        app.handle_window_event(&WindowEvent::Configure {
            window: WindowId(1),
            width: 620,
            height: 420,
        });
        app.window.results = (0..30)
            .map(|index| {
                LauncherRow::new(
                    format!("row:{index}"),
                    format!("Row {index}"),
                    RowCategory::App,
                )
                .action(RowAction::Copy(format!("copy {index}")))
            })
            .collect();
        app.window.selected = 0;
        let list = app.window.layout(620.0, 420.0, &app.config).list;
        let touchpad = |dy: f64, stop: bool, timestamp_ms: u64| WindowEvent::Pointer {
            window: WindowId(1),
            kind: PointerKind::ScrollAxis {
                dx: 0.0,
                dy,
                source: AxisSource::Finger,
                stop,
                timestamp_ms,
            },
            source: InputSource::Pointer,
            x: list.x + 5.0,
            y: list.y + 5.0,
            modifiers: Default::default(),
            serial: None,
        };
        let frame_delta = 2.5;
        app.handle_window_event(&touchpad(frame_delta, false, 1_000));
        assert_eq!(app.window.flick_list_px, frame_delta);
        assert_eq!(app.window.selected, 0);
        let mut timestamp = 1_016u64;
        for _ in 1..24 {
            app.handle_window_event(&touchpad(frame_delta, false, timestamp));
            timestamp += 16;
        }
        let during_gesture = app.window.selected;
        assert!(
            during_gesture > 0,
            "launcher did not step rows during the drag"
        );
        let residual = app.window.flick_list_px;
        assert!(residual > 0.0 && residual < 100.0);
        let release = timestamp + 8;
        app.handle_window_event(&touchpad(0.0, true, release));
        assert_eq!(app.window.selected, during_gesture);
        assert_eq!(app.window.flick_list_px, residual);
        app.tick(release);
        let mut now = release;
        for _ in 0..300 {
            let Some(deadline) = app.next_deadline_ms() else {
                break;
            };
            if deadline > now + 5_000 {
                break;
            }
            now = deadline.max(now + 1);
            app.tick(now);
        }
        assert!(
            app.window.selected > during_gesture,
            "launcher did not coast from release velocity"
        );
        assert!(!app.window.flick_list.is_active());
    }

    #[test]
    fn layer_spec_requests_the_configured_card_surface_and_renders_it() {
        use tinshell_app::WindowApplication;
        use tinshell_window::{LayerSurfaceSpec, SurfaceDimension, WindowKind};

        let fixture = Fixture::new("layer-size");
        let (mut app, _) = fixture.app("layer-size");
        app.show();
        app.output_event(&tinshell_app::OutputEvent {
            change: Default::default(),
            output: tinshell_app::OutputInfo {
                mode_width: 2880,
                mode_height: 1800,
                scale: 2,
                ..Default::default()
            },
        });
        assert_eq!(app.monitor_width, 1440.0);
        let bindings = app.window_bindings();
        assert_eq!(bindings.len(), 1);
        let WindowKind::Layer(LayerSurfaceSpec { width, height, .. }) = &bindings[0].spec.kind
        else {
            panic!("expected layer window");
        };
        // 1440 logical width * 0.3 = 432; empty outer card height is 36 + 12 padding.
        assert_eq!(
            (*width, *height),
            (SurfaceDimension::Px(432), SurfaceDimension::Px(48))
        );
        assert!(bindings[0].input_region.is_none());
        let surface = app.render_window("launcher", 432, 48, 1.0).unwrap();
        assert_eq!((surface.width(), surface.height()), (432, 48));
        app.window.results = vec![
            LauncherRow::new("one", "One", RowCategory::App).action(RowAction::Copy("one".into())),
        ];
        app.render_window("launcher", 432, 96, 1.0).unwrap();
        let (_, height) =
            crate::v1_render::target_size(&app.window, &app.config, app.monitor_width);
        assert_eq!(height, 96);
        let layout = app.window.layout(432.0, 96.0, &app.config);
        let row = layout.rows[0].rect;
        app.show();
        app.window.results = vec![
            LauncherRow::new("one", "One", RowCategory::App).action(RowAction::Copy("one".into())),
        ];
        app.handle_window_event(&WindowEvent::Configure {
            window: WindowId(1),
            width: 432,
            height: 96,
        });
        app.handle_window_event(&WindowEvent::Pointer {
            window: WindowId(1),
            kind: PointerKind::Motion,
            source: InputSource::Pointer,
            x: row.x + 10.0,
            y: row.y + 10.0,
            modifiers: Default::default(),
            serial: None,
        });
        assert_eq!(app.window.hovered_row, Some(0));
    }

    #[test]
    fn window_events_route_keys_pointer_scroll_and_focus() {
        let fixture = Fixture::new("events");
        let (mut app, calls) = fixture.app("events");
        app.show();
        app.handle_window_event(&WindowEvent::Configure {
            window: WindowId(1),
            width: 620,
            height: 420,
        });
        assert_eq!(app.surface_size, (620.0, 420.0));
        app.handle_window_event(&key_event(97, "a", true));
        assert_eq!(app.window.input.text(), "a");
        app.handle_window_event(&key_event(0xff1b, "\u{1b}", true));
        assert!(!app.window.visible);

        app.show();
        app.window.results = (0..8)
            .map(|index| {
                LauncherRow::new(
                    format!("row:{index}"),
                    format!("Row {index}"),
                    RowCategory::App,
                )
                .action(RowAction::Copy(format!("copy {index}")))
            })
            .collect();
        app.window.selected = 0;
        let list = app.window.layout(620.0, 420.0, &app.config).list;
        app.handle_window_event(&WindowEvent::Pointer {
            window: WindowId(1),
            kind: PointerKind::Axis { dx: 0.0, dy: 1.0 },
            source: InputSource::Pointer,
            x: list.x + 5.0,
            y: list.y + 5.0,
            modifiers: Default::default(),
            serial: None,
        });
        assert_eq!(app.window.selected, 1);

        app.window.results = vec![
            LauncherRow::new("open", "Open", RowCategory::App)
                .action(RowAction::Open("https://example.com".into())),
        ];
        app.window.input.set_text("firefox");
        app.window.selected = 0;
        let layout = app.window.layout(620.0, 420.0, &app.config);
        let point = Point::new(layout.rows[0].rect.x + 10.0, layout.rows[0].rect.y + 10.0);
        app.handle_window_event(&WindowEvent::Pointer {
            window: WindowId(1),
            kind: PointerKind::Motion,
            source: InputSource::Pointer,
            x: point.x,
            y: point.y,
            modifiers: Default::default(),
            serial: None,
        });
        assert_eq!(app.window.hovered_row, Some(0));
        app.handle_window_event(&WindowEvent::Pointer {
            window: WindowId(1),
            kind: PointerKind::Press(0x110),
            source: InputSource::Pointer,
            x: point.x,
            y: point.y,
            modifiers: Default::default(),
            serial: None,
        });
        app.handle_window_event(&WindowEvent::Pointer {
            window: WindowId(1),
            kind: PointerKind::Release(0x110),
            source: InputSource::Pointer,
            x: point.x,
            y: point.y,
            modifiers: Default::default(),
            serial: None,
        });
        assert_eq!(calls.borrow().opens, vec!["https://example.com"]);
        assert!(!app.window.visible);
        assert_eq!(
            app.window.history.first().map(String::as_str),
            Some("firefox")
        );

        app.show();
        assert!(app.handle_window_event(&WindowEvent::Focus {
            window: WindowId(1),
            focused: false,
        }));
        assert!(!app.window.visible);
        app.handle_window_event(&WindowEvent::Focus {
            window: WindowId(1),
            focused: true,
        });
        assert!(app.window.focused);
    }

    #[test]
    fn query_history_persists_versioned_dev_state_and_reloads() {
        let fixture = Fixture::new("history");
        let (mut app, _) = fixture.app("history");
        app.show();
        app.window.input.set_text("firefox");
        app.window.results = vec![
            LauncherRow::new("open", "Open", RowCategory::App)
                .action(RowAction::Open("https://example.com".into())),
        ];
        app.window.selected = 0;
        let activation = app.activate_selected();
        assert!(activation.ran);
        let path = app.env.paths.state_file("launcher", "state.json");
        let parsed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(parsed["version"], 1);
        assert_eq!(parsed["history"], serde_json::json!(["firefox"]));

        let (mut reloaded, _) = fixture.app("history-reload");
        assert_eq!(reloaded.window.history, vec!["firefox"]);
        reloaded.show();
        reloaded.set_query("fire");
        assert!(
            reloaded
                .window
                .results
                .iter()
                .any(|row| row.category == RowCategory::History && row.title == "firefox")
        );
    }

    #[test]
    fn approved_bang_lookups_auto_save_after_settle_and_searches_need_enter() {
        let fixture = Fixture::new("bang-recents");
        let (mut app, calls) = fixture.app("bang-recents");
        app.show();
        app.set_query("!def hy");
        app.set_query("!def hyprland");
        app.tick(1_000);
        assert_eq!(app.window.history, vec!["!def hyprland"]);
        app.hide();
        app.show();
        app.set_query("!b64 hello");
        app.tick(2_000);
        assert_eq!(app.window.history, vec!["!b64 hello", "!def hyprland"]);

        app.set_query("!wiki hyprland");
        app.tick(3_000);
        assert_eq!(app.window.history.len(), 2);
        app.hide();
        assert_eq!(app.window.history.len(), 2);
        app.show();
        app.set_query("!wiki hyprland");
        app.handle_window_event(&key_event(0xff0d, "\r", true));
        assert_eq!(app.window.history[0], "!wiki hyprland");
        assert_eq!(calls.borrow().opens.len(), 1);
        assert!(calls.borrow().opens[0].contains("wikipedia"));
    }

    #[test]
    fn right_arrow_on_recent_row_fills_query_and_enter_executes() {
        let fixture = Fixture::new("recent-right");
        let (mut app, calls) = fixture.app("recent-right");
        app.window.history = vec!["https://example.com".into()];
        app.show();
        assert_eq!(
            app.window.results[0].action,
            RowAction::CommitQuery("https://example.com".into())
        );
        app.handle_window_event(&key_event(0xff53, "", true));
        assert!(app.window.visible);
        assert_eq!(app.window.input.text(), "https://example.com");
        assert!(calls.borrow().opens.is_empty());
        assert_eq!(app.window.history, vec!["https://example.com"]);
        app.handle_window_event(&key_event(0xff0d, "\r", true));
        assert_eq!(calls.borrow().opens, vec!["https://example.com"]);
        assert_eq!(app.window.history, vec!["https://example.com"]);
        assert!(!app.window.visible);
    }

    #[test]
    fn enter_once_on_empty_recent_rows_fills_conversion_and_launches_app() {
        let fixture = Fixture::new("recent-direct");
        let apps_dir = fixture.dir.join("apps");
        std::fs::create_dir_all(&apps_dir).unwrap();
        std::fs::write(
            apps_dir.join("annotate.desktop"),
            "[Desktop Entry]\nType=Application\nName=Annotate\nIcon=annotate\nExec=annotate\n",
        )
        .unwrap();
        let (mut app, calls) =
            fixture.app_with_apps("recent-direct", AppIndex::from_dir(&apps_dir));
        app.window.history = vec!["1 cup to ml".into(), "annotate".into()];
        app.show();
        let conversion = app
            .window
            .results
            .iter()
            .position(|row| row.title == "1 cup to ml")
            .unwrap();
        assert_eq!(
            app.window.results[conversion].action,
            RowAction::CommitQuery("1 cup to ml".into())
        );
        app.window.selected = conversion;
        app.handle_window_event(&key_event(0xff0d, "\r", true));
        assert!(app.window.visible, "recent conversion Enter stays open");
        assert_eq!(app.window.input.text(), "1 cup to ml");
        assert_eq!(app.window.selected, 0);
        assert_eq!(app.window.results.len(), 1);
        assert_eq!(app.window.results[0].id, "unit:1 cup = 250 mL");
        assert_eq!(app.window.results[0].action, RowAction::Preview);
        assert_eq!(app.window.history, vec!["1 cup to ml", "annotate"]);
        assert!(calls.borrow().copies.is_empty());

        app.show();
        let app_row = app
            .window
            .results
            .iter()
            .position(|row| row.title == "Annotate")
            .unwrap();
        app.window.selected = app_row;
        app.handle_window_event(&key_event(0xff0d, "\r", true));
        assert_eq!(calls.borrow().launches.len(), 1);
        assert_eq!(calls.borrow().launches[0].0, "'annotate'");
        assert!(!app.window.visible);
        assert_eq!(app.window.history[0], "annotate");
    }
    #[test]
    fn enter_on_recent_pending_conversion_fills_and_reevaluates() {
        let fixture = Fixture::new("recent-async");
        let (app, calls) = fixture.app("recent-async");
        let mut app = app.with_async_runner(Arc::new(StubCalcRunner));
        app.window.history = vec!["50 cad to usd".into()];
        app.show();
        assert_eq!(app.window.results[0].title, "50 cad to usd");
        assert_eq!(
            app.window.results[0].action,
            RowAction::CommitQuery("50 cad to usd".into())
        );
        app.handle_window_event(&key_event(0xff0d, "\r", true));
        assert!(app.window.visible, "recent conversion Enter stays open");
        assert_eq!(app.window.input.text(), "50 cad to usd");
        app.tick(0);
        app.tick(175);
        let deadline = Instant::now() + Duration::from_secs(2);
        while app.window.results.is_empty() && Instant::now() < deadline {
            app.tick(200);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(app.window.results.len(), 1);
        assert_eq!(app.window.results[0].id, "calc:qalc");
        assert_eq!(app.window.results[0].title, "USD 34.8099");
        assert_eq!(app.window.results[0].action, RowAction::Preview);
        assert!(app.window.visible);
        assert_eq!(app.window.history, vec!["50 cad to usd"]);
        assert!(calls.borrow().copies.is_empty());
        assert!(calls.borrow().opens.is_empty());
        assert!(calls.borrow().launches.is_empty());
    }

    #[test]
    fn enter_on_filtered_recent_conversion_fills_and_reevaluates() {
        let fixture = Fixture::new("recent-filtered");
        let (mut app, calls) = fixture.app("recent-filtered");
        app.window.history = vec!["1 cup to ml".into()];
        app.show();
        app.set_query("1 c");
        let history = app
            .window
            .results
            .iter()
            .position(|row| row.category == RowCategory::History && row.title == "1 cup to ml")
            .expect("filtered recent row");
        assert_eq!(
            app.window.results[history].action,
            RowAction::CommitQuery("1 cup to ml".into())
        );
        app.window.selected = history;
        app.handle_window_event(&key_event(0xff0d, "\r", true));
        assert!(app.window.visible);
        assert_eq!(app.window.input.text(), "1 cup to ml");
        assert_eq!(app.window.results.len(), 1);
        assert_eq!(app.window.results[0].id, "unit:1 cup = 250 mL");
        assert_eq!(app.window.results[0].action, RowAction::Preview);
        assert_eq!(app.window.history, vec!["1 cup to ml"]);
        assert!(calls.borrow().copies.is_empty());
    }
    #[test]
    fn enter_on_settled_cad_conversion_result_is_a_noop() {
        let fixture = Fixture::new("typed-async-enter");
        let (app, calls) = fixture.app("typed-async-enter");
        let mut app = app.with_async_runner(Arc::new(StubCalcRunner));
        app.show();
        for ch in "50 cad to usd".chars() {
            app.handle_window_event(&key_event(0x35, &ch.to_string(), true));
        }
        app.tick(0);
        app.tick(175);
        assert!(app.window.busy, "calculator job is pending");
        let deadline = Instant::now() + Duration::from_secs(2);
        while app.window.busy && Instant::now() < deadline {
            app.tick(200);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!app.window.busy);
        assert_eq!(app.window.results.len(), 1);
        assert_eq!(app.window.results[0].id, "calc:qalc");
        assert_eq!(app.window.results[0].title, "USD 34.8099");
        assert_eq!(app.window.results[0].action, RowAction::Preview);
        let before = app.window.results.clone();
        let selected = app.window.selected;
        let history = app.window.history.clone();
        app.handle_window_event(&key_event(0xff0d, "\r", true));
        assert!(app.window.visible, "calculator result Enter stays open");
        assert_eq!(app.window.input.text(), "50 cad to usd");
        assert_eq!(app.window.selected, selected);
        assert_eq!(app.window.results, before);
        assert_eq!(app.window.history, history);
        assert!(calls.borrow().copies.is_empty());
        assert!(calls.borrow().opens.is_empty());
        assert!(calls.borrow().launches.is_empty());
    }

    #[test]
    fn enter_on_unit_conversion_result_is_a_noop() {
        let fixture = Fixture::new("unit-enter-noop");
        let (mut app, calls) = fixture.app("unit-enter-noop");
        app.show();
        app.set_query("1 cup to ml");
        assert_eq!(app.window.results.len(), 1);
        assert_eq!(app.window.results[0].id, "unit:1 cup = 250 mL");
        assert_eq!(app.window.results[0].action, RowAction::Preview);
        let before = app.window.results.clone();
        app.handle_window_event(&key_event(0xff0d, "\r", true));
        assert!(app.window.visible);
        assert_eq!(app.window.input.text(), "1 cup to ml");
        assert_eq!(app.window.selected, 0);
        assert_eq!(app.window.results, before);
        assert!(app.window.history.is_empty());
        assert!(calls.borrow().copies.is_empty());
    }

    #[test]
    fn enter_on_bang_copy_result_still_commits_and_hides() {
        let fixture = Fixture::new("bang-copy-enter");
        let (mut app, calls) = fixture.app("bang-copy-enter");
        app.show();
        app.set_query("!b64 hello");
        assert_eq!(app.window.results.len(), 1);
        assert_eq!(app.window.results[0].category, RowCategory::Bang);
        assert!(matches!(app.window.results[0].action, RowAction::Copy(_)));
        let expected = app.window.results[0].title.clone();
        app.handle_window_event(&key_event(0xff0d, "\r", true));
        assert_eq!(calls.borrow().copies, vec![expected]);
        assert!(!app.window.visible);
    }
    #[test]
    fn enter_on_refuse_and_set_query_rows_leaves_state_unchanged() {
        let fixture = Fixture::new("nonexec-rows");
        let (mut app, calls) = fixture.app("nonexec-rows");
        app.show();
        app.window.results = vec![
            LauncherRow::new("refuse", "Nothing to open", RowCategory::Bang)
                .action(RowAction::Refuse),
            LauncherRow::new("set-query", "Fill query", RowCategory::History)
                .action(RowAction::SetQuery("fill me".into())),
        ];
        app.window.selected = 0;
        for index in 0..2 {
            app.window.selected = index;
            let before = app.window.results.clone();
            app.handle_window_event(&key_event(0xff0d, "\r", true));
            assert!(app.window.visible);
            assert!(app.window.input.text().is_empty());
            assert_eq!(app.window.selected, index);
            assert_eq!(app.window.results, before);
        }
        assert!(calls.borrow().copies.is_empty());
        assert!(calls.borrow().opens.is_empty());
        assert!(calls.borrow().launches.is_empty());
    }

    #[test]
    fn non_interactive_debug_conversions_leave_history_unchanged() {
        let fixture = Fixture::new("history-chain");
        let (app, _) = fixture.app("history-chain");
        let mut app = app.with_async_runner(Arc::new(StubCalcRunner));
        let _ = app.debug_query("50 cad to usd");
        let _ = app.debug_query("500 cad to cny");
        assert!(app.window.history.is_empty());
        app.window.selected = 0;
        let activation = app.activate_selected();
        assert!(!activation.ran);
        assert_eq!(activation.action, RowAction::Preview);
        assert!(app.window.history.is_empty());
    }
    struct StubNoneCalcRunner;

    impl crate::async_job::AsyncTaskRunner for StubNoneCalcRunner {
        fn run(
            &self,
            task: crate::async_job::AsyncTask,
            _cancelled: Arc<AtomicBool>,
        ) -> crate::async_job::AsyncResult {
            let mut result = crate::async_job::AsyncTaskResult::default();
            if task.calc_query.is_some() {
                result.calc = Some(None);
            }
            crate::async_job::AsyncResult::Done(Box::new(result))
        }
    }

    struct CadQalc;

    impl crate::sources::calc::QalcRunner for CadQalc {
        fn run(&self, args: &[String], _timeout_ms: u64) -> Option<String> {
            let expr = args.last().map(String::as_str)?;
            let output = match expr {
                "50 cad to usd" => "USD 34.8099",
                "50 cad" => "CAD 50",
                "1 cad to usd" => "USD 0.6962",
                "500 cad to cny" => "CNY 2671.2",
                "500 cad" => "CAD 500",
                "1 cad to cny" => "CNY 5.3424",
                _ => return None,
            };
            Some(output.to_string())
        }
    }

    struct StubCalcRunner;

    impl crate::async_job::AsyncTaskRunner for StubCalcRunner {
        fn run(
            &self,
            task: crate::async_job::AsyncTask,
            _cancelled: Arc<AtomicBool>,
        ) -> crate::async_job::AsyncResult {
            let mut result = crate::async_job::AsyncTaskResult::default();
            if let Some(query) = task.calc_query {
                let mut refresh = 0u64;
                result.calc = Some(crate::sources::calc::calc_with(
                    &query,
                    &task.config,
                    &CadQalc,
                    &mut refresh,
                    1_700_000_000_000,
                ));
            }
            crate::async_job::AsyncResult::Done(Box::new(result))
        }
    }

    #[test]
    fn noninteractive_edit_chain_keeps_only_settled_final_lookup() {
        let fixture = Fixture::new("history-edit-chain");
        let (app, _) = fixture.app("history-edit-chain");
        let mut app = app.with_async_runner(Arc::new(StubCalcRunner));
        app.show();
        app.set_query("50 cad to usd");
        app.settle_async();
        assert!(
            app.window
                .results
                .iter()
                .any(|row| row.action == RowAction::Preview),
            "calculator conversion result is present"
        );
        assert_eq!(app.window.history, vec!["50 cad to usd"]);
        app.set_query("500 cad to cny");
        app.settle_async();
        assert_eq!(app.window.history, vec!["500 cad to cny"]);
        let path = app.env.paths.state_file("launcher", "state.json");
        let parsed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(parsed["history"], serde_json::json!(["500 cad to cny"]));

        app.hide();
        app.show();
        assert!(
            app.window
                .results
                .iter()
                .any(|row| row.title == "500 cad to cny")
        );
        app.set_query("1 cup to ml");
        let preview = app
            .window
            .results
            .iter()
            .position(|row| row.action == RowAction::Preview)
            .unwrap();
        app.window.selected = preview;
        let activation = app.activate_selected();
        assert!(!activation.ran);
        assert!(app.window.visible);
        assert_eq!(app.window.history, vec!["500 cad to cny"]);
    }
    #[test]
    fn typing_non_conversion_queries_without_enter_records_nothing() {
        let fixture = Fixture::new("typed-no-record");
        let (mut app, calls) = fixture.app("typed-no-record");
        let directory = fixture.dir.to_string_lossy().into_owned();
        app.show();
        app.set_query("https://example.com");
        assert!(!app.window.results.is_empty());
        app.tick(1_000);
        assert!(app.window.history.is_empty());
        app.set_query(&directory);
        assert!(!app.window.results.is_empty());
        app.tick(2_000);
        assert!(app.window.history.is_empty());
        app.hide();
        assert!(app.window.history.is_empty());

        app.show();
        assert!(
            app.window
                .results
                .iter()
                .all(|row| row.category != RowCategory::History)
        );
        app.set_query("https://example.com");
        app.handle_window_event(&key_event(0xff0d, "\r", true));
        assert_eq!(calls.borrow().opens, vec!["https://example.com"]);
        assert_eq!(app.window.history, vec!["https://example.com"]);

        app.show();
        app.set_query(&directory);
        app.handle_window_event(&key_event(0xff0d, "\r", true));
        assert_eq!(
            calls.borrow().opens,
            vec!["https://example.com", directory.as_str()]
        );
        assert_eq!(app.window.history[0], directory);
    }

    #[test]
    fn enter_on_non_executable_expression_is_a_noop() {
        let fixture = Fixture::new("enter-noop");
        let (mut app, calls) = fixture.app("enter-noop");
        app.window.history = vec!["50 cad to usd".into()];
        app.show();
        app.set_query("50 cad to usd");
        assert!(app.window.results.is_empty());
        let selected = app.window.selected;
        app.handle_window_event(&key_event(0xff0d, "\r", true));
        assert!(
            app.window.visible,
            "non-executable Enter must keep launcher open"
        );
        assert_eq!(app.window.selected, selected);
        assert_eq!(app.window.input.text(), "50 cad to usd");
        assert!(calls.borrow().copies.is_empty());
        assert!(calls.borrow().opens.is_empty());
        assert!(calls.borrow().launches.is_empty());
    }

    #[test]
    fn enter_after_typing_non_executable_expression_stays_open() {
        let fixture = Fixture::new("enter-noop-typed");
        let (mut app, calls) = fixture.app("enter-noop-typed");
        app.show();
        for ch in "50 cad to usd".chars() {
            app.handle_window_event(&key_event(0, &ch.to_string(), true));
        }
        let before_titles: Vec<String> = app
            .window
            .results
            .iter()
            .map(|row| row.title.clone())
            .collect();
        let selected = app.window.selected;
        app.handle_window_event(&key_event(0xff0d, "\r", true));
        assert!(app.window.visible, "Enter must not close launcher");
        assert_eq!(app.window.input.text(), "50 cad to usd");
        assert_eq!(app.window.selected, selected);
        let after_titles: Vec<String> = app
            .window
            .results
            .iter()
            .map(|row| row.title.clone())
            .collect();
        assert_eq!(after_titles, before_titles);
        assert!(calls.borrow().copies.is_empty());
        assert!(calls.borrow().opens.is_empty());
        assert!(calls.borrow().launches.is_empty());
    }

    #[test]
    fn enter_on_pending_or_empty_async_conversion_is_noop() {
        let started = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::new(AtomicBool::new(true));
        let fixture = Fixture::new("async-enter-noop");
        let (app, calls) = fixture.app("async-enter-noop");
        let mut app = app.with_async_runner(Arc::new(SlowAsyncRunner::new(
            Arc::clone(&started),
            Arc::clone(&cancelled),
            80,
            "preview",
        )));
        app.show();
        app.set_query("50 cad to usd");
        let titles_before: Vec<String> =
            app.window.results.iter().map(|r| r.title.clone()).collect();
        app.tick(0);
        app.tick(175);
        let deadline = Instant::now() + Duration::from_secs(2);
        while !started.load(Ordering::SeqCst) && Instant::now() < deadline {
            app.tick(1);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            started.load(Ordering::SeqCst),
            "conversion job did not start"
        );
        let selected = app.window.selected;
        app.handle_window_event(&key_event(0xff0d, "\r", true));
        assert!(
            app.window.visible,
            "Enter while conversion pending stays open"
        );
        assert_eq!(app.window.input.text(), "50 cad to usd");
        assert_eq!(app.window.selected, selected);
        let deadline = Instant::now() + Duration::from_secs(2);
        while app.window.busy && Instant::now() < deadline {
            app.tick(200);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!app.window.busy);
        app.handle_window_event(&key_event(0xff0d, "\r", true));
        assert!(app.window.visible, "Enter after empty settle stays open");
        assert_eq!(app.window.input.text(), "50 cad to usd");
        assert_eq!(
            app.window
                .results
                .iter()
                .map(|r| r.title.clone())
                .collect::<Vec<_>>(),
            titles_before
        );
        assert!(calls.borrow().copies.is_empty());
        assert!(calls.borrow().opens.is_empty());
        assert!(calls.borrow().launches.is_empty());
    }

    #[test]
    fn enter_on_none_calc_settled_query_is_noop() {
        let fixture = Fixture::new("none-calc-noop");
        let (app, calls) = fixture.app("none-calc-noop");
        let mut app = app.with_async_runner(Arc::new(StubNoneCalcRunner));
        app.show();
        app.set_query("50 cad to usd");
        app.settle_async();
        assert!(app.window.results.is_empty());
        let selected = app.window.selected;
        app.handle_window_event(&key_event(0xff0d, "\r", true));
        assert!(app.window.visible);
        assert_eq!(app.window.input.text(), "50 cad to usd");
        assert_eq!(app.window.selected, selected);
        assert!(app.window.results.is_empty());
        assert!(calls.borrow().copies.is_empty());
        assert!(calls.borrow().opens.is_empty());
        assert!(calls.borrow().launches.is_empty());
    }

    #[test]
    fn enter_on_recent_none_calc_query_fills_and_reevaluates() {
        let fixture = Fixture::new("recent-none-calc-noop");
        let (app, calls) = fixture.app("recent-none-calc-noop");
        let mut app = app.with_async_runner(Arc::new(StubNoneCalcRunner));
        app.window.history = vec!["50 cad to usd".into()];
        app.show();
        assert_eq!(
            app.window.results[0].action,
            RowAction::CommitQuery("50 cad to usd".into())
        );
        app.handle_window_event(&key_event(0xff0d, "\r", true));
        app.tick(0);
        app.tick(175);
        let deadline = Instant::now() + Duration::from_secs(2);
        while (app.window.busy || app.window.combiner.pending_work().is_some())
            && Instant::now() < deadline
        {
            app.tick(200);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(!app.window.busy);
        assert!(app.window.visible);
        assert_eq!(app.window.input.text(), "50 cad to usd");
        assert_eq!(app.window.selected, 0);
        assert!(app.window.results.is_empty());
        assert_eq!(app.window.history, vec!["50 cad to usd"]);
        assert!(calls.borrow().copies.is_empty());
        assert!(calls.borrow().opens.is_empty());
        assert!(calls.borrow().launches.is_empty());
    }
    #[test]
    fn recently_launched_app_moves_above_other_empty_query_recents() {
        let fixture = Fixture::new("recent-order");
        let apps_dir = fixture.dir.join("apps");
        std::fs::create_dir_all(&apps_dir).unwrap();
        std::fs::write(
            apps_dir.join("annotate.desktop"),
            "[Desktop Entry]\nType=Application\nName=Annotate\nIcon=annotate\nExec=annotate\n",
        )
        .unwrap();
        let (mut app, calls) = fixture.app_with_apps("recent-order", AppIndex::from_dir(&apps_dir));
        app.window.history = vec!["one".into(), "two".into(), "annotate".into()];
        app.show();
        let titles: Vec<String> = app.window.results.iter().map(|r| r.title.clone()).collect();
        assert_eq!(
            titles,
            vec!["one", "two", "Annotate"],
            "apps keep recency order"
        );
        app.set_query("annotate");
        let app_index = app
            .window
            .results
            .iter()
            .position(|row| row.id == "app:annotate.desktop")
            .unwrap();
        app.window.selected = app_index;
        app.handle_window_event(&key_event(0xff0d, "\r", true));
        assert_eq!(calls.borrow().launches.len(), 1);
        assert!(!app.window.visible);
        assert_eq!(app.window.history[0], "annotate");
        app.show();
        let titles: Vec<String> = app.window.results.iter().map(|r| r.title.clone()).collect();
        assert_eq!(titles, vec!["Annotate", "one", "two"]);
        assert_eq!(app.window.results[0].recent_rank, Some(0));
    }

    #[test]
    fn enter_on_recent_query_without_executable_result_fills_and_reevaluates() {
        let fixture = Fixture::new("recent-enter-noop");
        let (mut app, calls) = fixture.app("recent-enter-noop");
        app.config
            .set("sources.calc", serde_json::json!(false))
            .unwrap();
        app.window.history = vec!["50 cad to usd".into()];
        app.show();
        assert_eq!(app.window.results[0].title, "50 cad to usd");
        assert_eq!(
            app.window.results[0].action,
            RowAction::CommitQuery("50 cad to usd".into())
        );
        app.handle_window_event(&key_event(0xff0d, "\r", true));
        assert!(app.window.visible, "non-executable recent Enter stays open");
        assert_eq!(app.window.input.text(), "50 cad to usd");
        assert_eq!(app.window.selected, 0);
        assert!(app.window.results.is_empty());
        assert_eq!(app.window.history, vec!["50 cad to usd"]);
        assert!(calls.borrow().copies.is_empty());
        assert!(calls.borrow().opens.is_empty());
        assert!(calls.borrow().launches.is_empty());
    }
    #[test]
    fn enter_on_typed_conversion_is_noop() {
        let fixture = Fixture::new("typed-conversion-enter");
        let (mut app, calls) = fixture.app("typed-conversion-enter");
        app.show();
        app.set_query("1 cup to ml");
        assert!(app.window.history.is_empty());
        let before = app.window.results.clone();
        app.handle_window_event(&key_event(0xff0d, "\r", true));
        assert!(app.window.visible);
        assert_eq!(app.window.input.text(), "1 cup to ml");
        assert_eq!(app.window.selected, 0);
        assert_eq!(app.window.results, before);
        assert!(app.window.history.is_empty());
        assert!(calls.borrow().copies.is_empty());
    }
    #[test]
    fn conversion_chain_edited_before_settle_records_only_final_query() {
        let fixture = Fixture::new("conversion-chain");
        let (mut app, _) = fixture.app("conversion-chain");
        app.show();
        app.set_query("50 cup to ml");
        app.tick(60);
        assert!(app.window.history.is_empty());
        app.set_query("500 cup to ml");
        app.tick(100);
        assert!(app.window.history.is_empty());
        app.tick(1_000);
        assert_eq!(app.window.history, vec!["500 cup to ml"]);
    }

    #[test]
    fn noninteractive_sync_edit_chain_settles_only_final_query() {
        let fixture = Fixture::new("history-sync-chain");
        let (mut app, _) = fixture.app("history-sync-chain");
        app.show();
        app.set_query("50 cup to ml");
        app.tick(1_000);
        assert_eq!(app.window.history, vec!["50 cup to ml"]);
        app.set_query("500 cup to ml");
        app.tick(1_175);
        assert_eq!(app.window.history, vec!["500 cup to ml"]);
        let history = app.window.history.clone();
        app.hide();
        app.show();
        assert_eq!(app.window.history, history);
        assert!(
            app.window
                .results
                .iter()
                .any(|row| row.title == "500 cup to ml")
        );
    }

    #[test]
    fn height_animation_steps_binding_and_deadline() {
        use tinshell_app::WindowApplication;
        use tinshell_window::{LayerSurfaceSpec, SurfaceDimension, WindowKind};

        let fixture = Fixture::new("height-anim");
        let (mut app, _) = fixture.app("height-anim");
        app.show();
        app.window.show_cursor = false;
        app.tick(0);
        let height_of = |app: &LauncherApp| {
            let bindings = app.window_bindings();
            let WindowKind::Layer(LayerSurfaceSpec {
                height: SurfaceDimension::Px(height),
                ..
            }) = &bindings[0].spec.kind
            else {
                panic!("expected layer window");
            };
            *height
        };
        assert_eq!(height_of(&app), 48);
        app.set_query("1 cup to ml");
        assert_eq!(height_of(&app), 48, "binding starts at the current height");
        assert_eq!(app.next_deadline_ms(), Some(16));
        let mut heights = vec![height_of(&app)];
        let mut now = 0;
        while let Some(deadline) = app.next_deadline_ms() {
            assert!(deadline > now);
            now = deadline;
            app.tick(now);
            heights.push(height_of(&app));
            assert!(heights.len() < 50, "height animation did not settle");
        }
        assert_eq!(now, 180);
        assert!(heights.windows(2).all(|pair| pair[1] >= pair[0]));
        assert!(heights.iter().any(|height| *height > 48 && *height < 96));
        assert_eq!(*heights.last().unwrap(), 96);
        assert_eq!(app.next_deadline_ms(), None);
    }

    #[test]
    fn hidden_launcher_arms_no_cursor_blink_deadline() {
        let fixture = Fixture::new("hidden-deadline");
        let (mut app, _) = fixture.app("hidden-deadline");
        app.show();
        app.window.focused = false;
        app.window.show_cursor = false;
        app.tick(0);
        let mut now = 0;
        while let Some(deadline) = app.next_deadline_ms() {
            if deadline > now + 5_000 {
                break;
            }
            now = deadline.max(now + 1);
            app.tick(now);
        }
        assert_eq!(app.next_deadline_ms(), None);
        app.window.focused = true;
        app.window.show_cursor = true;
        assert!(
            app.next_deadline_ms().is_some(),
            "visible cursor blink schedules a deadline"
        );
        app.hide();
        app.tick(now + 16);
        assert!(!app.window.focused);
        assert!(!app.window.show_cursor);
        assert_eq!(
            app.next_deadline_ms(),
            None,
            "hidden launcher must not keep waking for cursor blink"
        );
    }

    #[test]
    fn height_eases_on_content_growth_and_shrink_and_settles() {
        use tinshell_app::WindowApplication;
        use tinshell_window::{LayerSurfaceSpec, SurfaceDimension, WindowKind};

        let fixture = Fixture::new("height-shrink-grow");
        let (mut app, _) = fixture.app("height-shrink-grow");
        app.show();
        app.window.show_cursor = false;
        app.tick(0);
        let height_of = |app: &LauncherApp| {
            let bindings = app.window_bindings();
            let WindowKind::Layer(LayerSurfaceSpec {
                height: SurfaceDimension::Px(height),
                ..
            }) = &bindings[0].spec.kind
            else {
                panic!("expected layer window");
            };
            *height
        };
        let row = |index: usize| {
            LauncherRow::new(
                format!("row:{index}"),
                format!("Row {index}"),
                RowCategory::App,
            )
            .action(RowAction::Copy(format!("copy {index}")))
        };
        assert_eq!(height_of(&app), 48);
        app.window.apply_batch(
            ResultBatch {
                results: (0..3).map(row).collect(),
                incremental: false,
                emoji_mode: false,
            },
            &app.config,
        );
        assert_eq!(height_of(&app), 48, "growth starts at the current height");
        let mut heights = vec![height_of(&app)];
        let mut now = 0;
        while let Some(deadline) = app.next_deadline_ms() {
            assert!(deadline > now);
            now = deadline;
            app.tick(now);
            heights.push(height_of(&app));
            assert!(heights.len() < 50, "growth did not settle");
        }
        assert_eq!(now, 180);
        assert_eq!(*heights.last().unwrap(), 192);
        assert!(heights.windows(2).all(|pair| pair[1] >= pair[0]));
        assert!(heights.iter().any(|height| *height > 48 && *height < 192));

        app.window.apply_batch(
            ResultBatch {
                results: vec![row(0)],
                incremental: false,
                emoji_mode: false,
            },
            &app.config,
        );
        assert_eq!(height_of(&app), 192, "shrink starts at the current height");
        let mut shrinking = vec![height_of(&app)];
        while let Some(deadline) = app.next_deadline_ms() {
            assert!(deadline > now);
            now = deadline;
            app.tick(now);
            shrinking.push(height_of(&app));
            assert!(shrinking.len() < 50, "shrink did not settle");
        }
        assert_eq!(now, 360);
        assert_eq!(*shrinking.last().unwrap(), 96);
        assert!(shrinking.windows(2).all(|pair| pair[1] <= pair[0]));
        assert!(shrinking.iter().any(|height| *height < 192 && *height > 96));
        assert_eq!(app.next_deadline_ms(), None);
    }

    #[test]
    fn config_list_height_change_retargets_the_layer_extent() {
        use tinshell_app::WindowApplication;
        use tinshell_window::{LayerSurfaceSpec, SurfaceDimension, WindowKind};

        let fixture = Fixture::new("height-config-retarget");
        let (mut app, _) = fixture.app("height-config-retarget");
        app.show();
        app.window.show_cursor = false;
        app.tick(0);
        let height_of = |app: &LauncherApp| {
            let bindings = app.window_bindings();
            let WindowKind::Layer(LayerSurfaceSpec {
                height: SurfaceDimension::Px(height),
                ..
            }) = &bindings[0].spec.kind
            else {
                panic!("expected layer window");
            };
            *height
        };
        app.window.apply_batch(
            ResultBatch {
                results: (0..3)
                    .map(|index| {
                        LauncherRow::new(
                            format!("row:{index}"),
                            format!("Row {index}"),
                            RowCategory::App,
                        )
                        .action(RowAction::Copy(format!("copy {index}")))
                    })
                    .collect(),
                incremental: false,
                emoji_mode: false,
            },
            &app.config,
        );
        let mut now = 0;
        while let Some(deadline) = app.next_deadline_ms() {
            now = deadline;
            app.tick(now);
        }
        assert_eq!(height_of(&app), 192);
        app.config.set("listHeight", serde_json::json!(1)).unwrap();
        app.tick(now);
        assert_eq!(
            height_of(&app),
            192,
            "config change starts from current height"
        );
        while let Some(deadline) = app.next_deadline_ms() {
            now = deadline;
            app.tick(now);
            assert!(now <= 360);
        }
        assert_eq!(now, 360);
        assert_eq!(height_of(&app), 96);
    }

    #[test]
    fn content_extent_and_generation_track_content_changes() {
        use tinshell_app::WindowApplication;
        use tinshell_window::ContentExtent;

        let fixture = Fixture::new("extent-generation");
        let (mut app, _) = fixture.app("extent-generation");
        app.show();
        app.window.focused = false;
        app.window.show_cursor = false;
        app.tick(0);
        assert_eq!(
            app.window_content_extent("launcher"),
            Some(ContentExtent::height(48))
        );
        assert_eq!(app.window_content_extent("other"), None);
        let initial_generation = app.window_content_generation("launcher");
        let row = |title: &str| {
            LauncherRow::new(title, title, RowCategory::App)
                .action(RowAction::Copy(title.to_string()))
        };
        app.window.apply_batch(
            ResultBatch {
                results: vec![row("first")],
                incremental: false,
                emoji_mode: false,
            },
            &app.config,
        );
        app.tick(0);
        let grown_generation = app.window_content_generation("launcher");
        assert!(grown_generation > initial_generation);
        let mut now = 0;
        while let Some(deadline) = app.next_deadline_ms() {
            now = deadline;
            app.tick(now);
        }
        assert_eq!(
            app.window_content_extent("launcher"),
            Some(ContentExtent::height(96))
        );
        let settled_generation = app.window_content_generation("launcher");
        app.window.apply_batch(
            ResultBatch {
                results: vec![row("renamed")],
                incremental: false,
                emoji_mode: false,
            },
            &app.config,
        );
        app.tick(now);
        assert!(app.window_content_generation("launcher") > settled_generation);
        assert_eq!(
            app.window_content_extent("launcher"),
            Some(ContentExtent::height(96)),
            "content change with the same extent keeps the extent"
        );
        app.hide();
        assert_eq!(app.window_content_extent("launcher"), None);
    }

    #[test]
    fn wheel_scroll_eases_offset_over_120ms_and_deadline() {
        let fixture = Fixture::new("scroll-anim");
        let (mut app, _) = fixture.app("scroll-anim");
        app.config.set("listHeight", serde_json::json!(1)).unwrap();
        app.show();
        app.window.show_cursor = false;
        app.tick(0);
        app.window.results = (0..6)
            .map(|index| {
                LauncherRow::new(
                    format!("row:{index}"),
                    format!("Row {index}"),
                    RowCategory::App,
                )
                .action(RowAction::Copy(format!("copy {index}")))
            })
            .collect();
        app.window.selected = 0;
        app.window.scroll_offset = 0.0;
        app.window.scroll_target = Some(0.0);
        app.window.height = 0.0;
        app.window.height_initialized = false;
        app.tick(0);
        assert!(
            app.window
                .apply_list_scroll(crate::scroll::ScrollUnit::Wheel, 1.0, &app.config)
        );
        assert_eq!(app.window.selected, 1);
        assert_eq!(app.window.scroll_offset, 0.0);
        assert_eq!(app.next_deadline_ms(), Some(16));
        let mut offsets = vec![0.0];
        let mut now = 0;
        while let Some(deadline) = app.next_deadline_ms() {
            assert!(deadline > now);
            now = deadline;
            app.tick(now);
            offsets.push(app.window.scroll_offset);
            assert!(offsets.len() < 20, "scroll animation did not settle");
        }
        assert_eq!(now, 120);
        assert!(offsets.windows(2).all(|pair| pair[1] >= pair[0]));
        assert!(offsets.iter().any(|offset| *offset > 0.0 && *offset < 1.0));
        assert_eq!(*offsets.last().unwrap(), 1.0);
        assert_eq!(app.next_deadline_ms(), None);
    }

    #[test]
    fn busy_spinner_rotates_on_frame_deadline_and_stops_dead_upright() {
        let fixture = Fixture::new("spinner-anim");
        let (mut app, _) = fixture.app("spinner-anim");
        app.show();
        app.window.show_cursor = false;
        app.tick(0);
        app.window.busy = true;
        app.tick(0);
        let before = app
            .window
            .render_png(
                tinshell_ui::RenderTarget::new(456.0, 84.0, 1.0),
                &app.config,
            )
            .unwrap();
        assert_eq!(app.next_deadline_ms(), Some(16));
        let mut angles = vec![app.window.spinner_angle()];
        let mut now = 0;
        for _ in 0..4 {
            let deadline = app.next_deadline_ms().unwrap();
            assert_eq!(deadline, now + 16);
            now = deadline;
            app.tick(now);
            angles.push(app.window.spinner_angle());
        }
        assert!(angles.windows(2).all(|pair| pair[1] > pair[0]));
        assert!(*angles.last().unwrap() > 0.0);
        let after = app
            .window
            .render_png(
                tinshell_ui::RenderTarget::new(456.0, 84.0, 1.0),
                &app.config,
            )
            .unwrap();
        assert_ne!(before, after, "rotated spinner must paint differently");

        app.window.busy = false;
        app.tick(now);
        assert_eq!(app.window.spinner_angle(), 0.0);
        assert_eq!(app.next_deadline_ms(), None);
    }

    #[test]
    fn caret_pulse_deadline_toggles_while_focused_and_visible() {
        let fixture = Fixture::new("caret-blink");
        let (mut app, _) = fixture.app("caret-blink");
        app.show();
        app.window.focused = true;
        app.window.show_cursor = true;
        app.window.reset_cursor_blink(0);
        app.tick(0);
        assert!(app.window.cursor_blink_visible());
        assert_eq!(app.next_deadline_ms(), Some(900));
        app.tick(1050);
        assert!((app.window.cursor_blink_opacity() - 0.5).abs() < 1e-6);
        assert_eq!(app.next_deadline_ms(), Some(1066));
        app.tick(1200);
        assert!(!app.window.cursor_blink_visible());
        assert_eq!(app.next_deadline_ms(), Some(1500));
        app.tick(1800);
        assert!(app.window.cursor_blink_visible());
        app.tick(10_001);
        assert!(app.window.cursor_blink_visible());
        assert_eq!(app.next_deadline_ms(), None);
    }

    #[test]
    fn reopening_after_hide_or_focus_loss_restores_caret_blink_and_paint() {
        let fixture = Fixture::new("caret-reopen");
        let (mut app, _) = fixture.app("caret-reopen");
        app.show();
        assert!(app.handle_window_event(&WindowEvent::Focus {
            window: WindowId(1),
            focused: false,
        }));
        assert!(!app.window.visible);
        assert!(!app.window.focused);
        assert!(!app.window.show_cursor);

        app.tick(1_000);
        app.window.history = vec!["firefox".into(), "1 cup to ml".into()];
        app.show();
        app.tick(1_000);
        assert!(app.window.focused);
        assert!(app.window.show_cursor);
        assert!(app.window.cursor_blink_visible());
        assert_eq!(app.next_deadline_ms(), Some(1_900));
        let target = tinshell_ui::RenderTarget::new(456.0, 96.0, 1.0);
        let caret_on = app.window.render_png(target, &app.config).unwrap();
        app.tick(2_200);
        assert!(!app.window.cursor_blink_visible());
        assert_eq!(app.next_deadline_ms(), Some(2_500));
        let caret_off = app.window.render_png(target, &app.config).unwrap();
        assert_ne!(
            caret_on, caret_off,
            "reopened empty-query recent list paints a blinking caret"
        );

        app.key(Key::Character('a'), Modifiers::default());
        app.tick(2_200);
        assert!(app.window.cursor_blink_visible());
        assert!(
            app.next_deadline_ms()
                .is_some_and(|deadline| deadline <= 3_100)
        );

        app.hide();
        app.show();
        app.tick(2_200);
        assert!(app.window.cursor_blink_visible());
        assert_eq!(app.next_deadline_ms(), Some(3_100));
    }

    #[test]
    fn service_hooks_debounce_and_settle_async_query() {
        let python = std::process::Command::new("python3")
            .arg("--version")
            .output()
            .is_ok();
        if !python {
            return;
        }
        let fixture = Fixture::new("async");
        let (mut app, _) = fixture.app("async");
        app.set_query("!py 2+2");
        assert_eq!(app.next_deadline_ms(), Some(0));
        assert!(!app.poll_async(1000));
        assert_eq!(app.next_deadline_ms(), Some(1175));
        assert!(!app.poll_async(1174));

        let (mut app, _) = fixture.app("async-service");
        app.set_query("!py 2+2");
        let mut service = app.service().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while std::time::Instant::now() < deadline {
            let _ = service.poll(None).unwrap();
            if service
                .state
                .window
                .results
                .iter()
                .any(|row| row.title == "4")
            {
                break;
            }
        }
        assert!(
            service
                .state
                .window
                .results
                .iter()
                .any(|row| row.title == "4")
        );
        assert!(service.state.window.combiner.pending_work().is_none());
    }

    #[test]
    fn slow_preview_api_runs_off_loop_and_loop_stays_responsive() {
        let fixture = Fixture::new("async-off-loop");
        let started = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::new(AtomicBool::new(false));
        let runner = Arc::new(SlowAsyncRunner::new(
            Arc::clone(&started),
            Arc::clone(&cancelled),
            300,
            "Stub preview",
        ));
        let (app, _) = fixture.app("async-off-loop");
        let mut service = app.with_async_runner(runner).service().unwrap();
        service.state.set_query("!wiki hyprland");
        poll_until_started(&mut service, &started);
        assert!(service.state.window.busy);
        let call = Instant::now();
        let _ = service.poll(Some(Duration::from_millis(10))).unwrap();
        assert!(
            call.elapsed() < Duration::from_millis(200),
            "event loop blocked for {:?} while the preview was in flight",
            call.elapsed()
        );
        let png = service
            .state
            .render_png(tinshell_ui::RenderTarget::new(456.0, 276.0, 1.0))
            .unwrap();
        assert!(!png.is_empty());
        service.state.key(Key::Left, Modifiers::default());
        assert!(
            !service
                .state
                .window
                .results
                .iter()
                .any(|row| row.title == "Stub preview")
        );

        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            let _ = service.poll(Some(Duration::from_millis(10))).unwrap();
            if service
                .state
                .window
                .results
                .iter()
                .any(|row| row.title == "Stub preview")
            {
                break;
            }
        }
        assert!(
            service
                .state
                .window
                .results
                .iter()
                .any(|row| row.title == "Stub preview")
        );
        assert!(!service.state.window.busy);
        assert!(!cancelled.load(Ordering::SeqCst));
    }

    #[test]
    fn stale_background_preview_is_cancelled_and_never_merges() {
        let fixture = Fixture::new("async-stale");
        let started = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::new(AtomicBool::new(false));
        let runner = Arc::new(SlowAsyncRunner::new(
            Arc::clone(&started),
            Arc::clone(&cancelled),
            300,
            "Stale preview",
        ));
        let (app, _) = fixture.app("async-stale");
        let mut service = app.with_async_runner(runner).service().unwrap();
        service.state.set_query("!wiki hyprland");
        poll_until_started(&mut service, &started);
        service.state.set_query("plain text");
        assert!(!service.state.window.busy);
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline && !cancelled.load(Ordering::SeqCst) {
            let _ = service.poll(Some(Duration::from_millis(5))).unwrap();
        }
        assert!(
            cancelled.load(Ordering::SeqCst),
            "stale worker was not cancelled"
        );
        for _ in 0..5 {
            let _ = service.poll(Some(Duration::from_millis(10))).unwrap();
        }
        assert!(
            !service
                .state
                .window
                .results
                .iter()
                .any(|row| row.title == "Stale preview")
        );
        assert_eq!(service.state.window.input.text(), "plain text");
        assert!(!service.state.window.busy);
    }

    #[test]
    fn failed_background_task_clears_busy_without_hanging_the_loop() {
        let fixture = Fixture::new("async-failure");
        let started = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut runner = SlowAsyncRunner::new(
            Arc::clone(&started),
            Arc::clone(&cancelled),
            20,
            "Failed preview",
        );
        runner.fail = true;
        let (app, _) = fixture.app("async-failure");
        let mut service = app.with_async_runner(Arc::new(runner)).service().unwrap();
        service.state.set_query("!wiki hyprland");
        poll_until_started(&mut service, &started);
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && service.state.window.busy {
            let _ = service.poll(Some(Duration::from_millis(10))).unwrap();
        }
        assert!(!service.state.window.busy);
        assert!(
            !service
                .state
                .window
                .results
                .iter()
                .any(|row| row.title == "Failed preview")
        );
        service.state.set_query("hello");
        assert_eq!(service.state.window.input.text(), "hello");
    }

    #[test]
    fn debug_query_background_worker_merges_before_snapshot() {
        let fixture = Fixture::new("async-debug");
        let started = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::new(AtomicBool::new(false));
        let runner = Arc::new(SlowAsyncRunner::new(
            Arc::clone(&started),
            Arc::clone(&cancelled),
            20,
            "Debug preview",
        ));
        let (app, _) = fixture.app("async-debug");
        let mut app = app.with_async_runner(runner);
        assert!(app.begin_debug_query("!wiki hyprland").unwrap().is_none());
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut now = 0u64;
        while Instant::now() < deadline {
            now = now.saturating_add(20);
            let _ = app.poll_async(now);
            if app
                .window
                .results
                .iter()
                .any(|row| row.title == "Debug preview")
            {
                break;
            }
        }
        assert!(
            app.window
                .results
                .iter()
                .any(|row| row.title == "Debug preview")
        );
        assert!(!app.window.busy);
        let snapshot = app.begin_debug_query("1 cup to ml").unwrap().unwrap();
        assert!(snapshot.contains("1 cup = 250 mL"));
    }

    #[test]
    fn entry_pointer_clicks_place_caret_and_drag_selects() {
        let fixture = Fixture::new("entry-click");
        let (mut app, _) = fixture.app("entry-click");
        app.show();
        app.handle_window_event(&WindowEvent::Configure {
            window: WindowId(1),
            width: 620,
            height: 420,
        });
        let pointer = |kind: PointerKind, x: f64, y: f64| WindowEvent::Pointer {
            window: WindowId(1),
            kind,
            source: InputSource::Pointer,
            x,
            y,
            modifiers: Default::default(),
            serial: None,
        };
        app.window.input.set_text("hello world");
        let layout = app.window.layout(620.0, 420.0, &app.config);
        let y = layout.entry_text.y + layout.entry_text.height / 2.0;
        for target in [0usize, 5, app.window.input.char_count()] {
            app.window.input.set_cursor(target);
            let caret = crate::v1_render::entry_caret_x(&app.window, &layout, target);
            let x = if target == 0 || caret + 0.5 < layout.entry_text.right() {
                caret + 0.5
            } else {
                caret - 0.5
            };
            app.handle_window_event(&pointer(PointerKind::Press(0x110), x, y));
            app.handle_window_event(&pointer(PointerKind::Release(0x110), x, y));
            assert_eq!(app.window.input.cursor(), target);
            assert!(app.window.input.selection().is_none());
            assert!(!app.window.text_dragging);
        }
        app.window.input.set_cursor(0);
        let start = crate::v1_render::entry_caret_x(&app.window, &layout, 1) + 0.5;
        let end = crate::v1_render::entry_caret_x(&app.window, &layout, 6) + 0.5;
        app.handle_window_event(&pointer(PointerKind::Press(0x110), start, y));
        app.handle_window_event(&pointer(PointerKind::Motion, end, y));
        assert_eq!(app.window.input.selection(), Some((1, 6)));
        app.handle_window_event(&pointer(PointerKind::Release(0x110), end, y));
        assert!(!app.window.text_dragging);
        let long = "a very long launcher query that scrolls horizontally past the entry viewport";
        app.window.input.set_text(long);
        let layout = app.window.layout(620.0, 420.0, &app.config);
        let inner = layout.entry_text;
        app.handle_window_event(&pointer(PointerKind::Press(0x110), inner.right() - 0.5, y));
        app.handle_window_event(&pointer(
            PointerKind::Release(0x110),
            inner.right() - 0.5,
            y,
        ));
        assert_eq!(app.window.input.cursor(), app.window.input.char_count());
    }

    #[test]
    fn pointer_cursor_marks_launcher_entry_as_text_and_other_points_default() {
        use tinshell_app::WindowApplication;
        let fixture = Fixture::new("entry-cursor");
        let (mut app, _) = fixture.app("entry-cursor");
        app.show();
        app.handle_window_event(&WindowEvent::Configure {
            window: WindowId(1),
            width: 620,
            height: 420,
        });
        let layout = app.window.layout(620.0, 420.0, &app.config);
        let entry = layout.entry_row;
        assert_eq!(
            app.pointer_cursor(
                "launcher",
                entry.x + entry.width / 2.0,
                entry.y + entry.height / 2.0
            ),
            tinshell_ui::CursorRole::Text
        );
        assert_eq!(
            app.pointer_cursor("launcher", entry.x + 2.0, 2.0),
            tinshell_ui::CursorRole::Default
        );
        assert_eq!(
            app.pointer_cursor("other", entry.x + entry.width / 2.0, entry.y + 10.0),
            tinshell_ui::CursorRole::Default
        );
    }
}
