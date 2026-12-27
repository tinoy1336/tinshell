//! Clipboard app state, capture gate and mount entry.

use std::cell::Cell;
use std::rc::Rc;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use cairo::ImageSurface;
use serde_json::{Value, json};
use tinshell_app::{
    AppEnv, AppError, AxisSource, CommandRegistry, ConfigApp, KeyModifiers, PointerKind, Service,
    ServiceHooks, WindowApplication, WindowBinding, WindowEvent, register_config_commands,
};
use tinshell_config::ConfigStore;
use tinshell_paths::Deployment;
use tinshell_ui::scroll::ScrollSource;
use tinshell_ui::{Key, Modifiers};
use tinshell_window::{
    Anchors, KeyboardInteractivity, Layer, LayerNamespace, LayerSurfaceSpec, SurfaceDimension,
    WindowSpec,
};

use crate::capture::{
    CaptureBackend, CaptureClock, CaptureMachine, CaptureOutcome, CaptureSettings, LiveBackend,
    LiveCapture, RestoreOutcome, WakeNotifier, WakeSlot,
};
use crate::commands;
use crate::config;
use crate::gif::GifPlayers;
use crate::picker::{
    ClipboardWriter, LiveClipboardWriter, PickerLayout, PickerRenderState, PickerState, RowControl,
    compute_layout, entry_drag_to_x, entry_hit, entry_press_at_x, hit_test, render_picker_surface,
};
use crate::preview::PreviewHost;
use crate::store::ClipboardStore;
use crate::style::ClipboardStyle;
use crate::thumbs::ThumbnailStore;
use tinshell_app::localtime::local_offset_seconds;

/// Interval between thumbnail backfill steps while work is pending.
const SERVICE_POLL_MS: u64 = 100;
/// Coarse interval for checking history and pin file metadata.
const STORE_REVALIDATE_MS: i64 = 2_000;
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
    pub capture_configured: bool,
    pub capture_isolated: bool,
    selection_restore_done: bool,
    pub monitor_width: f64,
    pub monitor_height: f64,
    next_store_check_ms: i64,
    next_backfill_ms: i64,
    backfill_active: bool,
    query_dragging: bool,
    picker_scrollbar_drag: Option<f64>,
    wake: WakeSlot,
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
        let capture_configured = config
            .get("capture")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true);
        let capture_isolated = env.paths.deployment == Deployment::Development
            || env.identity.deployment() == Deployment::Development;
        let capture_enabled = capture_configured && !capture_isolated;
        if !capture_enabled {
            let reason = if capture_isolated {
                "development-isolation"
            } else {
                "config"
            };
            eprintln!("tinshell-clipboard: capture disabled ({reason})");
        }
        if capture_isolated {
            eprintln!("tinshell-clipboard: live selection writes disabled (development-isolation)");
        }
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
            capture_configured,
            capture_isolated,
            selection_restore_done: false,
            monitor_width: 1280.0,
            monitor_height: 800.0,
            next_store_check_ms: 0,
            next_backfill_ms: 0,
            backfill_active: false,
            query_dragging: false,
            picker_scrollbar_drag: None,
            wake: std::sync::Arc::new(std::sync::Mutex::new(None)),
        })
    }

    /// Install the host wake notifier for watcher lines and EOF.
    pub fn attach_wake_notifier(&mut self, notifier: WakeNotifier) {
        *self.wake.lock().expect("wake notifier lock") = Some(notifier.clone());
        if let Some(capture) = &self.live_capture {
            capture.attach_wake_notifier(notifier);
        }
    }

    /// Why automatic capture is disabled, if it is.
    pub fn capture_disabled_reason(&self) -> Option<&'static str> {
        if self.capture_enabled {
            return None;
        }
        if self.capture_isolated {
            Some("development-isolation")
        } else {
            Some("config")
        }
    }

    /// Capture-loop state plus the capture gate, without payload content.
    pub fn capture_state_json(&self, clock: CaptureClock) -> Value {
        let settings = self.capture_settings();
        let mut state = self.capture.state_json(clock, settings);
        if let Value::Object(map) = &mut state {
            map.insert("captureEnabled".to_string(), json!(self.capture_enabled));
            map.insert(
                "captureConfigured".to_string(),
                json!(self.capture_configured),
            );
            map.insert("captureIsolated".to_string(), json!(self.capture_isolated));
            map.insert(
                "captureDisabledReason".to_string(),
                json!(self.capture_disabled_reason()),
            );
        }
        state
    }

    pub fn register_commands(&mut self) -> CommandRegistry<Self> {
        let mut registry = CommandRegistry::new("clipboard");
        commands::register(&mut registry);
        register_config_commands(&mut registry, false);
        registry
    }

    /// Live config values read by capture at the moment of each probe.
    pub fn capture_settings(&self) -> CaptureSettings {
        ClipboardStyle::capture_settings(&self.config)
    }

    /// Rebuild picker rows from the store and drop textures for removed ids.
    pub fn refresh_picker(&mut self, preferred: Option<isize>) {
        let store = self.store.clone();
        self.picker.refresh_rows(&store, preferred);
        let live_ids: Vec<String> = self
            .store
            .preview_rows()
            .into_iter()
            .map(|entry| entry.id)
            .collect();
        self.thumbs.prune_textures(&live_ids);
        self.refresh_gifs(crate::time::now_ms());
    }

    /// Create players for GIF entries, run only the selected row and advance
    /// any frame whose delay elapsed.
    pub fn refresh_gifs(&mut self, now_ms: i64) -> bool {
        let entries = self.store.preview_rows();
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

    /// Re-own the newest history entry as the active selection once at
    /// startup. Development deployments skip selection writes.
    pub fn restore_selection(
        &mut self,
        backend: &mut dyn CaptureBackend,
        clock: CaptureClock,
    ) -> RestoreOutcome {
        if self.selection_restore_done {
            return RestoreOutcome::AlreadyDone;
        }
        self.selection_restore_done = true;
        if self.capture_isolated {
            return RestoreOutcome::Disabled;
        }
        self.capture
            .restore_from_history(&self.store, backend, clock)
    }

    /// Start the live capture backend when `capture` was enabled at mount.
    /// Returns the orphan image count removed by the start-time sweep.
    pub fn start_capture(&mut self, clock: CaptureClock) -> usize {
        if !self.capture_enabled || self.capture_isolated {
            return 0;
        }
        let deployment = self.env.paths.deployment;
        let wake = std::sync::Arc::clone(&self.wake);
        let capture = self.live_capture.get_or_insert_with(move || {
            let mut capture = LiveCapture::new(deployment);
            capture.share_wake_slot(wake);
            capture
        });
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
        self.thumbs.backfill_pending_step()
    }

    /// Live writer for this deployment; development instances refuse writes.
    pub fn live_writer(&self) -> LiveClipboardWriter {
        let deployment = if self.capture_isolated {
            Deployment::Development
        } else {
            Deployment::Production
        };
        LiveClipboardWriter::new(deployment)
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

    /// True while capture polling or a pending thumbnail keeps the loop busy.
    pub fn poll_pending(&mut self) -> bool {
        self.capture_enabled
            || self
                .live_capture
                .as_ref()
                .is_some_and(|capture| capture.machine.is_running())
            || self.thumbs.has_pending_backfill()
    }

    /// Next wake deadline in monotonic milliseconds for pending hook work.
    /// Watcher lines arrive through the host wake notifier; the coarse store
    /// check and a dead watcher respawn are the only capture-loop deadlines.
    pub fn next_deadline_ms(&self, monotonic_now_ms: u64, wall_now_ms: i64) -> Option<u64> {
        let mut due = None;
        let capture_active = self.capture_enabled
            || self
                .live_capture
                .as_ref()
                .is_some_and(|capture| capture.machine.is_running());
        if capture_active {
            let remaining = self.next_store_check_ms.saturating_sub(wall_now_ms).max(0) as u64;
            due = Some(monotonic_now_ms.saturating_add(remaining));
            if let Some(respawn) = self
                .live_capture
                .as_ref()
                .and_then(|capture| capture.machine.watcher_respawn_due_ms())
            {
                let remaining = respawn.saturating_sub(wall_now_ms).max(0) as u64;
                let deadline = monotonic_now_ms.saturating_add(remaining);
                due = Some(due.map_or(deadline, |current| current.min(deadline)));
            }
        }
        if self.backfill_active {
            let remaining = self.next_backfill_ms.saturating_sub(wall_now_ms).max(0) as u64;
            let deadline = monotonic_now_ms.saturating_add(remaining);
            due = Some(due.map_or(deadline, |current| current.min(deadline)));
        }
        if self.picker.visible
            && let Some(gif_due) = self.gifs.next_due_ms()
        {
            let remaining = gif_due.saturating_sub(wall_now_ms).max(0) as u64;
            let deadline = monotonic_now_ms.saturating_add(remaining);
            due = Some(due.map_or(deadline, |current| current.min(deadline)));
        }
        if self.picker.visible
            && let Some(scrollbar_due) = self.picker.scrollbar_deadline_ms(wall_now_ms, 60.0)
        {
            let remaining = scrollbar_due.saturating_sub(wall_now_ms).max(0) as u64;
            let deadline = monotonic_now_ms.saturating_add(remaining);
            due = Some(due.map_or(deadline, |current| current.min(deadline)));
        }
        if self.picker.visible
            && let Some(flick_due) = self.picker.flick_deadline_ms(monotonic_now_ms, 60.0)
        {
            due = Some(due.map_or(flick_due, |current| current.min(flick_due)));
        }
        due
    }

    /// Advance one kinetic frame of the picker list.
    pub fn advance_flick(&mut self, monotonic_now_ms: u64, wall_now_ms: i64) -> bool {
        self.picker.advance_flick(monotonic_now_ms, wall_now_ms)
    }

    fn poll_hook(&mut self, clock: CaptureClock) {
        if !self.selection_restore_done {
            let mut backend = LiveBackend::new(self.env.paths.deployment);
            let _ = self.restore_selection(&mut backend, clock);
        }
        if self.capture_enabled && self.live_capture.is_none() {
            let _ = self.start_capture(clock);
        }
        self.poll_capture(clock);
        if clock.epoch_ms >= self.next_store_check_ms {
            self.next_store_check_ms = clock.epoch_ms.saturating_add(STORE_REVALIDATE_MS);
            if self.store.refresh_if_changed() && self.picker.visible {
                self.refresh_picker(None);
            }
        }
        if self.picker.visible {
            self.picker.tick_scrollbar(clock.epoch_ms);
            if let Some(due) = self.gifs.next_due_ms()
                && clock.epoch_ms >= due
            {
                self.gifs.advance(clock.epoch_ms);
            }
        } else if self.gifs.next_due_ms().is_some() {
            self.gifs.stop_all();
        }
        if self.thumbs.has_pending_backfill() {
            if !self.backfill_active {
                self.backfill_active = true;
                self.next_backfill_ms = clock.epoch_ms;
            }
            if clock.epoch_ms >= self.next_backfill_ms {
                let _ = self.thumbs.backfill_pending_step();
                self.next_backfill_ms = clock.epoch_ms.saturating_add(SERVICE_POLL_MS as i64);
                if !self.thumbs.has_pending_backfill() {
                    self.backfill_active = false;
                }
            }
        } else {
            self.backfill_active = false;
        }
    }

    /// Attach capture polling and thumbnail backfill to a service loop.
    pub fn attach_service_hooks(service: &mut Service<Self>) {
        service.set_hooks(Self::service_hooks());
    }

    /// Build service hooks that start capture once, drain the watcher on wake
    /// and fill one missing thumbnail per backfill deadline.
    pub fn service_hooks() -> ServiceHooks<Self> {
        let last_tick_ms = Rc::new(Cell::new(0u64));
        let deadline_state = Rc::clone(&last_tick_ms);
        ServiceHooks::new()
            .with_poll(|app: &mut ClipboardApp| {
                let clock = CaptureClock::now();
                app.poll_hook(clock);
            })
            .with_deadline(move |app| {
                app.next_deadline_ms(deadline_state.get(), crate::time::now_ms())
            })
            .with_tick(move |app: &mut ClipboardApp, now_ms| {
                last_tick_ms.set(now_ms);
                app.advance_flick(now_ms, crate::time::now_ms());
            })
    }

    /// Picker geometry for the current state and monitor size.
    pub fn picker_layout(&self, now_ms: i64) -> PickerLayout {
        let style = ClipboardStyle::from_config(&self.config);
        let entries = self.store.preview_rows();
        let state = PickerRenderState {
            style: &style,
            entries: &entries,
            pinned: &self.picker.pinned,
            query: self.picker.query(),
            query_cursor: self.picker.input.cursor(),
            query_selection: self.picker.input.selection(),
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
            scrollbar: Some(&self.picker.scrollbar),
        };
        compute_layout(&state)
    }

    /// Render the current picker frame to an ARGB32 surface.
    pub fn render_picker_frame(&mut self, scale: f64) -> Result<ImageSurface, String> {
        self.render_picker_frame_at(scale, crate::time::now_ms())
    }

    /// Render the picker frame at an explicit animation clock.
    pub fn render_picker_frame_at(&mut self, scale: f64, now: i64) -> Result<ImageSurface, String> {
        self.refresh_gifs(now);
        self.picker.tick_scrollbar(now);
        let metrics = self.picker_layout(now);
        self.picker
            .sync_scroll_metrics(metrics.content_height, metrics.rows_viewport.height);
        let style = ClipboardStyle::from_config(&self.config);
        let entries = self.store.preview_rows();
        let pinned = self.picker.pinned.clone();
        let mut state = PickerRenderState {
            style: &style,
            entries: &entries,
            pinned: &pinned,
            query: self.picker.query(),
            query_cursor: self.picker.input.cursor(),
            query_selection: self.picker.input.selection(),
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
            scrollbar: Some(&self.picker.scrollbar),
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
                let changed = self.handle_picker_pointer(*kind, *x, *y, writer, preview, now_ms);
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
                self.picker.cancel_flick();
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
        if matches!(kind, PointerKind::Press(_)) {
            self.picker.cancel_flick();
        }
        let layout = self.picker_layout(now_ms);
        self.picker
            .sync_scroll_metrics(layout.content_height, layout.rows_viewport.height);
        let scrollbar_overflow = layout.scroll.max_offset() > 0.0;
        if self.picker_scrollbar_drag.is_some() {
            return match kind {
                PointerKind::Motion | PointerKind::Enter => {
                    let grab_offset = self.picker_scrollbar_drag.unwrap_or(0.0);
                    let _ = self
                        .picker
                        .drag_scrollbar(&layout, x, y, grab_offset, now_ms);
                    self.picker.set_hovered_row(None);
                    self.picker.set_hovered_control(None);
                    true
                }
                PointerKind::Release(_) => {
                    self.picker_scrollbar_drag = None;
                    true
                }
                _ => true,
            };
        }
        match kind {
            PointerKind::Motion | PointerKind::Enter => {
                if self.query_dragging {
                    let style = ClipboardStyle::from_config(&self.config);
                    entry_drag_to_x(&mut self.picker.input, &style, &layout, x);
                    return true;
                }
                let zone = self.picker.scrollbar.hover_rect(layout.rows_viewport);
                let near_scrollbar = scrollbar_overflow
                    && x >= zone.x
                    && x < zone.right()
                    && y >= zone.y
                    && y < zone.bottom();
                self.picker
                    .set_scrollbar_pointer(near_scrollbar, near_scrollbar, now_ms);
                let hit = if near_scrollbar {
                    None
                } else {
                    hit_test(&layout, x, y)
                };
                self.picker.set_hovered_row(hit.and_then(|value| value.row));
                self.picker.set_hovered_control(hit.and_then(|value| {
                    value
                        .control
                        .zip(value.row)
                        .map(|(control, row)| (row, control))
                }));
                hit.is_some() || near_scrollbar
            }
            PointerKind::Leave => {
                self.query_dragging = false;
                self.picker.set_hovered_row(None);
                self.picker.set_hovered_control(None);
                self.picker.set_scrollbar_pointer(false, false, now_ms);
                true
            }
            PointerKind::Press(button) => {
                if entry_hit(&layout, x, y) {
                    if button != BTN_LEFT {
                        return false;
                    }
                    let style = ClipboardStyle::from_config(&self.config);
                    entry_press_at_x(&mut self.picker.input, &style, &layout, x);
                    self.query_dragging = true;
                    return true;
                }
                let zone = self.picker.scrollbar.hover_rect(layout.rows_viewport);
                if scrollbar_overflow
                    && x >= zone.x
                    && x < zone.right()
                    && y >= zone.y
                    && y < zone.bottom()
                {
                    self.picker.set_scrollbar_pointer(true, true, now_ms);
                    if self
                        .picker
                        .scrollbar
                        .hit_test(
                            layout.rows_viewport,
                            &layout.scroll,
                            tinshell_draw::Point::new(x, y),
                        )
                        .is_some()
                    {
                        if button == BTN_LEFT
                            && let Some(grab_offset) =
                                self.picker.begin_scrollbar_press(&layout, x, y, now_ms)
                        {
                            self.picker_scrollbar_drag = Some(grab_offset);
                        }
                        self.picker.set_hovered_row(None);
                        self.picker.set_hovered_control(None);
                        return true;
                    }
                }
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
                    Some(RowControl::Annotate) => {
                        let store = self.store.clone();
                        self.picker.annotate_row(&store, row, preview).is_some()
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
            PointerKind::Release(_) => {
                self.query_dragging = false;
                false
            }
            PointerKind::Axis { dy, .. } => {
                self.picker
                    .flick_input(0.0, dy, ScrollSource::Wheel, false, 0, now_ms)
            }
            PointerKind::ScrollAxis {
                dx,
                dy,
                source,
                stop,
                timestamp_ms,
            } => {
                self.picker
                    .flick_input(dx, dy, map_axis_source(source), stop, timestamp_ms, now_ms)
            }
        }
    }

    fn prune_picker_textures(&mut self) {
        let live_ids: Vec<String> = self
            .store
            .preview_rows()
            .into_iter()
            .map(|entry| entry.id)
            .collect();
        self.thumbs.prune_textures(&live_ids);
    }
}

static PREVIEW_REQUEST_ID: AtomicU64 = AtomicU64::new(1);

/// Preview requests sent to this instance's command socket.
struct HostPreview {
    socket: PathBuf,
    router: String,
    hide_requested: bool,
}

impl HostPreview {
    fn new(socket: PathBuf, home: &std::path::Path) -> Self {
        let installed = home.join(".local/bin/tinshell-route");
        let router = if installed.exists() {
            installed.to_string_lossy().into_owned()
        } else {
            "tinshell-route".to_string()
        };
        Self {
            socket,
            router,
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

    fn open_annotate(&mut self, path: &str) -> Result<(), String> {
        let argv = crate::preview::annotate_router_argv(&self.router, path);
        std::thread::spawn(move || {
            if let Err(error) = tinshell_app::spawn_detached(&argv) {
                eprintln!("tinshell-clipboard: annotate request failed: {error}");
            }
        });
        Ok(())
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
        let mut writer = self.live_writer();
        let mut preview = HostPreview::new(self.env.socket_path(), &self.env.paths.home);
        let now = crate::time::now_ms();
        let _ = self.handle_window_event(event, &mut writer, &mut preview, now);
        if preview.hide_requested {
            self.picker.hide();
        }
    }

    fn pointer_cursor(&self, key: &str, x: f64, y: f64) -> tinshell_ui::CursorRole {
        if key != "picker" || !self.picker.visible {
            return tinshell_ui::CursorRole::Default;
        }
        if self.picker_scrollbar_drag.is_some() {
            return tinshell_ui::CursorRole::Grabbing;
        }
        let layout = self.picker_layout(crate::time::now_ms());
        if layout.scroll.max_offset() > 0.0 {
            let zone = self.picker.scrollbar.hover_rect(layout.rows_viewport);
            if x >= zone.x && x < zone.right() && y >= zone.y && y < zone.bottom() {
                return tinshell_ui::CursorRole::Grab;
            }
        }
        tinshell_ui::text_input_cursor_at(layout.entry_rect, x, y)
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

    fn output_event(&mut self, event: &tinshell_app::OutputEvent) {
        let info = &event.output;
        let scale = if info.scale > 0 {
            f64::from(info.scale)
        } else {
            1.0
        };
        let width = if info.mode_width > 0 {
            f64::from(info.mode_width) / scale
        } else if info.physical_width > 0 {
            f64::from(info.physical_width) / scale
        } else {
            return;
        };
        let height = if info.mode_height > 0 {
            f64::from(info.mode_height) / scale
        } else if info.physical_height > 0 {
            f64::from(info.physical_height) / scale
        } else {
            return;
        };
        self.set_monitor_size(width, height);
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

fn map_axis_source(source: AxisSource) -> ScrollSource {
    match source {
        AxisSource::Wheel => ScrollSource::Wheel,
        AxisSource::Finger => ScrollSource::Finger,
        AxisSource::Continuous => ScrollSource::Continuous,
        AxisSource::Unknown => ScrollSource::Unknown,
    }
}

fn key_from_event(keysym: Option<u32>, utf8: Option<&str>) -> Option<Key> {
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
#[path = "app_tests.rs"]
mod tests;
