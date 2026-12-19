//! Clipboard app state, capture gate and mount entry.

use std::cell::Cell;
use std::rc::Rc;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use cairo::ImageSurface;
use tinshell_app::{
    AppEnv, AppError, CommandRegistry, ConfigApp, KeyModifiers, PointerKind, Service, ServiceHooks,
    WindowApplication, WindowBinding, WindowEvent, register_config_commands,
};
use tinshell_config::ConfigStore;
use tinshell_ui::{Key, Modifiers};
use tinshell_window::{
    Anchors, KeyboardInteractivity, Layer, LayerNamespace, LayerSurfaceSpec, SurfaceDimension,
    WindowSpec,
};

use crate::capture::{
    CaptureBackend, CaptureClock, CaptureMachine, CaptureOutcome, CaptureSettings, LiveCapture,
};
use crate::commands;
use crate::config;
use crate::gif::GifPlayers;
use crate::picker::{
    ClipboardWriter, LiveClipboardWriter, PickerLayout, PickerRenderState, PickerState, RowControl,
    compute_layout, hit_test, render_picker_surface,
};
use crate::preview::PreviewHost;
use crate::store::ClipboardStore;
use crate::style::ClipboardStyle;
use crate::thumbs::ThumbnailStore;
use crate::time::local_offset_seconds;

/// Poll interval for capture watcher lines and thumbnail backfill.
const SERVICE_POLL_MS: u64 = 100;
const BTN_LEFT: u32 = 0x110;

/// One clipboard instance: config, store, capture loop and picker state.
pub struct ClipboardApp {
    pub env: AppEnv,
    pub config: ConfigStore,
    pub store: ClipboardStore,
    pub thumbs: ThumbnailStore,
    pub gifs: GifPlayers,
    pub picker: PickerState,
    pub capture: CaptureMachine,
    pub live_capture: Option<LiveCapture>,
    pub capture_enabled: bool,
    pub monitor_width: f64,
    pub monitor_height: f64,
}

impl ClipboardApp {
    pub fn mount(env: AppEnv, args: &[String]) -> Result<Self, AppError> {
        if !args.is_empty() {
            return Err(AppError::Config(format!(
                "clipboard accepts no startup arguments: {}",
                args.join(" ")
            )));
        }
        let config = config::open(&env.paths);
        let capture_enabled = config
            .get("capture")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true);
        let store = ClipboardStore::new(&env.paths.clipboard_dir);
        let thumbs = ThumbnailStore::new(store.clone());
        Ok(Self {
            store,
            config,
            gifs: GifPlayers::new(),
            picker: PickerState::new(),
            capture: CaptureMachine::new(),
            live_capture: None,
            thumbs,
            env,
            capture_enabled,
            monitor_width: 1280.0,
            monitor_height: 800.0,
        })
    }

    pub fn register_commands(&mut self) -> CommandRegistry<Self> {
        let mut registry = CommandRegistry::new("clipboard");
        commands::register(&mut registry);
        register_config_commands(&mut registry, false);
        registry
    }

    /// Live config values read by capture at the moment of each probe.
    pub fn capture_settings(&self) -> CaptureSettings {
        let style = ClipboardStyle::from_config(&self.config);
        CaptureSettings {
            persist_images: style.persist_images,
            max_entries: style.max_entries,
        }
    }

    /// Rebuild picker rows from the store and drop textures for removed ids.
    pub fn refresh_picker(&mut self, preferred: Option<isize>) {
        let store = self.store.clone();
        self.picker.refresh_rows(&store, preferred);
        let live_ids: Vec<String> = self.store.all().into_iter().map(|entry| entry.id).collect();
        self.thumbs.prune_textures(&live_ids);
        self.refresh_gifs(crate::time::now_ms());
    }

    /// Create players for GIF entries, run only the selected row and advance
    /// any frame whose delay elapsed.
    pub fn refresh_gifs(&mut self, now_ms: i64) -> bool {
        let entries = self.store.all();
        let live_ids: Vec<String> = entries.iter().map(|entry| entry.id.clone()).collect();
        self.gifs.prune(&live_ids);
        if !self.picker.visible {
            self.gifs.stop_all();
            return false;
        }
        for entry in &entries {
            if entry.mime == crate::store::EntryMime::Image
                && entry.image_ext == Some(crate::store::ImageExt::Gif)
                && let Some(image_path) = entry.image_path.as_deref()
            {
                let path = self.store.dir().join(image_path);
                let _ = self.gifs.ensure(&entry.id, &path);
            }
        }
        let selected = self.picker.selected_entry().map(|entry| entry.id.clone());
        self.gifs.sync_selection(selected.as_deref(), now_ms);
        self.gifs.advance(now_ms)
    }

    /// Current GIF players for `clipboard debug`.
    pub fn gif_debug(&self) -> serde_json::Value {
        self.gifs.debug_json()
    }

    /// Run one capture probe through an injected backend. Tests use stubs; the
    /// live watcher calls the same machine through [`LiveCapture`].
    pub fn probe_capture(
        &mut self,
        backend: &mut dyn CaptureBackend,
        clock: CaptureClock,
        id: &str,
    ) -> CaptureOutcome {
        let settings = self.capture_settings();
        self.capture
            .handle_watch(backend, &self.store, settings, clock, id)
    }

    /// Start the live capture backend when `capture` was enabled at mount.
    /// Returns the orphan image count removed by the start-time sweep.
    pub fn start_capture(&mut self, clock: CaptureClock) -> usize {
        if !self.capture_enabled {
            return 0;
        }
        let capture = self.live_capture.get_or_insert_with(LiveCapture::new);
        capture.start(&self.store, clock)
    }

    /// Drain live watcher lines and respawn a dead watcher. Hosts call this
    /// from their event loop tick.
    pub fn poll_capture(&mut self, clock: CaptureClock) {
        let settings = self.capture_settings();
        let changed = self
            .live_capture
            .as_mut()
            .is_some_and(|capture| capture.poll(&self.store, settings, clock));
        if changed && self.picker.visible {
            self.refresh_picker(None);
        }
    }

    /// Build at most one missing thumbnail for image rows.
    pub fn backfill_step(&mut self) -> Option<String> {
        let entries = self.store.all();
        self.thumbs.backfill_step(&entries)
    }

    /// Supply the logical monitor size used by picker layout hit testing.
    pub fn set_monitor_size(&mut self, width: f64, height: f64) {
        if width.is_finite() && width > 0.0 {
            self.monitor_width = width;
        }
        if height.is_finite() && height > 0.0 {
            self.monitor_height = height;
        }
    }

    /// True while capture polling or a missing thumbnail keeps the loop busy.
    pub fn poll_pending(&self) -> bool {
        self.capture_enabled
            || self
                .live_capture
                .as_ref()
                .is_some_and(|capture| capture.machine.is_running())
            || !self.thumbs.missing_thumbs(&self.store.all()).is_empty()
    }

    /// Attach capture polling and thumbnail backfill to a service loop.
    pub fn attach_service_hooks(service: &mut Service<Self>) {
        service.set_hooks(Self::service_hooks());
    }

    /// Build service hooks that start capture once, poll the watcher and fill
    /// one missing thumbnail per loop wake.
    pub fn service_hooks() -> ServiceHooks<Self> {
        let next_poll_ms = Rc::new(Cell::new(0u64));
        let last_tick_ms = Rc::new(Cell::new(0u64));
        let deadline_state = Rc::clone(&next_poll_ms);
        let tick_state = Rc::clone(&last_tick_ms);
        ServiceHooks::new()
            .with_poll(|app: &mut ClipboardApp| {
                let clock = CaptureClock::now();
                if app.capture_enabled && app.live_capture.is_none() {
                    let _ = app.start_capture(clock);
                }
                app.poll_capture(clock);
                let _ = app.backfill_step();
                app.refresh_gifs(crate::time::now_ms());
            })
            .with_deadline(move |app| {
                let mut due = app.poll_pending().then(|| deadline_state.get());
                if let Some(gif_due) = app.gifs.next_due_ms() {
                    let now_wall = crate::time::now_ms();
                    let remaining = gif_due.saturating_sub(now_wall).max(0) as u64;
                    let gif_deadline = tick_state.get().saturating_add(remaining);
                    due = Some(due.map_or(gif_deadline, |current| current.min(gif_deadline)));
                }
                due
            })
            .with_tick(move |_, now_ms| {
                next_poll_ms.set(now_ms.saturating_add(SERVICE_POLL_MS));
                last_tick_ms.set(now_ms);
            })
    }

    /// Picker geometry for the current state and monitor size.
    pub fn picker_layout(&self, now_ms: i64) -> PickerLayout {
        let style = ClipboardStyle::from_config(&self.config);
        let entries = self.store.all();
        let state = PickerRenderState {
            style: &style,
            entries: &entries,
            pinned: &self.picker.pinned,
            query: self.picker.query(),
            search_focused: self.picker.search_focused,
            selected: self.picker.selected,
            hovered_row: self.picker.hovered_row,
            hovered_control: self.picker.hovered_control,
            focused_control: self.picker.focused_control,
            scroll_offset: self.picker.scroll.offset,
            monitor_width: self.monitor_width,
            monitor_height: self.monitor_height,
            now_ms,
            tz_offset_seconds: local_offset_seconds(now_ms.div_euclid(1000)),
            thumbs: None,
            gifs: None,
        };
        compute_layout(&state)
    }

    /// Render the current picker frame to an ARGB32 surface.
    pub fn render_picker_frame(&mut self, scale: f64) -> Result<ImageSurface, String> {
        self.render_picker_frame_at(scale, crate::time::now_ms())
    }

    /// Render the picker frame at an explicit animation clock.
    pub fn render_picker_frame_at(
        &mut self,
        scale: f64,
        now: i64,
    ) -> Result<ImageSurface, String> {
        self.refresh_gifs(now);
        let style = ClipboardStyle::from_config(&self.config);
        let entries = self.store.all();
        let pinned = self.picker.pinned.clone();
        let mut state = PickerRenderState {
            style: &style,
            entries: &entries,
            pinned: &pinned,
            query: self.picker.query(),
            search_focused: self.picker.search_focused,
            selected: self.picker.selected,
            hovered_row: self.picker.hovered_row,
            hovered_control: self.picker.hovered_control,
            focused_control: self.picker.focused_control,
            scroll_offset: self.picker.scroll.offset,
            monitor_width: self.monitor_width,
            monitor_height: self.monitor_height,
            now_ms: now,
            tz_offset_seconds: local_offset_seconds(now.div_euclid(1000)),
            thumbs: Some(&mut self.thumbs),
            gifs: Some(&self.gifs),
        };
        render_picker_surface(&mut state, scale).map_err(|error| error.to_string())
    }

    /// Route pointer, key, close and focus events to the visible picker.
    pub fn handle_window_event(
        &mut self,
        event: &WindowEvent,
        writer: &mut dyn ClipboardWriter,
        preview: &mut dyn PreviewHost,
        now_ms: i64,
    ) -> bool {
        match event {
            WindowEvent::Configure { .. } => false,
            WindowEvent::Close(_) if self.picker.visible => {
                self.picker.hide();
                self.refresh_gifs(now_ms);
                true
            }
            WindowEvent::Focus { focused: false, .. } if self.picker.visible => {
                self.picker.hide();
                self.refresh_gifs(now_ms);
                true
            }
            WindowEvent::Focus { .. } => false,
            WindowEvent::Pointer { kind, x, y, .. } => {
                let changed =
                    self.handle_picker_pointer(*kind, *x, *y, writer, preview, now_ms);
                self.refresh_gifs(now_ms);
                changed
            }
            WindowEvent::Key {
                keysym,
                utf8,
                pressed: true,
                modifiers,
                ..
            } => {
                if !self.picker.visible {
                    return false;
                }
                let Some(key) = key_from_event(*keysym, utf8.as_deref()) else {
                    return false;
                };
                let modifiers = modifiers_from_event(*modifiers);
                let store = self.store.clone();
                let _ = self.picker.handle_key(&key, &modifiers, &store, writer);
                self.prune_picker_textures();
                self.refresh_gifs(now_ms);
                true
            }
            _ => false,
        }
    }

    fn handle_picker_pointer(
        &mut self,
        kind: PointerKind,
        x: f64,
        y: f64,
        writer: &mut dyn ClipboardWriter,
        preview: &mut dyn PreviewHost,
        now_ms: i64,
    ) -> bool {
        if !self.picker.visible {
            return false;
        }
        let layout = self.picker_layout(now_ms);
        match kind {
            PointerKind::Motion | PointerKind::Enter => {
                let hit = hit_test(&layout, x, y);
                self.picker.set_hovered_row(hit.and_then(|value| value.row));
                self.picker.set_hovered_control(hit.and_then(|value| {
                    value
                        .control
                        .zip(value.row)
                        .map(|(control, row)| (row, control))
                }));
                hit.is_some()
            }
            PointerKind::Leave => {
                self.picker.set_hovered_row(None);
                self.picker.set_hovered_control(None);
                true
            }
            PointerKind::Press(button) => {
                let Some(hit) = hit_test(&layout, x, y) else {
                    return false;
                };
                let Some(row) = hit.row else {
                    return false;
                };
                match hit.control {
                    Some(RowControl::Delete) => {
                        let changed = self.picker.delete_row(&self.store, row);
                        self.prune_picker_textures();
                        changed
                    }
                    Some(RowControl::Preview) => {
                        let store = self.store.clone();
                        self.picker.preview_row(&store, row, preview).is_some()
                    }
                    None => {
                        if button != BTN_LEFT {
                            return false;
                        }
                        let store = self.store.clone();
                        self.picker.row_press(&store, writer, row, 1);
                        true
                    }
                }
            }
            PointerKind::Release(_) => false,
            PointerKind::Axis { dy, .. } => self.picker.scroll_by(dy),
        }
    }

    fn prune_picker_textures(&mut self) {
        let live_ids: Vec<String> = self.store.all().into_iter().map(|entry| entry.id).collect();
        self.thumbs.prune_textures(&live_ids);
    }
}

static PREVIEW_REQUEST_ID: AtomicU64 = AtomicU64::new(1);

/// Preview requests sent to this instance's command socket.
struct HostPreview {
    socket: PathBuf,
    hide_requested: bool,
}

impl HostPreview {
    fn new(socket: PathBuf) -> Self {
        Self {
            socket,
            hide_requested: false,
        }
    }
}

impl PreviewHost for HostPreview {
    fn dispatch(&mut self, tokens: &[String]) -> String {
        let socket = self.socket.clone();
        let argv = tokens.to_vec();
        let id = PREVIEW_REQUEST_ID.fetch_add(1, Ordering::SeqCst);
        std::thread::spawn(move || {
            let result = tinshell_ipc::send_call(&socket, id, tinshell_ipc::Call::Invoke { argv });
            if let Err(error) = result {
                eprintln!("tinshell-clipboard: preview request failed: {error}");
            }
        });
        "ok".to_string()
    }

    fn log(&mut self, message: &str) {
        eprintln!("{message}");
    }

    fn hide(&mut self) {
        self.hide_requested = true;
    }
}

impl WindowApplication for ClipboardApp {
    fn window_bindings(&self) -> Vec<WindowBinding> {
        if !self.picker.visible {
            return Vec::new();
        }
        let layout = self.picker_layout(crate::time::now_ms());
        let width = layout.card.width.round().max(1.0) as u32;
        let height = layout.card.height.round().max(1.0) as u32;
        let spec = WindowSpec::layer(
            LayerSurfaceSpec::new(
                self.env
                    .identity
                    .layer_namespace(LayerNamespace::ClipboardPicker),
                Layer::Overlay,
            )
            .anchors(Anchors::NONE)
            .keyboard(KeyboardInteractivity::Exclusive)
            .size(SurfaceDimension::Px(width), SurfaceDimension::Px(height)),
        );
        vec![WindowBinding::new("picker", spec)]
    }

    fn window_event(&mut self, key: &str, event: &WindowEvent) {
        if key != "picker" {
            return;
        }
        let mut writer = LiveClipboardWriter;
        let mut preview = HostPreview::new(self.env.socket_path());
        let now = crate::time::now_ms();
        let _ = self.handle_window_event(event, &mut writer, &mut preview, now);
        if preview.hide_requested {
            self.picker.hide();
        }
    }

    fn render_window(
        &mut self,
        key: &str,
        _width: u32,
        _height: u32,
        scale: f64,
    ) -> Result<ImageSurface, String> {
        if key != "picker" {
            return Err(format!("unknown clipboard window '{key}'"));
        }
        self.render_picker_frame(scale)
    }
}

impl ConfigApp for ClipboardApp {
    fn config_store(&self) -> &ConfigStore {
        &self.config
    }

    fn config_store_mut(&mut self) -> &mut ConfigStore {
        &mut self.config
    }
}

fn key_from_event(keysym: Option<u32>, utf8: Option<&str>) -> Option<Key> {
    if matches!(keysym, Some(0xfe20)) {
        return Some(Key::Tab);
    }
    if let Some(ch) = utf8.and_then(|text| text.chars().next())
        && !ch.is_control()
    {
        return Some(Key::Character(ch));
    }
    keysym.and_then(Key::from_keysym)
}

fn modifiers_from_event(modifiers: KeyModifiers) -> Modifiers {
    Modifiers {
        shift: modifiers.shift,
        ctrl: modifiers.ctrl,
        alt: modifiers.alt,
        super_key: modifiers.super_key,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::CaptureBackend;
    use crate::store::{ClipboardEntry, ImageExt};
    use tinshell_paths::{MapEnv, Paths};

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-clipboard-app-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn app_at(dir: &std::path::Path) -> ClipboardApp {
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
        ClipboardApp::mount(
            tinshell_app::AppEnv {
                identity: tinshell_app::AppIdentity::development("clipboard", "clipboard"),
                paths,
            },
            &[],
        )
        .unwrap()
    }

    struct Stub {
        text: Option<String>,
    }

    fn fixture_png(width: i32, height: i32) -> Vec<u8> {
        let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, width, height).unwrap();
        {
            let cr = cairo::Context::new(&surface).unwrap();
            let canvas = tinshell_draw::Canvas::new(&cr);
            canvas.fill_rect(
                tinshell_draw::Rect::new(0.0, 0.0, f64::from(width), f64::from(height)),
                tinshell_draw::Paint::from_rgb8(20, 120, 200, 1.0),
            );
        }
        let mut bytes = Vec::new();
        surface.write_to_png(&mut bytes).unwrap();
        bytes
    }

    #[derive(Default)]
    struct StubWriter {
        texts: Vec<String>,
        images: Vec<(ImageExt, Vec<u8>)>,
    }

    impl ClipboardWriter for StubWriter {
        fn copy_text(&mut self, text: &str) {
            self.texts.push(text.to_string());
        }

        fn copy_image(&mut self, bytes: &[u8], ext: ImageExt) {
            self.images.push((ext, bytes.to_vec()));
        }
    }

    #[derive(Default)]
    struct StubPreviewHost {
        sent: Vec<Vec<String>>,
        hides: usize,
    }

    impl PreviewHost for StubPreviewHost {
        fn dispatch(&mut self, tokens: &[String]) -> String {
            self.sent.push(tokens.to_vec());
            "ok".to_string()
        }

        fn log(&mut self, _message: &str) {}

        fn hide(&mut self) {
            self.hides += 1;
        }
    }

    impl CaptureBackend for Stub {
        fn list_types(&mut self) -> Vec<String> {
            vec!["text/plain".to_string()]
        }

        fn read_text(&mut self) -> Option<String> {
            self.text.clone()
        }

        fn read_image(&mut self, _kind: ImageExt) -> Option<Vec<u8>> {
            None
        }

        fn claim_text(&mut self, _text: &str) {}

        fn claim_image(&mut self, _bytes: &[u8], _kind: ImageExt) {}
    }

    #[test]
    fn mount_rejects_startup_arguments_and_reads_capture_gate() {
        let dir = scratch("mount");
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
        let app_env = tinshell_app::AppEnv {
            identity: tinshell_app::AppIdentity::development("clipboard", "clipboard"),
            paths,
        };
        assert!(ClipboardApp::mount(app_env.clone(), &["extra".into()]).is_err());
        let app = ClipboardApp::mount(app_env, &[]).unwrap();
        assert!(app.capture_enabled);
        assert!(app.capture_settings().persist_images);
        assert_eq!(app.capture_settings().max_entries, 100);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn probe_capture_updates_store_and_capture_state() {
        let dir = scratch("probe");
        let mut app = app_at(&dir);
        let clock = CaptureClock {
            monotonic_us: 1_000_000,
            epoch_ms: 5000,
        };
        app.capture.start(&app.store, clock);
        let mut stub = Stub {
            text: Some("fixture".to_string()),
        };
        let outcome = app.probe_capture(&mut stub, clock, "id1");
        assert!(matches!(outcome, CaptureOutcome::Captured { .. }));
        assert_eq!(app.store.all()[0].text.as_deref(), Some("fixture"));
        assert!(app.capture.last_event().is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn backfill_step_builds_one_thumbnail_and_refresh_prunes() {
        let dir = scratch("backfill");
        let mut app = app_at(&dir);
        let bytes = fixture_png(120, 60);
        assert!(app.store.save_image("img1", &bytes, ImageExt::Png));
        assert!(
            app.store
                .append(
                    ClipboardEntry::image("img1", 1, ImageExt::Png, Some("h".into())),
                    10
                )
                .ok
        );
        assert_eq!(app.backfill_step(), Some("img1".to_string()));
        assert!(app.thumbs.has_thumb("img1"));
        assert!(app.backfill_step().is_none());
        app.refresh_picker(None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn service_hooks_backfill_missing_thumbnail_without_starting_capture() {
        let dir = scratch("hooks");
        let mut app = app_at(&dir);
        app.capture_enabled = false;
        let bytes = fixture_png(80, 40);
        assert!(app.store.save_image("img1", &bytes, ImageExt::Png));
        assert!(
            app.store
                .append(ClipboardEntry::image("img1", 1, ImageExt::Png, None), 10)
                .ok
        );
        let registry = app.register_commands();
        let mut service = Service::new(app, registry).unwrap();
        ClipboardApp::attach_service_hooks(&mut service);
        assert!(service.state.poll_pending());
        let _ = service.poll(Some(std::time::Duration::ZERO)).unwrap();
        assert!(service.state.thumbs.has_thumb("img1"));
        assert!(service.state.live_capture.is_none());
        assert!(!service.state.poll_pending());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn iso_left_tab_moves_picker_selection_back() {
        let dir = scratch("iso-left-tab");
        let mut app = app_at(&dir);
        assert!(
            app.store
                .append(ClipboardEntry::text("t1", 1, "alpha"), 10)
                .ok
        );
        assert!(
            app.store
                .append(ClipboardEntry::text("t2", 2, "beta"), 10)
                .ok
        );
        app.picker.show(&app.store);
        assert_eq!(app.picker.selected, Some(0));
        let mut writer = StubWriter::default();
        let mut preview = StubPreviewHost::default();
        let event = WindowEvent::Key {
            window: tinshell_app::WindowId(1),
            keycode: 0,
            keysym: Some(0xfe20),
            utf8: None,
            pressed: true,
            modifiers: KeyModifiers {
                shift: true,
                ..KeyModifiers::default()
            },
        };
        assert!(app.handle_window_event(&event, &mut writer, &mut preview, 1_000));
        assert_eq!(app.picker.selected, Some(1));
        assert!(app.picker.query().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn live_capture_refreshes_open_picker_rows() {
        let dir = scratch("live-refresh");
        let mut app = app_at(&dir);
        assert!(
            app.store
                .append(ClipboardEntry::text("old", 1, "old text"), 10)
                .ok
        );
        app.picker.show(&app.store);
        assert_eq!(app.picker.rows.len(), 1);
        let mut live = LiveCapture::new();
        let clock = CaptureClock {
            monotonic_us: 1_000_000,
            epoch_ms: 2_000,
        };
        live.machine.start(&app.store, clock);
        live.backend = Box::new(Stub {
            text: Some("fresh text".to_string()),
        });
        live.watcher = Some(crate::capture::WatchProcess::with_lines(vec![
            "changed".to_string(),
        ]));
        app.live_capture = Some(live);
        app.poll_capture(clock);
        assert_eq!(app.store.all().len(), 2);
        assert_eq!(app.picker.rows.len(), 2);
        assert_eq!(app.picker.rows[0].text.as_deref(), Some("fresh text"));
        assert_eq!(app.picker.selected, Some(0));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn window_events_route_picker_keys_pointer_and_controls() {
        let dir = scratch("picker-events");
        let mut app = app_at(&dir);
        let bytes = fixture_png(120, 60);
        assert!(app.store.save_image("img1", &bytes, ImageExt::Png));
        assert!(
            app.store
                .append(ClipboardEntry::image("img1", 1, ImageExt::Png, None), 10)
                .ok
        );
        assert!(
            app.store
                .append(ClipboardEntry::text("t1", 2, "alpha"), 10)
                .ok
        );
        assert!(
            app.store
                .append(ClipboardEntry::text("t2", 3, "beta"), 10)
                .ok
        );
        app.set_monitor_size(1280.0, 800.0);
        app.refresh_picker(None);
        app.picker.show(&app.store);
        let now = 1_000_000;
        let mut writer = StubWriter::default();
        let mut preview = StubPreviewHost::default();
        let window = tinshell_app::WindowId(1);

        let key = |keysym, pressed| WindowEvent::Key {
            window,
            keycode: 0,
            keysym: Some(keysym),
            utf8: None,
            pressed,
            modifiers: KeyModifiers::default(),
        };
        assert!(app.handle_window_event(&key(0xff54, true), &mut writer, &mut preview, now));
        assert_eq!(app.picker.selected, Some(1));
        assert!(app.handle_window_event(&key(0xff52, true), &mut writer, &mut preview, now));
        assert_eq!(app.picker.selected, Some(0));

        let layout = app.picker_layout(now);
        let row = layout.rows[0].clone();
        let motion = WindowEvent::Pointer {
            window,
            kind: PointerKind::Motion,
            source: tinshell_app::InputSource::Pointer,
            x: row.rect.x + 300.0,
            y: row.rect.y + row.rect.height / 2.0,
        };
        assert!(app.handle_window_event(&motion, &mut writer, &mut preview, now));
        assert_eq!(app.picker.hovered_row, Some(0));
        assert!(app.handle_window_event(
            &WindowEvent::Pointer {
                window,
                kind: PointerKind::Press(BTN_LEFT),
                source: tinshell_app::InputSource::Pointer,
                x: row.rect.x + 300.0,
                y: row.rect.y + row.rect.height / 2.0,
            },
            &mut writer,
            &mut preview,
            now
        ));
        assert_eq!(writer.texts, vec!["beta".to_string()]);
        assert!(!app.picker.visible);

        app.picker.show(&app.store);
        let layout = app.picker_layout(now);
        let delete = layout.rows[0].delete_rect;
        assert!(app.handle_window_event(
            &WindowEvent::Pointer {
                window,
                kind: PointerKind::Press(BTN_LEFT),
                source: tinshell_app::InputSource::Pointer,
                x: delete.x + delete.width / 2.0,
                y: delete.y + delete.height / 2.0,
            },
            &mut writer,
            &mut preview,
            now
        ));
        assert_eq!(app.store.all().len(), 2);
        assert!(app.picker.visible);

        let image_row = app
            .picker_layout(now)
            .rows
            .into_iter()
            .find(|row| row.preview_rect.is_some())
            .unwrap();
        let preview_rect = image_row.preview_rect.unwrap();
        assert!(app.handle_window_event(
            &WindowEvent::Pointer {
                window,
                kind: PointerKind::Press(BTN_LEFT),
                source: tinshell_app::InputSource::Pointer,
                x: preview_rect.x + preview_rect.width / 2.0,
                y: preview_rect.y + preview_rect.height / 2.0,
            },
            &mut writer,
            &mut preview,
            now
        ));
        assert_eq!(preview.sent.len(), 1);
        assert_eq!(preview.sent[0][0], "media");
        assert_eq!(preview.hides, 1);
        assert!(!app.picker.visible);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn selected_gif_animates_through_the_production_picker_render_path() {
        let dir = scratch("gif-picker");
        let mut app = app_at(&dir);
        assert!(app.store.save_image(
            "gif1",
            crate::gif::FIXTURE_GIF,
            ImageExt::Gif
        ));
        assert!(
            app.store
                .append(ClipboardEntry::image("gif1", 1, ImageExt::Gif, None), 10)
                .ok
        );
        app.set_monitor_size(1280.0, 800.0);
        app.picker.show(&app.store);
        let mut first = app.render_picker_frame_at(1.0, 1_000).unwrap();
        let first_pixels = first.data().unwrap().to_vec();
        let debug = app.gif_debug();
        assert_eq!(debug[0]["id"], "gif1");
        assert_eq!(debug[0]["running"], true);
        assert_eq!(debug[0]["frames"], 1);
        let mut same = app.render_picker_frame_at(1.0, 1_050).unwrap();
        assert_eq!(first_pixels, same.data().unwrap().to_vec());
        let mut second = app.render_picker_frame_at(1.0, 1_100).unwrap();
        let second_pixels = second.data().unwrap().to_vec();
        assert_ne!(first_pixels, second_pixels);
        assert_eq!(app.gif_debug()[0]["frames"], 2);
        let mut third = app.render_picker_frame_at(1.0, 1_250).unwrap();
        let third_pixels = third.data().unwrap().to_vec();
        assert_ne!(second_pixels, third_pixels);
        assert_eq!(app.gif_debug()[0]["frames"], 3);
        app.picker.hide();
        app.refresh_gifs(1_300);
        assert_eq!(app.gif_debug()[0]["running"], false);
        app.picker.show(&app.store);
        app.refresh_gifs(2_000);
        assert_eq!(app.gif_debug()[0]["running"], true);
        assert_eq!(app.gif_debug()[0]["frames"], 4);
        let _ = std::fs::remove_dir_all(dir);
    }
}
